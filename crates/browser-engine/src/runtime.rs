use super::*;
use std::{
    ffi::{CStr, CString},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static DUE: Mutex<Option<glib::Source>> = Mutex::new(None);
thread_local! {static CLOSING:RefCell<Vec<Ref<cef_browser_t>>>=const{RefCell::new(Vec::new())};}
pub(super) fn close_later(browser: Ref<cef_browser_t>) {
    CLOSING.with_borrow_mut(|q| q.push(browser))
}
#[cfg(deferred_paint)]
static LEASES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The patched callback owns all DMA-BUF descriptors, including while a
/// GPU fence remains outstanding. Only release CEF references on the UI
/// thread, where shutdown and resource destruction are serialized.
#[cfg(deferred_paint)]
pub(super) struct PaintLease(*mut cef_callback_t);
#[cfg(deferred_paint)]
unsafe impl Send for PaintLease {}
#[cfg(deferred_paint)]
impl PaintLease {
    pub unsafe fn new(callback: *mut cef_callback_t) -> Self {
        LEASES.fetch_add(1, Ordering::Relaxed);
        Self(callback)
    }
}
#[cfg(deferred_paint)]
impl Drop for PaintLease {
    fn drop(&mut self) {
        let callback = self.0 as usize;
        let release = move || {
            // A driver may retain a texture past process shutdown.
            if ACTIVE.load(Ordering::Acquire) {
                drop(Ref(callback as *mut cef_callback_t));
            }
            LEASES.fetch_sub(1, Ordering::Release);
        };
        if glib::MainContext::default().is_owner() {
            release();
        } else {
            glib::idle_add_once(release);
        }
    }
}

fn do_work() {
    unsafe { cef().cef_do_message_loop_work() }
    let pending = CLOSING.with_borrow_mut(std::mem::take);
    for b in pending {
        unsafe {
            let host = Ref(call!(b.0, get_host));
            if !host.0.is_null() {
                call!(host.0, close_browser, 1);
            }
        }
    }
}
fn pump() -> glib::ControlFlow {
    // Drop the slot before calling CEF. It may immediately request more work.
    DUE.lock().unwrap().take();
    if !ACTIVE.load(Ordering::Acquire) {
        return glib::ControlFlow::Break;
    }
    let started = Instant::now();
    do_work();
    if LIVE.with(Cell::get) > 0 {
        // A busy CEF pass can exhaust its time slice with paints still
        // queued and no new wakeup. Yield to GTK, then drain that backlog
        // at idle priority. Quiet pages keep the slow fallback timer.
        let delay = if started.elapsed() >= Duration::from_millis(8) {
            0
        } else {
            200
        };
        unsafe { schedule(null_mut(), delay) }
    }
    glib::ControlFlow::Break
}

// CEF may schedule from any thread. Reschedule the same one-shot GLib source
// in place. GLib wakes the attached context when its ready time moves up.
pub(super) unsafe extern "C" fn schedule(_: *mut cef_browser_process_handler_t, ms: i64) {
    use glib::translate::{IntoGlib, ToGlibPtr};
    let mut due = DUE.lock().unwrap();
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let when = glib::monotonic_time() + ms.clamp(0, 60000) * 1000;
    let priority = if ms <= 0 {
        glib::Priority::DEFAULT_IDLE
    } else {
        glib::Priority::DEFAULT
    };
    if let Some(src) = due.as_ref() {
        if src.ready_time() > when {
            glib::ffi::g_source_set_priority(src.to_glib_none().0, priority.into_glib());
            glib::ffi::g_source_set_ready_time(src.to_glib_none().0, when);
        }
        return;
    }
    let source =
        glib::timeout_source_new(Duration::from_secs(60), Some("CEF pump"), priority, pump);
    glib::ffi::g_source_set_ready_time(source.to_glib_none().0, when);
    source.attach(None);
    *due = Some(source);
}
unsafe extern "C" fn process(_: *mut cef_app_t) -> *mut cef_browser_process_handler_t {
    handler(
        cef_browser_process_handler_t {
            on_schedule_message_pump_work: Some(schedule),
            ..Default::default()
        },
        0,
    )
}

// A navigation can create the new renderer-side CefBrowser before destroying
// its predecessor with the same browser ID. The codec policy belongs to the
// tab and is fixed at creation. Keep it until the last instance goes away.
#[derive(Default)]
struct RendererPolicies(HashMap<i32, (usize, Option<browser_media::Tab>)>);

impl RendererPolicies {
    fn add(&mut self, id: i32, policy: Option<Policy>) {
        let (live, current) = self.0.entry(id).or_default();
        *live += 1;
        if current.is_none() {
            *current = policy.map(browser_media::Tab::new);
        }
    }

    fn remove(&mut self, id: i32) {
        if let std::collections::hash_map::Entry::Occupied(mut entry) = self.0.entry(id) {
            let (live, _) = entry.get_mut();
            *live -= 1;
            if *live == 0 {
                entry.remove();
            }
        }
    }

    #[cfg(test)]
    fn get(&self, id: i32) -> Option<&browser_media::Tab> {
        self.0.get(&id)?.1.as_ref()
    }
}

thread_local! {
    static POLICIES: RefCell<RendererPolicies> = RefCell::default();
}

unsafe extern "C" fn created(
    _: *mut cef_render_process_handler_t,
    b: *mut cef_browser_t,
    info: *mut cef_dictionary_value_t,
) {
    let (_b, _info) = (Ref(b), Ref(info));
    let id = call!(b, get_identifier);
    let policy = if !NATIVE_MEDIA || info.is_null() {
        None
    } else {
        let value = take(call!(info, get_string, &Wide::new("policy").raw()));
        serde_json::from_str(&value).ok()
    };
    POLICIES.with_borrow_mut(|m| m.add(id, policy));
}
unsafe extern "C" fn destroyed(_: *mut cef_render_process_handler_t, b: *mut cef_browser_t) {
    let _b = Ref(b);
    let id = call!(b, get_identifier);
    let last = POLICIES.with_borrow_mut(|m| {
        m.remove(id);
        !m.0.contains_key(&id)
    });
    if NATIVE_MEDIA && last {
        media::remove_browser(id);
    }
}
unsafe extern "C" fn context(
    _: *mut cef_render_process_handler_t,
    b: *mut cef_browser_t,
    f: *mut cef_frame_t,
    c: *mut cef_v8_context_t,
) {
    let (_b, _f, _c) = (Ref(b), Ref(f), Ref(c));
    let mut url = take(call!(f, get_url));
    // A subframe can create its V8 context before CEF has updated the URL
    // on the frame wrapper. Use the actual document URL in that case.
    if url.is_empty() || url == "about:blank" {
        let (mut value, mut error) = (null_mut(), null_mut());
        let ok = call!(
            c,
            eval,
            &Wide::new("location.href").raw(),
            &Wide::new("uflinux-location.js").raw(),
            1,
            &mut value,
            &mut error
        );
        let (_value, _error) = (Ref(value), Ref(error));
        if ok != 0 && !value.is_null() && call!(value, is_string) != 0 {
            url = take(call!(value, get_string_value));
        }
    }
    if [
        "https://",
        "http://",
        "about:blank",
        "about:srcdoc",
        "blob:",
        "data:",
    ]
    .iter()
    .any(|prefix| url.starts_with(prefix))
    {
        activity::install(c);
    }
    if NATIVE_MEDIA {
        media::register(call!(b, get_identifier), f);
    }
}
mod media;
unsafe extern "C" fn render_process(_: *mut cef_app_t) -> *mut cef_render_process_handler_t {
    handler(
        cef_render_process_handler_t {
            on_browser_created: Some(created),
            on_browser_destroyed: Some(destroyed),
            on_context_created: Some(context),
            on_context_released: Some(media::release_context),
            ..Default::default()
        },
        0,
    )
}
unsafe fn app() -> *mut cef_app_t {
    handler(
        cef_app_t {
            get_browser_process_handler: Some(process),
            get_render_process_handler: Some(render_process),
            ..Default::default()
        },
        0,
    )
}

struct Args {
    _strings: Vec<CString>,
    pointers: Vec<*mut std::ffi::c_char>,
}
impl Args {
    fn new(args: impl IntoIterator<Item = String>) -> Self {
        let strings: Vec<_> = args.into_iter().map(|s| CString::new(s).unwrap()).collect();
        let mut pointers: Vec<_> = strings.iter().map(|s| s.as_ptr().cast_mut()).collect();
        pointers.push(null_mut());
        Self {
            _strings: strings,
            pointers,
        }
    }
    fn raw(&mut self) -> cef_main_args_t {
        cef_main_args_t {
            argc: (self.pointers.len() - 1) as i32,
            argv: self.pointers.as_mut_ptr(),
        }
    }
}
fn verify() -> bool {
    if let Err(e) = cef_sys::load() {
        eprintln!("CEF: {e}");
        return false;
    }
    unsafe {
        let hash = cef().cef_api_hash(API, 0);
        !hash.is_null() && CStr::from_ptr(hash).to_bytes_with_nul() == HASH
    }
}
pub fn subprocess() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s.as_encoded_bytes().starts_with(b"--type="))
    {
        if !verify() {
            std::process::exit(1)
        }
        let mut args = Args::new(std::env::args_os().map(|s| s.to_string_lossy().into_owned()));
        unsafe {
            std::process::exit(
                cef()
                    .cef_execute_process(&args.raw(), app(), null_mut())
                    .max(0),
            )
        }
    }
}
// Stock Chromium 160's MessagePumpGlib::HandlePrepare requests a zero
// timeout outside Run(). External CEF inherits the dormant GSource, so
// GTK otherwise spins even with no frames or timers to service. The source
// build fixes HandlePrepare directly in ci/cef/prepare.py.
#[cfg(not(deferred_paint))]
mod stock {
    use glib::ffi;
    use std::{cell::Cell, sync::OnceLock};

    static ORIGINAL: OnceLock<ffi::GPollFunc> = OnceLock::new();

    unsafe extern "C" fn poll(fds: *mut ffi::GPollFD, count: u32, timeout: i32) -> i32 {
        thread_local! { static EMPTY: Cell<u8> = const { Cell::new(0) }; }
        EMPTY.with(|empty| {
            let n = empty.get();
            // Only back off after repeated empty, nonblocking polls. A ready
            // descriptor or a main-context wakeup still returns immediately.
            let wait = if timeout != 0 || n < 3 {
                timeout
            } else if n < 128 || super::LIVE.with(Cell::get) > 0 {
                1
            } else {
                // A stock runtime outlives its last view. Relax only after
                // a quiet period. Input and GLib wakeup fds still interrupt poll.
                40
            };
            let original = ORIGINAL.get().copied().flatten().unwrap_or(ffi::g_poll);
            let result = original(fds, count, wait);
            empty.set(if result == 0 && timeout == 0 {
                n.saturating_add(1)
            } else {
                0
            });
            result
        })
    }

    pub(super) fn set_backoff(enable: bool) {
        unsafe {
            let context = ffi::g_main_context_default();
            let original = *ORIGINAL.get_or_init(|| ffi::g_main_context_get_poll_func(context));
            ffi::g_main_context_set_poll_func(context, if enable { Some(poll) } else { original });
        }
    }
}

pub fn start(path: &Path, low: bool, v4l2: bool, software: bool) -> bool {
    if !verify() {
        return false;
    }
    let mut argv = vec![
        std::env::current_exe().unwrap().display().to_string(),
        "--gtk-version=4".into(),
        "--disable-background-networking".into(),
        "--disable-sync".into(),
        "--no-first-run".into(),
    ];
    if std::env::var("XDG_CURRENT_DESKTOP")
        .is_ok_and(|desktop| desktop.split(':').any(|name| name == "UFlinux"))
    {
        argv.push("--password-store=gnome-libsecret".into());
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        argv.push("--ozone-platform=wayland".into());
        // Chromium 160's per-window Wayland scaling overrides GetScreenInfo
        // with 1.0 when the view has no native Chromium window. GTK owns the
        // surface and supplies the exact fractional scale to each OSR view.
        argv.push("--disable-features=WaylandFractionalScaleV1".into());
    }
    if low {
        argv.extend([
            "--renderer-process-limit=3".into(),
            "--disk-cache-size=67108864".into(),
        ]);
    }
    if software {
        // Use CPU paint directly. A fallback GPU process can still start
        // SwiftShader and write shader data under the software sandbox.
        argv.extend([
            "--disable-gpu".into(),
            "--disable-software-rasterizer".into(),
            "--disable-gpu-shader-disk-cache".into(),
        ]);
    } else {
        argv.push(format!(
            "--enable-features={}",
            browser_media::chromium_features(v4l2)
        ));
    }
    let mut args = Args::new(argv);
    let root = Wide::new(&path.to_string_lossy());
    let dir = std::env::var("UFLINUX_CEF_RESOURCES")
        .unwrap_or_else(|_| "/usr/lib/uflinux-webbrowser".into());
    let resources = Wide::new(&dir);
    let locales = Wide::new(&format!("{dir}/locales"));
    let locale = glib::language_names()
        .into_iter()
        .map(|language| {
            language
                .split(['.', '@'])
                .next()
                .unwrap_or("")
                .replace('_', "-")
        })
        .find(|lang| {
            lang.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && Path::new(&dir)
                    .join(format!("locales/{lang}.pak"))
                    .is_file()
        })
        .unwrap_or_else(|| "en-US".to_owned());
    let language = Wide::new(&locale);
    let settings = cef_settings_t {
        locale: language.raw(),
        accept_language_list: language.raw(),
        size: size_of::<cef_settings_t>(),
        external_message_pump: 1,
        windowless_rendering_enabled: 1,
        cache_path: root.raw(),
        root_cache_path: root.raw(),
        resources_dir_path: resources.raw(),
        locales_dir_path: locales.raw(),
        ..Default::default()
    };
    let initialized =
        unsafe { cef().cef_initialize(&args.raw(), &settings, app(), null_mut()) != 0 };
    #[cfg(not(deferred_paint))]
    if initialized {
        stock::set_backoff(true);
    }
    ACTIVE.store(initialized, Ordering::Release);
    unsafe { schedule(null_mut(), 0) }
    initialized
}
pub fn shutdown() {
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    while LIVE.with(Cell::get) > 0 {
        do_work();
        std::thread::sleep(Duration::from_millis(2));
    }
    #[cfg(deferred_paint)]
    {
        // With the application loop stopped, service outstanding GTK release
        // notifications before tearing down CEF. A hung GPU must not stall quit.
        let deadline = Instant::now() + Duration::from_millis(500);
        while LEASES.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            do_work();
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    ACTIVE.store(false, Ordering::Release);
    if let Some(src) = DUE.lock().unwrap().take() {
        src.destroy();
    }
    #[cfg(not(deferred_paint))]
    stock::set_backoff(false);
    unsafe { cef().cef_shutdown() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearer_deadlines_reuse_the_same_source() {
        ACTIVE.store(true, Ordering::Release);
        unsafe { schedule(null_mut(), 60000) }
        let original = DUE.lock().unwrap().as_ref().unwrap().clone();
        let later = original.ready_time();
        std::thread::spawn(|| unsafe { schedule(null_mut(), 30_000) })
            .join()
            .unwrap();
        assert!(original.ready_time() < later);
        let earlier = original.ready_time();
        unsafe { schedule(null_mut(), 50_000) }
        assert_eq!(original.ready_time(), earlier);
        ACTIVE.store(false, Ordering::Release);
        let last = DUE.lock().unwrap().take().unwrap();
        assert_eq!(original, last);
        last.destroy();
    }
    #[test]
    fn embedded_players_keep_the_tab_policy_across_renderer_replacement() {
        let mut policies = RendererPolicies::default();
        policies.add(
            7,
            Some(Policy {
                mode: 1,
                ..Policy::default()
            }),
        );
        policies.add(8, Some(Policy::default()));
        policies.add(7, None);
        policies.remove(7);
        assert_eq!(policies.get(7).unwrap().policy.mode, 1);
        assert_eq!(policies.get(8).unwrap().policy.mode, 0);
        policies.remove(7);
        assert!(policies.get(7).is_none());
        policies.remove(8);
        assert!(policies.0.is_empty());
    }
}

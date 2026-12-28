//! CEF runs on the GTK thread. CEF-owned callbacks only hold numeric handles,
//! never Rust GUI objects. GTK owns each View until its tab closes.
#![allow(unsafe_op_in_unsafe_fn)]
use browser_media::Policy;
use browser_renderer::Frame as PageFrame;
use cef_sys::*;
use gtk::prelude::*;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::Path,
    ptr::null_mut,
    rc::{Rc, Weak},
};
#[macro_use]
mod ffi;
use ffi::*;
mod activity;
mod blocking;
mod callbacks;
pub use blocking::{PrivateExceptions, configure_blocking, publish_blocker};
mod diagnostics;
mod hdr;
pub use hdr::watch_displays;
mod input;
mod navigation;
pub use diagnostics::{Inspector, gpu_report};
pub use navigation::*;
type Emitter = Box<dyn Fn(Event)>;
mod pacing;
mod runtime;
pub const NATIVE_MEDIA: bool = cfg!(native_media);
mod scroll;
pub use runtime::{shutdown, start, subprocess};

/// Resolve the shared library without calling into CEF. Initialization and all
/// browser callbacks remain on the GTK thread.
pub fn load_library() -> Result<(), String> {
    cef_sys::load().map_err(|e| e.to_string())
}

pub fn startup_mark(phase: &str) {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ENABLED
        .get_or_init(|| std::env::var("UFLINUX_WEBBROWSER_STARTUP_STATS").is_ok_and(|s| s == "1"))
    {
        eprintln!("uflinux-startup {phase} {} us", glib::monotonic_time());
    }
}

thread_local! {
 static VIEWS:RefCell<HashMap<u64,Weak<Inner>>>=RefCell::new(HashMap::new());
 static FAILED_CAPTURES: RefCell<Vec<CaptureFailure>>=const{RefCell::new(Vec::new())};
 static PREVIEWS:RefCell<std::collections::VecDeque<Weak<Inner>>>=RefCell::default();
 static LAST:Cell<u64>=const{Cell::new(0)};
 static LIVE:Cell<usize>=const{Cell::new(0)};
}

// Only stock CEF must pick its capture mode before receiving the first
// buffer. Remember a failed path briefly, until new format feedback arrives.
struct CaptureFailure {
    display: gtk::gdk::Display,
    monitor: Option<gtk::gdk::Monitor>,
    layout: Option<(u32, u64)>,
    advertised: bool,
    until: i64,
}
/// Stock CEF chooses capture before it reports its DMA-BUF layout. Limit
/// fallback to windows on the affected output while its feedback is unchanged.
pub fn can_capture(surface: Option<&gtk::gdk::Surface>) -> bool {
    let Some(surface) = surface else { return true };
    let display = surface.display();
    let monitor = display.monitor_at_surface(surface);
    FAILED_CAPTURES.with_borrow_mut(|failures| {
        let now = glib::monotonic_time();
        failures.retain(|f| f.until > now);
        !failures.iter().any(|f| {
            f.display == display
                && f.monitor == monitor
                && f.layout.is_none_or(|(fourcc, modifier)| {
                    display.dmabuf_formats().contains(fourcc, modifier) == f.advertised
                })
        })
    })
}
#[cfg(not(deferred_paint))]
fn reset_capture(display: &gtk::gdk::Display) {
    FAILED_CAPTURES.with_borrow_mut(|failures| failures.retain(|f| &f.display != display));
}

pub type ScriptResponse = Box<dyn FnOnce(bool, &str)>;
pub struct FindResult {
    pub request: i32,
    pub count: i32,
    pub position: i32,
    pub complete: bool,
    pub selection: Option<gtk::gdk::Rectangle>,
}
pub enum Event {
    FindResult(FindResult),
    PaintUnavailable,
    Idle(u64, (i32, i32)),
    Context(Context),
    Script {
        origin: String,
        message: String,
        cancel: bool,
        prompt: Option<String>,
        done: ScriptResponse,
    },
    Address(String),
    Title(String),
    Progress(f64),
    Loading(bool, bool, bool),
    Link(String, Target),
    Popup(View, Target),
    Icon(gtk::gio::BytesIcon),
    Preview(gtk::gdk::Texture),
    ImageError,
    CertificateError(String, Option<Certificate>),
    Fullscreen(bool),
    Failure(String),
    Save(SaveRequest),
    Transfer(Transfer),
    Closed,
}

pub struct Profile(Ref<cef_request_context_t>, blocking::Scope);
impl Profile {
    pub fn normal() -> Self {
        Self(Ref(null_mut()), blocking::Scope::Regular)
    }
    pub fn isolated(path: Option<&Path>) -> Option<Self> {
        let cache = Wide::new(&path.unwrap_or(Path::new("")).to_string_lossy());
        let settings = cef_request_context_settings_t {
            size: size_of::<cef_request_context_settings_t>(),
            cache_path: cache.raw(),
            ..Default::default()
        };
        let p = unsafe { cef().cef_request_context_create_context(&settings, null_mut()) };
        (!p.is_null()).then_some(Self(Ref(p), blocking::Scope::Regular))
    }
    pub fn private(exceptions: PrivateExceptions) -> Option<Self> {
        let mut profile = Self::isolated(None)?;
        profile.1 = blocking::Scope::Private(exceptions);
        Some(profile)
    }
    pub fn webview() -> Option<Self> {
        let mut profile = Self::isolated(None)?;
        profile.1 = blocking::Scope::Disabled;
        Some(profile)
    }
}
#[derive(Clone)]
pub struct View(Rc<Inner>);
struct Inner {
    scope: blocking::Scope,
    id: u64,
    widget: gtk::Overlay,
    main: PageFrame,
    last_size: Cell<(i32, i32)>,
    initial: Cell<bool>,
    loaded: Cell<bool>,
    activity: activity::Activity,
    popup: PageFrame,
    status: gtk::Label,
    low: bool,
    monitor: glib::SignalGroup,
    frame_rate: Cell<i32>,
    pacer: pacing::Pacer,
    scroll: scroll::Scroll,
    pending: Cell<Option<String>>,
    download_methods: RefCell<HashMap<String, bool>>,
    browser: Cell<*mut cef_browser_t>,
    emit: RefCell<Option<Emitter>>,
    queued: RefCell<Vec<Event>>,
    direct: bool,
    policy: String,
    failed: Cell<bool>,
    shared: bool,
    #[cfg(not(deferred_paint))]
    capture_layout: Cell<Option<(u32, u64)>>,
}
fn frame_rate(low: bool, boosted: bool, millihertz: i32) -> i32 {
    let hz = if millihertz > 0 {
        (f64::from(millihertz) / 1000.).round().max(1.) as i32
    } else {
        60
    };
    if low && !boosted { hz.min(30) } else { hz }
}

// The preview is used by both the tab overview and the smaller hover card.
// CEF takes logical dimensions, whereas GSK renders a texture in device pixels.
fn preview_size(low: bool) -> (i32, i32) {
    if low { (224, 140) } else { (400, 250) }
}
fn preview_pixels(low: bool, scale: f32, width: i32, height: i32) -> (i32, i32) {
    let (mw, mh) = preview_size(low);
    let scale = scale.clamp(1., 3.);
    let (w, h) = (width as f32, height as f32);
    let ratio = ((mw as f32 * scale).ceil() / w)
        .min((mh as f32 * scale).ceil() / h)
        .min(1.);
    (
        (w * ratio).round().max(1.) as i32,
        (h * ratio).round().max(1.) as i32,
    )
}

impl Inner {
    fn surface(&self) -> Option<gtk::gdk::Surface> {
        self.widget.native()?.surface()
    }

    // GTK allocations and CEF view/input coordinates are logical pixels.
    // Only the backing texture uses the fractional device scale.
    fn scale(&self) -> f32 {
        self.surface()
            .map_or_else(|| self.widget.scale_factor() as f32, |s| s.scale() as f32)
    }

    fn refresh_screen(self: &Rc<Self>) {
        self.pacer.reset();
        self.wake();
        self.update_frame_rate();
        self.host(|h| unsafe {
            call!(h, notify_screen_info_changed);
            call!(h, was_resized);
        });
    }

    fn update_frame_rate(&self) {
        if !self.widget.is_mapped() {
            return;
        }
        let monitor = self
            .surface()
            .and_then(|s| s.display().monitor_at_surface(&s));
        self.monitor.set_target(monitor.as_ref());
        let rate = frame_rate(
            self.low && !self.video(),
            self.pacer.boosted(),
            monitor.map_or(0, |m| m.refresh_rate()),
        );
        let rate = if self.video() {
            rate
        } else {
            self.pacer.limit(rate)
        };
        self.host(|h| unsafe {
            if self.frame_rate.replace(rate) != rate {
                self.pacer.reset();
                call!(h, set_windowless_frame_rate, rate);
            }
        });
    }

    #[cfg(deferred_paint)]
    fn reject_shared_frame(&self) {
        // CEF replaces the capture consumer only. The document survives.
        if !self.failed.replace(true) {
            eprintln!(
                "uflinux-frames: DMA-BUF import failed, switching view {} to BGRA",
                self.id
            );
        }
    }

    #[cfg(not(deferred_paint))]
    fn reject_shared_frame(&self) {
        if self.failed.replace(true) {
            return;
        }
        let display = self.widget.display();
        let layout = self.capture_layout.get();
        let monitor = self.surface().and_then(|s| display.monitor_at_surface(&s));
        FAILED_CAPTURES.with_borrow_mut(|failures| {
            failures.retain(|f| f.display != display || f.layout != layout || f.monitor != monitor);
            failures.push(CaptureFailure {
                advertised: layout.is_some_and(|(fourcc, modifier)| {
                    display.dmabuf_formats().contains(fourcc, modifier)
                }),
                display,
                monitor,
                layout,
                until: glib::monotonic_time() + 5_000_000,
            });
        });
        eprintln!(
            "uflinux-frames: shared capture unavailable for view {}, using BGRA on new views",
            self.id
        );
        self.event(Event::PaintUnavailable);
    }

    fn dimensions(&self) -> cef_rect_t {
        // A tab can be mapped a frame before GTK allocates its content.
        // Asking CEF to resize to 1x1 then produces a solid-colour paint
        // which would be stretched over the entire newly selected page.
        let (width, height) = if self.initial.get() && !self.widget.is_mapped() {
            preview_size(self.low)
        } else {
            self.last_size.get()
        };
        cef_rect_t {
            x: 0,
            y: 0,
            width,
            height,
        }
    }
    fn host(&self, cb: impl FnOnce(*mut cef_browser_host_t)) {
        let b = self.browser.get();
        if b.is_null() {
            return;
        }
        unsafe {
            let host = Ref(call!(b, get_host));
            if !host.0.is_null() {
                cb(host.0)
            }
        }
    }
    fn thumbnail(&self) -> Option<gtk::gdk::Texture> {
        let texture = self.main.texture()?;
        let (w, h) = preview_pixels(self.low, self.scale(), texture.width(), texture.height());
        let bounds = gtk::graphene::Rect::new(0., 0., w as f32, h as f32);
        let snapshot = gtk::Snapshot::new();
        snapshot.append_texture(&texture, &bounds);
        let renderer = self.widget.native()?.renderer()?;
        Some(renderer.render_texture(&snapshot.to_node()?, Some(&bounds)))
    }
    fn picture(&self, kind: u32) -> &PageFrame {
        if kind == PET_POPUP {
            &self.popup
        } else {
            &self.main
        }
    }
    fn event(&self, event: Event) {
        if let Some(send) = self.emit.borrow().as_ref() {
            send(event)
        } else {
            self.queued.borrow_mut().push(event)
        }
    }
}
impl Drop for Inner {
    fn drop(&mut self) {
        blocking::remove(self.id);
        VIEWS.with_borrow_mut(|m| m.remove(&self.id));
        unsafe {
            self.host(|h| call!(h, close_browser, 1));
            drop(Ref(self.browser.get()));
        }
    }
}
impl View {
    // A link opened directly in the background has no GTK allocation yet.
    // Request a bounded initial paint at thumbnail size, then hide the host.
    // Overview and hover never send frames to hidden Chromium views.
    pub fn prepare_preview(&self) {
        PREVIEWS.with_borrow_mut(|q| q.push_back(Rc::downgrade(&self.0)));
        Self::next_previews();
    }
    fn next_previews() {
        let active = VIEWS.with_borrow(|views| {
            views
                .values()
                .filter_map(Weak::upgrade)
                .filter(|v| v.initial.get())
                .count()
        });
        for _ in active..2 {
            let Some(v) = PREVIEWS.with_borrow_mut(|q| {
                while let Some(weak) = q.pop_front() {
                    if let Some(v) = weak.upgrade()
                        && !v.widget.is_visible()
                        && !v.initial.get()
                    {
                        return Some(v);
                    }
                }
                None
            }) else {
                break;
            };
            View(v).capture_preview();
        }
    }

    pub fn cached_preview(&self) -> Option<gtk::gdk::Texture> {
        self.0.main.fallback()
    }
    pub fn clear_preview(&self) {
        self.0.main.clear_fallback();
        if self.0.initial.replace(false) && !self.0.widget.is_mapped() {
            self.0.host(|h| unsafe { call!(h, was_hidden, 1) });
            self.0.main.set_texture(None);
            self.0.popup.set_texture(None);
        }
    }
    pub fn cancel_previews() {
        PREVIEWS.with_borrow_mut(|q| q.clear());
    }

    fn capture_preview(&self) {
        if self.0.widget.is_mapped() {
            return;
        }
        self.0.initial.set(true);
        self.0.host(|h| unsafe {
            call!(h, was_resized);
            call!(h, was_hidden, 0)
        });
        let weak = Rc::downgrade(&self.0);
        let mut count = 0;
        let mut ready = 0;
        glib::timeout_add_local(std::time::Duration::from_millis(75), move || {
            let Some(v) = weak.upgrade() else {
                Self::next_previews();
                return glib::ControlFlow::Break;
            };
            if !v.initial.get() {
                Self::next_previews();
                return glib::ControlFlow::Break;
            }
            count += 1;
            if v.loaded.get() && v.main.texture().is_some() {
                ready += 1
            }
            if ready >= 3 || count >= 30 {
                v.initial.set(false);
                if let Some(texture) = v.thumbnail() {
                    v.main.set_fallback(texture.clone());
                    v.event(Event::Preview(texture));
                }
                v.host(|h| unsafe { call!(h, was_hidden, 1) });
                v.main.set_texture(None);
                v.popup.set_texture(None);
                Self::next_previews();
                return glib::ControlFlow::Break;
            }
            if v.pacer.external {
                v.host(|h| unsafe { call!(h, send_external_begin_frame) })
            }
            glib::ControlFlow::Continue
        });
    }
    pub fn lookup(id: u64) -> Option<Self> {
        VIEWS.with_borrow(|m| m.get(&id)?.upgrade().map(View))
    }
    pub fn preview(&self) -> Option<gtk::gdk::Texture> {
        self.0.thumbnail().or_else(|| self.0.main.fallback())
    }
    pub fn paint_unavailable(&self) -> bool {
        !cfg!(deferred_paint) && self.0.failed.get()
    }
    pub fn widget(&self) -> &gtk::Overlay {
        &self.0.widget
    }
    pub fn new(
        url: &str,
        profile: &Profile,
        policy: &Policy,
        direct: bool,
        low: bool,
        emit: impl Fn(Event) + 'static,
    ) -> Option<Self> {
        let (view, info, settings) = Self::allocate(
            profile.1.clone(),
            direct,
            low,
            serde_json::to_string(policy).ok()?,
        );
        view.listen(emit);
        let id = view.id();
        unsafe {
            let extra = cef().cef_dictionary_value_create();
            let policy = Wide::new(&view.0.policy);
            call!(extra, set_string, &Wide::new("policy").raw(), &policy.raw());
            let accepted = cef().cef_browser_host_create_browser(
                &info,
                callbacks::client(id),
                &Wide::new(url).raw(),
                &settings,
                extra,
                profile.0.give(),
            );
            if accepted == 0 {
                VIEWS.with_borrow_mut(|map| map.remove(&id));
                return None;
            }

            LIVE.with(|n| n.set(n.get() + 1));
            runtime::schedule(null_mut(), 0);
        }
        Some(view)
    }
    pub fn listen(&self, emit: impl Fn(Event) + 'static) {
        self.0.emit.replace(Some(Box::new(emit)));
        for e in self.0.queued.take() {
            self.0.event(e)
        }
    }
    fn allocate(
        scope: blocking::Scope,
        direct: bool,
        low: bool,
        policy: String,
    ) -> (Self, cef_window_info_t, cef_browser_settings_t) {
        let id = LAST.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        let widget = gtk::Overlay::builder()
            .hexpand(true)
            .vexpand(true)
            .focusable(true)
            .overflow(gtk::Overflow::Hidden)
            .build();
        let area = gtk::DrawingArea::new();
        widget.set_child(Some(&area));
        let main = glib::Object::new::<PageFrame>();
        let popup = glib::Object::new::<PageFrame>();
        popup.set_halign(gtk::Align::Start);
        popup.set_valign(gtk::Align::Start);
        popup.set_visible(false);
        for pic in [&main, &popup] {
            pic.set_can_target(false);
            widget.add_overlay(pic);
        }
        // Inset the target from the rounded window clip on both sides.
        // Leave pointer events to the underlying link.
        let status = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .valign(gtk::Align::End)
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(10)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(90)
            .can_target(false)
            .visible(false)
            .css_classes(["osd", "link-target"])
            .build();
        widget.add_overlay(&status);
        let initial_rate = frame_rate(low, false, 0);
        let display = widget.display();
        let shared = direct
            && std::env::var("UFLINUX_WEBBROWSER_DMABUF").as_deref() != Ok("0")
            && if cfg!(deferred_paint) {
                display.dmabuf_formats().n_formats() > 0
            } else {
                // The stock SDK cannot switch an existing host back to CPU
                // capture. Only opt in on a compatible Wayland display.
                display.type_().name().contains("Wayland")
                    && std::env::var("GSK_RENDERER").as_deref() != Ok("cairo")
                    && browser_renderer::Format::Bgra.supported(&display)
                    && browser_renderer::Format::Rgba.supported(&display)
            };
        blocking::register(id, scope.clone());
        let state = Rc::new(Inner {
            scope,
            low,
            monitor: glib::SignalGroup::new::<gtk::gdk::Monitor>(),
            frame_rate: Cell::new(initial_rate),
            pacer: pacing::Pacer::new(shared),
            scroll: scroll::Scroll::default(),
            status,
            pending: Cell::new(None),
            download_methods: RefCell::default(),
            id,
            widget,
            main,
            last_size: Cell::new(preview_size(low)),
            initial: Cell::default(),
            loaded: Cell::default(),
            activity: activity::Activity::default(),
            popup,
            browser: Cell::new(null_mut()),
            emit: RefCell::default(),
            queued: RefCell::default(),
            direct,
            policy,
            failed: Cell::new(false),
            #[cfg(not(deferred_paint))]
            capture_layout: Cell::default(),
            shared,
        });
        VIEWS.with_borrow_mut(|map| map.insert(id, Rc::downgrade(&state)));
        input::connect(&state, &area);
        let info = cef_window_info_t {
            size: size_of::<cef_window_info_t>(),
            windowless_rendering_enabled: 1,
            shared_texture_enabled: shared.into(),
            external_begin_frame_enabled: state.pacer.external.into(),
            runtime_style: CEF_RUNTIME_STYLE_ALLOY,
            ..Default::default()
        };
        let settings = cef_browser_settings_t {
            size: size_of::<cef_browser_settings_t>(),
            // Windowless CEF otherwise lets the GTK theme bleed through unstyled pages.
            background_color: 0xff_ff_ff_ff,
            windowless_frame_rate: initial_rate,
            ..Default::default()
        };
        (Self(state), info, settings)
    }
    fn browser(&self, f: impl FnOnce(*mut cef_browser_t)) {
        let b = self.0.browser.get();
        if !b.is_null() {
            self.0.wake();
            f(b)
        }
    }
    /// Read rendered main-frame text. Never evaluate script supplied by a caller.
    pub async fn page_text(&self) -> Option<String> {
        use futures_channel::oneshot;
        thread_local! {
            static READS: RefCell<HashMap<u64,oneshot::Sender<String>>>=RefCell::default();
            static NEXT: Cell<u64>=const {Cell::new(0)};
        }
        unsafe extern "C" fn visit(visitor: *mut cef_string_visitor_t, s: *const cef_string_t) {
            let Some(send) = READS.with(|reads| reads.borrow_mut().remove(&id(visitor))) else {
                return;
            };
            if !s.is_null() && !(*s).str_.is_null() {
                let text = std::slice::from_raw_parts((*s).str_, (*s).length.min(12000));
                let _ = send.send(String::from_utf16_lossy(text));
            }
        }
        let browser = self.0.browser.get();
        if browser.is_null() {
            return None;
        }
        let (send, recv) = oneshot::channel();
        let key = NEXT.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        unsafe {
            let frame = Ref(call!(browser, get_main_frame));
            if frame.0.is_null() {
                return None;
            }
            READS.with(|r| r.borrow_mut().insert(key, send));
            let mut raw: cef_string_visitor_t = std::mem::zeroed();
            raw.visit = Some(visit);
            call!(frame.0, get_text, handler(raw, key));
        }
        self.0.wake();
        let text = glib::future_with_timeout(std::time::Duration::from_secs(5), recv).await;
        READS.with(|reads| reads.borrow_mut().remove(&key));
        text.ok()?.ok()
    }
    pub fn navigate(&self, url: &str) {
        if self.0.browser.get().is_null() {
            self.0.pending.set(Some(url.to_owned()));
            return;
        }
        self.browser(|b| unsafe {
            let f = Ref(call!(b, get_main_frame));
            if !f.0.is_null() {
                call!(f.0, load_url, &Wide::new(url).raw());
            }
        })
    }
    pub fn back(&self) {
        self.browser(|b| unsafe { call!(b, go_back) })
    }
    pub fn forward(&self) {
        self.browser(|b| unsafe { call!(b, go_forward) })
    }
    pub fn reload(&self) {
        self.browser(|b| unsafe { call!(b, reload) })
    }
    pub fn stop(&self) {
        self.browser(|b| unsafe { call!(b, stop_load) })
    }
    pub fn zoom(&self, step: i32) {
        let command = match step.cmp(&0) {
            std::cmp::Ordering::Less => CEF_ZOOM_COMMAND_OUT,
            std::cmp::Ordering::Greater => CEF_ZOOM_COMMAND_IN,
            std::cmp::Ordering::Equal => CEF_ZOOM_COMMAND_RESET,
        };
        self.0.host(|h| unsafe { call!(h, zoom, command) })
    }
    pub fn zoom_percent(&self) -> u32 {
        let mut percent = 100;
        self.0.host(|h| unsafe {
            // Chromium expresses the page scale in logarithmic zoom levels.
            percent = (100. * 1.2_f64.powf(call!(h, get_zoom_level))).round() as u32;
        });
        percent
    }
    pub fn find(&self, text: &str, forward: bool) {
        self.0.host(|h| unsafe {
            if text.is_empty() {
                call!(h, stop_finding, 1)
            } else {
                call!(
                    h,
                    find,
                    &Wide::new(text).raw(),
                    forward.into(),
                    0,
                    // CEF restarts the search when the text changes. Request an
                    // active match even on the first keystroke in windowless mode.
                    1
                );
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{frame_rate, preview_pixels};

    #[test]
    fn previews_follow_fractional_scale_without_upscaling() {
        for (scale, expected) in [
            (1., (400, 250)),
            (1.25, (500, 313)),
            (1.5, (600, 375)),
            (2., (800, 500)),
            (4., (1200, 750)),
        ] {
            assert_eq!(preview_pixels(false, scale, 1920, 1200), expected);
        }
        assert_eq!(preview_pixels(true, 1.5, 1920, 1200), (336, 210));
        assert_eq!(preview_pixels(false, 2., 480, 960), (250, 500));
        assert_eq!(preview_pixels(false, 2., 320, 195), (320, 195));
    }

    #[test]
    fn monitor_refresh_and_memory_limit() {
        for (rate, expected) in [
            (0, 60),
            (-1, 60),
            (59_940, 60),
            (119_880, 120),
            (144_000, 144),
            (24_000, 24),
        ] {
            assert_eq!(frame_rate(false, false, rate), expected);
            assert_eq!(frame_rate(true, false, rate), expected.min(30));
            assert_eq!(frame_rate(true, true, rate), expected);
        }
    }
}

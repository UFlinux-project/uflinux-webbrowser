//! CEF's IO thread may outlive the GTK view. Only immutable engine snapshots,
//! scope data and per-navigation counters cross that boundary.
use super::callbacks::{Browser, Frame, Str};
use super::*;
use browser_adblock::{BUILT_INS, Blocker, Config, host, youtube};
use std::collections::BTreeSet;
use std::sync::{
    Arc, LazyLock, RwLock,
    atomic::{AtomicU64, Ordering},
};

#[derive(Default)]
struct Filters {
    engine: Option<Arc<Blocker>>,
    exceptions: BTreeSet<String>,
    cosmetic: bool,
    easylist: bool,
    enabled: bool,
}

#[derive(Clone, Default)]
pub struct PrivateExceptions(Arc<RwLock<BTreeSet<String>>>);
impl PrivateExceptions {
    pub fn all(&self) -> BTreeSet<String> {
        self.0.read().unwrap().clone()
    }
    pub fn set(&self, hostname: String, except: bool) {
        let mut sites = self.0.write().unwrap();
        if except {
            sites.insert(hostname);
        } else {
            sites.remove(&hostname);
        }
    }
}

#[derive(Clone, Default)]
pub(super) enum Scope {
    #[default]
    Regular,
    Private(PrivateExceptions),
    Disabled,
}
#[derive(Default)]
struct Page {
    scope: Scope,
    hostname: String,
    blocked: Arc<AtomicU64>,
}
impl Page {
    fn active_for(&self, filters: &Filters, hostname: &str) -> bool {
        filters.enabled
            && !filters.exceptions.contains(hostname)
            && match &self.scope {
                Scope::Disabled => false,
                Scope::Private(exceptions) => !exceptions.0.read().unwrap().contains(hostname),
                Scope::Regular => true,
            }
    }
    fn active(&self, filters: &Filters) -> bool {
        self.active_for(filters, &self.hostname)
    }
    fn filter_player(&self, filters: &Filters, destination: &str, main: bool) -> bool {
        // For a navigation the page still names the previous document.
        filters.easylist && self.active_for(filters, destination) && (main || self.active(filters))
    }
}
static PAGES: LazyLock<RwLock<HashMap<u64, Page>>> = LazyLock::new(Default::default);
static FILTERS: LazyLock<RwLock<Filters>> = LazyLock::new(Default::default);

pub fn configure_blocking(config: &Config) {
    let mut f = FILTERS.write().unwrap();
    f.cosmetic = config.cosmetic;
    f.easylist = config.lists.contains(BUILT_INS[0].1);
    f.exceptions = config.exceptions.clone();
    f.enabled = config.enabled;
}
pub fn publish_blocker(engine: Option<Blocker>) {
    let old = std::mem::replace(&mut FILTERS.write().unwrap().engine, engine.map(Arc::new));
    drop(old);
}
pub(super) fn register(id: u64, scope: Scope) {
    PAGES.write().unwrap().insert(
        id,
        Page {
            scope,
            ..Default::default()
        },
    );
}
pub(super) fn remove(id: u64) {
    PAGES.write().unwrap().remove(&id);
}
impl View {
    pub fn blocked_requests(&self) -> u64 {
        PAGES
            .read()
            .unwrap()
            .get(&self.id())
            .map_or(0, |p| p.blocked.load(Ordering::Relaxed))
    }
}
fn current(id: u64, cosmetic: bool) -> Option<(Arc<Blocker>, Arc<AtomicU64>)> {
    let f = FILTERS.read().unwrap();
    if cosmetic && !f.cosmetic {
        return None;
    }
    let pages = PAGES.read().unwrap();
    let page = pages.get(&id)?;
    if !page.active(&f) {
        return None;
    }
    Some((f.engine.clone()?, page.blocked.clone()))
}
pub(super) unsafe fn start(id: u64, frame: Frame) {
    let url = take(call!(frame, get_url));
    if call!(frame, is_main) != 0
        && let Some(page) = PAGES.write().unwrap().get_mut(&id)
    {
        page.hostname = host(&url).unwrap_or_default();
        page.blocked = Arc::default();
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    let Some((engine, _)) = current(id, true) else {
        return;
    };
    let styles = engine.stylesheet(&url);
    if styles.is_empty() {
        return;
    }
    // CEF has no insertCSS API. Use a fixed stylesheet installer. Filter data
    // is a JSON string, never executable code or a list-supplied scriptlet.
    let script = format!(
        "(()=>{{const s=new CSSStyleSheet();s.replaceSync({});document.adoptedStyleSheets.push(s)}})()",
        serde_json::to_string(&styles).unwrap()
    );
    call!(
        frame,
        execute_java_script,
        &Wide::new(&script).raw(),
        &Wide::new("uflinux-styles.js").raw(),
        1
    );
}

fn resource_type(value: cef_resource_type_t) -> Option<&'static str> {
    Some(match value {
        RT_MAIN_FRAME | RT_NAVIGATION_PRELOAD_MAIN_FRAME => return None,
        RT_SUB_FRAME | RT_NAVIGATION_PRELOAD_SUB_FRAME => "subdocument",
        RT_IMAGE | RT_FAVICON => "image",
        RT_SCRIPT | RT_WORKER | RT_SHARED_WORKER | RT_SERVICE_WORKER => "script",
        RT_STYLESHEET => "stylesheet",
        RT_MEDIA => "media",
        RT_FONT_RESOURCE => "font",
        RT_OBJECT | RT_PLUGIN_RESOURCE => "object",
        RT_XHR => "xmlhttprequest",
        RT_PING => "ping",
        _ => "other",
    })
}
pub(super) unsafe extern "C" fn get_resource_request_handler(
    p: *mut cef_request_handler_t,
    b: Browser,
    f: Frame,
    r: *mut cef_request_t,
    _nav: i32,
    download: i32,
    initiator: Str,
    _disable: *mut i32,
) -> *mut cef_resource_request_handler_t {
    let _refs = (Ref(b), Ref(f), Ref(r));
    if download != 0 || r.is_null() {
        return null_mut();
    }
    let ty = call!(r, get_resource_type);
    let document = matches!(ty, RT_MAIN_FRAME | RT_SUB_FRAME);
    let url = take(call!(r, get_url));
    let target = (document || ty == RT_XHR) && youtube::Target::from_url(&url, document).is_some();
    let allowed = || {
        if target {
            handler(
                cef_resource_request_handler_t {
                    get_resource_response_filter: Some(player_response),
                    ..Default::default()
                },
                id(p),
            )
        } else {
            null_mut()
        }
    };
    let Some(kind) = resource_type(ty) else {
        return allowed();
    };
    let Some((engine, count)) = current(id(p), false) else {
        return allowed();
    };
    let mut source = read(initiator);
    if source.is_empty() || source == "null" {
        source = take(call!(r, get_referrer_url));
        if source.is_empty() && !f.is_null() {
            source = take(call!(f, get_url));
        }
    }
    if !engine.blocks(&url, &source, kind, &take(call!(r, get_method))) {
        return allowed();
    }
    count.fetch_add(1, Ordering::Relaxed);
    handler(
        cef_resource_request_handler_t {
            on_before_resource_load: Some(cancel),
            ..Default::default()
        },
        id(p),
    )
}
unsafe extern "C" fn cancel(
    _: *mut cef_resource_request_handler_t,
    b: Browser,
    f: Frame,
    r: *mut cef_request_t,
    c: *mut cef_callback_t,
) -> cef_return_value_t {
    let _refs = (Ref(b), Ref(f), Ref(r), Ref(c));
    RV_CANCEL
}

// CEF invokes this filter on the IO thread after the response headers are
// available. Own the state with the callback so cancellations free it too.
#[repr(C)]
struct PlayerResponse {
    raw: cef_response_filter_t,
    filter: std::sync::Mutex<youtube::Filter>,
}

unsafe extern "C" fn init_filter(_: *mut cef_response_filter_t) -> i32 {
    1
}
unsafe extern "C" fn filter_response(
    p: *mut cef_response_filter_t,
    input: *mut std::ffi::c_void,
    len: usize,
    read: *mut usize,
    output: *mut std::ffi::c_void,
    cap: usize,
    written: *mut usize,
) -> cef_response_filter_status_t {
    *read = 0;
    *written = 0;
    if cap == 0 || output.is_null() || (len != 0 && input.is_null()) {
        return RESPONSE_FILTER_ERROR;
    }
    let input = if len == 0 {
        &[][..]
    } else {
        std::slice::from_raw_parts(input.cast::<u8>(), len)
    };
    let output = std::slice::from_raw_parts_mut(output.cast::<u8>(), cap);
    let mut state = (*p.cast::<PlayerResponse>()).filter.lock().unwrap();
    (*read, *written) = state.process(input, output);
    if state.pending() {
        RESPONSE_FILTER_NEED_MORE_DATA
    } else {
        RESPONSE_FILTER_DONE
    }
}

unsafe extern "C" fn player_response(
    p: *mut cef_resource_request_handler_t,
    b: Browser,
    f: Frame,
    r: *mut cef_request_t,
    response: *mut cef_response_t,
) -> *mut cef_response_filter_t {
    let _refs = (Ref(b), Ref(f), Ref(r), Ref(response));
    if r.is_null() || response.is_null() || call!(response, get_status) != 200 {
        return null_mut();
    }
    let url = take(call!(r, get_url));
    let ty = call!(r, get_resource_type);
    let Some(target) = youtube::Target::from_url(&url, matches!(ty, RT_MAIN_FRAME | RT_SUB_FRAME))
    else {
        return null_mut();
    };
    if !target.accepts(&take(call!(response, get_mime_type))) {
        return null_mut();
    }
    let Some(hostname) = host(&url) else {
        return null_mut();
    };
    {
        let filters = FILTERS.read().unwrap();
        let pages = PAGES.read().unwrap();
        let Some(page) = pages.get(&id(p)) else {
            return null_mut();
        };
        if !page.filter_player(&filters, &hostname, ty == RT_MAIN_FRAME) {
            return null_mut();
        }
    }
    make_player_filter(id(p))
}
unsafe fn make_player_filter(view: u64) -> *mut cef_response_filter_t {
    let response = handler(
        PlayerResponse {
            raw: cef_response_filter_t {
                init_filter: Some(init_filter),
                filter: Some(filter_response),
                ..Default::default()
            },
            filter: Default::default(),
        },
        view,
    )
    .cast::<cef_response_filter_t>();
    // CEF requires the exact C interface size, excluding our trailing state.
    (*response).base.size = size_of::<cef_response_filter_t>();
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn response_filter_abi_and_final_flush() {
        unsafe {
            let filter = Ref(make_player_filter(1));
            assert_eq!((*filter.0).base.size, size_of::<cef_response_filter_t>());
            assert_eq!(call!(filter.0, init_filter), 1);
            let mut input = br#"{"playerAds":[],"videoId":"keep"}"#.to_vec();
            let mut out = [0u8; 1024];
            let (mut read, mut written) = (0, 0);
            let status = call!(
                filter.0,
                filter,
                input.as_mut_ptr().cast(),
                input.len(),
                &mut read,
                out.as_mut_ptr().cast(),
                out.len(),
                &mut written
            );
            assert_eq!(status, RESPONSE_FILTER_NEED_MORE_DATA);
            assert_eq!((read, written), (input.len(), 0));
            let status = call!(
                filter.0,
                filter,
                null_mut(),
                0,
                &mut read,
                out.as_mut_ptr().cast(),
                out.len(),
                &mut written
            );
            assert_eq!(status, RESPONSE_FILTER_DONE);
            assert_eq!(&out[..written], br#"{"_layerAds":[],"videoId":"keep"}"#);
        }
    }
    #[test]
    fn player_scope_follows_destination_and_top_level_exceptions() {
        let mut f = Filters {
            enabled: true,
            easylist: true,
            ..Default::default()
        };
        let mut page = Page {
            hostname: "old.test".into(),
            ..Default::default()
        };
        let yt = "www.youtube.com";
        f.exceptions.insert("old.test".into());
        assert!(page.filter_player(&f, yt, true));
        assert!(!page.filter_player(&f, yt, false));
        page.hostname = yt.into();
        assert!(page.filter_player(&f, yt, false));
        f.exceptions.insert(yt.into());
        assert!(!page.filter_player(&f, yt, true));
        assert!(!page.filter_player(&f, "youtubei.googleapis.com", false));
        f.exceptions.clear();
        let private = PrivateExceptions::default();
        private.set(yt.into(), true);
        page.scope = Scope::Private(private);
        assert!(!page.filter_player(&f, yt, true));
        page.scope = Scope::Disabled;
        assert!(!page.filter_player(&f, yt, true));
        page.scope = Scope::Regular;
        f.easylist = false;
        assert!(!page.filter_player(&f, yt, true));
        f.easylist = true;
        f.enabled = false;
        assert!(!page.filter_player(&f, yt, true));
    }
    #[test]
    fn protection_scope() {
        let mut filters = Filters {
            enabled: true,
            ..Default::default()
        };
        let mut page = Page {
            hostname: "example.org".into(),
            ..Default::default()
        };
        let private = PrivateExceptions::default();
        private.set("example.org".into(), true);
        assert!(page.active(&filters));
        page.scope = Scope::Disabled;
        assert!(!page.active(&filters));
        page.scope = Scope::Private(private);
        assert!(!page.active(&filters));
        page.scope = Scope::Private(Default::default());
        assert!(page.active(&filters));
        filters.exceptions.insert(page.hostname.clone());
        assert!(!page.active(&filters));
        assert_eq!(resource_type(RT_MAIN_FRAME), None);
        assert_eq!(resource_type(RT_SUB_FRAME), Some("subdocument"));
    }
}

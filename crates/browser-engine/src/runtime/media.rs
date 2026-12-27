//! Renderer main thread. Match Blink LocalFrameTokens to CEF frame identifiers.
//! No callbacks, IPC, or global properties are exposed to page JavaScript.
use super::*;
use std::ffi::c_char;

struct Context {
    browser: i32,
    frame: Ref<cef_frame_t>,
    document: browser_media::Document,
}
thread_local! {
    static FRAMES:RefCell<HashMap<String,Context>>=RefCell::default();
}
unsafe fn token(f: *mut cef_frame_t) -> Option<String> {
    take(call!(f, get_identifier))
        .split_once('-')
        .map(|(_, s)| s.to_owned())
}
pub(super) unsafe fn register(browser: i32, f: *mut cef_frame_t) {
    let Some(token) = token(f) else { return };
    call!(f.cast::<cef_base_ref_counted_t>(), add_ref);
    FRAMES.with_borrow_mut(|frames| {
        frames.insert(
            token,
            Context {
                browser,
                frame: Ref(f),
                document: Default::default(),
            },
        )
    });
}
// Detached frames may no longer expose an identifier when a context exits.
pub(super) fn remove_browser(id: i32) {
    FRAMES.with_borrow_mut(|m| m.retain(|_, ctx| ctx.browser != id));
}
pub(super) unsafe extern "C" fn release_context(
    _: *mut cef_render_process_handler_t,
    b: *mut cef_browser_t,
    f: *mut cef_frame_t,
    c: *mut cef_v8_context_t,
) {
    let _refs = (Ref(b), Ref(f), Ref(c));
    if NATIVE_MEDIA && let Some(key) = token(f) {
        FRAMES.with_borrow_mut(|frames| frames.remove(&key));
    }
}

// ABI shared with the pinned Blink patch. 0 means no change. Query returns 1
// for denied types. SDP returns the length of a shorter UTF-8 replacement.
// The caller owns all buffers for the duration of this synchronous call.
#[unsafe(no_mangle)]
unsafe extern "C" fn uflinux_media_v1(
    token: *const c_char,
    origin: *const c_char,
    op: u32,
    bytes: *mut u8,
    len: usize,
    w: u32,
    h: u32,
    element: u64,
    position: f64,
) -> usize {
    if !NATIVE_MEDIA || token.is_null() || origin.is_null() || bytes.is_null() || len > 1024 * 1024
    {
        return 0;
    }
    let (Ok(key), Ok(site), Ok(text)) = (
        CStr::from_ptr(token).to_str(),
        CStr::from_ptr(origin).to_str(),
        std::str::from_utf8(std::slice::from_raw_parts(bytes, len)),
    ) else {
        return 0;
    };
    FRAMES.with_borrow_mut(|frames| {
        let Some(ctx) = frames.get_mut(key) else {
            return 0;
        };
        POLICIES.with_borrow_mut(|policies| {
            let Some((_, Some(tab))) = policies.0.get_mut(&ctx.browser) else {
                return 0;
            };
            if !tab.policy.filtered(site) {
                return 0;
            }
            let doc = &mut ctx.document;
            let retry = match op {
                0 => return usize::from(tab.reject(doc, site, text, w, h)),
                1 => tab.failure(doc, site),
                2 => tab.progress(doc, site, element, position),
                3 => {
                    if let Some(new) = tab.sdp(site, text)
                        && new.len() < len
                    {
                        std::ptr::copy_nonoverlapping(new.as_ptr(), bytes, new.len());
                        return new.len();
                    }
                    return 0;
                }
                _ => return 0,
            };
            if retry && call!(ctx.frame.0, is_main) != 0 {
                let msg = cef().cef_process_message_create(&Wide::new("uf.media.retry").raw());
                call!(ctx.frame.0, send_process_message, PID_BROWSER, msg);
            }
            0
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renderer_abi_respects_frame_scope_and_build() {
        let mut policy = Policy::from_devices(&serde_json::Value::Null);
        policy.sites.insert("https://open.test".to_owned(), 2);
        POLICIES.with_borrow_mut(|m| m.add(35, Some(policy)));
        FRAMES.with_borrow_mut(|m| {
            m.insert(
                "abc".into(),
                Context {
                    browser: 35,
                    frame: Ref(null_mut()),
                    document: Default::default(),
                },
            )
        });
        let query = |key: &CStr, origin: &CStr| {
            let mut input = b"video/mp4;codecs=av01.0.04M.08".to_vec();
            unsafe {
                uflinux_media_v1(
                    key.as_ptr(),
                    origin.as_ptr(),
                    0,
                    input.as_mut_ptr(),
                    input.len(),
                    0,
                    0,
                    0,
                    0.,
                )
            }
        };
        assert_eq!(
            query(c"abc", c"https://test.org"),
            usize::from(NATIVE_MEDIA)
        );
        assert_eq!(query(c"abc", c"https://open.test"), 0);
        assert_eq!(query(c"xyz", c"https://test.org"), 0);
        remove_browser(35);
        assert_eq!(query(c"abc", c"https://test.org"), 0);
        POLICIES.with_borrow_mut(|m| m.remove(35));
    }
}

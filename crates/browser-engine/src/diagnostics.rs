//! Local observers, attached only while the hardware panel is visible.
//! No listening port or persistent logs. Sample only aggregate video counts.
use super::*;
use serde_json::{Value, json};
type Listener = Rc<dyn Fn(Value)>;
thread_local! {
    static SUBSCRIBERS:RefCell<HashMap<u64,Listener>>=RefCell::default();
}
pub struct Inspector {
    id: u64,
    view: View,
    registration: Rc<RefCell<Option<Ref<cef_registration_t>>>>,
    media: bool,
}
impl Drop for Inspector {
    fn drop(&mut self) {
        SUBSCRIBERS.with_borrow_mut(|m| m.remove(&self.id));
        if self.media {
            self.view.0.pacer.measuring.set(false);
            self.view
                .command(json!({"id":103,"method":"Media.disable"}))
        }
        self.registration.take();
    }
}
unsafe extern "C" fn message(
    p: *mut cef_dev_tools_message_observer_t,
    b: *mut cef_browser_t,
    bytes: *const std::ffi::c_void,
    len: usize,
) -> i32 {
    let _b = Ref(b);
    let id = id(p);
    if !bytes.is_null()
        && len < 4 * 1024 * 1024
        && let Ok(value) =
            serde_json::from_slice::<Value>(std::slice::from_raw_parts(bytes.cast(), len))
    {
        glib::idle_add_local_once(move || {
            if let Some(cb) = SUBSCRIBERS.with_borrow(|m| m.get(&id).cloned()) {
                cb(value)
            }
        });
    }
    1
}
impl View {
    pub fn rendering(&self) -> (&'static str, i32) {
        (self.0.pacer.backend(), self.0.frame_rate.get())
    }
    fn command(&self, request: Value) {
        let data = request.to_string();
        self.0.host(|h| unsafe {
            call!(h, send_dev_tools_message, data.as_ptr().cast(), data.len());
        });
    }
    fn register(&self, id: u64) -> Option<Ref<cef_registration_t>> {
        let mut registration = None;
        self.0.host(|h| unsafe {
            let observer = handler(
                cef_dev_tools_message_observer_t {
                    on_dev_tools_message: Some(message),
                    ..Default::default()
                },
                id,
            );
            registration = Some(Ref(call!(h, add_dev_tools_message_observer, observer)));
        });
        registration
    }
    fn observe(&self, media: bool, listener: Listener) -> Inspector {
        let id = LAST.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        SUBSCRIBERS.with_borrow_mut(|m| m.insert(id, listener));
        Inspector {
            id,
            view: self.clone(),
            registration: Rc::new(RefCell::new(self.register(id))),
            media,
        }
    }
    pub fn observe_media(&self, listener: impl Fn(Value) + 'static) -> Inspector {
        self.0.pacer.measuring.set(true);
        self.0.wake();
        let reg = self.observe(true, Rc::new(listener));
        self.command(json!({"id":102,"method":"Media.enable"}));
        reg
    }
}
// Read only the non-sensitive graphics fields from Chromium's own WebUI.
const GPU_INFO: &str = r#"(async () => {
    if (location.href !== 'chrome://gpu/') return null;
    const timeout = ms => new Promise(resolve => setTimeout(() => resolve(null), ms));
    const query = async () => {
        if (!navigator.gpu) return null;
        const adapter = await navigator.gpu.requestAdapter();
        if (!adapter) return null;
        const info = adapter.info;
        return info.description || [info.vendor, info.architecture].filter(Boolean).join(" ") || true;
    };
    const bridge = window.browserBridge;
    if (!bridge) return null;
    if (!bridge.gpuInfo) {
        const ready = new Promise(resolve => bridge.addEventListener('gpuInfoUpdate', resolve, {once:true}));
        await Promise.race([ready, timeout(2000)]);
    }
    const i = bridge.gpuInfo;
    if (!i) return null;
    return {
        basic: i.basicInfo.filter(x => /^(GPU[0-9]+|GL_RENDERER|GL implementation|Driver version|GL_VERSION|Display type)/i.test(x.description)),
        features: i.featureStatus.featureStatus,
        adapter: await Promise.race([query().catch(() => null), timeout(1500)])
    };
})()"#;

pub fn gpu_report(listener: impl Fn(Value) + 'static) -> Option<Inspector> {
    let profile = Profile::isolated(None)?;
    let view = View::new(
        "chrome://gpu/",
        &profile,
        &Policy::default(),
        false,
        false,
        |_| {},
    )?;
    // The host isn't available until OnAfterCreated. Register before issuing
    // the command, and release the registration with this inspection session.
    let inspector = view.observe(
        false,
        Rc::new(move |result| {
            if result["id"] == 101 {
                listener(result["result"]["result"]["value"].clone());
            }
        }),
    );
    let id = inspector.id;
    let subscription = Rc::downgrade(&inspector.registration);
    let weak = Rc::downgrade(&view.0);
    view.listen(move |event| {
        if let Event::Loading(false, _, _) = event
            && let Some(registration) = subscription.upgrade()
            && let Some(inner) = weak.upgrade()
        {
            let view = View(inner);
            if registration.borrow().is_none() {
                registration.replace(view.register(id));
            }
            view.command(json!({
                "id": 101, "method": "Runtime.evaluate",
                "params": {"expression": GPU_INFO, "awaitPromise": true, "returnByValue": true}
            }));
        }
    });
    Some(inspector)
}

impl Inspector {
    pub fn sample_playback(&self) -> Option<(f64, usize)> {
        if !self.media {
            return None;
        }
        self.view
            .command(json!({"id":104,"method":"Runtime.evaluate","params":{
                "expression":r#"(() => {
                let total=0,dropped=0;
                for (const v of document.querySelectorAll('video')) {
                    if (v.paused || v.ended) continue;
                    const q=v.getVideoPlaybackQuality();
                    total+=q.totalVideoFrames;
                    dropped+=q.droppedVideoFrames;
                }
                return [total,dropped];
            })()"#,
                "returnByValue":true,"silent":true,"timeout":100
            }}));
        let (fps, dropped, stamp) = self.view.0.pacer.presented.get()?;
        (glib::monotonic_time() - stamp < 2_500_000).then_some((fps, dropped))
    }
}

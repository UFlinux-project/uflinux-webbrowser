//! Present GTK first. A single hardware request serves navigation and diagnostics.
use super::*;
use serde_json::Value;
use std::{rc::Weak, time::Duration};

type Consumer = Box<dyn FnOnce(Value)>;

#[derive(Default)]
pub(super) struct Startup {
    initialized: Cell<bool>,
    probing: RefCell<Option<gio::Subprocess>>,
    consumers: RefCell<Vec<Consumer>>,
    devices: RefCell<Option<Value>>,
    retries: RefCell<Vec<(Weak<Window>, String)>>,
    scheduled: Cell<bool>,
    settling: Cell<bool>,
    loading: Cell<bool>,
    loaded: Cell<bool>,
}

/// Measure the first GTK paint after the list model receives its results.
pub(super) fn mark_rows(view: &adw::ApplicationWindow, label: &'static str) {
    if std::env::var("UFLINUX_WEBBROWSER_STARTUP_STATS").is_ok_and(|s| s == "1")
        && let Some(clock) = view.frame_clock()
    {
        let slot = Rc::new(Cell::new(None));
        let id = slot.clone();
        slot.set(Some(clock.connect_after_paint(move |clock| {
            clock.disconnect(id.take().unwrap());
            browser_engine::startup_mark(label);
        })));
    }
}

impl Window {
    pub(super) fn on_first_frame(self: &Rc<Self>) {
        if std::env::var("UFLINUX_WEBBROWSER_STARTUP_STATS").is_ok_and(|s| s == "1") {
            let key = gtk::EventControllerKey::new();
            key.set_propagation_phase(gtk::PropagationPhase::Capture);
            let first = Cell::new(true);
            key.connect_key_pressed(move |_, _, _, _| {
                if first.replace(false) {
                    browser_engine::startup_mark("first-key");
                }
                glib::Propagation::Proceed
            });
            self.win.add_controller(key);
        }
        let weak = Rc::downgrade(self);
        self.win.connect_map(move |win| {
            let Some(w) = weak.upgrade().filter(|w| !w.painted.get()) else {
                return;
            };
            browser_engine::startup_mark("map");
            let weak = Rc::downgrade(&w);
            let finish = move || {
                if let Some(w) = weak.upgrade()
                    && !w.painted.replace(true)
                {
                    w.session.initialize();
                    if w.pending() {
                        // Give GTK time to process focus, first input and a follow-up
                        // frame while the library and device probe run concurrently.
                        if !w.session.started.get() && !w.session.startup.settling.replace(true) {
                            let weak = Rc::downgrade(&w.session);
                            glib::timeout_add_local_once(Duration::from_millis(25), move || {
                                if let Some(s) = weak.upgrade() {
                                    s.startup.settling.set(false);
                                    s.schedule_engine();
                                }
                            });
                        }
                        w.session.request_engine();
                    }
                    w.refresh_shortcuts();
                }
            };
            // Some window managers can keep a launched window hidden indefinitely.
            let fallback = glib::timeout_add_local_once(Duration::from_millis(500), finish.clone());
            if let Some(clock) = win.frame_clock() {
                let slot = Rc::new(Cell::new(None));
                let id = slot.clone();
                let timer = Cell::new(Some(fallback));
                let weak = Rc::downgrade(&w);
                slot.set(Some(clock.connect_after_paint(move |clock| {
                    clock.disconnect(id.take().unwrap());
                    if weak.upgrade().is_some_and(|w| !w.painted.get()) {
                        if let Some(timer) = timer.take() {
                            timer.remove();
                        }
                        browser_engine::startup_mark("window-painted");
                        glib::idle_add_local_once(finish.clone());
                    }
                })));
            }
        });
    }
}
impl Session {
    fn initialize(self: &Rc<Self>) {
        if self.startup.initialized.replace(true) {
            return;
        }
        self.watch_inactive_tabs();
        let mut policy = self.policy.borrow_mut();
        policy.mode = self
            .db
            .get("codecs")
            .and_then(|s| s.parse().ok())
            .unwrap_or_default();
        policy.sites = self
            .db
            .get("site-modes")
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        drop(policy);
        if let Err(e) = self.db.recover() {
            eprintln!("Transfer recovery: {e}");
        }
        // A temporary preview must leave the Firefox profiles available for rollback.
        let clean = !cfg!(feature = "preview") && self.db.get("legacy-cleaned").is_none();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                if clean {
                    core::legacy::clean_dedicated(&glib::home_dir(), &glib::user_config_dir());
                }
                let db = Store::bootstrap(&data_root().join("browser.db"))?;
                db.index()
            })
            .await;
            if let Some(s) = weak.upgrade() {
                match result {
                    Ok(Ok(())) if clean => {
                        let _ = s.db.set("legacy-cleaned", "1");
                    }
                    Ok(Err(err)) => eprintln!("Database maintenance: {err}"),
                    _ => {}
                }
                s.load_recent();
            }
        });
    }

    pub(super) fn cancel_probe(&self) {
        if let Some(child) = self.startup.probing.borrow_mut().take() {
            child.force_exit();
        }
    }

    pub(super) fn detect(self: &Rc<Self>, refresh: bool, done: impl FnOnce(Value) + 'static) {
        if !refresh && let Some(devices) = self.startup.devices.borrow().clone() {
            done(devices);
            return;
        }
        self.startup.consumers.borrow_mut().push(Box::new(done));
        if self.startup.probing.borrow().is_some() {
            return;
        }
        let cached = if refresh {
            Value::Null
        } else {
            self.db
                .get("codec-report-v1")
                .and_then(|v| serde_json::from_str(&v).ok())
                .unwrap_or_default()
        };
        let Ok(child) = gio::Subprocess::newv(
            &[browser_media::helper().as_os_str()],
            gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE,
        ) else {
            self.detected(Value::Null);
            return;
        };
        self.startup.probing.replace(Some(child.clone()));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let bytes = glib::Bytes::from_owned(browser_media::request(&cached));
            let result = glib::future_with_timeout(
                Duration::from_secs(2),
                child.communicate_future(Some(&bytes)),
            )
            .await;
            let value = match result {
                Ok(Ok((Some(data), _))) if child.is_successful() => {
                    browser_media::response(&data, cached)
                }
                Err(_) => {
                    child.force_exit();
                    let _ = child.wait_future().await;
                    None
                }
                _ => None,
            };
            if let Some(s) = weak.upgrade() {
                s.startup.probing.take();
                s.detected(value.unwrap_or_default());
            }
        });
    }

    fn detected(self: &Rc<Self>, report: Value) {
        if browser_media::cache_key(&report).is_some() && report["error"].is_null() {
            let data = report.to_string();
            if self.db.get("codec-report-v1").as_ref() != Some(&data) {
                let _ = self.db.set("codec-report-v1", &data);
            }
        }
        if !self.started.get() {
            let hw = Policy::from_devices(&report);
            let mut p = self.policy.borrow_mut();
            p.allow = hw.allow;
            p.limits = hw.limits;
            p.v4l2 = hw.v4l2;
        }
        self.startup.devices.replace(Some(report.clone()));
        let consumers = self.startup.consumers.take();
        for callback in consumers {
            callback(report.clone());
        }
        self.schedule_engine();
    }

    pub(super) fn queue_retry(self: &Rc<Self>, w: &Rc<Window>, url: String) {
        self.startup
            .retries
            .borrow_mut()
            .push((Rc::downgrade(w), url));
        self.request_engine()
    }

    pub(super) fn request_engine(self: &Rc<Self>) {
        if self
            .windows
            .borrow()
            .iter()
            .any(|w| w.mode != Mode::WebView && w.pending())
            || !self.startup.retries.borrow().is_empty()
        {
            self.ensure_filters();
        }
        if !self.startup.loaded.get() && !self.startup.loading.replace(true) {
            let weak = Rc::downgrade(self);
            glib::spawn_future_local(async move {
                browser_engine::startup_mark("library-start");
                let result = gio::spawn_blocking(browser_engine::load_library).await;
                let Some(s) = weak.upgrade() else { return };
                s.startup.loading.set(false);
                if let Ok(Ok(())) = result {
                    browser_engine::startup_mark("library-ready");
                    s.startup.loaded.set(true);
                    s.schedule_engine();
                } else {
                    for w in s.windows.borrow().iter().filter(|w| w.pending()) {
                        w.message(&tr("Could not start the web engine"));
                        w.resume(false);
                    }
                    for (w, _) in s.startup.retries.take() {
                        if let Some(w) = w.upgrade() {
                            w.message(&tr("Could not start the web engine"));
                        }
                    }
                }
            });
        }
        if self.started.get() || self.startup.devices.borrow().is_some() {
            self.schedule_engine();
        } else if self.startup.probing.borrow().is_none() {
            self.detect(false, |_| {});
        }
    }

    pub(super) fn schedule_engine(self: &Rc<Self>) {
        if self.startup.scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(s) = weak.upgrade() else { return };
            s.startup.scheduled.set(false);
            if s.ads.waiting()
                || s.startup.settling.get()
                || !s.startup.loaded.get()
                || s.startup.devices.borrow().is_none()
                || s.confirmed_quit.get()
            {
                return;
            }
            let windows: Vec<_> = s
                .windows
                .borrow()
                .iter()
                .filter(|w| w.painted.get() && w.pending())
                .cloned()
                .collect();
            let retries = s.startup.retries.take();
            if windows.is_empty() && retries.iter().all(|(w, _)| w.upgrade().is_none()) {
                return;
            }
            if !s.started.get() {
                use std::os::unix::fs::DirBuilderExt;
                let path = data_root().join("cef");
                browser_engine::startup_mark("cef-start");
                browser_engine::watch_displays(s.enabled("hdr", true));
                let v4l2 = s.policy.borrow().v4l2;
                s.started.set(
                    std::fs::DirBuilder::new()
                        .recursive(true)
                        .mode(0o700)
                        .create(&path)
                        .is_ok()
                        && browser_engine::start(&path, s.low, v4l2, !s.direct.get()),
                );
                browser_engine::startup_mark("cef-return");
            }
            for w in windows {
                if !s.started.get() {
                    w.message(&tr("Could not start the web engine"));
                }
                w.resume(s.started.get());
            }
            for (w, url) in retries {
                if let Some(w) = w.upgrade() {
                    if s.started.get() {
                        w.retry(&url)
                    } else {
                        w.message(&tr("Could not start the web engine"))
                    }
                }
            }
        });
    }
}

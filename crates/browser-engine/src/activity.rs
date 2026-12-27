use super::*;
use std::collections::HashSet;
#[derive(Default)]
pub(super) struct Activity {
    retried: Cell<bool>,
    history: RefCell<Option<Snapshot>>,
    pub players: RefCell<HashMap<String, bool>>,
    probe: RefCell<Option<Probe>>,
}
struct Probe {
    token: u64,
    pending: HashSet<String>,
    scroll: Option<(i32, i32)>,
}
impl Inner {
    pub(super) fn video(&self) -> bool {
        self.activity.players.borrow().values().any(|video| *video)
    }
    pub(super) fn reset_activity(self: &Rc<Self>) {
        self.activity.probe.take();
        self.activity.players.borrow_mut().clear();
        self.update_frame_rate();
    }
}
type V8 = *mut cef_v8_value_t;
unsafe extern "C" fn notify(
    _: *mut cef_v8_handler_t,
    _: *const cef_string_t,
    object: V8,
    n: usize,
    args: *const V8,
    _: *mut V8,
    _: *mut cef_string_t,
) -> i32 {
    let _object = Ref(object);
    if n != 1 || args.is_null() {
        return 0;
    }
    let arg = Ref(*args);
    let value = take(call!(arg.0, get_string_value));
    if value.len() > 90 {
        return 0;
    }
    let c = Ref(cef().cef_v8_context_get_current_context());
    if c.0.is_null() {
        return 0;
    }
    let f = Ref(call!(c.0, get_frame));
    if f.0.is_null() {
        return 0;
    }
    let msg = cef().cef_process_message_create(&Wide::new(&format!("uf.activity:{value}")).raw());
    call!(f.0, send_process_message, PID_BROWSER, msg);
    1
}
pub(super) unsafe fn install(c: *mut cef_v8_context_t) {
    let (mut out, mut err) = (null_mut(), null_mut());
    let ok = call!(
        c,
        eval,
        &Wide::new(include_str!("activity.js")).raw(),
        &Wide::new("uflinux-activity.js").raw(),
        1,
        &mut out,
        &mut err
    );
    let (_out, _err) = (Ref(out), Ref(err));
    if ok == 0 || out.is_null() || call!(out, is_function) == 0 {
        return;
    }
    let h = handler(
        cef_v8_handler_t {
            execute: Some(notify),
            ..Default::default()
        },
        0,
    );
    let callback = cef().cef_v8_value_create_function(&Wide::new("activity").raw(), h);
    drop(Ref(call!(out, execute_function, null_mut(), 1, &callback)));
}
pub(super) unsafe extern "C" fn receive(
    p: *mut cef_client_t,
    b: *mut cef_browser_t,
    f: *mut cef_frame_t,
    source: u32,
    msg: *mut cef_process_message_t,
) -> i32 {
    let _refs = (Ref(b), Ref(f), Ref(msg));
    if source != PID_RENDERER || f.is_null() {
        return 0;
    }
    let name = take(call!(msg, get_name));
    if NATIVE_MEDIA && name == "uf.media.retry" && call!(f, is_main) != 0 {
        if let Some(view) = View::lookup(id(p))
            && view.0.widget.is_mapped()
            && !view.0.activity.retried.get()
        {
            view.0.host(|host| {
                let entry = Ref(call!(host, get_visible_navigation_entry));
                if !entry.0.is_null()
                    && call!(entry.0, is_valid) != 0
                    && call!(entry.0, has_post_data) == 0
                    && take(call!(entry.0, get_url)) == take(call!(f, get_url))
                {
                    view.0.activity.retried.set(true);
                    view.reload();
                }
            });
        }
        return 1;
    }
    let Some(value) = name.strip_prefix("uf.activity:") else {
        return 0;
    };
    let Some(v) = View::lookup(id(p)) else {
        return 1;
    };
    let fid = take(call!(f, get_identifier));
    let inner = &v.0;
    if matches!(value, "video" | "audio" | "idle") {
        let was = inner.video();
        if value == "idle" {
            inner.activity.players.borrow_mut().remove(&fid);
        } else {
            inner.activity.probe.take();
            inner
                .activity
                .players
                .borrow_mut()
                .insert(fid, value == "video");
        }
        if was != inner.video() {
            inner.update_frame_rate();
            inner.wake();
        }
    } else if let Some(data) = value.strip_prefix("safe:") {
        let mut fields = data.split(':');
        let mut probe = inner.activity.probe.borrow_mut();
        if let Some(q) = probe.as_mut()
            && fields.next().and_then(|s| s.parse().ok()) == Some(q.token)
            && q.pending.remove(&fid)
        {
            if call!(f, is_main) != 0 {
                q.scroll = fields
                    .next()
                    .and_then(|s| s.parse().ok())
                    .zip(fields.next().and_then(|s| s.parse().ok()));
            }
            if q.pending.is_empty()
                && let Some(scroll) = q.scroll
            {
                let token = q.token;
                probe.take();
                inner.event(Event::Idle(token, scroll));
            }
        }
    }
    1
}
unsafe fn script(frame: *mut cef_frame_t, code: &str) {
    call!(
        frame,
        execute_java_script,
        &Wide::new(code).raw(),
        &Wide::new("uflinux-tab.js").raw(),
        1
    );
}
impl View {
    pub fn playing(&self) -> bool {
        !self.0.activity.players.borrow().is_empty()
    }
    pub fn check_idle(&self, token: u64) {
        if self.playing() || !self.0.loaded.get() {
            return;
        }
        self.browser(|b| unsafe {
            let ids = cef().cef_string_list_alloc();
            call!(b, get_frame_identifiers, ids);
            let count = cef().cef_string_list_size(ids);
            let mut frames = Vec::new();
            for index in 0..count.min(128) {
                let mut key = cef_string_t::default();
                if cef().cef_string_list_value(ids, index, &mut key) != 0 {
                    let frame = Ref(call!(b, get_frame_by_identifier, &key));
                    if !frame.0.is_null() {
                        frames.push((read(&key), frame));
                    }
                    cef().cef_string_utf16_clear(&mut key);
                }
            }
            cef().cef_string_list_free(ids);
            if frames.len() != count || count == 0 || count != call!(b, get_frame_count) {
                return;
            }
            self.0.activity.probe.replace(Some(Probe {
                token,
                pending: frames.iter().map(|(key, _)| key.clone()).collect(),
                scroll: None,
            }));
            for (_, frame) in frames {
                script(frame.0, &format!("window.__uflinuxCheckIdle?.({token})"));
            }
        })
    }
    pub fn restore(&self, x: i32, y: i32) {
        self.browser(|b| unsafe {
            let f = Ref(call!(b, get_main_frame));
            if !f.0.is_null() {
                script(f.0, &format!("window.scrollTo({x},{y})"))
            }
        })
    }
    pub fn restore_preview(&self, tex: gtk::gdk::Texture) {
        self.0.main.set_fallback(tex)
    }
}

// Called on the CEF UI thread. A partial visit, a POST or an error document
// cannot be reconstructed by loading URLs, so leave those tabs resident.
#[derive(Default)]
struct Snapshot {
    entries: Vec<String>,
    index: Option<usize>,
    complete: bool,
}
unsafe extern "C" fn visit(
    p: *mut cef_navigation_entry_visitor_t,
    entry: *mut cef_navigation_entry_t,
    current: i32,
    index: i32,
    total: i32,
) -> i32 {
    let _entry = Ref(entry);
    let Some(v) = View::lookup(id(p)) else {
        return 0;
    };
    let mut slot = v.0.activity.history.borrow_mut();
    let Some(snapshot) = slot.as_mut() else {
        return 0;
    };
    if entry.is_null()
        || index as usize != snapshot.entries.len()
        || call!(entry, is_valid) == 0
        || call!(entry, has_post_data) != 0
        || call!(entry, get_http_status_code) >= 400
    {
        return 0;
    }
    if current != 0 {
        snapshot.index = Some(index as usize);
    }
    snapshot.entries.push(take(call!(entry, get_url)));
    snapshot.complete = index + 1 == total;
    1
}
impl View {
    pub fn history(&self) -> Option<(Vec<String>, usize)> {
        self.0.activity.history.replace(Some(Snapshot::default()));
        self.0.host(|host| unsafe {
            let visitor = handler(
                cef_navigation_entry_visitor_t {
                    visit: Some(visit),
                    ..Default::default()
                },
                self.id(),
            );
            call!(host, get_navigation_entries, visitor, 0);
        });
        let snapshot = self.0.activity.history.take()?;
        snapshot
            .complete
            .then_some((snapshot.entries, snapshot.index?))
    }
}

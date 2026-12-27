use super::*;
const MINUTE: i64 = 60_000_000;
const CRITICAL_KIB: u64 = 160 * 1024;
// Include the wider render targets used for high dynamic range previews.
// Budget whole RGBA pixels even when the renderer omits the alpha channel.
fn preview_pixel_bytes(format: gtk::gdk::MemoryFormat) -> usize {
    use gtk::gdk::MemoryFormat::*;
    match format {
        R32g32b32Float | R32g32b32a32Float | R32g32b32a32FloatPremultiplied => 16,
        R16g16b16
        | R16g16b16a16
        | R16g16b16a16Premultiplied
        | R16g16b16Float
        | R16g16b16a16Float
        | R16g16b16a16FloatPremultiplied => 8,
        _ => 4,
    }
}

#[derive(Default)]
pub(crate) struct Pressure {
    monitor: std::cell::OnceCell<gio::MemoryMonitor>,
    trim_scheduled: Cell<bool>,
    early: Cell<u64>,
    warning_until: Cell<i64>,
}
impl Pressure {
    fn take_early(&self, token: u64, idle: i64, critical: impl FnOnce() -> bool) -> bool {
        if idle < MINUTE || token == 0 || self.early.get() != token || !critical() {
            return false;
        }
        self.early.set(0);
        self.warning_until.set(0);
        true
    }
}
pub(super) struct Idle {
    since: Cell<i64>,
    probe: Cell<u64>,
    scroll: RefCell<Option<(String, (i32, i32))>>,
    history: RefCell<History>,
}
// Keep CEF's live history while the tab is loaded. At the boundary, older
// entries are URL-only and are reloaded on demand, never replayed in bulk.
#[derive(Default)]
struct History {
    before: Vec<String>,
    after: Vec<String>,
    boundary: usize,
    crossing: bool,
}
impl History {
    fn merge(&mut self, mut entries: Vec<String>, index: usize) {
        if index > self.boundary {
            self.after.clear();
            self.before
                .extend_from_slice(&entries[self.boundary..index]);
        }
        self.after.extend(entries.drain(index + 1..).rev());
        self.boundary = 0;
        self.crossing = false;
    }
}
impl Idle {
    pub fn new() -> Self {
        Self {
            since: Cell::new(glib::monotonic_time()),
            probe: Cell::new(0),
            scroll: RefCell::default(),
            history: RefCell::default(),
        }
    }
    pub fn reset(&self) {
        self.since.set(glib::monotonic_time());
        self.probe.set(0);
    }
    pub fn loaded(&self, t: &Tab, v: &View, url: &str) {
        if let Some((expected, (x, y))) = self.scroll.take()
            && expected == url
        {
            v.restore(x, y);
        }
        let mut h = self.history.borrow_mut();
        if h.boundary != 0
            && let Some((entries, index)) = v.history()
        {
            if h.crossing {
                h.boundary = index;
            }
            h.boundary = h.boundary.min(index);
            t.back.set(index > h.boundary);
            t.forward.set(index + 1 < entries.len());
        }
        h.crossing = false;
        if t.back.get() && !h.after.is_empty() {
            h.after.clear();
        }
        t.back.set(t.back.get() || !h.before.is_empty());
        t.forward.set(t.forward.get() || !h.after.is_empty());
    }
    pub fn travel(&self, t: &Tab, v: &View, forward: bool) {
        let mut h = self.history.borrow_mut();
        let fallback = || if forward { v.forward() } else { v.back() };
        if h.before.is_empty() && h.after.is_empty() && h.boundary == 0 {
            return fallback();
        }
        let Some((mut entries, index)) = v.history() else {
            return fallback();
        };
        if forward && index + 1 < entries.len() || !forward && index > h.boundary {
            return fallback();
        }
        let url = if forward {
            h.after.pop()
        } else {
            h.before.pop()
        };
        let Some(url) = url else { return };
        if forward {
            h.before.push(entries[index].clone());
        } else {
            h.after.extend(entries.drain(index..).rev());
        }
        h.boundary = index + 1;
        h.crossing = true;
        t.back.set(false);
        t.forward.set(false);
        v.navigate(&url);
    }
}
// A frame that did not affirm safety stays resident. Avoid waking a
// background renderer every timer tick for large forms and long-running calls.
fn due(now: i64, since: i64, probe: u64, delay: i64) -> bool {
    now - since >= delay && (probe == 0 || now - probe as i64 >= MINUTE)
}
fn exempt(uri: &str, sites: &str) -> bool {
    let Some(url) = web_url(uri) else { return true };
    let Some(host) = url.host_str() else {
        return true;
    };
    let host = host.trim_end_matches('.');
    sites
        .split([',', ' '])
        .filter(|s| !s.is_empty())
        .any(|site| {
            let site = site.trim().trim_end_matches('.').to_ascii_lowercase();
            !site.is_empty()
                && (host == site || host.strip_suffix(&site).is_some_and(|s| s.ends_with('.')))
        })
}
impl Session {
    fn delay(&self) -> i64 {
        self.db
            .get("suspend-minutes")
            .and_then(|v| v.parse().ok())
            .filter(|v| matches!(v, 5 | 10 | 15 | 30 | 60))
            .unwrap_or(10)
            * MINUTE
    }
    pub(super) fn schedule_trim(self: &Rc<Self>) {
        if self.pressure.trim_scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(s) = weak.upgrade() {
                s.pressure.trim_scheduled.set(false);
                s.trim_previews(false);
            }
        });
    }
    fn trim_previews(&self, pressure: bool) {
        let mut budget = if pressure {
            0
        } else if self.low {
            12
        } else {
            48
        } * 1024
            * 1024usize;
        if pressure {
            View::cancel_previews();
        }
        let mut tabs = Vec::new();
        for w in self.windows.borrow().iter() {
            tabs.extend(
                w.pages
                    .borrow()
                    .values()
                    .filter(|t| !t.page.is_selected())
                    .cloned(),
            );
        }
        // Keep the most recently viewed previews and count shared textures once.
        tabs.sort_by_key(|t| std::cmp::Reverse(t.idle.since.get()));
        let mut seen = std::collections::HashSet::new();
        for t in tabs {
            let view = t.view.borrow();
            let textures = [
                t.snapshot.paintable().and_downcast::<gtk::gdk::Texture>(),
                view.as_ref().and_then(View::cached_preview),
            ];
            let mut cost = 0usize;
            for tex in textures.iter().flatten() {
                if seen.insert(tex.as_ptr()) {
                    cost += tex.width() as usize
                        * tex.height() as usize
                        * preview_pixel_bytes(tex.format());
                }
            }
            if cost <= budget && !pressure {
                budget -= cost;
                continue;
            }
            for tex in textures.iter().flatten() {
                seen.remove(&tex.as_ptr());
            }
            if let Some(v) = view.as_ref() {
                v.clear_preview();
            }
            if textures.iter().any(Option::is_some) {
                t.snapshot.set_visible(false);
                t.snapshot.set_paintable(None::<&gtk::gdk::Texture>);
                t.page.invalidate_thumbnail();
            }
        }
    }
    fn critical(&self) -> bool {
        self.pressure.warning_until.get() > glib::monotonic_time()
            || core::available_kib().is_some_and(|k| k < CRITICAL_KIB)
    }
    fn sweep(&self, critical: bool) {
        if !self.started.get() {
            return;
        }
        if critical {
            self.trim_previews(true);
        }
        if !self.enabled("suspend", true) {
            return;
        }
        let now = glib::monotonic_time();
        let delay = if critical { MINUTE } else { self.delay() };
        let mut candidates = Vec::new();
        for w in self.windows.borrow().iter().filter(|w| !w.mode.minimal()) {
            for t in w.pages.borrow().values() {
                if t.page.is_selected()
                    || t.view.borrow().is_none()
                    || !due(now, t.idle.since.get(), t.idle.probe.get(), delay)
                {
                    continue;
                }
                if let Some(v) = w.candidate(t) {
                    candidates.push((t.clone(), v));
                } else {
                    t.idle.reset()
                }
            }
        }
        candidates.sort_by_key(|(t, _)| t.idle.since.get());
        // A fresh pressure measurement is required before reclaiming another tab.
        for (t, v) in candidates.into_iter().take(if critical { 1 } else { 2 }) {
            if critical {
                self.pressure.early.set(now as u64);
            }
            t.idle.probe.set(now as u64);
            v.check_idle(now as u64);
        }
    }
    pub(crate) fn watch_inactive_tabs(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let monitor = gio::MemoryMonitor::dup_default();
        monitor.connect_low_memory_warning(move |_, level| {
            if let Some(s) = weak.upgrade() {
                let critical = level == gio::MemoryMonitorWarningLevel::Critical;
                s.pressure.warning_until.set(if critical {
                    glib::monotonic_time() + 5_000_000
                } else {
                    0
                });
                if critical {
                    s.sweep(true)
                } else {
                    s.trim_previews(true)
                }
            }
        });
        let _ = self.pressure.monitor.set(monitor);
        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local(10, move || {
            let Some(s) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if s.started.get() {
                s.sweep(s.critical());
            }
            glib::ControlFlow::Continue
        });
    }
}
impl Window {
    fn candidate(&self, t: &Tab) -> Option<View> {
        let v = t.view.borrow().clone()?;
        if self.closing.get()
            || self.win.visible_dialog().is_some()
            || t.page.is_selected()
            || t.page.is_loading()
            || t.page.is_pinned()
            || t.connection.borrow().error
            || v.playing()
            || self.session.downloads.uses(v.id())
            || exempt(
                &t.entry.borrow().uri,
                &self
                    .session
                    .db
                    .get("suspend-exceptions")
                    .unwrap_or_default(),
            )
        {
            return None;
        }
        Some(v)
    }
    pub(super) fn suspend(&self, t: &Tab, token: u64, scroll: (i32, i32)) {
        if token == 0
            || token != t.idle.probe.get()
            || !self.session.enabled("suspend", true)
            || t.page.is_selected()
        {
            return;
        }
        let idle = glib::monotonic_time() - t.idle.since.get();
        if idle < self.session.delay()
            && !self
                .session
                .pressure
                .take_early(token, idle, || self.session.critical())
        {
            return;
        }
        t.idle.reset();
        let Some(v) = self.candidate(t) else { return };
        let Some((entries, index)) = v.history() else {
            return;
        };
        let url = t.entry.borrow().uri.clone();
        if entries[index] != url || entries.iter().any(|u| web_url(u).is_none()) {
            return;
        }
        t.idle.history.borrow_mut().merge(entries, index);
        t.idle.scroll.replace(Some((url, scroll)));
        t.view.take();
        t.container.remove(v.widget());
        t.page
            .set_indicator_icon(Some(&gio::ThemedIcon::new("media-playback-pause-symbolic")));
        t.page.set_indicator_tooltip(&tr("Suspended"));
        t.page.invalidate_thumbnail();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_budget_accounts_for_float_targets() {
        use gtk::gdk::MemoryFormat::*;
        assert_eq!(preview_pixel_bytes(B8g8r8a8Premultiplied), 4);
        assert_eq!(preview_pixel_bytes(R16g16b16a16FloatPremultiplied), 8);
        assert_eq!(preview_pixel_bytes(R32g32b32a32Float), 16);
    }

    #[test]
    fn only_a_current_critical_probe_allows_early_release() {
        let pressure = Pressure::default();
        pressure.early.set(42);
        assert!(!pressure.take_early(42, MINUTE - 1, || true));
        assert!(!pressure.take_early(43, MINUTE, || true));
        assert!(!pressure.take_early(42, MINUTE, || false));
        assert!(pressure.take_early(42, MINUTE, || true));
        assert!(!pressure.take_early(42, MINUTE, || true));
    }
    #[test]
    fn ten_minutes_and_probe_backoff() {
        assert!(!due(11 * MINUTE - 1, MINUTE, 0, 10 * MINUTE));
        assert!(due(11 * MINUTE, MINUTE, 0, 10 * MINUTE));
        assert!(!due(
            11 * MINUTE + 100,
            MINUTE,
            (11 * MINUTE) as u64,
            10 * MINUTE
        ));
        assert!(due(12 * MINUTE, MINUTE, (11 * MINUTE) as u64, 10 * MINUTE));
    }
    #[test]
    fn domains() {
        assert!(exempt("https://foo.example.org/", "local, EXAMPLE.org"));
        assert!(!exempt("https://notexample.org/", "example.org"));
        assert!(exempt("data:,x", ""));
    }
    #[test]
    fn retain_history_across_unloads() {
        let mut h = History::default();
        h.merge(vec!["a".into(), "b".into(), "c".into()], 1);
        h.merge(vec!["b".into()], 0);
        assert_eq!(h.before, ["a"]);
        assert_eq!(h.after, ["c"]);
        h.merge(vec!["b".into(), "d".into()], 1);
        assert!(h.after.is_empty());
        assert_eq!(h.before, ["a", "b"]);
    }
}

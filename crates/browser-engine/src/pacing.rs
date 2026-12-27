//! GTK owns presentation. By default Chromium schedules its own DMA-BUF
//! captures. For the external scheduler, a BeginFrame without damage has
//! no paint callback, so never wait for paint to request the next frame.
use super::*;
use gtk::gdk;
use std::time::Duration;

const BOOST_US: i64 = 750_000;
const ACTIVE_US: i64 = 200_000;
const PROBE_MS: u64 = 100;
// Allow one millisecond of main-loop jitter plus a small scheduling margin.
// For very fast displays limit this to a fifth of the frame interval.
fn early_us(period: i64) -> i64 {
    1_250.min(period / 5)
}

// The monitor API rounds to integer FPS for CEF. Recover the exact interval
// (e.g. 59.94 Hz) from GDK when available. VRR gaps and missed presentations
// must not permanently lower the ceiling or defeat the memory cap.
fn period_us(rate: i32, refresh: i64) -> i64 {
    let nominal = 1_000_000 / i64::from(rate);
    if refresh.abs_diff(nominal) <= (nominal / 100) as u64 {
        refresh
    } else {
        nominal
    }
}

#[derive(Default)]
struct Cadence {
    previous: Option<i64>,
    next_us: i64,
}

impl Cadence {
    fn due(&mut self, counter: i64, time: i64, period: i64) -> bool {
        if self.previous.replace(counter) == Some(counter) {
            return false;
        }
        if time + early_us(period) < self.next_us {
            return false;
        }
        // Keep the fractional remainder on e.g. 144 Hz -> 60 fps. Never try
        // to make up for a long stall by sending a burst of missed frames.
        self.next_us = if time >= self.next_us + period {
            time + period
        } else {
            self.next_us + period
        };
        true
    }
}

// Evaluate only sustained motion. Idle gaps, video cadence and a single
// expensive frame do not establish that the device is overloaded.
#[derive(Default)]
struct Budget {
    cap: i32,
    until: i64,
    samples: u32,
    missed: u32,
    previous: i64,
}
impl Budget {
    fn sample(&mut self, now: i64, period: i64, rate: i32, cost: i64) -> bool {
        let previous = std::mem::replace(&mut self.previous, now);
        let delta = now - previous;
        if previous == 0 || delta > period * 4 || delta <= 0 {
            self.samples = 0;
            self.missed = 0;
            return false;
        }
        self.samples += 1;
        // A 60 Hz producer on a 120 Hz screen can deliver perfectly evenly.
        // Require transfer pressure as well as late frames before capping.
        if cost >= period || (cost * 2 >= period && delta * 2 > period * 3) {
            self.missed += 1;
        }
        if self.samples < 24 {
            return false;
        }
        let overloaded = self.missed >= 8;
        self.samples = 0;
        self.missed = 0;
        if overloaded && rate > 30 {
            self.cap = if rate > 60 { 60 } else { 30 };
            self.until = now + 2_000_000;
            return true;
        }
        false
    }
    fn expire(&mut self, now: i64) -> bool {
        if self.cap == 0 || now < self.until {
            return false;
        }
        *self = Self::default();
        true
    }
}

pub(super) struct Pacer {
    budget: RefCell<Budget>,
    transfer_us: Cell<i64>,
    pub external: bool,
    pub visible: Cell<bool>,
    tick: Cell<Option<gtk::TickCallbackId>>,
    probe: Cell<Option<glib::SourceId>>,
    awaiting_frame: RefCell<Option<glib::SourceId>>,
    pending: Cell<Option<glib::SourceId>>,
    active_until: Cell<i64>,
    boost_until: Cell<i64>,
    scroll_until: Cell<i64>,
    cadence: RefCell<Cadence>,
    demand: Cell<Option<bool>>,
    #[cfg(deferred_paint)]
    sources: RefCell<std::collections::HashSet<u64>>,
    feedback: RefCell<Feedback>,
    report: bool,
    pub measuring: Cell<bool>,
    pub presented: Cell<Option<(f64, usize, i64)>>,
}

// GTK ticks depend on surface commits. In a video-only scene those ticks can
// arrive several refreshes apart, starving Chromium of BeginFrames even when
// the decoder is keeping up. Its compositor clock can run independently.
fn external_frames(shared: bool, requested: Option<&str>) -> bool {
    match requested {
        Some("internal") => false,
        Some("gtk") => true,
        _ => !shared,
    }
}

impl Pacer {
    pub fn new(shared: bool) -> Self {
        let requested = std::env::var("UFLINUX_WEBBROWSER_FRAME_PACING").ok();
        Self {
            budget: Default::default(),
            transfer_us: Cell::default(),
            external: external_frames(shared, requested.as_deref()),
            visible: Cell::new(false),
            tick: Cell::default(),
            probe: Cell::default(),
            awaiting_frame: RefCell::default(),
            pending: Cell::default(),
            active_until: Cell::default(),
            boost_until: Cell::default(),
            scroll_until: Cell::default(),
            cadence: RefCell::default(),
            demand: Cell::default(),
            #[cfg(deferred_paint)]
            sources: RefCell::default(),
            feedback: RefCell::default(),
            measuring: Cell::default(),
            presented: Cell::default(),
            report: std::env::var("UFLINUX_WEBBROWSER_FRAME_STATS").as_deref() == Ok("1"),
        }
    }

    fn cancel_probe(&self) {
        if let Some(id) = self.probe.take() {
            id.remove();
        }
    }

    fn cancel_frame_timeout(&self) {
        if let Some(id) = self.awaiting_frame.take() {
            id.remove();
        }
    }

    pub fn stop(&self) {
        self.cancel_frame_timeout();
        self.cancel_probe();
        if let Some(id) = self.tick.take() {
            id.remove();
        }
        self.boost_until.set(0);
        self.active_until.set(0);
        self.reset();
    }

    pub fn reset(&self) {
        if let Some(id) = self.pending.take() {
            id.remove();
        }
        self.scroll_until.set(0);
        self.cadence.take();
        self.presented.take();
        let backend = self.feedback.take().backend;
        self.feedback.borrow_mut().backend = backend;
    }

    pub(super) fn backend(&self) -> &'static str {
        self.feedback.borrow().backend
    }
    fn needs_ticks(&self) -> bool {
        self.external || self.report || self.measuring.get() || self.boosted()
    }

    pub(super) fn limit(&self, rate: i32) -> i32 {
        let cap = self.budget.borrow().cap;
        if cap > 0 { rate.min(cap) } else { rate }
    }
    pub fn boosted(&self) -> bool {
        self.boost_until.get() > glib::monotonic_time()
    }
}

impl Drop for Pacer {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Inner {
    pub(super) fn check_first_frame(self: &Rc<Self>) {
        // Some stock SDK/driver combinations advertise DMA-BUF support but
        // never call either paint hook. Start counting only after load.
        if !cfg!(deferred_paint)
            && self.shared
            && self.loaded.get()
            && self.main.texture().is_none()
        {
            self.await_frame();
        }
    }

    pub(super) fn await_frame(self: &Rc<Self>) {
        let timer = &self.pacer.awaiting_frame;
        if !self.pacer.visible.get() || self.failed.get() || timer.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        *timer.borrow_mut() = Some(glib::timeout_add_local_once(
            Duration::from_secs(5),
            move || {
                if let Some(v) = weak.upgrade() {
                    v.pacer.awaiting_frame.take();
                    eprintln!("uflinux-frames view={} first frame timeout", v.id);
                    v.reject_shared_frame();
                }
            },
        ));
    }

    pub(super) fn sync_visibility(self: &Rc<Self>) {
        use gdk::ToplevelState as State;
        let visible = self.widget.is_mapped()
            && self.surface().is_some_and(|s| {
                s.dynamic_cast_ref::<gdk::Toplevel>()
                    .is_none_or(|t| !t.state().intersects(State::MINIMIZED | State::SUSPENDED))
            });
        if visible {
            self.initial.set(false);
        }
        if self.pacer.visible.replace(visible) != visible {
            self.host(|h| unsafe {
                call!(h, was_hidden, (!visible).into());
                if visible && (self.main.fallback().is_some() || self.pacer.backend().is_empty()) {
                    call!(h, invalidate, PET_VIEW);
                }
            });
        }
        if visible {
            self.refresh_screen();
            self.check_first_frame();
        } else {
            self.status.set_visible(false);
            if let Some(texture) = self.thumbnail() {
                self.main.set_fallback(texture);
            }
            self.pacer.stop();
            for frame in [&self.main, &self.popup] {
                frame.set_texture(None);
            }
        }
    }

    fn probe_after(self: &Rc<Self>, delay: Duration) {
        self.pacer.cancel_probe();
        let weak = Rc::downgrade(self);
        self.pacer
            .probe
            .set(Some(glib::timeout_add_local_once(delay, move || {
                if let Some(v) = weak.upgrade() {
                    v.pacer.probe.take();
                    if v.pacer.visible.get() {
                        v.ensure_tick();
                    }
                }
            })));
    }

    pub(super) fn scroll_input(self: &Rc<Self>) {
        let now = glib::monotonic_time();
        self.boost(now);
        // Keep the tail of Chromium's wheel animation smooth without
        // sustaining a GTK tick callback or a timer after input stops.
        self.pacer.scroll_until.set(now + ACTIVE_US);
        // After a quiet spell, waiting for the first GTK animation tick adds
        // a refresh of latency. Spend the next slot immediately after forwarding
        // the wheel event and let the resulting paint restart normal ticking.
        if now > self.pacer.active_until.get()
            && self.pacer.external
            && self.pacer.visible.get()
            && !self.browser.get().is_null()
            && let Some(clock) = self.widget.frame_clock()
        {
            self.pacer.active_until.set(now + ACTIVE_US);
            let period = period_us(self.frame_rate.get(), self.pacer.feedback.borrow().refresh);
            self.issue(clock.frame_counter() + 1, now, period);
            // No paint is guaranteed, e.g. at the bottom of the document.
            self.probe_after(Duration::from_micros(period as u64));
        } else {
            self.wake();
        }
    }

    fn boost(&self, now: i64) {
        if self.low
            && self.pacer.visible.get()
            && self.pacer.boost_until.replace(now + BOOST_US) <= now
        {
            self.update_frame_rate();
        }
    }

    pub(super) fn interact(self: &Rc<Self>) {
        self.boost(glib::monotonic_time());
        self.wake();
    }

    pub(super) fn wake(self: &Rc<Self>) {
        if self.browser.get().is_null() || !self.pacer.visible.get() {
            return;
        }
        self.pacer
            .active_until
            .set(glib::monotonic_time() + ACTIVE_US);
        self.ensure_tick();
    }

    pub(super) fn present_texture(&self, kind: u32, texture: gdk::Texture) {
        if kind == PET_VIEW
            && !self.low
            && !self.pacer.external
            && self.pacer.scroll_until.get() > glib::monotonic_time()
            && !self.video()
        {
            self.main
                .set_scroll_texture(texture, 1_000_000 / i64::from(self.frame_rate.get().max(1)));
        } else {
            self.picture(kind).set_texture(Some(texture));
        }
    }

    pub(super) fn paint_cost(&self, start: i64, bytes: usize) {
        let p = &self.pacer;
        let elapsed = glib::monotonic_time() - start;
        p.transfer_us.set(elapsed);
        if p.report {
            let mut stats = p.feedback.borrow_mut();
            stats.copy_us += elapsed;
            stats.copied += bytes as u64;
            stats.paints += 1;
        }
    }

    pub(super) fn painted(self: &Rc<Self>, kind: u32, backend: &'static str) {
        if kind == PET_VIEW {
            static FIRST: std::sync::Once = std::sync::Once::new();
            if self.pacer.visible.get() {
                FIRST.call_once(|| startup_mark("web-paint"));
            }
            self.pacer.cancel_frame_timeout();
            self.pacer.feedback.borrow_mut().backend = backend;
            let now = glib::monotonic_time();
            if (self.low || backend == "bgra")
                && self.pacer.scroll_until.get() > now
                && !self.video()
            {
                let rate = self.frame_rate.get().max(1);
                let period = 1_000_000 / i64::from(rate);
                let changed = self.pacer.budget.borrow_mut().sample(
                    now,
                    period,
                    rate,
                    self.pacer.transfer_us.take(),
                );
                if changed {
                    self.update_frame_rate();
                }
            }
        }
        self.wake();
    }

    #[cfg(deferred_paint)]
    pub(super) fn demand(self: &Rc<Self>, source: u64, needed: bool) {
        // A popup can finish animating while its parent still needs frames.
        let mut sources = self.pacer.sources.borrow_mut();
        if needed {
            sources.insert(source);
        } else {
            sources.remove(&source);
        }
        self.pacer.demand.set(Some(!sources.is_empty()));
        drop(sources);
        if needed {
            self.wake();
        }
    }

    fn ensure_tick(self: &Rc<Self>) {
        let p = &self.pacer;
        if !p.needs_ticks() {
            return;
        }
        p.cancel_probe();
        // Keep exactly one tick callback for this view, even on rapid input.
        if let Some(id) = p.tick.take() {
            p.tick.set(Some(id));
            return;
        }
        let weak = Rc::downgrade(self);
        p.tick
            .set(Some(self.widget.add_tick_callback(move |_, clock| {
                let Some(v) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if v.tick(clock) {
                    glib::ControlFlow::Continue
                } else {
                    v.pacer.tick.take();
                    glib::ControlFlow::Break
                }
            })));
    }

    fn issue(&self, counter: i64, now: i64, period: i64) {
        if self.pacer.visible.get() && self.pacer.cadence.borrow_mut().due(counter, now, period) {
            // CEF coalesces overlapping requests until the compositor ACK.
            // One call also advances the browser's popup.
            self.host(|h| unsafe { call!(h, send_external_begin_frame) });
        }
    }

    fn schedule_frame(&self, counter: i64, now: i64, period: i64) {
        let p = &self.pacer;
        let when = p.cadence.borrow().next_us;
        if now + early_us(period) >= when {
            if let Some(id) = p.pending.take() {
                id.remove();
            }
            self.issue(counter, now, period);
            return;
        }
        // GTK can tick twice for one refresh, e.g. after a late submission.
        // Defer this tick to the next slot rather than either double-rendering
        // or wasting a refresh. This is a one-shot, never a free-running clock.
        if let Some(id) = p.pending.take() {
            p.pending.set(Some(id));
            return;
        }
        let id = self.id;
        let timer = glib::timeout_source_new_ns(
            ((when - now) * 1000) as u64,
            Some("CEF frame"),
            glib::Priority::DEFAULT,
            move || {
                let view = VIEWS.with_borrow(|views| views.get(&id)?.upgrade());
                if let Some(v) = view {
                    v.pacer.pending.take();
                    v.issue(counter, glib::monotonic_time(), period);
                }
                glib::ControlFlow::Break
            },
        );
        p.pending.set(Some(timer.attach(None)));
    }

    fn tick(self: &Rc<Self>, clock: &gdk::FrameClock) -> bool {
        let p = &self.pacer;
        if !p.visible.get() || self.browser.get().is_null() {
            return false;
        }
        let now = glib::monotonic_time();
        let expire = p.budget.borrow_mut().expire(now);
        if expire {
            self.update_frame_rate();
        }
        if p.boost_until.get() != 0 && now >= p.boost_until.get() {
            p.boost_until.set(0);
            self.update_frame_rate();
        }
        // An inspector may have closed or the low-memory boost just expired.
        // Leave no GTK animation callback running just to drive an internal view.
        if !p.needs_ticks() {
            return false;
        }
        let refresh = p.feedback.borrow_mut().sample(self, clock);
        if p.external {
            self.schedule_frame(
                clock.frame_counter(),
                now,
                period_us(self.frame_rate.get(), refresh),
            );
        }
        if self.video() || now < p.active_until.get() || p.boosted() || p.demand.get() == Some(true)
        {
            return true;
        }
        if p.external && p.demand.get().is_none() {
            // Stock CEF has no demand signal. Probe visible idle pages to wake
            // delayed animations, video and timer-driven DOM changes.
            self.probe_after(Duration::from_millis(PROBE_MS));
        }
        false
    }
}

#[derive(Default)]
struct Feedback {
    refresh: i64,
    next: Option<i64>,
    last_us: i64,
    intervals: Vec<i64>,
    discarded: usize,
    copied: u64,
    paints: u64,
    copy_us: i64,
    backend: &'static str,
}

impl Feedback {
    fn sample(&mut self, v: &Inner, clock: &gdk::FrameClock) -> i64 {
        // Presentation feedback arrives asynchronously and may never arrive
        // on some backends. Only count actual, completed presentations.
        let measuring = v.pacer.report || v.pacer.measuring.get();
        let end = clock.frame_counter();
        let start = self.next.unwrap_or(end).max(clock.history_start());
        for i in start..end {
            let Some(t) = clock.timings(i) else { continue };
            if !t.is_complete() {
                break;
            }
            self.next = Some(i + 1);
            match t.result() {
                gdk::FrameResult::Discarded if measuring => self.discarded += 1,
                gdk::FrameResult::Presented if t.presentation_time() > 0 => {
                    self.refresh = t.refresh_interval();
                    if !measuring {
                        continue;
                    }
                    let time = t.presentation_time();
                    let delta = time - self.last_us;
                    self.last_us = time;
                    if delta > 0 && delta <= ACTIVE_US {
                        self.intervals.push(delta)
                    }
                }
                _ => {}
            }
        }
        self.next.get_or_insert(end);
        let count = self.intervals.len();
        if count >= v.frame_rate.get().max(1) as usize {
            let fps = 1e6 * count as f64 / self.intervals.iter().sum::<i64>() as f64;
            v.pacer
                .presented
                .set(Some((fps, self.discarded, glib::monotonic_time())));
            if v.pacer.report {
                self.intervals.sort_unstable();
                let ms = |q| self.intervals[(count * q) / 100usize] as f64 / 1000.;
                eprintln!(
                    "uflinux-frames view={} scheduler={} backend={} target={}fps presented={fps:.1}fps p50={:.2}ms p95={:.2}ms p99={:.2}ms discarded={} transfer_bytes={} callback_us={} paints={}",
                    v.id,
                    if v.pacer.external { "gtk" } else { "internal" },
                    self.backend,
                    v.frame_rate.get(),
                    ms(50),
                    ms(95),
                    ms(99),
                    self.discarded,
                    self.copied,
                    self.copy_us,
                    self.paints
                );
            }
            self.intervals.clear();
            self.discarded = 0;
            self.copied = 0;
            self.paints = 0;
            self.copy_us = 0;
        }
        self.refresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_content_alone_does_not_reduce_the_cap() {
        let mut budget = Budget::default();
        for n in 1..100 {
            assert!(!budget.sample(n * 16666, 8333, 120, 100));
        }
        assert_eq!(budget.cap, 0);
    }
    #[test]
    fn backoff_requires_sustained_misses_and_recovers() {
        let mut budget = Budget::default();
        for n in 1..=24 {
            assert!(!budget.sample(n * 16666, 8333, 120, 6000));
        }
        assert!(budget.sample(25 * 16666, 8333, 120, 6000));
        assert_eq!(budget.cap, 60);
        assert!(!budget.expire(1_000_000));
        assert!(budget.expire(2_500_000));
        assert_eq!(budget.cap, 0);
    }
    #[test]
    fn accelerated_frames_do_not_depend_on_gtk_ticks() {
        assert!(!external_frames(true, None));
        assert!(external_frames(false, None));
        for shared in [true, false] {
            assert!(external_frames(shared, Some("gtk")));
            assert!(!external_frames(shared, Some("internal")));
            assert_eq!(external_frames(shared, Some("auto")), !shared);
        }
    }

    #[test]
    fn feedback_tracks_fractional_rates_and_respects_caps() {
        assert_eq!(period_us(60, 16_683), 16_683);
        assert_eq!(period_us(120, 0), 8_333);
        assert_eq!(period_us(30, 8_333), 33_333);
        assert_eq!(period_us(144, 16_667), 6_944);
    }

    #[test]
    fn jitter_does_not_shift_the_next_deadline() {
        let mut c = Cadence::default();
        assert!(c.due(0, 100_000, 8333));
        assert!(c.due(1, 107_400, 8333));
        assert_eq!(c.next_us, 116_666);
        assert!(!c.due(2, 110_000, 8333));
        assert_eq!(early_us(2500), 500);
    }

    #[test]
    fn one_per_tick_even_with_irregular_intervals() {
        let mut c = Cadence::default();
        for (i, t) in [0, 8000, 16000, 33800, 41000, 150000]
            .into_iter()
            .enumerate()
        {
            assert!(c.due(i as i64, t, 6944));
            assert!(!c.due(i as i64, t, 6944));
        }
    }
    #[test]
    fn fractional_divisor_and_stall() {
        for display in [60, 120, 144, 165] {
            for rate in [30, 60] {
                let mut c = Cadence::default();
                let n = (0..display)
                    .filter(|i| c.due(*i, i * 1_000_000 / display, 1_000_000 / rate))
                    .count();
                assert_eq!(n, rate as usize);
                assert!(c.due(display, 4_000_000, 1_000_000 / rate));
                assert!(!c.due(display + 1, 4_001_000, 1_000_000 / rate));
            }
        }
    }
}

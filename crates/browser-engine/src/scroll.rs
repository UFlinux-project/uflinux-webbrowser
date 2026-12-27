//! Keep wheel animation, scroll targeting and inertia in Chromium.
use super::*;
use gtk::gdk::{self, ModifierType as M};
use input::flags;

type Wheel = cef_wheel_input_event_t;
type Delta = (f64, f64);

#[derive(Default)]
pub(super) struct Scroll {
    direction: Cell<Delta>,
    contact: Cell<Option<(Wheel, u32)>>,
    pending: Cell<Option<glib::SourceId>>,
    fling: Cell<Option<Wheel>>,
}

impl Drop for Scroll {
    fn drop(&mut self) {
        if let Some(timer) = self.pending.take() {
            timer.remove();
        }
    }
}

// Preserve subpixel trackpad motion. Wheel ticks are discrete input, which
// Chromium animates itself, while touchpad deltas follow the fingers directly.
fn wheel((x, y): (f64, f64), state: M, (dx, dy): (f64, f64), surface: bool, active: bool) -> Wheel {
    const PIXELS_PER_TICK: f32 = 120.;
    let factor = if surface { -1. } else { -PIXELS_PER_TICK };
    let (delta_x, delta_y) = (dx as f32 * factor, dy as f32 * factor);
    Wheel {
        size: size_of::<Wheel>(),
        modifiers: flags(state),
        x: x as f32,
        y: y as f32,
        // Wayland has no global pointer coordinates. Use the same origin
        // as the windowless screen returned by GetScreenInfo.
        screen_x: x as f32,
        screen_y: y as f32,
        delta_x,
        delta_y,
        wheel_ticks_x: delta_x / PIXELS_PER_TICK,
        wheel_ticks_y: delta_y / PIXELS_PER_TICK,
        delta_units: if surface {
            CEF_GESTURE_SCROLL_PRECISE_PIXEL
        } else {
            CEF_GESTURE_SCROLL_PIXEL
        },
        phase: if !surface {
            CEF_WHEEL_PHASE_NONE
        } else if active {
            CEF_WHEEL_PHASE_CHANGED
        } else {
            CEF_WHEEL_PHASE_BEGAN
        },
        ..Default::default()
    }
}

// GDK can merge two samples about a refresh apart while the surface is
// waiting for a frame callback. Preserve the actual last sample, including
// direction changes. Leave sub-frame bursts and old backlogs coalesced.
fn split(total: Delta, last: Delta, gap_ms: u32, rate: u32) -> Option<(Delta, Delta)> {
    // Allow a quarter of a frame of jitter, including timestamp rounding.
    let gap = u64::from(gap_ms) * u64::from(rate);
    if !(750..=1250).contains(&gap) || last == (0., 0.) || total == last {
        return None;
    }
    Some(((total.0 - last.0, total.1 - last.1), last))
}

fn samples(ctl: &gtk::EventControllerScroll, total: Delta, rate: u32) -> Option<(Delta, Delta)> {
    let history = ctl.current_event()?.history();
    let [first, last] = history.as_slice() else {
        return None;
    };
    if !last
        .flags()
        .contains(gdk::AxisFlags::DELTA_X | gdk::AxisFlags::DELTA_Y)
    {
        return None;
    }
    let dx = last.axes()[gdk::ffi::GDK_AXIS_DELTA_X as usize];
    let dy = last.axes()[gdk::ffi::GDK_AXIS_DELTA_Y as usize];
    split(
        total,
        (dx, dy),
        last.time().wrapping_sub(first.time()),
        rate,
    )
}

fn end(last: Wheel, momentum: bool) -> Wheel {
    Wheel {
        delta_x: 0.,
        delta_y: 0.,
        wheel_ticks_x: 0.,
        wheel_ticks_y: 0.,
        phase: CEF_WHEEL_PHASE_ENDED,
        momentum_phase: if momentum {
            CEF_WHEEL_PHASE_NONE
        } else {
            CEF_WHEEL_PHASE_BLOCKED
        },
        ..last
    }
}

fn velocity(last: Wheel, age_ms: u32, (x, y): (f64, f64)) -> Option<(f32, f32)> {
    // GTK's history spans 150 ms. Don't fling after a hold or in the old
    // direction when the user has just reversed course.
    let (x, y) = (-x as f32, -y as f32);
    (last.modifiers & EVENTFLAG_CONTROL_DOWN == 0
        && age_ms <= 50
        && x.is_finite()
        && y.is_finite()
        && x.hypot(y) >= 50.
        && x * last.delta_x + y * last.delta_y > 0.)
        .then_some((x, y))
}

fn fling(last: Wheel, velocity: Option<(f32, f32)>) -> cef_gesture_input_event_t {
    let (velocity_x, velocity_y) = velocity.unwrap_or_default();
    cef_gesture_input_event_t {
        size: size_of::<cef_gesture_input_event_t>(),
        type_: if velocity.is_some() {
            CEF_GESTURE_EVENT_FLING_START
        } else {
            CEF_GESTURE_EVENT_FLING_CANCEL
        },
        prevent_boosting: velocity.is_none().into(),
        modifiers: last.modifiers,
        x: last.x,
        y: last.y,
        screen_x: last.screen_x,
        screen_y: last.screen_y,
        source_device: CEF_GESTURE_DEVICE_TOUCHPAD,
        primary_pointer_type: CEF_POINTER_TYPE_UNKNOWN,
        velocity_x,
        velocity_y,
        ..Default::default()
    }
}

impl Inner {
    fn send_wheel(&self, event: Wheel) {
        self.host(|h| unsafe { call!(h, send_wheel_event, &event) });
    }

    fn flush_scroll(&self) {
        if let Some(timer) = self.scroll.pending.take() {
            timer.remove();
            if let Some((last, _)) = self.scroll.contact.get() {
                self.send_wheel(last);
            }
        }
    }

    pub(super) fn cancel_scroll(&self) {
        self.flush_scroll();
        if let Some((last, _)) = self.scroll.contact.take() {
            self.send_wheel(end(last, false));
        }
        if let Some(last) = self.scroll.fling.take() {
            self.host(|h| unsafe { call!(h, send_gesture_event, &fling(last, None)) });
        }
    }

    pub(super) fn release_scroll(self: &Rc<Self>, time: u32, speed: (f64, f64)) {
        self.flush_scroll();
        let Some((last, when)) = self.scroll.contact.take() else {
            return;
        };
        let speed = velocity(last, time.wrapping_sub(when), speed)
            .filter(|_| self.widget.settings().is_gtk_enable_animations());
        self.send_wheel(end(last, speed.is_some()));
        if speed.is_some() {
            self.scroll.fling.set(Some(last));
            self.host(|h| unsafe { call!(h, send_gesture_event, &fling(last, speed)) });
            self.scroll_input();
        }
    }

    // Send at most one more sample, just before the next refresh. New
    // input and finger lift drain it synchronously before changing phase.
    fn defer_sample(&self, rate: u32) {
        let id = self.id;
        let source = glib::timeout_source_new_ns(
            900_000_000 / u64::from(rate),
            Some("Touchpad sample"),
            glib::Priority::DEFAULT,
            move || {
                if let Some(View(v)) = View::lookup(id)
                    && v.scroll.pending.take().is_some()
                    && let Some((event, _)) = v.scroll.contact.get()
                {
                    v.send_wheel(event);
                    v.scroll_input();
                }
                glib::ControlFlow::Break
            },
        );
        self.scroll.pending.set(Some(source.attach(None)));
    }

    pub(super) fn scroll(
        self: &Rc<Self>,
        ctl: &gtk::EventControllerScroll,
        pos: (f64, f64),
        delta: Delta,
    ) {
        let previous = self.scroll.direction.replace(delta);
        if previous.0 * delta.0 + previous.1 * delta.1 < 0. {
            self.main.discard_scroll_queue();
        }
        let surface = ctl.unit() == gdk::ScrollUnit::Surface;
        if !surface || self.scroll.fling.get().is_some() {
            self.cancel_scroll();
        } else {
            self.flush_scroll();
        }
        let state = ctl.current_event_state();
        let active = self.scroll.contact.get().is_some();
        let rate = self.frame_rate.get().max(1) as u32;
        let time = ctl.current_event_time();
        let event = if surface
            && !state.contains(M::CONTROL_MASK)
            && let Some((first, last)) = samples(ctl, delta, rate)
        {
            self.scroll
                .contact
                .set(Some((wheel(pos, state, last, true, true), time)));
            self.defer_sample(rate);
            wheel(pos, state, first, true, active)
        } else {
            let event = wheel(pos, state, delta, surface, active);
            if surface {
                self.scroll.contact.set(Some((event, time)));
            }
            event
        };
        self.send_wheel(event);
        self.scroll_input();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merged_pair_keeps_both_axes_and_direction_changes() {
        let total = (0.25, 3.125);
        let last = (-1., 2.75);
        for (rate, gap) in [(60, 17), (90, 11), (120, 8), (144, 7), (240, 4)] {
            let (a, b) = split(total, last, gap, rate).unwrap();
            assert_eq!(b, last);
            assert_eq!((a.0 + b.0, a.1 + b.1), total);
        }
        // Already within one frame or delayed by a stall.
        for gap in [0, 2, 4, 17, u32::MAX] {
            assert_eq!(split(total, last, gap, 120), None);
        }
        assert_eq!(split(total, total, 8, 120), None);
        assert_eq!(split(total, (0., 0.), 8, 120), None);
    }

    #[test]
    fn lifting_fingers_hands_momentum_to_chromium_at_the_same_position() {
        let last = wheel((4., 6.), M::empty(), (-0.5, 2.), true, true);
        let speed = velocity(last, 8, (-60., 240.));
        let stop = end(last, true);
        assert_eq!(stop.phase, CEF_WHEEL_PHASE_ENDED);
        assert_eq!(stop.momentum_phase, CEF_WHEEL_PHASE_NONE);
        assert_eq!(
            (
                stop.delta_x,
                stop.delta_y,
                stop.wheel_ticks_x,
                stop.wheel_ticks_y
            ),
            (0., 0., 0., 0.)
        );
        let start = fling(last, speed);
        assert_eq!(start.type_, CEF_GESTURE_EVENT_FLING_START);
        assert_eq!(start.source_device, CEF_GESTURE_DEVICE_TOUCHPAD);
        assert_eq!((start.x, start.y), (4., 6.));
        assert_eq!((start.velocity_x, start.velocity_y), (60., -240.));
        let cancel = fling(last, None);
        assert_eq!(cancel.type_, CEF_GESTURE_EVENT_FLING_CANCEL);
        assert_eq!(cancel.prevent_boosting, 1);
        assert_eq!((cancel.velocity_x, cancel.velocity_y), (0., 0.));
    }

    #[test]
    fn slow_stale_reversed_or_modified_input_stops_without_a_fling() {
        let last = wheel((0., 0.), M::empty(), (0., 2.), true, true);
        for y in [0., 10., -480., f64::NAN, f64::INFINITY] {
            assert!(velocity(last, 8, (0., y)).is_none());
        }
        assert!(velocity(last, 100, (0., 480.)).is_none());
        let zoom = wheel((0., 0.), M::CONTROL_MASK, (0., 2.), true, true);
        assert!(velocity(zoom, 8, (0., 480.)).is_none());
        assert_eq!(end(last, false).momentum_phase, CEF_WHEEL_PHASE_BLOCKED);
    }

    #[test]
    fn small_movements_survive_and_wheel_ticks_stay_discrete() {
        let start = wheel((1.5, 2.), M::empty(), (0.25, -0.375), true, false);
        assert_eq!(start.phase, CEF_WHEEL_PHASE_BEGAN);
        assert_eq!(start.delta_units, CEF_GESTURE_SCROLL_PRECISE_PIXEL);
        assert_eq!((start.delta_x, start.delta_y), (-0.25, 0.375));
        let next = wheel((1.5, 2.), M::empty(), (0., 0.125), true, true);
        assert_eq!(next.phase, CEF_WHEEL_PHASE_CHANGED);
        let notch = wheel((1.5, 2.), M::CONTROL_MASK, (0., 1.), false, false);
        assert_eq!(notch.phase, CEF_WHEEL_PHASE_NONE);
        assert_eq!(notch.delta_units, CEF_GESTURE_SCROLL_PIXEL);
        assert_eq!(notch.modifiers, EVENTFLAG_CONTROL_DOWN);
        assert_eq!((notch.delta_y, notch.wheel_ticks_y), (-120., -1.));
    }
}

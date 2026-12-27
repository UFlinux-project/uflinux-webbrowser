use super::*;
use gtk::gdk::{Key, ModifierType as M};

pub(super) fn flags(s: M) -> u32 {
    [
        (M::CONTROL_MASK, EVENTFLAG_CONTROL_DOWN),
        (M::SHIFT_MASK, EVENTFLAG_SHIFT_DOWN),
        (M::ALT_MASK, EVENTFLAG_ALT_DOWN),
        (M::LOCK_MASK, EVENTFLAG_CAPS_LOCK_ON),
        (M::BUTTON1_MASK, EVENTFLAG_LEFT_MOUSE_BUTTON),
        (M::BUTTON2_MASK, EVENTFLAG_MIDDLE_MOUSE_BUTTON),
        (M::BUTTON3_MASK, EVENTFLAG_RIGHT_MOUSE_BUTTON),
    ]
    .iter()
    .filter(|(m, _)| s.contains(*m))
    .fold(0, |v, (_, f)| v | f)
}
fn mouse(x: f64, y: f64, s: M) -> cef_mouse_event_t {
    cef_mouse_event_t {
        x: x as i32,
        y: y as i32,
        modifiers: flags(s),
    }
}
fn key(v: &Rc<Inner>, k: Key, code: u32, s: M, down: bool) {
    v.interact();
    let c = k.to_unicode().unwrap_or_default();
    let vk = match k {
        Key::BackSpace => 8,
        Key::Tab | Key::ISO_Left_Tab => 9,
        Key::Return | Key::KP_Enter => 13,
        Key::Shift_L | Key::Shift_R => 16,
        Key::Control_L | Key::Control_R => 17,
        Key::Alt_L | Key::Alt_R => 18,
        Key::Escape => 27,
        Key::Page_Up => 33,
        Key::Page_Down => 34,
        Key::End => 35,
        Key::Home => 36,
        Key::Left => 37,
        Key::Up => 38,
        Key::Right => 39,
        Key::Down => 40,
        Key::Insert => 45,
        Key::Delete => 46,
        _ => c.to_ascii_uppercase() as i32,
    };
    let mut chars = [0u16; 2];
    let text = c.encode_utf16(&mut chars);
    let mut e = cef_key_event_t {
        size: size_of::<cef_key_event_t>(),
        type_: if down {
            KEYEVENT_RAWKEYDOWN
        } else {
            KEYEVENT_KEYUP
        },
        modifiers: flags(s),
        windows_key_code: vk,
        native_key_code: code as i32,
        is_system_key: s.contains(M::ALT_MASK).into(),
        character: text[0],
        unmodified_character: text[0],
        ..Default::default()
    };
    v.host(|h| unsafe {
        call!(h, send_key_event, &e);
        if down && !s.intersects(M::CONTROL_MASK | M::ALT_MASK) && (!c.is_control() || vk == 13) {
            e.type_ = KEYEVENT_CHAR;
            for &ch in text.iter() {
                e.character = ch;
                e.windows_key_code = ch as i32;
                call!(h, send_key_event, &e);
            }
        }
    });
}

pub(super) fn connect(v: &Rc<Inner>, area: &gtk::DrawingArea) {
    macro_rules! weak { (|$($arg:pat_param),*| $body:expr)=>{{
 let w=Rc::downgrade(v);move|$($arg),*|{if let Some(v)=w.upgrade(){$body(&v)}}
 }}}
    area.connect_resize(weak!(|_, width, height| |v: &Rc<Inner>| {
        if width <= 0 || height <= 0 {
            return;
        }
        v.last_size.set((width, height));
        v.wake();
        v.host(|h| unsafe { call!(h, was_resized) })
    }));
    // Switching between 125% and 150% never changes GtkWidget:scale-factor.
    // Follow the mapped surface and detach when the tab is hidden or reparented.
    let signals = glib::SignalGroup::new::<gtk::gdk::Surface>();
    signals.connect_notify_local(
        Some("scale"),
        weak!(|_, _| |v: &Rc<Inner>| v.refresh_screen()),
    );
    v.monitor.connect_notify_local(
        Some("refresh-rate"),
        weak!(|_, _| |v: &Rc<Inner>| v.refresh_screen()),
    );
    for signal in ["enter-monitor", "leave-monitor"] {
        let view = Rc::downgrade(v);
        signals.connect_local(signal, true, move |_| {
            if let Some(view) = view.upgrade() {
                view.refresh_screen();
            }
            None
        });
    }
    signals.connect_notify_local(
        Some("state"),
        weak!(|_, _| |v: &Rc<Inner>| v.sync_visibility()),
    );
    let mapped = signals.clone();
    v.widget.connect_map(weak!(|_| |v: &Rc<Inner>| {
        mapped.set_target(v.surface().as_ref());
        v.sync_visibility();
    }));
    v.widget.connect_unmap(weak!(|_| |v: &Rc<Inner>| {
        v.cancel_scroll();
        signals.set_target(None::<&gtk::gdk::Surface>);
        v.monitor.set_target(None::<&gtk::gdk::Monitor>);
        v.sync_visibility();
    }));
    let im = gtk::IMMulticontext::new();
    im.set_client_widget(Some(&v.widget));
    im.connect_commit(weak!(|_, s| |v: &Rc<Inner>| {
        v.interact();
        v.host(|h| unsafe {
            call!(
                h,
                ime_commit_text,
                &Wide::new(s).raw(),
                &cef_range_t {
                    from: u32::MAX,
                    to: u32::MAX
                },
                0
            )
        })
    }));
    let focus = gtk::EventControllerFocus::new();
    let ic = im.clone();
    focus.connect_enter(weak!(|_| |v: &Rc<Inner>| {
        ic.focus_in();
        v.host(|h| unsafe { call!(h, set_focus, 1) })
    }));
    let ic = im.clone();
    focus.connect_leave(weak!(|_| |v: &Rc<Inner>| {
        v.cancel_scroll();
        ic.focus_out();
        v.host(|h| unsafe { call!(h, set_focus, 0) })
    }));
    v.widget.add_controller(focus);
    let keys = gtk::EventControllerKey::new();
    let w = Rc::downgrade(v);
    keys.connect_key_pressed(move |ctrl, k, code, s| {
        // Let the window handle its own shortcuts. Pass editing shortcuts to Chromium.
        if s.contains(M::CONTROL_MASK)
            && matches!(
                k.to_lower(),
                Key::t
                    | Key::n
                    | Key::w
                    | Key::l
                    | Key::r
                    | Key::f
                    | Key::g
                    | Key::h
                    | Key::d
                    | Key::j
                    | Key::q
                    | Key::plus
                    | Key::Tab
                    | Key::ISO_Left_Tab
                    | Key::Page_Up
                    | Key::Page_Down
                    | Key::comma
                    | Key::equal
                    | Key::minus
                    | Key::_0
            )
            || s.contains(M::ALT_MASK) && matches!(k, Key::Left | Key::Right)
            || matches!(k, Key::F3 | Key::F5 | Key::F9 | Key::F11 | Key::Escape)
        {
            return glib::Propagation::Proceed;
        }
        if let Some(v) = w.upgrade() {
            v.cancel_scroll();
            if !s.intersects(M::CONTROL_MASK | M::ALT_MASK)
                && k.to_unicode()
                    .is_some_and(|c| !c.is_ascii() || c.is_ascii_graphic() || c == ' ')
                && ctrl
                    .current_event()
                    .is_some_and(|ev| im.filter_keypress(&ev))
            {
                return glib::Propagation::Stop;
            }
            key(&v, k, code, s, true);
        }
        glib::Propagation::Stop
    });
    keys.connect_key_released(weak!(|_, k, c, s| |v: &Rc<Inner>| key(v, k, c, s, false)));
    v.widget.add_controller(keys);
    let click = gtk::GestureClick::new();
    click.set_button(0);
    for up in [false, true] {
        let w = Rc::downgrade(v);
        let event = move |g: &gtk::GestureClick, n: i32, x: f64, y: f64| {
            let Some(v) = w.upgrade() else { return };

            v.interact();
            if !up {
                v.cancel_scroll();
                v.widget.grab_focus();
            }
            let button = match g.current_button() {
                1 => MBT_LEFT,
                2 => MBT_MIDDLE,
                3 => MBT_RIGHT,
                8 => {
                    if !up {
                        View(v.clone()).back()
                    }
                    return;
                }
                9 => {
                    if !up {
                        View(v.clone()).forward()
                    }
                    return;
                }
                _ => return,
            };
            let m = mouse(x, y, g.current_event_state());
            v.host(|h| unsafe {
                call!(
                    h,
                    send_mouse_click_event,
                    &m,
                    button,
                    up.into(),
                    n.clamp(1, 3)
                )
            });
        };
        if up {
            click.connect_released(event);
        } else {
            click.connect_pressed(event);
        }
    }
    v.widget.add_controller(click);
    let pos = Rc::new(Cell::new((0., 0.)));
    let motion = gtk::EventControllerMotion::new();
    let loc = pos.clone();
    motion.connect_motion(weak!(|ctl, x, y| |v: &Rc<Inner>| {
        v.wake();
        loc.set((x, y));
        v.host(|h| unsafe {
            call!(
                h,
                send_mouse_move_event,
                &mouse(x, y, ctl.current_event_state()),
                0
            )
        });
    }));
    motion.connect_leave(weak!(|_| |v: &Rc<Inner>| v.host(|h| unsafe {
        call!(h, send_mouse_move_event, &cef_mouse_event_t::default(), 1)
    })));
    v.widget.add_controller(motion);
    let scroll = gtk::EventControllerScroll::new(
        gtk::EventControllerScrollFlags::BOTH_AXES | gtk::EventControllerScrollFlags::KINETIC,
    );
    scroll.connect_scroll_begin(weak!(|_| |v: &Rc<Inner>| v.cancel_scroll()));
    // With KINETIC, GTK emits decelerate after scroll-end even at zero velocity.
    scroll.connect_decelerate(weak!(|ctl, x, y| |v: &Rc<Inner>| {
        v.release_scroll(ctl.current_event_time(), (x, y));
    }));
    let w = Rc::downgrade(v);
    scroll.connect_scroll(move |ctl, x, y| {
        if let Some(v) = w.upgrade() {
            v.scroll(ctl, pos.get(), (x, y));
        }
        glib::Propagation::Stop
    });
    v.widget.add_controller(scroll);
}

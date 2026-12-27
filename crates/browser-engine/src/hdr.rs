//! The global list of output modes is independent of each window's monitor.
//! Never infer HDR from EDID support alone, or retag 8-bit SDR paint as HDR.
use super::*;
use gtk::gio;
const BUS: &str = "org.gnome.Mutter.DisplayConfig";
const PATH: &str = "/org/gnome/Mutter/DisplayConfig";
thread_local! {
    static MODES:RefCell<HashMap<String,u32>>=RefCell::default();
    static SUBSCRIPTION: RefCell<Option<gio::SignalSubscription>>=RefCell::default();
    static REQUEST:Cell<u64>=const { Cell::new(0) };
    static ENABLED:Cell<bool>=const { Cell::new(false) };
}
fn modes(reply: &glib::Variant) -> HashMap<String, u32> {
    let mut modes = HashMap::new();
    if let Some(monitors) = reply.try_child_value(1)
        && monitors.is_container()
    {
        for monitor in monitors.iter() {
            let Some(name) = monitor
                .try_child_value(0)
                .and_then(|spec| spec.try_child_value(0))
                .and_then(|v| v.get::<String>())
            else {
                continue;
            };
            let Some(fields) = monitor
                .try_child_value(2)
                .filter(|v| v.type_() == glib::VariantTy::VARDICT)
            else {
                continue;
            };
            if let Ok(Some(mode)) =
                glib::VariantDict::new(Some(&fields)).lookup::<u32>("color-mode")
            {
                modes.insert(name, mode);
            }
        }
    }
    modes
}
fn query(bus: &gio::DBusConnection) {
    let request = REQUEST.with(|id| {
        id.set(id.get() + 1);
        id.get()
    });
    let future = bus.call_future(
        Some(BUS),
        PATH,
        BUS,
        "GetCurrentState",
        None,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        2500,
    );
    glib::spawn_future_local(async move {
        let next = future.await.as_ref().map(modes).unwrap_or_default();
        if request != REQUEST.with(Cell::get) {
            return;
        }
        let changed = MODES.with_borrow_mut(|m| {
            let changed = *m != next;
            *m = next;
            changed
        });
        if changed {
            let views =
                VIEWS.with_borrow(|m| m.values().filter_map(Weak::upgrade).collect::<Vec<_>>());
            for v in views {
                if v.widget.is_mapped() {
                    v.refresh_screen()
                }
            }
        }
    });
}
pub fn watch_displays(enabled: bool) {
    ENABLED.with(|e| e.set(enabled));
    #[cfg(not(deferred_paint))]
    if let Some(display) = gtk::gdk::Display::default() {
        display.connect_dmabuf_formats_notify(super::reset_capture);
        let weak = display.downgrade();
        display.monitors().connect_items_changed(move |_, _, _, _| {
            if let Some(d) = weak.upgrade() {
                super::reset_capture(&d)
            }
        });
    }
    if !enabled
        || !gtk::gdk::Display::default().is_some_and(|d| d.type_().name().contains("Wayland"))
    {
        return;
    }
    glib::spawn_future_local(async {
        let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await else {
            return;
        };
        let watch = bus.clone();
        let sub = bus.subscribe_to_signal(
            Some(BUS),
            Some(BUS),
            Some("MonitorsChanged"),
            Some(PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |_| query(&watch),
        );
        SUBSCRIPTION.with(|s| s.replace(Some(sub)));
        query(&bus);
    });
}
impl Inner {
    fn color_mode(&self) -> Option<u32> {
        let surface = self.surface()?;
        let name = surface
            .display()
            .monitor_at_surface(&surface)?
            .connector()?;
        MODES.with_borrow(|m| m.get(name.as_str()).copied())
    }
    pub(super) fn wants_hdr(&self) -> bool {
        cfg!(hdr_paint)
            && self.shared
            && !self.failed.get()
            && ENABLED.with(Cell::get)
            && self.color_mode() == Some(1)
            && browser_renderer::Format::LinearF16.supported(&self.widget.display())
    }
}
impl View {
    pub fn hdr_output(&self) -> (&'static str, Option<u32>) {
        let mode = self.0.color_mode();
        let status = if !ENABLED.with(Cell::get) {
            "disabled"
        } else if !cfg!(hdr_paint) {
            "sdk"
        } else if mode != Some(1) {
            "display"
        } else if !self.0.wants_hdr() || self.0.pacer.backend() == "bgra" {
            "transport"
        } else if self.0.pacer.backend() == "dmabuf-f16" {
            "active"
        } else {
            "sdr"
        };
        (status, mode)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_read_active_color_mode_per_connector() {
        let mon = |name: &'static str, mode: u32| {
            let fields = glib::VariantDict::new(None);
            fields.insert("color-mode", mode);
            fields.insert("supported-color-modes", vec![0u32, 1, 2]);
            ((name, "", "", ""), 0u32, fields.end())
        };
        let reply = glib::Variant::tuple_from_iter([
            0u32.to_variant(),
            glib::Variant::array_from_iter_with_type(
                glib::VariantTy::new("((ssss)ua{sv})").unwrap(),
                [mon("DP-1", 1), mon("HDMI-1", 0)].map(|(spec, v, d)| {
                    glib::Variant::tuple_from_iter([spec.to_variant(), v.to_variant(), d])
                }),
            ),
        ]);
        assert_eq!(
            modes(&reply),
            HashMap::from([("DP-1".into(), 1), ("HDMI-1".into(), 0)])
        );
    }
}

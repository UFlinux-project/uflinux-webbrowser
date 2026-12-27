//! Minimal, separate web windows for local applications.
use browser_core::web_url;
pub const INTERFACE: &str = "org.uflinux.WebBrowser1";
pub const PATH: &str = "/org/uflinux/WebBrowser/WebView";
pub fn register(
    bus: &gio::DBusConnection,
    open: impl Fn(String) + 'static,
) -> Result<gio::RegistrationId, glib::Error> {
    let info =
        gio::DBusNodeInfo::for_xml(include_str!("../../../data/org.uflinux.WebBrowser1.xml"))?
            .lookup_interface(INTERFACE)
            .unwrap();
    bus.register_object(PATH, &info)
        .method_call(move |_, _, _, _, _, args, result| {
            if let Some(uri) = args.get::<(String,)>().and_then(|(s,)| web_url(&s)) {
                open(uri.into());
                result.return_value(None);
            } else {
                result.return_dbus_error(
                    "org.freedesktop.DBus.Error.InvalidArgs",
                    "Expected an HTTP or HTTPS URL",
                );
            }
        })
        .build()
}

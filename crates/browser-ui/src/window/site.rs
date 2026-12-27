use super::*;
use browser_engine::Certificate;
fn date(time: i64) -> String {
    glib::DateTime::from_unix_local(time)
        .ok()
        .and_then(|d| d.format("%x %X %Z").ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}
fn certificate(parent: &adw::ApplicationWindow, cert: &Certificate) {
    let (_, _, list) = crate::dialogs::list_dialog(parent, &tr("Certificate"));
    let row = |label: String, value: &str| {
        let r = adw::ActionRow::builder()
            .title(label)
            .subtitle(value)
            .subtitle_selectable(true)
            .use_markup(false)
            .build();
        list.append(&r);
    };
    row(tr("Subject"), &cert.subject);
    row(tr("Issuer"), &cert.issuer);
    row(tr("Valid From"), &date(cert.start));
    row(tr("Valid Until"), &date(cert.end));
    row(tr("Serial Number"), &cert.serial);
    row(tr("SHA-256 Fingerprint"), &cert.fingerprint);
    for (i, digest) in cert.chain.iter().enumerate() {
        row(
            format!("{} {} · SHA-256", tr("Issuer Certificate"), i + 1),
            digest,
        )
    }
}
impl Window {
    pub(super) fn dismiss_panel(&self) {
        if let Some(p) = self.panel.take() {
            p.popdown();
            if p.parent().is_some() {
                p.unparent()
            }
        }
    }
    pub(super) fn site_information(self: &Rc<Self>) {
        self.dismiss_panel();
        let Some(t) = self.selected() else { return };
        let uri = t.entry.borrow().uri.clone();
        let mut c = t.connection.borrow().clone();
        if let Some(v) = self.view()
            && !c.error
        {
            let fresh = v.connection(true);
            if fresh.url == uri {
                c = fresh
            } else {
                c = Connection::default()
            }
        }
        let root = gtk::Box::builder()
            .orientation(Vertical)
            .spacing(10)
            .margin_top(10)
            .margin_bottom(10)
            .margin_start(10)
            .margin_end(10)
            .width_request(260)
            .build();
        let label = |text: &str, style: &str| {
            root.append(
                &gtk::Label::builder()
                    .label(text)
                    .css_classes([style])
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .max_width_chars(32)
                    .selectable(true)
                    .build(),
            );
        };
        let local = uri.starts_with("file:");
        if let Some(u) = web_url(&uri) {
            label(&u.origin().ascii_serialization(), "title-4")
        }
        let status = if local {
            tr("Local File")
        } else if c.error {
            tr("Certificate Error")
        } else if c.mixed {
            tr("Mixed Content")
        } else if c.secure && c.url == uri {
            tr("Connection Secure")
        } else if uri.starts_with("https://") {
            tr("Connection Not Verified")
        } else {
            tr("Connection Not Secure")
        };
        label(
            &status,
            if c.secure {
                "success"
            } else if local {
                "dim-label"
            } else {
                "warning"
            },
        );
        if !c.protocol.is_empty() {
            label(c.protocol, "caption")
        }
        let panel = gtk::Popover::builder().child(&root).build();
        if let Some(cert) = c.certificate.filter(|_| c.url == uri) {
            label(&format!("{} · {}", tr("Issuer"), cert.issuer), "body");
            label(
                &format!("{} · {}", tr("Valid Until"), date(cert.end)),
                "caption",
            );
            let button = gtk::Button::with_label(&tr("View Certificate"));
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.dismiss_panel();
                    certificate(&w.win, &cert)
                }
            });
            root.append(&button);
        }
        panel.set_parent(&self.location);
        panel.set_pointing_to(Some(
            &self.location.icon_area(gtk::EntryIconPosition::Primary),
        ));
        panel.popup();
        self.panel.replace(Some(panel));
    }
}

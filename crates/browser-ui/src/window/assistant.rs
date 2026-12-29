//! One page at a time. Never expose an inventory of open tabs to a model.
use super::*;
use serde_json::{Value, json};
use std::rc::Weak;
use std::time::{Duration, Instant};
const XML: &str = r#"<node><interface name="org.uflinux.WebBrowser.Tabs1">
<method name="Request"><arg type="s" direction="in"/><arg type="s" direction="out"/></method>
</interface></node>"#;
struct Grant {
    window: Weak<Window>,
    tab: Weak<Tab>,
    epoch: u64,
    generation: u64,
    caller: String,
    session: String,
    token: String,
    since: Instant,
}
impl Grant {
    fn resolve(
        &self,
        caller: &str,
        session: &str,
        token: &str,
    ) -> Option<(Rc<Window>, Rc<Tab>, View)> {
        if self.caller != caller
            || self.session != session
            || self.token != token
            || self.since.elapsed() > Duration::from_secs(300)
        {
            return None;
        }
        let w = self.window.upgrade()?;
        let t = self.tab.upgrade()?;
        if t.share_epoch.get() != self.epoch
            || t.generation.get() != self.generation
            || !w.pages.borrow().contains_key(&t.page)
            || t.page.is_loading()
        {
            return None;
        }
        let v = t.view.borrow().clone()?;
        Some((w, t, v))
    }
}
async fn owner(bus: &gio::DBusConnection, name: &str) -> Option<String> {
    let v = bus
        .call_future(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetNameOwner",
            Some(&(name,).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1000,
        )
        .await
        .ok()?;
    Some(v.get::<(String,)>()?.0)
}
async fn request(
    bus: &gio::DBusConnection,
    caller: &str,
    s: &Session,
    grant: &RefCell<Option<Grant>>,
    body: &str,
) -> Option<Value> {
    if body.len() > 8192 || owner(bus, "org.uflinux.AI1").await?.as_str() != caller {
        return None;
    }
    let pid = bus
        .call_future(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetConnectionUnixProcessID",
            Some(&(caller,).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1000,
        )
        .await
        .ok()?
        .get::<(u32,)>()?
        .0;
    if std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()?
        .to_str()?
        != "/usr/libexec/uflinux-ai-service"
    {
        return None;
    }
    let v: Value = serde_json::from_str(body).ok()?;
    let session = v["session"].as_str()?;
    if owner(bus, "org.uflinux.Assistant").await? != session {
        return None;
    }
    let op = v["operation"].as_str()?;
    if op == "share" {
        let windows: Vec<_> = s
            .windows
            .borrow()
            .iter()
            .filter(|w| w.mode == Mode::Browser)
            .cloned()
            .collect();
        let w = windows
            .iter()
            .find(|w| w.win.is_active())
            .or_else(|| windows.last())?;
        let choices: Vec<_> = windows
            .iter()
            .flat_map(|w| {
                let mut items = Vec::new();
                for i in 0..w.tabs.n_pages() {
                    let page = w.tabs.nth_page(i);
                    let Some(t) = w.pages.borrow().get(&page).cloned() else {
                        continue;
                    };
                    if t.page.is_loading() || t.view.borrow().is_none() {
                        continue;
                    }
                    if let Some(url) = web_url(&t.entry.borrow().uri) {
                        let label = format!(
                            "{} · {}",
                            url.origin().ascii_serialization(),
                            t.page.title()
                        );
                        items.push((
                            label,
                            Rc::downgrade(w),
                            Rc::downgrade(&t),
                            t.share_epoch.get(),
                            t.generation.get(),
                        ));
                    }
                }
                items
            })
            .collect();
        if choices.is_empty() {
            return None;
        }
        let list =
            gtk::DropDown::from_strings(&choices.iter().map(|c| c.0.as_str()).collect::<Vec<_>>());
        list.set_selected(gtk::INVALID_LIST_POSITION);
        // Translators: {provider} is the name of the assistant the user asked to share
        // a tab with. It is a proper name and stays where it is put in the sentence.
        let body = tr("{provider} can receive the selected page’s text for five minutes \
                      or until it navigates. Changes still need your approval.")
            .replace("{provider}", v["provider"].as_str()?);
        let dialog = adw::AlertDialog::builder()
            .heading(tr("Share a tab with UFlinux AI?"))
            .body(&body)
            .extra_child(&list)
            .build();
        dialog.add_response("deny", &tr("Cancel"));
        dialog.add_response("share", &tr("Share tab"));
        dialog.set_response_enabled("share", false);
        dialog.set_close_response("deny");
        dialog.set_default_response(Some("deny"));
        list.connect_selected_notify(glib::clone!(
            #[weak]
            dialog,
            move |row| dialog
                .set_response_enabled("share", row.selected() != gtk::INVALID_LIST_POSITION)
        ));
        w.win.present();
        if dialog.choose_future(Some(&w.win)).await != "share" {
            return None;
        }
        let (_, window, tab, epoch, generation) =
            choices.into_iter().nth(list.selected() as usize)?;
        let token = glib::uuid_string_random().to_string();
        let g = Grant {
            window,
            tab,
            epoch,
            generation,
            token: token.clone(),
            caller: caller.into(),
            session: session.into(),
            since: Instant::now(),
        };
        let (_, t, _) = g.resolve(caller, session, &token)?;
        grant.replace(Some(g));
        return Some(json!({"grant":token,"title":t.page.title().as_str()}));
    }
    let token = v["grant"].as_str()?;
    let check = || grant.borrow().as_ref()?.resolve(caller, session, token);
    let (w, t, view) = check()?;
    let value = v["value"].as_str()?;
    match op {
        "read" => {
            let text = view.page_text().await?;
            check()?;
            let mut url = web_url(&t.entry.borrow().uri)?;
            url.set_query(None);
            url.set_fragment(None);
            return Some(json!({"url":url.as_str(),"text":text}));
        }
        "find" => view.find(value, true),
        "focus" => {
            w.tabs.set_selected_page(&t.page);
            w.win.present();
        }
        "close" => w.tabs.close_page(&t.page),
        "follow" => view.navigate(web_url(value)?.as_str()),
        "back" => view.back(),
        "forward" => view.forward(),
        "reload" => view.reload(),
        _ => return None,
    }
    Some(json!(true))
}
pub(crate) fn register(bus: &gio::DBusConnection, session: &Rc<Session>) {
    let weak = Rc::downgrade(session);
    let grant = Rc::new(RefCell::new(None));
    let info = gio::DBusNodeInfo::for_xml(XML).unwrap().interfaces()[0].clone();
    let _ = bus
        .register_object("/org/uflinux/WebBrowser/Tabs", &info)
        .method_call(move |bus, sender, _, _, _, params, invocation| {
            let sender = sender.unwrap_or("").to_string();
            let grant = grant.clone();
            let session = weak.upgrade();
            glib::spawn_future_local(async move {
                let result = async {
                    request(
                        &bus,
                        &sender,
                        session.as_deref()?,
                        &grant,
                        &params.get::<(String,)>()?.0,
                    )
                    .await
                }
                .await;
                if let Some(v) = result {
                    invocation.return_value(Some(&(v.to_string(),).to_variant()));
                } else {
                    invocation.return_dbus_error(
                        "org.uflinux.WebBrowser.Error.AccessDenied",
                        "Share a regular tab to allow access.",
                    );
                }
            });
        })
        .build();
}

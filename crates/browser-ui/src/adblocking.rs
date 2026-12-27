use super::*;
use browser_adblock::{self as ads, BUILT_INS, Config};
use std::time::Duration;

#[derive(Default)]
pub(super) struct State {
    pub ready: Cell<bool>,
    compiling: Cell<bool>,
    rebuild: Cell<bool>,
    refreshing: Cell<bool>,
    manual: Cell<bool>,
    timer: Cell<bool>,
    revision: Cell<u64>,
}
impl State {
    pub fn waiting(&self) -> bool {
        !self.ready.get() && self.compiling.get()
    }
    fn changed(&self) {
        self.revision.set(self.revision.get() + 1);
    }
}
fn directory() -> std::path::PathBuf {
    data_root().join("filters")
}

impl Session {
    fn filters(&self) -> Config {
        self.db
            .get("ad-blocking")
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default()
    }
    fn edit_filters(self: &Rc<Self>, edit: impl FnOnce(&mut Config)) {
        let mut c = self.filters();
        let before = c.clone();
        edit(&mut c);
        if let Err(e) = self
            .db
            .set("ad-blocking", &serde_json::to_string(&c).unwrap())
        {
            eprintln!("{e}");
            return;
        }
        browser_engine::configure_blocking(&c);
        self.ads.changed();
        if c.enabled != before.enabled || c.lists != before.lists || c.rules != before.rules {
            self.compile_filters();
        }
        if c.enabled
            && c.automatic
            && (!before.automatic || !before.enabled || c.lists != before.lists)
        {
            self.refresh_filters(false);
        }
    }
    pub(super) fn ensure_filters(self: &Rc<Self>) {
        if !self.ads.ready.get() && !self.ads.compiling.get() {
            self.compile_filters()
        }
        if !self.ads.timer.replace(true) {
            self.refresh_filters(false);
            let session = Rc::downgrade(self);
            glib::timeout_add_seconds_local(3600, move || {
                let Some(s) = session.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                s.refresh_filters(false);
                glib::ControlFlow::Continue
            });
        }
    }
    fn compile_filters(self: &Rc<Self>) {
        let config = self.filters();
        browser_engine::configure_blocking(&config);
        if self.ads.compiling.replace(true) {
            self.ads.rebuild.set(true);
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || ads::load(&directory(), &config)).await;
            let Some(s) = weak.upgrade() else { return };
            s.ads.compiling.set(false);
            if s.ads.rebuild.replace(false) {
                s.compile_filters();
                return;
            }
            if let Ok(engine) = result {
                browser_engine::publish_blocker(engine);
            }
            s.ads.changed();
            if !s.ads.ready.replace(true) {
                s.schedule_engine();
            }
        });
    }
    fn refresh_filters(self: &Rc<Self>, manual: bool) {
        let config = self.filters();
        if !manual && (!config.enabled || !config.automatic) {
            return;
        }
        if self.ads.refreshing.replace(true) {
            if manual {
                self.ads.manual.set(true);
            }
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let lists = config.lists.clone();
            let changed = gio::spawn_blocking(move || ads::refresh(&directory(), &config, manual))
                .await
                .unwrap_or(false);
            let Some(s) = weak.upgrade() else { return };
            s.ads.refreshing.set(false);
            s.ads.changed();
            if changed {
                s.compile_filters();
            }
            if s.ads.manual.replace(false) {
                s.refresh_filters(true)
            } else if s.filters().lists != lists {
                s.refresh_filters(false)
            }
        });
    }
}

fn group(page: &adw::PreferencesPage, title: String) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    page.add(&g);
    g
}
fn switch(
    g: &adw::PreferencesGroup,
    title: &str,
    active: bool,
    change: impl Fn(bool) + 'static,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .use_markup(false)
        .title(title)
        .active(active)
        .build();
    row.connect_active_notify(move |r| change(r.is_active()));
    g.add(&row);
    row
}
fn button(icon: &str, tooltip: String) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build()
}
fn status(url: &str) -> String {
    let state = ads::status(&directory(), url);
    let mut label = if state.updated > 0 {
        let date = glib::DateTime::from_unix_local(state.updated as i64)
            .and_then(|d| d.format("%x %X"))
            .unwrap_or_default();
        format!("{} · {date}", tr("Last updated"))
    } else if BUILT_INS[..2].iter().any(|(_, u)| u == &url) {
        tr("Included with the browser")
    } else {
        tr("Not downloaded")
    };
    if state.failed {
        label = format!("{} · {label}", tr("Update failed"));
    }
    label
}
fn list_row(
    g: &adw::PreferencesGroup,
    session: &Rc<Session>,
    title: &str,
    url: &str,
    custom: bool,
) {
    let s = session.clone();
    let uri = url.to_owned();
    let row = switch(g, title, s.filters().lists.contains(url), move |on| {
        s.edit_filters(|c| {
            if on {
                c.lists.insert(uri.clone());
            } else {
                c.lists.remove(&uri);
            }
        });
    });
    row.set_title_lines(2);
    row.set_subtitle(&status(url));
    let weak = row.downgrade();
    let uri = url.to_owned();
    let s = session.clone();
    let mut revision = s.ads.revision.get();
    glib::timeout_add_seconds_local(1, move || {
        let Some(r) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if revision != s.ads.revision.get() {
            revision = s.ads.revision.get();
            r.set_subtitle(&status(&uri));
        }
        glib::ControlFlow::Continue
    });
    if custom {
        let remove = button("user-trash-symbolic", tr("Remove Subscription"));
        let uri = url.to_owned();
        let s = session.clone();
        let weak = row.downgrade();
        let parent = g.downgrade();
        remove.connect_clicked(move |_| {
            s.edit_filters(|c| {
                c.custom.remove(&uri);
                c.lists.remove(&uri);
            });
            if let (Some(row), Some(parent)) = (weak.upgrade(), parent.upgrade()) {
                parent.remove(&row)
            }
        });
        row.add_prefix(&remove);
    }
}
fn entry(g: &adw::PreferencesGroup, title: String, add: impl Fn(&str) -> bool + 'static) {
    let field = adw::EntryRow::builder()
        .title(title)
        .show_apply_button(true)
        .build();
    field.connect_apply(move |e| {
        if add(&e.text()) {
            e.set_text("");
            e.remove_css_class("error");
        } else {
            e.add_css_class("error");
        }
    });
    field.connect_changed(|e| e.remove_css_class("error"));
    g.add(&field);
}
fn exception(g: &adw::PreferencesGroup, w: &Rc<Window>, site: String) {
    let row = adw::ActionRow::builder()
        .title(&site)
        .use_markup(false)
        .build();
    let remove = button("user-trash-symbolic", tr("Remove Exception"));
    let parent = g.downgrade();
    let weak = row.downgrade();
    let window = Rc::downgrade(w);
    remove.connect_clicked(move |_| {
        if let (Some(w), Some(p), Some(r)) = (window.upgrade(), parent.upgrade(), weak.upgrade()) {
            w.set_exception(&site, false);
            p.remove(&r);
        }
    });
    row.add_suffix(&remove);
    g.add(&row);
}

impl Window {
    fn set_exception(&self, site: &str, except: bool) {
        if self.mode == Mode::Private {
            self.private_exceptions.set(site.to_owned(), except);
        } else {
            self.session.edit_filters(|c| {
                if except {
                    c.exceptions.insert(site.to_owned());
                } else {
                    c.exceptions.remove(site);
                }
            });
        }
    }
    pub(super) fn blocking_settings(self: &Rc<Self>, page: &adw::PreferencesPage) {
        let config = self.session.filters();
        let g = group(page, tr("Protection"));
        let s = self.session.clone();
        switch(
            &g,
            &tr("Block Ads and Trackers"),
            config.enabled,
            move |on| s.edit_filters(|c| c.enabled = on),
        )
        .set_subtitle(&tr(
            "Applies to normal windows, private windows and installed web apps.",
        ));
        let s = self.session.clone();
        switch(
            &g,
            &tr("Hide Empty Ad Spaces"),
            config.cosmetic,
            move |on| s.edit_filters(|c| c.cosmetic = on),
        );
        let current = self
            .entry()
            .and_then(|e| web_url(&e.uri))
            .and_then(|u| ads::host(u.as_str()));
        let private = self.mode == Mode::Private;
        let sites = if private {
            self.private_exceptions.all()
        } else {
            config.exceptions.clone()
        };
        let active_row = glib::WeakRef::new();
        if let Some(site) = current.as_ref() {
            let name = site.clone();
            let window = Rc::downgrade(self);
            let inherited = private && config.exceptions.contains(site);
            let row = switch(&g, site, sites.contains(site) || inherited, move |on| {
                if let Some(w) = window.upgrade() {
                    w.set_exception(&name, on);
                }
            });
            active_row.set(Some(&row));
            row.set_sensitive(!inherited);
            row.set_subtitle(&if inherited {
                tr("Excepted in regular settings")
            } else if private {
                tr("Allow ads in this private window")
            } else {
                tr("Allow ads on this website")
            });
            let reload = button("view-refresh-symbolic", tr("Reload Page"));
            let count = adw::ActionRow::builder()
                .title(tr("Requests blocked on this page"))
                .build();
            count.add_suffix(&reload);
            g.add(&count);
            let w = Rc::downgrade(self);
            reload.connect_clicked(move |_| {
                if let Some(v) = w.upgrade().and_then(|w| w.view()) {
                    v.reload()
                }
            });
            let window = Rc::downgrade(self);
            let weak = count.downgrade();
            let weak_reload = reload.downgrade();
            glib::timeout_add_local(Duration::from_millis(400), move || {
                let (Some(w), Some(row), Some(btn)) =
                    (window.upgrade(), weak.upgrade(), weak_reload.upgrade())
                else {
                    return glib::ControlFlow::Break;
                };
                if row.is_mapped() {
                    btn.set_sensitive(!w.session.ads.compiling.get());
                    if let Some(v) = w.view() {
                        row.set_subtitle(&v.blocked_requests().to_string());
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        g.set_description(Some(&tr("Reload open pages after changing filters.")));
        let g = group(page, tr("Website Exceptions"));
        if private {
            g.set_description(Some(&tr(
                "New exceptions are forgotten when this private window closes.",
            )));
        }
        let window = Rc::downgrade(self);
        let parent = g.downgrade();
        let active = current.clone();
        entry(&g, tr("Add Website"), move |text| {
            let (Some(site), Some(w), Some(g)) =
                (ads::host(text), window.upgrade(), parent.upgrade())
            else {
                return false;
            };
            if w.session.filters().exceptions.contains(&site)
                || w.private_exceptions.all().contains(&site)
            {
                return false;
            }
            if active.as_ref() == Some(&site)
                && let Some(row) = active_row.upgrade()
            {
                row.set_active(true);
            } else {
                w.set_exception(&site, true);
                exception(&g, &w, site);
            }
            true
        });
        for site in sites {
            if current.as_ref() != Some(&site) {
                exception(&g, self, site);
            }
        }
        let g = group(page, tr("Filter Lists"));
        let s = self.session.clone();
        switch(
            &g,
            &tr("Update Automatically"),
            config.automatic,
            move |on| s.edit_filters(|c| c.automatic = on),
        )
        .set_subtitle(&tr("Check enabled lists every four days."));
        let update = adw::ActionRow::builder()
            .title(tr("Update Now"))
            .activatable(true)
            .build();
        update.add_suffix(&gtk::Image::from_icon_name("view-refresh-symbolic"));
        let s = self.session.clone();
        update.connect_activated(move |_| s.refresh_filters(true));
        let weak = update.downgrade();
        let s = self.session.clone();
        glib::timeout_add_local(Duration::from_millis(350), move || {
            let Some(row) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let busy = s.ads.refreshing.get() || s.ads.compiling.get();
            row.set_sensitive(!busy);
            row.set_subtitle(&if busy {
                tr("Updating filters…")
            } else {
                String::new()
            });
            glib::ControlFlow::Continue
        });
        g.add(&update);
        for (title, url) in &BUILT_INS[..2] {
            list_row(&g, &self.session, title, url, false);
        }
        let g = group(page, tr("Regional Lists"));
        for (title, url) in &BUILT_INS[2..] {
            list_row(&g, &self.session, title, url, false);
        }
        let g = group(page, tr("Custom Subscriptions"));
        g.set_description(Some(&tr("Only add HTTPS lists from publishers you trust.")));
        let parent = g.downgrade();
        let s = self.session.clone();
        entry(&g, tr("HTTPS List URL"), move |text| {
            let (Some(url), Some(p)) = (ads::subscription(text), parent.upgrade()) else {
                return false;
            };
            if BUILT_INS.iter().any(|(_, u)| *u == url) || s.filters().custom.contains(&url) {
                return false;
            }
            s.edit_filters(|c| {
                c.custom.insert(url.clone());
                c.lists.insert(url.clone());
            });
            list_row(&p, &s, &url, &url, true);
            true
        });
        for url in &config.custom {
            list_row(&g, &self.session, url, url, true);
        }
        let g = group(page, tr("Custom Rules"));
        g.set_description(Some(&tr(
            "One network or CSS hiding rule per line. Scriptlets are not supported.",
        )));
        let editor = gtk::TextView::builder()
            .monospace(true)
            .accepts_tab(false)
            .top_margin(10)
            .bottom_margin(10)
            .left_margin(10)
            .right_margin(10)
            .build();
        let buffer = editor.buffer();
        buffer.set_text(&config.rules);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&editor)
            .min_content_height(160)
            .css_classes(["card"])
            .build();
        g.add(&scroll);
        let save = adw::ActionRow::builder()
            .title(tr("Save Rules"))
            .activatable(true)
            .build();
        save.add_suffix(&gtk::Image::from_icon_name("document-save-symbolic"));
        let weak = save.downgrade();
        buffer.connect_changed(move |_| {
            if let Some(row) = weak.upgrade() {
                row.remove_css_class("error");
                row.set_subtitle("");
            }
        });
        let s = self.session.clone();
        save.connect_activated(move |r| {
            let rules = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            if let Some(line) = ads::invalid_line(&rules) {
                r.set_subtitle(&format!("{} {line}", tr("Invalid rule on line")));
                r.add_css_class("error");
                return;
            }
            s.edit_filters(|c| c.rules = rules);
            r.remove_css_class("error");
            r.set_subtitle(&tr("Rules saved"));
        });
        g.add(&save);
    }
}

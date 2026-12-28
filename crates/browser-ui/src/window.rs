use super::*;
use browser_engine::{Connection, Target};
pub(super) mod assistant;
mod site;
mod suspend;
mod tools;
pub(super) use suspend::Pressure;
mod tabs;
use gtk::Orientation::Vertical;
use std::collections::HashMap;

struct Tab {
    share_epoch: Cell<u64>,
    idle: suspend::Idle,
    page: adw::TabPage,
    container: gtk::Box,
    view: RefCell<Option<View>>,
    entry: RefCell<Entry>,
    back: Cell<bool>,
    forward: Cell<bool>,
    progress: Cell<f64>,
    generation: Cell<u64>,
    pending: Cell<bool>,
    snapshot: gtk::Picture,
    connection: RefCell<Connection>,
    awaiting_title: Cell<bool>,
    shortcuts: glib::WeakRef<gtk::FlowBox>,
}
pub(super) struct Window {
    pub win: adw::ApplicationWindow,
    pub(super) painted: Cell<bool>,
    pub mode: Mode,
    pub session: Rc<Session>,
    pub(super) private_exceptions: browser_engine::PrivateExceptions,
    profile: std::cell::OnceCell<Profile>,
    pub(super) scope: u64,
    bar: adw::TabBar,
    split: adw::OverlaySplitView,
    sidebar: gtk::ListBox,
    toggle: gtk::Button,
    panel: RefCell<Option<gtk::Popover>>,
    hover: RefCell<Option<gtk::Popover>>,
    timer: Cell<Option<glib::SourceId>>,
    hovered: RefCell<Option<adw::TabPage>>,
    closing: Cell<bool>,
    tabs: adw::TabView,
    pages: RefCell<HashMap<adw::TabPage, Rc<Tab>>>,
    location: gtk::Entry,
    back: gtk::Button,
    forward: gtk::Button,
    reload: gtk::Button,
    pub(super) indicator: downloads::Indicator,
    toast: adw::ToastOverlay,
    content: gtk::Overlay,
    find: std::cell::OnceCell<tools::Find>,
    zoom: std::cell::OnceCell<gtk::Button>,
    toolbar: adw::ToolbarView,
    overview: adw::TabOverview,
    label: adw::WindowTitle,
}
fn button(icon: &str, tip: &str, action: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tip)
        .action_name(format!("win.{action}"))
        .build()
}
impl Window {
    pub fn build(app: &adw::Application, session: Rc<Session>, mode: Mode) -> Rc<Self> {
        let win = adw::ApplicationWindow::builder()
            .application(app)
            .default_width(1080)
            .default_height(740)
            .title(tr("Web Browser"))
            .build();
        win.set_size_request(320, 260);
        if !matches!(mode, Mode::App(_)) {
            win.connect_realize(|w| {
                if let Some(t) = w
                    .surface()
                    .and_then(|s| s.downcast::<gdk4_wayland::WaylandToplevel>().ok())
                {
                    t.set_application_id("webbrowser");
                }
            });
        }
        if let Mode::App(id) = &mode {
            let name = apps::desktop_id(id);
            win.connect_realize(move |w| {
                if let Some(t) = w
                    .surface()
                    .and_then(|s| s.downcast::<gdk4_wayland::WaylandToplevel>().ok())
                {
                    t.set_application_id(&name)
                }
            });
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let scope = if mode == Mode::Browser {
            0
        } else {
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        };
        let profile = std::cell::OnceCell::new();
        let tabs = adw::TabView::new();
        let toolbar = adw::ToolbarView::new();
        let sidebar = gtk::ListBox::builder()
            .css_classes(["navigation-sidebar"])
            .build();
        let split = adw::OverlaySplitView::builder()
            .content(&toolbar)
            .min_sidebar_width(220.)
            .max_sidebar_width(280.)
            .show_sidebar(false)
            .build();
        let bar = adw::TabBar::builder().view(&tabs).autohide(true).build();
        let toggle = button(
            "sidebar-show-symbolic",
            &tr("Toggle Tab Sidebar"),
            "sidebar",
        );
        let overview = adw::TabOverview::builder()
            .view(&tabs)
            .child(&split)
            .enable_new_tab(true)
            .build();
        let toast = adw::ToastOverlay::new();
        toast.set_child(Some(&overview));
        win.set_content(Some(&toast));
        let header = adw::HeaderBar::new();
        let back = button("go-previous-symbolic", &tr("Back"), "back");
        let forward = button("go-next-symbolic", &tr("Forward"), "forward");
        let reload = button("view-refresh-symbolic", &tr("Reload"), "reload-or-stop");
        header.pack_start(&toggle);
        header.pack_start(&back);
        header.pack_start(&forward);
        header.pack_start(&reload);
        let location = gtk::Entry::builder()
            .hexpand(true)
            .placeholder_text(tr("Search or enter an address"))
            .input_purpose(gtk::InputPurpose::Url)
            .build();
        location.add_css_class("rounded");
        let label = adw::WindowTitle::new("", "");
        let menu = gio::Menu::new();
        let zoom = gio::MenuItem::new(None, None);
        zoom.set_attribute_value("custom", Some(&"zoom".to_variant()));
        let section = gio::Menu::new();
        section.append_item(&zoom);
        menu.append_section(None, &section);
        let library = gio::Menu::new();
        if !mode.minimal() {
            let clamp = adw::Clamp::builder()
                .maximum_size(760)
                .tightening_threshold(540)
                .child(&location)
                .build();
            header.set_title_widget(Some(&clamp));
            let new = button("tab-new-symbolic", &tr("New Tab"), "new");
            header.pack_start(&new);
            // Only the last matching breakpoint is applied. Leave room for
            // both the address entry and the live download indicator.
            for (condition, narrow) in [("max-width: 720sp", false), ("max-width: 440sp", true)] {
                let compact =
                    adw::Breakpoint::new(adw::BreakpointCondition::parse(condition).unwrap());
                compact.add_setter(&split, "collapsed", Some(&true.to_value()));
                for b in [&new, &forward] {
                    compact.add_setter(b, "visible", Some(&false.to_value()));
                }
                if narrow {
                    let layout = header
                        .settings()
                        .gtk_decoration_layout()
                        .unwrap_or_default();
                    let close = if layout
                        .split(':')
                        .next()
                        .is_some_and(|s| s.contains("close"))
                    {
                        "close:"
                    } else {
                        ":close"
                    };
                    compact.add_setter(&header, "decoration-layout", Some(&close.to_value()));
                }
                win.add_breakpoint(compact);
            }

            toolbar.add_top_bar(&header);
            toolbar.add_top_bar(&bar);
            let windows = gio::Menu::new();
            windows.append(Some(&tr("New Tab")), Some("win.new"));
            windows.append(Some(&tr("New Window")), Some("win.window"));
            windows.append(Some(&tr("New Private Window")), Some("win.private"));
            menu.append_section(None, &windows);

            library.append(Some(&tr("Bookmarks")), Some("win.bookmarks"));
            if mode == Mode::Browser {
                library.append(Some(&tr("History")), Some("win.history"));

                library.append(Some(&tr("Install as Web App…")), Some("win.install"));
            } else {
                header.pack_start(&gtk::Image::from_icon_name("user-not-tracked-symbolic"));
                win.add_css_class("private");
            }
            menu.append_section(None, &library);
        } else {
            header.set_title_widget(Some(&label));
            toolbar.add_top_bar(&header);
            menu.append(Some(&tr("Open in Browser")), Some("win.browser"));
        }
        let actions = gio::Menu::new();
        actions.append(Some(&tr("Downloads")), Some("win.downloads"));
        actions.append(Some(&tr("Reload")), Some("win.reload"));
        actions.append(Some(&tr("Stop Loading")), Some("win.stop"));
        actions.append(Some(&tr("Find in Page")), Some("win.find"));
        actions.append(Some(&tr("Fullscreen")), Some("win.fullscreen"));
        menu.append_section(None, &actions);
        if !mode.minimal() {
            let settings = gio::Menu::new();
            settings.append(Some(&tr("Unload Background Tabs…")), Some("win.unload"));
            settings.append(Some(&tr("Preferences")), Some("win.settings"));
            menu.append_section(None, &settings);
        }
        let main_menu = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text(tr("Main Menu"))
            .build();

        header.pack_end(&main_menu);
        if !mode.minimal() {
            let counter = adw::TabButton::builder()
                .view(&tabs)
                .tooltip_text(tr("Tab Overview"))
                .build();
            let weak = overview.downgrade();
            counter.connect_clicked(move |_| {
                if let Some(o) = weak.upgrade() {
                    o.set_open(true)
                }
            });
            header.pack_end(&counter);
        }
        let indicator = downloads::Indicator::new();
        header.pack_end(&indicator.button);
        let content = gtk::Overlay::builder().child(&tabs).build();
        toolbar.set_content(Some(&content));
        let w = Rc::new(Self {
            win,
            painted: Cell::default(),
            mode,
            session,
            profile,
            private_exceptions: Default::default(),
            scope,
            bar,
            split,
            sidebar,
            toggle,
            panel: RefCell::default(),
            hover: RefCell::default(),
            timer: Cell::default(),
            hovered: RefCell::default(),
            closing: Cell::default(),
            tabs,
            pages: RefCell::new(HashMap::new()),
            location,
            back,
            forward,
            reload,
            indicator,
            toast,
            content,
            find: Default::default(),
            zoom: Default::default(),
            toolbar,
            overview,
            label,
        });
        w.on_first_frame();
        w.indicator.connect(&w);
        w.connect();
        w.connect_tabs();
        w.connect_menu(&main_menu, menu, library);
        w.appearance();
        w
    }
    fn ensure_sidebar(self: &Rc<Self>) {
        if self.split.sidebar().is_some() {
            return;
        }
        let sidebar_view = adw::ToolbarView::new();
        let side_header = adw::HeaderBar::builder()
            .show_end_title_buttons(false)
            .title_widget(&adw::WindowTitle::new(&tr("Tabs"), ""))
            .build();
        side_header.pack_end(&button("tab-new-symbolic", &tr("New Tab"), "new"));
        sidebar_view.add_top_bar(&side_header);
        sidebar_view.set_content(Some(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&self.sidebar)
                .build(),
        ));
        self.split.set_sidebar(Some(&sidebar_view));
        for index in 0..self.tabs.n_pages() {
            self.attach_row(&self.tabs.nth_page(index), index);
        }
        self.select_row();
    }
    fn selected(&self) -> Option<Rc<Tab>> {
        self.pages
            .borrow()
            .get(&self.tabs.selected_page()?)
            .cloned()
    }
    pub fn entry(&self) -> Option<Entry> {
        Some(self.selected()?.entry.borrow().clone())
    }
    pub(super) fn view(&self) -> Option<View> {
        self.selected()?.view.borrow().clone()
    }
    pub fn message(&self, text: &str) {
        self.toast.add_toast(adw::Toast::new(text))
    }
    fn action(self: &Rc<Self>, name: &str, f: impl Fn(&Rc<Self>) + 'static) {
        let weak = Rc::downgrade(self);
        let a = gio::SimpleAction::new(name, None);
        let close_dialog = matches!(name, "close" | "escape");
        a.connect_activate(move |_, _| {
            if let Some(w) = weak.upgrade() {
                if let Some(dialog) = w.win.visible_dialog() {
                    if close_dialog {
                        dialog.close();
                    }
                    return;
                }
                f(&w)
            }
        });
        self.win.add_action(&a);
    }
    fn connect(self: &Rc<Self>) {
        macro_rules! on {
            (|$w:ident|$code:expr) => {{
                let weak = Rc::downgrade(self);
                move |_| {
                    if let Some($w) = weak.upgrade() {
                        $code
                    }
                }
            }};
        }
        self.action("downloads", |w| w.downloads());
        self.action("stop", |w| w.stop());
        self.action("escape", |w| {
            if w.overview.is_open() {
                w.overview.set_open(false)
            } else if w.split.is_collapsed() && w.split.shows_sidebar() {
                w.split.set_show_sidebar(false)
            } else if let Some(find) = w.find.get().filter(|f| f.open()) {
                find.close(true)
            } else if w.win.is_fullscreen() {
                w.fullscreen(false)
            } else if w.selected().is_some_and(|t| t.page.is_loading()) {
                w.stop()
            } else if let Some(v) = w.view() {
                v.widget().grab_focus();
                w.sync()
            }
        });
        self.action("close", |w| {
            if let Some(t) = w.selected() {
                w.tabs.close_page(&t.page)
            }
        });
        self.action("back", |w| {
            if let (Some(v), Some(t)) = (w.view(), w.selected()) {
                t.idle.travel(&t, &v, false)
            }
        });
        self.action("forward", |w| {
            if let (Some(v), Some(t)) = (w.view(), w.selected()) {
                t.idle.travel(&t, &v, true)
            }
        });
        self.action("reload", |w| w.reload());
        self.action("reload-or-stop", |w| {
            if w.selected().is_some_and(|t| t.page.is_loading()) {
                w.stop()
            } else {
                w.reload()
            }
        });
        self.action("fullscreen", |w| w.fullscreen(!w.win.is_fullscreen()));
        self.action("find", |w| w.show_find(None));
        self.action("find-next", |w| w.show_find(Some(true)));
        self.action("find-previous", |w| w.show_find(Some(false)));
        for (name, level) in [("in", 1), ("out", -1), ("reset", 0)] {
            self.action(name, move |w| {
                if let Some(v) = w.view() {
                    v.zoom(level);
                    w.update_zoom();
                }
            })
        }
        if !self.mode.minimal() {
            self.action("unload", |w| w.unload());
            self.action("new", |w| {
                w.add("");
            });
            self.action("location", |w| {
                w.location.grab_focus();
                w.location.select_region(0, -1);
            });
            self.action("window", |w| w.launch(Mode::Browser, vec![]));
            self.action("private", |w| w.launch(Mode::Private, vec![]));
            self.action("favorite", |w| w.bookmark());
            self.action("bookmarks", |w| w.library(true));
            self.action("settings", |w| w.settings());
            if self.mode == Mode::Browser {
                self.action("history", |w| w.library(false));
                self.action("install", |w| w.install());
            }
        } else {
            self.action("browser", |w| {
                if let Some(e) = w.entry()
                    && web_url(&e.uri).is_some()
                {
                    w.launch(Mode::Browser, vec![e.uri])
                }
            });
        }
        self.location.connect_activate(on!(|w| {
            let engine = w.session.engine();
            if let Some(url) = core::address(&w.location.text(), engine) {
                gtk::prelude::GtkWindowExt::set_focus(&w.win, None::<&gtk::Widget>);
                w.go(url.as_str())
            } else {
                w.message(&tr("Invalid address"))
            }
        }));
        let weak = Rc::downgrade(self);
        self.location.connect_icon_press(move |_, p| {
            if p == gtk::EntryIconPosition::Secondary
                && let Some(w) = weak.upgrade()
            {
                let _ =
                    gtk::prelude::WidgetExt::activate_action(&w.win, "win.reload-or-stop", None);
            } else if p == gtk::EntryIconPosition::Primary
                && let Some(w) = weak.upgrade()
            {
                w.site_information()
            }
        });
        let weak = Rc::downgrade(self);
        self.overview
            .connect_create_tab(move |_| weak.upgrade().unwrap().add(""));
        self.tabs.connect_selected_page_notify(on!(|w| {
            if let Some(e) = w.entry() {
                w.location.set_text(&e.uri);
                if !e.uri.is_empty()
                    && w.selected()
                        .is_some_and(|t| t.generation.get() > 0 && !t.pending.get())
                    && w.view().is_none()
                    && let Some(t) = w.selected()
                {
                    w.attach(&t, &e.uri);
                }
            }
            w.dismiss_panel();
            w.sync();
            if let Some(find) = w.find.get() {
                find.close(false);
            }
        }));
        let weak = Rc::downgrade(self);
        self.tabs.connect_page_detached(move |_, page, _| {
            if let Some(w) = weak.upgrade() {
                w.pages.borrow_mut().remove(page);
                if w.pages.borrow().is_empty() {
                    w.win.close();
                }
            }
        });
    }
    fn unload(self: &Rc<Self>) {
        let dialog = adw::AlertDialog::new(
            Some(&tr("Unload background tabs?")),
            Some(&tr(
                "Tabs will reload when you select them. Unsaved changes and media playback will be lost.",
            )),
        );
        dialog.add_response("cancel", &tr("Cancel"));
        dialog.add_response("unload", &tr("Unload Tabs"));
        let weak = Rc::downgrade(self);
        dialog.connect_response(Some("unload"), move |_, _| {
            if let Some(w) = weak.upgrade() {
                for t in w.pages.borrow().values() {
                    if Some(&t.page) != w.tabs.selected_page().as_ref()
                        && web_url(&t.entry.borrow().uri).is_some()
                        && t.view
                            .borrow()
                            .as_ref()
                            .is_some_and(|v| !w.session.downloads.uses(v.id()))
                        && let Some(v) = t.view.take()
                    {
                        t.container.remove(v.widget());
                        t.page.set_loading(false);
                        t.back.set(false);
                        t.forward.set(false);
                    }
                }
            }
        });
        dialog.present(Some(&self.win));
    }
    pub(super) fn launch(&self, mode: Mode, urls: Vec<String>) {
        if let Some(app) = self.win.application().and_downcast::<adw::Application>() {
            self.session.open(&app, mode, urls, true)
        }
    }
    fn fullscreen(self: &Rc<Self>, value: bool) {
        self.toolbar.set_reveal_top_bars(!value);
        if value {
            self.split.set_show_sidebar(false);
        } else {
            if let Some(v) = self.view() {
                v.exit_fullscreen()
            }
            self.appearance();
        }
        if value {
            self.win.fullscreen()
        } else {
            self.win.unfullscreen()
        }
    }
    fn bookmark(&self) {
        if let Some(e) = self.entry()
            && self.session.db.toggle(&e.uri, &e.title).is_ok()
        {
            self.bookmarks_changed()
        }
    }
    pub(super) fn bookmarks_changed(&self) {
        self.session
            .history_revision
            .set(self.session.history_revision.get() + 1);
        for w in self.session.windows.borrow().iter() {
            w.sync();
            w.refresh_shortcuts();
        }
    }
    pub(super) fn add_urls(self: &Rc<Self>, urls: Vec<String>) {
        let last = urls.len() - 1;
        for (i, url) in urls.into_iter().enumerate() {
            self.add_tab(&url, i == last, None);
        }
    }
    pub fn add(self: &Rc<Self>, url: &str) -> adw::TabPage {
        self.add_tab(url, true, None)
    }
    fn add_tab(self: &Rc<Self>, url: &str, select: bool, existing: Option<View>) -> adw::TabPage {
        let container = gtk::Box::new(Vertical, 0);
        let page = self.tabs.append(&container);
        let title = if self.mode == Mode::Private {
            tr("Private Browsing")
        } else {
            tr("New Tab")
        };
        page.set_title(&title);
        let t = Rc::new(Tab {
            idle: suspend::Idle::new(),
            page: page.clone(),
            container,
            view: RefCell::new(None),
            entry: RefCell::new(Entry {
                uri: url.into(),
                title: title.clone(),
            }),
            back: Cell::new(false),
            forward: Cell::new(false),
            progress: Cell::new(0.),
            share_epoch: Cell::new(0),
            generation: Cell::new(0),
            pending: Cell::default(),
            snapshot: gtk::Picture::builder()
                .hexpand(true)
                .vexpand(true)
                .can_shrink(true)
                .content_fit(gtk::ContentFit::Contain)
                .visible(false)
                .build(),
            connection: RefCell::default(),
            awaiting_title: Cell::default(),
            shortcuts: glib::WeakRef::new(),
        });
        self.pages.borrow_mut().insert(page.clone(), t.clone());
        if select {
            self.tabs.set_selected_page(&page);
        }
        if let Some(v) = existing {
            t.generation.set(1);
            let send = self.emitter(&t, 1);
            self.mount(&t, v.clone());
            v.listen(send);
        } else if url.is_empty() {
            self.start_page(&t, &title)
        } else {
            self.attach(&t, url)
        }
        self.watch_page(&t);
        if t.page.is_selected() {
            self.sync();
        }
        page
    }
    fn stop(&self) {
        if let Some(v) = self.view() {
            v.stop()
        } else if let Some(t) = self.selected() {
            t.pending.set(false);
            t.page.set_loading(false);
            self.sync()
        }
    }

    fn reload(self: &Rc<Self>) {
        if let Some(v) = self.view() {
            if v.paint_unavailable()
                && let Some(t) = self.selected()
            {
                let url = t.entry.borrow().uri.clone();
                if web_url(&url).is_some() {
                    self.attach(&t, &url);
                }
            } else {
                v.reload()
            }
        } else if let Some(t) = self.selected() {
            let url = t.entry.borrow().uri.clone();
            if !url.is_empty() {
                self.attach(&t, &url);
            }
        }
    }
    pub fn go(self: &Rc<Self>, url: &str) {
        if let Some(t) = self.selected() {
            if let Some(v) = self.view().filter(|v| !v.paint_unavailable()) {
                self.dismiss_panel();
                t.connection.take();
                t.entry.borrow_mut().uri = url.into();
                v.widget().grab_focus();
                self.sync();
                v.navigate(url)
            } else {
                self.attach(&t, url)
            }
        }
    }
    fn attach(self: &Rc<Self>, t: &Rc<Tab>, url: &str) {
        if !self.session.started.get()
            || !self.painted.get()
            || (self.mode != Mode::WebView && !self.session.ads.ready.get())
        {
            // A tab owns its latest intent. Closing or stopping it removes the work.
            t.entry.borrow_mut().uri = url.into();
            t.pending.set(true);
            t.page.set_loading(true);
            if self.painted.get() && t.page.is_selected() {
                self.sync();
            }
            if self.painted.get() {
                self.session.request_engine();
            }
            return;
        }
        self.attach_ready(t, url);
    }
    pub(super) fn pending(&self) -> bool {
        self.pages.borrow().values().any(|t| t.pending.get())
    }
    pub(super) fn resume(self: &Rc<Self>, ok: bool) {
        let mut tabs: Vec<_> = self
            .pages
            .borrow()
            .values()
            .filter(|t| t.pending.get())
            .cloned()
            .collect();
        tabs.sort_by_key(|t| (!t.page.is_selected(), self.tabs.page_position(&t.page)));
        for t in tabs {
            t.pending.set(false);
            t.page.set_loading(false);
            if ok {
                let url = t.entry.borrow().uri.clone();
                self.attach_ready(&t, &url);
            }
        }
        self.sync();
    }
    fn attach_ready(self: &Rc<Self>, t: &Rc<Tab>, url: &str) {
        if self.profile.get().is_none() {
            let profile = match &self.mode {
                Mode::Browser => Some(Profile::normal()),
                Mode::App(id) => Profile::isolated(apps::profile(id).as_deref()),
                Mode::Private => Profile::private(self.private_exceptions.clone()),
                Mode::WebView => Profile::webview(),
            };
            let Some(profile) = profile else {
                self.message(&tr("Could not open this page"));
                return;
            };
            let _ = self.profile.set(profile);
        }
        t.entry.borrow_mut().uri = url.into();
        let generation = t.generation.get() + 1;
        t.generation.set(generation);
        let direct = self.session.direct.get()
            && browser_engine::can_capture(self.win.surface().as_ref())
            && !t
                .view
                .borrow()
                .as_ref()
                .is_some_and(View::paint_unavailable);
        if let Some(view) = View::new(
            url,
            self.profile.get().unwrap(),
            &self.session.policy.borrow(),
            direct,
            self.session.low,
            self.emitter(t, generation),
        ) {
            self.mount(t, view);
        } else {
            self.message(&tr("Could not open this page"))
        }
    }
    fn mount(&self, t: &Tab, v: View) {
        while let Some(c) = t.container.first_child() {
            t.container.remove(&c)
        }
        t.container.append(&t.snapshot);
        t.page.set_indicator_icon(None::<&gio::Icon>);
        t.page.set_indicator_tooltip("");
        if t.page.is_selected() {
            if let Some(tex) = t.snapshot.paintable().and_downcast::<gtk::gdk::Texture>() {
                v.restore_preview(tex)
            }
            t.snapshot.set_visible(false);
            t.snapshot.set_paintable(None::<&gtk::gdk::Texture>);
        }
        v.widget().set_visible(t.page.is_selected());
        t.container.append(v.widget());
        if t.page.is_selected() {
            if !gtk::prelude::GtkWindowExt::focus(&self.win)
                .is_some_and(|f| f == self.location || f.is_ancestor(&self.location))
            {
                v.widget().grab_focus();
            }
        } else {
            v.prepare_preview();
        }
        t.view.replace(Some(v));
    }
    fn emitter(self: &Rc<Self>, t: &Rc<Tab>, generation: u64) -> impl Fn(Event) + 'static {
        let weak = Rc::downgrade(self);
        let tab = Rc::downgrade(t);
        let session = Rc::downgrade(&self.session);
        let scope = self.scope;
        // Downloads outlive the tab while the session retains the CEF host.
        let source = Cell::new(None);
        move |event| {
            let (weak, tab) = (weak.clone(), tab.clone());
            if let Event::Transfer(transfer) = event {
                let host = tab
                    .upgrade()
                    .filter(|t| t.generation.get() == generation)
                    .and_then(|t| t.view.borrow().clone());
                if let Some(v) = &host {
                    source.set(Some(v.id()))
                }
                if let Some(id) = source.get() {
                    let session = session.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(s) = session.upgrade() {
                            s.transfer(id, scope, host, transfer)
                        }
                    });
                }
                return;
            }
            glib::idle_add_local_once(move || {
                if let (Some(w), Some(t)) = (weak.upgrade(), tab.upgrade())
                    && t.generation.get() == generation
                    && t.view.borrow().is_some()
                {
                    w.event(&t, event)
                }
            });
        }
    }
    pub(super) fn open_target(self: &Rc<Self>, url: &str, target: Target, existing: Option<View>) {
        if existing.is_none() && web_url(url).is_none() {
            return;
        }
        match target {
            Target::Save => {
                if let Some(v) = self.view() {
                    v.download(url)
                }
            }
            Target::Private => self.launch(Mode::Private, vec![url.into()]),
            Target::Window if existing.is_none() => {
                self.launch(self.mode.clone(), vec![url.into()])
            }
            _ if self.mode.minimal() || target == Target::Window => {
                if let Some(app) = self.win.application().and_downcast::<adw::Application>() {
                    let w = Window::build(&app, self.session.clone(), self.mode.clone());
                    self.session.windows.borrow_mut().push(w.clone());
                    w.add_tab(url, true, existing);
                    w.win.present();
                }
            }
            _ => {
                self.add_tab(url, target != Target::Background, existing);
            }
        }
    }
    pub(super) fn confirm_stop(&self, done: impl Fn() + 'static) {
        let d = adw::AlertDialog::new(
            Some(&tr("Cancel active downloads?")),
            Some(&tr("Closing now will stop unfinished downloads.")),
        );
        d.add_response("keep", &tr("Keep Downloading"));
        d.add_response("cancel", &tr("Cancel Downloads"));
        d.set_response_appearance("cancel", adw::ResponseAppearance::Destructive);
        d.connect_response(Some("cancel"), move |_, _| done());
        d.present(Some(&self.win));
    }
    fn event(self: &Rc<Self>, t: &Rc<Tab>, event: Event) {
        let active = self.tabs.selected_page().as_ref() == Some(&t.page);
        match event {
            Event::FindResult(result) => {
                if active && let Some(find) = self.find.get() {
                    find.result(result);
                }
                return;
            }
            Event::Idle(token, scroll) => self.suspend(t, token, scroll),
            Event::Context(ctx) => {
                if active {
                    self.context(ctx)
                }
            }
            Event::Script {
                origin,
                message,
                cancel,
                prompt,
                done,
            } => {
                if active {
                    self.script(&origin, &message, cancel, prompt, done)
                } else {
                    done(false, "")
                }
            }
            Event::Title(s) => {
                if !s.is_empty() {
                    t.page.set_title(&s);
                    t.entry.borrow_mut().title = s;
                    if t.awaiting_title.replace(false) {
                        let e = t.entry.borrow();
                        let _ = self.session.db.retitle(&e.uri, &e.title);
                    }
                }
            }
            Event::Address(s) => {
                t.share_epoch.set(t.share_epoch.get() + 1);
                if active {
                    self.dismiss_panel()
                }
                if t.entry.borrow().uri != s {
                    t.connection.take();
                    t.page.set_icon(None::<&gio::Icon>);
                }
                t.entry.borrow_mut().uri = s;
            }
            Event::Progress(n) => {
                t.progress.set(n);
                if active {
                    self.location
                        .set_progress_fraction(if n < 1. { n } else { 0. });
                }
                return;
            }
            Event::Loading(state, back, next) => {
                if state {
                    t.share_epoch.set(t.share_epoch.get() + 1);
                }
                t.awaiting_title.set(false);
                t.page.set_loading(state);
                t.back.set(back);
                t.forward.set(next);
                if state {
                    t.idle.reset();
                    t.connection.take();
                    if active {
                        if let Some(find) = self.find.get() {
                            find.close(false);
                        }
                        self.dismiss_panel()
                    }
                } else if let Some(v) = t.view.borrow().as_ref() {
                    let info = v.connection(false);
                    t.idle.loaded(t, v, &info.url);
                    if !info.url.is_empty() && web_url(&info.url).is_some() {
                        t.entry.borrow_mut().uri = info.url.clone();
                    }
                    if !t.connection.borrow().error
                        || info.secure
                        || t.connection.borrow().url != info.url && !info.url.is_empty()
                    {
                        t.connection.replace(info);
                    }
                }
                if !state && self.mode == Mode::Browser && !t.connection.borrow().error {
                    let e = t.entry.borrow();
                    let _ = self.session.db.visit(&e.uri, &e.title);
                    t.awaiting_title.set(true);
                }
            }
            Event::Popup(v, target) => {
                self.open_target("", target, Some(v));
                return;
            }
            Event::Link(url, target) => {
                self.open_target(&url, target, None);
                return;
            }
            Event::Icon(icon) => {
                t.page.set_icon(Some(&icon));
                return;
            }
            Event::Preview(texture) => {
                if !active {
                    t.snapshot.set_paintable(Some(&texture));
                    t.snapshot.set_visible(true);
                    t.page.invalidate_thumbnail();
                    self.session.schedule_trim();
                }
                return;
            }
            Event::ImageError => self.message(&tr("Could not copy image")),
            Event::CertificateError(url, cert) => {
                if url == t.entry.borrow().uri {
                    let certificate = cert.or_else(|| t.connection.borrow_mut().certificate.take());
                    t.connection.replace(Connection {
                        url,
                        error: true,
                        certificate,
                        ..Default::default()
                    });
                }
            }
            Event::Closed => {
                self.tabs.close_page(&t.page);
                return;
            }
            Event::Fullscreen(on) => {
                if active {
                    self.fullscreen(on)
                }
            }
            Event::PaintUnavailable => {
                // A stock CEF view cannot change capture mode. Keep its page
                // alive and let the user reload, never replay a request here.
                if let Some(v) = t.view.borrow().as_ref() {
                    let retry = gtk::Button::builder()
                        .label(tr("Reload"))
                        .action_name("win.reload")
                        .halign(gtk::Align::Center)
                        .css_classes(["pill", "suggested-action"])
                        .build();
                    retry.set_visible(web_url(&t.entry.borrow().uri).is_some());
                    let failure = adw::StatusPage::builder()
                        .title(tr("Could not display this page"))
                        .description(tr("Reload to use software frame transfer."))
                        .icon_name("dialog-warning-symbolic")
                        .child(&retry)
                        .css_classes(["background"])
                        .build();
                    v.widget().add_overlay(&failure);
                }
            }
            Event::Failure(msg) => {
                t.connection.borrow_mut().secure = false;
                self.message(&msg)
            }
            Event::Save(req) => {
                if let Some(v) = t.view.borrow().clone() {
                    self.save(v, req)
                }
            }
            Event::Transfer(_) => unreachable!(),
        }
        if active {
            self.sync();
        }
    }
    pub(super) fn dismiss_transient(&self) {
        self.cancel_hover();
        self.dismiss_panel();
    }
    fn sync(&self) {
        let Some(t) = self.selected() else { return };
        let e = t.entry.borrow();
        self.win.set_title(Some(&e.title));
        self.label.set_title(&e.title);
        self.label.set_subtitle(
            &web_url(&e.uri)
                .map(|u| u.origin().ascii_serialization())
                .unwrap_or_default(),
        );
        let web = t.view.borrow().is_some();
        for (key, enabled) in [
            ("reload", web || !e.uri.is_empty()),
            ("find", web),
            ("find-next", web),
            ("find-previous", web),
            ("in", web),
            ("out", web),
            ("reset", web),
            ("back", t.back.get()),
            ("forward", t.forward.get()),
            ("stop", t.page.is_loading()),
            ("favorite", web_url(&e.uri).is_some()),
            ("install", web_url(&e.uri).is_some()),
        ] {
            if let Some(action) = self
                .win
                .lookup_action(key)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(enabled)
            }
        }
        self.back.set_sensitive(t.back.get());
        self.forward.set_sensitive(t.forward.get());
        self.reload.set_sensitive(web || !e.uri.is_empty());
        self.reload.set_icon_name(if t.page.is_loading() {
            "process-stop-symbolic"
        } else {
            "view-refresh-symbolic"
        });
        if self.location.text().as_str() != e.uri
            && !gtk::prelude::GtkWindowExt::focus(&self.win)
                .is_some_and(|f| f == self.location || f.is_ancestor(&self.location))
        {
            self.location.set_text(&e.uri);
        }
        self.reload.set_tooltip_text(Some(&if t.page.is_loading() {
            tr("Stop Loading")
        } else {
            tr("Reload")
        }));
        self.location
            .set_icon_activatable(gtk::EntryIconPosition::Primary, !e.uri.is_empty());
        self.location.set_icon_tooltip_text(
            gtk::EntryIconPosition::Primary,
            (!e.uri.is_empty())
                .then(|| tr("Site Information"))
                .as_deref(),
        );
        let c = t.connection.borrow();
        self.location
            .set_primary_icon_name(Some(if e.uri == c.url && c.secure {
                "channel-secure-symbolic"
            } else if e.uri.starts_with("file:") {
                "text-x-generic-symbolic"
            } else if e.uri.is_empty() {
                "system-search-symbolic"
            } else {
                "channel-insecure-symbolic"
            }));
        let inline = !self.reload.is_visible() && !e.uri.is_empty();
        self.location
            .set_secondary_icon_name(self.reload.icon_name().filter(|_| inline).as_deref());
        self.location
            .set_icon_activatable(gtk::EntryIconPosition::Secondary, inline);
        self.location.set_icon_tooltip_text(
            gtk::EntryIconPosition::Secondary,
            self.reload.tooltip_text().filter(|_| inline).as_deref(),
        );
        self.location.set_progress_fraction(if t.page.is_loading() {
            t.progress.get()
        } else {
            0.
        });
    }
}

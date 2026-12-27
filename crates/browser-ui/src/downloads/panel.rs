use super::*;
use std::time::Duration;

#[derive(Default, Clone, Copy)]
struct Progress {
    count: usize,
    paused: usize,
    speed: i64,
    received: i64,
    total: i64,
    unknown: bool,
    failed: bool,
}
impl Progress {
    fn add(&mut self, received: i64, total: i64, speed: i64, paused: bool) {
        self.count += 1;
        self.paused += usize::from(paused);
        self.unknown |= total <= 0;
        self.received = self.received.saturating_add(received);
        self.total = self.total.saturating_add(total);
        self.speed = self.speed.saturating_add(speed)
    }
    fn fraction(self) -> Option<f64> {
        (!self.unknown && self.total > 0)
            .then(|| (self.received as f64 / self.total as f64).clamp(0., 1.))
    }
}
pub(in crate::downloads) struct Panel {
    model: gio::ListStore,
    view: gtk::ListView,
    empty: adw::StatusPage,
    live: Cell<u32>,
    query: RefCell<Option<(String, u32, u64)>>,
    page: RefCell<core::ReadRequest>,
    next: Cell<Option<(i64, i64)>>,
    busy: Cell<bool>,
    generation: Cell<u64>,
    last_day: RefCell<String>,
    filter: adw::ToggleGroup,
    search: gtk::SearchEntry,
    compact: bool,
    bulk: Option<BulkActions>,
}
struct BulkActions {
    pause: gio::SimpleAction,
    resume: gio::SimpleAction,
    clear: gio::SimpleAction,
}
struct Record {
    live: Option<Key>,
    identity: String,
    archived: Option<Entry>,
    day: String,
    bound: RefCell<Option<Row>>,
}

struct Row {
    state: State,
    row: adw::ActionRow,
    meter: gtk::ProgressBar,
}
pub(crate) struct Indicator {
    pub(crate) button: gtk::MenuButton,
    icon: gtk::Image,
    ring: gtk::DrawingArea,
    progress: Rc<Cell<Progress>>,
    pending: Cell<bool>,
    hide: Cell<Option<glib::SourceId>>,
    popup: gtk::Popover,
    quick: std::cell::OnceCell<Panel>,
    manager: RefCell<Option<Panel>>,
    animating: Cell<bool>,
}
fn tool(icon: &str, label: String) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(label)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular"])
        .build()
}
impl Indicator {
    pub(crate) fn new() -> Self {
        let icon = gtk::Image::from_icon_name("folder-download-symbolic");
        icon.set_pixel_size(13);
        let ring = gtk::DrawingArea::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .content_width(22)
            .content_height(22)
            .build();
        let progress = Rc::new(Cell::new(Progress::default()));
        let current = progress.clone();
        ring.set_draw_func(move |area, c, w, h| {
            let p = current.get();
            if p.count == 0 {
                return;
            }
            let color = area.color();
            let tau = std::f64::consts::TAU;
            let (x, y) = (w as f64 / 2., h as f64 / 2.);
            let mut start = -tau / 4.;
            let arc = |a: f64, b: f64, alpha: f64| {
                c.set_line_width(2.);
                c.set_source_rgba(
                    color.red().into(),
                    color.green().into(),
                    color.blue().into(),
                    alpha,
                );
                c.arc(x, y, x.min(y) - 1., a, b);
                let _ = c.stroke();
            };
            arc(0., tau, 0.22);
            if p.unknown && p.count != p.paused && area.settings().is_gtk_enable_animations() {
                start += glib::monotonic_time() as f64 / 1e6 * tau;
            }
            arc(start, start + tau * p.fraction().unwrap_or(0.28), 1.);
        });
        let overlay = gtk::Overlay::builder().child(&ring).build();
        overlay.add_overlay(&icon);
        let popup = gtk::Popover::builder().has_arrow(false).build();
        let button = gtk::MenuButton::builder()
            .child(&overlay)
            .css_classes(["flat", "circular"])
            .popover(&popup)
            .tooltip_text(tr("Downloads"))
            .visible(false)
            .build();
        Self {
            button,
            icon,
            ring,
            progress,
            pending: Cell::default(),
            hide: Cell::default(),
            popup,
            quick: Default::default(),
            manager: RefCell::default(),
            animating: Cell::default(),
        }
    }
    pub(crate) fn connect(&self, w: &Rc<Window>) {
        let weak = Rc::downgrade(w);
        self.popup.connect_show(move |_| {
            if let Some(w) = weak.upgrade()
                && w.indicator.quick.get().is_none()
            {
                w.indicator.setup_popup(&w);
            }
        });
        self.refresh(w);
    }
    fn setup_popup(&self, w: &Rc<Window>) {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.set_width_request(400);
        let width = w.win.downgrade();
        root.connect_map(move |panel| {
            if let Some(win) = width.upgrade() {
                panel.set_width_request((win.width() - 32).clamp(280, 400));
            }
        });
        let header = gtk::CenterBox::new();
        header.set_center_widget(Some(
            &gtk::Label::builder()
                .label(tr("Downloads"))
                .css_classes(["heading"])
                .build(),
        ));
        let folder = tool("folder-open-symbolic", tr("Open Downloads Folder"));
        let weak = Rc::downgrade(w);
        folder.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.open_folder()
            }
        });
        header.set_end_widget(Some(&folder));
        root.append(&header);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&self.quick.get_or_init(|| Panel::new(w, true)).scroll());
        let all = gtk::Button::builder()
            .label(tr("Show All Downloads"))
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(4)
            .margin_end(4)
            .build();
        let weak = Rc::downgrade(w);
        all.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.downloads()
            }
        });
        root.append(&all);
        self.popup.set_child(Some(&root));
        let weak = Rc::downgrade(w);
        self.popup.connect_map(move |_| {
            if let Some(w) = weak.upgrade() {
                w.acknowledge();
                w.indicator.refresh(&w)
            }
        });
        let weak = Rc::downgrade(w);
        self.popup.connect_closed(move |_| {
            if let Some(w) = weak.upgrade() {
                w.indicator.schedule(&w)
            }
        });
        self.refresh(w);
    }
    pub(crate) fn schedule(&self, w: &Rc<Window>) {
        if self.pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(w);
        glib::timeout_add_local_once(Duration::from_millis(120), move || {
            if let Some(w) = weak.upgrade() {
                w.indicator.pending.set(false);
                w.indicator.refresh(&w)
            }
        });
    }
    fn refresh(&self, w: &Rc<Window>) {
        let map = w.session.downloads.0.borrow();
        let mut p = Progress::default();
        let mut until = 0;
        for e in map.values().filter(|e| e.scope == w.scope) {
            let d = &e.data;
            if e.host.is_some() {
                p.add(d.received, d.total, e.speed(), e.state() == State::Paused);
            } else {
                p.failed |= e.unread;
                if matches!(e.state(), State::Complete | State::Interrupted(_)) {
                    until = until.max(d.updated + 10);
                }
            }
        }
        let wait = (until - now()).clamp(0, 10);
        let active = p.count > 0;
        let open = self.popup.is_mapped();
        let visible = active || p.failed || wait > 0 || open;
        self.button.set_visible(visible);
        if let Some(id) = self.hide.take() {
            id.remove()
        }
        if !active && !p.failed && !open && wait > 0 {
            let weak = Rc::downgrade(w);
            self.hide.set(Some(glib::timeout_add_local_once(
                Duration::from_secs(wait as u64),
                move || {
                    if let Some(w) = weak.upgrade() {
                        w.indicator.hide.take();
                        w.indicator.refresh(&w);
                    }
                },
            )));
        }
        self.progress.set(p);
        self.ring.queue_draw();
        if active
            && p.unknown
            && p.count != p.paused
            && self.ring.settings().is_gtk_enable_animations()
            && !self.animating.replace(true)
        {
            let weak = Rc::downgrade(w);
            self.ring.add_tick_callback(move |a, _| {
                let Some(w) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let p = w.indicator.progress.get();
                if p.count == p.paused || !p.unknown || !a.settings().is_gtk_enable_animations() {
                    w.indicator.animating.set(false);
                    return glib::ControlFlow::Break;
                }
                a.queue_draw();
                glib::ControlFlow::Continue
            });
        }
        let (icon, tip) = if active {
            let icon = if p.paused == p.count {
                "media-playback-pause-symbolic"
            } else {
                "folder-download-symbolic"
            };
            let detail = p
                .fraction()
                .map(|f| format!("{:.0}%", 100. * f))
                .unwrap_or_else(|| size(p.received).to_string());
            (
                icon,
                format!(
                    "{} ({}) · {} · {}/s",
                    tr("Downloads"),
                    p.count,
                    detail,
                    size(p.speed)
                ),
            )
        } else if p.failed {
            ("dialog-warning-symbolic", tr("Download failed"))
        } else {
            ("object-select-symbolic", tr("Download complete"))
        };
        self.icon.set_icon_name(Some(icon));
        self.icon.set_pixel_size(if active { 13 } else { 16 });
        self.button.set_tooltip_text(Some(&tip));
        self.button.remove_css_class("error");
        self.button.remove_css_class("accent");
        if p.failed {
            self.button.add_css_class("error")
        } else if active {
            self.button.add_css_class("accent")
        }
        drop(map);
        if open && let Some(panel) = self.quick.get() {
            panel.refresh(w)
        }
        if let Some(manager) = self.manager.borrow().as_ref() {
            manager.refresh(w)
        }
    }
}

fn size(n: i64) -> glib::GString {
    glib::format_size(n.max(0) as u64)
}
fn failure(code: i32) -> String {
    match code {
        -1 => tr("Interrupted"),
        2 => tr("Access denied"),
        3 => tr("Not enough disk space"),
        5 => tr("Filename too long"),
        6 => tr("File too large"),
        7 | 11 | 12 => tr("Blocked for safety"),
        20..=29 => tr("Network error"),
        30..=39 => tr("Server error"),
        _ => format!("{} ({code})", tr("Download failed")),
    }
}
fn subtitle(e: &Entry, compact: bool) -> String {
    let d = &e.data;
    let speed = e.speed();
    match e.state() {
        State::Running => {
            let mut s = if d.total > 0 {
                let percent = (100. * d.received as f64 / d.total as f64).clamp(0., 100.);
                if compact {
                    format!("{percent:.0}% · {}", size(d.total))
                } else {
                    format!("{percent:.0}% · {} / {}", size(d.received), size(d.total))
                }
            } else {
                size(d.received).to_string()
            };
            if speed > 0 {
                s.push_str(&format!(" · {}/s", size(speed)));
                if !compact && d.total > d.received {
                    let seconds = (d.total - d.received) / speed;
                    s.push_str(&format!(
                        " · {}:{:02} {}",
                        seconds / 60,
                        seconds % 60,
                        tr("remaining")
                    ));
                }
            }
            s
        }
        State::Complete => {
            if d.site.is_empty() {
                d.path.clone()
            } else {
                format!("{} · {}", size(d.received), d.site)
            }
        }
        State::Cancelled => tr("Download cancelled"),
        State::Paused => format!("{} · {}", tr("Paused"), size(d.received)),
        State::Interrupted(code) => failure(code),
    }
}
/// Keep action names local to each menu so recycled rows never share a target.
fn options() -> (gtk::MenuButton, gio::Menu, gio::SimpleActionGroup) {
    let menu = gio::Menu::new();
    let button = gtk::MenuButton::builder()
        .menu_model(&menu)
        .icon_name("view-more-symbolic")
        .tooltip_text(tr("More Options"))
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular"])
        .build();
    let actions = gio::SimpleActionGroup::new();
    button.insert_action_group("downloads", Some(&actions));
    (button, menu, actions)
}
fn menu_action(
    w: &Rc<Window>,
    menu: &gio::Menu,
    group: &gio::SimpleActionGroup,
    name: &str,
    label: String,
    run: impl Fn(&Rc<Window>) + 'static,
) -> gio::SimpleAction {
    let action = gio::SimpleAction::new(name, None);
    let weak = Rc::downgrade(w);
    action.connect_activate(move |_, _| {
        if let Some(w) = weak.upgrade() {
            run(&w)
        }
    });
    group.add_action(&action);
    menu.append(Some(&label), Some(&format!("downloads.{name}")));
    action
}
fn add_button(
    buttons: &gtk::Box,
    w: &Rc<Window>,
    icon: &str,
    label: String,
    run: impl Fn(&Rc<Window>) + 'static,
) {
    let button = tool(icon, label);
    let weak = Rc::downgrade(w);
    button.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            run(&w)
        }
    });
    buttons.append(&button);
}
fn add_retry(buttons: &gtk::Box, w: &Rc<Window>, source: String) {
    if !source.is_empty() {
        add_button(buttons, w, "view-refresh-symbolic", tr("Retry"), move |w| {
            w.retry(&source)
        });
    }
}
impl Row {
    fn new(w: &Rc<Window>, key: Key, e: &Entry, compact: bool) -> Self {
        let d = &e.data;
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title_lines(1)
            .subtitle_lines(if compact { 1 } else { 2 })
            .build();
        let kind = if d.mime.is_empty() {
            gio::content_type_guess(Some(&e.path), None::<&[u8]>).0
        } else {
            d.mime.as_str().into()
        };
        let state = e.state();
        let icon = if matches!(state, State::Interrupted(_)) {
            let icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
            icon.add_css_class("warning");
            icon
        } else {
            gtk::Image::from_gicon(&gio::content_type_get_icon(&kind))
        };
        icon.set_pixel_size(if compact { 28 } else { 36 });
        row.add_prefix(&icon);
        let meter = gtk::ProgressBar::new();
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        row.add_suffix(&buttons);
        if state.active() {
            let (icon, label) = if state == State::Paused {
                ("media-playback-start-symbolic", tr("Resume"))
            } else {
                ("media-playback-pause-symbolic", tr("Pause"))
            };
            add_button(&buttons, w, icon, label, move |w| {
                w.control(Some(key), None)
            });
            add_button(
                &buttons,
                w,
                "process-stop-symbolic",
                tr("Cancel"),
                move |w| w.control(Some(key), Some(State::Cancelled)),
            );
        } else if state == State::Complete {
            let weak = Rc::downgrade(w);
            let target = row.downgrade();
            let buttons = buttons.clone();
            let file = gio::File::for_path(&e.path);
            let src = d.source.clone();
            glib::spawn_future_local(async move {
                let exists = file
                    .query_info_future(
                        "standard::type",
                        gio::FileQueryInfoFlags::NONE,
                        glib::Priority::DEFAULT,
                    )
                    .await
                    .is_ok_and(|info| info.file_type() == gio::FileType::Regular);
                let (Some(row), Some(w)) = (target.upgrade(), weak.upgrade()) else {
                    return;
                };
                if exists {
                    let location = file.clone();
                    add_button(
                        &buttons,
                        &w,
                        "folder-open-symbolic",
                        tr("Show in Folder"),
                        move |w| w.open_download(&location, true),
                    );
                    row.set_activatable(true);
                    row.update_property(&[gtk::accessible::Property::Description(&tr(
                        "Open File",
                    ))]);
                    row.connect_activated(move |_| {
                        if let Some(w) = weak.upgrade() {
                            w.open_download(&file, false)
                        }
                    });
                } else {
                    row.set_subtitle(&tr("File no longer available"));
                    icon.set_icon_name(Some("dialog-warning-symbolic"));
                    icon.add_css_class("warning");
                    add_retry(&buttons, &w, src);
                }
            });
        } else {
            add_retry(&buttons, w, d.source.clone());
        }
        if !compact && (!d.source.is_empty() || !state.active()) {
            let (more, menu, actions) = options();
            if !d.source.is_empty() {
                let src = d.source.clone();
                menu_action(
                    w,
                    &menu,
                    &actions,
                    "copy",
                    tr("Copy Download Address"),
                    move |w| w.win.clipboard().set_text(&src),
                );
            }
            if !state.active() {
                let id = d.id.clone();
                menu_action(
                    w,
                    &menu,
                    &actions,
                    "remove",
                    tr("Remove from History"),
                    move |w| w.remove_records(Some(&id)),
                );
            }
            row.add_suffix(&more);
        }
        row.set_tooltip_text(Some(&format!("{}\n{}", d.path, d.site)));
        Self { state, row, meter }
    }
    fn update(&self, e: &Entry, compact: bool) {
        self.row.set_title(&e.data.name);
        let mut sub = subtitle(e, compact);
        if !e.state().active() && e.data.source.is_empty() && e.state() != State::Complete {
            sub.push_str(&format!(
                " · {}",
                tr("Download again from the original page")
            ));
        }
        self.row.set_subtitle(&sub);
        if e.data.total > 0 {
            self.meter
                .set_fraction((e.data.received as f64 / e.data.total as f64).clamp(0., 1.))
        } else if e.state() == State::Running {
            self.meter.pulse()
        }
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        self.page.borrow().cancel();
    }
}

fn day_label(at: i64) -> String {
    let Ok(date) = glib::DateTime::from_unix_local(at) else {
        return String::new();
    };
    if let Ok(today) = glib::DateTime::now_local() {
        if date.ymd() == today.ymd() {
            return tr("Today");
        }
        if today.add_days(-1).is_ok_and(|y| y.ymd() == date.ymd()) {
            return tr("Yesterday");
        }
    }
    date.format("%x").map(|d| d.to_string()).unwrap_or_default()
}

impl Panel {
    fn new(w: &Rc<Window>, compact: bool) -> Self {
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
            let label = gtk::Label::builder()
                .xalign(0.)
                .css_classes(["heading"])
                .margin_top(12)
                .margin_bottom(8)
                .build();
            container.append(&label);
            let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
            if !compact {
                body.add_css_class("card");
                container.set_margin_bottom(6);
                container.set_margin_start(18);
                container.set_margin_end(18);
            }
            container.append(&body);
            item.set_child(Some(&container));
            item.set_activatable(false);
        });
        let weak = Rc::downgrade(w);
        factory.connect_bind(move |_, object| {
            let Some(w) = weak.upgrade() else { return };
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let obj = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
            let record = obj.borrow::<Record>();
            let map = w.session.downloads.0.borrow();
            let Some(e) = record.archived.as_ref().or_else(|| map.get(&record.live?)) else {
                return;
            };
            let row = Row::new(&w, record.live.unwrap_or_default(), e, compact);
            row.update(e, compact || w.win.width() < 500);
            let container = item.child().and_downcast::<gtk::Box>().unwrap();
            let label = container
                .first_child()
                .and_downcast::<gtk::Label>()
                .unwrap();
            label.set_text(&record.day);
            label.set_visible(!record.day.is_empty());
            let body = container.last_child().and_downcast::<gtk::Box>().unwrap();
            let list = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .css_classes(["download-row"])
                .build();
            list.append(&row.row);
            body.append(&list);
            if e.state().active() {
                row.meter.set_margin_start(if compact { 56 } else { 64 });
                row.meter.set_margin_end(16);
                row.meter.set_margin_bottom(12);
                body.append(&row.meter);
            }
            record.bound.replace(Some(row));
        });
        factory.connect_unbind(|_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let container = item.child().and_downcast::<gtk::Box>().unwrap();
            let body = container.last_child().and_downcast::<gtk::Box>().unwrap();
            while let Some(child) = body.first_child() {
                body.remove(&child);
            }
            if let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() {
                obj.borrow::<Record>().bound.take();
            }
        });
        let view = gtk::ListView::new(
            Some(gtk::NoSelection::new(Some(model.clone()))),
            Some(factory),
        );
        view.add_css_class("download-list");
        view.set_margin_bottom(if compact { 0 } else { 12 });
        let empty = adw::StatusPage::builder()
            .icon_name("folder-download-symbolic")
            .title(tr("No downloads"))
            .visible(false)
            .build();
        if compact {
            empty.add_css_class("compact");
        }
        let filter = adw::ToggleGroup::builder().can_shrink(true).build();
        if !compact {
            for label in [tr("All"), tr("Downloading"), tr("Completed"), tr("Failed")] {
                filter.add(adw::Toggle::builder().label(&label).tooltip(&label).build());
            }
            filter.set_active(0);
        }
        let search = gtk::SearchEntry::builder()
            .hexpand(true)
            .width_chars(8)
            .placeholder_text(tr("Search downloads"))
            .build();
        Self {
            model,
            view,
            empty,
            filter,
            search,
            compact,
            live: Cell::default(),
            page: RefCell::default(),
            query: RefCell::default(),
            next: Cell::default(),
            last_day: RefCell::default(),
            generation: Cell::default(),
            busy: Cell::default(),
            bulk: None,
        }
    }
    fn scroll(&self) -> gtk::Widget {
        let scroll = gtk::ScrolledWindow::builder()
            .child(&self.view)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(!self.compact)
            .propagate_natural_height(self.compact)
            .min_content_width(if self.compact { 280 } else { 240 })
            .max_content_height(420)
            .build();
        let overlay = gtk::Overlay::builder().child(&scroll).build();
        overlay.add_overlay(&self.empty);
        overlay.set_measure_overlay(&self.empty, self.compact);
        overlay.upcast()
    }

    fn refresh(&self, w: &Rc<Window>) {
        let map = w.session.downloads.0.borrow();
        let query = self.search.text().trim().to_lowercase();
        let selected = if self.compact {
            0
        } else {
            self.filter.active()
        };
        let archive = w.scope == 0 && !self.compact;
        let mut entries: Vec<_> = map.iter().filter(|(_, e)| e.scope == w.scope).collect();
        if let Some(bulk) = &self.bulk {
            let has = |state| entries.iter().any(|(_, e)| e.state() == state);
            bulk.pause.set_enabled(has(State::Running));
            bulk.resume.set_enabled(has(State::Paused));
            if !archive {
                bulk.clear.set_enabled(has(State::Complete));
            }
        }
        entries.retain(|(_, e)| {
            if archive && !e.state().active() {
                return false;
            }
            let ok = match selected {
                1 => e.state().active(),
                2 => e.state() == State::Complete,
                3 => matches!(e.state(), State::Interrupted(_)),
                _ => true,
            };
            ok && (query.is_empty()
                || e.data.name.to_lowercase().contains(&query)
                || e.data.site.to_lowercase().contains(&query))
        });
        entries.sort_by_key(|(_, e)| (!e.state().active(), std::cmp::Reverse(e.data.started)));
        if self.compact {
            entries.truncate(6)
        }
        let mut day = String::new();
        for (index, (k, e)) in entries.iter().enumerate() {
            let i = index as u32;
            let name = if self.compact {
                String::new()
            } else if e.state().active() {
                tr("Downloading")
            } else {
                day_label(e.data.started)
            };
            let header = if day == name {
                String::new()
            } else {
                day = name.clone();
                name
            };
            if i < self.live.get()
                && let Some(obj) = self.model.item(i).and_downcast::<glib::BoxedAnyObject>()
            {
                let old = obj.borrow::<Record>();
                if old.identity == e.data.id
                    && old.live == Some(**k)
                    && old.day == header
                    && let Some(row) = old.bound.borrow().as_ref()
                    && row.state == e.state()
                {
                    if row.state.active() {
                        row.update(e, self.compact || w.win.width() < 500)
                    }
                    continue;
                }
            }
            let record = Record {
                live: Some(**k),
                identity: e.data.id.clone(),
                archived: None,
                day: header,
                bound: RefCell::default(),
            };
            self.model.splice(
                i,
                u32::from(i < self.live.get()),
                &[glib::BoxedAnyObject::new(record)],
            );
        }
        let count = entries.len() as u32;
        let prev = self.live.replace(count);
        if prev > count {
            self.model
                .splice(count, prev - count, &[] as &[glib::BoxedAnyObject]);
        }
        if archive {
            let revision = w.session.transfer_revision.get();
            let key = (query, selected, revision);
            if self.query.borrow().as_ref() != Some(&key) {
                self.page.borrow().cancel();
                self.generation.set(self.generation.get() + 1);
                self.query.replace(Some(key));
                self.busy.set(false);
                self.last_day.take();
                self.model.splice(
                    count,
                    self.model.n_items() - count,
                    &[] as &[glib::BoxedAnyObject],
                );
                self.fetch(w, None);
            }
        }
        self.update_empty();
    }
    fn update_empty(&self) {
        let empty = !self.busy.get() && self.model.n_items() == 0;
        if empty {
            if !self.compact && (!self.search.text().trim().is_empty() || self.filter.active() != 0)
            {
                self.empty.set_icon_name(Some("system-search-symbolic"));
                self.empty.set_title(&tr("No Matching Downloads"));
                self.empty
                    .set_description(Some(&tr("Try another search or filter.")));
            } else {
                self.empty.set_icon_name(Some("folder-download-symbolic"));
                self.empty.set_title(&tr("No downloads"));
                self.empty
                    .set_description(Some(&tr("Files you download will appear here.")));
            }
        }
        self.empty.set_visible(empty);
    }
    fn fetch(&self, w: &Rc<Window>, cursor: Option<(i64, i64)>) {
        let Some((query, filter, revision)) = self.query.borrow().clone() else {
            return;
        };
        if self.busy.replace(true) {
            return;
        }
        self.next.set(None);
        let id = self.generation.get();
        let job = core::ReadRequest::default();
        self.page.replace(job.clone());
        let weak = Rc::downgrade(w);
        let model = self.model.downgrade();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let db = job.reader(&data_root().join("browser.db"))?;
                db.transfer_page(
                    &query,
                    match filter {
                        2 => Some(false),
                        3 => Some(true),
                        _ => None,
                    },
                    cursor,
                )
            })
            .await;
            let Some(w) = weak.upgrade() else { return };
            let manager = w.indicator.manager.borrow();
            let Some(p) = manager.as_ref().filter(|p| {
                model.upgrade().as_ref() == Some(&p.model)
                    && p.generation.get() == id
                    && revision == w.session.transfer_revision.get()
            }) else {
                return;
            };
            p.busy.set(false);
            if let Ok(Ok(page)) = result {
                if let Some(bulk) = &p.bulk {
                    bulk.clear.set_enabled(page.completed);
                }
                if filter != 1 {
                    p.next.set(page.next);
                    let mut day = p.last_day.borrow_mut();
                    let items: Vec<_> = page
                        .rows
                        .into_iter()
                        .map(|d| {
                            let name = day_label(d.started);
                            let header = if *day == name {
                                String::new()
                            } else {
                                *day = name.clone();
                                name
                            };
                            glib::BoxedAnyObject::new(Record {
                                live: None,
                                identity: String::new(),
                                archived: Some(Entry::archived(d)),
                                day: header,
                                bound: RefCell::default(),
                            })
                        })
                        .collect();
                    p.model.extend_from_slice(&items);
                    if !items.is_empty() {
                        startup::mark_rows(&w.win, "downloads-rows");
                    }
                }
            }
            p.update_empty();
        });
    }
}
impl Window {
    fn acknowledge(&self) {
        for e in self
            .session
            .downloads
            .0
            .borrow_mut()
            .values_mut()
            .filter(|e| e.scope == self.scope)
        {
            e.unread = false
        }
        Downloads::trim(&mut self.session.downloads.0.borrow_mut());
        self.session.changed(self.scope);
    }
    fn control(&self, k: Option<Key>, action: Option<State>) {
        for (key, e) in self.session.downloads.0.borrow().iter() {
            if e.scope != self.scope || k.is_some_and(|k| k != *key) {
                continue;
            }
            if let Some(t) = &e.transfer
                && t.state.active()
            {
                if action == Some(State::Cancelled) {
                    t.cancel()
                } else if action.is_none_or(|a| a == t.state) {
                    t.pause_resume()
                }
            }
        }
    }
    fn remove_records(self: &Rc<Self>, id: Option<&str>) {
        if self.scope == 0 {
            let result = match id {
                Some(id) => self.session.db.remove_download(id),
                None => self.session.db.clear_completed(),
            };
            if result.is_err() {
                return;
            }
            self.session
                .transfer_revision
                .set(self.session.transfer_revision.get() + 1);
        }
        self.session.downloads.0.borrow_mut().retain(|_, e| {
            e.scope != self.scope
                || e.state().active()
                || id.map_or(e.state() != State::Complete, |id| e.data.id != id)
        });
        if self.scope == 0 {
            self.session.load_recent();
        }
        self.session.changed(self.scope);
    }
    pub(crate) fn retry(self: &Rc<Self>, source: &str) {
        let Some(url) = retry_url(source, true) else {
            return;
        };
        if let Some(v) = self.view() {
            v.download(&url);
            return;
        }
        // Retrying after a restart should not navigate away from the native start page.
        if self.scope != 0 {
            self.message(&tr("Download again from the original page"));
            return;
        }
        if !self.session.started.get() {
            self.session.queue_retry(self, url);
            return;
        }
        let profile = Profile::normal();
        let slot = Rc::new(Cell::new(0));
        let source = slot.clone();
        let session = Rc::downgrade(&self.session);
        let win = Rc::downgrade(self);
        let started = Cell::new(false);
        let host = View::new(
            "about:blank",
            &profile,
            &self.session.policy.borrow(),
            false,
            true,
            move |event| {
                let Some(s) = session.upgrade() else { return };
                let id = source.get();
                let Some(v) = View::lookup(id) else { return };
                match event {
                    Event::Loading(false, _, _) if !started.replace(true) => v.download(&url),
                    Event::Save(req) => {
                        if let Some(w) = win
                            .upgrade()
                            .or_else(|| s.windows.borrow().iter().find(|w| w.scope == 0).cloned())
                        {
                            w.save(v, req)
                        }
                    }
                    Event::Transfer(t) => {
                        glib::idle_add_local_once(move || {
                            s.transfer(id, 0, Some(v), t);
                            s.retries.borrow_mut().remove(&id);
                        });
                    }
                    _ => {}
                }
            },
        );
        if let Some(v) = host {
            let id = v.id();
            slot.set(id);
            self.session.retries.borrow_mut().insert(id, v);
            let session = Rc::downgrade(&self.session);
            glib::timeout_add_local_once(Duration::from_secs(60), move || {
                if let Some(s) = session.upgrade() {
                    s.retries.borrow_mut().remove(&id);
                }
            });
        }
    }
    fn open_folder(&self) {
        let dir = directory(&self.session);
        if fs::create_dir_all(&dir).is_err() {
            self.message(&tr("Could not open folder"));
            return;
        }
        let launch = gtk::FileLauncher::new(Some(&gio::File::for_path(dir)));
        let win = self.win.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = launch.launch_future(Some(&win)).await {
                let d =
                    adw::AlertDialog::new(Some(&tr("Could not open folder")), Some(&e.to_string()));
                d.add_response("ok", &tr("OK"));
                d.present(Some(&win));
            }
        });
    }
    pub fn downloads(self: &Rc<Self>) {
        self.indicator.popup.popdown();
        self.acknowledge();
        if let Some(manager) = self.indicator.manager.borrow().as_ref() {
            manager.search.grab_focus();
            return;
        }
        let d = adw::Dialog::builder()
            .title(tr("Downloads"))
            .width_request(300)
            .height_request(240)
            .content_width(680)
            .content_height(620)
            .build();
        let toolbar = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        let folder = tool("folder-open-symbolic", tr("Open Downloads Folder"));
        let weak = Rc::downgrade(self);
        folder.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.open_folder()
            }
        });
        header.pack_start(&folder);
        toolbar.add_top_bar(&header);
        let mut p = Panel::new(self, false);
        let (more, menu, actions) = options();
        header.pack_end(&more);
        p.bulk = Some(BulkActions {
            pause: menu_action(self, &menu, &actions, "pause", tr("Pause All"), |w| {
                w.control(None, Some(State::Running))
            }),
            resume: menu_action(self, &menu, &actions, "resume", tr("Resume All"), |w| {
                w.control(None, Some(State::Paused))
            }),
            clear: menu_action(
                self,
                &menu,
                &actions,
                "clear",
                tr("Clear Completed Downloads"),
                |w| w.remove_records(None),
            ),
        });
        let controls = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(4)
            .margin_bottom(8)
            .margin_start(18)
            .margin_end(18)
            .build();
        controls.append(&p.search);
        controls.append(&p.filter);
        let narrow =
            adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 400sp").unwrap());
        for (index, icon) in [
            "view-list-symbolic",
            "folder-download-symbolic",
            "object-select-symbolic",
            "dialog-warning-symbolic",
        ]
        .into_iter()
        .enumerate()
        {
            let toggle = p.filter.toggle(index as u32).unwrap();
            let image = gtk::Image::from_icon_name(icon);
            narrow.add_setter(&toggle, "child", Some(&image.to_value()));
        }
        narrow.add_setter(&p.filter, "homogeneous", Some(&true.to_value()));
        d.add_breakpoint(narrow);
        toolbar.add_top_bar(&controls);
        toolbar.set_content(Some(&p.scroll()));
        let weak = Rc::downgrade(self);
        p.view
            .vadjustment()
            .unwrap()
            .connect_value_changed(move |a| {
                if a.value() + a.page_size() * 1.5 >= a.upper()
                    && let Some(w) = weak.upgrade()
                    && let Some(panel) = w.indicator.manager.borrow().as_ref()
                    && let Some(cursor) = panel.next.get()
                {
                    panel.fetch(&w, Some(cursor));
                }
            });
        let weak = Rc::downgrade(self);
        p.search.connect_search_changed(move |_| {
            if let Some(w) = weak.upgrade() {
                w.indicator.refresh(&w)
            }
        });
        let weak = Rc::downgrade(self);
        p.filter.connect_active_notify(move |_| {
            if let Some(w) = weak.upgrade() {
                w.indicator.refresh(&w)
            }
        });
        let close = d.downgrade();
        p.search.connect_stop_search(move |s| {
            if s.text().is_empty() {
                if let Some(d) = close.upgrade() {
                    d.close();
                }
            } else {
                s.set_text("")
            }
        });
        d.set_child(Some(&toolbar));
        let weak = Rc::downgrade(self);
        d.connect_closed(move |_| {
            if let Some(w) = weak.upgrade() {
                w.indicator.manager.take();
            }
        });
        d.set_focus(Some(&p.search));
        self.indicator.manager.replace(Some(p));
        d.present(Some(&self.win));
        self.indicator.refresh(self);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_progress_describes_the_whole_transfer() {
        let mut entry = Entry::archived(Download {
            state: "active".into(),
            received: 25,
            total: 100,
            ..Default::default()
        });
        assert_eq!(subtitle(&entry, true), format!("25% · {}", size(100)));
        assert_eq!(
            subtitle(&entry, false),
            format!("25% · {} / {}", size(25), size(100))
        );
        entry.data.total = 0;
        assert_eq!(subtitle(&entry, true), size(25).as_str());
    }
    #[test]
    fn weighted_progress() {
        let mut p = Progress::default();
        p.add(20, 20, 0, true);
        p.add(10, 80, 40, false);
        assert_eq!(p.fraction(), Some(0.3));
        assert_eq!(p.paused, 1);
        p.add(0, 0, 20, false);
        assert_eq!(p.fraction(), None);
    }
}

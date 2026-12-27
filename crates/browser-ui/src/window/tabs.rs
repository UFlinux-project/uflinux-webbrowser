use super::*;
use gtk::gdk;

impl Window {
    pub(super) fn start_page(self: &Rc<Self>, t: &Rc<Tab>, title: &str) {
        let private = self.mode == Mode::Private;
        let icon = if private {
            "user-not-tracked-symbolic"
        } else if gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&self.win))
            .has_icon(ID)
        {
            ID
        } else {
            "web-browser-symbolic"
        };
        let content = gtk::Box::builder()
            .orientation(Vertical)
            .spacing(22)
            .margin_start(24)
            .margin_end(24)
            .margin_top(32)
            .margin_bottom(32)
            .valign(gtk::Align::Center)
            .vexpand(true)
            .build();
        content.append(&gtk::Image::builder().icon_name(icon).pixel_size(88).build());
        if private {
            content.append(
                &gtk::Label::builder()
                    .label(title)
                    .css_classes(["title-1"])
                    .build(),
            );
            content.append(
                &gtk::Label::builder()
                    .label(tr("History and cookies are kept only in this window."))
                    .wrap(true)
                    .justify(gtk::Justification::Center)
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
        let entry = gtk::Entry::builder()
            .height_request(48)
            .css_classes(["rounded", "title-4"])
            .primary_icon_name("system-search-symbolic")
            .placeholder_text(tr("Search or enter an address"))
            .build();
        let weak = Rc::downgrade(self);
        entry.connect_activate(move |entry| {
            if let Some(w) = weak.upgrade() {
                if let Some(url) = core::address(&entry.text(), w.session.engine()) {
                    w.go(url.as_str())
                } else {
                    w.message(&tr("Invalid address"))
                }
            }
        });
        content.append(&entry);
        let grid = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .column_spacing(6)
            .row_spacing(6)
            .halign(gtk::Align::Center)
            .homogeneous(true)
            .max_children_per_line(5)
            .min_children_per_line(1)
            .build();
        t.shortcuts.set(Some(&grid));
        grid.set_visible(false);
        if self.painted.get() {
            self.load_shortcuts(vec![grid.downgrade()])
        }
        content.append(&grid);
        let clamp = adw::Clamp::builder()
            .maximum_size(640)
            .child(&content)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .build();
        t.container.append(&scroll);
        if t.page.is_selected() {
            self.location.set_text("");
            entry.grab_focus();
        }
    }

    pub(crate) fn refresh_shortcuts(self: &Rc<Self>) {
        let grids = self
            .pages
            .borrow()
            .values()
            .filter_map(|t| t.shortcuts.upgrade().map(|g| g.downgrade()))
            .collect();
        self.load_shortcuts(grids);
    }
    fn load_shortcuts(self: &Rc<Self>, grids: Vec<glib::WeakRef<gtk::FlowBox>>) {
        if grids.is_empty() {
            return;
        }
        let weak = Rc::downgrade(self);
        let rev = self.session.history_revision.get();
        glib::spawn_future_local(async move {
            let Ok(Ok(entries)) = gio::spawn_blocking(|| {
                Store::reader(&data_root().join("browser.db"))?.pages(true, "", 10)
            })
            .await
            else {
                return;
            };
            if let Some(w) = weak
                .upgrade()
                .filter(|w| w.session.history_revision.get() == rev)
            {
                for target in grids {
                    if let Some(grid) = target.upgrade() {
                        w.populate_shortcuts(&grid, &entries)
                    }
                }
            }
        });
    }
    fn populate_shortcuts(self: &Rc<Self>, grid: &gtk::FlowBox, entries: &[core::Entry]) {
        grid.remove_all();
        for e in entries.iter().cloned() {
            let col = gtk::Box::new(Vertical, 8);
            col.append(
                &gtk::Image::builder()
                    .icon_name("starred-symbolic")
                    .pixel_size(24)
                    .build(),
            );
            col.append(
                &gtk::Label::builder()
                    .label(&e.title)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .max_width_chars(10)
                    .width_chars(10)
                    .css_classes(["caption"])
                    .build(),
            );
            let shortcut = gtk::Button::builder()
                .child(&col)
                .tooltip_text(&e.uri)
                .css_classes(["flat"])
                .build();
            let weak = Rc::downgrade(self);
            shortcut.connect_clicked(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.go(&e.uri)
                }
            });
            grid.insert(&shortcut, -1);
        }
        grid.set_visible(grid.first_child().is_some())
    }
    pub(crate) fn appearance(self: &Rc<Self>) {
        let vertical = !self.mode.minimal() && self.session.enabled("vertical", false);
        if vertical {
            self.ensure_sidebar();
        }
        self.bar.set_visible(!vertical);
        self.toggle.set_visible(vertical);
        self.reload
            .set_visible(self.session.enabled("reload-button", false));
        self.sync();
        self.split.set_enable_show_gesture(vertical);
        self.split.set_show_sidebar(
            vertical
                && self.session.enabled("show-sidebar", true)
                && !self.split.is_collapsed()
                && self.toolbar.reveals_top_bars(),
        );
        self.cancel_hover();
    }
    pub(super) fn connect_tabs(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        // Preserve the last page while the user decides whether to stop
        // downloads. All closing paths share the window's confirmation.
        self.tabs.connect_close_page(move |tabs, page| {
            if tabs.n_pages() == 1
                && let Some(w) = weak.upgrade()
            {
                let last = w.session.windows.borrow().len() == 1;
                if (last || w.scope != 0) && w.session.downloads.active((!last).then_some(w.scope))
                {
                    tabs.close_page_finish(page, false);
                    w.win.close();
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(self);
        self.win.connect_close_request(move |_| {
            let Some(w) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let last = w.session.windows.borrow().len() <= 1;
            let scope = (!last).then_some(w.scope);
            if (last || w.scope != 0)
                && !w.closing.get()
                && !w.session.confirmed_quit.get()
                && w.session.downloads.active(scope)
            {
                let weak = Rc::downgrade(&w);
                w.confirm_stop(move || {
                    if let Some(w) = weak.upgrade() {
                        w.session.downloads.discard(&w.session.db, scope);
                        w.closing.set(true);
                        w.win.close()
                    }
                });
                return glib::Propagation::Stop;
            }
            w.cancel_hover();
            w.dismiss_panel();
            if w.scope != 0 {
                w.session.downloads.discard(&w.session.db, Some(w.scope))
            }
            glib::Propagation::Proceed
        });
        if self.mode.minimal() {
            return;
        }
        self.action("sidebar", |w| {
            if w.toggle.is_visible() {
                let show = !w.split.shows_sidebar();
                w.split.set_show_sidebar(show);
                if !w.split.is_collapsed() {
                    let _ = w
                        .session
                        .db
                        .set("show-sidebar", if show { "1" } else { "0" });
                }
            }
        });
        for (name, step) in [("prev-tab", -1), ("next-tab", 1)] {
            self.action(name, move |w| {
                if let Some(p) = w.tabs.selected_page() {
                    let idx = (w.tabs.page_position(&p) + step).rem_euclid(w.tabs.n_pages());
                    w.tabs.set_selected_page(&w.tabs.nth_page(idx));
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.split.connect_collapsed_notify(move |_| {
            if let Some(w) = weak.upgrade() {
                w.appearance()
            }
        });
        let weak = Rc::downgrade(self);
        self.sidebar.connect_row_activated(move |_, row| {
            if let Some(w) = weak.upgrade() {
                let idx = row.index();
                if idx >= 0 && idx < w.tabs.n_pages() {
                    w.tabs.set_selected_page(&w.tabs.nth_page(idx))
                }
                if w.split.is_collapsed() {
                    w.split.set_show_sidebar(false)
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.tabs.connect_page_attached(move |_, page, i| {
            if let Some(w) = weak.upgrade() {
                w.attach_row(page, i)
            }
        });
        let weak = Rc::downgrade(self);
        self.tabs.connect_page_detached(move |_, _, i| {
            if let Some(w) = weak.upgrade() {
                w.cancel_hover();
                if let Some(row) = w.sidebar.row_at_index(i) {
                    w.sidebar.remove(&row)
                }
                w.select_row()
            }
        });
        let weak = Rc::downgrade(self);
        self.tabs.connect_page_reordered(move |_, page, i| {
            if let Some(w) = weak.upgrade() {
                // Rebind rows by page identity after a move, including keyboard reorders.
                w.cancel_hover();
                w.sidebar.remove_all();
                for index in 0..w.tabs.n_pages() {
                    w.attach_row(&w.tabs.nth_page(index), index)
                }
                debug_assert_eq!(page, &w.tabs.nth_page(i));
                w.select_row();
            }
        });
        let weak = Rc::downgrade(self);
        self.tabs.connect_selected_page_notify(move |_| {
            if let Some(w) = weak.upgrade() {
                w.select_row();
                w.cancel_hover()
            }
        });
        let weak = Rc::downgrade(self);
        self.overview.connect_open_notify(move |_| {
            if let Some(w) = weak.upgrade() {
                w.cancel_hover()
            }
        });
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            if let Some(w) = weak.upgrade() {
                let mut picked = w.bar.pick(x, y, gtk::PickFlags::DEFAULT);
                // AdwTabBar has no page-at-position API. Check the property type
                // before using it, leaving the built-in tooltip intact on other versions.
                while let Some(widget) = picked {
                    if widget
                        .find_property("page")
                        .is_some_and(|p| p.value_type() == adw::TabPage::static_type())
                        && let Some(page) = widget.property::<Option<adw::TabPage>>("page")
                    {
                        widget.set_has_tooltip(!w.session.enabled("hover", true));
                        w.queue_hover(&page, &widget);
                        return;
                    }
                    picked = widget.parent();
                }
                w.cancel_hover();
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(w) = weak.upgrade() {
                w.cancel_hover()
            }
        });
        self.bar.add_controller(motion);
    }
    pub(super) fn select_row(&self) {
        if let Some(p) = self.tabs.selected_page()
            && let Some(row) = self.sidebar.row_at_index(self.tabs.page_position(&p))
        {
            self.sidebar.select_row(Some(&row));
        }
    }
    pub(super) fn attach_row(self: &Rc<Self>, page: &adw::TabPage, index: i32) {
        if self.split.sidebar().is_none() {
            return;
        }
        let row = gtk::ListBoxRow::new();
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let icon = gtk::Image::new();
        let spinner = gtk::Spinner::new();
        let label = gtk::Label::builder()
            .hexpand(true)
            .xalign(0.)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        page.bind_property("title", &label, "label")
            .sync_create()
            .build();
        page.bind_property("loading", &spinner, "spinning")
            .sync_create()
            .build();
        page.bind_property("loading", &spinner, "visible")
            .sync_create()
            .build();
        page.bind_property("loading", &icon, "visible")
            .invert_boolean()
            .sync_create()
            .build();
        page.bind_property("icon", &icon, "gicon")
            .sync_create()
            .build();
        let close = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(tr("Close Tab"))
            .css_classes(["flat", "circular"])
            .build();
        let p = page.downgrade();
        let tabs = self.tabs.downgrade();
        let close_tab = move || {
            if let (Some(tabs), Some(p)) = (tabs.upgrade(), p.upgrade()) {
                tabs.close_page(&p)
            }
        };
        let middle = gtk::GestureClick::new();
        middle.set_button(2);
        let clicked = close_tab.clone();
        middle.connect_released(move |_, _, _, _| clicked());
        row.add_controller(middle);
        close.connect_clicked(move |_| close_tab());
        line.append(&icon);
        line.append(&spinner);
        line.append(&label);
        let badge = gtk::Image::new();
        page.bind_property("indicator-icon", &badge, "gicon")
            .sync_create()
            .build();
        badge.set_visible(page.indicator_icon().is_some());
        let weak = badge.downgrade();
        page.connect_indicator_icon_notify(move |p| {
            if let Some(b) = weak.upgrade() {
                b.set_visible(p.indicator_icon().is_some());
            }
        });
        line.append(&badge);
        line.append(&close);
        row.set_child(Some(&line));
        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .build();
        let p = page.downgrade();
        drag.connect_prepare(move |_, _, _| {
            Some(gdk::ContentProvider::for_value(&p.upgrade()?.to_value()))
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |_, _| {
            if let Some(w) = weak.upgrade() {
                w.cancel_hover()
            }
        });
        row.add_controller(drag);
        let target = gtk::DropTarget::new(adw::TabPage::static_type(), gdk::DragAction::MOVE);
        let weak = Rc::downgrade(self);
        target.connect_drop(move |_, value, _, _| {
            if let Some(w) = weak.upgrade()
                && let Ok(p) = value.get::<adw::TabPage>()
                && w.pages.borrow().contains_key(&p)
            {
                return w.tabs.reorder_page(&p, index);
            }
            false
        });
        row.add_controller(target);
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        let p = page.downgrade();
        motion.connect_enter(move |ctl, _, _| {
            if let (Some(w), Some(p), Some(row)) = (weak.upgrade(), p.upgrade(), ctl.widget()) {
                w.queue_hover(&p, &row)
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(w) = weak.upgrade() {
                w.cancel_hover()
            }
        });
        row.add_controller(motion);
        self.sidebar.insert(&row, index)
    }
    pub(super) fn watch_page(&self, t: &Rc<Tab>) {
        let session = Rc::downgrade(&self.session);
        let tab = Rc::downgrade(t);
        t.page.connect_selected_notify(move |page| {
            if let Some(t) = tab.upgrade() {
                t.idle.reset();
            }
            if let Some(t) = tab.upgrade()
                && let Some(v) = t.view.borrow().as_ref()
            {
                // Keep CEF hidden when AdwTabOverview temporarily maps inactive pages.
                v.widget().set_visible(page.is_selected());
                if !page.is_selected() {
                    let preview = v.preview();
                    t.snapshot.set_paintable(preview.as_ref());
                    t.snapshot.set_visible(preview.is_some());
                    page.invalidate_thumbnail();
                    if let Some(s) = session.upgrade() {
                        s.schedule_trim();
                    }
                } else {
                    t.snapshot.set_visible(false);
                    t.snapshot.set_paintable(None::<&gdk::Texture>);
                }
            }
        });
        self.select_row()
    }
    pub(super) fn cancel_hover(&self) {
        if let Some(id) = self.timer.take() {
            id.remove()
        }
        self.hovered.take();
        if let Some(card) = self.hover.take() {
            card.popdown();
            card.unparent()
        }
    }
    fn queue_hover(self: &Rc<Self>, page: &adw::TabPage, anchor: &gtk::Widget) {
        if !self.session.enabled("hover", true)
            || self.overview.is_open()
            || self.hovered.borrow().as_ref() == Some(page)
        {
            return;
        }
        self.cancel_hover();
        self.hovered.replace(Some(page.clone()));
        let weak = Rc::downgrade(self);
        let anchor = anchor.downgrade();
        self.timer.set(Some(glib::timeout_add_local_once(
            std::time::Duration::from_millis(350),
            move || {
                let Some(w) = weak.upgrade() else { return };
                w.timer.take();
                let Some(anchor) = anchor.upgrade().filter(|a| a.is_mapped()) else {
                    return;
                };
                let Some(p) = w.hovered.borrow().clone() else {
                    return;
                };
                let Some(tab) = w.pages.borrow().get(&p).cloned() else {
                    return;
                };
                let root = gtk::Box::new(Vertical, 6);
                root.set_size_request(if w.session.low { 192 } else { 280 }, -1);
                root.append(
                    &gtk::Label::builder()
                        .label(p.title())
                        .css_classes(["heading"])
                        .xalign(0.)
                        .max_width_chars(30)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .build(),
                );
                if let Some(u) = web_url(&tab.entry.borrow().uri) {
                    root.append(
                        &gtk::Label::builder()
                            .label(u.host_str().unwrap_or_default())
                            .xalign(0.)
                            .max_width_chars(30)
                            .ellipsize(gtk::pango::EllipsizeMode::Middle)
                            .css_classes(["caption", "dim-label"])
                            .build(),
                    );
                }
                if let Some(tex) = tab
                    .view
                    .borrow()
                    .as_ref()
                    .and_then(View::preview)
                    .or_else(|| tab.snapshot.paintable()?.downcast().ok())
                {
                    let picture = gtk::Picture::for_paintable(&tex);
                    // High-DPI textures have larger intrinsic sizes. Let the
                    // card choose the logical allocation independently.
                    let viewport = gtk::Overlay::builder()
                        .height_request(if w.session.low { 112 } else { 168 })
                        .build();
                    viewport.add_overlay(&picture);
                    root.append(&viewport);
                } else {
                    root.append(
                        &gtk::Image::builder()
                            .icon_name(if w.mode == Mode::Private {
                                "user-not-tracked-symbolic"
                            } else {
                                "web-browser-symbolic"
                            })
                            .pixel_size(64)
                            .build(),
                    );
                }
                let card = gtk::Popover::builder()
                    .autohide(false)
                    .can_target(false)
                    .focusable(false)
                    .has_arrow(false)
                    .position(if w.split.shows_sidebar() {
                        gtk::PositionType::Right
                    } else {
                        gtk::PositionType::Bottom
                    })
                    .child(&root)
                    .build();
                card.set_parent(&anchor);
                card.popup();
                w.hover.replace(Some(card));
            },
        )));
    }
}

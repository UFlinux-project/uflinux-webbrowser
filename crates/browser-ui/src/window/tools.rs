use super::*;
use gtk::gdk::{Key, ModifierType};

impl Window {
    pub(super) fn connect_menu(
        self: &Rc<Self>,
        button: &gtk::MenuButton,
        menu: gio::Menu,
        library: gio::Menu,
    ) {
        let weak = Rc::downgrade(self);
        button.set_create_popup_func(move |button| {
            // GTK calls this on every open. Keep the bookmark state and zoom
            // button attached to the same lazily created popover.
            if button.popover().is_some() {
                return;
            }
            let Some(w) = weak.upgrade() else { return };
            let popup = gtk::PopoverMenu::from_model(Some(&menu));
            let group = gtk::Box::builder()
                .homogeneous(true)
                .css_classes(["linked"])
                .margin_start(6)
                .margin_end(6)
                .margin_top(4)
                .margin_bottom(4)
                .build();
            let reset = gtk::Button::builder()
                .label("100%")
                .action_name("win.reset")
                .tooltip_text(tr("Reset Zoom"))
                .build();
            let _ = w.zoom.set(reset.clone());
            group.append(&super::button("zoom-out-symbolic", &tr("Zoom Out"), "out"));
            group.append(&reset);
            group.append(&super::button("zoom-in-symbolic", &tr("Zoom In"), "in"));
            popup.add_child(&group, "zoom");
            let weak = Rc::downgrade(&w);
            let section = library.clone();
            let bookmarked = Cell::new(None);
            popup.connect_show(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.update_zoom();
                    if !w.mode.minimal() {
                        let saved = w.entry().is_some_and(|e| w.session.db.favorite(&e.uri));
                        let last = bookmarked.replace(Some(saved));
                        if last != Some(saved) {
                            if last.is_some() {
                                section.remove(0);
                            }
                            section.prepend(
                                Some(&if saved {
                                    tr("Remove Bookmark")
                                } else {
                                    tr("Bookmark Page")
                                }),
                                Some("win.favorite"),
                            );
                        }
                    }
                }
            });
            button.set_popover(Some(&popup));
        });
    }
    pub(super) fn update_zoom(&self) {
        if let Some(button) = self.zoom.get() {
            let percent = self.view().map_or(100, |v| v.zoom_percent());
            button.set_label(&format!("{percent}%"));
        }
    }
    pub(super) fn show_find(self: &Rc<Self>, direction: Option<bool>) {
        let Some(view) = self.view() else { return };
        let find = self.find.get_or_init(|| Find::new(self));
        if find.open()
            && let Some(forward) = direction
        {
            find.advance(forward);
            return;
        }
        if !find.open() {
            find.popup.set_halign(gtk::Align::End);
            find.popup.set_valign(gtk::Align::Start);
        }
        find.owner.set(Some(view.id()));
        find.popup.set_reveal_child(true);
        find.entry.grab_focus();
        find.entry.select_region(0, -1);
        if !find.entry.text().is_empty() && find.last.get().is_none() {
            find.search(direction.unwrap_or(true), false);
        }
    }
}

pub(super) struct Find {
    popup: gtk::Revealer,
    entry: gtk::Entry,
    count: gtk::Label,
    previous: gtk::Button,
    next: gtk::Button,
    owner: Cell<Option<u64>>,
    last: Cell<Option<i32>>,
    position: Cell<i32>,
    total: Cell<i32>,
}

impl Find {
    fn new(w: &Rc<Window>) -> Self {
        let popup = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(130)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .margin_start(8)
            .margin_end(12)
            .build();
        let bar = gtk::Box::builder()
            .css_classes(["card", "toolbar", "find-panel"])
            .spacing(2)
            .margin_top(8)
            .margin_start(4)
            .margin_end(4)
            .margin_bottom(10)
            .build();
        let entry = gtk::Entry::builder()
            .placeholder_text(tr("Find in Page"))
            .has_frame(false)
            .width_chars(5)
            .max_width_chars(23)
            .hexpand(true)
            .build();
        let count = gtk::Label::builder()
            .css_classes(["dim-label", "numeric", "caption"])
            .width_chars(5)
            .accessible_role(gtk::AccessibleRole::Status)
            .margin_end(6)
            .build();
        bar.append(&entry);
        bar.append(&count);
        bar.append(
            &gtk::Separator::builder()
                .orientation(Vertical)
                .margin_top(6)
                .margin_bottom(6)
                .build(),
        );
        let tool = |icon: &str, label: String| {
            let b = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(label)
                .css_classes(["flat", "circular"])
                .focus_on_click(false)
                .build();
            bar.append(&b);
            b
        };
        let previous = tool("go-up-symbolic", tr("Previous Match"));
        let next = tool("go-down-symbolic", tr("Next Match"));
        let close = tool("window-close-symbolic", tr("Close Search"));
        previous.set_sensitive(false);
        next.set_sensitive(false);
        popup.set_child(Some(&bar));
        w.content.add_overlay(&popup);
        let weak = Rc::downgrade(w);
        entry.connect_changed(move |_| {
            if let Some(w) = weak.upgrade()
                && let Some(find) = w.find.get().filter(|f| f.open())
            {
                find.search(true, false);
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(w);
        keys.connect_key_pressed(move |_, key, _, state| {
            if let Some(w) = weak.upgrade()
                && let Some(find) = w.find.get()
            {
                match key {
                    Key::Return | Key::KP_Enter => {
                        find.advance(!state.contains(ModifierType::SHIFT_MASK))
                    }
                    Key::Escape => find.close(true),
                    _ => return glib::Propagation::Proceed,
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        entry.add_controller(keys);
        for (button, direction) in [
            (&previous, Some(false)),
            (&next, Some(true)),
            (&close, None),
        ] {
            let weak = Rc::downgrade(w);
            button.connect_clicked(move |_| {
                if let Some(w) = weak.upgrade()
                    && let Some(find) = w.find.get()
                {
                    if let Some(forward) = direction {
                        find.advance(forward)
                    } else {
                        find.close(true)
                    }
                }
            });
        }
        Self {
            popup,
            entry,
            count,
            previous,
            next,
            owner: Cell::default(),
            last: Cell::default(),
            position: Cell::default(),
            total: Cell::default(),
        }
    }
    pub(super) fn open(&self) -> bool {
        self.owner.get().is_some()
    }
    fn reset(&self) {
        self.last.set(None);
        self.position.set(0);
        self.total.set(0);
        self.count.set_text("");
        self.entry.remove_css_class("error");
        self.previous.set_sensitive(false);
        self.next.set_sensitive(false);
    }
    fn advance(&self, forward: bool) {
        if self.entry.text().is_empty() {
            self.entry.grab_focus();
        } else {
            self.search(forward, true);
        }
    }
    fn search(&self, forward: bool, next: bool) {
        if !next {
            self.reset();
        }
        if let Some(view) = self.owner.get().and_then(View::lookup) {
            view.find(&self.entry.text(), forward);
        }
    }
    // The overlay never resizes the page. Move it out of the way if the
    // selected text would otherwise be underneath it, even in a narrow tab.
    fn avoid_match(&self, rect: &gtk::gdk::Rectangle) {
        let Some(page) = self.popup.parent() else {
            return;
        };
        let Some(bar) = self.popup.child() else {
            return;
        };
        let width = bar.measure(gtk::Orientation::Horizontal, -1).1 + 12;
        let height = bar.measure(Vertical, -1).1;
        let from_start = if self.popup.direction() == gtk::TextDirection::Rtl {
            page.width() - rect.x() - rect.width()
        } else {
            rect.x()
        };
        let covered = rect.y() < height && from_start + rect.width() > page.width() - width;
        let fits = from_start > width;
        self.popup.set_halign(if covered && fits {
            gtk::Align::Start
        } else {
            gtk::Align::End
        });
        self.popup.set_valign(if covered && !fits {
            gtk::Align::End
        } else {
            gtk::Align::Start
        });
    }
    pub(super) fn result(&self, result: browser_engine::FindResult) {
        let browser_engine::FindResult {
            request,
            count,
            position,
            complete,
            selection,
        } = result;
        if !self.open()
            || self.entry.text().is_empty()
            || self.last.get().is_some_and(|id| request < id)
        {
            return;
        }
        if let Some(rect) = selection {
            self.avoid_match(&rect);
        }
        self.last.set(Some(request));
        // Chromium sends incremental updates. Negative fields are unchanged.
        if count >= 0 {
            self.total.set(count);
        }
        if position >= 0 {
            self.position.set(position);
        }
        let total = self.total.get();
        if total > 0 || complete {
            self.count
                .set_text(&format!("{} / {}", self.position.get().min(total), total));
            self.previous.set_sensitive(total > 0);
            self.next.set_sensitive(total > 0);
            if total == 0 {
                self.entry.add_css_class("error")
            } else {
                self.entry.remove_css_class("error")
            }
        }
    }
    pub(super) fn close(&self, restore_focus: bool) {
        let Some(id) = self.owner.take() else { return };
        self.popup.set_reveal_child(false);
        self.reset();
        if let Some(view) = View::lookup(id) {
            view.find("", true);
            if restore_focus {
                view.widget().grab_focus();
            }
        }
    }
}

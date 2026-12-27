use super::*;
pub(super) fn list_dialog(
    parent: &adw::ApplicationWindow,
    name: &str,
) -> (adw::Dialog, adw::ToolbarView, gtk::ListBox) {
    let d = adw::Dialog::builder()
        .title(name)
        .content_width(520)
        .content_height(580)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    list.add_css_class("boxed-list");
    list.set_placeholder(Some(&gtk::Label::new(Some(&tr("No entries")))));
    toolbar.set_content(Some(&gtk::ScrolledWindow::builder().child(&list).build()));
    d.set_child(Some(&toolbar));
    d.present(Some(parent));
    (d, toolbar, list)
}
impl Window {
    pub fn library(self: &Rc<Self>, favorites: bool) {
        let dialog = adw::Dialog::builder()
            .content_width(520)
            .content_height(580)
            .title(if favorites {
                tr("Bookmarks")
            } else {
                tr("History")
            })
            .build();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        dialog.set_child(Some(&toolbar));
        let search = gtk::SearchEntry::builder()
            .placeholder_text(tr("Search"))
            .margin_start(12)
            .margin_end(12)
            .build();
        toolbar.add_top_bar(&search);
        let parent = dialog.downgrade();
        search.connect_stop_search(move |field| {
            if !field.text().is_empty() {
                field.set_text("");
            } else if let Some(dialog) = parent.upgrade() {
                dialog.close();
            }
        });
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let factory = gtk::SignalListItemFactory::new();
        let weak = Rc::downgrade(self);
        let rows = model.downgrade();
        factory.connect_setup(move |_, obj| {
            let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let labels = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .hexpand(true)
                .margin_start(8)
                .margin_top(6)
                .margin_bottom(6)
                .build();
            for subtitle in [false, true] {
                let label = gtk::Label::builder()
                    .xalign(0.)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build();
                if subtitle {
                    label.add_css_class("dim-label");
                    label.add_css_class("caption");
                }
                labels.append(&label);
            }
            line.append(&labels);
            if favorites {
                let remove = gtk::Button::builder()
                    .icon_name("starred-symbolic")
                    .tooltip_text(tr("Remove Bookmark"))
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                let (item, weak, rows) = (item.downgrade(), weak.clone(), rows.clone());
                remove.connect_clicked(move |_| {
                    if let (Some(w), Some(item), Some(rows)) =
                        (weak.upgrade(), item.upgrade(), rows.upgrade())
                        && let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>()
                    {
                        let e = obj.borrow::<Entry>();
                        if w.session.db.favorite(&e.uri)
                            && w.session.db.toggle(&e.uri, &e.title).is_ok()
                        {
                            rows.remove(item.position());
                            w.bookmarks_changed();
                        }
                    }
                });
                line.append(&remove);
            }
            item.set_child(Some(&line));
        });
        factory.connect_bind(|_, obj| {
            let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
            let obj = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
            let e = obj.borrow::<Entry>();
            let labels = item.child().unwrap().first_child().unwrap();
            labels
                .first_child()
                .and_downcast::<gtk::Label>()
                .unwrap()
                .set_text(&e.title);
            labels
                .last_child()
                .and_downcast::<gtk::Label>()
                .unwrap()
                .set_text(&e.uri);
        });
        let view = gtk::ListView::new(
            Some(gtk::NoSelection::new(Some(model.clone()))),
            Some(factory),
        );
        view.set_single_click_activate(true);
        view.add_css_class("boxed-list");
        let weak = Rc::downgrade(self);
        let close = dialog.downgrade();
        view.connect_activate(move |view, i| {
            if let Some(w) = weak.upgrade()
                && let Some(d) = close.upgrade()
                && let Some(obj) = view
                    .model()
                    .and_then(|m| m.item(i))
                    .and_downcast::<glib::BoxedAnyObject>()
            {
                d.close();
                w.go(&obj.borrow::<Entry>().uri);
            }
        });
        let empty = gtk::Label::new(Some(&tr("No entries")));
        empty.set_visible(false);
        let overlay = gtk::Overlay::builder()
            .child(&gtk::ScrolledWindow::builder().child(&view).build())
            .build();
        overlay.add_overlay(&empty);
        toolbar.set_content(Some(&overlay));
        let revision = Rc::new(Cell::new(0));
        let pending = Rc::new(RefCell::new(core::ReadRequest::default()));
        let cancel = pending.clone();
        let rev = revision.clone();
        dialog.connect_closed(move |_| {
            rev.set(rev.get() + 1);
            cancel.borrow().cancel()
        });
        let weak = Rc::downgrade(&self.session);
        let window = self.win.downgrade();
        let populate = move |query: String| {
            let Some(s) = weak.upgrade() else { return };
            let window = window.clone();
            let history = s.history_revision.get();
            let n = revision.get() + 1;
            revision.set(n);
            pending.borrow().cancel();
            let job = core::ReadRequest::default();
            pending.replace(job.clone());
            let (revision, weak, model, empty) =
                (revision.clone(), weak.clone(), model.clone(), empty.clone());
            glib::spawn_future_local(async move {
                let result = gio::spawn_blocking(move || {
                    job.reader(&data_root().join("browser.db"))?
                        .pages(favorites, &query, 200)
                })
                .await;
                if revision.get() != n
                    || !weak
                        .upgrade()
                        .is_some_and(|s| s.history_revision.get() == history)
                {
                    return;
                }
                let rows: Vec<_> = result
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default()
                    .into_iter()
                    .map(glib::BoxedAnyObject::new)
                    .collect();
                model.splice(0, model.n_items(), &rows);
                empty.set_visible(rows.is_empty());
                if !rows.is_empty()
                    && let Some(win) = window.upgrade()
                {
                    startup::mark_rows(
                        &win,
                        if favorites {
                            "bookmarks-rows"
                        } else {
                            "history-rows"
                        },
                    );
                }
            });
        };
        dialog.set_focus(Some(&search));
        dialog.present(Some(&self.win));
        populate(String::new());
        search.connect_search_changed(move |s| populate(s.text().into()));
    }
    pub fn install(self: &Rc<Self>) {
        let Some(entry) = self.entry().filter(|e| web_url(&e.uri).is_some()) else {
            self.message(&tr("Open a website first"));
            return;
        };
        let d = adw::AlertDialog::new(Some(&tr("Install as Web App?")), Some(&entry.uri));
        let name = adw::EntryRow::builder()
            .title(tr("Name"))
            .text(&entry.title)
            .build();
        d.set_extra_child(Some(&name));
        d.add_response("cancel", &tr("Cancel"));
        d.add_response("install", &tr("Install"));
        d.set_response_appearance("install", adw::ResponseAppearance::Suggested);
        let weak = Rc::downgrade(self);
        d.connect_response(Some("install"), move |_, _| {
            if let Some(w) = weak.upgrade() {
                let mut e = entry.clone();
                e.title = name.text().into();
                match apps::install(&w.session.db, &e) {
                    Ok(_) => w.message(&tr("Web app installed")),
                    Err(e) => w.message(&e.to_string()),
                }
            }
        });
        d.present(Some(&self.win));
    }
}

impl Window {
    pub fn script(
        &self,
        origin: &str,
        message: &str,
        cancel: bool,
        prompt: Option<String>,
        done: browser_engine::ScriptResponse,
    ) {
        let Some(url) = web_url(origin) else {
            done(false, "");
            return;
        };
        let d = adw::AlertDialog::new(Some(&url.origin().ascii_serialization()), Some(message));
        let input = gtk::Entry::new();
        if let Some(text) = prompt {
            input.set_text(&text);
            input.set_activates_default(true);
            d.set_extra_child(Some(&input));
        }
        if cancel {
            d.add_response("cancel", &tr("Cancel"))
        }
        d.add_response("ok", &tr("OK"));
        d.set_default_response(Some("ok"));
        let once = RefCell::new(Some(done));
        d.connect_response(None, move |_, choice| {
            if let Some(done) = once.borrow_mut().take() {
                done(choice == "ok", &input.text())
            }
        });
        d.present(Some(&self.win));
    }
    pub fn context(self: &Rc<Self>, ctx: browser_engine::Context) {
        use browser_engine::{
            CM_EDITFLAG_CAN_COPY, CM_EDITFLAG_CAN_CUT, CM_EDITFLAG_CAN_PASTE, CM_EDITFLAG_CAN_REDO,
            CM_EDITFLAG_CAN_SELECT_ALL, CM_EDITFLAG_CAN_UNDO, Target,
        };
        let Some(view) = self.view() else { return };
        let menu = gio::Menu::new();
        let actions = gio::SimpleActionGroup::new();
        type ContextAction = Box<dyn Fn(&Rc<Window>, &View)>;
        let add = |id: &str, title: String, f: ContextAction| {
            let action = gio::SimpleAction::new(id, None);
            let weak = Rc::downgrade(self);
            let id_view = view.id();
            action.connect_activate(move |_, _| {
                if let Some(w) = weak.upgrade()
                    && let Some(v) = w.view()
                    && v.id() == id_view
                {
                    f(&w, &v)
                }
            });
            actions.add_action(&action);
            menu.append(Some(&title), Some(&format!("page.{id}")));
        };
        if let Some(link) = web_url(&ctx.link) {
            if self.mode.minimal() {
                let url = link.clone();
                add(
                    "open",
                    tr("Open Link"),
                    Box::new(move |w, _| w.go(url.as_str())),
                );
            } else {
                for (id, name, target) in [
                    ("open", tr("Open Link in New Tab"), Target::Background),
                    ("window", tr("Open Link in New Window"), Target::Window),
                    (
                        "private",
                        tr("Open Link in Private Window"),
                        Target::Private,
                    ),
                ] {
                    let url = link.clone();
                    add(
                        id,
                        name,
                        Box::new(move |w, _| w.open_target(url.as_str(), target, None)),
                    );
                }
            }
            add(
                "save",
                tr("Download Linked File"),
                Box::new(move |_, v| v.download(link.as_str())),
            );
        }
        if !ctx.link.is_empty() {
            add(
                "link",
                tr("Copy Link"),
                Box::new(move |_, v| v.widget().clipboard().set_text(&ctx.link)),
            );
        }
        if !ctx.image.is_empty() {
            if let Some(url) = web_url(&ctx.image) {
                let address = url.clone();
                add(
                    "image",
                    tr("Open Image in New Tab"),
                    Box::new(move |w, _| w.open_target(address.as_str(), Target::Foreground, None)),
                );
                add(
                    "save-image",
                    tr("Save Image"),
                    Box::new(move |_, v| v.download(url.as_str())),
                );
            }
            let url = ctx.image.clone();
            add(
                "copy-image",
                tr("Copy Image"),
                Box::new(move |_, v| v.copy_image(&url)),
            );
            add(
                "image-link",
                tr("Copy Image Address"),
                Box::new(move |_, v| v.widget().clipboard().set_text(&ctx.image)),
            );
        }
        if ctx.editable {
            for (id, title, flag) in [
                ("undo", tr("Undo"), CM_EDITFLAG_CAN_UNDO),
                ("redo", tr("Redo"), CM_EDITFLAG_CAN_REDO),
                ("cut", tr("Cut"), CM_EDITFLAG_CAN_CUT),
                ("copy", tr("Copy"), CM_EDITFLAG_CAN_COPY),
                ("paste", tr("Paste"), CM_EDITFLAG_CAN_PASTE),
                ("all", tr("Select All"), CM_EDITFLAG_CAN_SELECT_ALL),
            ] {
                if ctx.flags & flag != 0 {
                    add(id, title, Box::new(move |_, v| v.edit(flag)))
                }
            }
        } else if !ctx.selection.is_empty() {
            let text = ctx.selection.clone();
            add(
                "copy",
                tr("Copy"),
                Box::new(move |_, v| v.widget().clipboard().set_text(&text)),
            );
            add(
                "search",
                tr("Search the Web"),
                Box::new(move |w, _| {
                    let mut url = core::ENGINES[w.session.engine()].1.to_owned();
                    url.push_str("?q=");
                    url.push_str(&glib::Uri::escape_string(&ctx.selection, None, false));
                    w.open_target(&url, Target::Foreground, None);
                }),
            );
        }
        if !ctx.editable {
            let nav = gio::Menu::new();
            nav.append(Some(&tr("Back")), Some("win.back"));
            nav.append(Some(&tr("Forward")), Some("win.forward"));
            nav.append(Some(&tr("Reload")), Some("win.reload"));
            if !self.mode.minimal() {
                nav.append(Some(&tr("Toggle Bookmark")), Some("win.favorite"))
            }
            menu.append_section(None, &nav);
        }
        let popup = gtk::PopoverMenu::from_model(Some(&menu));
        popup.insert_action_group("page", Some(&actions));
        popup.set_parent(view.widget());
        popup.set_has_arrow(false);
        popup.set_pointing_to(Some(&gtk::gdk::Rectangle::new(ctx.x, ctx.y, 1, 1)));
        popup.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || {
                if p.parent().is_some() {
                    p.unparent()
                }
            });
        });
        popup.popup();
    }
}

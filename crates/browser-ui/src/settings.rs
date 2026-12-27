use super::*;

struct Match {
    section: usize,
    title: String,
    keywords: String,
    row: glib::WeakRef<gtk::Widget>,
}
fn index(widget: &gtk::Widget, section: usize, items: &mut Vec<Match>) {
    if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>() {
        let title = row.title().to_string();
        let sub = row
            .downcast_ref::<adw::ActionRow>()
            .and_then(|r| r.subtitle())
            .unwrap_or_default();
        if !title.is_empty() {
            let tooltip = row.tooltip_text().unwrap_or_default();
            items.push(Match {
                section,
                keywords: format!("{title} {sub} {tooltip}").to_lowercase(),
                title,
                row: widget.downgrade(),
            })
        }
        return;
    }
    let mut next = widget.first_child();
    while let Some(w) = next {
        index(&w, section, items);
        next = w.next_sibling()
    }
}
fn toggle(
    s: &Rc<Session>,
    group: &adw::PreferencesGroup,
    key: &'static str,
    name: String,
    description: &str,
    default: bool,
) {
    let row = adw::SwitchRow::builder()
        .title(name)
        .subtitle(description)
        .active(s.enabled(key, default))
        .build();
    let session = Rc::downgrade(s);
    row.connect_active_notify(move |r| {
        if let Some(s) = session.upgrade() {
            if let Err(e) = s.db.set(key, if r.is_active() { "1" } else { "0" }) {
                eprintln!("{e}");
                return;
            }
            if matches!(key, "vertical" | "show-sidebar" | "reload-button" | "hover") {
                for w in s.windows.borrow().iter() {
                    w.appearance()
                }
            }
        }
    });
    group.add(&row);
}
impl Window {
    pub fn settings(self: &Rc<Self>) {
        let dialog = adw::Dialog::builder()
            .width_request(320)
            .height_request(260)
            .title(tr("Preferences"))
            .content_width(920)
            .content_height(660)
            .build();
        let cats = [
            (
                tr("General"),
                "preferences-system-symbolic",
                tr("Search engine and downloads"),
            ),
            (
                tr("Appearance"),
                "preferences-desktop-appearance-symbolic",
                tr("Tabs and toolbar"),
            ),
            (
                tr("Privacy"),
                "user-not-tracked-symbolic",
                tr("History and profiles"),
            ),
            (
                tr("Ad Blocking"),
                "security-high-symbolic",
                tr("Ads, trackers, filter lists and exceptions"),
            ),
            (
                tr("Performance"),
                "speedometer-symbolic",
                tr("Memory and frame rate"),
            ),
            (
                tr("Hardware Acceleration"),
                "video-display-symbolic",
                "GPU WebGPU Vulkan VA-API V4L2 M2M".into(),
            ),
            (
                tr("Video Playback"),
                "video-x-generic-symbolic",
                tr("Video codecs and websites"),
            ),
            (
                tr("Web Apps"),
                "view-app-grid-symbolic",
                tr("Installed launchers"),
            ),
        ];
        let nav = adw::Sidebar::new();
        let section = adw::SidebarSection::new();
        let stack = gtk::Stack::builder()
            .hhomogeneous(false)
            .vhomogeneous(false)
            .build();
        let pages: Vec<_> = cats
            .iter()
            .enumerate()
            .map(|(i, (title, icon, _))| {
                section.append(
                    adw::SidebarItem::builder()
                        .title(title)
                        .icon_name(*icon)
                        .build(),
                );
                let p = adw::PreferencesPage::builder()
                    .title(title)
                    .icon_name(*icon)
                    .build();
                stack.add_named(&p, Some(&i.to_string()));
                p
            })
            .collect();
        nav.append(section);
        nav.set_selected(0);
        let search = gtk::SearchEntry::builder()
            .placeholder_text(tr("Search settings"))
            .hexpand(true)
            .width_chars(10)
            .build();
        let header = adw::HeaderBar::builder().title_widget(&search).build();
        let sidebar = adw::ToolbarView::new();
        sidebar.add_top_bar(&header);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["navigation-sidebar"])
            .build();
        list.set_placeholder(Some(&gtk::Label::new(Some(&tr("No results")))));
        let choices = gtk::Stack::builder()
            .vhomogeneous(false)
            .hhomogeneous(false)
            .build();
        choices.add_named(&nav, Some("nav"));
        choices.add_named(&list, Some("results"));
        sidebar.set_content(Some(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&choices)
                .build(),
        ));
        let content = adw::ToolbarView::new();
        content.add_top_bar(&adw::HeaderBar::new());
        content.set_content(Some(&stack));
        let current = adw::NavigationPage::new(&content, &cats[0].0);
        let split = adw::NavigationSplitView::builder()
            .sidebar(&adw::NavigationPage::new(&sidebar, &tr("Preferences")))
            .content(&current)
            .min_sidebar_width(220.)
            .max_sidebar_width(280.)
            .show_content(true)
            .build();
        dialog.set_child(Some(&split));
        let breakpoint =
            adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 720sp").unwrap());
        breakpoint.add_setter(&split, "collapsed", Some(&true.to_value()));
        breakpoint.add_setter(&nav, "mode", Some(&adw::SidebarMode::Page.to_value()));
        dialog.add_breakpoint(breakpoint);
        let general = adw::PreferencesGroup::new();
        pages[0].add(&general);
        let engines = gtk::StringList::new(&core::ENGINES.map(|(n, _)| n));
        let engine = adw::ComboRow::builder()
            .model(&engines)
            .title(tr("Search Engine"))
            .selected(self.session.engine() as u32)
            .build();
        let s = self.session.clone();
        engine.connect_selected_notify(move |r| {
            let _ = s.db.set("engine", &r.selected().to_string());
        });
        general.add(&engine);
        toggle(
            &self.session,
            &general,
            "ask-download",
            tr("Ask Where to Save"),
            &tr("Otherwise files are saved in Downloads."),
            false,
        );
        downloads::destination(&self.session, &general, &self.win);
        let appearance = adw::PreferencesGroup::new();
        pages[1].add(&appearance);
        toggle(
            &self.session,
            &appearance,
            "vertical",
            tr("Vertical Tabs"),
            &tr("Show tabs in a sidebar."),
            false,
        );
        toggle(
            &self.session,
            &appearance,
            "show-sidebar",
            tr("Show Tab Sidebar"),
            &tr("Press F9 to toggle the vertical tab sidebar."),
            true,
        );
        toggle(
            &self.session,
            &appearance,
            "hover",
            tr("Tab Previews"),
            &tr("Show a preview when hovering over a tab."),
            true,
        );
        toggle(
            &self.session,
            &appearance,
            "reload-button",
            tr("Show Reload in Toolbar"),
            &tr("Move Reload from the address bar to the navigation buttons."),
            false,
        );
        let general = adw::PreferencesGroup::new();
        pages[2].add(&general);
        let clear = adw::ActionRow::builder()
            .title(tr("Clear Browsing History…"))
            .activatable(true)
            .build();
        let parent = dialog.downgrade();
        let s = self.session.clone();
        clear.connect_activated(move |_| {
            if let Some(parent) = parent.upgrade() {
                let d = adw::AlertDialog::new(
                    Some(&tr("Clear Browsing History?")),
                    Some(&tr("Bookmarks and website data will be kept.")),
                );
                d.add_response("cancel", &tr("Cancel"));
                d.add_response("clear", &tr("Clear"));
                d.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
                let s = s.clone();
                d.connect_response(Some("clear"), move |_, _| {
                    if s.db.clear_history().is_ok() {
                        s.history_revision.set(s.history_revision.get() + 1);
                        s.transfer_revision.set(s.transfer_revision.get() + 1);
                        s.downloads.clear_history();
                        s.changed(0);
                    }
                });
                d.present(Some(&parent));
            }
        });
        general.add(&clear);
        for path in core::legacy::shared(&glib::home_dir()) {
            let row = adw::ActionRow::builder()
                .title(tr("Remove Old Firefox Profile…"))
                .subtitle(path.to_string_lossy())
                .use_markup(false)
                .activatable(true)
                .build();
            let parent = dialog.downgrade();
            row.connect_activated(move |r| {
                let Some(parent) = parent.upgrade() else { return };
                let warning = tr("Firefox may also use this profile. Its bookmarks, passwords and other data will be lost.");
                let d = adw::AlertDialog::new(
                    Some(&tr("Permanently delete this profile?")),
                    Some(&format!("{warning}\n{}", path.display())),
                );
                d.add_response("cancel", &tr("Cancel"));
                d.add_response("remove", &tr("Delete"));
                d.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
                let row = r.downgrade();
                let path = path.clone();
                d.connect_response(Some("remove"), move |_, _| {
                    if core::legacy::remove_shared(&glib::home_dir(), &path).is_ok() && let Some(r) = row.upgrade(){
                        r.set_visible(false);
                    }
                });
                d.present(Some(&parent));
            });
            general.add(&row);
        }
        let performance = adw::PreferencesGroup::builder()
            .description(tr("Changes take effect when the browser restarts."))
            .build();
        self.blocking_settings(&pages[3]);
        pages[4].add(&performance);
        let idle = adw::PreferencesGroup::builder()
            .title(tr("Inactive Tabs"))
            .build();
        pages[4].add(&idle);
        toggle(
            &self.session,
            &idle,
            "suspend",
            tr("Suspend Inactive Tabs"),
            &tr(
                "Unload background tabs and reload them when selected. Critical memory pressure can unload tabs sooner. Keep tabs with media, calls, downloads or unsaved input open.",
            ),
            true,
        );
        let minutes = [5, 10, 15, 30, 60];
        let delays = gtk::StringList::new(&[
            &tr("5 minutes"),
            &tr("10 minutes"),
            &tr("15 minutes"),
            &tr("30 minutes"),
            &tr("1 hour"),
        ]);
        let current_delay = self
            .session
            .db
            .get("suspend-minutes")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(10);
        let delay = adw::ComboRow::builder()
            .title(tr("Suspend After"))
            .model(&delays)
            .selected(
                minutes
                    .iter()
                    .position(|v| *v == current_delay)
                    .unwrap_or(1) as u32,
            )
            .build();
        let session = self.session.clone();
        delay.connect_selected_notify(move |r| {
            if let Some(value) = minutes.get(r.selected() as usize) {
                let _ = session.db.set("suspend-minutes", &value.to_string());
            }
        });
        idle.add(&delay);
        let exceptions = adw::EntryRow::builder()
            .title(tr("Never Suspend These Domains (comma-separated)"))
            .text(
                self.session
                    .db
                    .get("suspend-exceptions")
                    .unwrap_or_default(),
            )
            .build();
        let session = self.session.clone();
        exceptions.connect_changed(move |r| {
            let _ = session.db.set("suspend-exceptions", &r.text());
        });
        idle.add(&exceptions);
        toggle(
            &self.session,
            &performance,
            "low",
            tr("Reduce Memory Use"),
            &tr(
                "Requests up to three renderer processes and a 64 MiB disk cache. Limits idle pages to 30 FPS. Scrolling starts at the display refresh rate and slows down under load. Video follows the display refresh rate. Uses smaller previews. Enabled by default at 2 GiB of RAM or less.",
            ),
            self.session.low,
        );
        let gpu = adw::PreferencesGroup::new();
        pages[5].add(&gpu);
        toggle(
            &self.session,
            &gpu,
            "gpu",
            tr("Hardware Acceleration"),
            &tr("Changes take effect when the browser restarts."),
            self.session.direct.get(),
        );
        toggle(
            &self.session,
            &gpu,
            "hdr",
            tr("High Dynamic Range"),
            &tr(
                "Use HDR on compatible Wayland displays when enabled in the desktop settings. Restart the browser to apply changes.",
            ),
            true,
        );
        hardware::attach(self, &pages[5]);
        let policy = self.session.policy.borrow();
        let media = adw::PreferencesGroup::builder()
            .title(tr("Video Playback"))
            .description(tr("These preferences apply to new tabs."))
            .build();
        if !browser_engine::NATIVE_MEDIA {
            media.set_sensitive(false);
            media.set_description(Some(&tr("Native codec filtering requires the UFLinux Chromium build. This build uses Chromium’s default codec choices.")));
        }
        pages[6].add(&media);
        let modes = gtk::StringList::new(&[
            &tr("Prefer hardware decoding"),
            &tr("Only preferred codecs"),
            &tr("Allow all codecs"),
        ]);
        let row = adw::ComboRow::builder()
            .title(tr("Video Codecs"))
            .model(&modes)
            .selected(policy.mode)
            .build();
        let s = self.session.clone();
        row.connect_selected_notify(move |r| {
            s.policy.borrow_mut().mode = r.selected();
            let _ = s.db.set("codecs", &r.selected().to_string());
        });
        media.add(&row);
        if let Some(site) = self
            .entry()
            .and_then(|e| web_url(&e.uri))
            .map(|u| u.origin().ascii_serialization())
        {
            let options = gtk::StringList::new(&[
                &tr("Use Default"),
                &tr("Prefer hardware decoding"),
                &tr("Only preferred codecs"),
                &tr("Allow all codecs"),
            ]);
            let site_row = adw::ComboRow::builder()
                .title(&site)
                .use_markup(false)
                .model(&options)
                .selected(policy.sites.get(&site).map_or(0, |m| m + 1))
                .build();
            let s = self.session.clone();
            site_row.connect_selected_notify(move |r| {
                let mut p = s.policy.borrow_mut();
                if let Some(n) = r.selected().checked_sub(1) {
                    p.sites.insert(site.clone(), n);
                } else {
                    p.sites.remove(&site);
                }
                let _ =
                    s.db.set("site-modes", &serde_json::to_string(&p.sites).unwrap());
            });
            media.add(&site_row);
        }
        let installed = adw::PreferencesGroup::builder()
            .title(tr("Web Apps"))
            .description(tr("Removing a launcher keeps its website data."))
            .build();
        let apps = self.session.db.apps().unwrap_or_default();
        if apps.is_empty() {
            installed.add(
                &adw::ActionRow::builder()
                    .title(tr("No web apps installed"))
                    .build(),
            )
        }
        for (id, e) in apps {
            let row = adw::ActionRow::builder()
                .title(&e.title)
                .subtitle(&e.uri)
                .use_markup(false)
                .build();
            let remove = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text(tr("Remove Launcher"))
                .css_classes(["flat"])
                .valign(gtk::Align::Center)
                .build();
            let s = self.session.clone();
            let rw = row.downgrade();
            remove.connect_clicked(move |_| {
                if apps::remove(&s.db, &id).is_ok()
                    && let Some(r) = rw.upgrade()
                {
                    r.set_visible(false)
                }
            });
            row.add_suffix(&remove);
            installed.add(&row);
        }
        pages[7].add(&installed);
        let mut items = Vec::new();
        for (i, p) in pages.iter().enumerate() {
            items.push(Match {
                section: i,
                title: cats[i].0.clone(),
                keywords: format!("{} {}", cats[i].0, cats[i].2).to_lowercase(),
                row: p.upcast_ref::<gtk::Widget>().downgrade(),
            });
            index(p.upcast_ref(), i, &mut items);
        }
        let target = split.downgrade();
        let side = nav.downgrade();
        let show = move |i: usize| {
            if let Some(split) = target.upgrade()
                && let Some(nav) = side.upgrade()
            {
                nav.set_selected(i as u32);
                stack.set_visible_child_name(&i.to_string());
                current.set_title(&pages[i].title());
                split.set_show_content(true);
            }
        };
        let open = show.clone();
        nav.connect_activated(move |_, i| open(i as usize));
        let field = search.downgrade();
        let results = list.downgrade();
        search.connect_search_changed(move |entry| {
            let query = entry.text().trim().to_lowercase();
            list.remove_all();
            choices.set_visible_child_name(if query.is_empty() { "nav" } else { "results" });
            if query.is_empty() {
                return;
            }
            for hit in &items {
                if !query.split_whitespace().all(|q| hit.keywords.contains(q)) {
                    continue;
                }
                let i = hit.section;
                let row = adw::ActionRow::builder()
                    .title(&hit.title)
                    .use_markup(false)
                    .subtitle(&cats[i].0)
                    .title_lines(2)
                    .activatable(true)
                    .build();
                let open = show.clone();
                let item = hit.row.clone();
                let field = field.clone();
                row.connect_activated(move |_| {
                    if let Some(entry) = field.upgrade() {
                        entry.set_text("")
                    }
                    open(i);
                    if let Some(item) = item.upgrade() {
                        glib::idle_add_local_once(move || {
                            item.grab_focus();
                            item.add_css_class("accent");
                            glib::timeout_add_local_once(
                                std::time::Duration::from_secs(2),
                                move || item.remove_css_class("accent"),
                            );
                        });
                    }
                });
                list.append(&row);
            }
        });
        search.connect_activate(move |_| {
            if let Some(list) = results.upgrade()
                && let Some(r) = list.row_at_index(0)
            {
                r.emit_activate()
            }
        });
        let parent = dialog.downgrade();
        search.connect_stop_search(move |entry| {
            if !entry.text().is_empty() {
                entry.set_text("");
            } else if let Some(dialog) = parent.upgrade() {
                dialog.close();
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, k, _, state| {
            if k.to_lower() == gtk::gdk::Key::f
                && state.contains(gtk::gdk::ModifierType::CONTROL_MASK)
            {
                if split.is_collapsed() {
                    split.set_show_content(false)
                }
                search.grab_focus();
                search.select_region(0, -1);
                return glib::Propagation::Stop;
            }
            if k == gtk::gdk::Key::Escape && !search.text().is_empty() {
                search.set_text("");
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        dialog.add_controller(keys);
        dialog.present(Some(&self.win));
    }
}

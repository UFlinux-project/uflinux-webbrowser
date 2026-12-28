use adw::prelude::*;
use browser_core::{self as core, Entry, Store, data_root, tr, web_url};
use browser_engine::{Event, Profile, View};
use browser_media::Policy;
use browser_webapps as apps;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
mod adblocking;
mod dialogs;
mod downloads;
mod hardware;
mod settings;

mod startup;
mod window;
use window::Window;
const ID: &str = "org.uflinux.WebBrowser";

#[derive(Clone, PartialEq)]
enum Mode {
    Browser,
    Private,
    App(String),
    WebView,
}
impl Mode {
    fn minimal(&self) -> bool {
        matches!(self, Self::App(_) | Self::WebView)
    }
}
struct Session {
    db: Store,
    ads: adblocking::State,
    policy: RefCell<Policy>,
    windows: RefCell<Vec<Rc<Window>>>,
    low: bool,
    startup: startup::Startup,
    pressure: window::Pressure,
    history_revision: Cell<u64>,
    transfer_revision: Cell<u64>,
    downloads: downloads::Downloads,
    retries: RefCell<std::collections::HashMap<u64, View>>,
    confirmed_quit: Cell<bool>,
    started: Cell<bool>,
    direct: Cell<bool>,
}
impl Session {
    fn start() -> Self {
        let root = data_root();

        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)
            .expect("browser data directory");
        let db = Store::bootstrap(&root.join("browser.db")).expect("browser database");
        let low = db.get("low").map_or_else(core::constrained, |s| s == "1");
        let gpu = db.get("gpu").as_deref() != Some("0");

        Self {
            retries: RefCell::default(),
            downloads: Default::default(),
            ads: Default::default(),
            db,
            policy: RefCell::default(),
            windows: RefCell::new(Vec::new()),
            low,
            started: Cell::new(false),
            startup: Default::default(),
            pressure: Default::default(),
            history_revision: Cell::default(),
            transfer_revision: Cell::default(),
            confirmed_quit: Cell::default(),
            direct: Cell::new(gpu),
        }
    }
    // A native start page needs no renderer, GPU or network service.
    fn enabled(&self, key: &str, default: bool) -> bool {
        self.db.get(key).map_or(default, |v| v == "1")
    }
    fn engine(&self) -> usize {
        self.db
            .get("engine")
            .and_then(|v| v.parse().ok())
            .filter(|n| *n < core::ENGINES.len())
            .unwrap_or(core::DEFAULT_ENGINE)
    }
    fn quit(self: &Rc<Self>, app: &adw::Application) {
        if !self.confirmed_quit.get()
            && self.downloads.active(None)
            && let Some(w) = self.windows.borrow().last()
        {
            let weak = Rc::downgrade(self);
            let app = app.clone();
            w.confirm_stop(move || {
                if let Some(s) = weak.upgrade() {
                    s.confirmed_quit.set(true);
                    s.quit(&app)
                }
            });
            return;
        }
        self.confirmed_quit.set(true);
        self.downloads.discard(&self.db, None);
        for w in self.windows.borrow().iter() {
            w.dismiss_transient()
        }
        for w in app.windows() {
            w.destroy()
        }
        app.quit();
    }
    fn open(self: &Rc<Self>, app: &adw::Application, mode: Mode, urls: Vec<String>, new: bool) {
        let existing = self
            .windows
            .borrow()
            .iter()
            .rev()
            .find(|w| w.mode == mode)
            .cloned();
        if matches!(mode, Mode::App(_))
            && let Some(w) = &existing
        {
            w.win.present();
            return;
        }
        let w = if !new && mode == Mode::Browser {
            existing
        } else {
            None
        }
        .unwrap_or_else(|| {
            let w = Window::build(app, self.clone(), mode);
            self.windows.borrow_mut().push(w.clone());
            w
        });
        if urls.is_empty() {
            w.add("");
        } else {
            w.add_urls(urls);
        }
        w.win.present();
    }
    fn arguments(
        self: &Rc<Self>,
        app: &adw::Application,
        cmd: &gio::ApplicationCommandLine,
    ) -> bool {
        let args = cmd
            .arguments()
            .into_iter()
            .skip(1)
            .map(|s| s.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        let mut mode = Mode::Browser;
        let mut urls = vec![];
        let mut new = false;
        if args.len() == 2 && args[0] == "--app" {
            let id = &args[1];
            if !apps::valid(id) {
                return false;
            }
            let Ok(entry) = self.db.app(id) else {
                return false;
            };
            if web_url(&entry.uri).is_none() {
                return false;
            }
            mode = Mode::App(id.clone());
            urls.push(entry.uri);
        } else if args.len() == 2 && args[0] == "--webview" {
            let Some(url) = web_url(&args[1]) else {
                return false;
            };
            mode = Mode::WebView;
            urls.push(url.into());
        } else {
            for a in args {
                match a.as_str() {
                    "--new-window" => new = true,
                    "--private-window" => mode = Mode::Private,
                    "--" | "--new-tab" => {}
                    _ if a.starts_with('-') => return false,
                    _ => {
                        let file = cmd.create_file_for_arg(&a);
                        let Some(url) = web_url(&a)
                            .or_else(|| core::local_document(&file.uri()))
                            .or_else(|| core::address(&a, self.engine()))
                        else {
                            return false;
                        };
                        urls.push(url.into());
                    }
                }
            }
        }
        self.open(app, mode, urls, new);
        true
    }
}
pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    app.connect_startup(|app| {
        if let Some(display) = gtk::gdk::Display::default() {
            let style = gtk::CssProvider::new();
            style.load_from_string(
                "label.osd.link-target { padding: 5px 10px; border-radius: 9px; }
                 .find-panel { background: var(--popover-bg-color); color: var(--popover-fg-color); border-radius: 12px; }
                 .find-panel entry { border-radius: 8px; }
                 .download-list, .download-row { background: transparent; }
                 .download-row > row { border-radius: 12px; padding: 4px; }
                 .download-row .title { font-weight: 600; }",
            );
            gtk::style_context_add_provider_for_display(
                &display,
                &style,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let session = Rc::new(Session::start());
        browser_engine::startup_mark("session");
        let quit = gio::SimpleAction::new("quit", None);
        let weak = app.downgrade();
        let quit_session = session.clone();
        quit.connect_activate(move |_, _| {
            if let Some(app) = weak.upgrade() {
                quit_session.quit(&app)
            }
        });
        app.add_action(&quit);
        for (name, accels) in [
            ("app.quit", &["<Ctrl>q"][..]),
            ("win.new", &["<Ctrl>t"]),
            ("win.window", &["<Ctrl>n"]),
            ("win.private", &["<Ctrl><Shift>n"]),
            ("win.close", &["<Ctrl>w"]),
            ("win.location", &["<Ctrl>l"]),
            ("win.history", &["<Ctrl>h"]),
            ("win.favorite", &["<Ctrl>d"]),
            ("win.downloads", &["<Ctrl>j"]),
            ("win.fullscreen", &["F11"]),
            ("win.find", &["<Ctrl>f"]),
            ("win.find-next", &["<Ctrl>g", "F3"]),
            ("win.find-previous", &["<Ctrl><Shift>g", "<Shift>F3"]),
            ("win.reload", &["<Ctrl>r", "F5"]),
            ("win.sidebar", &["F9"]),
            ("win.settings", &["<Ctrl>comma"]),
            ("win.prev-tab", &["<Ctrl>Page_Up", "<Ctrl><Shift>Tab"]),
            ("win.next-tab", &["<Ctrl>Page_Down", "<Ctrl>Tab"]),
            ("win.escape", &["Escape"]),
            ("win.back", &["<Alt>Left"]),
            ("win.forward", &["<Alt>Right"]),
            ("win.in", &["<Ctrl>plus", "<Ctrl>equal"]),
            ("win.out", &["<Ctrl>minus"]),
            ("win.reset", &["<Ctrl>0"]),
        ] {
            app.set_accels_for_action(name, accels);
        }
        let s = session.clone();
        let weak = app.downgrade();
        if let Some(bus) = app.dbus_connection() {
            window::assistant::register(&bus,&session);
            browser_webview::register(&bus, move |uri| {
                if let Some(app) = weak.upgrade() {
                    s.open(&app, Mode::WebView, vec![uri], true)
                }
            })
            .expect("WebView D-Bus interface");
        }
        let s = session.clone();
        app.connect_window_removed(move |_, win| {
            s.windows
                .borrow_mut()
                .retain(|w| w.win.upcast_ref::<gtk::Window>() != win)
        });
        let s = session.clone();
        app.connect_command_line(move |app, cmd| {
            if s.arguments(app, cmd) {
                glib::ExitCode::SUCCESS
            } else {
                glib::ExitCode::FAILURE
            }
        });
        app.connect_shutdown(move |_| {
            session.cancel_probe();
            session.retries.borrow_mut().clear();
            session.downloads.discard(&session.db, None);
            session.windows.borrow_mut().clear()
        });
    });
    let code = app.run();
    browser_engine::shutdown();
    code
}

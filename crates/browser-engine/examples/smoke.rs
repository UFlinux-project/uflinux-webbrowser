use browser_engine::{Event, Profile, View};
use gtk::prelude::*;
fn main() {
    browser_engine::subprocess();
    gtk::init().unwrap();
    let path = std::env::temp_dir().join(format!("uflinux-test-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let arg = std::env::args().nth(1).expect("URL, --pacing or --dmabuf");
    let video = std::env::args().nth(2);
    let direct = arg == "--dmabuf" || video.is_some();
    let pacing = arg == "--dmabuf" || arg == "--pacing";
    if video.is_some() {
        browser_engine::watch_displays(true);
    }
    assert!(browser_engine::start(&path, true, false, !direct));
    let loop_ = glib::MainLoop::new(None, false);
    let passed = std::rc::Rc::new(std::cell::Cell::new(false));
    let pass = passed.clone();
    let done = loop_.clone();
    let win = gtk::Window::builder()
        // Odd dimensions exercise CEF's round-up to whole backing pixels.
        .default_width(701)
        .default_height(481)
        .build();
    let url = if pacing {
        // Wait until the initial tick burst has ended. Without idle wakeups
        // the page would never deliver these animation callbacks.
        "data:text/html,<body><script>setTimeout(()=>requestAnimationFrame(()=>{document.body.style.background='lime';requestAnimationFrame(()=>document.title='PASS')}),700)</script>"
    } else {
        &arg
    };
    let view = View::new(
        url,
        &Profile::normal(),
        &browser_media::Policy::from_devices(&serde_json::Value::Null),
        direct,
        true,
        move |e| match e {
            Event::Title(s) => {
                eprintln!("title={s}");
                if s == "PASS" || s.starts_with('{') || s.starts_with("DECODE ERROR") {
                    if s != "PASS" {
                        let done = done.clone();
                        glib::timeout_add_local_once(
                            std::time::Duration::from_secs(1),
                            move || done.quit(),
                        );
                        return;
                    }
                    pass.set(true);
                    let done = done.clone();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(450),
                        move || done.quit(),
                    );
                }
            }
            Event::Failure(s) => eprintln!("error={s}"),
            _ => {}
        },
    )
    .unwrap();
    win.set_child(Some(view.widget()));
    if video.as_deref() == Some("fullscreen") {
        win.fullscreen();
    }
    win.present();
    let sampled = std::rc::Rc::new(std::cell::Cell::new(false));
    if video.is_some() {
        let sample = sampled.clone();
        let id = view.id();
        glib::timeout_add_local_once(std::time::Duration::from_secs(5), move || {
            if let Some(view) = View::lookup(id) {
                let (backend, target) = view.rendering();
                eprintln!("During playback {backend}, target {target} FPS");
                sample.set(view.playing() && target >= 59);
            }
        });
    }
    let fail = loop_.clone();
    glib::timeout_add_local_once(std::time::Duration::from_secs(17), move || {
        eprintln!("timeout");
        fail.quit()
    });
    loop_.run();
    assert!(!view.paint_unavailable(), "CEF frame capture failed");
    if video.is_some() {
        let (transport, target) = view.rendering();
        eprintln!(
            "Video output {transport}, {target} FPS, HDR {:?}",
            view.hdr_output()
        );
        if arg.ends_with("?hdr") {
            assert_eq!(view.hdr_output().0, "active");
        }
    }
    let frame = view
        .widget()
        .first_child()
        .unwrap()
        .next_sibling()
        .unwrap()
        .downcast::<browser_renderer::Frame>()
        .unwrap();
    if pacing {
        let first = frame.texture().expect("CEF did not paint the page");
        if direct {
            assert!(matches!(
                view.rendering().0,
                "gpu-copy" | "dmabuf" | "dmabuf-f16"
            ));
        } else {
            assert_eq!(view.rendering().0, "bgra");
        }
        let mut pixels = vec![0; (first.width() * first.height() * 4) as usize];
        first.download(&mut pixels, first.width() as usize * 4);
        assert_eq!(&pixels[..4], &[0, 255, 0, 255]);
        drop(first);
        view.widget().set_visible(false);
        assert!(frame.texture().is_none(), "hidden view retained a frame");
        let preview = frame.fallback().expect("No preview for hidden page");
        let scale = win.surface().unwrap().scale().min(3.);
        // At this aspect ratio the low-memory preview is height limited.
        assert_eq!(preview.height(), (140. * scale).ceil() as i32);
        eprintln!(
            "Preview at {scale}x: {}x{}",
            preview.width(),
            preview.height()
        );
        view.widget().set_visible(true);
        assert!(frame.fallback().is_some() || frame.texture().is_some());
        // A remap must never replace the preview with a temporary 1x1 paint.
        let valid = std::rc::Rc::new(std::cell::Cell::new(true));
        let check = valid.clone();
        let tick = frame.add_tick_callback(move |frame, _| {
            if let Some(texture) = frame.texture() {
                check.set(check.get() && texture.width() > 3 && texture.height() > 3);
            } else if frame.fallback().is_none() {
                check.set(false);
            }
            glib::ControlFlow::Continue
        });
        let done = loop_.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(650), move || done.quit());
        loop_.run();
        tick.remove();
        assert!(valid.get(), "empty or tiny frame during remap");
    }
    let texture = frame.texture().expect("CEF did not paint the page");
    assert!(frame.fallback().is_none());
    if video.is_none() || arg.ends_with("?hdr") {
        // Stock CEF supplies a DMA-BUF, but GSK owns the resulting copy and
        // may return a GL texture depending on the display driver.
        match view.rendering().0 {
            "gpu-copy" if direct => assert!(!texture.is::<gtk::gdk::MemoryTexture>()),
            "dmabuf" | "dmabuf-f16" if direct => assert!(texture.is::<gtk::gdk::DmabufTexture>()),
            "bgra" if !direct => assert!(texture.is::<gtk::gdk::MemoryTexture>()),
            other => panic!("unexpected frame transport: {other}"),
        }
    }
    drop(frame);
    let scale = win.surface().unwrap().scale() as f32;
    let pixels = |logical: i32| (logical as f32 * scale).ceil() as i32;
    let expected = (
        pixels(view.widget().width()),
        pixels(view.widget().height()),
    );
    let rendered = (texture.intrinsic_width(), texture.intrinsic_height());
    eprintln!("GDK scale {scale}, frame {rendered:?}, expected {expected:?}");
    drop(texture);
    win.destroy();
    drop(view);
    drop(win);
    browser_engine::shutdown();
    std::fs::remove_dir_all(path).unwrap();
    assert!(passed.get());
    assert!(
        video.is_none() || sampled.get(),
        "video should bypass low memory frame limit"
    );
    assert_eq!(rendered, expected);
}

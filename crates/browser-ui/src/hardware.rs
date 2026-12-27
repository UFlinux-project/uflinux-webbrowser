use super::*;
use serde_json::Value;
use std::collections::BTreeMap;

fn row(title: &str, value: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .use_markup(false)
        .title(title)
        .subtitle(value)
        .subtitle_selectable(true)
        .build()
}
fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn feature(value: &Value) -> String {
    match text(value) {
        name if name.starts_with("enabled") => tr("Enabled"),
        name if name.contains("software") => tr("Software"),
        name if name.starts_with("disabled") => tr("Disabled"),
        _ => tr("Unavailable"),
    }
}
fn graphics(list: &gtk::ListBox, data: &Value) {
    list.remove_all();
    let mut device = String::new();
    let mut renderer = String::new();
    let mut api = String::new();
    let mut driver = String::new();
    for field in data["basic"].as_array().into_iter().flatten() {
        let value = text(&field["value"]);
        let desc = text(&field["description"]);
        if desc.starts_with("GPU") && value.contains("*ACTIVE*") {
            device = value.replace("*ACTIVE*", "")
        }
        if desc == "GL_RENDERER" {
            renderer = value.to_owned()
        }
        if desc.starts_with("GL implementation") {
            api = value.to_owned()
        }
        if desc == "Driver version" || desc == "GL_VERSION" {
            driver = value.to_owned()
        }
    }
    for (name, value) in [
        (tr("Renderer"), renderer),
        (tr("Active GPU"), device),
        (tr("Graphics API"), api),
        (tr("Driver"), driver),
    ] {
        if !value.is_empty() {
            list.append(&row(&name, &value))
        }
    }
    for (label, k) in [
        (tr("Compositing"), "gpu_compositing"),
        (tr("Rasterization"), "rasterization"),
        (tr("Video Decoding"), "video_decode"),
        ("WebGPU".into(), "webgpu"),
        (tr("WebGPU Interoperability"), "webgpu_on_vk_via_gl_interop"),
    ] {
        list.append(&row(&label, &feature(&data["features"][k])));
    }
    let adapter = match &data["adapter"] {
        Value::String(name) => name.clone(),
        Value::Bool(true) => tr("Enabled"),
        _ => tr("Unavailable"),
    };
    list.append(&row(&tr("WebGPU Adapter"), &adapter));
}
fn codec(name: &str) -> &str {
    match name {
        "av01" => "AV1",
        "vp9.0" => "VP9 (0)",
        "vp9.2" => "VP9 (2)",
        "h264" => "H.264",
        "hevc" => "H.265",
        "vp8" => "VP8",
        other => other,
    }
}
fn specs(profile: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(name) = profile["name"].as_str() {
        parts.push(name.to_string())
    } else if let Some(id) = profile["id"].as_i64() {
        parts.push(format!("{} {id}", tr("Profile")))
    }
    let bits = profile["depths"].as_u64().unwrap_or_default();
    for n in [8, 10, 12] {
        if bits & (1 << n) != 0 {
            parts.push(format!("{n} bit"))
        }
    }
    if let (Some(w), Some(h)) = (profile["width"].as_u64(), profile["height"].as_u64())
        && w > 0
        && h > 0
    {
        parts.push(format!("{w} × {h}"))
    }
    parts.join(" · ")
}
fn devices(list: &gtk::ListBox, report: &Value) {
    for device in report["devices"].as_array().into_iter().flatten() {
        let backend = match text(&device["kind"]) {
            "v4l2-mem2m" => "V4L2 M2M",
            "vaapi" => "VA-API",
            "vulkan" => "Vulkan Video",
            _ => continue,
        };
        let title = ["name", "driver", "node", "pci"]
            .into_iter()
            .map(|k| text(&device[k]))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let expand = adw::ExpanderRow::builder()
            .title(backend)
            .subtitle(&title)
            .use_markup(false)
            .build();
        let mut seen = Vec::new();
        for p in device["profiles"].as_array().into_iter().flatten() {
            let family = text(&p["family"]);
            expand.add_row(&row(codec(family), &specs(p)));
            seen.push(family);
        }
        if let Some(map) = device["codecs"].as_object() {
            for name in map.keys() {
                if !seen.contains(&name.as_str()) {
                    expand.add_row(&row(codec(name), ""));
                    seen.push(name)
                }
            }
        }
        if seen.is_empty() {
            expand.add_row(&row(&tr("No supported codecs reported"), ""))
        }
        list.append(&expand);
    }
}
#[derive(Default)]
struct Player {
    decoder: String,
    size: String,
    codec: String,
    range: String,
    hardware: Option<bool>,
    playing: bool,
    ended: Option<std::time::Instant>,
}
impl Player {
    fn properties(&mut self, values: &Value) {
        for prop in values.as_array().into_iter().flatten() {
            let val = text(&prop["value"]);
            match text(&prop["name"]) {
                "kVideoDecoderName" => self.decoder = val.into(),
                "kIsPlatformVideoDecoder" => self.hardware = val.parse().ok(),
                "kResolution" => self.size = val.into(),
                "kVideoTracks" => {
                    if let Ok(tracks) = serde_json::from_str::<Value>(val) {
                        self.codec = text(&tracks[0]["codec"]).to_owned();
                        let desc = tracks[0].to_string().to_uppercase();
                        self.range = if desc.contains("ST2084")
                            || desc.contains("ST 2084")
                            || desc.contains("PQ")
                        {
                            "HDR · PQ"
                        } else if desc.contains("HLG") || desc.contains("STD_B67") {
                            "HDR · HLG"
                        } else {
                            ""
                        }
                        .into();
                    }
                }
                _ => {}
            }
        }
    }
}
fn update_player(players: &mut BTreeMap<String, Player>, event: &Value) {
    let params = &event["params"];
    let Some(id) = params["playerId"].as_str() else {
        return;
    };
    let p = players.entry(id.into()).or_default();
    match text(&event["method"]) {
        "Media.playerPropertiesChanged" => p.properties(&params["properties"]),
        "Media.playerEventsAdded" => {
            for e in params["events"].as_array().into_iter().flatten() {
                let Ok(value) = serde_json::from_str::<Value>(text(&e["value"])) else {
                    continue;
                };
                match text(&value["event"]) {
                    "kPlay" | "kPlaying" => {
                        p.playing = true;
                        p.ended = None
                    }
                    "kPause" | "kWebMediaPlayerDestroyed" => {
                        p.playing = false;
                        p.ended = None
                    }
                    "kEnded" => {
                        p.ended = p.playing.then(std::time::Instant::now);
                        p.playing = false
                    }
                    // Looping players seek back to zero without another Play.
                    "kSeek" if p.ended.is_some() => {
                        p.ended = None;
                        p.playing = true
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}
// Chromium delivers media events in batches. The end of a loop and the
// seek back to zero may be in separate batches. Keep the row across that gap.
const END_GRACE: std::time::Duration = std::time::Duration::from_millis(1500);
fn media(list: &gtk::ListBox, players: &BTreeMap<String, Player>) {
    list.remove_all();
    for player in players.values().filter(|p| {
        !p.decoder.is_empty() && (p.playing || p.ended.is_some_and(|t| t.elapsed() < END_GRACE))
    }) {
        let hw = match player.hardware {
            Some(true) => tr("Platform decoder"),
            Some(false) => tr("Software"),
            None => tr("Unknown"),
        };
        let info = [
            hw.as_str(),
            codec(&player.codec),
            &player.size,
            &player.range,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        list.append(&row(&player.decoder, &info))
    }
    if list.row_at_index(0).is_none() {
        list.append(&row(&tr("No active video reported"), ""))
    }
}
fn group(page: &adw::PreferencesPage, title: &str) -> gtk::ListBox {
    let group = adw::PreferencesGroup::builder().title(title).build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    group.add(&list);
    page.add(&group);
    list
}
fn frame_transport(view: &View) -> String {
    if view.paint_unavailable() {
        return tr("Reload to use software frame transfer.");
    }
    let (backend, fps) = view.rendering();
    let name = match backend {
        "dmabuf-f16" => "DMA-BUF · FP16",
        "dmabuf" => "DMA-BUF",
        "gpu-copy" => "DMA-BUF → GSK",
        "bgra" => "BGRA",
        _ => return tr("Waiting for the first frame…"),
    };
    format!("{name} · {fps} FPS")
}

#[derive(Default)]
struct Watch {
    gpu: Option<browser_engine::Inspector>,
    media: Option<browser_engine::Inspector>,
    generation: u64,
}
pub fn attach(w: &Rc<Window>, page: &adw::PreferencesPage) {
    let control = adw::PreferencesGroup::builder()
        .title(tr("Current Display"))
        .build();
    let refresh = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(tr("Refresh"))
        .css_classes(["flat"])
        .build();
    control.set_header_suffix(Some(&refresh));
    let display = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    // Settings indexes rows before this page maps. Keep the same row for
    // search results, refreshes and native tabs without a Chromium view.
    let transport = row(&tr("Frame Transport"), "");
    transport.set_tooltip_text(Some(&tr(
        "The browser selects DMA-BUF or BGRA automatically.",
    )));
    display.append(&transport);
    control.add(&display);
    page.add(&control);
    let list = group(page, &tr("Chromium Graphics"));
    let video = group(page, &tr("Current Video Playback"));

    let caps = group(page, &tr("Decoder Capabilities"));
    let active = Rc::new(RefCell::new(Watch::default()));
    let weak = Rc::downgrade(w);
    let watchers = active.clone();
    let load = move || {
        let Some(w) = weak.upgrade() else { return };
        let generation = watchers.borrow().generation + 1;
        watchers.replace(Watch {
            generation,
            ..Default::default()
        });
        display.remove_all();
        video.remove_all();
        video.append(&row(&tr("No active video reported"), ""));
        caps.remove_all();
        caps.append(&row(
            &tr("Native Codec Filtering"),
            &if browser_engine::NATIVE_MEDIA {
                tr("Available")
            } else {
                tr("Unavailable in this Chromium build")
            },
        ));

        list.remove_all();
        if let Some(surface) = w.win.surface() {
            let d = surface.display();
            let hz = d
                .monitor_at_surface(&surface)
                .map_or(0, |m| m.refresh_rate());
            let name = if d.type_().name().contains("Wayland") {
                "Wayland"
            } else {
                "X11"
            };
            display.append(&row(
                &tr("Display"),
                &format!(
                    "{name} · {:.0}% · {:.2} Hz",
                    surface.scale() * 100.,
                    hz as f64 / 1000.
                ),
            ));
        }
        display.append(&transport);
        if let Some(v) = w.view() {
            transport.set_subtitle(&frame_transport(&v));
            let (output, mode) = v.hdr_output();
            let hdr = match output {
                "active" => tr("HDR · Linear sRGB (FP16)"),
                "sdk" => tr("SDR · This CEF build lacks HDR output"),
                "disabled" => tr("SDR · HDR disabled"),
                "transport" => tr("SDR · Floating-point DMA-BUF unavailable"),
                "display" if mode.is_none() => tr("SDR · Display mode unavailable"),
                "display" => tr("SDR · Desktop HDR is off"),
                _ => tr("SDR · Waiting for HDR frames"),
            };
            display.append(&row(&tr("Browser Output"), &hdr));
            let presentation = row(&tr("Window Presentation"), "—");
            display.append(&presentation);
            let dropped = row(&tr("Dropped Video Frames"), "—");
            display.append(&dropped);
            let pending = Rc::downgrade(&watchers);
            let transport = transport.clone();
            let window = Rc::downgrade(&w);
            glib::timeout_add_seconds_local(1, move || {
                let Some(state) = pending.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let watch = state.borrow();
                if watch.generation != generation {
                    return glib::ControlFlow::Break;
                }
                let Some(media) = watch.media.as_ref() else {
                    return glib::ControlFlow::Break;
                };
                if let Some(view) = window.upgrade().and_then(|w| w.view()) {
                    transport.set_subtitle(&frame_transport(&view));
                }
                let value = media
                    .sample_playback()
                    .map(|(fps, count)| format!("{fps:.1} FPS · {count} {}", tr("discarded")))
                    .unwrap_or_else(|| "—".into());
                presentation.set_subtitle(&value);
                glib::ControlFlow::Continue
            });
            let players = Rc::new(RefCell::new(BTreeMap::new()));
            let video = video.downgrade();
            watchers.borrow_mut().media = Some(v.observe_media(move |data| {
                let Some(list) = video.upgrade() else { return };
                if data["id"] == 104 {
                    let counts = &data["result"]["result"]["value"];
                    let total = counts[0].as_u64().unwrap_or(0);
                    let lost = counts[1].as_u64().unwrap_or(0);
                    if total > 0 && lost <= total {
                        dropped.set_subtitle(&format!(
                            "{lost} / {total} ({:.2}%)",
                            100. * lost as f64 / total as f64
                        ));
                    } else {
                        dropped.set_subtitle("—");
                    }
                    return;
                }
                if !text(&data["method"]).starts_with("Media.") {
                    return;
                }
                let now = std::time::Instant::now();
                update_player(&mut players.borrow_mut(), &data);
                let current = players.borrow();
                media(&list, &current);
                if current.values().any(|p| p.ended.is_some_and(|t| t >= now)) {
                    let weak = Rc::downgrade(&players);
                    let list = list.downgrade();
                    glib::timeout_add_local_once(END_GRACE, move || {
                        if let (Some(players), Some(list)) = (weak.upgrade(), list.upgrade()) {
                            media(&list, &players.borrow())
                        }
                    });
                }
            }));
        } else {
            transport.set_subtitle(&tr("Open a website to see the active mode."));
        }
        if w.session.started.get() {
            list.append(&row(&tr("Reading graphics information…"), ""));
            let target = list.downgrade();
            let pending = Rc::downgrade(&watchers);
            watchers.borrow_mut().gpu = browser_engine::gpu_report(move |value| {
                if let Some(list) = target.upgrade()
                    && let Some(state) = pending.upgrade()
                    && state.borrow().generation == generation
                {
                    graphics(&list, &value);
                    state.borrow_mut().gpu.take();
                }
            });
            let pending = Rc::downgrade(&watchers);
            let target = list.downgrade();
            glib::timeout_add_local_once(std::time::Duration::from_secs(5), move || {
                if let Some(state) = pending.upgrade()
                    && state.borrow().generation == generation
                    && let Some(list) = target.upgrade()
                    && list.is_mapped()
                {
                    state.borrow_mut().gpu.take();
                    if list.row_at_index(1).is_none() {
                        graphics(&list, &Value::Null)
                    }
                }
            });
        } else {
            list.append(&row(
                &tr("Open a website to see Chromium graphics information."),
                "",
            ))
        }
        let caps = caps.downgrade();
        let pending = Rc::downgrade(&watchers);
        let accelerated = w.session.direct.get();
        w.session.detect(true, move |report| {
            glib::spawn_future_local(async move {
                let Ok(vulkan) = gio::spawn_blocking(browser_media::vulkan_video).await else {
                    return;
                };
                let Some(list) = caps.upgrade() else { return };
                if !pending
                    .upgrade()
                    .is_some_and(|s| s.borrow().generation == generation)
                {
                    return;
                }
                let p = Policy::from_devices(&report);
                let pref = if !accelerated {
                    tr("Disabled")
                } else if p.v4l2 {
                    "V4L2 M2M".into()
                } else if report["devices"].as_array().is_some_and(|ds| {
                    ds.iter().any(|d| {
                        d["kind"] == "vaapi"
                            && d["codecs"].as_object().is_some_and(|m| !m.is_empty())
                    })
                }) && cfg!(any(target_arch = "aarch64", target_arch = "x86_64"))
                {
                    "VA-API".into()
                } else {
                    tr("Automatic")
                };
                list.append(&row(&tr("Preferred Backend"), &pref));
                devices(&list, &report);
                devices(&list, &vulkan);
                if list.row_at_index(1).is_none() {
                    list.append(&row(&tr("No supported codecs reported"), ""))
                }
            });
        });
    };
    let on_map = load.clone();
    page.connect_map(move |_| on_map());
    refresh.connect_clicked(move |_| load());
    page.connect_unmap(move |_| {
        let generation = active.borrow().generation + 1;
        active.replace(Watch {
            generation,
            ..Default::default()
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn decoder_and_playback_state_survive_looping() {
        let mut players = BTreeMap::new();
        let properties = json!({"method":"Media.playerPropertiesChanged","params":{
            "playerId":"1", "properties":[
                {"name":"kVideoDecoderName","value":"VpxVideoDecoder"},
                {"name":"kVideoTracks","value":r#"[{"codec":"vp8"}]"#},
                {"name":"kIsPlatformVideoDecoder","value":"false"}
            ]
        }});
        update_player(&mut players, &properties);
        for (name, active) in [
            ("kPlay", true),
            ("kEnded", false),
            ("kSeek", true),
            ("kPause", false),
            ("kSeek", false),
        ] {
            let event = json!({"method":"Media.playerEventsAdded","params":{
                "playerId":"1","events":[{"value":json!({"event":name}).to_string()}]
            }});
            update_player(&mut players, &event);
            let player = &players["1"];
            assert_eq!(player.hardware, Some(false));
            assert_eq!(player.codec, "vp8");
            assert_eq!(player.decoder, "VpxVideoDecoder");
            assert_eq!(player.playing, active);
        }
    }
}

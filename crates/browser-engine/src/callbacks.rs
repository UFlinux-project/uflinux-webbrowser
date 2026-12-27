use super::blocking::get_resource_request_handler;
use super::*;
use std::ffi::c_void;
unsafe fn lookup<T>(p: *mut T) -> Option<Rc<Inner>> {
    VIEWS.with_borrow(|m| m.get(&id(p))?.upgrade())
}
unsafe fn send<T>(p: *mut T, e: Event) {
    if let Some(v) = lookup(p) {
        v.event(e)
    }
}
macro_rules! getter{
 ($name:ident,$ty:ident,$($field:ident),*)=>{
 unsafe extern "C" fn $name(p:*mut cef_client_t)->*mut $ty{
 handler($ty{$($field:Some($field),)*..Default::default()},id(p))
 }
 }}
pub unsafe fn client(id: u64) -> *mut cef_client_t {
    handler(
        cef_client_t {
            on_process_message_received: Some(activity::receive),
            get_render_handler: Some(render),
            get_request_handler: Some(request),
            get_life_span_handler: Some(life),
            get_load_handler: Some(load),
            get_find_handler: Some(find_handler),
            get_display_handler: Some(display),
            get_download_handler: Some(download),
            get_dialog_handler: Some(dialog),
            get_jsdialog_handler: Some(javascript),
            get_context_menu_handler: Some(menu),
            ..Default::default()
        },
        id,
    )
}
getter!(find_handler, cef_find_handler_t, on_find_result);
unsafe extern "C" fn on_find_result(
    p: *mut cef_find_handler_t,
    b: Browser,
    request: i32,
    count: i32,
    selection: *const cef_rect_t,
    position: i32,
    complete: i32,
) {
    let _browser = Ref(b);
    send(
        p,
        Event::FindResult(FindResult {
            request,
            count,
            position,
            complete: complete != 0,
            selection: selection
                .as_ref()
                .filter(|r| r.width > 0 && r.height > 0)
                .map(|r| gtk::gdk::Rectangle::new(r.x, r.y, r.width, r.height)),
        }),
    );
}
unsafe extern "C" fn render(p: *mut cef_client_t) -> *mut cef_render_handler_t {
    handler(
        cef_render_handler_t {
            get_view_rect: Some(rect),
            get_screen_info: Some(screen),
            on_popup_show: Some(show),
            on_popup_size: Some(size),
            on_paint: Some(paint),
            #[cfg(not(deferred_paint))]
            on_accelerated_paint: Some(copy_accel),
            #[cfg(deferred_paint)]
            on_accelerated_paint2: Some(accelerated),
            #[cfg(deferred_paint)]
            on_frame_demand: Some(frame_demand),
            #[cfg(deferred_paint)]
            use_software_paint: Some(software_requested),
            ..Default::default()
        },
        id(p),
    )
}
type Render = *mut cef_render_handler_t;
pub(super) type Browser = *mut cef_browser_t;
pub(super) type Frame = *mut cef_frame_t;
pub(super) type Str = *const cef_string_t;
unsafe extern "C" fn rect(p: Render, b: Browser, r: *mut cef_rect_t) {
    let _b = Ref(b);
    *r = lookup(p).map_or(
        cef_rect_t {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        |v| v.dimensions(),
    );
}
unsafe extern "C" fn screen(p: Render, b: Browser, s: *mut cef_screen_info_t) -> i32 {
    let _b = Ref(b);
    let Some(v) = lookup(p) else { return 0 };
    let linear = v.wants_hdr();
    (*s).depth = if linear { 64 } else { 24 };
    (*s).depth_per_component = if linear { 16 } else { 8 };
    (*s).device_scale_factor = v.scale();
    (*s).rect = v.dimensions();
    (*s).available_rect = (*s).rect;
    1
}
unsafe extern "C" fn show(p: Render, b: Browser, visible: i32) {
    let _b = Ref(b);
    if let Some(v) = lookup(p) {
        v.popup.set_visible(visible != 0);
        if visible == 0 {
            v.popup.set_texture(None);
        }
    }
}
unsafe extern "C" fn size(p: Render, b: Browser, r: *const cef_rect_t) {
    let _b = Ref(b);
    if let Some(v) = lookup(p) {
        v.popup.set_margin_start((*r).x.max(0));
        v.popup.set_margin_top((*r).y.max(0));
        v.popup.set_size_request((*r).width, (*r).height);
    }
}
unsafe extern "C" fn paint(
    p: Render,
    b: Browser,
    kind: u32,
    count: usize,
    dirty: *const cef_rect_t,
    buffer: *const c_void,
    w: i32,
    h: i32,
) {
    let _b = Ref(b);
    let Some(v) = lookup(p) else { return };
    if (!v.pacer.visible.get() && !v.initial.get())
        || buffer.is_null()
        || !(1..=32768).contains(&w)
        || !(1..=32768).contains(&h)
    {
        return;
    }
    let pixels = std::slice::from_raw_parts(buffer.cast(), w as usize * h as usize * 4);
    let rects = if dirty.is_null() || count > 128 {
        &[][..]
    } else {
        std::slice::from_raw_parts(dirty, count)
    };
    let start = glib::monotonic_time();
    let bytes = v.picture(kind).paint_region(
        w,
        h,
        pixels,
        rects.iter().map(|r| (r.x, r.y, r.width, r.height)),
    );
    if kind == PET_VIEW {
        v.paint_cost(start, bytes);
    }
    v.painted(kind, "bgra");
}

// Chromium letterboxes an old compositor frame into the new viewport while
// entering or leaving fullscreen. Keep the last complete frame through this
// transition. Never expose the padding or disable GPU capture on a resize.
fn letterboxed(extra: &cef_accelerated_paint_info_common_t) -> bool {
    let s = extra.coded_size;
    let r = extra.content_rect;
    r.x >= 0
        && r.y >= 0
        && r.width > 0
        && r.height > 0
        && r.x.checked_add(r.width).is_some_and(|x| x <= s.width)
        && r.y.checked_add(r.height).is_some_and(|y| y <= s.height)
        && (r.width < s.width || r.height < s.height)
}

struct Layout {
    width: u32,
    height: u32,
    format: browser_renderer::Format,
    modifier: u64,
    planes: [browser_renderer::Plane; 4],
    count: usize,
}
fn capture_layout(
    v: &Rc<Inner>,
    kind: u32,
    info: Option<&cef_accelerated_paint_info_t>,
) -> Option<Layout> {
    if (!v.pacer.visible.get() && !v.initial.get())
        || v.failed.get()
        || (kind == PET_POPUP && !v.popup.is_visible())
    {
        return None;
    }
    let Some(i) = info.filter(|i| {
        i.size >= size_of::<cef_accelerated_paint_info_t>()
            && i.extra.size >= size_of::<cef_accelerated_paint_info_common_t>()
    }) else {
        v.reject_shared_frame();
        return None;
    };
    if letterboxed(&i.extra) {
        if kind == PET_VIEW {
            v.await_frame();
        }
        return None;
    }
    let layout = frame_layout(i);
    if layout.is_none() {
        v.reject_shared_frame();
    }
    layout
}

fn frame_layout(i: &cef_accelerated_paint_info_t) -> Option<Layout> {
    use browser_renderer::Format;
    let format = match i.format {
        CEF_COLOR_TYPE_RGBA_8888 => Format::Rgba,
        CEF_COLOR_TYPE_BGRA_8888 => Format::Bgra,
        #[cfg(hdr_paint)]
        CEF_COLOR_TYPE_RGBA_F16 => Format::LinearF16,
        _ => return None,
    };
    let s = i.extra.coded_size;
    // Never expose padding or scale a cropped frame to the full page.
    let full =
        |rect: cef_rect_t| (rect.x, rect.y, rect.width, rect.height) == (0, 0, s.width, s.height);
    if !full(i.extra.visible_rect) || !full(i.extra.content_rect) {
        return None;
    }
    let planes = i.planes.get(..usize::try_from(i.plane_count).ok()?)?;
    if i.modifier == 0 {
        let first = planes.first()?;
        let rows = u64::try_from(s.height).ok()?.checked_sub(1)?;
        let bytes = rows
            .checked_mul(u64::from(first.stride))?
            .checked_add(u64::from(format.bytes()) * u64::try_from(s.width).ok()?)?;
        if first.size != 0 && first.size < bytes {
            return None;
        }
    }
    let mut layout = [browser_renderer::Plane::default(); 4];
    for (dst, src) in layout.iter_mut().zip(planes) {
        src.offset.checked_add(src.size)?;
        *dst = browser_renderer::Plane {
            fd: src.fd,
            stride: src.stride,
            offset: src.offset,
        };
    }

    Some(Layout {
        width: s.width.try_into().ok()?,
        height: s.height.try_into().ok()?,
        format,
        modifier: i.modifier,
        planes: layout,
        count: planes.len(),
    })
}
#[cfg(not(deferred_paint))]
unsafe extern "C" fn copy_accel(
    p: Render,
    b: Browser,
    kind: u32,
    _: usize,
    _: *const cef_rect_t,
    info: *const cef_accelerated_paint_info_t,
) {
    let _b = Ref(b);
    let Some(v) = lookup(p) else { return };
    let Some(layout) = capture_layout(&v, kind, info.as_ref()) else {
        return;
    };
    // An as-yet unparented popup will be invalidated when it maps.
    let Some(renderer) = v.widget.native().and_then(|n| n.renderer()) else {
        return;
    };
    let start = glib::monotonic_time();
    let key = Some((layout.format.fourcc(), layout.modifier));
    let changed = v.capture_layout.replace(key) != key;
    let frame = browser_renderer::copy_dmabuf(
        &renderer,
        &v.widget.display(),
        layout.width,
        layout.height,
        layout.format,
        layout.modifier,
        &layout.planes[..layout.count],
    );
    if let Some(texture) = frame {
        v.present_texture(kind, texture);
        if changed {
            FAILED_CAPTURES.with_borrow_mut(|failures| {
                let display = v.widget.display();
                let monitor = v.surface().and_then(|s| display.monitor_at_surface(&s));
                failures.retain(|f| f.display != display || f.monitor != monitor || f.layout != key)
            });
        }
        v.paint_cost(start, 0);
        v.painted(kind, "gpu-copy");
    } else {
        eprintln!(
            "uflinux-frames display={} size={}x{} format={:?} modifier={:#x} import failed",
            v.widget.display().name(),
            layout.width,
            layout.height,
            layout.format,
            layout.modifier
        );
        v.reject_shared_frame();
    }
}
#[cfg(deferred_paint)]
unsafe extern "C" fn accelerated(
    p: Render,
    b: Browser,
    kind: u32,
    _: usize,
    _: *const cef_rect_t,
    info: *const cef_accelerated_paint_info_t,
    callback: *mut cef_callback_t,
) -> i32 {
    let (_b, guard) = (Ref(b), runtime::PaintLease::new(callback));
    let Some(v) = lookup(p) else { return 1 };
    let Some(layout) = capture_layout(&v, kind, info.as_ref()) else {
        return 1;
    };
    if callback.is_null() {
        v.reject_shared_frame();
        return 1;
    }
    let linear = layout.format == browser_renderer::Format::LinearF16;
    let start = glib::monotonic_time();
    let texture = browser_renderer::import(
        &v.widget.display(),
        layout.width,
        layout.height,
        layout.format,
        layout.modifier,
        &layout.planes[..layout.count],
        guard,
    );
    if let Some(texture) = texture {
        v.present_texture(kind, texture);
        v.paint_cost(start, 0);
        v.painted(kind, if linear { "dmabuf-f16" } else { "dmabuf" });
    } else {
        eprintln!(
            "uflinux-frames display={} size={}x{} format={:?} modifier={:#x} import failed",
            v.widget.display().name(),
            layout.width,
            layout.height,
            layout.format,
            layout.modifier
        );
        v.reject_shared_frame();
    }
    1
}

#[cfg(deferred_paint)]
unsafe extern "C" fn software_requested(p: Render, b: Browser) -> i32 {
    let _b = Ref(b);
    lookup(p).is_none_or(|v| v.failed.get()).into()
}

#[cfg(deferred_paint)]
unsafe extern "C" fn frame_demand(p: Render, b: Browser, source: u64, needed: i32) {
    let _b = Ref(b);
    if let Some(v) = lookup(p) {
        v.demand(source, needed != 0);
    }
}

getter!(
    life,
    cef_life_span_handler_t,
    on_after_created,
    on_before_close,
    on_before_popup,
    on_before_popup_aborted
);
unsafe extern "C" fn on_after_created(p: *mut cef_life_span_handler_t, b: Browser) {
    POPUPS.with_borrow_mut(|m| m.retain(|_, view_id| *view_id != id(p)));
    if let Some(v) = lookup(p) {
        v.browser.set(b);
        if let Some(url) = v.pending.take() {
            let weak = Rc::downgrade(&v);
            glib::idle_add_local_once(move || {
                if let Some(inner) = weak.upgrade() {
                    View(inner).navigate(&url);
                }
            });
        }
        v.refresh_screen();
        v.host(|h| {
            call!(
                h,
                was_hidden,
                (!v.pacer.visible.get() && !v.initial.get()).into()
            );
            call!(h, set_focus, v.widget.has_focus().into())
        });
    } else {
        // The tab closed while CEF was creating the request context. Closing
        // inside OnAfterCreated would re-enter CEF before creation finishes.
        runtime::close_later(Ref(b));
    }
}
unsafe extern "C" fn on_before_close(p: *mut cef_life_span_handler_t, b: Browser) {
    let _b = Ref(b);
    LIVE.with(|n| n.set(n.get().saturating_sub(1)));
    if let Some(v) = lookup(p) {
        v.pacer.stop();
        drop(Ref(v.browser.replace(null_mut())));
        v.event(Event::Closed);
    }
}
getter!(
    request,
    cef_request_handler_t,
    on_open_urlfrom_tab,
    on_certificate_error,
    get_resource_request_handler
);
unsafe extern "C" fn on_open_urlfrom_tab(
    p: *mut cef_request_handler_t,
    b: Browser,
    f: Frame,
    url: Str,
    disposition: u32,
    gesture: i32,
) -> i32 {
    let _refs = (Ref(b), Ref(f));
    let Some(target) = Target::from_cef(disposition) else {
        return 0;
    };
    if gesture != 0 {
        send(p, Event::Link(read(url), target))
    }
    1
}
unsafe extern "C" fn on_certificate_error(
    p: *mut cef_request_handler_t,
    b: Browser,
    _: i32,
    url: Str,
    info: *mut cef_sslinfo_t,
    cb: *mut cef_callback_t,
) -> i32 {
    let _refs = (Ref(b), Ref(info), Ref(cb));
    let cert = if info.is_null() {
        None
    } else {
        certificate(call!(info, get_x509_certificate))
    };
    send(p, Event::CertificateError(read(url), cert));
    // Keep Chromium's default refusal. There is no bypass in the site panel.
    0
}
thread_local! { static POPUPS:RefCell<HashMap<(u64,i32),u64>>=RefCell::default(); }
unsafe extern "C" fn on_before_popup(
    p: *mut cef_life_span_handler_t,
    b: Browser,
    f: Frame,
    popup: i32,
    url: Str,
    _: Str,
    disposition: u32,
    gesture: i32,
    _: *const cef_popup_features_t,
    window: *mut cef_window_info_t,
    new_client: *mut *mut cef_client_t,
    settings: *mut cef_browser_settings_t,
    extra: *mut *mut cef_dictionary_value_t,
    _: *mut i32,
) -> i32 {
    let _refs = (Ref(b), Ref(f));
    let Some(v) = lookup(p) else { return 1 };
    if gesture == 0 || window.is_null() || new_client.is_null() || settings.is_null() {
        return 1;
    }
    let target = Target::from_cef(disposition).unwrap_or(Target::Foreground);
    if matches!(target, Target::Private | Target::Save) {
        v.event(Event::Link(read(url), target));
        return 1;
    }
    // Adopt the actual Chromium popup, preserving opener, POST body, profile
    // and about:blank windows populated by script.
    let (child, info, s) = View::allocate(
        v.scope.clone(),
        v.direct && can_capture(v.surface().as_ref()),
        v.low,
        v.policy.clone(),
    );
    (*window).windowless_rendering_enabled = 1;
    (*window).shared_texture_enabled = info.shared_texture_enabled;
    (*window).external_begin_frame_enabled = info.external_begin_frame_enabled;
    (*window).runtime_style = info.runtime_style;
    (*settings).windowless_frame_rate = s.windowless_frame_rate;
    *new_client = client(child.id());
    if !extra.is_null() {
        if (*extra).is_null() {
            *extra = cef().cef_dictionary_value_create()
        }
        call!(
            *extra,
            set_string,
            &Wide::new("policy").raw(),
            &Wide::new(&v.policy).raw()
        );
    }
    POPUPS.with_borrow_mut(|m| m.insert((v.id, popup), child.id()));
    LIVE.with(|n| n.set(n.get() + 1));
    v.event(Event::Popup(child, target));
    0
}
unsafe extern "C" fn on_before_popup_aborted(
    p: *mut cef_life_span_handler_t,
    b: Browser,
    popup: i32,
) {
    let _b = Ref(b);
    if let Some(id) = POPUPS.with_borrow_mut(|m| m.remove(&(id(p), popup))) {
        LIVE.with(|n| n.set(n.get().saturating_sub(1)));
        if let Some(v) = VIEWS.with_borrow(|m| m.get(&id)?.upgrade()) {
            v.event(Event::Closed)
        }
    }
}
getter!(
    load,
    cef_load_handler_t,
    on_loading_state_change,
    on_load_start,
    on_load_error
);
unsafe extern "C" fn on_load_start(
    p: *mut cef_load_handler_t,
    b: Browser,
    f: Frame,
    _: cef_transition_type_t,
) {
    let _refs = (Ref(b), Ref(f));
    if !f.is_null() {
        blocking::start(id(p), f);
    }
    if !f.is_null()
        && call!(f, is_main) != 0
        && let Some(v) = lookup(p)
    {
        v.cancel_scroll();
        v.reset_activity();
    }
}
unsafe extern "C" fn on_loading_state_change(
    p: *mut cef_load_handler_t,
    b: Browser,
    busy: i32,
    back: i32,
    next: i32,
) {
    let _b = Ref(b);
    if let Some(v) = lookup(p) {
        v.wake();
        v.loaded.set(busy == 0);
        v.check_first_frame();
        v.event(Event::Loading(busy != 0, back != 0, next != 0));
    }
}
unsafe extern "C" fn on_load_error(
    p: *mut cef_load_handler_t,
    b: Browser,
    f: Frame,
    code: i32,
    text: Str,
    failed_url: Str,
) {
    let (_b, _f) = (Ref(b), Ref(f));
    if code != ERR_ABORTED && call!(f, is_main) != 0 {
        let url = read(failed_url);
        if (-299..=-200).contains(&code) {
            send(p, Event::Address(url.clone()));
            send(p, Event::CertificateError(url, None));
        }
        send(p, Event::Failure(read(text)))
    }
}
getter!(
    display,
    cef_display_handler_t,
    on_address_change,
    on_title_change,
    on_loading_progress_change,
    on_fullscreen_mode_change,
    on_cursor_change,
    on_favicon_urlchange,
    on_tooltip,
    on_status_message
);
unsafe extern "C" fn on_favicon_urlchange(p: Display, b: Browser, list: cef_string_list_t) {
    let _b = Ref(b);
    let mut url = cef_string_t::default();
    if cef().cef_string_list_size(list) > 0 && cef().cef_string_list_value(list, 0, &mut url) != 0 {
        let text = read(&url);
        cef().cef_string_utf16_clear(&mut url);
        if let Some(v) = lookup(p)
            && (text.starts_with("https://")
                || text.starts_with("http://")
                || text.starts_with("data:image/"))
        {
            View(v).image(&text, true)
        }
    }
}
type Display = *mut cef_display_handler_t;
unsafe extern "C" fn on_cursor_change(
    p: Display,
    b: Browser,
    _: cef_cursor_handle_t,
    kind: cef_cursor_type_t,
    _: *const cef_cursor_info_t,
) -> i32 {
    let _b = Ref(b);
    if let Some(v) = lookup(p) {
        let name = match kind {
            CT_HAND => "pointer",
            CT_IBEAM => "text",
            CT_CROSS => "crosshair",
            CT_WAIT => "wait",
            CT_PROGRESS => "progress",
            CT_HELP => "help",
            CT_NONE => "none",
            CT_GRAB => "grab",
            CT_GRABBING => "grabbing",
            CT_NOTALLOWED => "not-allowed",
            CT_ZOOMIN => "zoom-in",
            CT_ZOOMOUT => "zoom-out",
            CT_NORTHRESIZE | CT_SOUTHRESIZE | CT_NORTHSOUTHRESIZE => "ns-resize",
            CT_EASTRESIZE | CT_WESTRESIZE | CT_EASTWESTRESIZE => "ew-resize",
            CT_NORTHWESTRESIZE | CT_SOUTHEASTRESIZE | CT_NORTHWESTSOUTHEASTRESIZE => "nwse-resize",
            CT_NORTHEASTRESIZE | CT_SOUTHWESTRESIZE | CT_NORTHEASTSOUTHWESTRESIZE => "nesw-resize",
            _ => "default",
        };
        v.widget.set_cursor_from_name(Some(name));
    }
    1
}
unsafe extern "C" fn on_tooltip(p: Display, b: Browser, s: *mut cef_string_t) -> i32 {
    let _b = Ref(b);
    if let Some(v) = lookup(p) {
        let tip = read(s);
        v.widget
            .set_tooltip_text((!tip.is_empty()).then_some(tip.as_str()));
    }
    1
}
unsafe extern "C" fn on_status_message(p: Display, b: Browser, s: Str) {
    let _b = Ref(b);
    if let Some(v) = lookup(p) {
        let text = read(s);
        v.status.set_visible(!text.is_empty());
        v.status.set_label(&text);
    }
}
unsafe extern "C" fn on_address_change(p: Display, b: Browser, f: Frame, url: Str) {
    let (_b, _f) = (Ref(b), Ref(f));
    if call!(f, is_main) != 0 {
        send(p, Event::Address(read(url)))
    }
}
unsafe extern "C" fn on_title_change(p: Display, b: Browser, title: Str) {
    let _b = Ref(b);
    send(p, Event::Title(read(title)))
}
unsafe extern "C" fn on_loading_progress_change(p: Display, b: Browser, value: f64) {
    let _b = Ref(b);
    send(p, Event::Progress(value))
}
unsafe extern "C" fn on_fullscreen_mode_change(p: Display, b: Browser, value: i32) {
    let _b = Ref(b);
    send(p, Event::Fullscreen(value != 0))
}
getter!(
    download,
    cef_download_handler_t,
    can_download,
    on_before_download,
    on_download_updated
);
unsafe extern "C" fn can_download(
    p: *mut cef_download_handler_t,
    b: Browser,
    url: Str,
    method: Str,
) -> i32 {
    let _b = Ref(b);
    let Some(v) = lookup(p) else { return 0 };
    let mut methods = v.download_methods.borrow_mut();
    if methods.len() >= 64 {
        methods.clear()
    }
    let get = read(method) == "GET";
    methods
        .entry(read(url))
        .and_modify(|old| *old &= get)
        .or_insert(get);
    1
}
unsafe extern "C" fn on_before_download(
    p: *mut cef_download_handler_t,
    b: Browser,
    item: *mut cef_download_item_t,
    name: Str,
    cb: *mut cef_before_download_callback_t,
) -> i32 {
    let _refs = (Ref(b), Ref(item));
    let source = take(call!(item, get_original_url));
    let get = lookup(p)
        .and_then(|v| v.download_methods.borrow_mut().remove(&source))
        .unwrap_or(false);
    let frame = Ref(call!(b, get_main_frame));
    let site = if frame.0.is_null() {
        String::new()
    } else {
        take(call!(frame.0, get_url))
    };
    send(
        p,
        Event::Save(SaveRequest {
            id: call!(item, get_id),
            suggested: read(name),
            source,
            site,
            get,
            callback: Ref(cb),
        }),
    );
    1
}
unsafe extern "C" fn on_download_updated(
    p: *mut cef_download_handler_t,
    b: Browser,
    item: *mut cef_download_item_t,
    cb: *mut cef_download_item_callback_t,
) {
    let _refs = (Ref(b), Ref(item));
    let callback = Ref(cb);
    if call!(item, is_valid) == 0 {
        return;
    }
    let state = if call!(item, is_complete) != 0 {
        DownloadState::Complete
    } else if call!(item, is_canceled) != 0 {
        DownloadState::Cancelled
    } else if call!(item, is_interrupted) != 0 {
        DownloadState::Interrupted(call!(item, get_interrupt_reason) as i32)
    } else if call!(item, is_paused) != 0 {
        DownloadState::Paused
    } else {
        DownloadState::Running
    };
    send(
        p,
        Event::Transfer(Transfer {
            id: call!(item, get_id),
            state,
            callback: state.active().then_some(callback),
            path: take(call!(item, get_full_path)),
            name: take(call!(item, get_suggested_file_name)),
            mime: take(call!(item, get_mime_type)),
            received: call!(item, get_received_bytes),
            total: call!(item, get_total_bytes),
            speed: call!(item, get_current_speed),
        }),
    )
}
getter!(menu, cef_context_menu_handler_t, on_before_context_menu);
unsafe extern "C" fn on_before_context_menu(
    p: *mut cef_context_menu_handler_t,
    b: Browser,
    f: Frame,
    params: *mut cef_context_menu_params_t,
    model: *mut cef_menu_model_t,
) {
    let _refs = (Ref(b), Ref(f), Ref(params), Ref(model));
    call!(model, clear);
    send(
        p,
        Event::Context(Context {
            x: call!(params, get_xcoord),
            y: call!(params, get_ycoord),
            link: take(call!(params, get_link_url)),
            selection: take(call!(params, get_selection_text)),
            image: if call!(params, get_media_type) == CM_MEDIATYPE_IMAGE {
                take(call!(params, get_source_url))
            } else {
                String::new()
            },
            editable: call!(params, is_editable) != 0,
            flags: call!(params, get_edit_state_flags),
        }),
    );
}

getter!(dialog, cef_dialog_handler_t, on_file_dialog);
unsafe extern "C" fn on_file_dialog(
    p: *mut cef_dialog_handler_t,
    b: Browser,
    mode: u32,
    _: Str,
    default_path: Str,
    _: cef_string_list_t,
    _: cef_string_list_t,
    _: cef_string_list_t,
    cb: *mut cef_file_dialog_callback_t,
) -> i32 {
    let (_b, cb) = (Ref(b), Ref(cb));
    let Some(parent) = lookup(p).and_then(|v| v.widget.root()?.downcast::<gtk::Window>().ok())
    else {
        call!(cb.0, cancel);
        return 1;
    };
    let dialog = gtk::FileDialog::new();
    if mode == FILE_DIALOG_SAVE
        && let Some(n) = Path::new(&read(default_path)).file_name()
    {
        dialog.set_initial_name(Some(&n.to_string_lossy()));
    }
    glib::spawn_future_local(async move {
        let mut files = vec![];
        match mode {
            FILE_DIALOG_OPEN_MULTIPLE => {
                if let Ok(list) = dialog.open_multiple_future(Some(&parent)).await {
                    files.extend(list.iter::<gtk::gio::File>().flatten());
                }
            }
            FILE_DIALOG_OPEN => files.extend(dialog.open_future(Some(&parent)).await),
            FILE_DIALOG_OPEN_FOLDER => {
                files.extend(dialog.select_folder_future(Some(&parent)).await)
            }
            FILE_DIALOG_SAVE => files.extend(dialog.save_future(Some(&parent)).await),
            _ => {}
        }
        let paths = cef().cef_string_list_alloc();
        for path in files.iter().filter_map(|f| f.path()) {
            cef().cef_string_list_append(paths, &Wide::new(&path.to_string_lossy()).raw());
        }
        if cef().cef_string_list_size(paths) > 0 {
            call!(cb.0, cont, paths)
        } else {
            call!(cb.0, cancel)
        }
        cef().cef_string_list_free(paths);
    });
    1
}
getter!(
    javascript,
    cef_jsdialog_handler_t,
    on_jsdialog,
    on_before_unload_dialog
);
unsafe extern "C" fn on_before_unload_dialog(
    p: *mut cef_jsdialog_handler_t,
    b: Browser,
    message: Str,
    _: i32,
    callback: *mut cef_jsdialog_callback_t,
) -> i32 {
    let (_b, cb) = (Ref(b), Ref(callback));
    let frame = Ref(call!(b, get_main_frame));
    let url = if frame.0.is_null() {
        String::new()
    } else {
        take(call!(frame.0, get_url))
    };
    send(
        p,
        Event::Script {
            origin: url,
            message: read(message),
            cancel: true,
            prompt: None,
            done: Box::new(move |ok, _| call!(cb.0, cont, ok.into(), &Wide::new("").raw())),
        },
    );
    1
}
unsafe extern "C" fn on_jsdialog(
    p: *mut cef_jsdialog_handler_t,
    b: Browser,
    origin: Str,
    kind: u32,
    message: Str,
    default_text: Str,
    cb: *mut cef_jsdialog_callback_t,
    _: *mut i32,
) -> i32 {
    let (_b, cb) = (Ref(b), Ref(cb));
    let done = Box::new(move |ok: bool, text: &str| {
        call!(cb.0, cont, ok.into(), &Wide::new(text).raw());
        drop(cb);
    });
    send(
        p,
        Event::Script {
            origin: read(origin),
            message: read(message),
            cancel: kind != JSDIALOGTYPE_ALERT,
            prompt: (kind == JSDIALOGTYPE_PROMPT).then(|| read(default_text)),
            done,
        },
    );
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_transition_waits_for_a_complete_capture() {
        let mut info = cef_accelerated_paint_info_t {
            format: CEF_COLOR_TYPE_BGRA_8888,
            plane_count: 1,
            ..Default::default()
        };
        let full = cef_rect_t {
            x: 0,
            y: 0,
            width: 1620,
            height: 1041,
        };
        info.extra.coded_size = cef_size_t {
            width: full.width,
            height: full.height,
        };
        info.extra.visible_rect = full;
        info.extra.content_rect = cef_rect_t {
            y: 79,
            height: 882,
            ..full
        };
        info.planes[0].stride = 1620 * 4;
        assert!(letterboxed(&info.extra));
        assert!(frame_layout(&info).is_none());
        info.extra.content_rect = full;
        assert!(!letterboxed(&info.extra));
        assert!(frame_layout(&info).is_some());
        // Bounds errors and undersized linear allocations remain invalid.
        info.extra.content_rect.x = i32::MAX;
        assert!(!letterboxed(&info.extra));
        assert!(frame_layout(&info).is_none());
        info.extra.content_rect = full;
        info.planes[0].size = 1620 * 1041 * 4 - 1;
        assert!(frame_layout(&info).is_none());
    }
}

//! Present a CEF frame one texel per physical pixel, including on fractional
//! Wayland outputs. Window decorations and toolbars can put a widget between
//! device pixels even when its logical allocation has an integer origin.
use gtk::{gdk, glib, graphene, prelude::*, subclass::prelude::*};

// Chromium can deliver two paints while GTK waits for a surface frame
// callback. Keep at most one unsampled predecessor during scrolling. GTK
// snapshots it first, then the latest frame even if input has stopped.
struct Frames<T> {
    latest: Option<T>,
    earlier: Option<T>,
    pending: bool,
}

impl<T> Default for Frames<T> {
    fn default() -> Self {
        Self {
            latest: None,
            earlier: None,
            pending: false,
        }
    }
}

impl<T> Frames<T> {
    fn push(&mut self, next: Option<T>, scrolling: bool) {
        let buffered = scrolling && next.is_some();
        self.earlier = if self.pending && buffered {
            self.latest.take()
        } else {
            None
        };
        self.latest = next;
        self.pending = buffered;
    }

    fn begin_snapshot(&mut self) -> Option<T> {
        self.pending = self.earlier.is_some();
        self.earlier.take()
    }
}

mod imp {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct Frame {
        pub(super) frames: RefCell<super::Frames<gdk::Texture>>,
        pub fallback: RefCell<Option<gdk::Texture>>,
        pub(super) spare: RefCell<Option<crate::Software>>,
        pub(super) latest_us: std::cell::Cell<i64>,
        pub(super) earlier_until: std::cell::Cell<i64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Frame {
        const NAME: &'static str = "UfBrowserFrame";
        type Type = super::Frame;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Frame {}

    impl WidgetImpl for Frame {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let earlier = {
                let mut frames = self.frames.borrow_mut();
                if frames.earlier.is_some() && self.earlier_until.get() < glib::monotonic_time() {
                    frames.earlier = None;
                }
                frames.begin_snapshot()
            };
            let frames = self.frames.borrow();
            let fallback = self.fallback.borrow();
            let Some(texture) = earlier
                .as_ref()
                .or(frames.latest.as_ref())
                .or(fallback.as_ref())
            else {
                return;
            };
            let widget = self.obj();
            let Some(native) = widget.native() else {
                return;
            };
            let Some(surface) = native.surface() else {
                return;
            };
            let scale = surface.scale();
            let (tx, ty) = native.surface_transform();
            let origin = widget
                .compute_point(
                    native.upcast_ref::<gtk::Widget>(),
                    &graphene::Point::new(0., 0.),
                )
                .unwrap_or_default();
            let (x, width) = super::frame_axis(
                tx + f64::from(origin.x()),
                scale,
                widget.width(),
                texture.width(),
            );
            let (y, height) = super::frame_axis(
                ty + f64::from(origin.y()),
                scale,
                widget.height(),
                texture.height(),
            );
            let bounds = graphene::Rect::new(x, y, width, height);
            // Keep a plain texture node. A scale node can introduce an intermediate
            // render pass at logical resolution even with nearest-neighbor filtering.
            snapshot.append_texture(texture, &bounds);
            if earlier.is_some() {
                // Invalidate only after GTK finishes caching this snapshot.
                let weak = widget.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(frame) = weak.upgrade()
                        && frame.imp().frames.borrow().pending
                    {
                        frame.queue_draw();
                    }
                });
            }
        }
    }
}

fn frame_axis(origin: f64, scale: f64, logical: i32, pixels: i32) -> (f32, f32) {
    // Stretch a stale frame during a resize only. CEF rounds each backing
    // dimension up, so allow one pixel when comparing with the GTK allocation.
    let pixels = f64::from(pixels);
    if (f64::from(logical) * scale - pixels).abs() > 1.0 {
        return (0., logical as f32);
    }
    let start = origin * scale;
    let offset = (start.round() - start) / scale;
    (offset as f32, (pixels / scale) as f32)
}

glib::wrapper! {
    pub struct Frame(ObjectSubclass<imp::Frame>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Frame {
    pub fn paint(&self, w: i32, h: i32, pixels: &[u8]) {
        self.paint_region(w, h, pixels, std::iter::empty());
    }
    pub fn paint_region(
        &self,
        w: i32,
        h: i32,
        pixels: &[u8],
        rects: impl Iterator<Item = (i32, i32, i32, i32)>,
    ) -> usize {
        let texture = self
            .imp()
            .spare
            .borrow_mut()
            .get_or_insert_with(Default::default)
            .paint(w, h, pixels, rects, self.texture());
        if let Some((texture, bytes)) = texture {
            self.present(Some(texture), false);
            return bytes;
        }
        0
    }

    pub fn set_texture(&self, texture: Option<gdk::Texture>) {
        // Hidden views and DMA-BUF frames need no software scratch space.
        self.imp().spare.take();
        self.present(texture, false);
    }

    pub fn discard_scroll_queue(&self) {
        let mut frames = self.imp().frames.borrow_mut();
        frames.earlier = None;
        frames.pending = false;
    }

    pub fn set_scroll_texture(&self, texture: gdk::Texture, interval: i64) {
        let now = glib::monotonic_time();
        self.imp()
            .earlier_until
            .set(self.imp().latest_us.replace(now) + interval);
        self.imp().spare.take();
        // Never hold a pre-resize frame across a size or scale change.
        let same_size = self
            .imp()
            .frames
            .borrow()
            .latest
            .as_ref()
            .is_none_or(|old| old.width() == texture.width() && old.height() == texture.height());
        self.present(Some(texture), same_size && self.is_mapped());
    }

    fn present(&self, texture: Option<gdk::Texture>, scrolling: bool) {
        if texture.is_some() {
            self.imp().fallback.take();
        }
        self.imp().frames.borrow_mut().push(texture, scrolling);
        self.queue_draw();
    }

    // Only the reduced preview survives hiding. Keep it separate from the
    // producer frame so remapping cannot mistake it for a fresh CEF paint.
    pub fn set_fallback(&self, texture: gdk::Texture) {
        self.imp().fallback.replace(Some(texture));
        self.queue_draw();
    }

    pub fn clear_fallback(&self) {
        self.imp().fallback.take();
    }

    pub fn fallback(&self) -> Option<gdk::Texture> {
        self.imp().fallback.borrow().clone()
    }

    pub fn texture(&self) -> Option<gdk::Texture> {
        self.imp().frames.borrow().latest.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{Frames, frame_axis};

    #[test]
    fn scrolling_only_buffers_a_collision_and_keeps_the_newest_pair() {
        let mut frames = Frames::default();
        frames.push(Some(1), true);
        assert_eq!(frames.begin_snapshot(), None);
        assert_eq!(frames.latest, Some(1));
        frames.push(Some(2), true);
        frames.push(Some(3), true);
        frames.push(Some(4), true);
        assert_eq!(frames.begin_snapshot(), Some(3));
        assert!(frames.pending);
        assert_eq!(frames.begin_snapshot(), None);
        assert_eq!(frames.latest, Some(4));
        assert!(!frames.pending);
    }

    #[test]
    fn replacing_or_hiding_releases_pending_scroll_frames() {
        for next in [None, Some(3)] {
            let mut frames = Frames::default();
            frames.push(Some(1), true);
            frames.push(Some(2), true);
            frames.push(next, false);
            assert_eq!(frames.begin_snapshot(), None);
            assert_eq!(frames.latest, next);
            assert!(!frames.pending);
        }
    }

    #[test]
    fn edges_land_on_device_pixels() {
        // At 150%, the window shadow and the toolbar put the page at
        // (37.5, 106.5) in the surface buffer before snapping.
        for scale in [1.0_f64, 1.25, 1.5, 1.75, 2.0] {
            for (origin, logical) in [(25., 1080), (71., 694), (19., 701), (0., 481)] {
                let pixels = (f64::from(logical) * scale).ceil() as i32;
                let (offset, extent) = frame_axis(origin, scale, logical, pixels);
                let start = (origin + f64::from(offset)) * scale;
                assert!((start - start.round()).abs() < 1e-5);
                assert!((f64::from(extent) * scale - f64::from(pixels)).abs() < 1e-4);
                assert!(f64::from(offset).abs() * scale <= 0.50001);
            }
        }
    }

    #[test]
    fn previous_frame_fits_while_resizing() {
        assert_eq!(frame_axis(25., 1.5, 1080, 900), (0., 1080.));
    }
}

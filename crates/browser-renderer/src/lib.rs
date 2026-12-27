//! GTK owns the displayed frame. A CEF software buffer is only valid inside on_paint.
use gtk::{gdk, glib, prelude::*};
mod frame;
pub use frame::Frame;

// A GBytes can outlive the GTK snapshot, including on the render thread.
// Only recycle its storage after the last reader has released the bytes.
use std::sync::{Arc, Mutex, Weak};
type Spare = Mutex<Option<(u64, Vec<u8>)>>;

struct Pixels {
    bytes: Vec<u8>,
    generation: u64,
    spare: Weak<Spare>,
}

impl AsRef<[u8]> for Pixels {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}
impl Drop for Pixels {
    fn drop(&mut self) {
        if let Some(spare) = self.spare.upgrade()
            && let Ok(mut slot) = spare.try_lock()
            && slot.as_ref().is_none_or(|(id, _)| *id < self.generation)
        {
            *slot = Some((self.generation, std::mem::take(&mut self.bytes)));
        }
    }
}

#[derive(Clone, Copy)]
struct Damage {
    x: i32,
    y: i32,
    right: i32,
    bottom: i32,
}
impl Damage {
    fn union(self, b: Self) -> Self {
        Self {
            x: self.x.min(b.x),
            y: self.y.min(b.y),
            right: self.right.max(b.right),
            bottom: self.bottom.max(b.bottom),
        }
    }
    fn small(self, w: i32, h: i32) -> bool {
        i64::from(self.right - self.x) * i64::from(self.bottom - self.y) * 2
            < i64::from(w) * i64::from(h)
    }
    fn bounds(w: i32, h: i32, rects: impl Iterator<Item = (i32, i32, i32, i32)>) -> Option<Self> {
        let mut area = None;
        for (x, y, width, height) in rects {
            let right = x.checked_add(width)?;
            let bottom = y.checked_add(height)?;
            if x < 0 || y < 0 || width <= 0 || height <= 0 || right > w || bottom > h {
                return None;
            }
            let rect = Self {
                x,
                y,
                right,
                bottom,
            };
            let merged = area.map_or(rect, |a: Self| a.union(rect));
            if !merged.small(w, h) {
                return None;
            }
            area = Some(merged);
        }
        area
    }
}

// A recycled buffer can be several paints behind the latest texture. The
// ring stores the changes from each generation to its successor. A full
// repaint, invalid damage or a gap breaks the chain.
#[derive(Default)]
struct Software {
    spare: Arc<Spare>,
    generation: u64,
    size: (i32, i32),
    changes: [Option<Damage>; 4],
}
impl Software {
    fn copy(
        &mut self,
        w: i32,
        h: i32,
        pixels: &[u8],
        change: Option<Damage>,
    ) -> (glib::Bytes, usize) {
        self.changes[self.generation as usize % self.changes.len()] = change;
        self.generation += 1;
        let (old, mut bytes) = self.spare.lock().unwrap().take().unwrap_or_default();
        let stride = w as usize * 4;
        let region = change.and_then(|area| {
            if bytes.len() != pixels.len() || self.generation - old > self.changes.len() as u64 {
                return None;
            }
            (old..self.generation - 1).try_fold(area, |area, i| {
                let merged = area.union(self.changes[i as usize % self.changes.len()]?);
                merged.small(w, h).then_some(merged)
            })
        });
        let count = if let Some(r) = region {
            let left = r.x as usize * 4;
            let right = r.right as usize * 4;
            for y in r.y as usize..r.bottom as usize {
                let range = y * stride + left..y * stride + right;
                bytes[range.clone()].copy_from_slice(&pixels[range]);
            }
            (right - left) * (r.bottom - r.y) as usize
        } else {
            bytes.clear();
            bytes.extend_from_slice(pixels);
            pixels.len()
        };
        (
            glib::Bytes::from_owned(Pixels {
                bytes,
                generation: self.generation,
                spare: Arc::downgrade(&self.spare),
            }),
            count,
        )
    }
    fn paint(
        &mut self,
        w: i32,
        h: i32,
        pixels: &[u8],
        rects: impl Iterator<Item = (i32, i32, i32, i32)>,
        previous: Option<gdk::Texture>,
    ) -> Option<(gdk::Texture, usize)> {
        if w < 1 || h < 1 || (w as usize).checked_mul(4)?.checked_mul(h as usize)? != pixels.len() {
            *self = Self::default();
            return None;
        }
        let change = if self.size == (w, h) {
            Damage::bounds(w, h, rects)
        } else {
            *self = Self {
                size: (w, h),
                ..Self::default()
            };
            None
        };
        let (data, bytes) = self.copy(w, h, pixels, change);
        let mut builder = gdk::MemoryTextureBuilder::new()
            .set_width(w)
            .set_height(h)
            .set_format(gdk::MemoryFormat::B8g8r8a8Premultiplied)
            .set_stride(w as usize * 4)
            .set_bytes(Some(&data));
        if let (Some(r), Some(prev)) = (change, previous) {
            let region = gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(
                r.x,
                r.y,
                r.right - r.x,
                r.bottom - r.y,
            ));
            builder = builder
                .set_update_region(Some(&region))
                .set_update_texture(Some(&prev));
        }
        Some((builder.build(), bytes))
    }
}

#[derive(Clone, Copy, Default)]
pub struct Plane {
    pub fd: i32,
    pub stride: u32,
    pub offset: u64,
}
fn valid_layout(w: u32, h: u32, modifier: u64, planes: &[Plane]) -> bool {
    (1..=32768).contains(&w)
        && (1..=32768).contains(&h)
        && (1..=4).contains(&planes.len())
        && planes.iter().all(|p| p.fd >= 0 && p.stride > 0 && u32::try_from(p.offset).is_ok())
        // Only linear packed RGBA has a predictable minimum row size.
        && (modifier != 0 || planes[0].stride >= 4 * w)
}

// A texture can be retired while the driver still has GPU reads queued.
// DMA-BUF exposes all implicit fences through POLLOUT. Keep the producer
// lease alive across every plane, without blocking GTK or a render thread.
fn release_after_reads<G: Send + 'static>(mut fds: [i32; 4], guard: G) {
    for index in 0..fds.len() {
        let fd = std::mem::replace(&mut fds[index], -1);
        if fd < 0 {
            continue;
        }
        let mut poll = glib::ffi::GPollFD {
            fd,
            events: glib::ffi::G_IO_OUT as u16,
            revents: 0,
        };
        // The guard owns the descriptor. Usually all fences are signaled
        // already and no event source needs to be allocated.
        if unsafe { glib::ffi::g_poll(&mut poll, 1, 0) } > 0 {
            continue;
        }
        let mut held = Some(guard);
        let source = glib_unix::fd_source_new(
            fd,
            glib::IOCondition::OUT,
            Some("DMA-BUF release"),
            glib::Priority::DEFAULT,
            move |_, _| {
                if let Some(guard) = held.take() {
                    release_after_reads(fds, guard);
                }
                glib::ControlFlow::Break
            },
        );
        source.attach(None);
        return;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Bgra,
    Rgba,
    LinearF16,
}
impl Format {
    pub fn fourcc(self) -> u32 {
        u32::from_le_bytes(match self {
            Self::Bgra => *b"AR24",
            Self::Rgba => *b"AB24",
            Self::LinearF16 => *b"AB4H",
        })
    }
    pub fn bytes(self) -> u32 {
        if self == Self::LinearF16 { 8 } else { 4 }
    }
    pub fn supported(self, display: &gdk::Display) -> bool {
        let formats = display.dmabuf_formats();
        (0..formats.n_formats()).any(|i| formats.format(i).0 == self.fourcc())
    }
}

/// # Safety
/// The producer must own the descriptors and keep the pixels immutable until
/// the last texture reference is released. The guard can drop on any thread.
pub unsafe fn import<G: Send + 'static>(
    display: &gdk::Display,
    w: u32,
    h: u32,
    format: Format,
    modifier: u64,
    planes: &[Plane],
    guard: G,
) -> Option<gdk::Texture> {
    let tex = unsafe { wrap(display, w, h, format, modifier, planes) }?;
    let mut fds = [-1; 4];
    for (fd, plane) in fds.iter_mut().zip(planes) {
        *fd = plane.fd;
    }
    tex.add_weak_ref_notify(move || release_after_reads(fds, guard));
    Some(tex)
}

unsafe fn wrap(
    display: &gdk::Display,
    w: u32,
    h: u32,
    format: Format,
    modifier: u64,
    planes: &[Plane],
) -> Option<gdk::Texture> {
    let fourcc = format.fourcc();
    if !valid_layout(w, h, modifier, planes)
        || (modifier == 0 && planes[0].stride < format.bytes() * w)
        || !display.dmabuf_formats().contains(fourcc, modifier)
    {
        return None;
    }
    let mut builder = gdk::DmabufTextureBuilder::new()
        .set_display(display)
        .set_width(w)
        .set_height(h)
        .set_fourcc(fourcc)
        .set_modifier(modifier)
        .set_n_planes(planes.len() as u32)
        .set_premultiplied(true);
    if format == Format::LinearF16 {
        builder = builder.set_color_state(Some(&gdk::ColorState::srgb_linear()));
    }
    for (i, p) in planes.iter().enumerate() {
        let n = i as u32;
        builder = unsafe { builder.set_fd(n, p.fd) }
            .set_stride(n, p.stride)
            .set_offset(n, p.offset.try_into().ok()?);
    }
    unsafe { builder.build() }.ok()
}

/// Stock CEF only lends the native pixmap for the duration of OnAcceleratedPaint.
/// Copy at backing-pixel resolution before returning to Chromium. On GTK 4.24
/// both GPU renderers synchronize the offscreen pass in render_texture().
///
/// # Safety
/// All descriptors and pixels must remain valid and immutable during this call.
pub unsafe fn copy_dmabuf(
    renderer: &gtk::gsk::Renderer,
    display: &gdk::Display,
    w: u32,
    h: u32,
    format: Format,
    modifier: u64,
    planes: &[Plane],
) -> Option<gdk::Texture> {
    use std::os::fd::{AsRawFd, BorrowedFd};
    if format == Format::LinearF16 || !valid_layout(w, h, modifier, planes) {
        return None;
    }
    // GDK's internal texture cache can outlive the render call. Give it
    // independent fd ownership. Duplicating an fd alone doesn't copy pixels.
    let mut fds = [const { None }; 4];
    let mut owned = [Plane::default(); 4];
    for (i, p) in planes.iter().enumerate() {
        let fd = unsafe { BorrowedFd::borrow_raw(p.fd) }
            .try_clone_to_owned()
            .ok()?;
        owned[i] = Plane {
            fd: fd.as_raw_fd(),
            ..*p
        };
        fds[i] = Some(fd);
    }
    let source = unsafe { wrap(display, w, h, format, modifier, &owned[..planes.len()]) }?;
    source.add_weak_ref_notify(move || drop(fds));
    let bounds = gtk::graphene::Rect::new(0., 0., w as f32, h as f32);
    let node = gtk::gsk::TextureNode::new(&source, &bounds);
    let copy = renderer.render_texture(&node, Some(&bounds));
    (copy != source).then_some(copy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retain_until_all_descriptors_are_writable() {
        use std::{
            io::Write,
            os::{fd::AsRawFd, unix::net::UnixStream},
        };
        fn busy() -> (UnixStream, UnixStream) {
            let (mut tx, rx) = UnixStream::pair().unwrap();
            tx.set_nonblocking(true).unwrap();
            while tx.write(&[0_u8; 8192]).is_ok() {}
            (tx, rx)
        }
        let (first, reader) = busy();
        let (second, other) = busy();
        let guard = Arc::new((first, second));
        let held = Arc::downgrade(&guard);
        release_after_reads([guard.0.as_raw_fd(), guard.1.as_raw_fd(), -1, -1], guard);
        let context = glib::MainContext::default();
        context.iteration(false);
        assert!(held.upgrade().is_some());
        drop(reader);
        context.iteration(false);
        assert!(held.upgrade().is_some());
        drop(other);
        for _ in 0..3 {
            context.iteration(false);
        }
        assert!(held.upgrade().is_none());
    }

    #[test]
    fn reject_invalid_plane_layouts() {
        let p = Plane {
            fd: 0,
            stride: 256,
            offset: 0,
        };
        assert!(valid_layout(64, 64, 0, &[p]));
        assert!(!valid_layout(65, 64, 0, &[p]));
        assert!(!valid_layout(0, 1, 0, &[p]));
        assert!(!valid_layout(64, 64, 1, &[]));
        assert!(!valid_layout(64, 64, 1, &[p; 5]));
        for invalid in [
            Plane { fd: -1, ..p },
            Plane { stride: 0, ..p },
            Plane {
                offset: u64::MAX,
                ..p
            },
        ] {
            assert!(!valid_layout(64, 64, 1, &[p, invalid]));
        }
    }

    #[test]
    fn accumulated_damage_and_full_recovery() {
        let mut sw = Software::default();
        let mut pixels = [0; 256];
        let first = sw.copy(8, 8, &pixels, None).0;
        pixels[4] = 1;
        let a = Damage::bounds(8, 8, [(1, 0, 1, 1)].into_iter());
        let second = sw.copy(8, 8, &pixels, a).0;
        drop(first);
        pixels[8] = 2;
        let b = Damage::bounds(8, 8, [(2, 0, 1, 1)].into_iter());
        let (third, copied) = sw.copy(8, 8, &pixels, b);
        assert_eq!(copied, 8);
        assert_eq!(third.as_ref(), pixels);
        assert_eq!(second[8], 0);
        drop(second);
        for bad in [
            (-1, 0, 1, 2),
            (0, 0, 8, 8),
            (2, 0, i32::MAX, 1),
            (3, 7, 1, 2),
        ] {
            assert!(Damage::bounds(8, 8, [bad].into_iter()).is_none());
        }
        assert_eq!(sw.copy(8, 8, &pixels, None).1, 256);
        assert_eq!(sw.copy(8, 8, &pixels, a).1, 4);
        let mut delayed = Software::default();
        let held = delayed.copy(8, 8, &pixels, None).0;
        let _busy: Vec<_> = (0..5).map(|_| delayed.copy(8, 8, &pixels, a)).collect();
        drop(held);
        assert_eq!(delayed.copy(8, 8, &pixels, b).1, 256);
    }
    #[test]
    fn recycle_pixels_after_final_reference_only() {
        let mut software = Software::default();
        let first = software.copy(1, 1, &[1, 2, 3, 4], None).0;
        let displayed = first.clone();
        // Compare the pixel buffers themselves, independently of the GBytes wrappers.
        let storage = first.as_ref().as_ptr();
        drop(first);
        assert!(software.spare.lock().unwrap().is_none());
        let second = software.copy(1, 1, &[5, 6, 7, 8], None).0;
        assert_eq!(displayed.as_ref(), &[1, 2, 3, 4]);
        std::thread::spawn(move || drop(displayed)).join().unwrap();
        let next = software.copy(1, 1, &[9, 10, 11, 12], None).0;
        assert_eq!(next.as_ref().as_ptr(), storage);
        assert_eq!(second.as_ref(), &[5, 6, 7, 8]);
        assert_eq!(next.as_ref(), &[9, 10, 11, 12]);
    }
}

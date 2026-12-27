//! Hardware integration test. Export a linear ARGB8888 GBM frame to GDK.
//! The CPU mapping and readback are only used here to check pixel correctness.
use browser_renderer::{Format, Plane, import};
use gtk::{gdk, prelude::*};
use std::{
    ffi::c_void,
    fs::OpenOptions,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    ptr::null_mut,
    sync::Arc,
};

type Handle = *mut c_void;
#[link(name = "libgbm.so.1", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    fn gbm_create_device(fd: i32) -> Handle;
    fn gbm_device_destroy(device: Handle);
    fn gbm_bo_create(device: Handle, w: u32, h: u32, format: u32, flags: u32) -> Handle;
    fn gbm_bo_destroy(bo: Handle);
    fn gbm_bo_map(
        bo: Handle,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        flags: u32,
        stride: *mut u32,
        data: *mut Handle,
    ) -> *mut u8;
    fn gbm_bo_unmap(bo: Handle, data: Handle);
    fn gbm_bo_get_fd(bo: Handle) -> i32;
    fn gbm_bo_get_stride(bo: Handle) -> u32;
    fn gbm_bo_get_modifier(bo: Handle) -> u64;
}

#[test]
#[ignore = "Needs a DRM render node and a GTK display advertising DMA-BUF"]
fn gbm_frame_lifetime_and_pixels() {
    gtk::init().unwrap();
    let display = gdk::Display::default().unwrap();
    let node = std::env::var("DRM_RENDER_NODE").unwrap_or("/dev/dri/renderD128".into());
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(node)
        .unwrap();
    const SIZE: u32 = 64;
    let hdr = std::env::var_os("UFLINUX_TEST_HDR").is_some();
    let (format, pixel) = if hdr {
        // IEEE binary16 for [2.0, 0.5, 0.0, 1.0], red above SDR white.
        (Format::LinearF16, &[0u8, 64, 0, 56, 0, 0, 0, 60][..])
    } else {
        (Format::Bgra, &[36, 124, 252, 255][..])
    };
    assert!(
        format.supported(&display),
        "GDK did not advertise {format:?}"
    );
    let pitch = SIZE as usize * pixel.len();
    const RENDER_LINEAR: u32 = (1 << 2) | (1 << 4);
    const WRITE: u32 = 1 << 1;
    unsafe {
        let device = gbm_create_device(file.as_raw_fd());
        assert!(!device.is_null());
        let bo = gbm_bo_create(device, SIZE, SIZE, format.fourcc(), RENDER_LINEAR);
        assert!(!bo.is_null());
        let fill = |pixel: &[u8]| {
            let (mut stride, mut data) = (0, null_mut());
            let map = gbm_bo_map(bo, 0, 0, SIZE, SIZE, WRITE, &mut stride, &mut data);
            assert!(!map.is_null() && stride as usize >= pitch);
            for y in 0..SIZE {
                let row = std::slice::from_raw_parts_mut(map.add((y * stride) as usize), pitch);
                for p in row.chunks_exact_mut(pixel.len()) {
                    p.copy_from_slice(pixel);
                }
            }
            gbm_bo_unmap(bo, data);
        };
        fill(pixel);
        let fd = gbm_bo_get_fd(bo);
        assert!(fd >= 0);
        let guard = Arc::new(OwnedFd::from_raw_fd(fd));
        let held = Arc::downgrade(&guard);
        let plane = Plane {
            fd,
            stride: gbm_bo_get_stride(bo),
            offset: 0,
        };
        let modifier = gbm_bo_get_modifier(bo);
        if !hdr {
            let window = gtk::Window::new();
            gtk::prelude::WidgetExt::realize(&window);
            let renderer = window.renderer().unwrap();
            let snapshot = browser_renderer::copy_dmabuf(
                &renderer,
                &display,
                SIZE,
                SIZE,
                format,
                modifier,
                &[plane],
            )
            .expect("GSK copy");
            // Simulate CEF recycling the source immediately after the callback.
            fill(&[5, 7, 9, 255]);
            let mut data = vec![0; SIZE as usize * pitch];
            snapshot.download(&mut data, pitch);
            assert!(
                data.as_chunks::<4>().0.iter().all(|p| p == pixel),
                "source buffer reused before GSK finished"
            );
            drop(snapshot);
            window.destroy();
            fill(pixel);
        }
        let texture =
            import(&display, SIZE, SIZE, format, modifier, &[plane], guard).expect("GDK import");
        assert!(texture.is::<gdk::DmabufTexture>());
        gbm_bo_destroy(bo);
        gbm_device_destroy(device);

        let copy = texture.clone();
        drop(texture);
        assert!(held.upgrade().is_some());
        let mut downloader = gdk::TextureDownloader::new(&copy);
        if hdr {
            let linear = gdk::ColorState::srgb_linear();
            assert_eq!(copy.color_state(), linear);
            downloader.set_color_state(&linear);
            downloader.set_format(gdk::MemoryFormat::R16g16b16a16FloatPremultiplied);
        } else {
            downloader.set_format(gdk::MemoryFormat::B8g8r8a8Premultiplied);
        }
        let (pixels, stride) = downloader.download_bytes();
        for row in pixels.chunks(stride) {
            assert!(
                row[..pitch].chunks_exact(pixel.len()).all(|p| p == pixel),
                "first pixel {:?}",
                &row[..pixel.len()]
            );
        }
        drop(pixels);
        drop(downloader);
        drop(copy);
        assert!(held.upgrade().is_none());
    }
}

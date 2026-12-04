// SPDX-License-Identifier: AGPL-3.0-only
//! Optional GTK DMA-BUF import without raising the GTK 4.10 minimum.
//! All GDK calls run on the main thread; runtime symbols only exist on
//! sufficiently recent GTK. A non-Vulkan GSK renderer is not selected.
use super::dmabuf;
use glib::translate::{ToGlibPtr, from_glib_full};
use gtk4::{self as gtk, gdk, glib, prelude::*};
use std::{cell::OnceCell, ffi::c_void, os::fd::AsRawFd};

type Ptr = *mut c_void;
struct Api {
    _library: libloading::Library,
    formats: unsafe extern "C" fn(*mut gdk::ffi::GdkDisplay) -> Ptr,
    contains: unsafe extern "C" fn(Ptr, u32, u64) -> glib::ffi::gboolean,
    new: unsafe extern "C" fn() -> Ptr,
    display: unsafe extern "C" fn(Ptr, *mut gdk::ffi::GdkDisplay),
    width: unsafe extern "C" fn(Ptr, u32),
    height: unsafe extern "C" fn(Ptr, u32),
    fourcc: unsafe extern "C" fn(Ptr, u32),
    modifier: unsafe extern "C" fn(Ptr, u64),
    planes: unsafe extern "C" fn(Ptr, u32),
    fd: unsafe extern "C" fn(Ptr, u32, i32),
    stride: unsafe extern "C" fn(Ptr, u32, u32),
    offset: unsafe extern "C" fn(Ptr, u32, u32),
    build: unsafe extern "C" fn(
        Ptr,
        glib::ffi::GDestroyNotify,
        Ptr,
        *mut *mut glib::ffi::GError,
    ) -> *mut gdk::ffi::GdkTexture,
}
impl Api {
    fn load() -> Option<Self> {
        // SAFETY: these are the documented GDK 4.14 C signatures. The
        // library remains resident for the lifetime of the function table.
        unsafe {
            let library = libloading::Library::new("libgtk-4.so.1").ok()?;
            macro_rules! sym {
                ($s:literal) => {
                    *library.get(concat!($s, "\0").as_bytes()).ok()?
                };
            }
            Some(Self {
                formats: sym!("gdk_display_get_dmabuf_formats"),
                contains: sym!("gdk_dmabuf_formats_contains"),
                new: sym!("gdk_dmabuf_texture_builder_new"),
                display: sym!("gdk_dmabuf_texture_builder_set_display"),
                width: sym!("gdk_dmabuf_texture_builder_set_width"),
                height: sym!("gdk_dmabuf_texture_builder_set_height"),
                fourcc: sym!("gdk_dmabuf_texture_builder_set_fourcc"),
                modifier: sym!("gdk_dmabuf_texture_builder_set_modifier"),
                planes: sym!("gdk_dmabuf_texture_builder_set_n_planes"),
                fd: sym!("gdk_dmabuf_texture_builder_set_fd"),
                stride: sym!("gdk_dmabuf_texture_builder_set_stride"),
                offset: sym!("gdk_dmabuf_texture_builder_set_offset"),
                build: sym!("gdk_dmabuf_texture_builder_build"),
                _library: library,
            })
        }
    }
    fn supports(&self, display: &gdk::Display) -> bool {
        unsafe {
            let formats = (self.formats)(display.to_glib_none().0);
            !formats.is_null() && (self.contains)(formats, dmabuf::FOURCC, 0) != 0
        }
    }
    fn import(&self, display: &gdk::Display, frame: dmabuf::Frame) -> Result<gdk::Texture, String> {
        if !self.supports(display) {
            return Err("Format DMA-BUF non accepté par GDK".into());
        }
        // SAFETY: builder owns a GObject reference. The descriptor remains
        // open for the entire immutable texture lifetime via object qdata.
        unsafe {
            let b = (self.new)();
            if b.is_null() {
                return Err("GDK DMA-BUF builder indisponible".into());
            }
            let _builder: glib::Object = from_glib_full(b.cast::<glib::gobject_ffi::GObject>());
            (self.display)(b, display.to_glib_none().0);
            (self.width)(b, frame.width);
            (self.height)(b, frame.height);
            (self.fourcc)(b, dmabuf::FOURCC);
            (self.modifier)(b, 0);
            (self.planes)(b, 1);
            (self.fd)(b, 0, frame.fd.as_raw_fd());
            (self.stride)(b, 0, frame.stride);
            (self.offset)(b, 0, frame.offset);
            let mut error = std::ptr::null_mut();
            let raw = (self.build)(b, None, std::ptr::null_mut(), &mut error);
            if !error.is_null() {
                let e: glib::Error = from_glib_full(error);
                return Err(e.to_string());
            }
            if raw.is_null() {
                return Err("GDK a refusé l’image DMA-BUF".into());
            }
            let texture: gdk::Texture = from_glib_full(raw);
            texture.set_qdata(glib::Quark::from_str("osyn-dmabuf-owner"), frame);
            Ok(texture)
        }
    }
}
thread_local! {static API:OnceCell<Option<Api>>=const{OnceCell::new()};}
pub fn supported(widget: &gtk::DrawingArea) -> bool {
    if std::env::var_os("OSYN_DISABLE_DMABUF").is_some() {
        return false;
    }
    let Some(renderer) = widget.native().and_then(|n| n.renderer()) else {
        return false;
    };
    if renderer.type_().name() != "GskVulkanRenderer" {
        return false;
    }
    API.with(|a| {
        a.get_or_init(Api::load)
            .as_ref()
            .is_some_and(|a| a.supports(&widget.display()))
    })
}
pub fn import(frame: dmabuf::Frame) -> Result<gdk::Texture, String> {
    let display = gdk::Display::default().ok_or("Aucun affichage GDK")?;
    API.with(|a| {
        a.get_or_init(Api::load)
            .as_ref()
            .ok_or("GTK DMA-BUF indisponible")?
            .import(&display, frame)
    })
}

// GTK >= 4.12 exposes the real (possibly fractional) surface scale.
// Resolve dynamically to retain the supported GTK 4.10 minimum.
type SurfaceScale = unsafe extern "C" fn(*mut gdk::ffi::GdkSurface) -> f64;
thread_local! {static SCALE_API:OnceCell<Option<(libloading::Library,SurfaceScale)>>=const{OnceCell::new()};}
pub(crate) fn surface_scale(widget: &gtk::DrawingArea) -> f64 {
    let fallback = f64::from(widget.scale_factor().clamp(1, 4));
    let Some(surface) = widget.native().and_then(|n| n.surface()) else {
        return fallback;
    };
    SCALE_API.with(|cell| {
        let api = cell.get_or_init(|| unsafe {
            let library = libloading::Library::new("libgtk-4.so.1").ok()?;
            let function = *library
                .get::<SurfaceScale>(b"gdk_surface_get_scale\0")
                .ok()?;
            Some((library, function))
        });
        let value = api.as_ref().map_or(fallback, |(_, function)| unsafe {
            function(surface.to_glib_none().0)
        });
        if value.is_finite() && (0.5..=4.).contains(&value) {
            value
        } else {
            fallback
        }
    })
}
// Draw directly into an owned premultiplied surface at the actual display
// scale. GTK receives an immutable texture instead of replaying a large
// Cairo recording node at the rounded-up integer HiDPI scale.
pub(crate) fn raster_overlay(
    state: &std::rc::Rc<std::cell::RefCell<crate::State>>,
    width: i32,
    height: i32,
    scale: f64,
) -> Option<gdk::MemoryTexture> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let pw = (f64::from(width) * scale).round().max(1.) as i32;
    let ph = (f64::from(height) * scale).round().max(1.) as i32;
    if i64::from(pw) * i64::from(ph) > 16_777_216 {
        return None;
    }
    let surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, pw, ph).ok()?;
    {
        let ctx = gtk::cairo::Context::new(&surface).ok()?;
        ctx.scale(
            f64::from(pw) / f64::from(width),
            f64::from(ph) / f64::from(height),
        );
        let mut app = state.borrow_mut();
        app.render_cache.display_scale = scale;
        app.render_cache.note_device_scale = if scale > 1.1 {
            if scale > 2.1 { 4 } else { 2 }
        } else {
            1
        };
        app.draw(&ctx, width, height);
    }
    let stride = surface.stride() as usize;
    let bytes = glib::Bytes::from_owned(surface.take_data().ok()?);
    let format = if cfg!(target_endian = "little") {
        gdk::MemoryFormat::B8g8r8a8Premultiplied
    } else {
        gdk::MemoryFormat::A8r8g8b8Premultiplied
    };
    Some(gdk::MemoryTexture::new(pw, ph, format, &bytes, stride))
}
// The parent DrawingArea draws the existing Cairo HUD into a separate
// render node. The immutable Vulkan texture is inserted underneath it;
// no OpenGL texture, readback, or Cairo conversion is needed for live frames.
mod imp {
    use super::*;
    use gtk::subclass::prelude::*;
    use std::{cell::RefCell, rc::Weak};
    #[derive(Default)]
    pub struct Surface {
        pub(super) state: RefCell<Weak<RefCell<crate::State>>>,
        pub(super) presenter: RefCell<crate::present_layers::Presenter>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for Surface {
        const NAME: &'static str = "OsynCinemaSurface";
        type Type = super::Surface;
        type ParentType = gtk::DrawingArea;
    }
    impl ObjectImpl for Surface {}
    impl WidgetImpl for Surface {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(state) = self.state.borrow().upgrade() else {
                self.parent_snapshot(snapshot);
                return;
            };
            let widget = self.obj();
            let width = widget.width();
            let height = widget.height();
            let enabled = super::supported(widget.upcast_ref());
            {
                let app = state.borrow();
                app.cinema.borrow_mut().begin_snapshot(enabled);
            }
            let scale = super::surface_scale(widget.upcast_ref());
            let mode = crate::present_layers::mode();
            let mut presenter = self.presenter.borrow_mut();
            // Layered path: reusable tiles and native nodes.
            let (layered, raster) = if mode == crate::present_layers::Mode::Legacy {
                let started = std::time::Instant::now();
                let raster = super::raster_overlay(&state, width, height, scale);
                if let Some(r) = &raster {
                    crate::present_layers::record_legacy(started.elapsed(), r.width(), r.height());
                }
                (None, raster)
            } else {
                (presenter.build(&state, width, height, scale, mode), None)
            };
            let overlay = gtk::Snapshot::new();
            if raster.is_none() && layered.is_none() {
                self.parent_snapshot(&overlay);
            }
            let texture = {
                let app = state.borrow();

                app.cinema.borrow_mut().end_snapshot()
            };
            if let Some(texture) = texture {
                if let Some(clock) = widget.frame_clock() {
                    state.borrow().cinema.borrow_mut().record_snapshot(&clock);
                }
                let vp = crate::viewport::Viewport::playback(width, height);
                snapshot.append_texture(
                    &texture,
                    &gtk::graphene::Rect::new(
                        vp.x as f32,
                        vp.y as f32,
                        vp.width as f32,
                        vp.height as f32,
                    ),
                );
            }
            if let Some(frame) = layered {
                frame.append(snapshot);
            } else if let Some(raster) = raster {
                snapshot.append_texture(
                    &raster,
                    &gtk::graphene::Rect::new(0., 0., width as f32, height as f32),
                );
            } else {
                if let Some(node) = overlay.to_node() {
                    snapshot.append_node(&node);
                }
            }
        }
    }
    impl DrawingAreaImpl for Surface {}
}
glib::wrapper! {
    pub struct Surface(ObjectSubclass<imp::Surface>) @extends gtk::DrawingArea,gtk::Widget,
        @implements gtk::Accessible,gtk::Buildable,gtk::ConstraintTarget;
}
impl Surface {
    pub(crate) fn create(
        state: &std::rc::Rc<std::cell::RefCell<crate::State>>,
    ) -> gtk::DrawingArea {
        use glib::subclass::types::ObjectSubclassIsExt;
        let widget: Self = glib::Object::builder()
            .property("hexpand", true)
            .property("vexpand", true)
            .property("content-width", 640i32)
            .property("content-height", 480i32)
            .build();
        widget.imp().state.replace(std::rc::Rc::downgrade(state));
        widget.upcast()
    }
}

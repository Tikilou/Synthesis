// SPDX-License-Identifier: AGPL-3.0-only
use freetype_sys as ft;
use gtk4::cairo::{Context, Format, ImageSurface};
use std::{cell::RefCell, collections::VecDeque, ptr, rc::Rc};

pub(crate) struct Glyph {
    pub width: i32,
    pub height: i32,
    pub left: i32,
    pub top: i32,
    pub pixels: Vec<u8>,
}
struct Face {
    library: ft::FT_Library,
    face: ft::FT_Face,
    em: u32,
}
impl Face {
    fn new(bytes: &'static [u8]) -> Option<Self> {
        let mut library = ptr::null_mut();
        let mut face = ptr::null_mut();
        let length = ft::FT_Long::try_from(bytes.len()).ok()?;
        // SAFETY: the input bytes live for the process; the face is
        // thread-local and always destroyed before its library.
        unsafe {
            if ft::FT_Init_FreeType(&mut library) != 0 {
                return None;
            }
            if ft::FT_New_Memory_Face(library, bytes.as_ptr(), length, 0, &mut face) != 0 {
                ft::FT_Done_FreeType(library);
                return None;
            }
        }
        Some(Self {
            library,
            face,
            em: 0,
        })
    }
    fn glyph(&mut self, symbol: char, em: u32) -> Option<Glyph> {
        if !(1..=if symbol == '\u{e000}' { 1024 } else { 256 }).contains(&em) {
            return None;
        }
        // SAFETY: face and its glyph slot belong exclusively to self.
        // Copy each valid grayscale row before the next FT call.
        unsafe {
            if self.em != em {
                if ft::FT_Set_Pixel_Sizes(self.face, 0, em) != 0 {
                    return None;
                }
                self.em = em;
            }
            if ft::FT_Get_Char_Index(self.face, symbol as ft::FT_ULong) == 0 {
                return None;
            }
            if ft::FT_Load_Char(self.face, symbol as ft::FT_ULong, ft::FT_LOAD_RENDER) != 0 {
                return None;
            }
            let slot = (*self.face).glyph.as_ref()?;
            let b = &slot.bitmap;
            if b.width <= 0
                || b.rows <= 0
                || b.width > 1024
                || b.rows > 1024
                || b.pixel_mode as u32 != ft::FT_PIXEL_MODE_GRAY
                || b.num_grays != 256
                || b.pitch.checked_abs()? < b.width
                || b.buffer.is_null()
            {
                return None;
            }
            let (w, h) = (b.width as usize, b.rows as usize);
            let mut pixels = Vec::with_capacity(w * h);
            for y in 0..h {
                let offset = (y as isize).checked_mul(b.pitch as isize)?;
                pixels.extend_from_slice(std::slice::from_raw_parts(b.buffer.offset(offset), w));
            }
            Some(Glyph {
                width: b.width,
                height: b.rows,
                left: slot.bitmap_left,
                top: slot.bitmap_top,
                pixels,
            })
        }
    }
}
impl Drop for Face {
    fn drop(&mut self) {
        // SAFETY: the handles were acquired together in new, and this
        // owner is their only user.
        unsafe {
            ft::FT_Done_Face(self.face);
            ft::FT_Done_FreeType(self.library);
        }
    }
}
pub(crate) fn glyph(symbol: char, em: u32) -> Option<Glyph> {
    FACE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = Face::new(crate::music_font::font_bytes()?);
        }
        slot.as_mut()?.glyph(symbol, em)
    })
}
thread_local! {
    static FACE:RefCell<Option<Face>>=const{RefCell::new(None)};
    static MASKS:RefCell<Cache>=RefCell::new(Cache::default());
}
pub(crate) fn surface(alpha: &[u8], w: i32, h: i32, em: u32) -> Option<ImageSurface> {
    let w_usize = usize::try_from(w).ok()?;
    let h_usize = usize::try_from(h).ok()?;
    if w_usize == 0 || h_usize == 0 || alpha.len() != w_usize.checked_mul(h_usize)? || em == 0 {
        return None;
    }
    let stride = Format::A8.stride_for_width(w as u32).ok()?;
    let mut pixels = vec![0; stride as usize * h_usize];
    for (y, row) in alpha.chunks_exact(w_usize).enumerate() {
        pixels[y * stride as usize..y * stride as usize + w_usize].copy_from_slice(row);
    }
    let s = ImageSurface::create_for_data(pixels, Format::A8, w, h, stride).ok()?;
    let scale = f64::from(em) / crate::sheet_metrics::LOGICAL_EM;
    s.set_device_scale(scale, scale);
    Some(s)
}
/// Only an isotropic physical scale maps the original square-em atlas
/// without anisotropic resampling; use the pre-existing Cairo fallback
/// for nonuniform transforms, rotation and unsupported sizes.
pub(crate) fn raster_em(ctx: &Context) -> Option<u32> {
    let (a, b) = ctx.user_to_device_distance(32., 0.).ok()?;
    let (c, d) = ctx.user_to_device_distance(0., 32.).ok()?;
    let (sx, sy) = ctx.target().device_scale();
    let (x, y) = (a * sx, d * sy);
    if !x.is_finite()
        || !y.is_finite()
        || x <= 0.
        || y <= 0.
        || (b * sy).abs() > 1e-7
        || (c * sx).abs() > 1e-7
        || (x - y).abs() > 1e-7
    {
        return None;
    }
    let em = x.round();
    (1. ..=256.).contains(&em).then_some(em as u32)
}
struct Mask {
    bitmap: ImageSurface,
    left: f64,
    top: f64,
    bytes: usize,
}
#[derive(Default)]
struct Cache {
    rows: VecDeque<((char, u32), Rc<Mask>)>,
    bytes: usize,
}
const MAX_ENTRIES: usize = 192;
const MAX_BYTES: usize = 4 * 1024 * 1024;
fn mask(symbol: char, em: u32) -> Option<Rc<Mask>> {
    MASKS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let key = (symbol, em);
        if let Some(i) = cache.rows.iter().position(|(k, _)| *k == key) {
            let row = cache.rows.remove(i)?;
            let result = Rc::clone(&row.1);
            cache.rows.push_back(row);
            return Some(result);
        }
        let g = glyph(symbol, em)?;
        let bitmap = surface(&g.pixels, g.width, g.height, em)?;
        let unit = 32. / f64::from(em);
        let bytes = (bitmap.stride() as usize).checked_mul(g.height as usize)?;
        let m = Rc::new(Mask {
            bitmap,
            left: f64::from(g.left) * unit,
            top: f64::from(g.top) * unit,
            bytes,
        });
        if bytes <= MAX_BYTES {
            while cache.rows.len() >= MAX_ENTRIES || cache.bytes + bytes > MAX_BYTES {
                let (_, old) = cache.rows.pop_front()?;
                cache.bytes -= old.bytes;
            }
            cache.bytes += bytes;
            cache.rows.push_back((key, Rc::clone(&m)));
        }
        Some(m)
    })
}
pub(crate) fn paint(ctx: &Context, symbol: char, x: f64, y: f64) -> bool {
    let Some(em) = raster_em(ctx) else {
        return false;
    };
    let Some(m) = mask(symbol, em) else {
        return false;
    };
    crate::sheet_blit::paint_glyph(ctx, &m.bitmap, x + m.left, y - m.top)
}

pub(crate) fn paint_brace(ctx: &Context, margin: f64, base1: f64, base2: f64) -> bool {
    let Some(em) = raster_em(ctx) else {
        return false;
    };
    let unit = 32. / f64::from(em);
    let (top, bottom) = (base1.min(base2), base1.max(base2));
    let gap = ((bottom - top) / unit).round();
    let size = ((gap + f64::from(em)) * 1000. / 997.).floor();
    if !(1. ..=1024.).contains(&size) {
        return false;
    }
    let Some(g) = glyph('\u{e000}', size as u32) else {
        return false;
    };
    let Some(mask) = surface(&g.pixels, g.width, g.height, em) else {
        return false;
    };
    let right = ((margin - 4.) / unit + 1e-9).trunc() * unit;
    crate::sheet_blit::paint(ctx, &mask, right - f64::from(g.width) * unit, top - 32.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_freetype_face_rejects_invalid_memory_and_scales() {
        assert!(Face::new(b"not a font").is_none());
        let s = ImageSurface::create(Format::A8, 128, 128).unwrap();
        s.set_device_scale(2., 2.);
        let ctx = Context::new(&s).unwrap();
        assert_eq!(raster_em(&ctx), Some(64));
        ctx.scale(0.5, 1.);
        assert_eq!(raster_em(&ctx), None);
        assert!(surface(&[0], i32::MAX, 2, 32).is_none());
    }
}

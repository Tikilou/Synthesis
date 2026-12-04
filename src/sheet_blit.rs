// SPDX-License-Identifier: AGPL-3.0-only
use gtk4::cairo::{Context, Format, ImageSurface, Operator, SolidPattern, ffi};
use std::cell::Cell;

type Clip = (f64, f64, f64, f64);
thread_local! {
    static NEUTRAL: Cell<*mut ffi::cairo_t> = const { Cell::new(std::ptr::null_mut()) };
    static MEASURE_CLIP: Cell<Option<Clip>> = const { Cell::new(None) };
    #[cfg(test)]
    static WRITES: Cell<usize> = const { Cell::new(0) };
    #[cfg(test)]
    static BEAMS: Cell<usize> = const { Cell::new(0) };
    #[cfg(test)]
    static BARS: Cell<usize> = const { Cell::new(0) };
}

/// Scope exact mask composition to the newly allocated, private cache
/// image. Restore the previous context even if drawing unwinds.
pub(super) fn neutral_cache<T>(ctx: &Context, draw: impl FnOnce() -> T) -> T {
    struct Reset(*mut ffi::cairo_t, Option<Clip>);
    impl Drop for Reset {
        fn drop(&mut self) {
            NEUTRAL.with(|c| c.set(self.0));
            MEASURE_CLIP.with(|c| c.set(self.1));
        }
    }
    let _reset = Reset(
        NEUTRAL.with(|c| c.replace(ctx.to_raw_none())),
        MEASURE_CLIP.with(|c| c.replace(None)),
    );
    draw()
}

/// Preserve the physical bounds of the one rectangle about to be clipped
/// by draw_sheet_measure. Cairo cannot enumerate a fractional clip, even
/// when it originated from a single rectangle. We may use its interior
/// (whole pixels only), but must not bypass its antialiased edges.
/// The parent clip must be representable and rectangular; the caller
/// does not install further clips during this scope.
pub(crate) struct MeasureClip<'a> {
    previous: Option<Clip>,
    _context: std::marker::PhantomData<&'a Context>,
}
impl Drop for MeasureClip<'_> {
    fn drop(&mut self) {
        MEASURE_CLIP.with(|c| c.set(self.previous));
    }
}
pub(crate) fn measure_clip(ctx: &Context, x: f64, y: f64, w: f64, h: f64) -> MeasureClip<'_> {
    let rect = (|| {
        if !NEUTRAL.with(|c| c.get() == ctx.to_raw_none()) {
            return None;
        }
        let (dx, dy) = ctx.target().device_scale();
        let (a, b) = ctx.user_to_device_distance(1., 0.).ok()?;
        let (c, d) = ctx.user_to_device_distance(0., 1.).ok()?;
        if a <= 0. || d <= 0. || !near(b, 0.) || !near(c, 0.) {
            return None;
        }
        let physical = |x, y| {
            let (x, y) = ctx.user_to_device(x, y);
            (x * dx, y * dy)
        };
        let clip = ctx.copy_clip_rectangle_list().ok()?;
        if clip.len() != 1 {
            return None;
        }
        let parent = clip[0];
        let (pl, pt) = physical(parent.x(), parent.y());
        let (pr, pb) = physical(parent.x() + parent.width(), parent.y() + parent.height());
        let (l, t) = physical(x, y);
        let (r, b) = physical(x + w, y + h);
        Some((l.max(pl), t.max(pt), r.min(pr), b.min(pb)))
    })();
    MeasureClip {
        previous: MEASURE_CLIP.with(|c| c.replace(rect)),
        _context: std::marker::PhantomData,
    }
}

fn over(src: u8, dst: u8) -> u8 {
    (u16::from(src) + u16::from(dst) * (255 - u16::from(src)) / 255) as u8
}

/// In a neutral premultiplied pixel, ink coverage is alpha - gray.
/// Compose both alpha and ink with the native floor (not Cairo rounding).
fn compose(src: u8, dst: u32) -> u32 {
    let a = (dst >> 24) as u8;
    let new_a = over(src, a);
    let channel = |shift| {
        let gray = (dst >> shift) as u8;
        u32::from(new_a - over(src, a.saturating_sub(gray)))
    };
    (u32::from(new_a) << 24) | (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

fn near(a: f64, b: f64) -> bool {
    a.is_finite() && b.is_finite() && (a - b).abs() <= 1e-7
}

fn pixel(v: f64) -> Option<i32> {
    let r = v.round();
    (near(v, r) && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&r)).then_some(r as i32)
}

/// Compose ordered coverage layers in one cache transaction. Merging
/// fractional layers into a single A8 coverage changes the result over
/// existing ink (integer truncation is not associative).
pub(crate) fn paint_layers(
    ctx: &Context,
    layers: &[Vec<u8>],
    width: i32,
    height: i32,
    em: u32,
    x: f64,
    y: f64,
) -> bool {
    if width <= 0 || height <= 0 {
        return false;
    }
    let Some(len) = (width as usize).checked_mul(height as usize) else {
        return false;
    };
    if layers.is_empty() || layers.iter().any(|l| l.len() != len) {
        return false;
    }
    let mut coverage = vec![0; len];
    for layer in layers {
        for (d, &s) in coverage.iter_mut().zip(layer) {
            *d = (*d).max(s);
        }
    }
    let Some(mask) = crate::sheet_font::surface(&coverage, width, height, em) else {
        return false;
    };
    #[cfg(test)]
    let before = write_count();
    let result = exact_with(ctx, &mask, x, y, |col, row, _, old| {
        let i = row * width as usize + col;
        layers.iter().fold(old, |dst, layer| {
            if layer[i] == 0 {
                dst
            } else {
                compose(layer[i], dst)
            }
        })
    }) == Some(true);
    #[cfg(test)]
    if result && write_count() > before {
        BEAMS.with(|c| c.set(c.get() + 1));
    }
    result
}
#[derive(Clone, Copy)]
enum Bounds {
    Clip,
    Glyph,
    Shaft,
}
impl Bounds {
    fn rejects(self, x: i32, y: i32, right: i32, bottom: i32, w: i32, h: i32) -> bool {
        match self {
            Self::Clip => false,
            Self::Glyph => x < 0 || y < 0 || right >= w || bottom >= h,
            Self::Shaft => x < 0 || right > w,
        }
    }
}
fn paint_bounds(ctx: &Context, mask: &ImageSurface, x: f64, y: f64, bounds: Bounds) -> bool {
    exact_with_bounds(ctx, mask, x, y, bounds, |_, _, s, old| compose(s, old))
        .unwrap_or_else(|| ctx.mask_surface(mask, x, y).is_ok())
}
pub(crate) fn paint(ctx: &Context, mask: &ImageSurface, x: f64, y: f64) -> bool {
    paint_bounds(ctx, mask, x, y, Bounds::Clip)
}
pub(crate) fn paint_glyph(ctx: &Context, mask: &ImageSurface, x: f64, y: f64) -> bool {
    paint_bounds(ctx, mask, x, y, Bounds::Glyph)
}
pub(crate) fn paint_shaft(ctx: &Context, mask: &ImageSurface, x: f64, y: f64) -> bool {
    paint_bounds(ctx, mask, x, y, Bounds::Shaft)
}

/// Pixel access for beam scanning. Use linear raster addressing only for
/// a full neutral axis-aligned cache; discard writes outside the allocation.
pub(crate) fn beam_raster(
    ctx: &Context,
    em: i32,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    paint: impl FnOnce(i32, i32, i32, i32, i32, i32, &mut dyn FnMut(i32, i32, u8, bool)),
) -> Option<bool> {
    if !is_neutral(ctx)
        || ctx.operator() != Operator::Over
        || SolidPattern::try_from(ctx.source()).ok()?.rgba().ok()? != (0., 0., 0., 1.)
    {
        return None;
    }
    let target = ImageSurface::try_from(ctx.target()).ok()?;
    if target.format() != Format::ARgb32
        || target.to_raw_none() != ctx.group_target().to_raw_none()
        || target.device_offset() != (0., 0.)
    {
        return None;
    }
    let (dx, dy) = target.device_scale();
    let (a, b) = ctx.user_to_device_distance(1., 0.).ok()?;
    let (c, d) = ctx.user_to_device_distance(0., 1.).ok()?;
    let unit = f64::from(em) / 32.;
    if !near(a * dx, unit) || !near(d * dy, unit) || !near(b * dy, 0.) || !near(c * dx, 0.) {
        return None;
    }
    let physical = |x, y| {
        let (x, y) = ctx.user_to_device(x, y);
        (x * dx, y * dy)
    };
    let (x1, y1) = physical(x1, y1);
    let (x2, y2) = physical(x2, y2);
    let (x1, y1, x2, y2) = (pixel(x1)?, pixel(y1)?, pixel(x2)?, pixel(y2)?);
    let clip = ctx.copy_clip_rectangle_list().ok()?;
    if clip.len() != 1 {
        return None;
    }
    let r = clip[0];
    let (l, t) = physical(r.x(), r.y());
    let (r, b) = physical(r.x() + r.width(), r.y() + r.height());
    let (w, h) = (target.width(), target.height());
    if w <= 0
        || h <= 0
        || !near(l, 0.)
        || !near(t, 0.)
        || !near(r, f64::from(w))
        || !near(b, f64::from(h))
    {
        return None;
    }
    let stride = usize::try_from(target.stride()).ok()?;
    let len = stride.checked_mul(usize::try_from(h).ok()?)?;
    target.flush();
    target.status().ok()?;
    // SAFETY: private neutral-cache image, flushed, no Cairo calls while
    // the slice exists. All logical offsets are verified before indexing.
    let ptr = unsafe { ffi::cairo_image_surface_get_data(target.to_raw_none()) };
    if ptr.is_null() {
        return None;
    }
    let data = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
    let mut written = false;
    {
        let mut plot = |x: i32, y: i32, s: u8, linear: bool| {
            if s == 0 || !(0..h).contains(&y) || (!linear && !(0..w).contains(&x)) {
                return;
            }
            let i = i64::from(y) * i64::from(w) + i64::from(x);
            if !(0..i64::from(w) * i64::from(h)).contains(&i) {
                return;
            }
            let i = i as usize;
            let off = i / (w as usize) * stride + i % (w as usize) * 4;
            let Some(p) = data.get_mut(off..off + 4) else {
                return;
            };
            let old = u32::from_ne_bytes(p.try_into().expect("ARGB pixel"));
            p.copy_from_slice(&compose(s, old).to_ne_bytes());
            written = true;
        };
        paint(w, h, x1, y1, x2, y2, &mut plot);
    }
    if written {
        target.mark_dirty();
        #[cfg(test)]
        {
            WRITES.with(|c| c.set(c.get() + 1));
            BEAMS.with(|c| c.set(c.get() + 1));
        }
    }
    Some(true)
}

/// True only inside the private neutral cache painter.
pub(crate) fn is_neutral(ctx: &Context) -> bool {
    NEUTRAL.with(|c| c.get() == ctx.to_raw_none())
}

fn exact(ctx: &Context, mask: &ImageSurface, x: f64, y: f64) -> Option<bool> {
    exact_with(ctx, mask, x, y, |_, _, s, old| compose(s, old))
}

fn exact_with(
    ctx: &Context,
    mask: &ImageSurface,
    x: f64,
    y: f64,
    composite: impl Fn(usize, usize, u8, u32) -> u32,
) -> Option<bool> {
    exact_with_bounds(ctx, mask, x, y, Bounds::Clip, composite)
}
fn exact_with_bounds(
    ctx: &Context,
    mask: &ImageSurface,
    x: f64,
    y: f64,
    bounds: Bounds,
    composite: impl Fn(usize, usize, u8, u32) -> u32,
) -> Option<bool> {
    if !NEUTRAL.with(|c| c.get() == ctx.to_raw_none())
        || ctx.operator() != Operator::Over
        || mask.format() != Format::A8
        || mask.device_offset() != (0., 0.)
        || SolidPattern::try_from(ctx.source()).ok()?.rgba().ok()? != (0., 0., 0., 1.)
    {
        return None;
    }
    let target = ImageSurface::try_from(ctx.target()).ok()?;
    if target.format() != Format::ARgb32
        || target.to_raw_none() != ctx.group_target().to_raw_none()
        || target.to_raw_none() == mask.to_raw_none()
        || target.device_offset() != (0., 0.)
    {
        return None;
    }
    let (dx, dy) = target.device_scale();
    let (sx, sy) = mask.device_scale();
    let (a, b) = ctx.user_to_device_distance(1., 0.).ok()?;
    let (c, d) = ctx.user_to_device_distance(0., 1.).ok()?;
    if sx <= 0.
        || sy <= 0.
        || !near(a * dx, sx)
        || !near(d * dy, sy)
        || !near(b * dy, 0.)
        || !near(c * dx, 0.)
    {
        return None;
    }
    let physical = |x, y| {
        let (x, y) = ctx.user_to_device(x, y);
        (x * dx, y * dy)
    };
    let (x, y) = physical(x, y);
    let (x, y) = (pixel(x)?, pixel(y)?);
    let (w, h) = (mask.width(), mask.height());
    let (right, bottom) = (x.checked_add(w)?, y.checked_add(h)?);
    if bounds.rejects(x, y, right, bottom, target.width(), target.height()) {
        return Some(true);
    }

    // Exact composition must not bypass Cairo's antialiased fractional
    // clip. Only a rectangular clip or a wholly contained bitmap qualifies.
    let (cx, cy, cr, cb) = match ctx.copy_clip_rectangle_list() {
        Ok(clip) if clip.is_empty() => return Some(true),
        Ok(clip) if clip.len() == 1 => {
            let r = clip[0];
            let (cx, cy) = physical(r.x(), r.y());
            let (cr, cb) = physical(r.x() + r.width(), r.y() + r.height());
            (cx, cy, cr, cb)
        }
        _ => MEASURE_CLIP.with(Cell::get)?,
    };
    let contained = f64::from(x) >= cx - 1e-7
        && f64::from(y) >= cy - 1e-7
        && f64::from(right) <= cr + 1e-7
        && f64::from(bottom) <= cb + 1e-7;
    let (l, t, r, b) = if contained {
        (x, y, right, bottom)
    } else {
        (
            x.max(pixel(cx)?),
            y.max(pixel(cy)?),
            right.min(pixel(cr)?),
            bottom.min(pixel(cb)?),
        )
    };
    let (l, t, r, b) = (
        l.max(0),
        t.max(0),
        r.min(target.width()),
        b.min(target.height()),
    );
    if l >= r || t >= b {
        return Some(true);
    }
    let stride = usize::try_from(target.stride()).ok()?;
    let source_stride = usize::try_from(mask.stride()).ok()?;
    let len = stride.checked_mul(usize::try_from(target.height()).ok()?)?;
    target.flush();
    target.status().ok()?;
    // SAFETY: neutral_cache is called exclusively for a newly allocated
    // private image with no other writers. Cairo has been flushed, both
    // images are distinct, dimensions and stride come from Cairo, and
    // no Cairo operation on the destination occurs while the slice lives.
    // The slice never escapes this call; mark the changed region dirty.
    let ptr = unsafe { ffi::cairo_image_surface_get_data(target.to_raw_none()) };
    if ptr.is_null() {
        return None;
    }
    mask.with_data(|src| {
        let dst = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
        for yy in t..b {
            let so = (yy - y) as usize * source_stride + (l - x) as usize;
            let offset = yy as usize * stride + l as usize * 4;
            let n = (r - l) as usize;
            for (i, (&s, d)) in src[so..so + n]
                .iter()
                .zip(dst[offset..offset + n * 4].as_chunks_mut::<4>().0)
                .enumerate()
            {
                if s != 0 {
                    let old = u32::from_ne_bytes(*d);
                    d.copy_from_slice(
                        &composite((l - x) as usize + i, (yy - y) as usize, s, old).to_ne_bytes(),
                    );
                }
            }
        }
    })
    .ok()?;
    target.mark_dirty_rectangle(l, t, r - l, b - t);
    #[cfg(test)]
    WRITES.with(|c| c.set(c.get() + 1));
    Some(true)
}

pub(crate) fn ledger(ctx: &Context, left: f64, right: f64, baseline: f64) -> bool {
    if !NEUTRAL.with(|c| c.get() == ctx.to_raw_none()) {
        return false;
    }
    let Some(em) = crate::sheet_font::raster_em(ctx) else {
        return false;
    };
    let unit = 32. / f64::from(em);
    let (left, right) = (left.min(right), left.max(right));
    let Some(width) = pixel((right - left) / unit) else {
        return false;
    };
    if width == 0 {
        return true;
    }
    if !(1..=16384).contains(&width) {
        return false;
    }
    let height = em.div_ceil(25);
    let mut coverage = Vec::with_capacity(width as usize * height as usize);
    for i in 0..height {
        let alpha = (159 * (em - i * 25).min(25) / 25) as u8;
        coverage.resize(coverage.len() + width as usize, alpha);
    }
    let Some(mask) = crate::sheet_font::surface(&coverage, width, height as i32, em) else {
        return false;
    };
    exact(ctx, &mask, left, baseline - f64::from(em / 50) * unit) == Some(true)
}

pub(crate) fn staff(ctx: &Context, left: f64, right: f64, baselines: &[f64]) -> bool {
    fn render(ctx: &Context, left: f64, right: f64, baselines: &[f64]) -> Option<bool> {
        if !NEUTRAL.with(|c| c.get() == ctx.to_raw_none()) || !(1..=2).contains(&baselines.len()) {
            return None;
        }
        let em = crate::sheet_font::raster_em(ctx)? as i32;
        let unit = 32. / f64::from(em);
        let (dx, dy) = ctx.target().device_scale();
        let (tx, ty) = ctx.user_to_device(0., 0.);
        let (tx, ty) = (tx * dx, ty * dy);
        let (a, b) = ctx.user_to_device_distance(1., 0.).ok()?;
        let (c, d) = ctx.user_to_device_distance(0., 1.).ok()?;
        if !near(a * dx, 1. / unit)
            || !near(d * dy, 1. / unit)
            || !near(b * dy, 0.)
            || !near(c * dx, 0.)
        {
            return None;
        }
        let snap = |v: f64| {
            let r = v.round();
            pixel(if near(v, r) { r } else { v.trunc() })
        };
        let x1 = snap(tx + left / unit)?;
        let x2 = snap(tx + right / unit)?;
        let x = x1.min(x2);
        let width = x1.max(x2).checked_sub(x)?;
        if width == 0 {
            return Some(true);
        }
        if width > 16384 {
            return None;
        }
        let thickness = 13 * em;
        let rows = (thickness + 399) / 400;
        let mut lines = Vec::with_capacity(baselines.len() * 5);
        for baseline in baselines {
            let base = pixel(ty + baseline / unit)?;
            for i in 0..5i64 {
                let line =
                    (i64::from(base) * 800 + i64::from(thickness) - i * 200 * i64::from(em)) / 800;
                lines.push(i32::try_from(line).ok()?);
            }
        }
        let top = lines.iter().min()?.checked_sub(rows - 1)?;
        let bottom = *lines.iter().max()?;
        let height = bottom.checked_sub(top)?.checked_add(1)?;
        let len = (width as usize).checked_mul(height as usize)?;
        if height > 16384 || len > 8 * 1024 * 1024 {
            return None;
        }
        let mut coverage = vec![0; len];
        for y in lines {
            for j in 0..rows {
                let alpha = (159 * (thickness - j * 400).min(400) / 400) as u8;
                let offset = (y - j - top) as usize * width as usize;
                coverage[offset..offset + width as usize].fill(alpha);
            }
        }
        let mask = crate::sheet_font::surface(&coverage, width, height, em as u32)?;
        exact(
            ctx,
            &mask,
            (f64::from(x) - tx) * unit,
            (f64::from(top) - ty) * unit,
        )
    }
    render(ctx, left, right, baselines) == Some(true)
}

fn replace_ink(old: u32, coverage: u8, maximum: bool) -> u32 {
    let old_alpha = (old >> 24) as u8;
    let old_ink = old_alpha.saturating_sub(old as u8);
    let ink = if maximum {
        old_ink.max(coverage)
    } else {
        coverage
    };
    let alpha = old_alpha.max(ink);
    let gray = u32::from(alpha - ink);
    (u32::from(alpha) << 24) | (gray * 0x010101)
}
fn floor_stable(x: f64) -> f64 {
    if near(x, x.round()) {
        x.round()
    } else {
        x.floor()
    }
}
pub(crate) fn barline(ctx: &Context, x: f64, thickness: f64, base1: f64, base2: f64) -> bool {
    fn render(ctx: &Context, x: f64, thickness: f64, base1: f64, base2: f64) -> Option<bool> {
        if !NEUTRAL.with(|c| c.get() == ctx.to_raw_none()) {
            return None;
        }
        let em = crate::sheet_font::raster_em(ctx)?;
        let unit = 32. / f64::from(em);
        let (dx, dy) = ctx.target().device_scale();
        let (tx, ty) = ctx.user_to_device(0., 0.);
        let (tx, ty) = (tx * dx, ty * dy);
        let (a, b) = ctx.user_to_device_distance(1., 0.).ok()?;
        let (c, d) = ctx.user_to_device_distance(0., 1.).ok()?;
        if !near(a * dx, 1. / unit)
            || !near(d * dy, 1. / unit)
            || !near(b * dy, 0.)
            || !near(c * dx, 0.)
        {
            return None;
        }
        let target = ImageSurface::try_from(ctx.target()).ok()?;
        let left = tx + x / unit;
        if !left.is_finite() || !thickness.is_finite() || thickness <= 0. {
            return None;
        }
        let first = pixel(floor_stable(left))?;
        if first < 0 || first >= target.width() {
            return Some(true);
        }
        let right = left + thickness / unit;
        let right = if right > f64::from(target.width() - 1) + 1e-7 {
            f64::from(target.width())
        } else {
            right
        };
        let last = pixel(floor_stable(right))?;
        let width = (last.min(target.width() - 1) - first + 1).max(0);
        let a = pixel(ty + base1 / unit)?;
        let b = pixel(ty + base2 / unit)?;
        let top = a.min(b).checked_sub(em as i32)?.max(0);
        let bottom = a.max(b).min(target.height());
        if width == 0 || top >= bottom {
            return Some(true);
        }
        if width > 64 || bottom - top > 16384 {
            return None;
        }
        let cols = (first..first + width)
            .map(|i| {
                if i == first {
                    floor_stable(159. * (f64::from(first + 1) - left)).clamp(0., 159.) as u8
                } else if i == last {
                    floor_stable(159. * (right - f64::from(last))).clamp(0., 159.) as u8
                } else {
                    159
                }
            })
            .collect::<Vec<_>>();
        let coverage = cols.repeat((bottom - top) as usize);
        let mask = crate::sheet_font::surface(&coverage, width, bottom - top, em)?;
        exact_with(
            ctx,
            &mask,
            (f64::from(first) - tx) * unit,
            (f64::from(top) - ty) * unit,
            |i, _, s, old| replace_ink(old, s, i == 0 || first + i as i32 == last),
        )
    }
    #[cfg(test)]
    let before = write_count();
    let result = render(ctx, x, thickness, base1, base2) == Some(true);
    #[cfg(test)]
    if result && write_count() > before {
        BARS.with(|c| c.set(c.get() + 1));
    }
    result
}

#[cfg(test)]
pub(crate) fn write_count() -> usize {
    WRITES.with(Cell::get)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sheet_blitter_all_native_pairs() {
        for s in 0..=255u8 {
            for d in 0..=255u8 {
                let expected = u32::from(s) + u32::from(d) * (255 - u32::from(s)) / 255;
                let gray = u32::from(255 - d);
                let argb = 0xff000000 | (gray * 0x010101);
                let result = compose(s, argb);
                assert_eq!(255 - (result & 255), expected);
                assert_eq!(result >> 24, 255);
                assert_eq!(compose(s, u32::from(d) << 24) >> 24, expected);
            }
        }
    }

    #[test]
    fn native_glyph_strict_edges_and_shaft_horizontal_edges() {
        let w = 24;
        let h = 20;
        for gw in [2, 7, 8, 15, 16, 17, 31] {
            let gh = 5;
            let pixels = (0..gw * gh)
                .map(|i| ((i * 71 + 17) % 256) as u8)
                .collect::<Vec<_>>();
            let mask = crate::sheet_font::surface(&pixels, gw, gh, 32).unwrap();
            for x in [
                -gw - 1,
                -gw,
                -gw + 1,
                -2,
                -1,
                0,
                1,
                w - gw,
                w - gw + 1,
                w - 2,
                w - 1,
                w,
                w + 1,
            ] {
                for y in [
                    -gh - 1,
                    -gh,
                    -gh + 1,
                    -2,
                    -1,
                    0,
                    1,
                    h - gh,
                    h - gh + 1,
                    h - 2,
                    h - 1,
                    h,
                    h + 1,
                ] {
                    for bg in [0u8, 127, 200] {
                        let image = ImageSurface::create(Format::ARgb32, w, h).unwrap();
                        let ctx = Context::new(&image).unwrap();
                        ctx.set_source_rgba(0., 0., 0., f64::from(bg) / 255.);
                        ctx.paint().unwrap();
                        ctx.set_source_rgb(0., 0., 0.);
                        neutral_cache(&ctx, || {
                            assert!(paint_glyph(&ctx, &mask, f64::from(x), f64::from(y)))
                        });
                        image
                            .with_data(|data| {
                                for yy in 0..h {
                                    for xx in 0..w {
                                        let offset = (yy * image.stride() + xx * 4) as usize;
                                        let actual = (u32::from_ne_bytes(
                                            data[offset..offset + 4].try_into().unwrap(),
                                        ) >> 24)
                                            as u8;
                                        let expected = if x >= 0
                                            && y >= 0
                                            && x + gw < w
                                            && y + gh < h
                                            && (x..x + gw).contains(&xx)
                                            && (y..y + gh).contains(&yy)
                                        {
                                            over(pixels[((yy - y) * gw + xx - x) as usize], bg)
                                        } else {
                                            bg
                                        };
                                        assert_eq!(
                                            actual, expected,
                                            "glyph {gw} x{x} y{y} bg{bg} pixel {xx},{yy}"
                                        );
                                    }
                                }
                            })
                            .unwrap();
                    }
                }
            }
        }
        assert!(!Bounds::Shaft.rejects(22, 0, 24, 5, 24, 20));
        assert!(Bounds::Shaft.rejects(23, 0, 25, 5, 24, 20));
        assert!(Bounds::Shaft.rejects(-1, 0, 1, 5, 24, 20));
        assert!(!Bounds::Shaft.rejects(0, -1, 2, 4, 24, 20));
    }
    #[test]
    fn sheet_blitter_scoped_surface_clip_scale_and_fallback() {
        let image = ImageSurface::create(Format::ARgb32, 8, 6).unwrap();
        image.set_device_scale(2., 2.);
        let ctx = Context::new(&image).unwrap();
        ctx.set_source_rgb(1., 1., 1.);
        ctx.paint().unwrap();
        ctx.set_source_rgb(0., 0., 0.);
        let mask = crate::sheet_font::surface(&[127, 129, 33, 255], 2, 2, 64).unwrap();
        assert!(exact(&ctx, &mask, 1., 1.).is_none());
        neutral_cache(&ctx, || {
            assert_eq!(exact(&ctx, &mask, 1., 1.), Some(true));
            assert_eq!(exact(&ctx, &mask, 1., 1.), Some(true));
            assert!(exact(&ctx, &mask, 1.25, 1.).is_none());
            ctx.save().unwrap();
            ctx.rectangle(1.5, 1., 1., 1.);
            ctx.clip();
            assert_eq!(exact(&ctx, &mask, 1., 1.), Some(true));
            ctx.restore().unwrap();
            ctx.set_source_rgb(1., 0., 0.);
            assert!(exact(&ctx, &mask, 1., 1.).is_none());
        });
        assert!(exact(&ctx, &mask, 1., 1.).is_none());
        let stride = image.stride() as usize;
        image
            .with_data(|data| {
                let coverage = |x: usize, y: usize| {
                    255 - (u32::from_ne_bytes(
                        data[y * stride + x * 4..y * stride + x * 4 + 4]
                            .try_into()
                            .unwrap(),
                    ) & 255)
                };
                assert_eq!(coverage(2, 2), u32::from(over(127, 127)));
                assert_eq!(coverage(3, 2), u32::from(over(129, over(129, 129))));
                assert_eq!(coverage(2, 3), u32::from(over(33, 33)));
                assert_eq!(coverage(3, 3), 255);
                assert_eq!(coverage(4, 2), 0);
            })
            .unwrap();
    }
}

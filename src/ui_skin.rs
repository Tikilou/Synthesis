// SPDX-License-Identifier: AGPL-3.0-only
//! Data-driven style inheritance and nine-slice rendering for the embedded skin.
use gtk4::cairo::{Context, ImageSurface};
use roxmltree::Document;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiStyle {
    pub inherit: Option<String>,
    pub background: Option<String>,
    pub overlay1: Option<String>,
    pub overlay2: Option<String>,
    pub color: Option<String>,
    pub font_color: Option<String>,
    pub texture_border: Option<i32>,
    pub texture_from_edge: Option<i32>,
    pub font_size: Option<i32>,
}
#[derive(Default)]
pub struct UiSkin {
    definitions: HashMap<String, UiStyle>,
}
impl UiSkin {
    pub fn from_xml(xml: &str) -> Result<Self, String> {
        let doc = Document::parse(xml).map_err(|e| e.to_string())?;
        let mut definitions = HashMap::new();
        for node in doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name("ui"))
        {
            let Some(id) = node.attribute("id") else {
                continue;
            };
            if definitions.contains_key(id) {
                continue;
            }
            definitions.insert(
                id.to_owned(),
                UiStyle {
                    inherit: node.attribute("inherit").map(str::to_owned),
                    background: node.attribute("background").map(str::to_owned),
                    overlay1: node.attribute("backgroundOverlay1").map(str::to_owned),
                    overlay2: node.attribute("backgroundOverlay2").map(str::to_owned),
                    color: node.attribute("color").map(str::to_owned),
                    font_color: node.attribute("fontColor").map(str::to_owned),
                    texture_border: node.attribute("textureBorder").and_then(|x| x.parse().ok()),
                    texture_from_edge: node
                        .attribute("textureFromEdge")
                        .and_then(|x| x.parse().ok()),
                    font_size: node.attribute("fontSize").and_then(|x| x.parse().ok()),
                },
            );
        }
        Ok(Self { definitions })
    }

    pub fn style(&self, id: &str) -> Option<UiStyle> {
        let (key, initial) = self.definitions.get_key_value(id)?;
        let mut seen = HashSet::from([key.as_str()]);
        let mut own = initial.clone();
        let mut next = initial.inherit.as_deref();
        // Nearest ancestor wins, exactly as in the recursive resolution.
        // Arbitrarily deep chains must not consume the native call stack.
        while let Some(base) = next {
            let Some((key, p)) = self.definitions.get_key_value(base) else {
                break;
            };
            if !seen.insert(key.as_str()) {
                break;
            }
            fn fallback<T: Clone>(field: &mut Option<T>, prior: &Option<T>) {
                if field.is_none() {
                    *field = prior.clone();
                }
            }
            fallback(&mut own.background, &p.background);
            fallback(&mut own.overlay1, &p.overlay1);
            fallback(&mut own.overlay2, &p.overlay2);
            fallback(&mut own.color, &p.color);
            fallback(&mut own.font_color, &p.font_color);
            fallback(&mut own.texture_border, &p.texture_border);
            fallback(&mut own.texture_from_edge, &p.texture_from_edge);
            fallback(&mut own.font_size, &p.font_size);
            next = p.inherit.as_deref();
        }
        Some(own)
    }
    /// All explicitly referenced backgrounds, including optional hover overlays.
    pub fn images(&self) -> Vec<String> {
        let mut all = HashSet::new();
        for st in self.definitions.values() {
            for name in [&st.background, &st.overlay1, &st.overlay2]
                .into_iter()
                .flatten()
            {
                if !name.is_empty() {
                    all.insert(name.clone());
                }
            }
        }
        let mut names: Vec<_> = all.into_iter().collect();
        names.sort();
        names
    }
}

#[derive(Debug, Copy, Clone)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}
impl Rgba {
    pub fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }
}

/// Stretch a tinted texture using 9 independent patches. When the source is
/// 32x32 with a 13-pixel border, its 6x6 center is stretched, not the corners.
#[allow(clippy::too_many_arguments)] // Explicit nine-slice source/destination geometry.
pub fn nine_slice(
    ctx: &Context,
    tex: &ImageSurface,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    border: i32,
    tint: Rgba,
) {
    if w <= 0. || h <= 0. {
        return;
    }
    let sw = f64::from(tex.width());
    let sh = f64::from(tex.height());
    let edge_x = f64::from(border.max(0)).min(sw / 2.);
    let edge_y = f64::from(border.max(0)).min(sh / 2.);
    let left = edge_x.min(w / 2.);
    let right = edge_x.min(w / 2.);
    let top = edge_y.min(h / 2.);
    let bottom = edge_y.min(h / 2.);
    // Source ranges of the three columns/rows. When the borders cover the
    // whole texture (e.g. ui_window_arrow, 40 px with border 20) the centre
    // range would be empty: stretch the seam column/row instead.
    let ranges = |edge: f64, size: f64| {
        let middle = if size - 2. * edge >= 1. {
            (edge, size - edge)
        } else {
            ((edge - 1.).max(0.), edge.max(1.))
        };
        [(0., edge), middle, (size - edge, size)]
    };
    let src_x = ranges(edge_x, sw);
    let src_y = ranges(edge_y, sh);
    let dx = [x, x + left, x + w - right, x + w];
    let dy = [y, y + top, y + h - bottom, y + h];
    for row in 0..3 {
        for col in 0..3 {
            let sx = src_x[col].0;
            let sy = src_y[row].0;
            let srcw = src_x[col].1 - src_x[col].0;
            let srch = src_y[row].1 - src_y[row].0;
            let dstw = dx[col + 1] - dx[col];
            let dsth = dy[row + 1] - dy[row];
            if srcw <= 0. || srch <= 0. || dstw <= 0. || dsth <= 0. {
                continue;
            }
            let _ = ctx.save();
            ctx.rectangle(dx[col], dy[row], dstw, dsth);
            ctx.clip();
            ctx.translate(dx[col], dy[row]);
            ctx.scale(dstw / srcw, dsth / srch);
            ctx.set_source_rgba(tint.r, tint.g, tint.b, tint.a);
            let _ = ctx.mask_surface(tex, -sx, -sy);
            let _ = ctx.restore();
        }
    }
}
#[allow(clippy::too_many_arguments)] // Descriptor, atlas, destination and tint are separate.
pub fn paint_style(
    ctx: &Context,
    style: &UiStyle,
    images: &HashMap<String, ImageSurface>,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    color: Rgba,
) -> bool {
    let Some(name) = style.background.as_ref().filter(|name| !name.is_empty()) else {
        return false;
    };
    let Some(base) = images.get(name) else {
        return false;
    };
    let border = style.texture_border.unwrap_or(5);
    nine_slice(ctx, base, x, y, w, h, border, color);
    for name in [&style.overlay1, &style.overlay2] {
        if let Some(image) = name.as_ref().and_then(|n| images.get(n)) {
            nine_slice(ctx, image, x, y, w, h, border, Rgba::new(1., 1., 1., 0.10));
        }
    }
    true
}
// Cache the complete styled rectangle in a device-resolution atlas entry.
// The key includes scale and fractional destination pixel alignment; captures
// at alternate sizes cannot reuse an incompatible raster. Bound both bytes
// and entries; very large panels and unusual transforms use the old path.
#[derive(PartialEq, Eq)]
struct RasterKey {
    names: [Option<String>; 3],
    border: i32,
    geometry: [u64; 6],
    tint: [u64; 4],
}
#[derive(Default)]
pub struct RasterCache {
    entries: std::collections::VecDeque<(RasterKey, ImageSurface, usize)>,
    bytes: usize,
}
impl RasterCache {
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        ctx: &Context,
        style: &UiStyle,
        images: &HashMap<String, ImageSurface>,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        color: Rgba,
    ) -> bool {
        let matrix = ctx.matrix();
        let sx = matrix.xx();
        let sy = matrix.yy();
        if !(sx > 0. && sy > 0. && matrix.xy() == 0. && matrix.yx() == 0. && w > 0. && h > 0.) {
            return paint_style(ctx, style, images, x, y, w, h, color);
        }
        let (px, py) = ctx.user_to_device(x, y);
        let fx = px.rem_euclid(1.);
        let fy = py.rem_euclid(1.);
        let width = (fx + w * sx).ceil() as i32;
        let height = (fy + h * sy).ceil() as i32;
        if width <= 0
            || height <= 0
            || width > 2048
            || height > 1024
            || i64::from(width) * i64::from(height) > 262144
        {
            return paint_style(ctx, style, images, x, y, w, h, color);
        }
        // Floating-point phase is quantized only below 1/1024 pixel, to
        // collapse arithmetic noise from equivalent translated widgets.
        let phase = |v: f64| (v * 1024.).round() / 1024.;
        let key = RasterKey {
            names: [
                style.background.clone(),
                style.overlay1.clone(),
                style.overlay2.clone(),
            ],
            border: style.texture_border.unwrap_or(5),
            geometry: [sx, sy, w, h, phase(fx), phase(fy)].map(f64::to_bits),
            tint: [color.r, color.g, color.b, color.a].map(f64::to_bits),
        };
        if let Some(i) = self.entries.iter().position(|(k, _, _)| *k == key) {
            let e = self.entries.remove(i).unwrap();
            self.entries.push_back(e);
        } else {
            let Ok(surface) = ImageSurface::create(gtk4::cairo::Format::ARgb32, width, height)
            else {
                return paint_style(ctx, style, images, x, y, w, h, color);
            };
            let Ok(p) = Context::new(&surface) else {
                return paint_style(ctx, style, images, x, y, w, h, color);
            };
            p.translate(fx, fy);
            p.scale(sx, sy);
            if !paint_style(&p, style, images, 0., 0., w, h, color) {
                return false;
            }
            let bytes = surface.stride() as usize * height as usize;
            while self.entries.len() >= 256 || self.bytes + bytes > 16 * 1024 * 1024 {
                match self.entries.pop_front() {
                    Some((_, _, size)) => {
                        self.bytes -= size;
                    }
                    _ => {
                        break;
                    }
                }
            }
            self.bytes += bytes;
            self.entries.push_back((key, surface, bytes));
        }
        let (_, surface, _) = self.entries.back().unwrap();
        let _ = ctx.save();
        ctx.identity_matrix();
        let _ = ctx.set_source_surface(surface, px.floor(), py.floor());
        let ok = ctx.paint().is_ok();
        let _ = ctx.restore();
        ok
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_regression_style_inheritance_deep_chain_and_cycle() {
        let mut skin = UiSkin::default();
        for i in 0..20_000 {
            skin.definitions.insert(
                i.to_string(),
                UiStyle {
                    inherit: Some(((i + 1) % 20_000).to_string()),
                    font_size: (i == 1).then_some(14),
                    color: (i == 19_999).then(|| "end".to_owned()),
                    ..Default::default()
                },
            );
        }
        let style = skin.style("0").unwrap();
        assert_eq!(style.inherit.as_deref(), Some("1"));
        assert_eq!(style.font_size, Some(14));
        assert_eq!(style.color.as_deref(), Some("end"));
        assert!(skin.style("missing").is_none());
        skin.definitions.get_mut("0").unwrap().font_size = Some(12);
        assert_eq!(skin.style("0").unwrap().font_size, Some(12));
    }

    #[test]
    fn nine_slice_fills_the_middle_when_borders_cover_the_texture() {
        let tex = ImageSurface::create(gtk4::cairo::Format::ARgb32, 40, 40).unwrap();
        let texctx = Context::new(&tex).unwrap();
        texctx.set_source_rgb(1., 1., 1.);
        texctx.paint().unwrap();
        drop(texctx);
        tex.flush();
        let mut dest = ImageSurface::create(gtk4::cairo::Format::ARgb32, 120, 40).unwrap();
        let context = Context::new(&dest).unwrap();
        nine_slice(
            &context,
            &tex,
            0.,
            0.,
            120.,
            40.,
            20,
            Rgba::new(0., 0., 1., 1.),
        );
        drop(context);
        dest.flush();
        let stride = dest.stride() as usize;
        let data = dest.data().unwrap();
        let alpha = |x: usize, y: usize| data[y * stride + x * 4 + 3];
        assert!(alpha(60, 20) > 200, "middle of the button left empty");
        assert!(alpha(5, 20) > 200 && alpha(115, 20) > 200);
    }
    #[test]
    fn nine_slice_keeps_corner_pixels_and_stretches_center() {
        let tex = ImageSurface::create(gtk4::cairo::Format::ARgb32, 8, 8).unwrap();
        let texctx = Context::new(&tex).unwrap();
        texctx.set_source_rgb(1., 1., 1.);
        texctx.paint().unwrap();
        // Mask alpha half for the center, full at the corner.
        texctx.set_operator(gtk4::cairo::Operator::Clear);
        texctx.rectangle(3., 3., 2., 2.);
        texctx.fill().unwrap();
        tex.flush();
        let mut dest = ImageSurface::create(gtk4::cairo::Format::ARgb32, 40, 30).unwrap();
        let context = Context::new(&dest).unwrap();
        nine_slice(
            &context,
            &tex,
            0.,
            0.,
            40.,
            30.,
            3,
            Rgba::new(1., 0., 0., 1.),
        );
        drop(context);
        dest.flush();
        let stride = dest.stride() as usize;
        let data = dest.data().unwrap();
        assert_eq!(data[3], 255, "Upper-left corner is preserved");
        assert_eq!(
            data[15 * stride + 20 * 4 + 3],
            0,
            "Center patch is transparent"
        );
        assert_eq!(
            data[29 * stride + 39 * 4 + 3],
            255,
            "Bottom-right corner is preserved"
        );
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Cairo drawing primitives.

use super::Color;
use gtk4::cairo::Context;

pub(crate) fn source(ctx: &Context, c: Color) {
    ctx.set_source_rgba(c.r, c.g, c.b, c.a);
}
pub(crate) fn rect(ctx: &Context, x: f64, y: f64, w: f64, h: f64, c: Color) {
    if w <= 0. || h <= 0. {
        return;
    }
    source(ctx, c);
    ctx.rectangle(x, y, w, h);
    let _ = ctx.fill();
}
pub(crate) fn rounded(ctx: &Context, x: f64, y: f64, w: f64, h: f64, r: f64, c: Color) {
    if w <= 0. || h <= 0. {
        return;
    }
    let r = r.min(w / 2.).min(h / 2.);
    ctx.new_sub_path();
    ctx.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.);
    ctx.arc(x + w - r, y + h - r, r, 0., std::f64::consts::FRAC_PI_2);
    ctx.arc(
        x + r,
        y + h - r,
        r,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    ctx.arc(
        x + r,
        y + r,
        r,
        std::f64::consts::PI,
        1.5 * std::f64::consts::PI,
    );
    ctx.close_path();
    source(ctx, c);
    let _ = ctx.fill();
}

/// A symmetric plus or minus, independent of font bearings and baselines.
pub(crate) fn paint_adjustment_symbol(
    ctx: &Context,
    x: f64,
    y: f64,
    length: f64,
    plus: bool,
    color: Color,
) {
    let half = length / 2.;
    let thickness = length * 0.175;
    rect(ctx, x - half, y - thickness / 2., length, thickness, color);
    if plus {
        rect(ctx, x - thickness / 2., y - half, thickness, length, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::cairo::{Format, ImageSurface};

    #[test]
    fn adjustment_symbols_share_geometric_centers_at_all_scales() {
        for scale in [1., 1.25, 1.5, 2., 3.] {
            for length in [12., 16., 23.125] {
                for plus in [false, true] {
                    let mut surface = ImageSurface::create(Format::ARgb32, 192, 192).unwrap();
                    {
                        let ctx = Context::new(&surface).unwrap();
                        ctx.translate(96., 96.);
                        ctx.scale(scale, scale);
                        paint_adjustment_symbol(
                            &ctx,
                            0.,
                            0.,
                            length,
                            plus,
                            Color::rgba(1., 1., 1., 1.),
                        );
                    }
                    surface.flush();
                    let stride = surface.stride() as usize;
                    let data = surface.data().unwrap();
                    let mut mass = 0.;
                    let mut sum_x = 0.;
                    let mut sum_y = 0.;
                    for y in 0..192 {
                        for x in 0..192 {
                            let weight = f64::from(data[y * stride + x * 4 + 3]);
                            mass += weight;
                            sum_x += weight * (x as f64 + 0.5);
                            sum_y += weight * (y as f64 + 0.5);
                        }
                    }
                    assert!(mass > 0.);
                    assert!((sum_x / mass - 96.).abs() < 0.15);
                    assert!((sum_y / mass - 96.).abs() < 0.15);
                }
            }
        }
    }
}

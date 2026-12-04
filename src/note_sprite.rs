// SPDX-License-Identifier: AGPL-3.0-only
//! Shaded rounded RGBA note tiles rendered from the embedded SVG atlas.
//! Nine-slice tiling preserves the corners while stretching the center.
use crate::{Color, falling_geometry::NoteRect, graphics_handles::GraphicsHandles};
use gtk4::cairo::{self, Context, ImageSurface};
use std::collections::HashMap;

const ATLAS_SIZE: f64 = 128.;

/// The rounded note texture reaches its full width of 120 pixels (columns 4 through 123) at row 28,
/// and full height at column 28. Only this corner region should be scaled as a corner; stretch the
/// uniform center along the note length.
pub const CORNER: f64 = 28.;
pub const NATIVE_TEXTURES: [(&str, i32); 3] = [
    ("play_Notes", 1),
    ("play_Notes@2x", 2),
    ("play_Notes@2x@2x", 4),
];
/// Native generic resource loader requests @2x when scale > 1.1.
/// GTK currently reports an integer widget scale; retaining f64 here
/// protects the exact native threshold in pure unit tests.
pub fn native_prefers_2x(scale: f64) -> bool {
    scale.is_finite() && scale > 1.1
}
pub fn select(loaded: &HashMap<String, ImageSurface>, device_scale: i32) -> Option<&ImageSurface> {
    let order = if native_prefers_2x(f64::from(device_scale)) {
        [1, 0, 2]
    } else {
        [0, 1, 2]
    };
    order.into_iter().find_map(|index| {
        let (name, scale) = NATIVE_TEXTURES[index];
        loaded
            .get(name)
            .filter(|image| image.width() == 128 * scale && image.height() == 128 * scale)
    })
}

/// Multiply texture RGBA by tint RGBA. Cache the
/// resulting premultiplied source sprites per exact tint, instead of using
/// Cairo ATOP (which washes out the shaded edges).
///
/// A bounded cache avoids reprocessing full 512px textures per note, while
/// protecting memory when MIDI parts contain many distinct manual colors.
#[derive(Default)]
pub struct TintCache {
    images: HashMap<(i32, [u64; 4]), u32>,
    resources: GraphicsHandles<ImageSurface>,
}
impl TintCache {
    const MAX_IMAGES: usize = 24;

    pub fn tinted(&mut self, sprite: &ImageSurface, color: Color) -> Option<&ImageSurface> {
        let channels = [color.r, color.g, color.b, color.a];
        if channels.iter().any(|value| !value.is_finite()) {
            return None;
        }
        let tint = channels.map(|v| v.clamp(0., 1.));
        let key = (sprite.width(), tint.map(f64::to_bits));
        if !self.images.contains_key(&key) {
            // Accept the embedded 1x, 2x and 4x atlas dimensions.
            if ![128, 256, 512].contains(&sprite.width()) || sprite.width() != sprite.height() {
                return None;
            }
            if self.resources.len() >= Self::MAX_IMAGES {
                // Invalidate old handles rather than silently resurrecting
                // stale resource identities when the bounded cache recycles.
                for handle in self.images.drain().map(|(_, handle)| handle) {
                    self.resources.remove(handle);
                }
            }
            let mut image =
                ImageSurface::create(cairo::Format::ARgb32, sprite.width(), sprite.height())
                    .ok()?;
            let ctx = Context::new(&image).ok()?;
            ctx.set_operator(cairo::Operator::Source);
            ctx.set_source_surface(sprite, 0., 0.).ok()?;
            ctx.paint().ok()?;
            drop(ctx);
            {
                // Cairo uses little-endian premultiplied BGRA; the standard
                // shader yields (texture.rgb*color.rgb, texture.a*color.a).
                // In premul form, each RGB channel also receives color.a.
                let mut bytes = image.data().ok()?;
                let factors = [
                    tint[2] * tint[3],
                    tint[1] * tint[3],
                    tint[0] * tint[3],
                    tint[3],
                ];
                for pixel in bytes.as_chunks_mut::<4>().0 {
                    for (channel, factor) in pixel.iter_mut().zip(factors) {
                        *channel = (f64::from(*channel) * factor).round() as u8;
                    }
                }
            }
            image.mark_dirty();
            let handle = self.resources.insert(image)?;
            self.images.insert(key, handle);
        }
        self.images
            .get(&key)
            .and_then(|handle| self.resources.get(*handle))
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    pub src: [f64; 4],
    pub dst: [f64; 4],
}

pub fn patches_with_caps(note: NoteRect, top_cut: bool, bottom_cut: bool) -> [Patch; 9] {
    // Scale the texture to the note width, keeping the corner radius proportional to that width.
    // Stretch only the uniform center. For short notes, limit each corner to half the corresponding
    // dimension.
    let echelle = if note.w.is_finite() && note.w > 0. {
        note.w / ATLAS_SIZE
    } else {
        0.
    };
    let coin = (CORNER * echelle).max(0.);
    let bx = coin.min(note.w * 0.5);
    let by = coin.min(note.h * 0.5);
    let src_x = [0., CORNER, ATLAS_SIZE - CORNER];
    // A clipped continuation uses the uniform center strip instead of adding a new rounded end.
    let src_y = [
        if top_cut { CORNER } else { 0. },
        CORNER,
        if bottom_cut {
            CORNER
        } else {
            ATLAS_SIZE - CORNER
        },
    ];
    let src_w = [CORNER, ATLAS_SIZE - 2. * CORNER, CORNER];
    let src_h = [
        if top_cut {
            ATLAS_SIZE - 2. * CORNER
        } else {
            CORNER
        },
        ATLAS_SIZE - 2. * CORNER,
        if bottom_cut {
            ATLAS_SIZE - 2. * CORNER
        } else {
            CORNER
        },
    ];
    let dst_x = [note.x, note.x + bx, note.x + note.w - bx];
    let dst_y = [note.y, note.y + by, note.y + note.h - by];
    let dst_w = [bx, (note.w - 2. * bx).max(0.), bx];
    let dst_h = [by, (note.h - 2. * by).max(0.), by];
    std::array::from_fn(|index| {
        let row = index / 3;
        let col = index % 3;
        Patch {
            src: [src_x[col], src_y[row], src_w[col], src_h[row]],
            dst: [dst_x[col], dst_y[row], dst_w[col], dst_h[row]],
        }
    })
}

pub fn paint_shaded(
    ctx: &Context,
    sprite: &ImageSurface,
    note: NoteRect,
    top_cut: bool,
    bottom_cut: bool,
    color: Color,
    cache: &mut TintCache,
) {
    if note.w <= 0.
        || note.h <= 0.
        || !note.x.is_finite()
        || !note.y.is_finite()
        || !note.w.is_finite()
        || !note.h.is_finite()
    {
        return;
    }
    let Some(tinted) = cache.tinted(sprite, color) else {
        return;
    };
    let source_scale = f64::from(tinted.width()) / ATLAS_SIZE;
    let _ = ctx.save();
    ctx.rectangle(note.x, note.y, note.w, note.h);
    ctx.clip();
    // The three columns have exactly the same horizontal transform:
    // CORNER * width / ATLAS_SIZE, including short and clipped notes.
    // Paint each row in one pass instead of three redundant clip/mask
    // operations. This also removes the two internal antialias seams.
    let patches = patches_with_caps(note, top_cut, bottom_cut);
    for row in 0..3 {
        let [_, sy, _, sh] = patches[row * 3].src;
        let [dx, dy, _, dh] = patches[row * 3].dst;
        let (sx, sw, dw) = (0., ATLAS_SIZE, note.w);
        if dw <= 0. || dh <= 0. {
            continue;
        }
        let _ = ctx.save();
        ctx.translate(dx, dy);
        ctx.rectangle(0., 0., dw, dh);
        ctx.clip();
        ctx.scale(dw / (sw * source_scale), dh / (sh * source_scale));
        let _ = ctx.set_source_surface(tinted, -sx * source_scale, -sy * source_scale);
        let _ = ctx.paint();
        let _ = ctx.restore();
    }
    let _ = ctx.restore();
}

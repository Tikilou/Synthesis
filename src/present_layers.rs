// SPDX-License-Identifier: AGPL-3.0-only
//! Layered GSK presentation for playback and other screens. Two Cairo layers above and below the
//! notes use 128x128 physical-pixel tiles. Recreate textures only when their bytes change;
//! transparent tiles need no nodes. Between them, scrolling notes, text, markers and measure lines
//! use native GSK nodes, cached tinted textures and subpixel text rasters. OSYN_PRESENT=legacy uses
//! a full-frame Cairo texture. OSYN_PRESENT=tiles uses cached tiles without native scrolling nodes.
use crate::{Color, falling_geometry::NoteRect, note_sprite};
use gtk4::{self as gtk, cairo, gdk, glib, graphene, gsk, prelude::*};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    hash::{Hash, Hasher},
    sync::OnceLock,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Legacy path: a new full-frame texture for each frame.
    Legacy,
    /// Reuse tiles without native note nodes.
    Tiles,
    /// Underlay and overlay tiles with native nodes for scrolling content.
    Native,
}
impl Mode {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Legacy => "legacy",
            Self::Tiles => "tiles",
            Self::Native => "native",
        }
    }
    fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("legacy" | "ancien" | "0") => Self::Legacy,
            Some("tiles" | "tuiles") => Self::Tiles,
            _ => Self::Native,
        }
    }
}
pub(crate) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| Mode::parse(std::env::var("OSYN_PRESENT").ok().as_deref()))
}

/// Physical tile width and height; OSYN_PRESENT_TILE=LxH overrides the diagnostic size.
fn tile_size_from(var: &str) -> Option<(usize, usize)> {
    std::env::var(var)
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .filter(|&(w, h): &(usize, usize)| (16..=8192).contains(&w) && (16..=8192).contains(&h))
}
fn under_tile_size() -> (usize, usize) {
    static SIZE: OnceLock<(usize, usize)> = OnceLock::new();
    *SIZE.get_or_init(|| tile_size_from("OSYN_PRESENT_UNDER_TILE").unwrap_or_else(tile_size))
}
fn tile_size() -> (usize, usize) {
    static SIZE: OnceLock<(usize, usize)> = OnceLock::new();
    *SIZE.get_or_init(|| {
        std::env::var("OSYN_PRESENT_TILE")
            .ok()
            .and_then(|v| {
                let (w, h) = v.split_once('x')?;
                Some((w.parse().ok()?, h.parse().ok()?))
            })
            .filter(|&(w, h): &(usize, usize)| (16..=4096).contains(&w) && (16..=4096).contains(&h))
            .unwrap_or(DEFAULT_TILE)
    })
}
const DEFAULT_TILE: (usize, usize) = (128, 128);
/// Quantize positions to one eighth of a physical pixel; maximum error is one sixteenth of a pixel.
const PHASES: f64 = 8.;
const SPRITE_BUDGET: usize = 48 << 20;
const SPRITE_ENTRIES: usize = 6000;

fn premultiplied_format() -> gdk::MemoryFormat {
    if cfg!(target_endian = "little") {
        gdk::MemoryFormat::B8g8r8a8Premultiplied
    } else {
        gdk::MemoryFormat::A8r8g8b8Premultiplied
    }
}
fn texture_from(bytes: &glib::Bytes, width: usize, height: usize) -> gdk::Texture {
    gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        premultiplied_format(),
        bytes,
        width * 4,
    )
    .upcast()
}
fn rect_f32(x: f64, y: f64, w: f64, h: f64) -> graphene::Rect {
    graphene::Rect::new(x as f32, y as f32, w as f32, h as f32)
}

#[derive(Default)]
struct Tile {
    /// Uploaded premultiplied bytes for exact comparison; None for an empty tile.
    bytes: Option<glib::Bytes>,
    texture: Option<gdk::Texture>,
    /// Represent a uniform opaque tile as a color node without a texture to reduce rendering
    /// overhead.
    color: Option<gdk::RGBA>,
}
impl Tile {
    fn drawn(&self) -> bool {
        self.texture.is_some() || self.color.is_some()
    }
}
/// Pixel-exact Cairo layer split into reusable tiles.
#[derive(Default)]
pub(crate) struct TileLayer {
    surface: Option<cairo::ImageSurface>,
    width: usize,
    height: usize,
    tiles: Vec<Tile>,
    /// Reuse the layer container node while its tiles remain unchanged, allowing GSK damage
    /// tracking to skip their comparison.
    node: RefCell<Option<([u64; 2], gsk::RenderNode)>>,
    /// The underlay may use larger tiles.
    under: bool,
}
impl TileLayer {
    fn tile(&self) -> (usize, usize) {
        if self.under {
            under_tile_size()
        } else {
            tile_size()
        }
    }
    fn columns(&self) -> usize {
        self.width.div_ceil(self.tile().0)
    }
    /// Cleared transparent context in physical pixels, scaled to logical widget coordinates.
    fn begin(&mut self, pw: usize, ph: usize, kx: f64, ky: f64) -> Option<cairo::Context> {
        if self.width != pw || self.height != ph || self.surface.is_none() {
            self.surface = Some(
                cairo::ImageSurface::create(cairo::Format::ARgb32, pw as i32, ph as i32).ok()?,
            );
            self.width = pw;
            self.height = ph;
            self.node.replace(None);
            self.tiles = std::iter::repeat_with(Tile::default)
                .take(pw.div_ceil(self.tile().0) * ph.div_ceil(self.tile().1))
                .collect();
        }
        let ctx = cairo::Context::new(self.surface.as_ref()?).ok()?;
        ctx.set_operator(cairo::Operator::Clear);
        ctx.paint().ok()?;
        ctx.set_operator(cairo::Operator::Over);
        ctx.scale(kx, ky);
        Some(ctx)
    }
    fn reset(&mut self) {
        self.node.replace(None);
        for tile in &mut self.tiles {
            *tile = Tile::default();
        }
    }
    /// Compare each tile with uploaded bytes and create textures only for changed tiles; return the
    /// number of bytes created.
    fn commit(&mut self, stats: &mut FrameStats) -> bool {
        let (tile_w, tile_h) = self.tile();
        let Some(surface) = self.surface.as_mut() else {
            return false;
        };
        surface.flush();
        let stride = surface.stride() as usize;
        let (width, height) = (self.width, self.height);
        let columns = width.div_ceil(tile_w);
        let Ok(data) = surface.data() else {
            return false;
        };
        let zero = vec![0u8; tile_w * 4];
        for (index, tile) in self.tiles.iter_mut().enumerate() {
            let x0 = (index % columns) * tile_w;
            let y0 = (index / columns) * tile_h;
            let tw = tile_w.min(width - x0);
            let th = tile_h.min(height - y0);
            let row = |y: usize| &data[(y0 + y) * stride + x0 * 4..][..tw * 4];
            let same = match &tile.bytes {
                Some(bytes) => (0..th).all(|y| row(y) == &bytes[y * tw * 4..][..tw * 4]),
                None => (0..th).all(|y| row(y) == &zero[..tw * 4]),
            };
            if same {
                if tile.drawn() {
                    stats.tiles_drawn += 1;
                }
                continue;
            }
            let mut owned = Vec::with_capacity(tw * th * 4);
            for y in 0..th {
                owned.extend_from_slice(row(y));
            }
            if owned.iter().all(|&b| b == 0) {
                self.node.replace(None);
                *tile = Tile::default();
                continue;
            }
            self.node.replace(None);
            let first = [owned[0], owned[1], owned[2], owned[3]];
            let alpha = if cfg!(target_endian = "little") {
                first[3]
            } else {
                first[0]
            };
            let uniform = alpha == 255 && owned.as_chunks::<4>().0.iter().all(|p| *p == first);
            let bytes = glib::Bytes::from_owned(owned);
            if uniform {
                // Opaque premultiplied pixels are also straight-alpha pixels; little-endian BGRA
                // order.
                let (b, g, r) = if cfg!(target_endian = "little") {
                    (first[0], first[1], first[2])
                } else {
                    (first[3], first[2], first[1])
                };
                let channel = |v: u8| f32::from(v) / 255.;
                tile.color = Some(gdk::RGBA::new(channel(r), channel(g), channel(b), 1.));
                tile.texture = None;
            } else {
                tile.color = None;
                tile.texture = Some(texture_from(&bytes, tw, th));
            }
            tile.bytes = Some(bytes);
            stats.tiles_uploaded += 1;
            if diag("log-tiles") {
                eprintln!("osyn-tile under={} x={x0} y={y0} w={tw} h={th}", self.under);
            }
            stats.tiles_drawn += 1;
            stats.uploaded_bytes += tw * th * 4;
        }
        true
    }
    fn append(&self, snapshot: &gtk::Snapshot, kx: f64, ky: f64) {
        let scale = [kx.to_bits(), ky.to_bits()];
        if let Some((cached, node)) = &*self.node.borrow()
            && *cached == scale
        {
            snapshot.append_node(node);
            return;
        }
        let layer = gtk::Snapshot::new();
        self.append_tiles(&layer, kx, ky);
        if let Some(node) = layer.to_node() {
            snapshot.append_node(&node);
            self.node.replace(Some((scale, node)));
        }
    }
    fn append_tiles(&self, snapshot: &gtk::Snapshot, kx: f64, ky: f64) {
        let columns = self.columns();
        let (tile_w, tile_h) = self.tile();
        for (index, tile) in self.tiles.iter().enumerate() {
            if !tile.drawn() {
                continue;
            }
            let x0 = ((index % columns) * tile_w) as f64;
            let y0 = ((index / columns) * tile_h) as f64;
            let x1 = (x0 + tile_w as f64).min(self.width as f64);
            let y1 = (y0 + tile_h as f64).min(self.height as f64);
            // Calculate shared edges identically to avoid seams.
            let (lx0, ly0, lx1, ly1) = (x0 / kx, y0 / ky, x1 / kx, y1 / ky);
            let place = rect_f32(lx0, ly0, lx1 - lx0, ly1 - ly0);
            if diag("tile-color") {
                snapshot.append_color(&gdk::RGBA::new(0.1, 0.1, 0.12, 1.), &place);
            } else if let Some(color) = &tile.color {
                snapshot.append_color(color, &place);
            } else if let Some(texture) = &tile.texture {
                snapshot.append_texture(texture, &place);
            }
        }
    }
}

struct Sprite {
    texture: Option<gdk::Texture>,
    /// Texture position relative to the anchor's base pixel.
    x: i32,
    y: i32,
    bytes: usize,
    used: u64,
}
/// Rasterize textures once and reuse them between frames.
#[derive(Default)]
pub(crate) struct SpriteCache {
    sprites: HashMap<u64, Sprite>,
    bytes: usize,
    frame: u64,
    created: usize,
}
impl SpriteCache {
    fn trim(&mut self) {
        if self.bytes <= SPRITE_BUDGET && self.sprites.len() <= SPRITE_ENTRIES {
            return;
        }
        // First evict entries unused for two seconds, then entries not used in the current frame.
        for horizon in [120, 0] {
            let frame = self.frame;
            self.sprites
                .retain(|_, s| frame.saturating_sub(s.used) <= horizon);
            self.bytes = self.sprites.values().map(|s| s.bytes).sum();
            if self.bytes <= SPRITE_BUDGET && self.sprites.len() <= SPRITE_ENTRIES {
                return;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Clip([f32; 4]);
impl Clip {
    fn rect(self) -> graphene::Rect {
        graphene::Rect::new(self.0[0], self.0[1], self.0[2], self.0[3])
    }
}
enum Paint {
    Texture(gdk::Texture, graphene::Rect),
    Rounded(gsk::RoundedRect, gdk::RGBA),
}
struct Op {
    clip: Clip,
    inner: Option<Clip>,
    paint: Paint,
}

/// Frame recorder installed during State::draw. Scrolling elements emit GSK nodes instead of
/// drawing in Cairo. Switch to the upper layer when keyboard rendering begins.
pub(crate) struct Recorder {
    kx: f64,
    ky: f64,
    over: Option<cairo::Context>,
    over_started: bool,
    ops: Vec<Op>,
    cache: SpriteCache,
}
thread_local! {
    static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
    static PROFILE: RefCell<Profile> = RefCell::new(Profile::default());
}
/// Temporarily detach the active recorder for a drawing section; restore it afterwards.
pub(crate) fn take() -> Option<Recorder> {
    RECORDER.with_borrow_mut(Option::take)
}
pub(crate) fn restore(recorder: Option<Recorder>) {
    if recorder.is_some() {
        RECORDER.with_borrow_mut(|slot| *slot = recorder);
    }
}
/// Draw the keyboard, progress bar, HUD and dialogs in the upper layer using ctx's transform and
/// clip. Outside native presentation, continue drawing with ctx.
pub(crate) fn begin_over(ctx: &cairo::Context) -> Option<cairo::Context> {
    RECORDER.with_borrow_mut(|slot| {
        let recorder = slot.as_mut()?;
        let over = recorder.over.clone()?;
        over.reset_clip();
        over.identity_matrix();
        // Apply the scene clip in physical pixels, then restore the transform.
        ctx.save().ok()?;
        ctx.identity_matrix();
        let device = ctx.copy_clip_rectangle_list();
        ctx.restore().ok()?;
        for r in device.ok()?.iter() {
            over.rectangle(r.x(), r.y(), r.width(), r.height());
        }
        over.clip();
        over.set_matrix(ctx.matrix());
        recorder.over_started = true;
        Some(over)
    })
}
/// Upper-layer context if the layer switch has occurred.
pub(crate) fn overlay_context() -> Option<cairo::Context> {
    RECORDER.with_borrow(|slot| {
        slot.as_ref()
            .filter(|r| r.over_started)
            .and_then(|r| r.over.clone())
    })
}

thread_local! {
    /// True while building a layered frame, excluding direct Cairo captures and legacy rendering.
    static LAYERED_FRAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Retain the source image so its address cannot be reused while the cached copy exists.
    #[allow(clippy::type_complexity)]
    static BLITS: RefCell<HashMap<u64, (cairo::ImageSurface, Option<cairo::ImageSurface>)>> =
        RefCell::new(HashMap::new());
}
const BLIT_ENTRIES: usize = 1024;
/// Rasterize an expensive static Cairo image at its exact subpixel phase, then copy without
/// resampling under the current clip. This matches direct coverage and OVER blending to 8-bit
/// rounding. False requests the direct path.
pub(crate) fn cached_blit(
    ctx: &cairo::Context,
    source: &cairo::ImageSurface,
    key: impl Hash,
    bounds: (f64, f64, f64, f64),
    paint: impl FnOnce(&cairo::Context),
) -> bool {
    if !LAYERED_FRAME.get() {
        return false;
    }
    let m = ctx.matrix();
    if m.xy() != 0. || m.yx() != 0. || m.xx() <= 0. || m.yy() <= 0. {
        return false;
    }
    let dx = m.xx() * bounds.0 + m.x0();
    let dy = m.yy() * bounds.1 + m.y0();
    if !dx.is_finite() || !dy.is_finite() {
        return false;
    }
    let (bx, by) = (dx.floor(), dy.floor());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    (source.to_raw_none() as usize).hash(&mut hasher);
    [bounds.2, bounds.3, m.xx(), m.yy(), dx - bx, dy - by]
        .map(f64::to_bits)
        .hash(&mut hasher);
    let id = hasher.finish();
    BLITS.with_borrow_mut(|cache| {
        if !cache.contains_key(&id) {
            if cache.len() >= BLIT_ENTRIES {
                cache.clear();
            }
            let w = (m.xx() * bounds.2 + (dx - bx)).ceil() as i32 + 2;
            let h = (m.yy() * bounds.3 + (dy - by)).ceil() as i32 + 2;
            if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > 4 << 20 {
                return false;
            }
            let made = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h)
                .ok()
                .and_then(|surface| {
                    let c = cairo::Context::new(&surface).ok()?;
                    // Copy pixel (0,0) corresponds to physical pixel (bx-1, by-1).
                    c.set_matrix(cairo::Matrix::new(
                        m.xx(),
                        0.,
                        0.,
                        m.yy(),
                        m.x0() - bx + 1.,
                        m.y0() - by + 1.,
                    ));
                    paint(&c);
                    drop(c);
                    surface.flush();
                    Some(surface)
                });
            cache.insert(id, (source.clone(), made));
        }
        let Some((_, Some(surface))) = cache.get(&id) else {
            return false;
        };
        let _ = ctx.save();
        ctx.identity_matrix();
        let _ = ctx.set_source_surface(surface, bx - 1., by - 1.);
        let _ = ctx.paint();
        let _ = ctx.restore();
        true
    })
}

fn color_bits(color: Color) -> [u64; 4] {
    [color.r, color.g, color.b, color.a].map(f64::to_bits)
}
fn rgba(color: Color) -> gdk::RGBA {
    gdk::RGBA::new(
        color.r as f32,
        color.g as f32,
        color.b as f32,
        color.a as f32,
    )
}

impl Recorder {
    /// Axis-aligned user-to-device transform; None when rotated, requiring the Cairo fallback.
    fn axis(ctx: &cairo::Context) -> Option<cairo::Matrix> {
        let m = ctx.matrix();
        (m.xy() == 0. && m.yx() == 0. && m.xx() > 0. && m.yy() > 0.).then_some(m)
    }
    fn logical(&self, x0: f64, y0: f64, x1: f64, y1: f64) -> Clip {
        let (a, b, c, d) = (x0 / self.kx, y0 / self.ky, x1 / self.kx, y1 / self.ky);
        Clip([a as f32, b as f32, (c - a) as f32, (d - b) as f32])
    }
    fn current_clip(&self, ctx: &cairo::Context, m: &cairo::Matrix) -> Option<Clip> {
        let (x0, y0, x1, y1) = ctx.clip_extents().ok()?;
        let (dx0, dy0) = (m.xx() * x0 + m.x0(), m.yy() * y0 + m.y0());
        let (dx1, dy1) = (m.xx() * x1 + m.x0(), m.yy() * y1 + m.y0());
        (dx1 > dx0 && dy1 > dy0).then(|| self.logical(dx0, dy0, dx1, dy1))
    }
    fn user_clip(&self, m: &cairo::Matrix, x: f64, y: f64, w: f64, h: f64) -> Clip {
        self.logical(
            m.xx() * x + m.x0(),
            m.yy() * y + m.y0(),
            m.xx() * (x + w) + m.x0(),
            m.yy() * (y + h) + m.y0(),
        )
    }
    /// Cache a Cairo texture at a user-space anchor with a phase quantized to one eighth of a
    /// pixel. The user-space bounds must contain all painted pixels.
    #[allow(clippy::too_many_arguments)]
    fn sprite(
        &mut self,
        ctx: &cairo::Context,
        key: impl Hash,
        anchor: (f64, f64),
        bounds: (f64, f64, f64, f64),
        inner: Option<(f64, f64, f64, f64)>,
        paint: impl FnOnce(&cairo::Context),
    ) -> bool {
        let Some(m) = Self::axis(ctx) else {
            return false;
        };
        let Some(clip) = self.current_clip(ctx, &m) else {
            return true;
        };
        let ax = m.xx() * anchor.0 + m.x0();
        let ay = m.yy() * anchor.1 + m.y0();
        if !ax.is_finite() || !ay.is_finite() {
            return true;
        }
        let quantize = |v: f64| {
            let base = v.floor();
            let phase = ((v - base) * PHASES).round() / PHASES;
            if phase >= 1. {
                (base + 1., 0.)
            } else {
                (base, phase)
            }
        };
        let (bx, fx) = quantize(ax);
        let (by, fy) = quantize(ay);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut hasher);
        [m.xx(), m.yy(), fx, fy].map(f64::to_bits).hash(&mut hasher);
        let id = hasher.finish();
        let frame = self.cache.frame;
        if !self.cache.sprites.contains_key(&id) {
            // Local coordinates place the anchor exactly at (fx, fy).
            let (tx, ty) = (fx - m.xx() * anchor.0, fy - m.yy() * anchor.1);
            let lx0 = (m.xx() * bounds.0 + tx).floor() as i32 - 1;
            let ly0 = (m.yy() * bounds.1 + ty).floor() as i32 - 1;
            let lx1 = (m.xx() * (bounds.0 + bounds.2) + tx).ceil() as i32 + 1;
            let ly1 = (m.yy() * (bounds.1 + bounds.3) + ty).ceil() as i32 + 1;
            let (w, h) = (lx1 - lx0, ly1 - ly0);
            if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > 4 << 20 {
                return false;
            }
            let sprite = rasterize(w, h, |c| {
                c.set_matrix(cairo::Matrix::new(
                    m.xx(),
                    0.,
                    0.,
                    m.yy(),
                    tx - f64::from(lx0),
                    ty - f64::from(ly0),
                ));
                paint(c);
            })
            .map_or(
                Sprite {
                    texture: None,
                    x: 0,
                    y: 0,
                    bytes: 0,
                    used: frame,
                },
                |(texture, x, y)| Sprite {
                    bytes: (texture.width() * texture.height() * 4) as usize,
                    texture: Some(texture),
                    x: x + lx0,
                    y: y + ly0,
                    used: frame,
                },
            );
            self.cache.bytes += sprite.bytes;
            self.cache.created += 1;
            self.cache.sprites.insert(id, sprite);
        }
        let Some(sprite) = self.cache.sprites.get_mut(&id) else {
            return true;
        };
        sprite.used = frame;
        let Some(texture) = sprite.texture.clone() else {
            return true;
        };
        let x0 = bx + f64::from(sprite.x);
        let y0 = by + f64::from(sprite.y);
        let x1 = x0 + f64::from(texture.width());
        let y1 = y0 + f64::from(texture.height());
        let place = self.logical(x0, y0, x1, y1).rect();
        let inner = inner.map(|(x, y, w, h)| self.user_clip(&m, x, y, w, h));
        self.ops.push(Op {
            clip,
            inner,
            paint: Paint::Texture(texture, place),
        });
        true
    }
    /// Render rect() using a cached Cairo-antialiased texture.
    pub(crate) fn rect(
        &mut self,
        ctx: &cairo::Context,
        (x, y, w, h): (f64, f64, f64, f64),
        color: Color,
    ) -> bool {
        if w <= 0. || h <= 0. {
            return true;
        }
        let key = ("rect", [w, h].map(f64::to_bits), color_bits(color));
        self.sprite(ctx, key, (x, y), (x, y, w, h), None, |c| {
            crate::rect(c, x, y, w, h, color)
        })
    }
    /// Rasterize label() once per text, size and phase.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn label(
        &mut self,
        ctx: &cairo::Context,
        text: &str,
        x: f64,
        y: f64,
        size: f64,
        color: Color,
        center: bool,
        bold: bool,
    ) -> bool {
        let chars = text.chars().count() as f64;
        let width = (chars + 2.) * size * 1.6 + 8.;
        let left = if center { x - width / 2. } else { x - size };
        let key = (
            "label",
            text,
            size.to_bits(),
            color_bits(color),
            center,
            bold,
        );
        self.sprite(
            ctx,
            key,
            (x, y),
            (left, y - size * 2., width + size, size * 4.),
            None,
            |c| crate::label(c, text, x, y, size, color, center, bold),
        )
    }
    /// Note-name outlines match paint_falling_note_name, with the note bar clipped by a GSK node.
    pub(crate) fn note_name(
        &mut self,
        ctx: &cairo::Context,
        name: &str,
        fit: crate::FallingNameFit,
    ) -> bool {
        let anchor = ((fit.x0 + fit.x1) / 2., fit.y1);
        let size = fit.size;
        let width = (name.chars().count() as f64 + 2.) * size * 1.6 + 8.;
        let key = ("note-name", name, size.to_bits());
        self.sprite(
            ctx,
            key,
            anchor,
            (
                anchor.0 - width / 2.,
                anchor.1 - size * 3.,
                width,
                size * 4.,
            ),
            Some((fit.x0, fit.y0, fit.x1 - fit.x0, fit.y1 - fit.y0)),
            |c| crate::paint_falling_note_name_glyphs(c, name, fit),
        )
    }
    /// Rounded fallback note or ascending bar: a GSK rounded clip and solid color, without a
    /// texture.
    pub(crate) fn rounded(
        &mut self,
        ctx: &cairo::Context,
        (x, y, w, h): (f64, f64, f64, f64),
        radius: f64,
        color: Color,
    ) -> bool {
        if w <= 0. || h <= 0. {
            return true;
        }
        let Some(m) = Self::axis(ctx) else {
            return false;
        };
        let Some(clip) = self.current_clip(ctx, &m) else {
            return true;
        };
        let r = radius.min(w / 2.).min(h / 2.).max(0.);
        let bounds = self.user_clip(&m, x, y, w, h).rect();
        let corner =
            graphene::Size::new((r * m.xx() / self.kx) as f32, (r * m.yy() / self.ky) as f32);
        self.ops.push(Op {
            clip,
            inner: None,
            paint: Paint::Rounded(
                gsk::RoundedRect::new(bounds, corner, corner, corner, corner),
                rgba(color),
            ),
        });
        true
    }
    /// Render a textured note bar in three cropped nodes. Cache the tinted texture after
    /// GOOD-filter scaling for each width, color and horizontal phase; GSK handles translation and
    /// stretching.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn note(
        &mut self,
        ctx: &cairo::Context,
        sprite: &cairo::ImageSurface,
        tints: &mut note_sprite::TintCache,
        note: NoteRect,
        top_cut: bool,
        bottom_cut: bool,
        color: Color,
    ) -> bool {
        if note.w <= 0.
            || note.h <= 0.
            || !note.x.is_finite()
            || !note.y.is_finite()
            || !note.w.is_finite()
            || !note.h.is_finite()
        {
            return true;
        }
        let Some(m) = Self::axis(ctx) else {
            return false;
        };
        let Some(clip) = self.current_clip(ctx, &m) else {
            return true;
        };
        let atlas = 128.;
        let dev_x = m.xx() * note.x + m.x0();
        let dev_w = m.xx() * note.w;
        // Full source texture height after scaling to the note width.
        let dev_h = m.yy() * note.w;
        if dev_w < 0.01 || dev_h < 0.01 || dev_w > 4096. || dev_h > 4096. {
            return false;
        }
        let base = dev_x.floor();
        let mut phase = ((dev_x - base) * PHASES).round() / PHASES;
        let mut base_x = base;
        if phase >= 1. {
            base_x += 1.;
            phase = 0.;
        }
        let key = (
            "note",
            sprite.width(),
            color_bits(color),
            [dev_w, dev_h, phase].map(f64::to_bits),
        );
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut hasher);
        let id = hasher.finish();
        let frame = self.cache.frame;
        if !self.cache.sprites.contains_key(&id) {
            let Some(tinted) = tints.tinted(sprite, color) else {
                return true;
            };
            let source_scale = f64::from(tinted.width()) / atlas;
            let w = (phase + dev_w).ceil().max(1.) as usize;
            let h = dev_h.ceil().max(1.) as usize;
            let made = rasterize_full(w, h, |c| {
                c.translate(phase, 0.);
                c.scale(
                    dev_w / (atlas * source_scale),
                    dev_h / (atlas * source_scale),
                );
                let _ = c.set_source_surface(tinted, 0., 0.);
                let _ = c.paint();
            });
            let sprite = Sprite {
                bytes: w * h * 4,
                texture: made,
                x: 0,
                y: 0,
                used: frame,
            };
            self.cache.bytes += sprite.bytes;
            self.cache.created += 1;
            self.cache.sprites.insert(id, sprite);
        }
        let Some(cached) = self.cache.sprites.get_mut(&id) else {
            return true;
        };
        cached.used = frame;
        let Some(texture) = cached.texture.clone() else {
            return true;
        };
        let tex_w = f64::from(texture.width());
        let tex_h = f64::from(texture.height());
        let patches = note_sprite::patches_with_caps(note, top_cut, bottom_cut);
        for row in 0..3 {
            let [_, sy, _, sh] = patches[row * 3].src;
            let [_, dy, _, dh] = patches[row * 3].dst;
            if dh <= 0. || sh <= 0. {
                continue;
            }
            let row_y = m.yy() * dy + m.y0();
            let row_h = m.yy() * dh;
            // Texture row j corresponds to atlas coordinate j*128/dev_h. sy and sy+sh are the row's
            // upper and lower boundaries.
            let stretch = row_h / sh;
            let top = row_y - sy * stretch;
            let height = tex_h * atlas / dev_h * stretch;
            let place = self
                .logical(base_x, top, base_x + tex_w, top + height)
                .rect();
            let inner = self.logical(dev_x, row_y, dev_x + dev_w, row_y + row_h);
            self.ops.push(Op {
                clip,
                inner: Some(inner),
                paint: Paint::Texture(texture.clone(), place),
            });
        }
        true
    }
}

/// Rasterize paint into a transparent surface and crop to its painted bounds.
fn rasterize(
    w: i32,
    h: i32,
    paint: impl FnOnce(&cairo::Context),
) -> Option<(gdk::Texture, i32, i32)> {
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
    {
        let c = cairo::Context::new(&surface).ok()?;
        paint(&c);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?;
    let (w, h) = (w as usize, h as usize);
    let alpha = |x: usize, y: usize| data[y * stride + x * 4..][..4] != [0; 4];
    let rows: Vec<usize> = (0..h).filter(|&y| (0..w).any(|x| alpha(x, y))).collect();
    let (&top, &bottom) = (rows.first()?, rows.last()?);
    let left = (0..w).find(|&x| (top..=bottom).any(|y| alpha(x, y)))?;
    let right = (0..w)
        .rev()
        .find(|&x| (top..=bottom).any(|y| alpha(x, y)))?;
    let (cw, ch) = (right - left + 1, bottom - top + 1);
    let mut owned = Vec::with_capacity(cw * ch * 4);
    for y in top..=bottom {
        owned.extend_from_slice(&data[y * stride + left * 4..][..cw * 4]);
    }
    let bytes = glib::Bytes::from_owned(owned);
    Some((texture_from(&bytes, cw, ch), left as i32, top as i32))
}
/// Rasterize without cropping because note placement depends on its geometry.
fn rasterize_full(w: usize, h: usize, paint: impl FnOnce(&cairo::Context)) -> Option<gdk::Texture> {
    let mut surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).ok()?;
    {
        let c = cairo::Context::new(&surface).ok()?;
        paint(&c);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?;
    let mut owned = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        owned.extend_from_slice(&data[y * stride..][..w * 4]);
    }
    let bytes = glib::Bytes::from_owned(owned);
    Some(texture_from(&bytes, w, h))
}

/// OSYN_PRESENT_DIAG selects comma-separated diagnostic flags: no-ops, no-inner-clip, no-under and
/// no-over. Disabled during normal operation.
fn diag(flag: &str) -> bool {
    static FLAGS: OnceLock<Vec<String>> = OnceLock::new();
    FLAGS
        .get_or_init(|| {
            std::env::var("OSYN_PRESENT_DIAG")
                .map(|v| v.split(',').map(str::to_owned).collect())
                .unwrap_or_default()
        })
        .iter()
        .any(|f| f == flag)
}
fn append_ops(snapshot: &gtk::Snapshot, ops: &[Op]) {
    if diag("no-ops") {
        return;
    }
    let inner_clips = !diag("no-inner-clip");
    let outer_clips = !diag("no-clip");
    let flat = diag("flat");
    let mut open: Option<[f32; 4]> = None;
    for op in ops {
        if outer_clips && open != Some(op.clip.0) {
            if open.is_some() {
                snapshot.pop();
            }
            snapshot.push_clip(&op.clip.rect());
            open = Some(op.clip.0);
        }
        let inner = op.inner.filter(|_| inner_clips);
        if let Some(inner) = inner {
            snapshot.push_clip(&inner.rect());
        }
        match &op.paint {
            Paint::Texture(_, place) if flat => {
                let r = inner.map_or(*place, |c| c.rect());
                snapshot.append_color(&gdk::RGBA::new(0.2, 0.5, 0.9, 1.), &r);
            }
            Paint::Texture(texture, place) => snapshot.append_texture(texture, place),
            Paint::Rounded(shape, color) => {
                snapshot.push_rounded_clip(shape);
                snapshot.append_color(color, shape.bounds());
                snapshot.pop();
            }
        }
        if inner.is_some() {
            snapshot.pop();
        }
    }
    if open.is_some() {
        snapshot.pop();
    }
}

#[derive(Default, Clone, Copy)]
struct FrameStats {
    tiles_uploaded: usize,
    tiles_drawn: usize,
    uploaded_bytes: usize,
}
/// Sliding window of the last 240 presented frames.
#[derive(Default)]
struct Profile {
    mode: Option<Mode>,
    intervals: VecDeque<f64>,
    work: VecDeque<f64>,
    uploads: VecDeque<f64>,
    tiles: VecDeque<f64>,
    tile_nodes: VecDeque<f64>,
    nodes: VecDeque<f64>,
    last: Option<Instant>,
    sprites: usize,
    sprite_bytes: usize,
    sprites_created: usize,
}
fn push(window: &mut VecDeque<f64>, value: f64) {
    if window.len() == 240 {
        window.pop_front();
    }
    window.push_back(value);
}
fn summary(window: &VecDeque<f64>) -> serde_json::Value {
    let mut v: Vec<f64> = window.iter().copied().collect();
    if v.is_empty() {
        return serde_json::json!({"samples": 0});
    }
    v.sort_by(f64::total_cmp);
    let at = |p: usize| v[((v.len() * p).div_ceil(100)).clamp(1, v.len()) - 1];
    serde_json::json!({
        "samples": v.len(),
        "mean": v.iter().sum::<f64>() / v.len() as f64,
        "p50": at(50),
        "p95": at(95),
        "p99": at(99),
        "max": v[v.len() - 1],
    })
}
/// MCP present_profile reports frame intervals and presentation CPU time measured in snapshot.
pub(crate) fn report() -> serde_json::Value {
    PROFILE.with_borrow(|p| {
        serde_json::json!({
            "mode": p.mode.unwrap_or_else(mode).name(),
            "frame_interval_ms": summary(&p.intervals),
            "present_cpu_ms": summary(&p.work),
            "uploaded_kib_per_frame": summary(&p.uploads),
            "tiles_per_frame": summary(&p.tiles),
            "tile_nodes_per_frame": summary(&p.tile_nodes),
            "native_nodes_per_frame": summary(&p.nodes),
            "sprite_cache": {"entries": p.sprites, "bytes": p.sprite_bytes, "created_total": p.sprites_created},
        })
    })
}
fn record(
    mode: Mode,
    work: Duration,
    stats: FrameStats,
    nodes: usize,
    cache: Option<&SpriteCache>,
) {
    PROFILE.with_borrow_mut(|p| {
        let now = Instant::now();
        if p.mode != Some(mode) {
            *p = Profile {
                mode: Some(mode),
                ..Profile::default()
            };
        }
        if let Some(last) = p.last.replace(now) {
            let gap = now.duration_since(last).as_secs_f64() * 1000.;
            // A pause of more than one second is not a slow frame.
            if gap < 1000. {
                push(&mut p.intervals, gap);
            }
        }
        push(&mut p.work, work.as_secs_f64() * 1000.);
        push(&mut p.uploads, stats.uploaded_bytes as f64 / 1024.);
        push(&mut p.tiles, stats.tiles_uploaded as f64);
        push(&mut p.tile_nodes, stats.tiles_drawn as f64);
        push(&mut p.nodes, nodes as f64);
        if let Some(cache) = cache {
            p.sprites = cache.sprites.len();
            p.sprite_bytes = cache.bytes;
            p.sprites_created = cache.created;
        }
    });
}
/// Record frame intervals and uploaded bytes for the legacy path as well.
pub(crate) fn record_legacy(work: Duration, pw: i32, ph: i32) {
    record(
        Mode::Legacy,
        work,
        FrameStats {
            tiles_uploaded: 1,
            tiles_drawn: 1,
            uploaded_bytes: (pw.max(0) as usize) * (ph.max(0) as usize) * 4,
        },
        0,
        None,
    );
}

/// Persistent presentation widget state.
pub(crate) struct Presenter {
    under: TileLayer,
    over: TileLayer,
    cache: SpriteCache,
}
impl Default for Presenter {
    fn default() -> Self {
        Self {
            under: TileLayer {
                under: true,
                ..TileLayer::default()
            },
            over: TileLayer::default(),
            cache: SpriteCache::default(),
        }
    }
}
/// Constructed frame to insert above the optional Vulkan frame.
pub(crate) struct Frame<'a> {
    presenter: &'a Presenter,
    ops: Vec<Op>,
    over: bool,
    kx: f64,
    ky: f64,
}
impl Frame<'_> {
    pub(crate) fn append(&self, snapshot: &gtk::Snapshot) {
        if !diag("no-under") {
            self.presenter.under.append(snapshot, self.kx, self.ky);
        }
        // Scrolling content uses one container separate from the Cairo layers.
        let notes = gtk::Snapshot::new();
        append_ops(&notes, &self.ops);
        if let Some(node) = notes.to_node() {
            snapshot.append_node(&node);
        }
        if self.over && !diag("no-over") {
            self.presenter.over.append(snapshot, self.kx, self.ky);
        }
    }
}
impl Presenter {
    /// Draw the scene into layers and update modified tiles; return None if surface creation fails.
    pub(crate) fn build(
        &mut self,
        state: &std::rc::Rc<std::cell::RefCell<crate::State>>,
        width: i32,
        height: i32,
        scale: f64,
        mode: Mode,
    ) -> Option<Frame<'_>> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let started = Instant::now();
        let pw = (f64::from(width) * scale).round().max(1.) as i32;
        let ph = (f64::from(height) * scale).round().max(1.) as i32;
        if i64::from(pw) * i64::from(ph) > 16_777_216 {
            return None;
        }
        let kx = f64::from(pw) / f64::from(width);
        let ky = f64::from(ph) / f64::from(height);
        let (upw, uph) = (pw as usize, ph as usize);
        let under = self.under.begin(upw, uph, kx, ky)?;
        let native = mode == Mode::Native && state.borrow().screen == crate::Screen::Play;
        LAYERED_FRAME.set(true);
        if native {
            let over = self.over.begin(upw, uph, kx, ky);
            self.cache.frame += 1;
            RECORDER.with_borrow_mut(|slot| {
                *slot = Some(Recorder {
                    kx,
                    ky,
                    over,
                    over_started: false,
                    ops: Vec::new(),
                    cache: std::mem::take(&mut self.cache),
                });
            });
        }
        {
            let mut app = state.borrow_mut();
            app.render_cache.display_scale = scale;
            app.render_cache.note_device_scale = if scale > 2.1 {
                4
            } else if scale > 1.1 {
                2
            } else {
                1
            };
            app.draw(&under, width, height);
        }
        LAYERED_FRAME.set(false);
        drop(under);
        let (ops, over_used) = match RECORDER.with_borrow_mut(Option::take) {
            Some(recorder) => {
                self.cache = recorder.cache;
                self.cache.trim();
                (recorder.ops, recorder.over_started)
            }
            None => (Vec::new(), false),
        };
        let mut stats = FrameStats::default();
        self.under.commit(&mut stats);
        if over_used {
            self.over.commit(&mut stats);
        } else {
            self.over.reset();
        }
        record(mode, started.elapsed(), stats, ops.len(), Some(&self.cache));
        Some(Frame {
            presenter: self,
            ops,
            over: over_used,
            kx,
            ky,
        })
    }
}

/// Compare the legacy Cairo frame and layered presentation pixel by pixel using the widget's real
/// GSK renderer. Pause playback because the two draws occur consecutively.
pub(crate) fn parity(
    state: &std::rc::Rc<std::cell::RefCell<crate::State>>,
    widget: &gtk::DrawingArea,
    prefix: Option<&str>,
) -> Result<serde_json::Value, String> {
    let renderer = widget
        .native()
        .and_then(|n| n.renderer())
        .ok_or("aucun moteur GSK réalisé")?;
    let (width, height) = (widget.width(), widget.height());
    let scale = crate::cinema::presentation::surface_scale(widget);
    let legacy = crate::cinema::presentation::raster_overlay(state, width, height, scale)
        .ok_or("ancien chemin indisponible")?;
    let (pw, ph) = (legacy.width(), legacy.height());
    let mut presenter = Presenter::default();
    let node = {
        let frame = presenter
            .build(state, width, height, scale, Mode::Native)
            .ok_or("présentation en couches indisponible")?;
        let snapshot = gtk::Snapshot::new();
        frame.append(&snapshot);
        let nodes = frame.ops.len();
        (snapshot.to_node(), nodes)
    };
    let (node, nodes) = node;
    let node = node.ok_or("image vide")?;
    let scaled = gsk::TransformNode::new(
        &node,
        &gsk::Transform::new().scale(pw as f32 / width as f32, ph as f32 / height as f32),
    );
    let rendered = renderer.render_texture(&scaled, Some(&rect_f32(0., 0., pw.into(), ph.into())));
    let (w, h) = (pw as usize, ph as usize);
    let mut a = vec![0u8; w * h * 4];
    let mut b = vec![0u8; w * h * 4];
    legacy.download(&mut a, w * 4);
    rendered.download(&mut b, w * 4);
    let mut max = 0u8;
    let mut sum = 0u64;
    let mut over = [0usize; 3];
    let mut bbox = [usize::MAX, usize::MAX, 0, 0];
    for (i, (pa, pb)) in a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .enumerate()
    {
        let d = pa
            .iter()
            .zip(pb)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        max = max.max(d);
        sum += u64::from(d);
        for (slot, limit) in over.iter_mut().zip([8u8, 32, 64]) {
            if d > limit {
                *slot += 1;
            }
        }
        if d > 32 {
            let (x, y) = (i % w, i / w);
            bbox = [
                bbox[0].min(x),
                bbox[1].min(y),
                bbox[2].max(x),
                bbox[3].max(y),
            ];
        }
    }
    let mut written = Vec::new();
    if let Some(prefix) = prefix {
        let legacy: gdk::Texture = legacy.upcast();
        for (suffix, texture) in [("legacy", &legacy), ("layered", &rendered)] {
            let path = format!("{prefix}-{suffix}.png");
            texture.save_to_png(&path).map_err(|e| e.to_string())?;
            written.push(path);
        }
    }
    let pixels = (w * h) as f64;
    Ok(serde_json::json!({
        "renderer": renderer.type_().name(),
        "size": [pw, ph],
        "logical": [width, height],
        "native_nodes": nodes,
        "max_channel_diff": max,
        "mean_channel_diff": sum as f64 / pixels,
        "pixels_over_8": over[0],
        "pixels_over_32": over[1],
        "pixels_over_64": over[2],
        "ratio_over_32": over[1] as f64 / pixels,
        "bbox_over_32": (over[1] > 0).then_some(bbox),
        "files": written,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn env_mode_parsing_keeps_an_exact_legacy_fallback() {
        assert_eq!(Mode::parse(None), Mode::Native);
        assert_eq!(Mode::parse(Some("legacy")), Mode::Legacy);
        assert_eq!(Mode::parse(Some(" ancien ")), Mode::Legacy);
        assert_eq!(Mode::parse(Some("tiles")), Mode::Tiles);
        assert_eq!(Mode::parse(Some("native")), Mode::Native);
    }
    #[test]
    fn profile_percentiles_are_ordered() {
        let mut w = VecDeque::new();
        for i in 1..=100 {
            push(&mut w, f64::from(i));
        }
        let s = summary(&w);
        assert_eq!(s["p50"], 50.);
        assert_eq!(s["p95"], 95.);
        assert_eq!(s["p99"], 99.);
        assert_eq!(s["max"], 100.);
    }
}

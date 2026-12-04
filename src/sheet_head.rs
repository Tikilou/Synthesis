// SPDX-License-Identifier: AGPL-3.0-only
//! Notehead raster variants. Indices 47/50 use the right column, 48/51
//! the left column, and 49/52 the complete head. Collision shifts may swap
//! sides. These are raster variants, not codepoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Variant {
    Whole = 15,
    HalfRight = 47,
    HalfLeft = 48,
    HalfPlain = 49,
    FullRight = 50,
    FullLeft = 51,
    FullPlain = 52,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}
impl Variant {
    pub fn for_head(symbol: char, stem: bool, up: bool) -> Self {
        match (symbol, stem, up) {
            ('\u{e0a2}', _, _) => Self::Whole,
            ('\u{e0a3}', true, true) => Self::HalfRight,
            ('\u{e0a3}', true, false) => Self::HalfLeft,
            ('\u{e0a3}', false, _) => Self::HalfPlain,
            (_, true, true) => Self::FullRight,
            (_, true, false) => Self::FullLeft,
            (_, false, _) => Self::FullPlain,
        }
    }
    pub fn shifted(self) -> Self {
        match self {
            Self::HalfRight => Self::HalfLeft,
            Self::HalfLeft => Self::HalfRight,
            Self::FullRight => Self::FullLeft,
            Self::FullLeft => Self::FullRight,
            other => other,
        }
    }
    pub fn edge(self) -> Option<Edge> {
        match self {
            Self::HalfRight | Self::FullRight => Some(Edge::Right),
            Self::HalfLeft | Self::FullLeft => Some(Edge::Left),
            _ => None,
        }
    }
    pub fn attachment_origin(self, x: i32, width: i32, up: bool) -> i32 {
        if matches!(
            (self.edge(), up),
            (Some(Edge::Left), true) | (Some(Edge::Right), false)
        ) {
            x - width
        } else {
            x
        }
    }
    /// Cairo equivalent visible edge, matching the shifted head and
    /// the shared shaft. The native tail bitmap can differ subpixel-wise.
    pub fn visible_edge(self, x: i32, width: i32) -> Option<i32> {
        Some(match self.edge()? {
            Edge::Left => x,
            Edge::Right => x + width - 60,
        })
    }
}

use gtk4::cairo::{Context, ImageSurface};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

impl Variant {
    fn symbol(self) -> char {
        match self {
            Self::Whole => '\u{e0a2}',
            Self::HalfRight | Self::HalfLeft | Self::HalfPlain => '\u{e0a3}',
            Self::FullRight | Self::FullLeft | Self::FullPlain => '\u{e0a4}',
        }
    }
}

/// Separate a whole edge column of each specialized notehead, retaining
/// its alpha coverage including zeros. Compose that column into the visible
/// head, independently of stem-tail rasterization.
fn split_edge(alpha: &[u8], width: usize, height: usize, edge: Edge) -> (Vec<u8>, Vec<u8>) {
    debug_assert!(width > 0 && alpha.len() == width * height);
    let mut body = alpha.to_vec();
    let mut tail = vec![0; alpha.len()];
    let col = match edge {
        Edge::Left => 0,
        Edge::Right => width - 1,
    };
    for y in 0..height {
        let i = y * width + col;
        tail[i] = body[i];
        body[i] = 0;
    }
    (body, tail)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Tail {
    x: i32,
    y: i32,
    solid: usize,
    alpha: Vec<u8>,
    residual: u8,
}
impl Tail {
    fn extract(g: &crate::sheet_font::Glyph, side: Edge) -> Self {
        let (w, h) = (g.width as usize, g.height as usize);
        let col = if side == Edge::Right { w - 1 } else { 0 };
        let mut t = Self {
            x: col as i32,
            y: 0,
            solid: 0,
            alpha: vec![0],
            residual: 0,
        };
        let mut row = |y: usize| {
            let v = g.pixels[y * w + col];
            let last = t.alpha.last_mut().expect("nonempty");
            if *last < v {
                *last = v;
                t.y = y as i32;
            } else if v != 0 && v < *last {
                t.alpha.push(v);
            }
        };
        match side {
            Edge::Right => {
                for y in 0..h {
                    row(y);
                }
            }
            Edge::Left => {
                for y in (1..h).rev() {
                    row(y);
                }
            }
        }
        t
    }
    fn average(a: &Self, b: &Self) -> Option<Self> {
        if a.x != b.x || a.solid != b.solid || a.alpha.is_empty() || b.alpha.is_empty() {
            return None;
        }
        let alpha = (0..a.alpha.len().max(b.alpha.len()))
            .map(|i| {
                ((u16::from(*a.alpha.get(i).unwrap_or(&0))
                    + u16::from(*b.alpha.get(i).unwrap_or(&0)))
                    / 2) as u8
            })
            .collect();
        Some(Self {
            x: a.x,
            y: a.y.max(b.y),
            solid: a.solid,
            alpha,
            residual: ((u16::from(a.residual) + u16::from(b.residual)) / 2) as u8,
        })
    }
    fn finish(mut self, em: u32, g: &crate::sheet_font::Glyph, up: bool) -> Self {
        let n = (i64::from(em) * 3 * 255 - i64::from(self.alpha[0]) * 100).max(0);
        let d = 25500;
        self.solid = (n / d) as usize;
        self.residual = ((n % d) * 255 / d) as u8;
        if up {
            self.x -= self.solid as i32 + 1;
        }
        self.y -= g.top;
        self
    }
    fn bitmap(&self, up: bool, span: i32) -> Option<(Vec<u8>, i32, i32, i32)> {
        let len = i32::try_from(self.alpha.len()).ok()?;
        let (top, bottom) = if up {
            (0, span + self.y + len)
        } else {
            (self.y - len + 1, span)
        };
        let h = bottom.checked_sub(top)?;
        let w = i32::try_from(self.solid + 2).ok()?;
        if h <= 0
            || h > 16384
            || w > 64
            || (self.alpha[0] == 0 && self.residual == 0 && self.solid == 0)
        {
            return None;
        }
        let mut a = vec![0; (w as usize).checked_mul(h as usize)?];
        for row in top..bottom {
            let line = &mut a[((row - top) * w) as usize..((row - top + 1) * w) as usize];
            if up {
                let i = (row - span - self.y).max(0) as usize;
                line[w as usize - 1] = *self.alpha.get(i)?;
                if i == 0 {
                    line[0] = self.residual;
                    line[1..w as usize - 1].fill(255);
                }
            } else {
                let i = (self.y - row).max(0) as usize;
                line[0] = *self.alpha.get(i)?;
                if i == 0 {
                    line[w as usize - 1] = self.residual;
                    line[1..w as usize - 1].fill(255);
                }
            }
        }
        Some((a, w, h, top))
    }
}
struct Tails {
    up: Tail,
    down: Tail,
}
thread_local! {
    static TAILS:RefCell<VecDeque<(u32,Rc<Tails>)>>=const{RefCell::new(VecDeque::new())};
}
fn tails(em: u32) -> Option<Rc<Tails>> {
    TAILS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(i) = cache.iter().position(|(e, _)| *e == em) {
            let item = cache.remove(i)?;
            let result = Rc::clone(&item.1);
            cache.push_back(item);
            return Some(result);
        }
        let a = crate::sheet_font::glyph('\u{e0a3}', em)?;
        let b = crate::sheet_font::glyph('\u{e0a4}', em)?;
        let combine = |side| Tail::average(&Tail::extract(&a, side), &Tail::extract(&b, side));
        let result = Rc::new(Tails {
            up: combine(Edge::Right)?.finish(em, &b, true),
            down: combine(Edge::Left)?.finish(em, &b, false),
        });
        if cache.len() >= 16 {
            cache.pop_front();
        }
        cache.push_back((em, Rc::clone(&result)));
        Some(result)
    })
}
pub(crate) fn paint_stem(ctx: &Context, origin: f64, top: f64, bottom: f64, up: bool) -> bool {
    let Some(em) = crate::sheet_font::raster_em(ctx).filter(|em| *em >= 8) else {
        return false;
    };
    let Some(t) = tails(em) else {
        return false;
    };
    let t = if up { &t.up } else { &t.down };
    let unit = 32. / f64::from(em);
    let span = ((bottom - top) / unit).round();
    if !span.is_finite() || !(0. ..=16384.).contains(&span) {
        return false;
    }
    let Some((alpha, w, h, y)) = t.bitmap(up, span as i32) else {
        return false;
    };
    let Some(s) = crate::sheet_font::surface(&alpha, w, h, em) else {
        return false;
    };
    crate::sheet_blit::paint_shaft(
        ctx,
        &s,
        origin + f64::from(t.x) * unit,
        top + f64::from(y) * unit,
    )
}
/// Native shaft/beam attachment inside the residual edge columns.
/// Keep the old logical visible edge if the raster is unsupported.
pub(crate) fn stem_edge(ctx: &Context, origin: f64, up: bool) -> Option<f64> {
    let em = crate::sheet_font::raster_em(ctx).filter(|em| *em >= 8)?;
    let t = tails(em)?;
    let t = if up { &t.up } else { &t.down };
    if t.alpha[0] == 0 && t.residual == 0 && t.solid == 0 {
        return None;
    }
    Some(origin + (f64::from(t.x) + (t.solid as f64 + 2.) * 0.5) * 32. / f64::from(em))
}

/// A beam endpoint carries the unshifted native head origin, the
/// projected stem tip and direction, not a Cairo shaft center.
#[derive(Clone, Copy)]
pub(crate) struct BeamEndpoint {
    pub origin: f64,
    pub tip: f64,
    pub up: bool,
}
pub(crate) fn paint_beam(ctx: &Context, a: BeamEndpoint, b: BeamEndpoint, count: u8) -> bool {
    fn render(ctx: &Context, a: BeamEndpoint, b: BeamEndpoint, count: u8) -> Option<bool> {
        let em = crate::sheet_font::raster_em(ctx).filter(|em| *em >= 16)? as i32;
        if !(1..=2).contains(&count) {
            return None;
        }
        let unit = 32. / f64::from(em);
        let snap = |x: f64| {
            let r = x.round();
            (x.is_finite()
                && (x - r).abs() < 1e-7
                && (i32::MIN as f64..=i32::MAX as f64).contains(&r))
            .then_some(r as i32)
        };
        let dy = snap((b.tip - a.tip) / unit)?;
        if dy.unsigned_abs() > em as u32 {
            return None;
        }
        let tails = tails(em as u32)?;
        let t1 = if a.up { &tails.up } else { &tails.down };
        let t2 = if b.up { &tails.up } else { &tails.down };
        if let Some(ok) = crate::sheet_blit::beam_raster(
            ctx,
            em,
            a.origin,
            a.tip,
            b.origin,
            b.tip,
            |w, h, ax, ay, bx, by, plot| {
                let x1 = ax.saturating_add(t1.x);
                let x2 = bx.saturating_add(t2.x).saturating_add(t2.solid as i32 + 1);
                let interior = x2.saturating_sub(x1).saturating_sub(1);
                // Bounds cap work, even if a malformed score supplies enormous
                // coordinates. Normal notation uses at most the raster width.
                if x1.abs_diff(x2) > 16384 || x1.unsigned_abs() > 32768 || x2.unsigned_abs() > 32768
                {
                    return;
                }
                let h_beam = em / 8;
                let half = em / 16;
                let step = 3 * em / 16;
                let dy = by - ay;
                for n in 0..i32::from(count) {
                    let y1 = ay - half + if a.up { n * step } else { -n * step };
                    let y2 = y1 + dy;
                    if interior > 0 && (0..h).contains(&y1) && (0..h).contains(&y2) {
                        if dy == 0 {
                            for y in y1..y1 + h_beam {
                                for x in (x1 + 1).max(0)..x2.min(w) {
                                    plot(x, y, 255, false);
                                }
                            }
                        } else {
                            let d = dy.abs();
                            let ramp_len = interior / d + 1;
                            let ramp = |i: i32| (256 * i / ramp_len).min(255) as u8;
                            let origin = x1 + 1;
                            let at = |k: i32| {
                                ((i64::from(origin) * i64::from(d)
                                    + i64::from(k) * i64::from(interior))
                                    / i64::from(d)) as i32
                                    - origin
                            };
                            for k in 0..d + h_beam {
                                let y = if dy > 0 { y1 + k } else { y1 + h_beam - 1 - k };
                                let l = at((k - h_beam).max(0));
                                let r = at(k);
                                let fill_from = l + if k >= h_beam { ramp_len } else { 0 };
                                for i in fill_from..r.min(interior) {
                                    plot(origin + i, y, 255, true);
                                }
                                for i in 0..ramp_len.min((interior - r).max(0)) {
                                    plot(origin + r + i, y, ramp(ramp_len - 1 - i), true);
                                }
                                if k >= h_beam {
                                    for i in 0..ramp_len.min((interior - l).max(0)) {
                                        plot(origin + l + i, y, ramp(i), true);
                                    }
                                }
                            }
                        }
                    }
                    if n == 0 {
                        for (x, y, up, t, left) in
                            [(x1, y1, a.up, t1, true), (x2, y2, b.up, t2, false)]
                        {
                            let alpha = if left == up { t.residual } else { t.alpha[0] };
                            let y = y + if up { 0 } else { half };
                            if (0..h).contains(&y) {
                                for j in 0..half {
                                    plot(x, y + j, alpha, false);
                                }
                            }
                        }
                    }
                }
            },
        ) {
            return Some(ok);
        }
        let width = snap((b.origin - a.origin) / unit)?
            .checked_add(t2.x)?
            .checked_add(t2.solid as i32 + 2)?
            .checked_sub(t1.x)?;
        if !(3..=16384).contains(&width) {
            return None;
        }
        let interior = width - 2;
        let h = em / 8;
        let half = em / 16;
        let step = 3 * em / 16;
        let span = step * i32::from(count - 1);
        let top = dy.min(0) + if a.up { 0 } else { -span };
        let height = h + span + dy.abs();
        let len = (width as usize).checked_mul(height as usize)?;
        if len.checked_mul(1 + 2 * usize::from(count))? > 8 * 1024 * 1024 {
            return None;
        }
        let mut layers = Vec::with_capacity(usize::from(count) * 2);
        for n in 0..i32::from(count) {
            let y = if a.up { n * step } else { -n * step } - top;
            let mut first = vec![0; len];
            let mut second = vec![0; len];
            let delta = dy.abs();
            if delta == 0 {
                for j in 0..h {
                    let offset = ((y + j) * width) as usize;
                    first[offset + 1..offset + width as usize - 1].fill(255);
                }
            } else {
                let ramp_len = interior / delta + 1;
                let ramp = |i: i32| (256 * i / ramp_len).min(255) as u8;
                for k in 0..delta + h {
                    let row = if dy > 0 { y + k } else { y + h - 1 - k };
                    let l = (k - h).max(0) * interior / delta;
                    let r = k * interior / delta;
                    let offset = (row * width + 1) as usize;
                    let fill_from = l + if k >= h { ramp_len } else { 0 };
                    let fill_to = r.min(interior);
                    if fill_from < fill_to {
                        first[offset + fill_from as usize..offset + fill_to as usize].fill(255);
                    }
                    for i in 0..ramp_len.min((interior - r).max(0)) {
                        first[offset + (r + i) as usize] = ramp(ramp_len - 1 - i);
                    }
                    if k >= h {
                        for i in 0..ramp_len.min((interior - l).max(0)) {
                            second[offset + (l + i) as usize] = ramp(i);
                        }
                    }
                }
            }
            if n == 0 {
                for (col, t, up, left, by) in
                    [(0, t1, a.up, true, y), (width - 1, t2, b.up, false, y + dy)]
                {
                    let alpha = if left == up { t.residual } else { t.alpha[0] };
                    for j in 0..half {
                        let row = by + j + if up { 0 } else { half };
                        first[(row * width + col) as usize] = alpha;
                    }
                }
            }
            layers.push(first);
            layers.push(second);
        }
        Some(crate::sheet_blit::paint_layers(
            ctx,
            &layers,
            width,
            height,
            em as u32,
            a.origin + f64::from(t1.x) * unit,
            a.tip + f64::from(top - half) * unit,
        ))
    }
    render(ctx, a, b, count) == Some(true)
}

struct SplitMask {
    body: ImageSurface,
    edge: ImageSurface,
}
struct Masks {
    full: ImageSurface,
    left: SplitMask,
    right: SplitMask,
    dx: f64,
    dy: f64,
}

fn rasterize(symbol: char, em: i32) -> Option<Masks> {
    if !(8..=256).contains(&em) {
        return None;
    }
    let g = crate::sheet_font::glyph(symbol, em as u32)?;
    let (w, h) = (g.width as usize, g.height as usize);
    let make = |alpha: &[u8]| crate::sheet_font::surface(alpha, g.width, g.height, em as u32);
    let split = |edge| {
        let (mut body, mut tail) = split_edge(&g.pixels, w, h, edge);
        if edge == Edge::Left {
            body[0] = tail[0];
            tail[0] = 0;
        }
        Some(SplitMask {
            body: make(&body)?,
            edge: make(&tail)?,
        })
    };
    let unit = crate::sheet_metrics::LOGICAL_EM / f64::from(em);
    Some(Masks {
        full: make(&g.pixels)?,
        left: split(Edge::Left)?,
        right: split(Edge::Right)?,
        dx: f64::from(g.left) * unit,
        dy: -f64::from(g.top) * unit,
    })
}
type CacheEntry = ((char, i32), Rc<Masks>);
thread_local! {
    // Bounded per renderer thread, independent of score length. Masks
    // contain coverage only, so no theme/ink or capture geometry leaks.
    static MASKS:RefCell<VecDeque<CacheEntry>>=const{RefCell::new(VecDeque::new())};
}
fn masks(symbol: char, em: i32) -> Option<Rc<Masks>> {
    MASKS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let key = (symbol, em);
        if let Some(i) = cache.iter().position(|(k, _)| *k == key) {
            let item = cache.remove(i)?;
            let result = Rc::clone(&item.1);
            cache.push_back(item);
            return Some(result);
        }
        let mask = Rc::new(rasterize(symbol, em)?);
        if cache.len() >= 16 {
            cache.pop_front();
        }
        cache.push_back((key, Rc::clone(&mask)));
        Some(mask)
    })
}

/// Draw six raster variants from the Bravura mask. At noninteger zoom,
/// Cairo resamples coverage.
pub fn paint(ctx: &Context, variant: Variant, x: f64, y: f64) -> bool {
    paint_head(ctx, variant, x, y, false)
}
pub(crate) fn paint_head(ctx: &Context, variant: Variant, x: f64, y: f64, profile: bool) -> bool {
    if variant == Variant::Whole || !crate::music_font::bravura_registered() {
        return false;
    }
    let Some(em) = crate::sheet_font::raster_em(ctx).filter(|em| *em >= 8) else {
        return false;
    };
    let Some(mask) = masks(variant.symbol(), em as i32) else {
        return false;
    };
    let (x, y) = (x + mask.dx, y + mask.dy);
    match variant.edge() {
        Some(edge) => {
            let split = if edge == Edge::Left {
                &mask.left
            } else {
                &mask.right
            };
            crate::sheet_blit::paint_glyph(ctx, &split.body, x, y)
                && (profile || crate::sheet_blit::paint_glyph(ctx, &split.edge, x, y))
        }
        None => crate::sheet_blit::paint_glyph(ctx, &mask.full, x, y),
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Piano textures, icons and note feedback.

use super::State;
use super::WHITE;
use super::label;
use super::rect;
use crate::advanced_parts_screen;
use crate::instrument_program;
use crate::note_sprite;
use crate::present_layers;
use crate::render_profile;
use crate::ui_skin;
use gtk4::cairo;
use gtk4::cairo::Context;
use std::cell::RefCell;
use std::collections::HashMap;

impl State {
    pub(crate) fn sounding_keys(&self) -> [bool; 128] {
        let mut keys = [false; 128];
        for &(_, p) in self.pressed.iter().chain(&self.midi_pressed) {
            if p < 128 {
                keys[p as usize] = true;
            }
        }
        if let Some(t) = &self.free_session.free_score_transport {
            for p in t.active() {
                if p < 128 {
                    keys[p as usize] = true;
                }
            }
        }
        if self.playing
            && let (Some(song), Some(index)) = (&self.song, &self.visible_notes)
        {
            index.visit_timed(song, self.transport_clock.seconds, 0., |n, (start, end)| {
                if n.pitch < 128
                    && start <= self.transport_clock.seconds
                    && self.transport_clock.seconds < end
                {
                    keys[n.pitch as usize] = true;
                }
            });
        }
        keys
    }
    pub(crate) fn draw_free_note_colors(
        &self,
        ctx: &Context,
        pitch: u8,
        x: f64,
        y: f64,
        width: f64,
    ) {
        if !self.free_session.free_play {
            return;
        }
        let mut sources = std::collections::BTreeSet::new();
        sources.extend(
            self.pressed
                .iter()
                .filter_map(|&(source, held)| (held == pitch).then_some(source)),
        );
        sources.extend(
            self.midi_pressed
                .iter()
                .filter_map(|&(source, held)| (held == pitch).then_some(source)),
        );
        let count = sources.len();
        if count == 0 {
            return;
        }
        let color = self.free_session.free_recorder.live_color();
        for (index, _source) in sources.into_iter().enumerate() {
            let segment = width / count as f64;
            rect(
                ctx,
                x + index as f64 * segment,
                y,
                segment.max(1.),
                5.,
                advanced_parts_screen::palette(color),
            );
        }
    }
    pub(crate) fn instrument_icon(
        &self,
        ctx: &Context,
        program: u8,
        percussion: bool,
        x: f64,
        y: f64,
        size: f64,
    ) {
        let atlas = self
            .render_cache
            .icons
            .get("instruments@2x")
            .filter(|s| s.width() == 512 && s.height() == 512)
            .map(|s| (s, 96.))
            .or_else(|| {
                self.render_cache
                    .icons
                    .get("instruments")
                    .filter(|s| s.width() == 256 && s.height() == 256)
                    .map(|s| (s, 48.))
            });
        let Some((surface, cell)) = atlas else {
            label(
                ctx,
                "GM",
                x + size / 2.,
                y + size / 2.,
                16.,
                WHITE,
                true,
                false,
            );
            return;
        };
        let index = instrument_program::icon_cell(program, percussion);
        let _ = ctx.save();
        ctx.rectangle(x, y, size, size);
        ctx.clip();
        ctx.translate(x, y);
        ctx.scale(size / cell, size / cell);
        if ctx
            .set_source_surface(
                surface,
                -f64::from(index % 5) * cell,
                -f64::from(index / 5) * cell,
            )
            .is_ok()
        {
            let _ = ctx.paint();
        }
        let _ = ctx.restore();
    }
    pub(crate) fn icon(&self, ctx: &Context, name: &str, x: f64, y: f64, size: f64) {
        if matches!(name, "interface_minus" | "interface_plus") {
            super::paint_adjustment_symbol(
                ctx,
                x + size / 2.,
                y + size / 2.,
                (size - 7.) * 0.625,
                name == "interface_plus",
                WHITE,
            );
            return;
        }
        if let Some(surface) = self.render_cache.icons.get(name) {
            let iw = f64::from(surface.width());
            let ih = f64::from(surface.height());
            let factor = ((size - 7.) / iw).min((size - 7.) / ih);
            let draw = |ctx: &Context| {
                let _ = ctx.save();
                ctx.translate(x + size / 2., y + size / 2.);
                ctx.scale(factor, factor);
                let _ = ctx.set_source_surface(surface, -iw / 2., -ih / 2.);
                let _ = ctx.paint();
                let _ = ctx.restore();
            };
            // Layered rendering: rasterize each icon once per subpixel phase.
            let (w, h) = (iw * factor, ih * factor);
            let bounds = (x + size / 2. - w / 2., y + size / 2. - h / 2., w, h);
            let key = ("icon", size.to_bits());
            if !present_layers::cached_blit(ctx, surface, key, bounds, draw) {
                draw(ctx);
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn piano_tile(
        &self,
        ctx: &Context,
        atlas: &str,
        src_x: f64,
        src_w: f64,
        src_h: f64,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        pressed: bool,
    ) -> bool {
        let Some(surface) = self.render_cache.icons.get(atlas) else {
            return false;
        };
        // Pre-tint the atlas once, preserving its original alpha. Ordinary
        // keys require only a single clipped surface paint, no offscreen group.
        let mut tinted = self.render_cache.piano_pressed_atlases.borrow_mut();
        if pressed
            && !tinted.contains_key(atlas)
            && let Ok(image) = cairo::ImageSurface::create(
                cairo::Format::ARgb32,
                surface.width(),
                surface.height(),
            )
            && let Ok(p) = Context::new(&image)
        {
            let _ = p.set_source_surface(surface, 0., 0.);
            let _ = p.paint();
            p.set_operator(cairo::Operator::Atop);
            p.set_source_rgba(0.12, 0.52, 1., 0.68);
            let _ = p.paint();
            tinted.insert(atlas.to_owned(), image);
        }
        let surface = if pressed {
            tinted.get(atlas).unwrap_or(surface)
        } else {
            surface
        };
        let draw = |ctx: &Context| {
            let _ = ctx.save();
            ctx.translate(x, y);
            ctx.scale(w / src_w, h / src_h);
            ctx.rectangle(0., 0., src_w, src_h);
            ctx.clip();
            let _ = ctx.set_source_surface(surface, -src_x, 0.);
            let _ = ctx.paint();
            let _ = ctx.restore();
        };
        // Layered rendering: rasterize each key once per exact phase and reuse it, avoiding
        // repeated GOOD-filter resampling.
        let key = ("piano", [src_x, src_w, src_h].map(f64::to_bits));
        if !present_layers::cached_blit(ctx, surface, key, (x, y, w, h), draw) {
            draw(ctx);
        }
        true
    }
}

pub(crate) struct RenderCache {
    pub(crate) icons: HashMap<String, cairo::ImageSurface>,
    pub(crate) note_device_scale: i32,
    pub(crate) display_scale: f64,
    pub(crate) note_tints: RefCell<note_sprite::TintCache>,
    pub(crate) piano_pressed_atlases: RefCell<HashMap<String, cairo::ImageSurface>>,
    pub(crate) ui_style_cache: RefCell<ui_skin::RasterCache>,
    pub(crate) draw_profile: render_profile::Stats,
}

impl RenderCache {
    pub(super) fn new(icons: HashMap<String, cairo::ImageSurface>) -> Self {
        Self {
            icons,
            note_device_scale: 1,
            display_scale: 1.,
            note_tints: RefCell::new(note_sprite::TintCache::default()),
            piano_pressed_atlases: Default::default(),
            ui_style_cache: Default::default(),
            draw_profile: Default::default(),
        }
    }
}

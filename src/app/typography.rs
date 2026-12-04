// SPDX-License-Identifier: AGPL-3.0-only
//! Text rendering, glyph fallback and measurement.

use super::Color;
use super::source;
use gtk4::cairo;
use gtk4::cairo::Context;
use std::cell::RefCell;
use std::collections::HashMap;

/// Cairo's toy text API renders a single font without fallback: a symbol or
/// a non-Latin script missing from "Sans" (−, ●, ▸, arrows, Thai, kana,
/// ideographs…) is drawn as an empty box. These families are tried in order
/// for such characters. CJK JP precedes TC: kana exist only there; a few
/// Han glyph shapes therefore follow Japanese conventions in zh-TW (a full
/// fix needs Pango shaping, which also positions Thai combining marks).
pub(crate) const FALLBACK_FONT_FAMILIES: [&str; 8] = [
    "DejaVu Sans",
    "Noto Sans Symbols2",
    "Noto Sans Symbols",
    "Symbola",
    "Noto Sans Thai",
    "Noto Sans CJK JP",
    "Noto Sans CJK TC",
    "Droid Sans Fallback",
];
/// Below this code point (Latin, Greek, Cyrillic, Armenian) "Sans" is
/// assumed complete; scripts from Hebrew onwards go through the fallback.
pub(crate) const FALLBACK_SCRIPT_START: u32 = 0x0590;
pub(crate) fn select_ui_face(ctx: &Context, family: &str, bold: bool) {
    ctx.select_font_face(
        family,
        cairo::FontSlant::Normal,
        if bold {
            cairo::FontWeight::Bold
        } else {
            cairo::FontWeight::Normal
        },
    );
}
pub(crate) fn face_has_glyph(ctx: &Context, family: &str, bold: bool, ch: char) -> bool {
    select_ui_face(ctx, family, bold);
    ctx.scaled_font()
        .text_to_glyphs(0., 0., ch.encode_utf8(&mut [0; 4]))
        .is_ok_and(|(glyphs, _)| glyphs.first().is_some_and(|g| g.index() != 0))
}
/// Font family for one character: None for the default "Sans", or the first
/// fallback family that has a real glyph. Cached per character and weight.
pub(crate) fn glyph_family(ctx: &Context, ch: char, bold: bool) -> Option<&'static str> {
    thread_local! {
        static CACHE: RefCell<HashMap<(char, bool), Option<&'static str>>> =
            RefCell::new(HashMap::new());
    }
    if (ch as u32) < FALLBACK_SCRIPT_START {
        return None;
    }
    if let Some(found) = CACHE.with(|cache| cache.borrow().get(&(ch, bold)).copied()) {
        return found;
    }
    let found = if face_has_glyph(ctx, "Sans", bold, ch) {
        None
    } else {
        FALLBACK_FONT_FAMILIES
            .iter()
            .copied()
            .find(|family| face_has_glyph(ctx, family, bold, ch))
    };
    CACHE.with(|cache| cache.borrow_mut().insert((ch, bold), found));
    found
}
/// Consecutive characters drawn with the same family.
pub(crate) fn text_runs(ctx: &Context, s: &str, bold: bool) -> Vec<(Option<&'static str>, String)> {
    let mut runs: Vec<(Option<&'static str>, String)> = Vec::new();
    for ch in s.chars() {
        let family = glyph_family(ctx, ch, bold);
        match runs.last_mut() {
            Some((last, text)) if *last == family => text.push(ch),
            _ => runs.push((family, ch.to_string())),
        }
    }
    runs
}
#[allow(clippy::too_many_arguments)] // The Cairo drawing helper takes explicit geometry and style.
pub(crate) fn label(
    ctx: &Context,
    s: &str,
    x: f64,
    y: f64,
    size: f64,
    c: Color,
    center: bool,
    bold: bool,
) {
    source(ctx, c);
    select_ui_face(ctx, "Sans", bold);
    ctx.set_font_size(size);
    if s.chars().all(|ch| (ch as u32) < FALLBACK_SCRIPT_START) {
        let extent = ctx.text_extents(s).ok();
        let width = extent.as_ref().map_or(0., |e| e.x_advance());
        let h = extent.as_ref().map_or(0., |e| e.height());
        ctx.move_to(if center { x - width / 2. } else { x }, y + h / 2.);
        let _ = ctx.show_text(s);
        return;
    }
    let runs = text_runs(ctx, s, bold);
    let mut width = 0.;
    let mut height: f64 = 0.;
    for (family, text) in &runs {
        select_ui_face(ctx, family.unwrap_or("Sans"), bold);
        ctx.set_font_size(size);
        if let Ok(extent) = ctx.text_extents(text) {
            width += extent.x_advance();
            height = height.max(extent.height());
        }
    }
    // Keep the vertical placement of the default face for mixed strings.
    select_ui_face(ctx, "Sans", bold);
    ctx.set_font_size(size);
    let base = ctx
        .text_extents(
            &s.chars()
                .filter(|ch| (*ch as u32) < FALLBACK_SCRIPT_START)
                .collect::<String>(),
        )
        .map_or(
            height,
            |e| if e.height() > 0. { e.height() } else { height },
        );
    ctx.move_to(if center { x - width / 2. } else { x }, y + base / 2.);
    for (family, text) in &runs {
        select_ui_face(ctx, family.unwrap_or("Sans"), bold);
        ctx.set_font_size(size);
        let _ = ctx.show_text(text);
    }
}
/// Advance width of `s` as `label` draws it (fallback runs included).
pub(crate) fn text_width(ctx: &Context, s: &str, size: f64, bold: bool) -> f64 {
    if s.chars().all(|ch| (ch as u32) < FALLBACK_SCRIPT_START) {
        select_ui_face(ctx, "Sans", bold);
        ctx.set_font_size(size);
        return ctx.text_extents(s).map_or(0., |e| e.x_advance());
    }
    text_runs(ctx, s, bold)
        .iter()
        .map(|(family, text)| {
            select_ui_face(ctx, family.unwrap_or("Sans"), bold);
            ctx.set_font_size(size);
            ctx.text_extents(text).map_or(0., |e| e.x_advance())
        })
        .sum()
}
/// Largest size not above `size` (and not below 11) at which `s` fits in
/// `max_width`: keeps captions inside their buttons.
pub(crate) fn fitted_size(ctx: &Context, s: &str, size: f64, max_width: f64, bold: bool) -> f64 {
    let width = text_width(ctx, s, size, bold);
    if width <= max_width || width <= 0. {
        size
    } else {
        (size * max_width / width).max(11.)
    }
}
/// Fit a single line without imposing a minimum size that could clip notes.
pub(crate) fn single_line_size(
    ctx: &Context,
    text: &str,
    max_size: f64,
    width: f64,
    bold: bool,
) -> f64 {
    if text_width(ctx, text, max_size, bold) <= width {
        return max_size;
    }
    let (mut low, mut high) = (0.0, max_size);
    for _ in 0..14 {
        let mid = (low + high) / 2.;
        if text_width(ctx, text, mid, bold) <= width {
            low = mid;
        } else {
            high = mid;
        }
    }
    low
}

pub(crate) fn title_credit_width(ctx: &Context, text: &str, size: f64) -> f64 {
    ctx.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    ctx.set_font_size(size);
    ctx.text_extents(text)
        .map_or(0., |extents| extents.x_advance())
}

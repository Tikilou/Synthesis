// SPDX-License-Identifier: AGPL-3.0-only
//! Note, rest, chord and beam drawing primitives.

use super::{
    Accidental, BTreeMap, Context, FontSlant, FontWeight, MeasureAxis, NoteGlyph, RestGlyph,
    RestKind, draw_accidental, head_symbol, note_glyph, stroke,
};

pub(super) fn draw_beam_group(ctx: &Context, positions: &[(f64, f64)], flags: u8, stem_up: bool) {
    if positions.len() < 2 || flags == 0 {
        return;
    }
    let average_y = positions.iter().map(|(_, y)| y).sum::<f64>() / positions.len() as f64;
    let pitch_slope = (positions.last().unwrap().1 - positions[0].1).clamp(-8.0, 8.0);
    let stem_side = if stem_up { -1.0 } else { 1.0 };
    let y_start = average_y + stem_side * 27.0 - pitch_slope * 0.5;
    let y_end = average_y + stem_side * 27.0 + pitch_slope * 0.5;
    let stem_x = |x: f64| x + if stem_up { 5.0 } else { -5.0 };

    for (index, &(x, y)) in positions.iter().enumerate() {
        let t = index as f64 / (positions.len() - 1) as f64;
        let beam_y = y_start + (y_end - y_start) * t;
        stroke(ctx, stem_x(x), y, stem_x(x), beam_y);
    }
    for level in 0..flags {
        let offset = f64::from(level) * 6.0 * -stem_side;
        let y1 = y_start + offset;
        let y2 = y_end + offset;
        let x1 = stem_x(positions[0].0);
        let x2 = stem_x(positions.last().unwrap().0);
        ctx.move_to(x1, y1);
        ctx.line_to(x2, y2);
        ctx.line_to(x2, y2 - stem_side * 4.5);
        ctx.line_to(x1, y1 - stem_side * 4.5);
        ctx.close_path();
        let _ = ctx.fill();
    }
}
pub(super) fn rest_glyph(duration_ticks: u64, ppq: u16) -> Option<RestGlyph> {
    let note = note_glyph(duration_ticks, ppq)?;
    let kind = if !note.stem {
        RestKind::Whole
    } else if note.hollow_head {
        RestKind::Half
    } else if note.flags == 0 {
        RestKind::Quarter
    } else {
        RestKind::Flagged(note.flags)
    };
    Some(RestGlyph {
        kind,
        dotted: note.dotted,
    })
}

pub(super) fn rest_symbol(glyph: RestGlyph) -> char {
    match glyph.kind {
        RestKind::Whole => '\u{e4e3}',
        RestKind::Half => '\u{e4e4}',
        RestKind::Quarter => '\u{e4e5}',
        RestKind::Flagged(n) => char::from_u32(0xe4e5 + u32::from(n)).unwrap_or('\u{e4e7}'),
    }
}
fn rest_glyph_spacing(glyph: RestGlyph) -> u32 {
    crate::sheet_metrics::advance(rest_symbol(glyph)).unwrap_or(320)
        + if glyph.dotted { 350 } else { 0 }
}
pub fn rest_spacing(duration: u64, ppq: u16) -> u32 {
    rest_glyph(duration, ppq).map_or(0, rest_glyph_spacing)
}
pub(super) fn native_rest_glyph(rest: &crate::sheet_rhythm::StaffRest) -> RestGlyph {
    RestGlyph {
        kind: match rest.glyph {
            0x1d => RestKind::Whole,
            0x1e => RestKind::Half,
            0x1f => RestKind::Quarter,
            _ => RestKind::Flagged(1),
        },
        dotted: rest.dotted,
    }
}
pub fn native_rest_spacing(rest: &crate::sheet_rhythm::StaffRest) -> u32 {
    crate::sheet_metrics::advance(rest_symbol(native_rest_glyph(rest))).unwrap_or(320)
        + if rest.dotted { 200 } else { 0 }
}

fn draw_rest_glyph(ctx: &Context, x: f64, y: f64, glyph: RestGlyph) {
    let _ = ctx.save();
    ctx.set_line_width(2.0);
    match glyph.kind {
        RestKind::Whole | RestKind::Half => {
            let top = if glyph.kind == RestKind::Whole {
                y + 1.0
            } else {
                y - 5.0
            };
            ctx.rectangle(x - 4.0, top, 8.0, 5.0);
            let _ = ctx.fill();
        }
        RestKind::Quarter => {
            ctx.move_to(x + 1.0, y - 13.0);
            ctx.curve_to(x + 8.0, y - 9.0, x - 1.0, y - 5.0, x + 5.0, y - 1.0);
            ctx.curve_to(x + 10.0, y + 3.0, x + 1.0, y + 5.0, x + 3.0, y + 9.0);
            let _ = ctx.stroke();
            ctx.arc(x + 2.0, y + 11.0, 1.8, 0.0, std::f64::consts::TAU);
            let _ = ctx.fill();
        }
        RestKind::Flagged(flags) => {
            stroke(ctx, x + 3.0, y - 12.0, x - 2.0, y + 8.0);
            for flag in 0..flags {
                let offset = f64::from(flag) * 4.0;
                ctx.move_to(x + 2.0 - offset * 0.25, y - 11.0 + offset);
                ctx.curve_to(
                    x + 9.0,
                    y - 8.0 + offset,
                    x + 6.0,
                    y - 4.0 + offset,
                    x + 1.0,
                    y - 2.0 + offset,
                );
                let _ = ctx.stroke();
            }
            ctx.arc(x + 5.0, y - 13.0, 1.7, 0.0, std::f64::consts::TAU);
            let _ = ctx.fill();
        }
    }
    if glyph.dotted {
        ctx.arc(x + 10.0, y - 1.0, 1.5, 0.0, std::f64::consts::TAU);
        let _ = ctx.fill();
    }
    let _ = ctx.restore();
}

pub(super) fn draw_note_glyph(
    ctx: &Context,
    x: f64,
    y: f64,
    glyph: NoteGlyph,
    stem_up: bool,
    staff_steps: i16,
    paper: crate::Color,
) {
    let _ = ctx.save();
    ctx.translate(x, y);
    ctx.rotate(-0.27);
    ctx.scale(1.12, 0.73);
    ctx.arc(0.0, 0.0, 4.5, 0.0, std::f64::consts::TAU);
    if glyph.hollow_head {
        // Erase the staff line beneath the open notehead before outlining it.
        let ink = ctx.source();
        crate::source(ctx, crate::Color { a: 1.0, ..paper });
        let _ = ctx.fill_preserve();
        let _ = ctx.set_source(&ink);
        let _ = ctx.stroke();
    } else {
        let _ = ctx.fill();
    }
    let _ = ctx.restore();

    if glyph.stem {
        let stem_x = if stem_up { x + 5.0 } else { x - 5.0 };
        let stem_end = if stem_up { y - 27.0 } else { y + 27.0 };
        stroke(ctx, stem_x, y, stem_x, stem_end);
        for flag in 0..glyph.flags {
            let offset = f64::from(flag) * 5.0;
            let direction = if stem_up { 1.0 } else { -1.0 };
            ctx.move_to(stem_x, stem_end + direction * offset);
            ctx.curve_to(
                stem_x + direction * 11.0,
                stem_end + direction * (offset + 4.0),
                stem_x + direction * 10.0,
                stem_end + direction * (offset + 9.0),
                stem_x + direction * 4.0,
                stem_end + direction * (offset + 12.0),
            );
            let _ = ctx.stroke();
        }
    }
    if glyph.dotted {
        let dot_y = if staff_steps % 2 == 0 { y - 4.0 } else { y };
        ctx.arc(x + 13.0, dot_y, 1.5, 0.0, std::f64::consts::TAU);
        let _ = ctx.fill();
    }
}

/// Paint actual Bravura glyphs selected by the native constructor. The
/// raster-independent placement and fallback stem geometry are local.
pub(super) fn music_symbol(ctx: &Context, symbol: char, x: f64, y: f64) {
    if crate::sheet_font::paint(ctx, symbol, x, y) {
        ctx.new_path();
        return;
    }
    let _ = ctx.save();
    ctx.select_font_face("Bravura", FontSlant::Normal, FontWeight::Normal);
    ctx.set_font_size(crate::sheet_metrics::LOGICAL_EM);
    ctx.move_to(x, y);
    let _ = ctx.show_text(&symbol.to_string());
    let _ = ctx.restore();
    ctx.new_path();
}

pub(super) fn draw_sheet_note(
    ctx: &Context,
    position: (f64, f64),
    glyph: NoteGlyph,
    stem_up: bool,
    staff_steps: i16,
    paper: crate::Color,
    diagnostic: bool,
) {
    let (x, y) = position;
    if diagnostic || !crate::music_font::bravura_registered() {
        draw_note_glyph(ctx, x, y, glyph, stem_up, staff_steps, paper);
        return;
    }
    use crate::sheet_metrics::{advance, logical};
    let symbol = head_symbol(glyph);
    let width = logical(advance(symbol).expect("known notehead"));
    draw_sheet_head(
        ctx,
        symbol,
        x - width * 0.5,
        y,
        glyph.hollow_head,
        paper,
        None,
    );
    if glyph.stem {
        let stem_x = if stem_up {
            x + width * 0.5 - 0.5
        } else {
            x - width * 0.5 + 0.5
        };
        let stem_end = if stem_up { y - 27.0 } else { y + 27.0 };
        stroke(ctx, stem_x, y, stem_x, stem_end);
        if glyph.flags > 0 {
            let code = 0xe240 + 2 * u32::from(glyph.flags - 1) + u32::from(!stem_up);
            if let Some(flag) = char::from_u32(code) {
                music_symbol(ctx, flag, stem_x, stem_end);
            }
        }
    }
    if glyph.dotted {
        let dot_y = if staff_steps % 2 == 0 { y - 4.0 } else { y };
        music_symbol(ctx, '\u{e1e7}', x + width * 0.5 + 4.0, dot_y);
    }
}

fn draw_sheet_head(
    ctx: &Context,
    symbol: char,
    left: f64,
    y: f64,
    hollow: bool,
    paper: crate::Color,
    variant: Option<crate::sheet_head::Variant>,
) {
    let width = crate::sheet_metrics::logical(
        crate::sheet_metrics::advance(symbol).expect("known notehead"),
    );
    if hollow {
        let _ = ctx.save();
        let extent = crate::sheet_metrics::GlyphExtent::at(symbol, 0, 0).expect("known notehead");
        let unit = crate::sheet_metrics::LOGICAL_EM / 1000.;
        ctx.translate(
            left + width * 0.5,
            y - f64::from(extent.top + extent.bottom) * unit * 0.5,
        );
        ctx.scale(
            width * 0.5,
            f64::from(extent.top - extent.bottom) * unit * 0.5,
        );
        ctx.arc(0.0, 0.0, 1.0, 0.0, std::f64::consts::TAU);
        crate::source(ctx, crate::Color { a: 1.0, ..paper });
        let _ = ctx.fill();
        let _ = ctx.restore();
    }
    if !variant.is_some_and(|v| crate::sheet_head::paint(ctx, v, left, y)) {
        music_symbol(ctx, symbol, left, y);
    }
}

pub(super) fn chord_origin(chord: &crate::sheet_chord::Chord, axis: &MeasureAxis) -> f64 {
    if let Some(d) = axis.engraving.as_deref().and_then(|ds| {
        ds.binary_search_by(|d| d.tick.total_cmp(&(chord.tick as f64)))
            .ok()
            .map(|i| &ds[i])
    }) {
        d.left - crate::sheet_chord::logical(chord.bounds.left)
    } else {
        axis.engraving_position(chord.tick as f64)
            - crate::sheet_chord::logical(chord.bounds.left + chord.bounds.right) * 0.5
    }
}

fn paint_native_beam(
    ctx: &Context,
    beam: crate::sheet_beam::Beam,
    chords: &[crate::sheet_chord::Chord],
    axis: &MeasureAxis,
    staff_bottom: impl Fn(u32) -> f64,
) -> bool {
    if axis.raster.is_none() || !crate::music_font::bravura_registered() {
        return false;
    }
    let endpoint = |i, note| {
        let c = chords.get(i)?;
        let stem = beam.stem(c, note)?;
        let bottom = staff_bottom(stem.staff);
        Some(crate::sheet_head::BeamEndpoint {
            origin: axis
                .raster_x(chord_origin(c, axis) + crate::sheet_chord::logical(stem.beam_origin)),
            tip: axis.raster_y(bottom, bottom - crate::sheet_chord::logical(stem.tip())),
            up: stem.up,
        })
    };
    let (Some(a), Some(b)) = (
        endpoint(beam.from, beam.from_note),
        endpoint(beam.to, beam.to_note),
    ) else {
        return false;
    };
    crate::sheet_head::paint_beam(ctx, a, b, beam.flags)
}

fn native_beam_bars<F: Fn(u32) -> f64>(
    ctx: &Context,
    beam: crate::sheet_beam::Beam,
    chords: &[crate::sheet_chord::Chord],
    axis: &MeasureAxis,
    staff_bottom: F,
) -> Option<impl Iterator<Item = [(f64, f64); 4]> + use<F>> {
    use crate::sheet_chord::logical;
    let endpoint = |i: usize, note: usize| {
        let c = chords.get(i)?;
        let stem = beam.stem(c, note)?;
        let x = if axis.raster.is_some() {
            crate::sheet_head::stem_edge(
                ctx,
                axis.raster_x(chord_origin(c, axis) + logical(stem.beam_origin)),
                stem.up,
            )
        } else {
            None
        }
        .unwrap_or_else(|| axis.raster_x(chord_origin(c, axis) + logical(stem.x)));
        Some((
            (
                x,
                axis.raster_y(
                    staff_bottom(stem.staff),
                    staff_bottom(stem.staff) - logical(stem.tip()),
                ),
            ),
            stem.up,
        ))
    };
    let (a, up) = endpoint(beam.from, beam.from_note)?;
    let (b, _) = endpoint(beam.to, beam.to_note)?;
    Some(crate::sheet_beam::bars(a, b, beam.flags, up))
}

pub(super) fn draw_native_beam(
    ctx: &Context,
    beam: crate::sheet_beam::Beam,
    chords: &[crate::sheet_chord::Chord],
    axis: &MeasureAxis,
    staff_bottom: impl Fn(u32) -> f64,
) {
    if paint_native_beam(ctx, beam, chords, axis, &staff_bottom) {
        return;
    }
    if let Some(bars) = native_beam_bars(ctx, beam, chords, axis, staff_bottom) {
        for bar in bars {
            ctx.move_to(bar[0].0, bar[0].1);
            for (x, y) in bar.into_iter().skip(1) {
                ctx.line_to(x, y);
            }
            ctx.close_path();
            let _ = ctx.fill();
        }
    }
}

pub(super) fn draw_native_chord(
    ctx: &Context,
    chord: &crate::sheet_chord::Chord,
    axis: &MeasureAxis,
    staff_bottom: impl Fn(u32) -> f64,
    paper: crate::Color,
    paint_beam: impl Fn(usize),
) {
    use crate::sheet_chord::{self, logical};
    let origin = chord_origin(chord, axis);
    let px = |x| axis.raster_x(origin + logical(x));
    let py = |staff: u32, position| {
        axis.raster_y(staff_bottom(staff), staff_bottom(staff) - logical(position))
    };
    let font = crate::music_font::bravura_registered();
    let _ = ctx.save();
    ctx.set_line_width(1.);
    for l in &chord.ledgers {
        let (left, right, y) = (px(l.left), px(l.right), py(l.staff, l.y));
        if axis.raster.is_none() || !crate::sheet_blit::ledger(ctx, left, right, y) {
            stroke(ctx, left, y, right, y);
        }
    }
    let mut native_stems = std::collections::BTreeSet::new();
    let mut native_groups = std::collections::BTreeSet::new();
    if font && axis.raster.is_some() {
        for stem in &chord.stems {
            if crate::sheet_head::paint_stem(
                ctx,
                px(stem.native_origin),
                py(stem.staff, stem.high),
                py(stem.staff, stem.low),
                stem.up,
            ) {
                native_stems.insert(stem.representative);
                native_groups.insert((stem.staff, chord.heads[stem.representative].head.category));
            }
        }
    }
    ctx.set_line_width(crate::sheet_metrics::LOGICAL_EM * 3. / 100.);
    for stem in &chord.stems {
        if !native_stems.contains(&stem.representative) {
            let x = px(stem.x);
            stroke(
                ctx,
                x,
                py(stem.staff, stem.low),
                x,
                py(stem.staff, stem.high),
            );
        }
    }
    let representatives: BTreeMap<_, _> =
        chord.stems.iter().map(|s| (s.representative, s)).collect();
    let mut drawn = std::collections::BTreeSet::new();
    for (i, &h) in chord.heads.iter().enumerate() {
        let staff = h.head.staff;
        let yy = py(staff, h.head.y());
        let x = px(h.x);
        let width = sheet_chord::head_width(h.head);
        let hollow = h.head.category == 0 || h.head.category == 4;
        let group_native = native_groups.contains(&(staff, h.head.category));
        // Draw each member, including coincident unisons.
        if drawn.insert((staff, h.x, h.head.steps, h.head.symbol))
            || group_native
            || (font && axis.raster.is_some() && h.head.category == 4)
        {
            if font {
                if h.head.category == 4 && crate::sheet_blit::is_neutral(ctx) {
                    music_symbol(ctx, h.head.symbol, x, yy);
                } else if !group_native
                    || !crate::sheet_head::paint_head(ctx, h.variant, x, yy, true)
                {
                    draw_sheet_head(ctx, h.head.symbol, x, yy, hollow, paper, Some(h.variant));
                }
            } else {
                draw_note_glyph(
                    ctx,
                    x + logical(width) * 0.5,
                    yy,
                    NoteGlyph {
                        hollow_head: hollow,
                        stem: false,
                        flags: 0,
                        dotted: false,
                    },
                    h.up,
                    h.head.steps,
                    paper,
                );
            }
        }
        if h.head.dotted {
            let xx = px(h.x + width + 200);
            if font {
                music_symbol(ctx, '\u{e1e7}', xx, yy);
            } else {
                ctx.arc(xx + 1.6, yy, 1.6, 0., std::f64::consts::TAU);
                let _ = ctx.fill();
            }
        }
        if let Some(stem) = representatives.get(&i).filter(|s| s.flags > 0 && !s.beamed) {
            let end = py(stem.staff, stem.tip());
            let x = px(stem.flag_x);
            if font {
                music_symbol(ctx, sheet_chord::flag_symbol(stem.flags, stem.up), x, end);
            } else {
                for n in 0..stem.flags {
                    let dir = if stem.up { 1. } else { -1. };
                    let yy = end + dir * f64::from(n) * 5.;
                    ctx.move_to(x, yy);
                    ctx.curve_to(
                        x + 10.,
                        yy + dir * 4.,
                        x + 9.,
                        yy + dir * 9.,
                        x + 4.,
                        yy + dir * 12.,
                    );
                    let _ = ctx.stroke();
                }
            }
        }
        paint_beam(chord.first + i);
        if let (Some(symbol), Some(x)) = (h.head.accidental, h.accidental_x) {
            if font {
                music_symbol(ctx, symbol, px(x), yy);
            } else {
                let a = match symbol {
                    '\u{e260}' => Accidental::Flat,
                    '\u{e261}' => Accidental::Natural,
                    '\u{e262}' => Accidental::Sharp,
                    '\u{e263}' => Accidental::DoubleSharp,
                    _ => Accidental::DoubleFlat,
                };
                draw_accidental(ctx, px(x), yy, a);
            }
        }
        if h.head.staccato {
            let (x, y) = sheet_chord::staccato_position(h);
            if font {
                music_symbol(ctx, '\u{e4a3}', px(x), py(staff, y));
            } else {
                ctx.arc(px(x) + 2., py(staff, y), 1.5, 0., std::f64::consts::TAU);
                let _ = ctx.fill();
            }
        }
    }
    let _ = ctx.restore();
}

pub(super) fn draw_sheet_rest(ctx: &Context, x: f64, y: f64, glyph: RestGlyph, diagnostic: bool) {
    if diagnostic || !crate::music_font::bravura_registered() {
        draw_rest_glyph(ctx, x, y, glyph);
        return;
    }
    let symbol = rest_symbol(glyph);
    let width = crate::sheet_metrics::logical(crate::sheet_metrics::advance(symbol).unwrap_or(320));
    let baseline = if glyph.kind == RestKind::Whole {
        y - 8.0
    } else {
        y
    };
    music_symbol(ctx, symbol, x - width * 0.5, baseline);
    if glyph.dotted {
        music_symbol(ctx, '\u{e1e7}', x + width * 0.5 + 4.0, y - 4.0);
    }
}

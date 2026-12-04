// SPDX-License-Identifier: AGPL-3.0-only
use crate::free_score::{self, VOICES};
use crate::free_score_export::{accidentals, tuplet_marks};
use crate::free_score_notation::{self as nt};
use crate::{Color, Screen, State, label, layout::Rect, rect, rounded, source};
use gtk4::{cairo::Context, gdk};
use std::collections::BTreeSet;

pub(crate) const BOTTOM: f64 = 560.;
const TOP: f64 = 154.;
const TREBLE_BOTTOM: f64 = 368.;
const BASS_BOTTOM: f64 = 493.;
const STEP: f64 = 5.5;
const TREBLE_E4: i16 = 37;
const BASS_G2: i16 = 25;
const STAFF_TOP: f64 = 285.;
const ROW_H: f64 = 26.;
const COLS: usize = 6;
const GROUPS: [&str; 7] = [
    "Édition",
    "Piano / Lecture",
    "Fichiers",
    "Notation",
    "Gestion",
    "Pistes",
    "Aide (F1)",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    InsertMode,
    SelectMode,
    EraseMode,
    DeleteNote,
    PrevMeasure,
    NextMeasure,
    StepEntry,
    Accidental,
    Undo,
    Redo,
    DeleteChord,
    Voice,
    Tie,
    Enharmonic,
    AutoDuration,
    Base(u32),
    Dot,
    Triplet,
    ClearAll,
    Discard,
    Rhythm,
    PlaybackMode,
    Signature,
    Play,
    Stop,
    FromStart,
    TempoDown,
    TempoUp,
    Click,
    Loop,
    VelDown,
    VelUp,
    KeyDown,
    KeyUp,
    Capture,
    LatencyDown,
    LatencyUp,
    Pedal,
    TripletDetect,
    Grid,
    Save,
    Open,
    Midi,
    MusicXml,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScoreCommand {
    Save,
    Midi,
    MusicXml,
    Clear,
    Discard,
    Tracks,
}
type EntryTarget = (u32, usize, u8, i16);
pub(crate) struct ScoreGuidance {
    reason: String,
    target: Option<EntryTarget>,
}
fn insertion_problem(
    e: &free_score::Editor,
    tick: u32,
    staff: usize,
    duration: u32,
    voice: usize,
) -> Option<&'static str> {
    let layout = e.layout();
    if tick >= layout.end()
        || tick.saturating_add(duration) > layout.start(layout.measure_of(tick) + 1)
    {
        Some("La note dépasse la fin de la mesure.")
    } else if e
        .chord_at(staff * 2 + voice, tick)
        .is_some_and(|c| c.duration != duration)
    {
        Some("Les notes d’un même accord doivent avoir la même durée.")
    } else if !e.score().fits(&layout, staff * 2 + voice, tick, duration) {
        Some("Une autre note occupe déjà cet emplacement dans cette voix.")
    } else {
        None
    }
}
const PANELS: [&[Act]; 5] = [
    &[
        Act::InsertMode,
        Act::SelectMode,
        Act::StepEntry,
        Act::EraseMode,
        Act::Undo,
        Act::Redo,
        Act::Base(96),
        Act::Base(48),
        Act::Base(24),
        Act::Base(12),
        Act::Base(6),
        Act::Base(3),
        Act::PrevMeasure,
        Act::NextMeasure,
        Act::Dot,
        Act::Triplet,
        Act::Accidental,
        Act::Voice,
    ],
    &[
        Act::Capture,
        Act::AutoDuration,
        Act::Play,
        Act::Stop,
        Act::FromStart,
        Act::TempoDown,
        Act::TempoUp,
        Act::Click,
        Act::Loop,
        Act::Rhythm,
        Act::Pedal,
        Act::TripletDetect,
        Act::Grid,
        Act::PlaybackMode,
    ],
    &[Act::Save, Act::Open, Act::Midi, Act::MusicXml],
    &[
        Act::DeleteNote,
        Act::DeleteChord,
        Act::Tie,
        Act::Enharmonic,
        Act::Signature,
        Act::KeyDown,
        Act::KeyUp,
        Act::VelDown,
        Act::VelUp,
        Act::LatencyDown,
        Act::LatencyUp,
    ],
    &[Act::ClearAll, Act::Discard],
];

fn draw_save_icon(ctx: &Context, x: f64, y: f64) {
    source(ctx, crate::WHITE);
    ctx.set_line_width(1.3);
    ctx.move_to(x, y);
    ctx.line_to(x + 11., y);
    ctx.line_to(x + 15., y + 4.);
    ctx.line_to(x + 15., y + 15.);
    ctx.line_to(x, y + 15.);
    ctx.close_path();
    let _ = ctx.stroke();
    ctx.rectangle(x + 3., y + 1., 8., 5.);
    let _ = ctx.stroke();
    ctx.rectangle(x + 3., y + 9., 9., 6.);
    let _ = ctx.stroke();
}
fn staff_params(staff: usize) -> (i16, f64, f64, f64) {
    if staff == 0 {
        (TREBLE_E4, TREBLE_BOTTOM, STAFF_TOP, 410.)
    } else {
        (BASS_G2, BASS_BOTTOM, 414., BOTTOM - 20.)
    }
}

/// Head position of a diatonic index on a staff, and whether it is drawable.
fn head_y(staff: usize, diatonic: i16) -> (f64, bool) {
    let (base, bottom, lo, hi) = staff_params(staff);
    let raw = bottom - f64::from(diatonic - base) * STEP;
    let y = raw.clamp(lo + 5., hi - 5.);
    (y, raw == y)
}

fn diatonic_at(y: f64) -> Option<(usize, i16)> {
    let staff = usize::from(y >= 412.);
    let (base, bottom, lo, hi) = staff_params(staff);
    (lo..=hi)
        .contains(&y)
        .then(|| (staff, base + ((bottom - y) / STEP).round() as i16))
}

const SHARP_POS: [i16; 7] = [8, 5, 9, 6, 3, 7, 4];
const FLAT_POS: [i16; 7] = [4, 7, 3, 6, 2, 5, 1];

#[derive(Clone)]
struct Geometry {
    left: f64,
    right: f64,
    first: usize,
    count: usize,
    layout: nt::Layout,
}

impl Geometry {
    fn new(width: f64, layout: nt::Layout, focus: u32) -> Self {
        let count = (((width - 120.) / 440.).floor() as usize).clamp(1, 4);
        let m = layout.measure_of(focus);
        let first = (m / count * count).min(layout.count() - 1);
        let count = count.min(layout.count() - first);
        let k = layout.keys[first].unsigned_abs();
        Self {
            left: 50. + 7. * f64::from(k) + 26.,
            right: (width - 26.).max(200.),
            first,
            count,
            layout,
        }
    }
    fn measure_w(&self) -> f64 {
        (self.right - self.left) / self.count as f64
    }
    fn shows_time(&self, m: usize) -> bool {
        m == self.first || self.layout.sigs[m] != self.layout.sigs[m - 1]
    }
    fn key_change(&self, m: usize) -> bool {
        m != self.first && self.layout.keys[m] != self.layout.keys[m - 1]
    }
    fn measure_x(&self, m: usize) -> f64 {
        self.left + (m - self.first) as f64 * self.measure_w()
    }
    fn inner(&self, m: usize) -> (f64, f64) {
        let mut pad = 14.;
        if self.shows_time(m) {
            pad += 20.;
        }
        if self.key_change(m) {
            pad += 7. * f64::from(self.layout.keys[m].unsigned_abs()) + 6.;
        }
        let x0 = self.measure_x(m) + pad;
        (x0, (self.measure_w() - pad - 12.).max(8.))
    }
    fn in_page(&self, m: usize) -> bool {
        (self.first..self.first + self.count).contains(&m)
    }
    fn x(&self, tick: u32) -> Option<f64> {
        let m = self.layout.measure_of(tick);
        if !self.in_page(m) {
            return None;
        }
        let (x0, w) = self.inner(m);
        Some(x0 + f64::from(tick - self.layout.start(m)) / f64::from(self.layout.len(m)) * w)
    }
    fn tick_at(&self, x: f64, grid: u32) -> Option<u32> {
        if x < self.left || x >= self.right {
            return None;
        }
        let m = self.first + ((x - self.left) / self.measure_w()).floor() as usize;
        if !self.in_page(m) {
            return None;
        }
        let (x0, w) = self.inner(m);
        if x < x0 - 8. || x > x0 + w + 4. {
            return None;
        }
        let len = self.layout.len(m);
        let g = grid.clamp(1, len);
        let rel = ((x - x0) / w * f64::from(len) / f64::from(g))
            .round()
            .max(0.) as u32
            * g;
        Some(self.layout.start(m) + rel.min((len - 1) / g * g))
    }
}

fn ink() -> Color {
    Color::rgba(0.10, 0.12, 0.16, 1.)
}
fn second_voice_ink() -> Color {
    Color::rgba(0.05, 0.38, 0.36, 1.)
}
fn selected_ink() -> Color {
    Color::rgba(0.08, 0.36, 0.85, 1.)
}

fn fill_circle(ctx: &Context, x: f64, y: f64, r: f64, color: Color) {
    source(ctx, color);
    ctx.arc(x, y, r, 0., std::f64::consts::TAU);
    let _ = ctx.fill();
}

struct Head {
    pitch: u8,
    diatonic: i16,
    accidental: Option<i8>,
    color: Color,
}

/// The origin and stem direction depend on adjacent voices. Both the
/// renderer and pointer selection must use these exact coordinates.
fn chord_geometry(
    score: &free_score::Score,
    g: &Geometry,
    vi: usize,
    tick: u32,
    c: &free_score::Chord,
) -> Option<(f64, bool)> {
    let m = g.layout.measure_of(tick);
    let key = g.layout.keys[m];
    let staff = vi / 2;
    let two = score.voices[staff * 2 + 1]
        .range(g.layout.start(m)..g.layout.start(m + 1))
        .next()
        .is_some();
    let diatonic = |p: u8| nt::spell(p, key, c.flip.contains(&p)).diatonic();
    let stem_up = if two {
        vi.is_multiple_of(2)
    } else {
        c.pitches
            .keys()
            .map(|&p| f64::from(diatonic(p)))
            .sum::<f64>()
            / (c.pitches.len() as f64)
            < f64::from(staff_params(staff).0 + 4)
    };
    let mut x = g.x(tick)?;
    if vi % 2 == 1
        && let Some(other) = score.voices[vi - 1].get(&tick)
    {
        let positions = |chord: &free_score::Chord, up: bool| {
            let mut heads: Vec<_> = chord
                .pitches
                .keys()
                .map(|&pitch| Head {
                    pitch,
                    diatonic: nt::spell(pitch, key, chord.flip.contains(&pitch)).diatonic(),
                    accidental: None,
                    color: ink(),
                })
                .collect();
            head_positions(0., staff, &mut heads, up)
        };
        let left = positions(other, true);
        let right = positions(c, false);
        let mut shift: f64 = 0.;
        for &(lx, ly, li) in &left {
            for &(rx, ry, ri) in &right {
                if (ly - ry).abs() <= 2. * STEP {
                    shift = shift.max(lx - rx + if li && ri { 15. } else { 28. });
                }
            }
        }
        x += shift;
    }
    Some((x, stem_up))
}

fn head_positions(
    x: f64,
    staff: usize,
    heads: &mut [Head],
    stem_up: bool,
) -> Vec<(f64, f64, bool)> {
    heads.sort_by_key(|h| h.diatonic);
    let mut placed: Vec<(f64, usize)> = Vec::new();
    let spacing = if heads.iter().any(|h| !head_y(staff, h.diatonic).1) {
        26.
    } else {
        14.
    };
    heads
        .iter()
        .map(|h| {
            let (y, inside) = head_y(staff, h.diatonic);
            let column = (0..=placed.len())
                .find(|&col| {
                    !placed
                        .iter()
                        .any(|&(py, occupied)| occupied == col && (py - y).abs() <= STEP + 0.1)
                })
                .unwrap_or(0);
            placed.push((y, column));
            (
                x + column as f64 * spacing * if stem_up { 1. } else { -1. },
                y,
                inside,
            )
        })
        .collect()
}

fn note_at(
    score: &free_score::Score,
    g: &Geometry,
    x: f64,
    y: f64,
    selected_voice: usize,
) -> Option<(usize, u32, u8)> {
    let mut best: Option<(f64, usize, u32, u8)> = None;
    for m in g.first..g.first + g.count {
        let key = g.layout.keys[m];
        for vi in 0..VOICES {
            for (&t, c) in score.voices[vi].range(g.layout.start(m)..g.layout.start(m + 1)) {
                let Some((cx, stem_up)) = chord_geometry(score, g, vi, t, c) else {
                    continue;
                };
                if (cx - x).abs() > 26. * c.pitches.len() as f64 + 12. {
                    continue;
                }
                let mut heads: Vec<_> = c
                    .pitches
                    .keys()
                    .map(|&p| Head {
                        pitch: p,
                        diatonic: nt::spell(p, key, c.flip.contains(&p)).diatonic(),
                        accidental: None,
                        color: ink(),
                    })
                    .collect();
                let positions = head_positions(cx, vi / 2, &mut heads, stem_up);
                for (h, (hx, hy, inside)) in heads.iter().zip(positions) {
                    let d = ((hx - x) / if inside { 7. } else { 12. }).powi(2)
                        + ((hy - y) / 3.5).powi(2);
                    if d <= 1.
                        && best.is_none_or(|b| {
                            d < b.0 || (d == b.0 && vi == selected_voice && b.1 != selected_voice)
                        })
                    {
                        best = Some((d, vi, t, h.pitch));
                    }
                }
            }
        }
    }
    best.map(|(_, vi, t, p)| (vi, t, p))
}

fn notes_in_rect(
    score: &free_score::Score,
    g: &Geometry,
    rect: (f64, f64, f64, f64),
) -> BTreeSet<(usize, u32, u8)> {
    let (a, b, c, d) = rect;
    let mut result = BTreeSet::new();
    for m in g.first..g.first + g.count {
        let key = g.layout.keys[m];
        for vi in 0..VOICES {
            for (&t, ch) in score.voices[vi].range(g.layout.start(m)..g.layout.start(m + 1)) {
                let Some((x, stem)) = chord_geometry(score, g, vi, t, ch) else {
                    continue;
                };
                let mut heads: Vec<_> = ch
                    .pitches
                    .keys()
                    .map(|&pitch| Head {
                        pitch,
                        diatonic: nt::spell(pitch, key, ch.flip.contains(&pitch)).diatonic(),
                        accidental: None,
                        color: ink(),
                    })
                    .collect();
                let positions = head_positions(x, vi / 2, &mut heads, stem);
                for (h, (x, y, _)) in heads.iter().zip(positions) {
                    if (a.min(c)..=a.max(c)).contains(&x) && (b.min(d)..=b.max(d)).contains(&y) {
                        result.insert((vi, t, h.pitch));
                    }
                }
            }
        }
    }
    result
}
const CONTEXT_ROWS: [&str; 10] = [
    "Sélectionner / modifier",
    "Tout sélectionner (Ctrl+A)",
    "Supprimer (Suppr)",
    "Copier (Ctrl+C)",
    "Couper (Ctrl+X)",
    "Coller (Ctrl+V)",
    "Hausser d’un demi-ton",
    "Baisser d’un demi-ton",
    "Annuler (Ctrl+Z)",
    "Aide et raccourcis (F1)",
];
const CONTEXT_H: f64 = 26.;
const CONTEXT_W: f64 = 340.;

/// Engrave one chord: heads with seconds displacement, accidentals, ledger
/// lines, a single stem with flags, and dots. Returns the head x of each
/// pitch for ties.
fn draw_chord(
    ctx: &Context,
    x: f64,
    staff: usize,
    heads: &mut [Head],
    dur: u32,
    stem_up: bool,
) -> Vec<(u8, f64, f64)> {
    let (base, bottom, lo, hi) = staff_params(staff);
    let v = nt::value(dur).unwrap_or(nt::Value {
        base: 24,
        dotted: false,
        triplet: false,
    });
    let positions = head_positions(x, staff, heads, stem_up);
    let mut out = Vec::new();
    let mut ys = Vec::new();
    let mut acc_column = 0.;
    for i in 0..heads.len() {
        let h = &heads[i];
        let (hx, y, inside) = positions[i];
        if !inside {
            label(
                ctx,
                &crate::learning::note_name(h.pitch),
                hx,
                y,
                9.,
                h.color,
                true,
                true,
            );
            out.push((h.pitch, hx, y));
            continue;
        }
        let d = h.diatonic - base;
        if !(0..=8).contains(&d) {
            for s in (d.min(0)..=d.max(8)).filter(|&s| s % 2 == 0 && !(0..=8).contains(&s)) {
                let line = bottom - f64::from(s) * STEP;
                if (lo..hi).contains(&line) {
                    rect(ctx, hx - 10., line - 0.5, 20., 1.1, h.color);
                }
            }
        }
        if let Some(a) = h.accidental {
            acc_column = if i > 0
                && heads[i - 1].accidental.is_some()
                && d - (heads[i - 1].diatonic - base) < 6
            {
                acc_column + 8.
            } else {
                0.
            };
            label(
                ctx,
                nt::accidental_glyph(a),
                x - 14. - acc_column,
                y,
                15.,
                h.color,
                true,
                false,
            );
        }
        let _ = ctx.save();
        source(ctx, h.color);
        ctx.translate(hx, y);
        ctx.rotate(-0.2);
        ctx.scale(1.25, 0.83);
        ctx.arc(0., 0., 5., 0., std::f64::consts::TAU);
        if v.base >= 48 {
            ctx.set_line_width(1.5);
            let _ = ctx.stroke();
        } else {
            let _ = ctx.fill();
        }
        let _ = ctx.restore();
        if v.dotted {
            let dy = if d % 2 == 0 { -STEP } else { 0. };
            fill_circle(ctx, hx + 10., y + dy, 1.7, h.color);
        }
        ys.push(y);
        out.push((h.pitch, hx, y));
    }
    if v.base < 96 && !ys.is_empty() {
        let (low, high) = (
            ys.iter().copied().fold(f64::MIN, f64::max),
            ys.iter().copied().fold(f64::MAX, f64::min),
        );
        let color = heads[0].color;
        let stem_x = x + if stem_up { 5.5 } else { -5.5 };
        let (from, end) = if stem_up {
            (low, (high - 26.).max(STAFF_TOP - 8.))
        } else {
            (high, (low + 26.).min(BOTTOM - 14.))
        };
        source(ctx, color);
        ctx.set_line_width(1.3);
        ctx.move_to(stem_x, from);
        ctx.line_to(stem_x, end);
        let _ = ctx.stroke();
        // Displaced chromatic heads must remain visually connected to the
        // shared stem. Do not draw over the hollow part of a half note.
        for &(hx, y, inside) in &positions {
            if inside && (hx - stem_x).abs() > 6.25 {
                ctx.move_to(stem_x, y);
                ctx.line_to(hx + (stem_x - hx).signum() * 6.0, y);
                let _ = ctx.stroke();
            }
        }
        for i in 0..nt::flags(v.base) {
            let sy = end + if stem_up { 6. } else { -6. } * f64::from(i);
            let s = if stem_up { 1. } else { -1. };
            ctx.move_to(stem_x, sy);
            ctx.curve_to(
                stem_x + 8.,
                sy + 3. * s,
                stem_x + 9.,
                sy + 8. * s,
                stem_x + 4.,
                sy + 13. * s,
            );
            let _ = ctx.stroke();
        }
    }
    out
}

fn draw_rest(
    ctx: &Context,
    x: f64,
    staff: usize,
    dur: u32,
    measure_rest: bool,
    shift: f64,
    color: Color,
) {
    let (_, bottom, ..) = staff_params(staff);
    let mid = bottom - STEP * 4. + shift;
    source(ctx, color);
    if measure_rest {
        rect(ctx, x - 7., bottom - STEP * 6. + shift, 14., 4.5, color);
        return;
    }
    let Some(v) = nt::value(dur) else {
        return;
    };
    match v.base {
        96 => rect(ctx, x - 6., bottom - STEP * 6. + shift, 12., 4., color),
        48 => rect(ctx, x - 6., mid - 4., 12., 4., color),
        24 => {
            ctx.set_line_width(2.);
            ctx.move_to(x - 2., mid - 11.);
            ctx.line_to(x + 3., mid - 5.);
            ctx.line_to(x - 2., mid + 1.);
            ctx.line_to(x + 3., mid + 6.);
            ctx.curve_to(x - 3., mid + 4., x - 3., mid + 9., x + 1., mid + 11.);
            let _ = ctx.stroke();
        }
        b => {
            let n = nt::flags(b).max(1);
            ctx.set_line_width(1.4);
            ctx.move_to(x + 4., mid - 8.);
            ctx.line_to(x - 1., mid + 4. + 4. * f64::from(n - 1));
            let _ = ctx.stroke();
            for i in 0..n {
                fill_circle(ctx, x - 1.5, mid - 6. + 6. * f64::from(i), 2.2, color);
            }
        }
    }
    if v.dotted {
        fill_circle(ctx, x + 9., mid - 2., 1.7, color);
    }
}

impl State {
    pub(crate) fn free_score_visible(&self) -> bool {
        self.screen == Screen::Play && self.free_session.free_play && self.show_staff
    }
    pub(crate) fn free_score_input_ready(&self) -> bool {
        self.free_score_visible()
            && self.popup.is_none()
            && !self.free_rhythm.free_tracks_popup
            && !self.free_rhythm.free_beat_popup
            && !self.game_help_open
            && !self.midi_input_state.midi_disconnect_visible
    }
    pub(crate) fn toggle_score_staff(&mut self) {
        if !self.close_free_score_editor() {
            self.show_staff = !self.show_staff;
        }
    }
    /// Close only the editor, retaining its draft and undo history.
    pub(crate) fn close_free_score_editor(&mut self) -> bool {
        if !self.free_score_visible() {
            return false;
        }
        self.stop_free_score_transport(false);
        self.finish_free_score_capture();
        self.free_session.free_score.cancel_pending();
        self.free_session.free_score.step_entry = false;
        self.free_session.free_score.auto_duration = false;
        self.free_session.free_score_hover = None;
        self.free_session.free_score_erase_mode = false;
        self.free_session.free_score_select_mode = false;
        self.score_clear_selection();
        self.free_session.free_score_context = None;
        self.free_session.score_guidance = None;
        self.free_session.score_import_guard = None;
        self.free_session.free_score_rectangle = None;
        self.show_staff = false;
        self.message = match self
            .free_session
            .free_score
            .save_draft(&free_score::Editor::draft_path())
        {
            Ok(()) if self.free_session.free_score.dirty() => {
                "Brouillon de partition conservé".into()
            }
            Ok(()) => "Session libre".into(),
            Err(e) => format!("Brouillon conservé en mémoire ; sauvegarde impossible : {e}"),
        };
        if let Some(w) = &self.free_session.free_score.history_warning {
            self.message = format!("{} ; historique non conservé : {w}", self.message);
        }
        true
    }
    fn free_score_geometry(&self) -> Geometry {
        let focus = self
            .free_session
            .free_score_transport
            .as_ref()
            .map_or(self.free_session.free_score.cursor, |t| t.tick());
        Geometry::new(
            self.visual_layout.stage_width,
            self.free_session.free_score.layout(),
            focus,
        )
    }
    fn free_score_panel_button(&self, i: usize) -> Rect {
        let w = (self.visual_layout.stage_width - 24.) / GROUPS.len() as f64;
        Rect {
            x: 12. + i as f64 * w,
            y: TOP + 2.,
            w: w - 4.,
            h: 24.,
        }
    }
    fn free_score_button(&self, row: usize, col: usize) -> Rect {
        let w = (self.visual_layout.stage_width - 24.) / COLS as f64;
        Rect {
            x: 12. + col as f64 * w,
            y: TOP + 30. + row as f64 * (ROW_H + 1.),
            w: w - 3.,
            h: ROW_H,
        }
    }
    fn free_score_caption(&self, act: Act) -> String {
        let e = &self.free_session.free_score;
        let t = |s: &str| self.visual_layout.theme.text(s).to_string();
        match act {
            Act::InsertMode => t("Insérer"),
            Act::SelectMode => t("Sélectionner"),
            Act::EraseMode => t("Gomme"),
            Act::DeleteNote => t("Supprimer (Suppr)"),
            Act::PrevMeasure => t("‹ Mesure"),
            Act::NextMeasure => t("Mesure ›"),
            Act::StepEntry => t(if e.step_entry {
                "Piano : saisie active"
            } else {
                "Piano pas à pas"
            }),
            Act::Accidental if self.free_session.free_score_select_mode => {
                t("Altération de saisie")
            }
            Act::Accidental => match e.accidental {
                None => t("Altération : armure"),
                Some(a) => format!("{} {}", t("Altération :"), nt::accidental_glyph(a)),
            },
            Act::Undo => t("Défaire"),
            Act::Redo => t("Rétablir"),
            Act::DeleteChord => t("Effacer accord"),
            Act::Voice => format!("{} {}", t("Voix"), e.voice() + 1),
            Act::Tie => t("Liaison"),
            Act::Enharmonic => t("Enharmonie"),
            Act::AutoDuration => t("Durée auto"),
            Act::Base(96) => t("Ronde"),
            Act::Base(48) => t("Blanche"),
            Act::Base(24) => t("Noire"),
            Act::Base(12) => t("Croche"),
            Act::Base(6) => t("Double croche"),
            Act::Base(_) => t("Triple croche"),
            Act::Dot => t("Pointée"),
            Act::Triplet => t("Triolet"),
            Act::ClearAll => t("Tout effacer"),
            Act::Discard => t("Abandonner"),
            Act::PlaybackMode => t(match e.playback_mode {
                free_score::PlaybackMode::Auto => "Lecture : auto",
                free_score::PlaybackMode::Original => "Lecture : originale",
                free_score::PlaybackMode::Notation => "Lecture : piste active",
            }),
            Act::Rhythm => e.rhythm_style.map_or_else(
                || t("Rythme : non"),
                |i| crate::free_play_styles::STYLES[i].label.into(),
            ),
            Act::Signature => {
                let l = e.layout();
                let (n, d) = l.sigs[l.measure_of(e.cursor)];
                format!("{} {n}/{d}", t("Mesure"))
            }
            Act::Play => t(if self.free_session.free_score_transport.is_some() {
                "Pause"
            } else {
                "Lecture / pause"
            }),
            Act::Stop => t("Arrêt"),
            Act::FromStart => t("Depuis début"),
            Act::TempoDown => t("Tempo −"),
            Act::TempoUp => t("Tempo +"),
            Act::Click => t("Clic"),
            Act::Loop => t("Boucle"),
            Act::VelDown => t("Vél. −"),
            Act::VelUp => t("Vél. +"),
            Act::KeyDown => t("Armure ♭"),
            Act::KeyUp => t("Armure ♯"),
            Act::Capture => t(if e.capture.is_some() {
                "Arrêter la capture"
            } else {
                "Capture continue"
            }),
            Act::LatencyDown => t("Latence −"),
            Act::LatencyUp => t("Latence +"),
            Act::Pedal => t("Pédale"),
            Act::TripletDetect => t("Triolets auto"),
            Act::Grid => format!(
                "{} {}",
                t("Quantif."),
                match e.quant_grid {
                    24 => "1/4",
                    12 => "1/8",
                    _ => "1/16",
                }
            ),
            Act::Save => t("Enregistrer"),
            Act::Open => t("Ouvrir"),
            Act::Midi => t("Exporter MIDI"),
            Act::MusicXml => t("Exporter MusicXML"),
        }
    }
    fn free_score_active(&self, act: Act) -> bool {
        let e = &self.free_session.free_score;
        let v = e.value();
        match act {
            Act::InsertMode => {
                !self.free_session.free_score_select_mode
                    && !self.free_session.free_score_erase_mode
                    && !e.step_entry
            }
            Act::EraseMode => self.free_session.free_score_erase_mode,
            Act::SelectMode => self.free_session.free_score_select_mode,
            Act::StepEntry => e.step_entry,
            Act::Accidental => e.accidental.is_some(),
            Act::AutoDuration => e.auto_duration,
            Act::Voice => e.voice() == 1,
            Act::Tie => e.chord_at(e.sel_voice, e.cursor).is_some_and(|c| c.tie),
            Act::Base(b) => v.base == b,
            Act::Dot => v.dotted,
            Act::Triplet => v.triplet,
            Act::PlaybackMode => e.score().source.is_some(),
            Act::Rhythm => e.rhythm_style.is_some(),
            Act::Play => self.free_session.free_score_transport.is_some() && e.capture.is_none(),
            Act::Click => e.click_track,
            Act::Loop => e.looping,
            Act::Capture => e.capture.is_some(),
            Act::Pedal => e.sustain,
            Act::TripletDetect => e.detect_triplets,
            _ => false,
        }
    }
    pub(crate) fn draw_free_score(&self, ctx: &Context) {
        if !self.free_score_visible() {
            return;
        }
        let e = &self.free_session.free_score;
        let score = e.score();
        let g = self.free_score_geometry();
        let layout = &g.layout;
        rounded(
            ctx,
            4.,
            TOP,
            self.visual_layout.stage_width - 8.,
            BOTTOM - TOP,
            5.,
            Color::rgba(0.96, 0.96, 0.94, 1.),
        );
        for (i, title) in GROUPS.iter().enumerate() {
            let r = self.free_score_panel_button(i);
            let translated = self.visual_layout.theme.text(title);
            let caption =
                crate::settings_ui::ellipsize(ctx, translated, 16., r.w - 10., false, false);
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x,
                r.y,
                r.w,
                r.h,
                self.visual_layout
                    .theme
                    .get(if i == self.free_session.free_score_panel {
                        "buttonAccept"
                    } else {
                        "buttonFace"
                    }),
            );
            label(
                ctx,
                &caption,
                r.x + r.w / 2.,
                r.y + r.h / 2.,
                16.,
                crate::WHITE,
                true,
                false,
            );
        }
        for (i, &act) in PANELS[self.free_session.free_score_panel]
            .iter()
            .enumerate()
        {
            let r = self.free_score_button(i / COLS, i % COLS);
            let caption = self.free_score_caption(act);
            let enabled = match act {
                Act::PlaybackMode => e.score().source.is_some(),
                Act::Undo => e.can_undo(),
                Act::Redo => e.can_redo(),
                Act::DeleteNote => self.free_session.free_score_has_selection,
                Act::DeleteChord | Act::Tie | Act::Enharmonic | Act::VelDown | Act::VelUp => {
                    self.free_session.free_score_select_mode
                        && self.free_session.free_score_has_selection
                        && e.selected_velocity().is_some()
                }
                _ => true,
            };
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x,
                r.y,
                r.w,
                r.h,
                if matches!(act, Act::ClearAll | Act::Discard) {
                    Color::rgba(0.58, 0.12, 0.12, 1.)
                } else {
                    self.visual_layout
                        .theme
                        .get(if self.free_score_active(act) {
                            "buttonAccept"
                        } else {
                            "buttonFace"
                        })
                },
            );
            let save = matches!(act, Act::Save | Act::Midi | Act::MusicXml);
            if save {
                draw_save_icon(ctx, r.x + 8., r.y + (r.h - 15.) / 2.);
            }
            label(
                ctx,
                &crate::settings_ui::ellipsize(
                    ctx,
                    &caption,
                    16.,
                    r.w - if save { 32. } else { 10. },
                    false,
                    false,
                ),
                r.x + r.w / 2. + if save { 10. } else { 0. },
                r.y + r.h / 2.,
                16.,
                if enabled {
                    crate::WHITE
                } else {
                    Color::rgba(0.7, 0.74, 0.78, 1.)
                },
                true,
                false,
            );
        }
        let play_tick = self
            .free_session
            .free_score_transport
            .as_ref()
            .map(|t| t.tick());
        let cursor = play_tick.unwrap_or(e.cursor);
        let m = layout.measure_of(cursor);
        let (n, d) = layout.sigs[m];
        let beat = nt::beat_len((n, d));
        let pos = cursor - layout.start(m);
        let key = layout.keys[m];
        let status = format!(
            "{}{} · {} {} / 128 · {n}/{d} · {} {} · {} {}{} · {} {} ({}) · {} BPM · {}{}{}{}",
            if self.free_session.free_score_erase_mode {
                self.visual_layout.theme.text("Gomme")
            } else if self.free_session.free_score_select_mode {
                self.visual_layout.theme.text("Sélection")
            } else if e.step_entry {
                self.visual_layout.theme.text("Saisie piano")
            } else {
                self.visual_layout.theme.text("Insertion")
            },
            if self.free_session.free_score_select_mode {
                format!(" ({})", self.free_session.free_score_selection.len())
            } else {
                String::new()
            },
            self.visual_layout.theme.text("Mesure"),
            m + 1,
            self.visual_layout.theme.text("Armure"),
            match key {
                0 => "0".to_string(),
                k if k > 0 => format!("{k}♯"),
                k => format!("{}♭", -k),
            },
            self.visual_layout.theme.text("temps"),
            pos / beat + 1,
            if pos.is_multiple_of(beat) {
                String::new()
            } else {
                format!("+{}/{}", pos % beat, beat)
            },
            self.visual_layout.theme.text("Voix"),
            e.voice() + 1,
            self.visual_layout.theme.text(if e.staff() == 0 {
                "main droite"
            } else {
                "main gauche"
            }),
            e.bpm(),
            crate::learning::note_name(e.selected_pitch),
            e.selected_velocity()
                .map_or(String::new(), |v| format!(" v{v}")),
            if e.latency_ms > 0 {
                format!(
                    " · {} {} ms",
                    self.visual_layout.theme.text("latence"),
                    e.latency_ms
                )
            } else {
                String::new()
            },
            if let Some(c) = &e.capture {
                format!(
                    " · ● {} {}",
                    self.visual_layout.theme.text("capture"),
                    c.count()
                )
            } else if e.dirty() {
                format!(" - {}", self.visual_layout.theme.text("non sauvegardée"))
            } else {
                String::new()
            }
        );
        let status = if let Some((track, ch)) = e.score().active_track {
            format!(
                "{} {}/{} · {status}",
                self.visual_layout.theme.text("Piste"),
                u32::from(track) + 1,
                ch + 1
            )
        } else {
            status
        };
        label(
            ctx,
            &status,
            self.visual_layout.stage_width / 2.,
            272.,
            crate::fitted_size(
                ctx,
                &status,
                12.,
                self.visual_layout.stage_width - 30.,
                false,
            ),
            ink(),
            true,
            false,
        );
        // Cursor column, as wide as the active value.
        if let Some(x) = g.x(cursor) {
            let (_, w) = g.inner(m);
            let span = if play_tick.is_some() {
                2.
            } else {
                (f64::from(e.duration) / f64::from(layout.len(m)) * w).max(6.)
            };
            rect(
                ctx,
                x - 6.,
                STAFF_TOP,
                (span + 6.).min(g.right - x + 6.),
                BOTTOM - STAFF_TOP - 18.,
                Color::rgba(
                    0.30,
                    0.62,
                    0.94,
                    if e.capture.is_some() { 0.30 } else { 0.18 },
                ),
            );
        }
        // Staves, clefs, key and time signatures, barlines.
        for staff in 0..2 {
            let (_, bottom, ..) = staff_params(staff);
            label(
                ctx,
                if staff == 0 { "Sol" } else { "Fa" },
                24.,
                bottom - 16.,
                15.,
                ink(),
                true,
                true,
            );
            for line in 0..5 {
                rect(
                    ctx,
                    g.left - 12.,
                    bottom - f64::from(line) * STEP * 2.,
                    g.right - g.left + 12.,
                    0.9,
                    ink(),
                );
            }
            let draw_key = |x0: f64, k: i8| {
                let pos = if k > 0 { SHARP_POS } else { FLAT_POS };
                for (i, &p) in pos
                    .iter()
                    .take(usize::from(k.unsigned_abs().min(7)))
                    .enumerate()
                {
                    let d = p - if staff == 0 { 0 } else { 2 };
                    label(
                        ctx,
                        if k > 0 { "♯" } else { "♭" },
                        x0 + 7. * i as f64,
                        bottom - f64::from(d) * STEP,
                        16.,
                        ink(),
                        true,
                        false,
                    );
                }
            };
            draw_key(46., layout.keys[g.first]);
            for mm in g.first..g.first + g.count {
                let mx = g.measure_x(mm);
                rect(
                    ctx,
                    mx - 0.5,
                    bottom - STEP * 8.,
                    1.,
                    STEP * 8. + 0.9,
                    ink(),
                );
                let mut x = mx + 6.;
                if g.key_change(mm) {
                    draw_key(x + 2., layout.keys[mm]);
                    x += 7. * f64::from(layout.keys[mm].unsigned_abs()) + 6.;
                }
                if g.shows_time(mm) {
                    let (n, d) = layout.sigs[mm];
                    label(
                        ctx,
                        &n.to_string(),
                        x + 8.,
                        bottom - STEP * 6.,
                        17.,
                        ink(),
                        true,
                        true,
                    );
                    label(
                        ctx,
                        &d.to_string(),
                        x + 8.,
                        bottom - STEP * 2.,
                        17.,
                        ink(),
                        true,
                        true,
                    );
                }
            }
            rect(
                ctx,
                g.right - 0.5,
                bottom - STEP * 8.,
                1.5,
                STEP * 8. + 0.9,
                ink(),
            );
        }
        // Voices, measure by measure.
        let mut tie_starts: Vec<(f64, f64, bool, Color, f64)> = Vec::new();
        for mm in g.first..g.first + g.count {
            let acc = accidentals(score, layout, mm);
            let key = layout.keys[mm];
            let (start, len) = (layout.start(mm), layout.len(mm));
            for vi in 0..VOICES {
                let staff = vi / 2;
                let items = nt::staff_voice_items(score, layout, vi, mm);
                let two = score.voices[staff * 2 + 1]
                    .range(start..start + len)
                    .next()
                    .is_some();
                let shift = match (two, vi % 2) {
                    (false, _) => 0.,
                    (true, 0) => -8.,
                    _ => 8.,
                };
                let base_color = if vi % 2 == 0 {
                    ink()
                } else {
                    second_voice_ink()
                };
                let marks = tuplet_marks(&items);
                let mut bracket: Option<f64> = None;
                for (it, mark) in items.iter().zip(marks) {
                    let Some(x) = g.x(it.start) else {
                        continue;
                    };
                    if mark.0 {
                        bracket = Some(x);
                    }
                    let Some(c) = it.chord else {
                        if it.visible {
                            let (x0, w) = g.inner(mm);
                            let rx = if it.measure_rest { x0 + w / 2. } else { x + 2. };
                            draw_rest(ctx, rx, staff, it.dur, it.measure_rest, shift, base_color);
                        }
                        if mark.1
                            && let Some(bx) = bracket.take()
                        {
                            self.draw_tuplet(ctx, bx, x + 6., staff, vi % 2 == 1 && two);
                        }
                        continue;
                    };
                    let Some((x, stem_up)) = chord_geometry(score, &g, vi, it.start, c) else {
                        continue;
                    };
                    let mut heads: Vec<Head> = c
                        .pitches
                        .keys()
                        .map(|&p| Head {
                            pitch: p,
                            diatonic: nt::spell(p, key, c.flip.contains(&p)).diatonic(),
                            accidental: acc.get(&(vi, it.start, p)).copied().flatten(),
                            color: if (play_tick.is_none()
                                && self.free_session.free_score_has_selection
                                && self
                                    .free_session
                                    .free_score_selection
                                    .contains(&(vi, it.start, p)))
                                || play_tick
                                    .is_some_and(|t| t >= it.start && t < it.start + c.duration)
                            {
                                selected_ink()
                            } else {
                                base_color
                            },
                        })
                        .collect();
                    let placed = draw_chord(ctx, x, staff, &mut heads, c.duration, stem_up);
                    if let Some((nt_tick, next)) = score.tie_target(vi, it.start) {
                        let end_x = g
                            .x(nt_tick)
                            .map_or(g.measure_x(mm) + g.measure_w() - 4., |x| x - 6.);
                        for &(p, hx, y) in &placed {
                            if next.pitches.contains_key(&p) {
                                tie_starts.push((hx + 6., end_x, stem_up, base_color, y));
                            }
                        }
                    }
                    if mark.1
                        && let Some(bx) = bracket.take()
                    {
                        self.draw_tuplet(ctx, bx, x + 6., staff, !stem_up);
                    }
                }
            }
        }
        for (x0, x1, below, color, y) in tie_starts {
            let dy = if below { 7. } else { -7. };
            let y = y + dy * 0.6;
            source(ctx, color);
            ctx.set_line_width(1.2);
            ctx.move_to(x0, y);
            ctx.curve_to(
                x0 + (x1 - x0) * 0.3,
                y + dy,
                x0 + (x1 - x0) * 0.7,
                y + dy,
                x1,
                y,
            );
            let _ = ctx.stroke();
        }
        if let Some(t) = play_tick {
            if let Some(x) = g.x(t) {
                rect(
                    ctx,
                    x - 1.,
                    STAFF_TOP,
                    2.,
                    BOTTOM - STAFF_TOP - 18.,
                    selected_ink(),
                );
            }
        } else if let Some(x) = g.x(e.cursor) {
            if !self.free_session.free_score_select_mode
                && !self.free_session.free_score_erase_mode
                && self.free_session.free_score_context.is_none()
                && !e.step_entry
                && let Some((mx, my)) = self.free_session.free_score_hover
                && let Some((tick, staff, pitch, diatonic)) =
                    Self::score_entry_target(e, &g, mx, my)
                && note_at(score, &g, mx, my, e.sel_voice).is_none()
                && let Some(hx) = g.x(tick)
            {
                let (hy, _) = head_y(staff, diatonic);
                let problem = insertion_problem(e, tick, staff, e.duration, e.voice());
                let valid = problem.is_none();
                let c = if valid {
                    Color::rgba(0.08, 0.36, 0.85, 0.48)
                } else {
                    Color::rgba(0.8, 0.15, 0.12, 0.6)
                };
                source(ctx, c);
                ctx.set_line_width(1.6);
                ctx.arc(hx, hy, 5., 0., std::f64::consts::TAU);
                let _ = ctx.stroke();
                let m = layout.measure_of(tick);
                let beat = nt::beat_len(layout.sigs[m]);
                let relative = tick - layout.start(m);
                let caption = format!(
                    "{} : {} · {} {}{}",
                    self.visual_layout.theme.text(problem.unwrap_or("Insérer")),
                    crate::learning::note_name(pitch),
                    self.visual_layout.theme.text("temps"),
                    relative / beat + 1,
                    if relative.is_multiple_of(beat) {
                        String::new()
                    } else {
                        format!("+{}/{}", relative % beat, beat)
                    }
                );
                let width = (self.visual_layout.stage_width - 32.).min(700.);
                let caption =
                    crate::settings_ui::ellipsize(ctx, &caption, 13., width, false, false);
                label(
                    ctx,
                    &caption,
                    hx.clamp(
                        width / 2. + 16.,
                        self.visual_layout.stage_width - width / 2. - 16.,
                    ),
                    STAFF_TOP + 4.,
                    13.,
                    c,
                    true,
                    false,
                );
            }
            if !self.free_session.free_score_select_mode
                && !self.free_session.free_score_erase_mode
                && self.free_session.free_score_context.is_none()
                && !e.step_entry
                && self
                    .free_session
                    .free_score_hover
                    .and_then(|(mx, my)| Self::score_entry_target(e, &g, mx, my))
                    .is_none()
                && !e
                    .chord_at(e.sel_voice, e.cursor)
                    .is_some_and(|c| c.pitches.contains_key(&e.selected_pitch))
            {
                let spelling = nt::spell(e.selected_pitch, key, false);
                let mut heads = [Head {
                    pitch: e.selected_pitch,
                    diatonic: spelling.diatonic(),
                    accidental: (spelling.alter != nt::key_alter(key, spelling.step))
                        .then_some(spelling.alter),
                    color: Color::rgba(0.08, 0.36, 0.85, 0.40),
                }];
                draw_chord(ctx, x, e.staff(), &mut heads, e.duration, true);
            }
            for p in e.pending() {
                let s = nt::spell(p, key, false);
                let mut heads = [Head {
                    pitch: p,
                    diatonic: s.diatonic(),
                    accidental: (s.alter != nt::key_alter(key, s.step)).then_some(s.alter),
                    color: selected_ink(),
                }];
                draw_chord(
                    ctx,
                    x,
                    free_score::staff_for(p),
                    &mut heads,
                    e.duration,
                    true,
                );
            }
        }
        if self.free_session.free_score_erase_mode
            && self.free_session.free_score_context.is_none()
            && let Some((mx, my)) = self.free_session.free_score_hover
            && let Some((vi, t, p)) = note_at(score, &g, mx, my, e.sel_voice)
            && let Some(ch) = e.chord_at(vi, t)
            && let Some((x, stem)) = chord_geometry(score, &g, vi, t, ch)
        {
            let key = layout.keys[layout.measure_of(t)];
            let mut heads: Vec<_> = ch
                .pitches
                .keys()
                .map(|&pitch| Head {
                    pitch,
                    diatonic: nt::spell(pitch, key, ch.flip.contains(&pitch)).diatonic(),
                    accidental: None,
                    color: ink(),
                })
                .collect();
            let positions = head_positions(x, vi / 2, &mut heads, stem);
            if let Some((_, (x, y, _))) = heads.iter().zip(positions).find(|(h, _)| h.pitch == p) {
                source(ctx, Color::rgba(0.78, 0.12, 0.10, 1.));
                ctx.set_line_width(2.);
                ctx.arc(x, y, 9., 0., std::f64::consts::TAU);
                let _ = ctx.stroke();
                label(
                    ctx,
                    "×",
                    x + 13.,
                    y - 10.,
                    18.,
                    Color::rgba(0.78, 0.12, 0.10, 1.),
                    true,
                    true,
                );
            }
        }
        let catalog = &self.visual_layout.theme.catalog;
        let instructions = if self.free_session.free_score_erase_mode {
            catalog
                .text("Gomme : cliquez sur une note pour la supprimer · Échap : quitter")
                .to_owned()
        } else if self.free_session.free_score_select_mode {
            format!(
                "{} · {} · {} · {} · F1",
                self.free_session.free_score_selection.len(),
                catalog.text("Sélection"),
                catalog.text("Clic droit"),
                catalog.text("Supprimer (Suppr)")
            )
        } else if e.step_entry {
            format!(
                "{} · {} · F1",
                catalog.text("Piano pas à pas"),
                catalog.text("Relâchez toutes les touches")
            )
        } else {
            format!(
                "{} · {} · {} · F1",
                catalog.text("Insérer"),
                catalog.text("Clic gauche"),
                catalog.text("Clic droit")
            )
        };
        let message = if self.message.is_empty() || self.message == "Session libre" {
            instructions
        } else {
            catalog.score_message(&self.message)
        };
        let text = crate::settings_ui::ellipsize(
            ctx,
            &message,
            13.,
            self.visual_layout.stage_width - 36.,
            false,
            false,
        );
        label(
            ctx,
            &text,
            self.visual_layout.stage_width / 2.,
            BOTTOM - 9.,
            13.,
            ink(),
            true,
            false,
        );
        if let Some((x, y, u, v)) = self.free_session.free_score_rectangle {
            rect(
                ctx,
                x.min(u),
                y.min(v),
                (x - u).abs(),
                (y - v).abs(),
                Color::rgba(0.08, 0.36, 0.85, 0.17),
            );
            source(ctx, selected_ink());
            ctx.set_line_width(1.);
            ctx.rectangle(x.min(u), y.min(v), (x - u).abs(), (y - v).abs());
            let _ = ctx.stroke();
        }
        if let Some((x, y)) = self.free_session.free_score_context {
            rounded(
                ctx,
                x,
                y,
                CONTEXT_W,
                CONTEXT_ROWS.len() as f64 * CONTEXT_H,
                5.,
                Color::rgba(0.12, 0.17, 0.24, 1.),
            );
            for (i, caption) in CONTEXT_ROWS.iter().enumerate() {
                let enabled = self.score_context_enabled(i);
                let hovered = self
                    .free_session
                    .free_score_hover
                    .and_then(|(mx, my)| self.score_context_row(mx, my))
                    == Some(i);
                let yy = y + CONTEXT_H * i as f64;
                rect(
                    ctx,
                    x + 3.,
                    yy + 2.,
                    CONTEXT_W - 6.,
                    CONTEXT_H - 4.,
                    if hovered {
                        Color::rgba(0.11, 0.37, 0.70, 1.)
                    } else {
                        Color::rgba(0.22, 0.29, 0.38, 1.)
                    },
                );
                if hovered {
                    source(ctx, crate::WHITE);
                    ctx.set_line_width(1.5);
                    ctx.rectangle(x + 4., yy + 3., CONTEXT_W - 8., CONTEXT_H - 6.);
                    let _ = ctx.stroke();
                }
                label(
                    ctx,
                    &crate::settings_ui::ellipsize(
                        ctx,
                        self.visual_layout.theme.text(caption),
                        14.,
                        CONTEXT_W - 18.,
                        false,
                        false,
                    ),
                    x + CONTEXT_W / 2.,
                    yy + CONTEXT_H / 2.,
                    14.,
                    if enabled {
                        crate::WHITE
                    } else {
                        Color::rgba(0.55, 0.59, 0.63, 1.)
                    },
                    true,
                    false,
                );
            }
        }
    }

    fn draw_tuplet(&self, ctx: &Context, x0: f64, x1: f64, staff: usize, below: bool) {
        let (_, bottom, ..) = staff_params(staff);
        let y = if below { bottom + 14. } else { bottom - 46. };
        let hook = if below { -4. } else { 4. };
        source(ctx, ink());
        ctx.set_line_width(1.);
        ctx.move_to(x0 - 6., y + hook);
        ctx.line_to(x0 - 6., y);
        ctx.line_to(x1, y);
        ctx.line_to(x1, y + hook);
        let _ = ctx.stroke();
        let mid = (x0 - 6. + x1) / 2.;
        rect(
            ctx,
            mid - 5.,
            y - 5.,
            10.,
            10.,
            Color::rgba(0.96, 0.96, 0.94, 1.),
        );
        label(ctx, "3", mid, y, 10., ink(), true, true);
    }
    fn score_entry_target(
        e: &free_score::Editor,
        g: &Geometry,
        x: f64,
        y: f64,
    ) -> Option<(u32, usize, u8, i16)> {
        let tick = g.tick_at(x, e.grid())?;
        let (staff, d) = diatonic_at(y)?;
        if !head_y(staff, d).1 {
            return None;
        }
        let key = g.layout.keys[g.layout.measure_of(tick)];
        let alter = e
            .accidental
            .unwrap_or_else(|| nt::key_alter(key, d.rem_euclid(7) as u8));
        Some((tick, staff, nt::pitch_of(d, alter)?, d))
    }
    pub(crate) fn score_refusal(&mut self, reason: &str, target: Option<EntryTarget>) {
        self.message = reason.into();
        self.free_session.score_guidance = Some(ScoreGuidance {
            reason: reason.into(),
            target,
        });
    }
    fn score_context_enabled(&self, row: usize) -> bool {
        match row {
            2 | 3 | 4 | 6 | 7 => self.free_session.free_score_has_selection,
            5 => !self.free_session.free_score_clipboard.is_empty(),
            8 => self.free_session.free_score.can_undo(),
            _ => row < CONTEXT_ROWS.len(),
        }
    }
    pub(crate) fn score_context_row(&self, x: f64, y: f64) -> Option<usize> {
        let (cx, cy) = self.free_session.free_score_context?;
        ((cx..cx + CONTEXT_W).contains(&x)
            && (cy..cy + CONTEXT_ROWS.len() as f64 * CONTEXT_H).contains(&y))
        .then(|| ((y - cy) / CONTEXT_H).floor() as usize)
        .filter(|&row| self.score_context_enabled(row))
    }
    fn score_erase_mode(&mut self) {
        self.stop_free_score_transport(true);
        self.score_set_mode(false);
        self.free_session.free_score_erase_mode = true;
        self.free_session.free_score_panel = 0;
    }
    pub(crate) fn score_clear_selection(&mut self) {
        self.free_session.free_score_selection.clear();
        self.free_session.free_score_has_selection = false;
    }
    fn score_sync_selection(&mut self) {
        let e = &self.free_session.free_score;
        self.free_session
            .free_score_selection
            .retain(|&(vi, t, p)| {
                e.chord_at(vi, t)
                    .is_some_and(|c| c.pitches.contains_key(&p))
            });
        self.free_session.free_score_has_selection =
            !self.free_session.free_score_selection.is_empty();
    }
    fn score_single_selection(&mut self) {
        self.score_clear_selection();
        let e = &self.free_session.free_score;
        if e.selected_velocity().is_some() {
            self.free_session.free_score_selection.insert((
                e.sel_voice,
                e.cursor,
                e.selected_pitch,
            ));
            self.free_session.free_score_has_selection = true;
        }
    }
    fn score_choose_notes(
        &mut self,
        notes: BTreeSet<(usize, u32, u8)>,
        focus: Option<(usize, u32, u8)>,
    ) {
        self.free_session.free_score_erase_mode = false;
        self.free_session.free_score_select_mode = true;
        self.free_session.free_score.step_entry = false;
        self.free_session.free_score.auto_duration = false;
        self.free_session.free_score_selection = notes;
        self.score_sync_selection();
        let e = &self.free_session.free_score;
        let active = (e.sel_voice, e.cursor, e.selected_pitch);
        let geometry = self.free_score_geometry();
        if let Some((vi, t, p)) = focus
            .filter(|n| self.free_session.free_score_selection.contains(n))
            .or_else(|| {
                self.free_session
                    .free_score_selection
                    .contains(&active)
                    .then_some(active)
            })
            .or_else(|| {
                self.free_session
                    .free_score_selection
                    .iter()
                    .find(|n| geometry.in_page(geometry.layout.measure_of(n.1)))
                    .copied()
                    .or_else(|| {
                        self.free_session
                            .free_score_selection
                            .iter()
                            .next()
                            .copied()
                    })
            })
        {
            self.free_session.free_score.select_note(vi, t, p);
        }
        self.message.clear();
    }
    fn score_select_all(&mut self) {
        let notes = self
            .free_session
            .free_score
            .score()
            .voices
            .iter()
            .enumerate()
            .flat_map(|(vi, v)| {
                v.iter()
                    .flat_map(move |(&t, c)| c.pitches.keys().map(move |&p| (vi, t, p)))
            })
            .collect();
        self.score_choose_notes(notes, None);
    }
    fn score_copy_selection(&mut self, cut: bool) {
        let notes = &self.free_session.free_score_selection;
        if notes.is_empty() {
            self.score_refusal("Sélectionnez des notes à copier", None);
            return;
        }
        self.free_session.free_score_clipboard = self.free_session.free_score.copy_notes(notes);
        if cut {
            self.score_delete_selection();
            self.message = "Sélection coupée · Ctrl+V pour coller".into();
        } else {
            self.message = format!("{} note(s) copiée(s) · Ctrl+V pour coller", notes.len());
        }
    }
    fn score_paste(&mut self) {
        self.stop_free_score_transport(true);
        match self
            .free_session
            .free_score
            .paste_notes(&self.free_session.free_score_clipboard)
        {
            Ok(notes) => {
                let n = notes.len();
                self.score_choose_notes(notes, None);
                self.message = format!("{n} note(s) collée(s)");
            }
            Err(err) => self.score_refusal(err, None),
        }
    }
    fn score_delete_selection(&mut self) {
        let notes = self.free_session.free_score_selection.clone();
        let n = self.free_session.free_score.delete_notes(&notes);
        self.score_clear_selection();
        if n == 0 {
            self.score_refusal("Sélectionnez une note à supprimer", None);
        } else {
            self.message = format!("{n} note(s) supprimée(s) · Ctrl+Z pour annuler");
        }
    }
    fn score_transpose_selection(&mut self, delta: i16) {
        self.stop_free_score_transport(true);
        let notes = self.free_session.free_score_selection.clone();
        if notes.is_empty() {
            self.score_refusal("Sélectionnez des notes à transposer", None);
            return;
        }
        match self.free_session.free_score.transpose_notes(&notes, delta) {
            Ok(moved) => {
                self.score_choose_notes(moved, None);
            }
            Err(err) => self.score_refusal(err, None),
        }
    }
    pub(crate) fn score_escape(&mut self) -> bool {
        if !self.free_score_visible() {
            return false;
        }
        if self.free_session.free_score_context.take().is_some() {
            return true;
        }
        if self.free_session.free_score_erase_mode {
            self.score_set_mode(false);
            return true;
        }
        if self.free_session.free_score_rectangle.take().is_some()
            || self.free_session.free_score_has_selection
        {
            self.score_clear_selection();
            self.message.clear();
            return true;
        }
        false
    }
    pub(crate) fn score_modified_click(&mut self, x: f64, y: f64, mods: gdk::ModifierType) -> bool {
        if !self.free_score_input_ready()
            || !(STAFF_TOP..BOTTOM - 20.).contains(&y)
            || self.free_session.free_score_context.is_some()
        {
            return false;
        }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        if !ctrl && !shift {
            return false;
        }
        self.stop_free_score_transport(true);
        let e = &self.free_session.free_score;
        let g = self.free_score_geometry();
        let mut notes = self.free_session.free_score_selection.clone();
        if let Some(n) = note_at(e.score(), &g, x, y, e.sel_voice) {
            if shift {
                let (lo, hi) = (e.cursor.min(n.1), e.cursor.max(n.1));
                for (vi, v) in e.score().voices.iter().enumerate() {
                    for (&t, c) in v.range(lo..=hi) {
                        notes.extend(c.pitches.keys().map(|&p| (vi, t, p)));
                    }
                }
            } else if !notes.remove(&n) {
                notes.insert(n);
            }
            self.score_choose_notes(notes, Some(n));
        }
        true
    }
    pub(crate) fn score_right_click(&mut self, x: f64, y: f64) -> bool {
        if !self.free_score_input_ready() || !(TOP..BOTTOM).contains(&y) {
            return false;
        }
        self.stop_free_score_transport(true);
        let e = &self.free_session.free_score;
        let g = self.free_score_geometry();
        if let Some(n) = note_at(e.score(), &g, x, y, e.sel_voice) {
            if !self.free_session.free_score_selection.contains(&n) {
                self.score_choose_notes(BTreeSet::from([n]), Some(n));
            }
        } else if let Some(t) = g.tick_at(x, e.grid())
            && y >= STAFF_TOP
        {
            let staff = diatonic_at(y).map_or(e.staff(), |(s, _)| s);
            let p = e.selected_pitch;
            self.free_session.free_score.entry_seek(t, staff, p);
            self.score_clear_selection();
        }
        self.free_session.free_score_context = Some((
            x.clamp(
                6.,
                (self.visual_layout.stage_width - CONTEXT_W - 6.).max(6.),
            ),
            y.clamp(TOP, BOTTOM - CONTEXT_ROWS.len() as f64 * CONTEXT_H - 8.),
        ));
        self.free_session.free_score_hover = None;
        true
    }
    pub(crate) fn score_drag_start(&self, x: f64, y: f64) -> bool {
        self.free_score_input_ready()
            && self.free_session.free_score_select_mode
            && self.free_session.free_score_context.is_none()
            && (STAFF_TOP..BOTTOM - 20.).contains(&y)
            && x >= self.free_score_geometry().left
    }
    pub(crate) fn score_drag_update(&mut self, area: (f64, f64, f64, f64)) {
        self.free_session.free_score_rectangle = Some(area);
    }
    pub(crate) fn score_drag_finish(&mut self) {
        if let Some(area) = self.free_session.free_score_rectangle.take() {
            let notes = notes_in_rect(
                self.free_session.free_score.score(),
                &self.free_score_geometry(),
                area,
            );
            self.score_choose_notes(notes, None);
        }
    }
    fn score_set_mode(&mut self, select: bool) {
        self.free_session.free_score_erase_mode = false;
        self.free_session.free_score_select_mode = select;
        self.free_session.free_score_hover = None;
        let e = &mut self.free_session.free_score;
        e.cancel_pending();
        e.step_entry = false;
        e.auto_duration = false;
        if select {
            e.select(e.cursor);
        }
        if select {
            self.score_single_selection();
        } else {
            self.score_clear_selection();
        }
        self.free_session.free_score_context = None;
        self.message = String::new();
    }
    pub(crate) fn score_header_click(&mut self, x: f64, y: f64) -> bool {
        if !self.free_score_visible() || self.popup.is_some() {
            return false;
        }
        let ui = &self.visual_layout.free_play_header;
        let action = if ui.record.hit(x, y) {
            Act::Play
        } else if ui.speed_down.hit(x, y) {
            Act::TempoDown
        } else if ui.speed_up.hit(x, y) {
            Act::TempoUp
        } else if ui.style.hit(x, y) {
            Act::Click
        } else {
            return false;
        };
        self.free_rhythm.free_beat_popup = false;
        self.free_rhythm.free_tracks_popup = false;
        self.free_rhythm.free_track_editor = None;
        self.free_score_action(action);
        true
    }
    pub(crate) fn free_score_click(&mut self, x: f64, y: f64) -> bool {
        if !self.free_score_visible()
            || (!(TOP..BOTTOM).contains(&y) && self.free_session.free_score_context.is_none())
            || self.free_rhythm.free_tracks_popup
            || self.free_rhythm.free_beat_popup
            || self.popup.is_some()
        {
            return false;
        }
        if self.free_session.free_score_context.is_some() {
            let row = self.score_context_row(x, y);
            let disabled = self
                .free_session
                .free_score_context
                .and_then(|(cx, cy)| {
                    ((cx..cx + CONTEXT_W).contains(&x)
                        && (cy..cy + CONTEXT_ROWS.len() as f64 * CONTEXT_H).contains(&y))
                    .then(|| ((y - cy) / CONTEXT_H) as usize)
                })
                .filter(|&i| !self.score_context_enabled(i));
            self.free_session.free_score_context = None;
            if let Some(i) = disabled {
                let reason = match i {
                    5 => "Presse-papiers de partition vide",
                    8 => "Aucune modification à annuler",
                    _ => "Sélectionnez une note existante",
                };
                self.score_refusal(reason, None);
            }
            if let Some(row) = row {
                match row {
                    0 => self.score_set_mode(true),
                    1 => self.score_select_all(),
                    2 => self.score_delete_selection(),
                    3 => self.score_copy_selection(false),
                    4 => self.score_copy_selection(true),
                    5 => self.score_paste(),
                    6 => self.score_transpose_selection(1),
                    7 => self.score_transpose_selection(-1),
                    8 => self.free_score_action(Act::Undo),
                    9 => self.free_session.free_score_help_requested = true,
                    _ => {}
                }
            }
            return true;
        }
        if let Some(i) = (0..GROUPS.len()).find(|&i| self.free_score_panel_button(i).hit(x, y)) {
            if i == GROUPS.len() - 1 {
                self.free_session.free_score_help_requested = true;
            } else if i == GROUPS.len() - 2 {
                if self.free_session.free_score.capture.is_some() {
                    self.stop_free_score_transport(true);
                }
                self.free_session.free_score_command = Some(ScoreCommand::Tracks);
            } else {
                self.free_session.free_score_panel = i;
            }
            return true;
        }
        if let Some(act) = PANELS[self.free_session.free_score_panel]
            .iter()
            .enumerate()
            .find(|&(i, _)| self.free_score_button(i / COLS, i % COLS).hit(x, y))
            .map(|(_, a)| *a)
        {
            self.free_score_action(act);
            return true;
        }
        // Blank toolbar space is not a staff click.
        if y < STAFF_TOP {
            return true;
        }
        let g = self.free_score_geometry();
        if self.free_session.free_score_transport.is_some()
            || self.free_session.free_score.capture.is_some()
        {
            self.stop_free_score_transport(true);
        }
        if self.free_session.free_score_erase_mode {
            let e = &self.free_session.free_score;
            if let Some(note) = note_at(e.score(), &g, x, y, e.sel_voice) {
                self.free_session
                    .free_score
                    .delete_notes(&BTreeSet::from([note]));
                self.score_clear_selection();
                self.message = "Note supprimée · Ctrl+Z pour annuler".into();
            } else {
                self.message.clear();
            }
            return true;
        }
        let e = &self.free_session.free_score;
        let select = self.free_session.free_score_select_mode;
        let piano = e.step_entry;
        let target = Self::score_entry_target(e, &g, x, y);
        if let Some((vi, t, p)) = note_at(e.score(), &g, x, y, e.sel_voice) {
            let different_accidental = !select
                && !piano
                && e.accidental.is_some()
                && target.is_some_and(|(tick, staff, pitch, d)| {
                    tick == t
                        && staff == vi / 2
                        && pitch != p
                        && nt::spell(
                            p,
                            g.layout.keys[g.layout.measure_of(t)],
                            e.chord_at(vi, t).is_some_and(|c| c.flip.contains(&p)),
                        )
                        .diatonic()
                            == d
                });
            if !different_accidental {
                let e = &mut self.free_session.free_score;
                if select {
                    e.select_note(vi, t, p);
                    self.free_session.free_score_selection = BTreeSet::from([(vi, t, p)]);
                    self.free_session.free_score_has_selection = true;
                } else if piano {
                    e.entry_seek(t, vi / 2, p);
                } else {
                    let duration = e.duration;
                    e.select_note(vi, t, p);
                    e.duration = duration;
                    self.free_session.free_score_selection = BTreeSet::from([(vi, t, p)]);
                    self.free_session.free_score_has_selection = true;
                }
                self.message.clear();
                return true;
            }
        }
        if select {
            if let Some(tick) = g.tick_at(x, e.grid()) {
                let e = &mut self.free_session.free_score;
                e.entry_seek(
                    tick,
                    diatonic_at(y).map_or(e.staff(), |(staff, _)| staff),
                    e.selected_pitch,
                );
            }
            self.score_clear_selection();
            self.message.clear();
            return true;
        }
        if piano {
            if let Some((tick, staff, pitch, _)) = target {
                self.free_session.free_score.entry_seek(tick, staff, pitch);
                self.message.clear();
            }
            return true;
        }
        if let Some((tick, staff, pitch, d)) = target {
            let old = e.note_count();
            let e = &mut self.free_session.free_score;
            match e.insert_on_staff(tick, staff, pitch, d) {
                Err(err) => self.score_refusal(err, Some((tick, staff, pitch, d))),
                Ok(()) => {
                    self.free_session.free_score_selection =
                        BTreeSet::from([(e.sel_voice, tick, pitch)]);
                    self.free_session.free_score_has_selection = true;
                    self.message.clear();
                    if e.note_count() != old
                        && let Some(audio) = &self.audio_state.synth
                    {
                        audio.preview(
                            self.audio_state.global_instrument.effective(0, false),
                            pitch,
                        );
                    }
                }
            }
        }
        true
    }
    fn free_score_action(&mut self, act: Act) {
        use Act::*;
        match act {
            Save | Midi | MusicXml | ClearAll | Discard => {
                self.stop_free_score_transport(true);
                self.free_session.free_score_command = Some(match act {
                    Save => ScoreCommand::Save,
                    Midi => ScoreCommand::Midi,
                    MusicXml => ScoreCommand::MusicXml,
                    ClearAll => ScoreCommand::Clear,
                    _ => ScoreCommand::Discard,
                });
                return;
            }
            EraseMode => {
                self.score_erase_mode();
                return;
            }
            InsertMode | SelectMode => {
                self.stop_free_score_transport(false);
                self.score_set_mode(act == SelectMode);
                return;
            }
            PlaybackMode => {
                self.stop_free_score_transport(false);
                let e = &mut self.free_session.free_score;
                if e.score().source.is_none() {
                    self.score_refusal("Aucune lecture originale disponible", None);
                } else {
                    e.cycle_playback_mode();
                    self.message = match e.playback_mode {
                        free_score::PlaybackMode::Auto => {
                            "Lecture automatique : conserve les pistes et applique les modifications"
                        }
                        free_score::PlaybackMode::Original => {
                            "Lecture originale : modifications ignorées"
                        }
                        free_score::PlaybackMode::Notation => "Lecture de la notation de la piste active",
                    }
                    .into();
                }
                return;
            }
            Play => {
                if self.free_session.free_score.capture.is_some() {
                    self.stop_free_score_transport(false);
                } else {
                    self.toggle_free_score_transport(false);
                }
                return;
            }
            Stop => {
                self.stop_free_score_transport(false);
                return;
            }
            FromStart => {
                self.toggle_free_score_transport(true);
                return;
            }
            Capture => {
                self.toggle_free_score_capture();
                return;
            }
            _ => {}
        }
        self.stop_free_score_transport(true);
        if act == DeleteNote && self.free_session.free_score_has_selection {
            self.score_delete_selection();
            return;
        }
        if self.free_session.free_score_selection.len() > 1 {
            let v = self.free_session.free_score.value();
            let duration = match act {
                Base(b) => Some(
                    nt::compose(b, v.dotted, v.triplet).or_else(|| nt::compose(b, false, false)),
                ),
                Dot => Some(nt::compose(v.base, !v.dotted, false)),
                Triplet => Some(nt::compose(v.base, false, !v.triplet)),
                _ => None,
            };
            if let Some(d) = duration {
                match d.ok_or("Durée non représentable").and_then(|d| {
                    self.free_session
                        .free_score
                        .resize_notes(&self.free_session.free_score_selection, d)
                }) {
                    Ok(()) => self.message = "Durée de la sélection modifiée".into(),
                    Err(e) => self.score_refusal(e, None),
                }
                return;
            }
            if matches!(act, DeleteChord | Tie | Enharmonic | VelDown | VelUp) {
                self.score_refusal(
                    "Sélection multiple : cette commande exige une note ou un accord unique",
                    None,
                );
                return;
            }
        }
        let select = self.free_session.free_score_select_mode;
        let edit = select
            && self.free_session.free_score_has_selection
            && self.free_session.free_score.selected_velocity().is_some();
        let e = &mut self.free_session.free_score;
        let previous_duration = e.duration;
        let result: Result<(), &'static str> = match act {
            PrevMeasure => {
                e.move_measure(-1);
                Ok(())
            }
            NextMeasure => {
                e.move_measure(1);
                Ok(())
            }
            StepEntry => {
                if self.free_session.free_recorder.recording() {
                    Err("Arrêtez l’enregistrement avant la saisie de partition.")
                } else {
                    e.cancel_pending();
                    e.step_entry = !e.step_entry;
                    self.free_session.free_score_erase_mode = false;
                    self.free_session.free_score_select_mode = false;
                    if !e.step_entry {
                        e.auto_duration = false;
                    }
                    Ok(())
                }
            }
            Accidental if select => Err("Altération de saisie : utilisez le mode Insérer"),
            Accidental => {
                e.cycle_accidental();
                Ok(())
            }
            Undo => {
                e.undo();
                Ok(())
            }
            Redo => {
                e.redo();
                Ok(())
            }
            DeleteNote if edit => {
                e.remove_selected();
                Ok(())
            }
            DeleteChord if edit => {
                e.delete();
                Ok(())
            }
            Voice => {
                e.set_voice(1 - e.voice());
                Ok(())
            }
            Tie if edit => e.toggle_tie(),
            Enharmonic if edit => e.flip_enharmonic(),
            DeleteNote | DeleteChord | Tie | Enharmonic => {
                Err("Sélectionnez une note avec le mode Sélectionner / modifier")
            }
            AutoDuration => {
                e.cancel_pending();
                e.auto_duration = !e.auto_duration;
                if e.auto_duration {
                    e.step_entry = true;
                    self.free_session.free_score_erase_mode = false;
                    self.free_session.free_score_select_mode = false;
                }
                Ok(())
            }
            Base(b) if !select || edit => e.choose_base_for(b, edit),
            Dot if !select || edit => e.toggle_dot_for(edit),
            Triplet if !select || edit => e.toggle_triplet_for(edit),
            Base(_) | Dot | Triplet => Err("Sélectionnez une note pour modifier sa durée"),
            ClearAll | Discard => unreachable!("confirmation required"),
            PlaybackMode => unreachable!("playback mode handled above"),
            Rhythm => {
                e.cycle_rhythm();
                Ok(())
            }
            Signature => e.cycle_signature(),
            TempoDown => {
                e.adjust_bpm(-5);
                Ok(())
            }
            TempoUp => {
                e.adjust_bpm(5);
                Ok(())
            }
            Click => {
                e.click_track = !e.click_track;
                if e.click_track {
                    e.rhythm_style = None;
                }
                Ok(())
            }
            Loop => {
                e.looping = !e.looping;
                Ok(())
            }
            VelDown if edit => e.adjust_velocity(-5),
            VelUp if edit => e.adjust_velocity(5),
            VelDown | VelUp => Err("Sélectionnez une note pour modifier sa vélocité"),
            KeyDown => e.adjust_key(-1),
            KeyUp => e.adjust_key(1),
            LatencyDown => {
                e.latency_ms = e.latency_ms.saturating_sub(5);
                Ok(())
            }
            LatencyUp => {
                e.latency_ms = (e.latency_ms + 5).min(500);
                Ok(())
            }
            Pedal => {
                e.sustain = !e.sustain;
                Ok(())
            }
            TripletDetect => {
                e.detect_triplets = !e.detect_triplets;
                Ok(())
            }
            Grid => {
                e.quant_grid = match e.quant_grid {
                    6 => 12,
                    12 => 24,
                    _ => 6,
                };
                Ok(())
            }
            Save => unreachable!("save dialog required"),
            Open => {
                if self.free_session.free_score.capture.is_none() {
                    self.free_session.free_score.request_open = true;
                }
                Ok(())
            }
            Midi | MusicXml => unreachable!("export dialog required"),
            InsertMode | SelectMode | EraseMode | Play | Stop | FromStart | Capture => Ok(()),
        };
        if select && matches!(act, PrevMeasure | NextMeasure | Voice | Undo | Redo) {
            self.score_single_selection();
        }
        if matches!(
            act,
            ClearAll | Discard | DeleteChord | StepEntry | AutoDuration
        ) {
            self.score_clear_selection();
        }
        if !select && matches!(act, PrevMeasure | NextMeasure | Voice | Undo | Redo) {
            self.free_session.free_score.duration = previous_duration;
            self.score_clear_selection();
        }
        if let Err(err) = result {
            self.score_refusal(err, None);
        } else if !matches!(act, Save | Open | Midi | MusicXml) {
            self.message.clear();
        }
    }
    pub(crate) fn free_score_key(
        &mut self,
        key: gdk::Key,
        mods: gdk::ModifierType,
        physical: bool,
    ) -> bool {
        if !self.free_score_input_ready() {
            return false;
        }
        self.free_session.free_score_context = None;
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = mods.contains(gdk::ModifierType::ALT_MASK);
        use gdk::Key as K;
        if physical && self.free_session.free_score_keys.contains(&key) {
            return true;
        }
        if ctrl && shift && matches!(key, K::e | K::E) {
            self.score_erase_mode();
            if physical {
                self.free_session.free_score_keys.insert(key);
            }
            return true;
        }
        if self.free_session.free_score_erase_mode && matches!(key, K::Return | K::KP_Enter) {
            self.score_refusal("Gomme active : utilisez le mode Insérer", None);
            return true;
        }
        if ctrl && !shift && matches!(key, K::c | K::C | K::x | K::X | K::v | K::V) {
            if matches!(key, K::v | K::V) {
                self.score_paste();
            } else {
                self.score_copy_selection(matches!(key, K::x | K::X));
            }
            if physical {
                self.free_session.free_score_keys.insert(key);
            }
            return true;
        }
        if ctrl && matches!(key, K::a | K::A) {
            self.stop_free_score_transport(true);
            self.score_select_all();
            if physical {
                self.free_session.free_score_keys.insert(key);
            }
            return true;
        }
        if self.free_session.free_score_has_selection
            && matches!(key, K::Delete | K::BackSpace)
            && !ctrl
        {
            self.stop_free_score_transport(true);
            self.score_delete_selection();
            if physical {
                self.free_session.free_score_keys.insert(key);
            }
            return true;
        }
        if self.free_session.free_score_selection.len() > 1
            && matches!(key, K::Up | K::Down)
            && !alt
        {
            self.score_transpose_selection(if key == K::Up {
                if ctrl { 12 } else { 1 }
            } else {
                if ctrl { -12 } else { -1 }
            });
            if physical {
                self.free_session.free_score_keys.insert(key);
            }
            return true;
        }
        if self.free_session.free_score_selection.len() > 1 {
            let act = match key {
                K::d | K::D if ctrl => Some(Act::Dot),
                K::t | K::T if ctrl => Some(Act::Triplet),
                K::plus | K::KP_Add | K::minus | K::KP_Subtract if !ctrl => {
                    let order = [3, 6, 12, 24, 48, 96];
                    let i = order
                        .iter()
                        .position(|&b| b == self.free_session.free_score.value().base)
                        .unwrap_or(3);
                    Some(Act::Base(
                        order[if matches!(key, K::plus | K::KP_Add) {
                            (i + 1).min(5)
                        } else {
                            i.saturating_sub(1)
                        }],
                    ))
                }
                _ => None,
            };
            if let Some(act) = act {
                self.free_score_action(act);
                if physical {
                    self.free_session.free_score_keys.insert(key);
                }
                return true;
            }
            if ctrl && matches!(key, K::l | K::L | K::e | K::E | K::Delete | K::BackSpace) {
                self.score_refusal("Cette commande nécessite une sélection unique", None);
                return true;
            }
        }
        if key == K::Tab {
            if physical {
                self.free_session.free_score_keys.insert(key);
            }
            self.stop_free_score_transport(false);
            self.score_set_mode(!self.free_session.free_score_select_mode);
            self.free_session.free_score_panel = 0;
            return true;
        }
        if key == K::space {
            if physical {
                self.free_session.free_score_keys.insert(key);
            }
            if self.free_session.free_score.capture.is_some() {
                self.stop_free_score_transport(false);
            } else {
                self.toggle_free_score_transport(ctrl);
            }
            return true;
        }
        if key == K::Insert {
            if physical {
                self.free_session.free_score_keys.insert(key);
            }
            self.toggle_free_score_capture();
            return true;
        }
        let ctrl_letter = ctrl
            && matches!(
                key,
                K::z | K::Z
                    | K::y
                    | K::Y
                    | K::l
                    | K::L
                    | K::t
                    | K::T
                    | K::d
                    | K::D
                    | K::e
                    | K::E
                    | K::k
                    | K::K
                    | K::m
                    | K::M
                    | K::s
                    | K::S
                    | K::o
                    | K::O
                    | K::x
                    | K::X
                    | K::_1
                    | K::_2
                    | K::KP_1
                    | K::KP_2
            );
        if !ctrl_letter
            && !matches!(
                key,
                K::Left
                    | K::Right
                    | K::Up
                    | K::Down
                    | K::Page_Up
                    | K::Page_Down
                    | K::Home
                    | K::End
                    | K::Delete
                    | K::BackSpace
                    | K::Return
                    | K::KP_Enter
                    | K::plus
                    | K::minus
                    | K::KP_Add
                    | K::KP_Subtract
            )
        {
            return false;
        }
        if physical {
            self.free_session.free_score_keys.insert(key);
        }
        self.free_session.free_score_hover = None;
        match key {
            K::s | K::S => {
                self.stop_free_score_transport(true);
                self.free_session.free_score_command = Some(ScoreCommand::Save);
                return true;
            }
            K::o | K::O => {
                self.stop_free_score_transport(true);
                self.free_session.free_score.request_open = true;
                return true;
            }
            K::m | K::M | K::x | K::X if shift || matches!(key, K::x | K::X) => {
                self.stop_free_score_transport(true);
                self.free_session.free_score_command = Some(if matches!(key, K::x | K::X) {
                    ScoreCommand::MusicXml
                } else {
                    ScoreCommand::Midi
                });
                return true;
            }
            _ => {}
        }
        let page = self.free_score_geometry().count as i32;
        self.stop_free_score_transport(true);
        let select = self.free_session.free_score_select_mode;
        let edit = select
            && self.free_session.free_score_has_selection
            && self.free_session.free_score.selected_velocity().is_some();
        let e = &mut self.free_session.free_score;
        let previous_duration = e.duration;
        macro_rules! done {
            ($e:expr) => {{
                $e;
                Ok::<(), &'static str>(())
            }};
        }
        let result = match key {
            K::z | K::Z => done!(e.undo()),
            K::y | K::Y => done!(e.redo()),
            K::l | K::L if edit => e.toggle_tie(),
            K::e | K::E if !edit => Err("Sélectionnez une note à modifier"),
            K::l | K::L => Err("Sélectionnez une note à lier"),
            K::t | K::T if !select || edit => e.toggle_triplet_for(edit),
            K::d | K::D if !select || edit => e.toggle_dot_for(edit),
            K::t | K::T | K::d | K::D => Err("Sélectionnez une note pour modifier sa durée"),
            K::e | K::E => e.flip_enharmonic(),
            K::k | K::K => e.adjust_key(if shift { -1 } else { 1 }),
            K::m | K::M => e.cycle_signature(),
            K::_1 | K::KP_1 => done!(e.set_voice(0)),
            K::_2 | K::KP_2 => done!(e.set_voice(1)),
            K::Left | K::Right if alt => done!(e.jump_chord(key == K::Right, true)),
            K::Left | K::Right if ctrl => done!(e.jump_chord(key == K::Right, false)),
            K::Left | K::Right if !select => {
                let delta = if key == K::Right {
                    i64::from(e.duration)
                } else {
                    -i64::from(e.duration)
                };
                let tick =
                    (i64::from(e.cursor) + delta).clamp(0, i64::from(e.layout().end() - 1)) as u32;
                done!(e.entry_seek(tick, e.staff(), e.selected_pitch))
            }
            K::Left => done!(e.step(false)),
            K::Right => done!(e.step(true)),
            K::Up | K::Down if alt => done!(e.cycle_stack(key == K::Up)),
            K::Up | K::Down => {
                let direction = if key == K::Up { 1 } else { -1 };
                let delta = if ctrl {
                    12 * direction
                } else if shift {
                    direction
                } else {
                    let layout = e.layout();
                    let key = layout.keys[layout.measure_of(e.cursor)];
                    let flipped = edit
                        && e.chord_at(e.sel_voice, e.cursor)
                            .is_some_and(|c| c.flip.contains(&e.selected_pitch));
                    let d = nt::spell(e.selected_pitch, key, flipped).diatonic() + direction;
                    let alter = nt::key_alter(key, d.rem_euclid(7) as u8);
                    nt::pitch_of(d, alter).map_or(0, |p| i16::from(p) - i16::from(e.selected_pitch))
                };
                if edit {
                    e.move_selected(delta)
                } else if select {
                    Err("Sélectionnez une note à modifier")
                } else {
                    done!(e.move_pitch(delta))
                }
            }
            K::Page_Up => done!(e.move_measure(if ctrl { -page } else { -1 })),
            K::Page_Down => done!(e.move_measure(if ctrl { page } else { 1 })),
            K::Home => done!(if ctrl {
                e.select(0)
            } else {
                e.measure_edge(false)
            }),
            K::End => done!(if ctrl {
                let end = e.end_tick();
                e.select(end)
            } else {
                e.measure_edge(true)
            }),
            K::Delete | K::BackSpace if !edit => {
                Err("Sélectionnez une note avant de la supprimer (Tab)")
            }
            K::Delete | K::BackSpace => done!(if ctrl {
                e.delete()
            } else {
                e.remove_selected()
            }),
            K::Return | K::KP_Enter if select => {
                Err("Sélection active : Tab pour insérer des notes")
            }
            K::Return | K::KP_Enter if e.step_entry => {
                Err("Saisie piano active : jouez une note ou un accord")
            }
            K::Return | K::KP_Enter => e.insert_keyboard(!shift),
            K::minus | K::KP_Subtract if ctrl => done!(e.adjust_bpm(-5)),
            K::plus | K::KP_Add if ctrl => done!(e.adjust_bpm(5)),
            K::minus | K::KP_Subtract | K::plus | K::KP_Add => {
                let longer = matches!(key, K::plus | K::KP_Add);
                let v = e.value();
                let order = [3u32, 6, 12, 24, 48, 96];
                let i = order.iter().position(|&b| b == v.base).unwrap_or(2);
                let next = if longer {
                    order[(i + 1).min(order.len() - 1)]
                } else {
                    order[i.saturating_sub(1)]
                };
                if select && !edit {
                    Err("Sélectionnez une note pour modifier sa durée")
                } else {
                    e.choose_base_for(next, edit)
                }
            }
            _ => return false,
        };
        if select
            && matches!(
                key,
                K::Left
                    | K::Right
                    | K::Page_Up
                    | K::Page_Down
                    | K::Home
                    | K::End
                    | K::_1
                    | K::_2
                    | K::KP_1
                    | K::KP_2
                    | K::z
                    | K::Z
                    | K::y
                    | K::Y
            )
            || (select && alt && matches!(key, K::Up | K::Down))
        {
            self.free_session.free_score_selection.clear();
            if e.selected_velocity().is_some() {
                self.free_session.free_score_selection.insert((
                    e.sel_voice,
                    e.cursor,
                    e.selected_pitch,
                ));
            }
            self.free_session.free_score_has_selection =
                !self.free_session.free_score_selection.is_empty();
        }
        if edit && matches!(key, K::Up | K::Down) && !alt {
            self.free_session.free_score_selection =
                BTreeSet::from([(e.sel_voice, e.cursor, e.selected_pitch)]);
        }
        if ctrl && matches!(key, K::Delete | K::BackSpace) {
            self.free_session.free_score_selection.clear();
            self.free_session.free_score_has_selection = false;
        }
        if !select
            && matches!(
                key,
                K::Left
                    | K::Right
                    | K::Up
                    | K::Down
                    | K::Page_Up
                    | K::Page_Down
                    | K::Home
                    | K::End
                    | K::Return
                    | K::KP_Enter
                    | K::_1
                    | K::_2
                    | K::KP_1
                    | K::KP_2
                    | K::z
                    | K::Z
                    | K::y
                    | K::Y
            )
        {
            self.free_session.free_score_selection.clear();
            self.free_session.free_score_has_selection = false;
        }
        if !select
            && matches!(
                key,
                K::Left
                    | K::Right
                    | K::Page_Up
                    | K::Page_Down
                    | K::Home
                    | K::End
                    | K::_1
                    | K::_2
                    | K::KP_1
                    | K::KP_2
            )
        {
            e.duration = previous_duration;
        }
        if let Err(err) = result {
            let target = if matches!(key, K::Return | K::KP_Enter) && !select && !e.step_entry {
                let l = e.layout();
                Some((
                    e.cursor,
                    e.staff(),
                    e.selected_pitch,
                    nt::spell(e.selected_pitch, l.keys[l.measure_of(e.cursor)], false).diatonic(),
                ))
            } else {
                None
            };
            self.score_refusal(err, target);
        } else {
            self.message.clear();
        }
        true
    }
    pub(crate) fn free_score_attack(&mut self, pitch: u8, velocity: u8) {
        if !self.free_score_visible() || self.free_session.free_recorder.recording() {
            return;
        }
        if self.free_session.free_score.capture.is_some() {
            self.free_score_capture_attack(pitch, velocity);
        } else if self.free_score_input_ready()
            && self.free_session.free_score_transport.is_none()
            && !self.free_session.free_score_select_mode
            && !self.free_session.free_score_erase_mode
        {
            self.free_session.free_score.attack(pitch, velocity);
        }
    }
    pub(crate) fn free_score_reconcile(&mut self) {
        if !self.free_score_visible() || self.free_session.free_recorder.recording() {
            self.free_session.free_score.cancel_pending();
            if !self.free_score_visible() {
                self.free_session.free_score.step_entry = false;
                self.free_session.free_score.auto_duration = false;
                self.free_session.free_score_erase_mode = false;
                self.free_session.free_score_select_mode = false;
                self.score_clear_selection();
                self.free_session.free_score_context = None;
                self.free_session.free_score_rectangle = None;
                self.free_session.score_guidance = None;
                self.free_session.score_import_guard = None;
            }
            if self.free_session.free_score.capture.is_some() {
                self.stop_free_score_transport(false);
                self.finish_free_score_capture();
            }
            return;
        }
        if self.free_session.free_score.capture.is_some() {
            self.free_score_capture_sync();
            return;
        }
        if !self.free_score_input_ready() {
            self.free_session.free_score.cancel_pending();
            return;
        }
        if self.pressed.is_empty()
            && !self
                .midi_pressed
                .iter()
                .any(|&(ch, _)| !crate::synth::EXTERNAL_PERCUSSION_LANES.contains(&ch) && ch != 9)
            && let Err(e) = self.free_session.free_score.finish_chord()
        {
            self.score_refusal(e, None);
        }
    }
    fn save_free_score_document(&mut self) {
        if self.free_session.free_score.capture.is_some() {
            return;
        }
        self.message = match self
            .free_session
            .free_score
            .save_document_in(&free_score::Editor::scores_dir())
        {
            Ok(path) => format!("Partition enregistrée : {}", path.display()),
            Err(e) => format!("Sauvegarde impossible : {e}"),
        };
    }
    pub(crate) fn open_free_score_path(&mut self, path: &std::path::Path) {
        self.stop_free_score_transport(false);
        if crate::retro_input::is_retro(path) {
            self.free_session.score_import_guard =
                Some(self.free_session.free_score.score().clone());
            self.start_retro(path, crate::retro_input::Intent::Score, Default::default());
            return;
        }
        self.free_session.score_import_guard = None;
        if self
            .library_data
            .retro_job
            .as_ref()
            .is_some_and(|j| j.intent == crate::retro_input::Intent::Score)
        {
            self.library_data.retro_job = None;
        }
        if self
            .library_data
            .retro_pending
            .as_ref()
            .is_some_and(|(_, i, _)| *i == crate::retro_input::Intent::Score)
        {
            self.library_data.retro_pending = None;
        }
        self.message = match self.free_session.free_score.open_path(path) {
            Ok(msg) => {
                remember_score_folder(path);
                self.score_set_mode(false);
                self.free_session.free_score_panel = 0;
                msg
            }
            Err(e) => {
                let msg = format!("Ouverture impossible : {e}");
                self.score_refusal(&msg, None);
                msg
            }
        };
    }
    pub(crate) fn complete_retro_score(&mut self, path: &std::path::Path, bytes: &[u8]) {
        let guard = self.free_session.score_import_guard.take();
        if !self.free_score_visible()
            || guard.as_ref() != Some(self.free_session.free_score.score())
        {
            self.score_refusal("La partition a changé. Rouvrez le fichier.", None);
            return;
        }
        match self
            .free_session
            .free_score
            .import_bytes(bytes, "retro.mid")
        {
            Ok(msg) => {
                remember_score_folder(path);
                self.score_set_mode(false);
                self.free_session.free_score_panel = 0;
                self.message = msg;
            }
            Err(e) => self.score_refusal(&format!("Ouverture impossible : {e}"), None),
        }
    }
    fn export_free_score(&mut self, xml: bool, path: &std::path::Path) {
        if self.free_session.free_recorder.recording() {
            self.message = "Arrêtez l’enregistrement avant d’exporter.".into();
            return;
        }
        if self.free_session.free_score.pending().next().is_some()
            || self.free_session.free_score.capture.is_some()
        {
            self.message = "Relâchez les touches avant d’exporter.".into();
            return;
        }
        let bpm = self.free_session.free_score.bpm();
        let program = self.audio_state.global_instrument.effective(0, false);
        let result = (|| -> Result<std::path::PathBuf, String> {
            let bytes = if xml {
                self.free_session.free_score.musicxml(bpm, program)
            } else {
                self.free_session.free_score.midi(bpm, program)
            }
            .map_err(str::to_owned)?;
            // Validate the exact bytes before publication: playback parse,
            // and for MusicXML the same sounding notes as the direct MIDI.
            let smf = if xml {
                crate::musicxml::to_smf(&bytes).map_err(|e| e.to_string())?
            } else {
                bytes.clone()
            };
            let parsed = crate::midi::parse(&smf, "Session libre").map_err(|e| e.to_string())?;
            if xml {
                let sig = |s: &crate::midi::Song| {
                    let mut v: Vec<_> = s
                        .notes
                        .iter()
                        .map(|n| {
                            (
                                n.pitch,
                                n.velocity,
                                (n.start * 1e3).round() as i64,
                                (n.end * 1e3).round() as i64,
                            )
                        })
                        .collect();
                    v.sort_unstable();
                    v
                };
                if sig(&parsed)
                    != crate::free_score_tracks::notation_signature(
                        self.free_session.free_score.score(),
                        program,
                    )?
                {
                    return Err("validation MusicXML : notes différentes de la partition".into());
                }
            }
            crate::persistence::publish_named(path, &bytes).map_err(|e| e.to_string())
        })();
        match result {
            Ok(path) => {
                self.schedule_library_scan();
                self.message = format!("Partition exportée : {}", path.display());
            }
            Err(e) => self.message = format!("Export impossible : {e}"),
        }
    }
}

pub(crate) fn show_score_guidance(
    state: &std::rc::Rc<std::cell::RefCell<State>>,
    window: &gtk4::ApplicationWindow,
    guide: ScoreGuidance,
) {
    use gtk4::prelude::*;
    let (catalog, reason, options) = {
        let mut s = state.borrow_mut();
        s.release_desktop_inputs();
        crate::modal::set_palette(window, &s.visual_layout.theme_name);
        let cat = crate::i18n::Catalog::load(s.visual_layout.theme.catalog.locale);
        let e = &s.free_session.free_score;
        let mut opts = Vec::new();
        let mut reason = guide.reason.clone();
        if let Some((tick, staff, pitch, d)) = guide.target
            && let Some(problem) = insertion_problem(e, tick, staff, e.duration, e.voice())
        {
            reason = problem.into();
            // Only offer choices which actually fit. Applying a choice
            // changes the entry tool/caret, never existing music.
            if let Some(shorter) = nt::VALUES.into_iter().find(|&v| {
                v < e.duration && insertion_problem(e, tick, staff, v, e.voice()).is_none()
            }) {
                opts.push((
                    "Choisir une durée plus courte",
                    Some((tick, staff, pitch, d, shorter, e.voice())),
                    false,
                ));
            }
            if insertion_problem(e, tick, staff, e.duration, 1 - e.voice()).is_none() {
                opts.push((
                    "Utiliser l’autre voix",
                    Some((tick, staff, pitch, d, e.duration, 1 - e.voice())),
                    false,
                ));
            }
            if let Some(c) = e.chord_at(staff * 2 + e.voice(), tick)
                && c.duration != e.duration
                && insertion_problem(e, tick, staff, c.duration, e.voice()).is_none()
            {
                opts.push((
                    "Utiliser la durée de l’accord",
                    Some((tick, staff, pitch, d, c.duration, e.voice())),
                    false,
                ));
            }
            let l = e.layout();
            let next = l.start(l.measure_of(tick) + 1);
            if next < l.end() && insertion_problem(e, next, staff, e.duration, e.voice()).is_none()
            {
                opts.push((
                    "Aller à la mesure suivante",
                    Some((next, staff, pitch, d, e.duration, e.voice())),
                    false,
                ));
            }
        }
        if guide.reason.starts_with("Sélectionnez")
            || guide.reason.starts_with("Sélection multiple")
            || guide.reason.starts_with("Cette commande nécessite")
        {
            opts.push(("Sélectionner / modifier", None, true));
        } else if guide.reason.starts_with("Gomme active")
            || guide.reason.starts_with("Sélection active")
            || guide.reason.starts_with("Saisie piano active")
            || guide.reason.starts_with("Altération de saisie")
        {
            opts.push(("Insérer", None, false));
        }
        (cat, reason, opts)
    };
    let modal = crate::modal::Modal::new(window, catalog.text("Action impossible"), 720, 340);
    let box_ = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    let text = gtk4::Label::new(Some(&catalog.score_message(&reason)));
    text.set_wrap(true);
    text.set_xalign(0.);
    text.add_css_class("heading");
    box_.append(&text);
    let hint_key = if !options.is_empty() && guide.target.is_some() {
        "Choisissez une solution, puis cliquez sur la portée ou appuyez sur Entrée."
    } else if guide.reason.contains("Presse-papiers") {
        "Sélectionner les notes à copier : Ctrl+C · Coller dans un espace libre."
    } else if guide.reason.starts_with("Sélectionnez")
        || guide.reason.starts_with("Sélection multiple")
        || guide.reason.starts_with("Cette commande nécessite")
    {
        "Cliquez sur une note existante."
    } else if guide.reason.starts_with("Collage impossible") {
        "Désélectionner et placer le curseur."
    } else if guide.reason.contains("liaison") || guide.reason.contains("identique ne suit") {
        "Pour une liaison, ajoutez la même note juste après."
    } else if guide.reason.contains("enregistrement") {
        "Arrêtez l’enregistrement avant la saisie de partition."
    } else if guide.reason.starts_with("Ouverture impossible") {
        "Ouvrez un fichier compatible non endommagé."
    } else if guide.reason.contains("Durée") || guide.reason.contains("franchiraient") {
        "Choisissez une durée puis cliquez sur la portée."
    } else {
        "Aucune modification appliquée. Consultez l’aide (F1) pour les commandes."
    };
    let hint = gtk4::Label::new(Some(catalog.text(hint_key)));
    hint.set_wrap(true);
    hint.set_xalign(0.);
    box_.append(&hint);
    for (caption, target, select) in options {
        let b = gtk4::Button::with_label(catalog.text(caption));
        b.connect_clicked({
            let m = modal.clone();
            let state = std::rc::Rc::downgrade(state);
            move |_| {
                if let Some(state) = state.upgrade() {
                    let mut s = state.borrow_mut();
                    s.score_set_mode(select);
                    if let Some((t, staff, p, _d, duration, voice)) = target {
                        let e = &mut s.free_session.free_score;
                        e.set_voice(voice);
                        e.entry_seek(t, staff, p);
                        e.duration = duration;
                    }
                    s.message.clear();
                }
                m.close();
            }
        });
        box_.append(&b);
    }
    let help = gtk4::Button::with_label(catalog.text("Aide (F1)"));
    help.connect_clicked({
        let m = modal.clone();
        let state = std::rc::Rc::downgrade(state);
        let window = window.downgrade();
        move |_| {
            m.dismiss();
            if let (Some(s), Some(w)) = (state.upgrade(), window.upgrade()) {
                fn find(w: &gtk4::Widget) -> Option<gtk4::DrawingArea> {
                    if let Ok(d) = w.clone().downcast::<gtk4::DrawingArea>() {
                        return Some(d);
                    }
                    let mut child = w.first_child();
                    while let Some(c) = child {
                        if let Some(d) = find(&c) {
                            return Some(d);
                        }
                        child = c.next_sibling();
                    }
                    None
                }
                if let Some(d) = w.child().and_then(|c| find(&c)) {
                    show_score_help(&s, &d, &w);
                }
            }
        }
    });
    box_.append(&help);
    let b = gtk4::Button::with_label(catalog.text("Fermer"));
    b.connect_clicked({
        let m = modal.clone();
        move |_| m.close()
    });
    box_.append(&b);
    let scroll = gtk4::ScrolledWindow::builder()
        .child(&box_)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .min_content_height(260)
        .build();
    modal.set_child(&scroll);
    modal.present();
}
/// Exact event editor for a part, including notes not representable in the
/// two-staff notation. Time fields are seconds, not quantized score ticks.
fn show_score_events(
    state: &std::rc::Rc<std::cell::RefCell<State>>,
    drawing: &gtk4::DrawingArea,
    window: &gtk4::ApplicationWindow,
    id: free_score::TrackId,
    page: usize,
) {
    use gtk4::prelude::*;
    let (catalog, snapshot, loaded) = {
        let s = state.borrow();
        let score = s.free_session.free_score.score();
        (
            crate::i18n::Catalog::load(s.visual_layout.theme.catalog.locale),
            score.clone(),
            crate::free_score_tracks::ExactTrack::load(score, id),
        )
    };
    let track = match loaded {
        Ok(t) => std::rc::Rc::new(t),
        Err(e) => {
            state.borrow_mut().score_refusal(e, None);
            return;
        }
    };
    let pages = track.notes.len().div_ceil(32).max(1);
    let page = page.min(pages - 1);
    let offset = page * 32;
    let title = format!(
        "{} · {} {}/{}",
        catalog.text("Notes exactes"),
        catalog.text("Piste"),
        u32::from(id.0) + 1,
        id.1 + 1
    );
    let modal = crate::modal::Modal::new(window, &title, 720, 480);
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    let hint = gtk4::Label::new(Some(catalog.text(
        "Modifiez chaque note sans arrondir les autres. Les temps sont exprimés en secondes.",
    )));
    hint.set_wrap(true);
    hint.set_xalign(0.);
    content.append(&hint);
    let pager = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    for (caption, target, enabled) in [
        ("Précédent", page.saturating_sub(1), page > 0),
        ("Suivant", (page + 1).min(pages - 1), page + 1 < pages),
    ] {
        let b = gtk4::Button::with_label(catalog.text(caption));
        b.set_sensitive(enabled);
        b.connect_clicked({
            let m = modal.clone();
            let state = std::rc::Rc::downgrade(state);
            let drawing = drawing.downgrade();
            let window = window.downgrade();
            move |_| {
                m.dismiss();
                if let (Some(s), Some(d), Some(w)) =
                    (state.upgrade(), drawing.upgrade(), window.upgrade())
                {
                    show_score_events(&s, &d, &w, id, target);
                }
            }
        });
        pager.append(&b);
    }
    pager.append(&gtk4::Label::new(Some(&format!(
        "{}/{} · {} {}",
        page + 1,
        pages,
        track.notes.len(),
        catalog.text("notes")
    ))));
    content.append(&pager);
    let names = track
        .notes
        .iter()
        .skip(offset)
        .take(32)
        .enumerate()
        .map(|(i, n)| {
            format!(
                "{} · {:.3} s · {} ({})",
                offset + i + 1,
                track.clock.seconds_at_tick(n.start as f64),
                crate::learning::note_name(n.pitch),
                n.pitch
            )
        })
        .collect::<Vec<_>>();
    let refs = names.iter().map(String::as_str).collect::<Vec<_>>();
    let chooser = gtk4::DropDown::from_strings(&refs);
    chooser.set_widget_name("synthesis-exact-note");
    content.append(&chooser);
    let grid = gtk4::Grid::builder()
        .row_spacing(8)
        .column_spacing(12)
        .build();
    let limit = track
        .notes
        .iter()
        .map(|n| track.clock.seconds_at_tick(n.end as f64))
        .fold(3600., f64::max)
        + 3600.;
    let start = gtk4::SpinButton::with_range(0., limit, 0.001);
    start.set_digits(6);
    start.set_widget_name("synthesis-exact-start");
    let length = gtk4::SpinButton::with_range(0.000001, limit, 0.001);
    length.set_digits(6);
    length.set_widget_name("synthesis-exact-length");
    let pitch = gtk4::SpinButton::with_range(0., 127., 1.);
    pitch.set_widget_name("synthesis-exact-pitch");
    let velocity = gtk4::SpinButton::with_range(1., 127., 1.);
    velocity.set_widget_name("synthesis-exact-velocity");
    for (i, (caption, input)) in [
        ("Début (secondes)", &start),
        ("Durée (secondes)", &length),
        ("Hauteur MIDI", &pitch),
        ("Vélocité", &velocity),
    ]
    .into_iter()
    .enumerate()
    {
        let label = gtk4::Label::new(Some(catalog.text(caption)));
        label.set_xalign(0.);
        grid.attach(&label, 0, i as i32, 1, 1);
        input.set_hexpand(true);
        grid.attach(input, 1, i as i32, 1, 1);
    }
    content.append(&grid);
    let update = {
        let track = track.clone();
        let start = start.clone();
        let length = length.clone();
        let pitch = pitch.clone();
        let velocity = velocity.clone();
        move |index: u32| {
            if let Some(n) = track.notes.get(offset.saturating_add(index as usize)) {
                let a = track.clock.seconds_at_tick(n.start as f64);
                let b = track.clock.seconds_at_tick(n.end as f64);
                start.set_value(a);
                length.set_value((b - a).max(0.000001));
                pitch.set_value(f64::from(n.pitch));
                velocity.set_value(f64::from(n.velocity));
            } else {
                start.set_value(0.);
                length.set_value(0.5);
                pitch.set_value(60.);
                velocity.set_value(90.);
            }
        }
    };
    update(chooser.selected());
    chooser.connect_selected_notify(move |c| update(c.selected()));
    let feedback = gtk4::Label::new(None);
    feedback.set_wrap(true);
    feedback.set_xalign(0.);
    content.append(&feedback);
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    for (caption, kind) in [("Appliquer", 0), ("Ajouter une note", 1), ("Supprimer", 2)] {
        let b = gtk4::Button::with_label(catalog.text(caption));
        b.set_sensitive(kind == 1 || !track.notes.is_empty());
        if kind == 2 {
            b.add_css_class("destructive-action");
        }
        b.connect_clicked({
            let m = modal.clone();
            let state = std::rc::Rc::downgrade(state);
            let drawing = drawing.downgrade();
            let window = window.downgrade();
            let track = track.clone();
            let snapshot = snapshot.clone();
            let start = start.clone();
            let length = length.clone();
            let pitch = pitch.clone();
            let velocity = velocity.clone();
            let chooser = chooser.clone();
            let feedback = feedback.clone();
            let catalog = crate::i18n::Catalog::load(catalog.locale);
            move |_| {
                let Some(state) = state.upgrade() else {
                    return;
                };
                if !state
                    .borrow()
                    .free_session
                    .free_score
                    .score()
                    .normalized_eq(&snapshot)
                {
                    feedback.set_text(catalog.text("La partition a changé. Rouvrez le fichier."));
                    return;
                }
                let old = (kind != 1).then(|| offset.saturating_add(chooser.selected() as usize));
                for field in [&start, &length, &pitch, &velocity] {
                    field.update();
                }
                let new = (kind != 2).then(|| {
                    let a = start.value();
                    let duration = length.value();
                    let previous = old.and_then(|i| track.notes.get(i));
                    let same_start = previous.is_some_and(|n| {
                        (track.clock.seconds_at_tick(n.start as f64) - a).abs() < 0.00000051
                    });
                    let same_duration = previous.is_some_and(|n| {
                        ((track.clock.seconds_at_tick(n.end as f64)
                            - track.clock.seconds_at_tick(n.start as f64))
                            - duration)
                            .abs()
                            < 0.00000051
                    });
                    let tick = |s: f64| track.clock.tick_at_seconds(s).round().max(0.) as u64;
                    let begin = if same_start {
                        previous.unwrap().start
                    } else {
                        tick(a)
                    };
                    let end = if same_start && same_duration {
                        previous.unwrap().end
                    } else {
                        tick(a + duration).max(begin + 1)
                    };
                    (
                        begin,
                        end,
                        pitch.value_as_int() as u8,
                        velocity.value_as_int() as u8,
                    )
                });
                let result = track.edit(id, old, new).and_then(|bytes| {
                    let mut s = state.borrow_mut();
                    s.stop_free_score_transport(false);
                    s.free_session.free_score.apply_exact_midi(id, &bytes)?;
                    s.free_session.free_score.select_track(id);
                    s.score_clear_selection();
                    s.message.clear();
                    Ok(())
                });
                match result {
                    Ok(()) => {
                        m.dismiss();
                        if let (Some(d), Some(w)) = (drawing.upgrade(), window.upgrade()) {
                            d.queue_draw();
                            show_score_events(&state, &d, &w, id, page);
                        }
                    }
                    Err(e) => feedback.set_text(&catalog.score_message(&e)),
                }
            }
        });
        row.append(&b);
    }
    let close = gtk4::Button::with_label(catalog.text("Fermer"));
    close.connect_clicked({
        let m = modal.clone();
        move |_| m.close()
    });
    row.append(&close);
    content.append(&row);
    modal.set_child(&content);
    modal.present();
}
fn show_score_tracks(
    state: &std::rc::Rc<std::cell::RefCell<State>>,
    drawing: &gtk4::DrawingArea,
    window: &gtk4::ApplicationWindow,
) {
    use gtk4::prelude::*;
    let (catalog, rows) = {
        let s = state.borrow();
        (
            crate::i18n::Catalog::load(s.visual_layout.theme.catalog.locale),
            crate::free_score_tracks::rows(s.free_session.free_score.score()),
        )
    };
    let modal = crate::modal::Modal::new_vertical(window, catalog.text("Pistes"), 1160);
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    content.set_widget_name("synthesis-score-track-list");
    content.set_margin_end(8);
    let wrap_label = |label: &gtk4::Label| {
        label.set_wrap(true);
        label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        label.set_width_chars(1);
        label.set_xalign(0.);
    };
    let wrap_button = |caption: &str| {
        let button = gtk4::Button::with_label(caption);
        if let Some(label) = button.child().and_downcast::<gtk4::Label>() {
            label.set_wrap(true);
            label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            label.set_width_chars(1);
            label.set_justify(gtk4::Justification::Center);
        }
        button.set_hexpand(true);
        button
    };
    let hint = gtk4::Label::new(Some(catalog.text(
        "Choisissez la piste à modifier. Le son et le solo ne suppriment aucune note.",
    )));
    wrap_label(&hint);
    content.append(&hint);
    if rows.is_empty() {
        let text = gtk4::Label::new(Some(
            catalog.text("Aucune piste importée. Ouvrez un fichier MIDI ou rétro."),
        ));
        wrap_label(&text);
        content.append(&text);
    }
    let list = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    let controls = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(
        free_score::TrackId,
        gtk4::CheckButton,
    )>::new()));
    let syncing = std::rc::Rc::new(std::cell::Cell::new(false));
    for row in rows {
        let card = gtk4::Box::new(gtk4::Orientation::Vertical, 9);
        card.add_css_class("synthesis-track-card");
        if row.active {
            card.add_css_class("active");
        }
        let actions = gtk4::Grid::builder()
            .column_homogeneous(true)
            .column_spacing(10)
            .row_spacing(8)
            .hexpand(true)
            .build();
        let id = row.id;
        let instrument = if id.1 == 9 {
            catalog.text("Percussions")
        } else {
            catalog.text(crate::instrument_program::PROGRAM_LABELS[usize::from(row.program)])
        };
        let title = format!(
            "{} {} · {} {}",
            catalog.text("Piste"),
            u32::from(id.0) + 1,
            catalog.text("Canal"),
            id.1 + 1,
        );
        let label = gtk4::Label::new(Some(&title));
        wrap_label(&label);
        label.add_css_class("synthesis-track-title");
        card.append(&label);
        if !row.name.is_empty() {
            let name = gtk4::Label::new(Some(&row.name));
            wrap_label(&name);
            name.set_widget_name("synthesis-track-name");
            card.append(&name);
        }
        let info = gtk4::Label::new(Some(&format!(
            "{} · {} {}",
            instrument,
            row.notes,
            catalog.text("notes")
        )));
        wrap_label(&info);
        card.append(&info);
        let edit = wrap_button(catalog.text(if row.active {
            "Piste active"
        } else {
            "Modifier"
        }));
        if row.active {
            edit.add_css_class("suggested-action");
        }
        edit.connect_clicked({
            let m = modal.clone();
            let state = std::rc::Rc::downgrade(state);
            let drawing = drawing.downgrade();
            move |_| {
                if let Some(state) = state.upgrade() {
                    let mut s = state.borrow_mut();
                    if s.free_session.free_score.capture.is_some() || s.score_is_notation_audition()
                    {
                        s.stop_free_score_transport(false);
                    }
                    s.free_session.free_score.select_track(id);
                    s.score_clear_selection();
                    s.message.clear();
                }
                m.dismiss();
                if let Some(d) = drawing.upgrade() {
                    d.queue_draw();
                }
            }
        });
        actions.attach(&edit, 0, 0, 1, 1);
        let exact = wrap_button(catalog.text("Notes exactes"));
        exact.connect_clicked({
            let m = modal.clone();
            let state = std::rc::Rc::downgrade(state);
            let drawing = drawing.downgrade();
            let window = window.downgrade();
            move |_| {
                m.dismiss();
                if let (Some(s), Some(d), Some(w)) =
                    (state.upgrade(), drawing.upgrade(), window.upgrade())
                {
                    show_score_events(&s, &d, &w, id, 0);
                }
            }
        });
        actions.attach(&exact, 1, 0, 1, 1);
        for (column, (caption, mix)) in [("Mixage", true), ("Automatisation MIDI", false)]
            .into_iter()
            .enumerate()
        {
            let b = wrap_button(catalog.text(caption));
            b.connect_clicked({
                let m = modal.clone();
                let state = std::rc::Rc::downgrade(state);
                let drawing = drawing.downgrade();
                let window = window.downgrade();
                move |_| {
                    m.dismiss();
                    if let (Some(s), Some(d), Some(w)) =
                        (state.upgrade(), drawing.upgrade(), window.upgrade())
                    {
                        if mix {
                            crate::free_score_automation::show_mix(&s, &d, &w, id);
                        } else {
                            crate::free_score_automation::show_events(&s, &d, &w, id, 0);
                        }
                    }
                }
            });
            actions.attach(&b, column as i32, 1, 1, 1);
        }
        card.append(&actions);

        let sound = gtk4::CheckButton::with_label(catalog.text("Son"));
        sound.set_active(!row.muted);
        sound.connect_toggled({
            let state = std::rc::Rc::downgrade(state);
            let syncing = syncing.clone();
            move |b| {
                if !syncing.get()
                    && let Some(s) = state.upgrade()
                {
                    let mut s = s.borrow_mut();
                    s.free_session
                        .free_score
                        .set_track_muted(id, !b.is_active());
                    s.refresh_score_audibility();
                }
            }
        });
        controls.borrow_mut().push((id, sound.clone()));
        let listening = gtk4::Grid::builder()
            .column_homogeneous(true)
            .column_spacing(10)
            .hexpand(true)
            .build();
        sound.set_margin_start(10);
        listening.attach(&sound, 0, 0, 1, 1);
        let solo = wrap_button(catalog.text("Solo"));
        solo.connect_clicked({
            let state = std::rc::Rc::downgrade(state);
            let controls = controls.clone();
            let syncing = syncing.clone();
            move |_| {
                if let Some(s) = state.upgrade() {
                    let mut s = s.borrow_mut();
                    s.free_session.free_score.solo_track(Some(id));
                    s.refresh_score_audibility();
                }
                syncing.set(true);
                for (key, b) in controls.borrow().iter() {
                    b.set_active(*key == id);
                }
                syncing.set(false);
            }
        });
        listening.attach(&solo, 1, 0, 1, 1);
        card.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        card.append(&listening);
        list.append(&card);
    }
    // Global controls stay visible while the single vertical scroller
    // handles the cards, including long names and localized button labels.
    let toolbar = gtk4::Grid::builder()
        .column_homogeneous(true)
        .column_spacing(10)
        .hexpand(true)
        .build();
    let all = wrap_button(catalog.text("Toutes les pistes"));
    all.set_sensitive(!controls.borrow().is_empty());
    all.connect_clicked({
        let state = std::rc::Rc::downgrade(state);
        let controls = controls.clone();
        let syncing = syncing.clone();
        move |_| {
            if let Some(s) = state.upgrade() {
                let mut s = s.borrow_mut();
                s.free_session.free_score.solo_track(None);
                s.refresh_score_audibility();
            }
            syncing.set(true);
            for (_, b) in controls.borrow().iter() {
                b.set_active(true);
            }
            syncing.set(false);
        }
    });
    toolbar.attach(&all, 0, 0, 1, 1);
    let close = wrap_button(catalog.text("Fermer"));
    close.connect_clicked({
        let m = modal.clone();
        move |_| m.close()
    });
    toolbar.attach(&close, 1, 0, 1, 1);
    modal.set_toolbar(&toolbar);
    content.append(&list);
    modal.set_child(&content);
    modal.present();
}

pub(crate) fn show_score_command(
    state: &std::rc::Rc<std::cell::RefCell<State>>,
    drawing: &gtk4::DrawingArea,
    window: &gtk4::ApplicationWindow,
    command: ScoreCommand,
) {
    use gtk4::prelude::*;
    state.borrow_mut().release_desktop_inputs();
    crate::modal::set_palette(window, &state.borrow().visual_layout.theme_name);
    let catalog = crate::i18n::Catalog::load(state.borrow().visual_layout.theme.catalog.locale);
    if command == ScoreCommand::Tracks {
        show_score_tracks(state, drawing, window);
        return;
    }
    if matches!(command, ScoreCommand::Clear | ScoreCommand::Discard) {
        let title = if command == ScoreCommand::Clear {
            "Tout effacer"
        } else {
            "Abandonner les modifications"
        };
        let modal = crate::modal::Modal::new(window, catalog.text(title), 620, 240);
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        let body = gtk4::Label::new(Some(catalog.text(if command == ScoreCommand::Clear {
            "Supprimer toutes les notes ?"
        } else {
            "Rétablir la dernière version enregistrée ?"
        })));
        body.set_wrap(true);
        content.append(&body);
        let cancel = gtk4::Button::with_label(catalog.text("Annuler"));
        cancel.connect_clicked({
            let m = modal.clone();
            move |_| m.close()
        });
        content.append(&cancel);
        let accept = gtk4::Button::with_label(catalog.text("Confirmer"));
        accept.add_css_class("destructive-action");
        accept.connect_clicked({
            let m = modal.clone();
            let state = std::rc::Rc::downgrade(state);
            let drawing = drawing.downgrade();
            move |_| {
                if let Some(state) = state.upgrade() {
                    let mut s = state.borrow_mut();
                    if command == ScoreCommand::Clear {
                        s.free_session.free_score.clear();
                    } else {
                        s.free_session.free_score.discard_changes();
                    }
                    s.score_clear_selection();
                    s.message.clear();
                }
                m.dismiss();
                if let Some(d) = drawing.upgrade() {
                    d.queue_draw();
                }
            }
        });
        content.append(&accept);
        modal.set_child(&content);
        modal.present();
        return;
    }
    show_score_save(state, drawing, window, command, None);
}

fn show_score_save(
    state: &std::rc::Rc<std::cell::RefCell<State>>,
    drawing: &gtk4::DrawingArea,
    window: &gtk4::ApplicationWindow,
    command: ScoreCommand,
    then_open: Option<std::path::PathBuf>,
) {
    use gtk4::prelude::*;
    let catalog = crate::i18n::Catalog::load(state.borrow().visual_layout.theme.catalog.locale);
    let (title, ext) = match command {
        ScoreCommand::Save => ("Enregistrer", "osscore"),
        ScoreCommand::Midi => ("Exporter MIDI", "mid"),
        _ => ("Exporter MusicXML", "musicxml"),
    };
    let modal = crate::modal::Modal::new(window, catalog.text(title), 720, 300);
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 9);
    if command == ScoreCommand::MusicXml
        && state
            .borrow()
            .free_session
            .free_score
            .score()
            .source
            .is_some()
    {
        let hint = gtk4::Label::new(Some(catalog.text(
            "MusicXML exporte la notation de toutes les pistes. MIDI conserve les temps exacts.",
        )));
        hint.set_wrap(true);
        hint.set_xalign(0.);
        content.append(&hint);
    }

    let original = state
        .borrow()
        .free_session
        .free_score
        .document_path()
        .map(ToOwned::to_owned);
    let default_folder = original
        .as_ref()
        .and_then(|p| p.parent().map(ToOwned::to_owned))
        .unwrap_or_else(gtk4::glib::home_dir);
    let folder = gtk4::Entry::new();
    folder.set_widget_name("synthesis-score-save-folder");
    folder.set_text(&default_folder.to_string_lossy());
    folder.set_hexpand(true);
    let name = gtk4::Entry::new();
    name.set_widget_name("synthesis-score-save-name");
    name.set_hexpand(true);
    let stem = original
        .as_ref()
        .and_then(|p| p.file_stem())
        .and_then(|n| n.to_str())
        .unwrap_or("Synthesis");
    name.set_text(&format!("{stem}.{ext}"));
    for (caption, entry) in [("Dossier", &folder), ("Nom du fichier", &name)] {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let l = gtk4::Label::new(Some(catalog.text(caption)));
        l.set_width_chars(17);
        l.set_xalign(0.);
        row.append(&l);
        row.append(entry);
        if caption == "Dossier" {
            let browse = gtk4::Button::with_label(catalog.text("Parcourir"));
            let locale = catalog.locale;
            let window = window.downgrade();
            let folder = folder.downgrade();
            browse.connect_clicked(move |_| {
                if let Some(window) = window.upgrade() {
                    let folder = folder.clone();
                    let c = crate::i18n::Catalog::load(locale);
                    crate::modal::choose_path_localized(
                        &window,
                        c.text("Dossier"),
                        true,
                        None,
                        locale,
                        move |p| {
                            if let (Some(p), Some(e)) = (p, folder.upgrade()) {
                                e.set_text(&p.to_string_lossy());
                            }
                        },
                    );
                }
            });
            row.append(&browse);
        }
        content.append(&row);
    }
    let status = gtk4::Label::new(Some(catalog.text(
        if command == ScoreCommand::Save && original.is_some() {
            "Le document ouvert peut être mis à jour. Les autres fichiers ne seront pas écrasés."
        } else {
            "Un fichier existant ne sera pas écrasé."
        },
    )));
    status.set_wrap(true);
    status.set_xalign(0.);
    content.append(&status);
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    row.set_halign(gtk4::Align::End);
    let cancel = gtk4::Button::with_label(catalog.text("Annuler"));
    cancel.connect_clicked({
        let m = modal.clone();
        move |_| m.close()
    });
    row.append(&cancel);
    let accept = gtk4::Button::with_label(catalog.text("Enregistrer"));
    accept.connect_clicked({
        let m = modal.clone();
        let state = std::rc::Rc::downgrade(state);
        let drawing = drawing.downgrade();
        let folder = folder.clone();
        let name = name.clone();
        let status = status.clone();
        move |_| {
            let n = name.text();
            let dir = std::path::PathBuf::from(folder.text().as_str());
            if !dir.is_absolute()
                || !dir.is_dir()
                || n.trim().is_empty()
                || n.contains('/')
                || n.as_str() == "."
                || n.as_str() == ".."
            {
                status.set_text(catalog.text("Choisissez un dossier valide et un nom de fichier."));
                return;
            }
            let n = if n.to_ascii_lowercase().ends_with(&format!(".{ext}")) {
                n.to_string()
            } else {
                format!("{n}.{ext}")
            };
            let path = dir.join(n);
            let Some(state) = state.upgrade() else {
                return;
            };
            let mut s = state.borrow_mut();
            let same = command == ScoreCommand::Save
                && s.free_session.free_score.document_path() == Some(path.as_path());
            if !same && std::fs::symlink_metadata(&path).is_ok() {
                status.set_text(catalog.text("Ce fichier existe déjà. Choisissez un autre nom."));
                return;
            }
            let success = if command == ScoreCommand::Save {
                match s.free_session.free_score.save_document_at(&path) {
                    Ok(p) => {
                        s.message = format!("Partition enregistrée : {}", p.display());
                        true
                    }
                    Err(e) => {
                        s.message = format!("Sauvegarde impossible : {e}");
                        false
                    }
                }
            } else {
                s.export_free_score(command == ScoreCommand::MusicXml, &path);
                s.message.starts_with("Partition exportée :")
            };
            if !success {
                status.set_text(&catalog.score_message(&s.message));
                return;
            }
            m.dismiss();
            if let Some(path) = &then_open {
                s.open_free_score_path(path);
            }
            drop(s);
            if let Some(d) = drawing.upgrade() {
                d.queue_draw();
            }
        }
    });
    row.append(&accept);
    content.append(&row);
    modal.set_child(&content);
    modal.present();
    name.grab_focus();
    name.select_region(0, stem.chars().count() as i32);
    name.connect_activate({
        let accept = accept.downgrade();
        move |_| {
            if let Some(b) = accept.upgrade() {
                b.emit_clicked();
            }
        }
    });
}
const SCORE_HELP_PAGES: &[(&str, &[(&str, &str)])] = &[
    (
        "Démarrer",
        &[
            ("F2", "Partition musicale|Session libre"),
            (
                "Insérer",
                "Choisissez une durée puis cliquez sur la portée.",
            ),
            ("Sélectionner", "Cliquez sur une note existante."),
            (
                "Gomme",
                "Gomme : cliquez sur une note pour la supprimer · Échap : quitter",
            ),
            (
                "Piano pas à pas",
                "Jouez un accord puis relâchez toutes les touches.",
            ),
            (
                "Aperçu",
                "Bleu : insertion possible.|Rouge : durée hors mesure ou chevauchement.|Cliquez pour obtenir de l’aide",
            ),
            (
                "Fichiers",
                "Ouvrir|Enregistrer|Exporter MIDI|Exporter MusicXML|Brouillon de partition conservé",
            ),
        ],
    ),
    (
        "Souris",
        &[
            ("Clic gauche", "Insérer|Sélectionner|Gomme"),
            ("Clic droit", "Menu contextuel"),
            (
                "Ctrl + clic",
                "Ajouter ou retirer une note de la sélection.",
            ),
            (
                "Maj + clic",
                "Sélectionner les notes entre les deux positions.",
            ),
            ("Glisser", "Sélection rectangulaire en mode Sélectionner."),
            ("Molette", "‹ Mesure|Mesure ›"),
            ("Clic dans le vide", "Désélectionner et placer le curseur."),
        ],
    ),
    (
        "Navigation",
        &[
            ("Tab", "Insérer|Sélectionner"),
            ("← / →", "Déplacer le curseur dans le temps."),
            ("↑ / ↓", "Choisir ou modifier la hauteur."),
            ("Maj + ↑ / ↓", "Demi-ton"),
            ("Ctrl + ↑ / ↓", "Octave"),
            ("Page préc. / suiv.", "‹ Mesure|Mesure ›"),
            ("Ctrl + Page préc. / suiv.", "Page précédente / suivante"),
            ("Début / Fin", "Début / fin de mesure"),
            ("Ctrl + Début / Fin", "Début / fin de partition"),
            ("Échap / F1", "Fermer / désélectionner|Aide (F1)"),
        ],
    ),
    (
        "Édition",
        &[
            (
                "Entrée / Maj + Entrée",
                "Insérer et avancer / ajouter au même accord.",
            ),
            ("Ctrl + A", "Tout sélectionner (Ctrl+A)"),
            (
                "Ctrl + C / X / V",
                "Copier (Ctrl+C)|Couper (Ctrl+X)|Coller (Ctrl+V)|Coller dans un espace libre.",
            ),
            ("Suppr / Ctrl + Suppr", "Supprimer (Suppr)|Effacer accord"),
            ("Ctrl + Z / Y", "Défaire|Rétablir"),
            ("+ / −", "Durée plus longue / plus courte"),
            ("Ctrl + D / T", "Pointée|Triolet"),
            ("Ctrl + L / E", "Liaison|Enharmonie"),
            ("Ctrl + 1 / 2", "Voix 1 / 2"),
            ("Ctrl + Maj + E", "Gomme"),
            ("↑ / ↓", "Sélection multiple : transposition par demi-ton."),
        ],
    ),
    (
        "Fichiers / lecture",
        &[
            (
                "Ctrl + O",
                "Ouvrir une partition|Partitions et musiques rétro|Partition modifiée",
            ),
            ("Glisser", "Ouvrir une partition"),
            ("Ctrl + S", "Enregistrer|.osscore"),
            ("Ctrl + Maj + M / X", "Exporter MIDI|Exporter MusicXML"),
            ("Espace / Ctrl + Espace", "Lecture / pause|Depuis début"),
            ("Inser", "Capture continue"),
            (
                "Lecture : auto",
                "Lecture automatique : conserve les pistes et applique les modifications|Lecture : originale|Lecture : piste active",
            ),
            (
                "Pistes",
                "Choisissez la piste à modifier. Le son et le solo ne suppriment aucune note.|Toutes les pistes",
            ),
            (
                "Import MIDI",
                "4 voix par piste · jusqu’à 4 096 mesures|Les notes non représentées restent accessibles dans Notes exactes.",
            ),
            (
                "Gestion",
                "Tout effacer|Abandonner les modifications|Confirmer",
            ),
        ],
    ),
    (
        "Glossaire",
        &[
            ("Durées en 4/4 (temps)", "4/4"),
            ("Ronde", "4"),
            ("Blanche", "2"),
            ("Noire", "1"),
            ("Croche", "1/2"),
            ("Double croche", "1/4"),
            ("Triple croche", "1/8"),
            ("Pointée", "× 1,5"),
            ("Triolet", "3 notes dans le temps de 2."),
            ("Silence", "Temps sans note."),
            ("Portée", "Cinq lignes musicales."),
            ("Clé", "Sol : aigu / Fa : grave"),
            ("Armure", "Dièses ou bémols par défaut."),
            ("Altération", "Dièse, bémol ou bécarre ponctuel."),
            ("Voix", "Ligne musicale indépendante."),
            ("Accord", "Notes jouées simultanément."),
            ("Liaison", "Prolonger une note sans réattaque."),
            ("Enharmonie", "Même hauteur, autre écriture."),
            ("Vélocité", "Intensité MIDI."),
            ("Quantification", "Aligner le rythme sur une grille."),
        ],
    ),
];

/// In-window help, with real GTK labels, keyboard focus and scrolling.
pub(crate) fn show_score_help(
    state: &std::rc::Rc<std::cell::RefCell<State>>,
    drawing: &gtk4::DrawingArea,
    window: &gtk4::ApplicationWindow,
) {
    use gtk4::prelude::*;
    state.borrow_mut().release_desktop_inputs();
    state.borrow_mut().free_session.free_score_context = None;
    crate::modal::set_palette(window, &state.borrow().visual_layout.theme_name);
    let catalog = crate::i18n::Catalog::load(state.borrow().visual_layout.theme.catalog.locale);
    let modal = crate::modal::Modal::new(
        window,
        catalog.text("Partition : aide et raccourcis"),
        850,
        580,
    );
    let box_ = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let intro = gtk4::Label::new(Some(
        catalog.text("Choisissez une rubrique. Échap ferme l’aide."),
    ));
    intro.set_wrap(true);
    intro.set_hexpand(true);
    intro.set_xalign(0.);
    top.append(&intro);
    let close = gtk4::Button::with_label(catalog.text("Fermer l’aide"));
    close.connect_clicked({
        let modal = modal.clone();
        move |_| modal.close()
    });
    top.append(&close);
    box_.append(&top);
    let notebook = gtk4::Notebook::new();
    notebook.add_css_class("synthesis-score-help");
    notebook.set_scrollable(true);
    notebook.set_hexpand(true);
    for &(heading, rows) in SCORE_HELP_PAGES {
        let grid = gtk4::Grid::builder()
            .column_spacing(16)
            .row_spacing(10)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(8)
            .margin_end(8)
            .build();
        for (i, &(command, description)) in rows.iter().enumerate() {
            let name = gtk4::Label::new(Some(catalog.text(command)));
            name.set_xalign(0.);
            name.set_yalign(0.);
            name.set_wrap(true);
            name.set_width_chars(21);
            name.set_max_width_chars(25);
            name.add_css_class("heading");
            let translated = description
                .split('|')
                .map(|s| catalog.text(s))
                .collect::<Vec<_>>()
                .join(" · ");
            let body = gtk4::Label::new(Some(&translated));
            body.set_xalign(0.);
            body.set_yalign(0.);
            body.set_wrap(true);
            body.set_hexpand(true);
            body.set_max_width_chars(62);
            grid.attach(&name, 0, i as i32, 1, 1);
            grid.attach(&body, 1, i as i32, 1, 1);
        }
        let scroll = gtk4::ScrolledWindow::builder()
            .child(&grid)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .min_content_height(360)
            .build();
        notebook.append_page(
            &scroll,
            Some(&gtk4::Label::new(Some(catalog.text(heading)))),
        );
    }
    box_.append(&notebook);
    modal.set_child(&box_);
    modal.present();
    drawing.queue_draw();
}

/// Choose a document; no destructive changes occur until a valid import succeeds.
fn read_score_folder(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let text = crate::persistence::read_regular_text(path, 65536).ok()?;
    let folder: std::path::PathBuf = serde_json::from_str(&text).ok()?;
    (folder.is_absolute() && folder.is_dir()).then_some(folder)
}
fn last_score_folder() -> Option<std::path::PathBuf> {
    read_score_folder(&crate::app_paths::state_file("score-open-folder.json"))
}
fn write_score_folder(storage: &std::path::Path, folder: &std::path::Path) -> std::io::Result<()> {
    let data = serde_json::to_vec(folder)?;
    let mut snap = crate::persistence::Snapshot::read(storage, 65536);
    snap.replace(storage, 65536, |out| {
        out.extend(data);
        Ok(())
    })
}
fn remember_score_folder(path: &std::path::Path) {
    if cfg!(test) {
        return;
    }
    if let Some(folder) = path.parent().filter(|p| p.is_absolute() && p.is_dir()) {
        let _ = write_score_folder(
            &crate::app_paths::state_file("score-open-folder.json"),
            folder,
        );
    }
}
pub(crate) fn open_free_score_dialog(
    state: &std::rc::Rc<std::cell::RefCell<State>>,
    drawing: &gtk4::DrawingArea,
    window: &gtk4::ApplicationWindow,
) {
    use gtk4::prelude::*;
    state.borrow_mut().release_desktop_inputs();
    crate::modal::set_palette(window, &state.borrow().visual_layout.theme_name);
    let catalog = crate::i18n::Catalog::load(state.borrow().visual_layout.theme.catalog.locale);
    let filter = gtk4::FileFilter::new();
    filter.set_name(Some(catalog.text("Partitions et musiques rétro")));
    for ext in ["osscore", "musicxml", "xml", "mxl", "mid", "midi"]
        .into_iter()
        .chain(retro_midi::EXTENSIONS.iter().copied())
    {
        filter.add_pattern(&format!("*.{ext}"));
        filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
    }
    let weak = std::rc::Rc::downgrade(state);
    let drawing = drawing.downgrade();
    let window_weak = window.downgrade();
    crate::modal::choose_path_from(
        window,
        catalog.text("Ouvrir une partition"),
        false,
        Some(&filter),
        catalog.locale,
        last_score_folder().as_deref(),
        move |result| {
            let (Some(state), Some(drawing), Some(window), Some(path)) = (
                weak.upgrade(),
                drawing.upgrade(),
                window_weak.upgrade(),
                result,
            ) else {
                return;
            };
            open_score_confirm(&state, &drawing, &window, path);
        },
    );
}

pub(crate) fn open_score_confirm(
    state: &std::rc::Rc<std::cell::RefCell<State>>,
    drawing: &gtk4::DrawingArea,
    window: &gtk4::ApplicationWindow,
    path: std::path::PathBuf,
) {
    use gtk4::prelude::*;
    state.borrow_mut().release_desktop_inputs();
    if !state.borrow().free_session.free_score.dirty() {
        state.borrow_mut().open_free_score_path(&path);
        drawing.queue_draw();
        return;
    }
    let catalog = crate::i18n::Catalog::load(state.borrow().visual_layout.theme.catalog.locale);
    let modal = crate::modal::Modal::new(window, catalog.text("Partition modifiée"), 680, 260);
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    let info = gtk4::Label::new(Some(
        catalog.text("Des modifications ne sont pas enregistrées. Souhaitez-vous les sauvegarder avant d’ouvrir le fichier choisi ?"),
    ));
    info.set_wrap(true);
    info.set_xalign(0.);
    content.append(&info);
    let row = gtk4::Box::new(gtk4::Orientation::Vertical, 7);
    for (caption, choice) in [
        ("Enregistrer puis ouvrir", 1),
        ("Continuer sans enregistrer", 2),
        ("Annuler", 0),
    ] {
        let button = gtk4::Button::with_label(catalog.text(caption));
        let modal = modal.clone();
        let state = std::rc::Rc::downgrade(state);
        let drawing = drawing.downgrade();
        let path = path.clone();
        let window_weak = window.downgrade();
        button.connect_clicked(move |_| {
            let (Some(state), Some(drawing)) = (state.upgrade(), drawing.upgrade()) else {
                return;
            };
            modal.dismiss();
            if choice == 1 {
                if state
                    .borrow()
                    .free_session
                    .free_score
                    .document_path()
                    .is_some()
                {
                    state.borrow_mut().save_free_score_document();
                    if !state.borrow().free_session.free_score.dirty() {
                        state.borrow_mut().open_free_score_path(&path);
                    }
                } else if let Some(window) = window_weak.upgrade() {
                    show_score_save(
                        &state,
                        &drawing,
                        &window,
                        ScoreCommand::Save,
                        Some(path.clone()),
                    );
                }
            } else if choice != 0 {
                state.borrow_mut().open_free_score_path(&path);
            }
            drawing.queue_draw();
        });
        row.append(&button);
    }
    content.append(&row);
    modal.set_child(&content);
    modal.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    #[test]
    fn guided_insertion_distinguishes_barline_voice_and_chord_conflicts() {
        let mut s = State::new();
        s.audio_state.synth = None;
        s.screen = Screen::Play;
        s.free_session.free_play = true;
        s.show_staff = true;
        let e = &mut s.free_session.free_score;
        assert_eq!(
            insertion_problem(e, 90, 0, 24, 0),
            Some("La note dépasse la fin de la mesure.")
        );
        assert!(insertion_problem(e, 90, 0, 6, 0).is_none());
        e.insert_keyboard(true).unwrap();
        assert_eq!(insertion_problem(e, 12, 1, 24, 0), None);
        // Insert into the treble staff explicitly, with a known occupied voice.
        let d = nt::spell(72, 0, false).diatonic();
        e.insert_on_staff(0, 0, 72, d).unwrap();
        assert_eq!(
            insertion_problem(e, 0, 0, 12, 0),
            Some("Les notes d’un même accord doivent avoir la même durée.")
        );
        assert_eq!(
            insertion_problem(e, 12, 0, 24, 0),
            Some("Une autre note occupe déjà cet emplacement dans cette voix.")
        );
        assert_eq!(insertion_problem(e, 12, 0, 24, 1), None);
        let before = e.score().clone();
        let g = s.free_score_geometry();
        let y = head_y(0, nt::spell(76, 0, false).diatonic()).0;
        assert!(s.free_score_click(g.x(90).unwrap(), y));
        assert_eq!(s.free_session.free_score.score(), &before);
        let guide = s.free_session.score_guidance.take().unwrap();
        assert_eq!(guide.target.unwrap().0, 90);
    }
    #[test]
    fn remembered_score_folder_survives_reload_and_missing_folder_falls_back() {
        let base =
            std::env::temp_dir().join(format!("synthesis-score-folder-{}", std::process::id()));
        std::fs::create_dir(&base).unwrap();
        let dir = base.join("Partition été");
        std::fs::create_dir(&dir).unwrap();
        let pref = base.join("folder.json");
        assert!(read_score_folder(&pref).is_none());
        write_score_folder(&pref, &dir).unwrap();
        assert_eq!(read_score_folder(&pref), Some(dir.clone()));
        std::fs::remove_dir(&dir).unwrap();
        assert!(read_score_folder(&pref).is_none());
        write_score_folder(&pref, std::path::Path::new("relative")).unwrap();
        assert!(read_score_folder(&pref).is_none());
        std::fs::remove_dir_all(&base).unwrap();
    }
    #[test]
    fn retro_score_import_uses_library_worker_and_preserves_edited_document() {
        let mut s = State::new();
        s.audio_state.synth = None;
        s.screen = Screen::Play;
        s.free_session.free_play = true;
        s.show_staff = true;
        let dir =
            std::env::temp_dir().join(format!("synthesis-score-retro-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("two.NSF");
        // Minimal two-song synthetic pulse driver; no copyrighted music.
        let init = [
            0x85, 0, 0xa9, 1, 0x8d, 0x15, 0x40, 0xa9, 0x3f, 0x8d, 0, 0x40, 0xa5, 0, 0xf0, 4, 0xa9,
            0x7e, 0xd0, 2, 0xa9, 0xfd, 0x8d, 2, 0x40, 0xa9, 0, 0x8d, 3, 0x40, 0x60,
        ];
        let mut b = vec![0; 128];
        b[..8].copy_from_slice(b"NESM\x1a\x01\x02\x01");
        for (off, v) in [
            (8, 0x8000u16),
            (10, 0x8000),
            (12, 0x8000 + init.len() as u16),
            (0x6e, 16666),
        ] {
            b[off..off + 2].copy_from_slice(&v.to_le_bytes());
        }
        b.extend(init);
        b.push(0x60);
        std::fs::write(&path, b).unwrap();
        s.open_free_score_path(&path);
        let wait = |s: &mut State| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while s.library_data.retro_job.is_some() || s.library_data.retro_pending.is_some() {
                assert!(std::time::Instant::now() < end, "conversion timeout");
                s.poll_retro();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        wait(&mut s);
        let (source, info, intent, _) = s.library_data.retro_choice.take().unwrap();
        assert_eq!(info.tracks, 2);
        assert_eq!(intent, crate::retro_input::Intent::Score);
        assert!(s.start_retro(
            &source,
            intent,
            crate::retro_input::Options {
                song: Some(2),
                seconds: Some(1)
            }
        ));
        wait(&mut s);
        assert!(s.free_score_visible());
        assert!(s.free_session.free_score.note_count() > 0, "{}", s.message);
        assert!(s.free_session.free_score.dirty());
        assert!(s.free_session.free_score.document_path().is_none());
        assert!(s.message.starts_with("Partition importée"));
        let before = s.free_session.free_score.score().clone();
        s.free_session.score_import_guard = Some(before.clone());
        s.free_session.free_score.clear();
        let edited = s.free_session.free_score.score().clone();
        s.complete_retro_score(&path, b"invalid");
        assert_eq!(s.free_session.free_score.score(), &edited);
        assert!(s.free_session.score_guidance.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn displaced_heads_select_the_exact_voice_and_pitch() {
        let mut e = free_score::Editor::default();
        e.toggle(60, 90).unwrap();
        e.toggle(62, 90).unwrap();
        e.set_voice(1);
        e.toggle(64, 90).unwrap();
        e.toggle(65, 90).unwrap();
        for width in [1024., 1366., 1920., 2560.] {
            let g = Geometry::new(width, e.layout(), 0);
            for vi in 0..2 {
                let c = e.chord_at(vi, 0).unwrap();
                let (x, stem) = chord_geometry(e.score(), &g, vi, 0, c).unwrap();
                let mut heads: Vec<_> = c
                    .pitches
                    .keys()
                    .map(|&pitch| Head {
                        pitch,
                        diatonic: nt::spell(pitch, 0, false).diatonic(),
                        accidental: None,
                        color: ink(),
                    })
                    .collect();
                let positions = head_positions(x, vi / 2, &mut heads, stem);
                for (h, (hx, hy, _)) in heads.iter().zip(positions) {
                    assert_eq!(
                        note_at(e.score(), &g, hx, hy, vi),
                        Some((vi, 0, h.pitch)),
                        "{width}"
                    );
                }
            }
        }
    }
    #[test]
    fn chromatic_heads_and_opposing_voices_remain_distinct_and_selectable() {
        let mut e = free_score::Editor::default();
        for p in [60, 61, 62, 63, 64] {
            e.toggle(p, 90).unwrap();
        }
        e.set_voice(1);
        for p in [60, 61, 62, 63] {
            e.toggle(p, 90).unwrap();
        }
        for width in [1024., 1366., 1920., 2560.] {
            let g = Geometry::new(width, e.layout(), 0);
            let mut previous: Vec<(f64, f64)> = Vec::new();
            for vi in 0..2 {
                let chord = e.chord_at(vi, 0).unwrap();
                let (x, stem) = chord_geometry(e.score(), &g, vi, 0, chord).unwrap();
                let mut heads: Vec<_> = chord
                    .pitches
                    .keys()
                    .map(|&pitch| Head {
                        pitch,
                        diatonic: nt::spell(pitch, 0, false).diatonic(),
                        accidental: None,
                        color: ink(),
                    })
                    .collect();
                let positions = head_positions(x, 0, &mut heads, stem);
                for (h, (hx, hy, inside)) in heads.iter().zip(positions) {
                    assert!(inside);
                    assert!(
                        previous
                            .iter()
                            .all(|&(px, py)| (px - hx).abs() >= 13. || (py - hy).abs() > STEP)
                    );
                    assert_eq!(note_at(e.score(), &g, hx, hy, vi), Some((vi, 0, h.pitch)));
                    previous.push((hx, hy));
                }
            }
        }
    }
    #[test]
    fn score_header_controls_are_independent_from_free_recording() {
        let mut s = State::new();
        s.audio_state.synth = None;
        s.screen = Screen::Play;
        s.free_session.free_play = true;
        s.show_staff = true;
        s.free_session.free_score = free_score::Editor::default();
        let header = s.visual_layout.free_play_header.clone();
        let speed = s.transport_clock.speed;
        let bpm = s.free_session.free_score.bpm();
        let center = |r: crate::layout::Rect| (r.x + r.w / 2., r.y + r.h / 2.);
        let (x, y) = center(header.speed_up);
        let _ = s.press(x, y);
        assert_eq!(s.free_session.free_score.bpm(), bpm + 5);
        assert_eq!(s.transport_clock.speed, speed);
        let (x, y) = center(header.speed_down);
        let _ = s.press(x, y);
        assert_eq!(s.free_session.free_score.bpm(), bpm);
        let (x, y) = center(header.style);
        let metronome = s.metronome.enabled();
        let click = s.free_session.free_score.click_track;
        let _ = s.press(x, y);
        assert_eq!(s.free_session.free_score.click_track, !click);
        assert_eq!(s.metronome.enabled(), metronome);
        assert!(!s.free_rhythm.free_beat_popup);
        let (x, y) = center(header.tracks);
        assert!(matches!(
            s.press(x, y),
            crate::Action::FreeScoreCommand(ScoreCommand::Tracks)
        ));
        assert!(!s.free_rhythm.free_tracks_popup);
        let (x, y) = center(header.record);
        let _ = s.press(x, y);
        assert!(!s.free_session.free_recorder.recording());
    }
    #[test]
    fn actual_editor_clicks_preserve_pitch_voice_and_duration() {
        let mut state = State::new();
        state.audio_state.synth = None;
        state.screen = Screen::Play;
        state.free_session.free_play = true;
        state.show_staff = true;
        state.free_session.free_score = free_score::Editor::default();
        for width in [1024., 1366., 1920.] {
            state.update_stage_size(width, 768.);
            state.free_session.free_score = free_score::Editor::default();
            state.free_session.free_score_select_mode = false;
            let g = state.free_score_geometry();
            let x = g.x(0).unwrap();
            let y = head_y(0, nt::spell(60, 0, false).diatonic()).0;
            assert!(state.free_score_click(x, y));
            assert_eq!(state.free_session.free_score.note_count(), 1);
            assert!(state.free_score_click(x, y));
            assert_eq!(state.free_session.free_score.note_count(), 1);
            let y2 = head_y(0, nt::spell(62, 0, false).diatonic()).0;
            assert!(state.free_score_click(x, y2));
            assert_eq!(state.free_session.free_score.note_count(), 2);
            state.free_score_action(Act::SelectMode);
            state.free_score_action(Act::Base(12));
            assert_eq!(
                state
                    .free_session
                    .free_score
                    .chord_at(0, 0)
                    .unwrap()
                    .duration,
                12
            );
            state.free_score_action(Act::Undo);
            assert_eq!(
                state
                    .free_session
                    .free_score
                    .chord_at(0, 0)
                    .unwrap()
                    .duration,
                24
            );
            state.free_score_action(Act::Redo);
            assert_eq!(
                state
                    .free_session
                    .free_score
                    .chord_at(0, 0)
                    .unwrap()
                    .duration,
                12
            );
            let mut surface =
                gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, width as i32, 768)
                    .unwrap();
            {
                let ctx = Context::new(&surface).unwrap();
                state.draw_free_score(&ctx);
                assert!(ctx.status().is_ok());
            }
            surface.flush();
            assert!(surface.data().unwrap().iter().any(|&b| b != 0));
        }
    }
    #[test]
    fn editor_modes_and_repeated_keys_have_no_unintended_side_effects() {
        let mut s = State::new();
        s.audio_state.synth = None;
        s.screen = Screen::Play;
        s.free_session.free_play = true;
        s.show_staff = true;
        s.free_session.free_score = free_score::Editor::default();
        let g = s.free_score_geometry();
        let x = g.x(0).unwrap();
        let y = head_y(0, nt::spell(60, 0, false).diatonic()).0;
        assert!(s.free_score_click(x, y));
        for _ in 0..20 {
            assert!(s.free_score_click(x, y));
        }
        assert_eq!(s.free_session.free_score.note_count(), 1);
        s.free_score_action(Act::Base(12));
        assert_eq!(
            s.free_session.free_score.chord_at(0, 0).unwrap().duration,
            24
        );
        s.free_score_action(Act::SelectMode);
        assert!(s.free_score_click(x, y));
        assert!(s.free_session.free_score_has_selection);
        s.free_score_action(Act::Base(12));
        assert_eq!(
            s.free_session.free_score.chord_at(0, 0).unwrap().duration,
            12
        );
        assert!(s.free_score_click(x, y + STEP * 4.));
        assert!(!s.free_session.free_score_has_selection);
        s.free_score_action(Act::DeleteNote);
        assert_eq!(s.free_session.free_score.note_count(), 1);
        s.free_score_action(Act::InsertMode);
        s.free_session.free_score.entry_seek(24, 0, 64);
        for _ in 0..20 {
            assert!(s.free_score_key(gdk::Key::Return, gdk::ModifierType::empty(), true));
        }
        assert_eq!(s.free_session.free_score.note_count(), 2);
        assert_eq!(s.free_session.free_score.cursor, 36);
        s.key_at(gdk::Key::Return, false, Some(1));
        assert!(s.free_score_key(gdk::Key::Return, gdk::ModifierType::empty(), true));
        assert_eq!(s.free_session.free_score.note_count(), 3);
        s.key_at(gdk::Key::Return, false, Some(2));
        s.free_score_action(Act::StepEntry);
        assert!(s.free_session.free_score.step_entry);
        assert!(s.free_score_click(g.x(60).unwrap(), y));
        assert_eq!(s.free_session.free_score.note_count(), 3);
        s.manual_note_source(60, true, 0);
        for _ in 0..10 {
            s.manual_note_source(60, true, 0);
        }
        assert_eq!(s.free_session.free_score.note_count(), 3);
        s.manual_note_source(60, false, 0);
        assert_eq!(s.free_session.free_score.note_count(), 4);
        s.manual_note_source(60, false, 0);
        assert_eq!(s.free_session.free_score.note_count(), 4);
    }
    #[test]
    fn editor_virtual_alsa_input_records_once_and_cancels_on_disconnect() {
        use crate::midi_input::MidiMessage;
        use alsa::{
            Direction,
            seq::{Addr, ClientIter, EvNote, Event, EventType, PortCap, PortIter, PortType, Seq},
        };
        use std::{
            collections::HashSet,
            ffi::CString,
            time::{Duration, Instant},
        };
        let mut state = State::new();
        state.audio_state.synth = None;
        state.midi_input_state.midi_worker.take();
        state.screen = Screen::Play;
        state.free_session.free_play = true;
        state.show_staff = true;
        state.free_score_action(Act::StepEntry);
        let Ok(source) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let name = format!("Synthesis score test {}", std::process::id());
        source
            .set_client_name(&CString::new(name.clone()).unwrap())
            .unwrap();
        let port = source
            .create_simple_port(
                &CString::new("Keyboard").unwrap(),
                PortCap::READ | PortCap::SUBS_READ,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .unwrap();
        let existing: HashSet<_> = ClientIter::new(&source).map(|c| c.get_client()).collect();
        let (rx, _worker) = crate::midi_input::start_isolated_mode(crate::midi_prefs::Mode::Named(
            format!("{name} / Keyboard"),
        ));
        let deadline = Instant::now() + Duration::from_secs(7);
        let mut target = None;
        while Instant::now() < deadline {
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(100))
                && matches!(packet.message, MidiMessage::DeviceList(ref names) if names.iter().any(|n| n == &format!("{name} / Keyboard")))
            {
                let targets: Vec<_> = ClientIter::new(&source)
                    .filter(|c| {
                        !existing.contains(&c.get_client())
                            && c.get_name().is_ok_and(|n| n == "OpenSynthesia Rust")
                    })
                    .flat_map(|c| PortIter::new(&source, c.get_client()))
                    .filter(|p| p.get_name().is_ok_and(|n| n == "Input"))
                    .map(|p| Addr {
                        client: p.get_client(),
                        port: p.get_port(),
                    })
                    .collect();
                assert_eq!(targets.len(), 1, "unique dedicated ALSA receiver");
                target = targets.first().copied();
                break;
            }
        }
        let target = target.expect("virtual ALSA keyboard subscribed");
        let send = |state: &mut State, pitch, down: bool| {
            let mut ev = Event::new(
                if down {
                    EventType::Noteon
                } else {
                    EventType::Noteoff
                },
                &EvNote {
                    channel: 0,
                    note: pitch,
                    velocity: if down { 91 } else { 0 },
                    ..Default::default()
                },
            );
            ev.set_source(port);
            // Direct delivery avoids sending test notes to another running application.
            ev.set_dest(target);
            ev.set_direct();
            source.event_output_direct(&mut ev).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if let Ok(packet) = rx.recv_timeout(Duration::from_millis(50)) {
                    let matched = match &packet.message {
                        MidiMessage::NoteOn { pitch: p, .. } => down && *p == pitch,
                        MidiMessage::NoteOff { pitch: p, .. } => !down && *p == pitch,
                        _ => false,
                    };
                    if matches!(
                        &packet.message,
                        MidiMessage::NoteOn { .. } | MidiMessage::NoteOff { .. }
                    ) {
                        state.receive_midi(packet.message.clone(), 0., packet.cleanup());
                    }
                    if matched {
                        return;
                    }
                }
            }
            panic!("ALSA note event not received: {pitch}, {down}");
        };
        send(&mut state, 60, true);
        send(&mut state, 64, true);
        send(&mut state, 60, false);
        assert_eq!(state.free_session.free_score.note_count(), 0);
        send(&mut state, 64, false);
        assert_eq!(
            (
                state.free_session.free_score.note_count(),
                state.free_session.free_score.cursor
            ),
            (2, 24)
        );
        send(&mut state, 67, true);
        send(&mut state, 67, false);
        assert_eq!(
            (
                state.free_session.free_score.note_count(),
                state.free_session.free_score.cursor
            ),
            (3, 48)
        );
        send(&mut state, 69, true);
        state.release_midi_notes();
        state.free_score_reconcile();
        assert_eq!(state.free_session.free_score.note_count(), 3);
        eprintln!("Virtual ALSA sequencer: chord, individual note and interrupted entry PASS");
    }
    #[test]
    fn editor_multiselection_context_rectangle_and_clipboard() {
        let mut s = State::new();
        s.audio_state.synth = None;
        s.screen = Screen::Play;
        s.free_session.free_play = true;
        s.show_staff = true;
        s.free_session.free_score = free_score::Editor::default();
        for _ in 0..3 {
            s.free_session.free_score.insert_keyboard(true).unwrap();
        }
        let g = s.free_score_geometry();
        let y = head_y(0, nt::spell(60, 0, false).diatonic()).0;
        let x = |t| g.x(t).unwrap();
        assert!(s.score_right_click(x(0), y));
        assert_eq!(
            s.free_session.free_score_selection,
            BTreeSet::from([(0, 0, 60)])
        );
        assert!(s.score_escape());
        assert!(s.free_session.free_score_context.is_none());
        assert!(s.score_modified_click(x(24), y, gdk::ModifierType::CONTROL_MASK));
        assert_eq!(s.free_session.free_score_selection.len(), 2);
        assert!(s.score_modified_click(x(0), y, gdk::ModifierType::CONTROL_MASK));
        assert_eq!(s.free_session.free_score_selection.len(), 1);
        assert!(s.score_modified_click(x(48), y, gdk::ModifierType::SHIFT_MASK));
        assert_eq!(s.free_session.free_score_selection.len(), 2);
        s.score_drag_update((x(0) - 5., y - 10., x(48) + 5., y + 10.));
        s.score_drag_finish();
        assert_eq!(s.free_session.free_score_selection.len(), 3);
        s.free_score_key(gdk::Key::c, gdk::ModifierType::CONTROL_MASK, false);
        assert_eq!(s.free_session.free_score_clipboard.len(), 3);
        s.free_score_key(gdk::Key::Delete, gdk::ModifierType::empty(), false);
        assert_eq!(s.free_session.free_score.note_count(), 0);
        s.free_score_key(gdk::Key::z, gdk::ModifierType::CONTROL_MASK, false);
        assert_eq!(s.free_session.free_score.note_count(), 3);
        s.free_score_key(gdk::Key::a, gdk::ModifierType::CONTROL_MASK, false);
        assert_eq!(s.free_session.free_score_selection.len(), 3);
        s.free_score_key(gdk::Key::x, gdk::ModifierType::CONTROL_MASK, false);
        assert_eq!(s.free_session.free_score.note_count(), 0);
        s.free_session.free_score.entry_seek(96, 0, 60);
        s.free_score_key(gdk::Key::v, gdk::ModifierType::CONTROL_MASK, false);
        assert_eq!(s.free_session.free_score.note_count(), 3);
        assert_eq!(s.free_session.free_score_selection.len(), 3);
        assert_eq!(
            s.free_session
                .free_score_selection
                .iter()
                .map(|n| n.1)
                .collect::<Vec<_>>(),
            [96, 120, 144]
        );
        s.free_score_key(gdk::Key::Up, gdk::ModifierType::empty(), false);
        assert!(
            s.free_session
                .free_score_selection
                .iter()
                .all(|n| n.2 == 61)
        );
        s.free_score_action(Act::Base(12));
        assert!(
            s.free_session
                .free_score_selection
                .iter()
                .all(
                    |&(vi, t, _)| s.free_session.free_score.chord_at(vi, t).unwrap().duration == 12
                )
        );
        assert!(s.score_escape());
        assert!(s.free_session.free_score_selection.is_empty());
    }
    #[test]
    fn score_help_and_controls_have_catalog_entries_in_every_locale() {
        let invariant = |s: &str| {
            matches!(
                s,
                "F2" | "Tab"
                    | "← / →"
                    | "↑ / ↓"
                    | "Ctrl + ↑ / ↓"
                    | "Ctrl + A"
                    | "Ctrl + C / X / V"
                    | "Ctrl + Z / Y"
                    | "+ / −"
                    | "Ctrl + D / T"
                    | "Ctrl + L / E"
                    | "Ctrl + 1 / 2"
                    | "Ctrl + O"
                    | "Ctrl + S"
                    | ".osscore"
                    | "4/4"
                    | "4"
                    | "2"
                    | "1"
                    | "1/2"
                    | "1/4"
                    | "1/8"
                    | "× 1,5"
            )
        };
        let mut locale = crate::i18n::Locale::default();
        for _ in 0..15 {
            let cat = crate::i18n::Catalog::load(locale);
            let check = |s: &str| {
                assert!(
                    invariant(s) || cat.has_literal(s),
                    "{} missing: {s}",
                    locale.code()
                )
            };
            for &(heading, rows) in SCORE_HELP_PAGES {
                check(heading);
                for &(key, body) in rows {
                    check(key);
                    body.split('|').for_each(check);
                }
            }
            GROUPS.into_iter().chain(CONTEXT_ROWS).for_each(check);
            locale = locale.next(false);
        }
    }

    #[test]
    fn eraser_and_context_hover_are_exact_non_destructive_and_undoable() {
        let mut s = State::new();
        s.audio_state.synth = None;
        s.screen = Screen::Play;
        s.free_session.free_play = true;
        s.show_staff = true;
        s.free_session.free_score = free_score::Editor::default();
        let g = s.free_score_geometry();
        let x = g.x(0).unwrap();
        let y = head_y(0, nt::spell(60, 0, false).diatonic()).0;
        assert!(s.free_score_click(x, y));
        let x2 = g.x(24).unwrap();
        assert!(s.free_score_click(x2, y));
        assert_eq!(s.free_session.free_score.note_count(), 2);
        let before = s.free_session.free_score.score().clone();
        s.free_score_action(Act::EraseMode);
        assert!(s.free_session.free_score_erase_mode);
        assert!(s.free_score_active(Act::EraseMode));
        assert!(!s.free_score_active(Act::InsertMode));
        assert!(s.free_score_click(x, y + 30.));
        assert_eq!(s.free_session.free_score.score(), &before);
        s.update_pointer(x, y);
        assert_eq!(s.free_session.free_score.score(), &before);
        assert!(s.free_score_click(x, y));
        assert_eq!(s.free_session.free_score.note_count(), 1);
        assert!(s.free_score_click(x, y));
        assert_eq!(s.free_session.free_score.note_count(), 1);
        s.free_score_key(gdk::Key::Return, gdk::ModifierType::empty(), false);
        assert_eq!(s.free_session.free_score.note_count(), 1);
        s.free_score_key(gdk::Key::z, gdk::ModifierType::CONTROL_MASK, false);
        assert_eq!(s.free_session.free_score.score(), &before);
        assert!(s.score_escape());
        assert!(!s.free_session.free_score_erase_mode);
        assert!(s.score_right_click(x, y));
        let (cx, cy) = s.free_session.free_score_context.unwrap();
        assert_eq!(s.score_context_row(cx + 10., cy + 2.5 * CONTEXT_H), Some(2));
        assert_eq!(s.score_context_row(cx + 10., cy + 5.5 * CONTEXT_H), None);
        s.update_pointer(cx + 10., cy + 2.5 * CONTEXT_H);
        assert_eq!(s.free_session.free_score.score(), &before);
        s.free_score_click(cx + 10., cy + 5.5 * CONTEXT_H);
        assert_eq!(s.free_session.free_score.score(), &before);
        assert!(s.free_session.free_score_context.is_none());
        s.free_score_action(Act::ClearAll);
        assert_eq!(
            s.free_session.free_score_command.take(),
            Some(ScoreCommand::Clear)
        );
        assert_eq!(s.free_session.free_score.score(), &before);
    }
    #[test]
    fn click_and_engraving_share_pitch_and_tick() {
        let mut times = BTreeMap::from([(0, (4, 4))]);
        times.insert(1, (6, 8));
        let keys = BTreeMap::from([(0, -3)]);
        for width in [1024., 1600., 1920.] {
            let layout = nt::Layout::new(&times, &keys);
            let g = Geometry::new(width, layout.clone(), 0);
            for m in g.first..g.first + g.count {
                for grid in [6, 8] {
                    let mut t = layout.start(m);
                    while t + grid <= layout.start(m + 1) {
                        assert_eq!(g.tick_at(g.x(t).unwrap(), grid), Some(t), "{width} {t}");
                        t += grid;
                    }
                }
            }
            assert!(g.tick_at(g.left - 1., 6).is_none());
        }
        assert_eq!(diatonic_at(TREBLE_BOTTOM), Some((0, TREBLE_E4)));
        assert_eq!(diatonic_at(BASS_BOTTOM), Some((1, BASS_G2)));
        let (y, inside) = head_y(0, TREBLE_E4 + 1);
        assert!(inside && (y - (TREBLE_BOTTOM - STEP)).abs() < 1e-9);
    }
}

#[cfg(test)]
#[test]
fn audit_score_panels_cover_all_actions_without_duplicates() {
    let actions: Vec<_> = PANELS.iter().flat_map(|p| p.iter()).collect();
    assert_eq!(actions.len(), 49);
    for a in &actions {
        assert_eq!(actions.iter().filter(|b| *b == a).count(), 1);
    }
    assert!(PANELS.iter().all(|p| p.len() <= 18));
}

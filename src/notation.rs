// SPDX-License-Identifier: AGPL-3.0-only
//! Notation primitives and measure rendering for the integrated sheet view.
//! Engraving and system layout are intentionally conservative and incomplete.
mod glyph_rendering;
use glyph_rendering::chord_origin;
use glyph_rendering::draw_beam_group;
use glyph_rendering::draw_native_beam;
use glyph_rendering::draw_native_chord;
#[cfg(test)]
use glyph_rendering::draw_note_glyph;
use glyph_rendering::draw_sheet_note;
use glyph_rendering::draw_sheet_rest;
use glyph_rendering::music_symbol;
use glyph_rendering::native_rest_glyph;
pub use glyph_rendering::native_rest_spacing;
use glyph_rendering::rest_glyph;
pub use glyph_rendering::rest_spacing;
use glyph_rendering::rest_symbol;
mod measure_rendering;
#[cfg(test)]
use measure_rendering::draw_score_measure;
pub(crate) use measure_rendering::draw_sheet_cursor;
pub use measure_rendering::draw_sheet_measure;
pub(crate) use measure_rendering::draw_user_notes;

use gtk4::cairo::{Context, FontSlant, FontWeight};
use std::collections::BTreeMap;

pub const SHEET_POINTS: [u8; 7] = [16, 24, 32, 40, 48, 56, 64];
pub const DEFAULT_SHEET_SIZE: u8 = 32;

pub fn next_sheet_size(points: u8) -> u8 {
    SHEET_POINTS
        .iter()
        .copied()
        .find(|&p| p > points)
        .unwrap_or(SHEET_POINTS[0])
}

pub fn sheet_scale(points: u8) -> f64 {
    f64::from(points.clamp(16, 64)) / 32.0
}

pub fn sheet_size_from_fraction(fraction: f64) -> u8 {
    SHEET_POINTS[(fraction.clamp(0.0, 1.0) * (SHEET_POINTS.len() - 1) as f64).round() as usize]
}

/// Persist any integer size from 16 through 64; F3 cycles seven presets.
/// Save on successful edit so the last intentional size survives restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SizePreference(pub u8);
impl Default for SizePreference {
    fn default() -> Self {
        Self(DEFAULT_SHEET_SIZE)
    }
}
impl SizePreference {
    pub fn default_path() -> std::path::PathBuf {
        crate::history::History::default_path().with_file_name("notation-prefs.tsv")
    }
    fn decode(data: &str) -> Option<Self> {
        let mut lines = data.lines();
        let points = lines
            .next()?
            .strip_prefix("OSNOTATION1\tpoints=")?
            .parse::<u8>()
            .ok()?;
        if lines.next().is_some() {
            return None;
        }
        (16..=64).contains(&points).then_some(Self(points))
    }
    pub fn load(path: &std::path::Path) -> Self {
        crate::persistence::load_value(path, 128, Self::decode)
    }
    pub(crate) fn read_valid(path: &std::path::Path) -> Option<Self> {
        crate::persistence::Snapshot::read(path, 128)
            .text()
            .and_then(Self::decode)
    }
    pub fn save(self, path: &std::path::Path) -> std::io::Result<()> {
        if !(16..=64).contains(&self.0) {
            return Err(std::io::Error::other("Taille de partition hors limites"));
        }
        crate::persistence::update_value(
            path,
            128,
            Self::decode,
            |stored: &mut Self| {
                *stored = self;
                Ok(())
            },
            |stored| Ok(format!("OSNOTATION1\tpoints={}\n", stored.0)),
        )
        .map(|_| ())
    }
}

/// Native Notation.ShowUserNotes defaults to true. A separate local
/// preference preserves the existing OSNOTATION1 zoom file contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UserNotesPreference(pub bool);
impl Default for UserNotesPreference {
    fn default() -> Self {
        Self(true)
    }
}
impl UserNotesPreference {
    pub(crate) fn default_path() -> std::path::PathBuf {
        SizePreference::default_path().with_file_name("notation-user-notes.tsv")
    }
    fn decode(data: &str) -> Option<Self> {
        match data {
            "OSNOTATIONNOTES1\tshow=1\n" => Some(Self(true)),
            "OSNOTATIONNOTES1\tshow=0\n" => Some(Self(false)),
            _ => None,
        }
    }
    pub(crate) fn load(path: &std::path::Path) -> Self {
        crate::persistence::load_value(path, 128, Self::decode)
    }
    pub(crate) fn read_valid(path: &std::path::Path) -> Option<Self> {
        crate::persistence::Snapshot::read(path, 128)
            .text()
            .and_then(Self::decode)
    }
    pub(crate) fn save(self, path: &std::path::Path) -> std::io::Result<()> {
        crate::persistence::update_value(
            path,
            128,
            Self::decode,
            |stored| {
                *stored = self;
                Ok(())
            },
            |stored| Ok(format!("OSNOTATIONNOTES1\tshow={}\n", u8::from(stored.0))),
        )
        .map(|_| ())
    }
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub staff_steps: i16,
    pub sharp: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Accidental {
    Sharp,
    Flat,
    Natural,
    DoubleSharp,
    DoubleFlat,
    Other(i8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NoteGlyph {
    hollow_head: bool,
    stem: bool,
    flags: u8,
    dotted: bool,
}

fn note_glyph(duration_ticks: u64, ppq: u16) -> Option<NoteGlyph> {
    if duration_ticks == 0 || ppq == 0 {
        return None;
    }
    // Express durations as exact fractions of a quarter note. Do not round:
    // tuplets and unusual source durations keep the exact-tick fallback.
    const VALUES: &[(u128, u128, NoteGlyph)] = &[
        (
            4,
            1,
            NoteGlyph {
                hollow_head: true,
                stem: false,
                flags: 0,
                dotted: false,
            },
        ),
        (
            3,
            1,
            NoteGlyph {
                hollow_head: true,
                stem: true,
                flags: 0,
                dotted: true,
            },
        ),
        (
            2,
            1,
            NoteGlyph {
                hollow_head: true,
                stem: true,
                flags: 0,
                dotted: false,
            },
        ),
        (
            3,
            2,
            NoteGlyph {
                hollow_head: false,
                stem: true,
                flags: 0,
                dotted: true,
            },
        ),
        (
            1,
            1,
            NoteGlyph {
                hollow_head: false,
                stem: true,
                flags: 0,
                dotted: false,
            },
        ),
        (
            3,
            4,
            NoteGlyph {
                hollow_head: false,
                stem: true,
                flags: 1,
                dotted: true,
            },
        ),
        (
            1,
            2,
            NoteGlyph {
                hollow_head: false,
                stem: true,
                flags: 1,
                dotted: false,
            },
        ),
        (
            3,
            8,
            NoteGlyph {
                hollow_head: false,
                stem: true,
                flags: 2,
                dotted: true,
            },
        ),
        (
            1,
            4,
            NoteGlyph {
                hollow_head: false,
                stem: true,
                flags: 2,
                dotted: false,
            },
        ),
        (
            3,
            16,
            NoteGlyph {
                hollow_head: false,
                stem: true,
                flags: 3,
                dotted: true,
            },
        ),
        (
            1,
            8,
            NoteGlyph {
                hollow_head: false,
                stem: true,
                flags: 3,
                dotted: false,
            },
        ),
        (
            3,
            32,
            NoteGlyph {
                hollow_head: false,
                stem: true,
                flags: 4,
                dotted: true,
            },
        ),
        (
            1,
            16,
            NoteGlyph {
                hollow_head: false,
                stem: true,
                flags: 4,
                dotted: false,
            },
        ),
    ];
    VALUES.iter().find_map(|&(numerator, denominator, glyph)| {
        (u128::from(duration_ticks) * denominator == u128::from(ppq) * numerator).then_some(glyph)
    })
}

fn native_note_glyph(duration: u64, ppq: u16) -> Option<NoteGlyph> {
    if ppq == 0 {
        return None;
    }
    let q = u64::from(ppq);
    let choices = [
        (4 * q, true, false, 0, false),
        (3 * q, true, true, 0, true),
        (2 * q, true, true, 0, false),
        (3 * q / 2, false, true, 0, true),
        (q, false, true, 0, false),
        (3 * q / 4, false, true, 1, true),
        (q / 2, false, true, 1, false),
        (q / 4, false, true, 2, false),
    ];
    let &(_, hollow_head, stem, flags, dotted) = choices
        .iter()
        .rev()
        .find(|&&(threshold, _, _, _, _)| threshold >= duration)
        .unwrap_or(&choices[0]);
    Some(NoteGlyph {
        hollow_head,
        stem,
        flags,
        dotted,
    })
}

fn display_note_glyph(duration: u64, ppq: u16, native: bool) -> Option<NoteGlyph> {
    if native {
        native_note_glyph(duration, ppq)
    } else {
        note_glyph(duration, ppq)
    }
}

fn head_symbol(glyph: NoteGlyph) -> char {
    if !glyph.stem && glyph.hollow_head {
        '\u{e0a2}'
    } else if glyph.hollow_head {
        '\u{e0a3}'
    } else {
        '\u{e0a4}'
    }
}

fn note_spacing(
    note: &crate::midi::ScoreNoteTiming,
    glyph: Option<NoteGlyph>,
    native_accidental: bool,
) -> u32 {
    use crate::sheet_metrics::advance;
    let head = glyph.map_or('\u{e0a4}', head_symbol);
    let mut width = advance(head).unwrap_or(295);
    let mut extent = crate::sheet_metrics::GlyphExtent::at(head, 0, 0).expect("known head");
    if let Some(glyph) = glyph {
        if glyph.flags > 0 {
            let flags = if glyph.flags == 1 {
                ['\u{e240}', '\u{e241}']
            } else {
                ['\u{e242}', '\u{e243}']
            };
            width += flags.into_iter().filter_map(advance).max().unwrap_or(0);
            // Both possible directions are included in this conservative
            // width envelope; exact compound placement is still pending.
            for flag in flags {
                let anchor = advance(head).unwrap_or(295) as i32;
                if let Some(f) = crate::sheet_metrics::GlyphExtent::at(flag, anchor, 0) {
                    extent = extent.union(f);
                }
            }
        }
        if glyph.dotted {
            width += advance('\u{e1e7}').unwrap_or(100) + 250;
        }
    }
    // Conservative reserve for written/inferred accidental; the actual
    // accidental state is resolved by the measure renderer.
    let written = note
        .notation_lane
        .as_ref()
        .and_then(|lane| lane.pitch_spelling.as_ref());
    if native_accidental
        || written.is_some_and(|p| p.alter != 0 || p.accidental.is_some())
        || matches!(note.pitch % 12, 1 | 3 | 6 | 8 | 10)
    {
        width += advance('\u{e264}').unwrap_or(413) + 250;
    }
    width.max((extent.right - extent.left) as u32)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BeamGroup {
    note_indices: Vec<usize>,
    flags: u8,
}

fn metric_beat(
    tick: u64,
    measure_start: u64,
    meter: crate::midi::MeterPoint,
    ppq: u16,
) -> Option<u128> {
    if ppq == 0 || meter.denominator == 0 || tick < measure_start {
        return None;
    }
    // Compound eighth-note meters conventionally group in threes; all other
    // meters use their notated denominator unit as the beam boundary.
    let compound =
        meter.numerator >= 6 && meter.numerator.is_multiple_of(3) && meter.denominator >= 8;
    let beat_units = if compound { 3_u128 } else { 1_u128 };
    let numerator = u128::from(tick - measure_start) * u128::from(meter.denominator);
    let denominator = u128::from(ppq) * 4 * beat_units;
    Some(numerator / denominator)
}

fn beam_groups(
    notes: &[crate::midi::ScoreNoteTiming],
    candidates: std::ops::Range<usize>,
    measure_start: u64,
    measure_end: u64,
    ppq: u16,
    meter: crate::midi::MeterPoint,
) -> Vec<BeamGroup> {
    use std::collections::BTreeMap;

    type BeamLane = (
        u32,
        u32,
        u32,
        Option<crate::midi::NotationClef>,
        Option<crate::midi::NotationKeySignature>,
    );
    let mut lanes = BTreeMap::<(u16, u8, Option<BeamLane>), Vec<usize>>::new();
    for index in candidates {
        let note = &notes[index];
        lanes
            .entry((
                note.track,
                note.channel,
                note.notation_lane.as_ref().map(|lane| {
                    (
                        lane.part_id,
                        lane.voice_id,
                        lane.staff,
                        lane.clef,
                        lane.key_signature,
                    )
                }),
            ))
            .or_default()
            .push(index);
    }
    let mut groups = Vec::new();
    for indices in lanes.values() {
        let mut run: Vec<usize> = Vec::new();
        let mut run_flags = 0;
        let mut run_beat = 0_u128;
        let mut run_duration = 0;
        let mut run_staff = false;
        for (position, &index) in indices.iter().enumerate() {
            let note = &notes[index];
            let duration = note.end_tick.saturating_sub(note.start_tick);
            let glyph = note_glyph(duration, ppq);
            let beat = metric_beat(note.start_tick, measure_start, meter, ppq);
            let no_overlap = indices[..position]
                .last()
                .is_none_or(|&previous| notes[previous].end_tick <= note.start_tick)
                && indices
                    .get(position + 1)
                    .is_none_or(|&next| note.end_tick <= notes[next].start_tick);
            let staff = note_treble_staff(note);
            let eligible = note.start_tick >= measure_start
                && note.start_tick < measure_end
                && note.end_tick <= measure_end
                && note.end_tick > note.start_tick
                && no_overlap
                && glyph.is_some_and(|glyph| glyph.flags > 0 && !glyph.dotted)
                && beat.is_some();
            let Some(glyph) = glyph.filter(|_| eligible) else {
                if run.len() >= 2 {
                    groups.push(BeamGroup {
                        note_indices: std::mem::take(&mut run),
                        flags: run_flags,
                    });
                } else {
                    run.clear();
                }
                continue;
            };
            let beat = beat.unwrap();
            let continues = run.last().is_some_and(|&previous| {
                let previous = &notes[previous];
                previous.end_tick == note.start_tick
                    && note.end_tick - note.start_tick == run_duration
                    && glyph.flags == run_flags
                    && beat == run_beat
                    && staff == run_staff
            });
            if !continues && run.len() >= 2 {
                groups.push(BeamGroup {
                    note_indices: std::mem::take(&mut run),
                    flags: run_flags,
                });
            } else if !continues {
                run.clear();
            }
            if run.is_empty() {
                run_flags = glyph.flags;
                run_beat = beat;
                run_duration = note.end_tick - note.start_tick;
                run_staff = staff;
            }
            run.push(index);
        }
        if run.len() >= 2 {
            groups.push(BeamGroup {
                note_indices: run,
                flags: run_flags,
            });
        }
    }
    groups.sort_by_key(|group| group.note_indices[0]);
    groups
}

fn note_treble_staff(note: &crate::midi::ScoreNoteTiming) -> bool {
    match note.notation_lane.as_ref().map(|lane| lane.staff) {
        Some(1) => true,
        Some(2) => false,
        _ => note.pitch >= 60,
    }
}

fn notation_staff_layout(
    notes: &[crate::midi::ScoreNoteTiming],
) -> (BTreeMap<(u32, u32), u32>, u32) {
    let mut part_counts = BTreeMap::<u32, u32>::new();
    for lane in notes.iter().filter_map(|note| note.notation_lane.as_ref()) {
        let count = lane.staff_count.max(lane.staff).clamp(1, 8);
        part_counts
            .entry(lane.part_id)
            .and_modify(|current| *current = (*current).max(count))
            .or_insert(count);
    }
    if part_counts.is_empty() {
        return (BTreeMap::new(), 2);
    }
    let mut slots = BTreeMap::new();
    let mut next_slot = 1u32;
    for (part_id, count) in part_counts {
        for staff in 1..=count {
            slots.insert((part_id, staff), next_slot.min(8));
            next_slot = next_slot.saturating_add(1);
        }
    }
    let total = next_slot.saturating_sub(1).clamp(1, 8);
    (slots, total)
}

/// Build the staff/voice lookup once per loaded score, not once per visible
/// measure per frame. Source note indices preserve the sorted onset order.
pub struct NotationIndex {
    slots: BTreeMap<(u32, u32), u32>,
    pub staff_count: u32,
    lanes: BTreeMap<(u32, u32), Vec<usize>>,
    pub keys: crate::midi::KeyTimeline,
    pub(crate) key_samples: std::rc::Rc<[(u64, u64)]>,
    pub native_midi: bool,
    extensions: Vec<crate::sheet_rhythm::Extension>,
}

impl NotationIndex {
    pub fn new(score: &crate::midi::ScoreTiming) -> Self {
        let (slots, staff_count) = notation_staff_layout(&score.notes);
        let mut lanes = BTreeMap::<(u32, u32), Vec<usize>>::new();
        for (index, note) in score.notes.iter().enumerate() {
            if let Some(lane) = &note.notation_lane {
                lanes
                    .entry((lane.part_id, lane.staff))
                    .or_default()
                    .push(index);
            }
        }
        Self {
            slots,
            staff_count,
            lanes,
            keys: crate::midi::KeyTimeline::new(score),
            key_samples: std::rc::Rc::from([]),
            native_midi: !score.notes.iter().any(|n| n.notation_lane.is_some()),
            extensions: Vec::new(),
        }
    }

    /// Same metadata sample for widths, accidental state, spelling,
    /// staff bands and the final paint. Legacy/diagnostic paths keep the
    /// source tick lookup.
    pub fn measure_key(&self, start: f64) -> Option<(i8, bool)> {
        let tick = start.max(0.) as u64;
        let sample = self
            .key_samples
            .binary_search_by_key(&tick, |p| p.0)
            .ok()
            .map_or(tick, |i| self.key_samples[i].1);
        self.keys.at(sample)
    }
    pub fn note_staff(&self, note: &crate::midi::ScoreNoteTiming) -> u32 {
        note.notation_lane.as_ref().map_or_else(
            || if note_treble_staff(note) { 1 } else { 2 },
            |lane| {
                self.slots
                    .get(&(lane.part_id, lane.staff))
                    .copied()
                    .unwrap_or(8)
            },
        )
    }

    pub fn prepare_native(
        &mut self,
        score: &crate::midi::ScoreTiming,
        measures: &[crate::midi::Measure],
    ) {
        self.extensions = if self.native_midi {
            crate::sheet_rhythm::extensions(score, measures, |i| self.note_staff(&score.notes[i]))
        } else {
            Vec::new()
        };
    }
    pub(crate) fn extension(&self, i: usize) -> crate::sheet_rhythm::Extension {
        self.extensions.get(i).copied().unwrap_or_default()
    }
    pub fn written_end(&self, i: usize, note: &crate::midi::ScoreNoteTiming) -> u64 {
        note.end_tick.max(self.extension(i).end)
    }
    fn glyph(
        &self,
        i: usize,
        note: &crate::midi::ScoreNoteTiming,
        ppq: u16,
        diagnostic: bool,
    ) -> Option<NoteGlyph> {
        let mut glyph = display_note_glyph(
            note.end_tick.saturating_sub(note.start_tick),
            ppq,
            self.native_midi && !diagnostic,
        )?;
        if !diagnostic && self.extension(i).end != 0 {
            glyph.flags = glyph.flags.saturating_sub(1);
        }
        Some(glyph)
    }
    pub fn spacing(
        &self,
        i: usize,
        note: &crate::midi::ScoreNoteTiming,
        ppq: u16,
        key: Option<(i8, bool)>,
    ) -> u32 {
        // Reserve naturals cancelling an armure, and native enharmonic
        // spellings such as E# or Cb, not only black-key pitch classes.
        let native_accidental = self.native_midi && {
            let pitch = crate::sheet_spelling::pitch(note.pitch, key);
            pitch.alteration != 0 || key_alteration(pitch.letter, key.map_or(0, |(f, _)| f)) != 0
        };
        note_spacing(note, self.glyph(i, note, ppq, false), native_accidental)
    }

    fn lane(&self, identity: (u32, u32)) -> &[usize] {
        self.lanes
            .get(&identity)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

/// Prepare native MIDI simultaneous divisions and, in detailed plans,
/// single notes, preserving the same accidental state as the renderer. MusicXML
/// retains explicit voices. Integer MIDI measures own attacks and
/// use the full quantized duration, even across a barline.
pub fn prepare_chords(
    score: &crate::midi::ScoreTiming,
    index: &NotationIndex,
    start: f64,
    end: f64,
    attacks: std::ops::Range<usize>,
    prepare_single: bool,
    attack_owned: bool,
) -> Vec<crate::sheet_chord::Chord> {
    use crate::sheet_chord::{self, Head};
    if !index.native_midi {
        return Vec::new();
    }
    let key = index.measure_key(start);
    let mut accidentals = BTreeMap::new();
    let mut chords = Vec::new();
    let mut first = attacks.start;
    while first < attacks.end {
        let tick = score.notes[first].start_tick;
        let last =
            first + score.notes[first..attacks.end].partition_point(|n| n.start_tick == tick);
        let simultaneous = last - first >= 2;
        let prepare = simultaneous || prepare_single;
        let mut heads = Vec::new();
        let mut complete = true;
        for i in first..last {
            let note = &score.notes[i];
            if !attack_owned && note.end_tick as f64 <= start {
                complete = false;
                continue;
            }
            let staff = index.note_staff(note);
            let (letter, octave) = note_staff_reference(note);
            let note_key = effective_note_key(score, note, key);
            let spelling = render_spelling(note, note_key, letter, octave, false);
            let inferred = consume_accidental(
                &mut accidentals,
                0,
                spelling,
                note_key_alteration(note, score, note_key.map_or(0, |(f, _)| f), spelling.letter),
            );
            if prepare {
                if let Some(glyph) = index
                    .glyph(i, note, score.ppq, false)
                    .filter(|_| attack_owned || index.written_end(i, note) as f64 <= end)
                {
                    heads.push(Head {
                        staff,
                        steps: spelling.staff_steps,
                        collision_steps: crate::sheet_spelling::pitch(
                            note.pitch.clamp(21, 108),
                            key,
                        )
                        .steps_from(0, 4),
                        symbol: head_symbol(glyph),
                        category: if !glyph.stem {
                            4
                        } else if glyph.hollow_head {
                            0
                        } else {
                            1 + glyph.flags
                        },
                        dotted: glyph.dotted,
                        staccato: index.extension(i).staccato,
                        accidental: inferred.and_then(accidental_symbol),
                    });
                } else {
                    complete = false;
                }
            }
        }
        if prepare && complete && heads.len() == last - first {
            chords.push(sheet_chord::prepare(first, tick, heads));
        }
        first = last;
    }
    chords
}

pub fn staff_height(count: u32) -> f64 {
    86.0 + f64::from(count.saturating_sub(1)) * 71.0
}

/// A compact vertical envelope relative to the bottom line of each staff,
/// in signed milli-em, conservatively derived from glyph metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaffBand {
    low: i32,
    high: i32,
}
impl Default for StaffBand {
    fn default() -> Self {
        Self { low: 0, high: 1000 }
    }
}
impl StaffBand {
    fn union(self, other: Self) -> Self {
        Self {
            low: self.low.min(other.low),
            high: self.high.max(other.high),
        }
    }
    fn glyph(&mut self, symbol: char, y: i32) {
        if let Some(e) = crate::sheet_metrics::GlyphExtent::at(symbol, 0, y) {
            self.low = self.low.min(e.bottom);
            self.high = self.high.max(e.top);
        }
    }
}
pub type StaffBands = [StaffBand; 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NativeBands([StaffBand; 2]);
impl Default for NativeBands {
    fn default() -> Self {
        Self([StaffBand { low: 0, high: 2000 }; 2])
    }
}
impl NativeBands {
    pub(crate) fn union(self, other: Self) -> Self {
        Self([self.0[0].union(other.0[0]), self.0[1].union(other.0[1])])
    }
    pub(crate) const MIN_GAP: i32 = 4000;
    pub(crate) fn required_gap(self) -> i32 {
        Self::MIN_GAP.max(self.0[1].high - self.0[0].low + 500)
    }
    fn include(&mut self, staff: u32, low: i32, high: i32) {
        if let Some(band) = self.0.get_mut(staff.saturating_sub(1) as usize) {
            *band = band.union(StaffBand { low, high });
        }
    }
    fn glyph(&mut self, staff: u32, symbol: char, y: i32) {
        if let Some(e) = crate::sheet_metrics::GlyphExtent::at(symbol, 0, 0) {
            self.include(staff, y + 2 * e.bottom, y + 2 * e.top);
        }
    }
    pub(crate) fn body(
        chords: &[crate::sheet_chord::Chord],
        beams: &[crate::sheet_beam::Beam],
        rests: &[crate::sheet_rhythm::StaffRest],
    ) -> Self {
        let mut bands = Self::default();
        for chord in chords {
            for h in &chord.heads {
                let staff = h.head.staff;
                let y = h.head.y();
                bands.glyph(staff, h.head.symbol, y);
                if let (Some(symbol), Some(_)) = (h.head.accidental, h.accidental_x) {
                    bands.glyph(staff, symbol, y);
                }
                if h.head.dotted {
                    bands.glyph(staff, '\u{e1e7}', y);
                }
                if h.head.staccato {
                    bands.glyph(
                        staff,
                        '\u{e4a3}',
                        crate::sheet_chord::staccato_position(*h).1,
                    );
                }
            }
            for l in &chord.ledgers {
                // Native horizontal line bounds: +/-1/50 em.
                bands.include(l.staff, l.y - 40, l.y + 40);
            }
            for stem in &chord.stems {
                bands.include(stem.staff, stem.low, stem.high);
                if stem.flags > 0 && !stem.beamed {
                    let y = if stem.up { stem.high } else { stem.low };
                    bands.glyph(
                        stem.staff,
                        crate::sheet_chord::flag_symbol(stem.flags, stem.up),
                        y,
                    );
                }
            }
        }
        for &beam in beams {
            if let Some((a, b)) = beam.stems(chords) {
                let y1 = a.tip();
                let y2 = b.tip();
                // Same source direction and bar spacing as the painter.
                let offset =
                    i32::from(beam.flags.saturating_sub(1)) * 375 * if a.up { -1 } else { 1 };
                bands.include(
                    beam.staff,
                    y1.min(y2) + offset.min(0) - 125,
                    y1.max(y2) + offset.max(0) + 125,
                );
            }
        }
        for rest in rests {
            let glyph = native_rest_glyph(rest);
            bands.glyph(rest.staff, rest_symbol(glyph), 1000);
            if glyph.dotted {
                bands.glyph(rest.staff, '\u{e1e7}', 1250);
            }
        }
        bands
    }
    pub(crate) fn header(mut self, h: crate::sheet_header::Header) -> Self {
        for (i, clef) in h.symbols.clefs.into_iter().enumerate() {
            let Some(clef) = clef else {
                continue;
            };
            let staff = i as u32 + 1;
            if h.clef {
                self.glyph(staff, clef.symbol(), i32::from(clef.steps()) * 250);
            }
            if h.key {
                let (glyph, _) = h.key_pattern();
                for steps in h.key_steps(clef) {
                    self.glyph(staff, glyph, i32::from(steps) * 250);
                }
            }
            if h.meter {
                match h.symbols.meter {
                    (4, 4) => self.glyph(staff, '\u{e08a}', 1000),
                    (2, 2) => self.glyph(staff, '\u{e08b}', 1000),
                    (n, d) => {
                        for (number, y) in [(u16::from(n), 1500), (d, 500)] {
                            for glyph in crate::sheet_header::meter_digits(number) {
                                self.glyph(staff, glyph, y);
                            }
                        }
                    }
                }
            }
        }
        self
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StaffGeometry {
    bottoms: [f64; 8],
    pub height: f64,
    native: Option<NativeHeight>,
}
#[derive(Debug, Clone, Copy)]
struct NativeHeight {
    origins: [i32; 2],
    span: i32,
}
impl StaffGeometry {
    pub fn normal(count: u32) -> Self {
        Self {
            bottoms: std::array::from_fn(|i| 65. + i as f64 * 71.),
            height: staff_height(count),
            native: None,
        }
    }
    pub fn bottom(self, staff: u32) -> f64 {
        self.bottoms[staff.saturating_sub(1).min(7) as usize]
    }
    pub(crate) fn from_native_bands(bands: NativeBands, count: u32, gap: i32) -> Self {
        let mut g = Self::normal(count);
        let [upper, lower] = bands.0;
        let px = crate::sheet_chord::logical;
        let gap = NativeBands::MIN_GAP.max(gap);
        let origins = [upper.high, upper.high + gap];
        let span = if count == 2 {
            origins[1] - lower.low
        } else {
            origins[0] - upper.low
        };
        g.bottoms[0] = px(origins[0] + 500);
        if count == 2 {
            g.bottoms[1] = px(origins[1] + 500);
        }
        g.height = px(span + 1000);
        g.native = Some(NativeHeight { origins, span });
        g
    }

    /// Truncate the symbol span and half-em margin separately; convert each origin after
    /// adding a quarter em. Keep logical coordinates for the Cairo CTM.
    pub(crate) fn rasterized(mut self, em: i32) -> Self {
        let Some(n) = self.native else {
            return self;
        };
        let convert = |v| crate::sheet_metrics::raster_units(v, 2000, em);
        let (Some(a), Some(b), Some(span), Some(margin)) = (
            convert(n.origins[0] + 500),
            convert(n.origins[1] + 500),
            convert(n.span),
            convert(1000),
        ) else {
            return self;
        };
        let unit = crate::sheet_metrics::LOGICAL_EM / f64::from(em);
        self.bottoms[0] = f64::from(a) * unit;
        self.bottoms[1] = f64::from(b) * unit;
        self.height = (f64::from(span) + f64::from(margin)) * unit;
        self
    }
    pub fn from_bands(bands: StaffBands, count: u32) -> Self {
        let mut geom = Self::normal(count);
        let px = |m| f64::from(m) * crate::sheet_metrics::LOGICAL_EM / 1000.;
        geom.bottoms[0] = 65_f64.max(px(bands[0].high) + 8.);
        if count == 2 {
            geom.bottoms[1] = geom.bottoms[0] + 71_f64.max(px(bands[1].high - bands[0].low) + 8.);
        }
        let last = count.saturating_sub(1).min(1) as usize;
        geom.height = geom.bottoms[last] + 21_f64.max(-px(bands[last].low) + 8.);
        geom
    }
}

/// Aggregate native note bounds by their owning attack measure.
/// Fractional-grid fallback still includes held notes.
/// A range-union tree keeps even millions of long overlapping notes from
/// requiring a note x measure scan. One compact result per measure; no
/// division or rest expansion here. The fallback for unusual MusicXML
/// staff models remains the existing geometry.
pub fn measure_staff_bands(
    score: &crate::midi::ScoreTiming,
    measures: &[crate::midi::Measure],
    index: &NotationIndex,
) -> Option<Vec<StaffBands>> {
    if !index.native_midi || index.staff_count > 2 || measures.is_empty() {
        return None;
    }
    let ticks = measures
        .iter()
        .map(|m| m.ticks)
        .collect::<Option<Vec<_>>>()?;
    let attack_owned = ticks
        .iter()
        .all(|&(a, b)| a >= 0. && a.fract() == 0. && b.fract() == 0. && b > a);
    let size = measures.len().next_power_of_two();
    let mut tree = if attack_owned {
        vec![StaffBands::default(); measures.len()]
    } else {
        vec![StaffBands::default(); size * 2]
    };
    let mut bar = 0;
    for (i, note) in score.notes.iter().enumerate() {
        while bar < ticks.len() && ticks[bar].1 <= note.start_tick as f64 {
            bar += 1;
        }
        if bar == ticks.len() {
            break;
        }
        if !attack_owned && note.end_tick as f64 <= ticks[bar].0 {
            continue;
        }
        let staff = index.note_staff(note).saturating_sub(1).min(1) as usize;
        let key = effective_note_key(score, note, index.measure_key(ticks[bar].0));
        let (letter, octave) = note_staff_reference(note);
        let steps = render_spelling(note, key, letter, octave, false).staff_steps;
        let y = i32::from(steps) * 125;
        let mut band = StaffBand {
            low: y - 125,
            high: y + 125,
        };
        if let Some(g) = index.glyph(i, note, score.ppq, false) {
            band.glyph(head_symbol(g), y);
            // Upward stems may be shared with a lower simultaneous note.
            // Keep both directions when a division contains another note.
            let simultaneous = i
                .checked_sub(1)
                .is_some_and(|j| score.notes[j].start_tick == note.start_tick)
                || score
                    .notes
                    .get(i + 1)
                    .is_some_and(|n| n.start_tick == note.start_tick);
            if g.stem {
                for up in [true, false] {
                    if (up && steps > 4 && !simultaneous) || (!up && steps < 4) {
                        continue;
                    }
                    let tip = y + if up { 844 } else { -875 };
                    band.low = band.low.min(tip - 63);
                    band.high = band.high.max(tip + 63);
                    if g.flags > 0 {
                        band.glyph(crate::sheet_chord::flag_symbol(g.flags, up), tip);
                    }
                }
            }
            if g.dotted {
                band.glyph('\u{e1e7}', y + 125);
            }
        }
        if index.extension(i).staccato {
            band.glyph('\u{e4a3}', y + 282);
            band.glyph('\u{e4a3}', y - 282);
        }
        // Inferred natural/cancellation and spelling at a later bar can
        // change the diatonic step by one; conservatively cover that case.
        band.glyph('\u{e262}', y);
        band.glyph('\u{e260}', y);
        if attack_owned {
            tree[bar][staff] = tree[bar][staff].union(band);
            continue;
        }
        if note.end_tick as f64 > ticks[bar].1 {
            band.low -= 125;
            band.high += 125;
        }
        let last = ticks
            .partition_point(|&(start, _)| start < note.end_tick as f64)
            .max(bar + 1);
        let mut l = size + bar;
        let mut r = size + last;
        while l < r {
            if l % 2 == 1 {
                tree[l][staff] = tree[l][staff].union(band);
                l += 1;
            }
            if r % 2 == 1 {
                r -= 1;
                tree[r][staff] = tree[r][staff].union(band);
            }
            l /= 2;
            r /= 2;
        }
    }
    if attack_owned {
        return Some(tree);
    }
    for i in 1..size {
        for staff in 0..2 {
            let band = tree[i][staff];
            tree[i * 2][staff] = tree[i * 2][staff].union(band);
            tree[i * 2 + 1][staff] = tree[i * 2 + 1][staff].union(band);
        }
    }
    Some(tree[size..size + measures.len()].to_vec())
}
pub fn system_staff_geometry(bands: Option<&[StaffBands]>, count: u32) -> StaffGeometry {
    if let Some(bands) = bands {
        let merged = bands.iter().fold(StaffBands::default(), |a, b| {
            [a[0].union(b[0]), a[1].union(b[1])]
        });
        StaffGeometry::from_bands(merged, count)
    } else {
        StaffGeometry::normal(count)
    }
}

fn note_staff_reference(note: &crate::midi::ScoreNoteTiming) -> (u8, i16) {
    let lane = note.notation_lane.as_ref();
    if let Some(clef) = lane.and_then(|lane| lane.clef)
        && let Some(reference) = clef_bottom_reference(clef)
    {
        return reference;
    }
    match lane.map(|lane| lane.staff) {
        Some(1) => (2, 4),
        Some(2) => (4, 2),
        _ if note.pitch >= 60 => (2, 4),
        _ => (4, 2),
    }
}

fn clef_bottom_reference(clef: crate::midi::NotationClef) -> Option<(u8, i16)> {
    let (letter, octave) = match clef.sign {
        1 => (4_u8, 4_i16), // G4
        2 => (3_u8, 3_i16), // F3
        3 => (0_u8, 4_i16), // C4
        _ => return None,
    };
    let bottom = i32::from(octave) * 7 + i32::from(letter)
        - 2 * i32::from(clef.line.saturating_sub(1))
        + 7 * i32::from(clef.octave_change);
    Some((bottom.rem_euclid(7) as u8, bottom.div_euclid(7) as i16))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestKind {
    Whole,
    Half,
    Quarter,
    Flagged(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RestGlyph {
    kind: RestKind,
    dotted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Spelling {
    letter: u8,
    octave: i16,
    staff_steps: i16,
    alteration: i8,
}

fn key_alteration(letter: u8, fifths: i8) -> i8 {
    const SHARP_ORDER: [u8; 7] = [3, 0, 4, 1, 5, 2, 6]; // F C G D A E B
    const FLAT_ORDER: [u8; 7] = [6, 2, 5, 1, 4, 0, 3]; // B E A D G C F
    if fifths > 0 && SHARP_ORDER[..usize::from(fifths as u8).min(7)].contains(&letter) {
        1
    } else if fifths < 0
        && FLAT_ORDER[..usize::from(fifths.unsigned_abs()).min(7)].contains(&letter)
    {
        -1
    } else {
        0
    }
}

fn written_spelling(
    note: &crate::midi::ScoreNoteTiming,
    bottom_letter: u8,
    bottom_octave: i16,
) -> Option<Spelling> {
    let written = note.notation_lane.as_ref()?.pitch_spelling.as_ref()?;
    let alteration = i8::try_from(written.alter).ok()?;
    let octave = i16::from(written.octave);
    Some(Spelling {
        letter: written.step,
        octave,
        staff_steps: (octave - bottom_octave) * 7 + i16::from(written.step)
            - i16::from(bottom_letter),
        alteration,
    })
}

fn note_key_alteration(
    note: &crate::midi::ScoreNoteTiming,
    score: &crate::midi::ScoreTiming,
    fifths: i8,
    step: u8,
) -> i8 {
    note.notation_lane
        .as_ref()
        .and_then(|lane| score.notation_key_shape_at(lane.part_id, lane.staff, note.start_tick))
        .map(|shape| {
            shape
                .elements
                .iter()
                .find(|element| element.step == step)
                .and_then(|element| element.alter.parse::<i8>().ok())
                .unwrap_or(0)
        })
        .unwrap_or_else(|| key_alteration(step, fifths))
}

fn note_spelling(
    note: &crate::midi::ScoreNoteTiming,
    fifths: i8,
    bottom_letter: u8,
    bottom_octave: i16,
) -> Spelling {
    written_spelling(note, bottom_letter, bottom_octave).unwrap_or_else(|| {
        spell_pitch_from_bottom(note.pitch, fifths, bottom_letter, bottom_octave)
    })
}

fn effective_note_key(
    score: &crate::midi::ScoreTiming,
    note: &crate::midi::ScoreNoteTiming,
    fallback: Option<(i8, bool)>,
) -> Option<(i8, bool)> {
    let Some(lane) = note.notation_lane.as_ref() else {
        return fallback;
    };
    match score.notation_key_signature_at(lane.part_id, lane.staff, note.start_tick) {
        Some(key) => key.map(|k| (k.sharps_flats, k.minor)),
        None => lane
            .key_signature
            .map(|k| (k.sharps_flats, k.minor))
            .or(fallback),
    }
}

fn render_spelling(
    note: &crate::midi::ScoreNoteTiming,
    key: Option<(i8, bool)>,
    bottom_letter: u8,
    bottom_octave: i16,
    diagnostic: bool,
) -> Spelling {
    if diagnostic {
        return note_spelling(
            note,
            key.map_or(0, |(f, _)| f),
            bottom_letter,
            bottom_octave,
        );
    }
    written_spelling(note, bottom_letter, bottom_octave).unwrap_or_else(|| {
        let native = crate::sheet_spelling::pitch(note.pitch, key);
        Spelling {
            letter: native.letter,
            octave: native.octave,
            staff_steps: native.steps_from(bottom_letter, bottom_octave),
            alteration: native.alteration,
        }
    })
}

fn spell_pitch_from_bottom(
    pitch: u8,
    fifths: i8,
    bottom_letter: u8,
    bottom_octave: i16,
) -> Spelling {
    let pitch_class = pitch % 12;
    const NATURAL_PITCH_CLASSES: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];
    let candidates = (0u8..7)
        .flat_map(|letter| {
            [-1i8, 0, 1].map(move |alteration| {
                (
                    letter,
                    alteration,
                    (i16::from(NATURAL_PITCH_CLASSES[usize::from(letter)])
                        + i16::from(alteration)
                        + 12) as u8
                        % 12,
                )
            })
        })
        .filter(|candidate| candidate.2 == pitch_class)
        .collect::<Vec<_>>();
    let selected = candidates
        .iter()
        .find(|&&(letter, alteration, _)| alteration == key_alteration(letter, fifths))
        .copied()
        .or_else(|| {
            if NATURAL_PITCH_CLASSES.contains(&pitch_class) {
                candidates
                    .iter()
                    .find(|(_, alteration, _)| *alteration == 0)
                    .copied()
            } else if fifths < 0 {
                candidates
                    .iter()
                    .find(|(_, alteration, _)| *alteration == -1)
                    .copied()
            } else {
                candidates
                    .iter()
                    .find(|(_, alteration, _)| *alteration == 1)
                    .copied()
            }
        })
        .or_else(|| {
            candidates
                .iter()
                .find(|(_, alteration, _)| *alteration == 0)
                .copied()
        })
        .expect("every MIDI pitch class has a diatonic spelling");
    let (letter, alteration, _) = selected;
    let nominal_pitch =
        i16::from(NATURAL_PITCH_CLASSES[usize::from(letter)]) + i16::from(alteration);
    let octave = i16::from(pitch / 12) - 1
        + if nominal_pitch < 0 {
            1
        } else if nominal_pitch >= 12 {
            -1
        } else {
            0
        };
    let staff_steps = (octave - bottom_octave) * 7 + i16::from(letter) - i16::from(bottom_letter);
    Spelling {
        letter,
        octave,
        staff_steps,
        alteration,
    }
}

fn consume_accidental(
    measure: &mut BTreeMap<(u32, i16, u8), i8>,
    staff_id: u32,
    spelling: Spelling,
    key_alter: i8,
) -> Option<Accidental> {
    let current = measure
        .entry((staff_id, spelling.octave, spelling.letter))
        .or_insert(key_alter);
    if *current == spelling.alteration {
        return None;
    }
    let accidental = match spelling.alteration {
        0 => Accidental::Natural,
        1 => Accidental::Sharp,
        -1 => Accidental::Flat,
        2 => Accidental::DoubleSharp,
        -2 => Accidental::DoubleFlat,
        other => Accidental::Other(other),
    };
    *current = spelling.alteration;
    Some(accidental)
}

fn accidental_symbol(accidental: Accidental) -> Option<char> {
    match accidental {
        Accidental::Sharp => Some('\u{e262}'),
        Accidental::Natural => Some('\u{e261}'),
        Accidental::Flat => Some('\u{e260}'),
        Accidental::DoubleSharp => Some('\u{e263}'),
        Accidental::DoubleFlat => Some('\u{e264}'),
        Accidental::Other(_) => None,
    }
}
fn draw_accidental(ctx: &Context, x: f64, y: f64, accidental: Accidental) {
    if clef_glyphs_enabled()
        && crate::music_font::bravura_registered()
        && let Some(symbol) = accidental_symbol(accidental)
    {
        music_symbol(ctx, symbol, x, y);
        return;
    }
    ctx.set_line_width(1.35);
    match accidental {
        Accidental::Sharp => {
            stroke(ctx, x + 2.0, y - 8.0, x + 1.0, y + 7.0);
            stroke(ctx, x + 7.0, y - 10.0, x + 6.0, y + 5.0);
            stroke(ctx, x, y - 2.0, x + 9.0, y - 4.0);
            stroke(ctx, x, y + 3.0, x + 9.0, y + 1.0);
        }
        Accidental::Natural => {
            stroke(ctx, x + 2.0, y - 7.0, x + 2.0, y + 7.0);
            stroke(ctx, x + 8.0, y - 9.0, x + 8.0, y + 5.0);
            stroke(ctx, x + 2.0, y + 3.0, x + 8.0, y + 1.0);
            stroke(ctx, x + 2.0, y + 6.0, x + 8.0, y + 4.0);
        }
        Accidental::Flat => {
            stroke(ctx, x + 2.5, y - 10.0, x + 2.5, y + 7.0);
            ctx.move_to(x + 2.5, y + 1.0);
            ctx.curve_to(x + 10.0, y - 2.0, x + 10.0, y + 4.0, x + 5.0, y + 7.0);
            ctx.curve_to(x + 3.0, y + 8.0, x + 2.5, y + 7.0, x + 2.5, y + 6.0);
            let _ = ctx.stroke();
        }
        Accidental::DoubleSharp => {
            stroke(ctx, x + 1.0, y - 6.0, x + 8.0, y + 5.0);
            stroke(ctx, x + 8.0, y - 6.0, x + 1.0, y + 5.0);
        }
        Accidental::DoubleFlat => {
            for offset in [0.0, 5.0] {
                let bx = x + offset;
                stroke(ctx, bx + 2.5, y - 10.0, bx + 2.5, y + 7.0);
                ctx.move_to(bx + 2.5, y + 1.0);
                ctx.curve_to(bx + 10.0, y - 2.0, bx + 10.0, y + 4.0, bx + 5.0, y + 7.0);
                ctx.curve_to(bx + 3.0, y + 8.0, bx + 2.5, y + 7.0, bx + 2.5, y + 6.0);
                let _ = ctx.stroke();
            }
        }
        Accidental::Other(alter) => {
            ctx.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
            ctx.set_font_size(11.0);
            ctx.move_to(x, y + 4.0);
            let _ = ctx.show_text(&format!("{alter:+}"));
        }
    }
}

fn draw_musicxml_note_accidental(ctx: &Context, x: f64, y: f64, value: &str, smufl: Option<&str>) {
    if crate::music_font::bravura_registered()
        && let Some(glyph) = smufl.and_then(crate::smufl_accidentals::accidental_glyph)
    {
        let _ = ctx.save();
        ctx.select_font_face("Bravura", FontSlant::Normal, FontWeight::Normal);
        ctx.set_font_size(25.0);
        ctx.move_to(x - 4.0, y + 7.0);
        let _ = ctx.show_text(&glyph.to_string());
        let _ = ctx.restore();
        return;
    }
    let glyph = match value {
        "sharp" => Some(Accidental::Sharp),
        "natural" => Some(Accidental::Natural),
        "flat" => Some(Accidental::Flat),
        "double-sharp" | "sharp-sharp" => Some(Accidental::DoubleSharp),
        "flat-flat" => Some(Accidental::DoubleFlat),
        _ => None,
    };
    if let Some(glyph) = glyph {
        draw_accidental(ctx, x, y, glyph);
    } else {
        ctx.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
        ctx.set_font_size(9.0);
        ctx.move_to(x, y + 4.0);
        let _ = ctx.show_text(value);
    }
}

/// Staff steps (from the bottom line) of the accidentals of a key
/// signature on any clef. The treble pattern (sharps F5 C5 G5 D5 A4 E5 B4,
/// flats B4 E5 A4 D5 G4 C5 F4) gives each letter; on another clef the same
/// letter is placed at the octave closest to its treble position relative to
/// the staff. This reproduces the usual bass-clef shape and keeps C-clef
/// signatures inside the staff (engraving convention of the port).
fn key_signature_steps(reference: (u8, i16), fifths: i8) -> Vec<i16> {
    const SHARPS_TREBLE: [(u8, i16); 7] = [(3, 5), (0, 5), (4, 5), (1, 5), (5, 4), (2, 5), (6, 4)];
    const FLATS_TREBLE: [(u8, i16); 7] = [(6, 4), (2, 5), (5, 4), (1, 5), (4, 4), (0, 5), (3, 4)];
    let pattern = if fifths > 0 {
        &SHARPS_TREBLE
    } else {
        &FLATS_TREBLE
    };
    pattern
        .iter()
        .take(usize::from(fifths.unsigned_abs()).min(7))
        .map(|&(letter, octave)| {
            // Treble staff: bottom line E4 = (2, 4).
            let treble = (octave - 4) * 7 + i16::from(letter) - 2;
            let base = (i16::from(letter) - i16::from(reference.0)).rem_euclid(7);
            (-2..=2)
                .map(|k| base + 7 * k)
                .min_by_key(|step| (step - treble).abs())
                .unwrap_or(base)
        })
        .collect()
}

fn draw_key_signature(
    ctx: &Context,
    x: f64,
    bottom: f64,
    reference: (u8, i16),
    _bass_positions: bool,
    fifths: i8,
) {
    if fifths == 0 {
        return;
    }
    let accidental = if fifths > 0 {
        Accidental::Sharp
    } else {
        Accidental::Flat
    };
    ctx.set_font_size(15.0);
    for (index, steps) in key_signature_steps(reference, fifths)
        .into_iter()
        .enumerate()
    {
        let nx = x + index as f64 * 11.0;
        draw_accidental(ctx, nx, bottom - f64::from(steps) * 4.0, accidental);
    }
}

fn key_element_symbol(element: &crate::midi::NotationKeyElement) -> String {
    if let Some(accidental) = &element.accidental {
        return match accidental.as_str() {
            "sharp" => "♯".to_owned(),
            "natural" => "♮".to_owned(),
            "flat" => "♭".to_owned(),
            "double-sharp" | "sharp-sharp" => "𝄪".to_owned(),
            "flat-flat" => "𝄫".to_owned(),
            "natural-sharp" => "♮♯".to_owned(),
            "natural-flat" => "♮♭".to_owned(),
            "quarter-sharp" => "¼♯".to_owned(),
            "quarter-flat" => "¼♭".to_owned(),
            "three-quarters-sharp" => "¾♯".to_owned(),
            "three-quarters-flat" => "¾♭".to_owned(),
            other => format!("[{other}]"),
        };
    }
    match element.alter.parse::<f64>().ok() {
        Some(0.0) => "♮".to_owned(),
        Some(1.0) => "♯".to_owned(),
        Some(-1.0) => "♭".to_owned(),
        Some(2.0) => "𝄪".to_owned(),
        Some(-2.0) => "𝄫".to_owned(),
        Some(alteration) => format!("{alteration:+}"),
        None => "?".to_owned(),
    }
}

fn draw_musicxml_key_elements(
    ctx: &Context,
    x: f64,
    bottom: f64,
    reference: (u8, i16),
    elements: &[crate::midi::NotationKeyElement],
    naturalize: bool,
) -> f64 {
    ctx.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
    ctx.set_font_size(14.0);
    for (index, element) in elements.iter().enumerate() {
        let octave = element.octave.map_or(reference.1 + 1, i16::from);
        let steps = (octave - reference.1) * 7 + i16::from(element.step) - i16::from(reference.0);
        ctx.move_to(
            x + index as f64 * 14.0,
            bottom - f64::from(steps) * 4.0 + 5.0,
        );
        let symbol = if naturalize {
            "♮".to_owned()
        } else {
            key_element_symbol(element)
        };
        let _ = ctx.show_text(&symbol);
    }
    elements.len() as f64 * 14.0
}

fn draw_key_cancellation(
    ctx: &Context,
    x: f64,
    bottom: f64,
    reference: (u8, i16),
    _bass_positions: bool,
    fifths: i8,
) {
    ctx.set_font_size(15.0);
    for (index, steps) in key_signature_steps(reference, fifths)
        .into_iter()
        .enumerate()
    {
        draw_accidental(
            ctx,
            x + index as f64 * 11.0,
            bottom - f64::from(steps) * 4.0,
            Accidental::Natural,
        );
    }
}

fn cancel_fifths_for_point(
    point: &crate::midi::NotationKeySignaturePoint,
    active: Option<crate::midi::NotationKeySignature>,
) -> Option<i8> {
    point.cancel_fifths.or_else(|| {
        point
            .key_signature
            .filter(|signature| signature.sharps_flats == 0)
            .and_then(|_| active.map(|signature| signature.sharps_flats))
    })
}

/// SMuFL clef glyph (Bravura) for a G, F or C clef label ("G2", "F4+8"…)
/// and its octave change: gClef/fClef/cClef and their 8va/8vb/15ma/15mb
/// forms. Using standard clef symbols instead of text is a choice of the
/// local preview geometry.
fn clef_glyph(label: &str, clef: Option<crate::midi::NotationClef>) -> Option<char> {
    let octave = clef.map_or(0, |clef| clef.octave_change);
    let glyph = match (label.chars().next()?, octave) {
        ('G', 0) => '\u{E050}',
        ('G', -1) => '\u{E052}',
        ('G', 1) => '\u{E053}',
        ('G', -2) => '\u{E051}',
        ('G', 2) => '\u{E054}',
        ('F', 0) => '\u{E062}',
        ('F', -1) => '\u{E064}',
        ('F', 1) => '\u{E065}',
        ('F', -2) => '\u{E063}',
        ('F', 2) => '\u{E066}',
        ('C', 0) => '\u{E05C}',
        ('C', -1) => '\u{E05D}',
        _ => return None,
    };
    Some(glyph)
}

#[cfg(test)]
thread_local! {
    /// Pixel tests compare renders within one process where another test may
    /// register Bravura at any moment: clef glyphs are opt-in under test.
    static CLEF_GLYPHS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
fn clef_glyphs_enabled() -> bool {
    #[cfg(test)]
    {
        CLEF_GLYPHS.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        true
    }
}

/// Clef symbol with its origin on the clef line (`line_y`); falls back to
/// the text label without the music font.
fn draw_clef_mark(
    ctx: &Context,
    label: &str,
    clef: Option<crate::midi::NotationClef>,
    x: f64,
    line_y: f64,
) {
    if clef_glyphs_enabled()
        && crate::music_font::bravura_registered()
        && let Some(glyph) = clef_glyph(label, clef)
    {
        music_symbol(ctx, glyph, x, line_y);
        return;
    }
    ctx.move_to(x, line_y + 5.0);
    let _ = ctx.show_text(label);
    ctx.new_path();
}

fn notation_clef_label(lane: &crate::midi::NotationLane) -> Option<String> {
    if let Some(clef) = lane.clef {
        return Some(match clef.sign {
            1 => format!("G{}{}", clef.line, octave_label(clef.octave_change)),
            2 => format!("F{}{}", clef.line, octave_label(clef.octave_change)),
            3 => format!("C{}{}", clef.line, octave_label(clef.octave_change)),
            4 => "Perc".to_owned(),
            5 => "TAB".to_owned(),
            6 => String::new(),
            _ => return None,
        });
    }
    match lane.staff {
        1 => Some("G2".to_owned()),
        2 => Some("F4".to_owned()),
        _ => None,
    }
}

fn octave_label(change: i8) -> String {
    match change {
        1 => " +8".to_owned(),
        2 => " +15".to_owned(),
        -1 => " -8".to_owned(),
        -2 => " -15".to_owned(),
        _ => String::new(),
    }
}

struct ClefDrawingGeometry<'a> {
    /// Opening clef position, before the key signature (which starts at
    /// panel x + 39).
    clef_x: f64,
    position: &'a dyn Fn(f64) -> f64,
    staff_bottom: &'a dyn Fn(u32) -> f64,
}

fn draw_clef_indicators(
    ctx: &Context,
    score: &crate::midi::ScoreTiming,
    index: &NotationIndex,
    measure_start: f64,
    measure_end: f64,
    geometry: &ClefDrawingGeometry<'_>,
) {
    ctx.select_font_face("Sans", FontSlant::Normal, FontWeight::Bold);
    ctx.set_font_size(12.0);
    for (&identity, &slot) in &index.slots {
        let lane_notes = index.lane(identity);
        if lane_notes.is_empty() {
            // A declared but currently empty staff still needs a clef.
            let label = match identity.1 {
                1 => Some(("G2", 8.0)),
                2 => Some(("F4", 24.0)),
                _ => None,
            };
            if let Some((label, offset)) = label {
                draw_clef_mark(
                    ctx,
                    label,
                    None,
                    geometry.clef_x,
                    (geometry.staff_bottom)(slot) - offset,
                );
            }
            continue;
        }
        let first =
            lane_notes.partition_point(|&i| (score.notes[i].start_tick as f64) < measure_start);
        let end = lane_notes.partition_point(|&i| (score.notes[i].start_tick as f64) < measure_end);
        let active_before = first
            .checked_sub(1)
            .map(|i| &score.notes[lane_notes[i]])
            .or_else(|| (first == end).then(|| &score.notes[lane_notes[0]]));
        let mut active = active_before
            .and_then(|note| note.notation_lane.as_ref())
            .and_then(notation_clef_label);
        if let (Some(note), Some(label)) = (
            active_before,
            active_before
                .and_then(|note| note.notation_lane.as_ref())
                .and_then(notation_clef_label),
        ) && !label.is_empty()
        {
            let clef = note.notation_lane.as_ref().and_then(|lane| lane.clef);
            let line = clef.map_or(2, |clef| clef.line);
            draw_clef_mark(
                ctx,
                &label,
                clef,
                geometry.clef_x,
                (geometry.staff_bottom)(slot) - f64::from(line.saturating_sub(1)) * 8.0,
            );
        }
        let mut first_marker = active.is_none();
        for &note_index in &lane_notes[first..end] {
            let note = &score.notes[note_index];
            let Some(lane) = note.notation_lane.as_ref() else {
                continue;
            };
            let Some(label) = notation_clef_label(lane) else {
                continue;
            };
            if active.as_deref() == Some(label.as_str()) {
                continue;
            }
            if !label.is_empty() {
                let x = if first_marker {
                    geometry.clef_x
                } else {
                    (geometry.position)(note.start_tick as f64) - 12.0
                };
                let clef = lane.clef;
                let line = clef.map_or(2, |clef| clef.line);
                let y = (geometry.staff_bottom)(slot) - f64::from(line.saturating_sub(1)) * 8.0;
                draw_clef_mark(ctx, &label, clef, x, y);
            }
            active = Some(label);
            first_marker = false;
        }
    }
}
#[cfg(test)]
pub fn placement(pitch: u8) -> Placement {
    let (degree, sharp) = match pitch % 12 {
        0 => (0, false),
        1 => (0, true),
        2 => (1, false),
        3 => (1, true),
        4 => (2, false),
        5 => (3, false),
        6 => (3, true),
        7 => (4, false),
        8 => (4, true),
        9 => (5, false),
        10 => (5, true),
        _ => (6, false),
    };
    // E4 (MIDI 64) is the bottom line of the treble staff.
    let octave = i16::from(pitch / 12) - 1;
    Placement {
        staff_steps: octave * 7 + degree - 30,
        sharp,
    }
}
fn stroke(ctx: &Context, x: f64, y: f64, x2: f64, y2: f64) {
    ctx.move_to(x, y);
    ctx.line_to(x2, y2);
    let _ = ctx.stroke();
}

#[cfg(test)]
fn bass_steps(pitch: u8) -> i16 {
    // The bottom line of a bass staff is G2, twelve diatonic steps below E4.
    placement(pitch).staff_steps + 12
}

#[cfg(test)]
pub fn draw_staff(ctx: &Context, pitches: &[u8], x: f64, y: f64, width: f64) {
    let _ = ctx.save();
    let height = 157.;
    ctx.set_source_rgba(0.025, 0.06, 0.095, 0.94);
    ctx.rectangle(x, y, width, height);
    let _ = ctx.fill();
    ctx.set_source_rgb(0.82, 0.9, 0.98);
    ctx.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
    ctx.set_font_size(13.);
    ctx.move_to(x + 12., y + 20.);
    let _ = ctx.show_text("Portées : hauteurs de l'accord");
    let treble_bottom = y + 65.;
    let bass_bottom = y + 136.;
    ctx.set_line_width(1.);
    ctx.set_source_rgb(0.66, 0.73, 0.85);
    for bottom in [treble_bottom, bass_bottom] {
        for line in 0..5 {
            let y = bottom - f64::from(line) * 8.;
            stroke(ctx, x + 16., y, x + width - 14., y);
        }
    }
    ctx.set_font_size(12.);
    ctx.move_to(x + 19., treble_bottom - 14.);
    let _ = ctx.show_text("Sol");
    ctx.move_to(x + 19., bass_bottom - 14.);
    let _ = ctx.show_text("Fa");
    ctx.set_source_rgb(0.95, 0.78, 0.37);
    let mut notes: Vec<u8> = pitches.iter().copied().take(7).collect();
    notes.sort_unstable();
    notes.dedup();
    let mut previous: Option<(bool, i16, bool)> = None;
    let mut outside = Vec::new();
    for pitch in notes {
        let treble = pitch >= 60;
        let place = placement(pitch);
        let steps = if treble {
            place.staff_steps
        } else {
            bass_steps(pitch)
        };
        let bottom = if treble { treble_bottom } else { bass_bottom };
        let yy = bottom - f64::from(steps) * 4.;
        // Chord members share a horizontal position. Adjacent staff steps
        // alternate columns so that their noteheads remain readable.
        let shifted = previous.is_some_and(|(staff, prior, shifted)| {
            staff == treble && steps - prior <= 1 && !shifted
        });
        previous = Some((treble, steps, shifted));
        let nx = x + width * 0.55 + if shifted { 12. } else { 0. };
        // Keep extreme octave notes inside the panel while explicitly
        // showing their note number, rather than drawing outside the clip.
        let bounds = if treble {
            (y + 25., y + 81.)
        } else {
            (y + 91., y + 149.)
        };
        if !(bounds.0..bounds.1).contains(&yy) {
            outside.push(pitch.to_string());
            continue;
        }
        if steps >= 10 {
            for s in (10..=steps).step_by(2) {
                stroke(
                    ctx,
                    nx - 9.,
                    bottom - f64::from(s) * 4.,
                    nx + 9.,
                    bottom - f64::from(s) * 4.,
                );
            }
        } else if steps <= -2 {
            for s in (steps..=-2).rev().filter(|s| s % 2 == 0) {
                stroke(
                    ctx,
                    nx - 9.,
                    bottom - f64::from(s) * 4.,
                    nx + 9.,
                    bottom - f64::from(s) * 4.,
                );
            }
        }
        let _ = ctx.save();
        ctx.translate(nx, yy);
        ctx.rotate(-0.27);
        ctx.scale(1.12, 0.73);
        ctx.arc(0., 0., 4.5, 0., std::f64::consts::TAU);
        let _ = ctx.fill();
        let _ = ctx.restore();
        if steps >= 4 {
            stroke(ctx, nx - 5., yy, nx - 5., yy + 20.);
        } else {
            stroke(ctx, nx + 5., yy, nx + 5., yy - 20.);
        }
        if place.sharp {
            ctx.select_font_face("Sans", FontSlant::Normal, FontWeight::Bold);
            ctx.set_font_size(12.);
            ctx.move_to(nx - 16., yy + 4.);
            let _ = ctx.show_text("#");
        }
    }
    if !outside.is_empty() {
        ctx.set_font_size(9.);
        ctx.move_to(x + 18., y + 87.);
        let _ = ctx.show_text(&format!("Hors portée MIDI : {}", outside.join(", ")));
    }
    let _ = ctx.restore();
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SheetPalette {
    pub paper: crate::Color,
    pub active: crate::Color,
    pub division: crate::Color,
    pub ink: crate::Color,
    pub lines: crate::Color,
}

#[cfg(test)]
const PREVIEW_PALETTE: SheetPalette = SheetPalette {
    paper: crate::Color::rgba(0.025, 0.06, 0.095, 0.94),
    active: crate::Color::rgba(0.025, 0.06, 0.095, 0.94),
    division: crate::Color::rgba(0.95, 0.78, 0.37, 1.0),
    ink: crate::Color::rgba(0.95, 0.78, 0.37, 1.0),
    lines: crate::Color::rgba(0.66, 0.73, 0.85, 1.0),
};

#[derive(Debug, Clone, Copy)]
pub(crate) struct RasterProjection {
    origin: f64,
    x_unit: f64,
    y_unit: f64,
    system_margin: f64,
}
impl RasterProjection {
    pub(crate) fn new(origin: f64, x_em: i32, y_em: i32) -> Option<Self> {
        (origin.is_finite() && x_em > 0 && y_em > 0).then_some(Self {
            origin,
            x_unit: 32. / f64::from(x_em),
            y_unit: 32. / f64::from(y_em),
            system_margin: crate::sheet_metrics::system_margin(),
        })
    }
    pub(crate) fn with_system_margin(mut self, margin: f64) -> Self {
        self.system_margin = margin;
        self
    }
    fn trunc(v: f64) -> f64 {
        // Accumulated rational values are represented by f64 in the
        // current layout. Stabilize only arithmetic noise at an integer.
        let rounded = v.round();
        if (v - rounded).abs() <= 1e-9 {
            rounded
        } else {
            v.trunc()
        }
    }
    pub(crate) fn x(self, x: f64) -> f64 {
        Self::trunc((self.origin + x) / self.x_unit) * self.x_unit - self.origin
    }
    /// Native closing bars quantize the cumulative width relative to
    /// the system's 3/4-em origin, then add that origin back. The
    /// second bar at a key change instead quantizes the local offset.
    pub(crate) fn bar_offset(self, x: f64, system_relative: bool) -> f64 {
        let origin = if system_relative {
            self.origin - self.system_margin
        } else {
            0.
        };
        Self::trunc((origin + x) / self.x_unit) * self.x_unit - origin
    }
    fn y(self, bottom: f64, y: f64) -> f64 {
        bottom - Self::trunc((bottom - y) / self.y_unit) * self.y_unit
    }
}
/// Axis of the actually drawn musical content (not the clef/key area).
/// Used by the view's hit map; coordinates are in its logical local units.
#[derive(Debug, Clone)]
pub struct MeasureAxis {
    pub left: f64,
    pub right: f64,
    pub start: f64,
    pub end: f64,
    pub divisions: std::rc::Rc<[crate::sheet_layout::PositionedDivision]>,
    // Preserve the rational drawing origins. Native hit intervals
    // are the independently truncated raster edges, not the origin
    // reconstructed from two rounded edges.
    pub(crate) engraving: Option<std::rc::Rc<[crate::sheet_layout::PositionedDivision]>>,
    raster: Option<RasterProjection>,
}

impl MeasureAxis {
    pub fn position(&self, tick: f64) -> f64 {
        self.position_in(tick, &self.divisions)
    }
    pub(crate) fn engraving_position(&self, tick: f64) -> f64 {
        self.position_in(tick, self.engraving.as_deref().unwrap_or(&self.divisions))
    }
    fn position_in(&self, tick: f64, divisions: &[crate::sheet_layout::PositionedDivision]) -> f64 {
        if divisions.is_empty() {
            return self.left
                + ((tick - self.start) / (self.end - self.start).max(1.0)).clamp(0.0, 1.0)
                    * (self.right - self.left);
        }
        if tick >= self.end {
            return self.right;
        }
        let i = divisions.partition_point(|d| d.tick <= tick);
        let Some(a) = i.checked_sub(1).and_then(|j| divisions.get(j)) else {
            return divisions[0].middle();
        };
        let (next_tick, next_x) = divisions
            .get(i)
            .map_or((self.end, self.right), |d| (d.tick, d.middle()));
        if next_tick <= a.tick {
            return a.middle();
        }
        a.middle()
            + (next_x - a.middle()) * ((tick - a.tick) / (next_tick - a.tick)).clamp(0.0, 1.0)
    }
    fn raster_x(&self, x: f64) -> f64 {
        self.raster.map_or(x, |r| r.x(x))
    }
    fn raster_y(&self, bottom: f64, y: f64) -> f64 {
        self.raster.map_or(y, |r| r.y(bottom, y))
    }
    pub(crate) fn contains_raster_x(&self, x: f64, width: f64) -> Option<bool> {
        let r = self.raster?;
        let pixel = crate::sheet_layout::native_pixel_x(r.origin + x, 1. / r.x_unit)?;
        Some(
            pixel >= RasterProjection::trunc(r.origin / r.x_unit) as i32
                && pixel < RasterProjection::trunc((r.origin + width) / r.x_unit) as i32,
        )
    }
    pub(crate) fn selected_slot(&self, x: f64) -> Option<usize> {
        if let Some(r) = self.raster {
            let pixel = crate::sheet_layout::native_pixel_x(r.origin + x, 1. / r.x_unit)?;
            crate::sheet_layout::native_pixel_slot(
                pixel,
                self.divisions.iter().map(|d| {
                    (
                        RasterProjection::trunc((r.origin + d.left) / r.x_unit) as i32,
                        RasterProjection::trunc((r.origin + d.right) / r.x_unit) as i32,
                    )
                }),
            )
        } else {
            crate::sheet_layout::nearest_slot(&self.divisions, x)
        }
    }
    pub fn selected_tick(&self, x: f64) -> Option<f64> {
        self.selected_slot(x).map(|i| self.divisions[i].tick)
    }
}

#[derive(Clone, Copy)]
pub struct MeasureDrawing<'a> {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub scale: f64,
    pub bounds: (f64, f64),
    pub active_tick: Option<f64>,
    pub highlighted: bool,
    pub(crate) raster: Option<RasterProjection>,
    pub number: usize,
    pub palette: SheetPalette,
    pub diagnostic: bool,
    pub plan: Option<&'a crate::sheet_layout::MeasurePlan>,
    pub geometry: Option<StaffGeometry>,
    pub native_rests: Option<&'a [crate::sheet_rhythm::StaffRest]>,
    pub header: Option<crate::sheet_header::Header>,
    pub native_right_edge: bool,
    pub staff_prepainted: bool,
    pub signed_spacing: bool,
}

#[cfg(test)]
mod tests;

// SPDX-License-Identifier: AGPL-3.0-only

use crate::{
    midi::{Measure, ScoreTiming},
    notation, sheet_metrics,
};
use std::{cell::RefCell, collections::VecDeque, ops::Range, rc::Rc};

#[derive(Clone, Copy, Debug)]
pub struct Division {
    pub tick: f64,
    pub weight: f64,
}

#[derive(Debug)]
pub struct MeasurePlan {
    pub bounds: (f64, f64),
    pub divisions: Vec<Division>,
    pub native_rests: Option<Vec<crate::sheet_rhythm::StaffRest>>,
    pub chords: Vec<crate::sheet_chord::Chord>,
    pub beams: Vec<crate::sheet_beam::Beam>,
    pub width: f64,
    /// Native body spacing and attack ownership for integer MIDI bars.
    pub(crate) native_body: bool,
    native_bands: Option<notation::NativeBands>,
    positioned: RefCell<Option<PositionedCache>>,
}

const MAX_BEAT_DIVISIONS: usize = 500_000;
/// A quarter of musical time gets at least 1.5 em if space permits.
const QUARTER_WIDTH: f64 = 1500.0;

/// Widths are needed for the system break calculation, but complete
/// division/rest arrays are needed only for the visible measures.
/// Store a compact source and a byte-budgeted cache of detailed plans.
const MAX_CACHED_PLANS: usize = 64;
const MAX_CACHED_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
struct PlanCache {
    items: VecDeque<(usize, Rc<MeasurePlan>, usize)>,
    bytes: usize,
}

struct PlanSource {
    native_midi: bool,
    header: f64,
    include_beats: bool,
}

/// Reuse the width of identical rhythmic shapes without expanding their
/// silent runs. Restrict the shortcut to exact integer tick arithmetic
/// and bounded keys; unusual/fractional measures use the same full plan
/// computation as the renderer.
#[derive(PartialEq, Eq)]
struct WidthKey {
    length: u64,
    numerator: u8,
    denominator: u16,
    attacks: Vec<AttackKey>,
    key: Option<(i8, bool)>,
    native_body: bool,
}

#[derive(PartialEq, Eq)]
struct AttackKey {
    start: u64,
    duration: u64,
    written_duration: u64,
    staccato: bool,
    pitch: u8,
    staff: u32,
    lane: Option<crate::midi::NotationLane>,
}
impl PlanSource {
    fn native_body(&self, score: &ScoreTiming, m: &Measure) -> bool {
        self.native_midi
            && !score.notes.is_empty()
            && crate::sheet_rhythm::integer_bounds(score, m).is_some()
    }
    fn new(score: &ScoreTiming, measures: &[Measure], index: &notation::NotationIndex) -> Self {
        // Conservative reservation for the still-existing repeated clef/key
        // renderer. Exact per-system key/cancellation widths will follow the
        // native measure-symbol model; do not silently clip custom key shapes.
        let key_width = score
            .key_signatures
            .iter()
            .map(|p| f64::from(p.sharps_flats.unsigned_abs().min(7)) * 11.0)
            .chain(score.notation_key_signatures.iter().map(|p| {
                let conventional = p.key_signature.map_or(0.0, |k| {
                    f64::from(k.sharps_flats.unsigned_abs().min(7)) * 11.0
                });
                let custom = p.key_shape.as_ref().map_or(0.0, |s| {
                    (s.elements.len() + s.cancelled_elements.len()) as f64 * 14.0
                });
                conventional.max(custom)
            }))
            .fold(0.0, f64::max);
        let header = 62.0 + 2.0 * key_width;
        let include_beats = measures
            .iter()
            .map(|m| usize::from(m.numerator))
            .sum::<usize>()
            <= MAX_BEAT_DIVISIONS;
        Self {
            native_midi: index.native_midi,
            header,
            include_beats,
        }
    }

    fn width_key(
        &self,
        score: &ScoreTiming,
        m: &Measure,
        index: &notation::NotationIndex,
    ) -> Option<WidthKey> {
        if !self.native_midi {
            return None;
        }
        let (a, b) = crate::sheet_rhythm::integer_bounds(score, m)?;
        // All subtraction and beat positions must be exactly representable.
        if b > 1_u64 << 53
            || (self.include_beats
                && (m.denominator == 0 || u64::from(score.ppq) * 4 % u64::from(m.denominator) != 0))
        {
            return None;
        }
        let first = score.notes.partition_point(|n| n.start_tick < a);
        let last = score.notes.partition_point(|n| n.start_tick < b);
        if last - first > 64 || !score.notation_key_signatures.is_empty() {
            return None;
        }
        let key = index.measure_key(a as f64);
        let attacks = score.notes[first..last]
            .iter()
            .enumerate()
            .map(|(i, n)| AttackKey {
                start: n.start_tick - a,
                duration: n.end_tick.saturating_sub(n.start_tick),
                written_duration: index.written_end(first + i, n).saturating_sub(n.start_tick),
                staccato: index.extension(first + i).staccato,
                pitch: n.pitch,
                staff: index.note_staff(n),
                lane: n.notation_lane.clone(),
            })
            .collect();
        Some(WidthKey {
            length: b - a,
            numerator: m.numerator,
            denominator: m.denominator,
            attacks,
            key,
            native_body: self.native_body(score, m),
        })
    }

    fn build(
        &self,
        score: &ScoreTiming,
        m: &Measure,
        index: &notation::NotationIndex,
        detail: bool,
    ) -> MeasurePlan {
        let (start, end) = m.ticks.unwrap_or_else(|| {
            let middle = score.tick_at_seconds(m.start + (m.end - m.start) * 0.5);
            score.measure_bounds(middle)
        });
        // Actual attacks are indexed by onset. A long note crossing many
        // bars is not repeatedly visited by this pre-layout pass.
        let first = score
            .notes
            .partition_point(|n| (n.start_tick as f64) < start);
        let last = score.notes.partition_point(|n| (n.start_tick as f64) < end);
        let native_body = self.native_body(score, m);
        let mut events = if native_body {
            Vec::new()
        } else {
            vec![(start, 0_f64)]
        };
        let key = index.measure_key(start);
        let mut chords = notation::prepare_chords(
            score,
            index,
            start,
            end,
            first..last,
            detail || native_body,
            native_body,
        );
        // Pairing now has at most one candidate per staff. Compute it
        // in the width prepass too when the native body is used.
        let beams = if detail || native_body {
            crate::sheet_beam::connect(&mut chords, |i| index.written_end(i, &score.notes[i]))
        } else {
            Vec::new()
        };
        let mut next_chord = chords.iter().peekable();
        let mut i = first;
        while i < last {
            if let Some(chord) = next_chord.peek().filter(|c| c.first == i) {
                // Half-milli-em coordinates keep the native half-head
                // advances exact. For now the local visual bounds also
                // include ledger lines and the conservative flag envelope.
                let width = if native_body {
                    f64::from(chord.bounds.right - chord.bounds.left) / 2.
                } else if chord.heads.len() == 1 {
                    f64::from(index.spacing(i, &score.notes[i], score.ppq, key))
                } else {
                    f64::from(chord.width())
                };
                events.push((chord.tick as f64, width));
                i = chord.end();
                next_chord.next();
            } else {
                let note = &score.notes[i];
                events.push((
                    note.start_tick as f64,
                    f64::from(index.spacing(i, note, score.ppq, key)),
                ));
                i += 1;
            }
        }
        let native_rests = if self.native_midi {
            crate::sheet_rhythm::integer_bounds(score, m).map(|bounds| {
                let occupied = crate::sheet_rhythm::occupied(
                    score,
                    first..last,
                    index.staff_count,
                    |i| index.note_staff(&score.notes[i]),
                    |i| index.written_end(i, &score.notes[i]),
                );
                crate::sheet_rhythm::rests(&occupied, bounds, score.ppq, m.numerator, m.denominator)
            })
        } else {
            None
        };
        if let Some(rests) = &native_rests {
            events.extend(rests.iter().map(|r| {
                let w = f64::from(notation::native_rest_spacing(r));
                let left = if native_body {
                    chords
                        .binary_search_by_key(&r.start, |c| c.tick)
                        .ok()
                        .map_or(0, |i| chords[i].bounds.left.min(0))
                } else {
                    0
                };
                (r.start as f64, w - f64::from(left) / 2.)
            }));
        } else {
            let first_rest = score
                .rests
                .partition_point(|r| (r.start_tick as f64) < start);
            for rest in score.rests[first_rest..]
                .iter()
                .take_while(|r| (r.start_tick as f64) < end)
            {
                events.push((
                    rest.start_tick as f64,
                    f64::from(notation::rest_spacing(
                        rest.end_tick - rest.start_tick,
                        score.ppq,
                    )),
                ));
            }
        }
        // The beat grid contains at most 500k entries, as in midi::beat_grid.
        // If exceeded, keep attacks and rests and omit only synthetic beats.
        if !native_body && self.include_beats && m.denominator != 0 {
            let beat = f64::from(score.ppq) * 4.0 / f64::from(m.denominator);
            for b in 1..m.numerator {
                let tick = start + f64::from(b) * beat;
                if tick < end {
                    events.push((tick, 0.));
                }
            }
        }
        if events.is_empty() {
            events.push((start, 0.));
        }
        events.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut unique = Vec::<(f64, f64)>::new();
        for (tick, width) in events {
            if let Some(last) = unique.last_mut().filter(|last| last.0 == tick) {
                // Simultaneous events use the widest glyph, not the sum
                // across different staves. Chord collision handling remains
                // separate from this spacing envelope.
                last.1 = last.1.max(width);
            } else {
                unique.push((tick, width));
            }
        }
        let divisions = unique
            .iter()
            .enumerate()
            .map(|(i, &(tick, width))| {
                let next = unique.get(i + 1).map_or(end, |entry| entry.0);
                let proportional =
                    (next - tick).max(0.0) / f64::from(score.ppq.max(1)) * QUARTER_WIDTH;
                Division {
                    tick,
                    weight: if native_body {
                        width + f64::from(sheet_metrics::INTER_GLYPH)
                    } else {
                        proportional.max(width + f64::from(sheet_metrics::INTER_GLYPH))
                    },
                }
            })
            .collect::<Vec<_>>();
        let body = body_width(&divisions, native_body);
        let native_bands = (native_body
            && index.staff_count <= 2
            && chords.iter().map(|c| c.heads.len()).sum::<usize>() == last - first)
            .then(|| {
                notation::NativeBands::body(
                    &chords,
                    &beams,
                    native_rests.as_deref().unwrap_or_default(),
                )
            });
        MeasurePlan {
            bounds: (start, end),
            divisions,
            native_rests,
            chords,
            beams,
            width: self.header + body,
            native_body,
            native_bands,
            positioned: RefCell::new(None),
        }
    }
}

fn body_width(divisions: &[Division], native: bool) -> f64 {
    (divisions.iter().map(|d| d.weight).sum::<f64>()
        + if native {
            f64::from(sheet_metrics::INTER_GLYPH)
        } else {
            0.
        })
        * sheet_metrics::LOGICAL_EM
        / f64::from(sheet_metrics::EM)
}

pub struct PlanSet {
    source: PlanSource,
    pub widths: Vec<f64>,
    summaries: Vec<Summary>,
    bands: Option<Vec<notation::StaffBands>>,
    cache: RefCell<PlanCache>,
}

#[derive(Clone, Copy)]
struct Summary {
    width: f64,
    body: f64,
    count: usize,

    native: bool,
    native_bands: Option<notation::NativeBands>,
    symbols: Option<crate::sheet_header::Symbols>,
}
impl Summary {
    fn header(self, first: bool) -> Option<crate::sheet_header::Header> {
        self.symbols.map(|s| s.header(first))
    }
    fn width(self, first: bool) -> f64 {
        self.header(first)
            .map_or(self.width, |h| self.body + h.width())
    }
}
impl PlanSet {
    pub fn new(score: &ScoreTiming, measures: &[Measure], index: &notation::NotationIndex) -> Self {
        let source = PlanSource::new(score, measures, index);
        // A bounded one-shape memo handles repeated wide bars, including
        // sparse notes. Occupation is now derived solely from attacks
        // in that measure, so the attack key determines it exactly.
        let mut previous: Option<(WidthKey, Summary)> = None;
        use crate::sheet_header::{Clef, Symbols};
        let mut clefs = [None; 2];
        if index.staff_count <= 2 {
            if index.staff_count == 2 {
                clefs = [Some(Clef::Treble), Some(Clef::Bass)];
            } else {
                for n in &score.notes {
                    let i = index.note_staff(n).saturating_sub(1) as usize;
                    if let Some(c) = clefs.get_mut(i) {
                        let clef = n.notation_lane.as_ref().and_then(|l| l.clef).map(|c| {
                            if c.sign == 2 {
                                Clef::Bass
                            } else {
                                Clef::Treble
                            }
                        });
                        if c.is_none() {
                            *c = clef;
                        }
                    }
                }
            }
        }
        let mut prior_key = 0;
        let mut prior_meter = None;
        let summaries = measures
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let key = source.width_key(score, m, index);
                let mut result = if let (Some(key), Some((old, summary))) = (&key, &previous) {
                    if key == old {
                        *summary
                    } else {
                        let p = source.build(score, m, index, false);
                        Summary {
                            width: p.width,
                            body: p.width - source.header,
                            count: p.divisions.len(),

                            native: p.native_body,
                            native_bands: p.native_bands,
                            symbols: None,
                        }
                    }
                } else {
                    let p = source.build(score, m, index, false);
                    Summary {
                        width: p.width,
                        body: p.width - source.header,
                        count: p.divisions.len(),

                        native: p.native_body,
                        native_bands: p.native_bands,
                        symbols: None,
                    }
                };
                previous = key.map(|k| (k, result));
                let tick = m
                    .ticks
                    .map_or_else(|| score.tick_at_seconds(m.start), |b| b.0)
                    .max(0.) as u64;
                let fifths = index
                    .measure_key(tick as f64)
                    .map_or(0, |k| k.0)
                    .clamp(-7, 7);
                let meter = (m.numerator, m.denominator);
                // Current native model supports only full integer bars and
                // fixed G/F staves. Explicit MusicXML remains independent.
                result.symbols = (result.native
                    && index.staff_count <= 2
                    && clefs[0].is_some()
                    && score.notation_key_signatures.is_empty())
                .then_some(Symbols {
                    clefs,
                    fifths,
                    previous_fifths: prior_key,
                    key_changed: fifths != prior_key,
                    meter,
                    meter_changed: prior_meter != Some(meter),
                    terminal: i + 1 == measures.len(),
                });
                prior_key = fifths;
                prior_meter = Some(meter);
                result
            })
            .collect::<Vec<_>>();
        let widths = summaries.iter().map(|m| m.width).collect();
        // The native width pass already prepares all glyphs. Do not
        // independently approximate every note or retain the detailed plans.
        let bands = summaries
            .iter()
            .any(|s| s.native_bands.is_none() || s.symbols.is_none())
            .then(|| notation::measure_staff_bands(score, measures, index))
            .flatten();
        Self {
            source,
            widths,
            summaries,
            bands,
            cache: RefCell::new(PlanCache::default()),
        }
    }

    pub fn systems(&self, available: f64) -> Vec<System> {
        pack(
            self.summaries.len(),
            available,
            |i, first| self.summaries[i].width(first),
            |i| {
                self.summaries[i]
                    .symbols
                    .map_or(0, |_| self.summaries[i].count)
            },
        )
    }
    pub fn header(&self, number: usize, first: bool) -> Option<crate::sheet_header::Header> {
        self.summaries[number].header(first)
    }
    pub fn cell_width(
        &self,
        number: usize,
        system: &System,
        available: f64,
        final_system: bool,
    ) -> f64 {
        let summary = self.summaries[number];
        let width = summary.width(number == system.measures.start);
        if system.native_divisions == 0 {
            let fit = available / system.natural_width;
            width * if final_system { fit.min(1.) } else { fit }
        } else {
            let extra = system.extra(available, final_system);
            width + summary.symbols.map_or(0., |_| summary.count as f64 * extra)
        }
    }

    /// Signed native bodies may be negative and divisions nonmonotone.
    /// Only the full cell must be positive for the current viewport.
    /// Keep a protective fit for unsupported zero/inverted full cells.
    pub(crate) fn native_row_fit(
        &self,
        system: &System,
        available: f64,
        final_system: bool,
    ) -> (f64, f64) {
        let extra = system.extra(available, final_system);
        if available >= system.natural_width {
            return (available, 1.);
        }
        if (final_system || extra < 0.)
            && system.measures.clone().all(|i| {
                let s = self.summaries[i];
                s.symbols.is_some() && self.cell_width(i, system, available, final_system) >= 1.
            })
        {
            return (available, 1.);
        }
        (
            system.natural_width,
            (available / system.natural_width).min(1.),
        )
    }

    fn native_measure_bands(&self, i: usize, first: bool) -> Option<notation::NativeBands> {
        let s = *self.summaries.get(i)?;
        Some(s.native_bands?.header(s.header(first)?))
    }

    #[cfg(test)]
    fn native_system_bands(&self, range: Range<usize>) -> Option<(notation::NativeBands, i32)> {
        native_system_bands(range, |i, first| self.native_measure_bands(i, first))
    }

    fn legacy_geometry(&self, range: Range<usize>, staff_count: u32) -> notation::StaffGeometry {
        notation::system_staff_geometry(self.bands.as_ref().map(|b| &b[range]), staff_count)
    }

    #[cfg(test)]
    pub fn geometry(&self, range: Range<usize>, staff_count: u32) -> notation::StaffGeometry {
        self.native_system_bands(range.clone()).map_or_else(
            || self.legacy_geometry(range, staff_count),
            |(bands, gap)| notation::StaffGeometry::from_native_bands(bands, staff_count, gap),
        )
    }

    pub(crate) fn geometries(
        &self,
        systems: &[System],
        staff_count: u32,
    ) -> Vec<notation::StaffGeometry> {
        system_geometries(
            systems,
            staff_count,
            |i, first| self.native_measure_bands(i, first),
            |range| self.legacy_geometry(range, staff_count),
        )
    }

    pub fn plan(
        &self,
        number: usize,
        score: &ScoreTiming,
        measures: &[Measure],
        index: &notation::NotationIndex,
    ) -> Rc<MeasurePlan> {
        let mut cache = self.cache.borrow_mut();
        if let Some(pos) = cache.items.iter().position(|(n, _, _)| *n == number) {
            let item = cache.items.remove(pos).expect("existing cache entry");
            let plan = Rc::clone(&item.1);
            cache.items.push_back(item);
            return plan;
        }
        let plan = Rc::new(self.source.build(score, &measures[number], index, true));
        debug_assert_eq!(plan.width, self.widths[number]);
        // Count allocated capacity, not just logical length. Oversized
        // individual measures can still be rendered but are not retained.
        let bytes = std::mem::size_of::<MeasurePlan>()
            + plan.divisions.capacity() * std::mem::size_of::<Division>()
            + plan.divisions.len() * std::mem::size_of::<PositionedDivision>()
            + plan.native_rests.as_ref().map_or(0, |r| {
                r.capacity() * std::mem::size_of::<crate::sheet_rhythm::StaffRest>()
            })
            + plan.chords.capacity() * std::mem::size_of::<crate::sheet_chord::Chord>()
            + plan.chords.iter().map(|c| c.bytes()).sum::<usize>()
            + plan.beams.capacity() * std::mem::size_of::<crate::sheet_beam::Beam>();
        if bytes <= MAX_CACHED_BYTES {
            while cache.items.len() >= MAX_CACHED_PLANS || cache.bytes + bytes > MAX_CACHED_BYTES {
                if let Some((_, _, size)) = cache.items.pop_front() {
                    cache.bytes -= size;
                } else {
                    break;
                }
            }
            cache.bytes += bytes;
            cache.items.push_back((number, Rc::clone(&plan), bytes));
        }
        plan
    }

    #[cfg(test)]
    pub fn cache_usage(&self) -> (usize, usize) {
        let c = self.cache.borrow();
        (c.items.len(), c.bytes)
    }
}

fn native_system_bands(
    range: Range<usize>,
    bands: impl Fn(usize, bool) -> Option<notation::NativeBands>,
) -> Option<(notation::NativeBands, i32)> {
    let mut merged = notation::NativeBands::default();
    let mut gap = notation::NativeBands::MIN_GAP;
    for i in range.clone() {
        let b = bands(i, i == range.start)?;
        merged = merged.union(b);
        gap = gap.max(b.required_gap());
    }
    (!range.is_empty()).then_some((merged, gap))
}

fn system_geometries(
    systems: &[System],
    staff_count: u32,
    measure_bands: impl Fn(usize, bool) -> Option<notation::NativeBands>,
    legacy: impl Fn(Range<usize>) -> notation::StaffGeometry,
) -> Vec<notation::StaffGeometry> {
    let mut gap = notation::NativeBands::MIN_GAP;
    systems
        .iter()
        .map(|system| {
            let range = system.measures.clone();
            if let Some((mut bands, local_gap)) = native_system_bands(range.clone(), &measure_bands)
            {
                gap = gap.max(local_gap);
                if let Some(next) = measure_bands(range.end, false) {
                    bands = bands.union(next);
                    gap = gap.max(next.required_gap());
                }
                notation::StaffGeometry::from_native_bands(bands, staff_count, gap)
            } else {
                gap = notation::NativeBands::MIN_GAP;
                legacy(range)
            }
        })
        .collect()
}

#[derive(Debug)]
struct PositionedCache {
    left: f64,
    right: f64,
    signed: bool,
    divisions: Rc<[PositionedDivision]>,
}
impl MeasurePlan {
    pub fn positioned(&self, left: f64, right: f64, signed: bool) -> Rc<[PositionedDivision]> {
        let mut cache = self.positioned.borrow_mut();
        if let Some(p) = cache
            .as_ref()
            .filter(|p| p.left == left && p.right == right && p.signed == signed)
        {
            return Rc::clone(&p.divisions);
        }
        let divisions: Rc<[PositionedDivision]> = if self.native_body {
            position_native_divisions(&self.divisions, left, right, signed)
        } else {
            position_divisions(&self.divisions, left, right)
        }
        .into();
        *cache = Some(PositionedCache {
            left,
            right,
            signed,
            divisions: Rc::clone(&divisions),
        });
        divisions
    }
}

#[derive(Clone, Debug)]
pub struct PositionedDivision {
    pub tick: f64,
    pub left: f64,
    pub right: f64,
}

impl PositionedDivision {
    pub fn middle(&self) -> f64 {
        self.left + (self.right - self.left) * 0.5
    }
}

pub fn position_divisions(spec: &[Division], left: f64, right: f64) -> Vec<PositionedDivision> {
    let total: f64 = spec.iter().map(|d| d.weight).sum();
    if total <= 0.0 || right <= left {
        return Vec::new();
    }
    let mut used = 0.0;
    spec.iter()
        .enumerate()
        .map(|(i, d)| {
            let a = left + used / total * (right - left);
            used += d.weight;
            let b = if i + 1 == spec.len() {
                right
            } else {
                left + used / total * (right - left)
            };
            PositionedDivision {
                tick: d.tick,
                left: a,
                right: b,
            }
        })
        .collect()
}

fn position_native_divisions(
    spec: &[Division],
    left: f64,
    right: f64,
    signed: bool,
) -> Vec<PositionedDivision> {
    if spec.is_empty() || (!signed && right <= left) {
        return Vec::new();
    }
    let gap = f64::from(sheet_metrics::INTER_GLYPH);
    let unit = sheet_metrics::LOGICAL_EM / f64::from(sheet_metrics::EM);
    let natural = (gap + spec.iter().map(|d| d.weight).sum::<f64>()) * unit;
    let extra = ((right - left) - natural) / spec.len() as f64;
    let (scale, extra) = if extra >= 0. || signed {
        (1., extra)
    } else {
        (((right - left) / natural).min(1.), 0.)
    };
    signed_divisions(spec, left, extra, scale)
}

fn signed_divisions(
    spec: &[Division],
    left: f64,
    extra: f64,
    scale: f64,
) -> Vec<PositionedDivision> {
    let gap = f64::from(sheet_metrics::INTER_GLYPH);
    let unit = sheet_metrics::LOGICAL_EM / f64::from(sheet_metrics::EM);
    let mut x = left + gap * unit * scale;
    spec.iter()
        .map(|d| {
            let w = (d.weight - gap).max(0.) * unit * scale;
            let result = PositionedDivision {
                tick: d.tick,
                left: x,
                right: x + w,
            };
            x += d.weight * unit * scale + extra;
            result
        })
        .collect()
}

#[cfg(test)]
pub fn nearest_division(divisions: &[PositionedDivision], x: f64) -> Option<f64> {
    nearest_slot(divisions, x).map(|i| divisions[i].tick)
}
pub(crate) fn native_pixel_slot(
    x: i32,
    divisions: impl IntoIterator<Item = (i32, i32)>,
) -> Option<usize> {
    let mut best = None;
    let mut distance = f32::INFINITY;
    for (i, (left, right)) in divisions.into_iter().enumerate() {
        let midpoint = left as f32 + right.wrapping_sub(left) as f32 * 0.5;
        let delta = (midpoint - x as f32).abs();
        if delta < distance {
            best = Some(i);
            distance = delta;
        }
    }
    best
}
pub(crate) fn native_pixel_x(x: f64, scale: f64) -> Option<i32> {
    let v = x as f32 * scale as f32;
    (v.is_finite() && v >= i32::MIN as f32 && v < 2147483648.).then_some(v as i32)
}

pub(crate) fn nearest_slot(divisions: &[PositionedDivision], x: f64) -> Option<usize> {
    if !x.is_finite() {
        return None;
    }
    let mut best = None;
    let mut distance = f64::INFINITY;
    for (i, d) in divisions.iter().enumerate() {
        let delta = (x - d.middle()).abs();
        if delta < distance {
            best = Some(i);
            distance = delta;
        }
    }
    best
}

#[derive(Clone, Debug)]
pub struct System {
    pub measures: Range<usize>,
    pub natural_width: f64,
    pub native_divisions: usize,
}
impl System {
    pub fn extra(&self, available: f64, final_system: bool) -> f64 {
        if final_system || self.native_divisions == 0 {
            return 0.;
        }
        let unit = sheet_metrics::LOGICAL_EM / 720.;
        let steps = ((available - self.natural_width) / self.native_divisions as f64) / unit;
        // Rational inputs can land a few floating-point ulps below an integer.
        let nearest = steps.round();
        let steps = if (steps - nearest).abs() <= 1e-9 {
            nearest
        } else {
            steps.trunc()
        };
        steps * unit
    }
}

#[cfg(test)]
fn systems(measures: &[f64], available: f64) -> Vec<System> {
    pack(measures.len(), available, |i, _| measures[i], |_| 0)
}
fn pack(
    count: usize,
    available: f64,
    width: impl Fn(usize, bool) -> f64,
    divisions: impl Fn(usize) -> usize,
) -> Vec<System> {
    let mut rows = Vec::new();
    let (mut start, mut used, mut total) = (0, 0., 0);
    for i in 0..count {
        let mut w = width(i, i == start);
        if i > start && used + w > available {
            rows.push(System {
                measures: start..i,
                natural_width: used,
                native_divisions: total,
            });
            start = i;
            used = 0.;
            total = 0;
            w = width(i, true);
        }
        used += w;
        total += divisions(i);
    }
    if start < count {
        rows.push(System {
            measures: start..count,
            natural_width: used,
            native_divisions: total,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_vertical_carries_measure_gap_and_overflow_bounds_across_systems() {
        use crate::sheet_chord::{self, Head};
        use crate::sheet_header::{Clef, Symbols};
        let head = |staff, steps| Head {
            staff,
            steps,
            collision_steps: steps,
            symbol: '\u{e0a2}',
            category: 4,
            dotted: false,
            staccato: false,
            accidental: None,
        };
        let bands =
            |heads| notation::NativeBands::body(&[sheet_chord::prepare(0, 0, heads)], &[], &[]);
        // Only measure 1 has a high bass attack. Measure 0 is an
        // ordinary staff pair, measure 2 returns to ordinary notes.
        let normal = bands(vec![head(1, 4), head(2, 4)]);
        let high_bass = bands(vec![head(1, 4), head(2, 24)]);
        let low_treble = bands(vec![head(1, -32), head(2, 4)]);
        let summaries = [normal, high_bass, normal, low_treble, normal]
            .into_iter()
            .enumerate()
            .map(|(i, b)| Summary {
                width: 100.,
                body: 100.,
                count: 1,
                native: true,
                native_bands: Some(b),
                symbols: Some(Symbols {
                    clefs: [Some(Clef::Treble), Some(Clef::Bass)],
                    fifths: 0,
                    previous_fifths: 0,
                    key_changed: false,
                    meter: (4, 4),
                    meter_changed: i == 0,
                    terminal: i == 4,
                }),
            })
            .collect::<Vec<_>>();
        let plans = PlanSet {
            source: PlanSource {
                native_midi: true,
                header: 62.,
                include_beats: false,
            },
            widths: vec![100.; 5],
            summaries,
            bands: None,
            cache: RefCell::new(PlanCache::default()),
        };
        let rows = plans.systems(180.);
        assert_eq!(
            rows.iter().map(|s| s.measures.clone()).collect::<Vec<_>>(),
            [0..1, 1..2, 2..3, 3..4, 4..5]
        );
        let geoms = plans.geometries(&rows, 2);
        let gap = |g: notation::StaffGeometry| g.bottom(2) - g.bottom(1);
        // 3+1/8 em high bass + 1/4 em clearance, no clef in
        // the overflow measure, plus any upper envelope from that bar.
        let expected = crate::sheet_chord::logical(high_bass.required_gap());
        assert!(expected > 64.);
        assert!((gap(geoms[0]) - expected).abs() < 1e-8);
        // Rebuilt clef at the beginning of the new system can add
        // clearance; the local guard includes it.
        let rebuilt = plans.native_measure_bands(1, true).unwrap().required_gap();
        let carried = crate::sheet_chord::logical(rebuilt).max(expected);
        assert!((gap(geoms[1]) - carried).abs() < 1e-8);
        assert!(geoms[0].height > plans.geometry(0..1, 2).height);
        let next_gap = crate::sheet_chord::logical(low_treble.required_gap()).max(carried);
        assert!((gap(geoms[2]) - next_gap).abs() < 1e-8);
        let rebuilt_low = plans.native_measure_bands(3, true).unwrap().required_gap();
        let final_gap = crate::sheet_chord::logical(rebuilt_low).max(next_gap);
        for g in &geoms[3..] {
            assert!((gap(*g) - final_gap).abs() < 1e-8);
        }
        // Different measures may each have one extreme. Their union
        // is NOT the clearance candidate; native takes a maximum of
        // per-measure candidates (not the sum of unrelated extremes).
        assert!(
            high_bass.union(low_treble).required_gap()
                > high_bass.required_gap().max(low_treble.required_gap())
        );
        let (_, per_bar) = plans.native_system_bands(1..4).unwrap();
        let header_first = plans.native_measure_bands(1, true).unwrap().required_gap();
        assert_eq!(
            per_bar,
            header_first
                .max(low_treble.required_gap())
                .max(normal.required_gap())
        );
    }

    #[test]
    fn midpoint_selection_is_geometric_and_prefers_earlier_on_ties() {
        let d = position_divisions(
            &[
                Division {
                    tick: 0.,
                    weight: 3.,
                },
                Division {
                    tick: 1.,
                    weight: 1.,
                },
                Division {
                    tick: 2.,
                    weight: 4.,
                },
            ],
            0.,
            80.,
        );
        assert_eq!(
            d.iter().map(PositionedDivision::middle).collect::<Vec<_>>(),
            vec![15., 35., 60.]
        );
        assert_eq!(nearest_division(&d, 25.), Some(0.));
        assert_eq!(nearest_division(&d, 25.0001), Some(1.));
        assert_eq!(nearest_division(&d, 47.5), Some(1.));
        assert_eq!(nearest_division(&d, 47.5001), Some(2.));
        assert_eq!(nearest_division(&d, f64::NAN), None);
        assert_eq!(nearest_division(&[], 20.), None);
    }
    #[test]
    fn native_spacing_adds_equal_extra_not_proportional_stretch() {
        // Two symbol envelopes 1/2 and 1 em; 3 gaps of 1/4 em.
        let spec = [
            Division {
                tick: 0.,
                weight: 750.,
            },
            Division {
                tick: 1.,
                weight: 1250.,
            },
        ];
        let natural = position_native_divisions(&spec, 10., 82., false);
        assert_eq!(
            natural
                .iter()
                .map(|d| (d.left, d.right))
                .collect::<Vec<_>>(),
            [(18., 34.), (42., 74.)]
        );
        let stretched = position_native_divisions(&spec, 10., 102., false);
        assert_eq!(
            stretched
                .iter()
                .map(|d| (d.left, d.right))
                .collect::<Vec<_>>(),
            [(18., 34.), (52., 84.)]
        );
        let compressed = position_native_divisions(&spec, 10., 26., false);
        assert!((compressed[0].left - (10. + 16. / 9.)).abs() < 1e-9);
        assert!((compressed[1].right - (10. + 128. / 9.)).abs() < 1e-9);
        let signed = position_native_divisions(&spec, 10., 46., true);
        assert_eq!(
            signed.iter().map(|d| (d.left, d.right)).collect::<Vec<_>>(),
            [(18., 34.), (24., 56.)]
        );
        let uniform = position_native_divisions(&spec, 10., 46., false);
        assert_eq!(
            uniform
                .iter()
                .map(|d| (d.left, d.right))
                .collect::<Vec<_>>(),
            [(14., 22.), (26., 42.)]
        );
        // Midpoints need not increase when a wide envelope precedes a
        // narrow one under negative spacing.
        let reversed = [
            PositionedDivision {
                tick: 0.,
                left: 0.,
                right: 30.,
            },
            PositionedDivision {
                tick: 1.,
                left: 4.,
                right: 6.,
            },
            PositionedDivision {
                tick: 2.,
                left: 10.,
                right: 20.,
            },
        ];
        assert_eq!(nearest_slot(&reversed, 5.), Some(1));
        assert_eq!(nearest_slot(&reversed, 15.), Some(0));
        assert_eq!(nearest_division(&stretched, 47.), Some(0.));
    }
    #[test]
    fn packing_preserves_order_and_handles_single_oversized_measure() {
        let m = [100., 200., 120., 800., 30.];
        let rows = systems(&m, 350.);
        assert_eq!(
            rows.iter().map(|r| r.measures.clone()).collect::<Vec<_>>(),
            vec![0..2, 2..3, 3..4, 4..5]
        );
        assert_eq!(rows[0].natural_width, 300.);
        assert_eq!(rows[2].natural_width, 800.);
    }
}

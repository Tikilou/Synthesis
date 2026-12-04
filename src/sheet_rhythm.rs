// SPDX-License-Identifier: AGPL-3.0-only
use crate::midi::{Measure, ScoreTiming};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extension {
    pub end: u64,
    pub staccato: bool,
}

pub fn integer_bounds(score: &ScoreTiming, m: &Measure) -> Option<(u64, u64)> {
    let (a, b) = m.ticks.unwrap_or_else(|| {
        score.measure_bounds(score.tick_at_seconds(m.start + (m.end - m.start) * 0.5))
    });
    (a.is_finite()
        && b.is_finite()
        && a >= 0.
        && a.fract() == 0.
        && b.fract() == 0.
        && b > a
        && b < u64::MAX as f64)
        .then_some((a as u64, b as u64))
}

fn quantized_tick(tick: u64, ppq: u16) -> u64 {
    let step = u128::from((ppq / 4).max(1));
    let rounded = (u128::from(tick) + step / 2) / step * step;
    u64::try_from(rounded).unwrap_or(tick)
}

pub(crate) struct NativeClock {
    ppq: u128,
    anchors: Vec<(u64, u128, u32)>,
}
impl NativeClock {
    pub(crate) fn new(score: &ScoreTiming) -> Option<Self> {
        if score.ppq == 0 {
            return None;
        }
        let ppq = u128::from(score.ppq);
        let mut anchors = vec![(0_u64, 0_u128, 500_000_u32)];
        for p in &score.tempos {
            let (tick, at, tempo) = *anchors.last()?;
            if p.tick < tick || p.microseconds_per_quarter == 0 {
                return None;
            }
            if tempo == p.microseconds_per_quarter {
                continue;
            }
            let elapsed = at + u128::from(p.tick - tick) * u128::from(tempo) / ppq;
            if p.tick == tick {
                *anchors.last_mut()? = (tick, at, p.microseconds_per_quarter);
            } else {
                anchors.push((p.tick, elapsed, p.microseconds_per_quarter));
            }
        }
        Some(Self { ppq, anchors })
    }
    pub(crate) fn micros(&self, tick: u64) -> u128 {
        let i = self
            .anchors
            .partition_point(|a| a.0 <= tick)
            .saturating_sub(1);
        let (base, at, tempo) = self.anchors[i];
        at + u128::from(tick - base) * u128::from(tempo) / self.ppq
    }
    /// Largest musical tick whose truncated time is <= the query.
    fn tick_at(&self, at: u128) -> u64 {
        let i = self
            .anchors
            .partition_point(|a| a.1 <= at)
            .saturating_sub(1);
        let (base, start, tempo) = self.anchors[i];
        let delta = ((at - start + 1) * self.ppq - 1) / u128::from(tempo);
        let tick = u128::from(base) + delta;
        let cap = self.anchors.get(i + 1).map_or(u64::MAX, |a| a.0 - 1);
        tick.min(u128::from(cap)) as u64
    }
}

pub(crate) struct NativeGrid {
    pub measures: Vec<Measure>,
    /// (effective visual start, nominal boundary + 1ms in native time).
    pub key_samples: Vec<(u64, u64)>,
}

fn is_plain_midi(score: &ScoreTiming) -> bool {
    score.ppq != 0
        && score.notation_key_signatures.is_empty()
        && !score.notes.iter().any(|n| n.notation_lane.is_some())
}

pub(crate) fn native_grid(score: &ScoreTiming) -> Option<NativeGrid> {
    if !is_plain_midi(score) {
        return None;
    }
    let first = score.notes.first()?;
    let last_end = score.notes.iter().map(|n| n.end_tick).max()?;
    let last_attack = score.notes.iter().map(|n| n.start_tick).max()?;
    if last_end == 0 {
        return None;
    }
    // The common generator retains the original terminal sentinel. Extend
    // only the visual limit by one tick for a zero-length terminal attack.
    let visual_end = last_end.max(last_attack.checked_add(1)?);
    // Measure::ticks stores f64: retain exact integer bounds, independently
    // of the narrower signed tick domain of the original Parts codec.
    let boundaries = crate::native_parts_markup::measure_boundaries_wide(
        score.ppq,
        &score.meters,
        visual_end,
        (1_u64 << 53) - 1,
    )?;
    let clock = NativeClock::new(score)?;
    let mut measures = Vec::with_capacity(boundaries.len().saturating_sub(1));
    let mut key_samples = Vec::with_capacity(measures.capacity());
    for pair in boundaries.windows(2) {
        let nominal = pair[0];
        let end = pair[1];
        let sample = clock.tick_at(clock.micros(nominal) + 1000);
        let display = score.meters[score
            .meters
            .partition_point(|m| m.tick <= sample)
            .saturating_sub(1)];
        let mut start = nominal;
        let mut start_seconds = clock.micros(nominal) as f64 / 1e6;
        if measures.is_empty() && first.start_tick < end {
            let rounded = quantized_tick(first.start_tick, score.ppq);
            if rounded < end {
                start = rounded;
                // Raw first-attack time, distinct from its visual tick.
                start_seconds = clock.micros(first.start_tick) as f64 / 1e6;
            }
        }
        let end_seconds = clock.micros(end) as f64 / 1e6;
        if !start_seconds.is_finite() || !end_seconds.is_finite() || start_seconds >= end_seconds {
            return None;
        }
        measures.push(Measure {
            start: start_seconds,
            end: end_seconds,
            ticks: Some((start as f64, end as f64)),
            numerator: display.numerator,
            denominator: display.denominator,
        });
        key_samples.push((start, sample));
    }
    Some(NativeGrid {
        measures,
        key_samples,
    })
}

/// Only notation reads this projection. The raw score, playback, MIDI
/// events and source NoteOn/Off IDs are left intact. Do not clone an
/// already aligned score. Explicit MusicXML is not quantized.
/// A terminal attack rounded outside the measure grid retains its raw
/// pair rather than becoming invisible. Fractional/absent tick bounds
/// are possible only on the legacy grid and keep its existing model.
pub fn quantized_score(score: &ScoreTiming, measures: &[Measure]) -> Option<ScoreTiming> {
    if !is_plain_midi(score) {
        return None;
    }
    let mut end = None;
    let mut first = None;
    for m in measures {
        let (a, b) = m.ticks?;
        if !a.is_finite()
            || !b.is_finite()
            || a < 0.
            || b <= a
            || a.fract() != 0.
            || b.fract() != 0.
            || b >= (1_u64 << 53) as f64
            || end.is_some_and(|e| e != a)
        {
            return None;
        }
        first.get_or_insert(a);
        end = Some(b);
    }
    let (first, end) = (first? as u64, end? as u64);
    let pair = |n: &crate::midi::ScoreNoteTiming| {
        let start = quantized_tick(n.start_tick, score.ppq);
        if start < first || start >= end {
            (n.start_tick, n.end_tick)
        } else {
            (start, quantized_tick(n.end_tick, score.ppq).max(start))
        }
    };
    if !score
        .notes
        .iter()
        .any(|n| pair(n) != (n.start_tick, n.end_tick))
    {
        return None;
    }
    let mut projected = score.clone();
    for n in &mut projected.notes {
        (n.start_tick, n.end_tick) = pair(n);
    }
    // Native notes are sorted after filling the second tick pair. Retain
    // the source order within simultaneous quantized attacks in the port.
    projected
        .notes
        .sort_by_key(|n| (n.start_tick, n.source_order.0));
    projected.rebuild_note_indexes();
    Some(projected)
}

fn extension(start: u64, end: u64, next: u64, q: u64) -> Extension {
    let d = end.saturating_sub(start);
    if d >= q || q == 0 || d == 0 {
        return Extension::default();
    }
    let target = if d < q / 2 {
        if d < q / 4 {
            if d < q / 8 { d } else { q / 4 }
        } else {
            q / 2
        }
    } else {
        q
    };
    if target <= d || !start.is_multiple_of(target) || next.saturating_sub(start) < target {
        return Extension::default();
    }
    Extension {
        end: start + target,
        staccato: d <= target / 2,
    }
}

pub fn extensions(
    score: &ScoreTiming,
    measures: &[Measure],
    staff: impl Fn(usize) -> u32,
) -> Vec<Extension> {
    let mut out = vec![Extension::default(); score.notes.len()];
    let q = u64::from(score.ppq);
    for m in measures {
        let Some((a, b)) = integer_bounds(score, m) else {
            continue;
        };
        let first = score.notes.partition_point(|n| n.start_tick < a);
        let last = score.notes.partition_point(|n| n.start_tick < b);
        let mut current = [None; 8];
        let mut next = [b; 8];
        for i in (first..last).rev() {
            let n = &score.notes[i];
            let slot = staff(i).clamp(1, 8) as usize - 1;
            if current[slot] != Some(n.start_tick) {
                next[slot] = current[slot].unwrap_or(b);
                current[slot] = Some(n.start_tick);
            }
            if n.end_tick <= b {
                out[i] = extension(n.start_tick, n.end_tick, next[slot], q);
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaffRest {
    pub start: u64,
    pub end: u64,
    pub staff: u32,
    /// Native indices 0x1d..0x20, mapped by the renderer.
    pub glyph: u8,
    pub dotted: bool,
    pub full_measure: bool,
}

pub type Interval = (u64, u64);

pub fn occupied(
    score: &ScoreTiming,
    attacks: std::ops::Range<usize>,
    staff_count: u32,
    staff: impl Fn(usize) -> u32,
    end: impl Fn(usize) -> u64,
) -> Vec<Vec<Interval>> {
    let mut staves = vec![Vec::<Interval>::new(); staff_count as usize];
    for i in attacks {
        let n = &score.notes[i];
        let Some(lane) = staves.get_mut(staff(i).saturating_sub(1) as usize) else {
            continue;
        };
        let e = end(i);
        if e <= n.start_tick {
            continue;
        }
        if let Some(last) = lane.last_mut().filter(|last| n.start_tick <= last.1) {
            last.1 = last.1.max(e);
        } else {
            lane.push((n.start_tick, e));
        }
    }
    staves
}

fn gaps(occupied: &[Interval], a: u64, b: u64) -> Vec<Interval> {
    let first = occupied.partition_point(|&(_, end)| end <= a);
    let mut cursor = a;
    let mut out = Vec::new();
    for &(start, end) in &occupied[first..] {
        if start >= b {
            break;
        }
        if start > cursor {
            out.push((cursor, start));
        }
        cursor = cursor.max(end.min(b));
    }
    if cursor < b {
        out.push((cursor, b));
    }
    out
}

#[derive(Clone, Copy)]
struct Candidate {
    len: u64,
    step: u64,
    glyph: u8,
    dotted: bool,
}

fn aligned_at_or_after(tick: u64, origin: u64, step: u64) -> u64 {
    let d = tick - origin;
    origin.saturating_add(d.div_ceil(step).saturating_mul(step))
}

#[derive(Clone, Copy)]
struct RestRun {
    first: u64,
    len: u64,
    count: u64,
    staff: u32,
    glyph: u8,
    dotted: bool,
}

fn rest_runs(
    occupied: &[Vec<Interval>],
    bounds: Interval,
    ppq: u16,
    numerator: u8,
    denominator: u16,
) -> Vec<RestRun> {
    let (a, b) = bounds;
    let q = u64::from(ppq);
    if q == 0 || denominator == 0 || b <= a {
        return Vec::new();
    }
    let nominal = q * 4 * u64::from(numerator) / u64::from(denominator);
    let candidates = [
        Candidate {
            len: nominal,
            step: nominal,
            glyph: 0x1d,
            dotted: false,
        },
        Candidate {
            len: 4 * q,
            step: 4 * q,
            glyph: 0x1d,
            dotted: false,
        },
        Candidate {
            len: 3 * q,
            step: 2 * q,
            glyph: 0x1e,
            dotted: true,
        },
        Candidate {
            len: 2 * q,
            step: 2 * q,
            glyph: 0x1e,
            dotted: false,
        },
        Candidate {
            len: 3 * q / 2,
            step: q,
            glyph: 0x1f,
            dotted: true,
        },
        Candidate {
            len: q,
            step: q,
            glyph: 0x1f,
            dotted: false,
        },
        Candidate {
            len: q / 2,
            step: q / 2,
            glyph: 0x20,
            dotted: false,
        },
    ];
    let mut out = Vec::new();
    for (slot, intervals) in occupied.iter().enumerate() {
        let mut free = gaps(intervals, a, b);
        for c in candidates {
            if c.step == 0 || c.len == 0 {
                continue;
            }
            let mut remaining = Vec::new();
            for (start, end) in free {
                let mut cursor = start;
                let mut lower = start;
                if c.len != c.step {
                    // Skip only positions outside the strict candidate interval.
                    if let Some(limit) = end.checked_sub(2 * c.step) {
                        lower = lower.max(limit.saturating_add(1));
                    }
                }
                let at = aligned_at_or_after(lower, a, c.step);
                if at < end && c.len <= end - at {
                    if cursor < at {
                        remaining.push((cursor, at));
                    }
                    let count = if c.len == c.step {
                        (end - at) / c.len
                    } else {
                        1
                    };
                    out.push(RestRun {
                        first: at,
                        len: c.len,
                        count,
                        staff: slot as u32 + 1,
                        glyph: c.glyph,
                        dotted: c.dotted,
                    });
                    cursor = at + count * c.len;
                }
                if cursor < end {
                    remaining.push((cursor, end));
                }
            }
            free = remaining;
            if free.is_empty() {
                break;
            }
        }
    }
    out
}

/// Expand only the measure currently being built. The candidate scan
/// does not allocate one object per member of a contiguous run.
pub fn rests(
    occupied: &[Vec<Interval>],
    bounds: Interval,
    ppq: u16,
    numerator: u8,
    denominator: u16,
) -> Vec<StaffRest> {
    let runs = rest_runs(occupied, bounds, ppq, numerator, denominator);
    let mut out = runs
        .into_iter()
        .flat_map(|r| {
            (0..r.count).map(move |i| {
                let start = r.first + i * r.len;
                let end = start + r.len;
                StaffRest {
                    start,
                    end,
                    staff: r.staff,
                    glyph: r.glyph,
                    dotted: r.dotted,
                    full_measure: start == bounds.0 && end == bounds.1 && r.glyph == 0x1d,
                }
            })
        })
        .collect::<Vec<_>>();
    out.sort_unstable_by_key(|r| (r.start, r.staff));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_microsecond_clock_truncates_each_changed_tempo_segment() {
        use crate::midi::TempoPoint;
        let score = ScoreTiming {
            ppq: 101,
            notes: vec![],
            note_prefix_max_end: vec![],
            rests: vec![],
            tempos: vec![
                TempoPoint {
                    tick: 0,
                    microseconds_per_quarter: 503,
                },
                TempoPoint {
                    tick: 7,
                    microseconds_per_quarter: 503,
                }, // ignored identical tempo
                TempoPoint {
                    tick: 13,
                    microseconds_per_quarter: 97,
                },
                TempoPoint {
                    tick: 38,
                    microseconds_per_quarter: 307,
                },
            ],
            meters: vec![],
            key_signatures: vec![],
            notation_key_signatures: vec![],
        };
        let clock = NativeClock::new(&score).unwrap();
        assert_eq!(clock.anchors, [(0, 0, 503), (13, 64, 97), (38, 88, 307)]);
        let reference = |tick: u64| -> u128 {
            if tick < 13 {
                u128::from(tick) * 503 / 101
            } else if tick < 38 {
                64 + u128::from(tick - 13) * 97 / 101
            } else {
                88 + u128::from(tick - 38) * 307 / 101
            }
        };
        for tick in 0..1000 {
            assert_eq!(clock.micros(tick), reference(tick));
        }
        // Floor conversion can give consecutive ticks the same time.
        // The inverse chooses the latest tick, including at tempo anchors.
        for at in 0..1000 {
            let expected = (0..1000)
                .take_while(|&tick| reference(tick) <= at)
                .last()
                .unwrap();
            assert_eq!(clock.tick_at(at), expected);
        }
    }

    #[test]
    fn quantization_matches_native_integer_formula_at_all_small_ppq() {
        for ppq in 1..=512_u16 {
            let step = u64::from((ppq / 4).max(1));
            for tick in 0..=step * 3 + 1 {
                let adjusted = tick + (step >> 1);
                assert_eq!(quantized_tick(tick, ppq), adjusted - adjusted % step);
            }
        }
        assert_eq!(quantized_tick(59, 480), 0);
        assert_eq!(quantized_tick(60, 480), 120);
        assert_eq!(quantized_tick(1859, 480), 1800);
        assert_eq!(quantized_tick(1860, 480), 1920);
        assert_eq!(quantized_tick(u64::MAX, 480), u64::MAX - 15);
    }

    #[test]
    fn wide_silence_run_is_compact_and_expands_without_loss() {
        let end = 480 * 4 * 255;
        let occupied = [vec![(0, 480)], vec![]];
        let runs = rest_runs(&occupied, (0, end), 480, 255, 1);
        assert!(runs.len() < 8);
        assert!(runs.iter().any(|r| r.count >= 254));
        let all = rests(&occupied, (0, end), 480, 255, 1);
        assert_eq!(all.len() as u64, runs.iter().map(|r| r.count).sum::<u64>());
        assert_eq!(
            all.iter()
                .filter(|r| r.staff == 1)
                .map(|r| r.end - r.start)
                .sum::<u64>(),
            end - 480
        );
        assert_eq!(all.iter().filter(|r| r.staff == 2).count(), 1);
    }

    #[test]
    fn strict_duration_thresholds_and_staccato() {
        assert_eq!(extension(0, 480, 960, 480), Extension::default());
        assert_eq!(
            extension(0, 240, 480, 480),
            Extension {
                end: 480,
                staccato: true
            }
        );
        assert_eq!(
            extension(0, 239, 480, 480),
            Extension {
                end: 240,
                staccato: false
            }
        );
        assert_eq!(
            extension(120, 180, 240, 480),
            Extension {
                end: 240,
                staccato: true
            }
        );
        assert_eq!(extension(0, 59, 480, 480), Extension::default());
        assert_eq!(extension(120, 360, 960, 480), Extension::default());
        assert_eq!(extension(0, 240, 479, 480), Extension::default());
        assert_eq!(extension(0, 0, 960, 480), Extension::default());
    }

    #[test]
    fn native_rest_candidates_are_independent_per_staff() {
        let r = rests(&[vec![(0, 480)], vec![]], (0, 1920), 480, 4, 4);
        assert_eq!(
            r,
            vec![
                StaffRest {
                    start: 0,
                    end: 1920,
                    staff: 2,
                    glyph: 0x1d,
                    dotted: false,
                    full_measure: true
                },
                StaffRest {
                    start: 480,
                    end: 960,
                    staff: 1,
                    glyph: 0x1f,
                    dotted: false,
                    full_measure: false
                },
                StaffRest {
                    start: 960,
                    end: 1920,
                    staff: 1,
                    glyph: 0x1e,
                    dotted: false,
                    full_measure: false
                },
            ]
        );
        let r = rests(&[vec![(1440, 1920)]], (0, 1920), 480, 4, 4);
        assert_eq!(
            r,
            vec![StaffRest {
                start: 0,
                end: 1440,
                staff: 1,
                glyph: 0x1e,
                dotted: true,
                full_measure: false
            }]
        );
        let r = rests(&[vec![]], (480, 1920), 480, 3, 4);
        assert_eq!(
            r,
            vec![StaffRest {
                start: 480,
                end: 1920,
                staff: 1,
                glyph: 0x1d,
                dotted: false,
                full_measure: true
            }]
        );
        assert!(rests(&[vec![(0, 1920)]], (0, 1920), 480, 4, 4).is_empty());
        assert!(rests(&[vec![(120, 1920)]], (0, 1920), 480, 4, 4).is_empty());
    }

    #[test]
    fn optimized_rest_scan_matches_literal_native_scan() {
        fn literal(a: u64, b: u64, notes: &[Interval], q: u64) -> Vec<(u64, u64, u8, bool)> {
            let mut free = vec![(a, b)];
            let sub = |gaps: &mut Vec<Interval>, (start, end): Interval| {
                *gaps = gaps
                    .iter()
                    .flat_map(|&(l, r)| {
                        let mut out = Vec::new();
                        if start >= r || end <= l || start == end {
                            out.push((l, r));
                        } else {
                            if l < start {
                                out.push((l, start));
                            }
                            if end < r {
                                out.push((end, r));
                            }
                        }
                        out
                    })
                    .collect();
            };
            for &n in notes {
                sub(&mut free, n);
            }
            let mut result = Vec::new();
            for (len, step, glyph, dot) in [
                (4 * q, 4 * q, 0x1d, false),
                (4 * q, 4 * q, 0x1d, false),
                (3 * q, 2 * q, 0x1e, true),
                (2 * q, 2 * q, 0x1e, false),
                (3 * q / 2, q, 0x1f, true),
                (q, q, 0x1f, false),
                (q / 2, q / 2, 0x20, false),
            ] {
                if step == 0 || len == 0 {
                    continue;
                }
                let mut t = a;
                while t < b {
                    if free
                        .iter()
                        .any(|&(l, r)| l <= t && t + len <= r && (len == step || r < t + 2 * step))
                    {
                        result.push((t, t + len, glyph, dot));
                        sub(&mut free, (t, t + len));
                    }
                    t += step;
                }
            }
            result.sort_unstable();
            result
        }
        for q in 1..=17 {
            let a = 19;
            let b = a + 4 * q;
            for start in a..b {
                for end in start + 1..=b {
                    let intervals = [vec![(start, end)]];
                    let actual = rests(&intervals, (a, b), q as u16, 4, 4)
                        .iter()
                        .map(|r| (r.start, r.end, r.glyph, r.dotted))
                        .collect::<Vec<_>>();
                    assert_eq!(actual, literal(a, b, &intervals[0], q), "{q} {start} {end}");
                }
            }
        }
    }
}

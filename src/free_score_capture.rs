// SPDX-License-Identifier: AGPL-3.0-only
//! Continuous real-time piano capture for the free-score editor and the
//! musical quantization shared with MIDI/MusicXML import: grid snapping with
//! per-beat triplet detection, rest detection, sustain pedal (CC64) and
//! independent voice assignment per staff. Linux extension.
use crate::free_score::{MAX_CHORD, MAX_NOTES, Score, staff_for};
use crate::free_score_notation as nt;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

/// One performed note, in score ticks (fractional before quantization).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Raw {
    pub pitch: u8,
    pub velocity: u8,
    pub on: f64,
    pub off: f64,
}

/// Capture time base. `Transport` follows the audible score/metronome
/// clock, where the configured input latency is compensated. `Free`
/// starts at the first attack, placed at the cursor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Clock {
    Transport,
    Free {
        origin: Option<Instant>,
        anchor: f64,
    },
}

pub(crate) struct Capture {
    pub clock: Clock,
    pub bpm: u32,
    held: BTreeMap<u8, (f64, u8)>,
    sustained: BTreeMap<u8, (f64, u8)>,
    notes: Vec<Raw>,
}

impl Capture {
    pub fn new(clock: Clock, bpm: u32) -> Self {
        Self {
            clock,
            bpm: bpm.clamp(20, 400),
            held: BTreeMap::new(),
            sustained: BTreeMap::new(),
            notes: Vec::new(),
        }
    }
    pub fn count(&self) -> usize {
        self.notes.len() + self.held.len() + self.sustained.len()
    }
    /// Score time in ticks of an input event. `transport` is the audio
    /// clock in seconds, `latency` the compensated input delay in seconds.
    pub fn ticks(
        &mut self,
        now: Instant,
        transport: Option<f64>,
        latency: f64,
        attack: bool,
    ) -> Option<f64> {
        let seconds = match &mut self.clock {
            Clock::Transport => transport? - latency,
            Clock::Free { origin, anchor } => {
                let o = if attack {
                    *origin.get_or_insert(now)
                } else {
                    (*origin)?
                };
                *anchor * 60. / f64::from(self.bpm) / f64::from(nt::TPQ)
                    + now.saturating_duration_since(o).as_secs_f64()
            }
        };
        Some((seconds * f64::from(self.bpm) / 60. * f64::from(nt::TPQ)).max(0.))
    }
    pub fn attack(&mut self, pitch: u8, velocity: u8, at: f64) {
        if pitch > 127 || !(1..=127).contains(&velocity) || self.held.contains_key(&pitch) {
            return;
        }
        // A repeated key under the pedal ends the sustained sound.
        if let Some((on, v)) = self.sustained.remove(&pitch) {
            self.notes.push(Raw {
                pitch,
                velocity: v,
                on,
                off: at,
            });
        }
        self.held.insert(pitch, (at, velocity));
    }
    /// Reconcile the keys still held. With the pedal down, released keys
    /// keep sounding until the pedal is released.
    pub fn sync(&mut self, held: &BTreeSet<u8>, pedal: bool, at: f64) {
        let released: Vec<u8> = self
            .held
            .keys()
            .copied()
            .filter(|p| !held.contains(p))
            .collect();
        for p in released {
            let (on, v) = self.held.remove(&p).unwrap();
            if pedal {
                self.sustained.insert(p, (on, v));
            } else {
                self.notes.push(Raw {
                    pitch: p,
                    velocity: v,
                    on,
                    off: at,
                });
            }
        }
        if !pedal {
            for (p, (on, v)) in std::mem::take(&mut self.sustained) {
                self.notes.push(Raw {
                    pitch: p,
                    velocity: v,
                    on,
                    off: at,
                });
            }
        }
    }
    pub fn finish(mut self, at: f64) -> Vec<Raw> {
        let open: Vec<_> = std::mem::take(&mut self.held)
            .into_iter()
            .chain(std::mem::take(&mut self.sustained))
            .collect();
        for (p, (on, v)) in open {
            self.notes.push(Raw {
                pitch: p,
                velocity: v,
                on,
                off: at.max(on),
            });
        }
        self.notes
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Options {
    /// Straight grid in ticks: 6 (sixteenth), 12 (eighth) or 24 (quarter).
    pub grid: u32,
    pub triplets: bool,
}

/// A quantized note ready for voice assignment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct INote {
    pub pitch: u8,
    pub velocity: u8,
    pub start: u32,
    pub end: u32,
    pub staff: usize,
    /// Preferred voice inside the staff (from MusicXML), when known.
    pub voice: Option<usize>,
    pub flip: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    pub placed: usize,
    pub dropped: usize,
    pub shortened: usize,
    pub triplet_windows: usize,
    pub from: u32,
    pub to: u32,
}

/// Snap onsets and releases to a straight grid, or to a triplet grid in
/// beats whose onsets clearly fit it better.
pub(crate) fn quantize(raw: &[Raw], opts: Options) -> (Vec<INote>, usize) {
    let g = f64::from(opts.grid.max(1));
    let (tg, w) = if opts.grid <= 12 {
        (8., 24.)
    } else {
        (16., 48.)
    };
    let mut stats: BTreeMap<i64, (f64, f64, usize)> = BTreeMap::new();
    for r in raw {
        for (x, weight, onset) in [(r.on, 1., true), (r.off, 0.5, false)] {
            let e = stats.entry((x / w).floor() as i64).or_default();
            e.0 += weight * (x - (x / g).round() * g).abs();
            e.1 += weight * (x - (x / tg).round() * tg).abs();
            e.2 += usize::from(onset);
        }
    }
    let triplet: BTreeSet<i64> = stats
        .iter()
        .filter(|&(_, &(s, t, n))| opts.triplets && n >= 2 && t < 0.6 * s && s > 0.1 * g)
        .map(|(&k, _)| k)
        .collect();
    let grid_at = |x: f64| {
        if triplet.contains(&((x / w).floor() as i64)) {
            tg
        } else {
            g
        }
    };
    let snap = |x: f64| {
        let q = grid_at(x);
        ((x / q).round() * q).max(0.) as u32
    };
    let mut out: Vec<INote> = raw
        .iter()
        .map(|r| {
            let start = snap(r.on);
            let mut end = snap(r.off.max(r.on));
            if end <= start {
                end = start + grid_at(r.on) as u32;
            }
            INote {
                pitch: r.pitch,
                velocity: r.velocity,
                start,
                end,
                staff: staff_for(r.pitch),
                voice: None,
                flip: false,
            }
        })
        .collect();
    // Keys struck together and released within one grid step form a chord.
    let mut groups: BTreeMap<(usize, u32), (u32, u32)> = BTreeMap::new();
    for n in &out {
        let e = groups.entry((n.staff, n.start)).or_insert((n.end, n.end));
        e.0 = e.0.min(n.end);
        e.1 = e.1.max(n.end);
    }
    for n in &mut out {
        let (lo, hi) = groups[&(n.staff, n.start)];
        if hi - lo <= opts.grid {
            n.end = hi;
        }
    }
    (out, triplet.len())
}

type Group = (u32, u32, BTreeMap<u8, u8>, BTreeSet<u8>);
/// (staff, preferred voice, start, end).
type GroupKey = (usize, Option<usize>, u32, u32);

/// Group notes into chords and distribute them over the two voices of each
/// staff. A third simultaneous layer shortens the earlier chord (legato).
/// With `legato`, short gaps are absorbed instead of becoming rests.
pub(crate) fn arrange(
    score: &mut Score,
    layout: &nt::Layout,
    notes: Vec<INote>,
    legato: Option<u32>,
) -> Report {
    let mut report = Report {
        from: u32::MAX,
        ..Report::default()
    };
    let mut groups: BTreeMap<GroupKey, (BTreeMap<u8, u8>, BTreeSet<u8>)> = BTreeMap::new();
    for n in notes {
        if n.start >= layout.end() || n.pitch > 127 {
            report.dropped += 1;
            continue;
        }
        let end = n.end.min(layout.end()).max(n.start + 1);
        let e = groups
            .entry((n.staff.min(1), n.voice.map(|v| v.min(1)), n.start, end))
            .or_default();
        if e.0.len() >= MAX_CHORD && !e.0.contains_key(&n.pitch) {
            report.dropped += 1;
            continue;
        }
        let v = e.0.entry(n.pitch).or_insert(n.velocity);
        *v = (*v).max(n.velocity).clamp(1, 127);
        if n.flip {
            e.1.insert(n.pitch);
        }
    }
    for staff in 0..2 {
        let mut chords: Vec<(Option<usize>, Group)> = groups
            .iter()
            .filter(|((s, ..), _)| *s == staff)
            .map(|(&(_, v, start, end), (p, f))| (v, (start, end, p.clone(), f.clone())))
            .collect();
        chords.sort_by_key(|(_, (s, e, ..))| (*s, std::cmp::Reverse(*e)));
        let mut lanes: [Vec<Group>; 2] = [Vec::new(), Vec::new()];
        for (pref, c) in chords {
            let order = match pref {
                Some(v) => [v, 1 - v],
                None => [0, 1],
            };
            if let Some(&v) = order
                .iter()
                .find(|&&v| lanes[v].last().is_none_or(|l| l.1 <= c.0))
            {
                lanes[v].push(c);
                continue;
            }
            let lane = &mut lanes[order[0]];
            let last = lane.last_mut().unwrap();
            if last.0 < c.0 {
                last.1 = c.0;
                report.shortened += last.2.len();
                lane.push(c);
            } else if last.0 == c.0 && last.1 == c.1 && last.2.len() + c.2.len() <= MAX_CHORD {
                last.2.extend(c.2);
                last.3.extend(c.3);
            } else {
                report.dropped += c.2.len();
            }
        }
        for (v, lane) in lanes.iter_mut().enumerate() {
            if let Some(gap) = legato {
                for i in 1..lane.len() {
                    let next = lane[i].0;
                    let cur = &mut lane[i - 1];
                    let space = next.saturating_sub(cur.1);
                    if space > 0 && space <= gap && space * 2 < cur.1 - cur.0 {
                        cur.1 = next;
                    }
                }
            }
            for (start, end, pitches, flips) in lane.drain(..) {
                if score.note_count() + pitches.len() > MAX_NOTES {
                    report.dropped += pitches.len();
                    continue;
                }
                match score.place(
                    layout,
                    staff * 2 + v,
                    start,
                    end - start,
                    &pitches,
                    &flips,
                    false,
                ) {
                    Ok(()) => {
                        report.placed += pitches.len();
                        report.from = report.from.min(start);
                        report.to = report.to.max(end);
                    }
                    Err(_) => report.dropped += pitches.len(),
                }
            }
        }
    }
    if report.from == u32::MAX {
        report.from = 0;
    }
    report
}

/// Quantize a capture and write it over both staves for the captured range.
pub(crate) fn commit(score: &mut Score, raw: Vec<Raw>, opts: Options) -> Report {
    let (notes, triplets) = quantize(&raw, opts);
    let layout = score.layout();
    let from = notes.iter().map(|n| n.start).min().unwrap_or(0);
    let to = notes
        .iter()
        .map(|n| n.end)
        .max()
        .unwrap_or(0)
        .min(layout.end());
    if from < to {
        for vi in 0..crate::free_score::VOICES {
            score.clear_range(&layout, vi, from, to);
        }
    }
    let mut report = arrange(score, &layout, notes, Some(opts.grid));
    report.triplet_windows = triplets;
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    fn raw(pitch: u8, on: f64, off: f64) -> Raw {
        Raw {
            pitch,
            velocity: 90,
            on,
            off,
        }
    }
    const OPTS: Options = Options {
        grid: 6,
        triplets: true,
    };
    #[test]
    fn sloppy_performance_becomes_clean_values_with_rests() {
        // Quarter, eighth, eighth, then an eighth rest and a dotted quarter.
        let notes = vec![
            raw(60, 0.7, 22.1),
            raw(62, 24.9, 34.0),
            raw(64, 35.8, 47.2),
            raw(65, 60.3, 95.2),
        ];
        let mut score = Score::default();
        let r = commit(&mut score, notes, OPTS);
        assert_eq!(r.placed, 4);
        let v = &score.voices[0];
        let got: Vec<_> = v.iter().map(|(&t, c)| (t, c.duration)).collect();
        assert_eq!(got, [(0, 24), (24, 12), (36, 12), (60, 36)]);
    }
    #[test]
    fn triplets_are_detected_per_beat() {
        let notes = vec![
            raw(67, 0.3, 7.6),
            raw(69, 8.2, 15.5),
            raw(71, 15.8, 23.4),
            raw(72, 24.0, 47.0),
        ];
        let (q, windows) = quantize(&notes, OPTS);
        assert_eq!(windows, 1);
        assert_eq!(
            q.iter().map(|n| (n.start, n.end)).collect::<Vec<_>>(),
            [(0, 8), (8, 16), (16, 24), (24, 48)]
        );
        let (straight, _) = quantize(
            &notes,
            Options {
                triplets: false,
                ..OPTS
            },
        );
        assert_eq!(straight[1].start, 6);
    }
    #[test]
    fn sustain_pedal_hands_and_overlapping_voices() {
        let start = Instant::now();
        let mut c = Capture::new(
            Clock::Free {
                origin: None,
                anchor: 0.,
            },
            120,
        );
        c.attack(48, 80, 0.);
        c.attack(72, 90, 0.);
        // Pedal down: releasing 48 keeps it sounding until pedal release.
        c.sync(&BTreeSet::from([72]), true, 12.);
        c.sync(&BTreeSet::new(), true, 24.);
        c.attack(74, 90, 24.);
        c.sync(&BTreeSet::from([74]), false, 48.);
        let raw = c.finish(72.);
        assert!(raw.contains(&Raw {
            pitch: 48,
            velocity: 80,
            on: 0.,
            off: 48.
        }));
        let mut score = Score::default();
        let r = commit(&mut score, raw, OPTS);
        assert_eq!(r.placed, 3);
        assert_eq!(score.voices[2][&0].duration, 48);
        assert_eq!(score.voices[0][&0].pitches.len(), 1);
        // 72 ends at 48 while 74 starts at 24: second voice.
        assert!(score.voices[1].contains_key(&24) || score.voices[0].contains_key(&24));
        let mut free = Capture::new(
            Clock::Free {
                origin: None,
                anchor: 96.,
            },
            120,
        );
        assert_eq!(free.ticks(start, None, 0.2, false), None);
        let t0 = free.ticks(start, None, 0.2, true).unwrap();
        assert!((t0 - 96.).abs() < 1e-9);
        let mut transport = Capture::new(Clock::Transport, 60);
        let t = transport.ticks(start, Some(1.25), 0.25, true).unwrap();
        assert!((t - 24.).abs() < 1e-9);
    }
    #[test]
    fn capture_replaces_only_the_captured_range() {
        let mut score = Score::default();
        let layout = score.layout();
        let p = BTreeMap::from([(60, 90)]);
        score
            .place(&layout, 0, 0, 96, &p, &BTreeSet::new(), false)
            .unwrap();
        score
            .place(&layout, 0, 192, 24, &p, &BTreeSet::new(), false)
            .unwrap();
        commit(&mut score, vec![raw(64, 48.2, 71.0)], OPTS);
        let got: Vec<_> = score.voices[0]
            .iter()
            .map(|(&t, c)| (t, c.duration))
            .collect();
        assert_eq!(got, [(0, 48), (48, 24), (72, 24), (192, 24)]);
        assert!(score.valid());
    }
}

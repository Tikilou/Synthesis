// SPDX-License-Identifier: AGPL-3.0-only
//! Pure notation rules of the free-score editor: rhythmic values, measure
//! layout, rest filling, key-aware spelling and accidentals. Shared by the
//! model, the Cairo renderer and the MIDI/MusicXML exports. Linux extension.
use crate::free_score::{Chord, Score};
use std::collections::{BTreeMap, HashMap};

/// Ticks per quarter note. A quarter holds 4 sixteenths (6) and 3 triplet
/// eighths (8); 32nd (3) and 32nd triplet (2) are the smallest values.
pub(crate) const TPQ: u32 = 24;
pub(crate) const WHOLE: u32 = 4 * TPQ;
pub(crate) const DEFAULT_MEASURES: usize = 128;
pub(crate) const MAX_MEASURES: usize = 4096;
/// Every engraved value, longest first.
pub(crate) const VALUES: [u32; 16] = [144, 96, 72, 48, 36, 32, 24, 18, 16, 12, 9, 8, 6, 4, 3, 2];
/// Time signatures offered by the editor cycle, in order.
pub(crate) const SIGNATURES: [(u8, u8); 11] = [
    (4, 4),
    (3, 4),
    (2, 4),
    (6, 8),
    (2, 2),
    (3, 8),
    (5, 4),
    (9, 8),
    (12, 8),
    (6, 4),
    (7, 8),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Value {
    /// Ticks of the plain engraved type (whole 96 ... 32nd 3).
    pub base: u32,
    pub dotted: bool,
    pub triplet: bool,
}

pub(crate) fn value(d: u32) -> Option<Value> {
    let (base, dotted, triplet) = match d {
        144 => (96, true, false),
        96 | 48 | 24 | 12 | 6 | 3 => (d, false, false),
        72 | 36 | 18 | 9 => (d * 2 / 3, true, false),
        32 | 16 | 8 | 4 | 2 => (d * 3 / 2, false, true),
        _ => return None,
    };
    Some(Value {
        base,
        dotted,
        triplet,
    })
}

/// Combine a plain value with a dot or a triplet ratio, when engravable.
pub(crate) fn compose(base: u32, dotted: bool, triplet: bool) -> Option<u32> {
    let d = match (dotted, triplet) {
        (true, true) => return None,
        (true, false) => base * 3 / 2,
        (false, true) => base * 2 / 3,
        _ => base,
    };
    (value(d)
        == Some(Value {
            base,
            dotted,
            triplet,
        }))
    .then_some(d)
}

pub(crate) fn type_name(base: u32) -> &'static str {
    match base {
        96 => "whole",
        48 => "half",
        24 => "quarter",
        12 => "eighth",
        6 => "16th",
        _ => "32nd",
    }
}

pub(crate) fn flags(base: u32) -> u8 {
    match base {
        12 => 1,
        6 => 2,
        3 => 3,
        _ => 0,
    }
}

/// Triplet group span in ticks for a triplet value (three of them).
pub(crate) fn tuplet_span(d: u32) -> u32 {
    d * 3
}

pub(crate) fn valid_signature(num: u8, den: u8) -> bool {
    (1..=32).contains(&num)
        && [1, 2, 4, 8, 16, 32].contains(&den)
        && u32::from(num) * WHOLE / u32::from(den) <= 4 * WHOLE
}

pub(crate) fn measure_len(sig: (u8, u8)) -> u32 {
    u32::from(sig.0) * WHOLE / u32::from(sig.1)
}

/// Beat length used for clicks and rest grouping; compound meters group by
/// dotted beats.
pub(crate) fn beat_len(sig: (u8, u8)) -> u32 {
    let unit = WHOLE / u32::from(sig.1);
    if sig.1 == 8 && sig.0.is_multiple_of(3) && sig.0 > 3 {
        unit * 3
    } else {
        unit
    }
}

/// Engraving alignment of notes: syncopation is allowed within an eighth
/// grid. Triplets start on their own grid.
pub(crate) fn aligned(pos: u32, d: u32) -> bool {
    let Some(v) = value(d) else {
        return false;
    };
    if v.triplet {
        return pos.is_multiple_of(d);
    }
    pos.is_multiple_of(v.base.min(TPQ / 2))
}

/// Rests follow strict metric positions. A dotted rest is used for a whole
/// compound beat or on a position aligned to twice its plain value.
pub(crate) fn rest_aligned(pos: u32, d: u32, beat: u32) -> bool {
    let Some(v) = value(d) else {
        return false;
    };
    if v.triplet {
        return pos.is_multiple_of(d);
    }
    if v.dotted {
        return (d == beat && pos.is_multiple_of(beat)) || pos.is_multiple_of(v.base * 2);
    }
    pos.is_multiple_of(v.base)
}

/// Decompose a note length inside one measure into tied engravable values.
pub(crate) fn split_note(pos: u32, len: u32) -> Option<Vec<u32>> {
    let (mut p, mut rem, mut out) = (pos, len, Vec::new());
    while rem > 0 {
        let d = VALUES
            .iter()
            .copied()
            .find(|&d| d <= rem && aligned(p, d))
            .or_else(|| VALUES.iter().copied().find(|&d| d <= rem))?;
        out.push(d);
        p += d;
        rem -= d;
    }
    Some(out)
}

/// Decompose a rest. A residue that no value can express is returned as an
/// invisible gap (`false`), exported as MusicXML `<forward>`.
pub(crate) fn split_rest(pos: u32, len: u32, beat: u32) -> Vec<(u32, bool)> {
    let (mut p, mut rem, mut out) = (pos, len, Vec::new());
    while rem > 0 {
        let Some(d) = VALUES
            .iter()
            .copied()
            .find(|&d| d <= rem && rest_aligned(p, d, beat))
            .or_else(|| VALUES.iter().copied().find(|&d| d <= rem))
        else {
            out.push((rem, false));
            break;
        };
        out.push((d, true));
        p += d;
        rem -= d;
    }
    out
}

/// Absolute measure boundaries with the signature and key of each measure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    starts: Vec<u32>,
    pub sigs: Vec<(u8, u8)>,
    pub keys: Vec<i8>,
}

impl Layout {
    #[cfg(test)]
    pub fn new(times: &BTreeMap<u16, (u8, u8)>, keys: &BTreeMap<u16, i8>) -> Self {
        Self::with_count(times, keys, DEFAULT_MEASURES)
    }
    pub fn with_count(
        times: &BTreeMap<u16, (u8, u8)>,
        keys: &BTreeMap<u16, i8>,
        count: usize,
    ) -> Self {
        let count = count.clamp(1, MAX_MEASURES);
        let mut starts = Vec::with_capacity(count + 1);
        let mut sigs = Vec::with_capacity(count);
        let mut ks = Vec::with_capacity(count);
        let (mut sig, mut key, mut at) = ((4, 4), 0, 0);
        for m in 0..count as u16 {
            if let Some(&s) = times.get(&m) {
                sig = s;
            }
            if let Some(&k) = keys.get(&m) {
                key = k;
            }
            starts.push(at);
            sigs.push(sig);
            ks.push(key);
            at += measure_len(sig);
        }
        starts.push(at);
        Self {
            starts,
            sigs,
            keys: ks,
        }
    }
    pub fn count(&self) -> usize {
        self.sigs.len()
    }
    pub fn end(&self) -> u32 {
        *self.starts.last().unwrap()
    }
    pub fn start(&self, m: usize) -> u32 {
        self.starts[m.min(self.count())]
    }
    pub fn len(&self, m: usize) -> u32 {
        self.start(m + 1) - self.start(m)
    }
    /// Measure containing `tick`, clamped to the last measure.
    pub fn measure_of(&self, tick: u32) -> usize {
        match self.starts.binary_search(&tick) {
            Ok(i) => i.min(self.count() - 1),
            Err(i) => (i - 1).min(self.count() - 1),
        }
    }
}

/// One engraved rhythmic item of a voice inside one measure.
#[derive(Clone, Debug)]
pub(crate) struct Item<'a> {
    pub start: u32,
    pub dur: u32,
    pub chord: Option<&'a Chord>,
    /// Invisible gap (MusicXML forward), never drawn.
    pub visible: bool,
    /// Whole-measure rest.
    pub measure_rest: bool,
}

/// Chords of one voice inside a measure, with rests filling the gaps when
/// `fill` is set. An empty filled voice yields one whole-measure rest.
pub(crate) fn voice_items<'a>(
    voice: &'a BTreeMap<u32, Chord>,
    start: u32,
    len: u32,
    beat: u32,
    fill: bool,
) -> Vec<Item<'a>> {
    let mut out = Vec::new();
    let end = start + len;
    let chords: Vec<_> = voice.range(start..end).collect();
    if chords.is_empty() {
        if fill {
            out.push(Item {
                start,
                dur: len,
                chord: None,
                visible: true,
                measure_rest: true,
            });
        }
        return out;
    }
    let mut at = start;
    let push_rest = |out: &mut Vec<Item<'a>>, from: u32, to: u32| {
        let mut p = from;
        for (d, visible) in split_rest(from - start, to - from, beat) {
            out.push(Item {
                start: p,
                dur: d,
                chord: None,
                visible,
                measure_rest: false,
            });
            p += d;
        }
    };
    for (&tick, chord) in chords {
        if tick > at && fill {
            push_rest(&mut out, at, tick);
        }
        out.push(Item {
            start: tick,
            dur: chord.duration,
            chord: Some(chord),
            visible: true,
            measure_rest: false,
        });
        at = tick + chord.duration;
    }
    if at < end && fill {
        push_rest(&mut out, at, end);
    }
    out
}

/// Voice 1 of each staff is always filled; voice 2 only where it has notes.
pub(crate) fn staff_voice_items<'a>(
    score: &'a Score,
    layout: &Layout,
    vi: usize,
    m: usize,
) -> Vec<Item<'a>> {
    let (start, len) = (layout.start(m), layout.len(m));
    let voice = &score.voices[vi];
    let fill = vi.is_multiple_of(2) || voice.range(start..start + len).next().is_some();
    voice_items(voice, start, len, beat_len(layout.sigs[m]), fill)
}

const STEP_PC: [i16; 7] = [0, 2, 4, 5, 7, 9, 11];
const SHARP_ORDER: [u8; 7] = [3, 0, 4, 1, 5, 2, 6];

/// Alteration of a diatonic step (C=0 .. B=6) in a key signature.
pub(crate) fn key_alter(fifths: i8, step: u8) -> i8 {
    if fifths > 0 {
        i8::from(SHARP_ORDER[..fifths.unsigned_abs().min(7) as usize].contains(&step))
    } else if fifths < 0 {
        -i8::from(
            SHARP_ORDER
                .iter()
                .rev()
                .take(fifths.unsigned_abs().min(7) as usize)
                .any(|&s| s == step),
        )
    } else {
        0
    }
}

/// Written pitch: diatonic step, alteration and octave (4 contains middle C).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spelling {
    pub step: u8,
    pub alter: i8,
    pub octave: i16,
}

impl Spelling {
    /// Diatonic index used for the vertical position (C-1 = 0).
    pub fn diatonic(self) -> i16 {
        (self.octave + 1) * 7 + i16::from(self.step)
    }
    pub fn letter(self) -> char {
        ['C', 'D', 'E', 'F', 'G', 'A', 'B'][usize::from(self.step)]
    }
}

fn candidates(pitch: u8) -> Vec<(u8, i8)> {
    let pc = i16::from(pitch % 12);
    (0..7u8)
        .filter_map(|step| {
            let alter = (pc - STEP_PC[usize::from(step)] + 18).rem_euclid(12) - 6;
            (alter.abs() <= 2).then_some((step, alter as i8))
        })
        .collect()
}

/// Key-aware spelling: the key's own note, else a natural, else a sharp in
/// sharp keys and C major, a flat in flat keys. `flip` selects the other
/// single-accidental enharmonic spelling when one exists.
pub(crate) fn spell(pitch: u8, fifths: i8, flip: bool) -> Spelling {
    let cands = candidates(pitch);
    let rank = |&(step, alter): &(u8, i8)| -> u8 {
        if alter == key_alter(fifths, step) {
            0
        } else if alter == 0 {
            1
        } else if alter == if fifths >= 0 { 1 } else { -1 } {
            2
        } else if alter.abs() == 1 {
            3
        } else {
            4
        }
    };
    let mut sorted = cands.clone();
    sorted.sort_by_key(rank);
    let mut chosen = sorted[0];
    if flip
        && let Some(&other) = sorted
            .iter()
            .skip(1)
            .find(|c| c.1.abs() <= 1 && c.0 != chosen.0)
    {
        chosen = other;
    }
    let (step, alter) = chosen;
    let octave =
        (i16::from(pitch) - STEP_PC[usize::from(step)] - i16::from(alter)).div_euclid(12) - 1;
    Spelling {
        step,
        alter,
        octave,
    }
}

/// Inverse of `spell`, used by mouse entry and MusicXML spelling import.
pub(crate) fn pitch_of(diatonic: i16, alter: i8) -> Option<u8> {
    let p =
        diatonic.div_euclid(7) * 12 + STEP_PC[diatonic.rem_euclid(7) as usize] + i16::from(alter);
    u8::try_from(p).ok().filter(|&p| p <= 127)
}

/// Accidental to engrave: Some(alter) when the written alteration differs
/// from the key or from an earlier note of the same step in the measure.
#[derive(Default)]
pub(crate) struct AccidentalState {
    seen: HashMap<(u8, i16), i8>,
}

impl AccidentalState {
    pub fn show(&mut self, s: Spelling, fifths: i8, tied_continuation: bool) -> Option<i8> {
        let current = self
            .seen
            .get(&(s.step, s.octave))
            .copied()
            .unwrap_or_else(|| key_alter(fifths, s.step));
        if tied_continuation {
            return None;
        }
        self.seen.insert((s.step, s.octave), s.alter);
        (current != s.alter).then_some(s.alter)
    }
}

pub(crate) fn accidental_glyph(alter: i8) -> &'static str {
    match alter {
        2 => "x",
        1 => "♯",
        -1 => "♭",
        -2 => "♭♭",
        _ => "♮",
    }
}

pub(crate) fn accidental_name(alter: i8) -> &'static str {
    match alter {
        2 => "double-sharp",
        1 => "sharp",
        -1 => "flat",
        -2 => "flat-flat",
        _ => "natural",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn values_compose_and_split() {
        assert_eq!(compose(24, true, false), Some(36));
        assert_eq!(compose(24, false, true), Some(16));
        assert_eq!(compose(96, false, true), None);
        for d in VALUES {
            let v = value(d).unwrap();
            assert_eq!(compose(v.base, v.dotted, v.triplet), Some(d));
        }
        assert_eq!(split_note(0, 24), Some(vec![24]));
        assert_eq!(split_note(8, 24), Some(vec![8, 16]));
        assert_eq!(split_note(0, 60), Some(vec![48, 12]));
        assert_eq!(split_rest(24, 48, 24), vec![(24, true), (24, true)]);
        assert_eq!(split_rest(36, 36, 36), vec![(36, true)]);
        assert_eq!(split_rest(0, 72, 24), vec![(72, true)]);
        assert_eq!(split_rest(0, 1, 24), vec![(1, false)]);
    }
    #[test]
    fn layout_and_signatures() {
        let mut times = BTreeMap::new();
        times.insert(0, (4, 4));
        times.insert(2, (6, 8));
        let l = Layout::new(&times, &BTreeMap::new());
        assert_eq!(l.start(2), 192);
        assert_eq!(l.len(2), 72);
        assert_eq!(l.measure_of(191), 1);
        assert_eq!(l.measure_of(192), 2);
        assert_eq!(l.measure_of(u32::MAX), DEFAULT_MEASURES - 1);
        assert_eq!(beat_len((6, 8)), 36);
        assert!(!valid_signature(4, 3));
    }
    #[test]
    fn spelling_follows_key_and_flip() {
        // Every pitch round-trips through its written form in every key.
        for fifths in -7..=7 {
            for p in 0..=127u8 {
                for flip in [false, true] {
                    let s = spell(p, fifths, flip);
                    assert_eq!(pitch_of(s.diatonic(), s.alter), Some(p), "{p} {fifths}");
                }
            }
        }
        assert_eq!(spell(66, 1, false).alter, 1); // F# in G major
        assert_eq!(spell(70, -1, false).alter, -1); // Bb in F major
        assert_eq!(spell(61, -2, false).letter(), 'D'); // Db in flat keys
        assert_eq!(spell(61, 0, true).letter(), 'D');
        let c_sharp_major = spell(60, 7, false);
        assert_eq!((c_sharp_major.letter(), c_sharp_major.octave), ('B', 3));
        let mut acc = AccidentalState::default();
        let f = spell(65, 1, false); // F natural in G major
        assert_eq!(acc.show(f, 1, false), Some(0));
        assert_eq!(acc.show(f, 1, false), None);
        let fs = spell(66, 1, false);
        assert_eq!(acc.show(fs, 1, false), Some(1));
    }
}

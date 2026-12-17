// SPDX-License-Identifier: MIT
//! The band: chords are found under the melody, then each style plays its own bass, accompaniment and drums, led by
//! [`crate::conductor`] through the sections. The result is four one-note-at-a-time parts, which every sound engine and every export (console chips included) shares.

use crate::conductor;
use crate::music::Tune;
use crate::music::BAR;
use crate::song::{section_at, Section};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    /// In sixteenths.
    pub start: u32,
    pub len: u32,
    pub midi: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Drum {
    Kick,
    Snare,
    Hat,
    Crash,
}

/// The kinds of chord, in the order the teacher and the network number them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Major,
    Minor,
    Seventh,
    MajorSeventh,
    MinorSeventh,
    Diminished,
    Suspended,
}

pub const KINDS: [Kind; 7] = [
    Kind::Major,
    Kind::Minor,
    Kind::Seventh,
    Kind::MajorSeventh,
    Kind::MinorSeventh,
    Kind::Diminished,
    Kind::Suspended,
];

impl Kind {
    /// Semitones above the root.
    pub fn intervals(self) -> &'static [u8] {
        match self {
            Kind::Major => &[0, 4, 7],
            Kind::Minor => &[0, 3, 7],
            Kind::Seventh => &[0, 4, 7, 10],
            Kind::MajorSeventh => &[0, 4, 7, 11],
            Kind::MinorSeventh => &[0, 3, 7, 10],
            Kind::Diminished => &[0, 3, 6],
            Kind::Suspended => &[0, 5, 7],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    /// Pitch class of the root.
    pub root: u8,
    pub kind: Kind,
}

impl Chord {
    /// A plain triad, as found under a melody.
    pub fn triad(root: u8, minor: bool) -> Self {
        Self {
            root,
            kind: if minor { Kind::Minor } else { Kind::Major },
        }
    }

    /// The pitch classes it is made of.
    pub fn tones(self) -> impl Iterator<Item = u8> {
        self.kind
            .intervals()
            .iter()
            .map(move |i| (self.root + i) % 12)
    }

    pub fn holds(self, midi: u8) -> bool {
        self.tones().any(|t| t == midi % 12)
    }
}

/// The triads preferred in a key, as (semitones from the tonic, minor), best first.
const HOME: [(u8, bool); 10] = [
    (0, true),
    (3, false),
    (5, true),
    (7, true),
    (8, false),
    (10, false),
    (0, false),
    (5, false),
    (7, false),
    (1, false),
];

fn home(tonic: u8, i: usize) -> Chord {
    Chord::triad((tonic + HOME[i].0) % 12, HOME[i].1)
}

/// The chord that holds most of a bar's melody, notes on the beat counting double.
pub fn chord_under(notes: &[Event], tonic: u8) -> Chord {
    let all = (0..12u8).flat_map(|root| [Chord::triad(root, false), Chord::triad(root, true)]);
    let score = |c: &Chord| {
        let fit: f32 = notes
            .iter()
            .map(|n| {
                let weight = n.len as f32 * if n.start % 4 == 0 { 2.0 } else { 1.0 };
                if c.holds(n.midi) {
                    weight
                } else {
                    -0.6 * weight
                }
            })
            .sum();
        let favour = (0..HOME.len())
            .position(|i| home(tonic, i) == *c)
            .map_or(0.0, |i| 3.0 - i as f32 * 0.1);
        fit + favour
    };
    all.max_by(|a, b| score(a).total_cmp(&score(b)))
        .unwrap_or_else(|| home(tonic, 0))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Score {
    /// Sixteenths in all.
    pub steps: u32,
    pub lead: Vec<Event>,
    pub chords: Vec<Chord>,
    pub comp: Vec<Event>,
    pub bass: Vec<Event>,
    pub drums: Vec<(u32, Drum)>,
    /// Chords held under the band, several notes at once: only the sounds with voices to spare play them.
    pub pads: Vec<Event>,
    /// The rippling arpeggio and the second voice of the melody (see [`crate::colour`]); not for consoles either.
    pub sparks: Vec<Event>,
    pub shine: Vec<Event>,
    /// Swells of noise, as (start, length) in sixteenths; the consoles leave them out too.
    pub risers: Vec<(u32, u32)>,
}

/// The melody on a grid of sixteenths (files may hold shorter notes).
fn lead(tune: &Tune) -> Vec<Event> {
    let mut out: Vec<Event> = Vec::new();
    for n in &tune.notes {
        let Some(midi) = n.midi else { continue };
        let start = n.start.round() as u32;
        let end = (n.start + n.len).round() as u32;
        if end > start && out.last().is_none_or(|l| l.start + l.len <= start) {
            out.push(Event {
                start,
                len: end - start,
                midi,
            });
        }
    }
    out
}

/// What one style plays in a bar. `bass`: (step, length, interval above the root: 0, 3 = third, 5 = fifth, 6, 12 =
/// octave, 1 = approach to the next root). `comp`: (step, length, which chord tone, 0..6 over two octaves).
pub(crate) struct Groove {
    pub bass: &'static [(u32, u32, u8)],
    pub comp: &'static [(u32, u32, u8)],
    pub kick: &'static [u32],
    pub snare: &'static [u32],
    pub hat: &'static [u32],
}

const EVEN: &[u32] = &[0, 2, 4, 6, 8, 10, 12, 14];
const ALL: &[u32] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

static GROOVES: [Groove; 16] = [
    // Chiptune: driving octaves and a skipping arpeggio
    Groove {
        bass: &[
            (0, 2, 0),
            (2, 2, 0),
            (6, 2, 12),
            (8, 2, 0),
            (10, 2, 5),
            (14, 2, 12),
        ],
        comp: &[
            (1, 1, 0),
            (2, 1, 1),
            (3, 1, 2),
            (5, 1, 3),
            (6, 1, 4),
            (7, 1, 5),
            (9, 1, 0),
            (10, 1, 1),
            (11, 1, 2),
            (13, 1, 3),
            (14, 1, 4),
            (15, 1, 5),
        ],
        kick: &[0, 4, 8, 12],
        snare: &[4, 12],
        hat: EVEN,
    },
    // Blues: a walking shuffle with stabs just before the beat
    Groove {
        bass: &[(0, 3, 0), (4, 3, 3), (8, 3, 5), (12, 3, 6)],
        comp: &[(3, 1, 2), (7, 1, 2), (11, 1, 2), (15, 1, 2)],
        kick: &[0, 8],
        snare: &[4, 12],
        hat: &[0, 3, 4, 7, 8, 11, 12, 15],
    },
    // Classical: an Alberti bass line, no drums
    Groove {
        bass: &[(0, 8, 0), (8, 8, 5)],
        comp: &[
            (0, 2, 0),
            (2, 2, 2),
            (4, 2, 1),
            (6, 2, 2),
            (8, 2, 0),
            (10, 2, 2),
            (12, 2, 1),
            (14, 2, 2),
        ],
        kick: &[],
        snare: &[],
        hat: &[],
    },
    // Folk: two to the bar and a light strum
    Groove {
        bass: &[(0, 4, 0), (8, 4, 5)],
        comp: &[
            (4, 1, 1),
            (5, 1, 2),
            (6, 2, 3),
            (12, 1, 1),
            (13, 1, 2),
            (14, 2, 3),
        ],
        kick: &[0, 8],
        snare: &[],
        hat: &[4, 12],
    },
    // Game: marching octaves and rising arpeggios
    Groove {
        bass: &[
            (0, 2, 0),
            (2, 2, 12),
            (4, 2, 0),
            (6, 2, 12),
            (8, 2, 0),
            (10, 2, 12),
            (12, 2, 0),
            (14, 2, 12),
        ],
        comp: &[
            (0, 1, 0),
            (1, 1, 1),
            (2, 1, 2),
            (3, 1, 3),
            (4, 1, 4),
            (5, 1, 5),
            (8, 1, 0),
            (9, 1, 1),
            (10, 1, 2),
            (11, 1, 3),
            (12, 1, 4),
            (13, 1, 5),
        ],
        kick: &[0, 4, 8, 12],
        snare: &[4, 12],
        hat: &[2, 6, 10, 14],
    },
    // Phonk: a long low bass, a sparse figure, restless hats
    Groove {
        bass: &[(0, 6, 0), (6, 4, 0), (10, 6, 3)],
        comp: &[(0, 1, 3), (3, 1, 3), (6, 1, 4), (8, 1, 3), (11, 1, 2)],
        kick: &[0, 3, 8, 11],
        snare: &[4, 12],
        hat: ALL,
    },
    // Hip-hop: laid back
    Groove {
        bass: &[(0, 3, 0), (7, 1, 12), (10, 4, 5)],
        comp: &[(2, 3, 1), (6, 2, 2), (9, 3, 3), (14, 2, 2)],
        kick: &[0, 7, 10],
        snare: &[4, 12],
        hat: EVEN,
    },
    // Jazz: walking bass, Charleston comping, ride
    Groove {
        bass: &[(0, 4, 0), (4, 4, 3), (8, 4, 5), (12, 4, 1)],
        comp: &[(0, 2, 1), (6, 2, 2), (10, 1, 1), (14, 2, 3)],
        kick: &[0],
        snare: &[11],
        hat: &[0, 4, 7, 8, 12, 15],
    },
    // Synthwave: pumping eighths under a rolling arpeggio
    Groove {
        bass: &[
            (0, 2, 0),
            (2, 2, 0),
            (4, 2, 0),
            (6, 2, 0),
            (8, 2, 0),
            (10, 2, 0),
            (12, 2, 0),
            (14, 2, 12),
        ],
        comp: &[
            (0, 1, 0),
            (1, 1, 2),
            (2, 1, 3),
            (3, 1, 2),
            (4, 1, 4),
            (5, 1, 2),
            (6, 1, 3),
            (7, 1, 2),
            (8, 1, 0),
            (9, 1, 2),
            (10, 1, 3),
            (11, 1, 2),
            (12, 1, 4),
            (13, 1, 2),
            (14, 1, 3),
            (15, 1, 2),
        ],
        kick: &[0, 8],
        snare: &[4, 12],
        hat: EVEN,
    },
    // Techno: four on the floor, the bass between the beats
    Groove {
        bass: &[(2, 2, 0), (6, 2, 0), (10, 2, 0), (14, 2, 12)],
        comp: &[(3, 1, 3), (6, 1, 3), (11, 1, 4), (14, 1, 3)],
        kick: &[0, 4, 8, 12],
        snare: &[12],
        hat: &[2, 6, 10, 14, 15],
    },
    // Reggae: one drop, a skank off the beat, a talkative bass
    Groove {
        bass: &[(0, 3, 0), (3, 1, 0), (6, 2, 5), (10, 2, 3), (12, 4, 0)],
        comp: &[(2, 1, 3), (6, 1, 3), (10, 1, 3), (14, 1, 3)],
        kick: &[8],
        snare: &[8],
        hat: EVEN,
    },
    // Bossa nova: the thumb on root and fifth, the fingers across the bar, a rim click
    Groove {
        bass: &[(0, 6, 0), (6, 2, 5), (8, 6, 5), (14, 2, 0)],
        comp: &[(0, 2, 1), (3, 2, 2), (6, 2, 3), (10, 2, 2), (13, 2, 3)],
        kick: &[0, 6, 8, 14],
        snare: &[3, 10],
        hat: EVEN,
    },
    // Funk: the bass in sixteenths, short stabs
    Groove {
        bass: &[
            (0, 2, 0),
            (3, 1, 12),
            (6, 1, 0),
            (7, 1, 0),
            (10, 2, 5),
            (13, 1, 6),
            (14, 2, 12),
        ],
        comp: &[(2, 1, 3), (4, 1, 2), (9, 1, 3), (11, 1, 3), (15, 1, 2)],
        kick: &[0, 2, 7, 10],
        snare: &[4, 7, 12],
        hat: ALL,
    },
    // Lo-fi: lazy, with room to breathe
    Groove {
        bass: &[(0, 6, 0), (10, 5, 5)],
        comp: &[(1, 1, 0), (2, 1, 1), (3, 1, 2), (4, 6, 3), (11, 4, 4)],
        kick: &[0, 7, 10],
        snare: &[4, 12],
        hat: EVEN,
    },
    // Rock: root eighths and power chords
    Groove {
        bass: &[
            (0, 2, 0),
            (2, 2, 0),
            (4, 2, 0),
            (6, 2, 0),
            (8, 2, 0),
            (10, 2, 0),
            (12, 2, 0),
            (14, 2, 5),
        ],
        comp: &[
            (0, 2, 0),
            (2, 2, 2),
            (4, 2, 3),
            (6, 2, 2),
            (8, 2, 0),
            (10, 2, 2),
            (12, 2, 3),
            (14, 2, 2),
        ],
        kick: &[0, 8, 10],
        snare: &[4, 12],
        hat: EVEN,
    },
    // Celtic: a driving reel, the frame drum answering
    Groove {
        bass: &[(0, 4, 0), (4, 4, 5), (8, 4, 0), (12, 4, 5)],
        comp: &[
            (2, 2, 2),
            (6, 1, 3),
            (7, 1, 2),
            (10, 2, 3),
            (14, 1, 2),
            (15, 1, 1),
        ],
        kick: &[0, 3, 8, 11],
        snare: &[14],
        hat: &[0, 4, 6, 8, 12, 14],
    },
];

/// A note of pitch class `pc` at or above `low`.
fn above(pc: u8, low: u8) -> u8 {
    low + (pc + 12 - low % 12) % 12
}

pub(crate) fn bass_note(c: Chord, next: Chord, interval: u8) -> u8 {
    let root = above(c.root, 36);
    let steps = c.kind.intervals();
    match interval {
        3 => root + steps[1],
        5 => root + steps[2],
        6 => root + steps.get(3).copied().unwrap_or(9),
        12 => root + 12,
        // a semitone under the next root
        1 => above(next.root, 36).saturating_sub(1),
        _ => root,
    }
}

/// Tone `i` of the chord, each placed at or above A3, then again an octave higher, and so on.
pub(crate) fn comp_note(c: Chord, i: u8) -> u8 {
    let steps = c.kind.intervals();
    let n = steps.len() as u8;
    above((c.root + steps[usize::from(i % n)]) % 12, 57) + 12 * (i / n)
}

/// One chord per bar. A silent bar borrows: the intro from the phrase that follows, others from the bar before.
fn chords(tune: &Tune, lead: &[Event], bars: usize, tonic: u8) -> Vec<Chord> {
    // a piece that was written over chords keeps them
    if let Some(last) = tune.chords.last() {
        return (0..bars)
            .map(|bar| tune.chords.get(bar).unwrap_or(last))
            .copied()
            .collect();
    }
    let found: Vec<Option<Chord>> = (0..bars)
        .map(|bar| {
            let first = (bar * BAR) as u32;
            let notes: Vec<Event> = lead
                .iter()
                .copied()
                .filter(|n| (first..first + BAR as u32).contains(&n.start))
                .collect();
            (!notes.is_empty()).then(|| chord_under(&notes, tonic))
        })
        .collect();
    let mut out: Vec<Chord> = Vec::new();
    for bar in 0..bars {
        let (section, first, len) = section_at(tune.form, bar);
        let chord = match section {
            Section::Intro => found.get(first + len + (bar - first)).copied().flatten(),
            // the last bar is the tonic, major or minor like the piece
            Section::Ending => {
                let at_home = |minor: bool| {
                    out.iter()
                        .filter(|c| c.root == tonic && (c.kind.intervals()[1] == 3) == minor)
                        .count()
                };
                Some(Chord::triad(tonic, at_home(true) > at_home(false)))
            }
            _ => found[bar],
        };
        out.push(
            chord
                .or_else(|| out.last().copied())
                .unwrap_or_else(|| home(tonic, 0)),
        );
    }
    out
}

/// The parts of `tune`; without its band, only the melody.
pub fn arrange(tune: &Tune) -> Score {
    let steps = tune.length().ceil() as u32;
    let lead = lead(tune);
    let mut score = Score {
        steps,
        lead,
        chords: Vec::new(),
        comp: Vec::new(),
        bass: Vec::new(),
        drums: Vec::new(),
        pads: Vec::new(),
        sparks: Vec::new(),
        shine: Vec::new(),
        risers: Vec::new(),
    };
    if !tune.band || steps == 0 {
        return score;
    }
    let bars = (steps as usize).div_ceil(BAR);
    let tonic = tune
        .key
        .or_else(|| score.lead.last().map(|n| n.midi % 12))
        .unwrap_or(0)
        % 12;
    score.chords = chords(tune, &score.lead, bars, tonic);
    let groove = &GROOVES[usize::from(tune.style) % GROOVES.len()];
    for bar in 0..bars {
        let at = (bar * BAR) as u32;
        let chord = score.chords[bar];
        let next = score.chords.get(bar + 1).copied().unwrap_or(chord);
        let (section, first, len) = section_at(tune.form, bar);
        if section == Section::Ending {
            score.bass.push(Event {
                start: at,
                len: 14,
                midi: bass_note(chord, next, 0),
            });
            for (i, step) in [0, 1, 2, 3].into_iter().enumerate() {
                let len = if i == 3 { 11 } else { 1 };
                score.comp.push(Event {
                    start: at + step,
                    len,
                    midi: comp_note(chord, i as u8),
                });
            }
            score.pads.extend((0..3).map(|i| Event {
                start: at,
                len: BAR as u32,
                midi: comp_note(chord, i),
            }));
            if conductor::temper(tune.style) != conductor::Temper::Chamber {
                score.drums.extend([(at, Drum::Kick), (at, Drum::Crash)]);
            }
            continue;
        }
        let within = bar - first;
        let mood = conductor::mood(tune.form, section, first, within, len);
        let place = conductor::Bar {
            at,
            within,
            len,
            more: bar + 1 < bars,
            chord,
            next,
            style: tune.style,
        };
        conductor::play(&mut score, mood, groove, &place);
    }
    score.drums.sort_unstable();
    score.drums.dedup();
    // a file may stop in the middle of a bar
    score.comp.retain(|e| e.start < steps);
    score.bass.retain(|e| e.start < steps);
    score.drums.retain(|d| d.0 < steps);
    score.pads.retain(|e| e.start < steps);
    score.sparks.retain(|e| e.start < steps);
    score.shine.retain(|e| e.start < steps);
    score.risers.retain(|r| r.0 < steps);
    for e in score
        .comp
        .iter_mut()
        .chain(&mut score.bass)
        .chain(&mut score.pads)
        .chain(&mut score.sparks)
        .chain(&mut score.shine)
    {
        e.len = e.len.min(steps - e.start);
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use crate::song::compose;

    fn score(style: u8, length: u8, random: u64) -> (Tune, Score) {
        let t = compose(
            &Settings {
                style,
                form: crate::music::FORMS[usize::from(length)],
                ..Settings::default()
            },
            random,
        );
        let s = arrange(&t);
        (t, s)
    }

    #[test]
    fn every_style_and_form_gives_parts_that_never_overlap_and_stay_inside_the_piece() {
        for style in 0..16 {
            for length in 0..crate::music::FORMS.len() as u8 {
                let (t, s) = score(style, length, 31 + u64::from(style));
                assert_eq!(s.chords, t.chords);
                assert_eq!(s.chords.len(), (t.length() as usize) / BAR);
                for part in [&s.lead, &s.comp, &s.bass] {
                    assert!(!part.is_empty(), "style {style}");
                    assert!(
                        part.windows(2).all(|w| w[0].start + w[0].len <= w[1].start),
                        "style {style} length {length}"
                    );
                    assert!(part.iter().all(|e| e.len > 0 && e.start + e.len <= s.steps));
                }
                assert_eq!(
                    s.drums.is_empty(),
                    style == 2,
                    "only the classical pieces have no drums"
                );
            }
        }
    }

    #[test]
    fn chords_found_under_a_melody_hold_it_most_of_the_time() {
        let (mut inside, mut all) = (0, 0);
        for random in 0..40u64 {
            // as for a file brought from elsewhere: no chords of its own
            let (mut t, _) = score((random % 16) as u8, 1, random * 77 + 3);
            t.chords = Vec::new();
            let s = arrange(&t);
            for n in &s.lead {
                all += n.len;
                if s.chords[n.start as usize / BAR].holds(n.midi) {
                    inside += n.len;
                }
            }
        }
        assert!(inside * 100 / all >= 60, "{}%", inside * 100 / all);
    }

    #[test]
    fn every_style_changes_with_its_sections_in_its_own_temper() {
        use crate::conductor::{temper, Temper};
        for style in 0..16 {
            let (_, s) = score(style, 2, 12);
            let temper = temper(style);
            let bar = |n: u32| n * BAR as u32..(n + 1) * BAR as u32;
            let count =
                |part: &[Event], n: u32| part.iter().filter(|e| bar(n).contains(&e.start)).count();
            let hits = |n: u32, d: Drum| {
                s.drums
                    .iter()
                    .filter(|h| h.1 == d && bar(n).contains(&h.0))
                    .count()
            };
            // the introduction starts with no bass and no drums
            assert!(
                count(&s.bass, 0) == 0
                    && s.drums.iter().all(|h| !bar(0).contains(&h.0))
                    && count(&s.pads, 0) == 3
            );
            assert_eq!(
                s.risers.len(),
                if temper == Temper::Electric { 2 } else { 0 },
                "style {style}"
            );
            // bars 4, 12, 20 and 28 open the theme, its variation, the bridge and the last theme
            let crashes = [4, 12, 20, 28].map(|n| hits(n, Drum::Crash));
            let want = match temper {
                Temper::Electric | Temper::Band => [1, 1, 1, 1],
                Temper::Gentle => [0, 0, 0, 1],
                Temper::Chamber => [0, 0, 0, 0],
            };
            assert_eq!(crashes, want, "style {style}");
            assert!(
                count(&s.comp, 4) <= count(&s.comp, 12),
                "style {style}: the variation is no thinner"
            );
            assert!(
                hits(21, Drum::Kick) == 0 && count(&s.bass, 21) == 2,
                "style {style}: the bridge empties"
            );
            assert!(
                temper == Temper::Chamber || hits(27, Drum::Snare) >= 4,
                "style {style}: and builds up"
            );
            assert_eq!(count(&s.pads, 13), 0, "style {style}");
        }
    }

    #[test]
    fn the_arpeggio_ripples_and_the_second_voice_joins_only_where_the_style_wants_them() {
        for style in 0..16 {
            let (_, s) = score(style, 2, 12);
            let within = |part: &[Event], bars: std::ops::Range<u32>| {
                part.iter()
                    .filter(|e| bars.contains(&(e.start / BAR as u32)))
                    .count()
            };
            let rippling = matches!(style, 0 | 2 | 3 | 4 | 8 | 9 | 13 | 15);
            assert_eq!(
                within(&s.sparks, 20..24) > 0,
                rippling,
                "style {style}: in the bridge"
            );
            assert_eq!(
                within(&s.sparks, 28..36) > 0,
                rippling,
                "style {style}: in the last theme"
            );
            assert_eq!(
                within(&s.sparks, 4..12),
                0,
                "style {style}: not under the first theme"
            );
            let voices = crate::colour::shine(style).is_some();
            assert_eq!(within(&s.shine, 28..36) > 0, voices, "style {style}");
            assert_eq!(within(&s.shine, 0..28), 0, "style {style}");
        }
    }

    #[test]
    fn solo_is_the_melody_alone_and_the_intro_has_no_kick() {
        let (mut t, s) = score(3, 2, 4);
        assert!(s.lead.iter().all(|n| n.start >= 64));
        assert!(
            s.drums.iter().all(|d| d.0 >= 32)
                && s.drums
                    .iter()
                    .filter(|d| d.0 < 64)
                    .all(|d| d.1 != Drum::Kick)
        );
        t.band = false;
        let solo = arrange(&t);
        assert!(
            solo.bass.is_empty()
                && solo.comp.is_empty()
                && solo.drums.is_empty()
                && solo.lead == s.lead
        );
    }
}

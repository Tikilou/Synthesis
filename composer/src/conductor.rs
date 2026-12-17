// SPDX-License-Identifier: MIT
//! The conductor: what the band does changes as the piece goes on. Instead of the same bar over and over, each bar
//! gets a mood from its place in the form (the air of an introduction, a first theme held back, a fuller second one,
//! a bridge that empties out and builds up again, a last theme with everything), and drums, bass, accompaniment and
//! pads follow it. Each style has its temper: what suits a techno track would trample a bossa.

use crate::arrange::{bass_note, comp_note, Chord, Drum, Event, Groove, Score};
use crate::colour;
use crate::music::{Form, BAR};
use crate::song::{sections, Section};

/// How a style likes to be led.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Temper {
    /// Swells of noise, hats that tighten, a crash at every door.
    Electric,
    /// Rolls and crashes, but played by people: no swells.
    Band,
    /// Soft hands: the groove stays itself, a crash only for the last theme.
    Gentle,
    /// No drums at all.
    Chamber,
}

pub fn temper(style: u8) -> Temper {
    match style % 16 {
        // chiptune, game, phonk, synthwave, techno
        0 | 4 | 5 | 8 | 9 => Temper::Electric,
        // hip-hop, funk, rock
        6 | 12 | 14 => Temper::Band,
        2 => Temper::Chamber,
        _ => Temper::Gentle,
    }
}

/// Whether the chords are held under the last theme too: not where the style lives on the gaps between its stabs.
fn thick(style: u8) -> bool {
    !matches!(style % 16, 7 | 10 | 12 | 14)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    /// Pads and a sparse figure.
    Air,
    /// Gathering towards the next section.
    Rise,
    /// A theme heard for the first time: the band holds back.
    Theme,
    /// The style's groove in full.
    Lift,
    /// The bridge empties out.
    Break,
    /// The bridge builds up again.
    Build,
    /// The last theme, with everything.
    Peak,
    Ending,
}

/// The mood of bar `within` of a section of `len` bars that starts at bar `first`.
pub fn mood(form: Form, section: Section, first: usize, within: usize, len: usize) -> Mood {
    let last = within + 1 == len;
    match section {
        Section::Intro if last => Mood::Rise,
        Section::Intro => Mood::Air,
        Section::A if form == Form::Short => Mood::Lift,
        // the A that comes back for good, before the last bar; on the way it only lifts
        Section::A
            if first >= 20 && first + len + 1 >= sections(form).iter().map(|s| s.1).sum() =>
        {
            Mood::Peak
        }
        Section::A if first >= 20 => Mood::Lift,
        Section::A | Section::C | Section::E => Mood::Theme,
        Section::Variation | Section::CVariation | Section::EVariation => Mood::Lift,
        Section::B | Section::D if within < len / 2 => Mood::Break,
        Section::B | Section::D => Mood::Build,
        Section::Ending => Mood::Ending,
    }
}

/// One bar to play.
pub(crate) struct Bar {
    /// Its first sixteenth.
    pub at: u32,
    /// Its place in its section, and the length of that section.
    pub within: usize,
    pub len: usize,
    /// Whether another section follows this one.
    pub more: bool,
    pub chord: Chord,
    pub next: Chord,
    pub style: u8,
}

/// (step, length, interval or chord tone), as in a groove.
type Part = Vec<(u32, u32, u8)>;

/// Every other note of a figure, each held up to the next one if it was shorter.
fn thinned(figure: &[(u32, u32, u8)]) -> Part {
    let kept: Part = figure.iter().step_by(2).copied().collect();
    (0..kept.len())
        .map(|i| {
            let (step, len, tone) = kept[i];
            let until = kept.get(i + 1).map_or(BAR as u32, |n| n.0);
            (step, (len * 2).min(until - step), tone)
        })
        .collect()
}

fn eighths(tone: impl Fn(u32) -> u8) -> Part {
    (0..8).map(|i| (i * 2, 2, tone(i))).collect()
}

const SPARSE: [(u32, u32, u8); 4] = [(0, 3, 0), (4, 3, 2), (8, 3, 3), (12, 3, 4)];
const CLIMB: [(u32, u32, u8); 4] = [(0, 4, 0), (4, 4, 1), (8, 4, 2), (12, 4, 3)];

fn bass_of(mood: Mood, groove: &Groove, bar: &Bar) -> Part {
    let gentle = matches!(temper(bar.style), Temper::Gentle | Temper::Chamber);
    match mood {
        Mood::Air if bar.within < 2 => Vec::new(),
        Mood::Air => vec![(0, 16, 0)],
        Mood::Break => vec![(0, 8, 0), (8, 8, 5)],
        Mood::Rise | Mood::Build if gentle => groove.bass.to_vec(),
        Mood::Rise | Mood::Build => eighths(|_| 0),
        Mood::Theme => groove.bass.to_vec(),
        Mood::Lift | Mood::Peak | Mood::Ending => {
            let mut line = groove.bass.to_vec();
            // every fourth bar walks into the next
            if bar.within % 4 == 3 {
                line.retain(|n| n.0 < 12);
                if let Some(held) = line.last_mut() {
                    held.1 = held.1.min(12 - held.0);
                }
                line.extend([(12, 2, 5), (14, 2, 1)]);
            }
            line
        }
    }
}

fn comp_of(mood: Mood, groove: &Groove, style: u8) -> Part {
    let gentle = temper(style) == Temper::Gentle;
    match mood {
        Mood::Air => SPARSE.to_vec(),
        Mood::Break => CLIMB.to_vec(),
        Mood::Rise | Mood::Build if gentle => groove.comp.to_vec(),
        Mood::Rise | Mood::Build => eighths(|i| (i % 6) as u8),
        // a figure of a few stabs has nothing to spare
        Mood::Theme if groove.comp.len() > 5 => thinned(groove.comp),
        Mood::Theme | Mood::Lift | Mood::Peak | Mood::Ending => groove.comp.to_vec(),
    }
}

/// The roll that closes a section, one of three.
fn fill(which: usize) -> &'static [u32] {
    [
        &[12, 13, 14, 15][..],
        &[10, 12, 14, 15],
        &[8, 11, 13, 14, 15],
    ][which % 3]
}

fn drums_of(mood: Mood, groove: &Groove, bar: &Bar) -> Vec<(u32, Drum)> {
    let temper = temper(bar.style);
    if temper == Temper::Chamber {
        return Vec::new();
    }
    let gentle = temper == Temper::Gentle;
    let mut hits: Vec<(u32, Drum)> = Vec::new();
    let mut add = |steps: &[u32], drum: Drum| hits.extend(steps.iter().map(|&s| (s, drum)));
    let quarters = [0, 4, 8, 12];
    let eight = [0, 2, 4, 6, 8, 10, 12, 14];
    let closing = bar.within + 1 == bar.len;
    match mood {
        Mood::Air => {
            if bar.within >= 2 {
                add(&quarters, Drum::Hat);
            }
        }
        Mood::Rise => {
            add(if gentle { &quarters[..] } else { &eight[..] }, Drum::Hat);
            add(
                if gentle {
                    &[12, 14]
                } else {
                    &[8, 10, 12, 13, 14, 15]
                },
                Drum::Snare,
            );
        }
        Mood::Theme => {
            let spare = if groove.hat.len() > 2 { 2 } else { 1 };
            add(
                &groove
                    .hat
                    .iter()
                    .step_by(spare)
                    .copied()
                    .collect::<Vec<_>>(),
                Drum::Hat,
            );
            add(groove.kick, Drum::Kick);
            add(groove.snare, Drum::Snare);
        }
        Mood::Break => {
            if bar.within >= 2 {
                add(&[0], Drum::Kick);
                add(&[4, 12], Drum::Hat);
            }
        }
        Mood::Build if gentle => {
            add(&eight, Drum::Hat);
            add(
                if closing {
                    &[8, 12, 14, 15]
                } else {
                    groove.snare
                },
                Drum::Snare,
            );
            if !closing {
                add(groove.kick, Drum::Kick);
            }
        }
        Mood::Build => {
            add(&eight, Drum::Hat);
            if closing {
                add(&[0, 4, 8, 10, 12, 13, 14, 15], Drum::Snare);
            } else {
                add(&quarters, Drum::Kick);
                add(&[4, 12], Drum::Snare);
            }
        }
        Mood::Lift | Mood::Peak | Mood::Ending => {
            if mood == Mood::Peak && !gentle {
                add(&(0..16).collect::<Vec<_>>(), Drum::Hat);
                add(&[10], Drum::Kick);
            } else {
                add(groove.hat, Drum::Hat);
                if mood == Mood::Peak {
                    add(&eight, Drum::Hat);
                } else if !gentle && bar.within % 2 == 1 {
                    add(&[10], Drum::Kick);
                }
            }
            add(groove.kick, Drum::Kick);
            add(groove.snare, Drum::Snare);
        }
    }
    // small answers inside a section, a real roll where it ends
    if matches!(mood, Mood::Theme | Mood::Lift | Mood::Peak) {
        if closing && bar.more {
            let roll = if gentle {
                &[14, 15][..]
            } else {
                fill(bar.at as usize / BAR / bar.len)
            };
            hits.retain(|h| h.0 < roll[0] || h.1 == Drum::Kick);
            hits.extend(roll.iter().map(|&s| (s, Drum::Snare)));
        } else if bar.within % 4 == 3 {
            hits.extend(if gentle {
                &[(15, Drum::Snare)][..]
            } else {
                &[(14, Drum::Snare), (15, Drum::Snare)]
            });
        }
    }
    let door = bar.within == 0
        && bar.at > 0
        && matches!(mood, Mood::Theme | Mood::Lift | Mood::Break | Mood::Peak);
    let crash = if gentle {
        door && mood == Mood::Peak
    } else {
        door || (mood == Mood::Peak && bar.within == 4)
    };
    if crash {
        hits.push((0, Drum::Crash));
    }
    hits
}

/// Adds one bar of the band to the score.
pub(crate) fn play(score: &mut Score, mood: Mood, groove: &Groove, bar: &Bar) {
    let at = bar.at;
    score
        .bass
        .extend(bass_of(mood, groove, bar).iter().map(|&(s, l, i)| Event {
            start: at + s,
            len: l,
            midi: bass_note(bar.chord, bar.next, i),
        }));
    for &(s, l, i) in &comp_of(mood, groove, bar.style) {
        // the second half of the last theme climbs an octave
        let up = if mood == Mood::Peak && bar.within >= bar.len / 2 {
            12
        } else {
            0
        };
        score.comp.push(Event {
            start: at + s,
            len: l,
            midi: comp_note(bar.chord, i) + up,
        });
    }
    if matches!(mood, Mood::Air | Mood::Rise | Mood::Break | Mood::Build)
        || (mood == Mood::Peak && thick(bar.style))
    {
        score.pads.extend((0..3).map(|i| Event {
            start: at,
            len: BAR as u32,
            midi: comp_note(bar.chord, i),
        }));
    }
    for step in (0..BAR as u32).filter(|&s| colour::ripples(bar.style, mood, bar.within, s)) {
        // climbing through the chord over two octaves, a little further round in each bar
        let tone = ((step as usize + at as usize / BAR * 2) % 6) as u8;
        score.sparks.push(Event {
            start: at + step,
            len: 1,
            midi: comp_note(bar.chord, tone) + 12,
        });
    }
    if let (Mood::Peak, Some(up)) = (mood, colour::shine(bar.style)) {
        let second: Vec<Event> = score
            .lead
            .iter()
            .filter(|e| (at..at + BAR as u32).contains(&e.start))
            .map(|e| Event {
                start: e.start,
                len: if up == 7 { 1 } else { e.len },
                midi: (i16::from(e.midi) + i16::from(up)).clamp(0, 127) as u8,
            })
            .collect();
        score.shine.extend(second);
    }
    // a swell of noise over the bar that leads into the drop
    if temper(bar.style) == Temper::Electric
        && (mood == Mood::Rise || (mood == Mood::Build && bar.within + 1 == bar.len))
    {
        score.risers.push((at, BAR as u32));
    }
    score.drums.extend(
        drums_of(mood, groove, bar)
            .into_iter()
            .map(|(s, d)| (at + s, d)),
    );
}

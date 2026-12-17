// SPDX-License-Identifier: MIT
//! A piece of the network in the form the settings ask for, with the band's introduction and a last bar around the
//! long one.

use crate::arrange::Chord;
use crate::choose;
use crate::music::{Form, Note, Timbre, Tune, ALL_STYLE_NAMES, BAR};
use crate::network::{Order, Written};
use crate::settings::Settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Intro,
    A,
    Variation,
    B,
    /// The themes and bridge of the later movements.
    C,
    CVariation,
    D,
    E,
    EVariation,
    Ending,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Section::Intro => "Intro",
            Section::A => "A",
            Section::Variation => "A'",
            Section::B => "B",
            Section::C => "C",
            Section::CVariation => "C'",
            Section::D => "D",
            Section::E => "E",
            Section::EVariation => "E'",
            Section::Ending => "Fin",
        }
    }
}

/// The sections of a form and their length in bars.
pub fn sections(form: Form) -> &'static [(Section, usize)] {
    use Section::*;
    match form {
        Form::Short => &[(A, 8)],
        Form::Medium => &[(A, 8), (Variation, 8)],
        Form::Long => &[
            (Intro, 4),
            (A, 8),
            (Variation, 8),
            (B, 8),
            (A, 8),
            (Ending, 1),
        ],
        Form::VeryLong => &[
            (Intro, 4),
            (A, 8),
            (Variation, 8),
            (B, 8),
            (A, 8),
            (C, 8),
            (CVariation, 8),
            (D, 8),
            (A, 8),
            (Ending, 1),
        ],
        Form::Epic => &[
            (Intro, 4),
            (A, 8),
            (Variation, 8),
            (B, 8),
            (A, 8),
            (C, 8),
            (CVariation, 8),
            (D, 8),
            (A, 8),
            (E, 8),
            (EVariation, 8),
            (B, 8),
            (A, 8),
            (Ending, 1),
        ],
    }
}

/// Where each section of a long form comes from: which movement, and which of its four sections (A, A', B, the A that
/// comes home). The first movement gives the theme everything returns to.
fn material(form: Form) -> &'static [(usize, usize)] {
    match form {
        Form::VeryLong => &[
            (0, 0),
            (0, 1),
            (0, 2),
            (0, 3),
            (1, 0),
            (1, 1),
            (1, 2),
            (0, 3),
        ],
        Form::Epic => &[
            (0, 0),
            (0, 1),
            (0, 2),
            (0, 3),
            (1, 0),
            (1, 1),
            (1, 2),
            (0, 3),
            (2, 0),
            (2, 1),
            (0, 2),
            (0, 3),
        ],
        _ => &[(0, 0), (0, 1), (0, 2), (0, 3)],
    }
}

/// The section of `bar`, its first bar and its length. Bars past the form stay in its last section.
pub fn section_at(form: Form, bar: usize) -> (Section, usize, usize) {
    let mut first = 0;
    let all = sections(form);
    for (i, &(s, len)) in all.iter().enumerate() {
        if bar < first + len || i + 1 == all.len() {
            return (s, first, len);
        }
        first += len;
    }
    (Section::A, 0, 8)
}

/// MIDI number of the tonic of `key`: within half an octave of C5.
fn tonic(key: u8) -> i16 {
    72 + (i16::from(key % 12) + 6) % 12 - 6
}

/// Places a melody in semitones around the tonic from sixteenth `from` on.
fn laid(melody: &[Written], key: u8, from: usize) -> Vec<Note> {
    let mut at = from as f32;
    melody
        .iter()
        .map(|&(pitch, len)| {
            let midi = pitch.map(|p| (tonic(key) + i16::from(p)).clamp(0, 127) as u8);
            let n = Note {
                midi,
                start: at,
                len: f32::from(len),
            };
            at += f32::from(len);
            n
        })
        .collect()
}

fn moved(chords: &[Chord], key: u8) -> Vec<Chord> {
    chords
        .iter()
        .map(|c| Chord {
            root: (c.root + key) % 12,
            ..*c
        })
        .collect()
}

/// A piece written over its chords (pitches in semitones around the tonic, sections of 8 bars, the last one coming
/// home) in the key `key`, with the band's introduction and a last bar around it.
pub fn written(
    style: u8,
    bpm: u16,
    swing: u8,
    key: u8,
    chords: &[Chord],
    melody: &[Written],
) -> Tune {
    let chords = moved(chords, key);
    let mut notes: Vec<Note> = (0..INTRO)
        .map(|i| Note {
            midi: None,
            start: (i * BAR) as f32,
            len: BAR as f32,
        })
        .collect();
    notes.extend(laid(melody, key, INTRO * BAR));
    let at = notes.last().map_or(0.0, |n| n.start + n.len);
    let home = chords
        .last()
        .copied()
        .unwrap_or(Chord::triad(key % 12, false));
    let last = notes.iter().rev().find_map(|n| n.midi);
    notes.push(Note {
        midi: last,
        start: at,
        len: BAR as f32,
    });
    let mut all: Vec<Chord> = chords.iter().take(INTRO).copied().collect();
    all.extend(&chords);
    all.push(home);
    Tune {
        title: ALL_STYLE_NAMES[usize::from(style) % ALL_STYLE_NAMES.len()].to_owned(),
        key: Some(key % 12),
        bpm,
        notes,
        style,
        form: Form::Long,
        band: true,
        timbre: Timbre::Fm,
        chords: all,
        swing,
    }
}

/// Bars the band plays alone before a long piece.
const INTRO: usize = 4;

/// What the studio asks for; `random` gives the seed and a random key. The short form is A', the version of A that comes home;
/// the medium one is A then A'. The longest ones have the network write more pieces in the mode of the first, and take
/// their themes from them.
pub fn compose(settings: &Settings, random: u64) -> Tune {
    let (order, key) = settings.order(random);
    let piece = choose::compose(&order);
    let form = settings.form;
    let bars =
        |sections: std::ops::Range<usize>| &piece.chords[sections.start * 8..sections.end * 8];
    let tune = match form {
        Form::Long | Form::VeryLong | Form::Epic => {
            let plan = material(form);
            let movements = 1 + plan.iter().map(|m| m.0).max().unwrap_or(0);
            let mut pieces = vec![piece];
            for k in 1..movements as u32 {
                let next = Order {
                    seed: order.seed.wrapping_add(k.wrapping_mul(0x5851_F42D)),
                    mode: Some(pieces[0].mode),
                    ..order
                };
                pieces.push(choose::compose(&next));
            }
            let melody: Vec<Written> = plan
                .iter()
                .flat_map(|&(m, s)| pieces[m].sections[s].iter().copied())
                .collect();
            let chords: Vec<Chord> = plan
                .iter()
                .flat_map(|&(m, s)| pieces[m].chords[s * 8..(s + 1) * 8].iter().copied())
                .collect();
            Tune {
                form,
                ..written(
                    settings.style,
                    pieces[0].bpm,
                    pieces[0].swing,
                    key,
                    &chords,
                    &melody,
                )
            }
        }
        Form::Short | Form::Medium => {
            let sections = if form == Form::Short { 1..2 } else { 0..2 };
            Tune {
                title: String::new(),
                key: Some(key),
                bpm: piece.bpm,
                notes: laid(&piece.sections[sections.clone()].concat(), key, 0),
                style: settings.style,
                form,
                band: true,
                timbre: Timbre::Fm,
                chords: moved(bars(sections), key),
                swing: piece.swing,
            }
        }
    };
    Tune {
        title: settings.title(),
        band: settings.band,
        timbre: settings.sound,
        ..tune
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_fills_every_form_over_its_chords_and_ends_on_the_tonic() {
        for (form, bars) in [
            (Form::Short, 8),
            (Form::Medium, 16),
            (Form::Long, 37),
            (Form::VeryLong, 69),
            (Form::Epic, 101),
        ] {
            for style in 0..16 {
                let s = Settings {
                    style,
                    form,
                    key: Some(2),
                    ..Settings::default()
                };
                let t = compose(&s, 99);
                assert_eq!(t.length(), (bars * BAR) as f32);
                assert_eq!(sections(t.form).iter().map(|s| s.1).sum::<usize>(), bars);
                assert_eq!(t.chords.len(), bars);
                assert_eq!(
                    (t.style, t.key, t.title.clone()),
                    (style, Some(2), s.title())
                );
                assert_eq!(t, compose(&s, 99));
                assert_eq!(
                    t.notes.iter().rev().find_map(|n| n.midi).map(|m| m % 12),
                    Some(2),
                    "style {style}"
                );
            }
        }
    }

    #[test]
    fn a_written_piece_keeps_its_chords_and_is_moved_into_its_key() {
        let chords: Vec<Chord> = (0..32)
            .map(|i| Chord::triad(if i % 2 == 0 { 0 } else { 7 }, false))
            .collect();
        let melody: Vec<Written> = (0..32).map(|_| (Some(0), 16)).collect();
        let t = written(8, 100, 50, 9, &chords, &melody);
        assert_eq!(t.length(), (37 * BAR) as f32);
        assert_eq!(
            (t.chords.len(), t.chords[5].root, t.title.as_str()),
            (37, 4, "Synthwave")
        );
        assert_eq!(t.notes.iter().find_map(|n| n.midi), Some(69), "A, below C5");
        assert_eq!(crate::arrange::arrange(&t).chords, t.chords);
    }

    #[test]
    fn the_longer_forms_go_on_from_the_long_one_with_new_themes() {
        for style in 0..16 {
            let [long, longer, epic] = [Form::Long, Form::VeryLong, Form::Epic].map(|form| {
                compose(
                    &Settings {
                        style,
                        form,
                        key: Some(0),
                        ..Settings::default()
                    },
                    31,
                )
            });
            let bars = |t: &Tune, from: usize, count: usize| -> Vec<(Option<u8>, u32)> {
                let steps = (from * BAR) as f32..((from + count) * BAR) as f32;
                t.notes
                    .iter()
                    .filter(|n| steps.contains(&n.start))
                    .map(|n| (n.midi, n.len as u32))
                    .collect()
            };
            // the same start, and A back where the plan says
            assert_eq!(bars(&longer, 0, 36), bars(&long, 0, 36));
            assert_eq!(bars(&epic, 0, 68), bars(&longer, 0, 68));
            assert_eq!(bars(&longer, 60, 8), bars(&long, 28, 8));
            assert_eq!(bars(&epic, 92, 8), bars(&long, 28, 8));
            assert_ne!(
                bars(&longer, 36, 8),
                bars(&long, 4, 8),
                "style {style}: C is a new theme"
            );
            assert_ne!(
                bars(&epic, 68, 8),
                bars(&epic, 36, 8),
                "style {style}: E is another"
            );
            assert!(epic.notes.len() <= crate::music::MAX_NOTES);
        }
    }

    #[test]
    fn the_long_form_opens_without_the_lead() {
        let t = compose(
            &Settings {
                form: crate::music::Form::Long,
                ..Settings::default()
            },
            7,
        );
        assert!(t
            .notes
            .iter()
            .take(4)
            .all(|n| n.midi.is_none() && n.len == 16.0));
        assert_eq!(t.notes.last().map(|n| n.len), Some(16.0));
        assert_eq!(section_at(Form::Long, 0).0, Section::Intro);
        assert_eq!(section_at(Form::Long, 20), (Section::B, 20, 8));
        assert_eq!(section_at(Form::Long, 99).0, Section::Ending);
        assert_eq!(section_at(Form::Short, 99).0, Section::A);
    }
}

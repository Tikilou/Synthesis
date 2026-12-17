// SPDX-License-Identifier: MIT
//! Standard MIDI file, type 1, from a piece: tempo, melody, accompaniment, bass, pad, sparkle and drums (channel 10).
//! Adapted from ZeroAIComposer's `export::midi` without its private "piece" text event.

use crate::arrange::{arrange, Drum, Event, Score};
use crate::music::{Tune, ALL_STYLE_NAMES};

const PER_QUARTER: u16 = 480;
const PER_SIXTEENTH: u32 = PER_QUARTER as u32 / 4;
/// General MIDI programs per style: melody, accompaniment, bass.
const PROGRAMS: [[u8; 3]; 16] = [
    [80, 81, 38],
    [22, 4, 32],
    [71, 6, 42],
    [73, 24, 32],
    [61, 81, 38],
    [112, 89, 39],
    [4, 89, 33],
    [11, 0, 32],
    [81, 90, 38],
    [87, 81, 39],
    [22, 27, 33],
    [24, 24, 32],
    [7, 28, 36],
    [4, 4, 33],
    [29, 30, 34],
    [75, 25, 32],
];

/// A variable-length quantity.
fn vlq(out: &mut Vec<u8>, v: u32) {
    let mut started = false;
    for shift in [21, 14, 7, 0] {
        let part = (v >> shift) as u8 & 0x7f;
        if started || part != 0 || shift == 0 {
            out.push(part | if shift == 0 { 0 } else { 0x80 });
            started = true;
        }
    }
}

/// A track chunk from events at absolute times; ties are kept in the order given, ends first.
fn track(mut events: Vec<(u32, u8, Vec<u8>)>) -> Vec<u8> {
    events.sort_by_key(|e| (e.0, e.1));
    let mut body = Vec::new();
    let mut now = 0;
    for (at, _, message) in events {
        vlq(&mut body, at - now);
        body.extend(message);
        now = at;
    }
    body.extend([0, 0xff, 0x2f, 0]);
    let mut out = b"MTrk".to_vec();
    out.extend((body.len() as u32).to_be_bytes());
    out.extend(body);
    out
}

fn name(text: &str) -> (u32, u8, Vec<u8>) {
    let text = &text.as_bytes()[..text.len().min(100)];
    let mut m = vec![0xff, 0x03, text.len() as u8];
    m.extend(text);
    (0, 0, m)
}

fn part(
    label: &str,
    channel: u8,
    program: u8,
    velocity: u8,
    notes: &[Event],
    at: &dyn Fn(u32) -> u32,
) -> Vec<u8> {
    let mut events = vec![name(label), (0, 1, vec![0xc0 | channel, program])];
    for e in notes {
        events.push((
            at(e.start),
            3,
            vec![0x90 | channel, e.midi.min(127), velocity],
        ));
        events.push((
            at(e.start + e.len),
            2,
            vec![0x80 | channel, e.midi.min(127), 0],
        ));
    }
    track(events)
}

/// Notes of two parts on one channel: a key cannot be struck again while it is down, so the earlier note is cut short
/// where the same pitch comes back, and two that start together are one.
fn apart<'a>(notes: impl Iterator<Item = &'a Event>) -> Vec<Event> {
    let mut all: Vec<Event> = notes.copied().collect();
    all.sort_by_key(|e| (e.midi, e.start, std::cmp::Reverse(e.len)));
    all.dedup_by_key(|e| (e.midi, e.start));
    for i in 1..all.len() {
        if all[i - 1].midi == all[i].midi {
            all[i - 1].len = all[i - 1].len.min(all[i].start - all[i - 1].start);
        }
    }
    all.sort_by_key(|e| e.start);
    all
}

fn write(tune: &Tune, score: &Score) -> Vec<u8> {
    let tempo = 60_000_000 / u32::from(tune.bpm.max(1));
    let t = tempo.to_be_bytes();
    let mut tracks = vec![track(vec![
        name(&tune.title),
        (0, 1, vec![0xff, 0x51, 3, t[1], t[2], t[3]]),
        (0, 1, vec![0xff, 0x58, 4, 4, 2, 24, 8]),
    ])];
    let at = |step: u32| (tune.swung(step as f32) * PER_SIXTEENTH as f32).round() as u32;
    let programs = PROGRAMS[usize::from(tune.style) % PROGRAMS.len()];
    tracks.push(part("Melody", 0, programs[0], 100, &score.lead, &at));
    if tune.band {
        tracks.push(part("Chords", 1, programs[1], 62, &score.comp, &at));
        tracks.push(part("Bass", 2, programs[2], 88, &score.bass, &at));
        if !score.pads.is_empty() {
            // program 89: a warm pad
            tracks.push(part("Pad", 3, 89, 48, &score.pads, &at));
        }
        if !score.sparks.is_empty() || !score.shine.is_empty() {
            // program 88: a bright, bell-like voice
            tracks.push(part(
                "Sparkle",
                4,
                88,
                58,
                &apart(score.sparks.iter().chain(&score.shine)),
                &at,
            ));
        }
        if !score.drums.is_empty() {
            let mut events = vec![name("Drums")];
            for &(step, drum) in &score.drums {
                let (note, velocity) = match drum {
                    Drum::Kick => (36, 110),
                    Drum::Snare => (38, 96),
                    Drum::Hat => (42, 64),
                    Drum::Crash => (49, 90),
                };
                events.push((at(step), 3, vec![0x99, note, velocity]));
                events.push((at(step) + PER_SIXTEENTH / 2, 2, vec![0x89, note, 0]));
            }
            tracks.push(track(events));
        }
    }
    let mut out = b"MThd\0\0\0\x06\0\x01".to_vec();
    out.extend((tracks.len() as u16).to_be_bytes());
    out.extend(PER_QUARTER.to_be_bytes());
    out.extend(tracks.concat());
    out
}

/// The piece as a Standard MIDI file, band included when the tune has one.
pub fn smf(tune: &Tune) -> Vec<u8> {
    write(tune, &arrange(tune))
}

/// A short title for the piece, e.g. for a library entry.
pub fn style_name(tune: &Tune) -> &'static str {
    ALL_STYLE_NAMES[usize::from(tune.style) % ALL_STYLE_NAMES.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use crate::song::compose;

    #[test]
    fn no_track_strikes_a_key_that_is_still_down() {
        for style in 0..16 {
            let settings = Settings {
                style,
                form: crate::music::Form::Long,
                ..Default::default()
            };
            for seed in [1, 2026, 31337] {
                let score = arrange(&compose(&settings, seed));
                let both = apart(score.sparks.iter().chain(&score.shine));
                for (i, a) in both.iter().enumerate() {
                    assert!(
                        a.len > 0
                            && both[i + 1..]
                                .iter()
                                .all(|b| b.midi != a.midi || b.start >= a.start + a.len),
                        "style {style} {a:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_style_gives_a_well_formed_file() {
        for style in 0..16 {
            let tune = compose(
                &Settings {
                    style,
                    ..Settings::default()
                },
                7,
            );
            let file = smf(&tune);
            assert_eq!(&file[..4], b"MThd");
            let tracks = u16::from_be_bytes([file[10], file[11]]);
            assert!(tracks >= 4, "style {style}");
            assert_eq!(
                file.windows(4).filter(|w| *w == b"MTrk").count(),
                usize::from(tracks)
            );
            assert_eq!(
                file,
                smf(&compose(
                    &Settings {
                        style,
                        ..Settings::default()
                    },
                    7
                ))
            );
        }
    }

    #[test]
    fn variable_length_quantities() {
        for (v, want) in [
            (0u32, vec![0u8]),
            (127, vec![127]),
            (128, vec![0x81, 0]),
            (480, vec![0x83, 0x60]),
            (0x0fff_ffff, vec![0xff, 0xff, 0xff, 0x7f]),
        ] {
            let mut o = Vec::new();
            vlq(&mut o, v);
            assert_eq!(o, want, "{v}");
        }
    }
}

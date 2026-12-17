// SPDX-License-Identifier: MIT
//! Styles, notes and pieces; and a reader of the `.fmf` files that versions up to 0.3.0 saved.

use crate::arrange::{Chord, KINDS};

/// Sixteenths in a bar.
pub const BAR: usize = 16;
/// Sixteenths in a phrase of eight bars.
pub const PHRASE: usize = 8 * BAR;
/// The lengths a written note can have, in sixteenths.
pub const DURATIONS: [u8; 8] = [1, 2, 3, 4, 6, 8, 12, 16];

pub const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
/// "C#5" for a MIDI number.
pub fn midi_name(midi: u8) -> String {
    format!(
        "{}{}",
        NOTE_NAMES[usize::from(midi % 12)],
        i32::from(midi / 12) - 1
    )
}

/// A note or a rest, placed in time. Times are in sixteenths.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Note {
    pub midi: Option<u8>,
    pub start: f32,
    pub len: f32,
}

/// No swing.
pub const STRAIGHT: u8 = 50;
/// The styles of the network.
pub const ALL_STYLE_NAMES: [&str; 16] = [
    "Chiptune",
    "Blues",
    "Classical",
    "Folk",
    "Game",
    "Phonk",
    "Hip-Hop",
    "Jazz",
    "Synthwave",
    "Techno",
    "Reggae",
    "Bossa",
    "Funk",
    "Lo-fi",
    "Rock",
    "Celtic",
];

/// Bends the position `at` (in sixteenths) so that the middle of each beat falls `share` percent into it.
pub fn swung(at: f32, share: u8) -> f32 {
    if share == STRAIGHT {
        return at;
    }
    let (beat, f) = ((at / 4.0).floor(), (at / 4.0).fract());
    let share = f32::from(share) / 100.0;
    // the two halves of the beat are stretched and squeezed; the opposite share undoes it
    let bent = if share >= 0.5 {
        if f < 0.5 {
            f * share * 2.0
        } else {
            share + (f - 0.5) * (1.0 - share) * 2.0
        }
    } else {
        let long = 1.0 - share;
        if f < long {
            f * 0.5 / long
        } else {
            0.5 + (f - long) * 0.5 / (1.0 - long)
        }
    };
    (beat + bent) * 4.0
}

/// How long a piece is, in what order its sections come (see [`crate::song`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Form {
    /// Eight bars.
    #[default]
    Short,
    /// The phrase, then the phrase again with another end.
    Medium,
    /// Intro, A, A', B, A and a last bar.
    Long,
    /// The long one with a second movement: new themes C, C' and a bridge D before A comes back for good.
    VeryLong,
    /// With a third movement too: E, E', then B and A.
    Epic,
}

pub const FORMS: [Form; 5] = [
    Form::Short,
    Form::Medium,
    Form::Long,
    Form::VeryLong,
    Form::Epic,
];

/// The voice the piece is played with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Timbre {
    /// A toy reed organ.
    #[default]
    Bontempi,
    /// Pulses, stepped triangle and noise, like an old console.
    Chip,
    /// Two-operator frequency modulation.
    Fm,
    /// The sound chip of a console, emulated and fed the registers an export holds.
    Nes,
    GameBoy,
    MasterSystem,
    MegaDrive,
}

pub const TIMBRES: [Timbre; 7] = [
    Timbre::Bontempi,
    Timbre::Chip,
    Timbre::Fm,
    Timbre::Nes,
    Timbre::GameBoy,
    Timbre::MasterSystem,
    Timbre::MegaDrive,
];

impl Form {
    fn word(self) -> &'static str {
        ["short", "medium", "long", "verylong", "epic"][self as usize]
    }
}

impl Timbre {
    fn word(self) -> &'static str {
        [
            "bontempi",
            "chip",
            "fm",
            "nes",
            "gameboy",
            "mastersystem",
            "megadrive",
        ][self as usize]
    }
}

/// A melody ready to be drawn, played and saved.
#[derive(Debug, Clone, PartialEq)]
pub struct Tune {
    pub title: String,
    /// 0 = C ... 11 = B; unknown for a file read back without our comment.
    pub key: Option<u8>,
    pub bpm: u16,
    pub notes: Vec<Note>,
    /// Main style: it chooses the band and the instruments.
    pub style: u8,
    pub form: Form,
    /// Accompanied by bass, chords and drums.
    pub band: bool,
    pub timbre: Timbre,
    /// One chord per bar when the piece was written over them; empty: they are found under the melody.
    pub chords: Vec<Chord>,
    /// Percent of a beat taken by its first half: 50 is straight, 66 a triplet shuffle.
    pub swing: u8,
}

impl Tune {
    /// Length in sixteenths.
    pub fn length(&self) -> f32 {
        self.notes.last().map_or(0.0, |n| n.start + n.len)
    }
    /// Where sixteenth `at` really falls: with swing, the first half of each beat is longer.
    pub fn swung(&self, at: f32) -> f32 {
        swung(at, self.swing)
    }

    /// The sixteenth being heard when the straight clock says `at`.
    pub fn unswung(&self, at: f32) -> f32 {
        swung(at, 100 - self.swing)
    }

    pub fn sixteenth_secs(&self) -> f32 {
        15.0 / f32::from(self.bpm.max(1))
    }
    pub fn seconds(&self) -> f32 {
        self.length() * self.sixteenth_secs()
    }
    /// The note sounding `secs` after the start.
    pub fn note_at(&self, secs: f32) -> Option<usize> {
        let at = self.unswung(secs / self.sixteenth_secs());
        self.notes
            .iter()
            .position(|n| at >= n.start && at < n.start + n.len)
    }
    pub fn sounding(&self) -> usize {
        self.notes.iter().filter(|n| n.midi.is_some()).count()
    }
}

/// Chords as `root:kind` words, the kind as an index into [`KINDS`].
pub fn chords_text(chords: &[Chord]) -> String {
    let words: Vec<String> = chords
        .iter()
        .map(|c| {
            format!(
                "{}:{}",
                c.root,
                KINDS.iter().position(|k| *k == c.kind).unwrap_or(0)
            )
        })
        .collect();
    words.join(" ")
}

pub fn parse_chords(text: &str) -> Option<Vec<Chord>> {
    text.split_whitespace()
        .map(|c| {
            let (root, kind) = c.split_once(':')?;
            Some(Chord {
                root: root.parse::<u8>().ok().filter(|r| *r < 12)?,
                kind: *KINDS.get(kind.parse::<usize>().ok()?)?,
            })
        })
        .collect()
}

pub const MAX_NOTES: usize = 2048;

/// One note of the "Notes" line: `[value][note][#][octave][dots]`.
fn parse_note(word: &str, value: u32, octave: u32) -> Option<(Option<u8>, f32)> {
    let mut chars = word.chars().peekable();
    let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
        let mut n: Option<u32> = None;
        while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
            n = Some(n.unwrap_or(0).saturating_mul(10).saturating_add(d));
            chars.next();
        }
        n
    };
    let value = number(&mut chars).unwrap_or(value);
    if !matches!(value, 1 | 2 | 4 | 8 | 16 | 32 | 64 | 128) {
        return None;
    }
    let letter = chars.next()?.to_ascii_uppercase();
    let mut semitone = match letter {
        'C' => Some(0),
        'D' => Some(2),
        'E' => Some(4),
        'F' => Some(5),
        'G' => Some(7),
        'A' => Some(9),
        'B' => Some(11),
        'P' => None,
        _ => return None,
    };
    if chars
        .next_if_eq(&'#')
        .or_else(|| chars.next_if_eq(&'_'))
        .is_some()
    {
        semitone = semitone.map(|s| s + 1);
    }
    let octave = number(&mut chars).unwrap_or(octave).min(10);
    let mut len = 16.0 / value as f32;
    let mut extra = len;
    for c in chars {
        if c != '.' {
            return None;
        }
        extra /= 2.0;
        len += extra;
    }
    let midi = semitone.map(|s| ((octave + 1) * 12 + s).min(127) as u8);
    Some((midi, len))
}

/// Reads a Flipper Music Format file (as earlier versions saved melodies); `title` is used when the file has no title comment.
pub fn read_fmf(text: &str, title: &str) -> Option<Tune> {
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name))
            .map(str::trim)
    };
    if field("Filetype:") != Some("Flipper Music Format") {
        return None;
    }
    let number =
        |name: &str, default: u32| field(name).and_then(|v| v.parse().ok()).unwrap_or(default);
    let bpm = number("BPM:", 120).clamp(20, 400) as u16;
    let (value, octave) = (number("Duration:", 4), number("Octave:", 5));
    let mut at = 0.0;
    let mut notes = Vec::new();
    for word in field("Notes:")?
        .split(',')
        .map(str::trim)
        .filter(|w| !w.is_empty())
    {
        if notes.len() >= MAX_NOTES {
            return None;
        }
        let (midi, len) = parse_note(word, value, octave)?;
        notes.push(Note {
            midi,
            start: at,
            len,
        });
        at += len;
    }
    if notes.is_empty() {
        return None;
    }
    let title: String = field("# Title:")
        .unwrap_or(title)
        .chars()
        .filter(|c| !c.is_control())
        .take(32)
        .collect();
    let key = field("# Key:")
        .and_then(|k| NOTE_NAMES.iter().position(|n| *n == k))
        .map(|k| k as u8);
    // without our comments: the style is guessed from the title, the rest is plain
    let named = field("# Style:").unwrap_or_else(|| title.split('+').next().unwrap_or(""));
    let style = ALL_STYLE_NAMES
        .iter()
        .position(|n| *n == named)
        .unwrap_or(0) as u8;
    let form = FORMS
        .into_iter()
        .find(|f| field("# Form:") == Some(f.word()))
        .unwrap_or_default();
    // "flipper" is what earlier versions called the first sound: it is the default, like any word not known here
    let timbre = TIMBRES
        .into_iter()
        .find(|t| field("# Sound:") == Some(t.word()))
        .unwrap_or_default();
    let band = field("# Band:") == Some("yes");
    let swing = field("# Swing:")
        .and_then(|v| v.parse().ok())
        .filter(|v| (STRAIGHT..=75).contains(v))
        .unwrap_or(STRAIGHT);
    let chords = field("# Chords:")
        .and_then(parse_chords)
        .filter(|c| c.len() <= MAX_NOTES)
        .unwrap_or_default();
    Some(Tune {
        title,
        key,
        bpm,
        notes,
        style,
        form,
        band,
        timbre,
        chords,
        swing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(list: &[(Option<u8>, u8)]) -> Vec<Note> {
        let mut at = 0.0;
        list.iter()
            .map(|&(midi, len)| {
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

    fn plain(title: &str, notes: Vec<Note>) -> Tune {
        Tune {
            title: title.into(),
            key: Some(0),
            bpm: 150,
            notes,
            style: 1,
            form: Form::Short,
            band: false,
            timbre: Timbre::Bontempi,
            chords: Vec::new(),
            swing: STRAIGHT,
        }
    }

    #[test]
    fn names() {
        assert_eq!(midi_name(73), "C#5");
    }

    #[test]
    fn hand_written_files_are_read_and_bad_ones_refused() {
        let t = read_fmf("Filetype: Flipper Music Format\nVersion: 0\nBPM: 100\nDuration: 8\nOctave: 4\nNotes: C, 4A#5., P, 32g\n", "song")
            .unwrap();
        assert_eq!((t.title.as_str(), t.key, t.bpm), ("song", None, 100));
        let got: Vec<(Option<u8>, f32)> = t.notes.iter().map(|n| (n.midi, n.len)).collect();
        assert_eq!(
            got,
            [
                (Some(60), 2.0),
                (Some(82), 6.0),
                (None, 2.0),
                (Some(67), 0.5)
            ]
        );
        assert_eq!(read_fmf("Filetype: something else\nNotes: C\n", "x"), None);
        for bad in ["", "H5", "3C5", "99999999999C", "C5x"] {
            assert_eq!(
                read_fmf(
                    &format!("Filetype: Flipper Music Format\nNotes: {bad}\n"),
                    "x"
                ),
                None,
                "{bad}"
            );
        }
        let endless = "C,".repeat(MAX_NOTES + 1);
        assert_eq!(
            read_fmf(
                &format!("Filetype: Flipper Music Format\nNotes: {endless}\n"),
                "x"
            ),
            None
        );
    }

    #[test]
    fn swing_delays_the_off_beats_and_can_be_undone() {
        assert_eq!(swung(6.0, 50), 6.0);
        assert!((swung(2.0, 66) - 2.64).abs() < 1e-4);
        assert_eq!(
            (swung(0.0, 66), swung(4.0, 66), swung(64.0, 66)),
            (0.0, 4.0, 64.0)
        );
        for i in 0..80 {
            let at = i as f32 * 0.37;
            assert!((swung(swung(at, 66), 34) - at).abs() < 1e-3, "{at}");
            assert!(swung(at + 0.1, 66) > swung(at, 66));
        }
    }

    #[test]
    fn the_note_at_a_given_time() {
        let t = plain("", notes(&[(Some(72), 4), (None, 4)]));
        assert!((t.sixteenth_secs() - 0.1).abs() < 1e-6 && (t.seconds() - 0.8).abs() < 1e-5);
        assert_eq!(
            (
                t.note_at(0.0),
                t.note_at(0.45),
                t.note_at(0.9),
                t.sounding()
            ),
            (Some(0), Some(1), None, 1)
        );
    }
}

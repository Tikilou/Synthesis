// SPDX-License-Identifier: AGPL-3.0-only
use crate::synthesia_metadata::SongMetadata;
use std::io;
use std::path::{Path, PathBuf};

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

// Human attacks arriving within a short chord window form one group. Score
// attacks instead use their exact projected onset, not the GTK frame time.
const LIVE_CHORD_SECONDS: f64 = 0.035;

#[derive(Clone, Copy, Debug)]
struct CaptionAttack {
    wall: f64,
    score: Option<u64>,
}
impl CaptionAttack {
    fn simultaneous(self, other: Self) -> bool {
        match (self.score, other.score) {
            (Some(a), Some(b)) => a == b,
            _ => (self.wall - other.wall).abs() <= LIVE_CHORD_SECONDS,
        }
    }
    fn later(self, other: Self) -> bool {
        match (self.score, other.score) {
            (Some(a), Some(b)) => f64::from_bits(a) > f64::from_bits(b),
            _ => self.wall > other.wall,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct CaptionVoice {
    attack: CaptionAttack,
    group: u64,
}

/// Display-only state. No rendering, MIDI routing, scoring or sustain side
/// effects. The newest group remains the newest even after it is released.
pub struct NoteCaption {
    epoch: Instant,
    desktop_clock: Option<(u32, f64)>,
    manual: BTreeMap<(bool, u8, u8), CaptionVoice>,
    auto: BTreeMap<(u8, u64), CaptionVoice>,
    anchor: Option<CaptionAttack>,
    group: u64,
    last_position: Option<f64>,
    paused_auto: Option<BTreeSet<u8>>,
}

impl Default for NoteCaption {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            desktop_clock: None,
            manual: BTreeMap::new(),
            auto: BTreeMap::new(),
            anchor: None,
            group: 0,
            last_position: None,
            paused_auto: None,
        }
    }
}

impl NoteCaption {
    fn voice(&mut self, attack: CaptionAttack) -> CaptionVoice {
        let group = match self.anchor {
            Some(anchor) if attack.simultaneous(anchor) => {
                // Once a score onset joins a live chord, preserve exact
                // score-onset discrimination for subsequent score attacks.
                if anchor.score.is_none() && attack.score.is_some() {
                    self.anchor = Some(CaptionAttack {
                        score: attack.score,
                        ..anchor
                    });
                }
                self.group
            }
            Some(anchor) if !attack.later(anchor) => 0,
            _ => {
                self.group = self.group.saturating_add(1);
                self.anchor = Some(attack);
                self.group
            }
        };
        CaptionVoice { attack, group }
    }

    pub fn press(&mut self, midi: bool, source: u8, pitch: u8, age: f64) {
        let now = self.epoch.elapsed().as_secs_f64();
        self.press_at(midi, source, pitch, now - age.max(0.));
    }
    pub fn press_desktop(&mut self, source: u8, pitch: u8, event_ms: Option<u32>) {
        let now = self.epoch.elapsed().as_secs_f64();
        let wall = if let Some(ms) = event_ms.filter(|&ms| ms != 0) {
            // X11 timestamps wrap. Keep their relative timing across queued
            // key presses, but re-anchor after a long suspension or clock jump.
            let estimated = self
                .desktop_clock
                .map(|(previous, wall)| wall + f64::from(ms.wrapping_sub(previous) as i32) / 1000.);
            let wall = estimated
                .filter(|wall| *wall <= now + 0.05 && now - *wall <= 2.)
                .unwrap_or(now);
            self.desktop_clock = Some((ms, wall));
            wall
        } else {
            now
        };
        self.press_at(false, source, pitch, wall);
    }
    fn press_at(&mut self, midi: bool, source: u8, pitch: u8, wall: f64) {
        let key = (midi, source, pitch);
        if self.manual.contains_key(&key) {
            return;
        }
        let voice = self.voice(CaptionAttack { wall, score: None });
        self.manual.insert(key, voice);
    }

    pub fn retain_manual(&mut self, mut held: impl FnMut(bool, u8, u8) -> bool) {
        self.manual
            .retain(|&(midi, source, pitch), _| held(midi, source, pitch));
        self.clear_if_empty();
    }

    fn clear_if_empty(&mut self) {
        if self.manual.is_empty() && self.auto.is_empty() {
            self.anchor = None;
            self.group = 0;
        }
    }

    pub fn reset_auto(&mut self) {
        self.auto.clear();
        self.paused_auto = None;
        self.last_position = None;
        // A seek invalidates score provenance but not physically held keys.
        if self.anchor.is_some_and(|a| a.score.is_some()) {
            if let Some(voice) = self.manual.values().max_by_key(|v| v.group) {
                self.group = voice.group;
                self.anchor = Some(CaptionAttack {
                    score: None,
                    ..voice.attack
                });
                // Group zero is reserved for late, already-old attacks.
                if self.group == 0 {
                    self.group = 1;
                    for voice in self.manual.values_mut() {
                        voice.group = 1;
                    }
                }
            } else {
                self.anchor = None;
                self.group = 0;
            }
        }
        self.clear_if_empty();
    }

    pub fn freeze_auto(&mut self, active: &BTreeSet<(u8, u64)>, position: f64, speed: f64) {
        self.sync_auto(active, position, speed);
        self.paused_auto = Some(active.iter().map(|key| key.0).collect());
    }
    pub fn is_frozen(&self) -> bool {
        self.paused_auto.is_some()
    }
    pub fn sync_auto(&mut self, active: &BTreeSet<(u8, u64)>, position: f64, speed: f64) {
        self.paused_auto = None;
        let now = self.epoch.elapsed().as_secs_f64();
        self.sync_auto_at(active, position, speed, now);
    }
    fn sync_auto_at(&mut self, active: &BTreeSet<(u8, u64)>, position: f64, speed: f64, now: f64) {
        if self
            .last_position
            .is_some_and(|previous| position < previous)
        {
            self.reset_auto();
        }
        self.last_position = Some(position);
        self.auto.retain(|key, _| active.contains(key));
        self.clear_if_empty();
        let mut added: Vec<_> = active
            .iter()
            .copied()
            .filter(|key| !self.auto.contains_key(key))
            .collect();
        added.sort_by(|a, b| f64::from_bits(a.1).total_cmp(&f64::from_bits(b.1)));
        for (pitch, onset) in added {
            let wall = now - (position - f64::from_bits(onset)).max(0.) / speed.max(0.01);
            let voice = self.voice(CaptionAttack {
                wall,
                score: Some(onset),
            });
            self.auto.insert((pitch, onset), voice);
        }
    }

    /// Each pitch appears once. A newly attacked unison takes precedence
    /// over an older voice of the same pitch. Both sets are pitch-sorted.
    /// Render a complete atomic set of sounding pitches. A classification
    /// update must never hide a still-active pitch, even if a frame arrives
    /// before the input/transport event tracker has caught up.
    pub fn segments_for(&self, active: &BTreeSet<u8>) -> (String, String) {
        let frozen;
        let active = if let Some(paused) = &self.paused_auto {
            frozen = active.union(paused).copied().collect::<BTreeSet<_>>();
            &frozen
        } else {
            active
        };
        let mut previous = BTreeSet::new();
        let mut newest = BTreeSet::new();
        for (pitch, voice) in self
            .manual
            .iter()
            .map(|(key, voice)| (key.2, voice))
            .chain(self.auto.iter().map(|(key, voice)| (key.0, voice)))
        {
            if voice.group == self.group {
                newest.insert(pitch);
            } else {
                previous.insert(pitch);
            }
        }
        previous.retain(|pitch| active.contains(pitch) && !newest.contains(pitch));
        newest.retain(|pitch| active.contains(pitch));
        // Missing classifications can occur when the audio position or a
        // reconstructed key snapshot is published before the next GTK tick.
        // They are attacks, not a reason to erase the existing group.
        let unclassified: BTreeSet<_> = active
            .iter()
            .copied()
            .filter(|p| !previous.contains(p) && !newest.contains(p))
            .collect();
        if !unclassified.is_empty() {
            previous.append(&mut newest);
            newest = unclassified;
        }
        let names = |pitches: BTreeSet<u8>| {
            pitches
                .into_iter()
                .map(crate::learning::note_name)
                .collect::<Vec<_>>()
                .join(" + ")
        };
        let previous = names(previous);
        let newest = names(newest);
        let previous = if previous.is_empty() {
            previous
        } else if newest.is_empty() {
            format!("({previous})")
        } else {
            format!("({previous}) + ")
        };
        (previous, newest)
    }
    #[cfg(test)]
    pub fn text(&self) -> String {
        let active = self
            .manual
            .keys()
            .map(|k| k.2)
            .chain(self.auto.keys().map(|k| k.0))
            .collect();
        let (previous, newest) = self.segments_for(&active);
        previous + &newest
    }
}

#[cfg(test)]
mod note_caption_tests {
    use super::*;
    fn active(notes: &[(u8, f64)]) -> BTreeSet<(u8, u64)> {
        notes
            .iter()
            .map(|&(pitch, onset)| (pitch, onset.to_bits()))
            .collect()
    }

    #[test]
    fn note_caption_never_drops_held_pitches_during_snapshot_transition() {
        let mut caption = NoteCaption::default();
        let first = BTreeSet::from([60, 64]);
        let next = BTreeSet::from([60, 64, 67]);
        caption.sync_auto_at(&active(&[(60, 0.), (64, 0.)]), 0.1, 1., 1.);
        assert_eq!(
            caption.segments_for(&first),
            ("".into(), "Do4 + Mi4".into())
        );
        // The rendered transport may be newer than the group tracker.
        for _ in 0..100 {
            assert_eq!(
                caption.segments_for(&next),
                ("(Do4 + Mi4) + ".into(), "Sol4".into())
            );
        }
        caption.sync_auto_at(&active(&[(60, 0.), (64, 0.), (67, 1.)]), 1.1, 1., 2.);
        assert_eq!(
            caption.segments_for(&next),
            ("(Do4 + Mi4) + ".into(), "Sol4".into())
        );
        for _ in 0..100 {
            assert_eq!(
                caption.segments_for(&next),
                ("(Do4 + Mi4) + ".into(), "Sol4".into())
            );
        }
        // A genuinely released pitch must never be retained as a ghost.
        assert_eq!(
            caption.segments_for(&BTreeSet::from([64, 67])),
            ("(Mi4) + ".into(), "Sol4".into())
        );
        assert_eq!(
            caption.segments_for(&BTreeSet::new()),
            ("".into(), "".into())
        );
    }

    #[test]
    fn note_caption_pause_preserves_score_but_not_released_live_keys() {
        let mut caption = NoteCaption::default();
        let notes = active(&[(60, 0.), (64, 0.), (67, 1.)]);
        caption.freeze_auto(&notes, 1.1, 1.);
        assert!(caption.is_frozen());
        let empty = BTreeSet::new();
        assert_eq!(
            caption.segments_for(&empty),
            ("(Do4 + Mi4) + ".into(), "Sol4".into())
        );
        caption.press_at(false, 0, 69, 100.);
        assert_eq!(
            caption.segments_for(&BTreeSet::from([69])),
            ("(Do4 + Mi4 + Sol4) + ".into(), "La4".into())
        );
        caption.retain_manual(|_, _, _| false);
        assert_eq!(
            caption.segments_for(&empty),
            ("(Do4 + Mi4 + Sol4)".into(), "".into())
        );
        caption.reset_auto();
        assert!(!caption.is_frozen());
        assert_eq!(caption.segments_for(&empty), ("".into(), "".into()));
        caption.freeze_auto(&notes, 1.1, 1.);
        caption.sync_auto(&notes, 1.2, 1.);
        assert!(!caption.is_frozen());
        assert_eq!(
            caption.segments_for(&BTreeSet::from([60, 64, 67])),
            ("(Do4 + Mi4) + ".into(), "Sol4".into())
        );
    }

    #[test]
    fn note_caption_manual_chord_and_held_progression() {
        let mut caption = NoteCaption::default();
        caption.press_at(false, 0, 60, 1.);
        caption.press_at(false, 0, 64, 1.02);
        assert_eq!(caption.text(), "Do4 + Mi4");
        caption.press_at(false, 0, 67, 1.2);
        assert_eq!(caption.text(), "(Do4 + Mi4) + Sol4");
        caption.press_at(true, 17, 69, 1.4);
        caption.press_at(true, 17, 71, 1.42);
        assert_eq!(caption.text(), "(Do4 + Mi4 + Sol4) + La4 + Si4");
        caption.retain_manual(|_, _, p| p != 60);
        assert_eq!(caption.text(), "(Mi4 + Sol4) + La4 + Si4");
        caption.retain_manual(|_, _, p| p < 69);
        assert_eq!(caption.text(), "(Mi4 + Sol4)");
        caption.retain_manual(|_, _, _| false);
        assert_eq!(caption.text(), "");
        caption.press_at(false, 0, 60, 2.);
        assert_eq!(caption.text(), "Do4");
    }

    #[test]
    fn note_caption_score_distinguishes_exact_onsets_and_repeated_unisons() {
        let mut caption = NoteCaption::default();
        caption.sync_auto_at(&active(&[(60, 1.), (64, 1.), (67, 1.01)]), 1.02, 1., 5.);
        assert_eq!(caption.text(), "(Do4 + Mi4) + Sol4");
        caption.sync_auto_at(
            &active(&[(60, 1.), (64, 1.), (67, 1.01), (60, 1.1), (69, 1.1)]),
            1.1,
            1.,
            5.08,
        );
        assert_eq!(caption.text(), "(Mi4 + Sol4) + Do4 + La4");
        caption.sync_auto_at(&active(&[(60, 1.), (64, 1.)]), 1.5, 1., 5.48);
        assert_eq!(caption.text(), "(Do4 + Mi4)");
        caption.sync_auto_at(&active(&[(60, 1.), (64, 1.)]), 1.005, 1., 6.);
        assert_eq!(caption.text(), "Do4 + Mi4");
        caption.reset_auto();
        assert_eq!(caption.text(), "");
    }

    #[test]
    fn note_caption_live_and_score_chords_keep_sources_distinct() {
        let mut caption = NoteCaption::default();
        caption.sync_auto_at(&active(&[(60, 1.)]), 1., 1., 10.);
        caption.press_at(true, 17, 64, 10.1);
        caption.press_at(false, 0, 64, 10.11);
        assert_eq!(caption.text(), "(Do4) + Mi4");
        caption.retain_manual(|midi, _, _| midi);
        assert_eq!(caption.text(), "(Do4) + Mi4");
        caption.reset_auto();
        assert_eq!(caption.text(), "Mi4");
    }

    #[test]
    fn note_caption_chord_window_does_not_chain_and_never_truncates() {
        let mut caption = NoteCaption::default();
        caption.press_at(false, 0, 60, 1.);
        caption.press_at(false, 0, 64, 1.02);
        caption.press_at(false, 0, 67, 1.04);
        assert_eq!(caption.text(), "(Do4 + Mi4) + Sol4");
        caption.retain_manual(|_, _, _| false);
        for pitch in 0..128 {
            caption.press_at(true, 17, pitch, 2.);
        }
        assert_eq!(caption.text().split(" + ").count(), 128);
        assert!(!caption.text().contains('\n'));
    }
}

/// Optional pedagogical additions, independent from the native title preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptionAids(pub [bool; 6]);

pub const CAPTION_OPTIONS: [(&str, &str); 6] = [
    ("captionMigration", "Migration des notes"),
    ("captionDuration", "Durée restante"),
    ("captionPulse", "Pulsation à la réattaque"),
    ("captionHands", "Couleurs des mains"),
    ("captionChord", "Nom de l’accord"),
    ("captionNext", "Prochaines notes"),
];

impl Default for CaptionAids {
    fn default() -> Self {
        Self([true; 6])
    }
}
impl CaptionAids {
    pub fn path() -> PathBuf {
        crate::history::History::default_path().with_file_name("caption-aids.tsv")
    }
    fn decode(text: &str) -> Option<Self> {
        let bits = text.strip_prefix("OSCAP1\n")?.strip_suffix('\n')?;
        if bits.len() != 6 {
            return None;
        }
        let mut values = [false; 6];
        for (i, byte) in bits.bytes().enumerate() {
            values[i] = match byte {
                b'0' => false,
                b'1' => true,
                _ => return None,
            };
        }
        Some(Self(values))
    }
    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 32, Self::decode)
    }
    pub fn save_changes(self, path: &Path, previous: Self) -> io::Result<()> {
        crate::persistence::update_value(
            path,
            32,
            Self::decode,
            |stored: &mut Self| {
                for i in 0..6 {
                    crate::persistence::merge_field(&mut stored.0[i], &previous.0[i], &self.0[i])?;
                }
                Ok(())
            },
            |stored| {
                Ok(format!(
                    "OSCAP1\n{}\n",
                    stored
                        .0
                        .iter()
                        .map(|&b| if b { '1' } else { '0' })
                        .collect::<String>()
                ))
            },
        )
        .map(|_| ())
    }
}

/// Exact pitch-class sets only. Never label a dyad as a major/minor chord,
/// and avoid choosing a root for symmetric or otherwise ambiguous sets.
pub fn chord_name(pitches: &BTreeSet<u8>) -> Option<String> {
    let mask = pitches.iter().fold(0u16, |m, p| m | 1 << (p % 12));
    let patterns: &[(&[u8], &str)] = &[
        (&[0, 4, 7], "majeur"),
        (&[0, 3, 7], "mineur"),
        (&[0, 3, 6], "diminué"),
        (&[0, 4, 8], "augmenté"),
        (&[0, 4, 7, 10], "7"),
        (&[0, 4, 7, 11], "maj7"),
        (&[0, 3, 7, 10], "m7"),
        (&[0, 3, 6, 10], "m7♭5"),
        (&[0, 3, 7, 11], "m(maj7)"),
        (&[0, 3, 6, 9], "dim7"),
        (&[0, 2, 7], "sus2"),
        (&[0, 5, 7], "sus4"),
    ];
    let names = [
        "Do", "Do#", "Ré", "Ré#", "Mi", "Fa", "Fa#", "Sol", "Sol#", "La", "La#", "Si",
    ];
    let mut matches = Vec::new();
    for (root, name) in names.iter().enumerate() {
        for &(intervals, suffix) in patterns {
            let expected = intervals
                .iter()
                .fold(0u16, |m, i| m | 1 << ((root + usize::from(*i)) % 12));
            if expected == mask {
                matches.push(format!("{name} {suffix}"));
            }
        }
    }
    (matches.len() == 1).then(|| matches.remove(0))
}

impl NoteCaption {
    /// Frozen score notes are included without implying that audio is sounding.
    pub fn visible_pitches(&self, active: &BTreeSet<u8>) -> BTreeSet<u8> {
        self.paused_auto
            .as_ref()
            .map_or_else(|| active.clone(), |p| active.union(p).copied().collect())
    }
    pub fn score_voice(&self, pitch: u8, onset: f64) -> bool {
        self.auto.contains_key(&(pitch, onset.to_bits()))
    }
    /// A changed attack identity detects a reattack even if the pitch never
    /// disappears between two successive frames (overlapping unisons).
    pub fn attack_identity(&self, pitch: u8) -> Option<(u64, Option<u64>)> {
        self.manual
            .iter()
            .filter_map(|(key, v)| (key.2 == pitch).then_some(v.attack))
            .chain(
                self.auto
                    .iter()
                    .filter_map(|(key, v)| (key.0 == pitch).then_some(v.attack)),
            )
            .max_by(|a, b| a.wall.total_cmp(&b.wall))
            .map(|a| (a.wall.to_bits(), a.score))
    }
}

#[cfg(test)]
mod caption_aids_tests {
    use super::*;
    #[test]
    fn caption_aids_chords_exact_and_inversions() {
        for (notes, expected) in [
            (vec![60, 64, 67], Some("Do majeur")),
            (vec![52, 55, 60, 72], Some("Do majeur")),
            (vec![60, 64], None),
            (vec![57, 60, 64], Some("La mineur")),
            (vec![55, 59, 62, 65], Some("Sol 7")),
            (vec![60, 64, 68], None),
            (vec![60, 62, 67], None),
        ] {
            assert_eq!(
                chord_name(&notes.into_iter().collect()).as_deref(),
                expected
            );
        }
    }
    #[test]
    fn caption_aids_preferences_independent_and_strict() {
        let path =
            std::env::temp_dir().join(format!("osyn-caption-aids-{}.tsv", std::process::id()));
        assert!(!path.exists());
        let initial = CaptionAids::default();
        let mut first = initial;
        first.0[0] = false;
        first.save_changes(&path, initial).unwrap();
        let mut second = initial;
        second.0[4] = false;
        second.save_changes(&path, initial).unwrap();
        assert_eq!(
            CaptionAids::load(&path).0,
            [false, true, true, true, false, true]
        );
        assert!(CaptionAids::decode("OSCAP1\n11111x\n").is_none());
        std::fs::remove_file(path).unwrap();
    }
}

const REDUCED_MOTION_TIME_MS: f64 = 2_200.0;
const CREDIT_LABEL_GAP: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub show_title: bool,
    /// `None` follows the desktop accessibility preference.
    pub reduce_motion: Option<bool>,
}

impl Default for Preferences {
    fn default() -> Self {
        // The original preference registry marks Gameplay.ShowTitle true by default.
        Self {
            show_title: true,
            reduce_motion: None,
        }
    }
}

impl Preferences {
    pub fn default_path() -> PathBuf {
        crate::history::History::default_path().with_file_name("play_title.tsv")
    }

    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 32, Self::decode)
    }
    fn decode(data: &str) -> Option<Self> {
        let mut lines = data.strip_suffix('\n')?.split('\n');
        let header = lines.next()?;
        let show_title = match lines.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        let reduce_motion = match header {
            "OSPT1" => None,
            "OSPT2" => match lines.next()? {
                "system" => None,
                "0" => Some(false),
                "1" => Some(true),
                _ => return None,
            },
            _ => return None,
        };
        lines.next().is_none().then_some(Self {
            show_title,
            reduce_motion,
        })
    }

    pub fn save_changes(&self, path: &Path, previous: &Self) -> io::Result<()> {
        crate::persistence::update_value(
            path,
            32,
            Self::decode,
            |stored: &mut Self| {
                crate::persistence::merge_field(
                    &mut stored.show_title,
                    &previous.show_title,
                    &self.show_title,
                )?;
                crate::persistence::merge_field(
                    &mut stored.reduce_motion,
                    &previous.reduce_motion,
                    &self.reduce_motion,
                )?;
                Ok(())
            },
            |stored| {
                Ok(format!(
                    "OSPT2\n{}\n{}\n",
                    u8::from(stored.show_title),
                    stored
                        .reduce_motion
                        .map_or("system".to_owned(), |v| u8::from(v).to_string())
                ))
            },
        )
        .map(|_| ())
    }

    #[cfg(test)]
    fn save(&self, path: &Path) -> io::Result<()> {
        self.save_changes(path, &Self::load(path))
    }

    pub fn cycle_reduce_motion(&mut self, system_value: bool) {
        self.reduce_motion = match self.reduce_motion {
            None => Some(!system_value),
            Some(value) if value != system_value => Some(system_value),
            Some(_) => None,
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    LeftToRight,
    RightToLeft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Motion {
    pub entrance_start_ms: u32,
    pub entrance_end_ms: u32,
    pub exit_start_ms: u32,
    pub exit_end_ms: u32,
    pub direction: Direction,
}

pub fn exit_delay_ms(has_subtitle: bool, has_credits: bool) -> u32 {
    u32::from(!has_subtitle) * 300 + u32::from(!has_credits) * 400
}

pub fn opacity_at(time_ms: f64, has_subtitle: bool, has_credits: bool) -> u8 {
    let time = if time_ms.is_finite() {
        time_ms.max(0.)
    } else {
        0.
    };
    let delay = f64::from(exit_delay_ms(has_subtitle, has_credits));
    let times = [50., 400., 4_200. - delay, 4_500. - delay];
    let values = [0., 255., 255., 0.];
    if time < times[0] || time >= times[3] {
        return 0;
    }
    let segment = if time < times[1] {
        0
    } else if time < times[2] {
        1
    } else {
        2
    };
    let progress = (time - times[segment]) / (times[segment + 1] - times[segment]);
    let eased = match segment {
        0 => progress,
        1 => progress,
        // Source interpolation modes are ease-out cubic blended with linear.
        _ => {
            let ease_out = (progress - 1.).powi(3) + 1.;
            (1. - progress) * ease_out + progress * progress
        }
    };
    (values[segment] + (values[segment + 1] - values[segment]) * eased).clamp(0., 255.) as u8
}

pub fn motion_for_main(has_subtitle: bool, has_credits: bool) -> Motion {
    let delay = exit_delay_ms(has_subtitle, has_credits);
    Motion {
        entrance_start_ms: 100,
        entrance_end_ms: 500,
        exit_start_ms: 3_400 - delay,
        exit_end_ms: 3_900 - delay,
        direction: Direction::LeftToRight,
    }
}

pub fn motion_for_subtitle(has_subtitle: bool, has_credits: bool) -> Option<Motion> {
    has_subtitle.then(|| {
        let delay = exit_delay_ms(has_subtitle, has_credits);
        Motion {
            entrance_start_ms: 200,
            entrance_end_ms: 600,
            exit_start_ms: 3_500 - delay,
            exit_end_ms: 4_000 - delay,
            direction: Direction::RightToLeft,
        }
    })
}

pub fn motion_for_group(has_subtitle: bool, has_credits: bool) -> Motion {
    let delay = exit_delay_ms(has_subtitle, has_credits);
    Motion {
        entrance_start_ms: 400,
        entrance_end_ms: 900,
        exit_start_ms: 3_600 - delay,
        exit_end_ms: 4_100 - delay,
        direction: Direction::LeftToRight,
    }
}

pub fn horizontal_center(
    time_ms: f64,
    screen_width: f64,
    text_width: f64,
    motion: Motion,
    reduce_motion: bool,
) -> f64 {
    let time = if reduce_motion {
        REDUCED_MOTION_TIME_MS
    } else if time_ms.is_finite() {
        time_ms.max(0.)
    } else {
        0.
    };
    let width = screen_width.max(0.);
    let text_width = text_width.max(0.);
    let left = -100. - text_width / 2.;
    let right = width + 100. + text_width / 2.;
    let center = width / 2.;
    let (start, end) = match motion.direction {
        Direction::LeftToRight => (left, right),
        Direction::RightToLeft => (right, left),
    };
    if time < f64::from(motion.entrance_end_ms) {
        let progress = (time - f64::from(motion.entrance_start_ms))
            / f64::from(motion.entrance_end_ms - motion.entrance_start_ms);
        lerp(start, center, progress)
    } else if time < f64::from(motion.exit_start_ms) {
        center
    } else {
        let progress = (time - f64::from(motion.exit_start_ms))
            / f64::from(motion.exit_end_ms - motion.exit_start_ms);
        lerp(center, end, progress)
    }
}

fn lerp(from: f64, to: f64, progress: f64) -> f64 {
    from + (to - from) * progress.clamp(0., 1.)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CreditPosition {
    pub label_x: f64,
    pub value_x: f64,
}

#[allow(clippy::too_many_arguments)] // Explicit geometry and source timing inputs.
pub fn credit_position(
    time_ms: f64,
    screen_width: f64,
    label_width: f64,
    value_width: f64,
    index: usize,
    count: usize,
    has_subtitle: bool,
    reduce_motion: bool,
) -> Option<CreditPosition> {
    if !(1..=3).contains(&count) || index >= count {
        return None;
    }

    let width = screen_width.max(0.);
    let label_width = label_width.max(0.);
    let value_width = value_width.max(0.);
    let delay = if has_subtitle { 0. } else { 300. };
    let (start_ms, enter_end_ms, exit_start_ms, exit_end_ms, from, center, to, align) =
        if count == 1 {
            (
                700. - delay,
                1_200. - delay,
                3_700. - delay,
                4_200. - delay,
                width * 1.5 + 100.,
                width * 0.5,
                width * -1.5,
                CreditAlign::Center,
            )
        } else {
            match index {
                0 => (
                    600. - delay,
                    1_100. - delay,
                    3_700. - delay,
                    4_150. - delay,
                    width + 100.,
                    25.,
                    width * -2.,
                    CreditAlign::Left,
                ),
                1 => (
                    700. - delay,
                    1_200. - delay,
                    3_700. - delay,
                    4_200. - delay,
                    width * 1.5 + 100.,
                    width * 0.5,
                    width * -1.5,
                    CreditAlign::Center,
                ),
                2 => (
                    800. - delay,
                    1_300. - delay,
                    3_750. - delay,
                    4_250. - delay,
                    width * 2. + 100.,
                    width - 25.,
                    -100.,
                    CreditAlign::Right,
                ),
                _ => unreachable!("index was checked against the supported credit count"),
            }
        };

    let time = if reduce_motion {
        REDUCED_MOTION_TIME_MS
    } else if time_ms.is_finite() {
        time_ms.max(0.)
    } else {
        0.
    };
    let anchor = if time < enter_end_ms {
        lerp(from, center, (time - start_ms) / (enter_end_ms - start_ms))
    } else if time < exit_start_ms {
        center
    } else {
        lerp(
            center,
            to,
            (time - exit_start_ms) / (exit_end_ms - exit_start_ms),
        )
    };
    let (label_x, value_x) = match align {
        CreditAlign::Left => (anchor, anchor + label_width + CREDIT_LABEL_GAP),
        CreditAlign::Center => {
            let label_x = anchor - (label_width + CREDIT_LABEL_GAP + value_width) * 0.5;
            (label_x, label_x + label_width + CREDIT_LABEL_GAP)
        }
        CreditAlign::Right => {
            let value_x = anchor - value_width;
            (value_x - CREDIT_LABEL_GAP - label_width, value_x)
        }
    };
    Some(CreditPosition { label_x, value_x })
}

#[derive(Clone, Copy)]
enum CreditAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Credit {
    pub label: &'static str,
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Content {
    pub main: String,
    pub subtitle: String,
    pub group: String,
    pub credits: Vec<Credit>,
}

impl Content {
    pub fn from_song(song_name: &str, metadata: Option<&SongMetadata>) -> Self {
        let main = metadata
            .map(|metadata| metadata.title.trim())
            .filter(|title| !title.is_empty())
            .unwrap_or(song_name)
            .to_owned();
        let Some(metadata) = metadata else {
            return Self {
                main,
                ..Self::default()
            };
        };

        let group = metadata
            .groups
            .iter()
            .flat_map(|path| path.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(", ");

        let mut credits = Vec::with_capacity(4);
        for (label, value) in [
            ("songMadeFamousBy", &metadata.famous_by),
            ("songComposer", &metadata.composer),
            ("songArranger", &metadata.arranger),
            ("songCopyright", &metadata.copyright),
        ] {
            let value = value.trim();
            if !value.is_empty() {
                credits.push(Credit {
                    label,
                    value: value.to_owned(),
                });
            }
        }

        Self {
            main,
            subtitle: metadata.subtitle.trim().to_owned(),
            group,
            credits,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn titlebar_uses_metadata_title_and_original_credit_order() {
        let metadata = SongMetadata {
            title: "  Moonlight Sonata  ".into(),
            subtitle: "  Piano arrangement  ".into(),
            famous_by: " Performer ".into(),
            composer: " Beethoven ".into(),
            arranger: " Editor ".into(),
            copyright: " Publisher ".into(),
            license: "unused license".into(),
            tags: "unused tags".into(),
            groups: vec![
                vec!["Lessons".into(), "Scales".into()],
                vec!["Favorites".into()],
            ],
            ..SongMetadata::default()
        };

        let content = Content::from_song("moonlight.mid", Some(&metadata));
        assert_eq!(content.main, "Moonlight Sonata");
        assert_eq!(content.subtitle, "Piano arrangement");
        assert_eq!(content.group, "Lessons, Scales, Favorites");
        assert_eq!(
            content.credits,
            [
                Credit {
                    label: "songMadeFamousBy",
                    value: "Performer".into()
                },
                Credit {
                    label: "songComposer",
                    value: "Beethoven".into()
                },
                Credit {
                    label: "songArranger",
                    value: "Editor".into()
                },
                Credit {
                    label: "songCopyright",
                    value: "Publisher".into()
                },
            ]
        );
    }

    #[test]
    fn titlebar_falls_back_to_filename_and_omits_empty_fields() {
        let metadata = SongMetadata {
            title: " \t ".into(),
            subtitle: "  ".into(),
            composer: "Composer".into(),
            copyright: "\n".into(),
            ..SongMetadata::default()
        };

        let content = Content::from_song("piece.mid", Some(&metadata));
        assert_eq!(content.main, "piece.mid");
        assert!(content.subtitle.is_empty());
        assert_eq!(content.credits.len(), 1);
        assert_eq!(content.credits[0].label, "songComposer");
    }

    #[test]
    fn show_title_preference_defaults_on_and_persists_both_states() {
        let path =
            std::env::temp_dir().join(format!("osynth-title-pref-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        assert_eq!(Preferences::load(&path), Preferences::default());
        Preferences {
            show_title: false,
            ..Preferences::default()
        }
        .save(&path)
        .unwrap();
        assert_eq!(
            Preferences::load(&path),
            Preferences {
                show_title: false,
                ..Preferences::default()
            }
        );
        Preferences::default().save(&path).unwrap();
        assert_eq!(Preferences::load(&path), Preferences::default());
        fs::write(&path, "OSPT1\n0\n").unwrap();
        assert_eq!(
            Preferences::load(&path),
            Preferences {
                show_title: false,
                reduce_motion: None
            }
        );
        let mut migrated = Preferences::load(&path);
        migrated.reduce_motion = Some(true);
        migrated.save(&path).unwrap();
        assert_eq!(
            Preferences::load(&path),
            Preferences {
                show_title: false,
                reduce_motion: Some(true)
            }
        );
        let mut cycle = Preferences::default();
        cycle.cycle_reduce_motion(true);
        assert_eq!(cycle.reduce_motion, Some(false));
        cycle.cycle_reduce_motion(true);
        assert_eq!(cycle.reduce_motion, Some(true));
        cycle.cycle_reduce_motion(true);
        assert_eq!(cycle.reduce_motion, None);
        fs::write(&path, "OSPT2\nmalformed\n").unwrap();
        assert_eq!(Preferences::load(&path), Preferences::default());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn main_title_uses_source_keyframe_windows_and_exit_delays() {
        let motion = motion_for_main(true, true);
        assert_eq!(motion.entrance_start_ms, 100);
        assert_eq!(motion.entrance_end_ms, 500);
        assert_eq!(motion.exit_start_ms, 3_400);
        assert_eq!(motion.exit_end_ms, 3_900);
        assert_eq!(exit_delay_ms(false, true), 300);
        assert_eq!(exit_delay_ms(true, false), 400);
        assert_eq!(exit_delay_ms(false, false), 700);
    }

    #[test]
    fn source_alpha_fades_in_holds_and_uses_delayed_eased_exit() {
        assert_eq!(opacity_at(0., true, true), 0);
        assert_eq!(opacity_at(50., true, true), 0);
        assert_eq!(opacity_at(225., true, true), 127);
        assert_eq!(opacity_at(400., true, true), 255);
        assert_eq!(opacity_at(2_200., true, true), 255);
        assert_eq!(opacity_at(4_200., true, true), 255);
        assert_eq!(opacity_at(4_350., true, true), 79);
        assert_eq!(opacity_at(4_500., true, true), 0);
        assert_eq!(opacity_at(4_200., false, true), 0);
        assert_eq!(opacity_at(f64::NAN, true, true), 0);
    }

    #[test]
    fn title_motion_enters_holds_and_exits_in_the_source_directions() {
        let main = motion_for_main(true, true);
        let center = 512.;
        assert_eq!(horizontal_center(100., 1024., 200., main, false), -200.);
        assert_eq!(horizontal_center(300., 1024., 200., main, false), 156.);
        assert_eq!(horizontal_center(500., 1024., 200., main, false), center);
        assert_eq!(horizontal_center(2_200., 1024., 200., main, false), center);
        assert_eq!(horizontal_center(3_400., 1024., 200., main, false), center);
        assert_eq!(horizontal_center(3_900., 1024., 200., main, false), 1_224.);

        let subtitle = motion_for_subtitle(true, true).unwrap();
        assert_eq!(subtitle.direction, Direction::RightToLeft);
        assert_eq!(
            horizontal_center(200., 1024., 200., subtitle, false),
            1_224.
        );
        assert_eq!(
            horizontal_center(600., 1024., 200., subtitle, false),
            center
        );
        assert_eq!(
            horizontal_center(4_000., 1024., 200., subtitle, false),
            -200.
        );
    }

    #[test]
    fn group_uses_original_source_windows_and_subtitle_delay() {
        let motion = motion_for_group(true, true);
        assert_eq!(motion.entrance_start_ms, 400);
        assert_eq!(motion.entrance_end_ms, 900);
        assert_eq!(motion.exit_start_ms, 3_600);
        assert_eq!(motion.exit_end_ms, 4_100);
        let delayed = motion_for_group(false, true);
        assert_eq!(delayed.exit_start_ms, 3_300);
        assert_eq!(delayed.exit_end_ms, 3_800);
        assert_eq!(horizontal_center(650., 1024., 160., motion, false), 166.);
    }

    #[test]
    fn reduce_motion_freezes_title_paths_at_the_source_sample_time() {
        let motion = motion_for_main(true, true);
        assert_eq!(horizontal_center(0., 1024., 200., motion, true), 512.);
        assert_eq!(horizontal_center(4_500., 1024., 200., motion, true), 512.);
    }

    #[test]
    fn single_credit_enters_and_exits_through_the_center() {
        let at_center = credit_position(1_200., 1024., 80., 120., 0, 1, true, false).unwrap();
        assert_eq!(at_center.label_x, 407.);
        assert_eq!(at_center.value_x, 497.);
        let before = credit_position(700., 1024., 80., 120., 0, 1, true, false).unwrap();
        assert_eq!(before.label_x, 1_531.);
        let exited = credit_position(4_200., 1024., 80., 120., 0, 1, true, false).unwrap();
        assert_eq!(exited.label_x, -1_641.);
    }

    #[test]
    fn multiple_credits_use_left_center_and_right_source_paths() {
        let left = credit_position(1_100., 1024., 80., 120., 0, 3, true, false).unwrap();
        let center = credit_position(1_200., 1024., 80., 120., 1, 3, true, false).unwrap();
        let right = credit_position(1_300., 1024., 80., 120., 2, 3, true, false).unwrap();
        assert_eq!(
            left,
            CreditPosition {
                label_x: 25.,
                value_x: 115.
            }
        );
        assert_eq!(
            center,
            CreditPosition {
                label_x: 407.,
                value_x: 497.
            }
        );
        assert_eq!(
            right,
            CreditPosition {
                label_x: 789.,
                value_x: 879.
            }
        );
        assert_eq!(
            credit_position(0., 1024., 10., 10., 3, 4, true, false),
            None
        );
        assert_eq!(
            credit_position(0., 1024., 10., 10., 0, 4, true, false),
            None
        );
    }

    #[test]
    fn credit_animation_accounts_for_missing_subtitle_and_reduce_motion() {
        let delayed = credit_position(800., 1024., 80., 120., 0, 2, false, false).unwrap();
        assert_eq!(delayed.label_x, 25.);
        let reduced = credit_position(0., 1024., 80., 120., 0, 3, true, true).unwrap();
        assert_eq!(
            reduced,
            CreditPosition {
                label_x: 25.,
                value_x: 115.
            }
        );
        let invalid_time = credit_position(f64::NAN, 1024., 80., 120., 0, 2, true, false).unwrap();
        assert_eq!(invalid_time.label_x, 1124.);
    }
}

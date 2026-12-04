// SPDX-License-Identifier: AGPL-3.0-only
use crate::{hand_history, history, parts, rhythm_history};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    PerHand,
    PerHandDuration,
    LegacyMelodyV1,
    LegacyMelody,
    LegacyRhythm,
}
impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::PerHand => "OHAND1",
            Self::PerHandDuration => "OHAND2",
            Self::LegacyMelodyV1 => "OSCORE1",
            Self::LegacyMelody => "OSCORE2",
            Self::LegacyRhythm => "ORHYTHM1",
        }
    }
    pub fn expected_unit(self) -> &'static str {
        match self {
            Self::PerHand | Self::PerHandDuration => "notes ou attaques",
            Self::LegacyMelodyV1 | Self::LegacyMelody => "étapes musicales",
            Self::LegacyRhythm => "attaques musicales",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoldSummary {
    pub correct: u32,
    pub errors: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub profile: String,
    pub song: String,
    pub track: u16,
    pub hand: parts::Hand,
    pub mode: hand_history::Mode,
    pub source: Source,
    pub correct: u32,
    pub errors: u32,
    /// Expected notes/steps according to the original score ledger.
    /// In legacy Melody this counts *steps*, not necessarily notes.
    pub expected: u32,
    pub completed: bool,
    pub timestamp: u64,
    /// Separate duration assessment from OSCORE2 or OHAND2, present only
    /// when at least one duration is graded. Never distorts note accuracy.
    pub holds: Option<HoldSummary>,
}
impl Attempt {
    pub fn accuracy(&self) -> Option<f64> {
        let observed = u64::from(self.correct) + u64::from(self.errors);
        (observed > 0).then(|| f64::from(self.correct) / observed as f64)
    }
    pub fn observed(&self) -> u64 {
        u64::from(self.correct) + u64::from(self.errors)
    }
}
pub fn for_song(
    profile: &str,
    song: &str,
    hands: &hand_history::History,
    melody: &history::History,
    rhythm: &rhythm_history::History,
) -> Vec<Attempt> {
    let mut attempts = Vec::new();
    attempts.extend(hands.for_song(profile, song).into_iter().map(|e| {
        Attempt {
            profile: e.profile.clone(),
            song: e.song.clone(),
            track: e.track,
            hand: e.hand,
            mode: e.mode,
            source: if e.holds.is_some() {
                Source::PerHandDuration
            } else {
                Source::PerHand
            },
            holds: e
                .holds
                .map(|(correct, errors)| HoldSummary { correct, errors }),
            correct: e.good,
            errors: e.errors,
            expected: e.total,
            completed: e.completed,
            timestamp: e.at_unix,
        }
    }));
    attempts.extend(melody.for_song(profile, song).into_iter().map(|e| Attempt {
        profile: e.profile.clone(),
        song: e.song.clone(),
        track: e.track,
        hand: parts::Hand::Both,
        mode: hand_history::Mode::Melody,
        source: if e.version == history::Version::V1 {
            Source::LegacyMelodyV1
        } else {
            Source::LegacyMelody
        },
        holds: (e.hold_correct > 0 || e.hold_errors > 0).then_some(HoldSummary {
            correct: e.hold_correct,
            errors: e.hold_errors,
        }),
        correct: e.good,
        errors: e.errors,
        expected: e.steps_total,
        completed: e.completed,
        timestamp: e.at_unix,
    }));
    attempts.extend(rhythm.for_song(profile, song).into_iter().map(|e| Attempt {
        profile: e.profile.clone(),
        song: e.song.clone(),
        track: e.track,
        hand: parts::Hand::Both,
        mode: hand_history::Mode::Rhythm,
        source: Source::LegacyRhythm,
        holds: None,
        correct: e.stats.hits(),
        errors: e.stats.wrong.saturating_add(e.stats.missed),
        expected: e.stats.total(),
        completed: e.completed,
        timestamp: e.timestamp,
    }));
    // Stable sort preserves within-ledger append order at equal times.
    // Across ledgers, ties follow the explicit concatenation order above,
    // not an invented global chronology.
    attempts.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
    attempts
}

/// A single lesson selection. `for_song` is already sorted most-recent-first.
/// Never combine the score of one track with a different track, mode or hand.
pub fn selected(
    rows: &[Attempt],
    track: u16,
    hand: parts::Hand,
    mode: hand_history::Mode,
) -> impl Iterator<Item = &Attempt> {
    rows.iter()
        .filter(move |row| row.track == track && row.hand == hand && row.mode == mode)
}
pub fn best_completed<'a>(rows: impl Iterator<Item = &'a Attempt>) -> Option<&'a Attempt> {
    rows.filter(|row| row.completed)
        .filter(|row| row.accuracy().is_some())
        .max_by(|a, b| {
            a.accuracy()
                .unwrap()
                .total_cmp(&b.accuracy().unwrap())
                .then_with(|| a.correct.cmp(&b.correct))
                .then_with(|| a.timestamp.cmp(&b.timestamp))
        })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn legacy_score_provenance_survives_equal_timestamps_and_zero_duration_counts() {
        let root =
            std::env::temp_dir().join(format!("osyn-score-provenance-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("scores.tsv");
        let original = "OSCORE1\t41\t736f6e67\t1\t4\t1\t2\t2\t1\t123\nOSCORE2\t41\t736f6e67\t1\t4\t1\t2\t2\t1\t123\t0\t0\n";
        fs::write(&path, original).unwrap();
        let rows = for_song(
            "A",
            "song",
            &hand_history::History::open(root.join("hands.tsv")),
            &history::History::open(path.clone()),
            &rhythm_history::History::open(root.join("rhythm.tsv")),
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].source, Source::LegacyMelodyV1);
        assert_eq!(rows[1].source, Source::LegacyMelody);
        assert!(rows.iter().all(|r| r.holds.is_none()));
        let csv = crate::benchmark::csv(&rows);
        assert!(csv.find("OSCORE1").unwrap() < csv.find("OSCORE2").unwrap());
        assert_eq!(fs::read_to_string(path).unwrap(), original);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn per_hand_melody_durations_survive_reopen_and_reach_csv_and_progress() {
        let root = std::env::temp_dir().join(format!(
            "osyn-hand-duration-ledger-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("hands.tsv");
        let mut hands = hand_history::History::open(path.clone());
        let mut entry = hand_history::Entry {
            profile: "A".into(),
            song: "piece".into(),
            track: 1,
            hand: parts::Hand::Left,
            mode: hand_history::Mode::Melody,
            good: 3,
            errors: 1,
            total: 4,
            completed: false,
            at_unix: 11,
            holds: Some((2, 1)),
        };
        hands.save(entry.clone()).unwrap();
        entry.holds = None;
        entry.at_unix = 12;
        hands.save(entry).unwrap();
        let reopened = hand_history::History::open(path);
        let melody = history::History::open(root.join("legacy.tsv"));
        let rhythm = rhythm_history::History::open(root.join("rhythm.tsv"));
        let attempts = for_song("A", "piece", &reopened, &melody, &rhythm);
        assert_eq!(attempts.len(), 2);
        let v2 = attempts
            .iter()
            .find(|a| a.source == Source::PerHandDuration)
            .unwrap();
        assert_eq!(
            v2.holds,
            Some(HoldSummary {
                correct: 2,
                errors: 1
            })
        );
        assert_eq!(v2.accuracy(), Some(0.75));
        assert_eq!(v2.source.label(), "OHAND2");
        let csv = crate::benchmark::csv(&attempts);
        assert!(csv.contains("OHAND2"));
        assert!(csv.contains(",2,1\n"));
        let v1 = attempts
            .iter()
            .find(|a| a.source == Source::PerHand)
            .unwrap();
        assert!(v1.holds.is_none());
        let selection = selected(&attempts, 1, parts::Hand::Left, hand_history::Mode::Melody);
        assert_eq!(selection.count(), 2);
        let progress = crate::progress_breakdown::collect(
            "A",
            "piece",
            1,
            parts::Hand::Left,
            hand_history::Mode::Melody,
            &reopened,
            &melody,
            &rhythm,
        );
        assert_eq!(progress.records.len(), 2);
        assert_eq!(
            progress.records[1].holds,
            Some(HoldSummary {
                correct: 2,
                errors: 1
            })
        );
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn all_sources_are_included_without_cross_profile_or_mode_leaks() {
        let root =
            std::env::temp_dir().join(format!("osyn-unified-{}-{}", std::process::id(), line!()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let mut hands = hand_history::History::open(root.join("hand.tsv"));
        for (profile, track) in [("A", 1), ("Other", 1), ("A", 2)] {
            hands
                .save(hand_history::Entry {
                    profile: profile.into(),
                    song: "song".into(),
                    track,
                    hand: parts::Hand::Right,
                    mode: hand_history::Mode::Recital,
                    good: 4,
                    errors: 1,
                    total: 5,
                    completed: true,
                    at_unix: 3,
                    holds: None,
                })
                .unwrap();
        }
        let mut melody = history::History::open(root.join("scores.tsv"));
        melody
            .save(history::ResultEntry {
                version: history::Version::V2,
                profile: "A".into(),
                song: "song".into(),
                track: 1,
                good: 6,
                errors: 1,
                steps_done: 2,
                steps_total: 2,
                completed: true,
                at_unix: 6,
                hold_correct: 2,
                hold_errors: 1,
            })
            .unwrap();
        let mut rhythm = rhythm_history::History::open(root.join("rhythm.tsv"));
        rhythm
            .save(rhythm_history::Entry {
                profile: "A".into(),
                song: "song".into(),
                track: 1,
                stats: crate::rhythm::Stats {
                    on_time: 2,
                    early: 1,
                    late: 1,
                    missed: 1,
                    wrong: 1,
                },
                completed: true,
                timestamp: 0,
            })
            .unwrap();
        let rows = for_song("A", "song", &hands, &melody, &rhythm);
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows.iter().filter(|v| v.source == Source::PerHand).count(),
            2
        );
        let old = rows
            .iter()
            .find(|v| v.source == Source::LegacyMelody)
            .unwrap();
        assert_eq!(old.correct, 6);
        assert_eq!(old.expected, 2); // Steps are not identical to the six correct notes.
        assert_eq!(old.observed(), 7);
        assert_eq!(
            old.holds,
            Some(HoldSummary {
                correct: 2,
                errors: 1
            })
        );
        assert!((old.accuracy().unwrap() - 6. / 7.).abs() < 0.0001);
        let rhythmic = rows
            .iter()
            .find(|v| v.source == Source::LegacyRhythm)
            .unwrap();
        assert_eq!(rhythmic.correct, 4);
        assert_eq!(rhythmic.errors, 2);
        assert_eq!(rhythmic.expected, 5);
        assert_eq!(rhythmic.holds, None);
        assert_eq!(rows[0].mode, hand_history::Mode::Rhythm); // Newly recorded rhythm event.
        assert!(for_song("Other", "song", &hands, &melody, &rhythm).len() == 1);
        assert!(for_song("A", "other", &hands, &melody, &rhythm).is_empty());
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn lesson_record_is_isolated_by_track_hand_and_mode_across_all_sources() {
        let example = Attempt {
            profile: "A".into(),
            song: "piece".into(),
            track: 2,
            hand: parts::Hand::Both,
            mode: hand_history::Mode::Melody,
            source: Source::LegacyMelody,
            correct: 9,
            errors: 1,
            expected: 5,
            completed: true,
            timestamp: 100,
            holds: None,
        };
        let mut other_track = example.clone();
        other_track.track = 3;
        other_track.correct = 10;
        other_track.errors = 0;
        other_track.timestamp = 110;
        let mut other_mode = example.clone();
        other_mode.mode = hand_history::Mode::Rhythm;
        other_mode.timestamp = 120;
        let mut other_hand = example.clone();
        other_hand.hand = parts::Hand::Left;
        other_hand.timestamp = 130;
        let mut interrupted = example.clone();
        interrupted.completed = false;
        interrupted.correct = 100;
        interrupted.errors = 0;
        interrupted.timestamp = 140;
        let mut unevaluated = example.clone();
        unevaluated.correct = 0;
        unevaluated.errors = 0;
        unevaluated.timestamp = 150;
        let rows = vec![
            unevaluated,
            interrupted,
            other_hand,
            other_mode,
            other_track,
            example,
        ];
        let sel = || selected(&rows, 2, parts::Hand::Both, hand_history::Mode::Melody);
        assert_eq!(
            sel().map(|v| v.timestamp).collect::<Vec<_>>(),
            vec![150, 140, 100]
        );
        assert_eq!(best_completed(sel()).unwrap().correct, 9);
        assert_eq!(
            best_completed(selected(
                &rows,
                3,
                parts::Hand::Both,
                hand_history::Mode::Melody
            ))
            .unwrap()
            .correct,
            10
        );
        assert!(
            selected(&rows, 1, parts::Hand::Both, hand_history::Mode::Melody)
                .next()
                .is_none()
        );
        assert!(
            selected(&rows, 2, parts::Hand::Right, hand_history::Mode::Melody)
                .next()
                .is_none()
        );
    }
    #[test]
    fn empty_attempt_accuracy_is_not_mistaken_for_zero_percent() {
        let row = Attempt {
            profile: "".into(),
            song: "".into(),
            track: 0,
            hand: parts::Hand::Both,
            mode: hand_history::Mode::Melody,
            source: Source::PerHand,
            correct: 0,
            errors: 0,
            expected: 0,
            completed: false,
            timestamp: 0,
            holds: None,
        };
        assert_eq!(row.accuracy(), None);
    }
}

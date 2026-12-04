// SPDX-License-Identifier: AGPL-3.0-only
//! Exercise preparation and progress details computed from Synthesis ledgers.
use crate::{hand_history, history, parts, rhythm_history};
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Tab {
    #[default]
    Instructions,
    Scores,
    Progress,
}
impl Tab {
    pub const ALL: [Self; 3] = [Self::Instructions, Self::Scores, Self::Progress];
    pub fn title(self) -> &'static str {
        match self {
            Self::Instructions => "Instructions",
            Self::Scores => "Résultats",
            Self::Progress => "Progression",
        }
    }
    pub fn from_click(x: f64, y: f64, details_top: f64) -> Option<Self> {
        if !(0. ..180.).contains(&x) {
            return None;
        }
        let n = ((y - details_top) / 58.).floor() as isize;
        (0..3).contains(&n).then(|| Self::ALL[n as usize])
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub correct: u32,
    pub errors: u32,
    pub total: u32,
    pub completed: bool,
    pub timestamp: u64,
    pub track: u16,
    pub source: crate::score_ledger::Source,
    pub holds: Option<crate::score_ledger::HoldSummary>,
}
impl Record {
    pub fn accuracy(&self) -> Option<f64> {
        let sum = u64::from(self.correct) + u64::from(self.errors);
        (sum > 0).then(|| self.correct as f64 / sum as f64)
    }
}
#[derive(Clone, Debug, Default)]
pub struct Breakdown {
    pub records: Vec<Record>,
}
impl Breakdown {
    pub fn recent_three(&self) -> impl Iterator<Item = &Record> {
        self.records.iter().take(3)
    }
    pub fn best_complete(&self) -> Option<&Record> {
        self.records
            .iter()
            .filter(|e| e.completed)
            .filter_map(|e| e.accuracy().map(|value| (value, e)))
            .max_by(|(aa, a), (bb, b)| {
                aa.total_cmp(bb)
                    .then_with(|| a.correct.cmp(&b.correct))
                    .then_with(|| a.timestamp.cmp(&b.timestamp))
            })
            .map(|(_, e)| e)
    }
    pub fn graded_count_of_three(&self) -> usize {
        self.recent_three()
            .filter(|record| record.accuracy().is_some())
            .count()
    }
    pub fn mean_accuracy_of_three(&self) -> Option<f64> {
        let values = self
            .recent_three()
            .filter_map(Record::accuracy)
            .collect::<Vec<_>>();
        (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
    }
}
#[allow(clippy::too_many_arguments)] // Explicit independent historical sources.
pub fn collect(
    profile: &str,
    song: &str,
    track: u16,
    hand: parts::Hand,
    mode: hand_history::Mode,
    hands: &hand_history::History,
    melody: &history::History,
    rhythm: &rhythm_history::History,
) -> Breakdown {
    let records = crate::score_ledger::for_song(profile, song, hands, melody, rhythm)
        .into_iter()
        .filter(|e| e.mode == mode && e.hand == hand && e.track == track)
        .map(|e| Record {
            correct: e.correct,
            errors: e.errors,
            total: e.expected,
            completed: e.completed,
            timestamp: e.timestamp,
            track: e.track,
            source: e.source,
            holds: e.holds,
        })
        .collect();
    Breakdown { records }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn hand_entry(
        song: &str,
        mode: hand_history::Mode,
        hand: parts::Hand,
        track: u16,
        good: u32,
        errors: u32,
        stamp: u64,
    ) -> hand_history::Entry {
        hand_history::Entry {
            profile: "A".into(),
            song: song.into(),
            track,
            hand,
            mode,
            good,
            errors,
            total: good + errors,
            completed: true,
            at_unix: stamp,
            holds: None,
        }
    }
    #[test]
    fn progress_uses_only_requested_song_hand_track_and_mode() {
        let d = std::env::temp_dir().join(format!("osyn-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut hands = hand_history::History::open(d.join("hand.tsv"));
        for e in [
            hand_entry(
                "x",
                hand_history::Mode::Recital,
                parts::Hand::Right,
                1,
                7,
                3,
                10,
            ),
            hand_entry(
                "x",
                hand_history::Mode::Recital,
                parts::Hand::Right,
                1,
                9,
                1,
                20,
            ),
            hand_entry(
                "x",
                hand_history::Mode::Recital,
                parts::Hand::Right,
                1,
                5,
                5,
                30,
            ),
            hand_entry(
                "x",
                hand_history::Mode::Recital,
                parts::Hand::Right,
                1,
                6,
                4,
                40,
            ),
            hand_entry(
                "x",
                hand_history::Mode::Recital,
                parts::Hand::Left,
                1,
                50,
                0,
                50,
            ),
            hand_entry(
                "x",
                hand_history::Mode::Melody,
                parts::Hand::Right,
                1,
                30,
                0,
                60,
            ),
            hand_entry(
                "other",
                hand_history::Mode::Recital,
                parts::Hand::Right,
                1,
                50,
                0,
                70,
            ),
            hand_entry(
                "x",
                hand_history::Mode::Recital,
                parts::Hand::Right,
                2,
                50,
                0,
                80,
            ),
        ] {
            hands.save(e).unwrap();
        }
        let melody = history::History::open(d.join("scores.tsv"));
        let rhythm = rhythm_history::History::open(d.join("rhythm.tsv"));
        let out = collect(
            "A",
            "x",
            1,
            parts::Hand::Right,
            hand_history::Mode::Recital,
            &hands,
            &melody,
            &rhythm,
        );
        assert_eq!(out.records.len(), 4);
        assert_eq!(
            out.recent_three().map(|e| e.timestamp).collect::<Vec<_>>(),
            vec![40, 30, 20]
        );
        assert_eq!(out.best_complete().unwrap().correct, 9);
        assert!((out.mean_accuracy_of_three().unwrap() - (0.6 + 0.5 + 0.9) / 3.).abs() < 0.001);
        assert_eq!(Tab::from_click(40., 400., 338.), Some(Tab::Scores));
        assert_eq!(Tab::from_click(210., 400., 338.), None);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn both_hands_imports_legacy_melody_and_rhythm_only_in_matching_mode() {
        let dir = std::env::temp_dir().join(format!("osyn-progress-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let hands = hand_history::History::open(dir.join("hands.tsv"));
        let mut melody = history::History::open(dir.join("scores.tsv"));
        melody
            .save(history::ResultEntry {
                version: history::Version::V2,
                profile: "A".into(),
                song: "x".into(),
                track: 1,
                good: 3,
                errors: 2,
                steps_done: 2,
                steps_total: 5,
                completed: true,
                at_unix: 111,
                hold_correct: 0,
                hold_errors: 0,
            })
            .unwrap();
        let mut rhythm = rhythm_history::History::open(dir.join("rhythm.tsv"));
        rhythm
            .save(rhythm_history::Entry {
                profile: "A".into(),
                song: "x".into(),
                track: 1,
                stats: crate::rhythm::Stats {
                    on_time: 2,
                    early: 1,
                    late: 1,
                    missed: 2,
                    wrong: 3,
                },
                completed: true,
                timestamp: 0,
            })
            .unwrap();
        let melody_results = collect(
            "A",
            "x",
            1,
            parts::Hand::Both,
            hand_history::Mode::Melody,
            &hands,
            &melody,
            &rhythm,
        );
        assert_eq!(melody_results.records.len(), 1);
        assert_eq!(melody_results.records[0].correct, 3);
        assert_eq!(melody_results.records[0].total, 5);
        let rhythm_results = collect(
            "A",
            "x",
            1,
            parts::Hand::Both,
            hand_history::Mode::Rhythm,
            &hands,
            &melody,
            &rhythm,
        );
        assert_eq!(rhythm_results.records.len(), 1);
        assert_eq!(rhythm_results.records[0].correct, 4);
        assert_eq!(rhythm_results.records[0].errors, 5);
        assert_eq!(rhythm_results.records[0].total, 6);
        assert!(
            collect(
                "A",
                "x",
                1,
                parts::Hand::Left,
                hand_history::Mode::Melody,
                &hands,
                &melody,
                &rhythm
            )
            .records
            .is_empty()
        );
        assert!(
            collect(
                "A",
                "x",
                1,
                parts::Hand::Both,
                hand_history::Mode::Recital,
                &hands,
                &melody,
                &rhythm
            )
            .records
            .is_empty()
        );
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn recent_average_excludes_unevaluated_trials_from_its_denominator() {
        let mut data = Breakdown::default();
        for (correct, errors) in [(0, 0), (0, 3), (3, 1), (2, 0)] {
            data.records.push(Record {
                correct,
                errors,
                total: 6,
                completed: true,
                timestamp: 0,
                track: 0,
                source: crate::score_ledger::Source::PerHand,
                holds: None,
            });
        }
        assert_eq!(data.graded_count_of_three(), 2);
        assert!((data.mean_accuracy_of_three().unwrap() - 0.375).abs() < 0.00001);
        assert_eq!(data.best_complete().unwrap().correct, 2);
        assert_eq!(
            crate::benchmark::precision_label(data.records[0].accuracy()),
            "non évaluée"
        );
    }
    #[test]
    fn empty_breakdown_has_no_fake_averages() {
        let empty = Breakdown::default();
        assert!(empty.best_complete().is_none());
        assert!(empty.mean_accuracy_of_three().is_none());
        assert_eq!(empty.recent_three().count(), 0);
    }
}

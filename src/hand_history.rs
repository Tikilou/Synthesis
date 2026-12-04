// SPDX-License-Identifier: AGPL-3.0-only
//! Versioned score ledger indexed by profile, song, track, mode and hand.
//! Separate from legacy OSCORE2/ORHYTHM1: old two-hand results retain their meaning.
use crate::parts::Hand;
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::io;
use std::path::PathBuf;

const HEADER: &str = "OHAND1";
const HEADER_DURATIONS: &str = "OHAND2";
const MAX_BYTES: u64 = 8 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Melody,
    Rhythm,
    Recital,
}
impl Mode {
    fn code(self) -> &'static str {
        match self {
            Self::Melody => "M",
            Self::Rhythm => "R",
            Self::Recital => "C",
        }
    }
    fn parse(v: &str) -> Option<Self> {
        match v {
            "M" => Some(Self::Melody),
            "R" => Some(Self::Rhythm),
            "C" => Some(Self::Recital),
            _ => None,
        }
    }
}
fn code(hand: Hand) -> &'static str {
    match hand {
        Hand::Both => "B",
        Hand::Left => "L",
        Hand::Right => "R",
    }
}
fn parse_hand(v: &str) -> Option<Hand> {
    match v {
        "B" => Some(Hand::Both),
        "L" => Some(Hand::Left),
        "R" => Some(Hand::Right),
        _ => None,
    }
}
fn unhex(v: &str) -> Option<String> {
    crate::persistence::decode_hex(v)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub profile: String,
    pub song: String,
    pub track: u16,
    pub hand: Hand,
    pub mode: Mode,
    pub good: u32,
    pub errors: u32,
    pub total: u32,
    pub completed: bool,
    pub at_unix: u64,
    /// Present only in OHAND2; OHAND1 records have no duration assessment.
    pub holds: Option<(u32, u32)>,
}
impl Entry {
    #[cfg(test)]
    pub fn accuracy_if_rated(&self) -> Option<f64> {
        let observed = u64::from(self.good) + u64::from(self.errors);
        (observed > 0).then(|| f64::from(self.good) / observed as f64)
    }
    #[cfg(test)]
    pub fn accuracy(&self) -> f64 {
        self.accuracy_if_rated().unwrap_or(0.)
    }
    pub(crate) fn encode(&self) -> String {
        let base = format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            if self.holds.is_some() {
                HEADER_DURATIONS
            } else {
                HEADER
            },
            crate::persistence::encode_hex(&self.profile),
            crate::persistence::encode_hex(&self.song),
            self.track,
            code(self.hand),
            self.mode.code(),
            self.good,
            self.errors,
            self.total,
            u8::from(self.completed),
            self.at_unix
        );
        match self.holds {
            Some((correct, errors)) => format!("{base}\t{correct}\t{errors}\n"),
            None => format!("{base}\n"),
        }
    }
    pub(crate) fn decode(raw: &str) -> Option<Self> {
        let v: Vec<&str> = raw.split('\t').collect();
        let holds = match (v[0], v.len()) {
            (HEADER, 11) => None,
            (HEADER_DURATIONS, 13) => {
                let correct = v[11].parse::<u32>().ok()?;
                let errors = v[12].parse::<u32>().ok()?;
                if correct > 10_000_000 || errors > 10_000_000 {
                    return None;
                }
                Some((correct, errors))
            }
            _ => return None,
        };
        let profile = unhex(v[1])?;
        let song = unhex(v[2])?;
        let good = v[6].parse::<u32>().ok()?;
        let errors = v[7].parse::<u32>().ok()?;
        let total = v[8].parse::<u32>().ok()?;
        if profile.len() > 128
            || song.len() > 8192
            || good > 10_000_000
            || errors > 10_000_000
            || total > 10_000_000
            || good > total
        {
            return None;
        }
        Some(Self {
            profile,
            song,
            track: v[3].parse().ok()?,
            hand: parse_hand(v[4])?,
            mode: Mode::parse(v[5])?,
            good,
            errors,
            total,
            completed: match v[9] {
                "0" => false,
                "1" => true,
                _ => return None,
            },
            at_unix: v[10].parse().ok()?,
            holds,
        })
    }
}
pub struct History {
    path: PathBuf,
    entries: Vec<Entry>,
}
impl History {
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("hand_scores.tsv")
    }
    pub fn open(path: PathBuf) -> Self {
        let entries = crate::persistence::read_history(&path, MAX_BYTES, Entry::decode);
        Self { path, entries }
    }
    /// Refresh append-only records from another window without replacing a
    /// known good view with a truncated, unreadable or divergent history.
    pub(crate) fn merge_appended_slice(&mut self, latest: &[Entry]) -> bool {
        if latest.len() > self.entries.len() && latest.starts_with(&self.entries) {
            self.entries
                .extend_from_slice(&latest[self.entries.len()..]);
            true
        } else {
            false
        }
    }
    pub(crate) fn merge_appended(&mut self, latest: Vec<Entry>) -> bool {
        if latest.len() > self.entries.len() && latest.starts_with(&self.entries) {
            self.entries = latest;
            true
        } else {
            false
        }
    }
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }
    pub fn user_default() -> Self {
        Self::open(Self::default_path())
    }
    #[cfg(test)]
    pub fn best(
        &self,
        profile: &str,
        song: &str,
        track: u16,
        hand: Hand,
        mode: Mode,
    ) -> Option<&Entry> {
        self.entries
            .iter()
            .filter(|e| {
                e.profile == profile
                    && e.song == song
                    && e.track == track
                    && e.hand == hand
                    && e.mode == mode
                    && e.completed
                    && e.accuracy_if_rated().is_some()
            })
            .max_by(|a, b| {
                a.accuracy()
                    .total_cmp(&b.accuracy())
                    .then_with(|| a.good.cmp(&b.good))
                    .then_with(|| a.at_unix.cmp(&b.at_unix))
            })
    }
    /// Source of truth for the benchmark view and user-triggered exports.
    pub fn for_song<'a>(&'a self, profile: &str, song: &str) -> Vec<&'a Entry> {
        self.entries
            .iter()
            .filter(|e| e.profile == profile && e.song == song)
            .collect()
    }
    pub fn latest(
        &self,
        profile: &str,
        song: &str,
        track: u16,
        hand: Hand,
        mode: Mode,
    ) -> Option<&Entry> {
        self.entries.iter().rev().find(|e| {
            e.profile == profile
                && e.song == song
                && e.track == track
                && e.hand == hand
                && e.mode == mode
        })
    }
    #[cfg(test)]
    pub fn save(&mut self, e: Entry) -> io::Result<()> {
        if e.good == 0 && e.errors == 0 {
            return Ok(());
        }
        if e.profile.len() > 128
            || e.song.len() > 8192
            || e.total > 10_000_000
            || e.good > e.total
            || e.good > 10_000_000
            || e.errors > 10_000_000
            || e.holds
                .is_some_and(|(correct, errors)| correct > 10_000_000 || errors > 10_000_000)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid hand score",
            ));
        }
        let committed = crate::persistence::append_line(&self.path, &e.encode(), MAX_BYTES)?;
        self.entries = crate::persistence::decode_history(&committed, Entry::decode);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ohand2_durations_are_append_only_and_legacy_hand_records_stay_readable() {
        let path = std::env::temp_dir().join(format!(
            "osynth-hand-durations-{}-{}.tsv",
            std::process::id(),
            line!()
        ));
        let _ = fs::remove_file(&path);
        let mut ledger = History::open(path.clone());
        let mut entry = Entry {
            profile: "Étudiant".into(),
            song: "étude.mid".into(),
            track: 1,
            hand: Hand::Left,
            mode: Mode::Melody,
            good: 2,
            errors: 1,
            total: 3,
            completed: false,
            at_unix: 77,
            holds: None,
        };
        ledger.save(entry.clone()).unwrap();
        entry.hand = Hand::Right;
        entry.holds = Some((1, 2));
        entry.at_unix = 78;
        ledger.save(entry.clone()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let rows: Vec<_> = text.lines().collect();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].starts_with(HEADER));
        assert!(rows[1].starts_with(HEADER_DURATIONS));
        let reopened = History::open(path.clone());
        let legacy = reopened
            .latest("Étudiant", "étude.mid", 1, Hand::Left, Mode::Melody)
            .unwrap();
        assert_eq!(legacy.holds, None);
        let upgraded = reopened
            .latest("Étudiant", "étude.mid", 1, Hand::Right, Mode::Melody)
            .unwrap();
        assert_eq!(upgraded.holds, Some((1, 2)));
        assert_eq!(
            (upgraded.good, upgraded.errors, upgraded.completed),
            (2, 1, false)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        let _ = fs::remove_file(path);
    }
    #[test]
    fn damaged_ohand2_duration_fields_are_not_loaded() {
        let mut entry = Entry {
            profile: "P".into(),
            song: "S".into(),
            track: 0,
            hand: Hand::Right,
            mode: Mode::Melody,
            good: 1,
            errors: 0,
            total: 1,
            completed: true,
            at_unix: 0,
            holds: Some((3, 1)),
        };
        let valid = entry.encode();
        assert_eq!(Entry::decode(valid.trim_end()).unwrap().holds, Some((3, 1)));
        assert!(Entry::decode(valid.trim_end().rsplit_once(char::from(9)).unwrap().0).is_none());
        entry.holds = Some((10_000_001, 0));
        assert!(Entry::decode(entry.encode().trim_end()).is_none());
        assert!(Entry::decode(&valid.replace("OHAND2", "OHAND1")).is_none());
    }
    #[test]
    fn right_and_left_have_independent_best_and_latest() {
        let path =
            std::env::temp_dir().join(format!("osynth-hand-score-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        let mut h = History::open(path.clone());
        let e = Entry {
            profile: "Élève".into(),
            song: "parties.mid".into(),
            track: 1,
            hand: Hand::Left,
            mode: Mode::Melody,
            good: 4,
            errors: 1,
            total: 5,
            completed: true,
            at_unix: 11,
            holds: None,
        };
        h.save(e.clone()).unwrap();
        let mut right = e.clone();
        right.hand = Hand::Right;
        right.good = 2;
        right.errors = 3;
        right.at_unix = 12;
        h.save(right).unwrap();
        let mut failed = e.clone();
        failed.good = 1;
        failed.errors = 4;
        failed.completed = false;
        failed.at_unix = 13;
        h.save(failed).unwrap();
        let reopened = History::open(path.clone());
        assert_eq!(
            reopened
                .best("Élève", "parties.mid", 1, Hand::Left, Mode::Melody)
                .unwrap()
                .good,
            4
        );
        assert_eq!(
            reopened
                .latest("Élève", "parties.mid", 1, Hand::Left, Mode::Melody)
                .unwrap()
                .good,
            1
        );
        assert_eq!(
            reopened
                .best("Élève", "parties.mid", 1, Hand::Right, Mode::Melody)
                .unwrap()
                .good,
            2
        );
        assert!(
            reopened
                .best("Élève", "parties.mid", 1, Hand::Right, Mode::Rhythm)
                .is_none()
        );
        let _ = fs::remove_file(path);
    }
    #[test]
    fn zero_event_legacy_scores_are_not_ranked_as_completed_attempts() {
        let path =
            std::env::temp_dir().join(format!("osynth-hand-noevent-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        let example = Entry {
            profile: "P".into(),
            song: "S".into(),
            track: 0,
            hand: Hand::Both,
            mode: Mode::Recital,
            good: 0,
            errors: 0,
            total: 5,
            completed: true,
            at_unix: 12,
            holds: None,
        };
        fs::write(&path, example.encode()).unwrap();
        let mut h = History::open(path.clone());
        assert_eq!(
            h.latest("P", "S", 0, Hand::Both, Mode::Recital)
                .unwrap()
                .accuracy_if_rated(),
            None
        );
        assert!(h.best("P", "S", 0, Hand::Both, Mode::Recital).is_none());
        let mut evaluated = example.clone();
        evaluated.errors = 3;
        evaluated.at_unix = 13;
        h.save(evaluated).unwrap();
        assert_eq!(
            h.best("P", "S", 0, Hand::Both, Mode::Recital)
                .unwrap()
                .accuracy_if_rated(),
            Some(0.)
        );
        assert_eq!(History::open(path.clone()).for_song("P", "S").len(), 2);
        let _ = fs::remove_file(path);
    }
    #[test]
    fn malformed_large_counts_cannot_overflow_before_validation() {
        let path = std::env::temp_dir().join(format!("osynth-hand-max-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        let mut h = History::open(path.clone());
        let entry = Entry {
            profile: "P".into(),
            song: "S".into(),
            track: 0,
            hand: Hand::Both,
            mode: Mode::Rhythm,
            good: u32::MAX,
            errors: u32::MAX,
            total: u32::MAX,
            completed: true,
            at_unix: 99,
            holds: None,
        };
        assert!(entry.accuracy_if_rated().is_some());
        assert!(h.save(entry).is_err());
        assert!(!path.exists());
    }
    #[test]
    fn corrupt_partial_entries_are_not_loaded() {
        let path =
            std::env::temp_dir().join(format!("osynth-hand-corrupt-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        fs::write(
            &path,
            b"OHAND1\tbroken\nOHAND1\tAA\tAA\t0\tL\tM\t5\t0\t1\t1\t0\n",
        )
        .unwrap();
        assert!(History::open(path.clone()).entries.is_empty());
        let mut h = History::open(path.clone());
        h.save(Entry {
            profile: "P".into(),
            song: "S".into(),
            track: 0,
            hand: Hand::Right,
            mode: Mode::Rhythm,
            good: 1,
            errors: 0,
            total: 1,
            completed: true,
            at_unix: 0,
            holds: None,
        })
        .unwrap();
        assert!(
            History::open(path.clone())
                .best("P", "S", 0, Hand::Right, Mode::Rhythm)
                .is_some()
        );
        let _ = fs::remove_file(path);
    }
}

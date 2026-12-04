// SPDX-License-Identifier: AGPL-3.0-only
//! Persistent per-profile learning history, without third-party serialization.
//! Append-only, versioned UTF-8 records in the user's XDG state directory.
//! Paths and titles are hex-encoded to avoid delimiter confusion.
#[cfg(test)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const HEADER: &str = "OSCORE1";
const HEADER_V2: &str = "OSCORE2";
const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    V1,
    V2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultEntry {
    pub version: Version,
    pub profile: String,
    pub song: String,
    pub track: u16,
    pub good: u32,
    pub errors: u32,
    pub steps_done: u32,
    pub steps_total: u32,
    pub completed: bool,
    pub at_unix: u64,
    pub hold_correct: u32,
    pub hold_errors: u32,
}
impl ResultEntry {
    pub fn accuracy(&self) -> f64 {
        if self.good + self.errors == 0 {
            0.
        } else {
            f64::from(self.good) / f64::from(self.good + self.errors)
        }
    }
}
fn unhex(data: &str) -> Option<String> {
    crate::persistence::decode_hex(data)
}
impl ResultEntry {
    pub(crate) fn encode(&self) -> String {
        format!(
            "{HEADER_V2}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            crate::persistence::encode_hex(&self.profile),
            crate::persistence::encode_hex(&self.song),
            self.track,
            self.good,
            self.errors,
            self.steps_done,
            self.steps_total,
            u8::from(self.completed),
            self.at_unix,
            self.hold_correct,
            self.hold_errors,
        )
    }
    pub(crate) fn decode(line: &str) -> Option<Self> {
        let p = line.split('\t').collect::<Vec<_>>();
        if (p.len() != 10 || p[0] != HEADER) && (p.len() != 12 || p[0] != HEADER_V2) {
            return None;
        }
        let completed = match p[8] {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        let result = Self {
            version: if p[0] == HEADER {
                Version::V1
            } else {
                Version::V2
            },
            profile: unhex(p[1])?,
            song: unhex(p[2])?,
            track: p[3].parse().ok()?,
            good: p[4].parse().ok()?,
            errors: p[5].parse().ok()?,
            steps_done: p[6].parse().ok()?,
            steps_total: p[7].parse().ok()?,
            completed,
            at_unix: p[9].parse().ok()?,
            hold_correct: if p.len() == 12 {
                p[10].parse().ok()?
            } else {
                0
            },
            hold_errors: if p.len() == 12 {
                p[11].parse().ok()?
            } else {
                0
            },
        };
        if result.steps_done > result.steps_total
            || result.profile.len() > 128
            || result.song.len() > 8192
            || result.good > 10_000_000
            || result.errors > 10_000_000
            || result.hold_correct > 10_000_000
            || result.hold_errors > 10_000_000
        {
            return None;
        }
        Some(result)
    }
}

pub struct History {
    path: PathBuf,
    entries: Vec<ResultEntry>,
}
impl History {
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("scores.tsv")
    }
    pub fn open(path: PathBuf) -> Self {
        let entries = crate::persistence::read_history(&path, MAX_LOG_BYTES, ResultEntry::decode);
        Self { path, entries }
    }
    /// Refresh append-only records from another window without replacing a
    /// known good view with a truncated, unreadable or divergent history.
    #[cfg(test)]
    pub(crate) fn refresh_appended(&mut self) {
        self.merge_appended(crate::persistence::read_history(
            &self.path,
            MAX_LOG_BYTES,
            ResultEntry::decode,
        ));
    }
    pub(crate) fn merge_appended_slice(&mut self, latest: &[ResultEntry]) -> bool {
        if latest.len() > self.entries.len() && latest.starts_with(&self.entries) {
            self.entries
                .extend_from_slice(&latest[self.entries.len()..]);
            true
        } else {
            false
        }
    }
    pub(crate) fn merge_appended(&mut self, latest: Vec<ResultEntry>) -> bool {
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
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub fn user_default() -> Self {
        Self::open(Self::default_path())
    }
    fn decode_active_profile(data: &str) -> Option<String> {
        let name = data.trim();
        crate::profiles::valid(name).then(|| name.to_owned())
    }
    pub fn active_profile(&self) -> Option<String> {
        crate::persistence::Snapshot::read(&self.path.with_file_name("profile.txt"), 128)
            .text()
            .and_then(Self::decode_active_profile)
    }
    pub fn set_active_profile(&self, name: &str) -> io::Result<()> {
        if !crate::profiles::valid(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid profile name",
            ));
        }
        let path = self.path.with_file_name("profile.txt");
        // This stores the last explicitly selected profile for future windows;
        // it does not change the active player of another running lesson.
        crate::persistence::update_value(
            &path,
            128,
            Self::decode_active_profile,
            |stored: &mut String| {
                *stored = name.to_owned();
                Ok(())
            },
            |stored| Ok(stored.clone()),
        )
        .map(|_| ())
    }
    #[cfg(test)]
    pub fn entries(&self) -> &[ResultEntry] {
        &self.entries
    }
    pub fn for_song<'a>(&'a self, profile: &str, song: &str) -> Vec<&'a ResultEntry> {
        self.entries
            .iter()
            .filter(|e| e.profile == profile && e.song == song)
            .collect()
    }
    #[cfg(test)]
    pub fn best<'a>(&'a self, profile: &str, song: &str) -> Option<&'a ResultEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.completed && entry.profile == profile && entry.song == song)
            .max_by(|a, b| {
                a.accuracy()
                    .total_cmp(&b.accuracy())
                    .then_with(|| a.good.cmp(&b.good))
                    .then_with(|| a.at_unix.cmp(&b.at_unix))
            })
    }
    pub fn recent<'a>(&'a self, profile: &str) -> Option<&'a ResultEntry> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.profile == profile)
    }
    #[cfg(test)]
    pub fn save(&mut self, result: ResultEntry) -> io::Result<()> {
        if result.version != Version::V2 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Only current score records may be appended",
            ));
        }
        if result.good == 0 && result.errors == 0 {
            return Ok(());
        }
        if result.steps_done > result.steps_total
            || result.profile.len() > 128
            || result.song.len() > 8192
            || result.good > 10_000_000
            || result.errors > 10_000_000
            || result.hold_correct > 10_000_000
            || result.hold_errors > 10_000_000
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid score"));
        }
        let committed =
            crate::persistence::append_line(&self.path, &result.encode(), MAX_LOG_BYTES)?;
        self.entries = crate::persistence::decode_history(&committed, ResultEntry::decode);
        Ok(())
    }
}
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn short_song(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| {
            if let Some((base, n)) = name.rsplit_once("#osyn-subsong=")
                && n.parse::<u16>().is_ok()
                && crate::retro_input::is_retro(Path::new(base))
            {
                return format!("{} - Morceau {n}", crate::midi::display_name(base));
            }
            crate::midi::display_name(name)
        })
        .unwrap_or_else(|| "Morceau".to_owned())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn window_refresh_preserves_prefix_and_observes_identical_plays() {
        let dir = std::env::temp_dir().join(format!("osyn-history-window-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("scores.tsv");
        let mut a = History::open(path.clone());
        let mut b = History::open(path.clone());
        let entry = ResultEntry {
            version: Version::V2,
            profile: "Joueur 1".into(),
            song: "Test".into(),
            track: 0,
            good: 3,
            errors: 1,
            steps_done: 2,
            steps_total: 2,
            completed: true,
            at_unix: 1790000000,
            hold_correct: 0,
            hold_errors: 0,
        };
        a.save(entry.clone()).unwrap();
        b.refresh_appended();
        assert_eq!(b.entries(), std::slice::from_ref(&entry));
        a.save(entry.clone()).unwrap();
        b.refresh_appended();
        assert_eq!(b.entries(), &[entry.clone(), entry.clone()]);
        // A slower window may return a snapshot taken before the last play.
        assert!(!b.merge_appended(vec![entry.clone()]));
        assert!(!b.merge_appended(vec![]));
        assert_eq!(b.entries(), &[entry.clone(), entry.clone()]);

        fs::write(&path, b"truncated").unwrap();
        b.refresh_appended();
        assert_eq!(b.entries(), &[entry.clone(), entry]);
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn recent_song_names_do_not_show_internal_hashes() {
        let path = Path::new("/tmp/Serenade.0123456789abcdef0123456789abcdef.mid");
        assert_eq!(short_song(path), "Serenade");
    }
    #[test]
    fn older_score_records_remain_readable_and_v2_keeps_hold_counts() {
        let legacy = format!(
            "OSCORE1\t{}\t{}\t1\t4\t1\t2\t2\t1\t1790000000",
            crate::persistence::encode_hex("Joueur 1"),
            crate::persistence::encode_hex("morceau.mid")
        );
        let old = ResultEntry::decode(&legacy).unwrap();
        assert_eq!(old.good, 4);
        assert_eq!(old.version, Version::V1);
        assert_eq!(old.hold_correct, 0);
        assert_eq!(old.hold_errors, 0);
        let updated = ResultEntry {
            version: Version::V2,
            hold_correct: 3,
            hold_errors: 2,
            ..old
        };
        let encoded = updated.encode();
        assert!(encoded.starts_with("OSCORE2\t"));
        assert_eq!(ResultEntry::decode(encoded.trim_end()), Some(updated));
    }
    #[test]
    fn recovered_log_appends_after_an_interrupted_line() {
        let path = std::env::temp_dir().join(format!(
            "open-synthesia-truncated-{}.tsv",
            std::process::id()
        ));
        fs::write(&path, b"OSCORE1\tabrupt").unwrap();
        let mut history = History::open(path.clone());
        history
            .save(ResultEntry {
                version: Version::V2,
                profile: "Joueur 1".into(),
                song: "Test".into(),
                track: 0,
                good: 3,
                errors: 1,
                steps_done: 2,
                steps_total: 2,
                completed: true,
                at_unix: 1790000000,
                hold_correct: 0,
                hold_errors: 0,
            })
            .unwrap();
        let reloaded = History::open(path.clone());
        assert_eq!(reloaded.entries().len(), 1);
        assert_eq!(reloaded.entries()[0].good, 3);
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn remembers_active_profile_across_restart() {
        let dir = std::env::temp_dir().join(format!(
            "open-synthesia-profile-test-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let history = History::open(dir.join("scores.tsv"));
        assert!(history.active_profile().is_none());
        history.set_active_profile("Joueur 3").unwrap();
        let second = History::open(dir.join("scores.tsv"));
        assert_eq!(second.active_profile().as_deref(), Some("Joueur 3"));
        assert!(second.set_active_profile("invalid\nprofile").is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn utf8_round_trip_and_partial_corruption() {
        let score = ResultEntry {
            version: Version::V2,
            profile: "Élève 1".into(),
            song: "/test/Été\t2026.mid".into(),
            track: 7,
            good: 11,
            errors: 2,
            steps_done: 8,
            steps_total: 9,
            completed: false,
            at_unix: 1790000000,
            hold_correct: 0,
            hold_errors: 0,
        };
        assert_eq!(ResultEntry::decode(score.encode().trim_end()), Some(score));
        assert!(ResultEntry::decode("OSCORE1\tbroken").is_none());
        assert!(ResultEntry::decode("OSCORE1\tff\t00\t0\t1\t0\t3\t2\t1\t1").is_none());
    }
    #[test]
    fn persists_in_home_independent_test_path() {
        let path = std::env::temp_dir().join(format!(
            "open-synthesia-scores-{}-{}.tsv",
            std::process::id(),
            now_unix()
        ));
        let _ = fs::remove_file(&path);
        let mut history = History::open(path.clone());
        let make = |profile: &str, good: u32, errors: u32, completed: bool| ResultEntry {
            version: Version::V2,
            profile: profile.into(),
            song: "Été.mid".into(),
            track: 0,
            good,
            errors,
            steps_done: if completed { 5 } else { 4 },
            steps_total: 5,
            completed,
            at_unix: 1790000000,
            hold_correct: 0,
            hold_errors: 0,
        };
        history.save(make("Joueur 1", 4, 1, true)).unwrap();
        history.save(make("Joueur 1", 10, 0, true)).unwrap();
        history.save(make("Joueur 2", 4, 0, false)).unwrap();
        drop(history);
        let loaded = History::open(path.clone());
        assert_eq!(loaded.entries().len(), 3);
        assert_eq!(loaded.best("Joueur 1", "Été.mid").unwrap().good, 10);
        assert!(loaded.best("Joueur 2", "Été.mid").is_none());
        assert_eq!(loaded.recent("Joueur 2").unwrap().good, 4);
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn rejects_inconsistent_statistics_and_handles_empty_log() {
        assert!(ResultEntry::decode("OSCORE1\t41\t42\t0\t0\t1\t9\t3\t1\t1").is_none());
        let path =
            std::env::temp_dir().join(format!("open-synthesia-not-exist-{}", std::process::id()));
        assert!(History::open(path).entries().is_empty());
    }
}

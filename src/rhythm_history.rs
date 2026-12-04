// SPDX-License-Identifier: AGPL-3.0-only
//! Local rhythm-at-tempo results. Separate versioned log from note/duration
//! training history so pre-existing OSCORE1/OSCORE2 records remain untouched.
use crate::rhythm::Stats;
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::io;
use std::path::PathBuf;
#[cfg(test)]
use std::time::{SystemTime, UNIX_EPOCH};
const TAG: &str = "ORHYTHM1";
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub profile: String,
    pub song: String,
    pub track: u16,
    pub stats: Stats,
    pub completed: bool,
    pub timestamp: u64,
}
fn dec(s: &str) -> Option<String> {
    crate::persistence::decode_hex(s)
}
impl Entry {
    /// Validate parsed counters before calling Stats::total()/hits(), whose
    /// legacy u32 arithmetic would overflow for malicious/corrupt TSV input.
    fn counts_valid(&self) -> bool {
        let stats = &self.stats;
        let expected = u64::from(stats.on_time)
            + u64::from(stats.early)
            + u64::from(stats.late)
            + u64::from(stats.missed);
        self.song.len() <= 8192
            && self.profile.len() <= 128
            && expected <= 10_000_000
            && stats.wrong <= 10_000_000
    }
    pub(crate) fn line(&self) -> String {
        let st = self.stats;
        format!(
            "{TAG}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            crate::persistence::encode_hex(&self.profile),
            crate::persistence::encode_hex(&self.song),
            self.track,
            st.on_time,
            st.early,
            st.late,
            st.missed,
            st.wrong,
            u8::from(self.completed),
            self.timestamp
        )
    }
    pub(crate) fn parse(line: &str) -> Option<Self> {
        let p = line.split('\t').collect::<Vec<_>>();
        if p.len() != 11 || p[0] != TAG {
            return None;
        }
        let entry = Self {
            profile: dec(p[1])?,
            song: dec(p[2])?,
            track: p[3].parse().ok()?,
            stats: Stats {
                on_time: p[4].parse().ok()?,
                early: p[5].parse().ok()?,
                late: p[6].parse().ok()?,
                missed: p[7].parse().ok()?,
                wrong: p[8].parse().ok()?,
            },
            completed: match p[9] {
                "1" => true,
                "0" => false,
                _ => return None,
            },
            timestamp: p[10].parse().ok()?,
        };
        if !entry.counts_valid() {
            return None;
        }
        Some(entry)
    }
}
pub struct History {
    path: PathBuf,
    entries: Vec<Entry>,
}
impl History {
    pub fn open(path: PathBuf) -> Self {
        let entries = crate::persistence::read_history(&path, 8 * 1024 * 1024, Entry::parse);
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
    pub fn new() -> Self {
        Self::open(crate::app_paths::state_file("rhythm.tsv"))
    }
    pub fn for_song<'a>(&'a self, profile: &str, song: &str) -> Vec<&'a Entry> {
        self.entries
            .iter()
            .filter(|e| e.profile == profile && e.song == song)
            .collect()
    }
    #[cfg(test)]
    pub fn latest(&self, profile: &str, song: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.profile == profile && entry.song == song)
    }
    #[cfg(test)]
    pub fn save(&mut self, mut entry: Entry) -> io::Result<()> {
        if !entry.counts_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid rhythm score counters",
            ));
        }
        if entry.stats.total() == 0 && entry.stats.wrong == 0 {
            return Ok(());
        }
        if entry.timestamp == 0 {
            entry.timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
        }
        let committed =
            crate::persistence::append_line(&self.path, &entry.line(), 8 * 1024 * 1024)?;
        self.entries = crate::persistence::decode_history(&committed, Entry::parse);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corrupt_oversized_counts_are_rejected_before_u32_addition() {
        let path =
            std::env::temp_dir().join(format!("osyn-rhythm-overflow-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        // An attacker-controlled row with u32::MAX used to overflow
        // Stats::hits() while decoding. It should be skipped instead.
        fs::write(
            &path,
            "ORHYTHM1\t50\t53\t0\t4294967295\t4294967295\t1\t1\t0\t1\t123\n",
        )
        .unwrap();
        let mut history = History::open(path.clone());
        assert_eq!(history.entries.len(), 0);
        let invalid = Entry {
            profile: "P".into(),
            song: "S".into(),
            track: 0,
            completed: true,
            timestamp: 0,
            stats: Stats {
                on_time: u32::MAX,
                early: u32::MAX,
                late: 0,
                missed: 0,
                wrong: 0,
            },
        };
        assert_eq!(
            history.save(invalid).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(History::open(path.clone()).entries.len(), 0);
        let normal = Entry {
            profile: "P".into(),
            song: "S".into(),
            track: 0,
            completed: true,
            timestamp: 0,
            stats: Stats {
                on_time: 2,
                early: 1,
                late: 1,
                missed: 0,
                wrong: 2,
            },
        };
        history.save(normal).unwrap();
        assert_eq!(History::open(path.clone()).entries.len(), 1);
        let _ = fs::remove_file(path);
    }
    #[test]
    fn interrupted_log_line_does_not_corrupt_next_result() {
        let path = std::env::temp_dir().join(format!(
            "opensynthesia-rhythm-recover-{}.tsv",
            std::process::id()
        ));
        fs::write(&path, b"ORHYTHM1\tpartial").unwrap();
        let mut history = History::open(path.clone());
        let entry = Entry {
            profile: "Joueur 1".into(),
            song: "exercise.mid".into(),
            track: 0,
            stats: Stats {
                on_time: 1,
                early: 0,
                late: 0,
                missed: 0,
                wrong: 0,
            },
            completed: false,
            timestamp: 0,
        };
        history.save(entry).unwrap();
        let reopened = History::open(path.clone());
        assert_eq!(reopened.entries.len(), 1);
        assert!(!reopened.entries[0].completed);
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn save_and_reopen_utf8_record() {
        let path =
            std::env::temp_dir().join(format!("opensynthesia-rhythm-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        let mut history = History::open(path.clone());
        let sample = Entry {
            profile: "Élève 2".into(),
            song: "L'été\tclair.mid".into(),
            track: 2,
            stats: Stats {
                on_time: 2,
                early: 1,
                late: 1,
                missed: 3,
                wrong: 4,
            },
            completed: true,
            timestamp: 0,
        };
        history.save(sample).unwrap();
        assert_eq!(
            history
                .latest("Élève 2", "L'été\tclair.mid")
                .unwrap()
                .stats
                .missed,
            3
        );
        let reopened = History::open(path.clone());
        assert_eq!(
            reopened
                .latest("Élève 2", "L'été\tclair.mid")
                .unwrap()
                .stats
                .wrong,
            4
        );
        fs::remove_file(path).unwrap();
    }
}

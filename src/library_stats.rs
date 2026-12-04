// SPDX-License-Identifier: AGPL-3.0-only
//! Local library playback counters, separate from pedagogical score history.
//! Records natural-play completions as bounded, append-only XDG state.
use std::collections::BTreeMap;
#[cfg(test)]
use std::fs;
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const HEADER: &str = "OSPLAY1";
const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SOURCE_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub play_count: u64,
    pub last_played_unix: u64,
}

pub struct Store {
    #[cfg(test)]
    revision: std::rc::Rc<()>,
    path: PathBuf,
    entries: std::sync::Arc<BTreeMap<String, Entry>>,
    pending: Option<Pending>,
}
struct Pending {
    receipt: crate::persistence::AppendReceipt,
    retry_at: Instant,
    attempts: u8,
}

fn read_entries(bytes: &[u8]) -> Option<BTreeMap<String, Entry>> {
    let mut lines = bytes.split(|&b| b == b'\n');
    let header = lines.next()?;
    if header.strip_suffix(b"\r").unwrap_or(header) != HEADER.as_bytes() {
        return None;
    }
    let mut entries = BTreeMap::<String, Entry>::new();
    for (source, entry) in
        lines.filter_map(|line| decode(std::str::from_utf8(line).ok()?.trim_end_matches('\r')))
    {
        let current = entries.entry(source).or_default();
        current.play_count = current.play_count.saturating_add(entry.play_count);
        current.last_played_unix = entry.last_played_unix;
    }
    Some(entries)
}

impl Store {
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("library-plays.tsv")
    }

    pub fn open(path: PathBuf) -> Self {
        let (_guard, recovery_failed) =
            crate::persistence::history_read_guard(&path, MAX_LOG_BYTES);
        let entries = (|| {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&path)
                .ok()?;
            if !file.metadata().ok()?.is_file() {
                return None;
            }
            let mut bytes = Vec::new();
            file.take(MAX_LOG_BYTES + 1).read_to_end(&mut bytes).ok()?;
            if bytes.len() as u64 > MAX_LOG_BYTES {
                bytes.truncate(MAX_LOG_BYTES as usize);
                bytes.truncate(bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1));
            }
            if recovery_failed && bytes.last() != Some(&b'\n') {
                bytes.truncate(bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1));
            }
            read_entries(&bytes)
        })()
        .unwrap_or_default();
        Self {
            path,
            entries: std::sync::Arc::new(entries),
            #[cfg(test)]
            revision: std::rc::Rc::new(()),
            pending: None,
        }
    }

    pub fn user_default() -> Self {
        Self::open(Self::default_path())
    }

    #[cfg(test)]
    pub fn revision(&self) -> std::rc::Rc<()> {
        self.revision.clone()
    }
    pub fn snapshot(&self) -> std::sync::Arc<BTreeMap<String, Entry>> {
        self.entries.clone()
    }
    pub fn entry(&self, source: &str) -> Entry {
        self.entries.get(source).copied().unwrap_or_default()
    }

    fn reconcile_pending(&mut self) -> io::Result<()> {
        let Some(pending) = &self.pending else {
            return Ok(());
        };
        let bytes =
            crate::persistence::reconcile_append(&self.path, MAX_LOG_BYTES, &pending.receipt)?;
        self.entries = std::sync::Arc::new(
            read_entries(&bytes)
                .ok_or_else(|| io::Error::other("Library play history has an unknown header"))?,
        );
        self.pending = None;
        #[cfg(test)]
        {
            self.revision = std::rc::Rc::new(());
        }
        Ok(())
    }
    /// At most three delayed attempts, never another append. Retain the
    /// exact receipt after failure for a subsequent explicit completion.
    pub(crate) fn poll_recovery(&mut self, now: Instant) -> Option<io::Result<()>> {
        let pending = self.pending.as_mut()?;
        if pending.attempts == 0 || now < pending.retry_at {
            return None;
        }
        pending.attempts -= 1;
        pending.retry_at = now + Duration::from_secs(2);
        match self.reconcile_pending() {
            Ok(()) => Some(Ok(())),
            Err(e) if self.pending.as_ref().is_some_and(|p| p.attempts == 0) => Some(Err(e)),
            Err(_) => None,
        }
    }
    pub fn record_completion(&mut self, source: &str, at_unix: u64) -> io::Result<Entry> {
        if source.is_empty() || source.len() > MAX_SOURCE_BYTES || source.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid song source for library statistics",
            ));
        }
        // A new completion is distinct; first resolve the old commit.
        // If its identity is lost, refuse to append rather than silently
        // obscure the uncertain completion.
        self.reconcile_pending()?;
        let _lock = crate::persistence::lock(&self.path)?;
        crate::persistence::recover_locked(&self.path, MAX_LOG_BYTES)?;
        let record = format!("{}\t{at_unix}\n", crate::persistence::encode_hex(source));
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .mode(0o600)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(&self.path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::other(
                "Library play history is not a regular file",
            ));
        }
        if metadata.len() > MAX_LOG_BYTES {
            return Err(io::Error::other("Library play history exceeds 8 MiB"));
        }
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_LOG_BYTES + 1)
            .read_to_end(&mut bytes)?;
        let length = bytes.len() as u64;
        let is_empty = bytes.is_empty();
        let mut entries = if is_empty {
            BTreeMap::new()
        } else {
            read_entries(&bytes).ok_or_else(|| {
                io::Error::other("Library play history has an unknown header; original preserved")
            })?
        };
        let needs_separator = !is_empty && bytes.last() != Some(&b'\n');
        let prefix = if is_empty {
            format!("{HEADER}\n")
        } else if needs_separator {
            "\n".to_owned()
        } else {
            String::new()
        };
        let append_bytes = prefix.len() as u64 + record.len() as u64;
        if length.saturating_add(append_bytes) > MAX_LOG_BYTES {
            return Err(io::Error::other("Library play history exceeds 8 MiB"));
        }
        let payload = format!("{prefix}{record}");
        if let Err(error) = crate::persistence::durable_append_locked(
            &self.path,
            &mut file,
            &bytes,
            payload.as_bytes(),
            MAX_LOG_BYTES,
        ) {
            if let Some(receipt) = crate::persistence::uncertain_append(&error) {
                self.pending = Some(Pending {
                    receipt,
                    retry_at: Instant::now() + Duration::from_secs(2),
                    attempts: 3,
                });
            }
            return Err(error);
        }

        let current = entries.entry(source.to_owned()).or_default();
        current.play_count = current.play_count.saturating_add(1);
        current.last_played_unix = at_unix;
        self.entries = std::sync::Arc::new(entries);
        #[cfg(test)]
        {
            self.revision = std::rc::Rc::new(());
        }
        Ok(self.entry(source))
    }
}

fn decode(line: &str) -> Option<(String, Entry)> {
    let (source, timestamp) = line.split_once('\t')?;
    let source = crate::persistence::decode_hex(source)?;
    let timestamp = timestamp.parse::<u64>().ok()?;
    if source.is_empty() || source.len() > MAX_SOURCE_BYTES || source.contains('\0') {
        return None;
    }
    Some((
        source,
        Entry {
            play_count: 1,
            last_played_unix: timestamp,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_path() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("open-synthesia-library-plays-{nonce}.tsv"))
    }

    #[test]
    fn completion_receipt_refreshes_revision_without_duplicate_after_other_window() {
        let root = test_path();
        let path = root.join("plays.tsv");
        let mut s = Store::open(path.clone());
        s.record_completion("song", 1).unwrap();
        let rev = s.revision();
        crate::persistence::interrupt_next_append();
        assert!(s.record_completion("song", 2).is_err());
        assert!(std::rc::Rc::ptr_eq(&rev, &s.revision()));
        assert_eq!(s.entry("song").play_count, 1);
        // A second window recovers the interrupted append and then records
        // a genuinely different completion before the first window polls.
        let mut other = Store::open(path.clone());
        assert_eq!(other.entry("song").play_count, 2);
        other.record_completion("song", 3).unwrap();
        assert!(
            s.poll_recovery(Instant::now() + Duration::from_secs(3))
                .unwrap()
                .is_ok()
        );
        assert!(!std::rc::Rc::ptr_eq(&rev, &s.revision()));
        assert_eq!(
            s.entry("song"),
            Entry {
                play_count: 3,
                last_played_unix: 3
            }
        );
        assert!(
            s.poll_recovery(Instant::now() + Duration::from_secs(20))
                .is_none()
        );
        assert_eq!(Store::open(path).entry("song").play_count, 3);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn completion_receipt_retry_is_bounded_and_new_completion_resolves_first() {
        let root = test_path();
        let path = root.join("plays.tsv");
        let mut s = Store::open(path.clone());
        crate::persistence::interrupt_next_append();
        assert!(s.record_completion("song", 1).is_err());
        let guard = crate::persistence::lock(&path).unwrap();
        let now = Instant::now() + Duration::from_secs(3);
        assert!(s.poll_recovery(now).is_none());
        assert!(s.poll_recovery(now + Duration::from_secs(2)).is_none());
        assert!(
            s.poll_recovery(now + Duration::from_secs(4))
                .unwrap()
                .is_err()
        );
        assert!(s.poll_recovery(now + Duration::from_secs(20)).is_none());
        drop(guard);
        assert_eq!(s.record_completion("song", 2).unwrap().play_count, 2);
        assert!(s.pending.is_none());
        assert_eq!(Store::open(path).entry("song").play_count, 2);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn audit_regression_play_history_wrong_header_preserved() {
        let path = test_path();
        fs::write(&path, "OTHER1\n").unwrap();
        let mut store = Store::open(path.clone());
        assert!(store.record_completion("song", 2).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "OTHER1\n");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn completion_counts_and_last_played_roundtrip_without_mixing_songs() {
        let path = test_path();
        let mut store = Store::open(path.clone());
        assert_eq!(
            store.record_completion("/music/été.mid", 100).unwrap(),
            Entry {
                play_count: 1,
                last_played_unix: 100,
            }
        );
        assert_eq!(
            store.record_completion("/music/été.mid", 90).unwrap(),
            Entry {
                play_count: 2,
                last_played_unix: 90,
            }
        );
        store.record_completion("/music/other.mid", 110).unwrap();

        let loaded = Store::open(path.clone());
        assert_eq!(loaded.entry("/music/été.mid").play_count, 2);
        assert_eq!(loaded.entry("/music/été.mid").last_played_unix, 90);
        assert_eq!(
            loaded.entry("/music/other.mid"),
            Entry {
                play_count: 1,
                last_played_unix: 110,
            }
        );
        assert_eq!(loaded.entry("/music/missing.mid"), Entry::default());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn malformed_records_are_ignored_and_invalid_sources_are_not_written() {
        let path = test_path();
        fs::write(
            &path,
            "OSPLAY1\nzz\t3\n2f6d69642e6d6964\tbad\n2f6d69642e6d6964\t4\n",
        )
        .unwrap();
        let mut store = Store::open(path.clone());
        assert_eq!(
            store.entry("/mid.mid"),
            Entry {
                play_count: 1,
                last_played_unix: 4,
            }
        );
        assert!(store.record_completion("", 5).is_err());
        assert_eq!(store.entry(""), Entry::default());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn new_record_recovers_after_an_incomplete_trailing_line() {
        let path = test_path().join("nested").join("plays.tsv");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "OSPLAY1\n2f6d69642e6d6964\t3\ninterrupted").unwrap();
        let mut store = Store::open(path.clone());
        assert_eq!(store.entry("/mid.mid").play_count, 1);
        assert_eq!(
            store.record_completion("/mid.mid", 4).unwrap(),
            Entry {
                play_count: 2,
                last_played_unix: 4,
            }
        );
        assert_eq!(Store::open(path.clone()).entry("/mid.mid").play_count, 2);
        fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }
}

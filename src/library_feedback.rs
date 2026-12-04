// SPDX-License-Identifier: AGPL-3.0-only
//! Per-song library rating and difficulty controls.
//! Explicit local edits are stored in a separate XDG state file.
use std::collections::BTreeMap;
#[cfg(test)]
use std::fs;
use std::io;
use std::path::PathBuf;

const HEADER: &str = "OSLIBRARY1";
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SOURCE_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// Five available positions from 0 through 100, in steps of 25.
    pub rating: u8,
    /// Eleven available positions from 0 through 100, in steps of 10.
    pub difficulty: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Rating,
    Difficulty,
}

#[derive(Clone, Debug)]
pub struct Popup {
    pub source: PathBuf,
    pub field: Field,
    pub anchor: crate::layout::Rect,
}

pub struct Store {
    path: PathBuf,
    entries: std::sync::Arc<BTreeMap<String, Entry>>,
}

fn encode_source(source: &str) -> String {
    let mut encoded = String::with_capacity(source.len() * 2);
    for byte in source.as_bytes() {
        use std::fmt::Write as _;
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn decode_source(source: &str) -> Option<String> {
    if source.len() > MAX_SOURCE_BYTES * 2 {
        return None;
    }
    crate::persistence::decode_hex(source)
}

fn decode(data: &str, strict: bool) -> Option<BTreeMap<String, Entry>> {
    let mut lines = data.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let mut entries = BTreeMap::new();
    for line in lines {
        match decode_entry(line) {
            Some((source, entry)) => {
                if entries.insert(source, entry).is_some() && strict {
                    return None;
                }
            }
            None if strict => return None,
            None => {}
        }
    }
    Some(entries)
}

impl Store {
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("library-feedback.tsv")
    }

    pub fn user_default() -> Self {
        Self::open(Self::default_path())
    }

    pub fn open(path: PathBuf) -> Self {
        let entries = crate::persistence::load_value(&path, MAX_BYTES, |text| decode(text, false));
        Self {
            path,
            entries: std::sync::Arc::new(entries),
        }
    }

    pub fn snapshot(&self) -> std::sync::Arc<BTreeMap<String, Entry>> {
        self.entries.clone()
    }
    pub fn entry(&self, source: &str) -> Entry {
        self.entries.get(source).copied().unwrap_or_default()
    }

    pub fn set(&mut self, source: &str, field: Field, value: u8) -> io::Result<Entry> {
        let valid = match field {
            Field::Rating => value <= 100 && value.is_multiple_of(25),
            Field::Difficulty => value <= 100 && value.is_multiple_of(10),
        };
        if source.is_empty() || source.len() > MAX_SOURCE_BYTES || source.contains('\0') || !valid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid library feedback value or song source",
            ));
        }
        self.entries = std::sync::Arc::new(crate::persistence::update_value(
            &self.path,
            MAX_BYTES,
            |text| decode(text, true),
            |entries| {
                let entry = entries.entry(source.to_owned()).or_default();
                match field {
                    Field::Rating => entry.rating = value,
                    Field::Difficulty => entry.difficulty = value,
                }
                Ok(())
            },
            encode,
        )?);
        Ok(self.entry(source))
    }
}

fn decode_entry(line: &str) -> Option<(String, Entry)> {
    let mut fields = line.split('\t');
    let source = decode_source(fields.next()?)?;
    let rating = fields.next()?.parse::<u8>().ok()?;
    let difficulty = fields.next()?.parse::<u8>().ok()?;
    if fields.next().is_some()
        || source.is_empty()
        || source.len() > MAX_SOURCE_BYTES
        || source.contains('\0')
        || rating > 100
        || rating % 25 != 0
        || difficulty > 100
        || difficulty % 10 != 0
    {
        return None;
    }
    Some((source, Entry { rating, difficulty }))
}

fn encode(entries: &BTreeMap<String, Entry>) -> io::Result<String> {
    let mut contents = format!("{HEADER}\n");
    for (source, entry) in entries {
        use std::fmt::Write as _;
        let _ = writeln!(
            contents,
            "{}\t{}\t{}",
            encode_source(source),
            entry.rating,
            entry.difficulty
        );
    }
    if contents.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("Library feedback exceeds 8 MiB"));
    }
    Ok(contents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn path() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("open-synthesia-library-feedback-{nonce}.tsv"))
    }

    #[test]
    fn rating_and_difficulty_are_independent_and_persist_per_song() {
        let path = path();
        let mut store = Store::open(path.clone());
        assert_eq!(
            store
                .set("/music/été.mid", Field::Rating, 75)
                .unwrap()
                .rating,
            75
        );
        assert_eq!(
            store.set("/music/été.mid", Field::Difficulty, 60).unwrap(),
            Entry {
                rating: 75,
                difficulty: 60,
            }
        );
        store.set("/music/other.mid", Field::Rating, 25).unwrap();
        let loaded = Store::open(path.clone());
        assert_eq!(loaded.entry("/music/été.mid").rating, 75);
        assert_eq!(loaded.entry("/music/été.mid").difficulty, 60);
        assert_eq!(loaded.entry("/music/other.mid").rating, 25);
        assert_eq!(loaded.entry("/music/other.mid").difficulty, 0);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn invalid_values_do_not_mutate_the_store() {
        let path = path();
        let mut store = Store::open(path.clone());
        store.set("/music/a.mid", Field::Rating, 50).unwrap();
        assert!(store.set("/music/a.mid", Field::Rating, 60).is_err());
        assert!(store.set("/music/a.mid", Field::Difficulty, 15).is_err());
        assert_eq!(store.entry("/music/a.mid").rating, 50);
        assert_eq!(store.entry("/music/a.mid").difficulty, 0);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn malformed_rows_are_ignored_without_losing_valid_entries() {
        let path = path();
        fs::write(&path, "OSLIBRARY1\n2f6d69642e6d6964\t100\t90\nzz\t25\t20\n").unwrap();
        let loaded = Store::open(path.clone());
        assert_eq!(
            loaded.entry("/mid.mid"),
            Entry {
                rating: 100,
                difficulty: 90
            }
        );
        assert_eq!(loaded.entry("zz"), Entry::default());
        let _ = fs::remove_file(path);
    }
}

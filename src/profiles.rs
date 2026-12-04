// SPDX-License-Identifier: AGPL-3.0-only
//! Persistent player list. The existing OHAND1 / scores.tsv histories
//! remain keyed by display name and are never destroyed by removing a profile.
use crate::persistence::Snapshot;
#[cfg(test)]
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
const HEADER: &str = "OPROFILES1";
const DEFAULTS: [&str; 3] = ["Joueur 1", "Joueur 2", "Joueur 3"];
const LIMIT: usize = 32;
const CAP: usize = 32;
const MAX_BYTES: u64 = 4096;
pub struct Store {
    path: PathBuf,
    names: Vec<String>,
    snapshot: Snapshot,
}
pub(crate) fn valid(s: &str) -> bool {
    !s.trim().is_empty() && s == s.trim() && s.len() <= LIMIT && !s.chars().any(char::is_control)
}
fn decode(raw: &str) -> Option<String> {
    if raw.len() > LIMIT * 2 {
        return None;
    }
    let text = crate::persistence::decode_hex(raw)?;
    valid(&text).then_some(text)
}
impl Store {
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("profiles.tsv")
    }
    pub fn user_default() -> Self {
        Self::load(Self::default_path())
    }
    pub fn load(path: PathBuf) -> Self {
        let mut snapshot = Snapshot::load(&path, MAX_BYTES, &[HEADER], None);
        let mut names = Vec::<String>::new();
        let mut invalid = false;
        if let Some(data) = snapshot.text() {
            for (i, raw) in data.lines().skip(1).enumerate() {
                if i >= CAP {
                    invalid = true;
                    break;
                }
                match decode(raw) {
                    Some(name) if !names.iter().any(|s| s.eq_ignore_ascii_case(&name)) => {
                        names.push(name)
                    }
                    _ => invalid = true,
                }
            }
            invalid |= names.is_empty();
        }
        if invalid {
            snapshot = Snapshot::Unreadable;
        }
        if names.is_empty() {
            names = DEFAULTS.into_iter().map(str::to_string).collect();
        }
        Self {
            path,
            names,
            snapshot,
        }
    }
    pub fn names(&self) -> &[String] {
        &self.names
    }
    /// Refresh only a valid replacement. A corrupt or missing external file
    /// never discards the last good list or its conflict-detection snapshot.
    pub(crate) fn refresh(&mut self) -> bool {
        let other = Self::load(self.path.clone());
        if !matches!(other.snapshot, Snapshot::Present(_)) || other.snapshot == self.snapshot {
            return false;
        }
        *self = other;
        true
    }
    pub fn add(&mut self, name: &str) -> io::Result<usize> {
        if !valid(name)
            || self.names.len() >= CAP
            || self.names.iter().any(|p| p.eq_ignore_ascii_case(name))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "nom invalide, déjà utilisé ou limite atteinte",
            ));
        }
        self.names.push(name.to_owned());
        if let Err(e) = self.save() {
            self.names.pop();
            return Err(e);
        }
        Ok(self.names.len() - 1)
    }
    pub fn remove(&mut self, index: usize) -> io::Result<()> {
        if index >= self.names.len() || self.names.len() == 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "conservez au moins un profil",
            ));
        }
        let old = self.names.remove(index);
        if let Err(e) = self.save() {
            self.names.insert(index, old);
            return Err(e);
        }
        Ok(())
    }
    fn save(&mut self) -> io::Result<()> {
        self.snapshot.replace(&self.path, MAX_BYTES, |file| {
            writeln!(file, "{HEADER}")?;
            for name in &self.names {
                for byte in name.bytes() {
                    write!(file, "{byte:02x}")?;
                }
                writeln!(file)?;
            }
            Ok(())
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_windows_refresh_profiles_without_accepting_corrupt_or_stale_edits() {
        let dir =
            std::env::temp_dir().join(format!("osynth-profiles-refresh-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("profiles.tsv");
        let mut a = Store::load(path.clone());
        let mut b = Store::load(path.clone());
        a.add("Alice").unwrap();
        assert!(b.add("Bob").is_err());
        assert!(b.refresh());
        assert_eq!(b.names(), a.names());
        b.add("Bob").unwrap();
        assert!(a.refresh());
        assert_eq!(a.names(), b.names());
        fs::write(&path, b"foreign\n").unwrap();
        assert!(!a.refresh());
        assert_eq!(a.names().last().unwrap(), "Bob");
        assert!(a.remove(0).is_err());
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn new_profiles_roundtrip_validation_and_non_destructive_remove() {
        let dir = std::env::temp_dir().join(format!("osynth-profiles-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("profiles.tsv");
        let mut store = Store::load(path.clone());
        assert_eq!(store.names().len(), 3);
        let index = store.add("Mon piano").unwrap();
        assert_eq!(index, 3);
        assert!(store.add("mon PIANO").is_err());
        assert!(store.add("bad\nname").is_err());
        assert_eq!(Store::load(path.clone()).names()[index], "Mon piano");
        store.remove(index).unwrap();
        assert_eq!(Store::load(path).names().len(), 3);
        let _ = fs::remove_dir_all(dir);
    }
}

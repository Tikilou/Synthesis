// SPDX-License-Identifier: AGPL-3.0-only
//! Persistent selection of ALSA Sequencer input sources, independent of
//! generated client/port numbers (which change across hotplug/restart).
use std::collections::BTreeSet;
#[cfg(test)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    All,
    Disabled,
    Named(String),
    Selected(BTreeSet<String>),
}
impl Mode {
    pub fn accepts(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Disabled => false,
            Self::Named(selected) => selected == name,
            Self::Selected(names) => names.contains(name),
        }
    }
    pub(crate) fn from_names(mut names: BTreeSet<String>) -> Self {
        match names.len() {
            0 => Self::Disabled,
            1 => Self::Named(names.pop_first().unwrap()),
            _ => Self::Selected(names),
        }
    }
    pub fn display(&self) -> String {
        match self {
            Self::All => "Toutes les entrées".into(),
            Self::Disabled => "Désactivée".into(),
            Self::Named(name) => name.clone(),
            Self::Selected(names) => format!("{} entrées sélectionnées", names.len()),
        }
    }
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("midi_input.tsv")
    }
    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 262144, Self::decode)
    }
    fn decode(contents: &str) -> Option<Self> {
        let mut lines = contents.lines();
        if lines.next()? != "OMIDI1" {
            return None;
        }
        let mode = match lines.next()? {
            "A" => Self::All,
            "D" => Self::Disabled,
            encoded if encoded.starts_with("S\t") => {
                let mut names = BTreeSet::new();
                for raw in encoded[2..].split('\t') {
                    if raw.len() > 512 || names.len() >= 256 {
                        return None;
                    }
                    let name = crate::persistence::decode_hex(raw)?;
                    if name.is_empty() || name.chars().any(char::is_control) || !names.insert(name)
                    {
                        return None;
                    }
                }
                if names.len() < 2 {
                    return None;
                }
                Self::Selected(names)
            }
            encoded if encoded.starts_with("N\t") => {
                let raw = &encoded[2..];
                if raw.len() > 512 {
                    return None;
                }
                let name = crate::persistence::decode_hex(raw)?;
                if name.is_empty() || name.chars().any(char::is_control) {
                    return None;
                }
                Self::Named(name)
            }
            _ => return None,
        };
        lines.next().is_none().then_some(mode)
    }

    fn encode(&self) -> io::Result<String> {
        let encoded = match self {
            Self::All => "A".to_owned(),
            Self::Disabled => "D".to_owned(),
            Self::Selected(names) => {
                if names.len() < 2
                    || names.len() > 256
                    || names
                        .iter()
                        .any(|n| n.is_empty() || n.len() > 256 || n.chars().any(char::is_control))
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid MIDI selection",
                    ));
                }
                format!(
                    "S\t{}",
                    names
                        .iter()
                        .map(|n| n.bytes().map(|b| format!("{b:02x}")).collect::<String>())
                        .collect::<Vec<_>>()
                        .join("\t")
                )
            }
            Self::Named(name) => {
                if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid MIDI source name",
                    ));
                }
                format!(
                    "N\t{}",
                    name.bytes().map(|b| format!("{b:02x}")).collect::<String>()
                )
            }
        };
        Ok(format!("OMIDI1\n{encoded}\n"))
    }

    pub fn save_changes(&self, path: &Path, previous: &Self) -> io::Result<()> {
        crate::persistence::update_value(
            path,
            262144,
            Self::decode,
            |stored: &mut Self| crate::persistence::merge_field(stored, previous, self),
            Self::encode,
        )
        .map(|_| ())
    }

    #[cfg(test)]
    fn save(&self, path: &Path) -> io::Result<()> {
        self.save_changes(path, &Self::load(path))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_is_stable_by_name_and_rejects_bad_data() {
        let dir = std::env::temp_dir().join(format!("osynth-midi-pref-{}", std::process::id()));
        let path = dir.join("settings.tsv");
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(Mode::load(&path), Mode::All);
        for mode in [
            Mode::Disabled,
            Mode::Named("Clavier Étage / PIANO".into()),
            Mode::Selected(BTreeSet::from(["A / A".into(), "B / B".into()])),
            Mode::All,
        ] {
            mode.save(&path).unwrap();
            assert_eq!(Mode::load(&path), mode);
        }
        let only = Mode::Named("ABC / Port 1".into());
        assert!(only.accepts("ABC / Port 1"));
        assert!(!only.accepts("ABC / Port 2"));
        assert!(!Mode::Disabled.accepts("ABC / Port 1"));
        assert!(Mode::All.accepts("ABC / Port 2"));
        assert!(Mode::Named("".into()).save(&path).is_err());
        fs::write(&path, "OMIDI1\nN\tffff\n").unwrap();
        assert_eq!(Mode::load(&path), Mode::All);
        fs::write(&path, "OMIDI1\nD\nextraneous\n").unwrap();
        assert_eq!(Mode::load(&path), Mode::All);
        let _ = fs::remove_dir_all(dir);
    }
}

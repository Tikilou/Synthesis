// SPDX-License-Identifier: AGPL-3.0-only
//! Per-named ALSA input volume and note range. Defaults to the full keyboard
//! at 100% input velocity, independently of global FluidSynth gain.
use crate::persistence::Snapshot;
use std::collections::BTreeMap;
#[cfg(test)]
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
const VERSION: &str = "OMIDIDEV1";
const MAX_SIZE: u64 = 64 * 1024;
const MAX_ENTRIES: usize = 128;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceSettings {
    pub volume: u8,
    pub low: u8,
    pub high: u8,
}
impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            volume: 100,
            low: 0,
            high: 127,
        }
    }
}
impl DeviceSettings {
    pub fn valid(&self) -> bool {
        self.volume <= 200 && self.low <= self.high && self.high <= 127
    }
    pub fn note_on(&self, pitch: u8, velocity: u8) -> Option<u8> {
        if !self.valid()
            || pitch < self.low
            || pitch > self.high
            || velocity == 0
            || velocity > 127
            || self.volume == 0
        {
            None
        } else {
            Some(crate::native_midi_routing::scale_attack_velocity(
                velocity,
                u16::from(self.volume),
            ))
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profiles {
    settings: BTreeMap<String, DeviceSettings>,
}
impl Profiles {
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("midi_devices.tsv")
    }
    pub fn get(&self, name: &str) -> DeviceSettings {
        self.settings.get(name).copied().unwrap_or_default()
    }
    pub fn set(&mut self, name: &str, settings: DeviceSettings) -> io::Result<()> {
        if name.is_empty()
            || name.len() > 256
            || name.chars().any(char::is_control)
            || !settings.valid()
            || (!self.settings.contains_key(name) && self.settings.len() >= MAX_ENTRIES)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid device profile",
            ));
        }
        if settings == DeviceSettings::default() {
            self.settings.remove(name);
        } else {
            self.settings.insert(name.to_owned(), settings);
        }
        Ok(())
    }
    pub fn load(path: &Path) -> Self {
        let snapshot = Snapshot::load(path, MAX_SIZE, &[VERSION], None);
        snapshot.text().and_then(Self::parse).unwrap_or_default()
    }
    fn parse(data: &str) -> Option<Self> {
        let mut lines = data.lines();
        if lines.next() != Some(VERSION) {
            return None;
        }
        let mut found = Self::default();
        for (index, line) in lines.enumerate() {
            if line.len() > 1024 || index >= MAX_ENTRIES {
                return None;
            }
            let cells: Vec<_> = line.split('\t').collect();
            let [encoded, v, lo, hi] = cells.as_slice() else {
                return None;
            };
            let name = decode(encoded)?;
            let (volume, low, high) = (v.parse().ok()?, lo.parse().ok()?, hi.parse().ok()?);
            if found.settings.contains_key(&name) {
                return None;
            }
            found
                .set(&name, DeviceSettings { volume, low, high })
                .ok()?;
        }
        Some(found)
    }

    /// Commit a change to the selected device against the displayed value.
    /// Changes to other devices are merged; stale changes to this device
    /// are refused so an old keyboard range cannot overwrite a new one.
    pub fn update(&self, path: &Path, name: &str, settings: DeviceSettings) -> io::Result<Self> {
        let mut snapshot = Snapshot::load(path, MAX_SIZE, &[VERSION], None);
        let mut current = match &snapshot {
            Snapshot::Missing => Self::default(),
            Snapshot::Present(data) => Self::parse(data)
                .ok_or_else(|| io::Error::other("Profil MIDI illisible ; original conservé"))?,
            Snapshot::Unreadable => {
                return Err(io::Error::other(
                    "Profil MIDI illisible ; original conservé",
                ));
            }
        };
        crate::persistence::ensure_current(&current.get(name), &self.get(name))?;
        current.set(name, settings)?;
        current.save_snapshot(path, &mut snapshot)?;
        Ok(current)
    }

    #[cfg(test)]
    fn save(&self, path: &Path) -> io::Result<()> {
        let mut snapshot = Snapshot::load(path, MAX_SIZE, &[VERSION], None);
        self.save_snapshot(path, &mut snapshot)
    }

    fn save_snapshot(&self, path: &Path, snapshot: &mut Snapshot) -> io::Result<()> {
        if self.settings.len() > MAX_ENTRIES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "too many MIDI devices",
            ));
        }
        snapshot.replace(path, MAX_SIZE, |f| {
            writeln!(f, "{VERSION}")?;
            for (name, settings) in &self.settings {
                if name.len() > 256 || !settings.valid() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid MIDI device entry",
                    ));
                }
                writeln!(
                    f,
                    "{}\t{}\t{}\t{}",
                    encode(name),
                    settings.volume,
                    settings.low,
                    settings.high
                )?;
            }
            Ok(())
        })
    }
}
fn encode(s: &str) -> String {
    s.as_bytes().iter().map(|c| format!("{c:02x}")).collect()
}
fn decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || bytes.len() > 512 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let name = crate::persistence::decode_hex(raw)?;
    if name.is_empty() || name.chars().any(char::is_control) {
        None
    } else {
        Some(name)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audit_regression_midi_profile_write_limit() {
        let dir =
            std::env::temp_dir().join(format!("osynth-audit-midi-limit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("midi.tsv");
        let mut p = Profiles::default();
        let settings = DeviceSettings {
            volume: 99,
            low: 100,
            high: 127,
        };
        p.set("original", settings).unwrap();
        p.save(&path).unwrap();
        let original = fs::read(&path).unwrap();
        let mut full = Profiles::default();
        for i in 0..128 {
            full.set(&format!("{i:03}{}", "a".repeat(253)), settings)
                .unwrap();
        }
        assert!(full.save(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn audit_regression_midi_profiles_merge_independent_devices() {
        let dir =
            std::env::temp_dir().join(format!("osynth-audit-midi-merge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("midi.tsv");
        let a = Profiles::load(&path);
        let b = Profiles::load(&path);
        let settings = DeviceSettings {
            volume: 80,
            ..DeviceSettings::default()
        };
        let _ = a.update(&path, "A", settings).unwrap();
        let merged = b.update(&path, "B", settings).unwrap();
        assert_eq!(merged.get("A"), settings);
        assert_eq!(merged.get("B"), settings);
        assert!(b.update(&path, "A", DeviceSettings::default()).is_err());
        fs::write(&path, "OMIDIDEV1\ninvalid\n").unwrap();
        assert!(merged.update(&path, "A", settings).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "OMIDIDEV1\ninvalid\n");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn volume_and_range_filter_velocity_and_leave_defaults() {
        let p = DeviceSettings {
            volume: 35,
            low: 60,
            high: 72,
        };
        assert_eq!(p.note_on(59, 100), None);
        assert_eq!(p.note_on(73, 100), None);
        assert_eq!(p.note_on(60, 100), Some(35));
        assert_eq!(p.note_on(72, 1), Some(1));
        assert_eq!(DeviceSettings::default().note_on(72, 127), Some(127));
        assert_eq!(DeviceSettings { volume: 0, ..p }.note_on(62, 100), None);
        assert!(
            !DeviceSettings {
                low: 98,
                high: 12,
                ..p
            }
            .valid()
        );
    }
    #[test]
    fn native_input_gain_and_explicit_linux_mute() {
        let settings = DeviceSettings {
            volume: 150,
            ..Default::default()
        };
        assert!(settings.valid());
        assert_eq!(settings.note_on(60, 40), Some(123));
        assert_eq!(settings.note_on(60, 127), Some(127));
        assert_eq!(settings.note_on(60, 0), None);
        assert_eq!(settings.note_on(60, 128), None);
        assert_eq!(
            DeviceSettings {
                volume: 35,
                ..settings
            }
            .note_on(60, 99),
            Some(34)
        );
        assert_eq!(
            DeviceSettings {
                volume: 0,
                ..settings
            }
            .note_on(60, 99),
            None
        );
        assert!(
            !DeviceSettings {
                volume: 201,
                ..settings
            }
            .valid()
        );
        let mut profiles = Profiles::default();
        profiles.set("Gain test", settings).unwrap();
        let dir =
            std::env::temp_dir().join(format!("osyn-native-input-gain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("gain.tsv");
        profiles.save(&path).unwrap();
        assert_eq!(Profiles::load(&path).get("Gain test"), settings);
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn profiles_persist_utf8_without_affecting_other_keyboards() {
        let dir = std::env::temp_dir().join(format!("osynth-midi-dev-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("midi.tsv");
        let mut p = Profiles::default();
        let settings = DeviceSettings {
            volume: 70,
            low: 36,
            high: 96,
        };
        p.set("Piano Étage / USB", settings).unwrap();
        p.save(&path).unwrap();
        let restored = Profiles::load(&path);
        assert_eq!(restored.get("Piano Étage / USB"), settings);
        assert_eq!(restored.get("Autre clavier"), DeviceSettings::default());
        assert!(p.set("bad\nname", settings).is_err());
        assert!(
            p.set(
                "Piano Étage / USB",
                DeviceSettings {
                    low: 90,
                    high: 80,
                    ..settings
                }
            )
            .is_err()
        );
        fs::write(&path, "OMIDIDEV1\naaaa\t300\t0\t127\n").unwrap();
        assert_eq!(Profiles::load(&path), Profiles::default());
        p.set("Piano Étage / USB", DeviceSettings::default())
            .unwrap();
        assert_eq!(p.get("Piano Étage / USB"), DeviceSettings::default());
        let _ = fs::remove_dir_all(dir);
    }
}

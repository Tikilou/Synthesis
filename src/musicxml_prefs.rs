// SPDX-License-Identifier: AGPL-3.0-only
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::{fs, io};

pub const TAG: &str = "OSMXML1";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub split_voices: bool,
    pub distribute_track_channels: bool,
}
pub fn default_path() -> PathBuf {
    crate::app_paths::state_file("musicxml-prefs.tsv")
}
impl Default for Preferences {
    fn default() -> Self {
        Self::DEFAULT
    }
}
impl Preferences {
    /// MusicXML.SplitVoices is disabled by default.
    pub const DEFAULT: Preferences = Preferences {
        split_voices: false,
        distribute_track_channels: true,
    };
    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 4096, Self::decode)
    }
    fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let line = lines.next()?;
        let fields = line.strip_prefix(TAG)?.strip_prefix('\t')?;
        if lines.next().is_some() {
            return None;
        }
        let mut prefs = Self::DEFAULT;
        for field in fields.split('\t') {
            match field.split_once('=') {
                Some(("split_voices", "1")) => prefs.split_voices = true,
                Some(("split_voices", "0")) => prefs.split_voices = false,
                Some(("distribute_track_channels", "1")) => prefs.distribute_track_channels = true,
                Some(("distribute_track_channels", "0")) => prefs.distribute_track_channels = false,
                _ => {}
            }
        }
        Some(prefs)
    }
    #[cfg(test)]
    pub fn save(&self, path: &Path) -> io::Result<()> {
        crate::persistence::update_value(
            path,
            4096,
            Self::decode,
            |stored: &mut Self| {
                *stored = *self;
                Ok(())
            },
            |stored| {
                Ok(format!(
                    "{TAG}\tsplit_voices={}\tdistribute_track_channels={}\n",
                    u8::from(stored.split_voices),
                    u8::from(stored.distribute_track_channels)
                ))
            },
        )
        .map(|_| ())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("osyn-mxml-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
    #[test]
    fn split_voices_is_off_by_default_like_the_original_registry() {
        let dir = dir("off");
        let path = dir.join("musicxml-prefs.tsv");
        let default = Preferences::load(&path);
        assert!(!default.split_voices);
        assert!(default.distribute_track_channels);
        fs::write(&path, "OSMXML1\tautre=1\n").unwrap();
        assert!(!Preferences::load(&path).split_voices);
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn split_voices_round_trips_through_the_state_file() {
        let dir = dir("rt");
        let path = dir.join("musicxml-prefs.tsv");
        let prefs = Preferences {
            split_voices: true,
            distribute_track_channels: false,
        };
        prefs.save(&path).unwrap();
        assert!(Preferences::load(&path).split_voices);
        assert!(!Preferences::load(&path).distribute_track_channels);
        Preferences::DEFAULT.save(&path).unwrap();
        let default = Preferences::load(&path);
        assert!(!default.split_voices);
        assert!(default.distribute_track_channels, "défaut original actif");
        let _ = fs::remove_dir_all(dir);
    }
}

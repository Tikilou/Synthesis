// SPDX-License-Identifier: AGPL-3.0-only
//! Playback pointer auto-hide preference and idle policy.
#[cfg(test)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const HIDE_AFTER: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub auto_hide: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        // Enable automatic cursor hiding by default.
        Self { auto_hide: true }
    }
}

impl Preferences {
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("cursor.tsv")
    }

    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 32, Self::decode)
    }

    fn decode(data: &str) -> Option<Self> {
        match data {
            "OSCUR1\n1\n" => Some(Self { auto_hide: true }),
            "OSCUR1\n0\n" => Some(Self { auto_hide: false }),
            _ => None,
        }
    }

    pub fn save_changes(&self, path: &Path, previous: &Self) -> io::Result<()> {
        crate::persistence::update_value(
            path,
            32,
            Self::decode,
            |stored: &mut Self| {
                crate::persistence::merge_field(
                    &mut stored.auto_hide,
                    &previous.auto_hide,
                    &self.auto_hide,
                )?;
                Ok(())
            },
            |stored| Ok(format!("OSCUR1\n{}\n", u8::from(stored.auto_hide))),
        )
        .map(|_| ())
    }

    #[cfg(test)]
    fn save(&self, path: &Path) -> io::Result<()> {
        self.save_changes(path, &Self::load(path))
    }
}

pub fn should_hide(auto_hide: bool, on_play_screen: bool, idle: Duration) -> bool {
    auto_hide && on_play_screen && idle >= HIDE_AFTER
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_hides_at_three_seconds_only_on_play_when_enabled() {
        assert!(!should_hide(
            true,
            true,
            HIDE_AFTER - Duration::from_nanos(1)
        ));
        assert!(should_hide(true, true, HIDE_AFTER));
        assert!(should_hide(
            true,
            true,
            HIDE_AFTER + Duration::from_secs(10)
        ));
        assert!(!should_hide(
            false,
            true,
            HIDE_AFTER + Duration::from_secs(1)
        ));
        assert!(!should_hide(
            true,
            false,
            HIDE_AFTER + Duration::from_secs(1)
        ));
    }

    #[test]
    fn cursor_preference_defaults_enabled_and_roundtrips() {
        let path = std::env::temp_dir().join(format!("osynth-cursor-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        assert_eq!(Preferences::load(&path), Preferences::default());
        let disabled = Preferences { auto_hide: false };
        disabled.save(&path).unwrap();
        assert_eq!(Preferences::load(&path), disabled);
        Preferences::default().save(&path).unwrap();
        assert_eq!(Preferences::load(&path), Preferences::default());
        fs::write(&path, "OSCUR1\ninvalid\n").unwrap();
        assert_eq!(Preferences::load(&path), Preferences::default());
        let _ = fs::remove_file(path);
    }
}

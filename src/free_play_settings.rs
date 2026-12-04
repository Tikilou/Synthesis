// SPDX-License-Identifier: AGPL-3.0-only
//! Persist the most recently used Free Play tempo.
#[cfg(test)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const HEADER: &str = "OFREEPLAY1";
const MIN_STEP: u8 = 1;
const MAX_STEP: u8 = 12;

/// Tempo in quarter-BPM steps: 1 = 25 BPM, 4 = 100 BPM, 12 = 300 BPM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Settings {
    step: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self { step: 4 }
    }
}

impl Settings {
    pub(crate) fn default_path() -> PathBuf {
        crate::app_paths::state_file("free_play_settings.tsv")
    }

    pub(crate) fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 64, Self::decode)
    }
    fn decode(contents: &str) -> Option<Self> {
        let mut lines = contents.lines();
        let (Some(HEADER), Some(raw), None) = (lines.next(), lines.next(), lines.next()) else {
            return None;
        };
        let step = raw.parse::<u8>().ok()?;
        (MIN_STEP..=MAX_STEP)
            .contains(&step)
            .then_some(Self { step })
    }

    pub(crate) fn factor(self) -> f64 {
        f64::from(self.step) / 4.
    }

    pub(crate) fn bpm(self) -> u32 {
        u32::from(self.step) * 25
    }

    pub(crate) fn from_factor(factor: f64) -> Self {
        let step = (factor.clamp(0.25, 3.) * 4.).round() as u8;
        Self {
            step: step.clamp(MIN_STEP, MAX_STEP),
        }
    }

    pub(crate) fn save_changes(&self, path: &Path, previous: &Self) -> io::Result<()> {
        crate::persistence::update_value(
            path,
            64,
            Self::decode,
            |stored: &mut Self| {
                if stored != previous && stored != self {
                    return Err(io::Error::other(
                        "Tempo modifié dans une autre fenêtre ; rouvrez la fenêtre.",
                    ));
                }
                *stored = *self;
                Ok(())
            },
            |stored| {
                if !(MIN_STEP..=MAX_STEP).contains(&stored.step) {
                    return Err(io::Error::other("invalid Free Play tempo"));
                }
                Ok(format!("{HEADER}\n{}\n", stored.step))
            },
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
    fn tempo_roundtrips_bounds_and_invalid_files_default_safely() {
        let dir = std::env::temp_dir().join(format!("osynth-free-play-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("settings.tsv");
        assert_eq!(Settings::load(&path), Settings::default());
        for step in [1, 4, 7, 12] {
            let settings = Settings { step };
            settings.save(&path).unwrap();
            assert_eq!(Settings::load(&path), settings);
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "OFREEPLAY1\n12\n");
        for contents in [
            "",
            "OFREEPLAY1\n0\n",
            "OFREEPLAY1\n13\n",
            "OFREEPLAY1\nNaN\n",
            "OFREEPLAY1\n4\nextra\n",
            "OTHER\n4\n",
        ] {
            fs::write(&path, contents).unwrap();
            assert_eq!(Settings::load(&path), Settings::default(), "{contents:?}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn audit_regression_free_play_retry_preserves_durable_baseline() {
        let dir = std::env::temp_dir().join(format!("osyn-tempo-retry-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tempo.tsv");
        let initial = Settings::default();
        let next = Settings::from_factor(1.5);
        fs::write(&path, "corrupt").unwrap();
        assert!(next.save_changes(&path, &initial).is_err());
        fs::remove_file(&path).unwrap();
        next.save_changes(&path, &initial).unwrap();
        assert_eq!(Settings::load(&path), next);
        assert!(initial.save_changes(&path, &initial).is_err());
        assert_eq!(Settings::load(&path), next);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn factor_conversion_matches_quarter_bpm_controls() {
        assert_eq!(Settings::from_factor(0.25).factor(), 0.25);
        assert_eq!(Settings::from_factor(1.).factor(), 1.);
        assert_eq!(Settings::from_factor(1.75).factor(), 1.75);
        assert_eq!(Settings::from_factor(4.).factor(), 3.);
        assert_eq!(Settings::default().bpm(), 100);
        assert_eq!(Settings::from_factor(1.25).bpm(), 125);
        assert_eq!(Settings::from_factor(0.25).bpm(), 25);
        assert_eq!(Settings::from_factor(3.).bpm(), 300);
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Global practice repeat settings, distinct from per-song loop bounds.
//! Repeat delay and error limits are independent preferences.
#[cfg(test)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const HEADER_V1: &str = "OLOOPSET1";
const HEADER_V2: &str = "OLOOPSET2";
const MAX_BYTES: u64 = 128;

pub(crate) const MAX_DELAY: u8 = 8;
pub(crate) const MAX_ERRORS: u8 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Silence before each replay (wall-clock seconds).
    pub delay: u8,
    /// 0 disables forced restart; 1..=30 errors before restart.
    pub max_errors: u8,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            delay: 2,
            max_errors: 0,
        }
    }
}

impl Settings {
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("loop_settings.tsv")
    }
    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, MAX_BYTES, Self::decode)
    }
    fn decode(data: &str) -> Option<Self> {
        let lines: Vec<&str> = data.lines().collect();
        match *lines.as_slice() {
            [HEADER_V1, delay] => Some(Self {
                delay: parse_slider(delay, MAX_DELAY)?,
                max_errors: 0,
            }),
            [HEADER_V2, delay, max_errors] => Some(Self {
                delay: parse_slider(delay, MAX_DELAY)?,
                max_errors: parse_slider(max_errors, MAX_ERRORS)?,
            }),
            _ => None,
        }
    }
    pub fn save_changes(&self, path: &Path, previous: &Self) -> io::Result<()> {
        crate::persistence::update_value(
            path,
            MAX_BYTES,
            Self::decode,
            |stored: &mut Self| {
                crate::persistence::merge_field(&mut stored.delay, &previous.delay, &self.delay)?;
                crate::persistence::merge_field(
                    &mut stored.max_errors,
                    &previous.max_errors,
                    &self.max_errors,
                )?;
                Ok(())
            },
            |stored| {
                if stored.delay > MAX_DELAY || stored.max_errors > MAX_ERRORS {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid loop options",
                    ));
                }
                Ok(format!(
                    "{HEADER_V2}\n{}\n{}\n",
                    stored.delay, stored.max_errors
                ))
            },
        )
        .map(|_| ())
    }

    #[cfg(test)]
    fn save(&self, path: &Path) -> io::Result<()> {
        self.save_changes(path, &Self::load(path))
    }
}
fn parse_slider(raw: &str, max: u8) -> Option<u8> {
    raw.parse::<u8>().ok().filter(|&n| n <= max)
}

/// Number of wrong inputs in the current passage of the active loop.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mistakes {
    count: u8,
}
impl Mistakes {
    pub fn count(&self) -> u8 {
        self.count
    }
    pub fn reset(&mut self) {
        self.count = 0;
    }
    /// Returns true exactly when the configured maximum is reached.
    pub fn wrong_note(&mut self, settings: Settings, active: bool) -> bool {
        self.add(settings, active, 1)
    }
    /// Count note errors and timed-out notes in one bounded operation.
    pub fn add(&mut self, settings: Settings, active: bool, amount: u32) -> bool {
        if !active || settings.max_errors == 0 || amount == 0 {
            return false;
        }
        self.count = self
            .count
            .saturating_add(amount.min(u32::from(u8::MAX)) as u8);
        if self.count >= settings.max_errors {
            self.reset();
            true
        } else {
            false
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v1_migration_restart_and_corrupt_files() {
        let dir = std::env::temp_dir().join(format!("osynth-loop-global-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("settings.tsv");
        assert_eq!(Settings::load(&path), Settings::default());
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "OLOOPSET1\n5\n").unwrap();
        assert_eq!(
            Settings::load(&path),
            Settings {
                delay: 5,
                max_errors: 0
            }
        );
        Settings {
            delay: 5,
            max_errors: 3,
        }
        .save(&path)
        .unwrap();
        assert_eq!(
            Settings::load(&path),
            Settings {
                delay: 5,
                max_errors: 3
            }
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "OLOOPSET2\n5\n3\n");
        assert!(
            Settings {
                delay: 9,
                max_errors: 0
            }
            .save(&path)
            .is_err()
        );
        assert!(
            Settings {
                delay: 1,
                max_errors: MAX_ERRORS + 1
            }
            .save(&path)
            .is_err()
        );
        assert_eq!(Settings::load(&path).max_errors, 3);
        for value in [
            "OLOOPSET2\nNaN\n1\n",
            "OLOOPSET2\n1\n99\n",
            "OLOOPSET2\n1\n2\nextra\n",
            "OLOOPSET1\n99\n",
        ] {
            fs::write(&path, value).unwrap();
            assert_eq!(Settings::load(&path).max_errors, 0);
        }
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn reference_loop_defaults_and_full_error_range() {
        assert_eq!(
            Settings::default(),
            Settings {
                delay: 2,
                max_errors: 0
            }
        );
        for n in 0..=MAX_ERRORS {
            assert_eq!(
                Settings::decode(&format!("OLOOPSET2\n8\n{n}\n")),
                Some(Settings {
                    delay: 8,
                    max_errors: n
                })
            );
        }
        assert!(Settings::decode("OLOOPSET2\n8\n31\n").is_none());
        assert!(Settings::decode("OLOOPSET2\n9\n30\n").is_none());
        let config = Settings {
            delay: 2,
            max_errors: MAX_ERRORS,
        };
        let mut mistakes = Mistakes::default();
        assert!(!mistakes.add(config, true, 29));
        assert_eq!(mistakes.count(), 29);
        assert!(mistakes.wrong_note(config, true));
        assert_eq!(mistakes.count(), 0);
    }

    #[test]
    fn multiple_missed_notes_can_trip_threshold_once_and_recital_is_excluded() {
        let config = Settings {
            delay: 2,
            max_errors: 3,
        };
        let mut count = Mistakes::default();
        assert!(!count.add(config, true, 2));
        assert_eq!(count.count(), 2);
        assert!(count.add(config, true, 4));
        assert_eq!(count.count(), 0);
        assert!(!count.add(config, false, 4));
        assert_eq!(count.count(), 0);
        assert!(!count.add(config, true, 0));
        assert_eq!(count.count(), 0);
    }
    #[test]
    fn counter_restarts_at_threshold_but_only_in_active_exercise() {
        let settings = Settings {
            delay: 1,
            max_errors: 3,
        };
        let mut errors = Mistakes::default();
        assert!(!errors.wrong_note(settings, false));
        assert_eq!(errors.count(), 0);
        assert!(!errors.wrong_note(settings, true));
        assert!(!errors.wrong_note(settings, true));
        assert_eq!(errors.count(), 2);
        assert!(errors.wrong_note(settings, true));
        assert_eq!(errors.count(), 0);
        assert!(!errors.wrong_note(settings, true));
        errors.reset();
        assert_eq!(errors.count(), 0);
        assert!(!errors.wrong_note(
            Settings {
                delay: 0,
                max_errors: 0
            },
            true
        ));
        assert_eq!(errors.count(), 0);
    }
}

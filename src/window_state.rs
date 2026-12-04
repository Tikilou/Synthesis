// SPDX-License-Identifier: AGPL-3.0-only
//! Persist only the last windowed client size. Fullscreen resolution is a
//! presentation mode and must never replace the saved window geometry.
#[cfg(test)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub width: i32,
    pub height: i32,
}
impl Default for Geometry {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 768,
        }
    }
}
impl Geometry {
    pub fn valid(width: i32, height: i32) -> Option<Self> {
        ((640..=6000).contains(&width) && (480..=4000).contains(&height))
            .then_some(Self { width, height })
    }
    pub fn state_path() -> PathBuf {
        crate::app_paths::state_file("window.tsv")
    }
    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 64, Self::decode)
    }
    fn decode(data: &str) -> Option<Self> {
        let mut values = data.split_whitespace();
        let width = values.next()?.parse().ok()?;
        let height = values.next()?.parse().ok()?;
        if values.next().is_some() {
            return None;
        }
        Self::valid(width, height)
    }
    pub fn save(self, path: &Path) -> io::Result<()> {
        let valid = Self::valid(self.width, self.height)
            .ok_or_else(|| io::Error::other("invalid window geometry"))?;
        // The last closed window intentionally supplies the next geometry.
        crate::persistence::update_value(
            path,
            64,
            Self::decode,
            |stored: &mut Self| {
                *stored = valid;
                Ok(())
            },
            |stored| Ok(format!("{} {}\n", stored.width, stored.height)),
        )
        .map(|_| ())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn geometry_roundtrips_and_invalid_data_is_ignored() {
        let path = std::env::temp_dir().join(format!("osynth-window-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        assert_eq!(Geometry::load(&path), Geometry::default());
        Geometry {
            width: 1280,
            height: 720,
        }
        .save(&path)
        .unwrap();
        assert_eq!(
            Geometry::load(&path),
            Geometry {
                width: 1280,
                height: 720
            }
        );
        fs::write(&path, "99999 2\n").unwrap();
        assert_eq!(Geometry::load(&path), Geometry::default());
        fs::write(&path, "800 600 unexpected\n").unwrap();
        assert_eq!(Geometry::load(&path), Geometry::default());
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn geometry_rejects_unsafe_sizes() {
        assert_eq!(
            Geometry::valid(640, 480),
            Some(Geometry {
                width: 640,
                height: 480
            })
        );
        assert_eq!(
            Geometry::valid(6000, 4000),
            Some(Geometry {
                width: 6000,
                height: 4000
            })
        );
        assert_eq!(Geometry::valid(1, 768), None);
        assert_eq!(Geometry::valid(7000, 768), None);
        assert!(
            Geometry {
                width: 0,
                height: 0
            }
            .save(&std::env::temp_dir().join("invalid-window.tsv"))
            .is_err()
        );
    }
}

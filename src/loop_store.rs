// SPDX-License-Identifier: AGPL-3.0-only
//! Song-specific persisted playback loop bounds. The source identity is checked
//! in addition to the stable filename hash, and all writes are atomic.
use crate::looping::Controls;
use crate::persistence::{Snapshot, encode_hex};
#[cfg(test)]
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const HEADER: &str = "OLOOP1";
const MAX_BYTES: u64 = 32_768;
const MAX_SOURCE: usize = 8192;

fn identity(source: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in source.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
fn parse_bound(line: &str, duration: f64, is_start: bool) -> Option<Option<f64>> {
    if line == "-" {
        return Some(None);
    }
    let at: f64 = line.parse().ok()?;
    if !at.is_finite() || at < 0. || at > duration || (is_start && at >= duration) {
        return None;
    }
    Some(Some(at))
}
fn valid(controls: Controls, duration: f64) -> bool {
    if !duration.is_finite() || duration <= 0. {
        return false;
    }
    let start = controls.start;
    let end = controls.end;
    start.is_none_or(|v| v.is_finite() && v >= 0. && v < duration)
        && end.is_none_or(|v| v.is_finite() && v > 0. && v <= duration)
}

pub struct LoopStore {
    source: String,
    path: PathBuf,
    snapshot: Snapshot,
    duration: f64,
}
impl LoopStore {
    pub fn default_dir() -> PathBuf {
        crate::app_paths::state_file("loops")
    }
    pub fn load(source: &str, duration: f64, dir: &Path) -> (Self, Controls) {
        let path = dir.join(format!("{}.tsv", identity(source)));
        let snapshot = Snapshot::load(&path, MAX_BYTES, &[HEADER], Some(&encode_hex(source)));
        let store = Self {
            source: source.into(),
            path,
            snapshot,
            duration,
        };
        let mut controls = Controls::default();
        if source.len() > MAX_SOURCE || !duration.is_finite() || duration <= 0. {
            return (store, controls);
        }
        let Some(data) = store.snapshot.text() else {
            return (store, controls);
        };
        let lines: Vec<_> = data.lines().collect();
        if lines.len() != 4 || lines[0] != HEADER || lines[1] != encode_hex(source) {
            return (store, controls);
        }
        if let (Some(start), Some(end)) = (
            parse_bound(lines[2], duration, true),
            parse_bound(lines[3], duration, false),
        ) {
            controls.start = start;
            controls.end = end;
        }
        (store, controls)
    }
    pub fn save(&mut self, controls: Controls) -> io::Result<()> {
        if self.source.len() > MAX_SOURCE || !valid(controls, self.duration) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid loop bounds",
            ));
        }
        self.snapshot.replace(&self.path, MAX_BYTES, |f| {
            writeln!(f, "{HEADER}")?;
            writeln!(f, "{}", encode_hex(&self.source))?;
            writeln!(
                f,
                "{}",
                controls.start.map_or("-".into(), |v| format!("{v:.9}"))
            )?;
            writeln!(
                f,
                "{}",
                controls.end.map_or("-".into(), |v| format!("{v:.9}"))
            )?;
            Ok(())
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn test_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "opensynthesia-loops-{}-{label}",
            std::process::id()
        ))
    }
    #[test]
    fn audit_regression_loop_conflict() {
        let dir = test_dir("audit-conflict");
        let _ = fs::remove_dir_all(&dir);
        let (mut a, _) = LoopStore::load("song", 20., &dir);
        let (mut b, _) = LoopStore::load("song", 20., &dir);
        let controls = Controls {
            start: Some(2.),
            end: Some(12.),
        };
        a.save(controls).unwrap();
        assert!(b.save(Controls::default()).is_err());
        assert_eq!(LoopStore::load("song", 20., &dir).1, controls);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn loops_survive_restart_and_are_song_specific() {
        let dir = test_dir("restart");
        let _ = fs::remove_dir_all(&dir);
        let (mut store, empty) = LoopStore::load("a/notes.mid", 20., &dir);
        assert_eq!(empty, Controls::default());
        let c = Controls {
            start: Some(2.125),
            end: Some(12.875),
        };
        store.save(c).unwrap();
        assert_eq!(LoopStore::load("a/notes.mid", 20., &dir).1, c);
        assert_eq!(LoopStore::load("b/notes.mid", 20., &dir).1, empty);
        let (_, shortened) = LoopStore::load("a/notes.mid", 10., &dir);
        assert_eq!(shortened, empty);
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn incomplete_controls_and_clear_survive_restart() {
        let dir = test_dir("partial");
        let _ = fs::remove_dir_all(&dir);
        let (mut store, _) = LoopStore::load("a", 10., &dir);
        store
            .save(Controls {
                start: Some(3.),
                end: None,
            })
            .unwrap();
        assert_eq!(LoopStore::load("a", 10., &dir).1.start, Some(3.));
        store.save(Controls::default()).unwrap();
        assert_eq!(LoopStore::load("a", 10., &dir).1, Controls::default());
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn tampering_nonfinite_bounds_or_invalid_duration_are_rejected() {
        let dir = test_dir("defensive");
        let _ = fs::remove_dir_all(&dir);
        let (mut store, _) = LoopStore::load("test", 30., &dir);
        assert!(
            store
                .save(Controls {
                    start: Some(f64::NAN),
                    end: None
                })
                .is_err()
        );
        assert!(
            store
                .save(Controls {
                    start: None,
                    end: Some(31.)
                })
                .is_err()
        );
        store
            .save(Controls {
                start: Some(3.),
                end: Some(9.),
            })
            .unwrap();
        fs::write(&store.path, "OLOOP1\nWRONG\n3\n9\n").unwrap();
        assert_eq!(LoopStore::load("test", 30., &dir).1, Controls::default());
        fs::write(
            &store.path,
            format!("{HEADER}\n{}\nNaN\n9\n", encode_hex("test")),
        )
        .unwrap();
        assert_eq!(LoopStore::load("test", 30., &dir).1, Controls::default());
        fs::write(
            &store.path,
            format!("{HEADER}\n{}\n3\n9\nextra\n", encode_hex("test")),
        )
        .unwrap();
        assert_eq!(LoopStore::load("test", 30., &dir).1, Controls::default());
        let _ = fs::remove_dir_all(dir);
    }
}

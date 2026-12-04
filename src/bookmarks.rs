// SPDX-License-Identifier: AGPL-3.0-only
//! Persistent song-specific bookmarks and previous/next navigation.
//! Song identities accompany times to detect collisions and malformed records.
//! Writes use atomic rename.
use crate::persistence::Snapshot;
#[cfg(test)]
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
const HEADER: &str = "OMARK1";
const MAX_BYTES: u64 = 65536;
const MAX_MARKS: usize = 256;
const EPSILON: f64 = 0.15;

/// Build the timeline used by the previous/next bookmark actions from the
/// bookmark sources currently visible in the playback overlay.
pub fn navigation_points(
    user: &[f64],
    midi_markers: &[f64],
    metadata: &[f64],
    key_signatures: &[f64],
    visible: [bool; 4],
) -> Vec<f64> {
    let sources = [user, midi_markers, metadata, key_signatures];
    let mut points = sources
        .iter()
        .zip(visible)
        .filter(|(_, is_visible)| *is_visible)
        .flat_map(|(points, _)| points.iter().copied())
        .filter(|at| at.is_finite() && *at >= 0.)
        .collect::<Vec<_>>();
    points.sort_by(f64::total_cmp);
    points.dedup_by(|a, b| (*a - *b).abs() <= 1e-6);
    points
}

pub fn previous_point(points: &[f64], at: f64) -> Option<f64> {
    points.iter().copied().rev().find(|p| *p < at - EPSILON)
}

pub fn next_point(points: &[f64], at: f64) -> Option<f64> {
    points.iter().copied().find(|p| *p > at + EPSILON)
}

fn identity(source: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in source.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        out.push_str(&format!("{b:02x}"));
    }
    out
}
#[derive(Debug, Clone)]
pub struct Bookmarks {
    source: String,
    path: PathBuf,
    snapshot: Snapshot,
    duration: f64,
    points: Vec<f64>,
}
impl Bookmarks {
    pub fn default_dir() -> PathBuf {
        crate::app_paths::state_file("bookmarks")
    }
    pub fn load(source: &str, duration: f64, dir: &Path) -> Self {
        let path = dir.join(format!("{}.tsv", identity(source)));
        let snapshot = Snapshot::load(&path, MAX_BYTES, &[HEADER], Some(&encode(source)));
        let mut result = Self {
            source: source.into(),
            path,
            snapshot,
            duration: duration.max(0.),
            points: Vec::new(),
        };
        if !duration.is_finite() || duration <= 0. || source.len() > 8192 {
            return result;
        }
        let Some(data) = result.snapshot.text().map(str::to_owned) else {
            return result;
        };
        let mut lines = data.lines();
        if lines.next() != Some(HEADER) || lines.next() != Some(encode(source).as_str()) {
            return result;
        }
        for line in lines.take(MAX_MARKS) {
            let Ok(value) = line.parse::<f64>() else {
                continue;
            };
            if value.is_finite() && value >= 0. && value <= result.duration {
                result.add_internal(value);
            }
        }
        result
    }
    pub fn points(&self) -> &[f64] {
        &self.points
    }
    fn add_internal(&mut self, at: f64) -> bool {
        if !at.is_finite() || at < 0. || at > self.duration || self.points.len() >= MAX_MARKS {
            return false;
        }
        let index = self.points.partition_point(|&p| p < at);
        if self
            .points
            .get(index)
            .is_some_and(|p| (p - at).abs() < EPSILON)
            || index > 0 && (self.points[index - 1] - at).abs() < EPSILON
        {
            return false;
        }
        self.points.insert(index, at);
        true
    }
    pub fn toggle(&mut self, at: f64) -> io::Result<bool> {
        if !at.is_finite() || at < 0. || at > self.duration {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid bookmark time",
            ));
        }
        let old = self.points.clone();
        let pos = self.points.iter().position(|p| (*p - at).abs() < EPSILON);
        let added = if let Some(i) = pos {
            self.points.remove(i);
            false
        } else {
            if !self.add_internal(at) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "bookmark limit reached",
                ));
            }
            true
        };
        if let Err(e) = self.save() {
            // A failed write must not leave the UI pretending that the change persisted.
            self.points = old;
            return Err(e);
        }
        Ok(added)
    }
    pub fn clear(&mut self) -> io::Result<()> {
        let old = std::mem::take(&mut self.points);
        if let Err(e) = self.save() {
            self.points = old;
            return Err(e);
        }
        Ok(())
    }
    fn save(&mut self) -> io::Result<()> {
        if self.source.len() > 8192 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "song identity too long",
            ));
        }
        self.snapshot.replace(&self.path, MAX_BYTES, |file| {
            writeln!(file, "{HEADER}")?;
            writeln!(file, "{}", encode(&self.source))?;
            for point in &self.points {
                writeln!(file, "{point:.9}")?;
            }
            Ok(())
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn temporary(case: &str) -> PathBuf {
        std::env::temp_dir().join(format!("osynth-bookmarks-{}-{case}", std::process::id()))
    }
    #[test]
    fn audit_regression_bookmark_conflict_and_identity() {
        let dir = temporary("audit-conflict");
        let _ = fs::remove_dir_all(&dir);
        let mut a = Bookmarks::load("s", 50., &dir);
        let mut b = Bookmarks::load("s", 50., &dir);
        a.toggle(12.).unwrap();
        assert!(b.toggle(20.).is_err());
        assert!(b.points().is_empty());
        assert_eq!(Bookmarks::load("s", 50., &dir).points(), &[12.]);
        let mut b = Bookmarks::load("s", 50., &dir);
        a.toggle(30.).unwrap();
        assert!(b.toggle(12.05).is_err());
        assert_eq!(b.points(), &[12.], "restore the exact original time");
        let original = format!("{HEADER}\nBADID\n12\n");
        fs::write(&a.path, &original).unwrap();
        let mut invalid = Bookmarks::load("s", 50., &dir);
        assert!(invalid.toggle(20.).is_err());
        assert_eq!(fs::read_to_string(&a.path).unwrap(), original);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn bookmarks_are_sorted_and_never_duplicate_nearby_positions() {
        let dir = temporary("sort");
        let _ = fs::remove_dir_all(&dir);
        let mut b = Bookmarks::load("music/a.mid", 80., &dir);
        assert!(b.toggle(41.).unwrap());
        assert!(b.toggle(2.).unwrap());
        assert!(b.toggle(13.).unwrap());
        assert_eq!(b.points(), &[2., 13., 41.]);
        assert_eq!(previous_point(b.points(), 41.), Some(13.));
        assert_eq!(next_point(b.points(), 13.), Some(41.));
        assert_eq!(previous_point(b.points(), 2.), None);
        assert_eq!(next_point(b.points(), 41.), None);
        assert!(!b.toggle(41.02).unwrap());
        assert_eq!(b.points(), &[2., 13.]);
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn bookmarks_survive_restarts_and_do_not_leak_between_songs() {
        let dir = temporary("restart");
        let _ = fs::remove_dir_all(&dir);
        let mut a = Bookmarks::load("/tmp/a song.mid", 150., &dir);
        a.toggle(12.5).unwrap();
        a.toggle(90.25).unwrap();
        assert_eq!(
            Bookmarks::load("/tmp/a song.mid", 150., &dir).points(),
            &[12.5, 90.25]
        );
        assert!(
            Bookmarks::load("/tmp/b song.mid", 150., &dir)
                .points()
                .is_empty()
        );
        assert_eq!(
            Bookmarks::load("/tmp/a song.mid", 20., &dir).points(),
            &[12.5]
        );
        a.clear().unwrap();
        assert!(
            Bookmarks::load("/tmp/a song.mid", 150., &dir)
                .points()
                .is_empty()
        );
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn invalid_values_and_tampered_identity_rejected() {
        let dir = temporary("tamper");
        let _ = fs::remove_dir_all(&dir);
        let mut a = Bookmarks::load("s", 50., &dir);
        assert!(a.toggle(f64::NAN).is_err());
        assert!(a.toggle(f64::INFINITY).is_err());
        assert!(a.toggle(-1.).is_err());
        assert!(a.toggle(51.).is_err());
        assert!(a.points().is_empty());
        a.toggle(12.).unwrap();
        fs::write(&a.path, format!("{HEADER}\nBADID\n12\n")).unwrap();
        assert!(Bookmarks::load("s", 50., &dir).points().is_empty());
        fs::write(
            &a.path,
            format!("{HEADER}\n{}\nNaN\nInfinity\n-2\n50.1\n8\n", encode("s")),
        )
        .unwrap();
        assert_eq!(Bookmarks::load("s", 50., &dir).points(), &[8.]);
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn source_encodes_odd_names_without_delimiter_confusion() {
        let dir = temporary("names");
        let _ = fs::remove_dir_all(&dir);
        let mut a = Bookmarks::load("a\n中文\t'file.mid", 10., &dir);
        a.toggle(5.).unwrap();
        assert_eq!(
            Bookmarks::load("a\n中文\t'file.mid", 10., &dir).points(),
            &[5.]
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn navigation_combines_visible_sources_in_time_order() {
        let points = navigation_points(
            &[4., 1.],
            &[2., 4.0000001],
            &[3.],
            &[f64::NAN, 0.],
            [true, true, true, true],
        );
        assert_eq!(points, [0., 1., 2., 3., 4.]);
        assert_eq!(previous_point(&points, 3.), Some(2.));
        assert_eq!(next_point(&points, 2.), Some(3.));
    }

    #[test]
    fn navigation_omits_hidden_sources_and_invalid_positions() {
        let points = navigation_points(
            &[1.],
            &[2., -1.],
            &[3.],
            &[4., f64::INFINITY],
            [true, false, true, false],
        );
        assert_eq!(points, [1., 3.]);
        assert_eq!(previous_point(&points, 1.1), None);
        assert_eq!(next_point(&points, 2.), Some(3.));
    }
}

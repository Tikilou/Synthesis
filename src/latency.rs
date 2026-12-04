// SPDX-License-Identifier: AGPL-3.0-only
//! Manual correction of input-to-playback latency (not automatic measurement).
//! Positive milliseconds compensate for a player's note event arriving late.
use std::collections::HashMap;
#[cfg(test)]
use std::fs;
use std::io;
use std::path::PathBuf;

pub const LIMIT_MS: i32 = 200;
pub const STEP_MS: i32 = 10;
const MAX_BYTES: u64 = 4095;
pub struct Latency {
    path: PathBuf,
    values: HashMap<String, i32>,
}
fn decode(data: &str, strict: bool) -> Option<HashMap<String, i32>> {
    let mut values = HashMap::new();
    for line in data.lines() {
        let value = line.split_once('\t').and_then(|(name, raw)| {
            let ms = raw.parse::<i32>().ok()?;
            (crate::profiles::valid(name) && (-LIMIT_MS..=LIMIT_MS).contains(&ms))
                .then_some((name, ms))
        });
        match value {
            Some((name, ms)) => {
                if values.insert(name.to_owned(), ms).is_some() && strict {
                    return None;
                }
            }
            None if strict => return None,
            None => {}
        }
    }
    Some(values)
}
impl Latency {
    pub fn open(path: PathBuf) -> Self {
        let values = crate::persistence::load_value(&path, MAX_BYTES, |text| decode(text, false));
        Self { path, values }
    }
    pub fn new() -> Self {
        Self::open(crate::app_paths::state_file("rhythm_latency.tsv"))
    }
    pub fn get(&self, profile: &str) -> i32 {
        self.values.get(profile).copied().unwrap_or(0)
    }
    pub fn adjust(&mut self, profile: &str, delta: i32) -> io::Result<i32> {
        if !crate::profiles::valid(profile) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Nom de profil invalide",
            ));
        }
        self.values = crate::persistence::update_value(
            &self.path,
            MAX_BYTES,
            |text| decode(text, true),
            |values| {
                let old = values.get(profile).copied().unwrap_or(0);
                values.insert(
                    profile.to_owned(),
                    old.saturating_add(delta).clamp(-LIMIT_MS, LIMIT_MS),
                );
                Ok(())
            },
            |values| {
                use std::fmt::Write;
                let mut items: Vec<_> = values.iter().collect();
                items.sort_by_key(|(name, _)| *name);
                let mut text = String::new();
                for (name, val) in items {
                    writeln!(text, "{name}\t{val}").expect("write to String");
                }
                Ok(text)
            },
        )?;
        Ok(self.get(profile))
    }
}
/// Transform an input instant into a song-time position. If a physical
/// keyboard is delayed 80ms, subtract 80ms of real time, multiplied by the
/// playback-speed ratio, from the song clock.
pub fn corrected_position(song_seconds: f64, speed: f64, offset_ms: i32) -> f64 {
    song_seconds - f64::from(offset_ms.clamp(-LIMIT_MS, LIMIT_MS)) * 0.001 * speed.clamp(0., 5.)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manual_compensation_is_in_real_milliseconds() {
        assert!((corrected_position(1.2, 1., 100) - 1.1).abs() < 1e-8);
        assert!((corrected_position(1.2, 2., 100) - 1.).abs() < 1e-8);
        assert!((corrected_position(1.2, 1., -50) - 1.25).abs() < 1e-8);
    }
    #[test]
    fn correction_changes_a_late_note_into_an_on_time_hit() {
        use crate::midi::{Note, Song};
        use crate::rhythm::{Grade, RhythmPractice};
        let song = Song {
            name: "latency".into(),
            metadata: Vec::new(),
            notes: vec![Note {
                source_order: None,
                pitch: 60,
                velocity: 90,
                channel: 0,
                track: 0,
                start: 1.,
                end: 1.2,
            }],
            commands: vec![],
            duration: 2.,
            ppq: 480,
            tracks: 1,
        };
        let raw = 1.10; // 100 ms of physical input delay
        let mut plain = RhythmPractice::new(&song, 0, 1.);
        assert_eq!(plain.note_on(60, raw), Grade::Late);
        let mut calibrated = RhythmPractice::new(&song, 0, 1.);
        assert_eq!(
            calibrated.note_on(60, corrected_position(raw, 1., 100)),
            Grade::OnTime
        );
    }
    #[test]
    fn profiles_remain_independent_after_restart() {
        let path = std::env::temp_dir().join(format!("osynth-latency-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        let mut settings = Latency::open(path.clone());
        assert_eq!(settings.adjust("Joueur 1", 80).unwrap(), 80);
        assert_eq!(settings.adjust("Joueur 2", -40).unwrap(), -40);
        assert_eq!(settings.adjust("Joueur 1", 900).unwrap(), 200);
        let again = Latency::open(path.clone());
        assert_eq!(again.get("Joueur 1"), 200);
        assert_eq!(again.get("Joueur 2"), -40);
        assert_eq!(again.get("Joueur 3"), 0);
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn ignore_invalid_settings_file_entries() {
        let path =
            std::env::temp_dir().join(format!("osynth-latency-invalid-{}.tsv", std::process::id()));
        fs::write(&path, "Joueur 1\t9999\nJoueur 2\tjunk\nJoueur 3\t-30\n").unwrap();
        let settings = Latency::open(path.clone());
        assert_eq!(settings.get("Joueur 1"), 0);
        assert_eq!(settings.get("Joueur 3"), -30);
        fs::remove_file(path).unwrap();
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Built-in percussion accompaniment, generated from independent step patterns.
use crate::midi::{self, Song};

pub const BASE_BPM: u32 = 100;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub id: &'static str,
    pub label: &'static str,
}
pub const STYLES: [Style; 7] = [
    Style {
        id: "beat44_clap",
        label: "4/4 Clap",
    },
    Style {
        id: "beat44_rock1",
        label: "4/4 Rock 1",
    },
    Style {
        id: "beat44_rock2",
        label: "4/4 Rock 2",
    },
    Style {
        id: "beat44_rockOff",
        label: "4/4 Rock Off",
    },
    Style {
        id: "beat44_bossa",
        label: "4/4 Bossa",
    },
    Style {
        id: "beat34_rockWaltz1",
        label: "3/4 Rock Waltz 1",
    },
    Style {
        id: "beat34_rockWaltz2",
        label: "3/4 Rock Waltz 2",
    },
];

fn vlq(mut n: u32, out: &mut Vec<u8>) {
    let mut bytes = [0; 4];
    let mut i = 3;
    bytes[i] = (n & 127) as u8;
    while n > 127 {
        n >>= 7;
        i -= 1;
        bytes[i] = (n & 127) as u8 | 128;
    }
    out.extend_from_slice(&bytes[i..]);
}

fn pattern(index: usize) -> Result<Vec<u8>, String> {
    let beats = if index >= 5 { 3u32 } else { 4 };
    let mut events = Vec::new();
    let mut hit = |step: u32, pitch: u8, velocity: u8| {
        let start = step * 30;
        events.push((start, 0x99, pitch, velocity));
        events.push((start + 18, 0x89, pitch, 0));
    };
    match index {
        0 => {
            for step in (0..16).step_by(4) {
                hit(step, 39, if step == 0 { 100 } else { 76 });
            }
        }
        1..=3 => {
            for step in (0..16).step_by(2) {
                hit(step, 42, if step % 4 == 0 { 70 } else { 48 });
            }
            for step in [4, 12] {
                hit(step, 38, 96);
            }
            let kicks: &[u32] = match index {
                1 => &[0, 8],
                2 => &[0, 6, 8, 14],
                _ => &[0, 3, 10],
            };
            for &step in kicks {
                hit(step, 36, 100);
            }
        }
        4 => {
            for step in [0, 6, 8, 14] {
                hit(step, 36, 83);
            }
            for step in [0, 3, 6, 10, 12] {
                hit(step, 37, 77);
            }
            for step in (0..16).step_by(2) {
                hit(step, 42, 48);
            }
        }
        5 | 6 => {
            for step in (0..12).step_by(2) {
                hit(step, 42, 55);
            }
            for step in [4, 8] {
                hit(step, 38, 85);
            }
            hit(0, 36, 100);
            if index == 6 {
                hit(6, 36, 85);
                hit(10, 46, 65);
            }
        }
        _ => return Err("Style rythmique inconnu".into()),
    }
    events.sort_unstable();
    let mut track = vec![
        0,
        0xff,
        0x51,
        3,
        0x09,
        0x27,
        0xc0,
        0,
        0xff,
        0x58,
        4,
        beats as u8,
        2,
        24,
        8,
    ];
    let mut last = 0;
    for (tick, status, key, vel) in events {
        vlq(tick - last, &mut track);
        track.extend_from_slice(&[status, key, vel]);
        last = tick;
    }
    vlq(beats * 120 - last, &mut track);
    track.extend_from_slice(&[0xff, 0x2f, 0]);
    let mut smf = b"MThd\0\0\0\x06\0\0\0\x01\0\x78MTrk".to_vec();
    smf.extend_from_slice(&(track.len() as u32).to_be_bytes());
    smf.extend_from_slice(&track);
    Ok(smf)
}
pub fn load(index: usize) -> Result<Song, String> {
    let style = STYLES.get(index).ok_or("Style rythmique inconnu")?;
    midi::parse(&pattern(index)?, style.id).map_err(|e| e.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn built_in_patterns_are_valid_and_use_gm_percussion() {
        for i in 0..STYLES.len() {
            let song = load(i).unwrap();
            assert!(!song.notes.is_empty());
            assert!(song.notes.iter().all(|n| n.channel == 9));
            assert!(song.duration.is_finite() && song.duration > 0.0);
            assert!(
                pattern(i)
                    .unwrap()
                    .windows(6)
                    .any(|x| x == [0xff, 0x51, 3, 9, 0x27, 0xc0])
            );
        }
        assert!(load(0).unwrap().notes.iter().all(|n| n.pitch == 39));
        assert!(load(7).is_err());
    }
}

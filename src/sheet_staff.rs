// SPDX-License-Identifier: AGPL-3.0-only

use crate::{
    midi::{NotationClef, NotationLane, ScoreTiming, Song},
    parts::{Assignments, Role},
};
use std::collections::{BTreeMap, HashMap};

pub const TREBLE: u8 = 1;
pub const BASS: u8 = 2;

/// Source arithmetic uses single precision and accumulates squared
/// deviations in note order. Preserve threshold inclusivity and balance.
fn select_group(pitches: &[u8], treble_count: &mut usize, bass_count: &mut usize) -> u8 {
    if pitches.is_empty() {
        return 0;
    }
    let sum: u64 = pitches.iter().map(|&p| u64::from(p)).sum();
    let count = pitches.len() as f32;
    let mean = sum as f32 / count;
    let variance = pitches.iter().fold(0.0_f32, |sum, &p| {
        let delta = f32::from(p) - mean;
        sum + delta * delta
    }) / count;
    let spread = variance.sqrt() * 0.33333334_f32;
    let top = mean + spread;
    let lower = mean - spread;
    let high = pitches.iter().any(|&p| p > 67);
    let low = pitches.iter().any(|&p| p < 52);
    let above = mean >= 60.0;
    let high_band = (top > 60.0 || above) && lower >= 60.0 && above;
    let low_band = top <= 60.0 && !above && (lower < 60.0 || !above);
    *treble_count += usize::from(high_band) + usize::from(high);
    *bass_count += usize::from(low_band) + usize::from(low);
    let mut mask =
        if high || high_band { TREBLE } else { 0 } | if low || low_band { BASS } else { 0 };
    if mask == 0 && !(lower >= 60.0 && above) && (top > 60.0 || above) {
        if *bass_count < *treble_count || (*bass_count <= *treble_count && mean < 60.0) {
            *bass_count += 1;
            mask = BASS;
        } else {
            *treble_count += 1;
            mask = TREBLE;
        }
    }
    mask
}

fn select_groups(groups: &BTreeMap<u32, Vec<u8>>) -> BTreeMap<u32, u8> {
    let (mut treble_count, mut bass_count) = (0, 0);
    groups
        .iter()
        .map(|(&part, pitches)| {
            (
                part,
                select_group(pitches, &mut treble_count, &mut bass_count),
            )
        })
        .collect()
}

fn bass_for(mask: u8, diatonic: i16) -> bool {
    mask != TREBLE && ((mask & TREBLE) == 0 || diatonic < 0)
}

/// A render-only projection. Neither Song nor its assignments are changed.
/// Unassigned notes retain the pre-existing grand-staff policy; background
/// and discarded notes are omitted only after an explicit role edit.
/// Explicit MusicXML staves retain their clefs and staff numbers.
/// Use original prepared track indices and raw integer note order when
/// the complete explicit role and source mapping has been established.
pub fn project(
    original: &ScoreTiming,
    song: &Song,
    parts: &Assignments,
    native_times: Option<&crate::midi::NativeSourceTimes>,
    measure_key: impl Fn(f64) -> Option<(i8, bool)>,
) -> ScoreTiming {
    let roles: HashMap<_, _> = song
        .notes
        .iter()
        .filter_map(|n| {
            Some((
                n.source_order?.0,
                parts.note_role(n).unwrap_or(Role::Unassigned),
            ))
        })
        .collect();
    let role = |n: &crate::midi::ScoreNoteTiming| {
        roles
            .get(&n.source_order.0)
            .copied()
            .unwrap_or(Role::Unassigned)
    };
    let mut score = original.clone();
    score
        .notes
        .retain(|n| n.channel != 9 && !matches!(role(n), Role::Background | Role::Discard));
    if !score.notes.iter().any(|n| n.notation_lane.is_some()) {
        let native_times = native_times.filter(|times| {
            score.notes.iter().all(|n| {
                matches!(role(n), Role::Left | Role::Right)
                    && times.prepared_attack(n.source_order.0).is_some()
                    && times.contains_key(&n.source_order.0)
            })
        });
        let part_key = |n: &crate::midi::ScoreNoteTiming| {
            native_times
                .and_then(|times| times.prepared_attack(n.source_order.0))
                .map_or(u32::from(n.track) * 16 + u32::from(n.channel), u32::from)
        };
        let mut groups = BTreeMap::<u32, Vec<u8>>::new();
        let mut ordered = score.notes.iter().collect::<Vec<_>>();
        if let Some(times) = native_times {
            ordered.sort_by_key(|n| {
                let (start, end) = times[&n.source_order.0];
                (start, end, n.pitch, part_key(n))
            });
        }
        let mut unassigned = false;
        for n in ordered {
            if role(n) == Role::Unassigned {
                unassigned = true;
            } else {
                groups.entry(part_key(n)).or_default().push(n.pitch);
            }
        }
        let masks = select_groups(&groups);
        let all = masks
            .values()
            .fold(if unassigned { TREBLE | BASS } else { 0 }, |a, &b| a | b);
        let count = all.count_ones().max(1);
        for n in &mut score.notes {
            let mask = if role(n) == Role::Unassigned {
                TREBLE | BASS
            } else {
                masks.get(&part_key(n)).copied().unwrap_or(TREBLE | BASS)
            };
            let key = measure_key(n.start_tick as f64);
            let bass = bass_for(
                mask,
                crate::sheet_spelling::pitch(n.pitch, key).steps_from(0, 4),
            );
            let staff = if bass && all & TREBLE != 0 { 2 } else { 1 };
            n.notation_lane = Some(NotationLane {
                part_id: 0,
                voice_id: part_key(n),
                staff,
                staff_count: count,
                clef: Some(NotationClef {
                    sign: if bass { 2 } else { 1 },
                    line: if bass { 4 } else { 2 },
                    octave_change: 0,
                }),
                key_signature: None,
                pitch_spelling: None,
            });
        }
    }
    score.rebuild_note_indexes();
    score
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_thresholds_and_balance() {
        let (mut t, mut b) = (0, 0);
        assert_eq!(select_group(&[60], &mut t, &mut b), TREBLE);
        assert_eq!((t, b), (1, 0));
        assert_eq!(select_group(&[59], &mut t, &mut b), BASS);
        assert_eq!(select_group(&[51, 68], &mut t, &mut b), TREBLE | BASS);
        let (mut t, mut b) = (0, 0);
        assert_eq!(select_group(&[52, 67], &mut t, &mut b), BASS);
        let (mut t, mut b) = (0, 0);
        assert_eq!(select_group(&[58, 62], &mut t, &mut b), TREBLE);
        assert_eq!(select_group(&[58, 62], &mut t, &mut b), BASS);
        assert_eq!(select_group(&[], &mut t, &mut b), 0);
    }
    #[test]
    fn mixed_raw_tracks_use_normalized_staff_balance_order() {
        // Raw track 0 has two channels; track 1 remains before its split
        // copies in the original prepared vector. Every group straddles
        // middle C narrowly, so the running clef balance matters.
        let mut bytes = b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0".to_vec();
        for channels in [&[0u8, 1][..], &[2u8][..]] {
            let mut track = Vec::new();
            for &c in channels {
                track.extend([
                    0,
                    0x90 | c,
                    58,
                    100,
                    0,
                    0x90 | c,
                    62,
                    100,
                    48,
                    0x80 | c,
                    58,
                    0,
                    0,
                    0x80 | c,
                    62,
                    0,
                ]);
            }
            track.extend([0, 0xff, 0x2f, 0]);
            bytes.extend(b"MTrk");
            bytes.extend((track.len() as u32).to_be_bytes());
            bytes.extend(track);
        }
        let song = crate::midi::parse(&bytes, "staff.mid").unwrap();
        let (score, times) = crate::midi::score_timing_with_native(&bytes, &song).unwrap();
        let score = score.unwrap();
        let times = times.unwrap();
        let dir =
            std::env::temp_dir().join(format!("osyn-native-staff-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut parts = Assignments::load("staff.mid", &song, &dir);
        for (part, _) in parts.list() {
            parts.set(part, Role::Right).unwrap();
        }
        let projected = project(&score, &song, &parts, Some(&times), |_| None);
        let legacy = project(&score, &song, &parts, None, |_| None);
        for note in &projected.notes {
            let lane = note.notation_lane.as_ref().unwrap();
            let part = times.prepared_attack(note.source_order.0).unwrap();
            assert_eq!(lane.voice_id, u32::from(part));
            assert_eq!(
                lane.clef.as_ref().unwrap().sign,
                if part == 1 { 2 } else { 1 }
            );
            let old = legacy
                .notes
                .iter()
                .find(|n| n.source_order == note.source_order)
                .unwrap();
            if note.track == 0 {
                assert_ne!(old.notation_lane.as_ref().unwrap().clef, lane.clef);
            }
        }
        assert_eq!(projected.notes.len(), score.notes.len());
        assert!(score.notes.iter().all(|n| n.notation_lane.is_none()));
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn single_staff_group_does_not_split_at_middle_c() {
        assert!(!bass_for(TREBLE, -10));
        assert!(bass_for(BASS, 10));
        assert!(bass_for(TREBLE | BASS, -1));
        assert!(!bass_for(TREBLE | BASS, 0));
    }
}

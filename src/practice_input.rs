// SPDX-License-Identifier: AGPL-3.0-only
//! Source-independent note lifetime for multi-keyboard lessons.
//! Correctly end a held note only after its pitch has been released by
//! EVERY connected MIDI device and virtual/computer input.
use std::collections::HashSet;

pub fn manual_pitch_held(pitch: u8, manual: &HashSet<(u8, u8)>) -> bool {
    manual.iter().any(|&(_, p)| p == pitch)
}

pub fn pitch_held(pitch: u8, manual: &HashSet<(u8, u8)>, midi: &HashSet<(u8, u8)>) -> bool {
    manual_pitch_held(pitch, manual) || midi.iter().any(|&(_, p)| p == pitch)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_pitch_on_two_midi_devices_releases_only_after_both() {
        let manual = HashSet::new();
        let mut midi = HashSet::from([(17, 60), (18, 60), (18, 67)]);
        assert!(pitch_held(60, &manual, &midi));
        midi.remove(&(17, 60));
        assert!(pitch_held(60, &manual, &midi));
        midi.remove(&(18, 60));
        assert!(!pitch_held(60, &manual, &midi));
        assert!(pitch_held(67, &manual, &midi));
    }
    #[test]
    fn duplicate_keyboards_cannot_grade_two_equal_notes_with_one_hold() {
        use crate::{
            learning::{Hit, Lesson},
            midi::{Note, Song},
        };
        let song = Song {
            name: "two same notes".into(),
            metadata: Vec::new(),
            duration: 3.,
            ppq: 480,
            tracks: 1,
            notes: vec![
                Note {
                    source_order: None,
                    track: 0,
                    channel: 0,
                    pitch: 60,
                    velocity: 90,
                    start: 0.,
                    end: 0.3,
                },
                Note {
                    source_order: None,
                    track: 0,
                    channel: 0,
                    pitch: 60,
                    velocity: 90,
                    start: 1.,
                    end: 1.3,
                },
            ],
            commands: vec![],
        };
        let mut lesson = Lesson::from_song(&song).unwrap();
        let manual = HashSet::new();
        let mut midi = HashSet::new();
        for channel in [17, 18] {
            let already_held = pitch_held(60, &manual, &midi);
            assert!(midi.insert((channel, 60)));
            if !already_held {
                lesson.note_on(60);
            }
        }
        assert_eq!(lesson.good(), 1);
        assert!(!lesson.completed());
        midi.remove(&(17, 60));
        assert!(pitch_held(60, &manual, &midi));
        midi.remove(&(18, 60));
        assert!(!pitch_held(60, &manual, &midi));
        assert!(midi.insert((17, 60)));
        assert_eq!(lesson.note_on(60), Hit::Completed);
        assert_eq!(lesson.good(), 2);
    }
    #[test]
    fn mouse_and_computer_are_distinct_lifetimes_without_double_grading() {
        let mut manual = HashSet::new();
        let midi = HashSet::new();
        assert!(!pitch_held(60, &manual, &midi));
        assert!(manual.insert((0, 60))); // computer key
        assert!(manual_pitch_held(60, &manual));
        assert!(manual.insert((1, 60))); // mouse button on the same note
        assert_eq!(manual.len(), 2);
        assert!(manual.remove(&(0, 60)));
        assert!(pitch_held(60, &manual, &midi));
        assert!(manual.remove(&(1, 60)));
        assert!(!pitch_held(60, &manual, &midi));
        assert!(!manual.remove(&(1, 60))); // duplicate release is harmless
    }
    #[test]
    fn overlapping_mouse_and_midi_sources_release_in_any_order() {
        for midi_first in [false, true] {
            let mut manual = HashSet::from([(1, 64)]);
            let mut midi = HashSet::from([(0, 64), (4, 64)]);
            if midi_first {
                midi.remove(&(0, 64));
                midi.remove(&(4, 64));
                assert!(pitch_held(64, &manual, &midi));
                manual.remove(&(1, 64));
            } else {
                manual.remove(&(1, 64));
                assert!(pitch_held(64, &manual, &midi));
                midi.remove(&(0, 64));
                midi.remove(&(4, 64));
            }
            assert!(!pitch_held(64, &manual, &midi));
        }
    }
    #[test]
    fn computer_and_midi_notes_share_one_hold_assessment() {
        let mut manual = HashSet::from([(0, 64)]);
        let mut midi = HashSet::from([(19, 64)]);
        midi.remove(&(19, 64));
        assert!(pitch_held(64, &manual, &midi));
        manual.remove(&(0, 64));
        assert!(!pitch_held(64, &manual, &midi));
    }
}

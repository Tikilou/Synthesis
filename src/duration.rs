// SPDX-License-Identifier: AGPL-3.0-only
//! Optional note-duration evaluation for wait-for-notes practice.
//!
//! Each *correct* played pitch is assigned its reference MIDI note duration.
//! Timing uses monotonic Instants, not GTK frames. Assessment is based on the
//! relative note hold, NOT note onset/rhythm or the quality of a performance.
use crate::midi::Song;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldResult {
    Correct,
    TooShort,
    TooLong,
    NotTracked,
}

struct Pending {
    started: Instant,
    expected: Duration,
    desktop_ms: Option<u32>,
}
/// Reconstruct the monotonic input timestamp from the measured MIDI queue
/// age. Invalid ages are ignored; checked subtraction never panics.
pub(crate) fn input_instant(now: Instant, age: f64) -> Instant {
    if !age.is_finite() || age <= 0. {
        return now;
    }
    Duration::try_from_secs_f64(age)
        .ok()
        .and_then(|d| now.checked_sub(d))
        .unwrap_or(now)
}

#[derive(Default)]
pub struct DurationAssessment {
    notes: HashMap<u8, Pending>,
    correct: u32,
    errors: u32,
}
/// A note-on has completed the melodic score, but note durations are not
/// completed until every held pitch has received a final release.
pub fn lesson_completed(steps_completed: bool, hold_mode: bool, pending_holds: usize) -> bool {
    steps_completed && (!hold_mode || pending_holds == 0)
}
impl DurationAssessment {
    /// Use the verified integer score clock for the exact attack identity.
    /// Hold assessment remains a port-specific wall-clock grading policy.
    pub fn reference_integer_duration(start: i64, end: i64, speed: f64) -> Option<Duration> {
        if !speed.is_finite() || end < start {
            return None;
        }
        Some(Duration::from_secs_f64(
            ((end.saturating_sub(start) as f64 / 1e6).max(0.05) / speed.clamp(0.01, 5.)).min(60.),
        ))
    }
    /// The MIDI loader orders Song::notes by onset. Use this ordering to
    /// inspect only the at-most-35ms neighborhood of the current chord, rather
    /// than scan (or clone) the entire score for every live key attack.
    ///
    /// `eligible` applies the current hand/part/split settings to borrowed
    /// notes; it is evaluated *after* time, track and pitch filtering.
    pub fn reference_duration_sorted_filtered(
        song: &Song,
        track: u16,
        step_at: f64,
        pitch: u8,
        speed: f64,
        mut eligible: impl FnMut(&crate::midi::Note) -> bool,
    ) -> Option<Duration> {
        const WINDOW: f64 = 0.035 + f64::EPSILON;
        let from = song
            .notes
            .partition_point(|note| note.start < step_at - WINDOW);
        let note = song.notes[from..]
            .iter()
            .take_while(|note| note.start <= step_at + WINDOW)
            .filter(|note| {
                (track == crate::midi::ALL_TRACKS || note.track == track)
                    && note.channel != 9
                    && note.pitch == pitch
                    && eligible(note)
            })
            .min_by(|a, b| {
                (a.start - step_at)
                    .abs()
                    .total_cmp(&(b.start - step_at).abs())
            })?;
        let factor = speed.clamp(0.01, 5.);
        Some(Duration::from_secs_f64(
            ((note.end - note.start).max(0.05) / factor).min(60.),
        ))
    }

    #[cfg(test)]
    pub fn reference_duration(
        song: &Song,
        track: u16,
        step_at: f64,
        pitch: u8,
        speed: f64,
    ) -> Option<Duration> {
        Self::reference_duration_sorted_filtered(song, track, step_at, pitch, speed, |_| true)
    }
    #[cfg(test)]
    pub fn start(&mut self, pitch: u8, expected: Duration, now: Instant) {
        self.start_at(pitch, expected, now, None);
    }

    pub(crate) fn start_at(
        &mut self,
        pitch: u8,
        expected: Duration,
        now: Instant,
        desktop_ms: Option<u32>,
    ) {
        self.notes.entry(pitch).or_insert(Pending {
            started: now,
            expected,
            desktop_ms: desktop_ms.filter(|&ms| ms != 0),
        });
    }
    #[cfg(test)]
    pub fn finish(&mut self, pitch: u8, now: Instant) -> HoldResult {
        self.finish_at(pitch, now, None)
    }

    /// GDK timestamps share a wrapping 32-bit millisecond clock. Use it
    /// only when both edges came from the desktop keyboard; MIDI/mouse
    /// or synthetic cleanup continue to use the monotonic input clock.
    pub(crate) fn finish_at(
        &mut self,
        pitch: u8,
        now: Instant,
        desktop_ms: Option<u32>,
    ) -> HoldResult {
        let Some(pending) = self.notes.remove(&pitch) else {
            return HoldResult::NotTracked;
        };
        let actual = pending
            .desktop_ms
            .zip(desktop_ms.filter(|&ms| ms != 0))
            .and_then(|(start, end)| {
                let elapsed = end.wrapping_sub(start);
                (elapsed <= i32::MAX as u32).then(|| Duration::from_millis(u64::from(elapsed)))
            })
            .unwrap_or_else(|| now.saturating_duration_since(pending.started))
            .as_secs_f64();
        let expected = pending.expected.as_secs_f64();
        // Larger tolerance for short notes because live USB/key event jitter
        // becomes a substantial share of the expected duration.
        let margin = (expected * 0.3).max(0.09);
        let result = if actual < expected - margin {
            HoldResult::TooShort
        } else if actual > expected + margin {
            HoldResult::TooLong
        } else {
            HoldResult::Correct
        };
        match result {
            HoldResult::Correct => self.correct += 1,
            HoldResult::TooShort | HoldResult::TooLong => self.errors += 1,
            HoldResult::NotTracked => {}
        }
        result
    }
    pub fn cancel_pending(&mut self) {
        self.errors = self
            .errors
            .saturating_add(self.notes.len().min(u32::MAX as usize) as u32);
        self.notes.clear();
    }
    pub fn pending(&self) -> usize {
        self.notes.len()
    }
    pub fn correct(&self) -> u32 {
        self.correct
    }
    pub fn errors(&self) -> u32 {
        self.errors
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::Note;
    #[test]
    fn delayed_desktop_callbacks_and_wrap_preserve_hold_duration() {
        let start = Instant::now();
        let expected = Duration::from_millis(500);
        let mut assessment = DurationAssessment::default();
        assessment.start_at(60, expected, start, Some(u32::MAX - 199));
        assert_eq!(
            assessment.finish_at(60, start + Duration::from_secs(2), Some(300)),
            HoldResult::Correct
        );
        assessment.start_at(60, expected, start, Some(1000));
        assert_eq!(
            assessment.finish_at(60, start + Duration::from_millis(500), Some(1100)),
            HoldResult::TooShort
        );
        assessment.start_at(60, expected, start, Some(1000));
        assert_eq!(
            assessment.finish_at(60, start + Duration::from_millis(500), Some(999)),
            HoldResult::Correct
        );
        assessment.start_at(60, expected, start, Some(0));
        assert_eq!(
            assessment.finish_at(60, start + Duration::from_millis(500), Some(4000)),
            HoldResult::Correct
        );
        assessment.start_at(60, expected, start, Some(1000));
        assert_eq!(
            assessment.finish_at(60, start + Duration::from_millis(500), None),
            HoldResult::Correct
        );
        assert_eq!((assessment.correct(), assessment.errors()), (4, 1));
    }

    #[test]
    fn delayed_midi_dispatch_does_not_change_hold_grade() {
        let start = Instant::now();
        let mut holds = DurationAssessment::default();
        let expected = Duration::from_millis(500);
        holds.start(
            60,
            expected,
            input_instant(start + Duration::from_millis(400), 0.4),
        );
        assert_eq!(
            holds.finish(60, input_instant(start + Duration::from_millis(520), 0.02)),
            HoldResult::Correct
        );
        assert_eq!(input_instant(start, f64::NAN), start);
        assert_eq!(input_instant(start, f64::INFINITY), start);
        assert_eq!(input_instant(start, -1.), start);
    }
    fn song() -> Song {
        Song {
            name: "test".into(),
            metadata: Vec::new(),
            notes: vec![
                Note {
                    source_order: None,
                    track: 1,
                    channel: 0,
                    pitch: 60,
                    velocity: 100,
                    start: 1.,
                    end: 1.5,
                },
                Note {
                    source_order: None,
                    track: 1,
                    channel: 0,
                    pitch: 64,
                    velocity: 100,
                    start: 1.02,
                    end: 1.52,
                },
                Note {
                    source_order: None,
                    track: 2,
                    channel: 0,
                    pitch: 60,
                    velocity: 100,
                    start: 1.,
                    end: 3.,
                },
            ],
            commands: vec![],
            ppq: 480,
            tracks: 3,
            duration: 4.,
        }
    }
    #[test]
    fn exact_integer_hold_duration_uses_verified_identity_and_speed() {
        assert_eq!(
            DurationAssessment::reference_integer_duration(10_001, 510_002, 2.),
            Some(Duration::from_nanos(250_000_500))
        );
        assert_eq!(
            DurationAssessment::reference_integer_duration(10, 9, 1.),
            None
        );
        assert_eq!(
            DurationAssessment::reference_integer_duration(0, 10, f64::NAN),
            None
        );
        assert_eq!(
            DurationAssessment::reference_integer_duration(0, 0, 1.),
            Some(Duration::from_millis(50))
        );
    }

    #[test]
    fn reference_uses_selected_track_pitch_and_playback_speed() {
        assert_eq!(
            DurationAssessment::reference_duration(&song(), 1, 1., 60, 1.),
            Some(Duration::from_millis(500))
        );
        assert_eq!(
            DurationAssessment::reference_duration(&song(), 1, 1., 60, 2.),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            DurationAssessment::reference_duration(&song(), 2, 1., 60, 1.),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            DurationAssessment::reference_duration(&song(), 1, 1., 70, 1.),
            None
        );
    }
    #[test]
    fn sorted_lookup_matches_full_scan_on_long_scores_and_boundary_chords() {
        let mut score = song();
        score.notes.clear();
        for i in 0..30_000 {
            let start = i as f64 * 0.013;
            score.notes.push(Note {
                source_order: None,
                track: (i % 3) as u16,
                channel: (i % 4) as u8,
                pitch: 50 + (i % 23) as u8,
                velocity: 100,
                start,
                end: start + 0.2 + (i % 7) as f64 * 0.05,
            });
        }
        // Two identical pitches on different parts of one onset.
        score.notes.push(Note {
            source_order: None,
            track: 1,
            channel: 0,
            pitch: 60,
            velocity: 100,
            start: 240.,
            end: 240.45,
        });
        score.notes.push(Note {
            source_order: None,
            track: 1,
            channel: 1,
            pitch: 60,
            velocity: 100,
            start: 240.002,
            end: 240.902,
        });
        score.notes.sort_by(|a, b| a.start.total_cmp(&b.start));
        for (at, pitch, track) in [
            (0., 50, 0),
            (15.69, 60, 1),
            (150.015, 60, 1),
            (239.999, 60, 1),
            (240.03, 60, 1),
            (390., 60, 0),
        ] {
            for speed in [0.25, 1., 2., 3.] {
                let expected = score
                    .notes
                    .iter()
                    .filter(|n| {
                        n.track == track
                            && n.channel != 9
                            && n.pitch == pitch
                            && (n.start - at).abs() <= 0.035 + f64::EPSILON
                    })
                    .min_by(|a, b| (a.start - at).abs().total_cmp(&(b.start - at).abs()))
                    .map(|n| {
                        Duration::from_secs_f64(((n.end - n.start).max(0.05) / speed).min(60.))
                    });
                assert_eq!(
                    DurationAssessment::reference_duration(&score, track, at, pitch, speed),
                    expected,
                    "at={at} pitch={pitch} track={track} speed={speed}"
                );
            }
        }
    }

    #[test]
    fn hand_filter_changes_reference_without_copying_the_song() {
        let mut score = song();
        score.notes = vec![
            Note {
                source_order: None,
                track: 1,
                channel: 0,
                pitch: 60,
                velocity: 100,
                start: 2.,
                end: 2.25,
            },
            Note {
                source_order: None,
                track: 1,
                channel: 1,
                pitch: 60,
                velocity: 100,
                start: 2.01,
                end: 2.81,
            },
            Note {
                source_order: None,
                track: 1,
                channel: 9,
                pitch: 60,
                velocity: 100,
                start: 2.,
                end: 3.5,
            },
        ];
        for channel in [0u8, 1] {
            let expected = if channel == 0 { 250 } else { 800 };
            let mut eligible_checks = 0;
            let duration = DurationAssessment::reference_duration_sorted_filtered(
                &score,
                1,
                2.005,
                60,
                1.,
                |note| {
                    eligible_checks += 1;
                    note.channel == channel
                },
            );
            assert_eq!(duration, Some(Duration::from_millis(expected)));
            assert_eq!(eligible_checks, 2, "percussion is filtered before the role");
        }
    }

    #[test]
    fn sparse_lookup_evaluates_only_nearby_notes_and_respects_speed() {
        let mut score = song();
        score.notes = (0..80_000)
            .map(|i| {
                let at = i as f64 * 0.2;
                Note {
                    source_order: None,
                    track: 0,
                    channel: 0,
                    pitch: 60,
                    velocity: 100,
                    start: at,
                    end: at + 0.8,
                }
            })
            .collect();
        let mut inspected = 0;
        let measured = DurationAssessment::reference_duration_sorted_filtered(
            &score,
            0,
            8000.,
            60,
            2.,
            |_| {
                inspected += 1;
                true
            },
        );
        assert_eq!(measured, Some(Duration::from_millis(400)));
        assert_eq!(
            inspected, 1,
            "only the relevant 35ms onset should be inspected"
        );
    }

    #[test]
    fn repeated_passage_retains_previous_grades_and_penalizes_pending_holds() {
        let start = Instant::now();
        let mut assessment = DurationAssessment::default();
        assessment.start(60, Duration::from_millis(500), start);
        assert_eq!(
            assessment.finish(60, start + Duration::from_millis(500)),
            HoldResult::Correct
        );
        assessment.start(64, Duration::from_millis(400), start);
        assessment.start(67, Duration::from_millis(400), start);
        assessment.cancel_pending();
        assert_eq!(
            (
                assessment.correct(),
                assessment.errors(),
                assessment.pending()
            ),
            (1, 2, 0)
        );
        assessment.start(72, Duration::from_millis(300), start);
        assert_eq!(
            assessment.finish(72, start + Duration::from_millis(300)),
            HoldResult::Correct
        );
        assert_eq!((assessment.correct(), assessment.errors()), (2, 2));
        assessment.cancel_pending();
        assert_eq!(assessment.errors(), 2);
    }
    #[test]
    fn grading_and_releases_are_one_shot() {
        let at = Instant::now();
        let mut lesson = DurationAssessment::default();
        lesson.start(60, Duration::from_millis(500), at);
        lesson.start(
            60,
            Duration::from_millis(500),
            at + Duration::from_millis(10),
        );
        assert_eq!(lesson.pending(), 1);
        assert_eq!(
            lesson.finish(60, at + Duration::from_millis(450)),
            HoldResult::Correct
        );
        assert_eq!(
            lesson.finish(60, at + Duration::from_secs(1)),
            HoldResult::NotTracked
        );
        assert_eq!(lesson.correct(), 1);
        assert_eq!(lesson.errors(), 0);
        lesson.start(64, Duration::from_millis(700), at);
        assert_eq!(
            lesson.finish(64, at + Duration::from_millis(100)),
            HoldResult::TooShort
        );
        lesson.start(67, Duration::from_millis(200), at);
        assert_eq!(
            lesson.finish(67, at + Duration::from_secs(1)),
            HoldResult::TooLong
        );
        assert_eq!(lesson.errors(), 2);
    }
    #[test]
    fn incomplete_hold_cannot_be_recorded_as_a_completed_exercise() {
        assert!(
            lesson_completed(true, false, 2),
            "normal melody completion does not assess durations"
        );
        assert!(lesson_completed(true, true, 0), "all holds released");
        assert!(
            !lesson_completed(true, true, 1),
            "one outstanding hold blocks completion"
        );
        assert!(
            !lesson_completed(false, true, 0),
            "unfinished melodic notes remain unfinished"
        );
        let mut holds = DurationAssessment::default();
        holds.start(60, Duration::from_millis(500), Instant::now());
        let before_cancel = lesson_completed(true, true, holds.pending());
        holds.cancel_pending();
        assert!(
            !before_cancel,
            "evaluate completion before cancellation clears pending list"
        );
        assert_eq!(
            holds.errors(),
            1,
            "unreleased note is recorded as a hold error"
        );
        assert!(
            lesson_completed(true, true, holds.pending()),
            "after cancellation there are no remaining holds, so use the pre-cancellation state"
        );
    }
    #[test]
    fn cancel_counts_unreleased_notes_only_once() {
        let mut a = DurationAssessment::default();
        a.start(60, Duration::from_millis(500), Instant::now());
        a.start(64, Duration::from_millis(500), Instant::now());
        a.cancel_pending();
        a.cancel_pending();
        assert_eq!(a.errors(), 2);
        assert_eq!(a.pending(), 0);
        a.reset();
        assert_eq!(a.errors(), 0);
    }
}

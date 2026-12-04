// SPDX-License-Identifier: AGPL-3.0-only
//! Interval index for the falling-note renderer and its fingering hit test.
//! MIDI notes are sorted by start time by midi::load. A flat scan from the
//! beginning of a large score becomes increasingly expensive as it plays.
//! The max-end segment tree prunes past notes even with long held chords.
use crate::midi::{Note, Song};

pub struct VisibleNotes {
    base: usize,
    ends: Vec<f64>,
    count: usize,
    pitch_range: (u8, u8),
    projected_times: Option<Vec<(f64, f64)>>,
}
impl VisibleNotes {
    #[cfg(test)]
    pub fn new(song: &Song) -> Self {
        Self::with_projection(song, None)
    }
    /// The projection must come from the same verified source and preserve
    /// the raw note order. Geometry changes, but fingering and role IDs do not.
    pub fn with_projection(song: &Song, projected: Option<&Song>) -> Self {
        let projected_times = projected
            .filter(|p| {
                p.notes.len() == song.notes.len()
                    && p.notes.iter().zip(&song.notes).all(|(a, b)| {
                        a.pitch == b.pitch
                            && a.start.is_finite()
                            && a.end.is_finite()
                            && a.end >= a.start
                    })
                    && p.notes.windows(2).all(|n| n[0].start <= n[1].start)
            })
            .map(|p| p.notes.iter().map(|n| (n.start, n.end)).collect::<Vec<_>>());
        let count = song.notes.len();
        let base = count.max(1).next_power_of_two();
        let mut ends = vec![f64::NEG_INFINITY; base * 2];
        for (i, note) in song.notes.iter().enumerate() {
            ends[base + i] = projected_times
                .as_ref()
                .map_or(note.end, |times| times[i].1);
        }
        for i in (1..base).rev() {
            ends[i] = ends[2 * i].max(ends[2 * i + 1]);
        }
        let low = song
            .notes
            .iter()
            .map(|n| n.pitch)
            .min()
            .unwrap_or(36)
            .saturating_sub(4)
            .min(96);
        let high = song
            .notes
            .iter()
            .map(|n| n.pitch)
            .max()
            .unwrap_or(96)
            .saturating_add(4)
            .max(low.saturating_add(12))
            .min(127);
        Self {
            base,
            ends,
            count,
            pitch_range: (low, high),
            projected_times,
        }
    }
    pub fn pitch_range(&self) -> (u8, u8) {
        self.pitch_range
    }

    /// Enumerate visible notes in ascending source order. Returns the number
    /// of tree nodes visited, useful for reproducible complexity tests.
    #[cfg(test)]
    pub fn visit(&self, song: &Song, now: f64, horizon: f64, mut cb: impl FnMut(&Note)) -> usize {
        self.visit_timed(song, now, horizon, |n, _| cb(n))
    }
    pub fn visit_timed(
        &self,
        song: &Song,
        now: f64,
        horizon: f64,
        mut cb: impl FnMut(&Note, (f64, f64)),
    ) -> usize {
        if self.count == 0
            || self.count != song.notes.len()
            || !now.is_finite()
            || !horizon.is_finite()
            || horizon < 0.
        {
            return 0;
        }
        let latest = now + horizon;
        if !latest.is_finite() {
            return 0;
        }
        let mut visited = 0;
        self.walk(song, 1, 0, self.base, now, latest, &mut visited, &mut cb);
        visited
    }

    #[allow(clippy::too_many_arguments)]
    fn walk(
        &self,
        song: &Song,
        node: usize,
        first: usize,
        last: usize,
        now: f64,
        latest: f64,
        visited: &mut usize,
        cb: &mut impl FnMut(&Note, (f64, f64)),
    ) {
        *visited += 1;
        if first >= self.count || self.ends[node] < now {
            return;
        }
        let note = &song.notes[first];
        let timing = self
            .projected_times
            .as_ref()
            .map_or((note.start, note.end), |times| times[first]);
        if timing.0 > latest {
            return;
        }
        if last - first == 1 {
            if timing.0 <= latest && timing.1 >= now {
                cb(note, timing);
            }
            return;
        }
        let middle = (first + last) / 2;
        self.walk(song, node * 2, first, middle, now, latest, visited, cb);
        self.walk(song, node * 2 + 1, middle, last, now, latest, visited, cb);
    }
}

/// Same staff chord as the original flat scan, using the MIDI start-time sort.
/// When there are multiple notes within 35ms of the first upcoming note,
/// include notes slightly before the cursor boundary as the old filter did.
#[cfg(test)]
pub fn upcoming_staff_pitches(song: &Song, now: f64) -> Vec<u8> {
    if !now.is_finite() {
        return Vec::new();
    }
    let first_idx = song.notes.partition_point(|n| n.start < now - 0.01);
    let Some(first) = song.notes.get(first_idx) else {
        return Vec::new();
    };
    let low = first.start - 0.035;
    let high = first.start + 0.035;
    let begin = song.notes.partition_point(|n| n.start <= low);
    song.notes
        .iter()
        .skip(begin)
        .take_while(|n| n.start < high)
        .take(7)
        .map(|n| n.pitch)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn score(notes: Vec<Note>) -> Song {
        Song {
            name: "intervals".into(),
            metadata: Vec::new(),
            notes,
            commands: vec![],
            duration: 120.,
            tracks: 1,
            ppq: 480,
        }
    }
    fn note(start: f64, end: f64, pitch: u8) -> Note {
        Note {
            source_order: None,
            start,
            end,
            pitch,
            track: 0,
            channel: 0,
            velocity: 80,
        }
    }
    #[test]
    fn interval_queries_match_flat_scan_and_preserve_draw_order() {
        let song = score(vec![
            note(0., 100., 60),
            note(1., 2., 61),
            note(2., 2., 62),
            note(2., 7., 63),
            note(6., 6.5, 64),
            note(10., 11., 65),
            note(20., 30., 66),
        ]);
        let index = VisibleNotes::new(&song);
        assert_eq!(index.pitch_range(), (56, 70));
        assert_eq!(VisibleNotes::new(&score(vec![])).pitch_range(), (32, 100));
        for t in [
            0., 1., 1.999, 2., 4., 6., 6.5, 9., 10., 11., 30., 100., 101.,
        ] {
            for h in [0., 0.1, 2., 5.] {
                let mut actual = Vec::new();
                index.visit(&song, t, h, |n| actual.push(n.pitch));
                let expected = song
                    .notes
                    .iter()
                    .take_while(|n| n.start <= t + h)
                    .filter(|n| n.end >= t)
                    .map(|n| n.pitch)
                    .collect::<Vec<_>>();
                assert_eq!(actual, expected, "t={t} h={h}");
            }
        }
        assert_eq!(
            VisibleNotes::new(&score(vec![])).visit(&score(vec![]), 0., 5., |_| panic!("empty")),
            0
        );
        assert_eq!(index.visit(&song, f64::NAN, 4., |_| panic!("invalid")), 0);
        assert_eq!(index.visit(&song, 2., -1., |_| panic!("invalid")), 0);
    }
    #[test]
    fn normalized_release_changes_visibility_without_changing_source_identity() {
        let song = score(vec![note(0., 2., 60), note(1., 3., 60)]);
        let mut prepared = song.clone();
        prepared.notes[1].end = 2.;
        prepared.notes[1].track = 1;
        prepared.notes[1].channel = 1;
        let index = VisibleNotes::with_projection(&song, Some(&prepared));
        let mut found = Vec::new();
        index.visit_timed(&song, 1.5, 0., |n, t| {
            found.push((n.track, n.channel, n.end, t))
        });
        assert_eq!(found, vec![(0, 0, 2., (0., 2.)), (0, 0, 3., (1., 2.))]);
        found.clear();
        index.visit_timed(&song, 2.1, 0., |n, t| {
            found.push((n.track, n.channel, n.end, t))
        });
        assert!(found.is_empty());
        let mut raw_count = 0;
        VisibleNotes::new(&song).visit(&song, 2.1, 0., |_| raw_count += 1);
        assert_eq!(raw_count, 1);
    }
    #[test]
    fn staff_index_matches_original_scan_on_close_chords_and_long_songs() {
        let song = score(vec![
            note(0., 0.5, 48),
            note(2.000, 2.3, 60),
            note(2.010, 2.4, 64),
            note(2.034, 2.6, 67),
            note(2.035, 2.7, 69),
            note(8., 8.4, 71),
        ]);
        for now in [
            -0.02,
            0.,
            1.95,
            1.99,
            2.,
            2.03,
            2.04,
            7.999,
            8.,
            8.01,
            9.,
            f64::NAN,
        ] {
            let reference = song
                .notes
                .iter()
                .find(|n| n.start >= now - 0.01)
                .map(|first| {
                    song.notes
                        .iter()
                        .filter(|n| (n.start - first.start).abs() < 0.035)
                        .map(|n| n.pitch)
                        .take(7)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            assert_eq!(
                upcoming_staff_pitches(&song, now),
                reference,
                "cursor={now}"
            );
        }
        let mut score_long = score(
            (0..60_000)
                .map(|i| {
                    let t = f64::from(i) * 0.04;
                    note(t, t + 0.025, (i % 80 + 20) as u8)
                })
                .collect(),
        );
        // A preceding note within the strict 35ms tolerance is retained.
        score_long.notes.push(note(2_400., 2_400.3, 67));
        score_long.notes.sort_by(|a, b| a.start.total_cmp(&b.start));
        let at = 2_399.96;
        let expected = score_long
            .notes
            .iter()
            .find(|n| n.start >= at - 0.01)
            .map(|first| {
                score_long
                    .notes
                    .iter()
                    .filter(|n| (n.start - first.start).abs() < 0.035)
                    .map(|n| n.pitch)
                    .take(7)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        assert_eq!(upcoming_staff_pitches(&score_long, at), expected);
    }
    #[test]
    fn old_notes_are_pruned_without_scanning_the_entire_piece() {
        let mut notes = (0..100_000_u32)
            .map(|i| {
                let start = f64::from(i) * 0.03;
                note(start, start + 0.012, (i % 88 + 21) as u8)
            })
            .collect::<Vec<_>>();
        notes[0].end = 3_000.; // Very long note must remain visible.
        let song = score(notes);
        let index = VisibleNotes::new(&song);
        let mut count = 0;
        let visited = index.visit(&song, 2_900., 0.2, |_| count += 1);
        assert!(
            (7..=9).contains(&count),
            "expected long note and short notes: {count}"
        );
        assert!(
            visited < 140,
            "interval traversal must be sublinear: {visited} nodes"
        );
    }
}

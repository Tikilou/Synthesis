// SPDX-License-Identifier: AGPL-3.0-only
//! Complete source-isolated part playback for the instrument cards.
//! No commands from the file are replayed: no SysEx, bank resets or
//! controls can escape the preview lane. The selected GM patch is explicit.
use crate::{
    midi::{Note, Song},
    parts::Part,
};

pub(crate) fn excerpt(song: &Song, part: Part, keep: impl Fn(&Note) -> bool) -> Option<Song> {
    let mut notes = Vec::new();
    for note in song.notes.iter().filter(|n| Part::of(n) == part && keep(n)) {
        if !note.start.is_finite()
            || !note.end.is_finite()
            || note.end <= note.start
            || note.velocity == 0
            || note.pitch >= 128
        {
            continue;
        }
        notes.push(note.clone());
    }
    if notes.is_empty() {
        return None;
    }
    let first = notes.iter().map(|n| n.start).fold(f64::INFINITY, f64::min);
    for note in &mut notes {
        note.start -= first;
        note.end -= first;
        note.track = 0;
    }
    let duration = notes.iter().map(|n| n.end).fold(0., f64::max);
    Some(Song {
        name: "Instrument preview".into(),
        metadata: Vec::new(),
        notes,
        commands: Vec::new(),
        duration,
        ppq: song.ppq,
        tracks: 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_part_retains_every_note_and_source_channel() {
        let song = Song {
            name: "long".into(),
            metadata: vec![],
            commands: vec![],
            notes: (0..1000)
                .rev()
                .map(|i| Note {
                    track: 2,
                    channel: 9,
                    pitch: 36,
                    velocity: 90,
                    start: i as f64,
                    end: i as f64 + 0.5,
                    source_order: None,
                })
                .collect(),
            duration: 1000.,
            ppq: 480,
            tracks: 3,
        };
        let clip = excerpt(
            &song,
            Part {
                track: 2,
                channel: 9,
            },
            |_| true,
        )
        .unwrap();
        assert_eq!(clip.notes.len(), 1000);
        assert_eq!(clip.duration, 999.5);
        assert!(clip.notes.iter().all(|n| n.channel == 9));
        let mut line = crate::playback::Timeline::new(&clip);
        assert_eq!(line.advance(999.5).len(), 2000);
        assert!(line.active().next().is_none());
    }
    #[test]
    fn isolated_excerpt_preserves_all_chords_velocity_rests_and_duration() {
        let note = |track, channel, pitch, start, end| Note {
            track,
            channel,
            pitch,
            start,
            end,
            velocity: 77,
            source_order: None,
        };
        let song = Song {
            name: "fixture".into(),
            metadata: vec![],
            notes: vec![
                note(0, 0, 48, 0., 2.),
                note(1, 0, 60, 3., 4.),
                note(1, 0, 64, 3., 4.),
                note(1, 1, 72, 3., 6.),
                note(1, 0, 67, 5., 20.),
                note(1, 0, 69, 11., 12.),
            ],
            commands: vec![],
            duration: 20.,
            ppq: 480,
            tracks: 2,
        };
        let part = Part {
            track: 1,
            channel: 0,
        };
        let clip = excerpt(&song, part, |_| true).unwrap();
        assert_eq!(
            clip.notes
                .iter()
                .map(|n| (n.pitch, n.start, n.end, n.velocity, n.channel, n.track))
                .collect::<Vec<_>>(),
            vec![
                (60, 0., 1., 77, 0, 0),
                (64, 0., 1., 77, 0, 0),
                (67, 2., 17., 77, 0, 0),
                (69, 8., 9., 77, 0, 0)
            ]
        );
        assert_eq!(clip.duration, 17.);
        assert!(clip.commands.is_empty());
        assert_eq!(
            excerpt(&song, part, |n| n.pitch == 64).unwrap().notes.len(),
            1
        );
        assert!(excerpt(&song, part, |_| false).is_none());
        let mut timeline = crate::playback::Timeline::new(&clip);
        assert_eq!(timeline.advance(0.).len(), 2);
        assert_eq!(timeline.advance(1.).len(), 2);
        assert_eq!(timeline.advance(1.5).len(), 0);
        assert_eq!(timeline.advance(2.).len(), 1);
        assert_eq!(timeline.advance(8.).len(), 1);
        assert_eq!(timeline.advance(9.).len(), 1);
        assert_eq!(timeline.advance(17.).len(), 1);
        assert!(timeline.active().next().is_none());
    }
}

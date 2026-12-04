// SPDX-License-Identifier: AGPL-3.0-only
//! Independent editable track projections and lossless source-event retention.
use crate::{
    free_score::{Editor, Score, TrackId},
    free_score_export::sounding,
    free_score_import::notation,
    free_score_notation as nt, midi,
};
use std::collections::{BTreeMap, BTreeSet};

/// MIDI export and automatic audition: preserve source notes until a
/// corresponding displayed note changes. Unrepresented notes are retained.
pub(crate) fn edited_midi(score: &Score) -> Result<Option<Vec<u8>>, &'static str> {
    let Some(source) = &score.source else {
        return Ok(None);
    };
    if score.source_unchanged() {
        return Ok(Some(source.midi.clone()));
    }
    if score.tracks.is_empty() {
        return Ok(None);
    }
    let song = midi::parse(&source.midi, "source.mid").map_err(|_| "Document MIDI illisible")?;
    let timing = midi::score_timing_with_native(&source.midi, &song)
        .map_err(|_| "Document MIDI illisible")?
        .0
        .ok_or("Division temporelle SMPTE non prise en charge")?;
    let mut removed = BTreeSet::new();
    let mut added = Vec::new();
    let source_ticks: BTreeMap<_, _> = timing.notes.iter().map(|n| (n.source_order.0, n)).collect();
    let mut source_bpm = score.bpm;
    let mut meta = midi::ScoreMetaEdits::default();
    let tick = |t: u32| {
        (u64::from(t) * u64::from(timing.ppq) + u64::from(nt::TPQ / 2)) / u64::from(nt::TPQ)
    };
    let layout = score.layout();
    for &id in score.tracks.keys() {
        let mut baseline =
            notation(&song, &timing, false, Some(id)).map_err(|_| "Partition source illisible")?;
        source_bpm = baseline.score.bpm;
        if baseline.score.times != score.times {
            meta.meters = Some(
                score
                    .times
                    .iter()
                    .map(|(&m, &(n, d))| (tick(layout.start(usize::from(m))), n, d))
                    .collect(),
            );
        }
        if baseline.score.keys != score.keys {
            meta.keys = Some(
                score
                    .keys
                    .iter()
                    .map(|(&m, &k)| (tick(layout.start(usize::from(m))), k))
                    .collect(),
            );
        }
        let current = score.track_score(id).unwrap();
        let mut remain = BTreeMap::new();
        for key in sounding(&current) {
            *remain.entry(key).or_insert(0usize) += 1;
        }
        let mut changed = BTreeMap::<(u32, u32, u8), Vec<(u64, u64)>>::new();
        for key in sounding(&baseline.score) {
            let identity = baseline.identities.get_mut(&key).and_then(Vec::pop);
            if let Some(n) = remain.get_mut(&key).filter(|n| **n > 0) {
                *n -= 1;
                continue;
            }
            if let Some((on, off)) = identity {
                removed.insert(on);
                removed.extend(off);
                if let Some(note) = source_ticks.get(&on) {
                    changed
                        .entry((key.0, key.1, key.2))
                        .or_default()
                        .push((note.start_tick, note.end_tick));
                }
            }
        }
        for ((start, end, pitch, vel), count) in remain {
            for _ in 0..count {
                // A velocity-only change must not quantize the original attack/release.
                let (a, b) = changed
                    .get_mut(&(start, end, pitch))
                    .and_then(Vec::pop)
                    .unwrap_or_else(|| (tick(start), tick(end).max(tick(start) + 1)));
                added.push((id.0, id.1, a, b, pitch, vel));
            }
        }
    }
    let meta = (meta.meters.is_some() || meta.keys.is_some()).then_some(&meta);
    if removed.is_empty() && added.is_empty() && source_bpm == score.bpm && meta.is_none() {
        return Ok(Some(source.midi.clone()));
    }
    midi::edit_score_notes(
        &source.midi,
        &removed,
        &added,
        (source_bpm != score.bpm).then_some((source_bpm, score.bpm)),
        meta,
    )
    .map(Some)
    .map_err(|_| "Modification MIDI impossible")
}
pub(crate) fn musicxml(score: &Score, program: u8) -> Result<Vec<u8>, &'static str> {
    if score.tracks.is_empty() {
        return crate::free_score_export::musicxml(score, program);
    }
    fn xml_escape(s: &str) -> String {
        s.chars()
            .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
            .collect::<String>()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }
    let mut list = String::new();
    let mut parts = String::new();
    let last = score
        .tracks
        .keys()
        .filter_map(|&id| score.track_score(id))
        .map(|s| s.layout().measure_of(s.end().saturating_sub(1)))
        .max()
        .unwrap_or(0);
    for (index, row) in rows(score).into_iter().enumerate() {
        let lane = score.track_score(row.id).unwrap();
        if lane.is_empty() {
            continue;
        }
        let xml = String::from_utf8(crate::free_score_export::musicxml_through(
            &lane,
            row.program,
            last,
        )?)
        .map_err(|_| "Validation du document échouée")?;
        let (_, body) = xml
            .split_once("<part-list>")
            .ok_or("Validation du document échouée")?;
        let (header, part) = body
            .split_once("</part-list>")
            .ok_or("Validation du document échouée")?;
        let id = format!("P{}", index + 1);
        let instrument = format!("I{}", index + 1);
        let name = if row.name.is_empty() {
            format!("Track {} / {}", u32::from(row.id.0) + 1, row.id.1 + 1)
        } else {
            xml_escape(&row.name)
        };
        let header = header
            .replace("id=\"P1\"", &format!("id=\"{id}\""))
            .replace("id=\"I1\"", &format!("id=\"{instrument}\""))
            .replace(
                "<part-name>Session libre</part-name>",
                &format!("<part-name>{name}</part-name>"),
            )
            .replace(
                "<midi-channel>1</midi-channel>",
                &format!("<midi-channel>{}</midi-channel>", row.id.1 + 1),
            );
        list.push_str(&header);
        parts.push_str(
            &part
                .strip_suffix("</score-partwise>")
                .ok_or("Validation du document échouée")?
                .replace("id=\"P1\"", &format!("id=\"{id}\"")),
        );
    }
    if parts.is_empty() {
        return Err("Partition vide");
    }
    Ok(format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><score-partwise version=\"4.0\"><part-list>{list}</part-list>{parts}</score-partwise>").into_bytes())
}
pub(crate) type NoteSignature = Vec<(u8, u8, i64, i64)>;
pub(crate) fn notation_signature(score: &Score, program: u8) -> Result<NoteSignature, String> {
    let mut signature = Vec::new();
    let lanes = if score.tracks.is_empty() {
        vec![score.clone()]
    } else {
        score
            .tracks
            .keys()
            .filter_map(|&id| score.track_score(id))
            .collect()
    };
    for lane in lanes {
        if lane.is_empty() {
            continue;
        }
        let bytes = crate::free_score_export::midi(&lane, program, false).map_err(str::to_owned)?;
        let song = midi::parse(&bytes, "notation.mid").map_err(|e| e.to_string())?;
        signature.extend(song.notes.iter().map(|n| {
            (
                n.pitch,
                n.velocity,
                (n.start * 1e3).round() as i64,
                (n.end * 1e3).round() as i64,
            )
        }));
    }
    signature.sort_unstable();
    Ok(signature)
}
pub(crate) fn filter_audition(editor: &Editor, song: &mut midi::Song) {
    let tracks = &editor.score().tracks;
    let original = editor.playback_mode == crate::free_score::PlaybackMode::Original;
    let references = original.then(|| {
        tracks
            .iter()
            .map(|(&(track, ch), t)| ((track, t.reference_channel.unwrap_or(ch)), t.muted))
            .collect::<BTreeMap<_, _>>()
    });
    song.notes.retain(|n| {
        if let Some(references) = &references {
            !references
                .get(&(n.track, n.channel))
                .copied()
                .unwrap_or(false)
        } else {
            tracks.get(&(n.track, n.channel)).is_none_or(|t| !t.muted)
        }
    });
}
#[derive(Clone, Debug)]
pub(crate) struct ExactNote {
    pub order: (u64, Option<u64>),
    pub start: u64,
    pub end: u64,
    pub pitch: u8,
    pub velocity: u8,
}
pub(crate) struct ExactTrack {
    pub bytes: Vec<u8>,
    pub notes: Vec<ExactNote>,
    pub clock: midi::TempoTimeline,
}
impl ExactTrack {
    pub fn load(score: &Score, id: TrackId) -> Result<Self, &'static str> {
        let bytes = edited_midi(score)?.ok_or("Document MIDI illisible")?;
        Self::from_bytes(bytes, id)
    }
    fn from_bytes(bytes: Vec<u8>, id: TrackId) -> Result<Self, &'static str> {
        let song = midi::parse(&bytes, "edited.mid").map_err(|_| "Document MIDI illisible")?;
        let timing = midi::score_timing_with_native(&bytes, &song)
            .map_err(|_| "Document MIDI illisible")?
            .0
            .ok_or("Division temporelle SMPTE non prise en charge")?;
        let velocity: BTreeMap<_, _> = song
            .notes
            .iter()
            .filter_map(|n| n.source_order.map(|o| (o.0, n.velocity)))
            .collect();
        let notes = timing
            .notes
            .iter()
            .filter(|n| (n.track, n.channel) == id)
            .map(|n| ExactNote {
                order: n.source_order,
                start: n.start_tick,
                end: n.end_tick,
                pitch: n.pitch,
                velocity: velocity.get(&n.source_order.0).copied().unwrap_or(90),
            })
            .collect();
        Ok(Self {
            bytes,
            notes,
            clock: midi::TempoTimeline::new(&timing),
        })
    }
    pub fn edit(
        &self,
        id: TrackId,
        old: Option<usize>,
        new: Option<(u64, u64, u8, u8)>,
    ) -> Result<Vec<u8>, String> {
        let mut removed = BTreeSet::new();
        if let Some(index) = old {
            let n = self
                .notes
                .get(index)
                .ok_or("Sélectionnez une note existante")?;
            if new == Some((n.start, n.end, n.pitch, n.velocity)) {
                return Ok(self.bytes.clone());
            }
            removed.insert(n.order.0);
            removed.extend(n.order.1);
        }
        let added = new
            .map(|(a, b, p, v)| (id.0, id.1, a, b, p, v))
            .into_iter()
            .collect::<Vec<_>>();
        midi::edit_score_notes(&self.bytes, &removed, &added, None, None).map_err(|e| e.to_string())
    }
}
/// Materialize only the selected lane's exact notes into the base source.
/// Other staff edits stay independent and are applied during normal export.
pub(crate) fn replace_source_lane(
    source: &[u8],
    revised: &[u8],
    id: TrackId,
) -> Result<Vec<u8>, String> {
    let before = ExactTrack::from_bytes(source.to_vec(), id)?;
    let after = ExactTrack::from_bytes(revised.to_vec(), id)?;
    let key = |n: &ExactNote| (n.start, n.end, n.pitch, n.velocity);
    let mut remaining = BTreeMap::new();
    for n in &after.notes {
        *remaining.entry(key(n)).or_insert(0usize) += 1;
    }
    let mut removed = BTreeSet::new();
    for n in &before.notes {
        if let Some(count) = remaining.get_mut(&key(n)).filter(|n| **n > 0) {
            *count -= 1;
        } else {
            removed.insert(n.order.0);
            removed.extend(n.order.1);
        }
    }
    let mut added = Vec::new();
    for ((start, end, pitch, velocity), count) in remaining {
        added.extend(std::iter::repeat_n(
            (id.0, id.1, start, end, pitch, velocity),
            count,
        ));
    }
    if removed.is_empty() && added.is_empty() {
        return Ok(source.to_vec());
    }
    midi::edit_score_notes(source, &removed, &added, None, None).map_err(|e| e.to_string())
}
pub(crate) struct TrackRow {
    pub id: TrackId,
    pub name: String,
    pub program: u8,
    pub notes: usize,
    pub muted: bool,
    pub active: bool,
}
pub(crate) fn rows(score: &Score) -> Vec<TrackRow> {
    let song = score
        .source
        .as_ref()
        .and_then(|s| midi::parse(&s.midi, "source.mid").ok());
    score
        .tracks
        .iter()
        .map(|(&id, layer)| {
            let name = song
                .as_ref()
                .and_then(|s| s.metadata.iter().find(|m| m.track == id.0))
                .and_then(|m| m.track_name.clone())
                .unwrap_or_default();
            let program = song.as_ref().map_or(0, |s| {
                crate::instrument_program::program_for_part(
                    s,
                    crate::parts::Part {
                        track: id.0,
                        channel: id.1,
                    },
                )
            });
            let notes = score
                .track_voices(id)
                .unwrap()
                .iter()
                .flat_map(|v| v.values())
                .map(|c| c.pitches.len())
                .sum();
            TrackRow {
                id,
                name,
                program,
                notes,
                muted: layer.muted,
                active: score.active_track == Some(id),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn signature(song: &midi::Song, except: Option<TrackId>) -> Vec<(u16, u8, u8, u8, i64, i64)> {
        let mut v = song
            .notes
            .iter()
            .filter(|n| except != Some((n.track, n.channel)))
            .map(|n| {
                (
                    n.track,
                    n.channel,
                    n.pitch,
                    n.velocity,
                    (n.start * 1e9).round() as i64,
                    (n.end * 1e9).round() as i64,
                )
            })
            .collect::<Vec<_>>();
        v.sort_unstable();
        v
    }
    fn commands(song: &midi::Song) -> Vec<(u16, i64, midi::Command)> {
        song.commands
            .iter()
            .map(|c| (c.track, (c.at * 1e9).round() as i64, c.command.clone()))
            .collect()
    }
    fn verify(bytes: &[u8], name: &str) {
        let original = midi::parse(bytes, name).unwrap();
        let mut e = Editor::default();
        e.import_bytes(bytes, name).unwrap();
        let tracks = rows(e.score());
        assert_eq!(
            tracks.len(),
            original
                .notes
                .iter()
                .map(|n| (n.track, n.channel))
                .collect::<BTreeSet<_>>()
                .len()
        );
        assert_eq!(edited_midi(e.score()).unwrap().unwrap(), bytes);
        let xml = musicxml(e.score(), 0).unwrap();
        let smf = crate::musicxml::to_smf(&xml).unwrap();
        let parsed = midi::parse(&smf, "notation.xml").unwrap();
        let mut actual = parsed
            .notes
            .iter()
            .map(|n| {
                (
                    n.pitch,
                    n.velocity,
                    (n.start * 1e3).round() as i64,
                    (n.end * 1e3).round() as i64,
                )
            })
            .collect::<Vec<_>>();
        actual.sort_unstable();
        assert_eq!(
            actual,
            notation_signature(e.score(), 0).unwrap(),
            "multi-part MusicXML differs from written score"
        );
        let text = String::from_utf8(xml).unwrap();
        assert_eq!(
            text.matches("<score-part id=").count(),
            tracks.iter().filter(|r| r.notes > 0).count()
        );
        let id = tracks
            .iter()
            .find(|r| r.id.1 != 9 && r.notes > 0)
            .unwrap()
            .id;
        e.mark_saved();
        assert!(e.select_track(id));
        assert!(!e.dirty());
        e.solo_track(Some(id));
        let mut audible = original.clone();
        filter_audition(&e, &mut audible);
        assert!(audible.notes.iter().all(|n| (n.track, n.channel) == id));
        assert_eq!(
            audible.notes.len(),
            original
                .notes
                .iter()
                .filter(|n| (n.track, n.channel) == id)
                .count()
        );
        assert_eq!(edited_midi(e.score()).unwrap().unwrap(), bytes);
        e.solo_track(None);
        assert!(!e.dirty());
        let (vi, tick, pitch) = e
            .score()
            .voices
            .iter()
            .enumerate()
            .find_map(|(vi, v)| {
                v.iter()
                    .next()
                    .map(|(&t, c)| (vi, t, *c.pitches.keys().next().unwrap()))
            })
            .unwrap();
        e.sel_voice = vi;
        e.select(tick);
        e.selected_pitch = pitch;
        let old = e.selected_velocity().unwrap();
        let delta = if old < 127 { 1 } else { -1 };
        e.adjust_velocity(delta).unwrap();
        assert!(e.dirty());
        let output = edited_midi(e.score()).unwrap().unwrap();
        let edited = midi::parse(&output, name).unwrap();
        assert_eq!(signature(&original, Some(id)), signature(&edited, Some(id)));
        assert_eq!(commands(&original), commands(&edited));
        assert_eq!(original.notes.len(), edited.notes.len());
        // All unchanged source events on the edited lane remain unchanged,
        // except the one attack whose displayed velocity was modified.
        let mut before = signature(&original, None);
        let mut after = signature(&edited, None);
        let mut common = 0;
        while let (Some(a), Some(b)) = (before.last(), after.last()) {
            match a.cmp(b) {
                std::cmp::Ordering::Equal => {
                    common += 1;
                    before.pop();
                    after.pop();
                }
                std::cmp::Ordering::Greater => {
                    before.pop();
                }
                std::cmp::Ordering::Less => {
                    after.pop();
                }
            }
        }
        assert_eq!(
            common,
            original.notes.len() - 1,
            "unexpected changes outside edited note"
        );
        let mut a = original
            .notes
            .iter()
            .map(|n| {
                (
                    n.track,
                    n.channel,
                    n.pitch,
                    (n.start * 1e9).round() as i64,
                    (n.end * 1e9).round() as i64,
                )
            })
            .collect::<Vec<_>>();
        let mut b = edited
            .notes
            .iter()
            .map(|n| {
                (
                    n.track,
                    n.channel,
                    n.pitch,
                    (n.start * 1e9).round() as i64,
                    (n.end * 1e9).round() as i64,
                )
            })
            .collect::<Vec<_>>();
        a.sort_unstable();
        b.sort_unstable();
        assert_eq!(a, b, "velocity edit altered timing");
        let text = e.score().document();
        let decoded = Score::from_document(&text).unwrap();
        assert_eq!(&decoded, e.score());
        assert_eq!(edited_midi(&decoded).unwrap().unwrap(), output);
        e.undo();
        assert_eq!(edited_midi(e.score()).unwrap().unwrap(), bytes);
        let exact = ExactTrack::load(e.score(), id).unwrap();
        let n = exact.notes.first().unwrap();
        let v = if n.velocity < 127 {
            n.velocity + 1
        } else {
            n.velocity - 1
        };
        let revised = exact
            .edit(id, Some(0), Some((n.start, n.end, n.pitch, v)))
            .unwrap();
        e.apply_exact_midi(id, &revised).unwrap();
        assert_eq!(edited_midi(e.score()).unwrap().unwrap(), revised);
        assert_eq!(
            e.score().source.as_ref().unwrap().original.as_deref(),
            Some(bytes)
        );
        let reopened = Score::from_document(&e.score().document()).unwrap();
        assert_eq!(&reopened, e.score());
        assert_eq!(edited_midi(&reopened).unwrap().unwrap(), revised);
        e.cycle_playback_mode();
        assert_eq!(e.source_playback(), Some(bytes));
        e.cycle_playback_mode();
        e.cycle_playback_mode();
        let exact = ExactTrack::load(e.score(), id).unwrap();
        let revised = exact.edit(id, Some(0), None).unwrap();
        e.apply_exact_midi(id, &revised).unwrap();
        assert_eq!(
            midi::parse(&revised, name).unwrap().notes.len(),
            original.notes.len() - 1
        );
        assert_eq!(
            signature(&original, Some(id)),
            signature(&midi::parse(&revised, name).unwrap(), Some(id))
        );
        e.undo();
        e.undo();
        assert_eq!(edited_midi(e.score()).unwrap().unwrap(), bytes);
        println!(
            "{name}: {} tracks, {} source notes, {} identical after one edit, {} MIDI commands preserved",
            tracks.len(),
            original.notes.len(),
            common,
            original.commands.len()
        );
    }
    #[test]
    fn exact_edit_keeps_other_tracks_written_voices_and_pending_edits() {
        let a = vec![0, 0x90, 60, 90, 120, 0x80, 60, 0, 0, 255, 47, 0];
        let b = vec![0, 0x91, 65, 80, 120, 0x81, 65, 0, 0, 255, 47, 0];
        let mut bytes = b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0".to_vec();
        for t in [a, b] {
            bytes.extend(b"MTrk");
            bytes.extend((t.len() as u32).to_be_bytes());
            bytes.extend(t);
        }
        let mut e = Editor::default();
        e.import_bytes(&bytes, "tracks.mid").unwrap();
        assert!(e.select_track((0, 0)));
        e.adjust_velocity(-10).unwrap();
        // Put a new note on the lower staff even though its pitch is high.
        e.set_voice(1);
        let d = nt::spell(72, 0, false).diatonic();
        e.insert_on_staff(12, 1, 72, d).unwrap();
        let written = e.score().voices.clone();
        let performance = edited_midi(e.score()).unwrap().unwrap();
        let id = (1, 1);
        let exact = ExactTrack::load(e.score(), id).unwrap();
        let n = &exact.notes[0];
        let bytes = exact
            .edit(id, Some(0), Some((n.start, n.end, n.pitch, 70)))
            .unwrap();
        e.apply_exact_midi(id, &bytes).unwrap();
        assert_eq!(e.score().voices, written);
        assert_eq!(e.score().active_track, Some((0, 0)));
        let projected = edited_midi(e.score()).unwrap().unwrap();
        assert_eq!(
            signature(&midi::parse(&bytes, "expected.mid").unwrap(), None),
            signature(&midi::parse(&projected, "actual.mid").unwrap(), None)
        );
        e.undo();
        assert_eq!(edited_midi(e.score()).unwrap().unwrap(), performance);
    }
    #[test]
    fn merged_attacks_edit_the_represented_velocity_only() {
        // Two overlapping attacks collapse onto the same written note.
        // The chord merger chooses 100, not the first velocity (40).
        let track = vec![
            0, 0x90, 60, 40, 1, 0x90, 60, 100, 119, 0x80, 60, 0, 1, 0x80, 60, 0, 0, 255, 47, 0,
        ];
        let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
        bytes.extend((track.len() as u32).to_be_bytes());
        bytes.extend(track);
        let mut e = Editor::default();
        e.import_bytes(&bytes, "overlap.mid").unwrap();
        assert_eq!(e.score().total_note_count(), 1);
        assert_eq!(e.selected_velocity(), Some(100));
        let exact = ExactTrack::load(e.score(), (0, 0)).unwrap();
        let before = e.score().clone();
        let n = &exact.notes[0];
        let unchanged = exact
            .edit((0, 0), Some(0), Some((n.start, n.end, n.pitch, n.velocity)))
            .unwrap();
        assert_eq!(unchanged, bytes);
        e.apply_exact_midi((0, 0), &unchanged).unwrap();
        assert_eq!(e.score(), &before);
        assert!(!e.can_undo());
        e.adjust_velocity(-10).unwrap();
        let revised = edited_midi(e.score()).unwrap().unwrap();
        let original = midi::parse(&bytes, "original.mid").unwrap();
        let edited = midi::parse(&revised, "edited.mid").unwrap();
        assert_eq!(edited.notes.len(), 2);
        for (a, b) in original.notes.iter().zip(&edited.notes) {
            assert_eq!((a.start, a.end, a.pitch), (b.start, b.end, b.pitch));
            assert_eq!(b.velocity, if a.velocity == 100 { 90 } else { 40 });
        }
    }
    #[test]
    fn multichannel_edits_mute_solo_native_roundtrip_and_undo() {
        // Two tracks sharing a channel, one track with a second channel,
        // off-grid attacks, pitch bend, tempo change, and percussion.
        let a = vec![
            0, 255, 81, 3, 7, 161, 32, 0, 192, 12, 0, 176, 7, 100, 5, 144, 60, 90, 120, 128, 60, 0,
            0, 224, 0, 64, 0, 255, 81, 3, 11, 113, 176, 0, 255, 47, 0,
        ];
        let b = vec![
            0, 144, 67, 81, 120, 128, 67, 0, 0, 145, 72, 82, 120, 129, 72, 0, 0, 153, 36, 90, 24,
            137, 36, 0, 0, 255, 47, 0,
        ];
        let mut smf = b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0".to_vec();
        for t in [a, b] {
            smf.extend(b"MTrk");
            smf.extend((t.len() as u32).to_be_bytes());
            smf.extend(t);
        }
        verify(&smf, "multichannel.mid");
    }
    #[test]
    fn long_import_expands_measures_and_metadata_edit_preserves_track_chunks() {
        let mut smf = b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0".to_vec();
        // 140 measures at 480 PPQ. Proprietary and text metadata must
        // survive a velocity-only patch of track 0.
        let a = vec![
            0, 255, 81, 3, 7, 161, 32, 0, 255, 127, 3, 1, 2, 3, 0, 144, 60, 90, 120, 128, 60, 0, 0,
            255, 47, 0,
        ];
        let b = vec![
            0, 255, 3, 5, b'D', b'r', b'u', b'm', b's', 0x90, 0xb4, 0x00, 0x99, 36, 90, 120, 0x89,
            36, 0, 0, 255, 47, 0,
        ];
        // 0x90 0xb4 0x00 encodes 268800 ticks (140 bars).
        for t in [&a, &b] {
            smf.extend(b"MTrk");
            smf.extend((t.len() as u32).to_be_bytes());
            smf.extend(t);
        }
        let mut e = Editor::default();
        e.import_bytes(&smf, "long.mid").unwrap();
        assert!(usize::from(e.score().measures) > 128);
        let id = (0, 0);
        assert!(e.select_track(id));
        e.sel_voice = 0;
        e.select(0);
        e.selected_pitch = 60;
        e.adjust_velocity(1).unwrap();
        let edited = edited_midi(e.score()).unwrap().unwrap();
        // Exact unchanged second track and proprietary metadata.
        assert!(edited.ends_with(&b));
        assert!(edited.windows(6).any(|w| w == [255, 127, 3, 1, 2, 3]));
        e.adjust_key(1).unwrap();
        let bytes = edited_midi(e.score()).unwrap().unwrap();
        let song = midi::parse(&bytes, "long.mid").unwrap();
        assert!(
            song.metadata
                .iter()
                .flat_map(|m| &m.key_signatures)
                .any(|k| k.sharps_flats == 1)
        );
        assert_eq!(
            Score::from_document(&e.score().document()).as_ref(),
            Some(e.score())
        );
    }
    #[test]
    #[ignore = "requires local retro fixture"]
    fn multitrack_real_retro() {
        let path = std::env::var("SYNTHESIS_TEST_RETRO_TIMING_FILE").unwrap();
        let path = std::path::Path::new(&path);
        let bytes = crate::retro_input::convert_bytes(
            path,
            &retro_midi::read_file(path).unwrap(),
            Default::default(),
        )
        .unwrap();
        verify(&bytes, path.file_name().unwrap().to_str().unwrap());
    }
}

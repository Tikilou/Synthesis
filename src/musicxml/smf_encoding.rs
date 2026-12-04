// SPDX-License-Identifier: AGPL-3.0-only
//! Standard MIDI event and track encoding.

use super::{
    HashMap, MAX_EVENTS, MAX_SMF_BYTES, MidiError, SmfEvent, SmfTrack, TrackBudget, bad, limit,
};

fn vlq(mut value: u32, out: &mut Vec<u8>) {
    let mut buffer = [0u8; 4];
    let mut index = 3;
    buffer[index] = (value & 0x7f) as u8;
    while {
        value >>= 7;
        value != 0
    } {
        index -= 1;
        buffer[index] = ((value & 0x7f) as u8) | 0x80;
    }
    out.extend_from_slice(&buffer[index..]);
}

pub(super) fn meta(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0xff, kind];
    vlq(payload.len().min(0x0fff_ffff) as u32, &mut bytes);
    bytes.extend_from_slice(payload);
    bytes
}

pub(super) fn split_part_by_key(
    events: Vec<(u64, u64, Vec<u8>)>,
    note_key: &HashMap<u64, u32>,
    name: &[u8],
    budget: &mut TrackBudget,
) -> Result<Vec<SmfTrack>, MidiError> {
    let staff_of = |event: &(u64, u64, Vec<u8>)| {
        let bytes = &event.2;
        let note_event = matches!(bytes.first(), Some(status) if (0x80..0xa0).contains(status))
            || bytes.starts_with(&[0xff, 0x7f]);
        note_event
            .then(|| note_key.get(&event.1).copied())
            .flatten()
    };
    let staves = events
        .iter()
        .filter_map(staff_of)
        .collect::<std::collections::BTreeSet<_>>();
    budget.track_count(staves.len().max(1))?;
    for event in &events {
        budget.event(event, 1)?;
    }
    if staves.len() <= 1 {
        return Ok(vec![events]);
    }
    let name_event = (0, 0, meta(0x03, name));
    budget.event(&name_event, staves.len() - 1)?;
    let staves: Vec<_> = staves.into_iter().collect();
    let mut copies = staves
        .iter()
        .enumerate()
        .map(|(index, _)| {
            if index == 0 {
                Vec::new()
            } else {
                vec![name_event.clone()]
            }
        })
        .collect::<Vec<_>>();
    for event in events {
        let copy = staff_of(&event)
            .and_then(|staff| staves.binary_search(&staff).ok())
            .unwrap_or(0);
        copies[copy].push(event);
    }
    Ok(copies)
}

fn midi_event_type(status: u8) -> u8 {
    if status < 0x80 {
        10
    } else if status >= 0xf0 {
        0
    } else {
        (status >> 4) - 5
    }
}

pub(super) fn split_tracks_by_program(
    tracks: Vec<Vec<(u64, u64, Vec<u8>)>>,
    note_program: &HashMap<(u64, u64), u8>,
) -> Result<Vec<SmfTrack>, MidiError> {
    let program_of = |event: &(u64, u64, Vec<u8>)| -> Option<u8> {
        let status = *event.2.first()?;
        match midi_event_type(status) {
            3 | 4 => note_program.get(&(event.0, event.1)).copied(),
            7 => event.2.get(1).copied(),
            _ => None,
        }
    };
    let mut out = Vec::new();
    let mut budget = TrackBudget::default();
    for track in tracks {
        let programs: std::collections::BTreeSet<u8> =
            track.iter().filter_map(program_of).collect();
        budget.track_count(programs.len().max(1))?;
        for event in &track {
            budget.event(
                event,
                if program_of(event).is_some() {
                    1
                } else {
                    programs.len().max(1)
                },
            )?;
        }
        if programs.len() <= 1 {
            out.push(track);
            continue;
        }
        let programs: Vec<u8> = programs.into_iter().collect();
        let mut copies = vec![Vec::new(); programs.len()];
        for event in track {
            let kind = event
                .2
                .first()
                .map(|status| midi_event_type(*status))
                .unwrap_or(0);
            let by_program = matches!(kind, 3 | 4 | 7);
            match (by_program, program_of(&event)) {
                (true, Some(program)) => {
                    if let Some(index) = programs.iter().position(|known| *known == program) {
                        copies[index].push(event);
                    }
                }
                _ => {
                    for copy in copies.iter_mut() {
                        copy.push(event.clone());
                    }
                }
            }
        }
        out.extend(copies);
    }
    Ok(out)
}

pub(super) fn split_tracks_by_channel(tracks: Vec<SmfTrack>) -> Result<Vec<SmfTrack>, MidiError> {
    let channel_of = |event: &(u64, u64, Vec<u8>)| -> Option<u8> {
        event
            .2
            .first()
            .filter(|status| **status < 0xf0)
            .map(|status| status & 0x0f)
    };
    let mut out = Vec::new();
    let mut budget = TrackBudget::default();
    for track in tracks {
        let channels = track
            .iter()
            .filter_map(channel_of)
            .collect::<std::collections::BTreeSet<_>>();
        budget.track_count(channels.len().max(1))?;
        for event in &track {
            budget.event(event, 1)?;
        }
        if channels.len() <= 1 {
            out.push(track);
            continue;
        }
        let channels: Vec<_> = channels.into_iter().collect();
        let mut copies = vec![Vec::new(); channels.len()];
        // Preserve the same per-channel order, moving rather than cloning.
        for event in track {
            let index = channel_of(&event)
                .and_then(|ch| channels.binary_search(&ch).ok())
                .unwrap_or(0);
            copies[index].push(event);
        }
        out.extend(copies);
    }
    Ok(out)
}

pub(super) fn distribute_channel_commands(
    tracks: Vec<Vec<(u64, u64, Vec<u8>)>>,
    enabled: bool,
) -> Result<Vec<SmfTrack>, MidiError> {
    let mut budget = TrackBudget::default();
    for track in &tracks {
        budget.track(track)?;
    }
    if !enabled || tracks.len() <= 1 {
        return Ok(tracks);
    }
    let command = |event: &&SmfEvent| {
        matches!(
            event.2.first(),
            Some(status) if (0x80..0xa0).contains(status) || (0xa0..0xf0).contains(status)
        ) && !matches!(event.2.first(), Some(status) if (0x90..0xa0).contains(status))
    };
    for event in tracks[0].iter().filter(command) {
        budget.event(event, tracks.len() - 1)?;
    }
    let mut tracks = tracks;
    let (first, others) = tracks.split_first_mut().expect("at least two tracks");
    for track in others {
        track.extend(first.iter().filter(command).cloned());
    }
    Ok(tracks)
}

pub(super) fn track_chunk(mut events: Vec<(u64, u64, Vec<u8>)>) -> Result<Vec<u8>, MidiError> {
    if events.len() > MAX_EVENTS {
        return Err(bad("trop d'événements MIDI"));
    }
    events.sort_by_key(|event| (event.0, event.1));
    let end_tick = events.last().map_or(0, |event| event.0);
    events.push((end_tick, u64::MAX, vec![0xff, 0x2f, 0]));
    let mut data = Vec::new();
    let mut previous = 0u64;
    for (tick, _, bytes) in events {
        let delta = tick.saturating_sub(previous);
        if delta > 0x0fff_ffff {
            return Err(bad("delta de piste trop long"));
        }
        vlq(delta as u32, &mut data);
        data.extend(bytes);
        if data.len() > MAX_SMF_BYTES {
            return Err(limit("taille de la piste MIDI convertie"));
        }
        previous = tick;
    }
    let mut chunk = b"MTrk".to_vec();
    chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
    chunk.extend(data);
    Ok(chunk)
}

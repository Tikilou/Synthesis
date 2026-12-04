// SPDX-License-Identifier: AGPL-3.0-only
//! Minimal independent SMF format-1 writer for decoded native sequences.
use crate::{MAX_MIDI, Result};
pub type Event = (u32, u8, Vec<u8>);
fn vlq(mut v: u32, out: &mut Vec<u8>) {
    let mut b = [0; 4];
    let mut i = 3;
    b[i] = (v & 127) as u8;
    v >>= 7;
    while v != 0 && i > 0 {
        i -= 1;
        b[i] = (v & 127) as u8 | 128;
        v >>= 7;
    }
    out.extend_from_slice(&b[i..]);
}
pub fn text(kind: u8, value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let n = bytes.len().min(1024);
    let mut out = vec![255, kind];
    vlq(n as u32, &mut out);
    out.extend_from_slice(&bytes[..n]);
    out
}
pub fn tempo(bpm: u8) -> Result<Vec<u8>> {
    if bpm == 0 {
        return Err("Tempo MP2K nul".into());
    }
    let us = 60_000_000 / (u32::from(bpm) * 2);
    let b = us.to_be_bytes();
    Ok(vec![255, 81, 3, b[1], b[2], b[3]])
}
pub fn write(mut tracks: Vec<Vec<Event>>, division: u16) -> Result<Vec<u8>> {
    if tracks.is_empty() || tracks.len() > 64 {
        return Err("Nombre de pistes MIDI invalide".into());
    }
    let mut out = b"MThd\0\0\0\x06\0\x01".to_vec();
    out.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
    out.extend_from_slice(&division.to_be_bytes());
    for events in &mut tracks {
        events.sort_by_key(|e| (e.0, e.1));
        let mut last = 0;
        let mut track = Vec::new();
        for (tick, _, event) in events {
            let delta = *tick - last;
            if delta > 0x0fffffff {
                return Err("Delta MIDI trop grand".into());
            }
            vlq(delta, &mut track);
            track.extend_from_slice(event);
            last = *tick;
            if track.len() > MAX_MIDI {
                return Err("Piste MIDI trop volumineuse".into());
            }
        }
        track.extend_from_slice(&[0, 255, 47, 0]);
        out.extend_from_slice(b"MTrk");
        out.extend_from_slice(&(track.len() as u32).to_be_bytes());
        out.extend(track);
        if out.len() > MAX_MIDI {
            return Err("MIDI trop volumineux".into());
        }
    }
    Ok(out)
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Validated normalized register-event stream, musical timing and native SMF
//! generation. The external decoder emits no MIDI and has no UI/audio API.
use crate::{
    Result,
    smf::{self, Event},
};
const RATE: f64 = 44100.;
const PPQ: u16 = 960;
#[cfg(test)]
const MAX_SAMPLES: u32 = 44100 * 3600;
#[cfg(test)]
struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}
#[cfg(test)]
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.p.checked_add(n).ok_or("Flux rétro trop grand")?;
        let b = self.b.get(self.p..end).ok_or("Flux rétro tronqué")?;
        self.p = end;
        Ok(b)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
}
pub(crate) struct Note {
    pub(crate) on: u32,
    pub(crate) off: u32,
    pub(crate) pitch: u8,
    pub(crate) velocity: u8,
    pub(crate) bends: Vec<(u32, i32)>,
}
pub(crate) struct Track {
    pub(crate) channel: u8,
    pub(crate) name: String,
    pub(crate) notes: Vec<Note>,
}
pub(crate) struct Score {
    pub(crate) end: u32,
    pub(crate) loop_start: Option<u32>,
    pub(crate) fallback: u32,
    pub(crate) estimated: u32,
    pub(crate) tracks: Vec<Track>,
}
#[cfg(test)]
fn read(bytes: &[u8]) -> Result<Score> {
    let mut r = Reader { b: bytes, p: 0 };
    if r.take(4)? != b"RME1" {
        return Err("Signature flux rétro invalide".into());
    }
    let end = r.u32()?;
    let lp = r.i32()?;
    let fallback = r.u32()?;
    let estimated = r.u32()?;
    let count = r.u16()?;
    if end > MAX_SAMPLES || lp < -1 || lp >= 0 && lp as u32 > end || count == 0 || count > 63 {
        return Err("Chronologie ou nombre de pistes rétro invalide".into());
    }
    let mut tracks = Vec::with_capacity(count.into());
    let (mut notes, mut bends) = (0u32, 0u32);
    let mut channels = [false; 16];
    for _ in 0..count {
        let channel = r.u8()?;
        if channel > 15 || (channel != 9 && channels[channel as usize]) {
            return Err("Canaux mélodiques rétro non indépendants".into());
        }
        channels[channel as usize] = true;
        let len = r.u16()? as usize;
        if len > 1024 {
            return Err("Nom de piste trop long".into());
        }
        let name = String::from_utf8(r.take(len)?.to_vec()).map_err(|_| "Nom de piste invalide")?;
        let n = r.u32()?;
        notes = notes.checked_add(n).ok_or("Nombre de notes invalide")?;
        if notes > 300000 {
            return Err("Trop de notes rétro".into());
        }
        let mut track = Track {
            channel,
            name,
            notes: Vec::with_capacity(n as usize),
        };
        for _ in 0..n {
            let on = r.u32()?;
            let off = r.u32()?;
            let pitch = r.u8()?;
            let velocity = r.u8()?;
            let nb = r.u32()?;
            if on > end
                || off < on
                || off > MAX_SAMPLES
                || pitch > 127
                || velocity == 0
                || velocity > 127
            {
                return Err("Note rétro invalide".into());
            }
            bends = bends.checked_add(nb).ok_or("Trop de modulations")?;
            if bends > 500000 {
                return Err("Trop de modulations".into());
            }
            let mut bb = Vec::with_capacity(nb as usize);
            let mut previous = on;
            for _ in 0..nb {
                let t = r.u32()?;
                let v = r.i32()?;
                if t < previous || t > off || v.abs_diff(0) > 2_001_000 {
                    return Err("Modulation rétro invalide".into());
                }
                previous = t;
                bb.push((t, v));
            }
            track.notes.push(Note {
                on,
                off,
                pitch,
                velocity,
                bends: bb,
            });
        }
        tracks.push(track);
    }
    if r.p != bytes.len() || notes == 0 {
        return Err("Flux rétro incomplet ou vide".into());
    }
    Ok(Score {
        end,
        loop_start: (lp >= 0).then_some(lp as u32),
        fallback,
        estimated,
        tracks,
    })
}
/// Infer a single conservative metric from melodic attack intervals. The
/// exact original seconds remain authoritative; this only adjusts the grid.
/// No reliable pulse -> 120 BPM, explicitly marked as a fallback.
fn tempo(score: &Score) -> (u32, bool) {
    let mut onsets: Vec<_> = score
        .tracks
        .iter()
        .filter(|t| t.channel != 9)
        .flat_map(|t| t.notes.iter().map(|n| n.on))
        .collect();
    onsets.sort_unstable();
    onsets.dedup();
    let intervals: Vec<f64> = onsets
        .windows(2)
        .map(|w| f64::from(w[1] - w[0]) / RATE)
        .filter(|d| *d >= 0.04 && *d <= 2.)
        .take(2048)
        .collect();
    if intervals.len() < 7 {
        return (500000, false);
    }
    let mut best = (0., 120);
    for bpm in 60..=200 {
        let beat = 60. / f64::from(bpm);
        let mut score = 0.;
        for d in &intervals {
            let subdivisions = d / beat * 4.;
            let error = (subdivisions - subdivisions.round()).abs();
            if subdivisions >= 0.8 {
                let step = subdivisions.round() as u32;
                let weight = if step.is_multiple_of(4) {
                    1.
                } else if step.is_multiple_of(2) {
                    0.94
                } else {
                    0.82
                };
                score += (1. - error * 4.).max(0.) * weight;
            }
        }
        let fit = score / intervals.len() as f64;
        let prior = 1. - (f64::from(bpm) / 120.).log2().abs() * 0.08;
        if fit * prior > best.0 {
            best = (fit * prior, bpm);
        }
    }
    if best.0 < 0.78 {
        return (500000, false);
    }
    (60_000_000 / best.1, true)
}
fn program(name: &str) -> u8 {
    let n = name.to_ascii_lowercase();
    if n.contains("saw") {
        81
    } else if n.contains("triangle") || n.contains("bass") {
        38
    } else if n.contains("pulse") || n.contains("square") || n.contains("psg") {
        80
    } else if n.contains("wave") {
        85
    } else {
        0
    }
}

pub(crate) fn normalize_console(mut score: Score) -> Score {
    let mut hist = crate::dynamics::Histogram::default();
    for t in &score.tracks {
        for n in &t.notes {
            hist.add(t.channel, n.velocity);
        }
    }
    let curve = hist.curve();
    for t in &mut score.tracks {
        for n in &mut t.notes {
            n.velocity = curve.map(n.velocity);
        }
    }
    score
}
pub(crate) fn score_to_midi(score: Score, title: &str) -> Result<Vec<u8>> {
    let (us, inferred) = tempo(&score);
    let tick =
        |s: u32| (f64::from(s) * 1e6 * f64::from(PPQ) / (RATE * f64::from(us))).round() as u32;
    let b = us.to_be_bytes();
    let mut conductor = vec![
        (0, 0, smf::text(3, title)),
        (0, 0, vec![255, 81, 3, b[1], b[2], b[3]]),
        (0, 0, vec![255, 88, 4, 4, 2, 24, 8]),
        (
            0,
            1,
            smf::text(
                1,
                if inferred {
                    "Estimated tempo; absolute timing preserved"
                } else {
                    "Reference tempo 120 BPM; original meter unknown"
                },
            ),
        ),
    ];
    if score.fallback > 0 || score.estimated > 0 {
        conductor.push((
            0,
            1,
            smf::text(
                1,
                &format!(
                    "SPC BRR pitch: {} calibrated attacks, {} non-tonal or unresolved attacks (GM percussion or omitted)",
                    score.estimated, score.fallback
                ),
            ),
        ));
    }
    if let Some(s) = score.loop_start {
        conductor.push((tick(s), 1, smf::text(6, "LOOP START")));
        conductor.push((tick(score.end), 1, smf::text(6, "LOOP END")));
    }
    let mut end = score.end;
    let mut tracks: Vec<Vec<Event>> = vec![vec![]];
    for track in score.tracks {
        let c = track.channel;
        let mut events = vec![(0, 0, smf::text(3, &track.name))];
        if c != 9 {
            events.push((0, 1, vec![0xc0 | c, program(&track.name)]));
            for (cc, v) in [(101, 0), (100, 0), (6, 2), (38, 0), (101, 127), (100, 127)] {
                events.push((0, 1, vec![0xb0 | c, cc, v]));
            }
        }
        let mut bent = false;
        for n in track.notes {
            let on = tick(n.on);
            let off = tick(n.off).max(on + 1);
            end = end.max(n.off);
            if c != 9 {
                if bent && n.bends.first().is_none_or(|(t, _)| *t > n.on) {
                    events.push((on, 1, vec![0xe0 | c, 0, 64]));
                    bent = false;
                }
                for (t, bend) in n.bends {
                    let v = (8192. + f64::from(bend) / 2_000_000. * 8192.)
                        .round()
                        .clamp(0., 16383.) as u16;
                    events.push((
                        tick(t).clamp(on, off),
                        1,
                        vec![0xe0 | c, (v & 127) as u8, (v >> 7) as u8],
                    ));
                    bent = true;
                }
            }
            events.push((on, 2, vec![0x90 | c, n.pitch, n.velocity]));
            events.push((off, 0, vec![0x80 | c, n.pitch, 0]));
        }
        tracks.push(events);
    }
    conductor.push((tick(end), 1, smf::text(1, "END")));
    tracks[0] = conductor;
    smf::write(tracks, PPQ)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inferred_grid_does_not_invent_timing() {
        let track = Track {
            channel: 0,
            name: "Pulse".into(),
            notes: (0..20)
                .map(|n| Note {
                    on: n * 26460,
                    off: n * 26460 + 1000,
                    pitch: 60,
                    velocity: 100,
                    bends: vec![],
                })
                .collect(),
        };
        let score = Score {
            end: 20 * 26460,
            loop_start: None,
            fallback: 0,
            estimated: 0,
            tracks: vec![track],
        };
        let (us, estimated) = tempo(&score);
        assert!(estimated);
        assert_eq!(us, 600000);
        let t = (26460f64 * 1e6 * f64::from(PPQ) / (RATE * f64::from(us))).round();
        assert_eq!(t, 960.);
        assert!(read(b"RME1").is_err());
    }
}

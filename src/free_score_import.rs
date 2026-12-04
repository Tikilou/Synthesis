// SPDX-License-Identifier: AGPL-3.0-only
//! Import of MIDI and MusicXML files into the editable free-score model.
//! MusicXML goes through the existing converter (`musicxml::to_smf`), whose
//! notation lanes keep staves, voices and written spelling. Exact rhythms
//! are kept; unquantized performances are quantized like a live capture.
use crate::free_score::{Score, ScoreTrack, TrackId};
use crate::free_score_capture::{self as capture, INote, Options};
use crate::free_score_notation as nt;
use std::collections::{BTreeMap, HashMap};

type SourceIdentities = BTreeMap<(u32, u32, u8, u8), Vec<(u64, Option<u64>)>>;

pub(crate) struct Imported {
    pub score: Score,
    pub notes: usize,
    pub dropped: usize,
    pub shortened: usize,
    pub truncated: usize,
    pub quantized: bool,
    pub tempo_changes: bool,
    pub musicxml: bool,
    pub source_retained: bool,
    pub identities: SourceIdentities,
}

impl Imported {
    pub fn summary(&self) -> String {
        let mut s = format!(
            "Partition importée : {} notes{}",
            self.notes,
            if self.quantized {
                ", rythme quantifié"
            } else {
                ""
            }
        );
        if self.dropped + self.truncated > 0 {
            s.push_str(&format!(
                ", {} notes non représentées dans la notation",
                self.dropped + self.truncated
            ));
        }
        if self.shortened > 0 {
            s.push_str(&format!(", {} notes raccourcies", self.shortened));
        }
        if self.tempo_changes {
            s.push_str(", tempo initial seul conservé dans la notation");
        }
        if self.musicxml {
            s.push_str(" ; reprises déroulées");
        }
        s.push_str(if self.source_retained {
            " ; lecture originale conservée"
        } else {
            " ; lecture limitée à la notation"
        });
        s.push_str(" ; enregistrez au format natif pour poursuivre l’édition");
        s
    }
}

fn is_musicxml(bytes: &[u8], name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".xml")
        || lower.ends_with(".musicxml")
        || lower.ends_with(".mxl")
        || bytes.starts_with(b"PK")
        || bytes.trim_ascii_start().starts_with(b"<")
}

/// Map a list of (tick, value) points to per-measure changes.
fn per_measure<T: Copy + PartialEq>(
    points: &[(f64, T)],
    default: T,
    len_of: impl Fn(u16, T) -> u32,
    count: usize,
) -> BTreeMap<u16, T> {
    let mut out = BTreeMap::new();
    let (mut at, mut cur, mut i) = (0f64, default, 0);
    for m in 0..count as u16 {
        while i < points.len() && points[i].0 < at + 0.5 {
            cur = points[i].1;
            i += 1;
        }
        if m == 0 || out.values().last() != Some(&cur) {
            out.insert(m, cur);
        }
        at += f64::from(len_of(m, cur));
    }
    out
}

pub(crate) fn import(bytes: &[u8], name: &str) -> Result<Imported, String> {
    let musicxml = is_musicxml(bytes, name);
    let smf = if musicxml {
        crate::musicxml::to_smf(bytes).map_err(|e| e.to_string())?
    } else {
        crate::midi::smf_payload(bytes)
            .map_err(|e| e.to_string())?
            .to_vec()
    };
    let song = crate::midi::parse(&smf, name).map_err(|e| e.to_string())?;
    let (timing, _) =
        crate::midi::score_timing_with_native(&smf, &song).map_err(|e| e.to_string())?;
    let timing = timing.ok_or("Division temporelle SMPTE non prise en charge")?;
    let ids: std::collections::BTreeSet<TrackId> =
        song.notes.iter().map(|n| (n.track, n.channel)).collect();
    let xml_parts: std::collections::BTreeSet<_> = timing
        .notes
        .iter()
        .filter_map(|n| n.notation_lane.as_ref().map(|l| l.part_id))
        .collect();
    let multitrack = !musicxml || xml_parts.len() > 1 || ids.len() == 1;
    if multitrack && (ids.len() > 256 || smf.len() > 2 * 1024 * 1024) {
        return Err("Partition hors des limites de l’éditeur".into());
    }
    let mut imported = notation(
        &song,
        &timing,
        musicxml,
        if multitrack {
            ids.iter().next().copied()
        } else {
            None
        },
    )?;
    if multitrack && !ids.is_empty() {
        let mut tracks = BTreeMap::new();
        let mut count = 0;
        let mut dropped = 0;
        let mut shortened = 0;
        let mut truncated = 0;
        let mut quantized = false;
        for id in ids {
            let lane = notation(&song, &timing, musicxml, Some(id))?;
            count += lane.notes;
            quantized |= lane.quantized;
            dropped += lane.dropped;
            shortened += lane.shortened;
            truncated += lane.truncated;
            tracks.insert(
                id,
                ScoreTrack {
                    voices: lane.score.voices,
                    muted: false,
                    reference_channel: None,
                },
            );
        }
        imported.score.voices = Default::default();
        imported.score.tracks = tracks;
        let id = *imported.score.tracks.keys().next().unwrap();
        imported.score.switch_track(id);
        imported.notes = count;
        imported.quantized = quantized;
        imported.dropped = dropped;
        imported.shortened = shortened;
        imported.truncated = truncated;
        if !imported.score.valid() {
            return Err("Partition hors des limites de l’éditeur".into());
        }
    }
    imported.source_retained = imported.score.retain_source(&smf);
    Ok(imported)
}

pub(crate) fn notation(
    song: &crate::midi::Song,
    timing: &crate::midi::ScoreTiming,
    musicxml: bool,
    part: Option<TrackId>,
) -> Result<Imported, String> {
    let ppq = f64::from(timing.ppq.max(1));
    let to_ticks = |t: u64| t as f64 * f64::from(nt::TPQ) / ppq;
    let velocity: HashMap<u64, u8> = song
        .notes
        .iter()
        .filter_map(|n| n.source_order.map(|(on, _)| (on, n.velocity)))
        .collect();
    let mut score = Score::default();
    if let Some(t) = timing.tempos.first() {
        score.bpm = ((60_000_000. / f64::from(t.microseconds_per_quarter.max(1))).round() as u32)
            .clamp(20, 400);
    }
    let tempo_changes = timing
        .tempos
        .windows(2)
        .any(|w| w[0].microseconds_per_quarter != w[1].microseconds_per_quarter);
    let mut meters: Vec<(f64, (u8, u8))> = timing
        .meters
        .iter()
        .filter_map(|m| {
            let den = u8::try_from(m.denominator).ok()?;
            nt::valid_signature(m.numerator, den).then_some((to_ticks(m.tick), (m.numerator, den)))
        })
        .collect();
    meters.sort_by(|a, b| a.0.total_cmp(&b.0));
    score.times = per_measure(&meters, (4, 4), |_, s| nt::measure_len(s), nt::MAX_MEASURES);
    let full = nt::Layout::with_count(&score.times, &score.keys, nt::MAX_MEASURES);
    let last = timing.notes.iter().map(|n| n.end_tick).max().unwrap_or(0);
    let required = (full.measure_of(to_ticks(last).ceil() as u32) + 2)
        .div_ceil(nt::DEFAULT_MEASURES)
        * nt::DEFAULT_MEASURES;
    score.measures = required.clamp(nt::DEFAULT_MEASURES, nt::MAX_MEASURES) as u16;
    score.times.retain(|&m, _| m < score.measures);
    // Key changes are applied at the first barline at or after them.
    let layout0 = score.layout();
    let mut keys: Vec<(f64, i8)> = timing
        .key_signatures
        .iter()
        .map(|k| (to_ticks(k.tick), k.sharps_flats.clamp(-7, 7)))
        .collect();
    keys.sort_by(|a, b| a.0.total_cmp(&b.0));
    score.keys = per_measure(
        &keys,
        0,
        |m, _| layout0.len(usize::from(m)),
        usize::from(score.measures),
    );
    score.keys.retain(|&m, _| m < score.measures);
    let layout = score.layout();
    // Exact rhythms are kept when every onset and release lands on a tick.
    let exact = timing
        .notes
        .iter()
        .filter(|n| part.is_none_or(|id| id == (n.track, n.channel)))
        .all(|n| {
            let (a, b) = (to_ticks(n.start_tick), to_ticks(n.end_tick));
            (a - a.round()).abs() < 1e-6
                && (b - b.round()).abs() < 1e-6
                && b.round() - a.round() >= 2.
        });
    // MusicXML voices are numbered per (part, staff) in order of appearance.
    let first_part = timing
        .notes
        .iter()
        .filter(|n| part.is_none_or(|id| id == (n.track, n.channel)))
        .filter_map(|n| n.notation_lane.as_ref().map(|l| l.part_id))
        .min();
    let mut voice_order: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
    let mut raw = Vec::new();
    let mut lanes = Vec::new();
    let mut truncated = 0;
    let mut ids = Vec::new();
    for n in &timing.notes {
        if part.is_some_and(|id| id != (n.track, n.channel))
            || (part.is_none() && n.channel == 9)
            || n.pitch > 127
        {
            continue;
        }
        let (on, off) = (to_ticks(n.start_tick), to_ticks(n.end_tick));
        if on >= f64::from(layout.end()) {
            truncated += 1;
            continue;
        }
        let vel = velocity
            .get(&n.source_order.0)
            .copied()
            .unwrap_or(90)
            .clamp(1, 127);
        let mut staff = None;
        let mut voice = None;
        let mut flip = false;
        if let Some(l) = &n.notation_lane {
            if Some(l.part_id) == first_part && (1..=2).contains(&l.staff) {
                staff = Some(l.staff as usize - 1);
                let order = voice_order.entry((l.part_id, l.staff)).or_default();
                let idx = order
                    .iter()
                    .position(|&v| v == l.voice_id)
                    .unwrap_or_else(|| {
                        order.push(l.voice_id);
                        order.len() - 1
                    });
                voice = Some(idx.min(1));
            }
            if let Some(sp) = &l.pitch_spelling {
                let key = layout.keys[layout.measure_of(on.round() as u32)];
                flip = nt::spell(n.pitch, key, false).step != sp.step
                    && nt::spell(n.pitch, key, true).step == sp.step;
            }
        }
        ids.push(n.source_order);
        raw.push(capture::Raw {
            pitch: n.pitch,
            velocity: vel,
            on,
            off: off.max(on),
        });
        lanes.push((staff, voice, flip));
    }
    if raw.is_empty() && part.is_none() && !song.notes.iter().any(|n| n.channel == 9) {
        return Err("Aucune note mélodique à importer".into());
    }
    let notes: Vec<INote> = if exact {
        raw.iter()
            .zip(&lanes)
            .map(|(r, &(staff, voice, flip))| INote {
                pitch: r.pitch,
                velocity: r.velocity,
                start: r.on.round() as u32,
                end: r.off.round() as u32,
                staff: staff.unwrap_or_else(|| crate::free_score::staff_for(r.pitch)),
                voice,
                flip,
            })
            .collect()
    } else {
        let (mut q, _) = capture::quantize(
            &raw,
            Options {
                grid: 6,
                triplets: true,
            },
        );
        for (n, &(staff, voice, flip)) in q.iter_mut().zip(&lanes) {
            if let Some(s) = staff {
                n.staff = s;
            }
            n.voice = voice;
            n.flip = flip;
        }
        q
    };
    let candidates: Vec<_> = notes
        .iter()
        .zip(ids)
        .map(|(n, id)| ((n.start, n.pitch), (n.end, n.velocity, id)))
        .collect();
    let report = capture::arrange(&mut score, &layout, notes, None);
    let mut by_start: BTreeMap<(u32, u8), Vec<_>> = BTreeMap::new();
    for (key, note) in candidates {
        by_start.entry(key).or_default().push(note);
    }
    let mut identities = BTreeMap::new();
    for key in crate::free_score_export::sounding(&score) {
        if let Some(candidates) = by_start.get_mut(&(key.0, key.2))
            && let Some((index, _)) =
                candidates
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, (end, vel, id))| {
                        (
                            u8::from(*vel != key.3),
                            end.abs_diff(key.1),
                            vel.abs_diff(key.3),
                            id.0,
                        )
                    })
        {
            // Match the audible velocity chosen by chord merging first,
            // then duration. Never consume a different attack just because
            // it appeared first in the source file.
            let (_, _, id) = candidates.remove(index);
            identities.entry(key).or_insert_with(Vec::new).push(id);
        }
    }
    if !score.valid()
        || (score.is_empty() && part.is_none() && !song.notes.iter().any(|n| n.channel == 9))
    {
        return Err("Import impossible : aucune note représentable".into());
    }
    let source_retained = false;
    let represented = identities.values().map(Vec::len).sum::<usize>();
    let original = song
        .notes
        .iter()
        .filter(|n| {
            part.is_none_or(|id| id == (n.track, n.channel)) && (part.is_some() || n.channel != 9)
        })
        .count();
    let dropped = original
        .saturating_sub(represented + truncated)
        .max(report.dropped);
    Ok(Imported {
        notes: score.note_count(),
        score,
        dropped,
        shortened: report.shortened,
        truncated,
        quantized: !exact,
        tempo_changes,
        musicxml,
        source_retained,
        identities,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::free_score::Editor;
    fn signature(bytes: &[u8]) -> Vec<(u8, u8, i64, i64)> {
        let s = crate::midi::parse(bytes, "x.mid").unwrap();
        let mut rows: Vec<_> = s
            .notes
            .iter()
            .map(|n| {
                (
                    n.pitch,
                    n.velocity,
                    (n.start * 1000.).round() as i64,
                    (n.end * 1000.).round() as i64,
                )
            })
            .collect();
        rows.sort_unstable();
        rows
    }
    fn rich_editor() -> Editor {
        let mut e = Editor::default();
        e.adjust_key(-2).unwrap();
        e.resize(48).unwrap();
        e.toggle(70, 90).unwrap(); // Bb in Bb major, voice 1
        e.set_voice(1);
        e.resize(24).unwrap();
        e.toggle(62, 70).unwrap();
        e.select(24);
        e.toggle(63, 71).unwrap();
        e.flip_enharmonic().unwrap(); // D# instead of Eb
        e.set_voice(0);
        e.select(48);
        e.select_pitch(43);
        e.resize(8).unwrap();
        for t in [48, 56, 64] {
            e.select(t);
            e.toggle(43, 80).unwrap();
        }
        e.select(72);
        e.select_pitch(72);
        e.resize(72).unwrap();
        e.toggle(72, 100).unwrap(); // tied over the barline
        e.select(96 * 2);
        e.cycle_signature().unwrap(); // 3/4
        e.select(96 * 2);
        e.resize(72).unwrap();
        e.toggle(65, 60).unwrap();
        e
    }
    #[test]
    fn musicxml_export_reimports_voices_ties_triplets_and_spelling() {
        let e = rich_editor();
        assert!(e.score().valid());
        let xml = e.musicxml(e.bpm(), 0).unwrap();
        let text = String::from_utf8(xml.clone()).unwrap();
        for needle in [
            "<tie type=\"start\"/>",
            "<tuplet type=\"start\" bracket=\"yes\"/>",
            "<voice>2</voice>",
            "<voice>5</voice>",
            "<fifths>-2</fifths>",
            "<beats>3</beats>",
            "<accidental>sharp</accidental>",
            "<rest measure=\"yes\"/>",
        ] {
            assert!(text.contains(needle), "{needle}");
        }
        let midi = e.midi(e.bpm(), 0).unwrap();
        let via_xml = crate::musicxml::to_smf(&xml).unwrap();
        assert_eq!(signature(&via_xml), signature(&midi));
        let back = import(&xml, "export.musicxml").unwrap();
        assert!(!back.quantized);
        assert_eq!(back.dropped + back.shortened + back.truncated, 0);
        assert_eq!(back.score.voices, e.score().voices);
        assert_eq!(back.score.times, e.score().times);
        assert_eq!(back.score.keys, e.score().keys);
        let from_midi = import(&midi, "export.mid").unwrap();
        assert_eq!(
            signature(&crate::free_score_export::midi(&from_midi.score, 0, false).unwrap()),
            signature(&midi)
        );
        assert_eq!(from_midi.score.times, e.score().times);
    }
    #[test]
    fn unquantized_midi_is_quantized_on_import() {
        // 480 PPQ, notes slightly off the grid: C4 quarter, D4 eighth.
        let mut track = vec![0, 0x90, 60, 90];
        for b in [0x83, 0x58] {
            track.push(b);
        } // 472
        track.extend([
            0x80, 60, 0, 0x0e, 0x90, 62, 80, 0x81, 0x6f, 0x80, 62, 0, 0, 255, 47, 0,
        ]);
        let mut smf = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
        smf.extend((track.len() as u32).to_be_bytes());
        smf.extend(track);
        let imported = import(&smf, "live.mid").unwrap();
        assert!(imported.quantized);
        let v = &imported.score.voices[0];
        assert_eq!(
            v.iter().map(|(&t, c)| (t, c.duration)).collect::<Vec<_>>(),
            [(0, 24), (24, 12)]
        );
    }
}

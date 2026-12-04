// SPDX-License-Identifier: AGPL-3.0-only
//! Exact exports of the free-score model: Standard MIDI File (format 0,
//! PPQ 480) and MusicXML 4.0 with two staves, independent voices, ties,
//! triplets, time/key signature changes and key-aware accidentals.
use crate::free_score::{Score, VOICES};
use crate::free_score_notation::{self as nt, Item};
use std::collections::HashMap;
use std::fmt::Write as _;

const PPQ_FACTOR: u32 = 480 / nt::TPQ;

fn vlq(mut n: u32, out: &mut Vec<u8>) {
    let mut b = [0; 4];
    let mut i = 3;
    b[i] = (n & 127) as u8;
    n >>= 7;
    while n > 0 {
        i -= 1;
        b[i] = (n & 127) as u8 | 128;
        n >>= 7;
    }
    out.extend_from_slice(&b[i..]);
}

fn last_measure(score: &Score, layout: &nt::Layout) -> usize {
    layout.measure_of(score.end().saturating_sub(1))
}

/// Sounding notes with ties merged: (start, end, pitch, velocity).
pub(crate) fn sounding(score: &Score) -> Vec<(u32, u32, u8, u8)> {
    let mut out = Vec::new();
    for vi in 0..VOICES {
        let voice = &score.voices[vi];
        for (&t, c) in voice {
            for (&p, &v) in &c.pitches {
                if score.tied_from_previous(vi, t, p) {
                    continue;
                }
                let (mut at, mut cur) = (t, c);
                while cur.tie {
                    match voice.get(&(at + cur.duration)) {
                        Some(n) if n.pitches.contains_key(&p) => {
                            at += cur.duration;
                            cur = n;
                        }
                        _ => break,
                    }
                }
                out.push((t, at + cur.duration, p, v));
            }
        }
    }
    out.sort_unstable();
    out
}

pub(crate) fn midi(score: &Score, program: u8, allow_empty: bool) -> Result<Vec<u8>, &'static str> {
    if score.is_empty() && !allow_empty {
        return Err("Partition vide");
    }
    if !(20..=400).contains(&score.bpm) || program > 127 {
        return Err("Tempo ou instrument invalide");
    }
    let layout = score.layout();
    let tempo = (60_000_000 / score.bpm).to_be_bytes();
    // (tick, order, bytes): metas, program, note-offs, then note-ons.
    let mut events: Vec<(u32, u8, Vec<u8>)> = vec![
        (0, 0, vec![255, 81, 3, tempo[1], tempo[2], tempo[3]]),
        (0, 1, vec![0xc0, program]),
    ];
    for m in 0..=last_measure(score, &layout) {
        let at = layout.start(m) * PPQ_FACTOR;
        let (n, d) = layout.sigs[m];
        if m == 0 || layout.sigs[m - 1] != (n, d) {
            events.push((at, 0, vec![255, 88, 4, n, d.trailing_zeros() as u8, 24, 8]));
        }
        let k = layout.keys[m];
        if m == 0 || layout.keys[m - 1] != k {
            events.push((at, 0, vec![255, 89, 2, k as u8, 0]));
        }
    }
    for (start, end, p, v) in sounding(score) {
        events.push((start * PPQ_FACTOR, 3, vec![0x90, p, v]));
        events.push((end * PPQ_FACTOR, 2, vec![0x80, p, 0]));
    }
    events.sort();
    let mut track = Vec::new();
    let mut last = 0;
    for (tick, _, bytes) in events {
        vlq(tick - last, &mut track);
        track.extend(bytes);
        last = tick;
    }
    track.extend([0, 255, 47, 0]);
    let mut out = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
    out.extend((track.len() as u32).to_be_bytes());
    out.extend(track);
    Ok(out)
}

/// Triplet group boundaries over a voice's items: (start, stop) flags.
pub(crate) fn tuplet_marks(items: &[Item<'_>]) -> Vec<(bool, bool)> {
    let mut marks = vec![(false, false); items.len()];
    let mut open: Option<(usize, u32, u32)> = None;
    for (i, it) in items.iter().enumerate() {
        let triplet =
            it.visible && !it.measure_rest && nt::value(it.dur).is_some_and(|v| v.triplet);
        if !triplet {
            if let Some((last, ..)) = open.take() {
                marks[last].1 = true;
            }
            continue;
        }
        let (span, acc) = match open {
            Some((_, span, acc)) => (span, acc + it.dur),
            None => {
                marks[i].0 = true;
                (nt::tuplet_span(it.dur), it.dur)
            }
        };
        if acc >= span {
            marks[i].1 = true;
            open = None;
        } else {
            open = Some((i, span, acc));
        }
    }
    if let Some((last, ..)) = open {
        marks[last].1 = true;
    }
    marks
}

/// Accidental to engrave per (voice, tick, pitch), in temporal order over
/// both voices of each staff, measure by measure.
pub(crate) fn accidentals(
    score: &Score,
    layout: &nt::Layout,
    m: usize,
) -> HashMap<(usize, u32, u8), Option<i8>> {
    let key = layout.keys[m];
    let (start, end) = (layout.start(m), layout.start(m + 1));
    let mut out = HashMap::new();
    for staff in 0..2 {
        let mut events: Vec<(u32, usize)> = (staff * 2..staff * 2 + 2)
            .flat_map(|vi| {
                score.voices[vi]
                    .range(start..end)
                    .map(move |(&t, _)| (t, vi))
            })
            .collect();
        events.sort_unstable();
        let mut state = nt::AccidentalState::default();
        for (t, vi) in events {
            let c = &score.voices[vi][&t];
            for &p in c.pitches.keys() {
                let s = nt::spell(p, key, c.flip.contains(&p));
                let tied = score.tied_from_previous(vi, t, p);
                out.insert((vi, t, p), state.show(s, key, tied));
            }
        }
    }
    out
}

fn time_modification(xml: &mut String, d: u32) {
    if nt::value(d).is_some_and(|v| v.triplet) {
        xml.push_str("<time-modification><actual-notes>3</actual-notes><normal-notes>2</normal-notes></time-modification>");
    }
}

fn type_and_dot(xml: &mut String, d: u32) {
    if let Some(v) = nt::value(d) {
        let _ = write!(xml, "<type>{}</type>", nt::type_name(v.base));
        if v.dotted {
            xml.push_str("<dot/>");
        }
    }
}

fn tuplet_notation(mark: (bool, bool)) -> &'static str {
    match mark {
        (true, true) => "<tuplet type=\"start\" bracket=\"yes\"/><tuplet type=\"stop\"/>",
        (true, false) => "<tuplet type=\"start\" bracket=\"yes\"/>",
        (false, true) => "<tuplet type=\"stop\"/>",
        _ => "",
    }
}

pub(crate) fn musicxml(score: &Score, program: u8) -> Result<Vec<u8>, &'static str> {
    musicxml_through(score, program, last_measure(score, &score.layout()))
}
pub(crate) fn musicxml_through(
    score: &Score,
    program: u8,
    last: usize,
) -> Result<Vec<u8>, &'static str> {
    if score.is_empty() {
        return Err("Partition vide");
    }
    if !(20..=400).contains(&score.bpm) || program > 127 {
        return Err("Tempo ou instrument invalide");
    }
    let layout = score.layout();
    let bpm = score.bpm;
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><score-partwise version=\"4.0\"><part-list><score-part id=\"P1\"><part-name>Session libre</part-name><score-instrument id=\"I1\"><instrument-name>Instrument GM</instrument-name></score-instrument><midi-instrument id=\"I1\"><midi-channel>1</midi-channel>",
    );
    let _ = write!(
        xml,
        "<midi-program>{}</midi-program></midi-instrument></score-part></part-list><part id=\"P1\">",
        u16::from(program) + 1
    );
    for m in 0..=last.min(layout.count() - 1) {
        let (start, len) = (layout.start(m), layout.len(m));
        let _ = write!(xml, "<measure number=\"{}\">", m + 1);
        let (n, d) = layout.sigs[m];
        let k = layout.keys[m];
        let new_key = m == 0 || layout.keys[m - 1] != k;
        let new_time = m == 0 || layout.sigs[m - 1] != (n, d);
        if new_key || new_time {
            xml.push_str("<attributes>");
            if m == 0 {
                let _ = write!(xml, "<divisions>{}</divisions>", nt::TPQ);
            }
            if new_key {
                let _ = write!(xml, "<key><fifths>{k}</fifths></key>");
            }
            if new_time {
                let _ = write!(
                    xml,
                    "<time><beats>{n}</beats><beat-type>{d}</beat-type></time>"
                );
            }
            if m == 0 {
                xml.push_str("<staves>2</staves><clef number=\"1\"><sign>G</sign><line>2</line></clef><clef number=\"2\"><sign>F</sign><line>4</line></clef>");
            }
            xml.push_str("</attributes>");
        }
        if m == 0 {
            let _ = write!(
                xml,
                "<direction><direction-type><metronome><beat-unit>quarter</beat-unit><per-minute>{bpm}</per-minute></metronome></direction-type><sound tempo=\"{bpm}\"/></direction>"
            );
        }
        let acc = accidentals(score, &layout, m);
        let mut first = true;
        for vi in 0..VOICES {
            let items = nt::staff_voice_items(score, &layout, vi, m);
            if items.is_empty() {
                continue;
            }
            if !first {
                let _ = write!(xml, "<backup><duration>{len}</duration></backup>");
            }
            first = false;
            let staff = vi / 2 + 1;
            let voice_no = [1, 2, 5, 6][vi];
            let two_voices = score.voices[vi / 2 * 2 + 1]
                .range(start..start + len)
                .next()
                .is_some();
            let stem = match (two_voices, vi % 2) {
                (false, _) => "",
                (true, 0) => "<stem>up</stem>",
                _ => "<stem>down</stem>",
            };
            let marks = tuplet_marks(&items);
            for (it, mark) in items.iter().zip(marks) {
                let Some(c) = it.chord else {
                    if !it.visible {
                        let _ = write!(
                            xml,
                            "<forward><duration>{}</duration><voice>{voice_no}</voice><staff>{staff}</staff></forward>",
                            it.dur
                        );
                    } else if it.measure_rest {
                        let _ = write!(
                            xml,
                            "<note><rest measure=\"yes\"/><duration>{}</duration><voice>{voice_no}</voice><staff>{staff}</staff></note>",
                            it.dur
                        );
                    } else {
                        let _ = write!(
                            xml,
                            "<note><rest/><duration>{}</duration><voice>{voice_no}</voice>",
                            it.dur
                        );
                        type_and_dot(&mut xml, it.dur);
                        time_modification(&mut xml, it.dur);
                        let _ = write!(xml, "<staff>{staff}</staff>");
                        let tn = tuplet_notation(mark);
                        if !tn.is_empty() {
                            let _ = write!(xml, "<notations>{tn}</notations>");
                        }
                        xml.push_str("</note>");
                    }
                    continue;
                };
                let next = score.voices[vi].get(&(it.start + c.duration));
                for (i, (&p, &v)) in c.pitches.iter().enumerate() {
                    let s = nt::spell(p, k, c.flip.contains(&p));
                    let stop = score.tied_from_previous(vi, it.start, p);
                    let start_tie = c.tie && next.is_some_and(|n| n.pitches.contains_key(&p));
                    let _ = write!(
                        xml,
                        "<note dynamics=\"{:.3}\">{}<pitch><step>{}</step>",
                        f64::from(v) * 100. / 90.,
                        if i == 0 { "" } else { "<chord/>" },
                        s.letter()
                    );
                    if s.alter != 0 {
                        let _ = write!(xml, "<alter>{}</alter>", s.alter);
                    }
                    let _ = write!(
                        xml,
                        "<octave>{}</octave></pitch><duration>{}</duration>",
                        s.octave, c.duration
                    );
                    if stop {
                        xml.push_str("<tie type=\"stop\"/>");
                    }
                    if start_tie {
                        xml.push_str("<tie type=\"start\"/>");
                    }
                    let _ = write!(xml, "<voice>{voice_no}</voice>");
                    type_and_dot(&mut xml, c.duration);
                    if let Some(Some(a)) = acc.get(&(vi, it.start, p)) {
                        let _ = write!(xml, "<accidental>{}</accidental>", nt::accidental_name(*a));
                    }
                    time_modification(&mut xml, c.duration);
                    let _ = write!(xml, "{stem}<staff>{staff}</staff>");
                    let tn = if i == 0 { tuplet_notation(mark) } else { "" };
                    if stop || start_tie || !tn.is_empty() {
                        xml.push_str("<notations>");
                        if stop {
                            xml.push_str("<tied type=\"stop\"/>");
                        }
                        if start_tie {
                            xml.push_str("<tied type=\"start\"/>");
                        }
                        let _ = write!(xml, "{tn}</notations>");
                    }
                    xml.push_str("</note>");
                }
            }
        }
        xml.push_str("</measure>");
    }
    xml.push_str("</part></score-partwise>");
    Ok(xml.into_bytes())
}

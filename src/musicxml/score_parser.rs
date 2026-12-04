// SPDX-License-Identifier: AGPL-3.0-only
//! MusicXML part, voice, timing and notation parsing.

use super::{
    GlobalEvent, GlobalKind, HashMap, MAX_EXPANDED_MEASURES, MAX_EXPANDED_NODES, MAX_MEASURES,
    MAX_NAME_BYTES, MAX_PARTS, MAX_QUARTERS, MAX_VOICE_BYTES, Measure, MeasureSource, MidiError,
    MidiInstrument, Node, NotationKeyEvent, ParseBudget, Part, PartInfo, Position,
    RoutePatchChange, ScorePart, TieEndpoint, TimedRoutePatchChange, XmlNote, bad, limit, meta,
    xml_int,
};

fn child_text<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<&'a str> {
    node.children()
        .find(|child| child.is_element() && child.tag_name().name() == name)?
        .text()
}

fn child_u32(node: Node<'_, '_>, name: &str) -> Option<u32> {
    child_text(node, name)?.trim().parse().ok()
}

fn note_staff_number(note: Node<'_, '_>) -> Result<u32, MidiError> {
    let Some(value) = child_text(note, "staff") else {
        return Ok(1);
    };
    let number = value
        .trim()
        .parse::<u32>()
        .map_err(|_| bad("numéro de portée de note MusicXML invalide"))?;
    if number == 0 {
        return Err(bad("numéro de portée de note MusicXML invalide"));
    }
    Ok(number)
}

fn parse_notation_clef(
    node: Node<'_, '_>,
) -> Result<Option<(u32, crate::midi::NotationClef)>, MidiError> {
    let staff = node
        .attribute("number")
        .map(|value| {
            let staff = value
                .parse::<u32>()
                .map_err(|_| bad("numéro de portée de clef MusicXML invalide"))?;
            if !(1..=8).contains(&staff) {
                return Err(bad("numéro de portée de clef MusicXML hors limites (1–8)"));
            }
            Ok(staff)
        })
        .transpose()?
        .unwrap_or(1);
    let sign = match child_text(node, "sign").map(str::trim) {
        Some("G") => 1,
        Some("F") => 2,
        Some("C") => 3,
        // Ignore percussion, TAB, none and unknown clef signs.
        _ => return Ok(None),
    };
    let octave_change = child_text(node, "clef-octave-change")
        .map(|value| {
            value
                .trim()
                .parse::<i8>()
                .map_err(|_| bad("clef-octave-change MusicXML invalide"))
        })
        .transpose()?
        .unwrap_or(0);
    if !(-2..=2).contains(&octave_change) {
        return Err(bad("clef-octave-change MusicXML hors limites (-2–2)"));
    }
    let line = match child_u32(node, "line") {
        Some(line) if (1..=5).contains(&line) => line as u8,
        Some(_) => return Err(bad("ligne de clef MusicXML hors limites (1–5)")),
        // When absent, use the standard MusicXML clef line.
        None => [2, 4, 3][sign as usize - 1],
    };
    Ok(Some((
        staff,
        crate::midi::NotationClef {
            sign,
            line,
            octave_change,
        },
    )))
}

fn optional_child_u32(node: Node<'_, '_>, name: &str) -> Result<Option<u32>, MidiError> {
    let mut children = node
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == name);
    let Some(child) = children.next() else {
        return Ok(None);
    };
    if children.next().is_some() {
        return Err(bad(format!("{name} MIDI dupliqué")));
    }
    let value = child
        .text()
        .ok_or_else(|| bad(format!("{name} MIDI vide")))?
        .trim()
        .parse::<u32>()
        .map_err(|_| bad(format!("{name} MIDI invalide")))?;
    Ok(Some(value))
}

fn optional_offset(node: Node<'_, '_>) -> Result<Option<(f64, bool)>, MidiError> {
    let mut offsets = node
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "offset");
    let Some(offset) = offsets.next() else {
        return Ok(None);
    };
    if offsets.next().is_some() {
        return Err(bad("offset MusicXML dupliqué"));
    }
    let value = offset
        .text()
        .ok_or_else(|| bad("offset MusicXML vide"))?
        .trim()
        .parse::<f64>()
        .map_err(|_| bad("offset MusicXML invalide"))?;
    if !value.is_finite() {
        return Err(bad("offset MusicXML non fini"));
    }
    Ok(Some((value, offset.attribute("sound") == Some("yes"))))
}

fn direction_playback_offset(
    direction: Node<'_, '_>,
    sound: Option<Node<'_, '_>>,
) -> Result<f64, MidiError> {
    if let Some(sound) = sound
        && let Some((offset, affects_playback)) = optional_offset(sound)?
    {
        return Ok(if affects_playback { offset } else { 0. });
    }
    let Some((offset, affects_playback)) = optional_offset(direction)? else {
        return Ok(0.);
    };
    if affects_playback { Ok(offset) } else { Ok(0.) }
}

fn sound_dynamics(sound: Node<'_, '_>) -> Result<Option<u8>, MidiError> {
    let Some(value) = sound.attribute("dynamics") else {
        return Ok(None);
    };
    let percent = value
        .parse::<f64>()
        .map_err(|_| bad("dynamics MusicXML invalide"))?;
    if !percent.is_finite() || percent < 0. {
        return Err(bad("dynamics MusicXML invalide"));
    }
    Ok(Some((percent * 90. / 100.).round().clamp(1., 127.) as u8))
}

fn sound_pedal_value(sound: Node<'_, '_>, name: &str) -> Result<Option<u8>, MidiError> {
    let Some(value) = sound.attribute(name) else {
        return Ok(None);
    };
    let value = match value {
        "yes" => 127,
        "no" => 0,
        numeric => {
            let percent = numeric
                .parse::<f64>()
                .map_err(|_| bad(format!("{name} invalide")))?;
            if !percent.is_finite() || !(0. ..=100.).contains(&percent) {
                return Err(bad(format!("{name} hors limites")));
            }
            (percent * 127. / 100.).round() as u8
        }
    };
    Ok(Some(value))
}

fn pan_degrees_to_midi(value: &str) -> Result<u8, MidiError> {
    let degrees = value
        .trim()
        .parse::<f64>()
        .map_err(|_| bad("pan MusicXML invalide"))?;
    if !degrees.is_finite() || !(-180. ..=180.).contains(&degrees) {
        return Err(bad("pan MusicXML hors limites"));
    }
    // MusicXML defines pan as an angle: -90° left, 0° ahead, +90° right,
    // and ±180° behind. MIDI CC10 is one-dimensional stereo pan, so retain
    // only the horizontal component. A rear position therefore maps to center.
    let horizontal = degrees.to_radians().sin();
    let value = if horizontal < 0. {
        (64. + horizontal * 64.).round()
    } else {
        (64. + horizontal * 63.).round()
    };
    Ok(value.clamp(0., 127.) as u8)
}

fn sound_pan_value(sound: Node<'_, '_>) -> Result<Option<u8>, MidiError> {
    let Some(value) = sound.attribute("pan") else {
        return Ok(None);
    };
    Ok(Some(pan_degrees_to_midi(value)?))
}

fn append_sound_tempo(
    sound: Node<'_, '_>,
    measure_index: usize,
    at: f64,
    global: &mut Vec<GlobalEvent>,
    global_order: &mut u64,
) -> Result<(), MidiError> {
    let Some(bpm) = sound.attribute("tempo") else {
        return Ok(());
    };
    let bpm = bpm.parse::<f64>().map_err(|_| bad("tempo invalide"))?;
    if !bpm.is_finite() || bpm <= 0. {
        return Err(bad("tempo invalide"));
    }
    let microseconds = (60_000_000. / bpm).round();
    if !(1.0..=16_777_215.0).contains(&microseconds) {
        return Err(bad("tempo hors limites MIDI"));
    }
    global.push(GlobalEvent {
        measure: measure_index,
        quarter: at,
        order: *global_order,
        kind: GlobalKind::Tempo(microseconds as u32),
    });
    *global_order += 1;
    Ok(())
}

pub(super) fn descendants<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Vec<Node<'a, 'input>> {
    node.descendants()
        .filter(move |child| child.is_element() && child.tag_name().name() == name)
        .collect()
}

fn attr_u32(node: Node<'_, '_>, name: &str) -> Option<u32> {
    node.attribute(name)?.parse().ok()
}

fn quarter_length(note: Node<'_, '_>, divisions: u32) -> Option<f64> {
    if let Some(duration) = child_u32(note, "duration") {
        return Some(f64::from(duration) / f64::from(divisions));
    }
    let base = match child_text(note, "type")? {
        "maxima" => 32.,
        "long" => 16.,
        "breve" => 8.,
        "whole" => 4.,
        "half" => 2.,
        "quarter" => 1.,
        "eighth" => 0.5,
        "16th" => 0.25,
        "32nd" => 0.125,
        "64th" => 0.0625,
        "128th" => 0.03125,
        "256th" => 0.015625,
        _ => return None,
    };
    let dots = note
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "dot")
        .count()
        .min(3);
    let dotted = base * (2. - 0.5f64.powi(dots as i32));
    let factor = note
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "time-modification")
        .and_then(|modification| {
            let actual = child_u32(modification, "actual-notes")?;
            let normal = child_u32(modification, "normal-notes")?;
            (actual > 0 && normal > 0).then_some(f64::from(normal) / f64::from(actual))
        })
        .unwrap_or(1.);
    Some(dotted * factor)
}

/// Notated length used for a grace note that has neither `<duration>` nor a
/// recognised `<type>`.
const GRACE_FALLBACK_QUARTERS: f64 = 0.125;
/// Longest sounding length of one slashed grace note (acciaccatura) when the
/// file gives no `steal-time-*` percentage: a thirty-second note.
const ACCIACCATURA_MAX_QUARTERS: f64 = 0.125;
/// Share of the reference note that grace notes may take when at least one of
/// them relies on its default length.
const GRACE_DEFAULT_STEAL_CAP: f64 = 0.5;
/// Share of the reference note that explicit `steal-time-*` percentages may
/// take, so the reference note always keeps an audible attack.
const GRACE_EXPLICIT_STEAL_CAP: f64 = 0.9;

/// Attributes of a MusicXML `<grace>` element.
#[derive(Clone, Copy, Debug)]
struct GraceMarks {
    slash: bool,
    steal_previous: Option<f64>,
    steal_following: Option<f64>,
}

fn grace_marks(note: Node<'_, '_>) -> Option<GraceMarks> {
    let grace = note
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "grace")?;
    // Unreadable percentages fall back to the default placement instead of
    // rejecting a file whose notes are otherwise playable.
    let percent = |name: &str| {
        grace
            .attribute(name)?
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(|value| value.clamp(0., 100.))
    };
    Some(GraceMarks {
        slash: grace.attribute("slash") == Some("yes"),
        steal_previous: percent("steal-time-previous"),
        steal_following: percent("steal-time-following"),
    })
}

/// One onset of a grace-note group: a single grace note or a grace chord.
#[derive(Clone, Debug)]
struct GraceSlot {
    notes: Vec<XmlNote>,
    nominal: f64,
    marks: GraceMarks,
    cursor: f64,
}

/// Last non-grace attack (note, chord or rest) of a voice in the current
/// measure, with the indices of the notes it pushed into `Measure::notes`.
#[derive(Clone, Debug, Default)]
struct VoiceAttack {
    start: f64,
    end: f64,
    notes: Vec<usize>,
}

/// Gives a pending grace group its sounding positions and appends it to
/// `notes`. Grace notes never move the measure cursor; their time is taken
/// from a neighbouring note of the same voice:
///
/// - by default, and with `steal-time-following`, the group is played on the
///   beat of the principal note, whose attack is delayed by the returned
///   amount while its end stays in place;
/// - with `steal-time-previous` (and no `steal-time-following`), or when the
///   group closes a measure without a principal note (`after_previous`), the
///   group ends on `beat` and the previous attack of the voice in this measure
///   is shortened accordingly; without such an attack the group falls back to
///   the on-beat placement.
///
/// Each grace onset lasts its `steal-time-*` percentage of the reference note
/// or, by default, its notated length (at most a thirty-second note when
/// slashed). Without explicit percentages the group never takes more than
/// half of the reference note; with them, never more than 90 %.
/// `make-time` is ignored: grace notes never lengthen a measure.
fn place_grace_group(
    slots: Vec<GraceSlot>,
    beat: f64,
    principal_length: f64,
    previous: Option<&VoiceAttack>,
    after_previous: bool,
    measure_index: usize,
    notes: &mut Vec<XmlNote>,
) -> f64 {
    const EPSILON: f64 = 1e-9;
    let wants_previous = after_previous
        || (slots.iter().any(|slot| slot.marks.steal_previous.is_some())
            && slots
                .iter()
                .all(|slot| slot.marks.steal_following.is_none()));
    let previous = previous
        .filter(|attack| wants_previous && attack.end - attack.start > EPSILON && beat > EPSILON);
    let before = previous.is_some();
    let reference = previous.map_or(principal_length, |attack| attack.end - attack.start);
    let explicit = |slot: &GraceSlot| {
        if before {
            slot.marks.steal_previous
        } else {
            slot.marks.steal_following
        }
    };
    let mut amounts = slots
        .iter()
        .map(|slot| match explicit(slot) {
            Some(percent) => reference * percent / 100.,
            None if slot.marks.slash => slot.nominal.min(ACCIACCATURA_MAX_QUARTERS),
            None => slot.nominal,
        })
        .collect::<Vec<_>>();
    let mut limit = if reference > EPSILON {
        reference
            * if slots.iter().all(|slot| explicit(slot).is_some()) {
                GRACE_EXPLICIT_STEAL_CAP
            } else {
                GRACE_DEFAULT_STEAL_CAP
            }
    } else {
        f64::INFINITY
    };
    if before {
        limit = limit.min(beat);
    }
    let total = amounts.iter().sum::<f64>();
    if total > limit {
        let scale = limit / total;
        amounts.iter_mut().for_each(|amount| *amount *= scale);
    }
    let total = amounts.iter().sum::<f64>();
    let mut onset = if before { beat - total } else { beat };
    if let Some(attack) = previous {
        for &index in &attack.notes {
            if let Some(note) = notes.get_mut(index)
                && note.start.measure == measure_index
                && note.end.measure == measure_index
                && note.start.quarter < onset
                && note.end.quarter > onset
            {
                note.end.quarter = onset;
            }
        }
    }
    for (slot, amount) in slots.into_iter().zip(amounts) {
        for mut note in slot.notes {
            note.start = Position {
                measure: measure_index,
                quarter: onset,
            };
            note.end = Position {
                measure: measure_index,
                quarter: onset + amount,
            };
            notes.push(note);
        }
        onset += amount;
    }
    if before {
        0.
    } else {
        total.min(principal_length.max(0.))
    }
}

pub(super) fn pitch(note: Node<'_, '_>) -> Result<Option<u8>, MidiError> {
    let Some(pitch) = note
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "pitch")
    else {
        return Ok(None);
    };
    let step = child_text(pitch, "step").ok_or_else(|| bad("pitch MusicXML sans step"))?;
    let natural = match step {
        "C" => 0,
        "D" => 2,
        "E" => 4,
        "F" => 5,
        "G" => 7,
        "A" => 9,
        "B" => 11,
        _ => return Err(bad("step de pitch MusicXML invalide")),
    };
    let octave = child_text(pitch, "octave")
        .ok_or_else(|| bad("pitch MusicXML sans octave"))?
        .trim()
        .parse::<i32>()
        .map_err(|_| bad("octave de pitch MusicXML invalide"))?;
    let alter = child_text(pitch, "alter").map_or(0, xml_int);
    let midi_pitch = (i64::from(octave) + 1) * 12 + i64::from(natural) + i64::from(alter);
    Ok(Some(
        u8::try_from(midi_pitch.clamp(0, 127)).expect("pitch MIDI clamped"),
    ))
}

fn notation_pitch_spelling(
    note: Node<'_, '_>,
) -> Result<Option<crate::midi::NotationPitchSpelling>, MidiError> {
    let Some(pitch) = note
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "pitch")
    else {
        return Ok(None);
    };
    let step =
        match child_text(pitch, "step").ok_or_else(|| bad("step absent du pitch MusicXML"))? {
            "C" => 0,
            "D" => 1,
            "E" => 2,
            "F" => 3,
            "G" => 4,
            "A" => 5,
            "B" => 6,
            _ => return Err(bad("step de pitch MusicXML invalide")),
        };
    let octave = child_text(pitch, "octave")
        .ok_or_else(|| bad("octave absent du pitch MusicXML"))?
        .trim()
        .parse::<u8>()
        .map_err(|_| bad("octave de pitch MusicXML invalide"))?;
    if octave > 9 {
        return Err(bad("octave de pitch MusicXML hors limites"));
    }
    let alter = child_text(pitch, "alter").map_or(0, xml_int);
    let accidental_node = note
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "accidental");
    let accidental = accidental_node.map(|node| node.text().unwrap_or_default().trim().to_owned());
    if accidental
        .as_deref()
        .is_some_and(|value| !valid_note_accidental(value))
    {
        return Err(bad("accidental MusicXML invalide"));
    }
    let accidental_smufl =
        accidental_node.and_then(|node| node.attribute("smufl").map(str::to_owned));
    if accidental_smufl
        .as_ref()
        .is_some_and(|value| value.is_empty() || value.len() > 255)
    {
        return Err(bad("accidental SMuFL MusicXML invalide"));
    }
    Ok(Some(crate::midi::NotationPitchSpelling {
        step,
        alter,
        octave,
        accidental,
        accidental_smufl,
    }))
}

fn valid_note_accidental(value: &str) -> bool {
    matches!(
        value,
        "sharp"
            | "natural"
            | "flat"
            | "double-sharp"
            | "sharp-sharp"
            | "flat-flat"
            | "natural-sharp"
            | "natural-flat"
            | "quarter-flat"
            | "quarter-sharp"
            | "three-quarters-flat"
            | "three-quarters-sharp"
            | "sharp-down"
            | "sharp-up"
            | "natural-down"
            | "natural-up"
            | "flat-down"
            | "flat-up"
            | "double-sharp-down"
            | "double-sharp-up"
            | "flat-flat-down"
            | "flat-flat-up"
            | "arrow-down"
            | "arrow-up"
            | "triple-sharp"
            | "triple-flat"
            | "slash-quarter-sharp"
            | "slash-sharp"
            | "slash-flat"
            | "double-slash-flat"
            | "sharp-1"
            | "sharp-2"
            | "sharp-3"
            | "sharp-5"
            | "flat-1"
            | "flat-2"
            | "flat-3"
            | "flat-4"
            | "sori"
            | "koron"
            | "other"
    )
}

fn dynamic_velocity(note: Node<'_, '_>) -> Result<Option<u8>, MidiError> {
    // MusicXML note@dynamics is expressed as a percentage of forte (90).
    // Keep the historical child-based extension as a fallback only.
    if let Some(value) = sound_dynamics(note)? {
        return Ok(Some(value));
    }
    Ok(note
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "dynamics")
        .and_then(|dynamics| attr_u32(dynamics, "dynamics"))
        .map(|value| value.clamp(1, 127) as u8))
}

pub(super) fn velocity_at(events: &[(u64, u64, u8)], tick: u64, order: u64) -> u8 {
    let index = events.partition_point(|(at, event_order, _)| (*at, *event_order) < (tick, order));
    index.checked_sub(1).map_or(88, |index| events[index].2)
}

fn named_dynamic(node: Node<'_, '_>) -> Option<u8> {
    let dynamics = node
        .descendants()
        .find(|child| child.is_element() && child.tag_name().name() == "dynamics")?;
    let mark = dynamics
        .children()
        .find(|child| child.is_element())?
        .tag_name()
        .name();
    Some(match mark {
        "pppp" => 24,
        "ppp" => 32,
        "pp" => 44,
        "p" => 56,
        "mp" => 68,
        "mf" => 80,
        "f" => 96,
        "ff" => 108,
        "fff" | "ffff" | "sf" | "sfz" | "sffz" | "fp" => 120,
        _ => return None,
    })
}

fn nearest_tie_endpoint(
    endpoints: &[TieEndpoint],
    stops_before_start: bool,
    at_quarter: f64,
    use_start: bool,
) -> Option<usize> {
    endpoints
        .iter()
        .enumerate()
        .filter(|(_, endpoint)| endpoint.stops_before_start == stops_before_start)
        .filter(|(_, endpoint)| {
            let gap = if use_start {
                endpoint.start_quarter - at_quarter
            } else {
                at_quarter - endpoint.end_quarter
            };
            gap.abs() <= 1e-7
        })
        .min_by(|(_, left), (_, right)| {
            let left_at = if use_start {
                left.start_quarter
            } else {
                left.end_quarter
            };
            let right_at = if use_start {
                right.start_quarter
            } else {
                right.end_quarter
            };
            let left_gap = if use_start {
                left_at - at_quarter
            } else {
                at_quarter - left_at
            };
            let right_gap = if use_start {
                right_at - at_quarter
            } else {
                at_quarter - right_at
            };
            left_gap.max(0.).total_cmp(&right_gap.max(0.))
        })
        .map(|(index, _)| index)
}

pub(super) fn part_info(
    score: Node<'_, '_>,
    part_id: &str,
    fallback_channel: u8,
) -> Result<PartInfo, MidiError> {
    let default_instrument = || MidiInstrument {
        id: None,
        channel: fallback_channel,
        bank: None,
        program: 0,
        volume: None,
        pan: None,
        midi_unpitched: None,
    };
    let Some(list) = score
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "part-list")
    else {
        return Ok(PartInfo {
            name: part_id.to_owned(),
            instruments: vec![default_instrument()],
        });
    };
    let Some(entry) = list.children().find(|child| {
        child.is_element()
            && child.tag_name().name() == "score-part"
            && child.attribute("id") == Some(part_id)
    }) else {
        return Ok(PartInfo {
            name: part_id.to_owned(),
            instruments: vec![default_instrument()],
        });
    };
    let name = child_text(entry, "part-name")
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(part_id)
        .trim();
    if name.len() > MAX_NAME_BYTES {
        return Err(limit("nom de partie"));
    }
    let name = name.to_owned();
    let score_instruments = descendants(entry, "score-instrument");
    let midi_instruments = descendants(entry, "midi-instrument");
    if score_instruments.len() > 128 || midi_instruments.len() > 128 {
        return Err(bad("trop d'instruments MIDI dans une partie"));
    }
    let mut instruments = Vec::new();
    if !score_instruments.is_empty() {
        if midi_instruments
            .iter()
            .any(|midi| midi.attribute("id").is_none())
        {
            return Err(bad("midi-instrument sans id"));
        }
        let mut seen = std::collections::HashSet::new();
        for score_instrument in score_instruments {
            let id = score_instrument
                .attribute("id")
                .filter(|id| !id.is_empty())
                .ok_or_else(|| bad("id de score-instrument absent"))?;
            if !seen.insert(id) {
                return Err(bad("id de score-instrument dupliqué"));
            }
            let matching = midi_instruments
                .iter()
                .copied()
                .filter(|midi| midi.attribute("id") == Some(id))
                .collect::<Vec<_>>();
            if matching.len() > 1 {
                return Err(bad("affectation midi-instrument dupliquée"));
            }
            instruments.push(midi_instrument(
                matching.first().copied(),
                Some(id.to_owned()),
                fallback_channel,
            )?);
        }
        if midi_instruments
            .iter()
            .any(|midi| midi.attribute("id").is_some_and(|id| !seen.contains(id)))
        {
            return Err(bad("midi-instrument sans score-instrument correspondant"));
        }
    } else if midi_instruments.is_empty() {
        instruments.push(default_instrument());
    } else {
        let unnamed = midi_instruments
            .iter()
            .filter(|midi| midi.attribute("id").is_none())
            .count();
        if unnamed > 0 && midi_instruments.len() > 1 {
            return Err(bad("midi-instrument multiple sans identifiant"));
        }
        let mut seen = std::collections::HashSet::new();
        for midi in midi_instruments {
            let id = midi.attribute("id").map(str::to_owned);
            if id.as_ref().is_some_and(|id| !seen.insert(id.clone())) {
                return Err(bad("id de midi-instrument dupliqué"));
            }
            instruments.push(midi_instrument(Some(midi), id, fallback_channel)?);
        }
    }
    Ok(PartInfo { name, instruments })
}

fn midi_instrument(
    midi: Option<Node<'_, '_>>,
    id: Option<String>,
    fallback_channel: u8,
) -> Result<MidiInstrument, MidiError> {
    let channel = midi
        .map(|node| optional_child_u32(node, "midi-channel"))
        .transpose()?
        .flatten()
        .map(|channel| {
            if !(1..=16).contains(&channel) {
                return Err(bad("midi-channel hors limites MusicXML"));
            }
            Ok((channel - 1) as u8)
        })
        .transpose()?
        .unwrap_or(fallback_channel);
    let bank = midi
        .map(|node| optional_child_u32(node, "midi-bank"))
        .transpose()?
        .flatten()
        .map(|bank| {
            if !(1..=16_384).contains(&bank) {
                return Err(bad("midi-bank hors limites MusicXML"));
            }
            Ok((bank - 1) as u16)
        })
        .transpose()?;
    let program = midi
        .map(|node| optional_child_u32(node, "midi-program"))
        .transpose()?
        .flatten()
        .map(|program| {
            if !(1..=128).contains(&program) {
                return Err(bad("midi-program hors limites MusicXML"));
            }
            Ok((program - 1) as u8)
        })
        .transpose()?
        .unwrap_or(0);
    let volume = midi.map(midi_instrument_volume).transpose()?.flatten();
    let pan = midi.map(midi_instrument_pan).transpose()?.flatten();
    let midi_unpitched = midi
        .map(|node| optional_child_u32(node, "midi-unpitched"))
        .transpose()?
        .flatten()
        .map(|note| {
            if !(1..=128).contains(&note) {
                return Err(bad("midi-unpitched hors limites MusicXML"));
            }
            Ok((note - 1) as u8)
        })
        .transpose()?;
    Ok(MidiInstrument {
        id,
        channel,
        bank,
        program,
        volume,
        pan,
        midi_unpitched,
    })
}

fn midi_instrument_volume(node: Node<'_, '_>) -> Result<Option<u8>, MidiError> {
    let mut children = node
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "volume");
    let Some(child) = children.next() else {
        return Ok(None);
    };
    if children.next().is_some() {
        return Err(bad("volume MIDI dupliqué"));
    }
    let percent = child
        .text()
        .ok_or_else(|| bad("volume MIDI vide"))?
        .trim()
        .parse::<f64>()
        .map_err(|_| bad("volume MIDI invalide"))?;
    if !percent.is_finite() || !(0. ..=100.).contains(&percent) {
        return Err(bad("volume MIDI hors limites"));
    }
    Ok(Some((percent * 127. / 100.).round() as u8))
}

fn midi_instrument_pan(node: Node<'_, '_>) -> Result<Option<u8>, MidiError> {
    let mut children = node
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "pan");
    let Some(child) = children.next() else {
        return Ok(None);
    };
    if children.next().is_some() {
        return Err(bad("pan MIDI dupliqué"));
    }
    let value = child.text().ok_or_else(|| bad("pan MIDI vide"))?;
    pan_degrees_to_midi(value).map(Some)
}

fn sound_route_pans(
    sound: Node<'_, '_>,
    instruments: &[MidiInstrument],
) -> Result<Vec<(usize, u8)>, MidiError> {
    let mut result = Vec::new();
    for change in sound
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "midi-instrument")
    {
        let Some(pan) = midi_instrument_pan(change)? else {
            continue;
        };
        let id = change
            .attribute("id")
            .filter(|id| !id.is_empty())
            .ok_or_else(|| bad("midi-instrument dynamique sans id"))?;
        let routes = instruments
            .iter()
            .enumerate()
            .filter(|(_, instrument)| instrument.id.as_deref() == Some(id))
            .map(|(route, _)| route)
            .collect::<Vec<_>>();
        if routes.is_empty() {
            return Err(bad("midi-instrument de sound sans route correspondante"));
        }
        for route in routes {
            if result.iter().any(|(existing, _)| *existing == route) {
                return Err(bad("pan de route dupliqué dans sound"));
            }
            result.push((route, pan));
        }
    }
    Ok(result)
}

fn sound_route_volumes(
    sound: Node<'_, '_>,
    instruments: &[MidiInstrument],
) -> Result<Vec<(usize, u8)>, MidiError> {
    let mut result = Vec::new();
    for change in sound
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "midi-instrument")
    {
        let Some(volume) = midi_instrument_volume(change)? else {
            continue;
        };
        let id = change
            .attribute("id")
            .filter(|id| !id.is_empty())
            .ok_or_else(|| bad("midi-instrument dynamique sans id"))?;
        let routes = instruments
            .iter()
            .enumerate()
            .filter(|(_, instrument)| instrument.id.as_deref() == Some(id))
            .map(|(route, _)| route)
            .collect::<Vec<_>>();
        if routes.is_empty() {
            return Err(bad("midi-instrument de sound sans route correspondante"));
        }
        for route in routes {
            if result.iter().any(|(existing, _)| *existing == route) {
                return Err(bad("volume de route dupliqué dans sound"));
            }
            result.push((route, volume));
        }
    }
    Ok(result)
}

fn sound_route_patches(
    sound: Node<'_, '_>,
    instruments: &[MidiInstrument],
) -> Result<Vec<RoutePatchChange>, MidiError> {
    let mut result = Vec::<RoutePatchChange>::new();
    for change in sound
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "midi-instrument")
    {
        let bank = optional_child_u32(change, "midi-bank")?
            .map(|bank| {
                if !(1..=16_384).contains(&bank) {
                    return Err(bad("midi-bank hors limites MusicXML"));
                }
                Ok((bank - 1) as u16)
            })
            .transpose()?;
        let program = optional_child_u32(change, "midi-program")?
            .map(|program| {
                if !(1..=128).contains(&program) {
                    return Err(bad("midi-program hors limites MusicXML"));
                }
                Ok((program - 1) as u8)
            })
            .transpose()?;
        if bank.is_none() && program.is_none() {
            continue;
        }
        let id = change
            .attribute("id")
            .filter(|id| !id.is_empty())
            .ok_or_else(|| bad("midi-instrument dynamique sans id"))?;
        let route = instruments
            .iter()
            .position(|instrument| instrument.id.as_deref() == Some(id))
            .ok_or_else(|| bad("midi-instrument de sound sans route correspondante"))?;
        if let Some(existing) = result.iter_mut().find(|existing| existing.route == route) {
            if bank.is_some() && existing.bank.is_some() {
                return Err(bad("banque de route dupliquée dans sound"));
            }
            if program.is_some() && existing.program.is_some() {
                return Err(bad("programme de route dupliqué dans sound"));
            }
            existing.bank = bank.or(existing.bank);
            existing.program = program.or(existing.program);
            continue;
        }
        result.push(RoutePatchChange {
            route,
            bank,
            program,
        });
    }
    Ok(result)
}

fn sound_route_unpitched(
    sound: Node<'_, '_>,
    instruments: &[MidiInstrument],
) -> Result<Vec<(usize, u8)>, MidiError> {
    let mut result = Vec::new();
    for change in sound
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "midi-instrument")
    {
        let Some(note) = optional_child_u32(change, "midi-unpitched")? else {
            continue;
        };
        if !(1..=128).contains(&note) {
            return Err(bad("midi-unpitched hors limites MusicXML"));
        }
        let id = change
            .attribute("id")
            .filter(|id| !id.is_empty())
            .ok_or_else(|| bad("midi-instrument dynamique sans id"))?;
        let route = instruments
            .iter()
            .position(|instrument| instrument.id.as_deref() == Some(id))
            .ok_or_else(|| bad("midi-instrument de sound sans route correspondante"))?;
        if result.iter().any(|(existing, _)| *existing == route) {
            return Err(bad("midi-unpitched de route dupliqué dans sound"));
        }
        result.push((route, (note - 1) as u8));
    }
    Ok(result)
}

fn sound_route_channels(
    sound: Node<'_, '_>,
    instruments: &[MidiInstrument],
) -> Result<Vec<(usize, u8)>, MidiError> {
    let mut result = Vec::new();
    for change in sound
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "midi-instrument")
    {
        let Some(channel) = optional_child_u32(change, "midi-channel")? else {
            continue;
        };
        if !(1..=16).contains(&channel) {
            return Err(bad("midi-channel hors limites MusicXML"));
        }
        let id = change
            .attribute("id")
            .filter(|id| !id.is_empty())
            .ok_or_else(|| bad("midi-instrument dynamique sans id"))?;
        let route = instruments
            .iter()
            .position(|instrument| instrument.id.as_deref() == Some(id))
            .ok_or_else(|| bad("midi-instrument de sound sans route correspondante"))?;
        if result.iter().any(|(existing, _)| *existing == route) {
            return Err(bad("canal de route dupliqué dans sound"));
        }
        result.push((route, (channel - 1) as u8));
    }
    Ok(result)
}

fn note_instruments(
    note: Node<'_, '_>,
    instruments: &[MidiInstrument],
) -> Result<Vec<usize>, MidiError> {
    let references = note
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "instrument")
        .take(129)
        .collect::<Vec<_>>();
    if references.len() > 128 {
        return Err(limit("références d'instruments par note"));
    }
    if references.is_empty() {
        return if instruments.len() == 1 {
            Ok(vec![0])
        } else {
            Err(bad("note sans instrument dans une partie multi-instrument"))
        };
    }
    let mut routes = Vec::with_capacity(references.len());
    for reference in references {
        let id = reference
            .attribute("id")
            .ok_or_else(|| bad("id de note/instrument absent"))?;
        let route = instruments
            .iter()
            .position(|instrument| instrument.id.as_deref() == Some(id))
            .ok_or_else(|| bad("note/instrument non déclaré dans la partie"))?;
        if !routes.contains(&route) {
            routes.push(route);
        }
    }
    Ok(routes)
}

fn note_pitches(
    note: Node<'_, '_>,
    instruments: &[MidiInstrument],
    unpitched_mappings: &[Option<u8>],
) -> Result<Vec<(u8, usize)>, MidiError> {
    let is_unpitched = note
        .children()
        .any(|child| child.is_element() && child.tag_name().name() == "unpitched");
    // The reference reader plays written pitch and ignores <transpose>.
    if let Some(sounding_pitch) = pitch(note)? {
        let routes = note_instruments(note, instruments)?;
        return Ok(routes
            .into_iter()
            .map(|route| (sounding_pitch, route))
            .collect());
    }
    if !is_unpitched {
        return Ok(Vec::new());
    }
    let routes = note_instruments(note, instruments)?;
    routes
        .into_iter()
        .map(|route| {
            unpitched_mappings
                .get(route)
                .copied()
                .flatten()
                .map(|pitch| (pitch, route))
                .ok_or_else(|| bad("note unpitched sans midi-unpitched déclaré"))
        })
        .collect()
}

pub(super) fn score_parts<'a, 'input>(
    score: Node<'a, 'input>,
) -> Result<(Vec<ScorePart<'a, 'input>>, bool), MidiError> {
    match score.tag_name().name() {
        "score-partwise" => {
            let parts = score
                .children()
                .filter(|child| child.is_element() && child.tag_name().name() == "part")
                .take(MAX_PARTS + 1)
                .map(|part| {
                    let id = part
                        .attribute("id")
                        .ok_or_else(|| bad("id de partie absent"))?;
                    if id.len() > MAX_NAME_BYTES {
                        return Err(limit("identifiant de partie"));
                    }
                    let measures = part
                        .children()
                        .filter(|child| child.is_element() && child.tag_name().name() == "measure")
                        .take(MAX_MEASURES + 1)
                        .map(|measure| MeasureSource {
                            wrapper: measure,
                            music: Some(measure),
                        })
                        .collect();
                    Ok(ScorePart {
                        id: id.to_owned(),
                        measures,
                    })
                })
                .collect::<Result<Vec<_>, MidiError>>()?;
            if parts.is_empty() || parts.len() > MAX_PARTS {
                return Err(bad("nombre de parties invalide"));
            }
            if parts.iter().any(|part| part.measures.len() > MAX_MEASURES)
                || parts.iter().map(|part| part.measures.len()).sum::<usize>()
                    > MAX_EXPANDED_MEASURES
            {
                return Err(limit("nombre de mesures source"));
            }
            Ok((parts, false))
        }
        _ => Err(bad("l'élément racine MusicXML doit être score-partwise \
             (Top-level MusicXML element should be score-partwise.)")),
    }
}
fn traditional_key_elements(fifths: i8) -> Vec<crate::midi::NotationKeyElement> {
    const SHARPS: [u8; 7] = [3, 0, 4, 1, 5, 2, 6];
    const FLATS: [u8; 7] = [6, 2, 5, 1, 4, 0, 3];
    let order = if fifths >= 0 { &SHARPS } else { &FLATS };
    order
        .iter()
        .take(usize::from(fifths.unsigned_abs()))
        .map(|&step| crate::midi::NotationKeyElement {
            step,
            alter: if fifths >= 0 { "1" } else { "-1" }.to_owned(),
            octave: None,
            accidental: None,
            smufl: None,
        })
        .collect()
}

fn valid_key_accidental(value: &str) -> bool {
    matches!(
        value,
        "" | "sharp"
            | "natural"
            | "flat"
            | "double-sharp"
            | "sharp-sharp"
            | "flat-flat"
            | "natural-sharp"
            | "natural-flat"
            | "quarter-flat"
            | "quarter-sharp"
            | "three-quarters-flat"
            | "three-quarters-sharp"
            | "sharp-down"
            | "sharp-up"
            | "natural-down"
            | "natural-up"
            | "flat-down"
            | "flat-up"
            | "double-sharp-down"
            | "double-sharp-up"
            | "flat-flat-down"
            | "flat-flat-up"
            | "arrow-down"
            | "arrow-up"
            | "triple-sharp"
            | "triple-flat"
            | "slash-quarter-sharp"
            | "slash-sharp"
            | "slash-flat"
            | "double-slash-flat"
            | "sharp-1"
            | "sharp-2"
            | "sharp-3"
            | "sharp-5"
            | "flat-1"
            | "flat-2"
            | "flat-3"
            | "flat-4"
            | "sori"
            | "koron"
            | "other"
    )
}

fn parse_key_shape(
    key: Node<'_, '_>,
    traditional_fifths: Option<i8>,
    cancel_fifths: Option<i8>,
) -> Result<crate::midi::NotationKeyShape, MidiError> {
    let has_steps = key
        .children()
        .any(|item| item.is_element() && item.tag_name().name() == "key-step");
    let has_traditional_fifths = key
        .children()
        .any(|item| item.is_element() && item.tag_name().name() == "fifths");
    if has_steps == has_traditional_fifths {
        return Err(bad(
            "armure MusicXML doit être traditionnelle ou non traditionnelle",
        ));
    }
    let mut shape = crate::midi::NotationKeyShape::default();
    if has_steps {
        let mut pending_step = None;
        for child in key.children().filter(Node::is_element) {
            match child.tag_name().name() {
                "key-step" => {
                    if pending_step.is_some() {
                        return Err(bad("key-step MusicXML sans key-alter associé"));
                    }
                    pending_step = Some(match child.text().unwrap_or_default().trim() {
                        "C" => 0,
                        "D" => 1,
                        "E" => 2,
                        "F" => 3,
                        "G" => 4,
                        "A" => 5,
                        "B" => 6,
                        _ => return Err(bad("key-step MusicXML invalide")),
                    });
                }
                "key-alter" => {
                    let step = pending_step
                        .take()
                        .ok_or_else(|| bad("key-alter MusicXML sans key-step associé"))?;
                    let alter = child.text().unwrap_or_default().trim();
                    let value = alter
                        .parse::<f64>()
                        .map_err(|_| bad("key-alter MusicXML invalide"))?;
                    if !value.is_finite() || !crate::midi::valid_key_alter_decimal(alter) {
                        return Err(bad("key-alter MusicXML hors limites"));
                    }
                    shape.elements.push(crate::midi::NotationKeyElement {
                        step,
                        alter: alter.to_owned(),
                        octave: None,
                        accidental: None,
                        smufl: None,
                    });
                }
                "key-accidental" => {
                    let accidental = child.text().unwrap_or_default().trim();
                    let smufl = child.attribute("smufl");
                    if !valid_key_accidental(accidental)
                        || accidental.len() > u8::MAX as usize
                        || smufl
                            .is_some_and(|value| value.is_empty() || value.len() > u8::MAX as usize)
                    {
                        return Err(bad("key-accidental MusicXML invalide"));
                    }
                    let element = shape
                        .elements
                        .last_mut()
                        .ok_or_else(|| bad("key-accidental MusicXML sans altération"))?;
                    if element.accidental.replace(accidental.to_owned()).is_some() {
                        return Err(bad("key-accidental MusicXML dupliqué"));
                    }
                    element.smufl = smufl.map(str::to_owned);
                }
                "key-octave" | "cancel" | "fifths" | "mode" => {}
                _ => return Err(bad("élément d'armure MusicXML non pris en charge")),
            }
        }
        if pending_step.is_some() {
            return Err(bad("key-step MusicXML sans key-alter associé"));
        }
        if shape.elements.is_empty() {
            return Err(bad("armure MusicXML non traditionnelle vide"));
        }
    } else if let Some(fifths) = traditional_fifths {
        shape.elements = traditional_key_elements(fifths);
    }
    if let Some(fifths) = cancel_fifths {
        shape.cancelled_elements = traditional_key_elements(fifths);
    }
    if shape.elements.len() > 64 || shape.cancelled_elements.len() > 64 {
        return Err(bad("trop d'éléments dans l'armure MusicXML"));
    }

    for octave_node in key
        .children()
        .filter(|item| item.is_element() && item.tag_name().name() == "key-octave")
    {
        let number = octave_node
            .attribute("number")
            .ok_or_else(|| bad("key-octave MusicXML sans numéro"))?
            .parse::<usize>()
            .map_err(|_| bad("numéro key-octave MusicXML invalide"))?;
        let octave = octave_node
            .text()
            .unwrap_or_default()
            .trim()
            .parse::<i8>()
            .map_err(|_| bad("octave MusicXML invalide dans key-octave"))?;
        if !(0..=9).contains(&octave) || number == 0 {
            return Err(bad("valeur key-octave MusicXML hors limites"));
        }
        let cancellation = match octave_node.attribute("cancel").unwrap_or("no") {
            "no" => false,
            "yes" if cancel_fifths.is_some() => true,
            "yes" => {
                return Err(bad(
                    "key-octave cancel=yes exige un élément cancel correspondant",
                ));
            }
            _ => return Err(bad("attribut cancel de key-octave invalide")),
        };
        let elements = if cancellation {
            &mut shape.cancelled_elements
        } else {
            &mut shape.elements
        };
        let element = elements
            .get_mut(number - 1)
            .ok_or_else(|| bad("numéro key-octave hors des éléments de l'armure"))?;
        element.octave = Some(octave);
    }
    Ok(shape)
}

pub(super) fn parse_part(
    measure_sources: &[MeasureSource<'_, '_>],
    measure_span_hints: Option<&[f64]>,
    name: String,
    instruments: Vec<MidiInstrument>,
    global: &mut Vec<GlobalEvent>,
    global_order: &mut u64,
    budget: &mut ParseBudget,
) -> Result<Part, MidiError> {
    let mut divisions = 1u32;
    let (mut beats, mut beat_type) = (4u8, 4u8);
    let mut staff_count = 1u32;
    let mut clefs = HashMap::<u32, crate::midi::NotationClef>::new();
    let mut global_key_signature = None;
    let mut staff_key_signatures = HashMap::<u32, crate::midi::NotationKeySignature>::new();
    let mut unpitched_mappings = instruments
        .iter()
        .map(|instrument| instrument.midi_unpitched)
        .collect::<Vec<_>>();
    let mut open_ties = HashMap::<(u8, String, String, usize), Vec<TieEndpoint>>::new();
    let mut marked_pedals = HashMap::<String, u8>::new();
    let mut measures = Vec::new();
    let mut measure_offset = 0.;
    let mut source_order = 0u64;

    for (measure_index, source) in measure_sources.iter().enumerate() {
        if measure_index >= MAX_MEASURES {
            return Err(bad("nombre de mesures supérieur à la limite"));
        }
        if let Some(music) = source.music {
            budget.visit(music.descendants().take(MAX_EXPANDED_NODES + 1).count())?;
        }
        let measure_node = source.wrapper;
        let mut measure = Measure {
            notes: Vec::new(),
            events: Vec::new(),
            notation_key_events: Vec::new(),
            velocity_events: Vec::new(),
            route_channels: Vec::new(),
            route_pan_events: Vec::new(),
            route_volume_events: Vec::new(),
            global_route_controls: Vec::new(),
            route_patch_events: Vec::new(),
            span: 0.,
            expected_span: f64::from(beats) * 4. / f64::from(beat_type),
            implicit: measure_node.attribute("implicit") == Some("yes"),
        };
        let (mut cursor, mut previous_note_start, mut max_position) = (0f64, 0f64, 0f64);
        let mut previous_note_delay = 0f64;
        let mut pending_graces = std::collections::BTreeMap::<String, Vec<GraceSlot>>::new();
        let mut voice_attacks = HashMap::<String, VoiceAttack>::new();
        let mut previous_events = global.len();

        for child in source
            .music
            .into_iter()
            .flat_map(|music| music.children())
            .filter(Node::is_element)
        {
            let child_order = source_order;
            source_order = source_order.saturating_add(1);
            match child.tag_name().name() {
                "attributes" => {
                    if let Some(count) = child_u32(child, "staves") {
                        if !(1..=8).contains(&count) {
                            return Err(bad("nombre de portées MusicXML hors limites (1–8)"));
                        }
                        staff_count = staff_count.max(count);
                    }
                    if let Some(value) = child_u32(child, "divisions") {
                        if value == 0 || value > 1_000_000 {
                            return Err(bad("divisions invalides"));
                        }
                        divisions = value;
                    }
                    for clef_node in child
                        .children()
                        .filter(|item| item.is_element() && item.tag_name().name() == "clef")
                    {
                        if let Some((staff, clef)) = parse_notation_clef(clef_node)? {
                            staff_count = staff_count.max(staff);
                            clefs.insert(staff, clef);
                        }
                    }
                    if let Some(time) = child
                        .children()
                        .find(|item| item.is_element() && item.tag_name().name() == "time")
                    {
                        let numerator = child_u32(time, "beats").unwrap_or(4);
                        let denominator = child_u32(time, "beat-type").unwrap_or(4);
                        if !(1..=255).contains(&numerator)
                            || !(1..=128).contains(&denominator)
                            || !denominator.is_power_of_two()
                        {
                            return Err(bad("signature rythmique invalide"));
                        }
                        beats = numerator as u8;
                        beat_type = denominator as u8;
                        global.push(GlobalEvent {
                            measure: measure_index,
                            quarter: cursor,
                            order: *global_order,
                            kind: GlobalKind::Meter(beats, beat_type),
                        });
                        *global_order += 1;
                        measure.expected_span = f64::from(beats) * 4. / f64::from(beat_type);
                    }
                    for (key_index, key) in child
                        .children()
                        .filter(|item| item.is_element() && item.tag_name().name() == "key")
                        .enumerate()
                    {
                        let key_order = child_order
                            .saturating_mul(16)
                            .saturating_add(key_index as u64);
                        let cancel_node = key
                            .children()
                            .find(|item| item.is_element() && item.tag_name().name() == "cancel");
                        let cancel_fifths = cancel_node
                            .map(|node| {
                                let text = node.text().unwrap_or_default();
                                let value = text
                                    .parse::<i8>()
                                    .map_err(|_| bad("annulation d'armure MusicXML invalide"))?;
                                if !(-7..=7).contains(&value) {
                                    return Err(bad("annulation d'armure MusicXML hors limites"));
                                }
                                Ok(value)
                            })
                            .transpose()?;
                        let cancel_location = match cancel_node
                            .and_then(|node| node.attribute("location"))
                            .unwrap_or("left")
                        {
                            "left" => crate::midi::NotationCancelLocation::Left,
                            "right" => crate::midi::NotationCancelLocation::Right,
                            "before-barline" => crate::midi::NotationCancelLocation::BeforeBarline,
                            _ => return Err(bad("location d'annulation d'armure invalide")),
                        };
                        let traditional = !key
                            .children()
                            .any(|item| item.is_element() && item.tag_name().name() == "key-step");
                        let traditional_fifths = if traditional {
                            let fifths = child_text(key, "fifths")
                                .ok_or_else(|| bad("armure traditionnelle sans fifths"))?
                                .parse::<i8>()
                                .map_err(|_| bad("armure MusicXML invalide"))?;
                            if !(-7..=7).contains(&fifths) {
                                return Err(bad("armure MusicXML hors limites MIDI"));
                            }
                            Some(fifths)
                        } else {
                            None
                        };
                        let signature =
                            traditional_fifths.map(|fifths| crate::midi::NotationKeySignature {
                                sharps_flats: fifths,
                                minor: matches!(child_text(key, "mode"), Some("minor")),
                            });
                        let key_shape = parse_key_shape(key, traditional_fifths, cancel_fifths)?;
                        let staff = if let Some(number) = key.attribute("number") {
                            let staff = number
                                .parse::<u32>()
                                .map_err(|_| bad("numéro de portée d'armure MusicXML invalide"))?;
                            if !(1..=8).contains(&staff) {
                                return Err(bad("numéro de portée d'armure hors limites"));
                            }
                            staff_count = staff_count.max(staff);
                            if let Some(signature) = signature {
                                staff_key_signatures.insert(staff, signature);
                            } else {
                                staff_key_signatures.remove(&staff);
                            }
                            staff
                        } else {
                            global_key_signature = signature;
                            staff_key_signatures.clear();
                            0
                        };
                        measure.notation_key_events.push(NotationKeyEvent {
                            quarter: cursor,
                            order: key_order,
                            staff,
                            signature,
                            shape: Some(key_shape),
                            cancel_fifths,
                            cancel_location,
                        });
                        if key.attribute("number").is_none()
                            && let Some(signature) = signature
                        {
                            measure.events.push((
                                cursor,
                                key_order.saturating_add(1),
                                meta(
                                    0x59,
                                    &[signature.sharps_flats as u8, u8::from(signature.minor)],
                                ),
                            ));
                        }
                    }
                }
                "sound" => {
                    let channel_updates = sound_route_channels(child, &instruments)?;
                    let offset = optional_offset(child)?
                        .filter(|(_, affects_playback)| *affects_playback)
                        .map(|(offset, _)| offset)
                        .unwrap_or(0.);
                    let at = cursor + offset / f64::from(divisions);
                    if !at.is_finite() || at.abs() > MAX_QUARTERS {
                        return Err(bad("offset MusicXML hors limites"));
                    }
                    if let Some(value) = sound_dynamics(child)? {
                        measure.velocity_events.push((
                            at,
                            child_order.saturating_mul(16).saturating_add(5),
                            value,
                        ));
                    }
                    for (route, channel) in channel_updates {
                        measure.route_channels.push((
                            at,
                            child_order.saturating_mul(16).saturating_add(1),
                            route,
                            channel,
                        ));
                    }
                    for (route, note) in sound_route_unpitched(child, &instruments)? {
                        unpitched_mappings[route] = Some(note);
                    }
                    let mut controller_index = 0u64;
                    if let Some(value) = sound_pan_value(child)? {
                        measure.global_route_controls.push((
                            at,
                            child_order.saturating_mul(16).saturating_add(8),
                            10,
                            value,
                            true,
                        ));
                        controller_index += 1;
                    }
                    for (route, value) in sound_route_pans(child, &instruments)? {
                        let order = child_order
                            .saturating_mul(16)
                            .saturating_add(8 + controller_index);
                        measure.route_pan_events.push((at, order, route, value));
                        controller_index += 1;
                    }
                    for (route, value) in sound_route_volumes(child, &instruments)? {
                        let order = child_order
                            .saturating_mul(16)
                            .saturating_add(8 + controller_index);
                        measure.route_volume_events.push((at, order, route, value));
                        controller_index += 1;
                    }
                    for change in sound_route_patches(child, &instruments)? {
                        let order = child_order
                            .saturating_mul(16)
                            .saturating_add(8 + controller_index);
                        measure.route_patch_events.push(TimedRoutePatchChange {
                            quarter: at,
                            order,
                            change,
                        });
                        controller_index += 1;
                    }
                    for (name, controller) in [
                        ("damper-pedal", 64),
                        ("sostenuto-pedal", 66),
                        ("soft-pedal", 67),
                    ] {
                        if let Some(value) = sound_pedal_value(child, name)? {
                            measure.global_route_controls.push((
                                at,
                                child_order
                                    .saturating_mul(16)
                                    .saturating_add(8 + controller_index),
                                controller,
                                value,
                                false,
                            ));
                            controller_index += 1;
                        }
                    }
                    append_sound_tempo(child, measure_index, at, global, global_order)?;
                }
                "direction" => {
                    let dynamic_mark = named_dynamic(child);
                    let sound = child
                        .children()
                        .find(|item| item.is_element() && item.tag_name().name() == "sound");
                    let channel_updates = if let Some(sound) = sound {
                        sound_route_channels(sound, &instruments)?
                    } else {
                        Vec::new()
                    };
                    let offset = direction_playback_offset(child, sound)?;
                    let at = cursor + offset / f64::from(divisions);
                    if !at.is_finite() || at.abs() > MAX_QUARTERS {
                        return Err(bad("offset MusicXML hors limites"));
                    }
                    if let Some(value) = dynamic_mark {
                        measure.velocity_events.push((
                            at,
                            child_order.saturating_mul(16).saturating_add(4),
                            value,
                        ));
                    }
                    if let Some(value) = sound.map(sound_dynamics).transpose()?.flatten() {
                        measure.velocity_events.push((
                            at,
                            child_order.saturating_mul(16).saturating_add(5),
                            value,
                        ));
                    }
                    for (route, channel) in channel_updates {
                        measure.route_channels.push((
                            at,
                            child_order.saturating_mul(16).saturating_add(1),
                            route,
                            channel,
                        ));
                    }
                    let mut pedal_updates = Vec::<(u8, u8)>::new();
                    let pan_update = if let Some(sound) = sound {
                        sound_pan_value(sound)?
                    } else {
                        None
                    };
                    let route_pan_updates = if let Some(sound) = sound {
                        sound_route_pans(sound, &instruments)?
                    } else {
                        Vec::new()
                    };
                    let route_volume_updates = if let Some(sound) = sound {
                        sound_route_volumes(sound, &instruments)?
                    } else {
                        Vec::new()
                    };
                    let route_patch_updates = if let Some(sound) = sound {
                        sound_route_patches(sound, &instruments)?
                    } else {
                        Vec::new()
                    };
                    if let Some(sound) = sound {
                        for (route, note) in sound_route_unpitched(sound, &instruments)? {
                            unpitched_mappings[route] = Some(note);
                        }
                    }
                    let mut sound_pedal_controllers = std::collections::HashSet::new();
                    if let Some(sound) = sound {
                        for (name, controller) in [
                            ("damper-pedal", 64),
                            ("sostenuto-pedal", 66),
                            ("soft-pedal", 67),
                        ] {
                            if let Some(value) = sound_pedal_value(sound, name)? {
                                sound_pedal_controllers.insert(controller);
                                pedal_updates.push((controller, value));
                            }
                        }
                    }
                    for pedal in descendants(child, "pedal") {
                        let number = pedal.attribute("number").unwrap_or("1").to_owned();
                        let controller = match pedal.attribute("type") {
                            Some("start") => {
                                marked_pedals.insert(number.clone(), 64);
                                Some((64, vec![127]))
                            }
                            Some("sostenuto") => {
                                marked_pedals.insert(number.clone(), 66);
                                Some((66, vec![127]))
                            }
                            Some("resume") => {
                                Some((marked_pedals.get(&number).copied().unwrap_or(64), vec![127]))
                            }
                            Some("stop") => {
                                Some((marked_pedals.remove(&number).unwrap_or(64), vec![0]))
                            }
                            Some("change") => Some((
                                marked_pedals.get(&number).copied().unwrap_or(64),
                                vec![0, 127],
                            )),
                            Some("continue" | "discontinue") | None => None,
                            Some(_) => return Err(bad("type de pédale MusicXML inconnu")),
                        };
                        if let Some((controller, values)) = controller
                            && !sound_pedal_controllers.contains(&controller)
                        {
                            pedal_updates
                                .extend(values.into_iter().map(|value| (controller, value)));
                        }
                    }
                    let mut order_offset = 0u64;
                    if let Some(value) = pan_update {
                        measure.global_route_controls.push((
                            at,
                            child_order
                                .saturating_mul(16)
                                .saturating_add(8 + order_offset),
                            10,
                            value,
                            true,
                        ));
                        order_offset += 1;
                    }
                    for (route, value) in route_pan_updates {
                        let order = child_order
                            .saturating_mul(16)
                            .saturating_add(8 + order_offset);
                        measure.route_pan_events.push((at, order, route, value));
                        order_offset += 1;
                    }
                    for (route, value) in route_volume_updates {
                        let order = child_order
                            .saturating_mul(16)
                            .saturating_add(8 + order_offset);
                        measure.route_volume_events.push((at, order, route, value));
                        order_offset += 1;
                    }
                    for change in route_patch_updates {
                        let order = child_order
                            .saturating_mul(16)
                            .saturating_add(8 + order_offset);
                        measure.route_patch_events.push(TimedRoutePatchChange {
                            quarter: at,
                            order,
                            change,
                        });
                        order_offset += 1;
                    }
                    for (controller, value) in pedal_updates {
                        measure.global_route_controls.push((
                            at,
                            child_order
                                .saturating_mul(16)
                                .saturating_add(8 + order_offset),
                            controller,
                            value,
                            false,
                        ));
                        order_offset += 1;
                    }
                    if let Some(sound) = sound {
                        append_sound_tempo(sound, measure_index, at, global, global_order)?;
                    }
                }
                "backup" | "forward" => {
                    let amount = child_u32(child, "duration")
                        .ok_or_else(|| bad("backup/forward sans durée"))?;
                    let quarter = f64::from(amount) / f64::from(divisions);
                    if child.tag_name().name() == "backup" {
                        cursor -= quarter;
                        if cursor < -1e-7 {
                            return Err(bad("backup dépasse le début de mesure"));
                        }
                        cursor = cursor.max(0.);
                    } else {
                        cursor += quarter;
                    }
                    max_position = max_position.max(cursor);
                }
                "note" => {
                    let grace = grace_marks(child);
                    // A grace note's `<duration>` or `<type>` is only its notated
                    // length; it never advances the cursor (see `place_grace_group`).
                    let length = match grace {
                        Some(_) => {
                            quarter_length(child, divisions).unwrap_or(GRACE_FALLBACK_QUARTERS)
                        }
                        None => quarter_length(child, divisions)
                            .ok_or_else(|| bad("durée de note non prise en charge"))?,
                    };
                    if !length.is_finite() || !(0. ..=MAX_QUARTERS).contains(&length) {
                        return Err(bad("durée de note hors limites"));
                    }
                    let chord = child
                        .children()
                        .any(|item| item.is_element() && item.tag_name().name() == "chord");
                    let voice_key = child_text(child, "voice").unwrap_or("1");
                    let tracked_voice = voice_key.len() <= MAX_VOICE_BYTES;
                    let base = if chord { previous_note_start } else { cursor };
                    let mut principal_delay = if chord { previous_note_delay } else { 0. };
                    if grace.is_none()
                        && !chord
                        && tracked_voice
                        && let Some(slots) = pending_graces.remove(voice_key)
                    {
                        principal_delay = place_grace_group(
                            slots,
                            base,
                            length,
                            voice_attacks.get(voice_key),
                            false,
                            measure_index,
                            &mut measure.notes,
                        );
                    }
                    let end = base + length;
                    let start = (base + principal_delay).min(end);
                    let notes_before = measure.notes.len();
                    let mut grace_notes = Vec::new();
                    if end > MAX_QUARTERS {
                        return Err(bad("position de note hors limites"));
                    }
                    let rest = child
                        .children()
                        .any(|item| item.is_element() && item.tag_name().name() == "rest");
                    if !rest {
                        let staff_number = note_staff_number(child)?;
                        if staff_number > 8 {
                            return Err(bad("numéro de portée MusicXML supérieur à 8"));
                        }
                        staff_count = staff_count.max(staff_number);
                        let clef = clefs.get(&staff_number).copied();
                        let key_signature = staff_key_signatures
                            .get(&staff_number)
                            .copied()
                            .or(global_key_signature);
                        let route_pitches = note_pitches(child, &instruments, &unpitched_mappings)?;
                        let pitch_spelling = notation_pitch_spelling(child)?;
                        if !route_pitches.is_empty() {
                            let voice = child_text(child, "voice").unwrap_or("1");
                            if voice.len() > MAX_VOICE_BYTES {
                                return Err(limit("identifiant de voix"));
                            }
                            budget.routed_notes(
                                route_pitches.len(),
                                voice,
                                pitch_spelling.as_ref(),
                            )?;
                            let voice = voice.to_owned();
                            let staff = staff_number.to_string();
                            let tie_position = Position {
                                measure: measure_index,
                                quarter: start,
                            };
                            let absolute_start = measure_offset + start;
                            let absolute_end = measure_offset + end;
                            let tied_stop = descendants(child, "tie")
                                .into_iter()
                                .any(|tie| tie.attribute("type") == Some("stop"))
                                || descendants(child, "tied")
                                    .into_iter()
                                    .any(|tie| tie.attribute("type") == Some("stop"));
                            let tied_start = descendants(child, "tie")
                                .into_iter()
                                .any(|tie| tie.attribute("type") == Some("start"))
                                || descendants(child, "tied")
                                    .into_iter()
                                    .any(|tie| tie.attribute("type") == Some("start"));
                            let velocity = dynamic_velocity(child)?;
                            for (pitch, route) in route_pitches {
                                if grace.is_some() {
                                    // Ties on grace notes are not followed: the
                                    // group is resolved as plain short attacks.
                                    grace_notes.push(XmlNote {
                                        pitch,
                                        pitch_spelling: pitch_spelling.clone(),
                                        velocity,
                                        instrument: route,
                                        voice: voice.clone(),
                                        staff: staff_number,
                                        clef,
                                        key_signature,
                                        source_order: child_order,
                                        start: Position {
                                            measure: measure_index,
                                            quarter: cursor,
                                        },
                                        end: Position {
                                            measure: measure_index,
                                            quarter: cursor + length,
                                        },
                                    });
                                    continue;
                                }
                                let key = (pitch, voice.clone(), staff.clone(), route);
                                if tied_stop {
                                    let matching = open_ties.get(&key).and_then(|ties| {
                                        nearest_tie_endpoint(ties, false, absolute_start, false)
                                    });
                                    if let Some(index) = matching {
                                        let mut tied = open_ties
                                            .get_mut(&key)
                                            .expect("matching tie key exists")
                                            .remove(index);
                                        if tied.stops_before_start {
                                            tied.note.start = tie_position;
                                        }
                                        tied.note.end = Position {
                                            measure: measure_index,
                                            quarter: end,
                                        };
                                        if tied_start {
                                            tied.stops_before_start = false;
                                            tied.end_quarter = absolute_end;
                                            open_ties.entry(key.clone()).or_default().push(tied);
                                        } else {
                                            measure.notes.push(tied.note);
                                        }
                                        if open_ties.get(&key).is_some_and(Vec::is_empty) {
                                            open_ties.remove(&key);
                                        }
                                    } else {
                                        let note = XmlNote {
                                            pitch,
                                            pitch_spelling: pitch_spelling.clone(),
                                            velocity,
                                            instrument: route,
                                            voice: voice.clone(),
                                            staff: staff_number,
                                            clef,
                                            key_signature,
                                            source_order: child_order,
                                            start: Position {
                                                measure: measure_index,
                                                quarter: start,
                                            },
                                            end: Position {
                                                measure: measure_index,
                                                quarter: end,
                                            },
                                        };
                                        if tied_start {
                                            open_ties.entry(key.clone()).or_default().push(
                                                TieEndpoint {
                                                    note,
                                                    stops_before_start: tied_start,
                                                    start_quarter: absolute_start,
                                                    end_quarter: absolute_end,
                                                },
                                            );
                                        } else {
                                            open_ties.entry(key.clone()).or_default().push(
                                                TieEndpoint {
                                                    note,
                                                    stops_before_start: true,
                                                    start_quarter: absolute_start,
                                                    end_quarter: absolute_end,
                                                },
                                            );
                                        }
                                    }
                                } else {
                                    let note = XmlNote {
                                        pitch,
                                        pitch_spelling: pitch_spelling.clone(),
                                        velocity,
                                        instrument: route,
                                        voice: voice.clone(),
                                        staff: staff_number,
                                        clef,
                                        key_signature,
                                        source_order: child_order,
                                        start: Position {
                                            measure: measure_index,
                                            quarter: start,
                                        },
                                        end: Position {
                                            measure: measure_index,
                                            quarter: end,
                                        },
                                    };
                                    if tied_start {
                                        let pending_stop =
                                            open_ties.get_mut(&key).and_then(|ties| {
                                                nearest_tie_endpoint(ties, true, absolute_end, true)
                                                    .map(|index| ties.remove(index))
                                            });
                                        if let Some(mut tied) = pending_stop {
                                            tied.note.start = note.start;
                                            measure.notes.push(tied.note);
                                            if open_ties.get(&key).is_some_and(Vec::is_empty) {
                                                open_ties.remove(&key);
                                            }
                                        } else {
                                            open_ties.entry(key.clone()).or_default().push(
                                                TieEndpoint {
                                                    note,
                                                    stops_before_start: false,
                                                    start_quarter: absolute_start,
                                                    end_quarter: absolute_end,
                                                },
                                            );
                                        }
                                    } else {
                                        measure.notes.push(note);
                                    }
                                }
                            }
                        }
                        if !chord && grace.is_none() {
                            previous_note_start = base;
                            previous_note_delay = principal_delay;
                        }
                    }
                    if let Some(marks) = grace {
                        if !grace_notes.is_empty() {
                            let slots = pending_graces.entry(voice_key.to_owned()).or_default();
                            match slots.last_mut() {
                                Some(slot) if chord => slot.notes.append(&mut grace_notes),
                                _ => slots.push(GraceSlot {
                                    notes: grace_notes,
                                    nominal: length,
                                    marks,
                                    cursor,
                                }),
                            }
                        }
                    } else {
                        if tracked_voice {
                            let added = notes_before..measure.notes.len();
                            if chord {
                                let attack = voice_attacks.entry(voice_key.to_owned()).or_default();
                                attack.notes.extend(added);
                                attack.end = attack.end.max(end);
                            } else {
                                voice_attacks.insert(
                                    voice_key.to_owned(),
                                    VoiceAttack {
                                        start,
                                        end,
                                        notes: added.collect(),
                                    },
                                );
                            }
                        }
                        if !chord {
                            cursor = end;
                        }
                        max_position = max_position.max(end).max(cursor);
                    }
                }
                _ => {}
            }
            let event_count = global.len()
                + measure.events.len()
                + measure.notation_key_events.len()
                + measure.velocity_events.len()
                + measure.route_channels.len()
                + measure.route_pan_events.len()
                + measure.route_volume_events.len()
                + measure.global_route_controls.len()
                + measure.route_patch_events.len();
            budget.intermediate(event_count.saturating_sub(previous_events))?;
            previous_events = event_count;
        }
        // Grace notes left without a principal note close their voice in this
        // measure (Nachschlag): they end where they were written.
        for (voice, slots) in std::mem::take(&mut pending_graces) {
            let beat = slots.first().map_or(0., |slot| slot.cursor);
            place_grace_group(
                slots,
                beat,
                0.,
                voice_attacks.get(&voice),
                true,
                measure_index,
                &mut measure.notes,
            );
        }
        measure.span = if source.music.is_none() {
            0.
        } else if measure.implicit {
            max_position
        } else {
            max_position.max(measure.expected_span)
        };
        if let Some(hints) = measure_span_hints {
            let hint = hints
                .get(measure_index)
                .copied()
                .ok_or_else(|| bad("mesure timewise hors limites"))?;
            measure.span = measure.span.max(hint);
        }
        if measure.span > MAX_QUARTERS {
            return Err(bad("mesure hors limites"));
        }
        measures.push(measure);
        measure_offset += measures.last().expect("measure was just inserted").span;
    }
    if measures.is_empty() {
        return Err(bad("partie sans mesures"));
    }
    for (_, ties) in open_ties.drain() {
        for tied in ties {
            if let Some(measure) = measures.get_mut(tied.note.end.measure) {
                measure.notes.push(tied.note);
            }
        }
    }
    Ok(Part {
        name,
        instruments,
        measures,
        staff_count,
    })
}

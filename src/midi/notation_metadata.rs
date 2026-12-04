// SPDX-License-Identifier: AGPL-3.0-only
//! Versioned notation metadata encoding and decoding.

use super::{
    NotationCancelLocation, NotationClef, NotationKeyElement, NotationKeyShape,
    NotationKeySignature, NotationLane, NotationPitchSpelling, valid_key_alter_decimal,
};

pub(super) const NOTATION_LANE_META_V4_PREFIX: &[u8] = b"OPEN_SYNTHESIA_LANE_V4\0";
pub(super) const NOTATION_LANE_META_V5_PREFIX: &[u8] = b"OPEN_SYNTHESIA_LANE_V5\0";
pub(super) const NOTATION_LANE_META_PREFIX: &[u8] = b"OPEN_SYNTHESIA_LANE_V6\0";
pub(super) const NOTATION_KEY_META_PREFIX: &[u8] = b"OPEN_SYNTHESIA_KEY_V1\0";
pub(super) const NOTATION_KEY_META_V2_PREFIX: &[u8] = b"OPEN_SYNTHESIA_KEY_V2\0";
pub(super) const NOTATION_KEY_META_V3_PREFIX: &[u8] = b"OPEN_SYNTHESIA_KEY_V3\0";
pub(super) const NOTATION_KEY_META_V4_PREFIX: &[u8] = b"OPEN_SYNTHESIA_KEY_V4\0";

type DecodedNotationKeyMeta = (
    u32,
    u32,
    Option<NotationKeySignature>,
    Option<NotationKeyShape>,
    Option<i8>,
    NotationCancelLocation,
);

pub(crate) fn notation_lane_meta_payload(lane: &NotationLane) -> Vec<u8> {
    let mut payload = Vec::with_capacity(NOTATION_LANE_META_PREFIX.len() + 32);
    payload.extend_from_slice(NOTATION_LANE_META_PREFIX);
    payload.extend_from_slice(&lane.part_id.to_be_bytes());
    payload.extend_from_slice(&lane.voice_id.to_be_bytes());
    payload.extend_from_slice(&lane.staff.to_be_bytes());
    payload.extend_from_slice(&lane.staff_count.to_be_bytes());
    if let Some(clef) = lane.clef {
        payload.extend_from_slice(&[clef.sign, clef.line, clef.octave_change as u8]);
    } else {
        payload.extend_from_slice(&[0, 0, 0]);
    }
    if let Some(key) = lane.key_signature {
        payload.extend_from_slice(&[key.sharps_flats as u8, u8::from(key.minor)]);
    } else {
        payload.extend_from_slice(&[i8::MIN as u8, 0]);
    }
    if let Some(spelling) = &lane.pitch_spelling {
        payload.push(1);
        payload.push(spelling.step);
        payload.extend_from_slice(&spelling.alter.to_be_bytes());
        payload.push(spelling.octave);
    } else {
        payload.push(0);
    }
    for value in [
        lane.pitch_spelling
            .as_ref()
            .and_then(|spelling| spelling.accidental.as_ref()),
        lane.pitch_spelling
            .as_ref()
            .and_then(|spelling| spelling.accidental_smufl.as_ref()),
    ] {
        if let Some(value) = value {
            payload.push(u8::try_from(value.len()).expect("bounded notation accidental"));
            payload.extend_from_slice(value.as_bytes());
        } else {
            payload.push(0);
        }
    }
    payload
}

pub(crate) fn notation_key_meta_payload(
    part_id: u32,
    staff: u32,
    key_signature: Option<NotationKeySignature>,
    key_shape: Option<&NotationKeyShape>,
    cancel_fifths: Option<i8>,
    cancel_location: NotationCancelLocation,
) -> Vec<u8> {
    let shape_bytes = key_shape.map_or(0, |shape| {
        3 + shape
            .elements
            .iter()
            .chain(&shape.cancelled_elements)
            .map(|element| {
                6 + element.alter.len()
                    + element.accidental.as_ref().map_or(0, String::len)
                    + element.smufl.as_ref().map_or(0, String::len)
            })
            .sum::<usize>()
    });
    let mut payload = Vec::with_capacity(NOTATION_KEY_META_V4_PREFIX.len() + 13 + shape_bytes);
    payload.extend_from_slice(NOTATION_KEY_META_V4_PREFIX);
    payload.extend_from_slice(&part_id.to_be_bytes());
    payload.extend_from_slice(&staff.to_be_bytes());
    if let Some(key) = key_signature {
        payload.extend_from_slice(&[key.sharps_flats as u8, u8::from(key.minor)]);
    } else {
        payload.extend_from_slice(&[i8::MIN as u8, 0]);
    }
    payload.push(cancel_fifths.unwrap_or(i8::MIN) as u8);
    payload.push(match cancel_location {
        NotationCancelLocation::Left => 0,
        NotationCancelLocation::Right => 1,
        NotationCancelLocation::BeforeBarline => 2,
    });
    if let Some(shape) = key_shape {
        payload.push(1);
        payload.push(shape.elements.len() as u8);
        for element in &shape.elements {
            encode_key_element(&mut payload, element);
        }
        payload.push(shape.cancelled_elements.len() as u8);
        for element in &shape.cancelled_elements {
            encode_key_element(&mut payload, element);
        }
    } else {
        payload.push(0);
    }
    payload
}

fn encode_key_element(payload: &mut Vec<u8>, element: &NotationKeyElement) {
    payload.push(element.step);
    payload.push(element.octave.unwrap_or(i8::MIN) as u8);
    payload.push(element.alter.len() as u8);
    payload.push(element.accidental.as_ref().map_or(0, |value| value.len()) as u8);
    payload.push(element.smufl.as_ref().map_or(0, |value| value.len()) as u8);
    payload.push(u8::from(element.accidental.is_some()) | (u8::from(element.smufl.is_some()) << 1));
    payload.extend_from_slice(element.alter.as_bytes());
    if let Some(accidental) = &element.accidental {
        payload.extend_from_slice(accidental.as_bytes());
    }
    if let Some(smufl) = &element.smufl {
        payload.extend_from_slice(smufl.as_bytes());
    }
}

pub(super) fn decode_notation_key_meta(payload: &[u8]) -> Option<DecodedNotationKeyMeta> {
    let (fields, version) = if let Some(fields) = payload.strip_prefix(NOTATION_KEY_META_V4_PREFIX)
    {
        (fields, 4)
    } else if let Some(fields) = payload.strip_prefix(NOTATION_KEY_META_V3_PREFIX) {
        (fields, 3)
    } else if let Some(fields) = payload.strip_prefix(NOTATION_KEY_META_V2_PREFIX) {
        (fields, 2)
    } else {
        (payload.strip_prefix(NOTATION_KEY_META_PREFIX)?, 1)
    };
    let part_id = u32::from_be_bytes(fields.get(..4)?.try_into().ok()?);
    let staff = u32::from_be_bytes(fields.get(4..8)?.try_into().ok()?);
    let fifths = *fields.get(8)? as i8;
    let minor = *fields.get(9)?;
    let signature = if fifths == i8::MIN {
        (minor == 0).then_some(None)?
    } else if (-7..=7).contains(&fifths) && minor <= 1 {
        Some(NotationKeySignature {
            sharps_flats: fifths,
            minor: minor == 1,
        })
    } else {
        return None;
    };
    let cancel_fifths = if version == 1 {
        if fields.len() != 10 {
            return None;
        }
        None
    } else {
        let value = *fields.get(10)? as i8;
        if value == i8::MIN {
            None
        } else if (-7..=7).contains(&value) {
            Some(value)
        } else {
            return None;
        }
    };
    let cancel_location = if version < 3 {
        NotationCancelLocation::Left
    } else {
        match *fields.get(11)? {
            0 => NotationCancelLocation::Left,
            1 => NotationCancelLocation::Right,
            2 => NotationCancelLocation::BeforeBarline,
            _ => return None,
        }
    };
    let (key_shape, expected_len) = if version < 4 {
        let expected_len = match version {
            1 => 10,
            2 => 11,
            _ => 12,
        };
        (None, expected_len)
    } else {
        let present = *fields.get(12)?;
        let mut cursor = 13;
        let shape = match present {
            0 => None,
            1 => Some(NotationKeyShape {
                elements: decode_key_elements(fields, &mut cursor)?,
                cancelled_elements: decode_key_elements(fields, &mut cursor)?,
            }),
            _ => return None,
        };
        (shape, cursor)
    };
    (fields.len() == expected_len && staff <= 8).then_some((
        part_id,
        staff,
        signature,
        key_shape,
        cancel_fifths,
        cancel_location,
    ))
}

fn decode_key_elements(fields: &[u8], cursor: &mut usize) -> Option<Vec<NotationKeyElement>> {
    let count = usize::from(*fields.get(*cursor)?);
    *cursor += 1;
    if count > 64 {
        return None;
    }
    let mut elements = Vec::with_capacity(count);
    for _ in 0..count {
        let step = *fields.get(*cursor)?;
        let octave = *fields.get(*cursor + 1)? as i8;
        let alter_len = usize::from(*fields.get(*cursor + 2)?);
        let accidental_len = usize::from(*fields.get(*cursor + 3)?);
        let smufl_len = usize::from(*fields.get(*cursor + 4)?);
        let flags = *fields.get(*cursor + 5)?;
        let alter_start = *cursor + 6;
        let alter = std::str::from_utf8(fields.get(alter_start..alter_start + alter_len)?).ok()?;
        let accidental_start = alter_start + alter_len;
        let accidental = if flags & 1 == 0 {
            if accidental_len != 0 {
                return None;
            }
            None
        } else {
            if accidental_len > 255 {
                return None;
            }
            Some(
                std::str::from_utf8(
                    fields.get(accidental_start..accidental_start + accidental_len)?,
                )
                .ok()?
                .to_owned(),
            )
        };
        let smufl_start = accidental_start + accidental_len;
        let smufl = if flags & 2 == 0 {
            if smufl_len != 0 {
                return None;
            }
            None
        } else {
            if smufl_len == 0 {
                return None;
            }
            Some(
                std::str::from_utf8(fields.get(smufl_start..smufl_start + smufl_len)?)
                    .ok()?
                    .to_owned(),
            )
        };
        let alteration = alter.parse::<f64>().ok()?;
        if flags & !3 != 0
            || step > 6
            || !valid_key_alter_decimal(alter)
            || !alteration.is_finite()
            || (octave != i8::MIN && !(0..=9).contains(&octave))
        {
            return None;
        }
        elements.push(NotationKeyElement {
            step,
            alter: alter.to_owned(),
            octave: (octave != i8::MIN).then_some(octave),
            accidental,
            smufl,
        });
        *cursor += 6 + alter_len + accidental_len + smufl_len;
    }
    Some(elements)
}

pub(super) fn decode_notation_lane_meta(payload: &[u8]) -> Option<NotationLane> {
    let (fields, version) = if let Some(fields) = payload.strip_prefix(NOTATION_LANE_META_PREFIX) {
        (fields, 6)
    } else if let Some(fields) = payload.strip_prefix(NOTATION_LANE_META_V5_PREFIX) {
        (fields, 5)
    } else {
        (payload.strip_prefix(NOTATION_LANE_META_V4_PREFIX)?, 4)
    };
    let part_id = u32::from_be_bytes(fields.get(..4)?.try_into().ok()?);
    let voice_id = u32::from_be_bytes(fields.get(4..8)?.try_into().ok()?);
    let staff = u32::from_be_bytes(fields.get(8..12)?.try_into().ok()?);
    let staff_count = u32::from_be_bytes(fields.get(12..16)?.try_into().ok()?);
    let clef_sign = *fields.get(16)?;
    let clef_line = *fields.get(17)?;
    let clef_octave_change = *fields.get(18)? as i8;
    let key_fifths = *fields.get(19)? as i8;
    let key_minor = *fields.get(20)?;
    let clef = match (clef_sign, clef_line, clef_octave_change) {
        (0, 0, 0) => None,
        (1..=6, 1..=5, -2..=2) => Some(NotationClef {
            sign: clef_sign,
            line: clef_line,
            octave_change: clef_octave_change,
        }),
        _ => return None,
    };
    let key_signature = if key_fifths == i8::MIN {
        (key_minor == 0).then_some(None)?
    } else if (-7..=7).contains(&key_fifths) && key_minor <= 1 {
        Some(NotationKeySignature {
            sharps_flats: key_fifths,
            minor: key_minor == 1,
        })
    } else {
        return None;
    };
    let (mut pitch_spelling, expected_len) = if version == 4 {
        (None, 21)
    } else {
        match *fields.get(21)? {
            0 => (None, 22),
            1 => {
                let step = *fields.get(22)?;
                let alter = i32::from_be_bytes(fields.get(23..27)?.try_into().ok()?);
                let octave = *fields.get(27)?;
                if step > 6 || octave > 9 {
                    return None;
                }
                (
                    Some(NotationPitchSpelling {
                        step,
                        alter,
                        octave,
                        accidental: None,
                        accidental_smufl: None,
                    }),
                    28,
                )
            }
            _ => return None,
        }
    };
    let expected_len = if version == 6 {
        let mut cursor = expected_len;
        if let Some(spelling) = &mut pitch_spelling {
            let accidental_len = usize::from(*fields.get(cursor)?);
            cursor += 1;
            spelling.accidental = if accidental_len == 0 {
                None
            } else {
                Some(
                    std::str::from_utf8(fields.get(cursor..cursor + accidental_len)?)
                        .ok()?
                        .to_owned(),
                )
            };
            cursor += accidental_len;
            let smufl_len = usize::from(*fields.get(cursor)?);
            cursor += 1;
            spelling.accidental_smufl = if smufl_len == 0 {
                None
            } else {
                Some(
                    std::str::from_utf8(fields.get(cursor..cursor + smufl_len)?)
                        .ok()?
                        .to_owned(),
                )
            };
            cursor += smufl_len;
        } else {
            if fields.get(cursor..cursor + 2)? != [0, 0] {
                return None;
            }
            cursor += 2;
        }
        cursor
    } else {
        expected_len
    };
    (fields.len() == expected_len
        && voice_id > 0
        && staff > 0
        && (1..=8).contains(&staff_count)
        && staff <= staff_count)
        .then_some(NotationLane {
            part_id,
            voice_id,
            staff,
            staff_count,
            clef,
            key_signature,
            pitch_spelling,
        })
}

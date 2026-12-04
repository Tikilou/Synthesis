// SPDX-License-Identifier: AGPL-3.0-only
pub(crate) fn scale_attack_velocity(velocity: u8, percent: u16) -> u8 {
    if velocity == 0 || percent == 100 {
        return velocity;
    }
    let factor = f64::from(percent) / 100.;
    let extra = if factor > 1. {
        (factor - 1.) * 127.
    } else {
        0.
    };
    ((f64::from(velocity) * factor + extra) as i32).clamp(1, 127) as u8
}

pub(crate) fn lighting_sysex(mode: i8, pitch: u8, on: bool) -> Option<Vec<u8>> {
    if !(21..=108).contains(&pitch) {
        return None;
    }
    match mode {
        -5 => Some(vec![
            0xf0,
            0x4d,
            0x4c,
            0x4e,
            0x45,
            pitch,
            u8::from(on),
            0xf7,
        ]),
        -4 => Some(vec![
            0xf0,
            0x44,
            0x7e,
            0x7e,
            0x7f,
            2,
            0,
            pitch,
            u8::from(on),
            0xf7,
        ]),
        _ => None,
    }
}

/// Raw pair carried by the original logical auxiliary note producer.
/// The fallback deliberately contains no inferred fingering assignment.
pub(crate) type LightingFrame = std::collections::BTreeMap<u8, (i32, i32)>;

pub(crate) fn raw_pair(hand: u8) -> (i32, i32) {
    (
        match hand {
            1 => 0,
            2 => 1,
            _ => 3,
        },
        -1,
    )
}
pub(crate) fn auxiliary_channel(mode: i32, variant: i32) -> u8 {
    match (mode, variant) {
        (3, _) => 0,
        (0, v) if v < 0 => 11,
        (1, v) if v < 0 => 12,
        (m, v) => v.wrapping_add(if m == 1 { 6 } else { 1 }).clamp(0, 15) as u8,
    }
}

pub(crate) fn lighting_channel_message(
    mode: i8,
    [status, pitch, value]: [u8; 3],
    override_ch: Option<u8>,
) -> Option<[u8; 3]> {
    let s = if status < 0xf0 {
        override_ch
            .filter(|c| *c < 16)
            .map_or(status, |c| (status & 0xf0) | c)
    } else {
        status
    };
    let attack = s & 0xf0 == 0x90 && value != 0;
    let release = s & 0xf0 == 0x80 || (s & 0xf0 == 0x90 && value == 0);
    match mode {
        -2 if attack || release || (s & 0xf0 == 0xb0 && pitch == 16) => Some([s, pitch, value]),
        -3 if (attack || release) && (21..=108).contains(&pitch) => {
            let color = if release {
                0
            } else if s & 15 < 6 || s & 15 == 11 {
                2
            } else {
                1
            };
            Some([0xa2, pitch - 21, color])
        }
        _ => None,
    }
}

/// Background lane selection is based on the effective MIDI channel.
pub(crate) fn song_channel_enabled(channel: u8, background: bool, percussion: bool) -> bool {
    if channel == 9 { percussion } else { background }
}

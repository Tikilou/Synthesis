// SPDX-License-Identifier: AGPL-3.0-only
use std::collections::BTreeSet;
const UNKNOWN: (i32, i32) = (-2, -2);
#[derive(Default)]
pub(crate) struct UserNotes {
    keys: BTreeSet<(i16, i32, i32)>,
}
impl UserNotes {
    fn change(&mut self, pitch: i16, id: (i32, i32), on: bool) {
        let key = (pitch, id.0, id.1);
        if on {
            self.keys.insert(key);
        } else if (id == UNKNOWN || !self.keys.remove(&key))
            && let Some(k) = self
                .keys
                .range((pitch, i32::MIN, i32::MIN)..=(pitch, i32::MAX, i32::MAX))
                .next()
                .copied()
        {
            self.keys.remove(&k);
        }
    }
    pub fn press(&mut self, pitch: u8, order: Option<u64>) {
        let id = order
            .and_then(|v| i32::try_from(v).ok())
            .map_or(UNKNOWN, |v| (0, v));
        self.change(i16::from(pitch), id, true);
    }
    pub fn release(&mut self, pitch: u8) {
        self.change(i16::from(pitch), UNKNOWN, false);
    }
    pub fn clear(&mut self) {
        self.keys.clear();
    }
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
    pub fn matched(&self, pitch: u8, order: u64) -> bool {
        i32::try_from(order).is_ok_and(|v| self.keys.contains(&(i16::from(pitch), 0, v)))
    }
    pub fn unknown(&self) -> impl Iterator<Item = u8> + '_ {
        self.keys
            .iter()
            .filter_map(|&(p, a, b)| ((a, b) == UNKNOWN).then(|| u8::try_from(p).ok()).flatten())
    }
}
/// Native unknown-note head location in eighths of an em relative to
/// the selected staff baseline. A bass-only system uses its first staff.
pub(crate) fn unknown_geometry(
    pitch: u8,
    key: Option<(i8, bool)>,
    mask: u8,
) -> (u32, i16, crate::sheet_spelling::Pitch) {
    let spelling = crate::sheet_spelling::pitch(pitch.clamp(21, 108), key);
    let steps = spelling.steps_from(0, 4);
    let lower = mask != 1 && (mask & 1 == 0 || steps < 0);
    (
        if lower && mask == 3 { 2 } else { 1 },
        steps + if lower { 10 } else { -2 },
        spelling,
    )
}
pub(crate) fn accidental(alter: i8, current: i8) -> Option<(char, i32)> {
    if alter == current {
        return None;
    }
    let glyph = match alter {
        -2 => '\u{e264}',
        -1 => '\u{e260}',
        0 => '\u{e261}',
        1 => '\u{e262}',
        2 => '\u{e263}',
        _ => return None,
    };
    Some((glyph, -(crate::sheet_metrics::advance(glyph)? as i32) - 100))
}

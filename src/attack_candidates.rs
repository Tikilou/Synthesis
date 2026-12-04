// SPDX-License-Identifier: AGPL-3.0-only
#[derive(Clone, Copy)]
pub(crate) struct Candidate {
    pub onset: i64,
    pub pitch: i16,
    pub hand: u8,
    pub state: u8,
}
pub(crate) fn scan(
    notes: impl Iterator<Item = (usize, Candidate)>,
    pitch: i16,
    at: i64,
    hand_mask: u8,
    wide: i64,
    narrow: i64,
    mut visit: impl FnMut(u64, usize),
) {
    let mut window = wide;
    for (i, note) in notes {
        if note.state == 1 {
            window = narrow;
        }
        if at < note.onset.saturating_sub(window) {
            break;
        }
        let allowed =
            (note.hand == 1 && hand_mask & 2 != 0) || (note.hand == 2 && hand_mask & 1 != 0);
        if allowed
            && note.state < 2
            && note.pitch == pitch
            && at <= note.onset.saturating_add(window)
        {
            visit(at.abs_diff(note.onset), i);
        }
    }
}
pub(crate) fn group(
    mut candidates: Vec<(u64, usize)>,
    onset: impl Fn(usize) -> i64,
    waiting: bool,
    narrow: u64,
) -> Vec<usize> {
    candidates.sort_by_key(|c| c.0);
    let Some(&(distance, first)) = candidates.first() else {
        return Vec::new();
    };
    candidates
        .into_iter()
        .take_while(|&(d, i)| {
            d <= distance.saturating_add(narrow) && (waiting || onset(i) == onset(first))
        })
        .map(|(_, i)| i)
        .collect()
}
#[cfg(test)]
mod tests {}

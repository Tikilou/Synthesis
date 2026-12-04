// SPDX-License-Identifier: AGPL-3.0-only
use std::collections::HashSet;

pub(crate) type Key = (u8, u8, u8);

/// Packed key eligibility for channel voice messages and supported
/// real-time status bytes. Never deduplicate F0.
fn duplicate_key((status, a, b): Key) -> Option<Key> {
    matches!(status, 0xa0..=0xef | 0xfa..=0xfc).then_some((status, a, b))
}

/// Stable source-order input; last identical eligible command survives.
/// Notes and F0 are never removed. F0 moves ahead of all other events.
pub(crate) fn order_batch<T>(batch: &mut Vec<T>, key: impl Fn(&T) -> Key) {
    let mut seen = HashSet::new();
    batch.reverse();
    batch.retain(|event| duplicate_key(key(event)).is_none_or(|k| seen.insert(k)));
    batch.reverse();
    batch.sort_by_key(|event| key(event).0 != 0xf0);
}

/// A static chronological seek cannot reconstruct state lost by frame-local
/// deduplication across different clocks. Until native seek is proven, admit
/// only streams for which the transform cannot delete any command.
pub(crate) fn lossless_for_any_frame(keys: impl IntoIterator<Item = Key>) -> bool {
    let mut seen = HashSet::new();
    keys.into_iter()
        .all(|key| key.0 != 0xf0 && duplicate_key(key).is_none_or(|k| seen.insert(k)))
}

/// Inclusive cutoff in the chronological cursor (or one prepared track).
pub(crate) fn due_count<T>(remaining: &[T], cutoff: impl Fn(&T) -> bool) -> usize {
    remaining.partition_point(cutoff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lossless_gate_does_not_confuse_channel_or_value() {
        assert!(lossless_for_any_frame([
            (0xb0, 7, 64),
            (0xb1, 7, 64),
            (0xb0, 7, 65),
            (0x90, 60, 90),
            (0x90, 60, 90)
        ]));
        assert!(!lossless_for_any_frame([
            (0xb0, 7, 64),
            (0xb0, 7, 65),
            (0xb0, 7, 64)
        ]));
        assert!(!lossless_for_any_frame([(0xf0, 0, 0)]));
    }
}

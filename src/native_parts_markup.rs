// SPDX-License-Identifier: AGPL-3.0-only
const MAX_NOTES: usize = 1_000_000;
const MAX_TEXT: usize = 65_536;
const MAX_WORK: usize = 8_000_000;

fn number(bytes: &[u8], pos: &mut usize) -> Option<Option<usize>> {
    let start = *pos;
    let mut n = 0usize;
    while let Some(b @ b'0'..=b'9') = bytes.get(*pos).copied() {
        n = n.checked_mul(10)?.checked_add(usize::from(b - b'0'))?;
        if n > i32::MAX as usize {
            return None;
        }
        *pos += 1;
    }
    Some((*pos != start).then_some(n))
}

/// Native background reset, ordered overwrites, run lengths, skips, and
/// measure-relative anchors. The caller supplies the actual ordinal and bar
/// vectors. Malformed integer overflow and excessive work fail atomically.
pub fn parse(tracks: &[Vec<u32>], measures: &[u32], text: &str) -> Option<Vec<Vec<u8>>> {
    if text.len() > MAX_TEXT
        || tracks.len() > 4096
        || measures.len() > MAX_NOTES
        || tracks
            .iter()
            .try_fold(0usize, |n, t| n.checked_add(t.len()))?
            > MAX_NOTES
        || tracks.iter().any(|t| !t.windows(2).all(|w| w[0] <= w[1]))
        || !measures.windows(2).all(|w| w[0] <= w[1])
    {
        return None;
    }
    let mut roles: Vec<_> = tracks.iter().map(|t| vec![0; t.len()]).collect();
    let (mut track, mut cursor, mut pos, mut work) = (0usize, 0usize, 0usize, 0usize);
    let bytes = text.as_bytes();
    while let Some(&symbol) = bytes.get(pos) {
        pos += 1;
        match symbol {
            b't' => {
                track = number(bytes, &mut pos)?.unwrap_or(0);
                cursor = 0;
            }
            b'm' => {
                let bar = number(bytes, &mut pos)?.unwrap_or(1).max(1) - 1;
                cursor = match (tracks.get(track), measures.get(bar)) {
                    (Some(notes), Some(&tick)) => {
                        let i = notes.partition_point(|&n| n < tick);
                        // The native map stores the first ordinal per attack tick.
                        // Its past-end branch returns the last map value + 1,
                        // not the number of notes in a terminal chord.
                        if i == notes.len() {
                            notes
                                .last()
                                .map_or(0, |last| notes.partition_point(|n| n < last) + 1)
                        } else {
                            i
                        }
                    }
                    _ => 0,
                };
            }
            b'-' => {
                cursor = cursor.saturating_add(number(bytes, &mut pos)?.unwrap_or(1));
            }
            b'B' | b'L' | b'R' | b'X' => {
                let role = b"BLRX".iter().position(|&b| b == symbol)? as u8;
                let count = number(bytes, &mut pos)?;
                let all = count.is_none() && bytes.get(pos) == Some(&b'A');
                if all {
                    pos += 1;
                }
                if let Some(row) = roles.get_mut(track) {
                    if all {
                        work = work.checked_add(row.len())?;
                        if work > MAX_WORK {
                            return None;
                        }
                        row.fill(role);
                        cursor = 0;
                    } else {
                        let end = cursor.saturating_add(count.unwrap_or(1));
                        let start = cursor.min(row.len());
                        let stop = end.min(row.len());
                        work = work.checked_add(stop - start)?;
                        if work > MAX_WORK {
                            return None;
                        }
                        row[start..stop].fill(role);
                        cursor = end;
                    }
                }
            }
            _ => {}
        }
    }
    Some(roles)
}

pub(crate) fn measure_boundaries(
    ppq: u16,
    meters: &[crate::midi::MeterPoint],
    end: u64,
) -> Option<Vec<u32>> {
    // Parts anchors are proved only in the signed original tick domain.
    measure_boundaries_wide(ppq, meters, end, i32::MAX as u64)?
        .into_iter()
        .map(|tick| u32::try_from(tick).ok())
        .collect()
}

/// Shared integer progression, with an explicit caller-specific tick limit.
/// The visual notation port admits wider ticks without widening the Parts codec.
pub(crate) fn measure_boundaries_wide(
    ppq: u16,
    meters: &[crate::midi::MeterPoint],
    end: u64,
    max_tick: u64,
) -> Option<Vec<u64>> {
    if ppq == 0
        || end > max_tick
        || meters.first()?.tick != 0
        || meters.windows(2).any(|w| w[0].tick >= w[1].tick)
        || meters.iter().any(|m| {
            m.tick > max_tick || m.numerator == 0 || m.denominator == 0 || m.denominator > 255
        })
    {
        return None;
    }
    let mut result = Vec::new();
    let mut next = 0usize;
    let mut meter = meters[0];
    let mut at = 0u64;
    loop {
        if result.len() >= 100_001 || at > max_tick {
            return None;
        }
        if let Some(change) = meters.get(next).filter(|m| m.tick <= at) {
            meter = *change;
            next += 1;
        }
        result.push(at);
        if at >= end {
            return Some(result);
        }
        let step = u64::from(ppq) * 4 * u64::from(meter.numerator) / u64::from(meter.denominator);
        if step == 0 {
            return None;
        }
        at = at.checked_add(step)?;
    }
}

/// Strict catalog envelope around the native lexer. Recognized source
/// blocks, anchors, repeated assignments and whitespace are admitted;
/// foreign text and out-of-range source tracks fail atomically.
pub(crate) fn valid_catalog_markup(text: &str, counts: &[usize], anchors: bool) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() > MAX_TEXT {
        return false;
    }
    let (mut pos, mut track, mut action) = (0usize, 0usize, false);
    while let Some(&b) = bytes.get(pos) {
        pos += 1;
        match b {
            b if b.is_ascii_whitespace() => {}
            b't' | b'm' => {
                let Some(Some(n)) = number(bytes, &mut pos) else {
                    return false;
                };
                if bytes.get(pos) != Some(&b':') {
                    return false;
                }
                pos += 1;
                if b == b't' {
                    if counts.get(n).is_none_or(|&count| count == 0) {
                        return false;
                    }
                    track = n;
                } else if !anchors {
                    return false;
                }
            }
            b'B' | b'L' | b'R' | b'X' | b'-' => {
                if counts.get(track).is_none_or(|&count| count == 0) {
                    return false;
                }
                action = true;
                if b != b'-' && bytes.get(pos) == Some(&b'A') {
                    pos += 1;
                } else if number(bytes, &mut pos).is_none() {
                    return false;
                }
            }
            _ => return false,
        }
    }
    action
}

fn anchor(row: &[u32], measures: &[u32], ordinal: usize) -> (usize, usize) {
    if let Some(&tick) = row.get(ordinal) {
        let next = measures.partition_point(|&m| m <= tick);
        if next > 0 && next < measures.len() {
            let bar = next - 1;
            return (bar, row.partition_point(|&t| t < measures[bar]));
        }
    }
    (measures.len(), row.len())
}

/// Native majority baseline, tie priority B/L/R/X and compact role runs.
/// Anchored serialization emits a measure reference for a
/// skip of at least four notes crossing into a later bar.
pub fn serialize_anchored(
    tracks: &[Vec<u32>],
    measures: &[u32],
    roles: &[Vec<u8>],
) -> Option<String> {
    if tracks.len() != roles.len()
        || tracks
            .iter()
            .zip(roles)
            .any(|(t, r)| t.len() != r.len() || !t.windows(2).all(|w| w[0] <= w[1]))
        || !measures.windows(2).all(|w| w[0] < w[1])
        || measures.first() != Some(&0)
    {
        return None;
    }
    serialize(roles, Some((tracks, measures)))
}
/// Majority baseline, tie priority B/L/R/X, compact role runs and literal
/// skips. Measure-anchor emission is disabled; decoding is tested separately.
pub fn serialize_literal(roles: &[Vec<u8>]) -> Option<String> {
    serialize(roles, None)
}
fn serialize(roles: &[Vec<u8>], anchors: Option<(&[Vec<u32>], &[u32])>) -> Option<String> {
    if roles.len() > 4096
        || roles
            .iter()
            .try_fold(0usize, |n, r| n.checked_add(r.len()))?
            > MAX_NOTES
    {
        return None;
    }
    let mut out = String::new();
    for (track, row) in roles.iter().enumerate() {
        if row.is_empty() {
            continue;
        }
        let mut counts = [0usize; 4];
        for &r in row {
            *counts.get_mut(usize::from(r))? += 1;
        }
        let base = (0..4).max_by_key(|&r| (counts[r], std::cmp::Reverse(r)))? as u8;
        let mut text = String::new();
        if base != 0 {
            text.push(b"BLRX"[usize::from(base)] as char);
            text.push('A');
        }
        let mut i = 0;
        while i < row.len() {
            let mut j = i + 1;
            while j < row.len() && row[j] == row[i] {
                j += 1;
            }
            let len = j - i;
            if row[i] == base {
                if j < row.len() {
                    let mut skip = len;
                    if len >= 4
                        && let Some((tracks, measures)) = anchors
                    {
                        let ticks = &tracks[track];
                        let (before, _) = anchor(ticks, measures, i);
                        let (after, ordinal) = anchor(ticks, measures, j);
                        if before < after && after < measures.len() && ordinal >= i && ordinal <= j
                        {
                            text.push_str(&format!(" m{}: ", after + 1));
                            skip = j - ordinal;
                        }
                    }
                    if text.len().checked_add(skip)? > MAX_TEXT {
                        return None;
                    }
                    text.extend(std::iter::repeat_n('-', skip));
                }
            } else {
                let symbol = b"BLRX"[usize::from(row[i])] as char;
                text.push(symbol);
                if len == 2 {
                    text.push(symbol);
                } else if len > 2 {
                    text.push_str(&len.to_string());
                }
            }
            if text.len() > MAX_TEXT {
                return None;
            }
            i = j;
        }
        if !text.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&format!("t{track}:"));
            out.push_str(&text);
            if out.len() > MAX_TEXT {
                return None;
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_parts_and_visual_grid_have_distinct_tick_domains() {
        let meters = [crate::midi::MeterPoint {
            tick: 0,
            numerator: 32,
            denominator: 1,
        }];
        let step = 61_440_u64;
        let limit = (1_u64 << 53) - 1;
        for boundary in [i32::MAX as u64, u32::MAX as u64] {
            let before = boundary / step * step;
            let after = before + step;
            let wide = measure_boundaries_wide(480, &meters, boundary, limit).unwrap();
            assert_eq!(&wide[wide.len() - 2..], &[before, after]);
            assert!(measure_boundaries(480, &meters, boundary).is_none());
        }
        let end = i32::MAX as u64 / step * step;
        assert_eq!(
            measure_boundaries(480, &meters, end).unwrap().last(),
            Some(&(end as u32))
        );
        let wide = measure_boundaries_wide(480, &meters, step * 100_000, limit).unwrap();
        assert_eq!(wide.len(), 100_001);
        assert_eq!(wide.last(), Some(&(step * 100_000)));
        assert!(measure_boundaries_wide(480, &meters, step * 100_000 + 1, limit).is_none());
        assert!(measure_boundaries_wide(480, &meters, limit + 1, limit).is_none());
    }

    #[test]
    fn native_parts_markup_limits_fail_without_partial_results() {
        assert!(parse(&[vec![1, 0]], &[], "LA").is_none());
        assert!(parse(&[vec![0]], &[], "L2147483648").is_none());
        assert!(parse(&[vec![0; MAX_NOTES]], &[], &"LA".repeat(9)).is_none());
        assert!(serialize_literal(&[vec![4]]).is_none());
        assert!(parse(&[vec![0]], &[], &"L".repeat(MAX_TEXT + 1)).is_none());
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(super) struct ChannelEvent {
    pub track: u16,
    pub channel: u8,
    pub attack: bool,
    pub program: Option<u8>,
}
pub(super) type Layout = BTreeMap<(u16, u8), u16>;

pub(super) fn layout(tracks: u16, events: &[ChannelEvent]) -> Option<Layout> {
    if tracks == 0 || events.iter().any(|e| e.channel >= 16 || e.track >= tracks) {
        return None;
    }
    let active = events
        .iter()
        .filter(|e| e.attack)
        .fold(0u16, |mask, e| mask | 1u16 << e.channel);
    let mut masks = vec![0u16; usize::from(tracks)];
    let mut owners = [None; 16];
    let mut programs = [None; 16];
    let mut attack_programs = [None; 16];
    for e in events {
        let bit = 1u16 << e.channel;
        if active & bit == 0 {
            continue;
        }
        let c = usize::from(e.channel);
        // Shared percussion has not been differentially validated.
        if c == 9 && owners[c].is_some_and(|old| old != e.track) {
            return None;
        }
        owners[c] = Some(e.track);
        masks[usize::from(e.track)] |= bit;
        if let Some(program) = e.program {
            // Reject distinct program commands even when no attack occurs
            // between them: the original may create an additional track.
            if programs[c].is_some_and(|old| old != program)
                || attack_programs[c].is_some_and(|old| old != program)
            {
                return None;
            }
            programs[c] = Some(program);
        }
        if e.attack {
            attack_programs[c] = Some(programs[c].unwrap_or(0));
        }
    }
    let mut result = Layout::new();
    let mut index = 0u16;
    for (t, &mask) in masks
        .iter()
        .enumerate()
        .filter(|(_, m)| m.count_ones() <= 1)
    {
        if mask != 0 {
            result.insert((t as u16, mask.trailing_zeros() as u8), index);
        }
        index = index.checked_add(1)?;
    }
    for (t, &mask) in masks.iter().enumerate().filter(|(_, m)| m.count_ones() > 1) {
        for c in 0..16u8 {
            if mask & (1u16 << c) != 0 {
                result.insert((t as u16, c), index);
                index = index.checked_add(1)?;
            }
        }
    }
    Some(result)
}
// Event-level normalization, for the cases where a raw part is not a
// single prepared part. It never rewrites the playback Song.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PreparedEvent {
    pub tick: u64,
    pub status: u8,
    pub data: u8,
    pub velocity: u8,
    pub id: u64,
}
impl PreparedEvent {
    fn channel(self) -> Option<u8> {
        (self.status < 0xf0).then_some(self.status & 15)
    }
    pub(super) fn attack(self) -> bool {
        self.status & 0xf0 == 0x90 && self.velocity != 0
    }
    pub(super) fn release(self) -> bool {
        self.status & 0xf0 == 0x80 || (self.status & 0xf0 == 0x90 && self.velocity == 0)
    }
}
type Tracks = Vec<Vec<PreparedEvent>>;
// Bound resource use. Reject the entire projection rather than
// publishing partial identities or consuming unbounded memory.
const MAX_PREPARED_EVENTS: usize = 1_000_000;
const MAX_PREPARED_TRACKS: usize = 4096;
const MAX_PREPARED_WORK: usize = 8_000_000;
fn charge(work: &mut usize, n: usize) -> Option<()> {
    *work = work.checked_sub(n)?;
    Some(())
}
fn bounded(tracks: &Tracks) -> Option<()> {
    (tracks.len() <= MAX_PREPARED_TRACKS
        && tracks
            .iter()
            .try_fold(0usize, |n, t| n.checked_add(t.len()))?
            <= MAX_PREPARED_EVENTS)
        .then_some(())
}
fn mask(track: &[PreparedEvent]) -> u16 {
    track
        .iter()
        .filter_map(|e| e.channel())
        .fold(0, |a, c| a | 1 << c)
}
fn one_channel(track: &[PreparedEvent]) -> Option<u8> {
    let m = mask(track);
    (m.count_ones() == 1).then_some(m.trailing_zeros() as u8)
}
fn append_checked(out: &mut Tracks, n: &mut usize, track: Vec<PreparedEvent>) -> Option<()> {
    *n = n.checked_add(track.len())?;
    if *n > MAX_PREPARED_EVENTS || out.len() >= MAX_PREPARED_TRACKS {
        return None;
    }
    out.push(track);
    Some(())
}
fn distribute(mut tracks: Tracks, work: &mut usize) -> Option<Tracks> {
    bounded(&tracks)?;
    let active = tracks
        .iter()
        .flatten()
        .filter(|e| e.attack())
        .fold(0u16, |m, e| m | 1 << (e.status & 15));
    let (mut front, mut tail) = (Vec::new(), Vec::new());
    let mut count = 0;
    for mut tr in tracks.drain(..) {
        charge(work, tr.len())?;
        tr.retain(|e| e.channel().is_none_or(|c| active & (1 << c) != 0));
        let channels = mask(&tr);
        if channels.count_ones() <= 1 {
            append_checked(&mut front, &mut count, tr)?;
        } else {
            let first = channels.trailing_zeros() as u8;
            for c in 0..16u8 {
                if channels & (1 << c) == 0 {
                    continue;
                }
                charge(work, tr.len())?;
                let copy = tr
                    .iter()
                    .copied()
                    .filter(|e| match e.channel() {
                        Some(ch) => ch == c,
                        None => c == first || e.status != 0xf0,
                    })
                    .collect();
                append_checked(&mut tail, &mut count, copy)?;
            }
        }
    }
    front.extend(tail);
    bounded(&front)?;
    let mut owners = [const { Vec::new() }; 16];
    for (i, tr) in front.iter().enumerate() {
        if let Some(c) = one_channel(tr) {
            owners[usize::from(c)].push(i);
        }
    }
    for group in owners {
        if group.len() < 2 {
            continue;
        }
        let mut commands = Vec::new();
        for &i in &group {
            commands.extend(
                front[i]
                    .iter()
                    .copied()
                    .filter(|e| (0xa0..0xf0).contains(&e.status))
                    .map(|e| (e, i)),
            );
        }
        if commands.is_empty() {
            continue;
        }
        // Stable tick sort, with foreign commands before the recipient's
        // own events at the same tick (the original merge uses strict <).
        commands.sort_by_key(|(e, _)| e.tick);
        for i in group {
            charge(work, commands.len().checked_add(front[i].len())?)?;
            let own = commands.iter().filter(|(_, owner)| *owner == i).count();
            let extra = commands.len() - own;
            count = count.checked_add(extra)?;
            if count > MAX_PREPARED_EVENTS {
                return None;
            }
            if extra == 0 {
                continue;
            }
            let local = std::mem::take(&mut front[i]);
            let mut merged = Vec::with_capacity(local.len() + extra);
            let mut pos = 0;
            for (e, owner) in &commands {
                if *owner == i {
                    continue;
                }
                while pos < local.len() && local[pos].tick < e.tick {
                    merged.push(local[pos]);
                    pos += 1;
                }
                merged.push(*e);
            }
            merged.extend_from_slice(&local[pos..]);
            front[i] = merged;
        }
    }
    Some(front)
}
fn split_programs(tracks: Tracks, work: &mut usize) -> Option<Tracks> {
    let (mut front, mut tail) = (Vec::new(), Vec::new());
    let mut count = 0;
    for tr in tracks {
        charge(work, tr.len())?;
        let mut current = 0;
        let mut used = [false; 129];
        for &e in &tr {
            if e.status & 0xf0 == 0xc0 {
                current = usize::from(e.data);
            }
            if e.attack() {
                let p = if e.channel() == Some(9) { 128 } else { current };
                *used.get_mut(p)? = true;
            }
        }
        if used.iter().filter(|&&u| u).count() <= 1 {
            append_checked(&mut front, &mut count, tr)?;
            continue;
        }
        for (target, _) in used.iter().enumerate().filter(|(_, u)| **u) {
            charge(work, tr.len())?;
            current = 0;
            let mut held = [0usize; 128];
            let mut out = Vec::new();
            for &e in &tr {
                let kind = e.status & 0xf0;
                if kind == 0xc0 {
                    current = usize::from(e.data);
                }
                let p = if e.channel() == Some(9) { 128 } else { current };
                let keep = if e.attack() {
                    if p == target {
                        *held.get_mut(usize::from(e.data))? += 1;
                        true
                    } else {
                        false
                    }
                } else if e.release() {
                    let h = held.get_mut(usize::from(e.data))?;
                    let had = *h != 0;
                    *h = h.saturating_sub(1);
                    p == target || had
                } else {
                    kind != 0xc0 || p == target
                };
                if keep {
                    if count.checked_add(out.len())? >= MAX_PREPARED_EVENTS {
                        return None;
                    }
                    out.push(e);
                }
            }
            append_checked(&mut tail, &mut count, out)?;
        }
    }
    front.extend(tail);
    bounded(&front)?;
    Some(front)
}
fn rewrite(tr: &mut [PreparedEvent], channel: u8) {
    for e in tr {
        if e.channel().is_some() {
            e.status = (e.status & 0xf0) | channel;
        }
    }
}
fn remap(tracks: &mut Tracks, reserved: u16, work: &mut usize) -> Option<()> {
    let mut free = 0xfdffu16;
    for t in tracks.iter() {
        free &= !mask(t);
    }
    let occupied_reserved = reserved & !free;
    free &= !reserved;
    let mut channels = tracks.iter().map(|t| one_channel(t)).collect::<Vec<_>>();
    for c in 0..16u8 {
        if free == 0 {
            break;
        }
        if occupied_reserved & (1 << c) == 0 || !channels.contains(&Some(c)) {
            continue;
        }
        let dest = free.trailing_zeros() as u8;
        free &= !(1 << dest);
        for (t, ch) in tracks.iter_mut().zip(&mut channels) {
            if *ch == Some(c) {
                charge(work, t.len())?;
                rewrite(t, dest);
                *ch = Some(dest);
            }
        }
    }
    let mut seen = 0u16;
    for (t, ch) in tracks.iter_mut().zip(channels) {
        if free == 0 {
            break;
        }
        let Some(mut c) = ch else {
            continue;
        };
        if c == 9 {
            continue;
        }
        if seen & (1 << c) != 0 {
            c = free.trailing_zeros() as u8;
            free &= !(1 << c);
            charge(work, t.len())?;
            rewrite(t, c);
        }
        seen |= 1 << c;
    }
    Some(())
}
pub(super) fn normalize(tracks: Tracks, reserved: u16) -> Option<Tracks> {
    let mut work = MAX_PREPARED_WORK;
    let before = distribute(tracks, &mut work)?;
    let mut first = split_programs(before, &mut work)?;
    remap(&mut first, reserved, &mut work)?;
    split_programs(first, &mut work)
}

/// Pair one prepared track in event order. A source off can legitimately
/// be reused in another track; no global release ownership is imposed.
pub(super) fn pair_prepared_track(
    events: &[PreparedEvent],
) -> Option<Vec<super::native_pairing::Paired>> {
    use super::native_pairing::{Attack, Pairer};
    let mut pairer = Pairer::default();
    for &e in events {
        if !e.attack() && !e.release() {
            continue;
        }
        pairer.event(Attack {
            tick: e.tick,
            order: e.id,
            pitch: e.data,
            channel: e.status & 15,
            velocity: if e.attack() { e.velocity } else { 0 },
        })?;
    }
    pairer.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complex_program_normalization_is_bounded() {
        let e = PreparedEvent {
            tick: 0,
            status: 0x90,
            data: 60,
            velocity: 100,
            id: 1,
        };
        assert!(normalize(vec![Vec::new(); MAX_PREPARED_TRACKS + 1], 0).is_none());
        assert!(normalize(vec![vec![e; MAX_PREPARED_EVENTS + 1]], 0).is_none());
        assert!(distribute(vec![vec![e]], &mut 0).is_none());
    }
}

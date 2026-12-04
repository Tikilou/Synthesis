// SPDX-License-Identifier: AGPL-3.0-only
//! Bounded, independent free-play visual history. Not the MIDI recorder.
use std::{
    collections::{BTreeMap, VecDeque},
    time::Instant,
};

#[derive(Default)]
pub(crate) struct FreeRoll {
    held: BTreeMap<(u8, u8), (Instant, u8)>,
    released: VecDeque<(u8, u8, Instant, Instant)>,
}
impl FreeRoll {
    pub fn sync_colored(
        &mut self,
        now: Instant,
        keys: impl Iterator<Item = (u8, u8)>,
        color: u8,
    ) -> bool {
        let keys: std::collections::BTreeSet<_> = keys.collect();
        self.held.retain(|&(source, pitch), (start, color)| {
            if keys.contains(&(source, pitch)) {
                true
            } else {
                self.released.push_back((*color, pitch, *start, now));
                false
            }
        });
        for key in keys {
            self.held.entry(key).or_insert((now, color.min(5)));
        }
        self.released
            .retain(|&(_, _, _, end)| now.saturating_duration_since(end).as_secs_f64() < 12.);
        while self.released.len() > 2048 {
            self.released.pop_front();
        }
        !self.held.is_empty() || !self.released.is_empty()
    }
    pub fn bars(&self, now: Instant) -> impl Iterator<Item = (u8, u8, f64, f64)> + '_ {
        self.held
            .iter()
            .map(move |(&(_, p), &(start, color))| {
                (
                    color,
                    p,
                    now.saturating_duration_since(start).as_secs_f64(),
                    0.,
                )
            })
            .chain(self.released.iter().map(move |&(s, p, start, end)| {
                (
                    s,
                    p,
                    now.saturating_duration_since(start).as_secs_f64(),
                    now.saturating_duration_since(end).as_secs_f64(),
                )
            }))
    }
    pub fn clear(&mut self) {
        self.held.clear();
        self.released.clear();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn held_bar_grows_then_moves_up_without_growing() {
        let mut roll = FreeRoll::default();
        let start = Instant::now();
        roll.sync_colored(start, [(0, 60)].into_iter(), 3);
        let release = start + Duration::from_secs(1);
        assert_eq!(roll.bars(release).next(), Some((3, 60, 1., 0.)));
        roll.sync_colored(release, std::iter::empty(), 5);
        assert_eq!(
            roll.bars(release + Duration::from_secs(1)).next(),
            Some((3, 60, 2., 1.))
        );
        assert!(!roll.sync_colored(release + Duration::from_secs(13), std::iter::empty(), 5));
    }
}

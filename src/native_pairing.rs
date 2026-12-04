// SPDX-License-Identifier: AGPL-3.0-only
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Attack {
    pub tick: u64,
    pub order: u64,
    pub pitch: u8,
    pub channel: u8,
    pub velocity: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Paired {
    pub attack: Attack,
    pub end_tick: u64,
    pub release: Option<u64>,
}
#[derive(Default)]
pub(super) struct Pairer {
    pending: BTreeMap<u8, VecDeque<Attack>>,
    notes: Vec<Paired>,
}
impl Pairer {
    pub fn event(&mut self, event: Attack) -> Option<()> {
        // Downstream tick representations use signed 32-bit integers.
        // Reject overflowing ranges rather than manufacturing timestamps.
        if event.tick > i32::MAX as u64 || event.pitch > 127 || event.channel > 15 {
            return None;
        }
        if event.velocity > 0 {
            self.pending
                .entry(event.pitch)
                .or_default()
                .push_back(event);
        } else if let Some(attack) = self
            .pending
            .get_mut(&event.pitch)
            .and_then(VecDeque::pop_front)
        {
            if event.tick < attack.tick {
                return None;
            }
            self.notes.push(Paired {
                attack,
                end_tick: event.tick,
                release: Some(event.order),
            });
        }
        Some(())
    }
    pub fn finish(mut self) -> Option<Vec<Paired>> {
        let mut pending = self.pending.into_values().flatten().collect::<Vec<_>>();
        pending.sort_unstable_by_key(|a| a.order);
        for attack in pending {
            let end_tick = attack.tick.checked_add(200)?;
            if end_tick > i32::MAX as u64 {
                return None;
            }
            self.notes.push(Paired {
                attack,
                end_tick,
                release: None,
            });
        }
        Some(self.notes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_track_pairing_refuses_tick_overflow() {
        let mut pairer = Pairer::default();
        pairer
            .event(Attack {
                tick: i32::MAX as u64 - 199,
                order: 1,
                pitch: 60,
                channel: 0,
                velocity: 100,
            })
            .unwrap();
        assert!(pairer.finish().is_none());
    }
}

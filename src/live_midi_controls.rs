// SPDX-License-Identifier: AGPL-3.0-only
//! Conservative external MIDI live-state reconstruction.
//! Absolute controls only; preserve bank/program chronology across logical
//! lanes, since different lanes may be mapped to one physical channel.
use std::collections::BTreeMap;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveControl {
    Controller(u8, u8, u8),
    Program(u8, u8),
    Bend(u8, i16),
    Pressure(u8, u8),
}
impl LiveControl {
    fn lane(self) -> u8 {
        match self {
            Self::Controller(c, _, _)
            | Self::Program(c, _)
            | Self::Bend(c, _)
            | Self::Pressure(c, _) => c,
        }
    }
}
const MAX_PATCH_EVENTS: usize = 128;
const MAX_ABSOLUTE_EVENTS: usize = 512;
#[derive(Default)]
pub(crate) struct LiveControls {
    sequence: u64,
    patch: Vec<(u64, LiveControl)>,
    patch_incomplete: bool,
    absolute_incomplete: bool,
    absolute: BTreeMap<(u8, u8), (u64, LiveControl)>,
}
impl LiveControls {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
    pub(crate) fn remove_lane(&mut self, lane: u8) {
        self.absolute.retain(|&(c, _), _| c != lane);
        if self.patch.iter().any(|(_, ev)| ev.lane() == lane) {
            // Removing one lane may invalidate a bank/program chain shared
            // by another lane after forcing. Do not reconstruct that chain.
            self.patch.clear();
            self.patch_incomplete = true;
        }
    }
    pub(crate) fn record(&mut self, event: LiveControl) {
        let (key, patch) = match event {
            LiveControl::Controller(c, n, v) if n < 128 && v < 128 => {
                if n == 121 {
                    // Reset All Controllers may affect multiple logical
                    // lanes on one destination; conservative invalidation.
                    self.absolute.clear();
                    self.absolute_incomplete = false;
                    return;
                }
                if matches!(n, 0 | 32) {
                    ((c, n), true)
                } else if matches!(n,1|2|4|5|7..=13|16..=19|33|34|36|37|39..=45|48..=51|64|65|67|70..=79|80..=83|91..=95)
                {
                    ((c, n), false)
                } else {
                    return;
                }
            }
            LiveControl::Program(c, p) if p < 128 => ((c, 128), true),
            LiveControl::Bend(c, v) if (-8192..=8191).contains(&v) => ((c, 129), false),
            LiveControl::Pressure(c, v) if v < 128 => ((c, 130), false),
            _ => return,
        };
        // A theoretical sequence overflow invalidates the snapshot, rather
        // than misordering events. It is unreachable in a normal session.
        let Some(seq) = self.sequence.checked_add(1) else {
            self.clear();
            return;
        };
        self.sequence = seq;
        if patch {
            if self.patch_incomplete {
                return;
            }
            if self.patch.len() >= MAX_PATCH_EVENTS {
                self.patch.clear();
                self.patch_incomplete = true;
                return;
            }
            self.patch.push((seq, event));
        } else {
            if self.absolute_incomplete {
                return;
            }
            if self.absolute.len() >= MAX_ABSOLUTE_EVENTS && !self.absolute.contains_key(&key) {
                // A truncated set can replay a stale value onto a forced
                // physical channel. Invalidate the entire absolute snapshot.
                self.absolute.clear();
                self.absolute_incomplete = true;
                return;
            }
            self.absolute.insert(key, (seq, event));
        }
    }
    pub(crate) fn is_complete(&self) -> bool {
        !self.patch_incomplete && !self.absolute_incomplete
    }
    pub(crate) fn snapshot(&self) -> Vec<LiveControl> {
        let mut out = self.patch.clone();
        out.extend(self.absolute.values().copied());
        out.sort_unstable_by_key(|e| e.0);
        out.into_iter().map(|(_, ev)| ev).collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use LiveControl::*;
    #[test]
    fn bank_program_and_absolute_order_survive_forced_merge() {
        let mut s = LiveControls::default();
        for ev in [
            Controller(17, 0, 2),
            Controller(17, 32, 5),
            Program(18, 40),
            Controller(17, 0, 3),
            Controller(17, 64, 127),
            Controller(18, 64, 0),
            Controller(17, 7, 90),
            Controller(17, 7, 91),
            Bend(18, -100),
            Pressure(17, 5),
        ] {
            s.record(ev);
        }
        assert_eq!(
            s.snapshot(),
            vec![
                Controller(17, 0, 2),
                Controller(17, 32, 5),
                Program(18, 40),
                Controller(17, 0, 3),
                Controller(17, 64, 127),
                Controller(18, 64, 0),
                Controller(17, 7, 91),
                Bend(18, -100),
                Pressure(17, 5)
            ]
        );
        s.record(Controller(17, 121, 0));
        assert_eq!(
            s.snapshot(),
            vec![
                Controller(17, 0, 2),
                Controller(17, 32, 5),
                Program(18, 40),
                Controller(17, 0, 3)
            ]
        );
        s.remove_lane(17);
        assert!(s.snapshot().is_empty());
        s.record(Program(18, 2));
        assert!(s.snapshot().is_empty());
        s.clear();
        s.record(Program(18, 2));
        assert_eq!(s.snapshot(), vec![Program(18, 2)]);
    }
    #[test]
    fn unsafe_commands_and_bounds() {
        let mut s = LiveControls::default();
        for n in [
            6, 38, 66, 69, 96, 97, 98, 99, 100, 101, 120, 122, 123, 124, 125, 126, 127,
        ] {
            s.record(Controller(17, n, 1));
        }
        s.record(Controller(17, 64, 128));
        s.record(Program(17, 128));
        s.record(Bend(17, 8192));
        assert!(s.snapshot().is_empty());
        for i in 0..128 {
            s.record(Program(17, i));
        }
        assert_eq!(s.snapshot().len(), 128);
        s.record(Program(18, 0));
        assert!(s.snapshot().is_empty());
        for c in 0..=255 {
            for n in [1, 2, 4, 5] {
                s.record(Controller(c, n, 100));
            }
        }
        assert!(s.snapshot().is_empty());
        s.record(Controller(0, 1, 99));
        assert!(s.snapshot().is_empty());
        s.record(Controller(0, 121, 0));
        s.record(Controller(0, 1, 99));
        assert_eq!(s.snapshot(), vec![Controller(0, 1, 99)]);
        s.clear();
        assert!(s.snapshot().is_empty());
    }
}

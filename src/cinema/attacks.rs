// SPDX-License-Identifier: AGPL-3.0-only
//! Bounded visual-only attack journal. A GPU frame can skip over many
//! audio/input events, so every submitted scene carries the latest three
//! cohorts per pitch, independently of the currently held notes.
use std::time::{Duration, Instant};

pub const COHORTS: usize = 3;
pub const PITCHES: usize = 128;
const MAX_SERIAL: u32 = 16_777_215;
const LIFETIME: Duration = Duration::from_millis(1400);

#[derive(Clone, Copy, Debug)]
pub struct Attack {
    pub born: Instant,
    pub color: [f32; 4],
    pub velocity: f32,
    pub serial: u32,
}
#[derive(Clone, Copy, Debug)]
pub struct WireAttack {
    pub pitch: u8,
    pub serial: u32,
    pub age: f32,
    pub color: [f32; 4],
    pub strength: f32,
}
#[derive(Clone, Copy, Default)]
struct Pitch {
    serial: u32,
    cohorts: [Option<Attack>; COHORTS],
}
pub struct Journal {
    pitches: [Pitch; PITCHES],
}
impl Default for Journal {
    fn default() -> Self {
        Self {
            pitches: [Pitch::default(); PITCHES],
        }
    }
}
impl Journal {
    pub fn record(
        &mut self,
        pitch: u8,
        born: Instant,
        color: [f32; 4],
        velocity: f32,
    ) -> Option<Attack> {
        let lane = self.pitches.get_mut(usize::from(pitch))?;
        if !velocity.is_finite() || color.iter().any(|v| !v.is_finite()) {
            return None;
        }
        // Keep serials exactly representable in the shader's f32 metadata.
        lane.serial = if lane.serial >= MAX_SERIAL {
            1
        } else {
            lane.serial + 1
        };
        let attack = Attack {
            born,
            color,
            velocity: velocity.clamp(0., 1.),
            serial: lane.serial,
        };
        lane.cohorts[lane.serial as usize % COHORTS] = Some(attack);
        Some(attack)
    }
    pub fn latest(&self, pitch: u8) -> Option<Attack> {
        let lane = self.pitches.get(usize::from(pitch))?;
        lane.cohorts[lane.serial as usize % COHORTS]
    }
    pub fn snapshot(&self, now: Instant) -> Vec<WireAttack> {
        let mut out = Vec::new();
        for (pitch, lane) in self.pitches.iter().enumerate() {
            for a in lane.cohorts.iter().flatten() {
                let elapsed = now.saturating_duration_since(a.born);
                if elapsed > LIFETIME {
                    continue;
                }
                out.push(WireAttack {
                    pitch: pitch as u8,
                    serial: a.serial,
                    age: elapsed.as_secs_f32(),
                    color: a.color,
                    strength: 0.35 + a.velocity * 0.65,
                });
            }
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cinema_attack_journal_retains_short_released_notes_and_cohorts() {
        let now = Instant::now();
        let mut j = Journal::default();
        for i in 0..5 {
            j.record(
                60,
                now - Duration::from_millis(20 - i * 3),
                [i as f32 / 5., 0., 0., 1.],
                0.8,
            )
            .unwrap();
        }
        j.record(64, now, [0., 1., 0., 1.], 1.).unwrap();
        let mut events = j.snapshot(now);
        events.sort_by_key(|a| (a.pitch, a.serial));
        assert_eq!(
            events
                .iter()
                .map(|a| (a.pitch, a.serial))
                .collect::<Vec<_>>(),
            [(60, 3), (60, 4), (60, 5), (64, 1)]
        );
        assert_eq!(events[0].color[0], 0.4);
        assert_eq!(j.latest(60).unwrap().serial, 5);
        assert!(j.snapshot(now + Duration::from_secs(2)).is_empty());
        assert!(j.record(128, now, [1.; 4], 1.).is_none());
    }
}

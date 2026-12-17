// SPDX-License-Identifier: MIT
//! Random numbers that a seed repeats: PCG32 (M. O'Neill, <https://www.pcg-random.org>).

#[derive(Debug, Clone, Copy)]
pub struct Dice {
    state: u64,
}

const STEP: u64 = 6_364_136_223_846_793_005;
const STREAM: u64 = 1_442_695_040_888_963_407;

impl Dice {
    pub fn new(seed: u64) -> Self {
        let mut dice = Self {
            state: seed.wrapping_add(STREAM),
        };
        dice.roll();
        dice
    }

    pub fn roll(&mut self) -> u32 {
        let old = self.state;
        self.state = old.wrapping_mul(STEP).wrapping_add(STREAM);
        ((((old >> 18) ^ old) >> 27) as u32).rotate_right((old >> 59) as u32)
    }

    /// Strictly between 0 and 1.
    pub fn unit(&mut self) -> f32 {
        ((self.roll() >> 9) as f32 + 0.5) / 8_388_608.0
    }

    /// 0 up to `n`, excluded.
    pub fn below(&mut self, n: usize) -> usize {
        ((u64::from(self.roll()) * n.max(1) as u64) >> 32) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_repeats_and_the_numbers_stay_in_range() {
        let (mut a, mut b) = (Dice::new(7), Dice::new(7));
        let mut seen = [0u32; 6];
        for _ in 0..600 {
            assert_eq!(a.roll(), b.roll());
            let u = a.unit();
            assert!(u > 0.0 && u < 1.0);
            b.unit();
            seen[a.below(6)] += 1;
            b.below(6);
        }
        assert!(seen.iter().all(|n| *n > 50), "{seen:?}");
        assert_ne!(Dice::new(1).roll(), Dice::new(2).roll());
    }
}

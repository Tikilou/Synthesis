// SPDX-License-Identifier: AGPL-3.0-only

pub const NOTE_WINDOW_US: f64 = 400_000.;
/// The combo label is visible only when the combo is strictly above this.
pub const COMBO_VISIBLE_ABOVE: u32 = 5;

pub fn accuracy(offset_us: f64, window_us: f64) -> f64 {
    (1. - offset_us.abs() / (window_us * 0.5)).max(0.2)
}

/// Praise level 0 (best, "Perfect!") to 4 ("Barely!").
pub fn level(accuracy: f64) -> u8 {
    if accuracy > 0.9 {
        0
    } else if accuracy > 0.75 {
        1
    } else if accuracy > 0.4 {
        2
    } else if accuracy > 0.3 {
        3
    } else {
        4
    }
}

pub const WEIGHTS: [f64; 5] = [1.15, 1.1, 1.05, 1.0, 0.95];

pub fn score(base: u32, factor: f64, level: u8) -> f64 {
    let weight = WEIGHTS[usize::from(level.min(4))];
    (f64::from(base) / 100.0) * factor * weight * 100.0
}

pub(crate) fn credited_us(start: i64, end: i64, attack: i64, release: i64) -> i64 {
    if attack == 0 || release == 0 {
        return 0;
    }
    let duration = end.saturating_sub(start);
    if release < end {
        if release < end.saturating_sub(200_000) && release < start.saturating_add(200_000) {
            return duration.min(200_000);
        }
        if release < end.saturating_sub(200_000) && duration >= 400_000 {
            return release.saturating_sub(start);
        }
    } else if release >= end.saturating_add(200_000) {
        return end
            .saturating_add(200_000)
            .saturating_sub(release)
            .saturating_add(duration)
            .max(0);
    }
    duration
}

pub fn key(level: u8) -> String {
    format!("praise{level}")
}

/// Default feedback labels.
pub fn fallback(level: u8) -> &'static str {
    match level {
        0 => "Perfect!",
        1 => "Great!",
        2 => "Good!",
        3 => "OK!",
        _ => "Barely!",
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Feedback {
    combo: u32,
    best: u32,
    level: Option<u8>,
    score: f64,
}

impl Feedback {
    /// The native melody ledger owns both attack and duration credits.
    /// Reflect it in the existing feedback widget, never add a second score.
    pub(crate) fn sync_native(&mut self, stats: &crate::native_score::Stats) {
        self.combo = stats.combo;
        self.best = stats.best;
        self.score = stats.score;
        self.level = None;
    }
    pub(crate) fn sync_native_timed(
        &mut self,
        stats: &crate::native_score::Stats,
        level: Option<u8>,
    ) {
        self.sync_native(stats);
        self.level = level;
    }
    /// Timed hit (rhythm/recital path): combo + 1 and a praise level.
    pub fn timed_hit(&mut self, offset_seconds: f64, speed_percent: u32) {
        let accuracy = accuracy(offset_seconds * 1e6, NOTE_WINDOW_US);
        self.record_hit(accuracy, speed_percent, false);
    }

    fn record_hit(&mut self, accuracy: f64, base: u32, melody: bool) {
        let level = level(accuracy);
        let factor = if melody { 1. } else { self.bonus() };
        if !melody {
            self.level = Some(level);
        }
        self.score += score(base, factor, level);
        self.count_hit();
    }
    pub fn bonus(&self) -> f64 {
        (f64::from(self.combo) / 10. + 1.).min(2.5)
    }
    pub(crate) fn live_score(&self, credits: impl IntoIterator<Item = i64>) -> f64 {
        self.score
            + credits
                .into_iter()
                .map(|us| (us as f64 * 250.) / 1_000_000.)
                .sum::<f64>()
    }
    /// Accumulated weighted score. Its getter is test-only until a display or persistence consumer
    /// is available.
    #[cfg(test)]
    pub fn score(&self) -> f64 {
        self.score
    }
    /// Hit of the wait-for-notes practice path: the original calls the
    /// scorer hit with accuracy 1.0 without storing a praise level.
    pub fn untimed_hit(&mut self, speed_percent: u32) {
        self.record_hit(1., speed_percent, true);
    }
    pub fn wrong(&mut self) {
        self.score = (self.score - 10.).max(0.);
        self.miss();
    }
    /// Native scorer credits 250 points per second of credited note duration.
    pub(crate) fn credit_duration(&mut self, credited_us: i64) {
        self.score += (credited_us as f64 * 250.) / 1_000_000.;
    }
    fn count_hit(&mut self) {
        self.combo = self.combo.saturating_add(1);
        self.best = self.best.max(self.combo);
    }
    /// Wrong or missed note: combo reset and praise hidden.
    pub fn miss(&mut self) {
        self.combo = 0;
        self.level = None;
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    #[cfg(test)]
    pub fn combo(&self) -> u32 {
        self.combo
    }
    #[cfg(test)]
    pub fn best(&self) -> u32 {
        self.best
    }
    pub fn level(&self) -> Option<u8> {
        self.level
    }
    /// Combo shown only above five.
    pub fn visible_combo(&self) -> Option<u32> {
        (self.combo > COMBO_VISIBLE_ABOVE).then_some(self.combo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accuracy_uses_half_the_note_window_and_floors_at_point_two() {
        assert_eq!(accuracy(0., NOTE_WINDOW_US), 1.);
        assert!((accuracy(-20_000., NOTE_WINDOW_US) - 0.9).abs() < 1e-12);
        assert!((accuracy(100_000., NOTE_WINDOW_US) - 0.5).abs() < 1e-12);
        assert_eq!(accuracy(190_000., NOTE_WINDOW_US), 0.2);
        assert_eq!(accuracy(1e9, NOTE_WINDOW_US), 0.2);
    }

    #[test]
    fn five_levels_follow_the_original_strict_thresholds() {
        assert_eq!(level(1.), 0);
        assert_eq!(level(0.9), 1); // > 0.9 is required for Perfect
        assert_eq!(level(0.75), 2);
        assert_eq!(level(0.4), 3);
        assert_eq!(level(0.3), 4);
        assert_eq!(level(0.2), 4);
        // 19 ms, 21 ms, 60 ms, 130 ms and 150 ms at the default window.
        let at = |ms: f64| level(accuracy(ms * 1000., NOTE_WINDOW_US));
        assert_eq!(
            [at(19.), at(21.), at(60.), at(130.), at(150.)],
            [0, 1, 2, 3, 4]
        );
        assert_eq!(key(0), "praise0");
        assert_eq!(fallback(4), "Barely!");
    }

    #[test]
    fn score_accumulates_the_original_weight_and_combo_bonus() {
        let mut f = Feedback::default();
        // First-hit factor: combo 0 -> min(0/10 + 1, 2.5) = 1.0.
        assert!((f.bonus() - 1.0).abs() < 1e-9);
        f.timed_hit(0.0, 100); // accuracy 1.0, level 0, base 100
        let expected = (100.0 / 100.0) * 1.0 * WEIGHTS[0] * 100.0;
        assert!((f.score() - expected).abs() < 1e-9, "score {}", f.score());
        // Second hit: combo 1 gives a factor of 1.1.
        let before = f.score();
        f.timed_hit(0.0, 100);
        let second = (100.0 / 100.0) * 1.1 * WEIGHTS[0] * 100.0;
        assert!((f.score() - before - second).abs() < 1e-9);
        // High combo: the factor saturates at 2.5.
        let mut g = Feedback::default();
        for _ in 0..40 {
            g.timed_hit(0.0, 100);
        }
        assert!((g.bonus() - 2.5).abs() < 1e-9);
        // A miss does not reset the accumulated score.
        let total = g.score();
        g.miss();
        assert!((g.score() - total).abs() < 1e-9);
        g.reset();
        assert_eq!(g.score(), 0.0);
    }

    #[test]
    fn weighted_score_uses_the_original_weights_and_praise_levels() {
        assert_eq!(WEIGHTS, [1.15, 1.1, 1.05, 1.0, 0.95]);
        // Base 100, factor 1: the score equals the level weight times 100.
        assert!((score(100, 1.0, 0) - 115.0).abs() < 1e-9);
        assert!((score(100, 1.0, 1) - 110.0).abs() < 1e-9);
        assert!((score(100, 1.0, 2) - 105.0).abs() < 1e-9);
        assert!((score(100, 1.0, 3) - 100.0).abs() < 1e-9);
        assert!((score(100, 1.0, 4) - 95.0).abs() < 1e-9);
        // Base 50 and factor 2: (50/100) × 2 × 1.15 × 100 = 115.
        assert!((score(50, 2.0, 0) - 115.0).abs() < 1e-9);
        // Clamp an out-of-range level to the last weight.
        assert!((score(100, 1.0, 9) - 95.0).abs() < 1e-9);
    }

    #[test]
    fn combo_counts_hits_resets_on_miss_and_shows_above_five() {
        let mut f = Feedback::default();
        for _ in 0..5 {
            f.timed_hit(0., 100);
        }
        assert_eq!(f.visible_combo(), None);
        f.untimed_hit(100);
        assert_eq!(f.visible_combo(), Some(6));
        assert_eq!(f.level(), Some(0));
        f.timed_hit(-0.06, 100);
        assert_eq!(f.level(), Some(2));
        f.miss();
        assert_eq!((f.combo(), f.level(), f.best()), (0, None, 7));
        f.untimed_hit(100);
        assert_eq!((f.combo(), f.level()), (1, None));
        f.reset();
        assert_eq!(f, Feedback::default());
    }
}

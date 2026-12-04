// SPDX-License-Identifier: AGPL-3.0-only
//! Bounded rolling render metrics, independent of screenshots and musical time.
use std::{collections::VecDeque, time::Duration};
#[derive(Default)]
pub struct Stats {
    samples: VecDeque<f64>,
}
impl Stats {
    pub fn record(&mut self, elapsed: Duration) {
        if self.samples.len() == 120 {
            self.samples.pop_front();
        }
        self.samples.push_back(elapsed.as_secs_f64() * 1000.);
    }
    pub fn report(&self) -> serde_json::Value {
        let mut v = self.samples.iter().copied().collect::<Vec<_>>();
        v.sort_by(f64::total_cmp);
        let mean = if v.is_empty() {
            None
        } else {
            Some(v.iter().sum::<f64>() / v.len() as f64)
        };
        let p95 = if v.is_empty() {
            None
        } else {
            Some(v[(v.len() * 95).div_ceil(100) - 1])
        };
        serde_json::json!({"samples":v.len(),"mean_ms":mean,"p95_ms":p95,"max_ms":v.last()})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_window() {
        let mut s = Stats::default();
        for i in 1..=240 {
            s.record(Duration::from_millis(i));
        }
        let v = s.report();
        assert_eq!(v["samples"], 120);
        assert_eq!(v["p95_ms"], 234.);
        assert_eq!(v["max_ms"], 240.);
        assert_eq!(v["mean_ms"], 180.5);
    }
}

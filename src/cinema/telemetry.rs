// SPDX-License-Identifier: AGPL-3.0-only
//! Distinguish generated images, submitted GTK snapshots and actual
//! presentation feedback. Missing compositor timestamps are not FPS.
use gtk4::gdk;
use std::collections::VecDeque;
#[derive(Default)]
pub struct PresentationStats {
    snapshots: u64,
    distinct_images: u64,
    completed: u64,
    timed: u64,
    first_us: Option<i64>,
    last_us: Option<i64>,
    last_image: Option<u64>,
    last_frame: Option<i64>,
    pending: VecDeque<i64>,
}
impl PresentationStats {
    pub fn snapshot(&mut self, clock: &gdk::FrameClock, image: u64) {
        self.collect(clock);
        let frame = clock.frame_counter();
        if self.last_frame == Some(frame) {
            return;
        }
        self.last_frame = Some(frame);
        self.snapshots += 1;
        if self.last_image != Some(image) {
            self.distinct_images += 1;
            self.last_image = Some(image);
        }
        if self.pending.len() == 120 {
            self.pending.pop_front();
        }
        self.pending.push_back(frame);
    }
    fn collect(&mut self, clock: &gdk::FrameClock) {
        while let Some(&id) = self.pending.front() {
            let Some(t) = clock.timings(id) else {
                if clock.frame_counter().saturating_sub(id) > 120 {
                    self.pending.pop_front();
                    continue;
                }
                break;
            };
            if !t.is_complete() {
                break;
            }
            self.pending.pop_front();
            self.completed += 1;
            let time = t.presentation_time();
            if time > 0 && self.last_us.is_none_or(|old| time > old) {
                self.first_us.get_or_insert(time);
                self.last_us = Some(time);
                self.timed += 1;
            }
        }
    }
    pub fn report(&self) -> serde_json::Value {
        let fps = self
            .first_us
            .zip(self.last_us)
            .filter(|(a, b)| b > a)
            .map(|(a, b)| self.timed.saturating_sub(1) as f64 * 1e6 / (b - a) as f64);
        serde_json::json!({"snapshots":self.snapshots,"distinct_images":self.distinct_images,"completed":self.completed,"timed":self.timed,"presentation_fps":fps})
    }
}

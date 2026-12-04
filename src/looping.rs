// SPDX-License-Identifier: AGPL-3.0-only
//! Validated, deterministic playback repeat range controls.
const POINT_EPSILON: f64 = 1e-6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    Start,
    Whole,
    End,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Controls {
    pub start: Option<f64>,
    pub end: Option<f64>,
}
impl Controls {
    pub fn set_start(&mut self, at: f64, duration: f64) -> bool {
        if !at.is_finite() || at < 0. || at >= duration - 0.05 {
            return false;
        }
        self.start = Some(at);
        true
    }
    pub fn set_end(&mut self, at: f64, duration: f64) -> bool {
        if !at.is_finite() || at <= 0.05 || at > duration {
            return false;
        }
        self.end = Some(at);
        true
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn region(&self, duration: f64) -> Option<(f64, f64)> {
        if !duration.is_finite() || duration <= 0. {
            return None;
        }
        let a = self.start?;
        let b = self.end?;
        (a >= 0. && b <= duration && b - a >= 0.1).then_some((a, b))
    }

    pub fn step(
        &mut self,
        boundary: Boundary,
        forward: bool,
        points: &[f64],
        duration: f64,
    ) -> bool {
        if !duration.is_finite() || duration <= 0. {
            return false;
        }
        let before = *self;
        if matches!(boundary, Boundary::End) && !forward && self.start == Some(0.) {
            return false;
        }
        let mut points = points
            .iter()
            .copied()
            .filter(|at| at.is_finite() && *at >= 0. && *at <= duration)
            .collect::<Vec<_>>();
        points.sort_by(f64::total_cmp);
        points.dedup_by(|a, b| (*a - *b).abs() <= POINT_EPSILON);

        if self.start.is_none() && self.end.is_none() {
            let initial = points
                .iter()
                .copied()
                .find(|at| *at <= POINT_EPSILON)
                .unwrap_or(0.);
            let first = if forward {
                points
                    .iter()
                    .copied()
                    .find(|at| *at > initial + POINT_EPSILON)
            } else {
                points
                    .iter()
                    .copied()
                    .rev()
                    .find(|at| *at < initial - POINT_EPSILON)
            };
            match (boundary, forward) {
                (Boundary::Start, true) => self.start = first,
                (Boundary::Start, false) => self.start = first,
                (Boundary::End, true) => self.end = first,
                (Boundary::End, false) => self.end = first,
                (Boundary::Whole, true) => {
                    if let Some(end) = first {
                        self.start = Some(initial);
                        self.end = Some(end);
                    }
                }
                (Boundary::Whole, false) => {
                    if let Some(start) = first {
                        self.start = Some(start);
                        self.end = Some(initial);
                    }
                }
            }
            return *self != before;
        }
        match boundary {
            Boundary::Start => self.step_start(forward, &points, duration),
            Boundary::End => self.step_end(forward, &points, duration),
            Boundary::Whole if forward => {
                // Move the end bound first, then the start.
                self.step_end(true, &points, duration);
                self.step_start(true, &points, duration);
            }
            Boundary::Whole => {
                // Backward walk mirrors the callback's Start-then-End order.
                self.step_start(false, &points, duration);
                self.step_end(false, &points, duration);
            }
        }
        *self != before
    }

    fn step_start(&mut self, forward: bool, points: &[f64], duration: f64) {
        let Some(current) = self.start else {
            if !forward
                && let Some(target) = points
                    .iter()
                    .copied()
                    .rev()
                    .find(|at| *at < self.end.unwrap_or(0.) - POINT_EPSILON)
            {
                self.set_start(target, duration);
            }
            return;
        };
        let end = self.end.unwrap_or(0.);
        let Some(target) = adjacent(points, current, forward) else {
            return;
        };
        if self.end.is_none() || target < end - POINT_EPSILON {
            self.set_start(target, duration);
        }
    }

    fn step_end(&mut self, forward: bool, points: &[f64], duration: f64) {
        let Some(current) = self.end else {
            if !forward
                && let Some(target) = points
                    .iter()
                    .copied()
                    .rev()
                    .find(|at| *at < self.start.unwrap_or(0.) - POINT_EPSILON)
            {
                self.set_end(target, duration);
            }
            return;
        };
        let start = self.start.unwrap_or(0.);
        let Some(target) = adjacent(points, current, forward) else {
            return;
        };
        if !forward && target < start + 0.1 {
            return;
        }
        if self.start.is_none() || target > start + POINT_EPSILON {
            self.set_end(target, duration);
        }
    }
}

fn adjacent(points: &[f64], current: f64, forward: bool) -> Option<f64> {
    if forward {
        points
            .iter()
            .copied()
            .find(|at| *at > current + POINT_EPSILON)
    } else {
        points
            .iter()
            .copied()
            .rev()
            .find(|at| *at < current - POINT_EPSILON)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_repeats_have_valid_order_and_minimum_duration() {
        let mut looped = Controls::default();
        assert!(!looped.set_start(f64::NAN, 12.));
        assert!(!looped.set_end(-1., 12.));
        assert!(looped.set_start(5., 12.));
        assert!(looped.set_end(3., 12.));
        assert_eq!(looped.region(12.), None);
        assert!(looped.set_end(10., 12.));
        assert_eq!(looped.region(12.), Some((5., 10.)));
        assert_eq!(looped.region(8.), None);
        looped.clear();
        assert_eq!(looped.region(12.), None);
    }
    #[test]
    fn exact_ends_and_short_loops_are_handled_safely() {
        let mut c = Controls::default();
        assert!(c.set_start(0., 2.));
        assert!(c.set_end(2., 2.));
        assert_eq!(c.region(2.), Some((0., 2.)));
        assert!(!c.set_end(8., 2.));
        assert!(!c.set_start(1.99, 2.));
    }

    #[test]
    fn walking_without_a_loop_uses_the_initial_bookmark_as_the_start() {
        let mut c = Controls::default();
        assert!(c.step(Boundary::Whole, true, &[0., 2., 4.], 8.));
        assert_eq!(
            c,
            Controls {
                start: Some(0.),
                end: Some(2.)
            }
        );
        assert!(c.step(Boundary::Whole, true, &[0., 2., 4.], 8.));
        assert_eq!(
            c,
            Controls {
                start: Some(2.),
                end: Some(4.)
            }
        );
    }

    #[test]
    fn walking_moves_both_edges_between_adjacent_points() {
        let mut c = Controls {
            start: Some(2.),
            end: Some(4.),
        };
        assert!(c.step(Boundary::Whole, true, &[0., 2., 4., 6.], 8.));
        assert_eq!(c.region(8.), Some((4., 6.)));
        assert!(c.step(Boundary::Whole, false, &[0., 2., 4., 6.], 8.));
        assert_eq!(c.region(8.), Some((2., 4.)));
        assert!(c.step(Boundary::Whole, true, &[0., 2., 4., 6.], 8.));
        assert_eq!(c.region(8.), Some((4., 6.)));
        assert!(!c.step(Boundary::Whole, true, &[0., 2., 4., 6.], 8.));
    }

    #[test]
    fn extending_one_edge_preserves_the_other_and_rejects_crossing() {
        let mut c = Controls {
            start: Some(2.),
            end: Some(4.),
        };
        assert!(c.step(Boundary::End, true, &[2., 4., 6.], 8.));
        assert_eq!(c.region(8.), Some((2., 6.)));
        assert!(c.step(Boundary::Start, false, &[0., 2., 4., 6.], 8.));
        assert_eq!(c.region(8.), Some((0., 6.)));
        assert!(!c.step(Boundary::End, false, &[0., 2., 4., 6.], 8.));
        assert_eq!(c.region(8.), Some((0., 6.)));
    }
}

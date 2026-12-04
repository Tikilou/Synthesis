// SPDX-License-Identifier: AGPL-3.0-only

pub(crate) fn scaled_frame_us(frame_us: i64, speed_percent: u32) -> i64 {
    (frame_us.max(0) as f64 * (f64::from(speed_percent) / 100.)) as i64
}

pub const TAIL_SECONDS: f64 = 1.;
pub const REWIND_BEFORE_FIRST_NOTE: f64 = 2.;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaySpan {
    pub first_note: f64,
    pub last_bar: f64,
}

impl Default for PlaySpan {
    fn default() -> Self {
        Self {
            first_note: 0.,
            last_bar: 0.,
        }
    }
}

impl PlaySpan {
    /// `first_note` is the earliest note start (None without notes);
    /// `last_measure_end` the end of the last measure, if a grid exists.
    pub fn new(first_note: Option<f64>, last_measure_end: Option<f64>, duration: f64) -> Self {
        let duration = if duration.is_finite() {
            duration.max(0.)
        } else {
            0.
        };
        let first_note = first_note
            .filter(|t| t.is_finite())
            .map_or(0., |t| t.clamp(0., duration));
        let last_bar = last_measure_end
            .filter(|t| t.is_finite())
            .map_or(duration, |end| end.max(duration))
            .max(first_note);
        Self {
            first_note,
            last_bar,
        }
    }

    /// Time at which the song is finished (last bar + tail).
    pub fn end(self) -> f64 {
        self.last_bar + TAIL_SECONDS
    }

    /// Progress fraction shown by the play screen.
    pub fn progress(self, at: f64) -> f64 {
        if !at.is_finite() || at < self.first_note {
            return 0.;
        }
        let span = self.last_bar - self.first_note;
        if span <= 0. {
            return 1.;
        }
        ((at - self.first_note) / span).min(1.)
    }

    /// Inverse of progress for a position on the seek bar.
    pub fn time_at(self, fraction: f64) -> f64 {
        let fraction = if fraction.is_finite() {
            fraction.clamp(0., 1.)
        } else {
            0.
        };
        self.first_note + fraction * (self.last_bar - self.first_note)
    }

    pub fn bounded_seek(self, current: f64, target: f64) -> f64 {
        if !target.is_finite() {
            return current;
        }
        if target < current {
            let bound = self.first_note - REWIND_BEFORE_FIRST_NOTE;
            if current < bound {
                current
            } else {
                target.max(bound)
            }
        } else if target > current {
            if current > self.last_bar {
                current
            } else {
                target.min(self.last_bar)
            }
        } else {
            target
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_progress_and_bounds_follow_the_static_formulas() {
        let span = PlaySpan::new(Some(3.), Some(11.), 10.5);
        assert_eq!(span.first_note, 3.);
        assert_eq!(span.last_bar, 11.);
        assert_eq!(span.end(), 12.);
        assert_eq!(span.progress(0.), 0.);
        assert_eq!(span.progress(3.), 0.);
        assert_eq!(span.progress(7.), 0.5);
        assert_eq!(span.progress(11.5), 1.);
        assert_eq!(span.progress(f64::NAN), 0.);
        assert_eq!(span.time_at(0.5), 7.);
        assert_eq!(span.time_at(-1.), 3.);
        assert_eq!(span.time_at(2.), 11.);
        // Backward: stop at first note − 2 s; never move up from below it.
        assert_eq!(span.bounded_seek(5., 0.), 1.);
        assert_eq!(span.bounded_seek(5., 2.), 2.);
        assert_eq!(span.bounded_seek(-1.5, -3.), -1.5);
        assert_eq!(span.bounded_seek(1., -3.), 1.);
        // Forward: stop at the last bar; inside the tail it stays put.
        assert_eq!(span.bounded_seek(5., 20.), 11.);
        assert_eq!(span.bounded_seek(-1.5, 4.), 4.);
        assert_eq!(span.bounded_seek(11.5, 20.), 11.5);
        assert_eq!(span.bounded_seek(5., f64::NAN), 5.);
    }

    #[test]
    fn degenerate_songs_keep_a_valid_span() {
        let empty = PlaySpan::new(None, None, 0.);
        assert_eq!(
            (empty.first_note, empty.last_bar, empty.end()),
            (0., 0., 1.)
        );
        assert_eq!(empty.progress(0.), 1.);
        let smpte = PlaySpan::new(Some(0.5), None, 4.);
        assert_eq!(smpte.last_bar, 4.);
        let short_grid = PlaySpan::new(Some(0.), Some(2.), 3.);
        assert_eq!(short_grid.last_bar, 3., "the grid never shortens the song");
        let invalid = PlaySpan::new(Some(f64::NAN), Some(f64::INFINITY), f64::NAN);
        assert_eq!((invalid.first_note, invalid.last_bar), (0., 0.));
    }
}

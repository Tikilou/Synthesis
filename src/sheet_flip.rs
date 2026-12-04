// SPDX-License-Identifier: AGPL-3.0-only
pub const WIDTH: f64 = 128.;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flip {
    Outgoing { next: usize, split: f64 },
    Incoming { previous: usize, split: f64 },
}
impl Flip {
    pub fn split(self) -> f64 {
        match self {
            Self::Outgoing { split, .. } | Self::Incoming { split, .. } => split,
        }
    }
}
fn ease(t: f64, outgoing: bool) -> f64 {
    let t = t.clamp(0., 1.);
    let cubic = t * t * t;
    if outgoing {
        let u = t - 1.;
        (1. - t) * cubic + t * (u * u * u + 1.)
    } else {
        cubic
    }
}

/// Native outgoing phase wins, including when the system is very short.
/// Only use a remembered adjacent predecessor: the port permits direct
/// seeks, capture and reflow which need not have rendered an outgoing frame.
pub fn transition(
    current: usize,
    count: usize,
    time: f64,
    bounds: (f64, f64),
    viewport: f64,
    previous: Option<usize>,
    system_width: impl Fn(usize) -> f64,
) -> Option<Flip> {
    if !time.is_finite() || !viewport.is_finite() || viewport <= 0. || current >= count {
        return None;
    }
    let micros = |v: f64| (v * 1_000_000.).trunc();
    let (time, start, end) = (micros(time), micros(bounds.0), micros(bounds.1));
    let half = WIDTH / 2.;
    if current + 1 < count && time + 500_000. > end {
        let t = (time + 500_000. - end) / 1_000_000.;
        return Some(Flip::Outgoing {
            next: current + 1,
            split: (-half + system_width(current).trunc() * ease(t, true)).trunc(),
        });
    }
    if current > 0 && previous == Some(current - 1) && time < start + 500_000. {
        let left = system_width(current - 1).trunc() - half;
        let right = viewport.trunc() + half;
        return Some(Flip::Incoming {
            previous: current - 1,
            split: (left + (right - left) * ease((time - start) / 500_000., false)).trunc(),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_sheet_flip_interpolation_and_priority() {
        let flip = |row, t, prev| {
            transition(
                row,
                3,
                t,
                (row as f64 * 2., row as f64 * 2. + 2.),
                1024.,
                prev,
                |_| 960.,
            )
        };
        assert_eq!(flip(0, 1.5, None), None);
        assert_eq!(
            flip(0, 1.75, None),
            Some(Flip::Outgoing {
                next: 1,
                split: 86.
            })
        );
        assert_eq!(
            flip(0, 2., None),
            Some(Flip::Outgoing {
                next: 1,
                split: 416.
            })
        );
        assert_eq!(
            flip(1, 2., Some(0)),
            Some(Flip::Incoming {
                previous: 0,
                split: 896.
            })
        );
        assert_eq!(
            flip(1, 2.25, Some(0)),
            Some(Flip::Incoming {
                previous: 0,
                split: 920.
            })
        );
        assert_eq!(flip(1, 2.5, Some(0)), None);
        assert_eq!(flip(2, 4.1, Some(0)), None);
        assert_eq!(flip(2, 5.99, Some(1)), None);
        assert!(matches!(
            transition(1, 3, 2.1, (2., 2.2), 1024., Some(0), |_| 960.),
            Some(Flip::Outgoing { .. })
        ));
    }
}

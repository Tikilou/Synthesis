// SPDX-License-Identifier: AGPL-3.0-only
//! Keyboard geometry for per-device MIDI range editing.
//! Like the original KeyboardElement, black keys overlay white keys.
//! Synthesis uses the entire MIDI pitch domain, 0..=127.

#[derive(Clone, Copy, Debug)]
pub struct Keyboard {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl KeyRect {
    fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

pub fn is_black(pitch: u8) -> bool {
    matches!(pitch % 12, 1 | 3 | 6 | 8 | 10)
}

fn white_before(pitch: u8) -> u16 {
    const COUNT: [u16; 12] = [0, 1, 1, 2, 2, 3, 4, 4, 5, 5, 6, 6];
    u16::from(pitch / 12) * 7 + COUNT[usize::from(pitch % 12)]
}

// 75 white notes occupy 0..=127, ending with G9.
const WHITE_KEYS: f64 = 75.0;
const BLACK_WIDTH: f64 = 0.66;
const BLACK_HEIGHT: f64 = 0.63;
impl Keyboard {
    pub fn key_rect(&self, pitch: u8) -> KeyRect {
        let width = self.w / WHITE_KEYS;
        let white_index = f64::from(white_before(pitch));
        if is_black(pitch) {
            KeyRect {
                x: self.x + (white_index - 0.33) * width,
                y: self.y,
                w: width * BLACK_WIDTH,
                h: self.h * BLACK_HEIGHT,
            }
        } else {
            KeyRect {
                x: self.x + white_index * width,
                y: self.y,
                w: width,
                h: self.h,
            }
        }
    }

    pub fn hit(&self, x: f64, y: f64) -> Option<u8> {
        if !x.is_finite()
            || !y.is_finite()
            || !self.x.is_finite()
            || !self.y.is_finite()
            || !self.w.is_finite()
            || !self.h.is_finite()
            || self.w <= 0.
            || self.h <= 0.
            || x < self.x
            || x >= self.x + self.w
            || y < self.y
            || y >= self.y + self.h
        {
            return None;
        }
        // Topmost black keys must be hit-tested before whites.
        if y < self.y + self.h * BLACK_HEIGHT {
            for pitch in 0..=127 {
                if is_black(pitch) && self.key_rect(pitch).contains(x, y) {
                    return Some(pitch);
                }
            }
        }
        (0..=127)
            .filter(|&pitch| !is_black(pitch))
            .find(|&pitch| self.key_rect(pitch).contains(x, y))
    }

    /// Move whichever endpoint is nearest, keeping the other fixed.
    pub fn adjusted(&self, low: u8, high: u8, selected: u8) -> (u8, u8) {
        if selected <= low {
            return (selected, high);
        }
        if selected >= high {
            return (low, selected);
        }
        if selected - low <= high - selected {
            (selected, high)
        } else {
            (low, selected)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn keyboard() -> Keyboard {
        Keyboard {
            x: 320.,
            y: 555.,
            w: 640.,
            h: 76.,
        }
    }
    fn center(r: KeyRect) -> (f64, f64) {
        (r.x + r.w / 2., r.y + r.h / 2.)
    }
    #[test]
    fn white_and_black_keys_have_true_staggered_geometry() {
        let kb = keyboard();
        let c = kb.key_rect(60);
        let c_sharp = kb.key_rect(61);
        let d = kb.key_rect(62);
        assert!(c.x < c_sharp.x && c_sharp.x < d.x);
        assert!(c_sharp.h < c.h);
        assert!(c_sharp.w < c.w);
        assert_eq!(kb.hit(c.x + 1., kb.y + kb.h - 5.), Some(60));
        assert_eq!(kb.hit(c_sharp.x + c_sharp.w / 2., kb.y + 4.), Some(61));
        assert_eq!(kb.hit(d.x + d.w / 2., kb.y + kb.h - 5.), Some(62));
        assert_eq!(
            kb.hit(c_sharp.x + c_sharp.w / 2., kb.y + kb.h - 5.),
            Some(62)
        );
    }
    #[test]
    fn every_key_can_be_hit_and_endpoints_are_bounded() {
        let kb = keyboard();
        for pitch in 0..=127 {
            let r = kb.key_rect(pitch);
            let (x, y) = center(r);
            // White center near the bottom excludes black overlays.
            let y = if is_black(pitch) { y } else { kb.y + kb.h - 4. };
            assert_eq!(kb.hit(x, y), Some(pitch), "pitch {pitch}");
        }
        assert_eq!(kb.hit(320., 560.), Some(0));
        assert_eq!(kb.hit(960., 560.), None);
        assert_eq!(kb.hit(320., 635.), None);
        assert_eq!(kb.hit(f64::NAN, 560.), None);
        assert_eq!(kb.adjusted(0, 127, 48), (48, 127));
        assert_eq!(kb.adjusted(48, 127, 88), (48, 88));
        assert_eq!(kb.adjusted(48, 88, 70), (48, 70));
        assert_eq!(kb.adjusted(48, 88, 49), (49, 88));
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
use crate::midi::Note;

pub const NATIVE_MIN_STROKE_US: i64 = 350_000;

#[cfg(test)]
const WHITE_OFFSETS: [i32; 12] = [0, -1, -1, -2, -2, -2, -3, -3, -4, -4, -5, -5];
#[cfg(test)]
const BLACK_OFFSETS: [f64; 12] = [0., -1.75, 0., 2.25, 0., 0., -3.25, 0., 0.25, 0., 3.75, 0.];
const BLACK_MASK: u16 = 0x54a;

/// Compute the key midpoint from semitone and octave geometry.
/// Use the keyboard renderer white-key width and viewport base x.
#[cfg(test)]
pub fn native_key_center(pitch: u8, white_width: f32, base_x: f32) -> Option<f32> {
    if pitch > 127 || !white_width.is_finite() || white_width <= 0. || !base_x.is_finite() {
        return None;
    }
    let step = white_width / 22.5_f32;
    let gap = (step * 0.5).max(1.);
    let semitone = usize::from(pitch % 12);
    let black = ((BLACK_MASK >> semitone) & 1) != 0;
    let key_width = if black { step * 13. } else { white_width };
    let black_offset = if black {
        step * BLACK_OFFSETS[semitone] as f32 + ((gap * 0.5 + white_width) - key_width * 0.5)
    } else {
        0.
    };
    // Signed integer division truncates toward zero.
    let octave = (i32::from(pitch) - 12) / 12;
    let key_ordinal = i32::from(pitch % 12) - 5 + WHITE_OFFSETS[semitone] + octave * 7;
    Some(key_width * 0.5 + key_ordinal as f32 * (white_width + gap) + black_offset + base_x)
}

/// Normalized key coordinate within A0..C8. The editor may display
/// this separate reference axis without changing stored gestures.
#[cfg(test)]
pub fn native_piano_fraction(pitch: u8) -> Option<f64> {
    if !(21..=108).contains(&pitch) {
        return None;
    }
    let low = native_key_center(21, 22.5, 0.)?;
    let high = native_key_center(108, 22.5, 0.)?;
    let center = native_key_center(pitch, 22.5, 0.)?;
    Some(f64::from((center - low) / (high - low)))
}

pub fn native_black_key(pitch: u8) -> bool {
    ((BLACK_MASK >> (pitch % 12)) & 1) != 0
}

/// `x` has the same unit as the note center. The native assignment is
/// determined at the average of the note's start/end times, even if its end
/// lies outside the drawn segment. Endpoints may be drawn in either order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeStroke {
    pub start_us: i64,
    pub end_us: i64,
    pub start_x: f32,
    pub end_x: f32,
}

impl NativeStroke {
    pub fn valid(self) -> bool {
        self.start_x.is_finite()
            && self.end_x.is_finite()
            && self.start_us.abs_diff(self.end_us) >= NATIVE_MIN_STROKE_US as u64
    }

    /// Return None for a stroke that does not intersect the note.
    /// Return Some(true) when its ordinate is strictly smaller than the stroke;
    /// equality follows the false branch.
    pub fn classify(
        self,
        note_start_us: i64,
        note_end_us: i64,
        note_center_x: f32,
    ) -> Option<bool> {
        if !self.valid() || !note_center_x.is_finite() || note_start_us > note_end_us {
            return None;
        }
        let (t0, x0, t1, x1) = if self.start_us <= self.end_us {
            (self.start_us, self.start_x, self.end_us, self.end_x)
        } else {
            (self.end_us, self.end_x, self.start_us, self.start_x)
        };
        // Native test uses inclusive end/start intersection, not containment.
        if t0 > note_end_us || note_start_us > t1 {
            return None;
        }
        let fraction = (note_start_us as f64 * 0.5 + note_end_us as f64 * 0.5 - t0 as f64)
            / (t1 as f64 - t0 as f64);
        let stroke_x = f64::from(x0) + fraction * f64::from(x1 - x0);
        Some(f64::from(note_center_x) < stroke_x)
    }
}

pub fn preview_y(pitch: u8) -> f32 {
    (127. - f32::from(pitch)) / 127.
}

pub fn classify_preview_note(stroke: NativeStroke, note: &Note) -> Option<bool> {
    let start_us = (note.start * 1_000_000.).round() as i64;
    let end_us = (note.end * 1_000_000.).round() as i64;
    stroke.classify(start_us, end_us, preview_y(note.pitch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_key_geometry_replays_original_diatonic_and_black_key_tables() {
        let c4 = native_key_center(60, 22.5, 0.).unwrap();
        let d4 = native_key_center(62, 22.5, 0.).unwrap();
        let c_sharp4 = native_key_center(61, 22.5, 0.).unwrap();
        assert!((d4 - c4 - 23.5).abs() < 0.01);
        assert!(c4 < c_sharp4 && c_sharp4 < d4);
        let a0 = native_key_center(21, 22.5, 0.).unwrap();
        assert!((a0 - 11.25).abs() < 0.001);
        assert!((native_key_center(60, 22.5, 30.).unwrap() - c4 - 30.).abs() < 0.001);
        assert_eq!(native_key_center(60, f32::NAN, 0.), None);
        assert_eq!(native_key_center(60, -1., 0.), None);
    }

    #[test]
    fn original_keyboard_reference_axis_has_correct_black_pattern_and_endpoints() {
        assert_eq!(native_piano_fraction(21), Some(0.));
        assert_eq!(native_piano_fraction(108), Some(1.));
        assert_eq!(native_piano_fraction(20), None);
        assert_eq!(native_piano_fraction(109), None);
        for p in 22..=108 {
            assert!(native_piano_fraction(p).unwrap() > native_piano_fraction(p - 1).unwrap());
        }
        for step in 0..12 {
            assert_eq!(
                native_black_key(60 + step),
                [
                    false, true, false, true, false, false, true, false, true, false, true, false
                ][step as usize]
            );
        }
    }

    #[test]
    fn line_classification_replays_native_minimum_overlap_reverse_and_midpoint() {
        let forward = NativeStroke {
            start_us: 1_000_000,
            end_us: 1_400_000,
            start_x: 0.2,
            end_x: 0.8,
        };
        assert!(forward.valid());
        assert_eq!(forward.classify(1_200_000, 1_300_000, 0.5), Some(true));
        assert_eq!(forward.classify(1_200_000, 1_300_000, 0.7), Some(false));
        assert_eq!(forward.classify(1_500_000, 1_800_000, 0.5), None);
        assert!(forward.classify(1_400_000, 1_800_000, 0.5).is_some());
        assert_eq!(forward.classify(1_400_001, 1_800_000, 0.5), None);
        let backward = NativeStroke {
            start_us: forward.end_us,
            end_us: forward.start_us,
            start_x: forward.end_x,
            end_x: forward.start_x,
        };
        assert_eq!(
            backward.classify(1_200_000, 1_300_000, 0.5),
            forward.classify(1_200_000, 1_300_000, 0.5)
        );
        let short = NativeStroke {
            end_us: 1_349_999,
            ..forward
        };
        assert_eq!(short.classify(1_200_000, 1_300_000, 0.5), None);
        let border = NativeStroke {
            end_us: 1_350_000,
            ..forward
        };
        assert!(border.valid());
        assert_eq!(border.classify(1_200_000, 1_300_000, f32::NAN), None);
    }
}

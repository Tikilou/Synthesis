// SPDX-License-Identifier: AGPL-3.0-only

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pitch {
    pub letter: u8,
    pub octave: i16,
    pub alteration: i8,
}
impl Pitch {
    pub fn steps_from(self, letter: u8, octave: i16) -> i16 {
        (self.octave - octave) * 7 + i16::from(self.letter) - i16::from(letter)
    }
}

// Each row: (minor, major), fifths -7 through +7, C through B.
const TABLES: [([u8; 12], [u8; 12]); 15] = [
    (
        [1, 3, 6, 8, 10, 13, 15, 18, 20, 22, 25, 27],
        [0, 3, 5, 8, 10, 13, 15, 17, 20, 22, 25, 27],
    ),
    (
        [1, 3, 6, 8, 10, 13, 15, 18, 20, 23, 25, 27],
        [1, 3, 5, 8, 10, 13, 15, 17, 20, 22, 25, 27],
    ),
    (
        [1, 3, 6, 8, 11, 13, 15, 18, 20, 23, 25, 27],
        [1, 3, 5, 8, 10, 13, 15, 18, 20, 22, 25, 27],
    ),
    (
        [1, 3, 6, 8, 11, 13, 15, 18, 20, 23, 25, 28],
        [1, 3, 6, 8, 10, 13, 15, 18, 20, 22, 25, 27],
    ),
    (
        [1, 3, 6, 8, 11, 13, 16, 18, 20, 23, 25, 28],
        [1, 3, 6, 8, 10, 13, 15, 18, 20, 23, 25, 27],
    ),
    (
        [1, 4, 6, 8, 11, 13, 16, 18, 20, 23, 25, 28],
        [1, 3, 6, 8, 11, 13, 15, 18, 20, 23, 25, 27],
    ),
    (
        [1, 4, 6, 8, 11, 13, 16, 18, 21, 23, 25, 28],
        [1, 3, 6, 8, 11, 13, 15, 18, 20, 23, 25, 28],
    ),
    (
        [1, 4, 6, 9, 11, 13, 16, 18, 21, 23, 25, 28],
        [1, 3, 6, 8, 11, 13, 16, 18, 20, 23, 25, 28],
    ),
    (
        [1, 4, 6, 9, 11, 13, 16, 18, 21, 23, 26, 28],
        [1, 4, 6, 8, 11, 13, 16, 18, 20, 23, 25, 28],
    ),
    (
        [1, 4, 6, 9, 11, 14, 16, 18, 21, 23, 26, 28],
        [1, 4, 6, 8, 11, 13, 16, 18, 21, 23, 25, 28],
    ),
    (
        [2, 4, 6, 9, 11, 14, 16, 18, 21, 23, 26, 28],
        [1, 4, 6, 9, 11, 13, 16, 18, 21, 23, 25, 28],
    ),
    (
        [2, 4, 6, 9, 11, 14, 16, 19, 21, 23, 26, 28],
        [1, 4, 6, 9, 11, 13, 16, 18, 21, 23, 26, 28],
    ),
    (
        [2, 4, 7, 9, 11, 14, 16, 19, 21, 23, 26, 28],
        [1, 4, 6, 9, 11, 14, 16, 18, 21, 23, 26, 28],
    ),
    (
        [2, 4, 7, 9, 11, 14, 16, 19, 21, 24, 26, 28],
        [2, 4, 6, 9, 11, 14, 16, 18, 21, 23, 26, 28],
    ),
    (
        [2, 4, 7, 9, 12, 14, 16, 19, 21, 24, 26, 28],
        [2, 4, 6, 9, 11, 14, 16, 19, 21, 23, 26, 28],
    ),
];
const NAMES: [(u8, i8); 29] = [
    (1, -2),
    (0, 0),
    (6, 1),
    (1, -1),
    (0, 1),
    (2, -2),
    (1, 0),
    (0, 2),
    (2, -1),
    (1, 1),
    (3, -1),
    (2, 0),
    (1, 2),
    (3, 0),
    (2, 1),
    (4, -1),
    (3, 1),
    (5, -2),
    (4, 0),
    (3, 2),
    (5, -1),
    (4, 1),
    (6, -2),
    (5, 0),
    (4, 2),
    (6, -1),
    (5, 1),
    (0, -1),
    (6, 0),
];

pub fn pitch(pitch: u8, key: Option<(i8, bool)>) -> Pitch {
    let (fifths, minor) = key.unwrap_or((0, false));
    let fifths = if (-7..=7).contains(&fifths) {
        fifths
    } else {
        0
    };
    let pair = &TABLES[(fifths + 7) as usize];
    let name = if minor { pair.0 } else { pair.1 }[(pitch % 12) as usize];
    let (letter, alteration) = NAMES[name as usize];
    let nominal = [0_i16, 2, 4, 5, 7, 9, 11][letter as usize] + i16::from(alteration);
    let octave = (i16::from(pitch) - nominal).div_euclid(12) - 1;
    Pitch {
        letter,
        octave,
        alteration,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_spellings_preserve_sounding_pitch_and_native_staff_step() {
        let reference = [0_i16, -1, -1, -2, -2, -2, -3, -3, -4, -4, -5, -5];
        for key in -7..=7 {
            for minor in [false, true] {
                for note in 0..=127_u8 {
                    let s = pitch(note, Some((key, minor)));
                    assert_eq!(
                        (s.octave + 1) * 12
                            + [0_i16, 2, 4, 5, 7, 9, 11][s.letter as usize]
                            + i16::from(s.alteration),
                        i16::from(note)
                    );
                    if (21..=108).contains(&note) {
                        let base = pitch(note, Some((4, false)));
                        let a = b"CDEFGAB"[base.letter as usize];
                        let b = b"CDEFGAB"[s.letter as usize];
                        let correction = match (a, b) {
                            (b'A', b'G') => -1,
                            (b'G', b'A') => 1,
                            _ => i16::from(b) - i16::from(a),
                        };
                        let expected = i16::from(note % 12)
                            + i16::from((note - 12) / 12) * 7
                            + reference[(note % 12) as usize]
                            - 28
                            + correction;
                        assert_eq!(s.steps_from(0, 4), expected, "{note} {key} {minor}");
                    }
                }
            }
        }
        assert_eq!(
            pitch(61, Some((0, false))),
            Pitch {
                letter: 1,
                octave: 4,
                alteration: -1
            }
        );
        assert_eq!(
            pitch(61, Some((0, true))),
            Pitch {
                letter: 0,
                octave: 4,
                alteration: 1
            }
        );
        assert_eq!(
            pitch(60, Some((7, false))),
            Pitch {
                letter: 6,
                octave: 3,
                alteration: 1
            }
        );
    }
}

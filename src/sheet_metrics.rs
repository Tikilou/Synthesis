// SPDX-License-Identifier: AGPL-3.0-only

pub const EM: u32 = 1000;
pub const INTER_GLYPH: u32 = EM / 4;
pub const LOGICAL_EM: f64 = 32.0;

// Metrics of the bundled libre Bravura font in milli-em, obtained with FreeType.
const ADVANCES: [(u32, u32); 46] = [
    (0xe050, 671),
    (0xe062, 684),
    (0xe05c, 699),
    (0xe053, 671),
    (0xe065, 684),
    (0xe052, 664),
    (0xe064, 684),
    (0xe054, 671),
    (0xe066, 684),
    (0xe051, 671),
    (0xe063, 684),
    (0xe07a, 440),
    (0xe07c, 462),
    (0xe07b, 506),
    (0xe000, 70),
    (0xe0a2, 422),
    (0xe0a3, 295),
    (0xe0a4, 295),
    (0xe1e7, 100),
    (0xe4a3, 84),
    (0xe240, 264),
    (0xe242, 279),
    (0xe241, 306),
    (0xe243, 292),
    (0xe264, 413),
    (0xe260, 226),
    (0xe261, 168),
    (0xe262, 249),
    (0xe263, 250),
    (0xe4e3, 283),
    (0xe4e4, 283),
    (0xe4e5, 270),
    (0xe4e6, 250),
    (0xe4e7, 320),
    (0xe08a, 424),
    (0xe08b, 417),
    (0xe080, 470),
    (0xe081, 334),
    (0xe082, 446),
    (0xe083, 421),
    (0xe084, 470),
    (0xe085, 403),
    (0xe086, 434),
    (0xe087, 441),
    (0xe088, 436),
    (0xe089, 434),
];

const VERTICAL: [(i32, i32); 46] = [
    (-658, 1098),
    (-635, 262),
    (-506, 506),
    (-658, 1320),
    (-635, 495),
    (-878, 1098),
    (-744, 262),
    (-658, 1319),
    (-635, 496),
    (-881, 1098),
    (-742, 262),
    (-455, 707),
    (-414, 170),
    (-332, 332),
    (-3, 1003),
    (-125, 125),
    (-125, 125),
    (-125, 125),
    (-50, 50),
    (-84, 0),
    (-810, 9),
    (-813, 2),
    (-14, 808),
    (-9, 813),
    (-175, 437),
    (-175, 439),
    (-335, 341),
    (-348, 350),
    (-125, 127),
    (-135, 9),
    (-2, 142),
    (-375, 373),
    (-251, 174),
    (-500, 179),
    (-249, 251),
    (-359, 361),
    (-250, 251),
    (-250, 251),
    (-257, 254),
    (-251, 249),
    (-250, 251),
    (-251, 246),
    (-249, 251),
    (-250, 249),
    (-259, 259),
    (-249, 251),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphExtent {
    pub left: i32,
    pub right: i32,
    pub bottom: i32,
    pub top: i32,
}
impl GlyphExtent {
    pub fn at(glyph: char, x: i32, y: i32) -> Option<Self> {
        let i = ADVANCES
            .iter()
            .position(|&(code, _)| code == glyph as u32)?;
        let (lo, hi) = VERTICAL[i];
        Some(Self {
            left: x,
            right: x.checked_add(ADVANCES[i].1 as i32)?,
            bottom: y.checked_add(lo)?,
            top: y.checked_add(hi)?,
        })
    }
    /// Compound::extents: union, not the sum of constituent advances.
    pub fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            right: self.right.max(other.right),
            bottom: self.bottom.min(other.bottom),
            top: self.top.max(other.top),
        }
    }
}

pub fn advance(glyph: char) -> Option<u32> {
    ADVANCES
        .iter()
        .find(|(code, _)| *code == glyph as u32)
        .map(|(_, width)| *width)
}

pub fn logical(milli_em: u32) -> f64 {
    f64::from(milli_em) * LOGICAL_EM / f64::from(EM)
}

pub fn raster_units(numerator: i32, denominator: i32, raster_em: i32) -> Option<i32> {
    if denominator <= 0 || raster_em <= 0 {
        return None;
    }
    i32::try_from(i64::from(numerator) * i64::from(raster_em) / i64::from(denominator)).ok()
}

pub fn system_margin() -> f64 {
    f64::from(raster_units(3, 4, LOGICAL_EM as i32).expect("constant ratio"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compound_extents_use_signed_origins_and_native_bounds() {
        let head = GlyphExtent::at('\u{e0a4}', -148, 500).unwrap();
        let flat = GlyphExtent::at('\u{e260}', -475, 500).unwrap();
        assert_eq!(
            head.union(flat),
            GlyphExtent {
                left: -475,
                right: 147,
                bottom: 325,
                top: 939
            }
        );
        assert_eq!(head.union(flat), flat.union(head));
        assert!(GlyphExtent::at('?', 0, 0).is_none());
        assert!(GlyphExtent::at('\u{e0a4}', i32::MAX, 0).is_none());
    }
    #[test]
    fn native_conversion_truncates_and_checks_range() {
        assert_eq!(raster_units(671, 1000, 32), Some(21));
        assert_eq!(raster_units(-671, 1000, 32), Some(-21));
        assert_eq!(raster_units(1, 0, 32), None);
        assert_eq!(raster_units(i32::MAX, 1, 2), None);
        assert_eq!(system_margin(), 24.0);
        assert_eq!(logical(295), 9.44);
    }
}

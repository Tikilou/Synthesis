// SPDX-License-Identifier: AGPL-3.0-only
//! Compound MIDI division geometry in half milli-em (1/2000) units.
//! Shared stems and degree shifts use exact half-advance geometry;
//! accidentals retain independent origins.
use crate::sheet_metrics::{GlyphExtent, LOGICAL_EM, advance};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub struct Head {
    pub staff: u32,
    pub steps: i16,
    pub collision_steps: i16,
    pub symbol: char,
    pub category: u8, // 0 half, 1 quarter, 2 eighth, 3 sixteenth, 4 whole
    pub dotted: bool,
    pub staccato: bool,
    pub accidental: Option<char>,
}
impl Head {
    fn width(self) -> i32 {
        2 * advance(self.symbol).expect("known note head") as i32
    }
    pub fn y(self) -> i32 {
        i32::from(self.steps) * 250
    }
    fn has_stem(self) -> bool {
        self.category < 4
    }
    fn flags(self) -> u8 {
        self.category.saturating_sub(1).min(2)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PlacedHead {
    pub head: Head,
    pub x: i32,
    pub up: bool,
    pub accidental_x: Option<i32>,
    /// Native raster index, including the six derived head masks.
    pub variant: crate::sheet_head::Variant,
}
#[derive(Clone, Copy, Debug)]
pub struct Stem {
    pub staff: u32,
    pub x: i32,
    pub low: i32,
    pub high: i32,
    pub up: bool,
    pub flags: u8,
    pub beamed: bool,
    /// Index within Chord.heads of the extreme retaining its category.
    pub representative: usize,
    /// Group connection origin before collision shifts.
    pub native_origin: i32,
    /// Representative attachment after shifts.
    pub beam_origin: i32,
    /// Flag origin is the pre-collision shaft geometry, not a bitmap edge.
    pub flag_x: i32,
}
impl Stem {
    pub fn tip(self) -> i32 {
        if self.up { self.high } else { self.low }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Ledger {
    pub staff: u32,
    pub y: i32,
    pub left: i32,
    pub right: i32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub right: i32,
    pub low: i32,
    pub high: i32,
}
impl Bounds {
    fn glyph(glyph: char, x: i32, y: i32) -> Self {
        let e = GlyphExtent::at(glyph, 0, 0).expect("known glyph");
        Self {
            left: x + 2 * e.left,
            right: x + 2 * e.right,
            low: y + 2 * e.bottom,
            high: y + 2 * e.top,
        }
    }
    fn union(self, b: Self) -> Self {
        Self {
            left: self.left.min(b.left),
            right: self.right.max(b.right),
            low: self.low.min(b.low),
            high: self.high.max(b.high),
        }
    }
}
#[derive(Debug)]
pub struct Chord {
    pub first: usize,
    pub tick: u64,
    pub heads: Vec<PlacedHead>,
    pub stems: Vec<Stem>,
    pub ledgers: Vec<Ledger>,
    pub bounds: Bounds,
}
impl Chord {
    pub(crate) fn refresh_bounds(&mut self) {
        let mut bounds = Bounds {
            left: 0,
            right: 0,
            low: 0,
            high: 0,
        };
        let mut add = |b| {
            bounds = bounds.union(b);
        };
        for &h in &self.heads {
            add(Bounds::glyph(h.head.symbol, h.x, h.head.y()));
            if let (Some(symbol), Some(x)) = (h.head.accidental, h.accidental_x) {
                add(Bounds::glyph(symbol, x, h.head.y()));
            }
            if h.head.dotted {
                add(Bounds::glyph(
                    '\u{e1e7}',
                    h.x + h.head.width() + 200,
                    h.head.y(),
                ));
            }
            if h.head.staccato {
                let (x, y) = staccato_position(h);
                add(Bounds::glyph('\u{e4a3}', x, y));
            }
        }
        for stem in &self.stems {
            add(Bounds {
                left: 0,
                right: 0,
                low: stem.low,
                high: stem.high,
            });
            if stem.flags > 0 && !stem.beamed {
                add(Bounds::glyph(
                    flag_symbol(stem.flags, stem.up),
                    stem.flag_x,
                    stem.tip(),
                ));
            }
        }
        for l in &self.ledgers {
            add(Bounds {
                left: l.left,
                right: l.right,
                low: l.y - 40,
                high: l.y + 40,
            });
        }
        self.bounds = bounds;
    }
    pub fn end(&self) -> usize {
        self.first + self.heads.len()
    }
    pub fn width(&self) -> u32 {
        ((self.bounds.right - self.bounds.left + 1) / 2) as u32
    }
    pub fn bytes(&self) -> usize {
        self.heads.capacity() * std::mem::size_of::<PlacedHead>()
            + self.stems.capacity() * std::mem::size_of::<Stem>()
            + self.ledgers.capacity() * std::mem::size_of::<Ledger>()
    }
}
pub fn logical(v: i32) -> f64 {
    f64::from(v) * LOGICAL_EM / 2000.
}
pub fn head_width(h: Head) -> i32 {
    h.width()
}
pub fn flag_symbol(flags: u8, up: bool) -> char {
    char::from_u32(0xe240 + 2 * u32::from(flags.saturating_sub(1)) + u32::from(!up)).expect("flag")
}

pub fn prepare(first: usize, tick: u64, heads: Vec<Head>) -> Chord {
    debug_assert!(!heads.is_empty());
    let mut heads: Vec<_> = heads
        .into_iter()
        .map(|head| PlacedHead {
            up: head.has_stem() && head.steps <= 4,
            head,
            x: 0,
            accidental_x: None,
            variant: crate::sheet_head::Variant::for_head(
                head.symbol,
                head.has_stem(),
                head.steps <= 4,
            ),
        })
        .collect();
    let mut staffs = BTreeMap::<u32, Vec<usize>>::new();
    for (i, h) in heads.iter().enumerate() {
        staffs.entry(h.head.staff).or_default().push(i);
    }
    let mut stems = Vec::new();
    let mut ledgers = Vec::new();
    for (&staff, ids) in &staffs {
        // In a staff containing both directions, shift the
        // upward notes by half their head advance before grouping.
        let up = ids.iter().any(|&i| heads[i].head.has_stem() && heads[i].up);
        let down = ids
            .iter()
            .any(|&i| heads[i].head.has_stem() && !heads[i].up);
        if up && down {
            for &i in ids {
                let h = &mut heads[i];
                if h.head.has_stem() && h.up {
                    h.x = h.head.width() / 2;
                }
            }
        }
        // Common stem by staff and rhythmic category, not
        // MIDI channel or dotted flag. A down stem can change to up.
        for category in 0..4 {
            let group: Vec<_> = ids
                .iter()
                .copied()
                .filter(|&i| heads[i].head.category == category)
                .collect();
            if group.is_empty() {
                continue;
            }
            let any_up = group.iter().any(|&i| heads[i].up);
            let any_down = group.iter().any(|&i| !heads[i].up);
            if any_up && any_down {
                for &i in &group {
                    heads[i].up = true;
                    heads[i].x = 0;
                    heads[i].variant =
                        crate::sheet_head::Variant::for_head(heads[i].head.symbol, true, true);
                }
            }
            let up = heads[group[0]].up;
            let representative = if up {
                *group.iter().max_by_key(|&&i| heads[i].head.steps).unwrap()
            } else {
                *group.iter().min_by_key(|&&i| heads[i].head.steps).unwrap()
            };
            let last = heads[representative];
            let min = group.iter().map(|&i| heads[i].head.y()).min().unwrap();
            let max = group.iter().map(|&i| heads[i].head.y()).max().unwrap();
            // The native object's x is the unshifted head origin; the
            // Cairo stem is drawn at the matching attachment edge.
            let x = last.x + if last.up { last.head.width() - 60 } else { 0 };
            let (low, high) = if last.up {
                (min, max + 1500)
            } else {
                (min - 1750, max)
            };
            let stem = Stem {
                staff,
                x,
                low,
                high,
                up: last.up,
                flags: last.head.flags(),
                beamed: false,
                representative,
                native_origin: last.x,
                beam_origin: 0,
                flag_x: x,
            };
            stems.push(stem);
        }
        // Stable multimap order by diatonic degree, shift
        // every second member of a consecutive run. Unisons break it.
        let mut sorted = ids.clone();
        sorted.sort_by_key(|&i| heads[i].head.collision_steps);
        let mut previous = None;
        let mut shifted = false;
        for i in sorted {
            let h = &mut heads[i];
            if previous.is_some_and(|p| p + 1 == h.head.collision_steps) {
                if !shifted {
                    let sign = if h.head.has_stem() && !h.up { -1 } else { 1 };
                    h.x += sign * (h.head.width() - 60);
                    h.variant = h.variant.shifted();
                }
                shifted = !shifted;
            } else {
                shifted = false;
            }
            previous = Some(h.head.collision_steps);
        }
        // Use the representative's actual side after remapping a
        // shifted head. Use the equivalent visible edge for the Cairo shaft.
        for stem in stems.iter_mut().filter(|s| s.staff == staff) {
            let h = heads[stem.representative];
            stem.x = h
                .variant
                .visible_edge(h.x, h.head.width())
                .expect("stemmed head");
            stem.beam_origin = h.variant.attachment_origin(h.x, h.head.width(), h.up);
        }
        for &i in ids {
            let h = &mut heads[i];
            if let Some(symbol) = h.head.accidental {
                let x = -(2 * advance(symbol).expect("known accidental") as i32 + 200);
                h.accidental_x = Some(x);
            }
        }
    }
    // Horizontal union over *both* staves,
    // initialized at zero, plus 1/10 em on each side of every head.
    // Staff-specific vertical extrema only decide which lines exist.
    let left = heads.iter().map(|h| h.x - 200).min().unwrap().min(0);
    let right = heads
        .iter()
        .map(|h| h.x + h.head.width() + 200)
        .max()
        .unwrap()
        .max(0);
    for (&staff, ids) in &staffs {
        let low = ids.iter().map(|&i| heads[i].head.y()).min().unwrap();
        let high = ids.iter().map(|&i| heads[i].head.y()).max().unwrap();
        let mut ledger = |y| {
            ledgers.push(Ledger {
                staff,
                y,
                left,
                right,
            });
        };
        let mut y = 2500;
        while y <= high {
            ledger(y);
            y += 500;
        }
        let mut y = -500;
        while y >= low {
            ledger(y);
            y -= 500;
        }
    }
    let mut chord = Chord {
        first,
        tick,
        heads,
        stems,
        ledgers,
        bounds: Bounds {
            left: 0,
            right: 0,
            low: 0,
            high: 0,
        },
    };
    chord.refresh_bounds();
    chord
}

pub fn staccato_position(h: PlacedHead) -> (i32, i32) {
    (
        h.x + (h.head.width() - 2 * advance('\u{e4a3}').unwrap() as i32) / 2,
        h.head.y()
            + if h.up || !h.head.has_stem() {
                -500
            } else {
                500
            },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn head(steps: i16, category: u8) -> Head {
        Head {
            staff: 1,
            steps,
            collision_steps: steps,
            symbol: if category == 4 {
                '\u{e0a2}'
            } else if category == 0 {
                '\u{e0a3}'
            } else {
                '\u{e0a4}'
            },
            category,
            dotted: false,
            staccato: false,
            accidental: None,
        }
    }

    #[test]
    fn consecutive_degrees_alternate_in_both_directions_and_unison_resets() {
        for (steps, expected) in [
            ([0, 1, 2, 3], [0, 530, 0, 530]),
            ([5, 6, 7, 8], [0, -530, 0, -530]),
            ([0, 0, 1, 2], [0, 0, 530, 0]),
        ] {
            let c = prepare(0, 0, steps.map(|s| head(s, 1)).to_vec());
            assert_eq!(c.heads.iter().map(|h| h.x).collect::<Vec<_>>(), expected);
            assert_eq!(c.stems.len(), 1);
        }
    }
    #[test]
    fn native_categories_and_mixed_directions_share_or_separate_stems() {
        let c = prepare(0, 0, vec![head(2, 1), head(6, 1), head(7, 2)]);
        assert_eq!(c.stems.len(), 2);
        assert!(c.heads[0].up && c.heads[1].up && !c.heads[2].up);
        assert_eq!(c.stems[0].low, 500);
        assert_eq!(c.stems[0].high, 3000);
        assert_eq!(c.stems[1].low, 0);
        assert_eq!(c.stems[1].flags, 1);
        let c = prepare(0, 0, vec![head(2, 1), head(6, 2)]);
        assert_eq!(c.heads[0].x, 295);
        assert_eq!(c.heads[1].x, 0);
        assert!(c.stems[0].up);
        assert!(!c.stems[1].up);
    }
    #[test]
    fn native_staccato_center_and_quarter_em_offset() {
        for (steps, category, dy) in [(2, 1, -500), (8, 1, 500), (8, 4, -500)] {
            let mut h = head(steps, category);
            h.staccato = true;
            let c = prepare(0, 0, vec![h]);
            let h = c.heads[0];
            let (x, y) = staccato_position(h);
            assert_eq!(
                2 * x + 2 * advance('\u{e4a3}').unwrap() as i32,
                2 * h.x + h.head.width()
            );
            assert_eq!(y, h.head.y() + dy);
        }
    }
    #[test]
    fn accidental_columns_ledger_lines_and_compound_extent() {
        let mut a = head(-4, 0);
        a.accidental = Some('\u{e260}');
        a.dotted = true;
        let mut b = head(-3, 0);
        b.accidental = Some('\u{e262}');
        b.staccato = true;
        let mut c = head(14, 4);
        c.staff = 2;
        let chord = prepare(10, 480, vec![a, b, c]);
        assert_eq!(chord.end(), 13);
        assert_ne!(chord.heads[0].accidental_x, chord.heads[1].accidental_x);
        assert!(chord.bounds.left < 0 && chord.bounds.right > 590);
        assert_eq!(
            chord
                .ledgers
                .iter()
                .map(|l| (l.staff, l.y))
                .collect::<Vec<_>>(),
            [(1, -500), (1, -1000), (2, 2500), (2, 3000), (2, 3500)]
        );
        assert_eq!(chord.stems.len(), 1);
        assert!(chord.bounds.low <= -1000 && chord.bounds.high >= 3500);
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
use crate::sheet_metrics::{advance, logical};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clef {
    Treble,
    Bass,
}
impl Clef {
    pub fn symbol(self) -> char {
        match self {
            Self::Treble => '\u{e050}',
            Self::Bass => '\u{e062}',
        }
    }
    pub fn steps(self) -> i16 {
        match self {
            Self::Treble => 2,
            Self::Bass => 6,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Symbols {
    pub clefs: [Option<Clef>; 2],
    pub fifths: i8,
    pub previous_fifths: i8,
    pub key_changed: bool,
    pub meter: (u8, u16),
    pub meter_changed: bool,
    pub terminal: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub symbols: Symbols,
    pub clef: bool,
    pub key: bool,
    pub meter: bool,
}
impl Symbols {
    pub fn header(self, first: bool) -> Header {
        Header {
            symbols: self,
            clef: first,
            key: first || self.key_changed,
            meter: self.meter_changed,
        }
    }
}
fn width(glyph: char) -> u32 {
    advance(glyph).expect("native header glyph")
}
fn digit(n: u16) -> char {
    char::from_u32(0xe080 + u32::from(n)).expect("decimal digit")
}
fn digits_width(mut n: u16) -> u32 {
    let mut sum = 0;
    loop {
        sum += width(digit(n % 10));
        n /= 10;
        if n == 0 {
            return sum;
        }
    }
}
impl Header {
    pub fn clef_width(self) -> u32 {
        if !self.clef {
            return 0;
        }
        self.symbols
            .clefs
            .into_iter()
            .flatten()
            .map(|c| width(c.symbol()))
            .max()
            .unwrap_or(0)
            + 500
    }
    pub fn key_pattern(self) -> (char, i8) {
        let current = self.symbols.fifths;
        if current == 0 && self.symbols.previous_fifths != 0 && self.symbols.key_changed {
            ('\u{e261}', self.symbols.previous_fifths)
        } else if current > 0 {
            ('\u{e262}', current)
        } else {
            ('\u{e260}', current)
        }
    }
    pub fn key_width(self) -> u32 {
        if !self.key {
            return 0;
        }
        let (glyph, count) = self.key_pattern();
        if count == 0 {
            return 0;
        }
        u32::from(count.unsigned_abs()) * (width(glyph) + 50)
            + 250
            + if self.clef { 0 } else { 250 }
    }
    pub fn meter_glyph_width(self) -> u32 {
        match self.symbols.meter {
            (4, 4) => width('\u{e08a}'),
            (2, 2) => width('\u{e08b}'),
            (n, d) => digits_width(u16::from(n)).max(digits_width(d)),
        }
    }
    pub fn meter_width(self) -> u32 {
        if !self.meter {
            return 0;
        }
        self.meter_glyph_width()
            + 250
            + if self.clef_width() + self.key_width() == 0 {
                250
            } else {
                0
            }
    }
    pub fn leading(self) -> f64 {
        logical(self.clef_width() + self.key_width() + self.meter_width())
    }
    pub fn trailing(self) -> f64 {
        if self.symbols.terminal {
            logical(1000)
        } else {
            0.
        }
    }
    pub fn width(self) -> f64 {
        self.leading() + self.trailing()
    }
    pub fn key_steps(self, clef: Clef) -> impl Iterator<Item = i16> {
        const SHARPS: [i16; 7] = [10, 7, 11, 8, 5, 9, 6];
        const FLATS: [i16; 7] = [6, 9, 5, 8, 4, 7, 3];
        let (_, count) = self.key_pattern();
        let table = if count > 0 { SHARPS } else { FLATS };
        let (offset, base) = match clef {
            Clef::Treble => (0, -1),
            Clef::Bass => (-14, 5),
        };
        table
            .into_iter()
            .take(usize::from(count.unsigned_abs().min(7)))
            .map(move |s| s + offset + 2 * base)
    }
}
pub(crate) fn bars(
    width: f64,
    key_change: bool,
    first: bool,
    right_edge: bool,
    terminal: bool,
    raster: Option<crate::notation::RasterProjection>,
) -> impl Iterator<Item = (f64, f64)> {
    let thin = logical(40);
    let thick = logical(125);
    let project = |x, system_relative| raster.map_or(x, |r| r.bar_offset(x, system_relative));
    [
        Some((0., thin)),
        (key_change && !first).then_some((project(logical(140), false), thin)),
        if terminal {
            Some((project(width - thick - logical(100) - thin, true), thin))
        } else if right_edge {
            Some((project(width, true) - thin, thin))
        } else {
            None
        },
        terminal.then_some((project(width, true) - thick, thick)),
    ]
    .into_iter()
    .flatten()
}
pub fn whole_rest_center(left: f64, right: f64) -> f64 {
    (left + right) * 0.5 - logical(250)
}
pub fn meter_digits(n: u16) -> impl Iterator<Item = char> {
    n.to_string()
        .chars()
        .map(|c| digit(c.to_digit(10).expect("digit") as u16))
        .collect::<Vec<_>>()
        .into_iter()
}
pub fn digits_logical_width(n: u16) -> f64 {
    logical(digits_width(n))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn symbols() -> Symbols {
        Symbols {
            clefs: [Some(Clef::Treble), Some(Clef::Bass)],
            fifths: 3,
            previous_fifths: 0,
            key_changed: true,
            meter: (12, 8),
            meter_changed: true,
            terminal: false,
        }
    }
    #[test]
    fn widths_and_native_signature_tables() {
        let s = symbols();
        let h = s.header(true);
        assert_eq!(h.clef_width(), 1184);
        assert_eq!(h.key_width(), 1147);
        assert_eq!(h.meter_width(), 1030);
        assert_eq!(h.key_steps(Clef::Treble).collect::<Vec<_>>(), [8, 5, 9]);
        assert_eq!(h.key_steps(Clef::Bass).collect::<Vec<_>>(), [6, 3, 7]);
        let inner = s.header(false);
        assert_eq!(inner.clef_width(), 0);
        assert_eq!(inner.key_width(), 1397);
        assert_eq!(inner.meter_width(), 1030);
        let natural = Symbols {
            fifths: 0,
            previous_fifths: -3,
            ..s
        }
        .header(false);
        assert_eq!(natural.key_pattern(), ('\u{e261}', -3));
        assert_eq!(
            natural.key_steps(Clef::Treble).collect::<Vec<_>>(),
            [4, 7, 3]
        );
        assert_eq!(natural.key_width(), 1154);
        let empty = Symbols {
            fifths: 0,
            key_changed: false,
            meter: (4, 4),
            terminal: true,
            ..s
        }
        .header(false);
        assert_eq!(empty.meter_width(), 924);
        assert_eq!(empty.trailing(), 32.);
        let no_changes = Symbols {
            meter_changed: false,
            key_changed: false,
            terminal: false,
            ..s
        }
        .header(false);
        assert_eq!(no_changes.width(), 0.);
    }
    #[test]
    fn barlines_and_whole_rest_follow_native_rational_geometry() {
        let inner = bars(100., true, false, false, false, None).collect::<Vec<_>>();
        assert_eq!(inner, [(0., 1.28), (4.48, 1.28)]);
        assert_eq!(bars(100., true, true, false, false, None).count(), 1);
        assert_eq!(
            bars(100., false, false, true, false, None).last(),
            Some((98.72, 1.28))
        );
        let terminal = bars(100., false, false, true, true, None).collect::<Vec<_>>();
        assert_eq!(terminal.len(), 3);
        assert!((terminal[2].0 - (terminal[1].0 + terminal[1].1) - 3.2).abs() < 1e-10);
        assert_eq!(terminal[2], (96., 4.));
        assert_eq!(whole_rest_center(60., 140.), 92.);
    }
}

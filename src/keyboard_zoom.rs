// SPDX-License-Identifier: AGPL-3.0-only
#[cfg(test)]
use std::fs;
use std::path::{Path, PathBuf};

/// First piano key, A0.
pub const LOWEST: u8 = 21;
/// Last piano key, C8.
pub const HIGHEST: u8 = 108;
/// Full range of an 88-key piano.
pub const KEYS_88: u8 = HIGHEST - LOWEST + 1;

const TAG: &str = "OSZOOM1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    All88,
    Song,
    MyNotes,
    MyKeys,
    Keys18,
    Keys25,
    Custom,
}

impl Mode {
    pub const ALL: [Self; 7] = [
        Self::All88,
        Self::Song,
        Self::MyNotes,
        Self::MyKeys,
        Self::Keys18,
        Self::Keys25,
        Self::Custom,
    ];

    /// Zoom mode enumeration value.
    pub fn value(self) -> u8 {
        match self {
            Self::All88 => 0,
            Self::Song => 1,
            Self::MyNotes => 2,
            Self::MyKeys => 3,
            Self::Keys18 => 4,
            Self::Keys25 => 5,
            Self::Custom => 6,
        }
    }

    pub fn from_value(value: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.value() == value)
    }

    /// Persisted zoom mode name.
    fn stored(self) -> &'static str {
        match self {
            Self::All88 => "All",
            Self::Song => "Song",
            Self::MyNotes => "YouPlay",
            Self::MyKeys => "Keyboard",
            Self::Keys18 => "18",
            Self::Keys25 => "25",
            Self::Custom => "Custom",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.stored() == text)
            .or_else(|| text.parse::<u8>().ok().and_then(Self::from_value))
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All88 => "Les 88",
            Self::Song => "Chanson seulement",
            Self::MyNotes => "Mes notes",
            Self::MyKeys => "Mon clavier",
            Self::Keys18 => "18 Touches",
            Self::Keys25 => "25 Touches",
            Self::Custom => "Cadrage manuel",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zoom {
    pub mode: Mode,
    pub low: u8,
    pub high: u8,
}

impl Default for Zoom {
    fn default() -> Self {
        // Default zoom mode is 1.
        Self {
            mode: Mode::Song,
            low: LOWEST,
            high: HIGHEST,
        }
    }
}

/// Number of keys in the range, including black keys.
fn keys(low: u8, high: u8) -> u16 {
    u16::from(high) + 1 - u16::from(low)
}

impl Zoom {
    /// Keyboard window for the visible song-note range. MyKeys and MyNotes currently fall back to
    /// the song range when their dedicated range is unavailable.
    pub fn range(self, song: (u8, u8)) -> (u8, u8) {
        let song = clamp(song.0, song.1);
        match self.mode {
            Mode::All88 => (LOWEST, HIGHEST),
            Mode::Song | Mode::MyNotes | Mode::MyKeys => song,
            Mode::Keys18 => window(song, 18),
            Mode::Keys25 => window(song, 25),
            Mode::Custom => {
                let (low, high) = clamp(self.low, self.high);
                if keys(low, high) <= u16::from(KEYS_88) {
                    (low, high)
                } else {
                    (LOWEST, HIGHEST)
                }
            }
        }
    }

    /// Advance to the next mode in selector order.
    pub fn cycle(&mut self, song: (u8, u8)) {
        let index = Mode::ALL
            .iter()
            .position(|mode| *mode == self.mode)
            .unwrap_or_default();
        let next = Mode::ALL[(index + 1) % Mode::ALL.len()];
        let current = self.range(song);
        self.mode = next;
        if next == Mode::Custom {
            // Manual zoom starts with the current keyboard window as its base.
            (self.low, self.high) = current;
        }
    }

    /// Plus removes one key from the wider side.
    pub fn narrower(&mut self, song: (u8, u8)) {
        let (mut low, mut high) = self.range(song);
        if keys(low, high) > 1 {
            if high - low > 1 && low < 60 && high > 72 {
                low += 1;
                high -= 1;
            } else if high > low {
                high -= 1;
            }
        }
        self.mode = Mode::Custom;
        (self.low, self.high) = (low, high);
    }

    /// Minus adds one key without exceeding 88.
    pub fn wider(&mut self, song: (u8, u8)) {
        let (mut low, mut high) = self.range(song);
        if keys(low, high) < u16::from(KEYS_88) {
            if high < HIGHEST {
                high += 1;
            } else if low > LOWEST {
                low -= 1;
            }
        }
        self.mode = Mode::Custom;
        (self.low, self.high) = (low, high);
    }

    /// Shift the current window by octaves, bounded by the piano range.
    pub fn shift_octave(&mut self, song: (u8, u8), octaves: i8) {
        let (low, high) = self.range(song);
        let delta = i16::from(octaves) * 12;
        let low = i16::from(low) + delta;
        let high = i16::from(high) + delta;
        if low < i16::from(LOWEST) || high > i16::from(HIGHEST) {
            return;
        }
        self.mode = Mode::Custom;
        (self.low, self.high) = (low as u8, high as u8);
    }

    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("keyboard-zoom.tsv")
    }

    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 64, Self::decode)
    }

    pub(crate) fn read_valid(path: &Path) -> Option<Self> {
        crate::persistence::Snapshot::read(path, 64)
            .text()
            .and_then(Self::decode)
    }
    fn decode(text: &str) -> Option<Self> {
        let mut lines = text.strip_suffix('\n')?.split('\n');
        if lines.next()? != TAG {
            return None;
        }
        let mode = Mode::parse(lines.next()?)?;
        let low = lines.next()?.parse::<u8>().ok()?;
        let high = lines.next()?.parse::<u8>().ok()?;
        if low > 127 || high > 127 || low > high {
            return None;
        }
        lines.next().is_none().then_some(Self { mode, low, high })
    }

    fn encode(self) -> String {
        format!(
            "{TAG}\n{}\n{}\n{}\n",
            self.mode.stored(),
            self.low,
            self.high
        )
    }

    pub fn save_changes(&self, path: &Path, previous: &Self) -> std::io::Result<()> {
        crate::persistence::update_value(
            path,
            64,
            Self::decode,
            |stored: &mut Self| crate::persistence::merge_field(stored, previous, self),
            |stored| {
                let encoded = stored.encode();
                if Self::decode(&encoded) != Some(*stored) {
                    return Err(std::io::Error::other("invalid keyboard zoom"));
                }
                Ok(encoded)
            },
        )
        .map(|_| ())
    }

    #[cfg(test)]
    fn save(&self, path: &Path) -> std::io::Result<()> {
        self.save_changes(path, &Self::load(path))
    }
}

fn clamp(low: u8, high: u8) -> (u8, u8) {
    let low = low.max(LOWEST);
    let high = high.min(HIGHEST);
    if low > high {
        (LOWEST, HIGHEST)
    } else {
        (low, high)
    }
}

/// Window of at most count keys centered on song and bounded by the piano.
fn window(song: (u8, u8), count: u16) -> (u8, u8) {
    if keys(song.0, song.1) >= count {
        return song;
    }
    let center = (u16::from(song.0) + u16::from(song.1)) / 2;
    let half = (count - 1) / 2;
    let mut low = center.saturating_sub(half) as u8;
    let mut high = (u16::from(low) + count - 1) as u8;
    if high > HIGHEST {
        high = HIGHEST;
        low = high + 1 - count as u8;
    }
    if low < LOWEST {
        low = LOWEST;
        high = (low + count as u8 - 1).min(HIGHEST);
    }
    (low, high)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clavier_jamais_plus_de_88_touches() {
        // A0..C8 contains 88 keys; the full-range mode uses exactly this interval.
        assert_eq!(KEYS_88, 88);
        assert_eq!(keys(LOWEST, HIGHEST), 88);
        let zoom = Zoom {
            mode: Mode::All88,
            ..Zoom::default()
        };
        assert_eq!(zoom.range((0, 127)), (LOWEST, HIGHEST));
        // A narrower song range never extends outside the piano.
        assert_eq!(zoom.range((60, 72)), (LOWEST, HIGHEST));
    }

    #[test]
    fn une_fenetre_large_ne_ajoute_pas_de_touches() {
        // Keyboard range depends on zoom mode, not screen width.
        let zoom = Zoom::default();
        assert_eq!(zoom.mode, Mode::Song);
        assert_eq!(zoom.range((60, 72)), (60, 72));
        assert_eq!(zoom.range((21, 30)), (LOWEST, 30));
        assert_eq!(zoom.range((100, 120)), (100, HIGHEST));
    }

    #[test]
    fn modes_18_et_25_touches() {
        let mut zoom = Zoom {
            mode: Mode::Keys18,
            ..Zoom::default()
        };
        let (low, high) = zoom.range((60, 64));
        assert_eq!(keys(low, high), 18);
        assert!(low <= 60 && high >= 64);
        zoom.mode = Mode::Keys25;
        let (low, high) = zoom.range((60, 64));
        assert_eq!(keys(low, high), 25);
        assert!(low <= 60 && high >= 64);
    }

    #[test]
    fn le_selecteur_suit_l_ordre_du_tableau_original() {
        let song = (60, 72);
        let mut zoom = Zoom::default();
        let mut seen = Vec::new();
        for _ in 0..Mode::ALL.len() {
            seen.push(zoom.mode.value());
            zoom.cycle(song);
        }
        assert_eq!(seen, vec![1, 2, 3, 4, 5, 6, 0]);
        assert_eq!(zoom.mode, Mode::Song);
    }

    #[test]
    fn les_boutons_plus_et_moins_bornent_le_piano() {
        let song = (60, 72);
        let mut zoom = Zoom {
            mode: Mode::All88,
            ..Zoom::default()
        };
        zoom.narrower(song);
        assert_eq!(zoom.mode, Mode::Custom);
        // Symmetric shrinking keeps the window centered.
        assert_eq!(keys(zoom.low, zoom.high), 86);
        zoom.wider(song);
        assert_eq!(keys(zoom.low, zoom.high), 87);
        zoom.wider(song);
        assert_eq!((zoom.low, zoom.high), (LOWEST, HIGHEST));
        // Never exceed 88 keys.
        zoom.wider(song);
        assert_eq!((zoom.low, zoom.high), (LOWEST, HIGHEST));
    }

    #[test]
    fn cadrage_manuel_persiste() {
        let dir = std::env::temp_dir().join(format!("oszoom-{}", std::process::id()));
        let path = dir.join("keyboard-zoom.tsv");
        let zoom = Zoom {
            mode: Mode::Custom,
            low: 48,
            high: 84,
        };
        zoom.save(&path).unwrap();
        assert_eq!(Zoom::load(&path), zoom);
        // Accept supported persisted names.
        let text = format!("{TAG}\nYouPlay\n60\n72\n");
        fs::write(&path, text).unwrap();
        assert_eq!(Zoom::load(&path).mode, Mode::MyNotes);
        fs::write(&path, format!("{TAG}\nKeyboard\n60\n72\n")).unwrap();
        assert_eq!(Zoom::load(&path).mode, Mode::MyKeys);
        // An invalid file falls back to the default mode.
        fs::write(&path, "OSZOOM1\nSong\n90\n20\n").unwrap();
        assert_eq!(Zoom::load(&path), Zoom::default());
        fs::write(&path, "").unwrap();
        assert_eq!(Zoom::load(&path), Zoom::default());
        let _ = fs::remove_dir_all(&dir);
    }
}

// SPDX-License-Identifier: MIT
//! What the studio is set to, row by row, and how it is kept from one launch to the next.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::music::{Form, Timbre, ALL_STYLE_NAMES, FORMS, TIMBRES};
use crate::network::{Order, STYLE_COUNT};

pub const VOLUMES: u8 = 4;
pub const BOLDNESS: u8 = 5;
/// The sampling temperatures of the steps of boldness: at 1 the network writes as freely as its teacher.
const TEMPERATURES: [f32; BOLDNESS as usize] = [0.65, 0.8, 0.95, 1.05, 1.2];

/// The lines of the studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Style,
    Length,
    Band,
    Sound,
    Key,
    Boldness,
    /// A second style to mix in.
    Second,
    Share,
    Volume,
}

pub const ROWS: [Row; 9] = [
    Row::Style,
    Row::Length,
    Row::Band,
    Row::Sound,
    Row::Key,
    Row::Boldness,
    Row::Second,
    Row::Share,
    Row::Volume,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub style: u8,
    pub second: Option<u8>,
    /// Percent of the second style, 10..=90 in tens.
    pub share: u8,
    /// 0..[`BOLDNESS`].
    pub boldness: u8,
    /// 0 = C ... 11 = B; `None`: any.
    pub key: Option<u8>,
    /// 1..=[`VOLUMES`].
    pub volume: u8,
    pub form: Form,
    pub band: bool,
    pub sound: Timbre,
    /// The player starts again by itself.
    pub repeat: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            style: 0,
            second: None,
            share: 30,
            boldness: 2,
            key: None,
            volume: 3,
            form: Form::Medium,
            band: true,
            sound: Timbre::Fm,
            repeat: false,
        }
    }
}

/// The next or the previous of `n` values, round and round.
fn round(value: usize, dir: i32, n: usize) -> usize {
    (value as i32 + dir).rem_euclid(n as i32) as usize
}

fn bounded(value: u8, by: i32, low: u8, high: u8) -> u8 {
    (i32::from(value) + by).clamp(i32::from(low), i32::from(high)) as u8
}

impl Settings {
    /// Whether the row means something as things are.
    pub fn enabled(&self, row: Row) -> bool {
        row != Row::Share || self.second.is_some()
    }

    /// Moves the setting of `row` one step: `dir` is -1 or 1.
    pub fn turn(&mut self, row: Row, dir: i32) {
        if !self.enabled(row) {
            return;
        }
        match row {
            Row::Style => {
                self.style = round(usize::from(self.style), dir, STYLE_COUNT) as u8;
                // a style is not mixed with itself
                self.second = self.second.filter(|s| *s != self.style);
            }
            Row::Second => {
                // place 0 is "none", then the styles
                let mut place = self.second.map_or(0, |s| usize::from(s) + 1);
                loop {
                    place = round(place, dir, STYLE_COUNT + 1);
                    if place != usize::from(self.style) + 1 {
                        break;
                    }
                }
                self.second = place.checked_sub(1).map(|s| s as u8);
            }
            Row::Share => self.share = bounded(self.share, 10 * dir, 10, 90),
            Row::Boldness => self.boldness = bounded(self.boldness, dir, 0, BOLDNESS - 1),
            // place 0 is "any", then the twelve keys
            Row::Key => {
                self.key = round(self.key.map_or(0, |k| usize::from(k) + 1), dir, 13)
                    .checked_sub(1)
                    .map(|k| k as u8)
            }
            Row::Length => self.form = FORMS[round(self.form as usize, dir, FORMS.len())],
            Row::Band => self.band = !self.band,
            Row::Sound => self.sound = TIMBRES[round(self.sound as usize, dir, TIMBRES.len())],
            Row::Volume => self.volume = bounded(self.volume, dir, 1, VOLUMES),
        }
    }

    pub fn title(&self) -> String {
        let name = |s: u8| ALL_STYLE_NAMES[usize::from(s) % STYLE_COUNT];
        match self.second {
            Some(second) => format!("{}+{}", name(self.style), name(second)),
            None => name(self.style).to_owned(),
        }
    }

    /// What to ask the network, and the key; `random` gives the seed and, when any key will do, the key.
    pub fn order(&self, random: u64) -> (Order, u8) {
        let blend = self
            .second
            .map(|s| (usize::from(s), f32::from(self.share) / 100.0));
        let temperature = TEMPERATURES[usize::from(self.boldness.min(BOLDNESS - 1))];
        let key = self.key.unwrap_or(((random >> 32) % 12) as u8);
        (
            Order {
                style: usize::from(self.style),
                blend,
                temperature,
                seed: random as u32,
                mode: None,
            },
            key,
        )
    }

    /// One `name value` line per setting; `-` stands for none or any.
    pub fn serialise(&self) -> String {
        let optional = |v: Option<u8>| v.map_or_else(|| "-".to_owned(), |v| v.to_string());
        format!(
            "style {}\nsecond {}\nshare {}\nboldness {}\nkey {}\nvolume {}\nlength {}\nband {}\nsound {}\nrepeat {}\n",
            self.style,
            optional(self.second),
            self.share,
            self.boldness,
            optional(self.key),
            self.volume,
            self.form as u8,
            u8::from(self.band),
            self.sound as u8,
            u8::from(self.repeat)
        )
    }

    /// Lines that are missing, unknown or out of range leave the default.
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for (name, value) in text.lines().filter_map(|l| l.split_once(' ')) {
            if value == "-" {
                match name {
                    "second" => s.second = None,
                    "key" => s.key = None,
                    _ => {}
                }
                continue;
            }
            let Ok(v) = value.parse::<u8>() else { continue };
            let style = usize::from(v) < STYLE_COUNT;
            match name {
                "style" if style => s.style = v,
                "second" if style => s.second = Some(v),
                "share" if (10..=90).contains(&v) => s.share = v,
                "boldness" if v < BOLDNESS => s.boldness = v,
                "key" if v < 12 => s.key = Some(v),
                "volume" if (1..=VOLUMES).contains(&v) => s.volume = v,
                "length" => s.form = FORMS.get(usize::from(v)).copied().unwrap_or(s.form),
                "band" => s.band = v != 0,
                "sound" => s.sound = TIMBRES.get(usize::from(v)).copied().unwrap_or(s.sound),
                "repeat" => s.repeat = v != 0,
                _ => {}
            }
        }
        s.second = s.second.filter(|second| *second != s.style);
        s
    }
}

/// `$XDG_CONFIG_HOME/zeroaicomposer`, or the same under `~/.config`.
pub fn config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("zeroaicomposer"))
}

/// Replaces the file through a temporary one that reaches the card before it takes the name, so that a power cut
/// leaves the old or the new content.
pub fn write(path: &Path, text: &str) -> io::Result<()> {
    replace(path, text, true)
}

/// [`write()`] without waiting for the card, for what may be lost and is written while the screen moves.
pub fn write_soon(path: &Path, text: &str) -> io::Result<()> {
    replace(path, text, false)
}

fn replace(path: &Path, text: &str, durable: bool) -> io::Result<()> {
    static WRITES: AtomicU32 = AtomicU32::new(0);
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?
        .to_string_lossy();
    // a name of its own: two writers, or a file of the user's, are never written over
    let tmp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written =
        file.write_all(text.as_bytes())
            .and_then(|()| if durable { file.sync_all() } else { Ok(()) });
    let done = written.and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    } else if durable {
        // the new name too; some file systems refuse, and the content is safe already
        let _ = File::open(dir).and_then(|d| d.sync_all());
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own under the system's temporary one, removed when dropped.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("composer-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn kept_and_read_back_and_nonsense_is_ignored() {
        let s = Settings {
            style: 5,
            second: Some(12),
            share: 70,
            boldness: 4,
            key: Some(11),
            volume: 1,
            form: Form::Long,
            band: false,
            sound: Timbre::Nes,
            repeat: true,
        };
        assert_eq!(Settings::parse(&s.serialise()), s);
        assert_eq!(
            Settings::parse(&Settings::default().serialise()),
            Settings::default()
        );
        for nonsense in [
            "",
            "style",
            "style 99\nshare 5\nboldness 9\nkey 12\nvolume 0\nlength 7\nsound 7",
            "1 2 3 4",
            "second 0",
        ] {
            assert_eq!(Settings::parse(nonsense), Settings::default(), "{nonsense}");
        }
        let tmp = TempDir::new("kept");
        let p = tmp.path().join("x/settings");
        write(&p, &s.serialise()).unwrap();
        assert_eq!(Settings::parse(&std::fs::read_to_string(p).unwrap()), s);
    }

    #[test]
    fn a_write_replaces_the_file_and_touches_no_other() {
        let tmp = TempDir::new("replaced");
        let p = tmp.path().join("settings");
        std::fs::write(tmp.path().join("settings.tmp"), "mine").unwrap();
        for text in ["one", "two"] {
            write(&p, text).unwrap();
            write_soon(&p, text).unwrap();
            assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
        }
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("settings.tmp")).unwrap(),
            "mine"
        );
        assert_eq!(
            std::fs::read_dir(tmp.path()).unwrap().count(),
            2,
            "no temporary file left"
        );
        // a folder where the file should be: refused, and nothing left behind
        std::fs::create_dir(tmp.path().join("taken")).unwrap();
        assert!(write(&tmp.path().join("taken"), "x").is_err());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 3);
    }

    #[test]
    fn rows_turn_round_and_a_style_is_never_mixed_with_itself() {
        let mut s = Settings::default();
        s.turn(Row::Share, 1);
        assert_eq!(s.share, 30, "nothing to share yet");
        s.turn(Row::Style, -1);
        assert_eq!((s.style, s.title().as_str()), (15, "Celtic"));
        s.turn(Row::Second, 1);
        assert_eq!((s.second, s.title().as_str()), (Some(0), "Celtic+Chiptune"));
        s.turn(Row::Second, -1);
        s.turn(Row::Second, -1);
        assert_eq!(s.second, Some(14), "not itself");
        s.turn(Row::Style, -1);
        assert_eq!((s.style, s.second), (14, None));
        s.turn(Row::Key, -1);
        assert_eq!(s.key, Some(11));
        s.turn(Row::Key, 1);
        assert_eq!(s.key, None);
        s.turn(Row::Sound, -1);
        assert_eq!(s.sound, Timbre::Chip);
    }

    #[test]
    fn title_and_order() {
        let s = Settings {
            style: 2,
            second: Some(7),
            share: 30,
            boldness: 0,
            ..Settings::default()
        };
        assert_eq!(s.title(), "Classical+Jazz");
        let (order, key) = s.order((7u64 << 32) | 42);
        assert_eq!(
            (key, order.seed, order.temperature, order.style),
            (7, 42, 0.65, 2)
        );
        assert!(order
            .blend
            .is_some_and(|(other, share)| other == 7 && (share - 0.3).abs() < 1e-6));
        assert_eq!(Settings { key: Some(2), ..s }.order(u64::MAX).1, 2);
        assert_eq!(Settings::default().title(), "Chiptune");
    }
}

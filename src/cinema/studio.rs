// SPDX-License-Identifier: AGPL-3.0-only
//! Eight independent, bounded studio slots. The bank stores only artistic
//! settings and does not change the current session until loaded explicitly.
use super::preferences::{Background, Effects, Preferences, Preset};
use std::{
    io,
    path::{Path, PathBuf},
};

pub const SLOTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub preset: Preset,
    pub background: Background,
    pub intensity: u32,
    pub particles: bool,
    pub effects: Effects,
}
impl From<Preferences> for Style {
    fn from(p: Preferences) -> Self {
        Self {
            preset: p.preset,
            background: p.background,
            intensity: p.intensity,
            particles: p.particles,
            effects: p.effects,
        }
    }
}
impl Style {
    pub fn apply(self, mut p: Preferences) -> Preferences {
        p.preset = self.preset;
        p.background = self.background;
        p.intensity = self.intensity;
        p.particles = self.particles;
        p.effects = self.effects;
        p
    }
    pub fn factory(preset: Preset) -> Self {
        Self::from(Preferences {
            preset,
            effects: Effects::for_preset(preset),
            ..Preferences::default()
        })
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bank {
    pub slots: [Option<Style>; SLOTS],
}
impl Bank {
    const LIMIT: u64 = 4096;
    pub fn path() -> PathBuf {
        Preferences::path().with_file_name("cinema-studio.tsv")
    }
    pub fn load() -> Self {
        crate::persistence::load_value(&Self::path(), Self::LIMIT, Self::decode)
    }
    fn decode(text: &str) -> Option<Self> {
        let body = text.strip_prefix("OSSTUDIO1\n")?;
        let mut bank = Self::default();
        let mut seen = [false; SLOTS];
        for line in body.lines() {
            let (index, encoded) = line.split_once('\t')?;
            let index = index.parse::<usize>().ok()?;
            if index >= SLOTS || seen[index] {
                return None;
            }
            seen[index] = true;
            let p = Preferences::decode(&format!("OSCIN3\n{encoded}\n"))?;
            let style = Style::from(p);
            if style.apply(Preferences::default()) != p {
                return None;
            }
            bank.slots[index] = Some(style);
        }
        Some(bank)
    }
    fn encode(&self) -> String {
        let mut out = String::from("OSSTUDIO1\n");
        for (i, style) in self.slots.iter().enumerate() {
            if let Some(style) = style {
                let p = style.apply(Preferences::default()).encode();
                out.push_str(&format!(
                    "{i}\t{}",
                    p.strip_prefix("OSCIN3\n")
                        .expect("current preference format")
                ));
            }
        }
        out
    }
    fn save_at(&self, path: &Path, index: usize, style: Option<Style>) -> io::Result<Self> {
        if index >= SLOTS {
            return Err(io::Error::other("Emplacement de style invalide"));
        }
        crate::persistence::update_value(
            path,
            Self::LIMIT,
            Self::decode,
            |latest| {
                crate::persistence::merge_field(
                    &mut latest.slots[index],
                    &self.slots[index],
                    &style,
                )
            },
            |bank| Ok(bank.encode()),
        )
    }
    pub fn save(&self, index: usize, style: Option<Style>) -> io::Result<Self> {
        self.save_at(&Self::path(), index, style)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cinema_studio_factory_and_slots() {
        use super::super::preferences::{Mode, Quality};
        let mut bank = Bank::default();
        let p = Preferences {
            mode: Mode::Immersive,
            quality: Quality::High,
            title: true,
            ..Preferences::default()
        };
        for (i, &preset) in Preset::ALL.iter().enumerate() {
            let style = Style::factory(preset);
            let applied = style.apply(p);
            assert_eq!(
                (applied.mode, applied.quality, applied.title),
                (p.mode, p.quality, p.title)
            );
            assert_eq!(Preferences::decode(&applied.encode()), Some(applied));
            bank.slots[i] = Some(style);
        }
        assert_eq!(Bank::decode(&bank.encode()), Some(bank.clone()));
        assert!(Bank::decode("OSSTUDIO1\n8\tx\n").is_none());
        assert!(Bank::decode("OSSTUDIO1\n0\tx\n").is_none());
        let row = bank.encode().lines().nth(1).unwrap().to_owned();
        assert!(Bank::decode(&format!("OSSTUDIO1\n{row}\n{row}\n")).is_none());
    }
    #[test]
    fn cinema_studio_atomic_merge_and_conflicts() {
        let dir = std::env::temp_dir().join(format!(
            "osyn-studio-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("bank.tsv");
        let a = Bank::default();
        let b = a.clone();
        let fire = Some(Style::factory(Preset::Fire));
        let glass = Some(Style::factory(Preset::Glass));
        let a1 = a.save_at(&path, 0, fire).unwrap();
        let b1 = b.save_at(&path, 1, glass).unwrap();
        assert_eq!(b1.slots[0], fire);
        assert_eq!(b1.slots[1], glass);
        assert!(b.save_at(&path, 0, glass).is_err());
        let erased = a1.save_at(&path, 0, None).unwrap();
        assert_eq!(erased.slots[1], glass);
        std::fs::write(&path, b"unknown\n").unwrap();
        assert!(erased.save_at(&path, 1, None).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"unknown\n");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

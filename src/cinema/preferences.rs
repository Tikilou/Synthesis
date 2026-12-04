// SPDX-License-Identifier: AGPL-3.0-only
//! Persisted, independently configurable cinematic rendering options.
//! Classic is deliberately the default; no Vulkan device is opened until requested.
use std::{io, path::PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Classic,
    Immersive,
    Cinematic,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Preset {
    #[default]
    Neon,
    Crystal,
    Fire,
    Liquid,
    Minimal,
    Glass,
    Metal,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    #[default]
    Auto,
    Economy,
    Balanced,
    High,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Background {
    Dark,
    #[default]
    Gradient,
    Animated,
}

macro_rules! choices {
    ($ty:ident, $($variant:ident => $name:literal),+ $(,)?) => {
        impl $ty {
            pub(super) const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub fn label(self) -> &'static str { match self { $(Self::$variant => $name),+ } }
            pub(super) fn index(self) -> u32 { Self::ALL.iter().position(|&v| v == self).unwrap() as u32 }
            pub(super) fn decode(v: u32) -> Option<Self> { Self::ALL.get(v as usize).copied() }
            fn next(self) -> Self { Self::ALL[(self.index() as usize + 1) % Self::ALL.len()] }
        }
    }
}
choices!(Mode, Classic=>"Classique", Immersive=>"Immersif", Cinematic=>"Cinématique");
choices!(Preset, Neon=>"Néon", Crystal=>"Cristal", Fire=>"Feu", Liquid=>"Liquide", Minimal=>"Minimaliste", Glass=>"Verre", Metal=>"Métal poli");
choices!(Quality, Auto=>"Automatique", Economy=>"Économie", Balanced=>"Équilibrée", High=>"Haute");
choices!(Background, Dark=>"Noir", Gradient=>"Dégradé", Animated=>"Animé");

/// Independent optical controls; integer units make preference merging and
/// the GPU wire format exact. The same ranges drive decoding and the editor.
pub const EFFECT_CONTROLS: [(&str, u32, u32, u32); 12] = [
    ("Bloom (%)", 0, 200, 5),
    ("Exposition (%)", 50, 150, 5),
    ("Brillance des matériaux (%)", 0, 200, 5),
    ("Atmosphère (%)", 0, 200, 5),
    ("Particules par impact", 0, 24, 1),
    ("Rugosité des barres (%)", 5, 100, 1),
    ("Métallicité des barres (%)", 0, 100, 1),
    ("Vernis / couche spéculaire (%)", 0, 100, 1),
    ("Émission lumineuse des barres (%)", 0, 200, 5),
    ("Rugosité du clavier (%)", 5, 100, 1),
    ("Densité des fluides (%)", 0, 200, 5),
    ("Réfraction thermique (%)", 0, 100, 5),
];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effects(pub [u32; 12]);
impl Default for Effects {
    fn default() -> Self {
        Self([65, 100, 100, 100, 24, 28, 18, 60, 85, 25, 100, 35])
    }
}
impl Effects {
    pub fn for_preset(preset: Preset) -> Self {
        // Factory profiles remain independent of the last user-edited values.
        match preset {
            Preset::Neon => Self::default(),
            Preset::Crystal => Self([45, 105, 135, 85, 24, 16, 32, 85, 65, 22, 100, 30]),
            Preset::Fire => Self([45, 100, 85, 45, 12, 46, 5, 25, 90, 30, 35, 15]),
            Preset::Liquid => Self([35, 100, 125, 45, 12, 15, 0, 90, 55, 20, 35, 15]),
            Preset::Minimal => Self([0, 100, 30, 0, 0, 60, 0, 5, 50, 32, 0, 0]),
            Preset::Glass => Self([35, 105, 150, 90, 18, 8, 0, 95, 35, 17, 100, 25]),
            Preset::Metal => Self([35, 105, 150, 65, 24, 18, 90, 70, 35, 23, 100, 20]),
        }
    }
    fn decode(values: &[u32]) -> Option<Self> {
        let a: [u32; 12] = values.try_into().ok()?;
        a.iter()
            .zip(EFFECT_CONTROLS)
            .all(|(&v, (_, min, max, _))| (min..=max).contains(&v))
            .then_some(Self(a))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub mode: Mode,
    pub preset: Preset,
    pub quality: Quality,
    pub background: Background,
    pub intensity: u32,
    pub particles: bool,
    pub title: bool,
    pub guides: bool,
    pub auto_hide: bool,
    pub effects: Effects,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            mode: Mode::Classic,
            preset: Preset::Neon,
            quality: Quality::Auto,
            background: Background::Gradient,
            intensity: 100,
            particles: true,
            title: false,
            guides: false,
            auto_hide: true,
            effects: Effects::default(),
        }
    }
}
pub const ROWS: [(&str, &str); 9] = [
    ("cinemaMode", "Rendu graphique"),
    ("cinemaPreset", "Style Vulkan"),
    ("cinemaQuality", "Qualité Vulkan"),
    ("cinemaBackground", "Fond Vulkan"),
    ("cinemaIntensity", "Éditeur d’effets Vulkan"),
    ("cinemaParticles", "Particules"),
    ("cinemaTitle", "Titre en mode cinématique"),
    ("cinemaGuides", "Repères du clavier"),
    ("cinemaHud", "Masquage automatique du HUD"),
];
impl Preferences {
    pub fn path() -> PathBuf {
        crate::history::History::default_path().with_file_name("cinema.tsv")
    }
    pub fn load() -> Self {
        crate::persistence::load_value(&Self::path(), 256, Self::decode)
    }
    pub(super) fn decode(text: &str) -> Option<Self> {
        let (body, version) = if let Some(body) = text.strip_prefix("OSCIN3\n") {
            (body, 3)
        } else if let Some(body) = text.strip_prefix("OSCIN2\n") {
            (body, 2)
        } else {
            (text.strip_prefix("OSCIN1\n")?, 1)
        };
        let values = body
            .strip_suffix('\n')?
            .split('\t')
            .map(str::parse::<u32>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let [
            mode,
            preset,
            quality,
            bg,
            intensity,
            particles,
            title,
            guides,
            hud,
            rest @ ..,
        ] = values.as_slice()
        else {
            return None;
        };
        let effects = match version {
            1 if rest.is_empty() => Effects::default(),
            2 if rest.len() == 5 => {
                let mut migrated = Effects::default();
                migrated.0[..5].copy_from_slice(rest);
                Effects::decode(&migrated.0)?
            }
            3 => Effects::decode(rest)?,
            _ => return None,
        };
        let flag = |v| match v {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        if ![25, 50, 75, 100, 125, 150].contains(intensity) {
            return None;
        }
        Some(Self {
            mode: Mode::decode(*mode)?,
            preset: Preset::decode(*preset)?,
            quality: Quality::decode(*quality)?,
            background: Background::decode(*bg)?,
            intensity: *intensity,
            particles: flag(*particles)?,
            title: flag(*title)?,
            guides: flag(*guides)?,
            auto_hide: flag(*hud)?,
            effects,
        })
    }
    pub(super) fn encode(self) -> String {
        let values = [
            self.mode.index(),
            self.preset.index(),
            self.quality.index(),
            self.background.index(),
            self.intensity,
            u32::from(self.particles),
            u32::from(self.title),
            u32::from(self.guides),
            u32::from(self.auto_hide),
        ];
        format!(
            "OSCIN3\n{}\n",
            values
                .into_iter()
                .chain(self.effects.0)
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join("\t")
        )
    }
    pub fn save(self, previous: Self) -> io::Result<Self> {
        crate::persistence::update_value(
            &Self::path(),
            256,
            Self::decode,
            |stored: &mut Self| {
                macro_rules! merge { ($($field:ident),+) => { $(crate::persistence::merge_field(&mut stored.$field,&previous.$field,&self.$field)?;)+ }; }
                merge!(
                    mode, preset, quality, background, intensity, particles, title, guides,
                    auto_hide
                );
                for i in 0..self.effects.0.len() {
                    crate::persistence::merge_field(
                        &mut stored.effects.0[i],
                        &previous.effects.0[i],
                        &self.effects.0[i],
                    )?;
                }
                Ok(())
            },
            |stored| Ok(stored.encode()),
        )
    }
    pub fn change(&mut self, id: &str) -> bool {
        match id {
            "cinemaMode" => self.mode = self.mode.next(),
            "cinemaPreset" => {
                // Selecting a named factory style applies its own material
                // and effect profile. Personal profiles stay in the studio bank.
                self.preset = self.preset.next();
                self.effects = Effects::for_preset(self.preset);
            }
            "cinemaQuality" => self.quality = self.quality.next(),
            "cinemaBackground" => self.background = self.background.next(),
            "cinemaIntensity" => {
                self.intensity = if self.intensity == 150 {
                    25
                } else {
                    self.intensity + 25
                }
            }
            "cinemaParticles" => self.particles = !self.particles,
            "cinemaTitle" => self.title = !self.title,
            "cinemaGuides" => self.guides = !self.guides,
            "cinemaHud" => self.auto_hide = !self.auto_hide,
            _ => return false,
        }
        true
    }
    pub fn row(self, id: &str) -> Option<(&'static str, String)> {
        let name = ROWS.iter().find(|(key, _)| *key == id)?.1;
        let on = |v| if v { "Activé" } else { "Désactivé" }.to_owned();
        let value = match id {
            "cinemaMode" => self.mode.label().into(),
            "cinemaPreset" => self.preset.label().into(),
            "cinemaQuality" => self.quality.label().into(),
            "cinemaBackground" => self.background.label().into(),
            "cinemaIntensity" => format!("{} % · Bloom {} %", self.intensity, self.effects.0[0]),
            "cinemaParticles" => on(self.particles),
            "cinemaTitle" => on(self.title),
            "cinemaGuides" => on(self.guides),
            "cinemaHud" => on(self.auto_hide),
            _ => return None,
        };
        Some((name, value))
    }
    pub fn shader_options(self) -> [u32; 4] {
        [
            self.preset.index(),
            self.background.index(),
            self.intensity,
            u32::from(self.particles),
        ]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cinema_preferences_roundtrip_and_independent_controls() {
        let mut p = Preferences::default();
        assert_eq!(p.mode, Mode::Classic);
        for (id, _) in ROWS {
            assert!(p.change(id));
            assert!(p.row(id).is_some());
        }
        assert_eq!(Preferences::decode(&p.encode()), Some(p));
        assert!(Preferences::decode("OSCIN1\n999\n").is_none());
        assert_eq!(
            Preferences::decode("OSCIN1\n1\t0\t0\t1\t100\t1\t0\t0\t1\n")
                .unwrap()
                .effects,
            Effects::default()
        );
        assert!(Effects::decode(&[201, 100, 100, 100, 24]).is_none());
        let legacy =
            Preferences::decode("OSCIN2\n1\t3\t0\t1\t100\t1\t0\t0\t1\t65\t120\t95\t80\t12\n")
                .unwrap();
        assert_eq!(&legacy.effects.0[..5], &[65, 120, 95, 80, 12]);
        assert_eq!(&legacy.effects.0[5..], &Effects::default().0[5..]);
        assert_eq!(Preferences::decode(&legacy.encode()), Some(legacy));
        assert!(!p.change("unknown"));
    }
}

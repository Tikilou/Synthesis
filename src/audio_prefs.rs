// SPDX-License-Identifier: AGPL-3.0-only
#[cfg(test)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const HEADER: &str = "OAUDIO8";
const SOUND_OFF_HEADER: &str = "OAUDIO7";
const CHANNEL_RESET_HEADER: &str = "OAUDIO6";
const RESET_BANK_HEADER: &str = "OAUDIO5";
const PROGRAM_HEADER: &str = "OAUDIO4";
const BANK_HEADER: &str = "OAUDIO3";
const SYS_EX_HEADER: &str = "OAUDIO2";
const LEGACY_HEADER: &str = "OAUDIO1";
const MAX_BYTES: u64 = 16_384;
const MAX_PATH: usize = 4096;

#[derive(Debug, Clone, PartialEq)]
pub struct Preferences {
    pub soundfont: Option<PathBuf>,
    pub gain: f64,
    /// Whether complete SysEx commands in songs are forwarded to audio/MIDI outputs.
    pub allow_sysex: bool,
    /// Whether CC0/CC32 bank-select commands in songs are forwarded.
    pub allow_bank_select: bool,
    /// Whether ProgramChange commands from songs are forwarded.
    pub allow_program_change: bool,
    /// Whether screen transitions send Bank Select 0 on all external MIDI channels.
    pub reset_bank_select: bool,
    /// Whether screen transitions restore volume and expression on external MIDI channels.
    pub reset_volume: bool,
    /// Whether screen transitions send All Sound Off, Hold Pedal Off and All Notes Off.
    pub reset_all_sound_off: bool,
    /// Whether screen resets send the universal GM2 System On SysEx message.
    pub reset_gm2: bool,
    /// Whether screen resets send universal Master Volume at maximum.
    pub reset_full_master_volume: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            soundfont: None,
            gain: 0.35,
            allow_sysex: false,
            allow_bank_select: false,
            allow_program_change: true,
            reset_bank_select: false,
            reset_volume: true,
            reset_all_sound_off: false,
            reset_gm2: false,
            reset_full_master_volume: false,
        }
    }
}
impl Preferences {
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("audio.tsv")
    }
    pub fn valid_soundfont(path: &Path) -> bool {
        Self::valid_soundfont_path(path) && path.is_file()
    }
    fn valid_soundfont_path(path: &Path) -> bool {
        let Some(string) = path.to_str() else {
            return false;
        };
        path.is_absolute()
            && string.len() <= MAX_PATH
            && !string.contains('\n')
            && !string.contains('\r')
            && !string.contains('\0')
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "sf2" | "sf3"))
    }
    pub fn clamp_gain(gain: f64) -> Option<f64> {
        (gain.is_finite() && (0.05..=1.0).contains(&gain)).then_some(gain)
    }
    pub fn load_stored(path: &Path) -> Self {
        crate::persistence::load_value(path, MAX_BYTES, Self::decode)
    }
    #[cfg(test)]
    pub fn load(path: &Path) -> Self {
        let mut prefs = Self::load_stored(path);
        if prefs.soundfont.as_ref().is_some_and(|p| !p.is_file()) {
            prefs.soundfont = None;
        }
        prefs
    }
    fn decode(data: &str) -> Option<Self> {
        let mut settings = Self::default();
        let mut lines = data.lines();
        let header = lines.next();
        let (Some(value), Some(font)) = (lines.next(), lines.next()) else {
            return None;
        };
        let expected_flags = match header {
            Some(LEGACY_HEADER) => 0,
            Some(SYS_EX_HEADER) => 1,
            Some(BANK_HEADER) => 2,
            Some(PROGRAM_HEADER) => 3,
            Some(RESET_BANK_HEADER) => 4,
            Some(CHANNEL_RESET_HEADER) => 5,
            Some(SOUND_OFF_HEADER) => 6,
            Some(HEADER) => 8,
            _ => return None,
        };
        if lines.clone().count() != expected_flags {
            return None;
        }
        let mut flags = Vec::with_capacity(expected_flags);
        for line in lines {
            match line {
                "true" | "1" => flags.push(true),
                "false" | "0" => flags.push(false),
                _ => return None,
            }
        }
        settings.gain = Self::clamp_gain(value.parse().ok()?)?;
        if font != "-" {
            let path = PathBuf::from(crate::persistence::decode_hex(font)?);
            if !Self::valid_soundfont_path(&path) {
                return None;
            }
            settings.soundfont = Some(path);
        }
        settings.allow_sysex = flags.first().copied().unwrap_or(settings.allow_sysex);
        settings.allow_bank_select = flags.get(1).copied().unwrap_or(settings.allow_bank_select);
        settings.allow_program_change = flags
            .get(2)
            .copied()
            .unwrap_or(settings.allow_program_change);
        settings.reset_bank_select = flags.get(3).copied().unwrap_or(settings.reset_bank_select);
        settings.reset_volume = flags.get(4).copied().unwrap_or(settings.reset_volume);
        settings.reset_all_sound_off = flags
            .get(5)
            .copied()
            .unwrap_or(settings.reset_all_sound_off);
        settings.reset_gm2 = flags.get(6).copied().unwrap_or(settings.reset_gm2);
        settings.reset_full_master_volume = flags
            .get(7)
            .copied()
            .unwrap_or(settings.reset_full_master_volume);
        Some(settings)
    }
    fn encode(&self) -> io::Result<String> {
        if Self::clamp_gain(self.gain).is_none()
            || self
                .soundfont
                .as_ref()
                .is_some_and(|p| !Self::valid_soundfont_path(p))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid audio preferences",
            ));
        }
        let font = match &self.soundfont {
            Some(p) => p
                .to_str()
                .unwrap()
                .bytes()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            None => "-".to_owned(),
        };
        let gain = format!("{:.3}", self.gain);
        // Preserve legacy values with more than three decimals exactly.
        let gain = if gain.parse::<f64>().ok() == Some(self.gain) {
            gain
        } else {
            self.gain.to_string()
        };
        Ok(format!(
            "{HEADER}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            gain,
            font,
            self.allow_sysex,
            self.allow_bank_select,
            self.allow_program_change,
            self.reset_bank_select,
            self.reset_volume,
            self.reset_all_sound_off,
            self.reset_gm2,
            self.reset_full_master_volume
        ))
    }

    pub fn save_changes(&self, path: &Path, previous: &Self) -> io::Result<()> {
        if self.soundfont != previous.soundfont
            && self
                .soundfont
                .as_ref()
                .is_some_and(|p| !Self::valid_soundfont(p))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid SoundFont",
            ));
        }
        crate::persistence::update_value(
            path,
            MAX_BYTES,
            Self::decode,
            |stored: &mut Self| {
                crate::persistence::merge_field(
                    &mut stored.soundfont,
                    &previous.soundfont,
                    &self.soundfont,
                )?;
                crate::persistence::merge_field(&mut stored.gain, &previous.gain, &self.gain)?;
                crate::persistence::merge_field(
                    &mut stored.allow_sysex,
                    &previous.allow_sysex,
                    &self.allow_sysex,
                )?;
                crate::persistence::merge_field(
                    &mut stored.allow_bank_select,
                    &previous.allow_bank_select,
                    &self.allow_bank_select,
                )?;
                crate::persistence::merge_field(
                    &mut stored.allow_program_change,
                    &previous.allow_program_change,
                    &self.allow_program_change,
                )?;
                crate::persistence::merge_field(
                    &mut stored.reset_bank_select,
                    &previous.reset_bank_select,
                    &self.reset_bank_select,
                )?;
                crate::persistence::merge_field(
                    &mut stored.reset_volume,
                    &previous.reset_volume,
                    &self.reset_volume,
                )?;
                crate::persistence::merge_field(
                    &mut stored.reset_all_sound_off,
                    &previous.reset_all_sound_off,
                    &self.reset_all_sound_off,
                )?;
                crate::persistence::merge_field(
                    &mut stored.reset_gm2,
                    &previous.reset_gm2,
                    &self.reset_gm2,
                )?;
                crate::persistence::merge_field(
                    &mut stored.reset_full_master_volume,
                    &previous.reset_full_master_volume,
                    &self.reset_full_master_volume,
                )?;
                Ok(())
            },
            Self::encode,
        )
        .map(|_| ())
    }

    pub fn save_soundfont(
        path: &Path,
        previous: &Option<PathBuf>,
        desired: &Path,
    ) -> io::Result<()> {
        if !Self::valid_soundfont(desired) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid SoundFont",
            ));
        }
        crate::persistence::update_value(
            path,
            MAX_BYTES,
            Self::decode,
            |stored: &mut Self| {
                let desired = Some(desired.to_path_buf());
                if &stored.soundfont != previous && stored.soundfont != desired {
                    return Err(io::Error::other(
                        "SoundFont modifiée dans une autre fenêtre ; rouvrez la fenêtre.",
                    ));
                }
                stored.soundfont = desired;
                Ok(())
            },
            Self::encode,
        )
        .map(|_| ())
    }
    #[cfg(test)]
    fn save(&self, path: &Path) -> io::Result<()> {
        self.save_changes(path, &Self::load_stored(path))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefs_survive_restart_and_invalid_numbers_are_rejected() {
        let dir = std::env::temp_dir().join(format!("osynth-audio-prefs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("audio.tsv");
        let mut prefs = Preferences {
            gain: 0.7,
            soundfont: None,
            allow_sysex: true,
            allow_bank_select: true,
            allow_program_change: false,
            reset_bank_select: true,
            reset_volume: true,
            reset_all_sound_off: true,
            reset_gm2: true,
            reset_full_master_volume: true,
        };
        prefs.save(&file).unwrap();
        assert_eq!(Preferences::load(&file), prefs);
        prefs.gain = f64::NAN;
        assert!(prefs.save(&file).is_err());
        fs::write(&file, "OAUDIO1\nNaN\n-\n").unwrap();
        assert_eq!(Preferences::load(&file), Preferences::default());
        fs::write(&file, "WRONG\n0.8\n-\n").unwrap();
        assert_eq!(Preferences::load(&file), Preferences::default());
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn legacy_audio_preferences_keep_defaults_and_sysex_is_disabled_by_default() {
        let path =
            std::env::temp_dir().join(format!("osynth-audio-legacy-{}.tsv", std::process::id()));
        fs::write(&path, "OAUDIO1\n0.700\n-\n").unwrap();
        let prefs = Preferences::load(&path);
        assert_eq!(prefs.gain, 0.7);
        assert!(!prefs.allow_sysex);
        assert!(!prefs.allow_bank_select);
        assert!(!Preferences::default().allow_sysex);
        assert!(!Preferences::default().allow_bank_select);
        assert!(prefs.allow_program_change);
        assert!(Preferences::default().allow_program_change);
        let _ = fs::remove_file(path);
    }
    #[test]
    fn audio_preferences_migrate_sys_ex_format_and_default_bank_select_to_off() {
        let path = std::env::temp_dir().join(format!("osynth-audio-v2-{}.tsv", std::process::id()));
        fs::write(&path, "OAUDIO2\n0.500\n-\ntrue\n").unwrap();
        let prefs = Preferences::load(&path);
        assert!(prefs.allow_sysex);
        assert!(!prefs.allow_bank_select);
        fs::write(&path, "OAUDIO3\n0.500\n-\ntrue\ntrue\n").unwrap();
        let prefs = Preferences::load(&path);
        assert!(prefs.allow_sysex);
        assert!(prefs.allow_bank_select);
        assert!(prefs.allow_program_change);
        fs::write(&path, "OAUDIO4\n0.500\n-\ntrue\ntrue\nfalse\n").unwrap();
        let prefs = Preferences::load(&path);
        assert!(prefs.allow_sysex);
        assert!(prefs.allow_bank_select);
        assert!(!prefs.allow_program_change);
        assert!(!prefs.reset_bank_select);
        fs::write(&path, "OAUDIO5\n0.500\n-\ntrue\ntrue\nfalse\ntrue\n").unwrap();
        let prefs = Preferences::load(&path);
        assert!(prefs.allow_sysex);
        assert!(prefs.allow_bank_select);
        assert!(!prefs.allow_program_change);
        assert!(prefs.reset_bank_select);
        assert!(prefs.reset_volume);
        assert!(!prefs.reset_all_sound_off);
        assert!(!prefs.reset_gm2);
        assert!(!prefs.reset_full_master_volume);
        fs::write(&path, "OAUDIO6\n0.500\n-\ntrue\ntrue\nfalse\ntrue\ntrue\n").unwrap();
        let prefs = Preferences::load(&path);
        assert!(prefs.reset_bank_select);
        assert!(prefs.reset_volume);
        fs::write(&path, "OAUDIO6\n0.500\n-\ntrue\ntrue\nfalse\ntrue\nfalse\n").unwrap();
        let prefs = Preferences::load(&path);
        assert!(prefs.reset_bank_select);
        assert!(!prefs.reset_volume);
        assert!(!prefs.reset_all_sound_off);
        fs::write(
            &path,
            "OAUDIO7\n0.500\n-\ntrue\ntrue\nfalse\ntrue\nfalse\ntrue\n",
        )
        .unwrap();
        let prefs = Preferences::load(&path);
        assert!(prefs.reset_bank_select);
        assert!(!prefs.reset_volume);
        assert!(prefs.reset_all_sound_off);
        fs::write(
            &path,
            "OAUDIO7\n0.500\n-\ntrue\ntrue\nfalse\ntrue\ntrue\nfalse\n",
        )
        .unwrap();
        let prefs = Preferences::load(&path);
        assert!(prefs.reset_volume);
        assert!(!prefs.reset_all_sound_off);
        fs::write(
            &path,
            "OAUDIO8\n0.500\n-\ntrue\ntrue\nfalse\ntrue\nfalse\ntrue\ntrue\nfalse\n",
        )
        .unwrap();
        let prefs = Preferences::load(&path);
        assert!(prefs.reset_all_sound_off);
        assert!(prefs.reset_gm2);
        assert!(!prefs.reset_full_master_volume);
        let _ = fs::remove_file(path);
    }
    #[test]
    fn audit_regression_soundfont_retry_and_gain_precision() {
        let dir = std::env::temp_dir().join(format!("osyn-font-retry-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let prefs_path = dir.join("audio.tsv");
        let a = dir.join("a.sf2");
        let b = dir.join("b.sf2");
        let new = dir.join("new.sf2");
        for path in [&a, &b, &new] {
            fs::write(path, b"fixture").unwrap();
        }
        let initial = Preferences {
            soundfont: Some(a.clone()),
            gain: 0.3456789,
            ..Default::default()
        };
        initial.save(&prefs_path).unwrap();
        let mut other = Preferences::load_stored(&prefs_path);
        other.allow_sysex = true;
        other.save_changes(&prefs_path, &initial).unwrap();
        assert_eq!(Preferences::load_stored(&prefs_path).gain, initial.gain);
        fs::remove_file(&a).unwrap();
        let baseline = Preferences::load_stored(&prefs_path).soundfont;
        assert_eq!(baseline, Some(a.clone()));
        fs::write(&prefs_path, "corrupt").unwrap();
        assert!(Preferences::save_soundfont(&prefs_path, &baseline, &new).is_err());
        fs::write(&prefs_path, other.encode().unwrap()).unwrap();
        Preferences::save_soundfont(&prefs_path, &baseline, &new).unwrap();
        assert_eq!(
            Preferences::load_stored(&prefs_path).soundfont,
            Some(new.clone())
        );
        assert!(Preferences::load_stored(&prefs_path).allow_sysex);
        Preferences::save_soundfont(&prefs_path, &Some(new), &b).unwrap();
        fs::remove_file(&b).unwrap();
        assert!(Preferences::save_soundfont(&prefs_path, &baseline, &a).is_err());
        fs::write(&a, b"fixture").unwrap();
        assert!(Preferences::save_soundfont(&prefs_path, &baseline, &a).is_err());
        assert_eq!(Preferences::load_stored(&prefs_path).soundfont, Some(b));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn custom_soundfonts_are_validated_and_round_trip() {
        let dir = std::env::temp_dir().join(format!("osynth-font-prefs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let font = dir.join("piano ç.sf2");
        fs::write(&font, b"test-fixture").unwrap();
        assert!(Preferences::valid_soundfont(&font));
        assert!(!Preferences::valid_soundfont(Path::new("/no/such.sf2")));
        assert!(!Preferences::valid_soundfont(&dir.join("bad.sh")));
        let file = dir.join("audio.tsv");
        let prefs = Preferences {
            gain: 0.4,
            soundfont: Some(font.clone()),
            allow_sysex: true,
            allow_bank_select: true,
            allow_program_change: false,
            reset_bank_select: true,
            reset_volume: true,
            reset_all_sound_off: true,
            reset_gm2: true,
            reset_full_master_volume: true,
        };
        prefs.save(&file).unwrap();
        assert_eq!(Preferences::load(&file), prefs);
        fs::remove_file(font).unwrap();
        assert_eq!(Preferences::load(&file).soundfont, None);
        let _ = fs::remove_dir_all(dir);
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Regression tests for preference formats, including exact encoding, file paths, three-way
//! merging, conflict rejection without writes and preservation of unreadable files.
use std::fs;
use std::path::{Path, PathBuf};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("osyn-pref-formats-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

/// Never overwrite an unreadable file or unknown format version.
fn assert_preserved(path: &Path, save: impl FnOnce(&Path) -> std::io::Result<()>) {
    fs::write(path, "OSFUTURE9\nopaque\n").unwrap();
    assert!(save(path).is_err());
    assert_eq!(text(path), "OSFUTURE9\nopaque\n");
}

fn legacy_state_file(name: &str) -> PathBuf {
    crate::app_paths::state_home()
        .unwrap()
        .join("open-synthesia")
        .join("scores.tsv")
        .with_file_name(name)
}

#[test]
fn preference_paths_are_unchanged() {
    let cases: [(PathBuf, &str); 17] = [
        (crate::cursor::Preferences::default_path(), "cursor.tsv"),
        (crate::theme_choice::default_path(), "theme.tsv"),
        (
            crate::keyboard_zoom::Zoom::default_path(),
            "keyboard-zoom.tsv",
        ),
        (crate::musicxml_prefs::default_path(), "musicxml-prefs.tsv"),
        (
            crate::free_play_settings::Settings::default_path(),
            "free_play_settings.tsv",
        ),
        (
            crate::global_instrument::Settings::path(),
            "global-instrument.tsv",
        ),
        (
            crate::clean_expression::Preference::global_path(),
            "clean-expression.tsv",
        ),
        (crate::midi_prefs::Mode::default_path(), "midi_input.tsv"),
        (crate::window_state::Geometry::state_path(), "window.tsv"),
        (
            crate::melody_concurrent::Preference::path(),
            "melody-concurrent.tsv",
        ),
        (
            crate::library_sort::Preferences::default_path(),
            "library-sort.tsv",
        ),
        (
            crate::loop_settings::Settings::default_path(),
            "loop_settings.tsv",
        ),
        (crate::metronome::Settings::default_path(), "metronome.tsv"),
        (crate::audio_prefs::Preferences::default_path(), "audio.tsv"),
        (
            crate::midi_devices::Profiles::default_path(),
            "midi_devices.tsv",
        ),
        (
            crate::library_feedback::Store::default_path(),
            "library-feedback.tsv",
        ),
        (
            crate::diagnostic_log::DiagnosticLog::default_path(),
            "diagnostics.log",
        ),
    ];
    for (path, name) in cases {
        assert_eq!(path, legacy_state_file(name), "{name}");
    }
    use sha2::{Digest, Sha256};
    assert_eq!(
        crate::clean_expression::Preference::song_path("a.mid"),
        legacy_state_file("clean-expression").join(format!("{:x}.tsv", Sha256::digest(b"a.mid")))
    );
}

#[test]
fn cursor_bytes_and_merge() {
    use crate::cursor::Preferences;
    let dir = Scratch::new("cursor");
    let path = dir.file("cursor.tsv");
    let off = Preferences { auto_hide: false };
    off.save_changes(&path, &Preferences::default()).unwrap();
    assert_eq!(text(&path), "OSCUR1\n0\n");
    Preferences::default().save_changes(&path, &off).unwrap();
    assert_eq!(text(&path), "OSCUR1\n1\n");
    // If the value is unchanged, retain another window's update.
    fs::write(&path, "OSCUR1\n0\n").unwrap();
    Preferences::default()
        .save_changes(&path, &Preferences::default())
        .unwrap();
    assert_eq!(text(&path), "OSCUR1\n0\n");
    assert_eq!(Preferences::load(&path), off);
    assert_preserved(&path, |p| off.save_changes(p, &Preferences::default()));
    assert_eq!(Preferences::load(&path), Preferences::default());
}

#[test]
fn theme_bytes_and_merge() {
    use crate::theme_choice as theme;
    let dir = Scratch::new("theme");
    let path = dir.file("theme.tsv");
    theme::save_changes(&path, "", "Tangerine").unwrap();
    assert_eq!(text(&path), "OSTHEME1\tTangerine\n");
    theme::save_changes(&path, "Tangerine", "Classique").unwrap();
    assert_eq!(text(&path), "OSTHEME1\tClassique\n");
    fs::write(&path, "OSTHEME1\tSynthesia Classic\n").unwrap();
    assert_eq!(theme::load(&path), "Classique");
    theme::save_changes(&path, "Classique", "").unwrap();
    assert_eq!(text(&path), "OSTHEME1\t\n");
    assert_eq!(theme::load(&path), "");
    // Conflict: another window selected Tangerine.
    fs::write(&path, "OSTHEME1\tTangerine\n").unwrap();
    assert!(theme::save_changes(&path, "", "Classique").is_err());
    assert_eq!(text(&path), "OSTHEME1\tTangerine\n");
    assert!(theme::save_changes(&path, "", "Inconnu").is_err());
    assert_eq!(text(&path), "OSTHEME1\tTangerine\n");
    assert_preserved(&path, |p| theme::save_changes(p, "", "Tangerine"));
}

#[test]
fn keyboard_zoom_bytes_and_merge() {
    use crate::keyboard_zoom::{Mode, Zoom};
    let dir = Scratch::new("zoom");
    let path = dir.file("keyboard-zoom.tsv");
    let custom = Zoom {
        mode: Mode::Custom,
        low: 36,
        high: 84,
    };
    custom.save_changes(&path, &Zoom::default()).unwrap();
    assert_eq!(text(&path), "OSZOOM1\nCustom\n36\n84\n");
    let mine = Zoom {
        mode: Mode::MyNotes,
        ..custom
    };
    mine.save_changes(&path, &custom).unwrap();
    assert_eq!(text(&path), "OSZOOM1\nYouPlay\n36\n84\n");
    assert_eq!(Zoom::read_valid(&path), Some(mine));
    // Whole-value preferences reject concurrent changes as conflicts.
    assert!(Zoom::default().save_changes(&path, &custom).is_err());
    assert_eq!(text(&path), "OSZOOM1\nYouPlay\n36\n84\n");
    // Reject invalid encoding without writing.
    let invalid = Zoom {
        mode: Mode::Custom,
        low: 90,
        high: 40,
    };
    assert!(invalid.save_changes(&path, &mine).is_err());
    assert_eq!(text(&path), "OSZOOM1\nYouPlay\n36\n84\n");
    assert_preserved(&path, |p| custom.save_changes(p, &Zoom::default()));
    assert_eq!(Zoom::read_valid(&path), None);
    assert_eq!(Zoom::load(&path), Zoom::default());
}

#[test]
fn musicxml_bytes() {
    use crate::musicxml_prefs::Preferences;
    let dir = Scratch::new("musicxml");
    let path = dir.file("musicxml-prefs.tsv");
    let prefs = Preferences {
        split_voices: true,
        distribute_track_channels: false,
    };
    prefs.save(&path).unwrap();
    assert_eq!(
        text(&path),
        "OSMXML1\tsplit_voices=1\tdistribute_track_channels=0\n"
    );
    assert_eq!(Preferences::load(&path), prefs);
    Preferences::DEFAULT.save(&path).unwrap();
    assert_eq!(
        text(&path),
        "OSMXML1\tsplit_voices=0\tdistribute_track_channels=1\n"
    );
    assert_preserved(&path, |p| prefs.save(p));
}

#[test]
fn free_play_bytes_and_merge() {
    use crate::free_play_settings::Settings;
    let dir = Scratch::new("freeplay");
    let path = dir.file("free_play_settings.tsv");
    let fast = Settings::from_factor(2.);
    fast.save_changes(&path, &Settings::default()).unwrap();
    assert_eq!(text(&path), "OFREEPLAY1\n8\n");
    let slow = Settings::from_factor(0.25);
    // Conflict: the stored value matches neither the old nor the new value.
    let err = slow.save_changes(&path, &Settings::default()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Tempo modifié dans une autre fenêtre ; rouvrez la fenêtre."
    );
    assert_eq!(text(&path), "OFREEPLAY1\n8\n");
    slow.save_changes(&path, &fast).unwrap();
    assert_eq!(text(&path), "OFREEPLAY1\n1\n");
    assert_preserved(&path, |p| fast.save_changes(p, &Settings::default()));
}

#[test]
fn global_instrument_bytes_and_field_merge() {
    use crate::global_instrument::Settings;
    let dir = Scratch::new("global");
    let path = dir.file("global-instrument.tsv");
    let on = Settings {
        enabled: true,
        program: 40,
    };
    on.save(&path, Settings::default()).unwrap();
    assert_eq!(text(&path), "OGM1\n1\n40\n");
    // Another window changes the program while this window changes only activation; preserve both
    // updates.
    fs::write(&path, "OGM1\n1\n12\n").unwrap();
    Settings {
        enabled: false,
        program: 40,
    }
    .save(&path, on)
    .unwrap();
    assert_eq!(text(&path), "OGM1\n0\n12\n");
    // Reject concurrent changes to the same field.
    assert!(
        Settings {
            enabled: false,
            program: 7,
        }
        .save(&path, on)
        .is_err()
    );
    assert_eq!(text(&path), "OGM1\n0\n12\n");
    assert_preserved(&path, |p| on.save(p, Settings::default()));
}

#[test]
fn clean_expression_bytes_and_merge() {
    use crate::clean_expression::Preference;
    let dir = Scratch::new("clean");
    let path = dir.file("clean-expression.tsv");
    Preference(true).save(&path, Preference(false)).unwrap();
    assert_eq!(text(&path), "OSEX1\t1\n");
    Preference(false).save(&path, Preference(true)).unwrap();
    assert_eq!(text(&path), "OSEX1\t0\n");
    fs::write(&path, "OSEX1\t1\n").unwrap();
    // The displayed value is stale but the desired value is already stored; no write needed.
    Preference(false).save(&path, Preference(false)).unwrap();
    assert_eq!(text(&path), "OSEX1\t1\n");
    assert!(Preference(true).save(&path, Preference(false)).is_ok());
    fs::write(&path, "OSEX1\t0\n").unwrap();
    assert!(Preference(false).save(&path, Preference(true)).is_ok());
    assert_eq!(text(&path), "OSEX1\t0\n");
    assert_preserved(&path, |p| Preference(true).save(p, Preference(false)));
}

#[test]
fn midi_input_bytes_and_merge() {
    use crate::midi_prefs::Mode;
    let dir = Scratch::new("midi-input");
    let path = dir.file("midi_input.tsv");
    let named = Mode::Named("Clavier é".to_owned());
    named.save_changes(&path, &Mode::All).unwrap();
    assert_eq!(text(&path), "OMIDI1\nN\t436c617669657220c3a9\n");
    Mode::Disabled.save_changes(&path, &named).unwrap();
    assert_eq!(text(&path), "OMIDI1\nD\n");
    Mode::All.save_changes(&path, &Mode::Disabled).unwrap();
    assert_eq!(text(&path), "OMIDI1\nA\n");
    assert!(Mode::Disabled.save_changes(&path, &named).is_err());
    assert_eq!(text(&path), "OMIDI1\nA\n");
    let err = Mode::Named("a\nb".to_owned())
        .save_changes(&path, &Mode::All)
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(text(&path), "OMIDI1\nA\n");
    assert_preserved(&path, |p| Mode::Disabled.save_changes(p, &Mode::All));
}

#[test]
fn window_geometry_bytes() {
    use crate::window_state::Geometry;
    let dir = Scratch::new("window");
    let path = dir.file("window.tsv");
    Geometry {
        width: 1280,
        height: 720,
    }
    .save(&path)
    .unwrap();
    assert_eq!(text(&path), "1280 720\n");
    // The last window closed wins, without merging.
    fs::write(&path, "800 600\n").unwrap();
    Geometry {
        width: 1600,
        height: 900,
    }
    .save(&path)
    .unwrap();
    assert_eq!(text(&path), "1600 900\n");
    assert!(
        Geometry {
            width: 10,
            height: 10
        }
        .save(&path)
        .is_err()
    );
    assert_eq!(text(&path), "1600 900\n");
    assert_preserved(&path, |p| Geometry::default().save(p));
}

#[test]
fn melody_concurrent_bytes() {
    use crate::melody_concurrent::Preference;
    let dir = Scratch::new("concurrent");
    let path = dir.file("melody-concurrent.tsv");
    Preference(true).save(&path).unwrap();
    assert_eq!(text(&path), "OSCONCURRENT1\t1\n");
    Preference(false).save(&path).unwrap();
    assert_eq!(text(&path), "OSCONCURRENT1\t0\n");
    assert_eq!(Preference::read_valid(&path), Some(Preference(false)));
    assert_preserved(&path, |p| Preference(true).save(p));
    assert_eq!(Preference::read_valid(&path), None);
    assert_eq!(Preference::load(&path), Preference::default());
}

#[test]
fn library_sort_bytes_and_field_merge() {
    use crate::library_sort::Preferences;
    let dir = Scratch::new("library-sort");
    let path = dir.file("library-sort.tsv");
    let mut desired = Preferences::default();
    desired.cycle_column();
    desired.cycle_column();
    desired.toggle_direction();
    desired
        .save_changes(&path, &Preferences::default())
        .unwrap();
    assert_eq!(text(&path), "OSLS1\n2\n1\n");
    // Another window changes the column; this window changes only sort direction.
    fs::write(&path, "OSLS1\n4\n1\n").unwrap();
    let mut direction = desired;
    direction.toggle_direction();
    direction.save_changes(&path, &desired).unwrap();
    assert_eq!(text(&path), "OSLS1\n4\n0\n");
    let mut column = desired;
    column.cycle_column();
    assert!(column.save_changes(&path, &desired).is_err());
    assert_eq!(text(&path), "OSLS1\n4\n0\n");
    assert_preserved(&path, |p| desired.save_changes(p, &Preferences::default()));
}

#[test]
fn loop_settings_bytes_and_field_merge() {
    use crate::loop_settings::Settings;
    let dir = Scratch::new("loop-settings");
    let path = dir.file("loop_settings.tsv");
    let a = Settings {
        delay: 3,
        max_errors: 5,
    };
    a.save_changes(&path, &Settings::default()).unwrap();
    assert_eq!(text(&path), "OLOOPSET2\n3\n5\n");
    // Upgrade v1 to v2 while retaining the concurrent delay update.
    fs::write(&path, "OLOOPSET1\n7\n").unwrap();
    Settings {
        max_errors: 2,
        ..Settings::default()
    }
    .save_changes(&path, &Settings::default())
    .unwrap();
    assert_eq!(text(&path), "OLOOPSET2\n7\n2\n");
    assert!(
        Settings {
            delay: 1,
            max_errors: 2
        }
        .save_changes(&path, &a)
        .is_err()
    );
    assert_eq!(text(&path), "OLOOPSET2\n7\n2\n");
    let err = Settings {
        delay: 9,
        max_errors: 2,
    }
    .save_changes(
        &path,
        &Settings {
            delay: 7,
            max_errors: 2,
        },
    )
    .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(text(&path), "OLOOPSET2\n7\n2\n");
    assert_preserved(&path, |p| a.save_changes(p, &Settings::default()));
}

#[test]
fn metronome_bytes_and_field_merge() {
    use crate::metronome::Settings;
    let dir = Scratch::new("metronome");
    let path = dir.file("metronome.tsv");
    let defaults = Settings::default();
    let loud = Settings {
        velocity: 100,
        program: Some(12),
        latency_us: -5_000,
        ..defaults
    };
    loud.save_changes(&path, &defaults).unwrap();
    assert_eq!(text(&path), "OSMET3\n100\n0\n1\n0\n1\n9\n12\n-5000\n");
    // Preserve a concurrent speed update during v1 migration.
    fs::write(&path, "OSMET1\n100\n1\n1\n1\n").unwrap();
    let quiet = Settings {
        velocity: 50,
        ..loud
    };
    quiet.save_changes(&path, &loud).unwrap();
    assert_eq!(text(&path), "OSMET3\n50\n0\n1\n1\n1\n9\n-1\n0\n");
    assert!(
        Settings {
            velocity: 10,
            ..loud
        }
        .save_changes(&path, &loud)
        .is_err()
    );
    assert_eq!(text(&path), "OSMET3\n50\n0\n1\n1\n1\n9\n-1\n0\n");
    let err = Settings {
        channel: 16,
        ..quiet
    }
    .save_changes(
        &path,
        &Settings {
            double_speed: true,
            ..quiet
        },
    )
    .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(text(&path), "OSMET3\n50\n0\n1\n1\n1\n9\n-1\n0\n");
    assert_preserved(&path, |p| loud.save_changes(p, &defaults));
}

#[test]
fn audio_bytes_and_field_merge() {
    use crate::audio_prefs::Preferences;
    let dir = Scratch::new("audio");
    let path = dir.file("audio.tsv");
    let font = dir.file("Piano é.sf2");
    fs::write(&font, b"RIFF").unwrap();
    let defaults = Preferences::default();
    let desired = Preferences {
        gain: 0.5,
        allow_sysex: true,
        ..defaults.clone()
    };
    desired.save_changes(&path, &defaults).unwrap();
    assert_eq!(
        text(&path),
        "OAUDIO8\n0.500\n-\ntrue\nfalse\ntrue\nfalse\ntrue\nfalse\nfalse\nfalse\n"
    );
    // Preserve inherited values with more than three decimal places.
    let precise = Preferences {
        gain: 0.12345,
        ..desired.clone()
    };
    precise.save_changes(&path, &desired).unwrap();
    assert_eq!(
        text(&path),
        "OAUDIO8\n0.12345\n-\ntrue\nfalse\ntrue\nfalse\ntrue\nfalse\nfalse\nfalse\n"
    );
    Preferences::save_soundfont(&path, &None, &font).unwrap();
    let hex: String = font
        .to_str()
        .unwrap()
        .bytes()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        text(&path),
        format!("OAUDIO8\n0.12345\n{hex}\ntrue\nfalse\ntrue\nfalse\ntrue\nfalse\nfalse\nfalse\n")
    );
    // Upgrade OAUDIO1 to OAUDIO8 with default flags and preserve another window's SoundFont
    // selection.
    fs::write(&path, format!("OAUDIO1\n0.7\n{hex}\n")).unwrap();
    let toggled = Preferences {
        reset_gm2: true,
        ..defaults.clone()
    };
    toggled.save_changes(&path, &defaults).unwrap();
    assert_eq!(
        text(&path),
        format!("OAUDIO8\n0.700\n{hex}\nfalse\nfalse\ntrue\nfalse\ntrue\nfalse\ntrue\nfalse\n")
    );
    // Gain conflict.
    assert!(
        Preferences {
            gain: 0.9,
            ..defaults.clone()
        }
        .save_changes(&path, &defaults)
        .is_err()
    );
    // Reject a missing SoundFont before reading it.
    let err = Preferences {
        soundfont: Some(dir.file("absente.sf2")),
        ..defaults.clone()
    }
    .save_changes(&path, &defaults)
    .unwrap_err();
    assert_eq!(err.to_string(), "invalid SoundFont");
    let other = dir.file("Autre.sf2");
    fs::write(&other, b"RIFF").unwrap();
    let stored = text(&path);
    let err = Preferences::save_soundfont(&path, &None, &other).unwrap_err();
    assert_eq!(
        err.to_string(),
        "SoundFont modifiée dans une autre fenêtre ; rouvrez la fenêtre."
    );
    assert_eq!(text(&path), stored);
    assert_preserved(&path, |p| desired.save_changes(p, &defaults));
    assert_eq!(Preferences::load_stored(&path), defaults);
}

#[test]
fn midi_device_profile_bytes() {
    use crate::midi_devices::{DeviceSettings, Profiles};
    let dir = Scratch::new("midi-devices");
    let path = dir.file("midi_devices.tsv");
    let settings = DeviceSettings {
        volume: 80,
        low: 10,
        high: 100,
    };
    let profiles = Profiles::default()
        .update(&path, "Clavier é", settings)
        .unwrap();
    assert_eq!(profiles.get("Clavier é"), settings);
    assert_eq!(
        text(&path),
        "OMIDIDEV1\n436c617669657220c3a9\t80\t10\t100\n"
    );
    assert_preserved(&path, |p| {
        Profiles::default().update(p, "Autre", settings).map(|_| ())
    });
}

#[test]
fn library_feedback_bytes() {
    use crate::library_feedback::{Field, Store};
    let dir = Scratch::new("library-feedback");
    let path = dir.file("library-feedback.tsv");
    let mut store = Store::open(path.clone());
    store.set("/m/é.mid", Field::Rating, 75).unwrap();
    store.set("/m/é.mid", Field::Difficulty, 30).unwrap();
    assert_eq!(text(&path), "OSLIBRARY1\n2f6d2fc3a92e6d6964\t75\t30\n");
    let mut other = Store::open(path.clone());
    fs::write(&path, "OSFUTURE9\nopaque\n").unwrap();
    assert!(other.set("/m/é.mid", Field::Rating, 25).is_err());
    assert_eq!(text(&path), "OSFUTURE9\nopaque\n");
}

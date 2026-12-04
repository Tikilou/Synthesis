// SPDX-License-Identifier: AGPL-3.0-only
//! Regression tests.

use super::*;

use crate::midi::Command;
fn song() -> Song {
    let note = |track, channel, pitch| Note {
        source_order: None,
        track,
        channel,
        pitch,
        velocity: 100,
        start: 0.,
        end: 1.,
    };
    Song {
        name: "test".into(),
        metadata: Vec::new(),
        notes: vec![
            note(0, 0, 60),
            note(1, 0, 48),
            note(1, 1, 72),
            note(2, 9, 35),
        ],
        commands: vec![],
        duration: 2.,
        ppq: 480,
        tracks: 3,
    }
}
#[test]
fn instrument_volume_persists_without_changing_original_notes() {
    let dir = std::env::temp_dir().join(format!("osyn-volume-{}", std::process::id()));
    let score = song();
    let part = Part {
        track: 0,
        channel: 0,
    };
    let other = Part {
        track: 1,
        channel: 0,
    };
    let mut a = Assignments::load("volume.mid", &score, &dir);
    a.set_volume(part, 37, &score).unwrap();
    let mut a = Assignments::load("volume.mid", &score, &dir);
    assert_eq!(a.volume(part, None), 37);
    assert_eq!(a.volume(other, None), 100);
    let rendered = a.audible_song(&score);
    let channel = rendered
        .notes
        .iter()
        .find(|n| n.pitch == 60)
        .unwrap()
        .channel;
    assert_ne!(
        channel,
        rendered
            .notes
            .iter()
            .find(|n| n.pitch == 48)
            .unwrap()
            .channel
    );
    assert!(rendered.notes.iter().all(|n| n.velocity == 100));
    assert!(rendered.commands.iter().any(|e| e.command
        == (Command::Controller {
            channel,
            controller: 7,
            value: 37
        })));
    a.set_volume(part, 0, &score).unwrap();
    assert!(!a.audible_song(&score).notes.iter().any(|n| n.pitch == 60));
    a.set_volume(part, 100, &score).unwrap();
    assert_eq!(a.audible_song(&score).notes.len(), score.notes.len());
    assert_eq!(
        Assignments::load("volume.mid", &score, &dir).volume(part, None),
        100
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn automatic_colors_and_percussion_are_independent_and_persist() {
    let dir = std::env::temp_dir().join(format!("osyn-auto-percussion-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let score = song();
    let mut a = Assignments::load("auto-drum.mid", &score, &dir);
    let parts = a.list();
    for (i, (p, role)) in parts.iter().enumerate() {
        assert_eq!(a.color_index(*p), None);
        assert_eq!(a.effective_color_index(*p, *role), Some(i as u8));
        assert_eq!(a.native_card_palettes(&score)[p].primary, i as u8);
    }
    a.set_color_index(parts[1].0, Some(5)).unwrap();
    a.set(parts[0].0, Role::Left).unwrap();
    assert_eq!(a.effective_color_index(parts[0].0, Role::Left), None);
    assert_eq!(
        a.effective_color_index(parts[1].0, Role::Unassigned),
        Some(5)
    );
    assert_eq!(a.audible_song(&score).notes.len(), 4);
    a.toggle_percussion().unwrap();
    assert!(!a.percussion_enabled());
    assert!(a.audible_song(&score).notes.iter().all(|n| n.channel != 9));
    assert!(
        a.backing(&score, 0, Hand::Left)
            .notes
            .iter()
            .all(|n| n.channel != 9)
    );
    let mut reopened = Assignments::load("auto-drum.mid", &score, &dir);
    assert!(!reopened.percussion_enabled());
    assert_eq!(reopened.color_index(parts[1].0), Some(5));
    reopened.toggle_percussion().unwrap();
    assert_eq!(reopened.audible_song(&score).notes.len(), 4);
    assert!(Assignments::load("auto-drum.mid", &score, &dir).percussion_enabled());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn audit_regression_part_settings_conflict() {
    let dir = std::env::temp_dir().join(format!("osynth-audit-parts-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let score = song();
    let p = Part {
        track: 0,
        channel: 0,
    };
    let q = Part {
        track: 1,
        channel: 0,
    };
    let mut a = Assignments::load("song", &score, &dir);
    let mut b = Assignments::load("song", &score, &dir);
    a.set(p, Role::Left).unwrap();
    assert!(b.set(q, Role::Right).is_err());
    assert_eq!(b.role(q), Some(Role::Unassigned));
    assert_eq!(
        Assignments::load("song", &score, &dir).role(p),
        Some(Role::Left)
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn original_card_preview_selects_channels_and_mixed_label() {
    let slots = [2, 4, 5];
    let cases = [
        ([false, false, false], [6, 6, 6]),
        ([true, false, false], [2, 2, 2]),
        ([false, true, false], [4, 4, 4]),
        ([false, false, true], [5, 5, 5]),
        ([true, true, false], [4, 4, 2]),
        ([true, false, true], [5, 2, 5]),
        ([false, true, true], [5, 4, 5]),
        ([true, true, true], [5, 4, 5]),
    ];
    for (flags, expected) in cases {
        let s = NativeCardPalette::from_native_counts(slots, flags[0], flags[1], flags[2]);
        assert_eq!([s.primary, s.compare_a, s.compare_b], expected);
        assert_eq!(s.has_single_color(), expected[1] == expected[2]);
    }
}

#[test]
fn card_palette_cache_tracks_role_split_and_saved_colors() {
    let mut score = song();
    score.notes.push(Note {
        pitch: 84,
        ..score.notes[0].clone()
    });
    let dir = std::env::temp_dir().join(format!("osyn-native-card-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let part = Part {
        track: 0,
        channel: 0,
    };
    let mut a = Assignments::load("native-card", &score, &dir);
    a.set(part, Role::Background).unwrap();
    a.set_color_index(part, Some(2)).unwrap();
    a.set_hand_colors(part, 4, 5).unwrap();
    let first = a.native_card_palettes(&score);
    assert_eq!(first.get(&part).unwrap().primary, 2);
    assert!(first.get(&part).unwrap().has_single_color());
    a.split_with_roles(part, 0., 60, Role::Left, Role::Right)
        .unwrap();
    let mixed = a.native_card_palettes(&score);
    let mix = mixed.get(&part).unwrap();
    assert_eq!([mix.primary, mix.compare_a, mix.compare_b], [5, 4, 5]);
    assert!(!mix.has_single_color());
    assert_eq!(mix.categories, [false, true, true, false]);
    // The original per-part settings format is unchanged after reload.
    let restored = Assignments::load("native-card", &score, &dir);
    assert_eq!(mixed, restored.native_card_palettes(&score));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn native_palette_selector_replays_all_sixteen_category_combinations() {
    for bits in 0..16u8 {
        let mode = NativePaletteMode::from_category_presence(
            bits & 1 != 0,
            bits & 2 != 0,
            bits & 4 != 0,
            bits & 8 != 0,
        );
        let expected = match bits {
            1 => NativePaletteMode::Background,
            2 => NativePaletteMode::Left,
            4 => NativePaletteMode::Right,
            _ => NativePaletteMode::Custom,
        };
        assert_eq!(mode, expected, "native category mask {bits:04b}");
        assert_eq!(
            mode.native_selector(),
            match expected {
                NativePaletteMode::Background => 0,
                NativePaletteMode::Left => 1,
                NativePaletteMode::Right => 2,
                NativePaletteMode::Custom => 4,
            }
        );
        assert_eq!(
            mode.columns(),
            match expected {
                NativePaletteMode::Background => &[0][..],
                NativePaletteMode::Left => &[1][..],
                NativePaletteMode::Right => &[2][..],
                NativePaletteMode::Custom => &[0, 1, 2][..],
            }
        );
    }
}

#[test]
fn native_palette_mode_counts_actual_notes_after_each_role_change() {
    let dir = std::env::temp_dir().join(format!("osyn-color-categories-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let score = song();
    let part = Part {
        track: 0,
        channel: 0,
    };
    let mut a = Assignments::load("native-color-mode.mid", &score, &dir);
    assert_eq!(
        a.native_palette_mode(part, &score),
        Some(NativePaletteMode::Custom)
    );
    for (role, expected) in [
        (Role::Background, NativePaletteMode::Background),
        (Role::Left, NativePaletteMode::Left),
        (Role::Right, NativePaletteMode::Right),
        (Role::Both, NativePaletteMode::Custom),
        (Role::Discard, NativePaletteMode::Custom),
        (Role::Unassigned, NativePaletteMode::Custom),
    ] {
        a.set(part, role).unwrap();
        assert_eq!(a.native_palette_mode(part, &score), Some(expected));
    }
    a.set(part, Role::Left).unwrap();
    a.split_with_roles(part, 0., 60, Role::Left, Role::Right)
        .unwrap();
    // A single note at threshold 60 remains entirely left.
    assert_eq!(
        a.native_palette_mode(part, &score),
        Some(NativePaletteMode::Left)
    );
    let mut second = score.clone();
    second.notes.push(Note {
        pitch: 84,
        ..score.notes[0].clone()
    });
    assert_eq!(
        a.native_palette_mode(part, &second),
        Some(NativePaletteMode::Custom)
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn explicit_hand_selection_never_guesses_pitch() {
    let d = std::env::temp_dir().join(format!("osynth-part-filter-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let s = song();
    let mut a = Assignments::load("music.mid", &s, &d);
    assert_eq!(a.count(), 3); // no percussion
    assert_eq!(a.filtered(&s, 1, Hand::Both).notes.len(), 2);
    assert_eq!(a.filtered(&s, 1, Hand::Left).notes.len(), 0);
    a.set(
        Part {
            track: 1,
            channel: 0,
        },
        Role::Left,
    )
    .unwrap();
    a.set(
        Part {
            track: 1,
            channel: 1,
        },
        Role::Right,
    )
    .unwrap();
    assert_eq!(a.filtered(&s, 1, Hand::Left).notes[0].pitch, 48);
    assert_eq!(a.filtered(&s, 1, Hand::Right).notes[0].pitch, 72);
    assert_eq!(a.backing(&s, 1, Hand::Left).notes.len(), 3);
    assert_eq!(
        Assignments::load("music.mid", &s, &d).role(Part {
            track: 1,
            channel: 1
        }),
        Some(Role::Right)
    );
    assert_eq!(
        Assignments::load("other.mid", &s, &d).role(Part {
            track: 1,
            channel: 1
        }),
        Some(Role::Unassigned)
    );
    let _ = fs::remove_dir_all(d);
}
#[test]
fn custom_split_and_mute_commit_together_and_rollback_on_save_failure() {
    let dir = std::env::temp_dir().join(format!("osyn-split-atomic-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let score = song();
    let part = Part {
        track: 1,
        channel: 0,
    };
    let mut parts = Assignments::load("split-transaction.mid", &score, &dir);
    parts.set(part, Role::Both).unwrap();
    let valid_path = parts.path.clone();
    let original = fs::read(&valid_path).unwrap();

    // Neither the split nor the mute may leak into memory or disk.
    parts.path = PathBuf::from("/proc/opensynthesia-split-transaction.tsv");
    assert!(
        parts
            .split_with_roles_and_audible(part, 0.5, 60, Role::Left, Role::Discard, false)
            .is_err()
    );
    assert_eq!(parts.split_rule(part), None);
    assert!(parts.audible(part));
    parts.path = valid_path.clone();
    assert_eq!(fs::read(&valid_path).unwrap(), original);

    parts
        .split_with_roles_and_audible(part, 0.5, 60, Role::Left, Role::Discard, false)
        .unwrap();
    assert_eq!(parts.split_rule(part).unwrap().from_ms, 500);
    assert!(!parts.audible(part));
    let saved = fs::read_to_string(&valid_path).unwrap();
    assert!(saved.contains("\nM\t1\t0\t1\n"));
    assert!(saved.contains("\nS\t1\t0\t500\t60\tL\tD\n"));

    // A failed second commit must preserve both the existing rule and mute.
    let previous_rule = parts.split_rule(part);
    parts.path = PathBuf::from("/proc/opensynthesia-split-transaction.tsv");
    assert!(
        parts
            .split_with_roles_and_audible(part, 1.0, 67, Role::Right, Role::Background, true)
            .is_err()
    );
    assert_eq!(parts.split_rule(part), previous_rule);
    assert!(!parts.audible(part));
    parts.path = valid_path.clone();
    assert_eq!(fs::read_to_string(&valid_path).unwrap(), saved);

    parts
        .split_with_roles_and_audible(part, 1.0, 67, Role::Right, Role::Background, true)
        .unwrap();
    let reloaded = Assignments::load("split-transaction.mid", &score, &dir);
    assert_eq!(reloaded.split_rule(part), parts.split_rule(part));
    assert!(reloaded.audible(part));
    assert!(
        !fs::read_to_string(&valid_path)
            .unwrap()
            .contains("\nM\t1\t0\t1\n")
    );
    assert!(
        parts
            .split_with_roles_and_audible(part, f64::NAN, 60, Role::Left, Role::Right, false)
            .is_err()
    );
    assert_eq!(parts.split_rule(part), reloaded.split_rule(part));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn per_part_note_counts_ignore_drums_and_survive_role_changes() {
    let dir = std::env::temp_dir().join(format!("osynth-part-counts-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let song = song();
    let left = Part {
        track: 1,
        channel: 0,
    };
    let right = Part {
        track: 1,
        channel: 1,
    };
    let percussion = Part {
        track: 2,
        channel: 9,
    };
    let mut assignments = Assignments::load("counts.mid", &song, &dir);
    assert_eq!(assignments.note_count(left), Some(1));
    assert_eq!(assignments.note_count(right), Some(1));
    assert_eq!(assignments.note_count(percussion), None);
    assert_eq!(
        assignments.note_count(Part {
            track: 42,
            channel: 0
        }),
        None
    );
    assignments.set(left, Role::Left).unwrap();
    assignments
        .split_with_roles(left, 0.5, 61, Role::Left, Role::Right)
        .unwrap();
    assignments.toggle_audible(right).unwrap();
    assert_eq!(assignments.note_count(left), Some(1));
    assert_eq!(assignments.note_count(right), Some(1));
    let reloaded = Assignments::load("counts.mid", &song, &dir);
    assert_eq!(reloaded.note_count(left), Some(1));
    assert_eq!(reloaded.note_count(right), Some(1));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn large_midi_part_counts_equal_reference_scan_without_recalculation() {
    let dir = std::env::temp_dir().join(format!("osynth-part-many-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut song = song();
    song.notes = (0..60_000u32)
        .map(|index| Note {
            source_order: None,
            track: (index % 12) as u16,
            channel: (index % 10) as u8,
            pitch: 40 + (index % 45) as u8,
            velocity: 88,
            start: f64::from(index) * 0.005,
            end: f64::from(index) * 0.005 + 0.15,
        })
        .collect();
    song.duration = 301.;
    let assignments = Assignments::load("large-counts.mid", &song, &dir);
    for (part, _) in assignments.list() {
        let old_count = song
            .notes
            .iter()
            .filter(|note| Part::of(note) == part)
            .count();
        assert_eq!(assignments.note_count(part), Some(old_count));
    }
    assert_eq!(
        assignments
            .list()
            .iter()
            .map(|(part, _)| assignments.note_count(*part).unwrap())
            .sum::<usize>(),
        song.notes.iter().filter(|note| note.channel != 9).count(),
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn previews_keep_the_first_real_note_per_part_across_edits() {
    let dir = std::env::temp_dir().join(format!("osyn-preview-index-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut song = song();
    song.notes.push(Note {
        source_order: None,
        track: 1,
        channel: 0,
        pitch: 92,
        velocity: 100,
        start: 1.,
        end: 2.,
    });
    song.commands.extend([
        crate::midi::TimedCommand {
            source_order: None,
            at: 0.,
            track: 1,
            command: Command::Program {
                channel: 0,
                program: 31,
            },
        },
        crate::midi::TimedCommand {
            source_order: None,
            at: 0.3,
            track: 1,
            command: Command::Program {
                channel: 0,
                program: 62,
            },
        },
    ]);
    let part = Part {
        track: 1,
        channel: 0,
    };
    let mut a = Assignments::load("preview.mid", &song, &dir);
    assert_eq!(a.preview_pitch(part), Some(48));
    assert_eq!(
        a.preview_pitch(Part {
            track: 1,
            channel: 1
        }),
        Some(72)
    );
    assert_eq!(
        a.preview_pitch(Part {
            track: 2,
            channel: 9
        }),
        None
    );
    a.set(part, Role::Background).unwrap();
    a.toggle_audible(part).unwrap();
    a.split_from(part, 0.5, 60).unwrap();
    assert_eq!(a.preview_pitch(part), Some(48));
    assert_eq!(a.original_program(part), Some(31));
    assert_eq!(
        a.original_program(Part {
            track: 1,
            channel: 1
        }),
        Some(0)
    );
    assert_eq!(
        a.original_program(Part {
            track: 2,
            channel: 9
        }),
        None
    );
    assert_eq!(
        a.original_program(part),
        Some(crate::instrument_program::program_for_part(&song, part))
    );
    let after = Assignments::load("preview.mid", &song, &dir);
    assert_eq!(after.preview_pitch(part), Some(48));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn audio_in_place_matches_historical_copy_for_mute_roles_and_gm_presets() {
    let dir = std::env::temp_dir().join(format!("osyn-audio-owned-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut score = song();
    score.notes.push(Note {
        source_order: None,
        track: 3,
        channel: 0,
        pitch: 83,
        velocity: 110,
        start: 0.,
        end: 1.,
    });
    score.tracks = 4;
    let p = Part {
        track: 1,
        channel: 0,
    };
    let discarded = Part {
        track: 1,
        channel: 1,
    };
    let mut a = Assignments::load("audio-owned.mid", &score, &dir);
    a.set_program_index(p, Some(41), &score).unwrap();
    a.set(discarded, Role::Discard).unwrap();
    a.toggle_audible(Part {
        track: 3,
        channel: 0,
    })
    .unwrap();
    // Reproduce the historical clone + per-part scan + clone behavior,
    // independent of the new in-place/audio-filter implementation.
    let mut previous = score.clone();
    previous
        .notes
        .retain(|n| !a.muted.contains(&Part::of(n)) && a.note_role(n) != Some(Role::Discard));
    let selected: BTreeMap<Part, u8> = a
        .programs
        .iter()
        .filter(|(part, _)| previous.notes.iter().any(|n| Part::of(n) == **part))
        .map(|(part, preset)| (*part, *preset))
        .collect();
    let expected = crate::instrument_program::apply(&previous, &selected).unwrap_or(previous);
    let actual = a.audible_song(&score);
    assert_eq!(actual.notes, expected.notes);
    assert_eq!(actual.commands, expected.commands);
    let mut historical_backing = score.clone();
    historical_backing.notes.retain(|n| {
        if a.muted.contains(&Part::of(n)) {
            return false;
        }
        if n.channel == 9 {
            return true;
        }
        !(n.track == 1 && a.note_role(n).is_some_and(|r| r.playable(Hand::Right)))
            && a.note_role(n) != Some(Role::Discard)
    });
    let relevant: BTreeMap<Part, u8> = a
        .programs
        .iter()
        .filter(|(part, _)| {
            historical_backing
                .notes
                .iter()
                .any(|n| Part::of(n) == **part)
        })
        .map(|(part, preset)| (*part, *preset))
        .collect();
    let reference = crate::instrument_program::apply(&historical_backing, &relevant)
        .unwrap_or(historical_backing);
    let backing = a.backing(&score, 1, Hand::Right);
    assert_eq!(backing.notes, reference.notes);
    assert_eq!(backing.commands, reference.commands);
    assert_eq!(a.preview_pitch(p), Some(48));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn cached_original_program_uses_channel_state_at_first_attack() {
    let dir = std::env::temp_dir().join(format!("osyn-part-patch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut song = song();
    song.notes = vec![
        Note {
            track: 0,
            channel: 0,
            pitch: 60,
            velocity: 90,
            start: 1.0,
            end: 3.0,
            source_order: None,
        },
        Note {
            track: 1,
            channel: 0,
            pitch: 67,
            velocity: 90,
            start: 2.0,
            end: 3.0,
            source_order: None,
        },
    ];
    song.commands = vec![
        crate::midi::TimedCommand {
            source_order: None,
            at: 0.5,
            track: 2,
            command: Command::Program {
                channel: 0,
                program: 30,
            },
        },
        crate::midi::TimedCommand {
            source_order: None,
            at: 1.5,
            track: 0,
            command: Command::Program {
                channel: 0,
                program: 40,
            },
        },
        crate::midi::TimedCommand {
            source_order: None,
            at: 2.5,
            track: 1,
            command: Command::Program {
                channel: 0,
                program: 50,
            },
        },
    ];
    song.duration = 4.0;
    let assignments = Assignments::load("channel-patch.mid", &song, &dir);
    let first = Part {
        track: 0,
        channel: 0,
    };
    let second = Part {
        track: 1,
        channel: 0,
    };
    assert_eq!(assignments.original_program(first), Some(30));
    assert_eq!(assignments.original_program(second), Some(40));
    assert_eq!(
        assignments.original_program(first),
        Some(crate::instrument_program::program_for_part(&song, first))
    );
    assert_eq!(
        assignments.original_program(second),
        Some(crate::instrument_program::program_for_part(&song, second))
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn auto_colors_restore_palette_without_erasing_the_song_configuration() {
    let dir = std::env::temp_dir().join(format!("osyn-autocolor-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let song = song();
    let part = Part {
        track: 1,
        channel: 0,
    };
    let mut config = Assignments::load("auto-color.mid", &song, &dir);
    config.set(part, Role::Left).unwrap();
    config.set_color_index(part, Some(4)).unwrap();
    config.set_program_index(part, Some(9), &song).unwrap();
    config.toggle_audible(part).unwrap();
    config
        .split_with_roles(part, 0.4, 60, Role::Left, Role::Right)
        .unwrap();
    let file = config.path.clone();
    config.path = PathBuf::from("/proc/opensynthesia-invalid-colors.tsv");
    assert!(config.auto_colors(&song).is_err());
    assert_eq!(
        config.color_index(part),
        Some(4),
        "failed writes must roll back"
    );
    config.path = file;
    config.auto_colors(&song).unwrap();
    assert_eq!(config.color_index(part), None);
    assert_eq!(config.role(part), Some(Role::Left));
    assert_eq!(config.program_index(part), Some(9));
    assert!(!config.audible(part));
    assert_eq!(config.split_rule(part).unwrap().threshold, 60);
    let restarted = Assignments::load("auto-color.mid", &song, &dir);
    assert_eq!(restarted.color_index(part), None);
    assert_eq!(restarted.role(part), Some(Role::Left));
    assert_eq!(restarted.program_index(part), Some(9));
    assert!(!restarted.audible(part));
    assert_eq!(restarted.split_rule(part).unwrap().threshold, 60);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn oversized_settings_cannot_be_saved_then_silently_dropped_on_reload() {
    let dir = std::env::temp_dir().join(format!("osyn-large-parts-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let score = song();
    let identity = "s".repeat(8192);
    let mut parts = Assignments::load(&identity, &score, &dir);
    let target = Part {
        track: 0,
        channel: 0,
    };
    assert!(parts.set(target, Role::Left).is_err());
    assert_eq!(parts.role(target), Some(Role::Unassigned));
    assert!(!parts.path.exists());
    assert!(parts.gestures.is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn native_split_gesture_is_local_ordered_persistent_and_atomic() {
    let dir = std::env::temp_dir().join(format!("osyn-split-gesture-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut song = song();
    song.notes = vec![
        Note {
            source_order: None,
            track: 0,
            channel: 0,
            pitch: 48,
            velocity: 100,
            start: 0.5,
            end: 0.8,
        },
        Note {
            source_order: None,
            track: 0,
            channel: 0,
            pitch: 72,
            velocity: 100,
            start: 0.5,
            end: 0.8,
        },
        Note {
            source_order: None,
            track: 0,
            channel: 0,
            pitch: 72,
            velocity: 100,
            start: 1.5,
            end: 1.8,
        },
        Note {
            source_order: None,
            track: 1,
            channel: 0,
            pitch: 72,
            velocity: 100,
            start: 0.5,
            end: 0.8,
        },
    ];
    let part = Part {
        track: 0,
        channel: 0,
    };
    let mut parts = Assignments::load("gesture-song.mid", &song, &dir);
    parts
        .split_with_roles(part, 0., 60, Role::Background, Role::Discard)
        .unwrap();
    let stroke = NativeStroke {
        start_us: 400_000,
        end_us: 1_100_000,
        start_x: 0.5,
        end_x: 0.5,
    };
    let preview: Vec<_> = song
        .notes
        .iter()
        .filter(|n| Part::of(n) == part)
        .map(|n| parts.preview_split_role(n, 0., 60, Role::Left, Role::Right, Some(stroke)))
        .collect();
    parts
        .paint_native_stroke(part, stroke, Role::Left, Role::Right, false)
        .unwrap();
    assert_eq!(
        preview,
        song.notes
            .iter()
            .filter(|n| Part::of(n) == part)
            .map(|n| parts.note_role(n))
            .collect::<Vec<_>>()
    );
    assert!(parts.has_native_gesture(part));
    assert_eq!(parts.note_role(&song.notes[0]), Some(Role::Left));
    assert_eq!(parts.note_role(&song.notes[1]), Some(Role::Right));
    assert_eq!(parts.note_role(&song.notes[2]), Some(Role::Discard));
    assert_eq!(parts.note_role(&song.notes[3]), Some(Role::Unassigned));
    assert!(!parts.audible(part));
    let saved = fs::read_to_string(&parts.path).unwrap();
    assert!(saved.contains("\nG\t0\t0\t400000\t1100000\t500\t500\tL\tR\n"));
    let reloaded = Assignments::load("gesture-song.mid", &song, &dir);
    assert_eq!(reloaded.note_role(&song.notes[0]), Some(Role::Left));
    assert_eq!(reloaded.note_role(&song.notes[2]), Some(Role::Discard));
    assert!(!reloaded.audible(part));

    // Later paint affects only overlapping notes and supersedes earlier.
    parts
        .paint_native_stroke(part, stroke, Role::Discard, Role::Background, true)
        .unwrap();
    assert_eq!(parts.note_role(&song.notes[0]), Some(Role::Discard));
    assert_eq!(parts.note_role(&song.notes[1]), Some(Role::Background));
    assert_eq!(parts.note_role(&song.notes[2]), Some(Role::Discard));
    let previous = fs::read_to_string(&parts.path).unwrap();
    let real_path = parts.path.clone();
    parts.path = PathBuf::from("/proc/opensynthesia-native-stroke-fail.tsv");
    let error = parts.paint_native_stroke(part, stroke, Role::Left, Role::Right, false);
    assert!(error.is_err());
    assert_eq!(parts.note_role(&song.notes[0]), Some(Role::Discard));
    assert!(parts.audible(part));
    assert_eq!(fs::read_to_string(&real_path).unwrap(), previous);
    parts.path = real_path;
    parts.clear_split(part).unwrap();
    assert!(!parts.has_native_gesture(part));
    assert_eq!(parts.note_role(&song.notes[0]), Some(Role::Unassigned));
    assert!(parts.split_rule(part).is_none());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn native_auto_colors_cycle_six_then_switch_to_hand_palette() {
    let dir = std::env::temp_dir().join(format!("osyn-native-autocolor-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut score = song();
    score.notes = (0..8u16)
        .map(|track| Note {
            source_order: None,
            track,
            channel: 0,
            pitch: 48 + track as u8,
            velocity: 100,
            start: 0.,
            end: 1.,
        })
        .collect();
    // Percussion does not create an advanced instrument card.
    score.notes.push(Note {
        source_order: None,
        track: 8,
        channel: 9,
        pitch: 36,
        velocity: 100,
        start: 0.,
        end: 1.,
    });
    let mut parts = Assignments::load("native-auto.mid", &score, &dir);
    let background = Part {
        track: 1,
        channel: 0,
    };
    let discard = Part {
        track: 2,
        channel: 0,
    };
    parts.set(background, Role::Background).unwrap();
    parts.set(discard, Role::Discard).unwrap();

    // Native's role counters check left/right, not background/discard.
    parts.auto_colors(&score).unwrap();
    for track in 0..8u16 {
        assert_eq!(
            parts.color_index(Part { track, channel: 0 }),
            Some((track % 6) as u8)
        );
    }
    assert_eq!(parts.count(), 8);
    assert_eq!(parts.role(background), Some(Role::Background));
    assert_eq!(parts.role(discard), Some(Role::Discard));
    let reloaded = Assignments::load("native-auto.mid", &score, &dir);
    assert_eq!(
        reloaded.color_index(Part {
            track: 7,
            channel: 0
        }),
        Some(1)
    );

    // Persisted custom colors must be restored after a refused write.
    let original_path = parts.path.clone();
    parts.path = PathBuf::from("/proc/opensynthesia-native-auto-color.tsv");
    parts.set_color_index(background, Some(4)).unwrap_err();
    assert_eq!(parts.color_index(background), Some(1));
    parts.path = original_path;

    // The split affects autoColor only if a real note acquires a hand.
    parts
        .split_with_roles(background, 1.5, 127, Role::Left, Role::Discard)
        .unwrap();
    parts.auto_colors(&score).unwrap();
    assert_eq!(parts.color_index(background), Some(1));
    parts
        .split_with_roles(background, 0., 127, Role::Left, Role::Discard)
        .unwrap();
    parts.auto_colors(&score).unwrap();
    assert!((0..8u16).all(|track| parts.color_index(Part { track, channel: 0 }).is_none()));
    assert_eq!(parts.role(background), Some(Role::Background));
    assert!(parts.split_rule(background).is_some());
    let reloaded = Assignments::load("native-auto.mid", &score, &dir);
    assert_eq!(reloaded.color_index(background), None);
    assert!(reloaded.split_rule(background).is_some());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn three_native_color_channels_roundtrip_copy_and_failure_rollback() {
    let dir = std::env::temp_dir().join(format!("osyn-native-three-colors-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let song = song();
    let a = Part {
        track: 1,
        channel: 0,
    };
    let b = Part {
        track: 1,
        channel: 1,
    };
    let mut parts = Assignments::load("three-colors.mid", &song, &dir);
    assert_eq!(parts.color_slots(a), Some([6, 0, 1]));
    assert_eq!(
        parts.color_slots(Part {
            track: 99,
            channel: 0
        }),
        None
    );
    assert!(parts.set_hand_colors(a, 7, 1).is_err());
    parts.set_color_index(a, Some(3)).unwrap();
    parts.set_hand_colors(a, 4, 5).unwrap();
    assert_eq!(parts.color_slots(a), Some([3, 4, 5]));
    let reloaded = Assignments::load("three-colors.mid", &song, &dir);
    assert_eq!(reloaded.color_slots(a), Some([3, 4, 5]));
    assert_eq!(reloaded.color_slots(b), Some([6, 0, 1]));
    let original = fs::read_to_string(&parts.path).unwrap();
    assert!(original.contains("\nC\t1\t0\t3\n"));
    assert!(original.contains("\nV\t1\t0\t4\t5\n"));

    // Copy the full triplet rather than the primary channel alone.
    let save_path = parts.path.clone();
    parts.path = PathBuf::from("/proc/opensynthesia-native-three-copy.tsv");
    assert!(parts.copy_colors(a, b).is_err());
    assert_eq!(parts.color_slots(b), Some([6, 0, 1]));
    assert_eq!(fs::read_to_string(&save_path).unwrap(), original);
    parts.path = save_path.clone();
    parts.copy_colors(a, b).unwrap();
    assert_eq!(parts.color_slots(b), Some([3, 4, 5]));
    assert_eq!(
        Assignments::load("three-colors.mid", &song, &dir).color_slots(b),
        Some([3, 4, 5])
    );
    parts.set_color_index(a, None).unwrap();
    parts.set_hand_colors(a, 0, 1).unwrap();
    assert_eq!(parts.color_slots(a), Some([6, 0, 1]));

    // AutoColor resets all three slots without deleting roles.
    parts.set(a, Role::Left).unwrap();
    parts.auto_colors(&song).unwrap();
    assert_eq!(parts.color_slots(b), Some([6, 0, 1]));
    assert_eq!(parts.role(a), Some(Role::Left));
    let loaded = Assignments::load("three-colors.mid", &song, &dir);
    assert_eq!(loaded.color_slots(b), Some([6, 0, 1]));
    assert_eq!(loaded.role(a), Some(Role::Left));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn all_temporal_regions_survive_large_part_preview_sampling() {
    let dir = std::env::temp_dir().join(format!("osyn-preview-long-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut song = song();
    song.notes = (0..60_000)
        .map(|i| Note {
            source_order: None,
            track: 0,
            channel: 0,
            velocity: 100,
            pitch: 48 + (i % 24) as u8,
            start: i as f64 * 0.02,
            end: i as f64 * 0.02 + 0.015,
        })
        .collect();
    song.duration = 1200.;
    let assignments = Assignments::load("long-preview.mid", &song, &dir);
    let part = Part {
        track: 0,
        channel: 0,
    };
    let preview = assignments.split_preview(part);
    assert_eq!(assignments.note_count(part), Some(60_000));
    assert_eq!(preview.len(), SPLIT_PREVIEW_LIMIT);
    assert_eq!(preview.first().unwrap().start, 0.);
    assert_eq!(preview.last().unwrap().start, 1199.98);
    assert!(preview.windows(2).all(|pair| pair[0].start < pair[1].start));
    assert!(preview.iter().any(|note| note.start > 1100.));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn bad_input_cannot_assign_obsolete_channel() {
    let d = std::env::temp_dir().join(format!("osynth-part-invalid-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let s = song();
    let mut a = Assignments::load("a", &s, &d);
    assert!(
        a.set(
            Part {
                track: 999,
                channel: 10
            },
            Role::Right
        )
        .is_err()
    );
    a.set(
        Part {
            track: 0,
            channel: 0,
        },
        Role::Discard,
    )
    .unwrap();
    assert!(a.filtered(&s, 0, Hand::Both).notes.is_empty());
    assert!(!a.available(&s, 0, Hand::Both));
    let _ = fs::remove_dir_all(d);
}
#[test]
fn corrupted_records_and_obsolete_instrument_are_ignored() {
    let d = std::env::temp_dir().join(format!("osynth-parts-corrupt-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let s = song();
    let key = Part {
        track: 1,
        channel: 0,
    };
    let mut a = Assignments::load("song.mid", &s, &d);
    a.set(key, Role::Right).unwrap();
    fs::write(
        &a.path,
        format!(
            "OPART1\n{}\n1\t0\tL\n1\t55\tR\n0\t0\tHACK\n",
            encode("wrong.mid")
        ),
    )
    .unwrap();
    assert_eq!(
        Assignments::load("song.mid", &s, &d).role(key),
        Some(Role::Unassigned)
    );
    fs::write(
        &a.path,
        format!(
            "OPART1\n{}\n1\t0\tL\n1\t55\tR\n0\t0\tHACK\n",
            encode("song.mid")
        ),
    )
    .unwrap();
    assert_eq!(
        Assignments::load("song.mid", &s, &d).role(key),
        Some(Role::Left)
    );
    let mut shorter = song();
    shorter.notes.retain(|n| n.channel != 0);
    assert_eq!(Assignments::load("song.mid", &shorter, &d).role(key), None);
    let _ = fs::remove_dir_all(d);
}
#[test]
fn trained_hand_excludes_background_and_preserves_other_hand_backing() {
    let d = std::env::temp_dir().join(format!("osynth-parts-backing-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let s = song();
    let mut a = Assignments::load("test", &s, &d);
    a.set(
        Part {
            track: 1,
            channel: 0,
        },
        Role::Left,
    )
    .unwrap();
    a.set(
        Part {
            track: 1,
            channel: 1,
        },
        Role::Right,
    )
    .unwrap();
    a.set(
        Part {
            track: 0,
            channel: 0,
        },
        Role::Background,
    )
    .unwrap();
    let left = a.exercise_song(&s, Hand::Left);
    assert_eq!(
        left.notes.iter().map(|n| n.pitch).collect::<Vec<_>>(),
        vec![48]
    );
    let right = a.exercise_song(&s, Hand::Right);
    assert_eq!(
        right.notes.iter().map(|n| n.pitch).collect::<Vec<_>>(),
        vec![72]
    );
    let backing = a.backing(&s, 1, Hand::Left);
    assert_eq!(
        backing.notes.iter().map(|n| n.pitch).collect::<Vec<_>>(),
        vec![60, 72, 35]
    );
    let _ = fs::remove_dir_all(d);
}
#[test]
fn split_same_channel_after_cursor_preserves_earlier_notes_and_other_parts() {
    let dir = std::env::temp_dir().join(format!("osynth-split-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut song = song();
    song.duration = 4.;
    song.notes.push(Note {
        source_order: None,
        track: 1,
        channel: 0,
        pitch: 50,
        velocity: 100,
        start: 2.,
        end: 3.,
    });
    song.notes.push(Note {
        source_order: None,
        track: 1,
        channel: 0,
        pitch: 75,
        velocity: 100,
        start: 2.,
        end: 3.,
    });
    let part = Part {
        track: 1,
        channel: 0,
    };
    let mut a = Assignments::load("split.mid", &song, &dir);
    a.set(part, Role::Background).unwrap();
    a.split_from(part, 1.25, 60).unwrap();
    assert_eq!(a.note_role(&song.notes[1]), Some(Role::Background));
    assert_eq!(a.note_role(&song.notes[4]), Some(Role::Left));
    assert_eq!(a.note_role(&song.notes[5]), Some(Role::Right));
    assert_eq!(
        a.filtered(&song, 1, Hand::Left)
            .notes
            .iter()
            .map(|n| n.pitch)
            .collect::<Vec<_>>(),
        vec![50]
    );
    assert_eq!(a.filtered(&song, 1, Hand::Right).notes.len(), 1);
    // Melody must select exactly the same pitches as the historical
    // copied-song path when a persisted split changes roles mid-score.
    for hand in [Hand::Left, Hand::Right, Hand::Both] {
        let reference = crate::learning::Lesson::from_song(&a.exercise_song(&song, hand));
        let direct = crate::learning::Lesson::from_song_filtered(&song, |note| {
            a.note_role(note).is_some_and(|role| role.playable(hand))
        });
        assert_eq!(reference.is_some(), direct.is_some());
        let (Some(reference), Some(direct)) = (reference, direct) else {
            continue;
        };
        assert_eq!(reference.track(), direct.track());
        assert_eq!(reference.track_count(), direct.track_count());
        assert_eq!(reference.steps_total(), direct.steps_total());
        assert_eq!(reference.expected(), direct.expected());
    }
    // The new borrowed-note rhythm builder must honor the same persisted
    // split threshold and time as the older copied Song projection.
    for hand in [Hand::Left, Hand::Right, Hand::Both] {
        let old = crate::rhythm::RhythmPractice::new_in_range(
            &a.filtered(&song, 1, hand),
            1,
            1.,
            Some((1.25, 3.5)),
        );
        let direct = crate::rhythm::RhythmPractice::new_in_range_filtered(
            &song,
            1,
            1.,
            Some((1.25, 3.5)),
            |note| a.note_role(note).is_some_and(|role| role.playable(hand)),
        );
        assert_eq!(direct.expected_count(), old.expected_count());
        assert_eq!(direct.next_pitches(), old.next_pitches());
        assert_eq!(
            direct.expected_count(),
            if hand == Hand::Both { 2 } else { 1 }
        );
    }
    let restarted = Assignments::load("split.mid", &song, &dir);
    assert_eq!(
        restarted.split_rule(part),
        Some(SplitRule {
            from_ms: 1250,
            threshold: 60,
            lower: Role::Left,
            upper: Role::Right,
        })
    );
    assert_eq!(restarted.note_role(&song.notes[5]), Some(Role::Right));
    a.clear_split(part).unwrap();
    assert_eq!(
        Assignments::load("split.mid", &song, &dir).split_rule(part),
        None
    );
    assert_eq!(a.note_role(&song.notes[4]), Some(Role::Background));
    assert!(a.split_from(part, f64::NAN, 60).is_err());
    assert!(a.split_from(part, 10., 60).is_err());
    let _ = fs::remove_dir_all(dir);
}
#[test]
fn threshold_split_reclassifies_notes_overlapping_the_split_time() {
    let dir = std::env::temp_dir().join(format!("osynth-split-overlap-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut score = song();
    score.duration = 3.;
    score.notes = vec![
        Note {
            source_order: None,
            track: 1,
            channel: 0,
            pitch: 50,
            velocity: 100,
            start: 0.,
            end: 0.74,
        },
        Note {
            source_order: None,
            track: 1,
            channel: 0,
            pitch: 50,
            velocity: 100,
            start: 0.,
            end: 0.75,
        },
        Note {
            source_order: None,
            track: 1,
            channel: 0,
            pitch: 50,
            velocity: 100,
            start: 0.5,
            end: 0.8,
        },
        Note {
            source_order: None,
            track: 1,
            channel: 0,
            pitch: 75,
            velocity: 100,
            start: 0.5,
            end: 0.8,
        },
        Note {
            source_order: None,
            track: 1,
            channel: 0,
            pitch: 50,
            velocity: 100,
            start: 0.8,
            end: 1.,
        },
    ];
    let part = Part {
        track: 1,
        channel: 0,
    };
    let mut assignments = Assignments::load("split-overlap.mid", &score, &dir);
    assignments.set(part, Role::Background).unwrap();
    assignments
        .split_with_roles(part, 0.75, 60, Role::Left, Role::Right)
        .unwrap();

    assert_eq!(
        assignments.note_role(&score.notes[0]),
        Some(Role::Background)
    );
    assert_eq!(assignments.note_role(&score.notes[1]), Some(Role::Left));
    assert_eq!(assignments.note_role(&score.notes[2]), Some(Role::Left));
    assert_eq!(assignments.note_role(&score.notes[3]), Some(Role::Right));
    assert_eq!(assignments.note_role(&score.notes[4]), Some(Role::Left));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn legacy_opart1_is_migrated_without_losing_roles() {
    let dir = std::env::temp_dir().join(format!("osynth-split-legacy-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let song = song();
    let mut a = Assignments::load("a", &song, &dir);
    let part = Part {
        track: 1,
        channel: 0,
    };
    if let Some(folder) = a.path.parent() {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(&a.path, format!("OPART1\n{}\n1\t0\tL\n", encode("a"))).unwrap();
    a = Assignments::load("a", &song, &dir);
    assert_eq!(a.role(part), Some(Role::Left));
    a.split_from(part, 0., 60).unwrap();
    assert!(fs::read_to_string(&a.path).unwrap().starts_with("OPART3\n"));
    assert_eq!(
        Assignments::load("a", &song, &dir).role(part),
        Some(Role::Left)
    );
    let _ = fs::remove_dir_all(dir);
}
#[test]
fn late_split_only_offers_a_hand_when_matching_notes_really_exist() {
    let dir = std::env::temp_dir().join(format!("osynth-split-end-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut song = song();
    song.duration = 6.;
    let p = Part {
        track: 1,
        channel: 0,
    };
    let mut a = Assignments::load("end.mid", &song, &dir);
    a.set(p, Role::Background).unwrap();
    a.split_from(p, 5., 60).unwrap();
    assert!(!a.available(&song, 1, Hand::Left));
    assert!(!a.available(&song, 1, Hand::Right));
    // The unrelated unassigned channel still belongs to combined practice.
    assert!(a.available(&song, 1, Hand::Both));
    song.notes.push(Note {
        source_order: None,
        track: 1,
        channel: 0,
        pitch: 48,
        velocity: 90,
        start: 5.2,
        end: 5.6,
    });
    assert!(a.available(&song, 1, Hand::Left));
    assert!(!a.available(&song, 1, Hand::Right));
    let _ = fs::remove_dir_all(&dir);
}
#[test]
fn custom_gm_program_is_persisted_and_reloaded_without_touching_learning_notes() {
    let dir = std::env::temp_dir().join(format!("osynth-program-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let song = song();
    let selected = Part {
        track: 1,
        channel: 0,
    };
    let mut a = Assignments::load("gm-program", &song, &dir);
    a.set(selected, Role::Right).unwrap();
    assert!(a.set_program_index(selected, Some(40), &song).is_ok());
    let a = Assignments::load("gm-program", &song, &dir);
    assert_eq!(a.program_index(selected), Some(40));
    assert_eq!(a.role(selected), Some(Role::Right));
    let transformed = a.audible_song(&song);
    assert_ne!(transformed.notes[0].channel, transformed.notes[1].channel);
    let override_mask = a.program_override_mask(&song);
    assert_eq!(override_mask & (1 << 2), 1 << 2);
    assert_eq!(override_mask & (1 << 0), 0);
    assert_eq!(a.exercise_song(&song, Hand::Right).notes[0].channel, 0);
    let mut a = a;
    a.reset_all().unwrap();
    assert_eq!(
        Assignments::load("gm-program", &song, &dir).program_index(selected),
        None
    );
    let _ = fs::remove_dir_all(dir);
}
#[test]
fn individual_colors_roundtrip_legacy_and_invalid_values() {
    let dir = std::env::temp_dir().join(format!("osynth-part-colors-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let song = song();
    let p = Part {
        track: 1,
        channel: 0,
    };
    let mut a = Assignments::load("colors.mid", &song, &dir);
    assert_eq!(a.color_index(p), None);
    assert!(a.set_color_index(p, Some(7)).is_err());
    a.set_color_index(p, Some(3)).unwrap();
    let restarted = Assignments::load("colors.mid", &song, &dir);
    assert_eq!(restarted.color_index(p), Some(3));
    assert_eq!(restarted.role(p), Some(Role::Unassigned));
    let mut b = restarted;
    b.set_color_index(p, None).unwrap();
    assert_eq!(
        Assignments::load("colors.mid", &song, &dir).color_index(p),
        None
    );
    let _ = fs::remove_dir_all(&dir);
}
#[test]
fn muted_parts_are_persistent_without_affecting_training_notes() {
    let dir = std::env::temp_dir().join(format!("osynth-mute-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let s = song();
    let p = Part {
        track: 1,
        channel: 0,
    };
    let mut a = Assignments::load("muted", &s, &dir);
    a.set(p, Role::Left).unwrap();
    a.toggle_audible(p).unwrap();
    assert!(!a.audible(p));
    assert_eq!(a.exercise_song(&s, Hand::Left).notes.len(), 1);
    assert!(!a.audible_song(&s).notes.iter().any(|n| Part::of(n) == p));
    // A muted left-hand part must not return in a right-hand lesson's
    // accompaniment while the same left-hand part can still be studied.
    assert!(
        !a.backing(&s, 1, Hand::Right)
            .notes
            .iter()
            .any(|n| Part::of(n) == p)
    );
    assert!(
        a.backing(&s, 1, Hand::Right)
            .notes
            .iter()
            .any(|n| n.pitch == 35)
    );
    a.toggle_audible(p).unwrap();
    assert!(
        a.backing(&s, 1, Hand::Right)
            .notes
            .iter()
            .any(|n| Part::of(n) == p)
    );
    a.toggle_audible(p).unwrap();
    let mut a = Assignments::load("muted", &s, &dir);
    assert!(!a.audible(p));
    a.reset_all().unwrap();
    assert!(Assignments::load("muted", &s, &dir).audible(p));
    assert_eq!(a.role(p), Some(Role::Unassigned));
    let _ = fs::remove_dir_all(dir);
}
#[test]
fn custom_split_roles_are_atomic_and_reloadable() {
    let dir = std::env::temp_dir().join(format!("osynth-split-role-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut song = song();
    song.duration = 4.;
    song.notes.push(Note {
        source_order: None,
        track: 1,
        channel: 0,
        pitch: 44,
        velocity: 100,
        start: 2.,
        end: 3.,
    });
    song.notes.push(Note {
        source_order: None,
        track: 1,
        channel: 0,
        pitch: 88,
        velocity: 100,
        start: 2.,
        end: 3.,
    });
    let p = Part {
        track: 1,
        channel: 0,
    };
    let mut a = Assignments::load("custom", &song, &dir);
    a.set(p, Role::Background).unwrap();
    a.split_with_roles(p, 1.01, 60, Role::Discard, Role::Left)
        .unwrap();
    let b = Assignments::load("custom", &song, &dir);
    assert_eq!(b.note_role(&song.notes[4]), Some(Role::Discard));
    assert_eq!(b.note_role(&song.notes[5]), Some(Role::Left));
    assert_eq!(b.role(p), Some(Role::Background));
    let output = b.audible_song(&song);
    assert!(
        output
            .notes
            .iter()
            .any(|n| n.track == 1 && n.channel == 0 && n.pitch == 88)
    );
    assert!(
        !output
            .notes
            .iter()
            .any(|n| n.track == 1 && n.channel == 0 && n.pitch == 44)
    );
    // The unsplit initial note remains in the backing track.
    assert!(
        output
            .notes
            .iter()
            .any(|n| n.track == 1 && n.channel == 0 && n.pitch == 48)
    );
    let mut b = b;
    b.set(p, Role::Discard).unwrap();
    let hidden = b.audible_song(&song);
    assert!(
        !hidden
            .notes
            .iter()
            .any(|n| n.track == 1 && n.channel == 0 && n.pitch == 48)
    );
    // The explicit split overrides a discarded parent part for its
    // higher range; that higher note remains audible.
    assert!(
        hidden
            .notes
            .iter()
            .any(|n| n.track == 1 && n.channel == 0 && n.pitch == 88)
    );
    b.set(p, Role::Background).unwrap();
    assert!(
        b.split_with_roles(p, f64::NAN, 60, Role::Left, Role::Right)
            .is_err()
    );
    assert_eq!(b.split_rule(p).unwrap().lower, Role::Discard);
    let _ = fs::remove_dir_all(&dir);
}
#[test]
fn both_role_is_selected_by_either_hand() {
    assert!(Role::Both.playable(Hand::Both));
    assert!(Role::Both.playable(Hand::Left));
    assert!(Role::Both.playable(Hand::Right));
    assert!(!Role::Background.playable(Hand::Both));
    assert!(!Role::Unassigned.playable(Hand::Left));
}

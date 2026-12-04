// SPDX-License-Identifier: AGPL-3.0-only
//! Application state construction and restored preferences.

use super::AudioState;
use super::FingeringState;
use super::FreeRhythmState;
use super::FreeSessionState;
use super::LibraryFeedbackState;
use super::LibraryState;
use super::LoopState;
use super::MidiInputState;
use super::MidiOutputState;
use super::PartEditorState;
use super::PracticeSession;
use super::ProfileState;
use super::RenderCache;
use super::Screen;
use super::SettingsNavigation;
use super::State;
use super::TransportClock;
use super::UI_H;
use super::UI_W;
use super::VisualLayout;
use super::music_root;
use crate::audio;
use crate::audio_prefs;
use crate::cinema;
use crate::cursor;
use crate::diagnostic_log;
use crate::duration;
use crate::free_play_layout;
use crate::free_play_settings;
use crate::hand_history;
use crate::history;
use crate::imported;
use crate::keyboard_zoom;
use crate::latency;
use crate::layout;
use crate::library_index;
use crate::library_stats;
use crate::melody_concurrent;
use crate::metronome;
use crate::midi_devices;
use crate::midi_hotplug;
use crate::midi_input;
use crate::midi_output;
use crate::midi_prefs;
use crate::notation;
use crate::parts;
use crate::persistence;
use crate::play_span;
use crate::play_title_bar;
use crate::popups;
use crate::profiles;
use crate::progress_breakdown;
use crate::song_setup;
use crate::svg_assets;
use crate::theme_choice;
use crate::ui_skin;
use crate::watched_folders;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::time::Instant;

impl State {
    pub(crate) fn new() -> Self {
        Self::new_with_scan(cfg!(test))
    }
    // Direct file-open requests need the initial sidecar list before
    // constructing the selected song's title, bookmarks and finger hints.
    // Ordinary activations can publish their first directory scan later.
    pub(crate) fn new_with_scan(initial_scan: bool) -> Self {
        let watched_folders = watched_folders::Store::user_default();
        let mut scan_roots = watched_folders.folders().to_vec();
        scan_roots.push(imported::library_dir());
        let mut library_scan = if initial_scan {
            watched_folders::scan_with_sidecars(&music_root(), &scan_roots)
        } else {
            watched_folders::ScanResults::default()
        };
        let songs = std::mem::take(&mut library_scan.songs);
        let library_index = std::sync::Arc::new(library_index::Snapshot::default());
        let library_index_job = if cfg!(test) || !initial_scan {
            None
        } else {
            library_index::Job::start(
                songs.clone(),
                library_scan.sidecars.clone(),
                std::sync::Arc::clone(&library_index),
            )
            .ok()
        };
        let library_index_failed = initial_scan && !cfg!(test) && library_index_job.is_none();
        let mut svg = svg_assets::SvgAssets::new();

        let mut icons = HashMap::new();
        for name in [
            "notation_flip",
            "interface_pause",
            "interface_play",
            "interface_previous_bookmark",
            "interface_next_bookmark",
            "interface_minus",
            "interface_plus",
            "interface_settings",
            "interface_metronome",
            "interface_zoom",
            "interface_label",
            "interface_bookmark_edit",
            "interface_hand",
            "interface_part_left",
            "interface_part_right",
            "interface_owner_synthesia",
            "fingering_remove",
            "interface_lightning",
            "interface_speaker_on",
            "interface_speaker_off",
            "interface_notes_shown",
            "interface_notes_hidden",
            "interface_icon_question",
            "ui_track_box",
            "interface_track_split",
            "instruments",
            "instruments@2x",
            "simple_hand_left",
            "simple_hand_right",
            "simple_keyboard_left",
            "simple_keyboard_right",
            "simple_shadow_left",
            "simple_shadow_right",
            "interface_loop",
            "interface_share",
            "interface_trash",
            "interface_record",
            "ui_header_partition",
            "interface_screen_full",
            "interface_screen_restore",
            "interface_stop",
            "play_Notes",
            "play_Notes@2x",
            "play_Notes@2x@2x",
            "play_KeysWhite",
            "play_KeysBlack",
            "device_disconnect",
            "slider_RatingBackground@2x",
            "slider_RatingSelected@2x",
            "slider_DifficultyBackground@2x",
            "slider_DifficultySelected@2x",
        ] {
            let surface = svg.load(name);
            if let Some(surface) = surface {
                icons.insert(name.to_string(), surface);
            }
        }
        let skin = ui_skin::UiSkin::from_xml(include_str!("../../assets/ui/skin.xml"))
            .expect("valid embedded skin");
        let title_layout = layout::TitleLayout::default().without_unlock();
        let library_layout = layout::LibraryLayout::default();
        let play_layout = layout::PlayLayout::default();
        let free_play_header = free_play_layout::FreePlayHeader::default();
        let settings_layout = layout::SettingsLayout::default();
        let loop_layout = layout::LoopLayout::default();
        let song_setup_layout = song_setup::Layout::default();
        let popup_display = popups::Layout::fallback(popups::Kind::Display);
        let popup_labels = popups::Layout::fallback(popups::Kind::Labels);
        let popup_zoom = popups::Layout::fallback(popups::Kind::Zoom);
        let popup_bookmarks = popups::Layout::fallback(popups::Kind::Bookmarks);
        let popup_metronome = popups::Layout::fallback(popups::Kind::Metronome);
        for name in skin.images() {
            if let std::collections::hash_map::Entry::Vacant(entry) = icons.entry(name.clone())
                && let Some(surface) = svg.load(&name)
            {
                entry.insert(surface);
            }
        }
        let stored_audio =
            audio_prefs::Preferences::load_stored(&audio_prefs::Preferences::default_path());
        let soundfont_saved = stored_audio.soundfont.clone();
        let mut audio_preferences = stored_audio;
        if audio_preferences
            .soundfont
            .as_ref()
            .is_some_and(|p| !p.is_file())
        {
            audio_preferences.soundfont = None;
        }
        let play_title_preferences =
            play_title_bar::Preferences::load(&play_title_bar::Preferences::default_path());
        let cursor_preferences = cursor::Preferences::load(&cursor::Preferences::default_path());
        let (synth, message) =
            match audio::AudioService::open_with_preferences(audio_preferences.clone()) {
                Ok(s) => (Some(s), String::new()),
                Err(e) => (None, format!("Audio : {e}")),
            };
        // The persisted custom bank may have failed to load even if it exists.
        // Only show it as active if FluidSynth confirmed that exact path.
        if synth.as_ref().and_then(|a| a.initial_soundfont.as_ref())
            != audio_preferences.soundfont.as_ref()
        {
            audio_preferences.soundfont = None;
        }
        let output_saved = midi_output::Settings::load(&midi_output::Settings::default_path());
        let mut output_settings = output_saved.clone();
        if !output_settings.has_musical_output() {
            output_settings.local_audio = true;
        }
        let output_result = synth
            .as_ref()
            .map(|a| a.restore_output(output_settings.clone()));
        let output_pending = output_result.as_ref().map(|_| output_settings.clone());
        let midi_input_mode = midi_prefs::Mode::load(&midi_prefs::Mode::default_path());
        let midi_hotplug = midi_hotplug::Hotplug::new(&midi_input_mode);
        let (midi_rx, midi_worker) = midi_input::start_isolated_mode(midi_hotplug.effective());
        let free_play_tempo =
            free_play_settings::Settings::load(&free_play_settings::Settings::default_path());
        let midi_profiles = midi_devices::Profiles::load(&midi_devices::Profiles::default_path());
        midi_worker.set_profiles(midi_profiles.clone());
        let history = history::History::user_default();
        let recovery = history::History::default_path().with_file_name("score-recovery");
        let mut message = message;
        if fs::read_dir(&recovery).is_ok_and(|entries| {
            entries.take(256).filter_map(Result::ok).any(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "tsv")
                    && entry.file_type().is_ok_and(|kind| kind.is_file())
            })
        }) {
            let warning = format!(
                "Copies de secours de scores à vérifier : {}",
                recovery.display()
            );
            eprintln!("{warning}");
            if !message.is_empty() {
                message.push(' ');
            }
            message.push_str(&warning);
        }
        let stored_profile = history.active_profile();
        let profile_store = profiles::Store::user_default();
        let profile_idx = profile_store
            .names()
            .iter()
            .position(|profile| Some(profile.as_str()) == stored_profile.as_deref())
            .unwrap_or(0);
        let mut state = Self {
            visual_layout: VisualLayout {
                theme: {
                    let name = theme_choice::load(&theme_choice::default_path());
                    Self::theme_for(&name)
                },
                theme_name: theme_choice::load(&theme_choice::default_path()),
                skin,
                title_layout_base: title_layout.clone(),
                title_layout,
                library_layout_base: library_layout.clone(),
                library_layout,
                play_layout_base: play_layout.clone(),
                free_play_header_base: free_play_header.clone(),
                free_play_header,
                play_layout,
                stage_width: UI_W,
                stage_height: UI_H,
                settings_layout_base: settings_layout.clone(),
                settings_layout,
                popup_display_simple: popup_display.simple_display(),
                popup_display,
                popup_labels,
                popup_zoom,
                popup_bookmarks,
                popup_metronome,
            },
            bookmarks: None,
            metadata_bookmarks: Vec::new(),
            play_title: None,
            play_title_preferences,
            caption_aids: play_title_bar::CaptionAids::load(&play_title_bar::CaptionAids::path()),
            cinema_preferences: cinema::preferences::Preferences::load(),
            cinema: Default::default(),
            cinema_media: Default::default(),
            cursor_preferences,
            cursor_last_motion: Instant::now(),
            cursor_hidden: false,
            show_user_bookmarks: true,
            show_midi_markers: true,
            show_metadata_bookmarks: true,
            show_key_signatures: true,
            popup: None,
            falling_notes: true,
            falling_scale: 1.,
            keyboard_label_mode: 1,
            falling_labels: false,
            keyboard_label_numeric: false,
            labels_expected_only: false,
            keyboard_label_size: 12.,
            zoom: keyboard_zoom::Zoom::load(&keyboard_zoom::Zoom::default_path()),
            settings_nav: SettingsNavigation::new(),
            diagnostic_log: diagnostic_log::DiagnosticLog::new(
                diagnostic_log::DiagnosticLog::default_path(),
            ),
            title_hover: None,
            profile_hover: false,
            screen: Screen::Home,
            settings_return: Screen::Home,
            library_data: LibraryState::new(
                songs,
                library_index,
                library_index_job,
                library_scan,
                library_index_failed,
                watched_folders,
            ),
            song: None,
            score_timing: None,
            native_source_times: None,
            sheet: None,
            visible_notes: None,
            parts: None,
            practice_hand: parts::Hand::Both,
            song_setup_mode: song_setup::Mode::Watch,
            song_setup_details: progress_breakdown::Tab::Instructions,
            benchmark_page: 0,
            song_setup_layout,
            song_setup_origin: false,
            part_editor: PartEditorState::new(),
            practice_session: PracticeSession::new(),
            library_feedback_data: LibraryFeedbackState::new(),
            hand_history: hand_history::History::user_default(),
            rhythm_countdown: None,
            rhythm_from: 0.,
            rhythm_to: 0.,
            latency: latency::Latency::new(),
            profile_data: ProfileState::new(history, profile_idx, profile_store),
            song_source: String::new(),
            lesson_saved: false,
            native_score_deferred: false,
            hold_mode: false,
            concurrent_chords: melody_concurrent::Preference::load(
                &melody_concurrent::Preference::path(),
            )
            .0,
            strict_melody: melody_concurrent::StrictPreference::load().0,
            midi_batch_active: false,
            show_staff: false,
            show_user_notes: notation::UserNotesPreference::load(
                &notation::UserNotesPreference::default_path(),
            )
            .0,
            staff_size_points: notation::SizePreference::load(
                &notation::SizePreference::default_path(),
            )
            .0,
            show_measure_lines: false,
            measure_marks: Vec::new(),
            show_fps: false,
            game_help_open: false,
            game_help_scroll: 0,
            fps_started: Instant::now(),
            fps_frames: 0,
            fps_value: 0,
            holds: duration::DurationAssessment::default(),
            accompaniment: false,
            accompaniment_until: None,
            playing: false,
            free_session: FreeSessionState::new(),
            transport_clock: TransportClock::new(),
            message,
            pressed: HashSet::new(),
            desktop_octave: 0,
            hardware_octave: 0,
            midi_pressed: HashSet::new(),
            note_caption: Default::default(),
            caption_visual: Default::default(),
            paused_sheet_auto: Default::default(),
            sheet_user_notes: Default::default(),
            mouse_pitch: None,
            timeline: None,
            render_cache: RenderCache::new(icons),
            audio_state: AudioState::new(synth, audio_preferences, soundfont_saved),
            window_client_size: (1024, 768),
            midi_input_state: MidiInputState::new(
                midi_rx,
                midi_worker,
                midi_input_mode,
                midi_hotplug,
                midi_profiles,
            ),
            audio_fault_reported: false,
            midi_output_state: MidiOutputState::new(
                output_settings,
                output_saved,
                output_result,
                output_pending,
            ),
            loop_state: LoopState::new(loop_layout),
            fingering_state: FingeringState::new(),
            loop_overlay: false,
            metronome: metronome::Settings::load(&metronome::Settings::default_path()),
            pre_roll_origin: 0.,
            play_span: play_span::PlaySpan::default(),
            free_rhythm: FreeRhythmState::new(free_play_tempo),
            fullscreen: false,
        };
        for path in [
            history::History::default_path(),
            history::History::default_path().with_file_name("rhythm.tsv"),
            hand_history::History::default_path(),
            library_stats::Store::default_path(),
        ] {
            if persistence::has_append_intent(&path) {
                let warning = format!("Journal d'historique en attente : {}", path.display());
                eprintln!("{warning}");
                if !state.message.is_empty() {
                    state.message.push(' ');
                }
                state.message.push_str(&warning);
            }
        }
        if !initial_scan {
            state.schedule_library_scan();
        }
        state
    }
}

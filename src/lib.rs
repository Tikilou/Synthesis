// SPDX-License-Identifier: AGPL-3.0-only
//! Synthesis, experimental native Rust/GTK4/Linux piano application.
mod advanced_parts;
mod advanced_parts_screen;
mod app_paths;
mod attack_candidates;
mod audio;
mod audio_prefs;
#[cfg(test)]
mod audit_regression;
mod benchmark;
mod bookmarks;
mod cinema;
mod clean_expression;
mod compose_ui;
mod cursor;
mod diagnostic_log;
mod duration;
mod falling_geometry;
mod file_drop;
mod fingering;
mod folder_screen;
mod free_play_layout;
mod free_play_settings;
mod free_play_styles;
mod free_play_ui;
mod free_record;
mod free_roll;
mod free_score;
mod free_score_automation;
mod free_score_capture;
mod free_score_export;
mod free_score_import;
mod free_score_notation;
mod free_score_tracks;
mod free_score_transport;
mod free_score_ui;
mod global_instrument;
mod graphics_handles;
mod hand_history;
mod history;
mod i18n;
mod i18n_gm;
mod imported;
mod instrument_program;
mod keyboard_zoom;
mod latency;
mod layout;
mod learning;
mod library_feedback;
mod library_index;
mod library_sort;
mod library_stats;
mod live_midi_controls;
mod loop_settings;
mod loop_store;
mod looping;
mod mcp;
mod melody_concurrent;
mod metronome;
mod midi;
mod midi_devices;
mod midi_hotplug;
mod midi_input;
mod midi_keyboard;
mod midi_output;
mod midi_prefs;
mod modal;
mod music_font;
mod musicxml;
mod musicxml_prefs;
mod native_dispatch;
mod native_melody;

mod native_midi_endpoint;
mod native_midi_routing;
mod native_midi_sink;
mod native_parts_markup;
mod native_score;

mod native_score_result;

mod native_split;

mod notation;
mod note_sprite;
mod note_visuals;
mod output_screen;
mod part_preview;
mod part_volume;
mod parts;
mod persistence;
mod play_span;
mod play_title_bar;
mod playback;
mod popups;
mod practice_input;
mod praise;
mod present_layers;
mod profile_screen;
mod profiles;
mod progress_breakdown;
mod progress_screen;
mod recycle_screen;
mod render_profile;
mod retro_input;
mod rhythm;
mod rhythm_history;
mod score_ledger;
mod settings_ui;
mod sheet_beam;
mod sheet_blit;
mod sheet_chord;
mod sheet_flip;
mod sheet_font;
mod sheet_head;
mod sheet_header;
mod sheet_layout;
mod sheet_metrics;
mod sheet_rhythm;
mod sheet_spelling;
mod sheet_staff;
mod sheet_time;
mod sheet_user_notes;
mod sheet_view;
mod shortcut_screen;
mod shortcuts;
mod smufl_accidentals;
mod song_setup;
mod svg_assets;
mod synth;
mod synthesia_metadata;
mod theme_choice;
mod timbre_screen;
mod ui_skin;
mod viewport;
mod visible_notes;
mod watched_folders;
mod window_state;

#[cfg(test)]
use gtk::cairo;
use gtk::cairo::Context;
use gtk::gdk;
use gtk4 as gtk;
use std::collections::HashMap;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(test)]
use std::rc::Rc;
#[cfg(test)]
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

mod app;
use app::Action;
#[cfg(test)]
use app::CaptionDetail;
#[cfg(test)]
use app::CaptionVisual;
use app::Color;
use app::DARK;
#[cfg(test)]
use app::FALLBACK_FONT_FAMILIES;
use app::FallingNameFit;
#[cfg(test)]
use app::HistoryRefresh;
#[cfg(test)]
use app::LibraryEntry;
#[cfg(test)]
use app::LibraryQuery;
#[cfg(test)]
use app::LibrarySearchFields;
#[cfg(test)]
use app::LibraryViewStatus;
#[cfg(test)]
use app::PendingResult;
#[cfg(test)]
use app::PendingScore;
#[cfg(test)]
use app::PianoGeometry;
use app::Screen;
#[cfg(test)]
use app::SettingsRowZone;
use app::SpeedInput;
#[cfg(test)]
use app::SpeedRepeat;
use app::State;
#[cfg(test)]
use app::Theme;
use app::UI_H;
use app::WHITE;
use app::black;
#[cfg(test)]
use app::caption_color;
#[cfg(test)]
use app::draw_centered_song_caption;
use app::expand_piano_range;
#[cfg(test)]
use app::face_has_glyph;
use app::fitted_size;
#[cfg(test)]
use app::glyph_family;
use app::hit;
#[cfg(test)]
use app::home_version_label;
use app::label;
use app::music_root;
use app::notify_shared_preferences;
#[cfg(test)]
use app::paint_falling_note_name;
use app::paint_falling_note_name_glyphs;
#[cfg(test)]
use app::piano_hit;
#[cfg(test)]
use app::piano_hit_geometry;
#[cfg(test)]
use app::piano_hit_width;
use app::rect;
use app::rounded;
#[cfg(test)]
use app::search_term_matches;
#[cfg(test)]
use app::should_show_device_disconnect;
use app::single_line_size;
#[cfg(test)]
use app::song_matches_search_fields;
use app::source;
#[cfg(test)]
use app::text_runs;
use app::text_width;
use app::white_before;
#[cfg(test)]
use app::white_count;

#[cfg(test)]
#[path = "app_tests/behaviour_render_tests.rs"]
mod behaviour_render_tests;
#[cfg(test)]
#[path = "app_tests/device_disconnect_tests.rs"]
mod device_disconnect_tests;
#[cfg(test)]
#[path = "app_tests/home_version_tests.rs"]
mod home_version_tests;
#[cfg(test)]
#[path = "app_tests/library_search_tests.rs"]
mod library_search_tests;
#[cfg(test)]
#[path = "app_tests/piano_hit_tests.rs"]
mod piano_hit_tests;

/// Run the native Synthesis application with the current process arguments.
pub fn run() {
    app::run();
}

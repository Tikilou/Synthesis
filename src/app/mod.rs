// SPDX-License-Identifier: AGPL-3.0-only
//! Application composition and controllers.
mod actions;
mod audio_settings;
mod bootstrap;
mod caption;
mod fingering_controller;
mod free_session;
mod graphics;
mod home;
mod initialization;
mod keyboard_geometry;
mod keyboard_input;
mod keyboard_navigation;
mod keyboard_rendering;
mod library_model;
mod library_query;
mod library_view;
mod lifecycle;
mod loading;
mod loop_controls;
mod manual_input;
mod mcp_commands;
mod midi_connections;
mod midi_events;
mod navigation;
mod part_controls;
mod paths;
mod playback_view;
mod pointer;
mod popup;
mod practice;
mod practice_overlay;
mod rendering;
mod score_results;
mod settings;
mod song_setup_controller;
mod state;
mod theme;
mod transport;
mod transport_controls;
mod typography;

use actions::handle_action;
use audio_settings::AudioState;
pub(crate) use bootstrap::run;
#[cfg(test)]
pub(crate) use caption::CaptionDetail;
pub(crate) use caption::CaptionVisual;
pub(crate) use caption::FallingNameFit;
#[cfg(test)]
pub(crate) use caption::caption_color;
pub(crate) use caption::draw_centered_song_caption;
use caption::falling_note_name_fit;
use caption::outlined_label;
pub(crate) use caption::paint_falling_note_name;
pub(crate) use caption::paint_falling_note_name_glyphs;
use fingering_controller::FingeringState;
use free_session::FreeRhythmState;
use free_session::FreeSessionState;
pub(crate) use graphics::paint_adjustment_symbol;
pub(crate) use graphics::rect;
pub(crate) use graphics::rounded;
pub(crate) use graphics::source;
#[cfg(test)]
pub(crate) use home::home_version_label;
#[cfg(test)]
pub(crate) use keyboard_geometry::PianoGeometry;
pub(crate) use keyboard_geometry::black;
pub(crate) use keyboard_geometry::expand_piano_range;
pub(crate) use keyboard_geometry::hit;
#[cfg(test)]
pub(crate) use keyboard_geometry::piano_hit;
pub(crate) use keyboard_geometry::piano_hit_geometry;
#[cfg(test)]
pub(crate) use keyboard_geometry::piano_hit_width;
pub(crate) use keyboard_geometry::white_before;
#[cfg(test)]
pub(crate) use keyboard_geometry::white_count;
use keyboard_input::handle_key_press;
use keyboard_rendering::RenderCache;
use library_model::DisplayedLibrary;
use library_model::LibraryBreadcrumbTarget;
pub(crate) use library_model::LibraryEntry;
use library_model::LibraryFeedbackState;
use library_model::LibraryState;
use library_model::LibraryView;
use library_model::LibraryViewKey;
pub(crate) use library_model::LibraryViewStatus;
use library_model::RetroLibraryFolder;
pub(crate) use library_query::LibraryQuery;
pub(crate) use library_query::LibrarySearchFields;
pub(crate) use library_query::UI_H;
use library_query::UI_W;
#[cfg(test)]
pub(crate) use library_query::search_term_matches;
#[cfg(test)]
pub(crate) use library_query::song_matches_search_fields;
use lifecycle::HISTORY_EPOCH;
use lifecycle::HISTORY_REFRESH;
#[cfg(test)]
pub(crate) use lifecycle::HistoryRefresh;
use lifecycle::MCP_ENABLED;
use lifecycle::MIDI_WINDOW_OWNER;
use lifecycle::ProfileState;
use lifecycle::SHARED_PREFERENCE_EPOCH;
pub(crate) use lifecycle::notify_shared_preferences;
use loop_controls::LoopState;
use mcp_commands::mcp_execute;
use midi_connections::MidiInputState;
use midi_connections::MidiOutputState;
pub(crate) use midi_connections::should_show_device_disconnect;
pub(crate) use navigation::Action;
pub(crate) use navigation::Screen;
pub(crate) use navigation::SettingsRowZone;
use part_controls::PartEditorState;
pub(crate) use paths::music_root;
use pointer::handle_press;
use practice::PracticeSession;
use rendering::VisualLayout;
use score_results::DeferredScoreNavigation;
pub(crate) use score_results::PendingResult;
pub(crate) use score_results::PendingScore;
use score_results::RecitalPreferences;
use settings::SettingsNavigation;
pub(crate) use state::State;
pub(crate) use theme::Color;
pub(crate) use theme::DARK;
use theme::DEFAULT_BASE_HUE;
pub(crate) use theme::Theme;
pub(crate) use theme::WHITE;
use transport::TransportClock;
pub(crate) use transport_controls::SpeedInput;
pub(crate) use transport_controls::SpeedRepeat;
#[cfg(test)]
pub(crate) use typography::FALLBACK_FONT_FAMILIES;
#[cfg(test)]
pub(crate) use typography::face_has_glyph;
pub(crate) use typography::fitted_size;
#[cfg(test)]
pub(crate) use typography::glyph_family;
pub(crate) use typography::label;
use typography::select_ui_face;
pub(crate) use typography::single_line_size;
#[cfg(test)]
pub(crate) use typography::text_runs;
pub(crate) use typography::text_width;
use typography::title_credit_width;

// SPDX-License-Identifier: AGPL-3.0-only
//! Application state and ownership of services.

use super::AudioState;
use super::CaptionVisual;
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
use super::TransportClock;
use super::VisualLayout;
use crate::bookmarks;
use crate::cinema;
use crate::cursor;
use crate::diagnostic_log;
use crate::duration;
use crate::hand_history;
use crate::keyboard_zoom;
use crate::latency;
use crate::layout;
use crate::metronome;
use crate::midi;
use crate::parts;
use crate::play_span;
use crate::play_title_bar;
use crate::playback;
use crate::popups;
use crate::progress_breakdown;
use crate::sheet_user_notes;
use crate::sheet_view;
use crate::song_setup;
use crate::synthesia_metadata;
use crate::visible_notes;
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

pub(crate) struct State {
    pub(crate) visual_layout: VisualLayout,
    pub(crate) bookmarks: Option<bookmarks::Bookmarks>,
    pub(crate) metadata_bookmarks: Vec<synthesia_metadata::TimedNamedBookmark>,
    pub(crate) play_title: Option<play_title_bar::Content>,
    pub(crate) play_title_preferences: play_title_bar::Preferences,
    pub(crate) caption_aids: play_title_bar::CaptionAids,
    pub(crate) cinema_preferences: cinema::preferences::Preferences,
    pub(crate) cinema: RefCell<cinema::Controller>,
    pub(crate) cinema_media: RefCell<Option<cinema::media::Player>>,
    pub(crate) cursor_preferences: cursor::Preferences,
    pub(crate) cursor_last_motion: Instant,
    pub(crate) cursor_hidden: bool,
    pub(crate) show_user_bookmarks: bool,
    pub(crate) show_midi_markers: bool,
    pub(crate) show_metadata_bookmarks: bool,
    pub(crate) show_key_signatures: bool,
    pub(crate) popup: Option<(popups::Kind, layout::Rect)>,
    pub(crate) falling_notes: bool,
    pub(crate) falling_scale: f64,
    pub(crate) keyboard_label_mode: u8,
    pub(crate) falling_labels: bool,
    pub(crate) keyboard_label_numeric: bool,
    pub(crate) labels_expected_only: bool,
    pub(crate) keyboard_label_size: f64,
    pub(crate) zoom: keyboard_zoom::Zoom,
    pub(crate) settings_nav: SettingsNavigation,
    pub(crate) diagnostic_log: diagnostic_log::DiagnosticLog,
    pub(crate) title_hover: Option<usize>,
    pub(crate) profile_hover: bool,
    pub(crate) screen: Screen,
    pub(crate) settings_return: Screen,
    pub(crate) library_data: LibraryState,
    pub(crate) song: Option<Arc<midi::Song>>,
    pub(crate) score_timing: Option<midi::ScoreTiming>,
    pub(crate) native_source_times: Option<midi::NativeSourceTimes>,
    pub(crate) sheet: Option<sheet_view::Sheet>,
    pub(crate) visible_notes: Option<visible_notes::VisibleNotes>,
    pub(crate) parts: Option<parts::Assignments>,
    pub(crate) part_editor: PartEditorState,
    pub(crate) practice_hand: parts::Hand,
    pub(crate) song_setup_mode: song_setup::Mode,
    pub(crate) song_setup_details: progress_breakdown::Tab,
    pub(crate) benchmark_page: usize,
    pub(crate) song_setup_layout: song_setup::Layout,
    pub(crate) song_setup_origin: bool,
    pub(crate) practice_session: PracticeSession,
    pub(crate) library_feedback_data: LibraryFeedbackState,
    pub(crate) hand_history: hand_history::History,
    pub(crate) rhythm_countdown: Option<Instant>,
    pub(crate) rhythm_from: f64,
    pub(crate) rhythm_to: f64,
    pub(crate) latency: latency::Latency,
    pub(crate) profile_data: ProfileState,
    pub(crate) song_source: String,
    pub(crate) lesson_saved: bool,
    pub(crate) native_score_deferred: bool,
    pub(crate) hold_mode: bool,
    pub(crate) concurrent_chords: bool,
    pub(crate) strict_melody: bool,
    pub(crate) midi_batch_active: bool,
    pub(crate) show_staff: bool,
    pub(crate) staff_size_points: u8,
    pub(crate) show_user_notes: bool,
    pub(crate) show_measure_lines: bool,
    pub(crate) measure_marks: Vec<f64>,
    pub(crate) show_fps: bool,
    pub(crate) game_help_open: bool,
    pub(crate) game_help_scroll: usize,
    pub(crate) fps_started: Instant,
    pub(crate) fps_frames: u32,
    pub(crate) fps_value: u32,
    pub(crate) holds: duration::DurationAssessment,
    pub(crate) accompaniment: bool,
    pub(crate) accompaniment_until: Option<f64>,
    pub(crate) playing: bool,
    pub(crate) free_session: FreeSessionState,
    pub(crate) transport_clock: TransportClock,
    pub(crate) message: String,
    pub(crate) pressed: HashSet<(u8, u8)>,
    pub(crate) desktop_octave: i8,
    pub(crate) hardware_octave: i8,
    pub(crate) midi_pressed: HashSet<(u8, u8)>,
    pub(crate) note_caption: play_title_bar::NoteCaption,
    pub(crate) caption_visual: RefCell<CaptionVisual>,
    pub(crate) paused_sheet_auto: sheet_user_notes::UserNotes,
    pub(crate) sheet_user_notes: sheet_user_notes::UserNotes,
    pub(crate) mouse_pitch: Option<u8>,
    pub(crate) timeline: Option<playback::Timeline>,

    pub(crate) render_cache: RenderCache,
    pub(crate) audio_state: AudioState,
    pub(crate) window_client_size: (i32, i32),
    pub(crate) midi_input_state: MidiInputState,
    pub(crate) audio_fault_reported: bool,
    pub(crate) midi_output_state: MidiOutputState,
    pub(crate) loop_state: LoopState,
    pub(crate) fingering_state: FingeringState,
    pub(crate) loop_overlay: bool,
    pub(crate) metronome: metronome::Settings,
    /// Song time where the current pass started, including its pre-roll.
    /// The title bar animation is timed from it.
    pub(crate) pre_roll_origin: f64,
    /// First note, last bar and end (last bar + 1 s) of the loaded song.
    pub(crate) play_span: play_span::PlaySpan,
    /// Last nonzero velocity, restored by the M shortcut.
    pub(crate) free_rhythm: FreeRhythmState,
    pub(crate) fullscreen: bool,
}

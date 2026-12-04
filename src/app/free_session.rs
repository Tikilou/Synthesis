// SPDX-License-Identifier: AGPL-3.0-only
//! Free-play session and generated rhythm state.

use crate::free_play_settings;
use crate::free_record;
use crate::free_roll;
use crate::free_score;
use crate::free_score_transport;

pub(crate) struct FreeSessionState {
    pub(crate) free_play: bool,
    pub(crate) free_roll: free_roll::FreeRoll,
    pub(crate) free_score: free_score::Editor,
    pub(crate) free_score_panel: usize,
    pub(crate) free_score_select_mode: bool,
    pub(crate) free_score_erase_mode: bool,
    pub(crate) free_score_has_selection: bool,
    pub(crate) free_score_selection: std::collections::BTreeSet<(usize, u32, u8)>,
    pub(crate) free_score_clipboard: Vec<(usize, u32, free_score::Chord)>,
    pub(crate) free_score_rectangle: Option<(f64, f64, f64, f64)>,
    pub(crate) free_score_context: Option<(f64, f64)>,
    pub(crate) free_score_help_requested: bool,
    pub(crate) score_import_guard: Option<free_score::Score>,
    pub(crate) score_guidance: Option<crate::free_score_ui::ScoreGuidance>,
    pub(crate) free_score_command: Option<crate::free_score_ui::ScoreCommand>,
    pub(crate) free_score_hover: Option<(f64, f64)>,
    pub(crate) free_score_keys: std::collections::HashSet<gtk4::gdk::Key>,
    pub(crate) free_score_transport: Option<free_score_transport::Transport>,
    pub(crate) free_recorder: free_record::Recorder,
}

pub(crate) struct FreeRhythmState {
    pub(crate) free_beat_style: Option<usize>,
    pub(crate) free_beat_volume: u8,
    pub(crate) free_beat_popup: bool,
    pub(crate) free_tracks_popup: bool,
    pub(crate) free_track_editor: Option<(u8, usize)>,
    pub(crate) free_play_previous_speed: Option<f64>,
    pub(crate) free_play_tempo: free_play_settings::Settings,
    pub(crate) free_play_tempo_saved: free_play_settings::Settings,
}

impl FreeSessionState {
    pub(super) fn new() -> Self {
        let mut score = if cfg!(test) {
            free_score::Editor::default()
        } else {
            free_score::Editor::load_draft(&free_score::Editor::draft_path())
        };
        score.step_entry = false;
        score.auto_duration = false;
        Self {
            free_play: false,
            free_roll: free_roll::FreeRoll::default(),
            free_score_panel: 0,
            free_score_select_mode: false,
            free_score_erase_mode: false,
            free_score_has_selection: false,
            free_score_selection: Default::default(),
            free_score_clipboard: Vec::new(),
            free_score_rectangle: None,
            free_score_context: None,
            free_score_help_requested: false,
            score_import_guard: None,
            score_guidance: None,
            free_score_command: None,
            free_score_hover: None,
            free_score_keys: Default::default(),
            free_score: score,
            free_score_transport: None,
            free_recorder: free_record::Recorder::default(),
        }
    }
}

impl FreeRhythmState {
    pub(super) fn new(free_play_tempo: free_play_settings::Settings) -> Self {
        Self {
            free_beat_style: None,
            free_beat_volume: 100,
            free_beat_popup: false,
            free_tracks_popup: false,
            free_track_editor: None,
            free_play_previous_speed: None,
            free_play_tempo,
            free_play_tempo_saved: free_play_tempo,
        }
    }
}

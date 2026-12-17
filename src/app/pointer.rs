// SPDX-License-Identifier: AGPL-3.0-only
//! Pointer input, dispatch and scrolling.

use super::Action;
use super::LibraryBreadcrumbTarget;
use super::LibraryEntry;
use super::Screen;
use super::SettingsRowZone;
use super::SpeedInput;
use super::State;
use super::UI_H;
use super::expand_piano_range;
use super::handle_action;
use super::hit;
use super::piano_hit_geometry;
use crate::advanced_parts;
use crate::layout;
use crate::library_feedback;
use crate::library_sort;
use crate::metronome;
use crate::notation;
use crate::play_span;
use crate::popups;
use crate::progress_breakdown;
use crate::retro_input;
use crate::song_setup;
use gtk4 as gtk;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use std::time::Instant;

/// Primary press at scene coordinates and its application action; also used
/// by the MCP `click` tool.
pub(crate) fn handle_press(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
    x: f64,
    y: f64,
) {
    if crate::modal::is_open(window) {
        return;
    }
    let action = state.borrow_mut().press(x, y);
    handle_action(state, drawing, window, action);
}

impl State {
    pub(crate) fn update_pointer(&mut self, x: f64, y: f64) -> bool {
        if self.screen == Screen::TimbreSetup
            && self.part_editor.timbre_volume_drag.is_some()
            && x >= 0.
        {
            let slider = self.instrument_volume_rects()[1];
            let gain = ((x - slider.x) / slider.w * 100.).round().clamp(0., 100.) as u8;
            let changed = self.part_editor.timbre_volume_drag != Some(gain);
            self.part_editor.timbre_volume_drag = Some(gain);
            return changed;
        }
        if self.transport_clock.speed_repeat.is_some_and(|r| {
            r.input == SpeedInput::Mouse && self.speed_button_at(x, y) != Some(r.delta)
        }) {
            self.transport_clock.speed_repeat = None;
        }
        let (action, profile) = if self.screen == Screen::Home {
            (
                self.visual_layout.title_layout.action_at(x, y),
                self.visual_layout.title_layout.profile.hit(x, y),
            )
        } else {
            (None, false)
        };
        let score_hover = if self.free_score_visible()
            && (0. ..self.visual_layout.stage_width).contains(&x)
            && y >= 0.
        {
            Some((x, y))
        } else {
            None
        };
        let score_changed = self.free_session.free_score_hover != score_hover;
        self.free_session.free_score_hover = score_hover;
        let hover = self.advanced_parts_palette_hover_at(x, y);
        let scroll_hover = self.screen == Screen::PartSetup
            && advanced_parts::native_scroll_limit(self.advanced_card_count()) > 0.
            && (self.visual_layout.stage_width - 13. ..self.visual_layout.stage_width - 5.)
                .contains(&x)
            && (advanced_parts::PANE_TOP..advanced_parts::PANE_BOTTOM).contains(&y);
        let changed = score_changed
            || self.title_hover != action
            || self.profile_hover != profile
            || self.part_editor.parts_palette_hover != hover
            || self.part_editor.parts_scroll_hover != scroll_hover;
        self.title_hover = action;
        self.profile_hover = profile;
        self.part_editor.parts_palette_hover = hover;
        self.part_editor.parts_scroll_hover = scroll_hover;
        changed
    }
    pub(crate) fn pointer_moved(&mut self) {
        self.cursor_last_motion = Instant::now();
        self.cursor_hidden = false;
    }

    pub(crate) fn press(&mut self, x: f64, y: f64) -> Action {
        self.settings_nav.ui_tooltip = None;
        if self.hotplug_press(x, y) {
            return Action::None;
        }
        if y < self.visual_layout.play_layout.header_h && self.cinema_hud_alpha() < 0.2 {
            self.pointer_moved();
            return Action::None;
        }
        // Pointer input hides the keyboard focus indicator.
        self.settings_nav.keyboard_nav_visible = false;
        self.library_feedback_data.library_nav = None;
        if self.screen == Screen::Play && self.game_help_open {
            self.game_help_open = false;
            return Action::None;
        }
        if self.midi_input_state.midi_disconnect_visible {
            let r = self.midi_disconnect_rect();
            if hit(x, y, r.x + 20., r.y + 15., 108., 42.) {
                self.midi_input_state.midi_disconnect_visible = false;
            }
            return Action::None;
        }
        // Header tools always dismiss their current popover before any panel
        // or score can consume the click. Different tools switch directly.
        if self.screen == Screen::Play && y < 44. {
            let tool = if self.free_session.free_play {
                self.visual_layout.free_play_header.toolbox_action(x, y)
            } else {
                self.visual_layout.play_layout.toolbox_action(x, y)
            };
            let kind = tool.and_then(|id| match id {
                "display" => Some(popups::Kind::Display),
                "labels" => Some(popups::Kind::Labels),
                "zoom" => Some(popups::Kind::Zoom),
                "bookmarks" => Some(popups::Kind::Bookmarks),
                "metronome" => Some(popups::Kind::Metronome),
                _ => None,
            });
            if let Some((current, _)) = self.popup {
                self.popup = None;
                if kind == Some(current) {
                    return Action::None;
                }
                if tool.is_some() {
                    return self.press_play_screen(x, y);
                }
            }
            if tool.is_some() {
                self.free_rhythm.free_tracks_popup = false;
                self.free_rhythm.free_track_editor = None;
                self.free_rhythm.free_beat_popup = false;
                self.free_session.free_score_context = None;
            }
        }
        if self.score_header_click(x, y) {
            return Action::None;
        }
        if self.free_beat_style_click(x, y) {
            return Action::None;
        }
        if self.free_score_visible()
            && self.popup.is_none()
            && self.visual_layout.free_play_header.tracks.hit(x, y)
        {
            if self.free_session.free_score.capture.is_some() {
                self.stop_free_score_transport(true);
            }
            self.free_rhythm.free_tracks_popup = false;
            self.free_rhythm.free_track_editor = None;
            return Action::FreeScoreCommand(crate::free_score_ui::ScoreCommand::Tracks);
        }
        if self.free_track_click(x, y) {
            return Action::None;
        }
        if self.free_score_click(x, y) {
            if let Some(command) = self.free_session.free_score_command.take() {
                return Action::FreeScoreCommand(command);
            }
            if std::mem::take(&mut self.free_session.free_score_help_requested) {
                return Action::FreeScoreHelp;
            }
            if std::mem::take(&mut self.free_session.free_score.request_open) {
                return Action::OpenFreeScore;
            }
            return Action::None;
        }
        if let Some(action) = self.free_record_click(x, y) {
            return action;
        }
        if self.screen == Screen::Play
            && self.practice_session.rhythm.is_some()
            && !(620. + self.visual_layout.stage_height - UI_H
                ..766. + self.visual_layout.stage_height - UI_H)
                .contains(&y)
        {
            self.message =
                "Exercice Rythme/Récital : commandes verrouillées (Ctrl+F7 pour arrêter)".into();
            return Action::None;
        }
        if self.screen == Screen::Play
            && self.practice_session.rhythm.is_none()
            && !self.hold_mode
            && self
                .practice_session
                .lesson
                .as_ref()
                .is_some_and(|l| !l.completed() && l.good() + l.errors() == 0)
            && self.sheet_view().is_none_or(|view| view.mixed)
            && hit(
                x,
                y,
                530.,
                101. + self.sheet_view().map_or(0., |view| view.region.h),
                180.,
                32.,
            )
        {
            self.start_recital();
            return Action::None;
        }
        if self.screen == Screen::Play && self.parts_click(x, y) {
            return Action::None;
        }
        if self.screen == Screen::Play && self.choose_fingering_at(x, y) {
            return Action::None;
        }
        if self.screen == Screen::Play && self.loop_overlay {
            if self.visual_layout.play_layout.toolbox_action(x, y) == Some("loops") {
                self.enable_loop(!self.loop_state.loop_playback);
                return Action::None;
            }
            if let Some((which, forward)) = self.loop_state.loop_layout.step_at(
                self.visual_layout.stage_width,
                self.visual_layout.stage_height,
                x,
                y,
            ) {
                self.step_loop_boundary(which, forward);
                return Action::None;
            }
            if let Some(errors) = self.loop_state.loop_layout.errors_at(
                self.visual_layout.stage_width,
                self.visual_layout.stage_height,
                x,
                y,
            ) {
                self.set_loop_max_errors(errors);
                return Action::None;
            }
            if let Some(delay) = self.loop_state.loop_layout.delay_at(
                self.visual_layout.stage_width,
                self.visual_layout.stage_height,
                x,
                y,
            ) {
                self.set_loop_delay(delay);
                return Action::None;
            }
            if let Some(index) = self.loop_state.loop_layout.action_at(
                self.visual_layout.stage_width,
                self.visual_layout.stage_height,
                x,
                y,
            ) {
                self.apply_loop_button(index);
                return Action::None;
            }
            if self.visual_layout.play_layout.toolbox_action(x, y) != Some("loops")
                && (hit(
                    x,
                    y,
                    0.,
                    575. + self.visual_layout.stage_height - UI_H,
                    self.visual_layout.stage_width,
                    27.,
                ) || self.sheet_view().is_some_and(|v| v.region.hit(x, y)))
            {
                // Allow seeking on the progress bar or score while the
                // loop editor remains visible; its own buttons win.
            } else {
                self.loop_overlay = false;
                if self.visual_layout.play_layout.toolbox_action(x, y) != Some("loops") {
                    return Action::None;
                }
            }
        }
        if self.screen == Screen::Play
            && let Some((kind, anchor)) = self.popup
        {
            let spec = self.popup_layout(kind);
            let bounds = spec.bounds_in(anchor, self.visual_layout.stage_width);
            if kind == popups::Kind::Display
                && self.settings_nav.settings_detail.0
                && (layout::Rect {
                    x: bounds.x + 18.,
                    y: bounds.y + 3.,
                    w: bounds.w - 36.,
                    h: 22.,
                })
                .hit(x, y)
            {
                self.toggle_settings_detail();
                return Action::None;
            }
            let action = spec.action_at(bounds, x, y).map(str::to_owned);
            let sheet_track = (kind == popups::Kind::Display
                && action.as_deref() == Some("sheetSize"))
            .then(|| spec.row_bounds(bounds, 2))
            .flatten()
            .map(Self::metronome_slider_track)
            .filter(|track| track.hit(x, y));
            if let Some(track) = sheet_track {
                self.set_staff_size(notation::sheet_size_from_fraction((x - track.x) / track.w));
                return Action::None;
            }
            if kind == popups::Kind::Metronome && action.as_deref() == Some("velocity") {
                if let Some(row) = spec
                    .rows
                    .iter()
                    .position(|row| row.id == "velocity")
                    .and_then(|i| spec.row_bounds(bounds, i))
                {
                    let track = Self::metronome_slider_track(row);
                    if track.hit(x, y) {
                        let slider = ((x - track.x) / track.w * 200.).clamp(0., 200.);
                        let mut settings = self.metronome;
                        settings.velocity = metronome::Settings::velocity_from_slider(slider);
                        self.set_metronome(settings);
                    }
                }
                return Action::None;
            }
            if let Some(id) = action {
                if id == "detailMode" {
                    self.toggle_settings_detail();
                    return Action::None;
                }
                if kind == popups::Kind::Display && id == "cinemaBackground" {
                    self.popup = None;
                    return Action::CinemaMedia;
                }
                if kind == popups::Kind::Display && id == "cinemaIntensity" {
                    self.popup = None;
                    return Action::CinemaEffects;
                }
                self.popup_action(kind, &id);
                return Action::None;
            }
            self.popup = None;
            let icon = if self.free_session.free_play {
                self.visual_layout.free_play_header.toolbox_action(x, y)
            } else {
                self.visual_layout.play_layout.toolbox_action(x, y)
            };
            if icon.is_none()
                || matches!(
                    (kind, icon),
                    (popups::Kind::Display, Some("display"))
                        | (popups::Kind::Labels, Some("labels"))
                        | (popups::Kind::Zoom, Some("zoom"))
                        | (popups::Kind::Bookmarks, Some("bookmarks"))
                        | (popups::Kind::Metronome, Some("metronome"))
                )
            {
                return Action::None;
            }
        }
        match self.screen {
            Screen::Home => return self.press_home_screen(x, y),
            Screen::Library => return self.press_library_screen(x, y),
            Screen::SongSetup if self.song_setup_layout.results_button().hit(x, y) => {
                self.message.clear();
                self.benchmark_page = 0;
                self.screen = Screen::Benchmark;
            }
            Screen::SongSetup => return self.press_song_setup_screen(x, y),
            Screen::Folders => return self.folder_click(x, y),
            Screen::FolderHelp => return self.folder_help_click(x, y),
            Screen::Shortcuts => self.shortcuts_click(x, y),
            Screen::MidiOutputs => self.midi_outputs_click(x, y),
            Screen::KeyLights => self.key_lights_click(x, y),
            Screen::Profiles => return self.profile_manager_click(x, y),
            Screen::ProfileDeleteConfirm => return self.profile_delete_click(x, y),
            Screen::RecycleConfirm => return self.recycle_click(x, y),
            Screen::Benchmark => self.benchmark_click(x, y),
            Screen::PartSetup => self.advanced_parts_click(x, y),
            Screen::TimbreSetup => self.timbre_click(x, y),
            Screen::SplitSetup => self.split_setup_click(x, y),
            Screen::Settings => return self.press_settings_screen(x, y),
            Screen::Play => return self.press_play_screen(x, y),
        }
        Action::None
    }

    fn press_home_screen(&mut self, x: f64, y: f64) -> Action {
        if self.visual_layout.title_layout.profile.hit(x, y) {
            self.profile_data.profile_return = Screen::Home;
            self.profile_data.profile_selected = self.profile_data.profile_idx;
            self.profile_data.profile_page = self.profile_data.profile_idx / 12;
            self.screen = Screen::Profiles;
        } else {
            match self.visual_layout.title_layout.action_at(x, y) {
                Some(0) => self.screen = Screen::Library,
                Some(1) => {
                    if !self.play_stop() {
                        return Action::None;
                    }
                    self.screen = Screen::Play;
                    self.free_rhythm.free_play_previous_speed = Some(self.transport_clock.speed);
                    self.free_session.free_play = true;
                    self.transport_clock.speed = self.free_rhythm.free_play_tempo.factor();
                    if let Some(audio) = &self.audio_state.synth {
                        audio.speed(self.transport_clock.speed);
                    }
                    self.free_session.free_recorder.clear();
                    self.free_session.free_roll.clear();
                    self.song = None;
                    self.play_span = play_span::PlaySpan::default();
                    self.score_timing = None;
                    self.native_source_times = None;
                    self.sheet = None;
                    self.visible_notes = None;
                    self.bookmarks = None;
                    self.fingering_state.finger_assignments = None;
                    self.fingering_state.finger_selected = None;
                    self.fingering_state.finger_slot = 0;
                    self.fingering_state.finger_edit = false;
                    self.loop_state.loop_store = None;
                    self.practice_session.lesson = None;
                    self.timeline = None;
                    self.measure_marks.clear();
                    self.transport_clock.seconds = 0.;
                }
                Some(2) => {} // Commercial unlocking is intentionally out of scope.
                Some(3) => {
                    self.settings_return = Screen::Home;
                    self.screen = Screen::Settings;
                }
                Some(4) => return Action::Quit,
                _ => {}
            }
        }
        Action::None
    }

    fn press_library_screen(&mut self, x: f64, y: f64) -> Action {
        if let Some(popup) = self.library_feedback_data.library_feedback_popup.clone() {
            let (panel, slider, clear) = self.library_feedback_popup_rects(&popup);
            if clear.hit(x, y) {
                let result = self.library_feedback_data.library_feedback.set(
                    &popup.source.to_string_lossy(),
                    popup.field,
                    0,
                );
                if let Err(error) = result {
                    self.message = format!("Note de bibliothèque non enregistrée : {error}");
                }
                self.library_feedback_data.library_feedback_popup = None;
                return Action::None;
            }
            if slider.hit(x, y) {
                let step = match popup.field {
                    library_feedback::Field::Rating => 25.,
                    library_feedback::Field::Difficulty => 10.,
                };
                let proportion = ((x - slider.x) / slider.w).clamp(0., 1.);
                let value = ((proportion * 100. / step).round() * step) as u8;
                if let Err(error) = self.library_feedback_data.library_feedback.set(
                    &popup.source.to_string_lossy(),
                    popup.field,
                    value,
                ) {
                    self.message = format!("Note de bibliothèque non enregistrée : {error}");
                }
                self.library_feedback_data.library_feedback_popup = None;
                return Action::None;
            }
            if panel.hit(x, y) {
                return Action::None;
            }
            self.library_feedback_data.library_feedback_popup = None;
        }
        let layout = &self.visual_layout.library_layout;
        if hit(x, y, 0., 0., 120., 50.) {
            // Leaving the library stops the preview.
            if self.playing && self.library_feedback_data.library_click.is_some() {
                self.pause();
            }
            if !self.leave_retro_folder() {
                self.screen = Screen::Home;
            }
        } else if hit(
            x,
            y,
            (self.visual_layout.stage_width - 286.) / 2.,
            layout.footer.y + (layout.footer.h - 38.) / 2.,
            286.,
            38.,
        ) {
            let previous = self.library_feedback_data.library_sort;
            if x >= self.visual_layout.stage_width / 2. + 85. {
                self.library_feedback_data.library_sort.toggle_direction();
            } else {
                self.library_feedback_data.library_sort.cycle_column();
            }
            self.library_data.offset = 0;
            if let Err(error) = self
                .library_feedback_data
                .library_sort
                .save_changes(&library_sort::Preferences::default_path(), &previous)
            {
                self.library_feedback_data.library_sort = previous;
                self.message = format!("Tri de bibliothèque non enregistré : {error}");
            }
        } else if layout.import.hit(x, y) {
            return Action::OpenFile;
        } else if self
            .library_compose_button_span(layout)
            .is_some_and(|(bx, bw)| hit(x, y, bx, layout.import.y, bw, layout.import.h))
        {
            return Action::Compose;
        } else if hit(
            x,
            y,
            layout.import.x + layout.import.w + 12.,
            layout.import.y,
            self.library_folders_button_width(layout),
            layout.import.h,
        ) {
            self.screen = Screen::Folders;
            self.message.clear();
        } else if layout.search.hit(x, y) {
            if x >= layout.search.x + layout.search.w - 34. {
                self.library_data.library_search.clear();
                self.library_data.offset = 0;
            }
        } else if layout.breadcrumb.hit(x, y) {
            if self.leave_retro_folder() {
                return Action::None;
            }
            if let Some(target) = self.library_breadcrumb_target(x) {
                match target {
                    LibraryBreadcrumbTarget::Root => {
                        self.library_data.library_group.clear();
                        self.library_data.library_all_songs = false;
                        self.library_data.library_folder = None;
                    }
                    LibraryBreadcrumbTarget::AllSongs => {
                        self.library_data.library_group.clear();
                        self.library_data.library_all_songs = true;
                        self.library_data.library_folder = None;
                    }
                    LibraryBreadcrumbTarget::Metadata(depth) => {
                        self.library_data.library_group.truncate(depth);
                        self.library_data.library_all_songs = false;
                        self.library_data.library_folder = None;
                    }
                    LibraryBreadcrumbTarget::Folder(folder) => {
                        self.library_data.library_group.clear();
                        self.library_data.library_all_songs = true;
                        self.library_data.library_folder = Some(folder);
                    }
                }
                self.library_data.offset = 0;
            }
        } else if let Some(row) = layout.row_at(x, y) {
            let key = self.library_view_key();
            // A query/navigation change can arrive before the next
            // draw. Never hit-test the new rows against the old image.
            if self
                .library_data
                .displayed_library
                .as_ref()
                .is_some_and(|d| !d.view.key.same_navigation(&key))
            {
                return Action::None;
            }
            let (view, offset) = self
                .library_data
                .displayed_library
                .as_ref()
                .filter(|displayed| displayed.view.key.same_navigation(&key))
                .map(|displayed| (Rc::clone(&displayed.view), displayed.offset))
                .unwrap_or_else(|| (self.library_view(), self.library_data.offset));
            let index = offset + row;
            let groups = &view.groups;
            let filtered = &view.songs;
            if index == 0 && matches!(groups.first(), Some(LibraryEntry::AllSongs)) {
                self.library_data.library_group.clear();
                self.library_data.library_all_songs = true;
                self.library_data.library_folder = None;
                self.library_data.offset = 0;
            } else if index < groups.len() {
                match &groups[index] {
                    LibraryEntry::AllSongs => {
                        self.library_data.library_group.clear();
                        self.library_data.library_all_songs = true;
                        self.library_data.library_folder = None;
                    }
                    LibraryEntry::MetadataGroup(name) => {
                        self.library_data.library_group.push(name.clone());
                    }
                    LibraryEntry::Folder(folder, _) => {
                        self.library_data.library_all_songs = true;
                        self.library_data.library_folder = Some(folder.clone());
                    }
                }
                self.library_data.offset = 0;
            } else if let Some(path) = filtered.get(index - groups.len()).cloned() {
                if self.library_data.retro_folder.is_none()
                    && !self.library_data.songs.contains(&path)
                {
                    self.message = "Ce morceau a disparu de la bibliothèque".into();
                    return Action::None;
                }
                let row_height = layout.row_height;
                let row_y = layout.rows.y + row as f64 * row_height;
                let slider_h = 40_f64.min(row_height);
                let slider_y = row_y + (row_height - slider_h) / 2.;
                let rating = layout::Rect {
                    x: self.visual_layout.stage_width - 166.,
                    y: slider_y,
                    w: 86.,
                    h: slider_h,
                };
                let difficulty = layout::Rect {
                    x: self.visual_layout.stage_width - 274.,
                    y: slider_y,
                    w: 70.,
                    h: slider_h,
                };
                if rating.hit(x, y) {
                    self.library_feedback_data.library_feedback_popup =
                        Some(library_feedback::Popup {
                            source: path,
                            field: library_feedback::Field::Rating,
                            anchor: rating,
                        });
                } else if difficulty.hit(x, y) {
                    self.library_feedback_data.library_feedback_popup =
                        Some(library_feedback::Popup {
                            source: path,
                            field: library_feedback::Field::Difficulty,
                            anchor: difficulty,
                        });
                } else if x >= self.visual_layout.stage_width - 58. {
                    if self.library_data.retro_folder.is_some() {
                        return Action::None;
                    }
                    self.library_data.recycle_candidate = Some(path.clone());
                    self.screen = Screen::RecycleConfirm;
                } else {
                    // A single click selects a song; a double-click opens its setup screen.
                    let now = Instant::now();
                    let repeated = self
                        .library_feedback_data
                        .library_click
                        .as_ref()
                        .is_some_and(|(p, at)| {
                            *p == *path && now.duration_since(*at) < Duration::from_millis(400)
                        });
                    self.library_feedback_data.library_click = Some((path.clone(), now));
                    if let Some((source, options)) = self.library_retro_target(&path) {
                        self.start_library_retro(
                            &source,
                            options,
                            if repeated {
                                retro_input::Intent::Setup
                            } else {
                                retro_input::Intent::Preview
                            },
                        );
                    } else if repeated {
                        // Stop preview playback before entering song setup.
                        if self.playing {
                            self.pause();
                        }
                        self.load(&path);
                        if self.screen == Screen::Play {
                            self.start_song_setup();
                        }
                    } else if self.load_library_preview(&path) {
                        // Use a reference timestamp after
                        // loading, which may take longer than the
                        // double-click interval and otherwise delays the
                        // second click beyond its deadline.
                        self.library_feedback_data.library_click =
                            Some((path.clone(), Instant::now()));
                    }
                }
            }
        }
        Action::None
    }

    fn press_song_setup_screen(&mut self, x: f64, y: f64) -> Action {
        if hit(
            x,
            y,
            7.,
            self.song_setup_layout.details_top + 178.,
            167.,
            50.,
        ) {
            self.toggle_song_percussion();
        } else if hit(
            x,
            y,
            7.,
            self.song_setup_layout.details_top + 236.,
            167.,
            50.,
        ) {
            self.toggle_program_change();
        } else if hit(
            x,
            y,
            7.,
            self.song_setup_layout.details_top + 294.,
            167.,
            50.,
        ) {
            self.toggle_clean_expression(false);
        } else if let Some(tab) =
            progress_breakdown::Tab::from_click(x, y, self.song_setup_layout.details_top)
        {
            self.song_setup_details = tab;
        } else {
            match self.song_setup_layout.hit(x, y) {
                Some(song_setup::Choice::Back) => self.screen = Screen::Library,
                Some(song_setup::Choice::Continue) => self.continue_song_setup(),
                Some(song_setup::Choice::Select(mode, hand)) => {
                    self.song_setup_mode = mode;
                    self.practice_hand = hand;
                }
                Some(song_setup::Choice::Hands) => {
                    self.screen = Screen::PartSetup;
                    self.part_editor.parts_overlay = false;
                    self.part_editor.parts_page = 0;
                    self.part_editor.parts_first_index = 0;
                    self.part_editor.parts_scroll_px = 0.;
                    self.part_editor.parts_mode_popup = None;
                    self.part_editor.parts_color_popup = None;
                    self.open_advanced_cards();
                    self.refresh_parts_card_palette();
                    self.message = "Attribuez les instruments avant le choix de main".into();
                }
                None => {}
            }
        }
        Action::None
    }

    fn press_settings_screen(&mut self, x: f64, y: f64) -> Action {
        if self
            .settings_scrollbar()
            .is_some_and(|(track, _)| track.hit(x, y))
        {
            self.scroll_settings_at(y);
            return Action::None;
        }
        if self.settings_toggle_rect().hit(x, y) {
            self.toggle_settings_detail();
            return Action::None;
        }
        if self.settings_nav.settings_tab == 1
            && let Some(pitch) = self.midi_keyboard_hit(x, y)
        {
            self.choose_midi_keyboard_pitch(pitch);
            return Action::None;
        }
        if self.visual_layout.settings_layout.back.hit(x, y) {
            self.screen = self.settings_return;
        } else if let Some(tab) =
            self.visual_layout
                .settings_layout
                .tab_at(x, y, Self::SETTINGS_TABS.len())
        {
            self.settings_nav.settings_tab = tab;
            self.settings_nav.settings_scroll_px = 0.;
            self.settings_nav.keyboard_focus = 0;
        } else if let Some(index) = self.settings_row_at(x, y) {
            let zone = if self.settings_row_has_steppers(index)
                && !self
                    .settings_stepper_rects(index)
                    .iter()
                    .any(|r| r.hit(x, y))
            {
                SettingsRowZone::Whole
            } else {
                self.settings_row_zone(index, x)
            };
            return self
                .settings_row_action(index, zone)
                .unwrap_or(Action::None);
        }
        Action::None
    }

    fn press_play_screen(&mut self, x: f64, y: f64) -> Action {
        let (center, toolbox, back) = if self.free_session.free_play {
            let ui = &self.visual_layout.free_play_header;
            let center = if ui.speed_down.hit(x, y) {
                Some("speedDown".to_owned())
            } else if ui.speed_up.hit(x, y) {
                Some("speedUp".to_owned())
            } else {
                None
            };
            (
                center,
                ui.toolbox_action(x, y).map(str::to_owned),
                ui.back.hit(x, y),
            )
        } else {
            (
                self.visual_layout
                    .play_layout
                    .center_action(x, y)
                    .map(str::to_owned),
                self.visual_layout
                    .play_layout
                    .toolbox_action(x, y)
                    .map(str::to_owned),
                self.visual_layout.play_layout.back.hit(x, y),
            )
        };
        if back {
            if self.close_free_score_editor() {
                return Action::None;
            }
            if !self.free_record_can_leave() {
                return Action::None;
            }
            self.leave_play_screen(if self.song_setup_origin && !self.free_session.free_play {
                Screen::SongSetup
            } else {
                Screen::Home
            });
        } else if !self.free_session.free_play && self.visual_layout.play_layout.help.hit(x, y) {
            self.popup = None;
            self.game_help_scroll = 0;
            self.game_help_open = true;
        } else if !self.free_session.free_play
            && self.visual_layout.play_layout.learned_toggle.hit(x, y)
        {
            self.toggle_learning();
        } else if let Some(action) = center {
            match action.as_str() {
                "playPause" => self.toggle_playback(),
                "previousBookmark" => self.jump_bookmark(false),
                "nextBookmark" => self.jump_bookmark(true),
                "speedDown" | "speedUp" => {
                    if let Some(delta) = self.speed_button_at(x, y) {
                        self.begin_speed_repeat(SpeedInput::Mouse, delta);
                    }
                }
                _ => {}
            }
        } else if let Some(action) = toolbox {
            match action.as_str() {
                "display" | "labels" | "zoom" | "bookmarks" | "metronome" => {
                    let kind = match action.as_str() {
                        "display" => popups::Kind::Display,
                        "labels" => popups::Kind::Labels,
                        "bookmarks" => popups::Kind::Bookmarks,
                        "metronome" => popups::Kind::Metronome,
                        _ => popups::Kind::Zoom,
                    };
                    let tools = if self.free_session.free_play {
                        &self.visual_layout.free_play_header.toolbox
                    } else {
                        &self.visual_layout.play_layout.toolbox
                    };
                    if let Some(anchor) = tools
                        .iter()
                        .find(|item| item.id == action)
                        .map(|item| item.rect)
                    {
                        self.popup = Some((kind, anchor));
                    }
                }
                "fingerHints" => self.toggle_finger_editor(),
                "screenSize" => return Action::ToggleFullscreen,
                "loops" => self.enable_loop(!self.loop_state.loop_playback),
                _ => self.message = "Outil de la barre supérieure pas encore porté.".into(),
            }
        } else if let Some(view) = self.sheet_view().filter(|view| view.region.hit(x, y)) {
            let seconds = self
                .sheet
                .as_ref()
                .zip(self.score_timing.as_ref())
                .and_then(|(sheet, score)| sheet.seek_at(score, view, x, y));
            if let Some(seconds) = seconds {
                self.seek(seconds);
                if let Some(sheet) = &self.sheet {
                    sheet.resume_at(view, self.transport_clock.seconds);
                }
            }
        } else if hit(
            x,
            y,
            0.,
            575. + (self.visual_layout.stage_height - UI_H),
            self.visual_layout.stage_width,
            27.,
        ) {
            if self.song.is_some() {
                let seconds = self.play_span.time_at(x / self.visual_layout.stage_width);
                self.seek(seconds);
            }
        } else if (620. + (self.visual_layout.stage_height - UI_H)
            ..766. + (self.visual_layout.stage_height - UI_H))
            .contains(&y)
        {
            let (base_low, base_high) = self.note_range();
            let (low, high) =
                expand_piano_range(base_low, base_high, self.visual_layout.stage_width);
            if let Some(pitch) = piano_hit_geometry(
                x,
                y - (self.visual_layout.stage_height - UI_H),
                low,
                high,
                self.visual_layout.stage_width,
                self.piano_geometry(low, high),
            ) {
                self.release_mouse();
                self.manual_note_source(pitch, true, 1);
                self.mouse_pitch = Some(pitch);
            }
        }
        Action::None
    }

    pub(crate) fn scroll(&mut self, dy: f64) {
        self.scroll_modified(dy, false);
    }
    pub(crate) fn scroll_modified(&mut self, dy: f64, control: bool) {
        if !dy.is_finite()
            || self.hotplug_visible()
            || self.midi_input_state.midi_disconnect_visible
        {
            return;
        }
        if self.screen == Screen::Play {
            if self.free_score_input_ready() && !control && dy != 0. {
                self.stop_free_score_transport(true);
                let duration = self.free_session.free_score.duration;
                self.free_session
                    .free_score
                    .move_measure(if dy > 0. { 1 } else { -1 });
                self.free_session.free_score.duration = duration;
                self.free_session.free_score_hover = None;
                self.score_clear_selection();
                return;
            }
            if self.game_help_open {
                self.scroll_game_help(dy);
                return;
            }
            let dy = dy.clamp(-32., 32.);
            if self.practice_session.rhythm.is_some()
                || self.game_help_open
                || self.popup.is_some()
                || self.fingering_state.finger_edit
                || self.loop_overlay
                || self.midi_input_state.midi_disconnect_visible
            {
                return;
            }
            if control {
                // The shortcut accepts an axis value; use a fixed local detent scale.
                self.adjust_playback_speed(-0.10 * dy);
            } else if !self.playing
                && !self.free_session.free_play
                && self.song.is_some()
                && dy != 0.
            {
                self.seek(self.transport_clock.seconds + 0.5 * dy);
            }
            return;
        }
        if self.screen == Screen::PartSetup {
            let count = self.advanced_card_count();
            let next = advanced_parts::scroll_pixels(self.part_editor.parts_scroll_px, count, dy);
            if (next - self.part_editor.parts_scroll_px).abs() > 0.00001 {
                self.part_editor.parts_scroll_px = next;
                self.part_editor.parts_first_index = advanced_parts::first_visible_at(next);
                self.part_editor.parts_page =
                    self.part_editor.parts_first_index / advanced_parts::VISIBLE;
                self.part_editor.advanced_prepared_popup = None;
                self.part_editor.parts_mode_popup = None;
                self.part_editor.parts_color_popup = None;
            }
        }
        if self.screen == Screen::Library {
            self.library_feedback_data.library_feedback_popup = None;
            let max = self
                .library_row_count()
                .saturating_sub(self.visual_layout.library_layout.visible_rows());
            let offset = self.library_data.offset as isize + (dy * 3.).round() as isize;
            self.library_data.offset = offset.clamp(0, max as isize) as usize;
        }
        if self.screen == Screen::Folders {
            self.scroll_folders(dy);
        }
        if self.screen == Screen::Shortcuts && self.settings_nav.shortcut_capture.is_none() {
            self.scroll_shortcuts(dy);
        }
        if self.screen == Screen::Settings {
            let row_step = self.settings_row_step();
            self.settings_nav.settings_scroll_px = (self.settings_nav.settings_scroll_px
                + dy * row_step)
                .clamp(0., self.settings_scroll_max());
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Desktop keyboard input and shortcut handling.

use super::LibraryEntry;
use super::LibraryViewStatus;
use super::Screen;
use super::SpeedInput;
use super::State;
use super::handle_action;
use crate::free_score_ui;
use crate::latency;
use crate::retro_input;
use gtk4 as gtk;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

/// Key press through the window controller path; also used by the MCP
/// `key` tool so both inputs behave identically.
pub(crate) fn handle_key_press(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
    key: gdk::Key,
    modifiers: gdk::ModifierType,
    desktop_ms: Option<u32>,
) -> glib::Propagation {
    if crate::modal::is_open(window) {
        if key == gdk::Key::Escape {
            crate::modal::cancel_top(window);
        }
        return glib::Propagation::Stop;
    }
    if !modifiers.intersects(
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK,
    ) && state.borrow_mut().practice_piano_key(key, true, desktop_ms)
    {
        drawing.queue_draw();
        return glib::Propagation::Stop;
    }
    if state.borrow_mut().shortcut_keypress(key, modifiers) {
        drawing.queue_draw();
        return glib::Propagation::Stop;
    }
    let help_open = {
        let app_state = state.borrow();
        app_state.screen == Screen::Play && app_state.game_help_open
    };
    if help_open {
        let mut app = state.borrow_mut();
        match key {
            gdk::Key::Up => app.scroll_game_help(-1.),
            gdk::Key::Down => app.scroll_game_help(1.),
            gdk::Key::Page_Up => app.scroll_game_help(-12.),
            gdk::Key::Page_Down => app.scroll_game_help(12.),
            gdk::Key::Home => app.game_help_scroll = 0,
            gdk::Key::End => app.scroll_game_help(64.),
            _ => {
                app.dispatch_shortcut(key, modifiers);
            }
        }
        drop(app);
        drawing.queue_draw();
        return glib::Propagation::Stop;
    }
    if state.borrow().screen == Screen::Play
        && modifiers.contains(gdk::ModifierType::CONTROL_MASK)
        && matches!(key, gdk::Key::F2 | gdk::Key::F5)
    {
        let mut app_state = state.borrow_mut();
        if key == gdk::Key::F2 {
            app_state.next_lesson_track();
        } else {
            app_state.toggle_hold_mode();
        }
        drawing.queue_draw();
        return glib::Propagation::Stop;
    }
    if key != gdk::Key::Escape && state.borrow().matches_fullscreen_shortcut(key, modifiers) {
        if window.is_fullscreen() {
            window.unfullscreen();
        } else {
            window.fullscreen();
        }
        drawing.queue_draw();
        return glib::Propagation::Stop;
    }
    if modifiers.contains(gdk::ModifierType::CONTROL_MASK)
        && matches!(key, gdk::Key::r | gdk::Key::R)
    {
        state.borrow_mut().start_recital();
        drawing.queue_draw();
        return glib::Propagation::Stop;
    }
    if state.borrow().free_score_input_ready() && key == gdk::Key::F1 {
        free_score_ui::show_score_help(state, drawing, window);
        return glib::Propagation::Stop;
    }
    if key == gdk::Key::Escape {
        if state.borrow_mut().score_escape() {
            drawing.queue_draw();
            return glib::Propagation::Stop;
        }
        state.borrow_mut().key_at(key, true, desktop_ms);
        drawing.queue_draw();
        return glib::Propagation::Stop;
    }
    if state
        .borrow_mut()
        .free_score_key(key, modifiers, desktop_ms.is_some())
    {
        let command = state.borrow_mut().free_session.free_score_command.take();
        if let Some(command) = command {
            free_score_ui::show_score_command(state, drawing, window, command);
        }
        let open = std::mem::take(&mut state.borrow_mut().free_session.free_score.request_open);
        if open {
            free_score_ui::open_free_score_dialog(state, drawing, window);
        }
        drawing.queue_draw();
        return glib::Propagation::Stop;
    }
    if !modifiers.intersects(
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK,
    ) && state.borrow().free_score_input_ready()
        && let Some(index) = key
            .to_unicode()
            .and_then(|c| "qzsxedcrfvtgbyhnju".find(c.to_ascii_lowercase()))
    {
        let mut app = state.borrow_mut();
        let pitch = app.desktop_key_range().0 + index as u8;
        app.manual_note_at(pitch, true, 0, desktop_ms);
        drawing.queue_draw();
        return glib::Propagation::Stop;
    }
    if state.borrow_mut().dispatch_speed_repeat(key, modifiers) {
        drawing.queue_draw();
        return glib::Propagation::Stop;
    }
    if state.borrow_mut().dispatch_shortcut(key, modifiers) {
        drawing.queue_draw();
        return glib::Propagation::Stop;
    }
    state.borrow_mut().key_at(key, true, desktop_ms);
    let action = state.borrow_mut().settings_nav.keyboard_action.take();
    if let Some(action) = action {
        handle_action(state, drawing, window, action);
    }
    drawing.queue_draw();
    glib::Propagation::Proceed
}

impl State {
    pub(crate) fn key(&mut self, key: gdk::Key, pressed: bool) {
        self.key_at(key, pressed, None);
    }
    /// Musical keys are distinct from navigation and help overlays during
    /// an exercise. An actual text-entry dialog still owns key presses.
    pub(crate) fn practice_piano_key(
        &mut self,
        key: gdk::Key,
        down: bool,
        desktop_ms: Option<u32>,
    ) -> bool {
        if self.screen != Screen::Play
            || self.practice_session.lesson.is_none()
            || self.free_session.free_play
            || self.midi_input_state.midi_disconnect_visible
        {
            return false;
        }
        let Some(index) = key
            .to_unicode()
            .and_then(|c| "qzsxedcrfvtgbyhnju".find(c.to_ascii_lowercase()))
        else {
            return false;
        };
        let pitch = self.desktop_key_range().0 + index as u8;
        self.manual_note_at(pitch, down, 0, desktop_ms);
        true
    }
    pub(crate) fn release_held_desktop_key(
        &mut self,
        key: gdk::Key,
        desktop_ms: Option<u32>,
    ) -> bool {
        let Some(index) = key
            .to_unicode()
            .and_then(|c| "qzsxedcrfvtgbyhnju".find(c.to_ascii_lowercase()))
        else {
            return false;
        };
        let pitch = self.desktop_key_range().0 + index as u8;
        if !self.pressed.contains(&(0, pitch)) {
            return false;
        }
        self.manual_note_at(pitch, false, 0, desktop_ms);
        true
    }
    pub(crate) fn key_at(&mut self, key: gdk::Key, pressed: bool, desktop_ms: Option<u32>) {
        if !pressed && self.free_session.free_score_keys.remove(&key) {
            return;
        }
        if pressed && self.hotplug_key(key) {
            return;
        }
        if !pressed
            && self
                .transport_clock
                .speed_repeat
                .is_some_and(|r| r.input == SpeedInput::Key(key))
        {
            self.transport_clock.speed_repeat = None;
            return;
        }
        if self.midi_input_state.midi_disconnect_visible {
            if pressed && key == gdk::Key::Escape {
                self.midi_input_state.midi_disconnect_visible = false;
            }
            return;
        }
        if pressed
            && self.screen == Screen::TimbreSetup
            && !self.part_editor.global_timbre_picker
            && matches!(
                key,
                gdk::Key::minus
                    | gdk::Key::plus
                    | gdk::Key::KP_Add
                    | gdk::Key::KP_Subtract
                    | gdk::Key::Left
                    | gdk::Key::Right
            )
            && self.adjust_timbre_volume_key(matches!(
                key,
                gdk::Key::plus | gdk::Key::KP_Add | gdk::Key::Right
            ))
        {
            return;
        }
        if self.key_home_navigation(key, pressed) {
            return;
        }
        if self.key_library_navigation(key, pressed) {
            return;
        }
        if pressed && self.keyboard_navigate(key) {
            return;
        }
        if self.key_practice_shortcuts(key, pressed) {
            return;
        }
        if pressed && key == gdk::Key::Escape {
            if self.screen == Screen::Library
                && self.library_feedback_data.library_feedback_popup.is_some()
            {
                self.library_feedback_data.library_feedback_popup = None;
                return;
            }
            if self.screen == Screen::Library && self.leave_retro_folder() {
                return;
            }
            if self.screen == Screen::RecycleConfirm {
                self.library_data.recycle_candidate = None;
                self.screen = Screen::Library;
                return;
            }
            if self.screen == Screen::Settings {
                self.screen = self.settings_return;
                return;
            }
            if self.screen == Screen::MidiOutputs || self.screen == Screen::KeyLights {
                self.screen = Screen::Settings;
                return;
            }
            if self.screen == Screen::Shortcuts {
                self.settings_nav.shortcut_capture = None;
                self.screen = Screen::Settings;
                return;
            }
            if self.screen == Screen::Folders {
                self.screen = Screen::Library;
                return;
            }
            if self.screen == Screen::FolderHelp {
                self.screen = Screen::Folders;
                return;
            }
            if self.screen == Screen::ProfileDeleteConfirm {
                self.screen = Screen::Profiles;
                return;
            }
            if self.screen == Screen::Profiles {
                self.screen = self.profile_data.profile_return;
                return;
            }
            if self.screen == Screen::Benchmark {
                self.screen = Screen::SongSetup;
                return;
            }
            if self.screen == Screen::SongSetup {
                self.screen = Screen::Library;
                return;
            }
            if self.screen == Screen::TimbreSetup {
                self.part_editor.timbre_selected = None;
                self.part_editor.timbre_prepared = None;
                self.screen = if std::mem::take(&mut self.part_editor.global_timbre_picker) {
                    Screen::Settings
                } else {
                    Screen::PartSetup
                };
                return;
            }
            if self.screen == Screen::PartSetup {
                self.part_editor.advanced_prepared_popup = None;
                self.part_editor.parts_mode_popup = None;
                self.part_editor.parts_color_popup = None;
                self.screen = Screen::SongSetup;
                return;
            }
            if self.screen == Screen::SplitSetup {
                self.part_editor.split_draft = None;
                self.screen = Screen::PartSetup;
                return;
            }
            if self.screen == Screen::Play {
                if self.free_rhythm.free_track_editor.take().is_some() {
                    return;
                }
                if std::mem::take(&mut self.free_rhythm.free_tracks_popup)
                    || std::mem::take(&mut self.free_rhythm.free_beat_popup)
                {
                    return;
                }
                if self.popup.take().is_some() {
                    return;
                }
            }
            if self.close_free_score_editor() {
                return;
            }
            if !self.free_record_can_leave() {
                return;
            }
            self.leave_play_screen(if self.song_setup_origin && !self.free_session.free_play {
                Screen::SongSetup
            } else {
                Screen::Home
            });
        } else if pressed && key == gdk::Key::F10 && self.screen == Screen::Play {
            if self.practice_session.rhythm.is_some() {
                self.message = "Terminez l'exercice (Ctrl+F7) avant d'ouvrir les paramètres".into();
                return;
            }
            self.popup = None;
            self.settings_return = Screen::Play;
            self.screen = Screen::Settings;
            self.pause();
        } else if pressed && key == gdk::Key::space && self.screen == Screen::Play {
            self.toggle_playback();
        } else if pressed && key == gdk::Key::Left && self.screen == Screen::Play {
            self.step_measure(false);
        } else if pressed && key == gdk::Key::Right && self.screen == Screen::Play {
            self.step_measure(true);
        }
        if self.key_library_search(key, pressed) {
            return;
        }
        if self.screen == Screen::Play {
            const KEYS: &str = "qzsxedcrfvtgbyhnju";
            if let Some(c) = key.to_unicode()
                && let Some(index) = KEYS.find(c.to_ascii_lowercase())
            {
                self.manual_note_at(
                    self.desktop_key_range().0 + index as u8,
                    pressed,
                    0,
                    desktop_ms,
                );
            }
        }
    }

    fn key_home_navigation(&mut self, key: gdk::Key, pressed: bool) -> bool {
        if pressed && self.screen == Screen::Home {
            // Home screen keyboard navigation reuses
            // `title_hover`, so pointer hover and keyboard focus look alike.
            const HOME_ACTIONS: [usize; 4] = [0, 1, 3, 4];
            let position = self
                .title_hover
                .and_then(|index| HOME_ACTIONS.iter().position(|slot| *slot == index));
            match key {
                gdk::Key::Down | gdk::Key::Tab => {
                    let next = position.map_or(0, |index| (index + 1) % HOME_ACTIONS.len());
                    self.title_hover = Some(HOME_ACTIONS[next]);
                    return true;
                }
                gdk::Key::Up | gdk::Key::ISO_Left_Tab => {
                    let previous = position.map_or(0, |index| {
                        (index + HOME_ACTIONS.len() - 1) % HOME_ACTIONS.len()
                    });
                    self.title_hover = Some(HOME_ACTIONS[previous]);
                    return true;
                }
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                    if let Some(bounds) = self.title_hover.and_then(|index| {
                        self.visual_layout.title_layout.buttons.get(index).copied()
                    }) {
                        let centre = (bounds.x + bounds.w / 2., bounds.y + bounds.h / 2.);
                        self.settings_nav.keyboard_action = Some(self.press(centre.0, centre.1));
                    }
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn key_library_navigation(&mut self, key: gdk::Key, pressed: bool) -> bool {
        if pressed
            && self.screen == Screen::Library
            && self.library_feedback_data.library_feedback_popup.is_none()
        {
            let view = self.library_view();
            let songs = &view.songs;
            let current = self.library_selected_row(&view);
            let last = view.len().saturating_sub(1);
            let page = self.visual_layout.library_layout.visible_rows().max(1);
            let target = match key {
                gdk::Key::Down | gdk::Key::Tab => Some(current.map_or(0, |i| (i + 1).min(last))),
                gdk::Key::Up | gdk::Key::ISO_Left_Tab => {
                    Some(current.unwrap_or(0).saturating_sub(1))
                }
                gdk::Key::Home => Some(0),
                gdk::Key::End => Some(last),
                gdk::Key::Page_Up => Some(current.unwrap_or(0).saturating_sub(page)),
                gdk::Key::Page_Down => Some(current.unwrap_or(0).saturating_add(page).min(last)),
                _ => None,
            };
            if let Some(row) = target {
                if view.status != LibraryViewStatus::Ready || view.len() == 0 {
                    return true;
                }
                self.library_feedback_data.library_nav = Some((view.key.clone(), row));
                if row < view.groups.len() {
                    self.pause();
                    self.library_data.retro_pending = None;
                    self.library_data.retro_job = None;
                    self.library_feedback_data.library_click = None;
                    if row < self.library_data.offset {
                        self.library_data.offset = row;
                    } else if row >= self.library_data.offset + page {
                        self.library_data.offset = row + 1 - page;
                    }
                    return true;
                }
                if let Some(path) = songs.get(row - view.groups.len()).cloned() {
                    let visible = self.visual_layout.library_layout.visible_rows().max(1);
                    if row < self.library_data.offset {
                        self.library_data.offset = row;
                    } else if row >= self.library_data.offset + visible {
                        self.library_data.offset = row + 1 - visible;
                    }
                    self.library_feedback_data.library_click = Some((path.clone(), Instant::now()));
                    if let Some((source, options)) = self.library_retro_target(&path) {
                        self.start_library_retro(&source, options, retro_input::Intent::Preview);
                    } else {
                        self.load_library_preview(&path);
                    }
                }
                return true;
            }
            if key == gdk::Key::Return || key == gdk::Key::KP_Enter {
                if view.status != LibraryViewStatus::Ready {
                    return true;
                }
                let chosen = current.or_else(|| (!view.groups.is_empty()).then_some(0));
                if let Some(group) = chosen.and_then(|i| view.groups.get(i)) {
                    self.pause();
                    self.library_data.retro_job = None;
                    self.library_data.retro_pending = None;
                    self.library_feedback_data.library_click = None;
                    self.library_feedback_data.library_nav = None;
                    match group {
                        LibraryEntry::AllSongs => {
                            self.library_data.library_group.clear();
                            self.library_data.library_all_songs = true;
                            self.library_data.library_folder = None;
                        }
                        LibraryEntry::MetadataGroup(name) => {
                            self.library_data.library_group.push(name.clone())
                        }
                        LibraryEntry::Folder(folder, _) => {
                            self.library_data.library_all_songs = true;
                            self.library_data.library_folder = Some(folder.clone());
                        }
                    }
                    self.library_data.offset = 0;
                    return true;
                }
                if let Some(path) = chosen
                    .and_then(|i| i.checked_sub(view.groups.len()))
                    .and_then(|i| songs.get(i))
                    .cloned()
                {
                    if let Some((source, options)) = self.library_retro_target(&path) {
                        self.start_library_retro(&source, options, retro_input::Intent::Setup);
                    } else if self.load(&path) && self.screen == Screen::Play {
                        self.start_song_setup();
                    }
                }
                return true;
            }
        }
        false
    }

    fn key_practice_shortcuts(&mut self, key: gdk::Key, pressed: bool) -> bool {
        // Rhythmic grading runs on an independent monotonic clock. Changing
        // the hand, mode, track, speed, latency, or transport mid-attempt
        // silently invalidates that score. Ctrl+F7 and physical note keys remain.
        if pressed
            && self.screen == Screen::Play
            && self.practice_session.rhythm.is_some()
            && (key == gdk::Key::space
                || matches!(
                    key,
                    gdk::Key::F1
                        | gdk::Key::F2
                        | gdk::Key::F3
                        | gdk::Key::F4
                        | gdk::Key::F5
                        | gdk::Key::F6
                        | gdk::Key::F8
                        | gdk::Key::F9
                        | gdk::Key::F10
                        | gdk::Key::F12
                        | gdk::Key::Left
                        | gdk::Key::Right
                )
                || key
                    .to_unicode()
                    .is_some_and(|ch| matches!(ch, 'w' | 'W' | 'p' | 'P' | 'm' | 'M' | 'l' | 'L')))
        {
            self.message =
                "Exercice Rythme/Récital : modification impossible (Ctrl+F7 pour arrêter)".into();
            return true;
        }
        if pressed
            && self.screen == Screen::Play
            && key.to_unicode().is_some_and(|ch| ch == 'p' || ch == 'P')
        {
            if self.song.is_some() {
                self.part_editor.parts_overlay = !self.part_editor.parts_overlay;
                self.part_editor.parts_prepared_cards = None;
                self.part_editor.parts_prepared_selected = None;
                self.part_editor.parts_page = 0;
                self.part_editor.parts_first_index = 0;
                self.part_editor.parts_scroll_px = 0.;
            } else {
                self.message = "Chargez un morceau pour attribuer les mains".into();
            }
            return true;
        }
        if pressed
            && self.screen == Screen::Play
            && key.to_unicode().is_some_and(|c| c == 'l' || c == 'L')
            && !self.loop_overlay
        {
            self.enable_loop(!self.loop_state.loop_playback);
            return true;
        }
        if pressed
            && self.screen == Screen::Play
            && key.to_unicode().is_some_and(|c| c == 'm' || c == 'M')
        {
            self.toggle_metronome();
            return true;
        }
        if pressed
            && self.screen == Screen::Play
            && self.fingering_state.finger_edit
            && matches!(key, gdk::Key::Delete | gdk::Key::BackSpace)
        {
            self.clear_selected_fingering();
            return true;
        }
        if self.screen == Screen::Play && key.to_unicode().is_some_and(|ch| ch == 'w' || ch == 'W')
        {
            if pressed && !self.free_session.free_play {
                self.toggle_learning();
            }
            return true;
        }
        if self.screen == Screen::Play && matches!(key, gdk::Key::F8 | gdk::Key::F9) {
            if pressed && self.practice_session.lesson.is_some() {
                if self.practice_session.rhythm.is_some() {
                    self.message = "Réglez la compensation avant Ctrl+F7".into();
                } else {
                    self.adjust_latency(if key == gdk::Key::F8 {
                        -latency::STEP_MS
                    } else {
                        latency::STEP_MS
                    });
                }
            }
            return true;
        }
        false
    }

    fn key_library_search(&mut self, key: gdk::Key, pressed: bool) -> bool {
        if self.screen == Screen::Library && pressed {
            if key == gdk::Key::BackSpace {
                if self.library_data.library_search.is_empty() && self.leave_retro_folder() {
                    return true;
                }
                if self.library_data.library_search.is_empty()
                    && self.library_data.library_all_songs
                {
                    if let Some(folder) = self.library_data.library_folder.take() {
                        let root = self
                            .library_roots()
                            .into_iter()
                            .filter(|root| folder.starts_with(root))
                            .max_by_key(|root| root.components().count());
                        if root.as_ref().is_some_and(|root| folder != *root) {
                            self.library_data.library_folder =
                                folder.parent().map(Path::to_path_buf);
                        }
                    } else {
                        self.library_data.library_all_songs = false;
                    }
                } else if self.library_data.library_search.is_empty()
                    && !self.library_data.library_group.is_empty()
                {
                    self.library_data.library_group.pop();
                } else {
                    self.library_data.library_search.pop();
                }
                self.library_data.offset = 0;
            } else if let Some(c) = key.to_unicode()
                && (c.is_alphanumeric() || c == ' ' || c == '-' || c == '\'' || c == ':')
                && self.library_data.library_search.len() < 80
            {
                self.library_data.library_search.push(c);
                self.library_data.offset = 0;
            }
        }
        false
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Editable keyboard shortcut table, including add, reset and remove actions.
use crate::{Color, Screen, State, WHITE, label, rect, shortcuts};
use gtk4::cairo::Context;
use gtk4::gdk;

/// Top of the first command row and fixed row pitch of the shortcut list.
const SHORTCUT_TOP: f64 = 143.;
const SHORTCUT_ROW_HEIGHT: f64 = 38.;

impl State {
    /// Row pitch and number of visible rows; the list scrolls when the
    /// commands do not fit (an adaptive pitch squeezed 22 rows into 19 px).
    pub(crate) fn shortcut_rows(&self) -> (f64, usize) {
        let room = (self.visual_layout.stage_height - SHORTCUT_TOP - 50.).max(SHORTCUT_ROW_HEIGHT);
        (
            SHORTCUT_ROW_HEIGHT,
            (room / SHORTCUT_ROW_HEIGHT).floor() as usize,
        )
    }
    pub(crate) fn scroll_shortcuts(&mut self, dy: f64) {
        let (_, visible) = self.shortcut_rows();
        let max = shortcuts::COMMANDS.len().saturating_sub(visible) as isize;
        let next = self.settings_nav.shortcut_scroll as isize + dy.round() as isize;
        self.settings_nav.shortcut_scroll = next.clamp(0, max) as usize;
    }
    pub(crate) fn draw_shortcuts(&self, ctx: &Context) {
        self.header(ctx, "Raccourcis clavier");
        self.button(ctx, 28., 75., 172., 45., "Réinitialiser", false);
        self.button(ctx, 218., 75., 136., 45., "+ Ajouter", false);
        self.button(ctx, 366., 75., 148., 45., "− Supprimer", false);
        label(
            ctx,
            &crate::settings_ui::ellipsize(
                ctx,
                self.visual_layout
                    .theme
                    .text("Sélectionnez une commande pour remplacer sa combinaison."),
                15.,
                self.visual_layout.stage_width - 550.,
                false,
                false,
            ),
            530.,
            97.,
            15.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        let (row_height, visible) = self.shortcut_rows();
        let first = self.settings_nav.shortcut_scroll;
        for (i, command) in shortcuts::COMMANDS
            .iter()
            .copied()
            .enumerate()
            .skip(first)
            .take(visible)
        {
            let y = SHORTCUT_TOP + (i - first) as f64 * row_height;
            self.styled_window(
                ctx,
                "settingsWindow",
                30.,
                y,
                self.visual_layout.stage_width - 60.,
                row_height - 4.,
                self.visual_layout
                    .theme
                    .get(if self.settings_nav.shortcut_selected == i {
                        "buttonAccept"
                    } else {
                        "buttonFace"
                    }),
            );
            let title = command.title();
            let middle = y + (row_height - 4.) / 2.;
            let split = (self.visual_layout.stage_width * 0.48).max(360.);
            label(
                ctx,
                &crate::settings_ui::ellipsize(
                    ctx,
                    self.visual_layout.theme.text(title),
                    16.,
                    split - 60.,
                    false,
                    false,
                ),
                48.,
                middle,
                16.,
                WHITE,
                false,
                false,
            );
            let binding_labels = self
                .settings_nav
                .shortcut_store
                .bindings(command)
                .iter()
                .map(|c| c.localized_label(&self.visual_layout.theme.catalog))
                .collect::<Vec<_>>()
                .join(" / ");
            let width = self.visual_layout.stage_width - 132. - split;
            let lines = crate::settings_ui::wrap_text(ctx, &binding_labels, 14., width, false);
            for (j, line) in lines.iter().take(2).enumerate() {
                let line = if j == 1 && lines.len() > 2 {
                    format!("{line}…")
                } else {
                    line.clone()
                };
                label(
                    ctx,
                    &crate::settings_ui::ellipsize(ctx, &line, 14., width, false, false),
                    split,
                    middle + (j as f64 - (lines.len().min(2) - 1) as f64 / 2.) * 15.,
                    14.,
                    WHITE,
                    false,
                    false,
                );
            }
            self.button(
                ctx,
                self.visual_layout.stage_width - 120.,
                y + 1.,
                86.,
                row_height - 6.,
                "Changer",
                false,
            );
        }
        if visible < shortcuts::COMMANDS.len() {
            label(
                ctx,
                &format!(
                    "{}–{} / {} · {}",
                    first + 1,
                    (first + visible).min(shortcuts::COMMANDS.len()),
                    shortcuts::COMMANDS.len(),
                    self.visual_layout.theme.text("Molette pour faire défiler")
                ),
                self.visual_layout.stage_width - 360.,
                self.visual_layout.stage_height - 35.,
                14.,
                self.visual_layout.theme.get("textAgainstBackgroundFaded"),
                false,
                false,
            );
        }
        label(
            ctx,
            &crate::settings_ui::ellipsize(
                ctx,
                &self.message,
                15.,
                self.visual_layout.stage_width - 400.,
                false,
                false,
            ),
            28.,
            self.visual_layout.stage_height - 35.,
            15.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        if let Some(command) = self.settings_nav.shortcut_capture {
            rect(
                ctx,
                0.,
                0.,
                self.visual_layout.stage_width,
                self.visual_layout.stage_height,
                Color::rgba(0., 0., 0., 0.72),
            );
            let y = self.visual_layout.stage_height / 2. - 98.;
            self.styled_window(
                ctx,
                "softEdgeWindow",
                self.visual_layout.stage_width / 2. - 282.,
                y,
                564.,
                196.,
                self.visual_layout.theme.get("menuBackground"),
            );
            label(
                ctx,
                &crate::settings_ui::ellipsize(
                    ctx,
                    self.visual_layout.theme.text(command.title()),
                    24.,
                    528.,
                    false,
                    false,
                ),
                self.visual_layout.stage_width / 2.,
                y + 41.,
                24.,
                self.visual_layout.theme.get("textAgainstBackground"),
                true,
                false,
            );
            label(
                ctx,
                self.visual_layout
                    .theme
                    .text(if self.settings_nav.shortcut_capture_add {
                        "Appuyez sur un raccourci à ajouter."
                    } else {
                        "Appuyez sur une nouvelle combinaison de touches."
                    }),
                self.visual_layout.stage_width / 2.,
                y + 91.,
                17.,
                self.visual_layout.theme.get("textAgainstBackground"),
                true,
                false,
            );
            label(
                ctx,
                self.visual_layout
                    .theme
                    .text("Échap : annuler - Retour arrière : restaurer le défaut."),
                self.visual_layout.stage_width / 2.,
                y + 131.,
                15.,
                self.visual_layout.theme.get("textAgainstBackground"),
                true,
                false,
            );
        }
    }
    pub(crate) fn shortcuts_click(&mut self, x: f64, y: f64) {
        if self.settings_nav.shortcut_capture.is_some() {
            return;
        }
        if x < 125. && y < 44. {
            self.screen = Screen::Settings;
            return;
        }
        if (75. ..120.).contains(&y) && (28. ..200.).contains(&x) {
            self.message = match self.settings_nav.shortcut_store.reset() {
                Ok(()) => {
                    self.inform(
                        "Raccourcis clavier",
                        "Raccourcis d'origine restaurés".into(),
                    );
                    String::new()
                }
                Err(e) => format!("Réinitialisation refusée : {e}"),
            };
            return;
        }
        let command = shortcuts::COMMANDS[self.settings_nav.shortcut_selected];
        if (75. ..120.).contains(&y) && (218. ..354.).contains(&x) {
            self.settings_nav.shortcut_capture = Some(command);
            self.settings_nav.shortcut_capture_add = true;
            self.message.clear();
            return;
        }
        if (75. ..120.).contains(&y) && (366. ..514.).contains(&x) {
            self.message = match self.settings_nav.shortcut_store.remove_last(command) {
                Ok(()) => {
                    self.inform("Raccourcis clavier", "Raccourci supprimé".into());
                    String::new()
                }
                Err(e) => e.to_string(),
            };
            return;
        }
        if x >= 30. && x < self.visual_layout.stage_width - 30. && y >= SHORTCUT_TOP {
            let (row_height, visible) = self.shortcut_rows();
            let row = ((y - SHORTCUT_TOP) / row_height).floor() as usize;
            let index = self.settings_nav.shortcut_scroll + row;
            if row < visible
                && index < shortcuts::COMMANDS.len()
                && y < SHORTCUT_TOP + row as f64 * row_height + row_height - 4.
            {
                self.settings_nav.shortcut_selected = index;
                self.settings_nav.shortcut_capture = Some(shortcuts::COMMANDS[index]);
                self.settings_nav.shortcut_capture_add = false;
                self.message.clear();
            }
        }
    }
    pub(crate) fn shortcut_keypress(
        &mut self,
        key: gdk::Key,
        modifiers: gdk::ModifierType,
    ) -> bool {
        if self.screen != Screen::Shortcuts {
            return false;
        }
        let Some(command) = self.settings_nav.shortcut_capture else {
            if key == gdk::Key::Escape {
                self.screen = Screen::Settings;
                return true;
            }
            return false;
        };
        if key == gdk::Key::Escape {
            self.settings_nav.shortcut_capture = None;
            return true;
        }
        if key == gdk::Key::BackSpace {
            if self.settings_nav.shortcut_capture_add {
                self.settings_nav.shortcut_capture = None;
                return true;
            }
            self.message = match self.settings_nav.shortcut_store.reset_command(command) {
                Ok(()) => {
                    self.inform(
                        "Raccourcis clavier",
                        "Raccourcis d'origine restaurés".into(),
                    );
                    String::new()
                }
                Err(e) => e.to_string(),
            };
            self.settings_nav.shortcut_capture = None;
            return true;
        }
        if let Some(chord) = shortcuts::Chord::from_event(key, modifiers) {
            self.capture_shortcut_chord(command, chord);
        }
        true
    }
    fn capture_shortcut_chord(&mut self, command: shortcuts::Command, chord: shortcuts::Chord) {
        self.message = match if self.settings_nav.shortcut_capture_add {
            self.settings_nav.shortcut_store.add(command, chord)
        } else {
            self.settings_nav.shortcut_store.set(command, chord)
        } {
            Ok(()) => {
                self.settings_nav.shortcut_capture = None;
                "Raccourci enregistré".into()
            }
            Err(err) => err,
        };
    }
    pub(crate) fn dispatch_mmc(&mut self, command: crate::midi_input::Transport) {
        let chord = shortcuts::Chord {
            key: command.shortcut_key().into(),
            ctrl: false,
            alt: false,
            shift: false,
        };
        if self.screen == Screen::Shortcuts {
            if let Some(action) = self.settings_nav.shortcut_capture {
                self.capture_shortcut_chord(action, chord);
            }
        } else if !self.midi_input_state.midi_disconnect_visible {
            self.dispatch_chord(&chord);
        }
    }
    pub(crate) fn matches_fullscreen_shortcut(
        &self,
        key: gdk::Key,
        mods: gdk::ModifierType,
    ) -> bool {
        let Some(chord) = shortcuts::Chord::from_event(key, mods) else {
            return false;
        };
        self.settings_nav.shortcut_store.matched(&chord) == Some(shortcuts::Command::Fullscreen)
    }
    pub(crate) fn dispatch_speed_repeat(&mut self, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        if !self.speed_controls_available() || self.free_session.free_play {
            return false;
        }
        if self
            .transport_clock
            .speed_repeat
            .is_some_and(|r| r.input == crate::SpeedInput::Key(key))
        {
            return true;
        }
        let Some(chord) = shortcuts::Chord::from_event(key, mods) else {
            return false;
        };
        let finger = self
            .fingering_state
            .finger_edit
            .then(|| self.settings_nav.shortcut_store.matched_scope(&chord, true))
            .flatten();
        if self.fingering_state.finger_edit
            && finger.is_none()
            && self
                .settings_nav
                .shortcut_store
                .is_old_key_remapped_scope(&chord, true)
        {
            return false;
        }
        let delta = match finger.or_else(|| self.settings_nav.shortcut_store.matched(&chord)) {
            Some(shortcuts::Command::SpeedDown) => -0.05,
            Some(shortcuts::Command::SpeedUp) => 0.05,
            Some(shortcuts::Command::SpeedDownSmall) => -0.01,
            Some(shortcuts::Command::SpeedUpSmall) => 0.01,
            _ => return false,
        };
        self.begin_speed_repeat(crate::SpeedInput::Key(key), delta);
        true
    }
    pub(crate) fn dispatch_shortcut(&mut self, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        let Some(chord) = shortcuts::Chord::from_event(key, mods) else {
            return false;
        };
        self.dispatch_chord(&chord)
    }
    fn dispatch_chord(&mut self, chord: &shortcuts::Chord) -> bool {
        if self.screen != Screen::Play {
            return false;
        }
        if self.game_help_open {
            if chord.key == "escape"
                || self.settings_nav.shortcut_store.matched(chord) == Some(shortcuts::Command::Help)
            {
                self.game_help_open = false;
            }
            return true;
        }
        let finger_action = self
            .fingering_state
            .finger_edit
            .then(|| self.settings_nav.shortcut_store.matched_scope(chord, true))
            .flatten();
        if self.fingering_state.finger_edit
            && finger_action.is_none()
            && self
                .settings_nav
                .shortcut_store
                .is_old_key_remapped_scope(chord, true)
        {
            return true;
        }
        let Some(action) =
            finger_action.or_else(|| self.settings_nav.shortcut_store.matched(chord))
        else {
            return self.settings_nav.shortcut_store.is_old_key_remapped(chord);
        };
        use shortcuts::Command as C;
        if self.practice_session.rhythm.is_some()
            && !matches!(
                action,
                C::Rhythm
                    | C::DesktopOctaveDown
                    | C::DesktopOctaveUp
                    | C::HardwareOctaveDown
                    | C::HardwareOctaveUp
            )
        {
            self.message =
                "Exercice Rythme/Récital : raccourci indisponible (Ctrl+F7 pour arrêter)".into();
            return true;
        }
        if let Some(index) = action.bookmark_index() {
            self.jump_numbered_bookmark(index);
            return true;
        }
        if let Some(index) = action.finger_index() {
            self.toggle_selected_finger(crate::fingering::Finger {
                hand: (index / 5) as u8,
                number: (index % 5 + 1) as u8,
            });
            return true;
        }
        match action {
            C::BookmarkEditor => self.toggle_bookmark_editor(),
            C::FingerEditor => self.toggle_finger_editor(),
            C::LoopEditor => self.toggle_loop_editor(),
            C::Record => {
                if self.free_session.free_play {
                    self.free_recorder_toggle();
                }
            }
            C::RemoveFinger => self.clear_selected_fingering(),
            C::DesktopOctaveDown => self.shift_desktop_octave(-1),
            C::DesktopOctaveUp => self.shift_desktop_octave(1),
            C::HardwareOctaveDown => self.shift_hardware_octave(-1),
            C::HardwareOctaveUp => self.shift_hardware_octave(1),
            C::FingerL1
            | C::FingerL2
            | C::FingerL3
            | C::FingerL4
            | C::FingerL5
            | C::FingerR1
            | C::FingerR2
            | C::FingerR3
            | C::FingerR4
            | C::FingerR5 => unreachable!("finger action handled above"),
            C::StepBackward => self.step_measure(false),
            C::StepForward => self.step_measure(true),
            C::SpeedDown => self.adjust_playback_speed(if self.free_session.free_play {
                -0.25
            } else {
                -0.05
            }),
            C::SpeedUp => self.adjust_playback_speed(if self.free_session.free_play {
                0.25
            } else {
                0.05
            }),
            C::SpeedDownSmall => self.adjust_playback_speed(-0.01),
            C::SpeedUpSmall => self.adjust_playback_speed(0.01),
            C::PreviousBookmark => self.jump_bookmark(false),
            C::NextBookmark => self.jump_bookmark(true),
            C::JumpStart => {
                if self.song.is_some() {
                    self.seek(0.);
                }
            }
            C::RestartLoop => {
                if self.fingering_state.finger_edit
                    && chord.key == "backspace"
                    && !chord.ctrl
                    && !chord.alt
                {
                    self.clear_selected_fingering();
                } else {
                    self.restart_loop_shortcut();
                }
            }
            C::CompressFalling => self.adjust_falling_scale(-1),
            C::StretchFalling => self.adjust_falling_scale(1),
            C::ResetFalling => self.adjust_falling_scale(0),
            C::JumpBookmark1
            | C::JumpBookmark2
            | C::JumpBookmark3
            | C::JumpBookmark4
            | C::JumpBookmark5
            | C::JumpBookmark6
            | C::JumpBookmark7
            | C::JumpBookmark8
            | C::JumpBookmark9 => unreachable!("numbered bookmark dispatched above"),
            C::Pause => self.toggle_playback(),
            C::Hand => self.change_practice_hand(self.practice_hand.next()),
            C::Learn => {
                if !self.free_session.free_play {
                    self.toggle_learning()
                }
            }
            C::Rhythm => self.toggle_rhythm(),
            C::Loop => self.enable_loop(!self.loop_state.loop_playback),
            C::WalkLoopBackward => self.step_loop_boundary(1, false),
            C::WalkLoopForward => self.step_loop_boundary(1, true),
            C::ExtendLoopBackward => self.step_loop_boundary(0, false),
            C::ExtendLoopForward => self.step_loop_boundary(2, true),
            C::Metronome => self.toggle_metronome(),
            C::Bookmark => self.toggle_bookmark(),
            C::Settings => {
                if self.practice_session.rhythm.is_some() {
                    self.message =
                        "Terminez l'exercice (Ctrl+F7) avant d'ouvrir les paramètres".into();
                } else {
                    self.popup = None;
                    self.settings_return = Screen::Play;
                    self.screen = Screen::Settings;
                    self.pause();
                }
            }
            C::Profile => self.change_profile(),
            C::Accompaniment => {
                if self.practice_session.lesson.is_some() {
                    if self.hold_mode {
                        self.message =
                            "Accompagnement indisponible pendant le contrôle des tenues".into();
                    } else {
                        self.finish_accompaniment();
                        self.accompaniment = !self.accompaniment;
                        self.message = format!(
                            "Accompagnement : {}",
                            if self.accompaniment {
                                "activé"
                            } else {
                                "désactivé"
                            }
                        );
                    }
                }
            }
            C::FullLogging => match self.diagnostic_log.toggle() {
                Ok(true) => {
                    self.message = format!(
                        "Journal de diagnostic activé : {} (messages MIDI normalisés seulement)",
                        self.diagnostic_log.path().display()
                    );
                }
                Ok(false) => self.message = "Journal de diagnostic désactivé".into(),
                Err(error) => {
                    self.message = format!("Impossible d'activer le journal : {error}");
                }
            },
            C::Fullscreen => return true,
            C::Help => {
                self.popup = None;
                self.game_help_scroll = 0;
                self.game_help_open = true;
            }
            C::SheetMusic => self.toggle_score_staff(),
            C::NotationSize => {
                if self.show_staff {
                    self.set_staff_size(crate::notation::next_sheet_size(self.staff_size_points));
                }
            }
            C::MeasureLines => self.show_measure_lines = !self.show_measure_lines,
            C::HideNotes => self.falling_notes = !self.falling_notes,
            C::Fps => self.show_fps = !self.show_fps,
            C::CyclePlayerChannel => self.cycle_player_channel(),
        }
        true
    }
}

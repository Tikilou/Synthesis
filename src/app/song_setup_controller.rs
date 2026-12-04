// SPDX-License-Identifier: AGPL-3.0-only
//! Song setup presentation and transitions.

use super::Screen;
use super::State;
use super::WHITE;
use super::label;
use super::rect;
use super::single_line_size;
use crate::benchmark;
use crate::history;
use crate::layout;
use crate::parts;
use crate::progress_breakdown;
use crate::score_ledger;
use crate::settings_ui;
use crate::song_setup;
use gtk4::cairo::Context;
use std::path::Path;

impl State {
    pub(crate) fn song_setup(&self, ctx: &Context) {
        let u = &self.song_setup_layout;
        self.backdrop(ctx);
        // Original songSettingsScreen: back/title/score/continue header and
        // a distributed grid for Watch, Melody, Rhythm and Recital.
        self.button(ctx, u.back.x, u.back.y, u.back.w, u.back.h, "Retour", false);
        self.button(
            ctx,
            u.continue_button.x,
            u.continue_button.y,
            u.continue_button.w,
            u.continue_button.h,
            "Continuer",
            true,
        );
        self.button(
            ctx,
            u.results_button().x,
            u.results_button().y,
            u.results_button().w,
            u.results_button().h,
            "Résultats",
            false,
        );
        // Limit the song title to the space between Back and Continue.
        let title = history::short_song(Path::new(&self.song_source));
        let title_left = u.back.x + u.back.w + 8.;
        let title_right = u.results_button().x - 8.;
        let _ = ctx.save();
        ctx.rectangle(
            title_left,
            u.title_y - 16.,
            (title_right - title_left).max(0.),
            32.,
        );
        ctx.clip();
        label(
            ctx,
            &settings_ui::ellipsize(
                ctx,
                &title,
                23.,
                (title_right - title_left).max(1.),
                false,
                true,
            ),
            (title_left + title_right) / 2.,
            u.title_y,
            23.,
            self.visual_layout.theme.get("headerText"),
            true,
            false,
        );
        let _ = ctx.restore();
        let modes = song_setup::Mode::ALL;
        let selections = [
            self.song_setup_layout.watch,
            self.song_setup_layout.modes[0][2],
            self.song_setup_layout.modes[1][2],
            self.song_setup_layout.modes[2][2],
        ];
        for (index, mode) in modes.iter().enumerate() {
            let r = selections[index];
            let center = r.x + r.w / 2.;
            let title_y = if index == 0 {
                r.y - 35.
            } else {
                self.song_setup_layout.modes[index - 1][0].y - 35.
            };
            if let Some(key) = mode.title_key() {
                label(
                    ctx,
                    self.visual_layout.theme.tr(key, mode.name()),
                    center,
                    title_y,
                    single_line_size(
                        ctx,
                        self.visual_layout.theme.tr(key, mode.name()),
                        22.,
                        r.w - 12.,
                        false,
                    ),
                    self.visual_layout.theme.get("textAgainstBackground"),
                    true,
                    false,
                );
            }
            if let Some(key) = mode.detail_key() {
                label(
                    ctx,
                    self.visual_layout.theme.tr(key, ""),
                    center,
                    title_y + 18.,
                    single_line_size(
                        ctx,
                        self.visual_layout.theme.tr(key, ""),
                        17.,
                        r.w - 12.,
                        false,
                    ),
                    self.visual_layout.theme.get("settingsDetail"),
                    true,
                    false,
                );
            }
            if index > 0 {
                for (hand_idx, hand) in [parts::Hand::Left, parts::Hand::Right].iter().enumerate() {
                    let h = self.song_setup_layout.modes[index - 1][hand_idx];
                    let selected = self.song_setup_mode == *mode && self.practice_hand == *hand;
                    self.styled_window(
                        ctx,
                        "sunkenButton",
                        h.x,
                        h.y,
                        h.w,
                        h.h,
                        self.visual_layout.theme.get(if selected {
                            "buttonAccept"
                        } else {
                            "songSettingsGrayBox"
                        }),
                    );
                    song_setup::draw_caption(
                        ctx,
                        if hand_idx == 0 {
                            self.visual_layout.theme.text("Main gauche")
                        } else {
                            self.visual_layout.theme.text("Main droite")
                        },
                        h,
                        17.,
                        WHITE,
                        true,
                        false,
                    );
                }
            }
            let selected = self.song_setup_mode == *mode
                && (index == 0 || self.practice_hand == parts::Hand::Both);
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x,
                r.y,
                r.w,
                r.h,
                self.visual_layout.theme.get(if selected {
                    "buttonAccept"
                } else {
                    "songSettingsGrayBox"
                }),
            );
            let button_text = if index == 0 {
                self.visual_layout
                    .theme
                    .tr("watchAndListen", "Regarder et écouter seulement")
            } else {
                self.visual_layout.theme.text("Deux mains")
            };
            song_setup::draw_caption(ctx, button_text, r, 17., WHITE, true, false);
        }
        let h = u.hands;
        self.styled_window(
            ctx,
            "settingsWindow",
            h.x,
            h.y,
            h.w,
            h.h,
            self.visual_layout.theme.get("menuBackground"),
        );
        song_setup::draw_caption(
            ctx,
            self.visual_layout.theme.text("Instruments et mains"),
            h,
            17.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        let dy = u.details_top;
        rect(
            ctx,
            0.,
            dy - 48.,
            self.visual_layout.stage_width,
            48.,
            self.visual_layout.theme.get("header"),
        );
        label(
            ctx,
            &format!(
                "{} : {} - {}",
                self.visual_layout.theme.text("Mode"),
                self.visual_layout.theme.text(self.song_setup_mode.name()),
                if self.song_setup_mode == song_setup::Mode::Watch {
                    self.visual_layout.theme.text("Lecture").into()
                } else {
                    self.visual_layout
                        .theme
                        .text(self.practice_hand.name())
                        .to_string()
                }
            ),
            self.visual_layout.stage_width / 2.,
            dy - 22.,
            22.,
            self.visual_layout.theme.get("headerText"),
            true,
            false,
        );
        song_setup::draw_caption(
            ctx,
            self.visual_layout
                .theme
                .text(self.song_setup_mode.instructions()),
            layout::Rect {
                x: 217.,
                y: dy + 14.,
                w: self.visual_layout.stage_width - 525.,
                h: 92.,
            },
            18.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        let illustration_x = self.visual_layout.stage_width - 292.;
        let mut layers = self.practice_session.simple_hands.get();
        layers.update(song_setup::SimpleHands::hands(
            self.song_setup_mode,
            self.practice_hand,
        ));
        self.practice_session.simple_hands.set(layers);
        for hand in 0..2 {
            let x = illustration_x + 140. * hand as f64;
            self.icon(ctx, layers.texture(hand), x, dy + 31., 140.);
            if layers.hand_visible(hand) {
                let name = ["simple_hand_left", "simple_hand_right"][hand];
                self.icon(ctx, name, x, dy + 31. + 70., 140.);
            }
        }
        if let Some(song) = &self.song {
            label(
                ctx,
                &format!(
                    "Durée : {:.1} s  |  {} notes  |  {} entrée(s) MIDI",
                    song.duration,
                    song.notes.len(),
                    self.midi_input_state.midi_devices
                ),
                225.,
                dy + 115.,
                17.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
        label(
            ctx,
            "Choisissez le mode et les mains, puis cliquez sur Continuer.",
            225.,
            dy + 155.,
            16.,
            self.visual_layout.theme.get("settingsDetail"),
            false,
            false,
        );
        // The original SimpleScoreTable and ProgressBreakdown contain separate
        // score/progression panes. These figures are derived from actual
        // persisted lesson results, never manufactured from the MIDI itself.
        if let Some(history_mode) = self.song_setup_mode.history_mode() {
            let first_track = self.song.as_ref().and_then(|song| {
                song.notes
                    .iter()
                    .filter(|note| {
                        note.channel != 9
                            && self
                                .parts
                                .as_ref()
                                .and_then(|parts| parts.note_role(note))
                                .is_none_or(|role| role.playable(self.practice_hand))
                    })
                    .map(|note| note.track)
                    .min()
            });
            if let Some(track) = first_track {
                // All three historical ledgers contribute to the same view.
                // Previously this header only looked at OHAND1, so older
                // two-handed Melody/Rhythm sessions never appeared here.
                let entries = score_ledger::for_song(
                    self.profile(),
                    &self.song_source,
                    &self.hand_history,
                    &self.profile_data.history,
                    &self.practice_session.rhythm_history,
                );
                let last =
                    score_ledger::selected(&entries, track, self.practice_hand, history_mode)
                        .next();
                let best = score_ledger::best_completed(score_ledger::selected(
                    &entries,
                    track,
                    self.practice_hand,
                    history_mode,
                ));
                let last_label = last.map_or_else(
                    || "Aucun résultat enregistré pour cette sélection".to_owned(),
                    |entry| {
                        format!(
                            "Dernier essai : {} justes / {} erreurs, {}{}",
                            entry.correct,
                            entry.errors,
                            benchmark::precision_label(entry.accuracy()),
                            if entry.completed { " (terminé)" } else { "" }
                        )
                    },
                );
                label(
                    ctx,
                    &last_label,
                    225.,
                    dy + 179.,
                    17.,
                    self.visual_layout.theme.get("textAgainstBackground"),
                    false,
                    false,
                );
                if let Some(entry) = best {
                    label(
                        ctx,
                        &format!(
                            "Meilleur essai terminé : {} justes / {} erreurs, {}",
                            entry.correct,
                            entry.errors,
                            benchmark::precision_label(entry.accuracy())
                        ),
                        225.,
                        dy + 219.,
                        17.,
                        self.visual_layout.theme.get("textAgainstBackground"),
                        false,
                        false,
                    );
                }
            } else {
                label(
                    ctx,
                    "Aucune note attribuée à cette main : modifiez les instruments.",
                    225.,
                    dy + 180.,
                    17.,
                    self.visual_layout.theme.get("warnAgainstBackground"),
                    false,
                    false,
                );
            }
        }
        if self.midi_input_state.midi_devices == 0
            && self.song_setup_mode != song_setup::Mode::Watch
        {
            label(
                ctx,
                "Aucun périphérique MIDI détecté - clavier virtuel disponible.",
                225.,
                dy + 269.,
                16.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
        // Drawn after the details panel, whose left column covered it.
        self.draw_song_setup_details(ctx);
        if !self.message.is_empty() {
            song_setup::draw_caption(
                ctx,
                self.visual_layout.theme.text(&self.message),
                layout::Rect {
                    x: 199.,
                    y: self.visual_layout.stage_height - 55.,
                    w: self.visual_layout.stage_width - 219.,
                    h: 50.,
                },
                14.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
        self.draw_keyboard_focus(ctx);
    }

    pub(crate) fn draw_percussion_button(&self, ctx: &Context, x: f64, y: f64, w: f64, h: f64) {
        let enabled = self.parts.as_ref().is_none_or(|p| p.percussion_enabled());
        self.button(ctx, x, y, w, h, "Percussions", enabled);
    }
    pub(crate) fn toggle_song_percussion(&mut self) {
        if self.practice_session.lesson.is_some() || self.practice_session.rhythm.is_some() {
            self.message = "Quittez l’exercice avant de modifier les percussions".into();
            return;
        }
        let present = self
            .song
            .as_ref()
            .is_some_and(|s| s.notes.iter().any(|n| n.channel == 9));
        if let Some(parts) = &mut self.parts {
            self.message = match parts.toggle_percussion() {
                Ok(()) if !present => self
                    .visual_layout
                    .theme
                    .text("Ce morceau ne contient aucune percussion MIDI.")
                    .into(),
                Ok(()) => String::new(),
                Err(e) => format!("Réglage non enregistré : {e}"),
            };
            self.refresh_part_audio();
        }
    }
    pub(crate) fn start_song_setup(&mut self) {
        if matches!(
            self.message.as_str(),
            "Transcription MIDI du morceau rétro…"
                | "Transcription MIDI en attente de l’annulation précédente…"
                | "Morceau rétro transcrit en MIDI."
        ) {
            self.message.clear();
        }
        self.song_setup_origin = true;
        self.song_setup_mode = song_setup::Mode::Watch;
        self.song_setup_details = progress_breakdown::Tab::Instructions;
        self.benchmark_page = 0;
        self.practice_hand = parts::Hand::Both;
        self.practice_session
            .simple_hands
            .set(song_setup::SimpleHands::default());
        self.screen = Screen::SongSetup;
    }
    pub(crate) fn continue_song_setup(&mut self) {
        let Some(song) = self.song.as_ref() else {
            return;
        };
        if self.song_setup_mode != song_setup::Mode::Watch {
            let available = song.notes.iter().any(|note| {
                note.channel != 9
                    && self.parts.as_ref().is_none_or(|parts| {
                        parts
                            .note_role(note)
                            .is_some_and(|role| role.playable(self.practice_hand))
                    })
            });
            if !available {
                self.message =
                    "Aucune note attribuée à cette main : ouvrez Instruments et mains".into();
                return;
            }
        }
        if !self.play_stop() {
            return;
        }
        // A preparation choice starts a fresh pass. Retaining a previous
        // Lesson makes toggle_learning() disable it instead of starting the
        // newly selected Rhythm/Melody/Recital exercise.
        self.practice_session.lesson = None;
        self.lesson_saved = false;
        self.hold_mode = false;
        self.holds.reset();
        self.refresh_part_audio();
        self.start_pass(true);
        self.screen = Screen::Play;
        if !self.audio_state.audio_preferences.allow_program_change {
            self.message = "Timbres MIDI désactivés dans les paramètres Audio".into();
        }
        match self.song_setup_mode {
            song_setup::Mode::Watch => {}
            song_setup::Mode::Melody => self.toggle_learning_scope(true),
            song_setup::Mode::Rhythm => {
                self.toggle_learning_scope(true);
                if self.practice_session.lesson.is_some() {
                    self.toggle_rhythm();
                }
            }
            song_setup::Mode::Recital => {
                self.toggle_learning_scope(true);
                self.start_recital();
            }
        }
    }
}

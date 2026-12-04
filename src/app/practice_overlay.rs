// SPDX-License-Identifier: AGPL-3.0-only
//! Learning feedback and help presentation.

use super::Color;
use super::State;
use super::WHITE;
use super::label;
use super::outlined_label;
use super::rect;
use super::rounded;
use crate::hand_history;
use crate::learning;
use crate::midi;
use crate::parts;
use crate::praise;
use crate::score_ledger;
use crate::settings_ui;
use crate::shortcuts;
use gtk4::cairo::Context;
use std::time::Instant;

impl State {
    pub(crate) fn draw_praise(&self, ctx: &Context) {
        if !self.falling_notes || self.practice_session.lesson.is_none() {
            return;
        }
        let ui = &self.visual_layout.play_layout;
        let top = ui.timeline.y + ui.timeline.h + 15.;
        let centre = self.visual_layout.stage_width / 2.;
        if let Some(combo) = self.practice_session.praise.visible_combo() {
            let text = self
                .visual_layout
                .theme
                .tr("combo", "%1% Note Combo!")
                .replace("%1%", &combo.to_string());
            outlined_label(ctx, &text, centre, top + 12., 24.);
        }
        if let Some(level) = self.practice_session.praise.level() {
            let text = self
                .visual_layout
                .theme
                .tr(&praise::key(level), praise::fallback(level));
            outlined_label(ctx, text, centre, top + 29. + 12., 24.);
        }
    }
    /// Learning / rhythm information panels of the port. They start at
    /// y = 176, below the original combo and praise frame (drawer + 15 and
    /// + 44), which they would otherwise cover.
    pub(crate) fn draw_learning_overlay(&self, ctx: &Context) {
        let Some(lesson) = &self.practice_session.lesson else {
            return;
        };
        if let Some(practice) = &self.practice_session.rhythm {
            rounded(
                ctx,
                12.,
                176.,
                720.,
                142.,
                8.,
                Color::rgba(0.03, 0.08, 0.13, 0.96),
            );
            label(
                ctx,
                &format!(
                    "{} - {} - {} - piste MIDI {}",
                    if self.practice_session.recital_active {
                        "RÉCITAL"
                    } else {
                        "ENTRAÎNEMENT RYTHMIQUE"
                    },
                    self.profile(),
                    self.practice_hand.name(),
                    midi::track_label(lesson.track())
                ),
                27.,
                199.,
                17.,
                WHITE,
                false,
                true,
            );
            let s = practice.stats();
            label(
                ctx,
                &format!(
                    "Justes : {}  |  Anticipées : {}  |  Retardées : {}",
                    s.on_time, s.early, s.late
                ),
                27.,
                226.,
                17.,
                WHITE,
                false,
                false,
            );
            label(
                ctx,
                &format!(
                    "Manquées : {}  |  Incorrectes : {}  |  À venir : {} / {}",
                    s.missed,
                    s.wrong,
                    practice.pending(),
                    practice.expected_count()
                ),
                27.,
                249.,
                15.,
                Color::rgba(0.98, 0.87, 0.57, 1.),
                false,
                false,
            );
            let status = if let Some(start) = self.rhythm_countdown {
                format!(
                    "Départ dans {} s",
                    start.saturating_duration_since(Instant::now()).as_secs() + 1
                )
            } else if self.practice_session.recital_active {
                "Récital à 100 % - Ctrl+F7 interrompt et enregistre".to_owned()
            } else {
                "Jouez au tempo - Ctrl+F7 arrête et enregistre".to_owned()
            };
            label(
                ctx,
                &status,
                27.,
                278.,
                16.,
                Color::rgba(0.75, 0.95, 0.85, 1.),
                false,
                false,
            );
            let required = practice.next_pitches();
            let names = required
                .iter()
                .map(|n| learning::note_name(*n))
                .collect::<Vec<_>>()
                .join("  ");
            label(
                ctx,
                &format!(
                    "Prochaines : {names} | Compensation {:+} ms (F8/F9)",
                    self.latency.get(self.profile())
                ),
                27.,
                305.,
                15.,
                Color::rgba(0.93, 0.87, 0.64, 1.),
                false,
                false,
            );
            return;
        }
        rounded(
            ctx,
            12.,
            176.,
            720.,
            142.,
            8.,
            Color::rgba(0.03, 0.08, 0.13, 0.94),
        );
        label(
            ctx,
            &format!(
                "APPRENTISSAGE - {} - piste {} / {} (MIDI {})",
                self.profile(),
                lesson.track_number(),
                lesson.track_count(),
                midi::track_label(lesson.track())
            ),
            27.,
            198.,
            16.,
            WHITE,
            false,
            true,
        );
        if !self.hold_mode && !lesson.completed() && lesson.good() + lesson.errors() == 0 {
            self.button(ctx, 530., 101., 180., 32., "Démarrer Récital", false);
        }
        label(
            ctx,
            &format!(
                "Étape {} / {}   |   Notes validées : {}   |   Erreurs : {}",
                lesson.steps_done().min(lesson.steps_total()) + usize::from(!lesson.completed()),
                lesson.steps_total(),
                lesson.good(),
                lesson.errors()
            ),
            27.,
            225.,
            17.,
            WHITE,
            false,
            false,
        );
        // A record on track 1 must never be shown for track 2 after Ctrl+F2.
        // The legacy two-hand OSCORE2 entries are included with OHAND1.
        let attempts = score_ledger::for_song(
            self.profile(),
            &self.song_source,
            &self.hand_history,
            &self.profile_data.history,
            &self.practice_session.rhythm_history,
        );
        let best_accuracy = score_ledger::best_completed(score_ledger::selected(
            &attempts,
            lesson.track(),
            self.practice_hand,
            hand_history::Mode::Melody,
        ))
        .and_then(|entry| entry.accuracy());
        if let Some(best) = best_accuracy {
            label(
                ctx,
                &format!(
                    "Record {} : {} %",
                    self.practice_hand.name(),
                    (best * 100.).round() as u32
                ),
                530.,
                251.,
                15.,
                Color::rgba(0.74, 0.98, 0.72, 1.),
                false,
                false,
            );
        }
        label(
            ctx,
            &format!(
                "Ctrl+F3 : accompagnement {}",
                if self.accompaniment {
                    "activé"
                } else {
                    "arrêté"
                }
            ),
            476.,
            275.,
            14.,
            Color::rgba(0.7, 0.92, 1., 1.),
            false,
            false,
        );
        let required = lesson.expected();
        let names = required
            .iter()
            .map(|n| learning::note_name(*n))
            .collect::<Vec<_>>()
            .join("  ");
        label(
            ctx,
            if lesson.completed() {
                "Exercice terminé ! (W pour quitter)"
            } else {
                "Jouez les notes suivantes (W : quitter, F2 : portée, Ctrl+F2 : piste, P : mains)"
            },
            27.,
            251.,
            16.,
            Color::rgba(1., 0.86, 0.4, 1.),
            false,
            false,
        );
        label(
            ctx,
            &names,
            27.,
            275.,
            18.,
            Color::rgba(0.97, 0.92, 0.60, 1.),
            false,
            true,
        );
        label(
            ctx,
            &if self.hold_mode {
                format!(
                    "Ctrl+F5 : tenue activée | durées justes : {} | erreurs : {} | en cours : {}",
                    self.holds.correct(),
                    self.holds.errors(),
                    self.holds.pending()
                )
            } else if let Some(result) = lesson.final_native_result() {
                format!(
                    "Score final : {:.0} ({})",
                    result.score,
                    if lesson.native_persisted() {
                        "enregistré"
                    } else {
                        "non enregistré dans l’historique natif"
                    }
                )
            } else {
                self.rhythm_caption(lesson.track())
            },
            27.,
            304.,
            15.,
            Color::rgba(0.8, 0.90, 1., 1.),
            false,
            false,
        );
        if !self.show_staff {
            label(
                ctx,
                "F2 : afficher la portée | F6 : afficher les FPS",
                750.,
                117.,
                14.,
                Color::rgba(0.76, 0.83, 0.94, 1.),
                false,
                false,
            );
        }
    }

    pub(crate) fn rhythm_caption(&self, track: u16) -> String {
        let latency = self.latency.get(self.profile());
        if self.practice_hand != parts::Hand::Both {
            if let Some(last) = self.hand_history.latest(
                self.profile(),
                &self.song_source,
                track,
                self.practice_hand,
                hand_history::Mode::Rhythm,
            ) {
                return format!(
                    "Ctrl+F7 rythme {} : {} justes, {} erreurs | F8/F9 {latency:+} ms",
                    self.practice_hand.name(),
                    last.good,
                    last.errors
                );
            }
        } else if let Some(last) = self
            .practice_session
            .rhythm_history
            .for_song(self.profile(), &self.song_source)
            .into_iter()
            .rev()
            .find(|attempt| attempt.track == track)
        {
            let s = last.stats;
            return format!(
                "Ctrl+F7 rythme : {} frappes reconnues ({} tôt, {} tard), {} manquées | F8/F9 {latency:+} ms",
                s.hits(),
                s.early,
                s.late,
                s.missed
            );
        }
        format!("Ctrl+F5 tenue | Ctrl+F7 jouer au tempo | F8/F9 correction {latency:+} ms")
    }
    pub(crate) fn change_practice_hand(&mut self, hand: parts::Hand) {
        if self.practice_session.rhythm.is_some() || self.practice_session.lesson.is_some() {
            self.message = "Quittez l'exercice (W/Ctrl+F7) avant de changer de main".into();
            return;
        }
        self.practice_hand = hand;
        // Check each MIDI note once. Calling Assignments::available for every
        // note rescanned the entire song (quadratic on large MIDI files).
        let has_notes = self
            .parts
            .as_ref()
            .zip(self.song.as_ref())
            .is_some_and(|(parts, song)| {
                song.notes.iter().any(|note| {
                    note.channel != 9
                        && parts
                            .note_role(note)
                            .is_some_and(|role| role.playable(hand))
                })
            });
        self.message = if hand != parts::Hand::Both && !has_notes {
            format!(
                "Main {} : aucune partie attribuée (P pour attribuer)",
                hand.name()
            )
        } else {
            format!("Main d'entraînement : {}", hand.name())
        };
    }

    pub(crate) fn game_help_visible_rows(&self) -> usize {
        ((self.visual_layout.stage_height - 24. - 82. - 54.) / 30.)
            .floor()
            .max(1.) as usize
    }
    pub(crate) fn scroll_game_help(&mut self, dy: f64) {
        let max = shortcuts::COMMANDS
            .len()
            .saturating_sub(self.game_help_visible_rows());
        self.game_help_scroll = (self.game_help_scroll as isize
            + dy.clamp(-64., 64.).round() as isize)
            .clamp(0, max as isize) as usize;
    }
    pub(crate) fn draw_game_help(&self, ctx: &Context) {
        if !self.game_help_open {
            return;
        }
        rect(
            ctx,
            0.,
            0.,
            self.visual_layout.stage_width,
            self.visual_layout.stage_height,
            Color::rgba(0., 0., 0., 0.58),
        );
        let width = (self.visual_layout.stage_width - 48.).clamp(360., 880.);
        let row_height = 30.;
        let title_height = 82.;
        let footer_height = 54.;
        let content_height = shortcuts::COMMANDS.len() as f64 * row_height;
        let height = (title_height + content_height + footer_height + 24.)
            .min(self.visual_layout.stage_height - 24.);
        let left = (self.visual_layout.stage_width - width) / 2.;
        let top = (self.visual_layout.stage_height - height) / 2.;
        self.styled_window(
            ctx,
            "tooltipWindow",
            left,
            top,
            width,
            height,
            self.visual_layout.theme.get("tooltipBackground"),
        );
        label(
            ctx,
            self.visual_layout.theme.text("Raccourcis clavier"),
            self.visual_layout.stage_width / 2.,
            top + 28.,
            23.,
            self.visual_layout.theme.get("tooltipText"),
            true,
            true,
        );
        label(
            ctx,
            self.visual_layout
                .theme
                .text("Combinaisons actuellement configurées"),
            self.visual_layout.stage_width / 2.,
            top + 54.,
            14.,
            self.visual_layout.theme.get("tooltipText").with_alpha(0.6),
            true,
            false,
        );
        let first_y = top + title_height;
        let visible = self.game_help_visible_rows();
        let offset = self
            .game_help_scroll
            .min(shortcuts::COMMANDS.len().saturating_sub(visible));
        for (index, command) in shortcuts::COMMANDS
            .iter()
            .copied()
            .enumerate()
            .skip(offset)
            .take(visible)
        {
            let y = first_y + (index - offset) as f64 * row_height;
            if y + row_height > top + height - footer_height {
                break;
            }
            if index % 2 == 0 {
                rect(
                    ctx,
                    left + 14.,
                    y,
                    width - 28.,
                    row_height,
                    Color::rgba(1., 1., 1., 0.045),
                );
            }
            label(
                ctx,
                &settings_ui::ellipsize(
                    ctx,
                    self.visual_layout.theme.text(command.title()),
                    13.,
                    width * 0.49 - 30.,
                    false,
                    false,
                ),
                left + 26.,
                y + 16.,
                13.,
                self.visual_layout.theme.get("tooltipText"),
                false,
                false,
            );
            let bindings = self
                .settings_nav
                .shortcut_store
                .bindings(command)
                .iter()
                .map(|c| c.localized_label(&self.visual_layout.theme.catalog))
                .collect::<Vec<_>>()
                .join(" / ");
            label(
                ctx,
                &settings_ui::ellipsize(ctx, &bindings, 13., width * 0.49 - 30., false, false),
                left + width * 0.51,
                y + 16.,
                13.,
                self.visual_layout.theme.get("tooltipText"),
                false,
                false,
            );
        }
        label(
            ctx,
            &format!(
                "{}–{} / {} · {} · F1 / Esc",
                offset + 1,
                (offset + visible).min(shortcuts::COMMANDS.len()),
                shortcuts::COMMANDS.len(),
                self.visual_layout.theme.text("Molette pour faire défiler")
            ),
            self.visual_layout.stage_width / 2.,
            top + height - 20.,
            12.,
            self.visual_layout.theme.get("tooltipText").with_alpha(0.6),
            true,
            false,
        );
    }
}

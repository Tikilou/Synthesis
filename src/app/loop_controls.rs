// SPDX-License-Identifier: AGPL-3.0-only
//! Practice loop state and controls.

use super::Color;
use super::State;
use super::WHITE;
use super::label;
use super::rect;
use super::rounded;
use crate::bookmarks;
use crate::layout;
use crate::loop_settings;
use crate::loop_store;
use crate::looping;
use gtk4::cairo::Context;
use std::time::Instant;

impl State {
    pub(crate) fn enable_loop(&mut self, on: bool) {
        if self.practice_session.rhythm.is_some() {
            self.message = "Arrêtez l'exercice (Ctrl+F7) avant de modifier les boucles".into();
            return;
        }
        if self.song.is_none() || self.free_session.free_play {
            self.message = "Chargez un morceau pour utiliser les boucles".into();
            return;
        }
        self.loop_state.loop_playback = on;
        self.loop_state.loop_mistakes.reset();
        self.loop_state.loop_retry_until = None;
        self.loop_overlay = on;
        if let Some(audio) = &self.audio_state.synth {
            audio.loop_playback(on);
            audio.loop_delay(self.loop_state.loop_settings.delay);
            audio.loop_region(
                self.loop_state
                    .loop_controls
                    .region(self.song.as_ref().map_or(0., |song| song.duration)),
            );
        }
        self.message = if on {
            "Répétition activée"
        } else {
            "Répétition désactivée"
        }
        .into();
    }
    pub(crate) fn set_loop_max_errors(&mut self, max_errors: u8) {
        if max_errors > loop_settings::MAX_ERRORS {
            return;
        }
        let previous = self.loop_state.loop_settings;
        self.loop_state.loop_settings.max_errors = max_errors;
        if let Err(e) = self
            .loop_state
            .loop_settings
            .save_changes(&loop_settings::Settings::default_path(), &previous)
        {
            self.loop_state.loop_settings = previous;
            self.message = format!("Limite d'erreurs non enregistrée : {e}");
            return;
        }
        self.loop_state.loop_mistakes.reset();
        self.loop_state.loop_retry_until = None;
        self.message = if max_errors == 0 {
            "Redémarrage sur erreur désactivé".into()
        } else {
            format!("Boucle : reprise après {max_errors} erreur(s) en entraînement")
        };
    }
    pub(crate) fn set_loop_delay(&mut self, delay: u8) {
        if delay > loop_settings::MAX_DELAY {
            return;
        }
        let previous = self.loop_state.loop_settings;
        self.loop_state.loop_settings.delay = delay;
        if let Err(e) = self
            .loop_state
            .loop_settings
            .save_changes(&loop_settings::Settings::default_path(), &previous)
        {
            self.loop_state.loop_settings = previous;
            self.message = format!("Délai non enregistré : {e}");
            return;
        }
        if let Some(audio) = &self.audio_state.synth {
            audio.loop_delay(delay);
        }
        self.message = format!("Délai entre les boucles : {delay} s");
    }
    pub(crate) fn apply_loop_button(&mut self, which: usize) {
        let Some(duration) = self.song.as_ref().map(|song| song.duration) else {
            return;
        };
        self.loop_state.loop_mistakes.reset();
        self.loop_state.loop_retry_until = None;
        match which {
            0 => {
                if self
                    .loop_state
                    .loop_controls
                    .set_start(self.song_time(), duration)
                {
                    self.message = format!("Début de boucle : {:.1} s", self.song_time());
                } else {
                    self.message = "Début de boucle invalide".into();
                }
            }
            1 => {
                self.loop_state.loop_controls.clear();
                self.message = "Boucle sur le morceau entier".into();
            }
            2 => {
                if self
                    .loop_state
                    .loop_controls
                    .set_end(self.song_time(), duration)
                {
                    self.message = format!("Fin de boucle : {:.1} s", self.song_time());
                } else {
                    self.message = "Fin de boucle invalide".into();
                }
            }
            _ => return,
        }
        self.sync_loop_controls(duration);
        if which != 1 && self.loop_state.loop_controls.region(duration).is_none() {
            self.message.push_str(" - définissez les deux bornes");
        }
    }
    pub(crate) fn loop_points(&self) -> Vec<f64> {
        let (midi_markers, key_signatures) = self.song.as_ref().map_or_else(
            || (Vec::new(), Vec::new()),
            |song| {
                (
                    song.metadata
                        .iter()
                        .flat_map(|track| track.marker_events.iter())
                        .map(|marker| marker.at)
                        .collect(),
                    song.metadata
                        .iter()
                        .flat_map(|track| track.key_signatures.iter())
                        .map(|change| change.at)
                        .collect(),
                )
            },
        );
        let user = self
            .bookmarks
            .as_ref()
            .map_or(&[][..], bookmarks::Bookmarks::points);
        let imported = self
            .metadata_bookmarks
            .iter()
            .map(|bookmark| bookmark.at)
            .collect::<Vec<_>>();
        let mut points = self
            .song
            .as_ref()
            .into_iter()
            .flat_map(|song| song.notes.iter())
            .filter(|note| {
                self.parts
                    .as_ref()
                    .and_then(|parts| parts.note_role(note))
                    .is_some_and(|role| role.playable(self.practice_hand))
            })
            .map(|note| note.start)
            .collect::<Vec<_>>();
        points.extend(bookmarks::navigation_points(
            user,
            &midi_markers,
            &imported,
            &key_signatures,
            [
                self.show_user_bookmarks,
                self.show_midi_markers,
                self.show_metadata_bookmarks,
                self.show_key_signatures,
            ],
        ));
        points.push(self.song_time());
        points.sort_by(f64::total_cmp);
        points.dedup_by(|a, b| (*a - *b).abs() <= 1e-6);
        points
    }
    pub(crate) fn step_loop_boundary(&mut self, which: usize, forward: bool) {
        let Some(duration) = self.song.as_ref().map(|song| song.duration) else {
            return;
        };
        let boundary = match which {
            0 => looping::Boundary::Start,
            1 => looping::Boundary::Whole,
            2 => looping::Boundary::End,
            _ => return,
        };
        if self
            .loop_state
            .loop_controls
            .step(boundary, forward, &self.loop_points(), duration)
        {
            self.loop_state.loop_mistakes.reset();
            self.loop_state.loop_retry_until = None;
            let message = match (which, forward) {
                (0, true) => "Début de boucle déplacé vers l'avant",
                (0, false) => "Début de boucle déplacé vers l'arrière",
                (1, true) => "Boucle déplacée vers l'avant",
                (1, false) => "Boucle déplacée vers l'arrière",
                (2, true) => "Fin de boucle déplacée vers l'avant",
                _ => "Fin de boucle déplacée vers l'arrière",
            }
            .into();
            self.sync_loop_controls(duration);
            if !self
                .message
                .starts_with("Boucle appliquée, mais sauvegarde impossible")
            {
                self.message = message;
            }
        }
    }
    pub(crate) fn sync_loop_controls(&mut self, duration: f64) {
        if let Some(store) = &mut self.loop_state.loop_store
            && let Err(err) = store.save(self.loop_state.loop_controls)
        {
            self.message = format!("Boucle appliquée, mais sauvegarde impossible : {err}");
        }
        if let Some(audio) = &self.audio_state.synth {
            audio.loop_region(self.loop_state.loop_controls.region(duration));
        }
    }
    pub(crate) fn paint_loop_controls(&self, ctx: &Context) {
        if !self.loop_overlay || self.song.is_none() {
            return;
        }
        let rects = self.loop_state.loop_layout.buttons(
            self.visual_layout.stage_width,
            self.visual_layout.stage_height,
        );
        let captions = [
            self.loop_state
                .loop_controls
                .start
                .map_or("Début : actuel".to_owned(), |at| {
                    format!("Début : {at:.1} s")
                }),
            "Boucle entière".to_owned(),
            self.loop_state
                .loop_controls
                .end
                .map_or("Fin : actuelle".to_owned(), |at| format!("Fin : {at:.1} s")),
        ];
        for (i, rect) in rects.iter().enumerate() {
            rounded(
                ctx,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                8.,
                Color::rgba(0.05, 0.09, 0.13, 0.94),
            );
            self.styled_window(
                ctx,
                "tooltipWindow",
                rect.x + 4.,
                rect.y + 4.,
                rect.w - 8.,
                rect.h - 8.,
                self.visual_layout.theme.get("buttonFace"),
            );
            label(
                ctx,
                &captions[i],
                rect.x + rect.w / 2.,
                rect.y + rect.h / 2.,
                17.,
                self.visual_layout.theme.get("textAgainstBackground"),
                true,
                false,
            );
            let steps = self.loop_state.loop_layout.step_buttons(
                self.visual_layout.stage_width,
                self.visual_layout.stage_height,
            )[i];
            self.icon(
                ctx,
                "interface_previous_bookmark",
                steps[0].x,
                steps[0].y,
                steps[0].w,
            );
            self.icon(
                ctx,
                "interface_next_bookmark",
                steps[1].x,
                steps[1].y,
                steps[1].w,
            );
        }
        let slider = self.loop_state.loop_layout.delay_slider(
            self.visual_layout.stage_width,
            self.visual_layout.stage_height,
        );
        label(
            ctx,
            &format!(
                "Délai entre les boucles : {} s",
                self.loop_state.loop_settings.delay
            ),
            self.visual_layout.stage_width / 2.,
            slider.y - 12.,
            17.,
            WHITE,
            true,
            false,
        );
        rounded(
            ctx,
            slider.x,
            slider.y,
            slider.w,
            slider.h,
            6.,
            Color::rgba(0.06, 0.11, 0.16, 0.95),
        );
        for step in 0..=loop_settings::MAX_DELAY {
            let x = slider.x + slider.w * f64::from(step) / f64::from(loop_settings::MAX_DELAY);
            rect(
                ctx,
                x - 1.,
                slider.y + 4.,
                2.,
                slider.h - 8.,
                self.visual_layout.theme.get("textAgainstBackground"),
            );
        }
        let selected_x = slider.x
            + slider.w * f64::from(self.loop_state.loop_settings.delay)
                / f64::from(loop_settings::MAX_DELAY);
        rounded(
            ctx,
            selected_x - 11.,
            slider.y,
            22.,
            slider.h,
            5.,
            self.visual_layout.theme.get("buttonAccept"),
        );
        let errors = self.loop_state.loop_layout.errors_slider(
            self.visual_layout.stage_width,
            self.visual_layout.stage_height,
        );
        let detail = if self.loop_state.loop_settings.max_errors == 0 {
            "Redémarrer après des erreurs : désactivé".to_string()
        } else {
            format!(
                "Redémarrer après {} erreur(s) - {}/{}",
                self.loop_state.loop_settings.max_errors,
                self.loop_state.loop_mistakes.count(),
                self.loop_state.loop_settings.max_errors
            )
        };
        label(
            ctx,
            &detail,
            self.visual_layout.stage_width / 2.,
            errors.y - 12.,
            16.,
            WHITE,
            true,
            false,
        );
        rounded(
            ctx,
            errors.x,
            errors.y,
            errors.w,
            errors.h,
            6.,
            Color::rgba(0.06, 0.11, 0.16, 0.95),
        );
        for step in 0..=loop_settings::MAX_ERRORS {
            let x = errors.x + errors.w * f64::from(step) / f64::from(loop_settings::MAX_ERRORS);
            rect(
                ctx,
                x - 1.,
                errors.y + 4.,
                2.,
                errors.h - 8.,
                self.visual_layout.theme.get("textAgainstBackground"),
            );
        }
        let selected_x = errors.x
            + errors.w * f64::from(self.loop_state.loop_settings.max_errors)
                / f64::from(loop_settings::MAX_ERRORS);
        rounded(
            ctx,
            selected_x - 11.,
            errors.y,
            22.,
            errors.h,
            5.,
            self.visual_layout.theme.get("buttonAccept"),
        );
    }
}

pub(crate) struct LoopState {
    pub(crate) loop_playback: bool,
    pub(crate) loop_layout: layout::LoopLayout,
    pub(crate) loop_controls: looping::Controls,
    pub(crate) loop_store: Option<loop_store::LoopStore>,
    pub(crate) loop_settings: loop_settings::Settings,
    pub(crate) loop_mistakes: loop_settings::Mistakes,
    pub(crate) loop_retry_until: Option<Instant>,
}

impl LoopState {
    pub(super) fn new(loop_layout: layout::LoopLayout) -> Self {
        Self {
            loop_playback: false,
            loop_layout,
            loop_controls: looping::Controls::default(),
            loop_store: None,
            loop_settings: loop_settings::Settings::load(&loop_settings::Settings::default_path()),
            loop_mistakes: loop_settings::Mistakes::default(),
            loop_retry_until: None,
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Transport buttons, bookmarks, speed and metronome controls.

use super::Screen;
use super::State;
use crate::bookmarks;
use crate::layout;
use crate::metronome;
use crate::midi;
use crate::popups;
use gtk4::gdk;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpeedInput {
    Mouse,
    Key(gdk::Key),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SpeedRepeat {
    pub(crate) input: SpeedInput,
    pub(crate) delta: f64,
    pub(crate) start: Instant,
    pub(crate) emitted: u32,
}

impl SpeedRepeat {
    pub(crate) fn new(input: SpeedInput, delta: f64, start: Instant) -> Self {
        Self {
            input,
            delta,
            start,
            emitted: 0,
        }
    }
    // First repeat at 350 ms; thereafter the frequency rises linearly
    // from 4 to 20 steps/s over two seconds, then stays capped.
    pub(crate) fn due(&mut self, now: Instant) -> u32 {
        let elapsed = now.saturating_duration_since(self.start).as_secs_f64();
        if elapsed < 0.35 {
            return 0;
        }
        let t = elapsed - 0.35;
        let ramp = t.min(2.);
        let total = (1. + 4. * ramp + 4. * ramp * ramp + 20. * (t - ramp)).floor() as u32;
        let due = total.saturating_sub(self.emitted);
        self.emitted = total;
        due.min(100)
    }
}

impl State {
    pub(crate) fn toggle_bookmark_editor(&mut self) {
        if self.free_session.free_play || self.song.is_none() {
            return;
        }
        if self
            .popup
            .is_some_and(|(kind, _)| kind == popups::Kind::Bookmarks)
        {
            self.popup = None;
        } else if let Some(anchor) = self
            .visual_layout
            .play_layout
            .toolbox
            .iter()
            .find(|tool| tool.id == "bookmarks")
            .map(|tool| tool.rect)
        {
            self.popup = Some((popups::Kind::Bookmarks, anchor));
        }
    }
    pub(crate) fn toggle_loop_editor(&mut self) {
        if !self.free_session.free_play && self.song.is_some() {
            self.loop_overlay = !self.loop_overlay;
        }
    }

    /// M and the popup switch change activation without changing volume.
    pub(crate) fn toggle_metronome(&mut self) {
        let mut settings = self.metronome;
        settings.active = !settings.active;
        self.set_metronome(settings);
        if self.metronome.active != settings.active {
            return;
        }
        self.message = format!(
            "Métronome : {}",
            if self.metronome.enabled() {
                "activé"
            } else {
                "désactivé"
            }
        );
    }
    /// −/+ steps for the advanced metronome rows of the Advanced tab.
    pub(crate) fn step_metronome_advanced(&mut self, index: usize, up: bool) {
        let mut settings = self.metronome;
        let sign: i64 = if up { 1 } else { -1 };
        match index {
            2 => {
                settings.channel =
                    metronome::Settings::clamp_channel(i64::from(settings.channel) + sign);
            }
            3 => {
                let current = settings.program.map_or(-1, i64::from);
                settings.program = metronome::Settings::clamp_program(current + sign);
            }
            _ => {
                settings.latency_us = metronome::Settings::clamp_latency(
                    settings.latency_us + sign * metronome::LATENCY_STEP_US,
                );
            }
        }
        self.set_metronome(settings);
    }
    pub(crate) fn set_metronome(&mut self, settings: metronome::Settings) {
        if let Err(err) =
            settings.save_changes(&metronome::Settings::default_path(), &self.metronome)
        {
            self.message = format!("Impossible d'enregistrer le métronome : {err}");
            return;
        }
        self.metronome = settings;
        if let Some(s) = &self.audio_state.synth {
            s.metronome_settings(settings);
        }
    }
    /// The volume slider is 200 px wide, right-aligned in the 470 px row.
    pub(crate) fn metronome_slider_track(row: layout::Rect) -> layout::Rect {
        layout::Rect {
            x: row.x + row.w - 270.,
            y: row.y,
            w: 200.,
            h: row.h,
        }
    }
    /// Position recorded by bookmarks, loop bounds and split edits.
    /// Pre-roll has no musical content; clamp these actions to the song start.
    pub(crate) fn song_time(&self) -> f64 {
        self.transport_clock.seconds.max(0.)
    }
    pub(crate) fn toggle_bookmark(&mut self) {
        let at = self.song_time();
        self.message = match &mut self.bookmarks {
            Some(bookmarks) => match bookmarks.toggle(at) {
                Ok(true) => format!("Signet ajouté à {:.1} s", at),
                Ok(false) => format!("Signet retiré à {:.1} s", at),
                Err(err) => format!("Impossible de sauvegarder le signet : {err}"),
            },
            None => "Chargez un morceau pour créer un signet".into(),
        };
    }
    pub(crate) fn bookmark_navigation_points(&self) -> Vec<f64> {
        let user = self
            .bookmarks
            .as_ref()
            .map_or(&[][..], bookmarks::Bookmarks::points);
        let midi_markers = self
            .song
            .as_ref()
            .into_iter()
            .flat_map(|song| song.metadata.iter())
            .flat_map(|track| track.marker_events.iter())
            .map(|marker| marker.at)
            .collect::<Vec<_>>();
        let key_signatures = self
            .song
            .as_ref()
            .into_iter()
            .flat_map(|song| song.metadata.iter())
            .flat_map(|track| track.key_signatures.iter())
            .map(|change| change.at)
            .collect::<Vec<_>>();
        bookmarks::navigation_points(
            user,
            &midi_markers,
            &self
                .metadata_bookmarks
                .iter()
                .map(|bookmark| bookmark.at)
                .collect::<Vec<_>>(),
            &key_signatures,
            [
                self.show_user_bookmarks,
                self.show_midi_markers,
                self.show_metadata_bookmarks,
                self.show_key_signatures,
            ],
        )
    }
    pub(crate) fn jump_numbered_bookmark(&mut self, index: usize) {
        if let Some(at) = self.bookmark_navigation_points().get(index).copied() {
            self.seek(at);
            self.message = format!("Signet {} : {:.1} s", index + 1, at);
        } else {
            self.message = format!("Signet {} indisponible", index + 1);
        }
    }
    pub(crate) fn jump_bookmark(&mut self, next: bool) {
        let points = self.bookmark_navigation_points();
        let target = if next {
            bookmarks::next_point(&points, self.transport_clock.seconds)
        } else {
            bookmarks::previous_point(&points, self.transport_clock.seconds)
        };
        if let Some(seconds) = target {
            self.seek(seconds);
            self.message = format!("Signet : {:.1} s", seconds);
        } else {
            self.message = if next {
                "Aucun signet suivant"
            } else {
                "Aucun signet précédent"
            }
            .into();
        }
    }
    pub(crate) fn speed_controls_available(&self) -> bool {
        self.screen == Screen::Play
            && self.practice_session.rhythm.is_none()
            && !self.practice_session.recital_active
            && !self.game_help_open
            && self.popup.is_none()
            && !self.loop_overlay
            && !self.midi_input_state.midi_disconnect_visible
    }
    pub(crate) fn speed_button_at(&self, x: f64, y: f64) -> Option<f64> {
        if self.free_session.free_play {
            return if self.visual_layout.free_play_header.speed_down.hit(x, y) {
                Some(-0.25)
            } else if self.visual_layout.free_play_header.speed_up.hit(x, y) {
                Some(0.25)
            } else {
                None
            };
        }
        match self.visual_layout.play_layout.center_action(x, y) {
            Some("speedDown") => Some(-0.05),
            Some("speedUp") => Some(0.05),
            _ => None,
        }
    }
    pub(crate) fn begin_speed_repeat(&mut self, input: SpeedInput, delta: f64) {
        if self
            .transport_clock
            .speed_repeat
            .is_some_and(|r| r.input == input)
        {
            return;
        }
        self.adjust_playback_speed(delta);
        if !self.free_session.free_play {
            self.transport_clock.speed_repeat =
                Some(SpeedRepeat::new(input, delta, Instant::now()));
        }
    }
    pub(crate) fn tick_speed_repeat(&mut self, now: Instant) -> bool {
        if !self.speed_controls_available() {
            self.transport_clock.speed_repeat = None;
            return false;
        }
        let Some(mut repeat) = self.transport_clock.speed_repeat else {
            return false;
        };
        let due = repeat.due(now);
        self.transport_clock.speed_repeat = Some(repeat);
        if due == 0 {
            return false;
        }
        let before = self.transport_clock.speed;
        self.adjust_playback_speed(repeat.delta * f64::from(due));
        before != self.transport_clock.speed
    }
    pub(crate) fn adjust_playback_speed(&mut self, delta: f64) {
        if self.screen == Screen::Library {
            return;
        }
        if self.free_session.free_score_transport.is_some() {
            self.message = "Le tempo de la partition se règle dans son éditeur.".into();
            return;
        }
        if self.practice_session.rhythm.is_some()
            || self.practice_session.recital_active
            || !delta.is_finite()
        {
            return;
        }
        let lower = if self.free_session.free_play { 25. } else { 0. };
        let upper = if self.free_session.free_play {
            300.
        } else {
            500.
        };
        let next = ((self.transport_clock.speed + delta) * 100.)
            .round()
            .clamp(lower, upper)
            / 100.;
        if next == self.transport_clock.speed {
            return;
        }
        if next == 0. {
            let resume = self.playing;
            self.finish_accompaniment();
            self.pause();
            self.transport_clock.speed = 0.;
            self.transport_clock.speed_paused_playback = resume;
            return;
        }
        let resume = self.transport_clock.speed == 0.
            && std::mem::take(&mut self.transport_clock.speed_paused_playback);
        self.transport_clock.speed = next;
        if let Some(s) = &self.audio_state.synth {
            s.speed(self.transport_clock.speed);
        }
        if self.free_session.free_play {
            self.remember_free_play_tempo();
        } else if resume
            && self.screen == Screen::Play
            && self.song.is_some()
            && self.practice_session.lesson.is_none()
        {
            self.playing = true;
            self.transport_clock.previous = Instant::now();
            if let Some(s) = &self.audio_state.synth {
                s.play();
            }
        }
    }
    pub(crate) fn adjust_falling_scale(&mut self, direction: i8) {
        if self.free_session.free_play || self.song.is_none() {
            return;
        }
        self.falling_scale = match direction {
            0 => 1.,
            d if d < 0 => (self.falling_scale / 1.25).clamp(0.25, 4.),
            _ => (self.falling_scale * 1.25).clamp(0.25, 4.),
        };
        self.message = format!("Échelle des notes : {:.0} %", self.falling_scale * 100.);
    }
    pub(crate) fn restart_loop_shortcut(&mut self) {
        if let Some((from, _)) = self
            .song
            .as_ref()
            .and_then(|s| self.loop_state.loop_controls.region(s.duration))
        {
            self.seek(from);
        } else {
            self.message = "Aucune boucle définie".into();
        }
    }
    pub(crate) fn step_measure(&mut self, forward: bool) {
        let Some(target) = self.song.as_ref().and_then(|song| {
            midi::measure_step_target(
                &self.measure_marks,
                self.transport_clock.seconds,
                self.play_span.last_bar.max(song.duration),
                forward,
            )
        }) else {
            return;
        };
        if (target - self.transport_clock.seconds).abs() > 1e-6 {
            self.seek(target);
        }
    }
}

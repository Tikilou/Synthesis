// SPDX-License-Identifier: AGPL-3.0-only
//! Playback position, scheduling and application ticks.

use super::LibraryViewStatus;
use super::Screen;
use super::SpeedRepeat;
use super::State;
use crate::audio;
use crate::cursor;
use crate::learning;
use crate::metronome;
use crate::midi_input;
use crate::play_span;
use crate::playback;
use crate::rhythm;
use std::time::Instant;

impl State {
    pub(crate) fn pre_roll_start(&self, entering: bool) -> f64 {
        let Some(song) = &self.song else {
            return 0.;
        };
        let first = song
            .notes
            .iter()
            .map(|note| note.start)
            .fold(f64::INFINITY, f64::min);
        if !first.is_finite() {
            return 0.;
        }
        let per_percent = if entering && self.play_title_preferences.show_title {
            0.055
        } else {
            0.025
        };
        let lead = (self.transport_clock.speed * 100.).round() * per_percent;
        (first - lead).clamp(playback::MIN_POSITION, song.duration.max(0.))
    }
    pub(crate) fn start_pass(&mut self, entering: bool) {
        let start = self.pre_roll_start(entering);
        self.seek_to(start, false);
        self.pre_roll_origin = self.transport_clock.seconds;
        self.practice_session.praise.reset();
    }
    /// User seek, bounded like the original play screen: backward stops at
    /// first note − 2 s, forward at the last bar (`play_span`).
    pub(crate) fn seek(&mut self, seconds: f64) {
        self.seek_to(seconds, true);
    }
    pub(crate) fn seek_to(&mut self, seconds: f64, bounded: bool) {
        self.cinema.get_mut().reset();
        if self.practice_session.rhythm.is_some() {
            self.message =
                "Exercice Rythme/Récital : recherche interdite (Ctrl+F7 pour arrêter)".into();
            return;
        }
        self.loop_state.loop_mistakes.reset();
        self.loop_state.loop_retry_until = None;
        if !self.stop_rhythm(false) {
            return;
        }
        self.finish_accompaniment();
        if self.practice_session.lesson.is_some() && self.hold_mode {
            self.holds.cancel_pending();
        }
        let seconds = if bounded {
            self.play_span
                .bounded_seek(self.transport_clock.seconds, seconds)
        } else {
            seconds
        };
        let mut target = seconds.clamp(playback::MIN_POSITION, self.play_span.end());
        if self.practice_session.pending_lesson_score.is_some() {
            return;
        }
        // A deferred completion must be recorded before a seek clears its
        // frozen result. Before natural end this saves only legacy history.
        if self.native_score_deferred && !self.save_lesson_result() {
            return;
        }
        if let Some(lesson) = &mut self.practice_session.lesson {
            if bounded && self.lesson_saved && lesson.native_active() {
                lesson.restart_native_result();
                self.lesson_saved = false;
                self.practice_session.praise.reset();
            }
            lesson.seek_from(self.transport_clock.seconds, target);
            target = lesson.current_wait_position().unwrap_or(target);
        }
        self.sync_native_feedback();
        self.transport_clock.seconds = target;
        self.note_caption.reset_auto();
        self.paused_sheet_auto.clear();
        self.caption_visual.get_mut().clear();
        self.sheet_user_notes.clear();
        if let Some(sheet) = &self.sheet {
            sheet.reset_flip();
        }
        if let Some(timeline) = &mut self.timeline {
            let _ = timeline.seek(self.transport_clock.seconds);
        }
        if let Some(s) = &self.audio_state.synth {
            s.seek(self.transport_clock.seconds);
        }
        self.transport_clock.previous = Instant::now();
    }
    pub(crate) fn toggle_playback(&mut self) {
        if self.practice_session.rhythm.is_some() {
            self.message =
                "Exercice Rythme/Récital : Ctrl+F7 pour arrêter avant de reprendre la lecture"
                    .into();
            return;
        }
        if self.practice_session.recital_active {
            self.message = "Récital : pause interdite (Ctrl+F7 pour arrêter)".into();
            return;
        }
        if self.practice_session.lesson.is_some() {
            if self.hold_mode && self.holds.pending() > 0 {
                self.message = "Relâchez les notes avant de mettre en pause".into();
                return;
            }
            if self.practice_session.pending_lesson_score.is_some() {
                return;
            }
            self.practice_session.melody_paused = !self.practice_session.melody_paused;
            self.transport_clock.previous = Instant::now();
            if self.practice_session.melody_paused {
                self.finish_accompaniment();
                self.pause();
            } else if let Some(wait) = self
                .practice_session
                .lesson
                .as_ref()
                .and_then(learning::Lesson::current_wait_position)
                && self.accompaniment
                && !self
                    .practice_session
                    .lesson
                    .as_ref()
                    .is_some_and(|l| l.strict_transport_blocked(self.strict_melody))
                && wait > self.transport_clock.seconds
            {
                self.learning_position(wait);
            }
            // Never replace a melody exercise with unassisted playback.
            return;
        }
        self.finish_accompaniment();
        if self.playing {
            self.pause();
        } else if !self.free_session.free_play && self.song.is_some() {
            if self.screen == Screen::Library {
                if let Some(s) = &self.audio_state.synth {
                    s.speed(1.);
                    s.metronome_settings(metronome::Settings {
                        active: false,
                        ..self.metronome
                    });
                    s.loop_playback(false);
                    s.loop_region(None);
                }
            } else if self.transport_clock.speed == 0. {
                self.transport_clock.speed_paused_playback = false;
                self.adjust_playback_speed(0.05);
            }
            if self.song.as_ref().is_some() && self.transport_clock.seconds >= self.play_span.end()
            {
                self.start_pass(false);
            }
            self.playing = true;
            if let Some(s) = &self.audio_state.synth {
                s.play();
            }
        }
        self.transport_clock.previous = Instant::now();
    }

    pub(crate) fn advance_native_melody(&mut self, now: Instant) -> bool {
        if self.screen != Screen::Play
            || self.practice_session.melody_paused
            || self.transport_clock.speed == 0.
            || self.practice_session.rhythm.is_some()
            || self.practice_session.pending_lesson_score.is_some()
            || !self.practice_session.lesson.as_ref().is_some_and(|l| {
                l.native_active() && (l.native_needs_clock() || self.loop_state.loop_playback)
            })
        {
            return false;
        }
        let frame_us = i64::try_from(
            now.saturating_duration_since(self.transport_clock.previous)
                .as_micros(),
        )
        .unwrap_or(i64::MAX);
        let speed = (self.transport_clock.speed * 100.).round() as u32;
        let frame_delta = play_span::scaled_frame_us(frame_us, speed);
        self.transport_clock.previous = now;
        if self.loop_state.loop_retry_until.is_some_and(|t| now < t) {
            return false;
        }
        if self.native_score_deferred && self.loop_state.loop_playback && !self.save_lesson_result()
        {
            return true;
        }
        let range = self.note_range();
        let loop_end = if self.loop_state.loop_playback {
            self.song.as_ref().map(|song| {
                self.loop_state
                    .loop_controls
                    .region(song.duration)
                    .map_or(song.duration, |(_, end)| end)
            })
        } else {
            None
        };
        let blocked = self
            .practice_session
            .lesson
            .as_ref()
            .is_some_and(|l| l.strict_transport_blocked(self.strict_melody));
        let mut started_backing = false;
        if blocked && self.accompaniment_until.is_some() {
            self.finish_accompaniment();
            if let Some(audio) = &self.audio_state.synth {
                audio.seek(self.transport_clock.seconds);
            }
        } else if !blocked
            && self.accompaniment_until.is_none()
            && self.accompaniment
            && self.audio_state.synth.is_some()
            && let Some(wait) = self
                .practice_session
                .lesson
                .as_ref()
                .and_then(learning::Lesson::current_wait_position)
            && wait > self.transport_clock.seconds + 0.05
            && loop_end.is_none_or(|end| wait <= end)
        {
            self.learning_position(wait);
            // Audio starts asynchronously; do not use a stale position for this frame.
            started_backing = true;
        }
        let transport_delta = if started_backing {
            0
        } else if let Some(end) = self.accompaniment_until {
            self.audio_state
                .synth
                .as_ref()
                .map_or(frame_delta, |audio| {
                    ((audio.position().min(end) - self.transport_clock.seconds).max(0.) * 1e6)
                        .round() as i64
                })
        } else {
            frame_delta
        };
        let old = self.transport_clock.seconds;
        let lesson = self
            .practice_session
            .lesson
            .as_mut()
            .expect("native lesson");
        let next = lesson
            .advance_native_frame(
                frame_delta,
                transport_delta,
                range,
                loop_end,
                speed,
                self.strict_melody,
            )
            .unwrap_or(old);
        self.transport_clock.seconds = next;
        if let Some(line) = &mut self.timeline {
            let _ = line.advance(next);
        }
        self.sync_native_feedback();
        if self.accompaniment_until.is_some_and(|end| next >= end) {
            self.finish_accompaniment();
        }
        if self.native_score_deferred
            && self
                .practice_session
                .lesson
                .as_ref()
                .is_some_and(|l| l.final_native_result().is_some())
        {
            if self.save_lesson_result() {
                self.message = if self
                    .practice_session
                    .lesson
                    .as_ref()
                    .is_some_and(|l| l.native_persisted())
                {
                    "Exercice terminé - score natif enregistré".into()
                } else {
                    "Exercice terminé - résultat enregistré".into()
                };
            }
            return true;
        }
        if loop_end.is_some_and(|end| next >= end) {
            self.restart_training_loop();
            return self.transport_clock.seconds != old;
        }
        next != old
    }
    pub(crate) fn tick(&mut self, midi_owner_since: Option<Instant>) -> bool {
        let retro_changed = self.poll_retro();
        let eligible = self.screen == Screen::Library
            && !self.playing
            && self.library_data.retro_job.is_none()
            && self.library_data.retro_pending.is_none()
            && self.library_data.retro_choice.is_none()
            && self.library_data.retro_dialog.is_none();
        let paths = if eligible {
            self.library_data
                .displayed_library
                .as_ref()
                .filter(|d| d.view.status == LibraryViewStatus::Ready)
                .map(|d| {
                    let start = d.offset.saturating_sub(d.view.groups.len());
                    let end = (d.offset + self.visual_layout.library_layout.visible_rows())
                        .saturating_sub(d.view.groups.len());
                    d.view
                        .songs
                        .iter()
                        .skip(start)
                        .take(end.saturating_sub(start))
                        .filter_map(|p| {
                            if self.library_data.retro_folder.is_none()
                                && self.library_data.library_index.retro_info(p).is_some()
                            {
                                return None;
                            }
                            self.library_retro_target(p)
                                .map(|(path, options)| (path, options.song))
                        })
                        .take(16)
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        self.library_data
            .retro_warmup
            .tick(paths, eligible, Instant::now());
        let previous = self.transport_clock.seconds;
        let cinema_generation = self.cinema.get_mut().generation();
        let was_running = self.playing || self.accompaniment_until.is_some();
        let speed_changed = self.tick_speed_repeat(Instant::now());
        let changed = self.tick_inner(midi_owner_since) || speed_changed;
        self.free_score_reconcile();
        let score_changed = self.tick_free_score_transport();
        let roll_changed = self.sync_free_roll();
        let continuous = cinema_generation == self.cinema.get_mut().generation();
        self.cinema_transport_attacks(previous, was_running && continuous);
        self.refresh_note_caption();
        if self.screen != Screen::Play {
            self.cinema.get_mut().stop();
            self.cinema_media.get_mut().take();
        }
        changed
            || score_changed
            || roll_changed
            || retro_changed
            || self.cinema_requested()
            || (self.screen == Screen::Play && self.caption_visual.get_mut().needs_frame)
    }

    pub(crate) fn tick_inner(&mut self, midi_owner_since: Option<Instant>) -> bool {
        // Even if the audio or MIDI service failed, finish polling a score
        // receipt. Otherwise closing the window can remain blocked forever.
        let native_save_changed = self.poll_native_save(Instant::now());
        if self
            .audio_state
            .synth
            .as_ref()
            .is_some_and(audio::AudioService::failed)
        {
            if !self.audio_fault_reported {
                self.audio_fault_reported = true;
                self.midi_output_state.output_active = false;
                self.midi_output_state.output_connected.clear();
                self.midi_output_state.output_status = "Service audio interrompu".into();
                self.midi_output_state.output_result = None;
                self.midi_output_state.output_pending = None;
                self.midi_output_state.output_test_result = None;
                self.audio_state.soundfont_result = None;
                self.audio_state.audio_setting_acks.invalidate();
                self.audio_state.player_channel_result = None;
                self.audio_state.player_channel = None;
                self.audio_state.audio_loading = false;
                let saved = self.play_stop();
                let previous = self.message.clone();
                self.message =
                    "Service audio interrompu (surcharge ou erreur) ; rouvrez la fenêtre.".into();
                if !saved {
                    self.message.push(' ');
                    self.message.push_str(&previous);
                }
            }
            if self
                .audio_state
                .synth
                .as_ref()
                .is_some_and(audio::AudioService::finished)
            {
                self.audio_state.synth.take();
            }
            return true;
        }
        if self
            .midi_input_state
            .midi_worker
            .as_ref()
            .is_some_and(midi_input::MidiWorker::overflowed)
        {
            self.midi_input_state.midi_worker.take();
            // The stream is incomplete: never feed its remaining packets
            // to the scoring/recording engine as if nothing had happened.
            while self.midi_input_state.midi_rx.try_recv().is_ok() {}
            self.release_midi_notes();
            let saved = self.play_stop();
            let previous = self.message.clone();
            self.message = "Entrée MIDI interrompue (file saturée) ; rouvrez la fenêtre.".into();
            if !saved {
                self.message.push(' ');
                self.message.push_str(&previous);
            }
            return true;
        }
        let ownership_changed = self.midi_input_state.midi_owner_since != midi_owner_since;
        if ownership_changed {
            if self.midi_input_state.midi_owner_since.is_some() {
                self.release_midi_notes();
            }
            self.midi_input_state.midi_owner_since = midi_owner_since;
            if midi_owner_since.is_some() {
                if let Some(worker) = &self.midi_input_state.midi_worker {
                    worker.reset_capture();
                }
                // The worker has consumed events while this window was not
                // the owner. Clear its former patches and pedals before
                // admitting a fresh generation of attacks.
                if let Some(audio) = &self.audio_state.synth {
                    for channel in midi_input::LIVE_LANES
                        .into_iter()
                        .chain(crate::synth::EXTERNAL_PERCUSSION_LANES)
                    {
                        audio.reset_input_lane(channel);
                    }
                }
            }
        }
        let mut changed = self.poll_library_scan() || ownership_changed;
        changed |= self.poll_part_preview();
        changed |= self.poll_library_view();
        if let Some(result) = self
            .library_feedback_data
            .library_stats
            .poll_recovery(Instant::now())
        {
            if self.message.starts_with("Erreur sauvegarde bibliothèque") {
                self.message = match result {
                    Ok(()) => "Statistiques de lecture récupérées".into(),
                    Err(e) => {
                        format!("Erreur sauvegarde bibliothèque : réconciliation différée : {e}")
                    }
                };
            } else if let Err(e) = result {
                eprintln!("Réconciliation des lectures : {e}");
            }
            changed = true;
        }
        changed |= self.poll_soundfont_change();
        changed |= self.poll_audio_settings();
        changed |= self.poll_player_channel();
        changed |= self.poll_output_change();
        changed |= self.poll_hotplug_choice();
        changed |= self.poll_midi_notice();
        changed |= self.poll_ui_notice();
        changed |= self.poll_ui_tooltip();
        if let Some((message, active, connected)) = self
            .audio_state
            .synth
            .as_ref()
            .and_then(audio::AudioService::take_output_fault)
        {
            self.midi_output_state.output_active = active;
            let previous_connected =
                std::mem::replace(&mut self.midi_output_state.output_connected, connected);
            if self.message == self.midi_output_state.output_status {
                self.message.clear();
            }
            self.midi_output_state.output_status = message.clone();
            let restored = message.starts_with("Reconnexion MIDI");
            let detail = if restored {
                self.midi_output_state
                    .output_connected
                    .difference(&previous_connected)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                previous_connected
                    .difference(&self.midi_output_state.output_connected)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            self.midi_notice(
                if restored {
                    "MIDI reconnecté"
                } else {
                    "Connexion MIDI interrompue"
                },
                if detail.is_empty() { message } else { detail },
                restored,
            );
            changed = true;
        }
        changed |= self.poll_output_test();
        changed |= native_save_changed;
        let native_frame_at = Instant::now();
        changed |= self.advance_native_melody(native_frame_at);
        let native_frame_processed = self.transport_clock.previous == native_frame_at;
        self.update_key_lights();
        changed |= self.drain_midi_packets(midi_owner_since);
        let now = Instant::now();
        let hide_cursor = cursor::should_hide(
            self.cursor_preferences.auto_hide,
            self.screen == Screen::Play,
            now.duration_since(self.cursor_last_motion),
        );
        if hide_cursor != self.cursor_hidden {
            self.cursor_hidden = hide_cursor;
            changed = true;
        }
        let dt = now
            .duration_since(self.transport_clock.previous)
            .as_secs_f64();
        if !native_frame_processed {
            self.transport_clock.previous = now;
        }
        if let Some(start) = self.rhythm_countdown {
            if now >= start {
                self.rhythm_countdown = None;
                if let (Some(audio), Some(lesson)) =
                    (&self.audio_state.synth, &self.practice_session.lesson)
                {
                    let backing =
                        self.parts
                            .as_ref()
                            .zip(self.song.as_ref())
                            .map(|(parts, song)| {
                                self.project_audio(parts.backing_projection_shared(
                                    song,
                                    lesson.track(),
                                    self.practice_hand,
                                ))
                            });
                    audio.rhythm_start_projection(
                        lesson.track(),
                        self.rhythm_from,
                        self.rhythm_to,
                        backing,
                    );
                }
                self.playing = true;
                self.message = if self.practice_session.recital_active {
                    "Récital : jouez à pleine vitesse (Ctrl+F7 pour arrêter)".into()
                } else {
                    "Exercice rythmique : suivez la musique".into()
                };
            }
            return true;
        }
        if self.practice_session.rhythm.is_some() {
            self.transport_clock.seconds = self.audio_state.synth.as_ref().map_or_else(
                || {
                    if self.playing {
                        (self.transport_clock.seconds + dt * self.transport_clock.speed)
                            .min(self.rhythm_to)
                    } else {
                        self.transport_clock.seconds
                    }
                },
                audio::AudioService::position,
            );
            let corrected = self.rhythm_position(self.transport_clock.seconds);
            if let Some(practice) = &mut self.practice_session.rhythm {
                let old_missed = practice.stats().missed;
                practice.advance(if practice.native_active() {
                    self.transport_clock.seconds
                } else {
                    corrected
                });
                let missed = practice.stats().missed.saturating_sub(old_missed);
                if let Some((stats, level)) = practice.native_feedback() {
                    self.practice_session.praise.sync_native_timed(stats, level);
                } else if missed > 0 {
                    self.practice_session.praise.miss();
                }
                if self.loop_state.loop_mistakes.add(
                    self.loop_state.loop_settings,
                    self.loop_state.loop_playback && !self.practice_session.recital_active,
                    missed,
                ) {
                    self.restart_rhythm_passage("Notes manquées : seuil atteint");
                    return true;
                }
            }
            if let Some(line) = &mut self.timeline {
                let _ = line.advance(self.transport_clock.seconds);
            }
            let tolerance = if self
                .practice_session
                .rhythm
                .as_ref()
                .is_some_and(rhythm::RhythmPractice::native_active)
                && self.rhythm_to == self.play_span.end()
            {
                0.
            } else {
                0.003
            };
            if self.rhythm_to > 0. && self.transport_clock.seconds >= self.rhythm_to - tolerance {
                if self.loop_state.loop_playback && !self.practice_session.recital_active {
                    if let Some(practice) = &mut self.practice_session.rhythm {
                        let before = practice.stats().missed;
                        practice.advance(self.rhythm_to + 1.0 * self.transport_clock.speed);
                        if practice.stats().missed > before {
                            self.practice_session.praise.miss();
                        }
                    }
                    self.restart_rhythm_passage("Fin du passage rythmique");
                } else {
                    self.stop_rhythm(true);
                }
            }
            return true;
        }
        if self
            .practice_session
            .lesson
            .as_ref()
            .is_some_and(learning::Lesson::native_active)
        {
            return changed;
        }
        if let Some(end) = self.accompaniment_until {
            if let Some(audio) = &self.audio_state.synth {
                self.transport_clock.seconds = audio.position().min(end);
                if let Some(line) = &mut self.timeline {
                    let _ = line.advance(self.transport_clock.seconds);
                }
            }
            if self.transport_clock.seconds + 0.003 >= end {
                self.finish_accompaniment();
                self.transport_clock.seconds = end;
                if let Some(line) = &mut self.timeline {
                    let _ = line.seek(end);
                }
            }
            return true;
        }
        if self.screen == Screen::Play
            && self.free_session.free_play
            && self.free_session.free_recorder.recording()
        {
            return true;
        }
        if self.playing && self.screen == Screen::Library {
            if let Some(ack) = &self.library_data.preview_start_ack {
                match ack.try_recv() {
                    Ok(at) => {
                        self.transport_clock.seconds = at;
                        self.library_data.preview_start_ack = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => return changed,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        self.pause();
                        self.message = "Démarrage de l’aperçu audio interrompu.".into();
                        return true;
                    }
                }
            }
            let end = self.play_span.end();
            self.transport_clock.seconds = self.audio_state.synth.as_ref().map_or_else(
                || (self.transport_clock.seconds + dt).min(end),
                |s| s.position().min(end),
            );
            if self.transport_clock.seconds >= end {
                self.pause();
            }
            return true;
        }
        if !self.playing || self.screen != Screen::Play || self.free_session.free_play {
            return changed;
        }
        if self.song.is_none() {
            return changed;
        }
        let duration = self.play_span.end();
        // The audio worker now owns sound scheduling. The GTK timeline is
        // visual-only, with the audio worker's monotonic position as master.
        let target = self.audio_state.synth.as_ref().map_or_else(
            || (self.transport_clock.seconds + dt * self.transport_clock.speed).min(duration),
            |audio| audio.position().min(duration),
        );
        if let Some(timeline) = &mut self.timeline {
            let _ = timeline.advance(target);
            debug_assert!((timeline.position() - target).abs() < 1e-8);
        }
        self.transport_clock.seconds = target;
        if self.transport_clock.seconds >= duration && !self.loop_state.loop_playback {
            if !self.free_session.free_play
                && self.practice_session.lesson.is_none()
                && self.practice_session.rhythm.is_none()
                && !self.practice_session.recital_active
                && self.accompaniment_until.is_none()
            {
                let at_unix = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |duration| duration.as_secs());
                if let Err(error) = self
                    .library_feedback_data
                    .library_stats
                    .record_completion(&self.song_source, at_unix)
                {
                    self.message = format!("Erreur sauvegarde bibliothèque : {error}");
                }
            }
            self.pause();
        }
        true
    }
}

pub(crate) struct TransportClock {
    pub(crate) seconds: f64,
    pub(crate) speed: f64,
    pub(crate) speed_repeat: Option<SpeedRepeat>,
    pub(crate) speed_paused_playback: bool,
    pub(crate) previous: Instant,
}

impl TransportClock {
    pub(super) fn new() -> Self {
        Self {
            seconds: 0.,
            speed: 1.,
            speed_repeat: None,
            speed_paused_playback: false,
            previous: Instant::now(),
        }
    }
}

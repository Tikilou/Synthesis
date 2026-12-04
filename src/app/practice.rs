// SPDX-License-Identifier: AGPL-3.0-only
//! Rhythm, melody and recital practice transitions.

use super::DeferredScoreNavigation;
use super::PendingResult;
use super::PendingScore;
use super::RecitalPreferences;
use super::Screen;
use super::State;
use crate::audio;
use crate::duration;
use crate::hand_history;
use crate::history;
use crate::latency;
use crate::learning;
use crate::parts;
use crate::persistence;
use crate::praise;
use crate::rhythm;
use crate::rhythm_history;
use crate::song_setup;
use std::time::Duration;
use std::time::Instant;

impl State {
    pub(crate) fn finish_accompaniment(&mut self) {
        if self.accompaniment_until.take().is_some()
            && let Some(s) = &self.audio_state.synth
        {
            s.finish_accompaniment();
        }
    }
    pub(crate) fn adjust_latency(&mut self, delta: i32) {
        let profile = self.profile().to_owned();
        self.message = match self.latency.adjust(&profile, delta) {
            Ok(offset) => format!("Compensation des attaques : {offset:+} ms (F8/F9)"),
            Err(err) => format!("Impossible d’enregistrer la compensation : {err}"),
        };
    }
    pub(crate) fn rhythm_position(&self, raw: f64) -> f64 {
        latency::corrected_position(
            raw,
            self.transport_clock.speed,
            self.latency.get(self.profile()),
        )
    }
    pub(crate) fn restart_rhythm_passage(&mut self, reason: &str) {
        if self.practice_session.recital_active
            || !self.loop_state.loop_playback
            || self.practice_session.rhythm.is_none()
        {
            return;
        }
        if let Some(practice) = &mut self.practice_session.rhythm {
            practice.restart();
            self.sheet_user_notes.clear();
        }
        self.loop_state.loop_mistakes.reset();
        self.rhythm_countdown = Some(
            Instant::now() + Duration::from_secs(u64::from(self.loop_state.loop_settings.delay)),
        );
        self.playing = false;
        self.note_caption.reset_auto();
        self.paused_sheet_auto.clear();
        self.caption_visual.get_mut().clear();
        self.transport_clock.seconds = self.rhythm_from;
        if let Some(audio) = &self.audio_state.synth {
            audio.rhythm_stop();
            audio.seek(self.rhythm_from);
        }
        if let Some(timeline) = &mut self.timeline {
            let _ = timeline.seek(self.rhythm_from);
        }
        self.message = format!(
            "{reason} - reprise à {:.2} s après {} s",
            self.rhythm_from, self.loop_state.loop_settings.delay
        );
    }
    pub(crate) fn stop_rhythm(&mut self, completed: bool) -> bool {
        self.rhythm_countdown = None;
        self.loop_state.loop_mistakes.reset();
        let Some(mut practice) = self.practice_session.rhythm.take() else {
            return self.retry_rhythm_score();
        };
        self.sheet_user_notes.clear();
        if let Some(audio) = &self.audio_state.synth {
            audio.rhythm_stop();
        }
        self.playing = false;
        let missed_before = practice.stats().missed;
        if completed {
            practice.finish();
        } else {
            let effective = self.rhythm_position(self.transport_clock.seconds);
            practice.advance(if practice.native_active() {
                self.transport_clock.seconds
            } else {
                effective
            });
        }
        if let Some((stats, level)) = practice.native_feedback() {
            self.practice_session.praise.sync_native_timed(stats, level);
        } else if practice.stats().missed > missed_before {
            self.practice_session.praise.miss();
        }
        let timestamp = history::now_unix();
        let native = if completed
            && self.transport_clock.seconds >= self.play_span.end()
            && self.rhythm_to == self.play_span.end()
            && self.native_transport_span_verified()
        {
            practice.native_final_record(self.profile(), timestamp)
        } else {
            None
        };
        let was_recital = self.practice_session.recital_active;
        if was_recital {
            self.restore_recital_preferences();
        }
        let track = self
            .practice_session
            .lesson
            .as_ref()
            .map_or(0, |l| l.track());
        if matches!(
            self.song_setup_mode,
            crate::song_setup::Mode::Rhythm | crate::song_setup::Mode::Recital
        ) {
            self.practice_session.lesson = None;
            self.practice_session.melody_paused = false;
        } else {
            self.practice_session.melody_paused = self.practice_session.lesson.is_some();
        }
        if !practice.stats().evaluated() {
            self.message =
                "Exercice interrompu avant toute évaluation - aucun résultat enregistré".into();
            return self.retry_rhythm_score();
        }
        let result = rhythm_history::Entry {
            profile: self.profile().to_owned(),
            song: self.song_source.clone(),
            track,
            stats: practice.stats(),
            completed,
            timestamp,
        };
        let score = if !was_recital && self.practice_hand == parts::Hand::Both {
            PendingScore::Rhythm(result)
        } else {
            let hits = result.stats.hits();
            PendingScore::Hand(hand_history::Entry {
                profile: result.profile,
                song: result.song,
                track: result.track,
                hand: self.practice_hand,
                mode: if was_recital {
                    hand_history::Mode::Recital
                } else {
                    hand_history::Mode::Rhythm
                },
                good: hits,
                errors: result.stats.wrong.saturating_add(result.stats.missed),
                total: result.stats.total(),
                completed: result.completed,
                at_unix: result.timestamp,
                holds: None,
            })
        };
        // The exact result (including profile, song, hand and timestamp)
        // survives a failed append. No new practice starts until it is saved.
        let mut pending = PendingResult::new(score);
        if let Some((key, record)) = native {
            let (target, line) = match &pending.score {
                PendingScore::Rhythm(e) => {
                    (persistence::score_transaction::Legacy::Rhythm, e.line())
                }
                PendingScore::Hand(e) => (persistence::score_transaction::Legacy::Hand, e.encode()),
                PendingScore::Melody(_) => unreachable!("timed score"),
            };
            match persistence::score_transaction::Publication::new(target, line, key, record) {
                Ok(publication) => pending.native = Some(publication.into()),
                Err(error) => {
                    eprintln!("Score natif temporel non publiable : {error} ; conservation du TSV")
                }
            }
        }
        self.practice_session.pending_rhythm_score = Some(pending);
        self.retry_rhythm_score()
    }

    pub(crate) fn retry_rhythm_score(&mut self) -> bool {
        let Some(pending) = self.practice_session.pending_rhythm_score.as_mut() else {
            return true;
        };
        let recital = matches!(&pending.score, PendingScore::Hand(entry) if entry.mode == hand_history::Mode::Recital);
        let native = pending.native.is_some();
        match pending.save(
            &mut self.profile_data.history,
            &mut self.practice_session.rhythm_history,
            &mut self.hand_history,
        ) {
            Ok(()) => {
                self.practice_session.pending_rhythm_score = None;
                self.message = match (recital, native) {
                    (true, true) => "Récital enregistré - score natif publié",
                    (false, true) => "Exercice rythmique enregistré - score natif publié",
                    (true, false) => "Récital enregistré",
                    (false, false) => "Exercice rythmique enregistré",
                }
                .into();
                true
            }
            Err(err) => {
                self.message = if pending.running() {
                    err
                } else {
                    format!("Erreur d'enregistrement du rythme : {err} - Ctrl+F7 pour réessayer")
                };
                false
            }
        }
    }
    /// Restore every practice setting temporarily overridden by recital mode,
    /// including on a cancelled countdown or a failed start. The audio
    /// worker receives these requests *after* RhythmStop on the same queue.
    pub(crate) fn restore_recital_preferences(&mut self) {
        self.practice_session.recital_active = false;
        let Some(previous) = self.practice_session.recital_preferences.take() else {
            return;
        };
        self.transport_clock.speed = previous.speed;
        self.loop_state.loop_playback = previous.loop_playback;
        self.loop_overlay = previous.loop_overlay;
        self.accompaniment = previous.accompaniment;
        if let Some(audio) = &self.audio_state.synth {
            audio.speed(self.transport_clock.speed);
            audio.loop_playback(self.loop_state.loop_playback);
            audio.loop_delay(self.loop_state.loop_settings.delay);
            audio.loop_region(if self.loop_state.loop_playback {
                self.song
                    .as_ref()
                    .and_then(|song| self.loop_state.loop_controls.region(song.duration))
            } else {
                None
            });
        }
    }
    pub(crate) fn start_recital(&mut self) {
        if !self.retry_lesson_score() || !self.retry_rhythm_score() {
            return;
        }
        if self.screen != Screen::Play || self.free_session.free_play || self.song.is_none() {
            self.message = "Chargez un morceau avant de lancer un récital".into();
            return;
        }
        if self.practice_session.rhythm.is_some() {
            self.message = "Arrêtez d'abord l'exercice en cours (Ctrl+F7)".into();
            return;
        }
        if self.practice_session.lesson.is_none() {
            self.toggle_learning();
        }
        let Some(lesson) = &self.practice_session.lesson else {
            return;
        };
        if self.hold_mode || lesson.good() + lesson.errors() > 0 {
            self.message = "Récital : commencez un exercice neuf, sans contrôle des tenues".into();
            return;
        }
        self.finish_accompaniment();
        self.pause();
        self.seek(0.);
        self.practice_session.recital_preferences = Some(RecitalPreferences {
            speed: self.transport_clock.speed,
            loop_playback: self.loop_state.loop_playback,
            loop_overlay: self.loop_overlay,
            accompaniment: self.accompaniment,
        });
        self.transport_clock.speed = 1.;
        self.loop_state.loop_playback = false;
        self.loop_overlay = false;
        self.part_editor.parts_overlay = false;
        if let Some(s) = &self.audio_state.synth {
            s.speed(1.);
            s.loop_playback(false);
            s.loop_region(None);
        }
        self.practice_session.recital_active = true;
        self.toggle_rhythm();
        if self.practice_session.rhythm.is_some() {
            self.message =
                "Récital : 100 % du tempo, un essai sans pause ni recherche (Ctrl+F7 : arrêter)"
                    .into();
        } else {
            self.restore_recital_preferences();
        }
    }
    pub(crate) fn toggle_rhythm(&mut self) {
        if self.transport_clock.speed == 0. && self.practice_session.rhythm.is_none() {
            self.message = "Choisissez une vitesse positive avant l’exercice rythmique".into();
            return;
        }
        if !self.retry_lesson_score() {
            return;
        }
        if self.practice_session.rhythm.is_some()
            || self.practice_session.pending_rhythm_score.is_some()
        {
            self.stop_rhythm(false);
            return;
        }
        let (Some(song), Some(lesson)) = (&self.song, &self.practice_session.lesson) else {
            return;
        };
        if self.hold_mode || lesson.good() + lesson.errors() > 0 {
            self.message =
                "Ctrl+F7 : commencez un exercice neuf, sans le contrôle Ctrl+F5 des tenues"
                    .to_string();
            return;
        }
        let track = lesson.track();
        let region = if self.loop_state.loop_playback && !self.practice_session.recital_active {
            self.loop_state.loop_controls.region(song.duration)
        } else {
            None
        };
        let (from, mut to) = region.unwrap_or((0., song.duration));
        let mut practice = rhythm::RhythmPractice::new_in_range_filtered(
            song,
            track,
            self.transport_clock.speed,
            region,
            |note| {
                self.parts.as_ref().is_none_or(|parts| {
                    parts
                        .note_role(note)
                        .is_some_and(|role| role.playable(self.practice_hand))
                })
            },
        );
        if !self.loop_state.loop_playback
            && region.is_none()
            && let (Some(times), Some(ids)) = (
                &self.native_source_times,
                self.explicit_native_selection(track),
            )
            && practice.enable_native_timed(times, &ids, self.practice_session.recital_active)
            && self.native_transport_span_verified()
        {
            to = self.play_span.end();
        }
        // A decoded song can use the same timed engine without claiming
        // exact source identity. Repeated loops retain their cumulative
        // exercise semantics, which use a separate reset contract.
        if region.is_none() && !self.loop_state.loop_playback && !practice.native_active() {
            practice.enable_decoded_timed(
                self.play_span.first_note,
                self.practice_session.recital_active,
            );
        }
        if practice.expected_count() == 0 {
            self.message = format!(
                "Aucune note pour la main {} sur cette piste : modifiez les attributions (P)",
                self.practice_hand.name()
            );
            return;
        }
        self.finish_accompaniment();
        self.pause();
        self.accompaniment = false;
        self.rhythm_from = from;
        self.rhythm_to = to;
        self.loop_state.loop_mistakes.reset();
        self.transport_clock.seconds = from;
        self.note_caption.reset_auto();
        self.paused_sheet_auto.clear();
        self.caption_visual.get_mut().clear();
        if let Some(line) = &mut self.timeline {
            let _ = line.seek(from);
        }
        if let Some(audio) = &self.audio_state.synth {
            audio.seek(from);
        }
        self.sheet_user_notes.clear();
        self.practice_session.rhythm = Some(practice);
        self.practice_session.praise.reset();
        self.rhythm_countdown = Some(Instant::now() + Duration::from_secs(3));
        self.message = "Départ dans 3 secondes : jouez en rythme".to_string();
    }

    pub(crate) fn learning_position(&mut self, at: f64) {
        let from = self.transport_clock.seconds;
        if self.accompaniment
            && at > from + 0.05
            && let (Some(s), Some(lesson)) =
                (&self.audio_state.synth, &self.practice_session.lesson)
        {
            if let (Some(parts), Some(song)) = (&self.parts, &self.song) {
                s.accompany_with_projection(
                    lesson.track(),
                    from,
                    at,
                    self.project_audio(parts.backing_projection_shared(
                        song,
                        lesson.track(),
                        self.practice_hand,
                    )),
                );
            } else {
                s.accompany(lesson.track(), from, at);
            }
            self.accompaniment_until = Some(at);
            self.message = "Accompagnement des autres pistes en cours".to_string();
            return;
        }
        self.transport_clock.seconds = at;
        if let Some(timeline) = &mut self.timeline {
            let _ = timeline.seek(at);
        }
        if (!self.hold_mode || self.holds.pending() == 0)
            && let Some(s) = &self.audio_state.synth
        {
            s.seek(at);
        }
        self.transport_clock.previous = Instant::now();
    }
    pub(crate) fn toggle_learning(&mut self) {
        self.toggle_learning_scope(false);
    }
    pub(crate) fn toggle_learning_scope(&mut self, all_tracks: bool) {
        self.loop_state.loop_mistakes.reset();
        self.loop_state.loop_retry_until = None;
        self.finish_accompaniment();
        if self.practice_session.lesson.is_some() {
            if !self.save_lesson_result() {
                self.practice_session.deferred_score_navigation =
                    Some(DeferredScoreNavigation::EndLesson);
                return;
            }
            self.practice_session.deferred_score_navigation = None;
            self.practice_session.lesson = None;
            self.practice_session.melody_paused = false;
            self.seek(self.transport_clock.seconds);
            self.message = "Entraînement désactivé".to_string();
            return;
        }
        let Some(song) = &self.song else {
            return;
        };
        let Some(mut lesson) = learning::Lesson::from_song_filtered(song, |note| {
            self.parts.as_ref().is_none_or(|parts| {
                parts
                    .note_role(note)
                    .is_some_and(|role| role.playable(self.practice_hand))
            })
        }) else {
            self.message = "Ce morceau ne contient aucune piste mélodique".to_string();
            return;
        };
        // A hand selection is a musical scope, not a requirement for
        // source-identical score publication. Transcribed and ordinary
        // MIDI tracks must participate even when the latter is unavailable.
        if all_tracks {
            lesson.combine_tracks(song, |note| {
                self.parts.as_ref().is_none_or(|parts| {
                    parts
                        .note_role(note)
                        .is_some_and(|role| role.playable(self.practice_hand))
                })
            });
        }
        let selection = self.explicit_native_selection(lesson.track());
        let exact = selection.is_some();
        lesson.set_native_selection(selection);
        if self.concurrent_chords && !self.hold_mode {
            lesson.enable_concurrent_with_source(self.native_source_times.clone());
        } else if !self.hold_mode && !self.loop_state.loop_playback {
            if exact && let Some(times) = &self.native_source_times {
                if !lesson.enable_native_sequential(times.clone()) && !lesson.native_active() {
                    lesson.enable_decoded_sequential();
                }
            } else {
                lesson.enable_decoded_sequential();
            }
        }
        self.pause();
        lesson.set_play_span(self.play_span);
        lesson.seek(self.transport_clock.seconds);
        let at = lesson.current_wait_position().unwrap_or(0.);
        self.practice_session.lesson = Some(lesson);
        self.practice_session.melody_paused = false;
        self.practice_session.praise.reset();
        self.lesson_saved = false;
        self.holds.reset();
        self.seek(at);
        self.message = format!(
            "Apprentissage : {} (F2 portée, Ctrl+F2 piste, P affectations, Ctrl+F1 main)",
            self.practice_hand.name()
        );
    }
    pub(crate) fn next_lesson_track(&mut self) {
        self.loop_state.loop_mistakes.reset();
        self.loop_state.loop_retry_until = None;
        self.finish_accompaniment();
        if self.practice_session.lesson.is_none() {
            return;
        }
        if !self.save_lesson_result() {
            self.practice_session.deferred_score_navigation =
                Some(DeferredScoreNavigation::NextTrack);
            return;
        }
        self.practice_session.deferred_score_navigation = None;
        self.lesson_saved = false;
        self.holds.reset();
        if let (Some(lesson), Some(song)) = (&mut self.practice_session.lesson, &self.song) {
            lesson.next_track_filtered(song, |note| {
                self.parts.as_ref().is_none_or(|parts| {
                    parts
                        .note_role(note)
                        .is_some_and(|role| role.playable(self.practice_hand))
                })
            });
        }
        let selection = self
            .practice_session
            .lesson
            .as_ref()
            .and_then(|lesson| self.explicit_native_selection(lesson.track()));
        if let (Some(lesson), Some(song)) = (&mut self.practice_session.lesson, &self.song) {
            if self.concurrent_chords && !self.hold_mode {
                lesson.set_native_selection(selection);
                lesson.enable_concurrent_with_source(self.native_source_times.clone());
            } else if !self.hold_mode && !self.loop_state.loop_playback {
                let exact = selection.is_some();
                lesson.set_native_selection(selection);
                if exact && let Some(times) = &self.native_source_times {
                    if !lesson.enable_native_sequential(times.clone()) && !lesson.native_active() {
                        lesson.enable_decoded_sequential();
                    }
                } else {
                    lesson.enable_decoded_sequential();
                }
            } else {
                lesson.disable_native_sequential(song, |note| {
                    self.parts.as_ref().is_none_or(|parts| {
                        parts
                            .note_role(note)
                            .is_some_and(|role| role.playable(self.practice_hand))
                    })
                });
            }
            lesson.set_play_span(self.play_span);
            let at = lesson.current_wait_position().unwrap_or(0.);
            self.practice_session.praise.reset();
            self.seek(at);
        }
    }
    pub(crate) fn toggle_hold_mode(&mut self) {
        if self.practice_session.rhythm.is_some() {
            self.message = "Ctrl+F5 indisponible pendant l'exercice rythmique".into();
            return;
        }
        let Some(lesson) = &self.practice_session.lesson else {
            return;
        };
        if self.concurrent_chords {
            self.message = "Désactivez les accords simultanés avant le contrôle des durées".into();
            return;
        }
        if lesson.started() || self.holds.pending() > 0 {
            self.message =
                "Ctrl+F5 : choisissez le mode de tenue avant de commencer l'exercice".into();
            return;
        }
        self.hold_mode = !self.hold_mode;
        let track = self
            .practice_session
            .lesson
            .as_ref()
            .map(learning::Lesson::track);
        let selection = track.and_then(|track| self.explicit_native_selection(track));
        if let (Some(lesson), Some(song)) = (&mut self.practice_session.lesson, &self.song) {
            if self.hold_mode {
                lesson.disable_native_sequential(song, |note| {
                    self.parts.as_ref().is_none_or(|parts| {
                        parts
                            .note_role(note)
                            .is_some_and(|role| role.playable(self.practice_hand))
                    })
                });
            } else if !self.loop_state.loop_playback {
                let exact = selection.is_some();
                lesson.set_native_selection(selection);
                if exact && let Some(times) = &self.native_source_times {
                    if !lesson.enable_native_sequential(times.clone()) && !lesson.native_active() {
                        lesson.enable_decoded_sequential();
                    }
                } else {
                    lesson.enable_decoded_sequential();
                }
            }
            lesson.set_play_span(self.play_span);
            lesson.seek(self.transport_clock.seconds);
        }
        if let Some(at) = self
            .practice_session
            .lesson
            .as_ref()
            .and_then(learning::Lesson::current_wait_position)
        {
            self.seek(at);
        }
        self.holds.reset();
        self.message = if self.hold_mode {
            "Tenue activée : relâchez les touches à la durée indiquée".into()
        } else {
            "Contrôle des tenues désactivé".into()
        };
    }
    /// Diagnostic score only; the legacy history formats remain untouched.
    pub(crate) fn weighted_score(&self) -> f64 {
        if let Some(practice) = &self.practice_session.rhythm {
            let at = self
                .audio_state
                .synth
                .as_ref()
                .map_or(self.transport_clock.seconds, audio::AudioService::position);
            let corrected = self.rhythm_position(at);
            practice.native_live_score(corrected).unwrap_or_else(|| {
                self.practice_session
                    .praise
                    .live_score(practice.provisional_credits(corrected))
            })
        } else if let Some(score) = self
            .practice_session
            .lesson
            .as_ref()
            .and_then(|l| l.live_score(self.transport_clock.seconds))
        {
            score
        } else {
            self.practice_session.praise.live_score(std::iter::empty())
        }
    }
    pub(crate) fn sync_native_feedback(&mut self) {
        if self.practice_session.rhythm.is_none()
            && let Some(stats) = self
                .practice_session
                .lesson
                .as_ref()
                .and_then(learning::Lesson::native_stats)
        {
            self.practice_session.praise.sync_native(stats);
        }
    }
    pub(crate) fn learning_release(&mut self, pitch: u8) {
        self.learning_release_aged(pitch, 0.);
    }
    pub(crate) fn learning_release_aged(&mut self, pitch: u8, input_age: f64) {
        self.learning_release_at(pitch, input_age, None);
    }
    pub(crate) fn learning_release_at(
        &mut self,
        pitch: u8,
        input_age: f64,
        desktop_ms: Option<u32>,
    ) {
        let input_at = duration::input_instant(Instant::now(), input_age);
        self.sheet_user_notes.release(pitch);
        if self.practice_session.rhythm.is_some() {
            let at = self
                .audio_state
                .synth
                .as_ref()
                .map_or(self.transport_clock.seconds, audio::AudioService::position);
            let corrected = self.rhythm_position(at);
            if let Some(practice) = &mut self.practice_session.rhythm {
                let credit = practice.note_off(pitch, corrected);
                if let Some((stats, level)) = practice.native_feedback() {
                    self.practice_session.praise.sync_native_timed(stats, level);
                } else {
                    self.practice_session.praise.credit_duration(credit);
                }
            }
            return;
        }
        let mut wrong = 0;
        if let Some(lesson) = &mut self.practice_session.lesson {
            let at = lesson
                .native_clock()
                .unwrap_or(self.transport_clock.seconds);
            let before = lesson.native_stats().map_or(0, |s| s.wrong);
            lesson.note_off_at(pitch, at);
            wrong = lesson
                .native_stats()
                .map_or(0, |s| s.wrong.saturating_sub(before));
        }
        self.sync_native_feedback();
        if wrong > 0
            && self.loop_state.loop_mistakes.add(
                self.loop_state.loop_settings,
                self.loop_state.loop_playback,
                wrong,
            )
        {
            self.restart_training_loop();
        }
        if !self.hold_mode || self.practice_session.lesson.is_none() {
            return;
        }
        match self.holds.finish_at(pitch, input_at, desktop_ms) {
            duration::HoldResult::Correct => self.message = "Durée de la note validée".into(),
            duration::HoldResult::TooShort => self.message = "Note relâchée trop tôt".into(),
            duration::HoldResult::TooLong => self.message = "Note maintenue trop longtemps".into(),
            duration::HoldResult::NotTracked => {}
        }
        if self.holds.pending() == 0 {
            if let Some(s) = &self.audio_state.synth {
                s.seek(self.transport_clock.seconds);
            }
            if self
                .practice_session
                .lesson
                .as_ref()
                .is_some_and(|l| l.completed())
                && self.save_lesson_result()
                && self.lesson_saved
            {
                self.message = "Exercice terminé - durées enregistrées".into();
            }
        }
    }
    pub(crate) fn restart_training_loop(&mut self) {
        let region = self.song.as_ref().map(|song| {
            self.loop_state
                .loop_controls
                .region(song.duration)
                .unwrap_or((0., song.duration))
        });
        let Some((from, to)) = region else {
            return;
        };
        if self.lesson_saved
            && self
                .practice_session
                .lesson
                .as_ref()
                .is_some_and(learning::Lesson::native_active)
        {
            if let Some(l) = &mut self.practice_session.lesson {
                l.restart_native_result();
            }
            self.lesson_saved = false;
            self.practice_session.praise.reset();
        }
        let at = self
            .practice_session
            .lesson
            .as_mut()
            .and_then(|lesson| lesson.seek_in_range(from, to));
        let Some(at) = at else {
            self.message = "Aucune note attendue dans cette boucle : ajustez ses bornes".into();
            return;
        };
        // Keep already evaluated tenues across repeated passages, and record
        // any interrupted hold as a distinct duration error.
        self.holds.cancel_pending();
        self.sheet_user_notes.clear();
        self.finish_accompaniment();
        if self
            .practice_session
            .lesson
            .as_ref()
            .is_some_and(learning::Lesson::native_active)
        {
            self.transport_clock.seconds = at;
            if let Some(t) = &mut self.timeline {
                let _ = t.seek(at);
            }
            if let Some(s) = &self.audio_state.synth {
                s.seek(at);
            }
            self.transport_clock.previous = Instant::now();
        } else {
            self.learning_position(at);
        }
        self.sync_native_feedback();
        if self.loop_state.loop_settings.delay > 0 {
            self.loop_state.loop_retry_until = Some(
                Instant::now()
                    + Duration::from_secs(u64::from(self.loop_state.loop_settings.delay)),
            );
        }
        self.message = format!("Limite d'erreurs atteinte : reprise de la boucle à {at:.2} s");
    }
    pub(crate) fn learning_hit(&mut self, pitch: u8, input_age: f64) {
        self.learning_hit_at(pitch, input_age, None);
    }
    pub(crate) fn learning_hit_at(&mut self, pitch: u8, input_age: f64, desktop_ms: Option<u32>) {
        if self.transport_clock.speed == 0.
            || (self.practice_session.rhythm.is_none() && self.practice_session.melody_paused)
        {
            return;
        }
        let input_at = duration::input_instant(Instant::now(), input_age);
        // A frozen, unsaved result cannot be amended by later keystrokes.
        // Retry through the existing stop/transition controls first.
        if self.practice_session.pending_lesson_score.is_some()
            || self.practice_session.pending_rhythm_score.is_some()
        {
            return;
        }
        if self
            .loop_state
            .loop_retry_until
            .is_some_and(|at| Instant::now() < at)
        {
            self.message = "Préparation avant répétition : attendez le délai de boucle".into();
            return;
        }
        if self.loop_state.loop_retry_until.is_some() {
            self.loop_state.loop_retry_until = None;
        }
        if self.practice_session.rhythm.is_some() {
            if self.rhythm_countdown.is_some() {
                return;
            }
            let at = self
                .audio_state
                .synth
                .as_ref()
                .map_or(self.transport_clock.seconds, audio::AudioService::position);
            let corrected =
                self.rhythm_position(at - input_age.clamp(0., 0.25) * self.transport_clock.speed);
            if let Some(exercise) = &mut self.practice_session.rhythm {
                let missed = exercise.stats().missed;
                let previous_hits = exercise.stats().hits();
                let grade = exercise.note_on(pitch, corrected);
                let hits = exercise.stats().hits().saturating_sub(previous_hits);
                let base = (self.transport_clock.speed * 100.).round() as u32;
                self.sheet_user_notes
                    .press(pitch, exercise.last_source_order());
                let newly_missed = exercise.stats().missed.saturating_sub(missed);
                if let Some((stats, level)) = exercise.native_feedback() {
                    self.practice_session.praise.sync_native_timed(stats, level);
                } else {
                    if newly_missed > 0 {
                        self.practice_session.praise.miss();
                    }
                    match (grade, exercise.last_offset()) {
                        (rhythm::Grade::Wrong, _) => self.practice_session.praise.wrong(),
                        (_, None) => self.practice_session.praise.miss(),
                        (_, Some(offset)) => {
                            for _ in 0..hits {
                                self.practice_session.praise.timed_hit(offset, base);
                            }
                        }
                    }
                }
                let added = newly_missed + u32::from(grade == rhythm::Grade::Wrong);
                self.message = match grade {
                    rhythm::Grade::OnTime => "Rythme : attaque juste".to_string(),
                    rhythm::Grade::Early => "Rythme : note anticipée".to_string(),
                    rhythm::Grade::Late => "Rythme : note retardée".to_string(),
                    rhythm::Grade::Wrong => "Rythme : note incorrecte ou hors fenêtre".to_string(),
                    rhythm::Grade::Ignored => self.message.clone(),
                };
                if self.loop_state.loop_mistakes.add(
                    self.loop_state.loop_settings,
                    self.loop_state.loop_playback && !self.practice_session.recital_active,
                    added,
                ) {
                    self.restart_rhythm_passage("Seuil d'erreurs rythmiques atteint");
                }
            }
            return;
        }
        if self.accompaniment_until.is_some()
            && !self
                .practice_session
                .lesson
                .as_ref()
                .is_some_and(learning::Lesson::native_active)
        {
            self.message = "Attendez la fin de l'accompagnement".to_string();
            return;
        }
        let expected_duration = if self.hold_mode {
            match (&self.practice_session.lesson, &self.song) {
                (Some(lesson), Some(song)) => lesson.current_step().and_then(|step| {
                    if let Some(&(start, end)) = lesson
                        .current_source_order(pitch)
                        .and_then(|id| self.native_source_times.as_ref()?.get(&id))
                    {
                        return duration::DurationAssessment::reference_integer_duration(
                            start,
                            end,
                            self.transport_clock.speed,
                        );
                    }
                    duration::DurationAssessment::reference_duration_sorted_filtered(
                        song,
                        lesson.track(),
                        step.at,
                        pitch,
                        self.transport_clock.speed,
                        |note| {
                            self.parts.as_ref().is_none_or(|parts| {
                                parts
                                    .note_role(note)
                                    .is_some_and(|role| role.playable(self.practice_hand))
                            })
                        },
                    )
                }),
                _ => None,
            }
        } else {
            None
        };
        let Some(lesson) = &mut self.practice_session.lesson else {
            return;
        };
        let source = lesson.current_source_order(pitch);
        let old_good = lesson.good();
        let result = lesson.note_on_at(
            pitch,
            (self.transport_clock.speed * 100.).round() as u32,
            !self.midi_batch_active,
        );
        let gained = lesson.good().saturating_sub(old_good);
        if !matches!(result, learning::Hit::Already) {
            self.sheet_user_notes.press(
                pitch,
                if matches!(result, learning::Hit::Wrong) {
                    None
                } else {
                    source
                },
            );
        }
        self.apply_learning_result(
            result,
            gained,
            pitch,
            expected_duration,
            input_at,
            desktop_ms,
        );
    }
    pub(crate) fn finish_midi_batch(&mut self) {
        self.midi_batch_active = false;
        if self.practice_session.melody_paused
            || (self.accompaniment_until.is_some()
                && !self
                    .practice_session
                    .lesson
                    .as_ref()
                    .is_some_and(learning::Lesson::native_active))
            || self.practice_session.pending_lesson_score.is_some()
            || self.practice_session.rhythm.is_some()
            || self
                .loop_state
                .loop_retry_until
                .is_some_and(|t| Instant::now() < t)
        {
            return;
        }
        let Some(lesson) = &mut self.practice_session.lesson else {
            return;
        };
        let old = lesson.good();
        let result = lesson.resolve_concurrent();
        let gained = lesson.good().saturating_sub(old);
        if gained > 0 || matches!(result, learning::Hit::Next(_) | learning::Hit::Completed) {
            self.apply_learning_result(result, gained, 0, None, Instant::now(), None);
        }
    }
    pub(crate) fn apply_learning_result(
        &mut self,
        result: learning::Hit,
        gained: usize,
        pitch: u8,
        expected_duration: Option<Duration>,
        input_at: Instant,
        desktop_ms: Option<u32>,
    ) {
        if self
            .practice_session
            .lesson
            .as_ref()
            .is_some_and(learning::Lesson::native_active)
        {
            self.sync_native_feedback();
        } else {
            match result {
                learning::Hit::Wrong => self.practice_session.praise.wrong(),
                learning::Hit::Correct | learning::Hit::Next(_) | learning::Hit::Completed => {
                    for _ in 0..gained {
                        self.practice_session
                            .praise
                            .untimed_hit((self.transport_clock.speed * 100.).round() as u32);
                    }
                }
                learning::Hit::Already | learning::Hit::Pending => {}
            }
        }
        if matches!(
            result,
            learning::Hit::Correct | learning::Hit::Next(_) | learning::Hit::Completed
        ) && let Some(duration) = expected_duration
        {
            self.holds.start_at(pitch, duration, input_at, desktop_ms);
        }
        match result {
            learning::Hit::Wrong => {
                if self
                    .loop_state
                    .loop_mistakes
                    .wrong_note(self.loop_state.loop_settings, self.loop_state.loop_playback)
                {
                    self.restart_training_loop();
                } else {
                    self.message = format!("Note incorrecte : {}", learning::note_name(pitch));
                }
            }
            learning::Hit::Already => {}
            learning::Hit::Pending => {
                self.message = "Maintenez les touches jusqu’à l’accord complet".into();
            }
            learning::Hit::Correct => {
                self.message = "Note correcte - poursuivez l'accord".to_string()
            }
            learning::Hit::Next(at) => {
                let wait = self
                    .practice_session
                    .lesson
                    .as_ref()
                    .and_then(learning::Lesson::current_wait_position)
                    .unwrap_or(at);
                if self
                    .practice_session
                    .lesson
                    .as_ref()
                    .is_some_and(learning::Lesson::native_active)
                {
                    self.finish_accompaniment();
                    if self.accompaniment
                        && self.audio_state.synth.is_some()
                        && !self
                            .practice_session
                            .lesson
                            .as_ref()
                            .is_some_and(|l| l.strict_transport_blocked(self.strict_melody))
                        && wait > self.transport_clock.seconds + 0.05
                    {
                        self.learning_position(wait);
                    }
                    self.transport_clock.previous = Instant::now();
                } else {
                    self.learning_position(wait);
                }
                if self.accompaniment_until.is_none() {
                    self.message = "Accord validé - passage à la suite".to_string();
                }
            }
            learning::Hit::Completed => {
                if self
                    .practice_session
                    .lesson
                    .as_ref()
                    .is_some_and(learning::Lesson::native_active)
                {
                    self.finish_accompaniment();
                    if self.loop_state.loop_playback {
                        self.message = "Accord validé - fin du passage".into();
                        return;
                    }
                }
                if self.native_publication_scope() {
                    self.native_score_deferred = true;
                    self.message =
                        "Notes correctes - finalisation du score en fin de lecture".into();
                    return;
                }
                if self.hold_mode && self.holds.pending() > 0 {
                    self.message =
                        "Notes correctes - relâchez les touches pour valider les durées".into();
                } else if self.save_lesson_result() && self.lesson_saved {
                    self.message = "Exercice terminé - résultat enregistré".into();
                }
            }
        }
    }
}

pub(crate) struct PracticeSession {
    pub(crate) lesson: Option<learning::Lesson>,
    /// Manual pause is distinct from the automatic wait-for-notes gate.
    pub(crate) melody_paused: bool,
    pub(crate) rhythm: Option<rhythm::RhythmPractice>,
    /// Combo and praise level of the current pass (`praise.rs`).
    pub(crate) praise: praise::Feedback,
    /// Keyboard layer history of the setup instruction frame.
    pub(crate) simple_hands: std::cell::Cell<song_setup::SimpleHands>,
    pub(crate) recital_active: bool,
    pub(crate) recital_preferences: Option<RecitalPreferences>,
    pub(crate) rhythm_history: rhythm_history::History,
    pub(crate) pending_rhythm_score: Option<PendingResult>,
    pub(crate) pending_lesson_score: Option<PendingResult>,
    pub(crate) deferred_score_navigation: Option<DeferredScoreNavigation>,
}

impl PracticeSession {
    pub(super) fn new() -> Self {
        Self {
            lesson: None,
            melody_paused: false,
            rhythm: None,
            praise: praise::Feedback::default(),
            simple_hands: std::cell::Cell::new(song_setup::SimpleHands::default()),
            recital_active: false,
            recital_preferences: None,
            rhythm_history: rhythm_history::History::new(),
            pending_rhythm_score: None,
            pending_lesson_score: None,
            deferred_score_navigation: None,
        }
    }
}

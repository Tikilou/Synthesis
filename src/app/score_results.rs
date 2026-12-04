// SPDX-License-Identifier: AGPL-3.0-only
//! Lesson result persistence and pending score handling.

use super::HISTORY_EPOCH;
use super::Screen;
use super::State;
use crate::duration;
use crate::hand_history;
use crate::history;
use crate::midi;
use crate::parts;
use crate::persistence;
use crate::rhythm_history;
use std::time::Duration;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RecitalPreferences {
    pub(crate) speed: f64,
    pub(crate) loop_playback: bool,
    pub(crate) loop_overlay: bool,
    pub(crate) accompaniment: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum DeferredScoreNavigation {
    Leave(Screen),
    EndLesson,
    NextTrack,
}

pub(crate) enum PendingScore {
    Melody(history::ResultEntry),
    Rhythm(rhythm_history::Entry),
    Hand(hand_history::Entry),
}
pub(crate) struct PendingResult {
    pub(crate) score: PendingScore,
    pub(crate) native: Option<persistence::score_transaction::PublicationTask>,
    pub(crate) legacy: Option<persistence::score_transaction::LegacyPublicationTask>,
    pub(crate) native_retry_at: Option<Instant>,
}
impl PendingResult {
    pub(crate) fn new(score: PendingScore) -> Self {
        Self {
            score,
            native: None,
            legacy: None,
            native_retry_at: None,
        }
    }
    pub(crate) fn running(&self) -> bool {
        self.native.as_ref().is_some_and(|t| t.running())
            || self.legacy.as_ref().is_some_and(|t| t.running())
    }
    pub(crate) fn finished(&self) -> bool {
        self.native.as_ref().is_some_and(|t| t.finished())
            || self.legacy.as_ref().is_some_and(|t| t.finished())
    }
    pub(crate) fn save(
        &mut self,
        history: &mut history::History,
        rhythm: &mut rhythm_history::History,
        hand: &mut hand_history::History,
    ) -> Result<(), String> {
        use persistence::score_transaction::{Legacy, LegacyPublication};
        use std::task::Poll;
        let path = match &self.score {
            PendingScore::Melody(_) => history.path(),
            PendingScore::Hand(_) => hand.path(),
            PendingScore::Rhythm(_) => rhythm.path(),
        };
        self.native_retry_at = None;
        let native = self.native.is_some();
        let result = if let Some(task) = &mut self.native {
            task.poll(path.parent().expect("history parent"))
        } else {
            if self.legacy.is_none() {
                let (target, line) = match &self.score {
                    PendingScore::Melody(e) => (Legacy::Melody, e.encode()),
                    PendingScore::Rhythm(e) => (Legacy::Rhythm, e.line()),
                    PendingScore::Hand(e) => (Legacy::Hand, e.encode()),
                };
                self.legacy = Some(
                    LegacyPublication::new(target, line)
                        .map_err(|e| e.to_string())?
                        .into(),
                );
            }
            self.legacy
                .as_mut()
                .unwrap()
                .poll(path.parent().expect("history parent"))
        };
        match result {
            Poll::Pending => Err(if native {
                "Enregistrement du score natif en cours"
            } else {
                "Enregistrement du résultat en cours"
            }
            .into()),
            Poll::Ready(Ok(snapshot)) => {
                if let Some(snapshot) = snapshot {
                    history.merge_appended(snapshot.melody);
                    rhythm.merge_appended(snapshot.rhythm);
                    hand.merge_appended(snapshot.hand);
                }
                HISTORY_EPOCH.with(|epoch| epoch.set(epoch.get().wrapping_add(1)));
                Ok(())
            }
            Poll::Ready(Err(error)) => {
                self.native_retry_at = (error.kind() == std::io::ErrorKind::WouldBlock)
                    .then(|| Instant::now() + Duration::from_secs(1));
                let record = self.legacy.as_ref().and_then(|task| task.record());
                let detail = record.map_or_else(String::new, |path| {
                    format!(" ; journal de récupération : {}", path.display())
                });
                Err(format!(
                    "{error}{detail} ; résultat {}conservé, réessayez avant de fermer",
                    if native { "natif " } else { "" }
                ))
            }
        }
    }
}

impl State {
    /// A native key is valid only for the entire explicit hand selection,
    /// not an arbitrary subset chosen by the port's track cycling.
    pub(crate) fn native_publication_scope(&self) -> bool {
        let Some(lesson) = &self.practice_session.lesson else {
            return false;
        };
        if !lesson.native_active()
            || !lesson.native_source_clock_exact()
            || self.hold_mode
            || self.loop_state.loop_playback
            || self.practice_session.rhythm.is_some()
        {
            return false;
        }
        if !self.native_transport_span_verified() {
            return false;
        }
        let Some(selected) = self.explicit_native_selection(lesson.track()) else {
            return false;
        };
        let count = selected.len();
        lesson
            .native_stats()
            .is_some_and(|stats| stats.attempts as usize == count)
            && lesson.native_selection_matches(selected)
    }
    /// Require agreement between the native integer grid and the transport.
    pub(crate) fn native_transport_span_verified(&self) -> bool {
        self.native_source_times
            .as_ref()
            .and_then(|times| times.native_span_us())
            .is_some_and(|(first, last)| {
                first == (self.play_span.first_note * 1e6).round() as i64
                    && last == (self.play_span.last_bar * 1e6).round() as i64
            })
    }
    /// All and only notes assigned to the selected hand(s), with verified
    /// normalized track identities and an exact source clock.
    pub(crate) fn explicit_native_selection(&self, track: u16) -> Option<midi::NativeSelection> {
        let (song, parts) = (self.song.as_ref()?, self.parts.as_ref()?);
        let times = self.native_source_times.as_ref()?;
        let range = self.note_range();
        let mut selected = midi::NativeSelection::new();
        for note in &song.notes {
            // Reject ambiguous labels instead of guessing the original
            // normalized role of a drum or an unassigned/Both part.
            let role = match parts.note_role(note) {
                Some(
                    role @ (parts::Role::Left
                    | parts::Role::Right
                    | parts::Role::Background
                    | parts::Role::Discard),
                ) if note.channel != 9 => role,
                _ => return None,
            };
            if role.playable(self.practice_hand) {
                if (track != midi::ALL_TRACKS && note.track != track)
                    || !(range.0..=range.1).contains(&note.pitch)
                {
                    return None;
                }
                let Some((id, Some(_))) = note.source_order else {
                    return None;
                };
                // A prepared forced close is distinct from a raw release.
                // Keep the exact selected score guard on the native pair.
                times.prepared_release(id)?;
                let hand = match role {
                    parts::Role::Left => 1,
                    parts::Role::Right => 2,
                    _ => return None,
                };
                let track = times.prepared_track(note)?;
                if selected.insert(id, (track, hand)).is_some() {
                    return None;
                }
            }
        }
        (!selected.is_empty()).then_some(selected)
    }
    /// True when leaving the current lesson would not discard an unsaved score.
    pub(crate) fn save_lesson_result(&mut self) -> bool {
        if !self.stop_rhythm(false) {
            return false;
        }
        if self.practice_session.pending_lesson_score.is_some() {
            return self.retry_lesson_score();
        }
        if self.lesson_saved {
            return true;
        }
        let Some(lesson) = &self.practice_session.lesson else {
            return true;
        };
        let completed =
            duration::lesson_completed(lesson.completed(), self.hold_mode, self.holds.pending());
        if self.hold_mode {
            self.holds.cancel_pending();
        }
        if lesson.good() + lesson.errors() == 0 {
            return true;
        }
        let entry = history::ResultEntry {
            version: history::Version::V2,
            profile: self.profile().to_owned(),
            song: self.song_source.clone(),
            track: lesson.track(),
            good: lesson.good() as u32,
            errors: lesson.errors() as u32,
            steps_done: lesson.steps_done() as u32,
            steps_total: lesson.steps_total() as u32,
            completed,
            at_unix: history::now_unix(),
            hold_correct: if self.hold_mode {
                self.holds.correct()
            } else {
                0
            },
            hold_errors: if self.hold_mode {
                self.holds.errors()
            } else {
                0
            },
        };
        let score = if self.practice_hand == parts::Hand::Both {
            PendingScore::Melody(entry)
        } else {
            PendingScore::Hand(hand_history::Entry {
                profile: entry.profile,
                song: entry.song,
                track: entry.track,
                hand: self.practice_hand,
                mode: hand_history::Mode::Melody,
                good: entry.good,
                errors: entry.errors,
                total: entry.good.saturating_add(entry.errors),
                completed: entry.completed,
                at_unix: entry.at_unix,
                holds: (entry.hold_correct > 0 || entry.hold_errors > 0)
                    .then_some((entry.hold_correct, entry.hold_errors)),
            })
        };
        let native = if self.native_score_deferred && self.native_publication_scope() {
            let (target, line, profile, timestamp) = match &score {
                PendingScore::Melody(e) => (
                    persistence::score_transaction::Legacy::Melody,
                    e.encode(),
                    e.profile.as_str(),
                    e.at_unix,
                ),
                PendingScore::Hand(e) => (
                    persistence::score_transaction::Legacy::Hand,
                    e.encode(),
                    e.profile.as_str(),
                    e.at_unix,
                ),
                PendingScore::Rhythm(_) => unreachable!(),
            };
            lesson
                .native_final_record(profile, timestamp)
                .map(|(key, record)| {
                    persistence::score_transaction::Publication::new(target, line, key, record)
                })
                .transpose()
        } else {
            Ok(None)
        };
        let mut pending = PendingResult::new(score);
        match native {
            Ok(publication) => pending.native = publication.map(Into::into),
            Err(error) => {
                // No pair or queue has been created yet. Preserve the
                // valid legacy result instead of trapping the user forever.
                eprintln!("Score natif mélodique non publiable : {error} ; conservation du TSV");
            }
        }
        self.native_score_deferred = false;
        self.practice_session.pending_lesson_score = Some(pending);
        self.retry_lesson_score()
    }
    pub(crate) fn retry_lesson_score(&mut self) -> bool {
        let Some(pending) = self.practice_session.pending_lesson_score.as_mut() else {
            return true;
        };
        match pending.save(
            &mut self.profile_data.history,
            &mut self.practice_session.rhythm_history,
            &mut self.hand_history,
        ) {
            Ok(()) => {
                if pending.native.is_some()
                    && let Some(lesson) = &mut self.practice_session.lesson
                {
                    lesson.mark_native_persisted();
                }
                self.practice_session.pending_lesson_score = None;
                self.lesson_saved = true;
                true
            }
            Err(err) => {
                self.message = if pending.running() {
                    err
                } else {
                    format!("Erreur sauvegarde score : {err}")
                };
                false
            }
        }
    }
    pub(crate) fn poll_native_save(&mut self, now: Instant) -> bool {
        let due = |p: &PendingResult| p.finished() || p.native_retry_at.is_some_and(|at| now >= at);
        let mut changed = false;
        if self
            .practice_session
            .pending_lesson_score
            .as_ref()
            .is_some_and(due)
        {
            let p = self.practice_session.pending_lesson_score.as_ref().unwrap();
            let (completed, holds) = match &p.score {
                PendingScore::Melody(e) => (e.completed, e.hold_correct + e.hold_errors > 0),
                PendingScore::Hand(e) => (e.completed, e.holds.is_some()),
                PendingScore::Rhythm(e) => (e.completed, false),
            };
            let native = p.native.is_some();
            if self.retry_lesson_score() {
                self.message = if !completed {
                    "Exercice interrompu - résultat enregistré"
                } else if native {
                    "Exercice terminé - score natif enregistré"
                } else if holds {
                    "Exercice terminé - durées enregistrées"
                } else {
                    "Exercice terminé - résultat enregistré"
                }
                .into();
            }
            changed = true;
        }
        if self
            .practice_session
            .pending_rhythm_score
            .as_ref()
            .is_some_and(due)
        {
            self.retry_rhythm_score();
            changed = true;
        }
        if self.practice_session.pending_lesson_score.is_none()
            && self.practice_session.pending_rhythm_score.is_none()
            && let Some(action) = self.practice_session.deferred_score_navigation.take()
        {
            // Never replay an old navigation in another screen.
            if self.screen == Screen::Play {
                match action {
                    DeferredScoreNavigation::Leave(destination) => {
                        self.leave_play_screen(destination)
                    }
                    DeferredScoreNavigation::EndLesson
                        if self.practice_session.lesson.is_some() =>
                    {
                        self.toggle_learning()
                    }
                    DeferredScoreNavigation::NextTrack
                        if self.practice_session.lesson.is_some() =>
                    {
                        self.next_lesson_track()
                    }
                    _ => {}
                }
                changed = true;
            }
        }
        changed
    }
}

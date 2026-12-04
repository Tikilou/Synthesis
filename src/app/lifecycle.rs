// SPDX-License-Identifier: AGPL-3.0-only
//! Application lifecycle, profile changes and shared preference refresh.

use super::DeferredScoreNavigation;
use super::Screen;
use super::State;
use crate::clean_expression;
use crate::global_instrument;
use crate::history;
use crate::i18n;
use crate::keyboard_zoom;
use crate::melody_concurrent;
use crate::midi_input;
use crate::notation;
use crate::persistence;
use crate::profiles;
use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;
use std::time::Duration;
use std::time::Instant;

pub(crate) static MCP_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
thread_local! {
    pub(crate) static MIDI_WINDOW_OWNER: RefCell<midi_input::WindowOwner> = RefCell::new(midi_input::WindowOwner::default());
    pub(crate) static HISTORY_EPOCH: Cell<u64> = const { Cell::new(0) };
    pub(crate) static HISTORY_REFRESH: RefCell<HistoryRefresh> = RefCell::new(HistoryRefresh::default());
    pub(crate) static SHARED_PREFERENCE_EPOCH: Cell<u64> = const { Cell::new(0) };
}
pub(crate) fn notify_shared_preferences() {
    SHARED_PREFERENCE_EPOCH.with(|epoch| epoch.set(epoch.get().wrapping_add(1)));
}
pub(crate) type HistoryReadJob =
    std::thread::JoinHandle<std::io::Result<persistence::score_transaction::HistorySnapshot>>;
/// A single process-wide worker reads the three histories once per epoch.
/// Every window merges only the unseen append-only suffix. Failed reads
/// never acknowledge an epoch; retry with bounded backoff, even without
/// another publication or window opening.
#[derive(Default)]
pub(crate) struct HistoryRefresh {
    pub(crate) job: Option<(u64, HistoryReadJob)>,
    pub(crate) latest: Option<(u64, persistence::score_transaction::HistorySnapshot)>,
    pub(crate) retry_at: Option<Instant>,
    pub(crate) failures: u8,
}
impl HistoryRefresh {
    pub(crate) fn retry(&mut self, now: Instant, error: &str) {
        let delay = (1_u64 << self.failures.min(5)).min(30);
        self.failures = self.failures.saturating_add(1);
        self.retry_at = Some(now + Duration::from_secs(delay));
        eprintln!("Rafraîchissement des scores impossible, nouvel essai dans {delay} s : {error}");
    }
    pub(crate) fn poll(
        &mut self,
        state: &mut State,
        seen: &mut Option<u64>,
        epoch: u64,
        now: Instant,
    ) -> bool {
        if self.job.as_ref().is_some_and(|(_, job)| job.is_finished()) {
            let (requested, job) = self.job.take().unwrap();
            match job.join() {
                Ok(Ok(snapshot)) => {
                    self.latest = Some((requested, snapshot));
                    self.retry_at = None;
                    self.failures = 0;
                }
                Ok(Err(error)) => self.retry(now, &error.to_string()),
                Err(_) => self.retry(now, "worker interrompu"),
            }
        }
        let mut changed = false;
        if let Some((requested, snapshot)) = &self.latest
            && *seen != Some(*requested)
        {
            changed |= state
                .profile_data
                .history
                .merge_appended_slice(&snapshot.melody);
            changed |= state
                .practice_session
                .rhythm_history
                .merge_appended_slice(&snapshot.rhythm);
            changed |= state.hand_history.merge_appended_slice(&snapshot.hand);
            *seen = Some(*requested);
        }
        if self
            .latest
            .as_ref()
            .is_none_or(|(requested, _)| *requested != epoch)
            && self.job.is_none()
            && self.retry_at.is_none_or(|at| now >= at)
        {
            let dir = state
                .profile_data
                .history
                .path()
                .parent()
                .expect("history parent")
                .to_owned();
            match std::thread::Builder::new()
                .name("score-history-refresh".into())
                .spawn(move || persistence::score_transaction::read_histories(&dir))
            {
                Ok(job) => self.job = Some((epoch, job)),
                Err(error) => self.retry(now, &error.to_string()),
            }
        }
        changed
    }
}

impl State {
    pub(crate) fn profile(&self) -> &str {
        &self.profile_data.profile_store.names()[self.profile_data.profile_idx]
    }

    pub(crate) fn leave_play_screen(&mut self, destination: Screen) {
        if self.play_stop() {
            if self.free_session.free_play {
                self.free_session.free_play = false;
                if let Some(speed) = self.free_rhythm.free_play_previous_speed.take() {
                    self.transport_clock.speed = speed;
                    if let Some(audio) = &self.audio_state.synth {
                        audio.speed(speed.max(0.01));
                    }
                }
            }
            self.practice_session.deferred_score_navigation = None;
            self.practice_session.lesson = None;
            self.holds.reset();
            self.lesson_saved = false;
            self.screen = destination;
        } else if self.screen == Screen::Play {
            self.practice_session.deferred_score_navigation =
                Some(DeferredScoreNavigation::Leave(destination));
        }
    }
    /// Defer shared settings until no exercise, result or modal deletion
    /// can be reattributed to a different player by another window.
    pub(crate) fn can_refresh_shared_preferences(&self) -> bool {
        self.practice_session.lesson.is_none()
            && self.practice_session.rhythm.is_none()
            && !self.playing
            && !self.free_session.free_play
            && self.practice_session.pending_lesson_score.is_none()
            && self.practice_session.pending_rhythm_score.is_none()
            && self.screen != Screen::ProfileDeleteConfirm
    }
    pub(crate) fn refresh_shared_preferences(&mut self) -> bool {
        if !self.can_refresh_shared_preferences() {
            return false;
        }
        let locale = i18n::Locale::load();
        let language_changed = locale != self.visual_layout.theme.catalog.locale;
        if language_changed {
            self.visual_layout.theme.catalog = i18n::Catalog::load(locale);
        }
        let active = self.profile().to_owned();
        let selected = self
            .profile_data
            .profile_store
            .names()
            .get(self.profile_data.profile_selected)
            .cloned();
        let mut changed = self.profile_data.profile_store.refresh() || language_changed;
        let names = self.profile_data.profile_store.names();
        let next = self
            .profile_data
            .history
            .active_profile()
            .and_then(|name| names.iter().position(|p| p == &name))
            .or_else(|| names.iter().position(|p| p == &active))
            .unwrap_or(0);
        let selection = selected
            .and_then(|name| names.iter().position(|p| p == &name))
            .unwrap_or(next);
        changed |= next != self.profile_data.profile_idx
            || selection != self.profile_data.profile_selected;
        self.profile_data.profile_idx = next;
        self.profile_data.profile_selected = selection;
        self.profile_data.profile_page = self
            .profile_data
            .profile_page
            .min(names.len().saturating_sub(1) / 12);
        if let Some(v) =
            melody_concurrent::Preference::read_valid(&melody_concurrent::Preference::path())
        {
            changed |= v.0 != self.concurrent_chords;
            self.concurrent_chords = v.0;
        }
        if let Some(v) = melody_concurrent::StrictPreference::read_valid() {
            changed |= v.0 != self.strict_melody;
            self.strict_melody = v.0;
        }
        if let Some(v) = notation::UserNotesPreference::read_valid(
            &notation::UserNotesPreference::default_path(),
        ) {
            changed |= v.0 != self.show_user_notes;
            self.show_user_notes = v.0;
        }
        let clean =
            clean_expression::Preference::load(&clean_expression::Preference::global_path());
        if clean != self.audio_state.clean_expression_global {
            self.audio_state.clean_expression_global = clean;
            self.refresh_part_audio();
            changed = true;
        }
        let global = global_instrument::Settings::load(&global_instrument::Settings::path());
        if global != self.audio_state.global_instrument {
            self.audio_state.global_instrument = global;
            self.refresh_part_audio();
            changed = true;
        }
        changed |= self.refresh_visual_preferences_from(
            &notation::SizePreference::default_path(),
            &keyboard_zoom::Zoom::default_path(),
        );
        changed
    }
    pub(crate) fn refresh_visual_preferences_from(&mut self, size: &Path, zoom: &Path) -> bool {
        if !self.can_refresh_shared_preferences() {
            return false;
        }
        let mut changed = false;
        if let Some(v) = notation::SizePreference::read_valid(size) {
            changed |= self.staff_size_points != v.0;
            self.staff_size_points = v.0;
        }
        if let Some(v) = keyboard_zoom::Zoom::read_valid(zoom) {
            changed |= self.zoom != v;
            self.zoom = v;
        }
        changed
    }
    pub(crate) fn change_profile(&mut self) {
        self.finish_accompaniment();
        if self.practice_session.lesson.is_some() {
            if !self.save_lesson_result() {
                return;
            }
            self.practice_session.lesson = None;
            self.sheet_user_notes.clear();
        }
        let next =
            (self.profile_data.profile_idx + 1) % self.profile_data.profile_store.names().len();
        self.message = match self
            .profile_data
            .history
            .set_active_profile(&self.profile_data.profile_store.names()[next])
        {
            Ok(()) => {
                self.profile_data.profile_idx = next;
                notify_shared_preferences();
                format!("Profil actif : {}", self.profile())
            }
            Err(err) => format!("Impossible d'enregistrer le profil : {err}"),
        };
    }
    pub(crate) fn pause(&mut self) {
        self.library_data.preview_start_ack = None;
        self.stop_free_score_transport(true);
        if self.screen == Screen::Play && self.playing {
            let (_, heads, _, auto) = self.played_note_feedback();
            self.paused_sheet_auto = heads;
            self.note_caption.freeze_auto(
                &auto,
                self.transport_clock.seconds,
                self.transport_clock.speed,
            );
        } else if self.screen != Screen::Play {
            self.note_caption.reset_auto();
            self.paused_sheet_auto.clear();
        }
        self.playing = false;
        if let Some(s) = &self.audio_state.synth {
            s.pause();
            if self.screen == Screen::Library {
                s.speed(self.transport_clock.speed.max(0.01));
                s.metronome_settings(self.metronome);
            }
        }
    }
    pub(crate) fn play_stop(&mut self) -> bool {
        self.free_session.free_score.cancel_pending();
        self.cinema.get_mut().reset();
        self.transport_clock.speed_repeat = None;
        self.transport_clock.speed_paused_playback = false;
        self.loop_state.loop_mistakes.reset();
        self.loop_state.loop_retry_until = None;
        self.popup = None;
        if self.free_session.free_play {
            self.free_rhythm.free_beat_popup = false;
            self.free_rhythm.free_tracks_popup = false;
            self.free_rhythm.free_track_editor = None;
            self.free_rhythm.free_beat_style = None;
        }
        self.loop_overlay = false;
        self.finish_accompaniment();
        if self.practice_session.rhythm.is_none() {
            if let Some(l) = &mut self.practice_session.lesson
                && let Some(at) = l.native_clock()
            {
                l.all_off_at(at);
            }
            self.sync_native_feedback();
        }
        let saved = self.save_lesson_result();
        self.pause();
        self.pressed.clear();
        self.midi_pressed.clear();
        self.note_caption = Default::default();
        self.paused_sheet_auto.clear();
        self.caption_visual.get_mut().clear();
        if let Some(lesson) = &mut self.practice_session.lesson {
            lesson.clear_input();
        }
        self.sheet_user_notes.clear();
        self.mouse_pitch = None;
        if let Some(s) = &self.audio_state.synth {
            s.all_off();
            s.reset_channel_controls(
                self.audio_state.audio_preferences.reset_bank_select,
                self.audio_state.audio_preferences.reset_volume,
                self.audio_state.audio_preferences.reset_all_sound_off,
                self.audio_state.audio_preferences.reset_gm2,
                self.audio_state.audio_preferences.reset_full_master_volume,
            );
        }
        saved
    }
    /// Release the per-window workers even if a pending dialog or callback
    /// temporarily retains State after GTK closes the window.
    pub(crate) fn shutdown_window(&mut self) {
        self.cinema.get_mut().stop();
        self.cinema_media.get_mut().take();
        self.audio_state.soundfont_result.take();
        self.audio_state.audio_setting_acks.invalidate();
        self.audio_state.audio_loading = false;
        self.library_data.library_index_job.take();
        self.library_data.cancel_view();
        if let Some(cancel) = self.library_data.library_scan_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        self.library_data.library_scan_rx.take();
        if !self.play_stop() {
            eprintln!("Synthesis: {}", self.message);
        }
        self.midi_input_state.midi_worker.take();
        if let Some(audio) = &self.audio_state.synth {
            audio.reset_on_shutdown([
                self.audio_state.audio_preferences.reset_bank_select,
                self.audio_state.audio_preferences.reset_volume,
                self.audio_state.audio_preferences.reset_all_sound_off,
                self.audio_state.audio_preferences.reset_gm2,
                self.audio_state.audio_preferences.reset_full_master_volume,
            ]);
        }
        self.audio_state.synth.take();
    }
}

pub(crate) struct ProfileState {
    pub(crate) history: history::History,
    pub(crate) profile_idx: usize,
    pub(crate) profile_store: profiles::Store,
    pub(crate) profile_selected: usize,
    pub(crate) profile_page: usize,
    pub(crate) profile_return: Screen,
}

impl ProfileState {
    pub(super) fn new(
        history: history::History,
        profile_idx: usize,
        profile_store: profiles::Store,
    ) -> Self {
        Self {
            history,
            profile_idx,
            profile_store,
            profile_selected: profile_idx,
            profile_page: profile_idx / 12,
            profile_return: Screen::Home,
        }
    }
}

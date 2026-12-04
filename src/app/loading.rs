// SPDX-License-Identifier: AGPL-3.0-only
//! Music loading, preview and asynchronous retro conversion.

use super::RetroLibraryFolder;
use super::Screen;
use super::State;
use crate::bookmarks;
use crate::clean_expression;
use crate::fingering;
use crate::loop_store;
use crate::metronome;
use crate::midi;
use crate::parts;
use crate::persistence;
use crate::play_span;
use crate::play_title_bar;
use crate::playback;
use crate::retro_input;
use crate::sheet_view;
use crate::visible_notes;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

impl State {
    pub(crate) fn start_retro(
        &mut self,
        path: &Path,
        intent: retro_input::Intent,
        options: retro_input::Options,
    ) -> bool {
        use retro_input::Intent;
        let options = if intent == Intent::Setup
            && options.song.is_none()
            && self.screen != Screen::Library
        {
            self.library_data
                .retro_selected
                .as_ref()
                .filter(|(p, _)| p == path)
                .map(|(_, selected)| retro_input::Options {
                    song: selected.song,
                    seconds: options.seconds.or(selected.seconds),
                })
                .unwrap_or(options)
        } else {
            options
        };
        if let Some(job) = &mut self.library_data.retro_job
            && job.path == path
            && job.options == options
            && job.intent != Intent::Import
            && intent != Intent::Import
        {
            job.intent = intent;
            return true;
        }
        self.library_data.retro_job = None;
        self.library_data.retro_pending = None;
        self.library_data.retro_choice = None;
        if let Some(dialog) = self.library_data.retro_dialog.take() {
            dialog.dismiss();
        }
        if intent != Intent::Import {
            if let Some(mut job) = self.library_data.retro_warmup.take(path, options) {
                job.intent = intent;
                self.library_data.retro_job = Some(job);
                return true;
            }
        } else {
            self.library_data.retro_warmup.stop();
        }
        if !retro_input::Job::has_capacity() {
            self.library_data.retro_pending = Some((path.to_owned(), intent, options));
            self.message = "Transcription MIDI en attente de l’annulation précédente…".into();
            return true;
        }
        match retro_input::Job::start(path.to_owned(), intent, options, true) {
            Ok(job) => {
                self.library_data.retro_job = Some(job);
                self.message = "Transcription MIDI du morceau rétro…".into();
                true
            }
            Err(e) => {
                self.message = format!("Transcription refusée : {e}");
                false
            }
        }
    }
    pub(crate) fn poll_retro(&mut self) -> bool {
        use retro_input::{Intent, Outcome};
        if self.library_data.retro_job.is_none()
            && retro_input::Job::has_capacity()
            && let Some((path, intent, options)) = self.library_data.retro_pending.take()
        {
            return self.start_retro(&path, intent, options);
        }
        let Some(result) = self.library_data.retro_job.as_ref().and_then(|j| j.poll()) else {
            return false;
        };
        let job = self.library_data.retro_job.take().unwrap();
        match result {
            Ok(Outcome::Choice(info)) => {
                if job.intent == Intent::Score
                    && (!self.free_score_visible()
                        || self.free_session.score_import_guard.as_ref()
                            != Some(self.free_session.free_score.score()))
                {
                    self.free_session.score_import_guard = None;
                    return true;
                }
                if matches!(job.intent, Intent::Preview | Intent::Setup) {
                    if self.screen == Screen::Library
                        && self
                            .library_feedback_data
                            .library_click
                            .as_ref()
                            .is_some_and(|(p, _)| p == &job.path)
                    {
                        if job.intent == Intent::Setup {
                            self.enter_retro_folder(job.path.clone(), info);
                        } else {
                            if self.playing {
                                self.pause();
                            }
                            self.message = "Double-cliquez pour afficher les morceaux.".into();
                        }
                    }
                } else {
                    self.library_data.retro_choice =
                        Some((job.path.clone(), info, job.intent, job.options));
                    self.message = "Sélectionnez le sous-morceau.".into();
                }
            }
            Ok(Outcome::Loaded(path, prepared, subsong)) => {
                if job.intent == Intent::Score {
                    self.complete_retro_score(&path, &prepared.1);
                    return true;
                }
                if matches!(job.intent, Intent::Preview | Intent::Setup) {
                    let row = subsong
                        .map(|n| PathBuf::from(retro_input::subsong_identity(&path, n)))
                        .unwrap_or_else(|| path.clone());
                    if self.screen != Screen::Library
                        || !self
                            .library_feedback_data
                            .library_click
                            .as_ref()
                            .is_some_and(|(p, _)| p == &row)
                    {
                        return true;
                    }
                    if let Some(folder) = &self.library_data.retro_folder
                        && (folder.source != path
                            || folder.stamp != persistence::FileStamp::read(&path))
                    {
                        self.leave_retro_folder();
                        self.message = "Le fichier rétro a changé ; rouvrez-le.".into();
                        return true;
                    }
                }
                if self.load_prepared_with_subsong(
                    &path,
                    Ok(prepared),
                    subsong,
                    job.options,
                    job.intent == Intent::Preview,
                ) {
                    match job.intent {
                        Intent::Preview => {
                            let row = subsong
                                .map(|n| PathBuf::from(retro_input::subsong_identity(&path, n)))
                                .unwrap_or(path);
                            self.library_feedback_data.library_click = Some((row, Instant::now()));
                        }
                        Intent::Setup => self.start_song_setup(),
                        Intent::Import => {
                            self.schedule_library_scan();
                            self.message = "Morceau rétro converti et importé en MIDI.".into();
                        }
                        Intent::Open => {
                            self.message = "Morceau rétro transcrit en MIDI.".into();
                        }
                        Intent::Score => unreachable!("score import handled above"),
                        Intent::Prefetch => unreachable!("speculative job must be promoted"),
                    }
                }
            }
            Err(e) => {
                if job.intent == Intent::Score {
                    self.free_session.score_import_guard = None;
                    self.score_refusal(&format!("Ouverture impossible : {e}"), None);
                } else {
                    self.message = format!("Transcription rétro impossible : {e}");
                }
            }
        }
        true
    }
    pub(crate) fn enter_retro_folder(&mut self, source: PathBuf, info: retro_midi::Info) {
        if self.playing {
            self.pause();
        }
        self.library_data.retro_job = None;
        self.library_data.retro_pending = None;
        self.library_data.retro_warmup.stop();
        self.library_data.retro_folder = Some(Arc::new(RetroLibraryFolder {
            stamp: persistence::FileStamp::read(&source),
            source,
            info,
            parent_search: std::mem::take(&mut self.library_data.library_search),
            parent_offset: self.library_data.offset,
        }));
        self.library_data.offset = 0;
        self.library_feedback_data.library_click = None;
        self.library_feedback_data.library_feedback_popup = None;
        self.message.clear();
    }
    pub(crate) fn leave_retro_folder(&mut self) -> bool {
        let Some(folder) = self.library_data.retro_folder.take() else {
            return false;
        };
        if self.playing {
            self.pause();
        }
        self.library_data.retro_job = None;
        self.library_data.retro_pending = None;
        self.library_data.retro_warmup.stop();
        self.library_data.library_search = folder.parent_search.clone();
        self.library_data.offset = folder.parent_offset;
        self.library_feedback_data.library_click = None;
        self.library_feedback_data.library_feedback_popup = None;
        self.message.clear();
        true
    }
    pub(crate) fn library_retro_target(
        &self,
        row: &Path,
    ) -> Option<(PathBuf, retro_input::Options)> {
        if let Some(folder) = &self.library_data.retro_folder {
            return folder.song(row).map(|n| {
                (
                    folder.source.clone(),
                    retro_input::Options {
                        song: Some(n),
                        seconds: None,
                    },
                )
            });
        }
        retro_input::is_retro(row).then(|| (row.to_owned(), retro_input::Options::default()))
    }
    pub(crate) fn start_library_retro(
        &mut self,
        source: &Path,
        options: retro_input::Options,
        intent: retro_input::Intent,
    ) {
        if let Some(folder) = &self.library_data.retro_folder {
            if folder.source != source
                || folder.stamp.is_none()
                || folder.stamp != persistence::FileStamp::read(source)
            {
                self.leave_retro_folder();
                self.message = "Le fichier rétro a changé ; rouvrez-le.".into();
                return;
            }
        } else if options.song.is_none()
            && let Some(info) = self
                .library_data
                .library_index
                .current_retro_info(source)
                .cloned()
        {
            if intent == retro_input::Intent::Setup {
                self.enter_retro_folder(source.to_owned(), info);
            } else {
                self.library_data.retro_job = None;
                self.library_data.retro_pending = None;
                self.library_data.retro_warmup.stop();
                if self.playing {
                    self.pause();
                }
                self.message = "Double-cliquez pour afficher les morceaux.".into();
            }
            return;
        }
        self.start_retro(source, intent, options);
    }
    pub(crate) fn load(&mut self, path: &Path) -> bool {
        if retro_input::is_retro(path) {
            return self.start_retro(
                path,
                retro_input::Intent::Open,
                retro_input::Options::default(),
            );
        }
        self.library_data.retro_job = None;
        self.library_data.retro_pending = None;
        self.library_data.retro_warmup.stop();
        self.library_data.retro_choice = None;
        if let Some(dialog) = self.library_data.retro_dialog.take() {
            dialog.dismiss();
        }
        self.load_prepared(path, midi::load_with_playback_bytes(path))
    }
    pub(crate) fn load_prepared(
        &mut self,
        path: &Path,
        result: Result<retro_input::Prepared, midi::MidiError>,
    ) -> bool {
        self.load_prepared_with_subsong(path, result, None, retro_input::Options::default(), false)
    }
    pub(crate) fn load_library_preview(&mut self, path: &Path) -> bool {
        self.library_data.retro_job = None;
        self.library_data.retro_pending = None;
        self.library_data.retro_warmup.stop();
        self.load_prepared_with_subsong(
            path,
            midi::load_with_playback_bytes(path),
            None,
            retro_input::Options::default(),
            true,
        )
    }
    pub(crate) fn load_prepared_with_subsong(
        &mut self,
        path: &Path,
        result: Result<retro_input::Prepared, midi::MidiError>,
        subsong: Option<u16>,
        options: retro_input::Options,
        preview: bool,
    ) -> bool {
        match result {
            Ok((song, playback_bytes, truncated)) => {
                if !self.free_record_can_leave() {
                    return false;
                }
                if !self.play_stop() {
                    return false;
                }
                if let Some(speed) = self.free_rhythm.free_play_previous_speed.take() {
                    self.transport_clock.speed = speed;
                }
                self.message.clear();
                self.loop_state.loop_controls.clear();
                self.loop_state.loop_mistakes.reset();
                self.loop_state.loop_retry_until = None;
                self.loop_state.loop_store = None;
                self.fingering_state.finger_selected = None;
                self.fingering_state.finger_slot = 0;
                self.fingering_state.finger_edit = false;
                self.fingering_state.finger_assignments = None;
                self.parts = None;
                self.part_editor.advanced_prepared_cards = None;
                self.part_editor.advanced_prepared_popup = None;
                self.part_editor.timbre_prepared = None;
                self.part_editor.parts_overlay = false;
                self.part_editor.parts_prepared_cards = None;
                self.part_editor.parts_prepared_selected = None;
                self.part_editor.parts_page = 0;
                self.part_editor.parts_first_index = 0;
                self.part_editor.parts_scroll_px = 0.;
                self.part_editor.parts_selected = None;
                self.part_editor.parts_split_pitch = 60;
                self.part_editor.parts_mode_popup = None;
                self.part_editor.parts_color_popup = None;
                self.part_editor.timbre_selected = None;
                self.part_editor.split_draft = None;
                self.practice_hand = parts::Hand::Both;
                self.loop_state.loop_playback = false;
                self.loop_overlay = false;
                if let Some(audio) = &self.audio_state.synth {
                    audio.loop_playback(false);
                    audio.loop_delay(self.loop_state.loop_settings.delay);
                    audio.loop_region(None);
                }
                self.practice_session.lesson = None;
                self.library_data.retro_selected = subsong.map(|n| {
                    (
                        path.to_owned(),
                        retro_input::Options {
                            song: Some(n),
                            ..options
                        },
                    )
                });
                self.song_source = subsong
                    .map(|n| retro_input::subsong_identity(path, n))
                    .unwrap_or_else(|| path.to_string_lossy().into_owned());
                self.audio_state.clean_expression_song = clean_expression::SongPreference::load(
                    &clean_expression::Preference::song_path(&self.song_source),
                );
                self.parts = Some(parts::Assignments::load(
                    &self.song_source,
                    &song,
                    &parts::Assignments::default_dir(),
                ));
                (self.score_timing, self.native_source_times) =
                    midi::score_timing_with_native(&playback_bytes, &song).unwrap_or_default();
                let beats = midi::beat_grid(&playback_bytes).ok().unwrap_or_default();
                let measures = midi::measure_grid(&playback_bytes).ok().unwrap_or_default();
                let first_note = song
                    .notes
                    .iter()
                    .map(|note| note.start)
                    .fold(f64::INFINITY, f64::min);
                let metronome_grid = metronome::Grid::new(&measures, first_note);
                self.play_span = play_span::PlaySpan::new(
                    first_note.is_finite().then_some(first_note),
                    measures.last().map(|measure| measure.end),
                    song.duration,
                );
                self.sheet = self
                    .score_timing
                    .as_ref()
                    .and_then(|score| sheet_view::Sheet::for_score(score, measures));
                let mut timed_song = song.clone();
                timed_song.duration = self.play_span.end();
                let measure_starts = beats
                    .iter()
                    .filter(|beat| beat.strong)
                    .map(|beat| beat.at)
                    .collect::<Vec<_>>();
                let imported_metadata = {
                    let mut cache = self.library_data.synthesia_metadata.borrow_mut();
                    cache.replace_sidecars(self.library_data.library_sidecars.clone());
                    cache.for_song(path)
                };
                if let Some(parts) = self.parts.as_mut() {
                    parts.attach_native_playback(self.native_source_times.as_ref());
                    if !parts.restore_prepared_roles(&song, self.native_source_times.as_ref()) {
                        eprintln!(
                            "Affectations préparées incompatibles avec le morceau courant : fichier préservé, modifications bloquées"
                        );
                    }
                }
                if let (Some(parts), Some(times), Some(metadata)) = (
                    self.parts.as_mut(),
                    self.native_source_times.as_ref(),
                    imported_metadata.as_ref(),
                ) {
                    if let Some(markup) = metadata.parts_markup.as_deref() {
                        parts.apply_catalog_explicit_parts(&song, times, markup);
                    } else if let Some(hands) = metadata.hand_parts.as_ref() {
                        parts.apply_catalog_hands(&song, times, hands);
                    }
                }
                self.play_title = Some(play_title_bar::Content::from_song(
                    &song.name,
                    imported_metadata.as_ref(),
                ));
                let finger_hints = imported_metadata
                    .as_ref()
                    .map_or_else(String::new, |metadata| metadata.finger_hints.clone());
                self.metadata_bookmarks = imported_metadata.map_or_else(Vec::new, |metadata| {
                    metadata.timed_bookmarks(&measure_starts, song.duration)
                });
                let (store, saved_bounds) = loop_store::LoopStore::load(
                    &self.song_source,
                    song.duration,
                    &loop_store::LoopStore::default_dir(),
                );
                self.loop_state.loop_store = Some(store);
                self.loop_state.loop_controls = saved_bounds;
                self.fingering_state.finger_assignments =
                    Some(fingering::Assignments::load_with_hints(
                        &self.song_source,
                        &song,
                        &fingering::Assignments::default_dir(),
                        &finger_hints,
                        &measure_starts,
                    ));
                self.bookmarks = Some(bookmarks::Bookmarks::load(
                    &self.song_source,
                    song.duration,
                    &bookmarks::Bookmarks::default_dir(),
                ));
                self.measure_marks = beats
                    .iter()
                    .filter(|beat| beat.strong)
                    .map(|beat| beat.at)
                    .collect();
                if let Some(s) = &self.audio_state.synth {
                    let (mut audible_song, program_override_mask, prepared) =
                        self.project_audio(self.parts.as_ref().map_or_else(
                            || (song.clone(), 0, false),
                            |parts| parts.audible_transport_projection(&song),
                        ));
                    audible_song.duration = timed_song.duration;
                    if preview {
                        let first = if first_note.is_finite() {
                            first_note
                        } else {
                            0.
                        };
                        s.load_library_preview(
                            audible_song,
                            program_override_mask,
                            prepared,
                            first,
                        );
                        self.library_data.preview_start_ack = Some(s.position_barrier());
                    } else {
                        s.load_projection(audible_song, program_override_mask, prepared);
                        s.speed(self.transport_clock.speed.max(0.01));
                        s.metronome_grid(metronome_grid);
                        s.metronome_settings(self.metronome);
                    }
                }
                let prepared_timeline = self
                    .native_source_times
                    .as_ref()
                    .filter(|_| {
                        self.parts
                            .as_ref()
                            .is_some_and(parts::Assignments::native_playback_enabled)
                    })
                    .and_then(|times| times.prepared_playback(&song))
                    .map(|mut prepared| {
                        prepared.duration = timed_song.duration;
                        prepared
                    });
                self.timeline = Some(playback::Timeline::new(
                    prepared_timeline.as_ref().unwrap_or(&timed_song),
                ));
                self.visible_notes = Some(visible_notes::VisibleNotes::with_projection(
                    &song,
                    prepared_timeline.as_ref(),
                ));
                self.song = Some(Arc::new(song));
                self.free_session.free_play = false;
                self.transport_clock.seconds = 0.;
                self.screen = Screen::Play;
                self.song_setup_origin = false;
                if preview {
                    self.screen = Screen::Library;
                    self.transport_clock.seconds = if first_note.is_finite() {
                        first_note
                    } else {
                        0.
                    };
                    if let Some(timeline) = &mut self.timeline {
                        let _ = timeline.seek(self.transport_clock.seconds);
                    }
                    self.playing = true;
                    self.transport_clock.previous = Instant::now();
                    self.message.clear();
                } else {
                    self.start_pass(true);
                }
                if truncated > 0 {
                    // Report noninteger pitch alterations truncated to integer semitones.
                    self.message = format!(
                        "{truncated} altération(s) non entière(s) lue(s) comme entière(s) \
                         (microtons tronqués vers zéro)"
                    );
                }
                true
            }
            Err(e) => {
                self.message = format!("Impossible de lire le fichier MIDI : {e}");
                false
            }
        }
    }
}

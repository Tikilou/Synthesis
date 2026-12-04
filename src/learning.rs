// SPDX-License-Identifier: AGPL-3.0-only
//! Small, testable "wait for notes" learning engine.
//! Select one melodic MIDI track and require every note at a chord onset before
//! advancing. Timing tolerance groups MIDI notes with slightly offset onsets.
use crate::midi::Song;
use crate::native_melody::{Chain, Config, Input};
use crate::native_score;
use std::collections::{BTreeMap, BTreeSet};

const CHORD_TOLERANCE: f64 = 0.035;

pub fn note_name(pitch: u8) -> String {
    let name = [
        "Do", "Do#", "Ré", "Ré#", "Mi", "Fa", "Fa#", "Sol", "Sol#", "La", "La#", "Si",
    ];
    format!(
        "{}{}",
        name[usize::from(pitch % 12)],
        i16::from(pitch) / 12 - 1
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub at: f64,
    wait_at: f64,
    pub pitches: BTreeSet<u8>,
    sources: BTreeMap<u8, u64>,
    attacks: Vec<crate::melody_concurrent::Note>,
    attack_start: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Hit {
    Wrong,
    Already,
    Correct,
    Pending,
    Next(f64),
    Completed,
}

pub struct Lesson {
    tracks: Vec<u16>,
    selected: usize,
    combined: bool,
    steps: Vec<Step>,
    current: usize,
    matched: BTreeSet<u8>,
    good: usize,
    errors: usize,
    completed: bool,
    concurrent: bool,
    decoded_sequential: bool,
    native: Option<Chain>,
    elapsed_us: i64,
    native_clock_us: i64,
    native_times: Option<crate::midi::NativeSourceTimes>,
    native_selection: Option<crate::midi::NativeSelection>,
    final_native: Option<crate::native_score_result::FinalResult>,
    final_native_stats: Option<native_score::Stats>,
    native_persisted: bool,
    duration_us: i64,
    first_song_us: i64,
    last_bar_us: i64,
}
impl Lesson {
    #[cfg(test)]
    pub fn from_song(song: &Song) -> Option<Self> {
        Self::from_song_filtered(song, |_| true)
    }
    /// Build a wait-for-notes lesson from borrowed MIDI notes. Assignments,
    /// split rules, and the selected hand are applied without cloning the Song.
    /// The same predicate is used to enumerate tracks and form chord steps.
    pub fn from_song_filtered(
        song: &Song,
        mut playable: impl FnMut(&crate::midi::Note) -> bool,
    ) -> Option<Self> {
        let tracks: Vec<u16> = song
            .notes
            .iter()
            .filter(|n| n.channel != 9 && playable(n))
            .map(|n| n.track)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if tracks.is_empty() {
            return None;
        }
        let mut lesson = Self {
            tracks,
            selected: 0,
            combined: false,
            steps: Vec::new(),
            current: 0,
            matched: BTreeSet::new(),
            good: 0,
            errors: 0,
            completed: false,
            concurrent: false,
            decoded_sequential: false,
            native: None,
            elapsed_us: 0,
            native_clock_us: 0,
            native_times: None,
            native_selection: None,
            final_native: None,
            final_native_stats: None,
            native_persisted: false,
            duration_us: (song.duration * 1e6).round() as i64,
            last_bar_us: (song.duration * 1e6).round() as i64,
            first_song_us: song
                .notes
                .iter()
                .map(|n| (n.start * 1e6).round() as i64)
                .min()
                .unwrap_or(0),
        };
        lesson.rebuild_filtered(song, playable);
        Some(lesson)
    }
    fn rebuild_filtered(
        &mut self,
        song: &Song,
        mut playable: impl FnMut(&crate::midi::Note) -> bool,
    ) {
        self.steps.clear();
        self.native = None;
        self.final_native = None;
        self.final_native_stats = None;
        self.native_persisted = false;
        self.elapsed_us = 0;
        self.duration_us = (song.duration * 1e6).round() as i64;
        self.last_bar_us = self.duration_us;
        self.first_song_us = song
            .notes
            .iter()
            .map(|n| (n.start * 1e6).round() as i64)
            .min()
            .unwrap_or(0);
        self.current = 0;
        self.matched.clear();
        self.good = 0;
        self.errors = 0;
        self.completed = false;
        let track = self.track();
        let mut notes: Vec<_> = song
            .notes
            .iter()
            .filter(|n| {
                (track == crate::midi::ALL_TRACKS || n.track == track)
                    && n.channel != 9
                    && playable(n)
            })
            .collect();
        notes.sort_by(|a, b| {
            a.start
                .total_cmp(&b.start)
                .then_with(|| a.pitch.cmp(&b.pitch))
        });
        for note in notes {
            let attack = crate::melody_concurrent::Note {
                onset: (note.start * 1e6).round() as i64,
                end: (note.end * 1e6).round() as i64,
                source_order: note.source_order.map(|(id, _)| id),
                pitch: i16::from(note.pitch),
                channel: note.channel,
                hand: 1,
                state: 0,
            };
            if let Some(last) = self.steps.last_mut()
                && note.start - last.at <= CHORD_TOLERANCE
            {
                last.pitches.insert(note.pitch);
                last.attacks.push(attack);
                if let Some((id, _)) = note.source_order {
                    last.sources.entry(note.pitch).or_insert(id);
                }
                continue;
            }
            self.steps.push(Step {
                at: note.start,
                wait_at: note.start,
                pitches: BTreeSet::from([note.pitch]),
                attacks: vec![attack],
                attack_start: 0,
                sources: note
                    .source_order
                    .map(|(id, _)| (note.pitch, id))
                    .into_iter()
                    .collect(),
            });
        }
        if self.concurrent || self.decoded_sequential || self.native_times.is_some() {
            self.rebuild_concurrent_steps();
        }
        self.completed = self.steps.is_empty();
    }
    /// Adapt the existing wait-step transport to the proven native
    /// producer. The step identity retains its first real MIDI attack;
    /// the playback wait position uses the native 100us cap.
    /// Rebuild from actual notes, including distinct unison identities,
    /// not from the historical 35ms pitch-set grouping.
    fn rebuild_concurrent_steps(&mut self) {
        use crate::melody_concurrent::{StateWindow, TransportWindow};
        let mut notes = std::mem::take(&mut self.steps)
            .into_iter()
            .flat_map(|s| s.attacks)
            .collect::<Vec<_>>();
        for n in &mut notes {
            if let Some(&(start, end)) = n
                .source_order
                .and_then(|id| self.native_times.as_ref()?.get(&id))
            {
                n.onset = start;
                n.end = end;
            }
            n.hand = n
                .source_order
                .and_then(|id| self.native_selection.as_ref()?.get(&id))
                .map_or(1, |&(_, hand)| hand);
            n.state = 0;
        }
        let track = self.track();
        let selection = &self.native_selection;
        crate::native_score_result::sort_prepared(&mut notes, |n| {
            let prepared = n
                .source_order
                .and_then(|id| selection.as_ref()?.get(&id))
                .map_or(track, |&(t, _)| t);
            (n.onset, n.end, n.pitch, prepared)
        });
        let mut cursor = 0;
        let mut previous = 0;
        while cursor < notes.len() {
            let at = notes[cursor].onset;
            let wait_at = TransportWindow::wait_position(&notes[cursor..], previous.min(at));
            previous = wait_at;
            StateWindow::waiting(wait_at).advance(&mut notes[cursor..], 0);
            let end = cursor + notes[cursor..].iter().take_while(|n| n.state == 1).count();
            // The first attack is always inside the waiting window.
            assert!(end > cursor);
            let attacks = notes[cursor..end].to_vec();
            let mut sources = BTreeMap::new();
            for n in &attacks {
                if let Some(id) = n.source_order {
                    sources.entry(n.pitch as u8).or_insert(id);
                }
            }
            self.steps.push(Step {
                at: at as f64 / 1e6,
                wait_at: wait_at as f64 / 1e6,
                pitches: attacks.iter().map(|n| n.pitch as u8).collect(),
                sources,
                attacks,
                attack_start: cursor,
            });
            cursor = end;
        }
        self.first_song_us = self.native_first().unwrap_or(self.first_song_us);
        self.reset_native();
    }
    fn native_first(&self) -> Option<i64> {
        self.native_times
            .as_ref()?
            .values()
            .map(|&(start, _)| start)
            .min()
    }
    fn reset_native(&mut self) {
        let track = self.track();
        let first = self.first_song_us;
        self.native = Some(Chain::new(
            self.steps.iter().flat_map(|s| {
                s.attacks.iter().map(|n| {
                    (
                        native_score::Note {
                            start: n.onset,
                            end: n.end,
                            track: n
                                .source_order
                                .and_then(|id| self.native_selection.as_ref()?.get(&id))
                                .map_or(track, |&(t, _)| t),
                            pitch: n.pitch,
                            channel: n.channel,
                        },
                        n.hand,
                        0,
                    )
                })
            }),
            Config {
                mode: 1,
                practice: true,
                concurrent: self.concurrent,
                first,
                wide: 400_000,
                narrow: 30_000,
                mask: 3,
                low: 0,
                high: 127,
                base: 100,
            },
        ));
        self.elapsed_us = 0;
        self.final_native = None;
        self.final_native_stats = None;
        self.native_persisted = false;
        self.prepare_native(true);
    }
    fn native_span(&self) -> Option<std::ops::Range<usize>> {
        let s = self.current_step()?;
        Some(s.attack_start..s.attack_start + s.attacks.len())
    }
    fn prepare_native(&mut self, reset_cursor: bool) {
        let Some(span) = self.native_span() else {
            return;
        };
        let at = self.current_wait_position().unwrap_or(0.);
        self.native_clock_us = (at * 1e6).round() as i64;
        if let Some(chain) = &mut self.native {
            if reset_cursor {
                chain.cursor = span.start;
            }
            chain.advance_states((at * 1e6).round() as i64, None);
        }
    }
    pub fn native_active(&self) -> bool {
        self.native.is_some()
    }
    pub fn native_stats(&self) -> Option<&native_score::Stats> {
        self.native.as_ref().map(|c| &c.ledger.stats)
    }
    pub fn live_score(&self, seconds: f64) -> Option<f64> {
        self.native
            .as_ref()
            .map(|c| c.ledger.live_score((seconds * 1e6).round() as i64))
    }
    pub fn final_native_result(&self) -> Option<&crate::native_score_result::FinalResult> {
        self.final_native.as_ref()
    }
    pub fn native_persisted(&self) -> bool {
        self.native_persisted
    }
    pub fn mark_native_persisted(&mut self) {
        self.native_persisted = self.final_native.is_some();
    }
    /// Publication requires the same complete role/part selection used to
    /// create the ledger, not merely an equal number of notes.
    pub fn native_selection_matches(&self, selected: crate::midi::NativeSelection) -> bool {
        if !self.native_source_clock_exact()
            || self.native.is_none()
            || self.native_selection.as_ref() != Some(&selected)
        {
            return false;
        }
        let Some(mut actual) = self
            .steps
            .iter()
            .flat_map(|s| &s.attacks)
            .map(|n| n.source_order)
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        actual.sort_unstable();
        !selected.is_empty() && actual.iter().copied().eq(selected.keys().copied())
    }
    pub fn native_final_record(
        &self,
        user: &str,
        at_unix: u64,
    ) -> Option<(String, crate::native_score_result::StoredScore)> {
        let result = self.final_native.as_ref()?;
        let stats = self.final_native_stats.as_ref()?;
        if !result.published
            || !self.native_source_clock_exact()
            || !result.score.is_finite()
            || result.score <= 0.
        {
            return None;
        }
        Some((
            result.prepared_key.clone()?,
            crate::native_score_result::StoredScore {
                attempts: stats.attempts.try_into().ok()?,
                hits: stats.hits.try_into().ok()?,
                wrong: stats.wrong.try_into().ok()?,
                events: stats.events.try_into().ok()?,
                best: stats.best.try_into().ok()?,
                speed_integral: stats.base.try_into().ok()?,
                score: result.score as i64,
                credited: result.credited,
                expected_union: result.expected_union,
                expected_total: result.expected_total,
                overage: result.overage,
                practice: true,
                recital: false,
                user: user.to_owned(),
                date_time: crate::native_score_result::format_utc(at_unix.try_into().ok()?)?,
            },
        ))
    }
    pub fn native_source_clock_exact(&self) -> bool {
        self.native_times.is_some()
    }
    pub fn native_elapsed(&self) -> Option<i64> {
        self.native.as_ref().map(|_| self.elapsed_us)
    }
    pub fn set_play_span(&mut self, span: crate::play_span::PlaySpan) {
        self.first_song_us = self
            .native_first()
            .unwrap_or((span.first_note * 1e6).round() as i64);
        self.last_bar_us = (span.last_bar * 1e6).round() as i64;
        self.duration_us = (span.end() * 1e6).round() as i64;
        if let Some(c) = &mut self.native {
            c.config.first = self.first_song_us;
        }
    }
    pub fn native_needs_clock(&self) -> bool {
        self.native.is_some()
            && (self.native_clock_us < self.duration_us
                || (self.completed && self.final_native.is_none()))
    }
    pub fn native_clock(&self) -> Option<f64> {
        self.native
            .as_ref()
            .map(|_| self.native_clock_us as f64 / 1e6)
    }
    pub(crate) fn strict_transport_blocked(&self, enabled: bool) -> bool {
        self.native
            .as_ref()
            .is_some_and(|chain| chain.strict_transport_blocked(self.native_clock_us, enabled))
    }
    /// Advance the score clock, independent of the number of MIDI packets.
    /// The frame budget is capped before marking the new note states.
    #[cfg(test)]
    pub fn advance_native_clock(
        &mut self,
        delta: i64,
        range: (u8, u8),
        loop_end: Option<f64>,
        base: u32,
    ) -> Option<f64> {
        self.advance_native_frame(delta, delta, range, loop_end, base, true)
    }

    /// The native practice elapsed counter uses the scaled frame time,
    /// even when an audio-backed transport stalls or the wait gate caps it.
    pub(crate) fn advance_native_frame(
        &mut self,
        frame_delta: i64,
        transport_delta: i64,
        range: (u8, u8),
        loop_end: Option<f64>,
        base: u32,
        strict: bool,
    ) -> Option<f64> {
        let chain = self.native.as_mut()?;
        let at = self.native_clock_us;
        let delta = if chain.strict_transport_blocked(at, strict) {
            0
        } else {
            transport_delta.max(0)
        };
        chain.config.low = i16::from(range.0);
        chain.config.high = i16::from(range.1);
        chain.config.base = base;
        let end = loop_end.map(|e| (e * 1e6).round() as i64);
        if chain.config.first < at && at < self.last_bar_us {
            self.elapsed_us = self.elapsed_us.saturating_add(frame_delta.max(0));
        }
        let limit = end.unwrap_or(self.duration_us).max(at);
        let budget = delta.min(limit.saturating_sub(at));
        let advance = chain.cap_transport(at, delta, budget, end).max(0);
        self.native_clock_us = at.saturating_add(advance);
        chain.advance_states(self.native_clock_us, end);
        if self.completed
            && end.is_none()
            && self.native_clock_us >= self.duration_us
            && self.final_native.is_none()
        {
            self.final_native = Some(chain.final_result(
                self.elapsed_us,
                self.last_bar_us.saturating_sub(self.first_song_us).max(0),
            ));
            self.final_native_stats = Some(chain.ledger.stats.clone());
        }
        Some(self.native_clock_us as f64 / 1e6)
    }
    pub fn clear_input(&mut self) {
        self.matched.clear();
        if let Some(chain) = &mut self.native {
            chain.clear_held();
        }
    }
    pub fn restart_native_result(&mut self) {
        if self.native.is_some() {
            self.current = 0;
            self.completed = self.steps.is_empty();
            self.reset_native();
        }
    }
    fn seek_native(&mut self, old: f64, new: f64) {
        self.final_native = None;
        self.final_native_stats = None;
        self.native_persisted = false;
        let Some(chain) = &mut self.native else {
            return;
        };
        let old = (old * 1e6).round() as i64;
        let new = (new * 1e6).round() as i64;
        if chain.ledger.stats.attempts > 0 || chain.ledger.stats.wrong > 0 {
            let anchors = self
                .steps
                .iter()
                .map(|s| ((s.at * 1e6).round() as i64, s.attack_start))
                .collect::<Vec<_>>();
            let _ = native_score::seek_retraction(
                &mut chain.ledger,
                old,
                new,
                chain.cursor,
                &anchors,
                chain.config.wide.max(chain.config.narrow),
            );
            self.elapsed_us = native_score::seek_elapsed(
                self.elapsed_us,
                old,
                new,
                chain.config.first,
                self.last_bar_us.saturating_sub(chain.config.first).max(0),
                true,
            );
        }
        chain.clear_held();
    }
    #[cfg(test)]
    pub fn next_track(&mut self, song: &Song) {
        self.next_track_filtered(song, |_| true);
    }
    pub fn next_track_filtered(
        &mut self,
        song: &Song,
        playable: impl FnMut(&crate::midi::Note) -> bool,
    ) {
        let previous = self.selected;
        if self.combined {
            self.combined = false;
            self.selected = 0;
            self.native_selection = None;
        } else {
            self.selected = (self.selected + 1) % self.tracks.len();
        }
        if self.selected != previous {
            self.native_selection = None;
        }
        self.rebuild_filtered(song, playable);
    }
    pub fn combine_tracks(
        &mut self,
        song: &Song,
        playable: impl FnMut(&crate::midi::Note) -> bool,
    ) {
        if !self.started() && self.tracks.len() > 1 {
            self.combined = true;
            self.rebuild_filtered(song, playable);
        }
    }
    pub fn track(&self) -> u16 {
        if self.combined {
            crate::midi::ALL_TRACKS
        } else {
            self.tracks[self.selected]
        }
    }
    pub fn track_number(&self) -> usize {
        self.selected + 1
    }
    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }
    pub fn steps_total(&self) -> usize {
        self.steps.len()
    }
    pub fn steps_done(&self) -> usize {
        self.current
    }
    pub fn good(&self) -> usize {
        self.native_stats().map_or(self.good, |s| s.hits as usize)
    }
    pub fn errors(&self) -> usize {
        self.native_stats().map_or(self.errors, |s| {
            s.wrong.saturating_add(s.attempts.saturating_sub(s.hits)) as usize
        })
    }
    pub fn completed(&self) -> bool {
        self.completed
    }
    pub fn current_step(&self) -> Option<&Step> {
        self.steps.get(self.current)
    }
    pub fn current_wait_position(&self) -> Option<f64> {
        self.current_step().map(|s| s.wait_at)
    }
    pub fn current_source_order(&self, pitch: u8) -> Option<u64> {
        let step = self.current_step()?;
        if let (Some(chain), Some(span)) = (&self.native, self.native_span()) {
            // The ledger is built in the same order as the prepared attacks.
            // Do not reuse the first pitch's source after that record is hit
            // or missed. Use the nearest still-pending current-step record.
            return step
                .attacks
                .iter()
                .zip(&chain.ledger.records[span])
                .filter(|(n, r)| n.pitch == i16::from(pitch) && r.state < 2)
                .min_by_key(|(_, r)| self.native_clock_us.abs_diff(r.note.start))
                .and_then(|(n, _)| n.source_order);
        }
        step.sources.get(&pitch).copied()
    }
    /// Preserve individual attacks (including unisons) before projecting
    /// their heights to the pitch-only UI and existing lighting protocols.
    pub(crate) fn expected_attacks(&self) -> impl Iterator<Item = &crate::melody_concurrent::Note> {
        self.current_step().into_iter().flat_map(move |step| {
            step.attacks
                .iter()
                .enumerate()
                .filter_map(move |(i, attack)| {
                    let pending = if let Some(chain) = &self.native {
                        let record = &chain.ledger.records[step.attack_start + i];
                        record.state < 2
                            && (!self.concurrent
                                || !chain
                                    .held
                                    .iter()
                                    .any(|h| h.pitch == record.note.pitch && !h.consumed))
                    } else {
                        !self.matched.contains(&(attack.pitch as u8))
                    };
                    pending.then_some(attack)
                })
        })
    }
    /// The old wait-step builder sets hand=1 as an internal placeholder.
    /// Do not interpret that value as a real left-hand assignment.
    /// Only a matched native source identity supplies a verified hand.
    pub(crate) fn expected_lighting(&self) -> crate::native_midi_routing::LightingFrame {
        self.expected_attacks()
            .filter_map(|n| {
                let pitch = u8::try_from(n.pitch).ok().filter(|p| *p < 128)?;
                let hand = n
                    .source_order
                    .and_then(|id| self.native_selection.as_ref()?.get(&id))
                    .map_or(0, |&(_, hand)| hand);
                Some((pitch, crate::native_midi_routing::raw_pair(hand)))
            })
            .collect()
    }
    pub fn is_expected(&self, pitch: u8) -> bool {
        self.expected_attacks().any(|n| n.pitch == i16::from(pitch))
    }
    pub fn expected(&self) -> BTreeSet<u8> {
        self.expected_attacks().map(|n| n.pitch as u8).collect()
    }
    pub fn step_index_for(&self, seconds: f64) -> usize {
        self.steps
            .partition_point(|step| self.step_end(step) < seconds)
            .min(self.steps.len().saturating_sub(1))
    }
    fn step_end(&self, step: &Step) -> f64 {
        if self.native.is_some() {
            step.attacks
                .last()
                .map_or(step.at, |n| n.onset as f64 / 1e6)
        } else {
            step.at + CHORD_TOLERANCE
        }
    }
    pub fn seek(&mut self, seconds: f64) {
        self.seek_from(
            self.native_clock()
                .or_else(|| self.current_wait_position())
                .unwrap_or(seconds),
            seconds,
        );
    }
    pub fn seek_from(&mut self, old: f64, seconds: f64) {
        self.seek_native(old, seconds);
        self.current = self.step_index_for(seconds);
        self.matched.clear();
        self.completed = self.steps.is_empty();
        self.prepare_native(true);
    }
    /// Never snap backwards outside a loop whose selected track has no notes.
    /// Legacy lessons retain their counts; the native ledger retracts
    /// the affected score records before restarting the passage.
    pub fn seek_in_range(&mut self, from: f64, to: f64) -> Option<f64> {
        if !from.is_finite() || !to.is_finite() || from >= to {
            return None;
        }
        let index = self
            .steps
            .iter()
            .position(|step| self.step_end(step) >= from && step.at < to)?;
        self.seek_native(
            self.native_clock()
                .or_else(|| self.current_wait_position())
                .unwrap_or(from),
            from,
        );
        self.current = index;
        self.matched.clear();
        self.completed = false;
        self.prepare_native(true);
        Some(if self.native.is_some() {
            // The native loop boundary may be just after the computed wait.
            self.native_clock_us = self.native_clock_us.max((from * 1e6).round() as i64);
            self.native_clock_us as f64 / 1e6
        } else {
            self.steps[index].at
        })
    }
    /// Use the exact track-local pairing and integer clock only when the
    /// loader proved a complete bijection to the playback source. Otherwise
    /// keep the whole exercise on the historical clock (never mix clocks).
    pub fn set_native_selection(&mut self, selection: Option<crate::midi::NativeSelection>) {
        debug_assert!(!self.started());
        self.native_selection = selection;
        if self.native.is_some() {
            self.rebuild_concurrent_steps();
        }
    }
    pub fn enable_concurrent_with_source(&mut self, times: Option<crate::midi::NativeSourceTimes>) {
        if !self.concurrent {
            self.native_times = times;
            self.enable_concurrent();
        }
    }
    /// Called when constructing a new exercise, before its first seek.
    fn enable_concurrent(&mut self) {
        if !self.concurrent {
            self.concurrent = true;
            self.rebuild_concurrent_steps();
            self.matched.clear();
        }
    }
    /// Sequential mode uses the proven non-concurrent attack branch.
    /// Only enable with a complete exact source clock, before the first input.
    pub fn enable_native_sequential(&mut self, times: crate::midi::NativeSourceTimes) -> bool {
        if self.started()
            || self.concurrent
            || (self.native.is_some() && !self.decoded_sequential)
            || self
                .steps
                .iter()
                .flat_map(|s| &s.attacks)
                .any(|n| n.source_order.is_none_or(|id| !times.contains_key(&id)))
        {
            return false;
        }
        self.native_times = Some(times);
        self.decoded_sequential = false;
        self.rebuild_concurrent_steps();
        true
    }
    /// Use the same sequential wait gate for decoded notes. Exact source
    /// timestamps are an independent requirement for score publication.
    pub(crate) fn enable_decoded_sequential(&mut self) {
        if self.started() || self.concurrent || self.decoded_sequential {
            return;
        }
        self.native_times = None;
        self.native_selection = None;
        self.decoded_sequential = true;
        self.rebuild_concurrent_steps();
    }
    /// The optional port-specific wall-clock hold assessment must retain its
    /// independent legacy step semantics. Switch only before any evaluation.
    pub fn disable_native_sequential(
        &mut self,
        song: &Song,
        playable: impl FnMut(&crate::midi::Note) -> bool,
    ) -> bool {
        if self.concurrent || self.started() || self.native.is_none() {
            return false;
        }
        self.native_times = None;
        self.native_selection = None;
        self.decoded_sequential = false;
        self.rebuild_filtered(song, playable);
        true
    }
    pub fn started(&self) -> bool {
        self.good() + self.errors() > 0
            || !self.matched.is_empty()
            || self.native.as_ref().is_some_and(|c| !c.held.is_empty())
    }
    #[cfg(test)]
    pub fn note_off(&mut self, pitch: u8) {
        self.note_off_at(pitch, self.native_clock().unwrap_or(0.));
    }
    pub fn note_off_at(&mut self, pitch: u8, at: f64) {
        if self.final_native.is_some() {
            return;
        }
        if let Some(chain) = &mut self.native {
            chain.event(
                Input {
                    status: 0x80,
                    data1: pitch,
                    data2: 0,
                },
                (at * 1e6).round() as i64,
                &mut Vec::new(),
            );
        }
    }
    pub fn all_off_at(&mut self, at: f64) {
        if self.final_native.is_some() {
            return;
        }
        if let Some(chain) = &mut self.native {
            chain.event(
                Input {
                    status: 0xb0,
                    data1: 123,
                    data2: 0,
                },
                (at * 1e6).round() as i64,
                &mut Vec::new(),
            );
        }
    }
    #[cfg(test)]
    pub fn note_on(&mut self, pitch: u8) -> Hit {
        self.note_on_with_gate(pitch, true)
    }
    #[cfg(test)]
    pub fn note_on_with_gate(&mut self, pitch: u8, finish: bool) -> Hit {
        let result = self.note_on_at(pitch, 100, finish);
        // Legacy unit helper jumps between prepared wait points. Production
        // uses advance_native_clock and never pre-marks future states.
        if matches!(result, Hit::Next(_)) {
            self.prepare_native(false);
        }
        result
    }
    /// Process each attack immediately; only the UI transport step is
    /// deferred until batch end, so all events share the same wait time.
    pub fn note_on_at(&mut self, pitch: u8, base: u32, finish: bool) -> Hit {
        if self.completed
            && (self.native.is_none() || self.final_native.is_some() || !self.native_needs_clock())
        {
            return Hit::Already;
        }
        if self.native.is_some() {
            let at = self.native_clock_us;
            let chain = self.native.as_mut().unwrap();
            chain.config.base = base;
            let old = chain.ledger.stats.wrong;
            let old_hits = chain.ledger.stats.hits;
            chain.event(
                Input {
                    status: 0x90,
                    data1: pitch,
                    data2: 100,
                },
                at,
                &mut Vec::new(),
            );
            if chain.ledger.stats.wrong > old {
                return Hit::Wrong;
            }
            if self.completed {
                return Hit::Already;
            }
            let gained = chain.ledger.stats.hits > old_hits;
            let result = if finish {
                self.resolve_concurrent()
            } else {
                Hit::Pending
            };
            return if !self.concurrent && result == Hit::Pending {
                if gained { Hit::Correct } else { Hit::Already }
            } else {
                result
            };
        }
        if self.matched.contains(&pitch) {
            return Hit::Already;
        }
        let Some(step) = self.steps.get(self.current) else {
            return Hit::Already;
        };
        if !step.pitches.contains(&pitch) {
            self.errors += 1;
            return Hit::Wrong;
        }
        let required = step.pitches.len();
        self.matched.insert(pitch);
        self.good += 1;
        if self.matched.len() < required {
            return Hit::Correct;
        }
        self.advance_step()
    }
    /// Run the native end-of-batch gate as well as the per-attack gate.
    pub fn resolve_concurrent(&mut self) -> Hit {
        if self.completed {
            return Hit::Already;
        }
        let Some(span) = self.native_span() else {
            return Hit::Already;
        };
        let at = self.native_clock_us;
        let Some(chain) = &mut self.native else {
            return Hit::Already;
        };
        chain.finish_batch(at, &mut Vec::new());
        if chain.ledger.records[span].iter().any(|r| r.state < 2) {
            return Hit::Pending;
        }
        self.advance_step()
    }
    fn advance_step(&mut self) -> Hit {
        self.current += 1;
        self.matched.clear();
        if let Some(next) = self.current_step() {
            Hit::Next(next.at)
        } else {
            self.completed = true;
            Hit::Completed
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::{Note, Song};
    fn note(start: f64, pitch: u8, track: u16, channel: u8) -> Note {
        Note {
            source_order: None,
            pitch,
            velocity: 100,
            track,
            channel,
            start,
            end: start + 0.4,
        }
    }
    fn song(notes: Vec<Note>) -> Song {
        Song {
            name: "test".into(),
            metadata: Vec::new(),
            notes,
            commands: vec![],
            duration: 8.,
            ppq: 480,
            tracks: 4,
        }
    }
    #[test]
    fn decoded_sequential_waits_between_attacks_without_source_identity() {
        let s = song(vec![note(1., 60, 0, 0), note(2., 64, 0, 0)]);
        let mut l = Lesson::from_song(&s).unwrap();
        l.enable_decoded_sequential();
        assert!(l.native_active());
        assert!(!l.native_source_clock_exact());
        let first = l.current_wait_position().unwrap();
        assert_eq!(
            l.advance_native_clock(5_000_000, (0, 127), None, 100),
            Some(first)
        );
        assert_eq!(l.note_on_at(60, 100, true), Hit::Next(2.));
        let next = l
            .advance_native_clock(400_000, (0, 127), None, 100)
            .unwrap();
        assert!(next > first && next < 1.5);
        assert_eq!(
            l.advance_native_clock(5_000_000, (0, 127), None, 100),
            Some(1.9999)
        );
        assert_eq!(l.note_on_at(64, 100, true), Hit::Completed);
        assert!(!l.native_source_clock_exact());
    }

    #[test]
    fn native_sequential_accepts_released_chord_members_and_freezes_once() {
        let mut s = song(vec![
            note(1., 60, 1, 0),
            note(1., 64, 1, 0),
            note(2., 60, 1, 0),
        ]);
        for (i, n) in s.notes.iter_mut().enumerate() {
            n.source_order = Some((i as u64, Some(i as u64 + 3)));
        }
        let times = std::sync::Arc::new(crate::midi::NativeTimes::test_times(BTreeMap::from([
            (0, (1_000_000, 1_400_000)),
            (1, (1_000_000, 1_400_000)),
            (2, (2_000_000, 2_400_000)),
        ])));
        let mut l = Lesson::from_song(&s).unwrap();
        assert!(l.enable_native_sequential(times.clone()));
        assert!(!l.native.as_ref().unwrap().config.concurrent);
        assert_eq!(l.note_on(60), Hit::Correct);
        l.note_off(60);
        assert_eq!(l.good(), 1);
        assert_eq!(l.expected(), BTreeSet::from([64]));
        assert_eq!(l.note_on(64), Hit::Next(2.));
        l.note_off(64);
        assert_eq!(l.note_on(60), Hit::Completed);
        assert_eq!(l.good(), 3);
        assert!(!l.disable_native_sequential(&s, |_| true));
        l.advance_native_clock(9_000_000, (0, 127), None, 100);
        assert!(l.final_native_result().is_some());
        assert_eq!(l.native_stats().unwrap().hits, 3);
        assert_eq!(l.native_stats().unwrap().events, 3);
        let mut fresh = Lesson::from_song(&s).unwrap();
        assert!(fresh.enable_native_sequential(times));
        assert!(fresh.disable_native_sequential(&s, |_| true));
        assert!(!fresh.native_active());
        assert_eq!(fresh.note_on(60), Hit::Correct);
        assert_eq!(fresh.note_on(64), Hit::Next(2.));
    }

    #[test]
    fn concurrent_chords_require_overlapping_keys_and_count_unisons() {
        let song = song(vec![
            note(0., 60, 1, 0),
            note(0., 60, 1, 1),
            note(0., 64, 1, 0),
            note(1., 60, 1, 0),
        ]);
        let mut lesson = Lesson::from_song(&song).unwrap();
        lesson.enable_concurrent();
        assert_eq!(lesson.note_on(60), Hit::Pending);
        assert_eq!(lesson.good(), 0);
        lesson.note_off(60);
        assert_eq!(lesson.note_on(64), Hit::Pending);
        assert_eq!(lesson.good(), 0);
        assert_eq!(lesson.note_on(60), Hit::Next(1.));
        assert_eq!(lesson.good(), 3);
        lesson.note_off(60);
        lesson.note_off(64);
        assert_eq!(lesson.note_on(60), Hit::Completed);
        assert_eq!(lesson.good(), 4);
    }
    #[test]
    fn concurrent_batch_commits_on_last_attack_before_release_and_native_wait_cap() {
        let s = song(vec![
            note(1., 60, 1, 0),
            note(1.0299, 64, 1, 0),
            note(1.029901, 67, 1, 0),
        ]);
        let mut l = Lesson::from_song(&s).unwrap();
        l.enable_concurrent();
        assert_eq!(l.steps_total(), 2);
        assert_eq!(l.current_wait_position(), Some(0.9999));
        assert_eq!(l.note_on_with_gate(60, false), Hit::Pending);
        l.note_off(60);
        l.note_on_with_gate(64, false);
        assert_eq!(l.resolve_concurrent(), Hit::Pending);
        assert_eq!(l.good(), 0);
        l.note_on_with_gate(60, false);
        assert_eq!(l.good(), 2);
        l.note_off(60);
        assert_eq!(l.resolve_concurrent(), Hit::Next(1.029901));
        assert_eq!(l.good(), 2);
        assert_eq!(
            l.advance_native_clock(100_000, (0, 127), None, 100),
            Some(1.029801)
        );
        assert_eq!(l.resolve_concurrent(), Hit::Pending);
    }
    #[test]
    fn strict_melody_freezes_transport_until_incorrect_key_is_released() {
        for concurrent in [false, true] {
            let s = song(vec![note(1., 60, 1, 0), note(2., 64, 1, 0)]);
            let mut l = Lesson::from_song(&s).unwrap();
            if concurrent {
                l.enable_concurrent();
            } else {
                l.enable_decoded_sequential();
            }
            assert_eq!(l.native_clock(), Some(0.9999));
            l.note_on_at(61, 100, true);
            assert!(l.strict_transport_blocked(true));
            assert!(!l.strict_transport_blocked(false));
            assert_eq!(l.note_on_at(60, 100, true), Hit::Next(2.));
            assert_eq!(
                l.advance_native_clock(400_000, (0, 127), None, 100),
                Some(0.9999)
            );
            assert_eq!(
                l.advance_native_frame(100_000, 100_000, (0, 127), None, 100, false),
                Some(1.0999)
            );
            assert_eq!(
                l.advance_native_clock(100_000, (0, 127), None, 100),
                Some(1.0999)
            );
            l.note_off_at(61, 1.0999);
            assert!(!l.strict_transport_blocked(true));
            assert_eq!(
                l.advance_native_clock(400_000, (0, 127), None, 100),
                Some(1.4999)
            );
        }
    }
    #[test]
    fn native_transport_moves_between_waits_and_counts_elapsed_while_blocked() {
        let s = song(vec![note(1., 60, 1, 0), note(2., 64, 1, 0)]);
        let mut l = Lesson::from_song(&s).unwrap();
        l.enable_concurrent();
        assert_eq!(l.native_clock(), Some(0.9999));
        assert_eq!(l.note_on_at(60, 100, true), Hit::Next(2.));
        assert_eq!(l.native_clock(), Some(0.9999));
        assert_eq!(
            l.advance_native_clock(400_000, (0, 127), None, 100),
            Some(1.3999)
        );
        l.note_off_at(60, 1.3999);
        assert!((l.native_stats().unwrap().score - 215.).abs() < 1e-9);
        assert_eq!(
            l.advance_native_clock(900_000, (0, 127), None, 100),
            Some(1.9999)
        );
        let elapsed = l.native_elapsed().unwrap();
        assert_eq!(
            l.advance_native_frame(1234, 0, (0, 127), None, 100, true),
            Some(1.9999)
        );
        assert_eq!(l.native_elapsed(), Some(elapsed + 1234));
        let elapsed = l.native_elapsed().unwrap();
        assert_eq!(
            l.advance_native_clock(20_000, (0, 127), None, 100),
            Some(1.9999)
        );
        assert_eq!(l.native_elapsed(), Some(elapsed + 20_000));
        assert_eq!(l.note_on_at(64, 50, true), Hit::Completed);
        assert!((l.native_stats().unwrap().score - 272.5).abs() < 1e-9);
    }
    #[test]
    fn concurrent_prepared_notes_use_exact_paired_tick_clock_and_native_order() {
        let mut s = song(vec![
            note(1., 60, 1, 0),
            note(1., 64, 1, 0),
            note(1., 60, 1, 1),
        ]);
        for (i, n) in s.notes.iter_mut().enumerate() {
            n.source_order = Some((i as u64, Some(i as u64 + 20)));
        }
        let score = crate::midi::ScoreTiming {
            ppq: 3,
            notes: s
                .notes
                .iter()
                .enumerate()
                .map(|(i, n)| crate::midi::ScoreNoteTiming {
                    pitch: n.pitch,
                    channel: n.channel,
                    track: n.track,
                    start_tick: 6,
                    end_tick: [9, 7, 8][i],
                    source_order: n.source_order.unwrap(),
                    notation_lane: None,
                })
                .collect(),
            note_prefix_max_end: vec![],
            rests: vec![],
            tempos: vec![crate::midi::TempoPoint {
                tick: 1,
                microseconds_per_quarter: 500003,
            }],
            meters: vec![],
            key_signatures: vec![],
            notation_key_signatures: vec![],
        };
        let clock = crate::sheet_rhythm::NativeClock::new(&score).unwrap();
        let times = score
            .notes
            .iter()
            .map(|n| {
                (
                    n.source_order.0,
                    (
                        clock.micros(n.start_tick) as i64,
                        clock.micros(n.end_tick) as i64,
                    ),
                )
            })
            .collect();
        let mut l = Lesson::from_song(&s).unwrap();
        l.enable_concurrent_with_source(Some(std::sync::Arc::new(
            crate::midi::NativeTimes::test_times(times),
        )));
        assert!(l.native_times.is_some());
        let records = &l.native.as_ref().unwrap().ledger.records;
        assert_eq!(
            records.iter().map(|r| r.note.pitch).collect::<Vec<_>>(),
            vec![64, 60, 60]
        );
        assert_eq!(
            records.iter().map(|r| r.note.end).collect::<Vec<_>>(),
            vec![1_166_672, 1_333_339, 1_500_007]
        );
        assert_eq!(records[0].note.start, 1_000_004);
        let mut fallback = Lesson::from_song(&s).unwrap();
        fallback.enable_concurrent_with_source(None);
        assert!(fallback.native_times.is_none());
        assert_eq!(
            fallback.native.as_ref().unwrap().ledger.records[0]
                .note
                .start,
            1_000_000
        );
    }
    #[test]
    fn native_result_is_frozen_at_transport_end_not_last_attack() {
        let s = song(vec![note(1., 60, 1, 0), note(1., 60, 1, 1)]);
        let mut l = Lesson::from_song(&s).unwrap();
        l.enable_concurrent();
        assert_eq!(l.note_on_at(60, 100, true), Hit::Completed);
        assert_eq!(l.native_stats().unwrap().events, 2);
        assert!(l.final_native_result().is_none());
        assert_eq!(
            l.advance_native_clock(400_000, (0, 127), None, 100),
            Some(1.3999)
        );
        l.note_off_at(60, 1.3999);
        assert!(l.native_needs_clock());
        assert!(l.final_native_result().is_none());
        assert_eq!(
            l.advance_native_clock(8_000_000, (0, 127), None, 100),
            Some(8.)
        );
        let result = l.final_native_result().unwrap();
        assert_eq!(result.credited, 800_000);
        assert_eq!(result.score, 10_000.);
        assert_eq!(
            result.prepared_key.as_ref().unwrap(),
            &crate::native_score_result::score_key(
                &[crate::native_score_result::ExpectedNote {
                    start: 1_000_000,
                    end: 1_400_000,
                    pitch: 60,
                    hand: 1
                }; 2],
                3,
                true
            )
        );
        assert!(result.published);
        assert!(!l.native_needs_clock());
        let before = l.native_stats().unwrap().clone();
        l.note_off_at(60, 8.);
        assert_eq!(l.native_stats().unwrap().score, before.score);
        assert_eq!(l.note_on_at(61, 100, true), Hit::Already);
        assert_eq!(l.native_stats().unwrap().events, before.events);
        l.seek(1.);
        assert!(l.final_native_result().is_none());
    }
    #[test]
    fn native_tail_accepts_stray_attacks_before_finalization() {
        let s = song(vec![note(1., 60, 1, 0)]);
        let mut l = Lesson::from_song(&s).unwrap();
        l.enable_concurrent();
        assert_eq!(l.note_on_at(60, 100, true), Hit::Completed);
        l.advance_native_clock(700_000, (0, 127), None, 100);
        assert_eq!(l.note_on_at(61, 100, true), Hit::Wrong);
        assert_eq!(l.native_stats().unwrap().wrong, 1);
        assert_eq!(l.native_stats().unwrap().events, 2);
        let at = l.native_clock().unwrap();
        assert_eq!(
            l.advance_native_clock(9_000_000, (0, 127), None, 100),
            Some(at)
        );
        assert!(l.final_native_result().is_none());
        l.note_off_at(61, at);
        l.advance_native_clock(9_000_000, (0, 127), None, 100);
        assert!(l.final_native_result().is_some());
        assert_eq!(l.note_on_at(62, 100, true), Hit::Already);
        assert_eq!(l.native_stats().unwrap().events, 2);
    }
    #[test]
    fn concurrent_steps_use_real_native_states_and_keep_source_identities() {
        let mut s = song(vec![
            note(0., 60, 1, 0),
            note(0.030, 64, 1, 0),
            note(0.030001, 60, 1, 1),
        ]);
        for (i, n) in s.notes.iter_mut().enumerate() {
            n.source_order = Some((i as u64 + 10, None));
        }
        let mut l = Lesson::from_song(&s).unwrap();
        assert_eq!(l.steps_total(), 1);
        l.enable_concurrent();
        assert_eq!(l.steps_total(), 2);
        assert_eq!(l.current_source_order(60), Some(10));
        assert_eq!(l.note_on(60), Hit::Pending);
        assert_eq!(l.note_on(64), Hit::Next(0.030001));
        assert_eq!(l.current_source_order(60), Some(12));
        assert_eq!(l.note_on(60), Hit::Completed);
        assert_eq!(l.good(), 3);
        l.seek(0.030001);
        assert_eq!(l.current_source_order(60), Some(12));
    }
    #[test]
    fn pending_native_attacks_keep_distinct_unison_sources() {
        let mut s = song(vec![
            note(1., 60, 1, 0),
            note(1., 60, 1, 1),
            note(1., 64, 1, 0),
        ]);
        for (i, n) in s.notes.iter_mut().enumerate() {
            n.source_order = Some((10 + i as u64, None));
        }
        let mut l = Lesson::from_song(&s).unwrap();
        l.enable_concurrent();
        let sources = |lesson: &Lesson| {
            lesson
                .expected_attacks()
                .map(|n| (n.pitch, n.channel, n.source_order))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            sources(&l),
            vec![(60, 0, Some(10)), (60, 1, Some(11)), (64, 0, Some(12))]
        );
        assert_eq!(l.expected(), BTreeSet::from([60, 64]));
        assert_eq!(
            l.expected_lighting(),
            BTreeMap::from([(60, (3, -1)), (64, (3, -1))])
        );
        // The source mapping is independent of the placeholder in a step.
        l.native_selection = Some(BTreeMap::from([(10, (0, 1)), (11, (1, 2)), (12, (0, 1))]));
        assert_eq!(
            l.expected_lighting(),
            BTreeMap::from([(60, (1, -1)), (64, (0, -1))])
        );
        assert_eq!(l.current_source_order(60), Some(10));
        // A single native record may have been resolved while its unison
        // is pending. Construct that ledger state explicitly.
        let c = l.native.as_mut().unwrap();
        assert!(c.ledger.hit(0, 1_000_000, 100, 1.));
        assert_eq!(sources(&l), vec![(60, 1, Some(11)), (64, 0, Some(12))]);
        assert_eq!(
            l.expected_lighting(),
            BTreeMap::from([(60, (1, -1)), (64, (0, -1))])
        );
        assert_eq!(l.current_source_order(60), Some(11));
        assert!(l.is_expected(60));
        assert!(l.native.as_mut().unwrap().ledger.miss(1, 100));
        assert_eq!(sources(&l), vec![(64, 0, Some(12))]);
        assert_eq!(l.expected_lighting(), BTreeMap::from([(64, (0, -1))]));
        assert_eq!(l.current_source_order(60), None);
        assert!(!l.is_expected(60));
    }
    #[test]
    fn waits_for_all_pitches_and_ignores_wrong_or_duplicate() {
        let s = song(vec![
            note(0., 60, 1, 0),
            note(0.02, 64, 1, 0),
            note(1., 67, 1, 0),
        ]);
        let mut session = Lesson::from_song(&s).unwrap();
        assert_eq!(session.steps_total(), 2);
        assert_eq!(session.expected(), BTreeSet::from([60, 64]));
        assert_eq!(session.note_on(61), Hit::Wrong);
        assert_eq!(session.note_on(60), Hit::Correct);
        assert_eq!(session.note_on(60), Hit::Already);
        assert_eq!(session.note_on(64), Hit::Next(1.));
        assert_eq!(session.expected(), BTreeSet::from([67]));
        assert_eq!(session.note_on(67), Hit::Completed);
        assert!(session.completed());
        assert_eq!(session.good(), 3);
        assert_eq!(session.errors(), 1);
    }
    #[test]
    fn loop_restart_never_selects_a_note_outside_the_range() {
        let s = song(vec![
            note(1., 60, 1, 0),
            note(5., 67, 1, 0),
            note(7., 69, 1, 0),
        ]);
        let mut lesson = Lesson::from_song(&s).unwrap();
        assert_eq!(lesson.note_on(60), Hit::Next(5.));
        assert_eq!(lesson.good(), 1);
        assert_eq!(lesson.seek_in_range(6., 6.5), None);
        assert_eq!(lesson.current_step().unwrap().at, 5.);
        assert_eq!(lesson.seek_in_range(6., 7.5), Some(7.));
        assert_eq!(lesson.current_step().unwrap().at, 7.);
        assert_eq!(
            lesson.good(),
            1,
            "Retries should retain the accumulated score"
        );
        assert_eq!(lesson.seek_in_range(f64::NAN, 8.), None);
        assert_eq!(lesson.seek_in_range(7., 6.), None);
    }
    #[test]
    fn choices_are_melodic_tracks_only() {
        let s = song(vec![
            note(0., 35, 0, 9),
            note(0., 60, 2, 0),
            note(1., 62, 3, 1),
        ]);
        let mut lesson = Lesson::from_song(&s).unwrap();
        assert_eq!(lesson.track(), 2);
        assert_eq!(lesson.track_count(), 2);
        lesson.next_track(&s);
        assert_eq!(lesson.track(), 3);
        assert_eq!(lesson.expected(), BTreeSet::from([62]));
        lesson.next_track(&s);
        assert_eq!(lesson.track(), 2);
    }
    #[test]
    fn seek_resets_chord_and_selects_later_step() {
        let s = song(vec![
            note(0., 60, 1, 0),
            note(2., 62, 1, 0),
            note(4., 64, 1, 0),
        ]);
        let mut lesson = Lesson::from_song(&s).unwrap();
        lesson.note_on(60);
        lesson.seek(2.1);
        assert_eq!(lesson.current_step().unwrap().at, 4.);
        lesson.seek(0.);
        assert_eq!(lesson.expected(), BTreeSet::from([60]));
        assert!(!lesson.completed());
    }
    #[test]
    fn borrowed_hand_filter_preserves_chords_track_cycle_and_seek() {
        let s = song(vec![
            note(0., 35, 0, 9),
            note(0., 60, 1, 0),
            note(0.02, 64, 1, 0),
            note(0.034, 68, 1, 1),
            note(0.059, 70, 1, 0),
            note(1., 72, 1, 1),
            note(2., 65, 2, 0),
            note(2.01, 67, 2, 1),
            note(4., 71, 2, 0),
        ]);
        for channel in [0u8, 1] {
            let mut copied = s.clone();
            copied.notes.retain(|note| note.channel == channel);
            let mut previous = Lesson::from_song(&copied).unwrap();
            let mut direct =
                Lesson::from_song_filtered(&s, |note| note.channel == channel).unwrap();
            for _ in 0..previous.track_count() * 2 {
                assert_eq!(previous.track(), direct.track());
                assert_eq!(previous.track_count(), direct.track_count());
                assert_eq!(previous.steps_total(), direct.steps_total());
                assert_eq!(previous.current_step(), direct.current_step());
                for position in [0., 0.02, 0.036, 0.059, 1., 2.01, 4.] {
                    previous.seek(position);
                    direct.seek(position);
                    assert_eq!(previous.current_step(), direct.current_step());
                    assert_eq!(previous.expected(), direct.expected());
                }
                previous.next_track(&copied);
                direct.next_track_filtered(&s, |note| note.channel == channel);
            }
        }
        assert!(Lesson::from_song_filtered(&s, |_| false).is_none());
    }

    #[test]
    fn large_midi_lesson_filters_without_a_full_song_clone() {
        let mut s = song(Vec::new());
        s.notes = (0..60_000)
            .map(|i| {
                note(
                    i as f64 * 0.01,
                    55 + (i % 12) as u8,
                    (i % 3) as u16,
                    (i % 4) as u8,
                )
            })
            .collect();
        let mut predicate_count = 0usize;
        let mut lesson = Lesson::from_song_filtered(&s, |note| {
            predicate_count += 1;
            note.channel == 1 && note.pitch < 60
        })
        .unwrap();
        let mut reference = s.clone();
        reference
            .notes
            .retain(|note| note.channel == 1 && note.pitch < 60);
        let mut old = Lesson::from_song(&reference).unwrap();
        assert_eq!(old.track_count(), lesson.track_count());
        assert_eq!(old.steps_total(), lesson.steps_total());
        assert_eq!(old.expected(), lesson.expected());
        assert!(predicate_count <= 120_000);
        for _ in 0..old.track_count() {
            old.next_track(&reference);
            lesson.next_track_filtered(&s, |note| note.channel == 1 && note.pitch < 60);
            assert_eq!(old.steps_total(), lesson.steps_total());
            assert_eq!(old.expected(), lesson.expected());
        }
    }

    #[test]
    fn all_percussion_is_not_a_lesson() {
        assert!(Lesson::from_song(&song(vec![note(0., 36, 0, 9)])).is_none());
    }
    #[test]
    fn long_pause_inside_a_chord_does_not_merge_new_onsets() {
        let s = song(vec![
            note(0., 60, 0, 0),
            note(0.034, 64, 0, 0),
            note(0.036, 67, 0, 0),
        ]);
        let lesson = Lesson::from_song(&s).unwrap();
        assert_eq!(lesson.steps_total(), 2);
    }
}

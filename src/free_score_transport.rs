// SPDX-License-Identifier: AGPL-3.0-only
//! Score audition uses the existing audio worker, never a GTK note scheduler.
//! The live recorder and its rhythm accompaniment remain separate. The same
//! transport provides the metronome clock of the continuous capture, with a
//! one-measure count-in and input latency compensation.
use crate::free_score_capture::{Capture, Clock};
use crate::free_score_notation as nt;
use crate::{State, free_score, midi};
use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, TryRecvError};

pub(crate) struct Transport {
    /// Audio clock, including the count-in offset.
    pub position: f64,
    pub duration: f64,
    pub bpm: u32,
    source_clock: Option<SourceClock>,
    pub notes: Vec<midi::Note>,
    /// Immutable unmuted audition; a listening edit only changes its projection.
    unmuted: Option<midi::Song>,
    notation_part: Option<free_score::TrackId>,
    /// Count-in prepended to the score timeline, in seconds.
    pub offset: f64,
    ack: Option<Receiver<f64>>,
    capture_anchor: Option<f64>,
    looping: bool,
    started: std::time::Instant,
}
impl Transport {
    /// Score time in seconds (count-in excluded, may be negative).
    pub fn score_seconds(&self) -> f64 {
        self.position - self.offset
    }
    pub fn tick(&self) -> u32 {
        if let Some(clock) = &self.source_clock {
            return clock.tick(self.score_seconds()) as u32;
        }
        (self.score_seconds().max(self.capture_anchor.unwrap_or(0.)) * f64::from(self.bpm) / 60.
            * f64::from(nt::TPQ))
        .max(0.) as u32
    }
    /// Sixteenth index, kept for the MCP state contract.
    pub fn slot(&self) -> u32 {
        self.tick() / 6
    }
    pub fn active(&self) -> impl Iterator<Item = u8> + '_ {
        self.notes
            .iter()
            .filter(|n| n.start <= self.position && self.position < n.end)
            .map(|n| n.pitch)
    }
}

struct SourceClock {
    timeline: midi::TempoTimeline,
    ppq: u16,
}
impl SourceClock {
    fn tick(&self, seconds: f64) -> f64 {
        self.timeline.tick_at_seconds(seconds) * f64::from(nt::TPQ) / f64::from(self.ppq)
    }
    fn seconds(&self, tick: u32) -> f64 {
        self.timeline
            .seconds_at_tick(f64::from(tick) * f64::from(self.ppq) / f64::from(nt::TPQ))
    }
}
fn source_audition(
    editor: &free_score::Editor,
    bytes: &[u8],
) -> Result<(midi::Song, SourceClock), String> {
    let mut song = midi::parse(bytes, "Partition originale").map_err(|e| e.to_string())?;
    let timing = midi::score_timing_with_native(bytes, &song)
        .map_err(|e| e.to_string())?
        .0
        .ok_or("Division temporelle SMPTE non prise en charge")?;
    let clock = SourceClock {
        ppq: timing.ppq.max(1),
        timeline: midi::TempoTimeline::new(&timing),
    };
    if editor.click_track {
        let layout = editor.layout();
        for m in 0..layout.count() {
            let start = layout.start(m);
            if clock.seconds(start) >= song.duration {
                break;
            }
            let beat = nt::beat_len(layout.sigs[m]);
            for b in (0..layout.len(m)).step_by(beat as usize) {
                let at = clock.seconds(start + b);
                if at < song.duration {
                    let mut n = click(at, b == 0, song.duration);
                    n.track = song.tracks; // separate the metronome from all source parts
                    song.notes.push(n);
                }
            }
        }
        song.notes.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
    Ok((song, clock))
}
fn click(at: f64, accent: bool, until: f64) -> midi::Note {
    midi::Note {
        pitch: if accent { 75 } else { 56 },
        velocity: if accent { 80 } else { 55 },
        channel: 9,
        track: 0,
        start: at,
        end: (at + 0.055).min(until),
        source_order: None,
    }
}

/// Audition song. An optional click track or 4/4 rhythm never modifies the
/// exported data. With `count_in` (ticks), the score is shifted by one
/// measure of clicks and extended to the last measure for a capture.
fn audition_song(
    editor: &free_score::Editor,
    program: u8,
    count_in: Option<u32>,
) -> Result<(midi::Song, f64), String> {
    let bytes = editor.playback_midi(program).map_err(str::to_owned)?;
    let mut song = midi::parse(&bytes, "Partition libre").map_err(|e| e.to_string())?;
    let sec = |ticks: u32| f64::from(ticks) * 60. / f64::from(editor.bpm()) / f64::from(nt::TPQ);
    let layout = editor.layout();
    let offset = count_in.map_or(0., sec);
    let anchor = count_in.map_or(0, |_| layout.start(layout.measure_of(editor.cursor)));
    if count_in.is_some() {
        let start = sec(anchor);
        song.notes.retain(|n| n.end > start);
        for n in &mut song.notes {
            n.start = n.start.max(start) + offset;
            n.end += offset;
        }
        song.duration = offset + sec(layout.end());
    }
    if song.notes.is_empty() && count_in.is_none() {
        return Err("Partition vide".into());
    }
    if let Some(index) = editor.rhythm_style.filter(|_| count_in.is_none()) {
        if index >= 5 || !editor.all_common_time() {
            return Err("Motif incompatible avec la mesure 4/4".into());
        }
        let pattern = crate::free_play_styles::load(index)?;
        let factor = f64::from(crate::free_play_styles::BASE_BPM) / f64::from(editor.bpm());
        // Round up to a complete bar; the last drum release may precede the
        // actual end of the pattern. All styles here are explicitly 4/4.
        let bar = 4. * 60. / f64::from(crate::free_play_styles::BASE_BPM);
        let period = ((pattern.duration / bar - 1e-8).ceil().max(1.)) * bar * factor;
        if !period.is_finite() || period <= 0. {
            return Err("Durée du motif invalide".into());
        }
        let repeats = (song.duration / period).ceil().min(256.) as usize;
        for i in 0..repeats {
            let origin = i as f64 * period;
            for n in &pattern.notes {
                let start = origin + n.start * factor;
                let end = (origin + n.end * factor).min(song.duration);
                if n.channel == 9 && start < end {
                    song.notes.push(midi::Note {
                        start,
                        end,
                        source_order: None,
                        ..n.clone()
                    });
                }
            }
        }
    } else if editor.click_track || count_in.is_some() {
        if let Some(ci) = count_in {
            let beat = nt::beat_len(layout.sigs[layout.measure_of(editor.cursor)]);
            for b in (0..ci).step_by(beat as usize) {
                song.notes
                    .push(click(sec(anchor + b), b == 0, song.duration));
            }
        }
        let horizon = if count_in.is_some() {
            layout.end()
        } else {
            editor.end_tick()
        };
        for m in 0..layout.count() {
            let start = layout.start(m);
            if start >= horizon {
                break;
            }
            if start < anchor {
                continue;
            }
            let beat = nt::beat_len(layout.sigs[m]);
            for b in (0..layout.len(m)).step_by(beat as usize) {
                if start + b >= horizon {
                    break;
                }
                let at = offset + sec(start + b);
                if at < song.duration {
                    song.notes.push(click(at, b == 0, song.duration));
                }
            }
        }
    }
    song.notes.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok((song, offset))
}

impl State {
    pub(crate) fn toggle_free_score_transport(&mut self, beginning: bool) {
        if self.free_session.free_score_transport.is_some() {
            self.stop_free_score_transport(!beginning);
            if !beginning {
                return;
            }
        }
        self.start_free_score_transport(beginning, false);
    }
    fn start_free_score_transport(&mut self, beginning: bool, capture: bool) -> bool {
        if !self.free_score_visible()
            || self.free_session.free_recorder.recording()
            || !self.pressed.is_empty()
            || !self.midi_pressed.is_empty()
        {
            self.score_refusal(
                "Arrêtez l’enregistrement et relâchez les touches avant la lecture.",
                None,
            );
            return false;
        }
        let Some(audio) = self.audio_state.synth.as_ref().filter(|s| !s.failed()) else {
            self.score_refusal("Service audio indisponible.", None);
            return false;
        };
        let program = self.audio_state.global_instrument.effective(0, false);
        let layout = self.free_session.free_score.layout();
        let from = if capture {
            layout.start(layout.measure_of(self.free_session.free_score.cursor))
        } else {
            self.free_session.free_score.cursor
        };
        let count_in = capture.then(|| layout.len(layout.measure_of(from)));
        let editor = &self.free_session.free_score;
        // A capture or explicit accompaniment is a notation operation. The
        // original reference is otherwise used without quantizing its notes.
        let reference = if capture || editor.rhythm_style.is_some() {
            Ok(None)
        } else if let Some(bytes) = editor.source_playback() {
            Ok(Some(bytes.to_vec()))
        } else if editor.playback_mode == free_score::PlaybackMode::Auto {
            crate::free_score_tracks::edited_midi(editor.score()).map_err(str::to_owned)
        } else {
            Ok(None)
        };
        let reference = match reference {
            Ok(v) => v,
            Err(e) => {
                self.score_refusal(&e, None);
                return false;
            }
        };
        let original = reference.is_some();
        let result = if let Some(bytes) = reference {
            source_audition(editor, &bytes).map(|(song, clock)| (song, 0., Some(clock)))
        } else {
            audition_song(editor, program, count_in).map(|(song, offset)| (song, offset, None))
        };
        let (mut song, offset, source_clock) = match result {
            Ok(s) => s,
            Err(e) => {
                self.score_refusal(&e, None);
                return false;
            }
        };
        let notation_part = (!original && !capture)
            .then_some(editor.score().active_track)
            .flatten();
        let unmuted = (!capture && (original || notation_part.is_some())).then(|| song.clone());
        if original {
            crate::free_score_tracks::filter_audition(editor, &mut song);
        } else if notation_part
            .is_some_and(|id| editor.score().tracks.get(&id).is_some_and(|t| t.muted))
        {
            song.notes.retain(|n| n.channel == 9);
        }
        let bpm = editor.bpm();
        let sec = |t: u32| {
            source_clock.as_ref().map_or_else(
                || f64::from(t) * 60. / f64::from(bpm) / f64::from(nt::TPQ),
                |clock| clock.seconds(t),
            )
        };
        let start = if capture {
            sec(from)
        } else if beginning || sec(from) >= song.duration {
            0.
        } else {
            sec(from)
        };
        let capture_anchor = capture.then(|| sec(from));
        self.free_rhythm.free_beat_style = None;
        self.free_session.free_score.cancel_pending();
        let notes = song
            .notes
            .iter()
            .filter(|n| n.channel != 9)
            .cloned()
            .collect();
        let duration = song.duration;
        let looping = self.free_session.free_score.looping && !capture;
        let (song, mask, prepared) = if original {
            crate::clean_expression::project(
                self.audio_state.clean_expression_global.0,
                self.audio_state.global_instrument.project((song, 0, false)),
            )
        } else {
            self.audio_state.global_instrument.project((song, 1, false))
        };
        audio.pause();
        audio.load_projection(song, mask, prepared);
        audio.speed(1.);
        audio.loop_playback(looping);
        audio.loop_delay(0);
        // Existing metronome settings are not altered. The audition's click
        // track is explicitly embedded in the temporary playback projection.
        audio.metronome_grid(crate::metronome::Grid::default());
        audio.seek(start);
        audio.play();
        let ack = audio.position_barrier();
        self.free_session.free_score_transport = Some(Transport {
            position: start,
            duration,
            bpm,
            source_clock,
            notes,
            unmuted,
            notation_part,
            offset,
            ack: Some(ack),
            capture_anchor,
            looping,
            started: std::time::Instant::now(),
        });
        self.message = if capture {
            "Capture : une mesure de décompte, puis jouez".into()
        } else if original && self.free_session.free_score.source_playback().is_none() {
            "Lecture multipiste".into()
        } else if original {
            "Lecture originale".into()
        } else {
            "Lecture de la partition modifiée".into()
        };
        true
    }
    /// Reuse the library's live replacement request; the audio worker
    /// restores channel state and held notes at its current position.
    pub(crate) fn refresh_score_audibility(&mut self) {
        let Some(t) = self.free_session.free_score_transport.as_mut() else {
            return;
        };
        let Some(mut song) = t.unmuted.clone() else {
            return;
        };
        let Some(audio) = self.audio_state.synth.as_ref().filter(|a| !a.failed()) else {
            return;
        };
        let source = t.source_clock.is_some();
        let editor = &self.free_session.free_score;
        if source {
            crate::free_score_tracks::filter_audition(editor, &mut song);
        } else if t
            .notation_part
            .is_some_and(|id| editor.score().tracks.get(&id).is_some_and(|p| p.muted))
        {
            song.notes.retain(|n| n.channel == 9);
        }
        t.notes = song
            .notes
            .iter()
            .filter(|n| n.channel != 9)
            .cloned()
            .collect();
        let (song, mask, prepared) = if source {
            crate::clean_expression::project(
                self.audio_state.clean_expression_global.0,
                self.audio_state.global_instrument.project((song, 0, false)),
            )
        } else {
            self.audio_state.global_instrument.project((song, 1, false))
        };
        audio.replace_projection(song, mask, prepared);
        t.ack = Some(audio.position_barrier());
        t.started = std::time::Instant::now();
    }
    pub(crate) fn score_is_notation_audition(&self) -> bool {
        self.free_session
            .free_score_transport
            .as_ref()
            .is_some_and(|t| t.source_clock.is_none())
    }
    pub(crate) fn refresh_score_mix(&mut self) {
        if self.score_is_notation_audition() {
            self.stop_free_score_transport(true);
            return;
        }
        if self
            .free_session
            .free_score_transport
            .as_ref()
            .is_none_or(|t| t.unmuted.is_none())
        {
            return;
        }
        let editor = &self.free_session.free_score;
        let bytes = editor
            .source_playback()
            .map(|b| b.to_vec())
            .map(Ok)
            .unwrap_or_else(|| {
                crate::free_score_tracks::edited_midi(editor.score())
                    .and_then(|b| b.ok_or("Document MIDI illisible"))
            });
        let result = bytes
            .map_err(str::to_owned)
            .and_then(|b| source_audition(editor, &b));
        match result {
            Ok((song, clock))
                if self
                    .free_session
                    .free_score_transport
                    .as_ref()
                    .is_some_and(|t| t.duration == song.duration) =>
            {
                let t = self.free_session.free_score_transport.as_mut().unwrap();
                t.unmuted = Some(song);
                t.source_clock = Some(clock);
                self.refresh_score_audibility();
            }
            Ok(_) => self.stop_free_score_transport(true),
            Err(e) => {
                self.stop_free_score_transport(true);
                self.score_refusal(&e, None);
            }
        }
    }
    pub(crate) fn stop_free_score_transport(&mut self, resume_cursor: bool) {
        if self.free_session.free_score.capture.is_some() {
            self.finish_free_score_capture();
        }
        let Some(t) = self.free_session.free_score_transport.take() else {
            return;
        };
        if let Some(audio) = &self.audio_state.synth {
            audio.pause();
            audio.loop_playback(false);
            audio.speed(self.transport_clock.speed);
            audio.loop_delay(self.loop_state.loop_settings.delay);
            audio.metronome_grid(crate::metronome::Grid::default());
        }
        if resume_cursor && t.offset == 0. {
            self.free_session.free_score.select(t.tick());
        }
        if !self.message.starts_with("Capture") {
            self.message = "Lecture de la partition arrêtée".into();
        }
    }
    /// Score time (ticks) of an input event for the running capture.
    fn free_score_capture_ticks(&mut self, attack: bool) -> Option<f64> {
        let transport = self
            .free_session
            .free_score_transport
            .as_ref()
            .and_then(|t| {
                if t.ack.is_some() {
                    return None;
                }
                let time = self
                    .audio_state
                    .synth
                    .as_ref()
                    .map_or(t.position, |a| a.position().clamp(0., t.duration))
                    - t.offset;
                if t.capture_anchor.is_some_and(|anchor| time < anchor) {
                    None
                } else {
                    Some(time)
                }
            });
        let latency = f64::from(self.free_session.free_score.latency_ms) / 1000.;
        self.free_session.free_score.capture.as_mut()?.ticks(
            std::time::Instant::now(),
            transport,
            latency,
            attack,
        )
    }
    /// Start or stop the continuous real-time capture. With audio, the
    /// capture follows a metronome after a one-measure count-in; without
    /// audio it starts at the first key, placed at the cursor.
    pub(crate) fn toggle_free_score_capture(&mut self) {
        if self.free_session.free_score.capture.is_some() {
            self.stop_free_score_transport(false);
            self.finish_free_score_capture();
            return;
        }
        if self.free_session.free_recorder.recording() {
            self.score_refusal(
                "Arrêtez l’enregistrement avant la saisie de partition.",
                None,
            );
            return;
        }
        self.stop_free_score_transport(false);
        self.free_session.free_score.cancel_pending();
        let bpm = self.free_session.free_score.bpm();
        if self.audio_state.synth.as_ref().is_some_and(|s| !s.failed()) {
            if self.start_free_score_transport(false, true) {
                self.free_session.free_score.capture = Some(Capture::new(Clock::Transport, bpm));
            }
            return;
        }
        let anchor = f64::from(self.free_session.free_score.cursor);
        self.free_session.free_score.capture = Some(Capture::new(
            Clock::Free {
                origin: None,
                anchor,
            },
            bpm,
        ));
        self.message = "Capture sans métronome : elle commence à la première touche".into();
    }
    pub(crate) fn finish_free_score_capture(&mut self) {
        let at = self.free_score_capture_ticks(false);
        let Some(cap) = self.free_session.free_score.capture.take() else {
            return;
        };
        let at = at.unwrap_or(0.);
        let raw = cap.finish(at);
        self.message = match self.free_session.free_score.commit_capture(raw) {
            Ok(r) => format!(
                "Capture quantifiée : {} notes{}{}",
                r.placed,
                if r.triplet_windows > 0 {
                    format!(", {} temps en triolets", r.triplet_windows)
                } else {
                    String::new()
                },
                if r.dropped + r.shortened > 0 {
                    format!(", {} ajustées", r.dropped + r.shortened)
                } else {
                    String::new()
                }
            ),
            Err(e) => format!("Capture : {e}"),
        };
    }
    pub(crate) fn free_score_capture_attack(&mut self, pitch: u8, velocity: u8) {
        if let Some(at) = self.free_score_capture_ticks(true)
            && let Some(c) = &mut self.free_session.free_score.capture
        {
            c.attack(pitch, velocity, at);
        }
    }
    pub(crate) fn free_score_capture_sync(&mut self) {
        let held: BTreeSet<u8> = self
            .pressed
            .iter()
            .map(|&(_, p)| p)
            .chain(
                self.midi_pressed
                    .iter()
                    .filter(|&&(ch, _)| {
                        ch != 9 && !crate::synth::EXTERNAL_PERCUSSION_LANES.contains(&ch)
                    })
                    .map(|&(_, p)| p),
            )
            .collect();
        let pedal =
            self.free_session.free_score.sustain && !self.midi_input_state.midi_sustain.is_empty();
        let Some(at) = self.free_score_capture_ticks(false) else {
            return;
        };
        if let Some(c) = &mut self.free_session.free_score.capture {
            c.sync(&held, pedal, at);
        }
    }
    pub(crate) fn tick_free_score_transport(&mut self) -> bool {
        if self.free_session.free_score_transport.is_none() {
            return false;
        }
        if !self.free_score_visible()
            || self.free_session.free_recorder.recording()
            || self.audio_state.synth.as_ref().is_none_or(|a| a.failed())
        {
            self.stop_free_score_transport(false);
            return true;
        }
        let audio = self.audio_state.synth.as_ref().unwrap();
        let t = self.free_session.free_score_transport.as_mut().unwrap();
        let first = t.ack.is_some();
        if let Some(ack) = &t.ack {
            match ack.try_recv() {
                Ok(_) => {
                    t.ack = None;
                }
                Err(TryRecvError::Empty) if t.started.elapsed().as_secs() < 5 => return true,
                _ => {
                    self.stop_free_score_transport(false);
                    self.message = "Lecture : absence de confirmation audio".into();
                    return true;
                }
            }
        }
        let old = t.position;
        t.position = audio.position().clamp(0., t.duration);
        let now = t.position;
        let wrapped = t.looping && now < old;
        let attacks: Vec<_> = t
            .notes
            .iter()
            .filter(|n| {
                (first && n.start <= now && n.end > old)
                    || (n.start > old && n.start <= now)
                    || (wrapped && (n.start > old || n.start <= now))
            })
            .map(|n| {
                (
                    n.pitch,
                    n.velocity,
                    if wrapped {
                        0.
                    } else {
                        (now - n.start).clamp(0., 0.2)
                    },
                )
            })
            .collect();
        let finished = !t.looping && now >= t.duration;
        for (p, v, age) in attacks {
            self.cinema_manual_attack(p, v, age);
        }
        if finished {
            self.stop_free_score_transport(false);
            if !self.message.starts_with("Capture") {
                self.message = "Fin de la partition".into();
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn verify_reference(bytes: &[u8], name: &str) {
        let expected = midi::parse(bytes, name).unwrap();
        let mut e = free_score::Editor::default();
        e.import_bytes(bytes, name).unwrap();
        let generated = audition_song(&e, 0, None).unwrap().0;
        let (actual, clock) = source_audition(&e, e.source_playback().unwrap()).unwrap();
        assert_eq!(actual.notes, expected.notes);
        assert_eq!(actual.commands, expected.commands);
        assert_eq!(actual.duration, expected.duration);
        for n in &expected.notes {
            let t = clock.tick(n.start);
            let back = clock
                .timeline
                .seconds_at_tick(t * f64::from(clock.ppq) / f64::from(nt::TPQ));
            assert!((back - n.start).abs() < 1e-8);
        }
        let doc = e.score().document();
        let decoded = free_score::Score::from_document(&doc).unwrap();
        assert_eq!(&decoded, e.score());
        e.replace_score(decoded, None);
        assert_eq!(e.source_playback(), Some(bytes));
        let original = e.score().clone();
        e.adjust_bpm(5);
        assert!(e.source_playback().is_none());
        e.cycle_playback_mode();
        assert_eq!(e.source_playback(), Some(bytes));
        e.cycle_playback_mode();
        assert!(e.source_playback().is_none());
        e.cycle_playback_mode();
        e.undo();
        assert_eq!(&original, e.score());
        assert_eq!(e.source_playback(), Some(bytes));
        println!(
            "{name}: original {} notes {:.6}s; notation {} notes {:.6}s; reference {} notes {:.6}s, {} commands identical",
            expected.notes.len(),
            expected.duration,
            generated.notes.len(),
            generated.duration,
            actual.notes.len(),
            actual.duration,
            actual.commands.len()
        );
    }
    #[test]
    fn original_audition_preserves_timing_channels_and_tempo_changes_through_save_and_undo() {
        // Off-grid notes, program and control changes, two tempos and percussion.
        let track = [
            0, 0xff, 0x51, 3, 7, 0xa1, 0x20, 0, 0xc0, 12, 0, 0xb0, 10, 32, 5, 0x90, 60, 90, 0x81,
            0x4f, 0x80, 60, 0, 0, 0xff, 0x51, 3, 0x0b, 0x71, 0xb0, 11, 0x91, 67, 81, 3, 0x99, 36,
            100, 47, 0x89, 36, 0, 0x81, 0x23, 0x81, 67, 0, 0, 0xff, 0x2f, 0,
        ];
        let mut smf = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
        smf.extend((track.len() as u32).to_be_bytes());
        smf.extend(track);
        verify_reference(&smf, "multi-tempo.mid");
    }
    /// Optional local qualification against a supplied user-owned fixture.
    #[test]
    fn original_audition_local_retro_fixture() {
        let Ok(path) = std::env::var("SYNTHESIS_TEST_RETRO_TIMING_FILE") else {
            return;
        };
        let path = std::path::Path::new(&path);
        let source = retro_midi::read_file(path).unwrap();
        let bytes = crate::retro_input::convert_bytes(path, &source, Default::default()).unwrap();
        verify_reference(&bytes, path.file_name().unwrap().to_str().unwrap());
    }
    #[test]
    fn click_track_stops_at_score_end_and_capture_count_in_starts_at_selected_measure() {
        let mut e = free_score::Editor::default();
        e.toggle(60, 90).unwrap();
        e.click_track = true;
        let (song, _) = audition_song(&e, 0, None).unwrap();
        assert_eq!(song.notes.iter().filter(|n| n.channel == 9).count(), 1);
        assert!(
            song.notes
                .iter()
                .all(|n| n.start < n.end && n.end <= song.duration)
        );
        e.select(96);
        e.cycle_signature().unwrap();
        e.toggle(72, 90).unwrap();
        let (song, offset) = audition_song(&e, 0, Some(72)).unwrap();
        let anchor = 96. * 60. / 100. / 24.;
        assert!((offset - 1.8).abs() < 1e-9);
        let count_in: Vec<_> = song
            .notes
            .iter()
            .filter(|n| n.start >= anchor - 1e-9 && n.start < anchor + offset - 1e-9)
            .collect();
        assert_eq!(count_in.len(), 3);
        assert!(count_in.iter().all(|n| n.channel == 9));
        assert!(!song.notes.iter().any(|n| n.pitch == 60 && n.channel != 9));
        assert!(
            song.notes
                .iter()
                .any(|n| n.pitch == 72 && (n.start - anchor - offset).abs() < 1e-6)
        );
    }
}

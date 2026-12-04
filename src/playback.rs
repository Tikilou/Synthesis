// SPDX-License-Identifier: AGPL-3.0-only
//! Timeline-driven SMF player. Handles every note edge even when one GUI frame spans
//! multiple MIDI events, plus seeking, repeated notes and per-channel controls.
//!
//! It deliberately contains no GTK or audio-system dependencies, so real songs and
//! transport corner cases can be tested deterministically.
use crate::midi::{Command, Song};
use std::collections::HashMap;

pub const MIN_POSITION: f64 = -60.;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Reset,
    /// Temporary patch selection used only for audible voice reconstruction
    /// during seek; never send it when repositioning paused playback.
    RestoreProgram {
        channel: u8,
        program: u8,
    },
    /// Temporary Bank Select state used only while rebuilding an old voice.
    RestoreBank {
        channel: u8,
        msb: u8,
        lsb: u8,
    },
    NoteOn {
        channel: u8,
        pitch: u8,
        velocity: u8,
    },
    NoteOff {
        channel: u8,
        pitch: u8,
    },
    Command(Command),
}

/// Note-aware actions for the local FluidSynth backend. Standard MIDI actions
/// remain grouped by channel/key for external devices, which have no note ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SynthAction {
    Reset,
    RestoreProgram {
        channel: u8,
        program: u8,
    },
    RestoreBank {
        channel: u8,
        msb: u8,
        lsb: u8,
    },
    NoteOn {
        note_id: usize,
        channel: u8,
        pitch: u8,
        velocity: u8,
    },
    NoteOff {
        note_id: usize,
        channel: u8,
        pitch: u8,
    },
    Command(Command),
}

pub(crate) struct TimelineOutput {
    pub midi: Vec<Action>,
    pub synth: Vec<SynthAction>,
}

impl TimelineOutput {
    fn empty() -> Self {
        Self {
            midi: Vec::new(),
            synth: Vec::new(),
        }
    }
}
#[derive(Debug, Clone)]
struct Event {
    at: f64,
    sequence: usize,
    /// Original MIDI source order, when the action comes from an SMF.
    source_order: Option<u64>,
    action: Action,
    // Internal identity only: distinguish overlapping notes with equal key/channel.
    note_id: Option<usize>,
    // Invalid or zero-length notes need their release after their attack.
    instant_release: bool,
}
impl Event {
    fn dispatch_key(&self) -> crate::native_dispatch::Key {
        match &self.action {
            Action::NoteOn {
                channel,
                pitch,
                velocity,
            } => (0x90 | channel, *pitch, *velocity),
            Action::NoteOff { channel, pitch } => (0x80 | channel, *pitch, 0),
            Action::Command(c) => match c {
                Command::Program { channel, program } => (0xc0 | channel, *program, 0),
                Command::Controller {
                    channel,
                    controller,
                    value,
                } => (0xb0 | channel, *controller, *value),
                Command::KeyPressure {
                    channel,
                    key,
                    value,
                } => (0xa0 | channel, *key, *value),
                Command::ChannelPressure { channel, value } => (0xd0 | channel, *value, 0),
                Command::PitchBend { channel, value } => {
                    let raw = (i32::from(*value) + 8192) as u16;
                    (0xe0 | channel, (raw & 127) as u8, (raw >> 7) as u8)
                }
                Command::SystemExclusive { .. } => (0xf0, 0, 0),
            },
            _ => (0, 0, 0),
        }
    }

    fn priority(&self) -> u8 {
        match self.action {
            Action::NoteOff { .. } if self.instant_release => 3,
            Action::NoteOff { .. } => 0,
            Action::Command(_) => 1,
            Action::NoteOn { .. } => 2,
            Action::RestoreProgram { .. } => 4,
            Action::RestoreBank { .. } => 4,
            Action::Reset => 5,
        }
    }
}
#[derive(Debug, Clone, Copy)]
struct Voice {
    note_id: usize,
    velocity: u8,
    // Program at attack time; later program changes do not retimbre this voice.
    program: u8,
    bank: [u8; 2],
}
#[derive(Debug, Clone, Default)]
struct Held {
    // Distinct source notes grouped by a common external MIDI channel/pitch.
    notes: Vec<Voice>,
}
#[derive(Clone, Copy)]
struct PatchState {
    programs: [u8; 16],
    active_banks: [[u8; 2]; 16],
    selected_banks: [[u8; 2]; 16],
}
/// Recreate a held or pedal-sustained note with its attack-time patch.
///
/// A program change on a MIDI channel affects new voices, not the already
/// sounding voices. Return to the current channel program after restoration.
fn restore_voice(
    output: &mut Vec<Action>,
    patch: &mut PatchState,
    channel: u8,
    pitch: u8,
    voice: Voice,
    released: bool,
) {
    let index = usize::from(channel);
    if let Some(bank) = patch.selected_banks.get_mut(index)
        && *bank != voice.bank
    {
        output.push(Action::RestoreBank {
            channel,
            msb: voice.bank[0],
            lsb: voice.bank[1],
        });
        *bank = voice.bank;
    }
    if let Some(program) = patch.programs.get_mut(index)
        && (*program != voice.program || patch.active_banks[index] != voice.bank)
    {
        output.push(Action::RestoreProgram {
            channel,
            program: voice.program,
        });
        *program = voice.program;
        patch.active_banks[index] = voice.bank;
    }
    output.push(Action::NoteOn {
        channel,
        pitch,
        velocity: voice.velocity,
    });
    if released {
        output.push(Action::NoteOff { channel, pitch });
    }
}

fn restore_synth_voice(
    output: &mut Vec<SynthAction>,
    patch: &mut PatchState,
    channel: u8,
    pitch: u8,
    voice: Voice,
    released: bool,
) {
    let index = usize::from(channel);
    if patch.selected_banks[index] != voice.bank {
        output.push(SynthAction::RestoreBank {
            channel,
            msb: voice.bank[0],
            lsb: voice.bank[1],
        });
        patch.selected_banks[index] = voice.bank;
    }
    if patch.programs[index] != voice.program || patch.active_banks[index] != voice.bank {
        output.push(SynthAction::RestoreProgram {
            channel,
            program: voice.program,
        });
        patch.programs[index] = voice.program;
        patch.active_banks[index] = voice.bank;
    }
    output.push(SynthAction::NoteOn {
        note_id: voice.note_id,
        channel,
        pitch,
        velocity: voice.velocity,
    });
    if released {
        output.push(SynthAction::NoteOff {
            note_id: voice.note_id,
            channel,
            pitch,
        });
    }
}

fn restore_synth_patch(output: &mut Vec<SynthAction>, patch: &mut PatchState, state: PatchState) {
    for channel in 0..16 {
        let active_bank = state.active_banks[channel];
        let current_program = state.programs[channel];
        if patch.active_banks[channel] != active_bank || patch.programs[channel] != current_program
        {
            if patch.selected_banks[channel] != active_bank {
                output.push(SynthAction::RestoreBank {
                    channel: channel as u8,
                    msb: active_bank[0],
                    lsb: active_bank[1],
                });
                patch.selected_banks[channel] = active_bank;
            }
            output.push(SynthAction::RestoreProgram {
                channel: channel as u8,
                program: current_program,
            });
            patch.active_banks[channel] = active_bank;
            patch.programs[channel] = current_program;
        }
        let selected_bank = state.selected_banks[channel];
        if patch.selected_banks[channel] != selected_bank {
            output.push(SynthAction::RestoreBank {
                channel: channel as u8,
                msb: selected_bank[0],
                lsb: selected_bank[1],
            });
            patch.selected_banks[channel] = selected_bank;
        }
    }
}

/// Whether a complete non-real-time universal SysEx packet selects GM or GM2
/// mode. The MIDI payload stored by the SMF parser excludes F0 and may retain
/// the terminating F7 byte.
pub(crate) fn is_gm_system_on(status: u8, data: &[u8]) -> bool {
    if status != 0xf0 {
        return false;
    }
    let body = data.strip_suffix(&[0xf7]).unwrap_or(data);
    matches!(body, [0x7e, device, 0x09, 0x01 | 0x03] if *device <= 0x7f)
}
#[derive(Clone)]
pub struct Timeline {
    events: std::sync::Arc<Vec<Event>>,
    prepared_frames: bool,
    next: usize,
    position: f64,
    active: HashMap<(u8, u8), Held>,
    // FluidSynth replaces the held key identity when the same key is struck
    // again, while it may keep the older sample sounding through release.
    synth_active: HashMap<(u8, u8), Voice>,
    // Effective local voices released into CC64 sustain, keyed separately from
    // the MIDI-logical notes retained for external routing.
    synth_sustained: HashMap<(u8, u8), Vec<Voice>>,
    // Key releases while CC64 is down continue sounding in the synthesizer.
    sustained: HashMap<(u8, u8), Vec<Voice>>,
    pedal_down: [bool; 16],
    programs: [u8; 16],
    // CC0/CC32 prepare a bank; ProgramChange activates it for new voices.
    banks: [[u8; 2]; 16],
    active_banks: [[u8; 2]; 16],
    duration: f64,
}
impl Timeline {
    pub fn new(song: &Song) -> Self {
        Self::with_prepared_frames(song, false)
    }

    /// The caller must supply an authenticated normalized projection with
    /// track-major source serials and independent channels. Do not infer
    /// that provenance from ordinary SMF source-order numbers.
    pub(crate) fn with_prepared_frames(song: &Song, authenticated: bool) -> Self {
        let mut events = Vec::with_capacity(song.notes.len() * 2 + song.commands.len());
        for (note_id, note) in song.notes.iter().enumerate() {
            let channel = note.channel;
            let pitch = note.pitch;
            let velocity = note.velocity;
            let sequence = events.len();
            events.push(Event {
                at: note.start,
                sequence,
                instant_release: false,
                source_order: note.source_order.map(|(onset, _)| onset),
                note_id: Some(note_id),
                action: Action::NoteOn {
                    channel,
                    pitch,
                    velocity,
                },
            });
            let sequence = events.len();
            events.push(Event {
                at: note.end.max(note.start),
                sequence,
                instant_release: note.end <= note.start,
                source_order: note.source_order.and_then(|(_, release)| release),
                note_id: Some(note_id),
                action: Action::NoteOff { channel, pitch },
            });
        }
        for command in &song.commands {
            let sequence = events.len();
            events.push(Event {
                at: command.at,
                sequence,
                instant_release: false,
                source_order: command.source_order,
                note_id: None,
                action: Action::Command(command.command.clone()),
            });
        }
        let prepared_frames = authenticated
            && events.iter().all(|event| event.source_order.is_some())
            && crate::native_dispatch::lossless_for_any_frame(
                events.iter().map(Event::dispatch_key),
            );
        let has_source_order = events.iter().any(|event| event.source_order.is_some());
        events.sort_by(|a, b| {
            // Handle SysEx resets so that they
            // precede all other events at the same timestamp. Keep that
            // documented exception even when the SMF source order differs.
            let sysex_first = |event: &Event| {
                matches!(
                    event.action,
                    Action::Command(Command::SystemExclusive { .. })
                )
            };
            // Locally created commands must initialize channels before attacks
            // at the same instant. For manually built songs, retain the
            // original NoteOff -> command -> NoteOn fallback ordering.
            let class = |event: &Event| match (has_source_order, event.source_order) {
                (true, None) if matches!(event.action, Action::Command(_)) => 0u8,
                (true, Some(_)) => 1,
                (true, None) => 2,
                (false, _) => 0,
            };
            a.at.total_cmp(&b.at)
                .then_with(|| sysex_first(b).cmp(&sysex_first(a)))
                .then_with(|| class(a).cmp(&class(b)))
                .then_with(|| match (a.source_order, b.source_order) {
                    (Some(left), Some(right)) => left.cmp(&right),
                    (None, None) => a.priority().cmp(&b.priority()),
                    _ => std::cmp::Ordering::Equal,
                })
                .then_with(|| a.sequence.cmp(&b.sequence))
        });
        // A chronological reconstruction must see precisely the same
        // event order on each independent channel as every possible frame.
        // Reject repeated release serials or a normalization anomaly rather
        // than letting a reordered batch change the channel's patch state.
        let mut last_order = [None; 16];
        let prepared_frames = prepared_frames
            && events.iter().all(|event| {
                if !event.at.is_finite() {
                    return false;
                }
                let channel = (event.dispatch_key().0 & 15) as usize;
                let serial = event.source_order.expect("checked above");
                last_order[channel]
                    .replace(serial)
                    .is_none_or(|old| old < serial)
            });
        Self {
            events: std::sync::Arc::new(events),
            prepared_frames,
            next: 0,
            position: 0.,
            active: HashMap::new(),
            synth_active: HashMap::new(),
            synth_sustained: HashMap::new(),
            sustained: HashMap::new(),
            pedal_down: [false; 16],
            programs: [0; 16],
            banks: [[0; 2]; 16],
            active_banks: [[0; 2]; 16],
            duration: song.duration,
        }
    }
    #[cfg(test)]
    pub(crate) fn uses_prepared_frames(&self) -> bool {
        self.prepared_frames
    }
    #[cfg(test)]
    pub fn active(&self) -> impl Iterator<Item = (u8, u8)> + '_ {
        self.active.keys().copied()
    }
    #[cfg(test)]
    pub fn active_count(&self, channel: u8, pitch: u8) -> usize {
        self.active
            .get(&(channel, pitch))
            .map_or(0, |held| held.notes.len())
    }
    pub fn position(&self) -> f64 {
        self.position
    }

    fn apply(&mut self, event: &Event, output: &mut TimelineOutput) {
        match &event.action {
            Action::NoteOn {
                channel,
                pitch,
                velocity,
            } => {
                let held = self.active.entry((*channel, *pitch)).or_default();
                let voice = Voice {
                    note_id: event.note_id.expect("note event must have an identity"),
                    velocity: *velocity,
                    program: self
                        .programs
                        .get(usize::from(*channel))
                        .copied()
                        .unwrap_or(0),
                    bank: self
                        .active_banks
                        .get(usize::from(*channel))
                        .copied()
                        .unwrap_or([0; 2]),
                };
                held.notes.push(voice);
                self.synth_sustained.remove(&(*channel, *pitch));
                self.synth_active.insert((*channel, *pitch), voice);
                // Re-strike repeated notes, including a new attack on top of a held note.
                output.midi.push(event.action.clone());
                output.synth.push(SynthAction::NoteOn {
                    note_id: voice.note_id,
                    channel: *channel,
                    pitch: *pitch,
                    velocity: *velocity,
                });
            }
            Action::NoteOff { channel, pitch } => {
                if let Some(held) = self.active.get_mut(&(*channel, *pitch)) {
                    let note_id = event.note_id.expect("note event must have an identity");
                    if let Some(index) =
                        held.notes.iter().position(|voice| voice.note_id == note_id)
                    {
                        let released = held.notes.remove(index);
                        let synth_voice_ended = self
                            .synth_active
                            .get(&(*channel, *pitch))
                            .is_some_and(|voice| voice.note_id == note_id);
                        if synth_voice_ended {
                            self.synth_active.remove(&(*channel, *pitch));
                            if *channel != 9
                                && self.pedal_down.get(usize::from(*channel)) == Some(&true)
                            {
                                self.synth_sustained
                                    .entry((*channel, *pitch))
                                    .or_default()
                                    .push(released);
                            }
                        }
                        output.synth.push(SynthAction::NoteOff {
                            note_id,
                            channel: *channel,
                            pitch: *pitch,
                        });
                        if held.notes.is_empty() {
                            self.active.remove(&(*channel, *pitch));
                            if *channel != 9
                                && self.pedal_down.get(usize::from(*channel)) == Some(&true)
                            {
                                self.sustained
                                    .entry((*channel, *pitch))
                                    .or_default()
                                    .push(released);
                            }
                            output.midi.push(event.action.clone());
                        }
                    }
                }
            }
            Action::Command(command) => {
                if let Command::SystemExclusive { status, data } = command
                    && is_gm_system_on(*status, data)
                {
                    self.programs = [0; 16];
                    self.banks = [[0; 2]; 16];
                    self.active_banks = [[0; 2]; 16];
                    self.pedal_down = [false; 16];
                    self.sustained.clear();
                    self.synth_sustained.clear();
                }
                if let Command::Program { channel, program } = command {
                    let index = usize::from(*channel);
                    if let Some(slot) = self.programs.get_mut(index) {
                        *slot = *program;
                        self.active_banks[index] = self.banks[index];
                    }
                }
                if let Command::Controller {
                    channel,
                    controller,
                    value,
                } = command
                {
                    if let Some(bank) = self.banks.get_mut(usize::from(*channel)) {
                        match controller {
                            0 => bank[0] = *value,
                            32 => bank[1] = *value,
                            _ => {}
                        }
                    }
                    match controller {
                        64 => {
                            if let Some(down) = self.pedal_down.get_mut(usize::from(*channel)) {
                                *down = *value >= 64;
                                if !*down {
                                    self.sustained.retain(|(ch, _), _| ch != channel);
                                    self.synth_sustained.retain(|(ch, _), _| ch != channel);
                                }
                            }
                        }
                        120 => {
                            self.active.retain(|(ch, _), _| ch != channel);
                            self.synth_active.retain(|(ch, _), _| ch != channel);
                            self.sustained.retain(|(ch, _), _| ch != channel);
                            self.synth_sustained.retain(|(ch, _), _| ch != channel);
                        }
                        121 => {
                            if let Some(down) = self.pedal_down.get_mut(usize::from(*channel)) {
                                *down = false;
                            }
                            self.sustained.retain(|(ch, _), _| ch != channel);
                            self.synth_sustained.retain(|(ch, _), _| ch != channel);
                        }
                        123..=127 => {
                            // Channel modes release pressed keys but honor sustain.
                            let pedal = self.pedal_down.get(usize::from(*channel)) == Some(&true);
                            if pedal {
                                let local = self
                                    .synth_active
                                    .iter()
                                    .filter(|((ch, _), _)| ch == channel)
                                    .map(|(&(ch, pitch), &voice)| ((ch, pitch), voice))
                                    .collect::<Vec<_>>();
                                for (key, voice) in local {
                                    self.synth_sustained.entry(key).or_default().push(voice);
                                }
                            }
                            self.active.retain(|(ch, pitch), held| {
                                if ch == channel {
                                    if pedal && *ch != 9 {
                                        self.sustained
                                            .entry((*ch, *pitch))
                                            .or_default()
                                            .extend(held.notes.iter().copied());
                                    }
                                    false
                                } else {
                                    true
                                }
                            });
                            self.synth_active.retain(|(ch, _), _| ch != channel);
                        }
                        _ => {}
                    }
                }
                output.midi.push(event.action.clone());
                output.synth.push(SynthAction::Command(command.clone()));
            }
            Action::Reset | Action::RestoreProgram { .. } | Action::RestoreBank { .. } => {}
        }
    }
    /// Process every transition between the prior cursor and the requested position.
    /// This never loses short notes when advancing over a large frame.
    pub fn advance(&mut self, to: f64) -> Vec<Action> {
        self.advance_routed(to).midi
    }

    pub(crate) fn advance_routed(&mut self, to: f64) -> TimelineOutput {
        // An invalid clock reading must never poison the playback cursor.
        if to.is_nan() {
            return TimelineOutput::empty();
        }
        let to = to.clamp(MIN_POSITION, self.duration.max(0.));
        if to < self.position {
            return self.seek_routed(to);
        }
        self.consume(to, self.prepared_frames)
    }

    fn consume(&mut self, to: f64, prepared: bool) -> TimelineOutput {
        let mut output = TimelineOutput::empty();
        if prepared {
            if to == self.position {
                return output;
            }
            let count = crate::native_dispatch::due_count(&self.events[self.next..], |event| {
                event.at <= to
            });
            let end = self.next + count;
            let mut batch = self.events[self.next..end].to_vec();
            self.next = end;
            // The normalized source serial is track-major; unlike raw
            // track ownership it survives Parts filtering unchanged.
            batch.sort_unstable_by_key(|event| (event.source_order, event.sequence));
            crate::native_dispatch::order_batch(&mut batch, Event::dispatch_key);
            for event in batch {
                self.apply(&event, &mut output);
            }
        } else {
            while let Some(event) = self.events.get(self.next).cloned() {
                if event.at > to {
                    break;
                }
                self.next += 1;
                self.apply(&event, &mut output);
            }
        }
        self.position = to;
        output
    }
    pub fn seek(&mut self, to: f64) -> Vec<Action> {
        self.seek_routed(to).midi
    }

    pub(crate) fn seek_routed(&mut self, to: f64) -> TimelineOutput {
        // Ignore invalid UI seek requests without resetting sounding notes.
        if to.is_nan() {
            return TimelineOutput::empty();
        }
        let to = to.clamp(MIN_POSITION, self.duration.max(0.));
        self.next = 0;
        self.active.clear();
        self.synth_active.clear();
        self.synth_sustained.clear();
        self.sustained.clear();
        self.pedal_down = [false; 16];
        self.programs = [0; 16];
        self.banks = [[0; 2]; 16];
        self.active_banks = [[0; 2]; 16];
        // Replay from before every event, including a negative pre-roll
        // target, without re-entering seek_routed through advance_routed.
        self.position = f64::NEG_INFINITY;
        // Reconstruction retains chronological state semantics. The
        // prepared admission gate ensures frame dispatch cannot drop any
        // commands, and independent channels preserve channel-local order.
        let old = self.consume(to, false);
        let mut result = vec![Action::Reset];
        // Controller/program/pitch-bend events at or before the seek point.
        result.extend(
            old.midi
                .iter()
                .filter(|a| matches!(a, Action::Command(_)))
                .cloned(),
        );
        // The historical commands above establish the program *now*. A
        // sounding note may have been attacked under an earlier program.
        // Switch patches around each reconstructed attack, then restore the
        // current channel programs for future events after the seek.
        let mut restored_patch = PatchState {
            programs: self.programs,
            active_banks: self.active_banks,
            selected_banks: self.banks,
        };
        // After CC64 has been restored, NoteOn + NoteOff recreates pedal-held
        // voices. Restore them before physically depressed keys.
        let mut sustained: Vec<_> = self
            .sustained
            .iter()
            .flat_map(|(&(channel, pitch), voices)| {
                voices
                    .iter()
                    .copied()
                    .map(move |voice| (channel, pitch, voice))
            })
            .collect();
        sustained.sort_unstable_by_key(|&(channel, pitch, voice)| (channel, pitch, voice.note_id));
        for (channel, pitch, voice) in sustained {
            restore_voice(
                &mut result,
                &mut restored_patch,
                channel,
                pitch,
                voice,
                true,
            );
        }
        // Only physically held notes are reattacked, never obsolete notes.
        let mut notes: Vec<_> = self
            .active
            .iter()
            .map(|(&(channel, pitch), held)| {
                (
                    channel,
                    pitch,
                    *held.notes.last().expect("active note has a voice"),
                )
            })
            .collect();
        notes.sort_unstable_by_key(|&(channel, pitch, voice)| (channel, pitch, voice.note_id));
        for (channel, pitch, voice) in notes {
            restore_voice(
                &mut result,
                &mut restored_patch,
                channel,
                pitch,
                voice,
                false,
            );
        }
        for channel in 0..16 {
            let current_bank = self.active_banks[channel];
            let current_program = self.programs[channel];
            if restored_patch.active_banks[channel] != current_bank
                || restored_patch.programs[channel] != current_program
            {
                if restored_patch.selected_banks[channel] != current_bank {
                    result.push(Action::RestoreBank {
                        channel: channel as u8,
                        msb: current_bank[0],
                        lsb: current_bank[1],
                    });
                    restored_patch.selected_banks[channel] = current_bank;
                }
                result.push(Action::RestoreProgram {
                    channel: channel as u8,
                    program: current_program,
                });
                restored_patch.active_banks[channel] = current_bank;
                restored_patch.programs[channel] = current_program;
            }
            let selected_bank = self.banks[channel];
            if restored_patch.selected_banks[channel] != selected_bank {
                result.push(Action::RestoreBank {
                    channel: channel as u8,
                    msb: selected_bank[0],
                    lsb: selected_bank[1],
                });
            }
        }

        let mut synth = vec![SynthAction::Reset];
        synth.extend(
            old.synth
                .into_iter()
                .filter(|action| matches!(action, SynthAction::Command(_))),
        );
        let mut synth_patch = PatchState {
            programs: self.programs,
            active_banks: self.active_banks,
            selected_banks: self.banks,
        };
        let mut synth_sustained = self
            .synth_sustained
            .iter()
            .flat_map(|(&(channel, pitch), voices)| {
                voices
                    .iter()
                    .copied()
                    .map(move |voice| (channel, pitch, voice))
            })
            .collect::<Vec<_>>();
        synth_sustained
            .sort_unstable_by_key(|&(channel, pitch, voice)| (channel, pitch, voice.note_id));
        for (channel, pitch, voice) in synth_sustained {
            restore_synth_voice(&mut synth, &mut synth_patch, channel, pitch, voice, true);
        }
        let mut synth_active = self
            .synth_active
            .iter()
            .map(|(&(channel, pitch), &voice)| (channel, pitch, voice))
            .collect::<Vec<_>>();
        synth_active
            .sort_unstable_by_key(|&(channel, pitch, voice)| (channel, pitch, voice.note_id));
        for (channel, pitch, voice) in synth_active {
            restore_synth_voice(&mut synth, &mut synth_patch, channel, pitch, voice, false);
        }
        restore_synth_patch(
            &mut synth,
            &mut synth_patch,
            PatchState {
                programs: self.programs,
                active_banks: self.active_banks,
                selected_banks: self.banks,
            },
        );
        TimelineOutput {
            midi: result,
            synth,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::{Note, TimedCommand};
    fn note(start: f64, end: f64, pitch: u8) -> Note {
        Note {
            source_order: None,
            start,
            end,
            pitch,
            channel: 0,
            velocity: 90,
            track: 0,
        }
    }
    fn song(notes: Vec<Note>, commands: Vec<TimedCommand>) -> Song {
        Song {
            name: "test".into(),
            metadata: Vec::new(),
            notes,
            commands,
            ppq: 480,
            tracks: 1,
            duration: 8.,
        }
    }
    fn program(at: f64, channel: u8, program: u8) -> TimedCommand {
        TimedCommand {
            at,
            track: 0,
            source_order: None,
            command: Command::Program { channel, program },
        }
    }
    #[test]
    fn recognizes_only_complete_non_realtime_gm_and_gm2_system_on_packets() {
        assert!(is_gm_system_on(0xf0, &[0x7e, 0x7f, 0x09, 0x01, 0xf7]));
        assert!(is_gm_system_on(0xf0, &[0x7e, 0x00, 0x09, 0x03]));
        assert!(!is_gm_system_on(0xf7, &[0x7e, 0x7f, 0x09, 0x03, 0xf7]));
        assert!(!is_gm_system_on(0xf0, &[0x7e, 0x7f, 0x09, 0x02, 0xf7]));
        assert!(!is_gm_system_on(0xf0, &[0x41, 0x7f, 0x09, 0x03, 0xf7]));
        assert!(!is_gm_system_on(0xf0, &[0x7e, 0x80, 0x09, 0x03, 0xf7]));
        assert!(!is_gm_system_on(
            0xf0,
            &[0x7e, 0x7f, 0x09, 0x03, 0x00, 0xf7]
        ));
    }
    #[test]
    fn invalid_clock_or_seek_never_poisons_active_notes() {
        let mut timeline = Timeline::new(&song(vec![note(0., 2., 60)], vec![]));
        assert_eq!(timeline.advance(0.5).len(), 1);
        assert!(timeline.advance(f64::NAN).is_empty());
        assert!(timeline.seek(f64::NAN).is_empty());
        assert_eq!(timeline.position(), 0.5);
        assert_eq!(timeline.active_count(0, 60), 1);
        assert_eq!(
            timeline.advance(2.),
            vec![Action::NoteOff {
                channel: 0,
                pitch: 60
            }]
        );
    }
    #[test]
    fn pre_roll_seek_before_zero_then_reaches_the_first_attack() {
        let mut timeline = Timeline::new(&song(vec![note(0., 2., 60)], vec![]));
        assert_eq!(timeline.advance(1.).len(), 1);
        // Seeking into the pre-roll releases everything and emits no note.
        let reset = timeline.seek(-2.5);
        assert_eq!(reset, vec![Action::Reset]);
        assert_eq!(timeline.position(), -2.5);
        assert_eq!(timeline.active_count(0, 60), 0);
        assert!(timeline.advance(-0.1).is_empty());
        assert_eq!(
            timeline.advance(0.),
            vec![Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90
            }]
        );
        assert_eq!(timeline.seek(-1e9), vec![Action::Reset]);
        assert_eq!(timeline.position(), MIN_POSITION);
    }
    #[test]
    fn zero_duration_note_releases_after_attack_at_same_timestamp() {
        let mut line = Timeline::new(&song(vec![note(0., 1., 60), note(1., 1., 60)], vec![]));
        assert_eq!(
            line.advance(1.),
            vec![
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                },
                Action::NoteOff {
                    channel: 0,
                    pitch: 60
                },
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                },
                Action::NoteOff {
                    channel: 0,
                    pitch: 60
                },
            ]
        );
        assert_eq!(line.active_count(0, 60), 0);
        assert_eq!(line.seek(1.), vec![Action::Reset]);
        assert!(line.advance(2.).is_empty());
    }
    #[test]
    fn inverted_note_interval_is_normalized_without_stuck_voice() {
        let mut line = Timeline::new(&song(vec![note(1., 0.5, 62)], vec![]));
        assert_eq!(
            line.advance(1.),
            vec![
                Action::NoteOn {
                    channel: 0,
                    pitch: 62,
                    velocity: 90
                },
                Action::NoteOff {
                    channel: 0,
                    pitch: 62
                },
            ]
        );
        assert_eq!(line.active_count(0, 62), 0);
    }
    #[test]
    fn prepared_frame_order_is_track_major_and_seek_keeps_channel_state() {
        // Two independent channels with intentionally interleaved times.
        // Track-major normalized serials differ from chronological ordering.
        let a = Note {
            source_order: Some((0, Some(1))),
            ..note(0.2, 0.4, 60)
        };
        let b = Note {
            channel: 1,
            source_order: Some((2, Some(3))),
            ..note(0.1, 0.3, 62)
        };
        let source = song(vec![a, b], vec![]);
        let mut native = Timeline::with_prepared_frames(&source, true);
        let mut raw = Timeline::new(&source);
        assert!(native.uses_prepared_frames());
        native.seek(-0.1);
        raw.seek(-0.1);
        assert!(native.advance(-0.1).is_empty());
        let got = native.advance_routed(0.4);
        let expected = vec![
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90,
            },
            Action::NoteOff {
                channel: 0,
                pitch: 60,
            },
            Action::NoteOn {
                channel: 1,
                pitch: 62,
                velocity: 90,
            },
            Action::NoteOff {
                channel: 1,
                pitch: 62,
            },
        ];
        assert_eq!(got.midi, expected);
        assert_eq!(
            got.synth,
            vec![
                SynthAction::NoteOn {
                    note_id: 0,
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                },
                SynthAction::NoteOff {
                    note_id: 0,
                    channel: 0,
                    pitch: 60
                },
                SynthAction::NoteOn {
                    note_id: 1,
                    channel: 1,
                    pitch: 62,
                    velocity: 90
                },
                SynthAction::NoteOff {
                    note_id: 1,
                    channel: 1,
                    pitch: 62
                },
            ]
        );
        assert_ne!(raw.advance(0.4), got.midi);
        assert_eq!(native.active().count(), 0);
        assert!(native.advance(0.4).is_empty());
        let seek_native = native.seek_routed(0.25);
        let seek_raw = raw.seek_routed(0.25);
        assert_eq!(seek_native.midi, seek_raw.midi);
        assert_eq!(seek_native.synth, seek_raw.synth);
        assert_eq!(native.active_count(0, 60), 1);
        assert_eq!(native.active_count(1, 62), 1);
        assert_eq!(
            native.advance(0.3),
            vec![Action::NoteOff {
                channel: 1,
                pitch: 62
            }]
        );
        assert_eq!(
            native.advance(0.4),
            vec![Action::NoteOff {
                channel: 0,
                pitch: 60
            }]
        );
    }

    #[test]
    fn prepared_frame_gate_rejects_lossy_or_unproven_projection() {
        let n = Note {
            source_order: Some((1, Some(3))),
            ..note(0.2, 0.4, 60)
        };
        let p = |at, order| TimedCommand {
            source_order: Some(order),
            ..program(at, 0, 8)
        };
        let source = song(vec![n.clone()], vec![p(0., 0), p(0.3, 2)]);
        let mut gated = Timeline::with_prepared_frames(&source, true);
        let mut chronological = Timeline::new(&source);
        assert!(!gated.uses_prepared_frames());
        assert_eq!(gated.advance(0.4), chronological.advance(0.4));
        let source = song(vec![n], vec![p(0., 0)]);
        assert!(!Timeline::with_prepared_frames(&source, false).uses_prepared_frames());
        assert!(Timeline::with_prepared_frames(&source, true).uses_prepared_frames());
        let missing = song(vec![note(0.1, 0.2, 60)], vec![]);
        assert!(!Timeline::with_prepared_frames(&missing, true).uses_prepared_frames());
        let inverted = song(
            vec![Note {
                source_order: Some((2, Some(1))),
                ..note(0.1, 0.2, 60)
            }],
            vec![],
        );
        assert!(!Timeline::with_prepared_frames(&inverted, true).uses_prepared_frames());
    }

    #[test]
    fn large_frame_preserves_short_notes() {
        let mut p = Timeline::new(&song(
            vec![note(0.10, 0.12, 60), note(0.15, 0.20, 62)],
            vec![],
        ));
        assert_eq!(
            p.advance(0.5),
            vec![
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                },
                Action::NoteOff {
                    channel: 0,
                    pitch: 60
                },
                Action::NoteOn {
                    channel: 0,
                    pitch: 62,
                    velocity: 90
                },
                Action::NoteOff {
                    channel: 0,
                    pitch: 62
                },
            ]
        );
    }
    #[test]
    fn overlaps_do_not_release_early() {
        let mut p = Timeline::new(&song(vec![note(0., 2., 60), note(0.5, 1., 60)], vec![]));
        assert_eq!(p.advance(0.5).len(), 2);
        assert_eq!(p.active_count(0, 60), 2);
        assert!(p.advance(1.).is_empty());
        assert_eq!(p.active_count(0, 60), 1);
        assert_eq!(
            p.advance(2.),
            vec![Action::NoteOff {
                channel: 0,
                pitch: 60
            }]
        );
        assert_eq!(p.active_count(0, 60), 0);
    }

    #[test]
    fn local_synth_releases_latest_overlap_even_while_an_older_note_is_logically_held() {
        let mut timeline = Timeline::new(&song(vec![note(0., 3., 60), note(1., 2., 60)], vec![]));
        let started = timeline.advance_routed(1.);
        assert_eq!(
            started
                .midi
                .iter()
                .filter(|a| matches!(a, Action::NoteOn { .. }))
                .count(),
            2
        );
        assert_eq!(
            started
                .synth
                .iter()
                .filter(|a| matches!(a, SynthAction::NoteOn { .. }))
                .count(),
            2
        );

        let ended = timeline.advance_routed(2.);
        assert!(
            ended.midi.is_empty(),
            "external MIDI retains aggregate NoteOff policy"
        );
        assert_eq!(
            ended.synth,
            vec![SynthAction::NoteOff {
                note_id: 1,
                channel: 0,
                pitch: 60,
            }]
        );
        assert_eq!(timeline.active_count(0, 60), 1);

        let seek = timeline.seek_routed(2.5);
        assert!(seek.midi.contains(&Action::NoteOn {
            channel: 0,
            pitch: 60,
            velocity: 90,
        }));
        assert!(
            !seek.synth.iter().any(|a| matches!(
                a,
                SynthAction::NoteOn {
                    channel: 0,
                    pitch: 60,
                    ..
                }
            )),
            "FluidSynth already released the older voice when the newer note attacked"
        );
    }

    #[test]
    fn local_synth_marks_an_older_overlapped_noteoff_as_stale() {
        let mut timeline = Timeline::new(&song(vec![note(0., 2., 60), note(1., 3., 60)], vec![]));
        let started = timeline.advance_routed(1.);
        assert_eq!(
            started
                .synth
                .iter()
                .filter(|a| matches!(a, SynthAction::NoteOn { .. }))
                .count(),
            2
        );
        let older_end = timeline.advance_routed(2.);
        assert_eq!(
            older_end.synth,
            vec![SynthAction::NoteOff {
                note_id: 0,
                channel: 0,
                pitch: 60,
            }]
        );
        assert_eq!(timeline.synth_active.get(&(0, 60)).unwrap().note_id, 1);
        let newest_end = timeline.advance_routed(3.);
        assert_eq!(
            newest_end.synth,
            vec![SynthAction::NoteOff {
                note_id: 1,
                channel: 0,
                pitch: 60,
            }]
        );
    }

    #[test]
    fn local_synth_seek_reconstructs_attack_bank_program_and_current_channel_state() {
        let mut timeline = Timeline::new(&song(
            vec![note(0., 4., 60), note(1., 3., 60)],
            vec![
                TimedCommand {
                    at: 0.,
                    track: 0,
                    source_order: None,
                    command: Command::Controller {
                        channel: 0,
                        controller: 0,
                        value: 2,
                    },
                },
                TimedCommand {
                    at: 0.,
                    track: 0,
                    source_order: None,
                    command: Command::Controller {
                        channel: 0,
                        controller: 32,
                        value: 3,
                    },
                },
                TimedCommand {
                    at: 1.5,
                    track: 0,
                    source_order: None,
                    command: Command::Controller {
                        channel: 0,
                        controller: 0,
                        value: 4,
                    },
                },
                TimedCommand {
                    at: 1.5,
                    track: 0,
                    source_order: None,
                    command: Command::Controller {
                        channel: 0,
                        controller: 32,
                        value: 5,
                    },
                },
                program(0., 0, 10),
                program(1.5, 0, 20),
            ],
        ));
        let routed = timeline.seek_routed(1.75);
        let attack = routed
            .synth
            .iter()
            .position(|action| matches!(action, SynthAction::NoteOn { note_id: 1, .. }))
            .unwrap();
        assert!(routed.synth[..attack].iter().any(|action| {
            matches!(
                action,
                SynthAction::RestoreBank {
                    channel: 0,
                    msb: 2,
                    lsb: 3
                }
            )
        }));
        assert!(routed.synth[..attack].iter().any(|action| {
            matches!(
                action,
                SynthAction::RestoreProgram {
                    channel: 0,
                    program: 10
                }
            )
        }));
        assert!(routed.synth[attack + 1..].iter().any(|action| {
            matches!(
                action,
                SynthAction::RestoreProgram {
                    channel: 0,
                    program: 20
                }
            )
        }));
        assert!(
            !routed
                .synth
                .iter()
                .any(|action| matches!(action, SynthAction::NoteOn { note_id: 0, .. })),
            "an older same-key voice is no longer active in FluidSynth"
        );
    }

    #[test]
    fn local_synth_seek_rebuilds_only_effective_pedal_sustained_voice() {
        let pedal = TimedCommand {
            at: 0.5,
            track: 0,
            source_order: None,
            command: Command::Controller {
                channel: 0,
                controller: 64,
                value: 127,
            },
        };
        let mut timeline = Timeline::new(&song(
            vec![note(0., 1., 60), note(0.25, 2., 60)],
            vec![pedal],
        ));
        timeline.advance_routed(1.5);
        assert_eq!(timeline.synth_active.get(&(0, 60)).unwrap().note_id, 1);
        assert!(
            timeline
                .synth_sustained
                .get(&(0, 60))
                .is_none_or(|voices| { voices.iter().all(|voice| voice.note_id != 0) }),
            "the first voice was superseded by the second same-key attack"
        );
        let seek = timeline.seek_routed(1.75);
        assert!(seek.synth.iter().any(|action| matches!(
            action,
            SynthAction::NoteOn {
                note_id: 1,
                channel: 0,
                pitch: 60,
                ..
            }
        )));
        assert!(!seek.synth.iter().any(|action| matches!(
            action,
            SynthAction::NoteOn {
                note_id: 0,
                channel: 0,
                pitch: 60,
                ..
            }
        )));
    }

    #[test]
    fn local_synth_seek_reconstructs_sustain_and_releases_it_after_pedal_up() {
        let mut timeline = Timeline::new(&song(
            vec![note(0., 1., 60)],
            vec![
                TimedCommand {
                    at: 0.5,
                    track: 0,
                    source_order: None,
                    command: Command::Controller {
                        channel: 0,
                        controller: 64,
                        value: 127,
                    },
                },
                TimedCommand {
                    at: 2.,
                    track: 0,
                    source_order: None,
                    command: Command::Controller {
                        channel: 0,
                        controller: 64,
                        value: 0,
                    },
                },
            ],
        ));
        let sustained = timeline.seek_routed(1.5);
        assert!(!timeline.synth_active.contains_key(&(0, 60)));
        assert_eq!(timeline.synth_sustained[&(0, 60)][0].note_id, 0);
        assert!(sustained.synth.iter().any(|action| matches!(
            action,
            SynthAction::Command(Command::Controller {
                channel: 0,
                controller: 64,
                value: 127,
            })
        )));
        assert!(sustained.synth.windows(2).any(|pair| matches!(
            pair,
            [
                SynthAction::NoteOn { note_id: 0, .. },
                SynthAction::NoteOff { note_id: 0, .. }
            ]
        )));

        let pedal_up = timeline.seek_routed(2.5);
        assert!(!pedal_up.synth.iter().any(|action| matches!(
            action,
            SynthAction::NoteOn {
                channel: 0,
                pitch: 60,
                ..
            }
        )));
    }
    #[test]
    fn seek_restores_velocity_of_surviving_overlapping_note() {
        let long = Note {
            velocity: 112,
            ..note(0., 3., 60)
        };
        let short = Note {
            velocity: 21,
            ..note(1., 2., 60)
        };
        let mut timeline = Timeline::new(&song(vec![long, short], vec![]));
        assert_eq!(timeline.advance(1.5).len(), 2);
        assert_eq!(timeline.active_count(0, 60), 2);
        assert!(timeline.advance(2.).is_empty());
        assert_eq!(timeline.active_count(0, 60), 1);
        assert_eq!(
            timeline.seek(2.5),
            vec![
                Action::Reset,
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 112
                }
            ],
            "The short note already ended; the original long note owns the held velocity"
        );
        assert_eq!(
            timeline.advance(3.),
            vec![Action::NoteOff {
                channel: 0,
                pitch: 60
            }]
        );
    }

    #[test]
    fn overlapping_notes_with_same_release_time_keep_the_last_survivor() {
        let first = Note {
            velocity: 117,
            ..note(0., 4., 60)
        };
        let second = Note {
            velocity: 31,
            ..note(1., 2., 60)
        };
        let third = Note {
            velocity: 68,
            ..note(1.5, 2., 60)
        };
        let mut timeline = Timeline::new(&song(vec![first, second, third], vec![]));
        assert_eq!(
            timeline.seek(2.5).last(),
            Some(&Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 117
            })
        );
        assert_eq!(timeline.active_count(0, 60), 1);
        assert_eq!(timeline.advance(4.).len(), 1);
    }

    #[test]
    fn late_note_off_after_channel_mode_does_not_cut_a_new_attack() {
        for controller in [120, 123] {
            let mut line = Timeline::new(&song(
                vec![note(0., 2., 60), note(1.5, 3., 60)],
                vec![control(1., 0, controller, 0)],
            ));
            assert_eq!(
                line.advance(1.5),
                vec![
                    Action::NoteOn {
                        channel: 0,
                        pitch: 60,
                        velocity: 90
                    },
                    Action::Command(Command::Controller {
                        channel: 0,
                        controller,
                        value: 0
                    }),
                    Action::NoteOn {
                        channel: 0,
                        pitch: 60,
                        velocity: 90
                    }
                ]
            );
            assert!(
                line.advance(2.).is_empty(),
                "CC{controller} already canceled the earlier note: its deferred NoteOff must not stop the newer attack"
            );
            assert_eq!(line.active_count(0, 60), 1);
            assert_eq!(
                line.advance(3.),
                vec![Action::NoteOff {
                    channel: 0,
                    pitch: 60
                }]
            );
        }
    }

    #[test]
    fn seek_recreates_pedal_voice_with_attack_program_and_restores_channel_patch() {
        let notes = vec![note(0.2, 0.5, 60), note(1.5, 2.5, 67)];
        let commands = vec![
            TimedCommand {
                at: 0.,
                track: 0,
                source_order: None,
                command: Command::Program {
                    channel: 0,
                    program: 8,
                },
            },
            control(0.1, 0, 64, 127),
            TimedCommand {
                at: 0.8,
                track: 0,
                source_order: None,
                command: Command::Program {
                    channel: 0,
                    program: 72,
                },
            },
            control(2.1, 0, 64, 0),
        ];
        let mut line = Timeline::new(&song(notes, commands));
        let restored = line.seek(1.);
        assert_eq!(
            restored,
            vec![
                Action::Reset,
                Action::Command(Command::Program {
                    channel: 0,
                    program: 8
                }),
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127
                }),
                Action::Command(Command::Program {
                    channel: 0,
                    program: 72
                }),
                Action::RestoreProgram {
                    channel: 0,
                    program: 8
                },
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                },
                Action::NoteOff {
                    channel: 0,
                    pitch: 60
                },
                Action::RestoreProgram {
                    channel: 0,
                    program: 72
                },
            ]
        );
        // Later attacks must use program 72 without any spurious program
        // changes after the seek reconstruction.
        assert_eq!(
            line.advance(1.5),
            vec![Action::NoteOn {
                channel: 0,
                pitch: 67,
                velocity: 90
            }]
        );
    }

    #[test]
    fn seek_recreates_voice_with_attack_bank_and_restores_current_bank() {
        let commands = vec![
            control(0., 0, 0, 2),
            control(0., 0, 32, 7),
            TimedCommand {
                at: 0.1,
                track: 0,
                source_order: None,
                command: Command::Program {
                    channel: 0,
                    program: 10,
                },
            },
            TimedCommand {
                at: 0.5,
                track: 0,
                source_order: None,
                command: Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 3,
                },
            },
            TimedCommand {
                at: 0.5,
                track: 0,
                source_order: None,
                command: Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 4,
                },
            },
            TimedCommand {
                at: 0.6,
                track: 0,
                source_order: None,
                command: Command::Program {
                    channel: 0,
                    program: 20,
                },
            },
        ];
        let mut line = Timeline::new(&song(vec![note(0.2, 3., 60)], commands));
        assert_eq!(
            line.seek(1.),
            vec![
                Action::Reset,
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 2
                }),
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 7
                }),
                Action::Command(Command::Program {
                    channel: 0,
                    program: 10
                }),
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 3
                }),
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 4
                }),
                Action::Command(Command::Program {
                    channel: 0,
                    program: 20
                }),
                Action::RestoreBank {
                    channel: 0,
                    msb: 2,
                    lsb: 7
                },
                Action::RestoreProgram {
                    channel: 0,
                    program: 10
                },
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                },
                Action::RestoreBank {
                    channel: 0,
                    msb: 3,
                    lsb: 4
                },
                Action::RestoreProgram {
                    channel: 0,
                    program: 20
                },
            ]
        );
        assert!(line.advance(1.5).is_empty());
        assert_eq!(line.active_count(0, 60), 1);
    }

    #[test]
    fn voice_keeps_active_bank_when_bank_select_precedes_a_later_program_change() {
        let commands = vec![
            control(0., 0, 0, 2),
            control(0., 0, 32, 7),
            program(0.1, 0, 10),
            control(0.3, 0, 0, 3),
            control(0.3, 0, 32, 4),
            control(0.8, 0, 0, 5),
            control(0.8, 0, 32, 6),
            program(0.9, 0, 40),
        ];
        let mut line = Timeline::new(&song(vec![note(0.5, 2., 60)], commands));
        assert_eq!(
            line.seek(1.),
            vec![
                Action::Reset,
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 2
                }),
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 7
                }),
                Action::Command(Command::Program {
                    channel: 0,
                    program: 10
                }),
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 3
                }),
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 4
                }),
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 5
                }),
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 6
                }),
                Action::Command(Command::Program {
                    channel: 0,
                    program: 40
                }),
                Action::RestoreBank {
                    channel: 0,
                    msb: 2,
                    lsb: 7
                },
                Action::RestoreProgram {
                    channel: 0,
                    program: 10
                },
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                },
                Action::RestoreBank {
                    channel: 0,
                    msb: 5,
                    lsb: 6
                },
                Action::RestoreProgram {
                    channel: 0,
                    program: 40
                },
            ]
        );
    }

    #[test]
    fn seek_keeps_earlier_patch_for_overlapping_same_pitch() {
        let first = Note {
            velocity: 110,
            ..note(0.1, 3., 60)
        };
        let short = Note {
            velocity: 35,
            ..note(0.8, 1.5, 60)
        };
        let commands = vec![
            TimedCommand {
                at: 0.,
                track: 0,
                source_order: None,
                command: Command::Program {
                    channel: 0,
                    program: 10,
                },
            },
            TimedCommand {
                at: 0.6,
                track: 0,
                source_order: None,
                command: Command::Program {
                    channel: 0,
                    program: 20,
                },
            },
        ];
        let mut line = Timeline::new(&song(vec![first, short], commands));
        assert_eq!(
            line.seek(2.),
            vec![
                Action::Reset,
                Action::Command(Command::Program {
                    channel: 0,
                    program: 10
                }),
                Action::Command(Command::Program {
                    channel: 0,
                    program: 20
                }),
                Action::RestoreProgram {
                    channel: 0,
                    program: 10
                },
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 110
                },
                Action::RestoreProgram {
                    channel: 0,
                    program: 20
                },
            ]
        );
        assert_eq!(line.active_count(0, 60), 1);
        assert_eq!(
            line.advance(3.),
            vec![Action::NoteOff {
                channel: 0,
                pitch: 60
            }]
        );
    }

    #[test]
    fn seek_with_no_active_notes_does_not_emit_extra_program_switches() {
        let mut line = Timeline::new(&song(
            vec![note(0.2, 0.5, 60)],
            vec![
                TimedCommand {
                    at: 0.,
                    track: 0,
                    source_order: None,
                    command: Command::Program {
                        channel: 0,
                        program: 10,
                    },
                },
                TimedCommand {
                    at: 0.7,
                    track: 0,
                    source_order: None,
                    command: Command::Program {
                        channel: 0,
                        program: 40,
                    },
                },
            ],
        ));
        assert_eq!(
            line.seek(1.),
            vec![
                Action::Reset,
                Action::Command(Command::Program {
                    channel: 0,
                    program: 10
                }),
                Action::Command(Command::Program {
                    channel: 0,
                    program: 40
                }),
            ]
        );
    }

    #[test]
    fn seek_restores_commands_and_held_note() {
        let commands = vec![
            TimedCommand {
                source_order: None,
                at: 0.,
                track: 0,
                command: Command::Program {
                    channel: 0,
                    program: 4,
                },
            },
            TimedCommand {
                source_order: None,
                at: 1.,
                track: 0,
                command: Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127,
                },
            },
        ];
        let mut p = Timeline::new(&song(vec![note(0.5, 2., 60), note(1.5, 3., 67)], commands));
        let output = p.seek(1.7);
        assert_eq!(
            output,
            vec![
                Action::Reset,
                Action::Command(Command::Program {
                    channel: 0,
                    program: 4
                }),
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127
                }),
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                },
                Action::NoteOn {
                    channel: 0,
                    pitch: 67,
                    velocity: 90
                },
            ]
        );
        assert_eq!(
            p.advance(2.),
            vec![Action::NoteOff {
                channel: 0,
                pitch: 60
            }]
        );
    }
    #[test]
    fn zero_time_start_and_retrigger() {
        let mut p = Timeline::new(&song(vec![note(0., 1., 60), note(1., 2., 60)], vec![]));
        assert_eq!(
            p.advance(0.),
            vec![Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90
            }]
        );
        assert_eq!(
            p.advance(1.),
            vec![
                Action::NoteOff {
                    channel: 0,
                    pitch: 60
                },
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                }
            ]
        );
    }
    fn control(at: f64, channel: u8, controller: u8, value: u8) -> TimedCommand {
        TimedCommand {
            source_order: None,
            at,
            track: 0,
            command: Command::Controller {
                channel,
                controller,
                value,
            },
        }
    }
    #[test]
    fn seek_rebuilds_pedal_held_voice_until_pedal_release() {
        let mut timeline = Timeline::new(&song(
            vec![note(0.2, 0.5, 60)],
            vec![control(0.1, 0, 64, 127), control(2., 0, 64, 0)],
        ));
        assert_eq!(
            timeline.seek(1.),
            vec![
                Action::Reset,
                Action::Command(Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127
                }),
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                },
                Action::NoteOff {
                    channel: 0,
                    pitch: 60
                },
            ]
        );
        assert_eq!(timeline.active_count(0, 60), 0);
        assert_eq!(
            timeline.advance(2.),
            vec![Action::Command(Command::Controller {
                channel: 0,
                controller: 64,
                value: 0
            })]
        );
        let replay = timeline.seek(2.1);
        assert_eq!(replay.len(), 3, "Released voices must not restart");
    }
    #[test]
    fn seek_restores_pedal_voices_before_currently_pressed_key() {
        let mut timeline = Timeline::new(&song(
            vec![note(0.2, 0.5, 60), note(0.8, 1.8, 60)],
            vec![control(0.1, 0, 64, 127)],
        ));
        let actions = timeline.seek(1.);
        assert_eq!(
            &actions[2..],
            &[
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                },
                Action::NoteOff {
                    channel: 0,
                    pitch: 60
                },
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 90
                }
            ]
        );
        assert_eq!(timeline.active_count(0, 60), 1);
        assert_eq!(
            timeline.advance(1.8),
            vec![Action::NoteOff {
                channel: 0,
                pitch: 60
            }]
        );
    }
    #[test]
    fn channel_reset_discards_old_sustain_without_affecting_other_channels() {
        let second_channel = Note {
            channel: 1,
            ..note(0.2, 0.5, 67)
        };
        let notes = vec![note(0.2, 0.5, 60), second_channel];
        let mut timeline = Timeline::new(&song(
            notes,
            vec![
                control(0.1, 0, 64, 127),
                control(0.1, 1, 64, 127),
                control(0.7, 0, 121, 0),
            ],
        ));
        let actions = timeline.seek(1.);
        assert!(!actions.contains(&Action::NoteOn {
            channel: 0,
            pitch: 60,
            velocity: 90
        }));
        assert!(actions.contains(&Action::NoteOn {
            channel: 1,
            pitch: 67,
            velocity: 90
        }));
    }
    #[test]
    fn seek_replays_cc121_in_order_without_discarding_a_held_note() {
        let mut timeline = Timeline::new(&song(
            vec![note(0.2, 1.5, 60)],
            vec![
                TimedCommand {
                    source_order: Some(0),
                    at: 0.1,
                    track: 0,
                    command: Command::PitchBend {
                        channel: 0,
                        value: 4096,
                    },
                },
                TimedCommand {
                    source_order: Some(1),
                    at: 0.8,
                    track: 0,
                    command: Command::Controller {
                        channel: 0,
                        controller: 121,
                        value: 0,
                    },
                },
            ],
        ));

        let actions = timeline.seek(1.);
        let commands: Vec<_> = actions
            .iter()
            .filter_map(|action| match action {
                Action::Command(command) => Some(command),
                _ => None,
            })
            .collect();
        assert_eq!(
            commands,
            vec![
                &Command::PitchBend {
                    channel: 0,
                    value: 4096,
                },
                &Command::Controller {
                    channel: 0,
                    controller: 121,
                    value: 0,
                },
            ],
            "seek must preserve the source order of pitch bend and Reset All Controllers"
        );
        assert!(actions.contains(&Action::NoteOn {
            channel: 0,
            pitch: 60,
            velocity: 90,
        }));
        assert!(!actions.contains(&Action::NoteOff {
            channel: 0,
            pitch: 60,
        }));
    }
    #[test]
    fn all_notes_off_respects_pedal_but_all_sound_off_clears_it() {
        let mut line = Timeline::new(&song(
            vec![note(0.2, 3., 60)],
            vec![
                control(0.1, 0, 64, 127),
                control(0.5, 0, 123, 0),
                control(1.5, 0, 120, 0),
            ],
        ));
        assert!(line.seek(1.).contains(&Action::NoteOff {
            channel: 0,
            pitch: 60
        }));
        assert_eq!(line.active_count(0, 60), 0);
        let actions = line.seek(2.);
        assert!(!actions.iter().any(|a| matches!(a, Action::NoteOn { .. })));
        assert!(line.advance(3.).is_empty());
    }
    #[test]
    fn all_notes_off_with_pedal_preserves_all_overlapping_same_pitch_voices() {
        let mut line = Timeline::new(&song(
            vec![note(0.2, 2., 60), note(0.3, 3., 60)],
            vec![
                control(0.1, 0, 64, 127),
                control(0.5, 0, 123, 0),
                control(1.5, 0, 64, 0),
            ],
        ));
        let actions = line.seek(1.);
        assert_eq!(
            actions
                .iter()
                .filter(|action| matches!(
                    action,
                    Action::NoteOn {
                        channel: 0,
                        pitch: 60,
                        ..
                    }
                ))
                .count(),
            2,
            "CC123 must transfer every overlapping voice to the sustain-held set"
        );
        assert_eq!(line.active_count(0, 60), 0);
        assert_eq!(
            line.advance(1.5),
            vec![Action::Command(Command::Controller {
                channel: 0,
                controller: 64,
                value: 0
            })]
        );
        assert!(line.seek(2.1).iter().all(|action| !matches!(
            action,
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                ..
            }
        )));
    }
    #[test]
    fn pedal_up_before_seek_never_resurrects_released_voice() {
        let mut timeline = Timeline::new(&song(
            vec![note(0.2, 0.5, 60)],
            vec![control(0.1, 0, 64, 127), control(0.6, 0, 64, 0)],
        ));
        assert!(
            timeline
                .seek(1.)
                .iter()
                .all(|a| !matches!(a, Action::NoteOn { .. } | Action::NoteOff { .. }))
        );
    }
    #[test]
    fn stop_and_rewind() {
        let mut p = Timeline::new(&song(vec![note(0.1, 0.2, 60)], vec![]));
        assert_eq!(p.advance(1.).len(), 2);
        assert_eq!(p.seek(0.), vec![Action::Reset]);
        assert_eq!(p.advance(1.).len(), 2);
        assert_eq!(p.position(), 1.);
    }
}

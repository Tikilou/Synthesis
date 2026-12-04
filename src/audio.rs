// SPDX-License-Identifier: AGPL-3.0-only
//! Dedicated MIDI/audio worker. Owns FluidSynth and uses an independent
//! monotonic timeline rather than waiting for GTK4 repaint callbacks.
mod worker;
use worker::run;

use crate::metronome;
use crate::midi::Song;
use crate::midi_output;
use crate::playback::{Action, SynthAction, Timeline, TimelineOutput};
use crate::synth::{METRONOME_CHANNEL, Synth};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// An exercise owns exactly one backing timeline and its override mask.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TransportMode {
    Normal,
    Accompany { end: f64, mask: u16 },
    Rhythm { end: f64, mask: u16 },
}

impl TransportMode {
    fn end(self) -> Option<f64> {
        match self {
            Self::Normal => None,
            Self::Accompany { end, .. } | Self::Rhythm { end, .. } => Some(end),
        }
    }

    fn active(self) -> bool {
        self != Self::Normal
    }

    fn program_mask(self, loaded: u16) -> u16 {
        match self {
            Self::Normal => loaded,
            Self::Accompany { mask, .. } | Self::Rhythm { mask, .. } => mask,
        }
    }
}

enum Request {
    Load(Song, u16, bool, bool, Option<f64>),
    Play,
    Pause,
    StopAll,
    Seek(f64),
    Speed(f64),
    Loop(bool),
    LoopRegion(Option<(f64, f64)>),
    LoopDelay(u8),
    MetronomeGrid(metronome::Grid),
    MetronomeSettings(metronome::Settings),
    Accompany {
        track: u16,
        from: f64,
        to: f64,
        backing: Option<(Song, u16, bool)>,
    },
    FinishAccompaniment,
    RhythmStart {
        track: u16,
        from: f64,
        to: Option<f64>,
        backing: Option<(Song, u16, bool)>,
    },
    RhythmStop,
    NoteOn(u8, u8, u8),
    NoteOff(u8, u8),
    Control(u8, u8, u8),
    ResetInputLane(u8),
    CyclePlayerChannel(mpsc::SyncSender<Result<u8, String>>),
    Program(u8, u8),
    Bend(u8, i16),
    KeyPressure(u8, u8, u8),
    ChannelPressure(u8, u8),
    Setting(Setting, mpsc::SyncSender<Result<Setting, String>>),
    ResetChannelControls {
        bank_select: bool,
        volume: bool,
        all_sound_off: bool,
        gm2: bool,
        full_master_volume: bool,
    },
    Soundfont(std::path::PathBuf, mpsc::SyncSender<Result<String, String>>),
    TestTone(mpsc::SyncSender<Result<String, String>>),
    Preview(u8, u8),
    PreviewPart(Song, u8, bool, u8),
    StopPartPreview,
    SetOutput(
        midi_output::Settings,
        bool,
        mpsc::SyncSender<Result<OutputChange, String>>,
    ),
    Lights(crate::native_midi_routing::LightingFrame, u16),
    TestMidi(mpsc::SyncSender<Result<(), String>>),
    Barrier(mpsc::SyncSender<f64>),
    #[cfg(test)]
    TransportSnapshot(mpsc::SyncSender<(TransportMode, u16, Option<u8>)>),
    #[cfg(test)]
    PreparedFramesSnapshot(mpsc::SyncSender<bool>),
    Shutdown,
}
/// Persistent desired values are owned by GTK; only the worker publishes
/// acknowledgements of the state actually applied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Setting {
    Gain(f64),
    SysEx(bool),
    BankSelect(bool),
    ProgramChange(bool),
}
impl Setting {
    pub fn index(self) -> usize {
        match self {
            Self::Gain(_) => 0,
            Self::SysEx(_) => 1,
            Self::BankSelect(_) => 2,
            Self::ProgramChange(_) => 3,
        }
    }
    pub fn agrees(self, other: Self) -> bool {
        match (self, other) {
            (Self::Gain(a), Self::Gain(b)) => (a - b).abs() <= 1e-6,
            _ => self == other,
        }
    }
}
type SettingReply = mpsc::Receiver<Result<Setting, String>>;
#[derive(Default)]
pub(crate) struct SettingAcks {
    effective: [Option<Setting>; 4],
    pending: [Option<SettingReply>; 4],
}
impl SettingAcks {
    pub fn initial(
        service: Option<&AudioService>,
        prefs: &crate::audio_prefs::Preferences,
    ) -> Self {
        let mut result = Self::default();
        if let Some(service) = service {
            result.effective = [
                service.initial_gain.map(Setting::Gain),
                Some(Setting::SysEx(prefs.allow_sysex)),
                Some(Setting::BankSelect(prefs.allow_bank_select)),
                Some(Setting::ProgramChange(prefs.allow_program_change)),
            ];
        }
        result
    }
    pub fn request(&mut self, service: Option<&AudioService>, setting: Setting) {
        let i = setting.index();
        // Replace the old receiver only. Commands still execute FIFO.
        self.pending[i] = service.map(|s| s.setting(setting));
        self.effective[i] = None;
    }
    pub fn invalidate(&mut self) {
        *self = Self::default();
    }
    pub fn suffix(&self, setting: Setting) -> &'static str {
        let i = setting.index();
        if self.pending[i].is_some() {
            " (attente)"
        } else if self.effective[i].is_some_and(|s| s.agrees(setting)) {
            ""
        } else {
            " (mémorisé, non confirmé)"
        }
    }
    pub fn poll(&mut self) -> Vec<Result<Setting, String>> {
        let mut results = Vec::new();
        for i in 0..4 {
            let Some(rx) = &self.pending[i] else { continue };
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => continue,
                Err(mpsc::TryRecvError::Disconnected) => Err("commande audio non confirmée".into()),
            };
            self.pending[i] = None;
            self.effective[i] = result.as_ref().ok().copied();
            results.push(result);
        }
        results
    }
}
#[derive(Debug)]
pub struct OutputChange {
    pub message: String,
    pub active: bool,
    pub faulted: bool,
    pub connected: std::collections::BTreeSet<String>,
    pub save_allowed: bool,
}
// Musical commands must retain FIFO ordering. A full queue is a
// transport failure, not permission to drop a NoteOff and keep playing.
const MAX_REQUESTS: usize = 4096;
const MAX_PENDING_BYTES: usize = 256 * 1024 * 1024;

#[derive(Default)]
struct MailboxState {
    stopping: AtomicBool,
    failed: AtomicBool,
    part_preview_active: AtomicBool,
    part_preview_pending: AtomicUsize,
    part_preview_error: Mutex<Option<String>>,
    bytes: AtomicUsize,
    shutdown_reset: Mutex<Option<[bool; 5]>>,
    output_fault: Mutex<Option<(String, bool, std::collections::BTreeSet<String>)>>,
}
impl MailboxState {
    fn reserve(&self, bytes: usize) -> bool {
        let mut current = self.bytes.load(Ordering::Acquire);
        loop {
            let Some(next) = current
                .checked_add(bytes)
                .filter(|&n| n <= MAX_PENDING_BYTES)
            else {
                return false;
            };
            match self.bytes.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }
    fn fail(&self) {
        self.failed.store(true, Ordering::Release);
        self.stopping.store(true, Ordering::Release);
    }
}
struct Queued {
    request: Option<Request>,
    bytes: usize,
    mailbox: Arc<MailboxState>,
}
impl Queued {
    fn into_request(mut self) -> Request {
        self.request.take().expect("queued request")
    }
}
impl Drop for Queued {
    fn drop(&mut self) {
        self.mailbox.bytes.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}
impl Request {
    fn estimated_bytes(&mut self) -> usize {
        // Audio does not consume score text/notation metadata. Do not keep
        // a second copy of it in the pending queue.
        fn song_bytes(song: &mut Song) -> usize {
            song.metadata = Vec::new();
            song.name
                .capacity()
                .saturating_add(
                    song.notes
                        .capacity()
                        .saturating_mul(std::mem::size_of::<crate::midi::Note>()),
                )
                .saturating_add(
                    song.commands
                        .capacity()
                        .saturating_mul(std::mem::size_of::<crate::midi::TimedCommand>()),
                )
                .saturating_add(
                    song.commands
                        .iter()
                        .map(|command| match &command.command {
                            crate::midi::Command::SystemExclusive { data, .. } => data.capacity(),
                            _ => 0,
                        })
                        .fold(0usize, usize::saturating_add),
                )
        }
        let payload = match self {
            Self::Load(song, _, _, _, _) | Self::PreviewPart(song, _, _, _) => song_bytes(song),
            Self::Accompany { backing, .. } | Self::RhythmStart { backing, .. } => {
                backing.as_mut().map_or(0, |(song, _, _)| song_bytes(song))
            }
            Self::MetronomeGrid(grid) => grid
                .normal
                .capacity()
                .saturating_add(grid.double.capacity())
                .saturating_mul(std::mem::size_of::<crate::midi::Beat>()),
            Self::Soundfont(path, _) => path.as_os_str().len(),
            Self::SetOutput(settings, _, _) => settings.heap_bytes(),
            Self::Lights(notes, _) => notes.len().saturating_mul(64),
            _ => 0,
        };
        std::mem::size_of::<Queued>().saturating_add(payload)
    }
}

pub struct AudioService {
    sender: mpsc::SyncSender<Queued>,
    mailbox: Arc<MailboxState>,
    position: Arc<AtomicU64>,
    #[cfg(test)]
    metronome_pulses: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
    pub status: String,
    pub initial_soundfont: Option<std::path::PathBuf>,
    initial_gain: Option<f64>,
}
impl AudioService {
    #[cfg(test)]
    pub fn open() -> Result<Self, String> {
        Self::open_with_preferences(crate::audio_prefs::Preferences::load(
            &crate::audio_prefs::Preferences::default_path(),
        ))
    }
    pub fn open_with_preferences(prefs: crate::audio_prefs::Preferences) -> Result<Self, String> {
        let (sender, rx) = mpsc::sync_channel(MAX_REQUESTS);
        let mailbox = Arc::new(MailboxState::default());
        let worker_mailbox = Arc::clone(&mailbox);
        let (status_tx, status_rx) = mpsc::sync_channel(1);
        let position = Arc::new(AtomicU64::new(0f64.to_bits()));
        let shared = Arc::clone(&position);
        #[cfg(test)]
        let metronome_pulses = Arc::new(AtomicU64::new(0));
        #[cfg(test)]
        let shared_pulses = Arc::clone(&metronome_pulses);
        let thread = thread::Builder::new()
            .name("opensynthesia-audio".into())
            .spawn(move || {
                run(
                    rx,
                    worker_mailbox,
                    prefs,
                    shared,
                    #[cfg(test)]
                    shared_pulses,
                    status_tx,
                )
            })
            .map_err(|e| e.to_string())?;
        let (status, initial_soundfont, initial_gain) =
            match status_rx.recv_timeout(Duration::from_secs(30)) {
                Ok(status) => status,
                Err(error) => {
                    mailbox.stopping.store(true, Ordering::Release);
                    // If a native initialization call is stuck, do not wait
                    // for it on GTK. The worker exits when that call returns.
                    return Err(format!("Initialisation audio interrompue : {error}"));
                }
            };
        Ok(Self {
            sender,
            mailbox,
            position,
            #[cfg(test)]
            metronome_pulses,
            thread: Some(thread),
            status,
            initial_soundfont,
            initial_gain,
        })
    }
    fn send(&self, mut cmd: Request) {
        if self.mailbox.stopping.load(Ordering::Acquire) {
            return;
        }
        let bytes = cmd.estimated_bytes();
        if !self.mailbox.reserve(bytes) {
            self.mailbox.fail();
            return;
        }
        let queued = Queued {
            request: Some(cmd),
            bytes,
            mailbox: Arc::clone(&self.mailbox),
        };
        if self.sender.try_send(queued).is_err() {
            self.mailbox.fail();
        }
    }
    pub fn failed(&self) -> bool {
        self.mailbox.failed.load(Ordering::Acquire) || self.finished()
    }
    pub fn finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }
    pub fn take_output_fault(&self) -> Option<(String, bool, std::collections::BTreeSet<String>)> {
        self.mailbox
            .output_fault
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
    pub fn reset_on_shutdown(&self, flags: [bool; 5]) {
        *self
            .mailbox
            .shutdown_reset
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(flags);
    }
    pub fn load(&self, song: Song, program_override_mask: u16) {
        self.load_projection(song, program_override_mask, false);
    }
    pub(crate) fn load_projection(&self, song: Song, mask: u16, prepared: bool) {
        self.send(Request::Load(song, mask, false, prepared, None));
    }
    /// Atomically load and start a library preview. Its clock starts only
    /// after the external output has received the initial state and attacks.
    pub(crate) fn load_library_preview(&self, song: Song, mask: u16, prepared: bool, first: f64) {
        self.send(Request::Load(song, mask, false, prepared, Some(first)));
    }
    /// Replace the current score's audible projection without restarting
    /// the transport, count-in, metronome, or selected loop.
    #[cfg(test)]
    pub fn replace_audible_song(&self, song: Song, program_override_mask: u16) {
        self.replace_projection(song, program_override_mask, false);
    }
    pub(crate) fn replace_projection(&self, song: Song, mask: u16, prepared: bool) {
        self.send(Request::Load(song, mask, true, prepared, None));
    }
    pub fn play(&self) {
        self.send(Request::Play);
    }
    pub fn pause(&self) {
        self.send(Request::Pause);
    }
    pub fn all_off(&self) {
        self.send(Request::StopAll);
    }
    pub fn seek(&self, seconds: f64) {
        if seconds.is_nan() {
            return;
        }
        self.send(Request::Seek(seconds));
    }
    pub fn speed(&self, factor: f64) {
        if factor.is_nan() {
            return;
        }
        self.send(Request::Speed(factor));
    }
    pub fn loop_playback(&self, yes: bool) {
        self.send(Request::Loop(yes));
    }
    pub fn loop_delay(&self, seconds: u8) {
        self.send(Request::LoopDelay(seconds.min(8)));
    }
    pub fn loop_region(&self, range: Option<(f64, f64)>) {
        self.send(Request::LoopRegion(range));
    }
    pub fn metronome_grid(&self, grid: metronome::Grid) {
        self.send(Request::MetronomeGrid(grid));
    }
    pub fn metronome_settings(&self, settings: metronome::Settings) {
        self.send(Request::MetronomeSettings(settings));
    }
    pub fn accompany(&self, track: u16, from: f64, to: f64) {
        if from.is_nan() || to.is_nan() {
            return;
        }
        self.send(Request::Accompany {
            track,
            from,
            to,
            backing: None,
        });
    }
    #[cfg(test)]
    pub fn accompany_with_backing(&self, track: u16, from: f64, to: f64, backing: (Song, u16)) {
        self.accompany_with_projection(track, from, to, (backing.0, backing.1, false));
    }
    pub(crate) fn accompany_with_projection(
        &self,
        track: u16,
        from: f64,
        to: f64,
        backing: (Song, u16, bool),
    ) {
        if from.is_nan() || to.is_nan() {
            return;
        }
        self.send(Request::Accompany {
            track,
            from,
            to,
            backing: Some(backing),
        });
    }
    pub fn finish_accompaniment(&self) {
        self.send(Request::FinishAccompaniment);
    }
    #[cfg(test)]
    pub fn rhythm_start(&self, track: u16, from: f64) {
        if from.is_nan() {
            return;
        }
        self.send(Request::RhythmStart {
            track,
            from,
            to: None,
            backing: None,
        });
    }
    /// The exercise end is supplied explicitly by the play screen. A
    /// filtered backing may end before the verified native transport tail.
    #[cfg(test)]
    pub fn rhythm_start_to(&self, track: u16, from: f64, to: f64, backing: Option<(Song, u16)>) {
        self.rhythm_start_projection(
            track,
            from,
            to,
            backing.map(|(song, mask)| (song, mask, false)),
        );
    }
    pub(crate) fn rhythm_start_projection(
        &self,
        track: u16,
        from: f64,
        to: f64,
        backing: Option<(Song, u16, bool)>,
    ) {
        if !from.is_finite() || !to.is_finite() || from < 0. || to <= from {
            return;
        }
        self.send(Request::RhythmStart {
            track,
            from,
            to: Some(to),
            backing,
        });
    }
    pub fn rhythm_stop(&self) {
        self.send(Request::RhythmStop);
    }
    #[cfg(test)]
    pub fn metronome_pulses(&self) -> u64 {
        self.metronome_pulses.load(Ordering::Relaxed)
    }
    /// FIFO acknowledgement after a sequence of transport requests.
    pub(crate) fn position_barrier(&self) -> mpsc::Receiver<f64> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Request::Barrier(tx));
        rx
    }
    pub fn position(&self) -> f64 {
        f64::from_bits(self.position.load(Ordering::Relaxed))
    }
    pub fn start(&self, channel: u8, pitch: u8, velocity: u8) {
        self.send(Request::NoteOn(channel, pitch, velocity));
    }
    pub fn stop(&self, channel: u8, pitch: u8) {
        self.send(Request::NoteOff(channel, pitch));
    }
    pub(crate) fn cycle_player_channel(&self) -> mpsc::Receiver<Result<u8, String>> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Request::CyclePlayerChannel(tx));
        rx
    }
    pub fn reset_input_lane(&self, channel: u8) {
        self.send(Request::ResetInputLane(channel));
    }
    pub fn controller(&self, c: u8, n: u8, v: u8) {
        self.send(Request::Control(c, n, v));
    }
    pub fn program(&self, c: u8, p: u8) {
        self.send(Request::Program(c, p));
    }
    pub fn pitch_bend(&self, c: u8, v: i16) {
        self.send(Request::Bend(c, v));
    }
    pub fn key_pressure(&self, c: u8, key: u8, value: u8) {
        self.send(Request::KeyPressure(c, key, value));
    }
    pub fn channel_pressure(&self, c: u8, value: u8) {
        self.send(Request::ChannelPressure(c, value));
    }
    pub fn set_output(
        &self,
        settings: midi_output::Settings,
    ) -> mpsc::Receiver<Result<OutputChange, String>> {
        self.configure_output(settings, false)
    }
    pub fn restore_output(
        &self,
        settings: midi_output::Settings,
    ) -> mpsc::Receiver<Result<OutputChange, String>> {
        self.configure_output(settings, true)
    }
    fn configure_output(
        &self,
        settings: midi_output::Settings,
        startup: bool,
    ) -> mpsc::Receiver<Result<OutputChange, String>> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Request::SetOutput(settings, startup, tx));
        rx
    }
    pub fn test_midi(&self) -> mpsc::Receiver<Result<(), String>> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Request::TestMidi(tx));
        rx
    }
    pub fn set_lights(&self, notes: crate::native_midi_routing::LightingFrame, occupied: u16) {
        self.send(Request::Lights(notes, occupied));
    }
    pub(crate) fn setting(&self, setting: Setting) -> SettingReply {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Request::Setting(setting, tx));
        rx
    }
    pub fn reset_channel_controls(
        &self,
        bank_select: bool,
        volume: bool,
        all_sound_off: bool,
        gm2: bool,
        full_master_volume: bool,
    ) {
        self.send(Request::ResetChannelControls {
            bank_select,
            volume,
            all_sound_off,
            gm2,
            full_master_volume,
        });
    }
    /// Plays a short diagnostic preview on the isolated channel 16.
    pub fn preview(&self, program: u8, pitch: u8) {
        self.send(Request::Preview(program, pitch));
    }
    #[cfg(test)]
    pub(crate) fn preview_part(&self, clip: Song, program: u8, percussion: bool) {
        self.preview_part_with_volume(clip, program, percussion, 100);
    }
    pub(crate) fn preview_part_with_volume(
        &self,
        clip: Song,
        program: u8,
        percussion: bool,
        volume: u8,
    ) {
        // Publish the outstanding request before the worker can consume it.
        // A second GTK click must cancel even before audio acknowledges start.
        self.mailbox
            .part_preview_pending
            .fetch_add(1, Ordering::AcqRel);
        self.send(Request::PreviewPart(
            clip,
            program,
            percussion,
            volume.min(100),
        ));
    }
    pub(crate) fn part_preview_requested_or_active(&self) -> bool {
        // Read pending before active: the worker publishes active before
        // retiring the start request. Failed queues cannot keep UI pending.
        !self.failed()
            && (self.mailbox.part_preview_pending.load(Ordering::Acquire) != 0
                || self.part_preview_active())
    }
    pub(crate) fn stop_part_preview(&self) {
        self.send(Request::StopPartPreview);
    }
    pub(crate) fn take_part_preview_error(&self) -> Option<String> {
        self.mailbox
            .part_preview_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
    pub(crate) fn part_preview_active(&self) -> bool {
        self.mailbox.part_preview_active.load(Ordering::Acquire)
    }
    pub fn test_tone(&self) -> mpsc::Receiver<Result<String, String>> {
        let (reply, receiver) = mpsc::sync_channel(1);
        self.send(Request::TestTone(reply));
        receiver
    }
    pub fn change_soundfont(
        &self,
        path: std::path::PathBuf,
    ) -> mpsc::Receiver<Result<String, String>> {
        let (sender, rx) = mpsc::sync_channel(1);
        self.send(Request::Soundfont(path, sender));
        rx
    }
}
impl Drop for AudioService {
    fn drop(&mut self) {
        self.mailbox.stopping.store(true, Ordering::Release);
        // Wake an idle worker. A full queue already guarantees a wakeup.
        let _ = self.sender.try_send(Queued {
            request: Some(Request::Shutdown),
            bytes: 0,
            mailbox: Arc::clone(&self.mailbox),
        });
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
// MIDI controllers, pitch bends and channel modes are channel-global,
// regardless of the track that contains their bytes. Muting a lesson track
// must never drop control messages for a surviving backing channel.
fn accompaniment_song(song: &Song, learned_track: u16) -> Song {
    use crate::midi::Command;
    use std::collections::HashMap;
    let mut background = song.clone();
    background.notes.retain(|n| n.track != learned_track);
    let first_note: HashMap<u8, f64> =
        background
            .notes
            .iter()
            .fold(HashMap::new(), |mut map, note| {
                map.entry(note.channel)
                    .and_modify(|at| *at = f64::min(*at, note.start))
                    .or_insert(note.start);
                map
            });
    // A program change on another backing track *after* its first note
    // cannot supply the initial patch for that note.
    let backing_initial_programs: HashMap<u8, f64> = song
        .commands
        .iter()
        .filter(|event| event.track != learned_track)
        .filter_map(|event| match event.command {
            Command::Program { channel, .. } => Some((channel, event.at)),
            _ => None,
        })
        .fold(HashMap::new(), |mut map, (channel, at)| {
            map.entry(channel)
                .and_modify(|earliest| *earliest = f64::min(*earliest, at))
                .or_insert(at);
            map
        });
    background.commands.retain(|event| {
        if event.track != learned_track {
            return true;
        }
        match &event.command {
            Command::Program { channel, .. } => first_note.get(channel).is_some_and(|first| {
                event.at <= *first
                    && !backing_initial_programs
                        .get(channel)
                        .is_some_and(|backing_at| *backing_at <= *first)
            }),
            Command::Controller { channel, .. }
            | Command::PitchBend { channel, .. }
            | Command::ChannelPressure { channel, .. }
            | Command::KeyPressure { channel, .. } => first_note.contains_key(channel),
            Command::SystemExclusive { .. } => !background.notes.is_empty(),
        }
    });
    background
}
/// Prefer a FluidSynth channel not used by the original score. This keeps
/// live input note-offs and instrument changes away from backing voices when
/// the learner and another song track have the same source MIDI channel.
fn spare_live_channel(song: &Song) -> Option<u8> {
    use crate::midi::Command;
    let mut used = [false; 16];
    for note in &song.notes {
        used[usize::from(note.channel)] = true;
    }
    for cmd in &song.commands {
        let channel = match cmd.command {
            Command::Program { channel, .. }
            | Command::Controller { channel, .. }
            | Command::PitchBend { channel, .. }
            | Command::ChannelPressure { channel, .. }
            | Command::KeyPressure { channel, .. } => channel,
            Command::SystemExclusive { .. } => continue,
        };
        used[usize::from(channel)] = true;
    }
    (0u8..16)
        .rev()
        .find(|&ch| ch != 9 && !used[usize::from(ch)])
}
fn live_output_channel(original: u8, background_playing: bool, spare: Option<u8>) -> u8 {
    if original >= 16 {
        return original;
    }
    if background_playing && original != 9 {
        spare.unwrap_or(original)
    } else {
        original
    }
}
/// Reconstruct released damper-held notes only in a provably simple domain.
/// Multiple logical lanes may converge on one hardware channel, so do not
/// infer pedal ownership or the historical patch in that case. A reset
/// starts a fresh epoch. This deliberately does not model CC66 or CC69.
#[derive(Default)]
struct LiveSustain {
    lane: Option<u8>,
    invalid: bool,
    pedal: bool,
    attacked: bool,
    bank_mask: u8,
    patch_known: bool,
    tails: std::collections::BTreeMap<u8, u8>,
}
impl LiveSustain {
    fn invalidate(&mut self) {
        self.invalid = true;
        self.tails.clear();
    }
    fn observe(&mut self, lane: u8) {
        if self.lane.is_some_and(|old| old != lane) || external_output_channel(lane) == 9 {
            self.invalidate();
        }
        self.lane.get_or_insert(lane);
    }
    fn control(&mut self, event: crate::live_midi_controls::LiveControl) {
        use crate::live_midi_controls::LiveControl::*;
        match event {
            Controller(c, n, v) => {
                self.observe(c);
                match n {
                    64 if v < 128 => {
                        self.pedal = v >= 64;
                        if !self.pedal {
                            self.tails.clear();
                        }
                    }
                    0 if !self.attacked && v < 128 => self.bank_mask |= 1,
                    32 if !self.attacked && v < 128 => self.bank_mask |= 2,
                    121 if v < 128 => {
                        self.pedal = false;
                        self.invalidate();
                    }
                    _ => self.invalidate(),
                }
            }
            Program(c, p) => {
                self.observe(c);
                if self.attacked || p >= 128 {
                    self.invalidate();
                } else {
                    self.patch_known = self.bank_mask == 3;
                }
            }
            Bend(c, _) | Pressure(c, _) => {
                self.observe(c);
                self.invalidate();
            }
        }
    }
    fn attack(&mut self, lane: u8, pitch: u8, overlapping: bool) {
        self.observe(lane);
        self.attacked = true;
        if overlapping || self.tails.contains_key(&pitch) {
            self.invalidate();
        }
    }
    fn release(&mut self, lane: u8, pitch: u8, velocity: u8) {
        if !self.invalid && self.lane == Some(lane) && self.pedal {
            // At most 128 distinct pitches, never an unbounded event log.
            self.tails.insert(pitch, velocity);
        }
    }
    fn owns_pedal(&self) -> bool {
        !self.invalid && self.pedal && self.lane.is_some()
    }
    fn can_restore(&self) -> bool {
        self.owns_pedal() && self.patch_known
    }
}
/// Keep each logical history independent; a destination must also prove
/// that no other touched lane maps onto its physical channel. Never infer
/// a recoverable merged bank/program or damper state.
#[derive(Default)]
struct LiveSustainSet {
    lanes: std::collections::BTreeMap<u8, LiveSustain>,
    invalid: bool,
}
impl LiveSustainSet {
    fn lane_mut(&mut self, lane: u8) -> &mut LiveSustain {
        let history = self.lanes.entry(lane).or_default();
        if self.invalid {
            history.invalidate();
        }
        history
    }
    fn invalidate(&mut self) {
        self.invalid = true;
        for history in self.lanes.values_mut() {
            history.invalidate();
        }
    }
    fn invalidate_lane(&mut self, lane: u8) {
        self.lane_mut(lane).invalidate();
    }
    fn control(&mut self, event: crate::live_midi_controls::LiveControl) {
        use crate::live_midi_controls::LiveControl::*;
        let lane = match event {
            Controller(c, 121, _) => {
                // Snapshot clears absolute controls for every lane; any
                // historical tail might have lost its pedal configuration.
                self.invalidate();
                c
            }
            Controller(c, _, _) | Program(c, _) | Bend(c, _) | Pressure(c, _) => c,
        };
        self.lane_mut(lane).control(event);
    }
    fn attack(&mut self, lane: u8, pitch: u8, overlapping: bool) {
        self.lane_mut(lane).attack(lane, pitch, overlapping);
    }
    fn release(&mut self, lane: u8, pitch: u8, velocity: u8) {
        if let Some(history) = self.lanes.get_mut(&lane) {
            history.release(lane, pitch, velocity);
        }
    }
    fn restore(&self, router: &mut midi_output::Router) {
        if self.invalid {
            return;
        }
        for (&lane, history) in &self.lanes {
            if !history.can_restore() {
                continue;
            }
            let channel = external_output_channel(lane);
            let physical = router.mapped_live_channel(channel);
            if self.lanes.keys().any(|&other| {
                other != lane
                    && router.mapped_live_channel(external_output_channel(other)) == physical
            }) {
                continue;
            }
            for (&pitch, &velocity) in &history.tails {
                router.restore_live_tail(lane, channel, pitch, velocity);
            }
        }
    }
}

/// Bound reconstruction work as well as memory. Releases of rejected
/// excess attacks must never decrement the admitted physical voice count.
#[derive(Default)]
struct LiveVoices {
    held: std::collections::BTreeMap<(u8, u8), Vec<u8>>,
    suppressed: std::collections::BTreeMap<(u8, u8), u32>,
    controls: crate::live_midi_controls::LiveControls,
    sustain: LiveSustainSet,
    count: usize,
}
impl LiveVoices {
    fn clear(&mut self) {
        self.held.clear();
        self.suppressed.clear();
        self.count = 0;
        self.controls.clear();
        self.sustain = LiveSustainSet::default();
    }
    fn admit(&mut self, c: u8, p: u8, v: u8) -> bool {
        let key = (c, p);
        self.sustain.attack(c, p, self.held.contains_key(&key));
        if self.count >= 4096
            || self.held.get(&key).is_some_and(|s| s.len() >= 64)
            || self.suppressed.contains_key(&key)
        {
            self.sustain.invalidate_lane(c);
            let n = self.suppressed.entry(key).or_default();
            *n = n.saturating_add(1);
            return false;
        }
        self.held.entry(key).or_default().push(v);
        self.count += 1;
        true
    }
    fn release(&mut self, c: u8, p: u8) -> bool {
        let key = (c, p);
        if let Some(n) = self.suppressed.get_mut(&key) {
            *n -= 1;
            if *n == 0 {
                self.suppressed.remove(&key);
            }
            return false;
        }
        if let Some(s) = self.held.get_mut(&key) {
            if let Some(velocity) = s.pop() {
                self.sustain.release(c, p, velocity);
            }
            self.count -= 1;
            if s.is_empty() {
                self.held.remove(&key);
            }
        }
        true
    }
    fn remove_lane(&mut self, c: u8) -> Vec<(u8, usize)> {
        self.controls.remove_lane(c);
        self.sustain.invalidate_lane(c);
        let mut removed = Vec::new();
        self.held.retain(|&(ch, p), s| {
            if c == ch {
                self.count -= s.len();
                removed.push((p, s.len()));
                false
            } else {
                true
            }
        });
        self.suppressed.retain(|&(ch, _), _| ch != c);
        removed
    }
}
fn emit_live_control(out: &midi_output::OutputSet, event: crate::live_midi_controls::LiveControl) {
    use crate::live_midi_controls::LiveControl::*;
    out.each_user(|r| match event {
        Controller(c, n, v) => r.live_controller(c, external_output_channel(c), n, v),
        Program(c, p) => {
            r.observe_live(c, external_output_channel(c));
            r.program(r.mapped_live_channel(external_output_channel(c)), p);
        }
        Bend(c, v) => {
            r.observe_live(c, external_output_channel(c));
            r.bend(r.mapped_live_channel(external_output_channel(c)), v);
        }
        Pressure(c, v) => {
            r.observe_live(c, external_output_channel(c));
            r.channel_pressure(r.mapped_live_channel(external_output_channel(c)), v);
        }
    });
}
fn external_output_channel(channel: u8) -> u8 {
    if crate::synth::EXTERNAL_PERCUSSION_LANES.contains(&channel) {
        9
    } else if (17..=31).contains(&channel) {
        (channel - 16) % 16
    } else {
        channel
    }
}
fn reset(s: &Synth) {
    s.reset_playback_channels();
}
/// CC121 does not clear Bank Select. Restore the bank state assumed by a
/// freshly reset Timeline before selecting its baseline program.
fn reset_external_patch<T: MidiSink>(out: &mut T, channel: u8, bank_select: bool) {
    if bank_select && channel != 9 {
        out.controller(channel, 0, 0);
        out.controller(channel, 32, 0);
    }
    out.program(channel, 0);
    out.bend(channel, 0);
}
fn reset_external_channel_controls<T: MidiSink>(
    router: &mut Option<T>,
    bank_select: bool,
    volume: bool,
    all_sound_off: bool,
    gm2: bool,
    full_master_volume: bool,
) {
    if !bank_select && !volume && !all_sound_off && !gm2 && !full_master_volume {
        return;
    }
    if let Some(out) = router {
        use crate::native_midi_endpoint::{ResetOptions, ResetRecord, raw_reset};
        let opts = ResetOptions {
            all_notes_sound_off: all_sound_off,
            banks: bank_select,
            volume,
            gm2,
            master_volume: full_master_volume,
            ..Default::default()
        };
        for event in raw_reset(None, opts, 440, true) {
            match event {
                ResetRecord::Controller(c, n, v) => {
                    // Preserve the Linux pedal release safety extension.
                    if all_sound_off && n == 123 {
                        out.controller(c, 64, 0);
                    }
                    out.controller(c, n, v);
                }
                ResetRecord::Program(c, p) => out.program(c, p),
                ResetRecord::SysEx(data) => out.sysex(0xf0, &data[1..]),
                ResetRecord::QueueBarrier | ResetRecord::LocalOff => {}
            }
        }
        if gm2 {
            out.reapply_tuning();
        }
    }
}
/// A minimal playback destination. Implemented by ALSA and by the offline
/// test sink, so the worker can route external MIDI when FluidSynth fails.
trait MidiSink {
    fn accepts_song_channel(&self, _channel: u8) -> bool {
        true
    }
    fn metronome_on(&mut self, channel: u8, pitch: u8, velocity: u8) {
        self.note_on(channel, pitch, velocity);
    }
    fn metronome_off(&mut self, channel: u8, pitch: u8) {
        self.note_off(channel, pitch);
    }
    fn metronome_program(&mut self, channel: u8, program: u8) {
        self.program(channel, program);
    }
    fn song_action(&mut self, action: &Action) {
        use crate::midi::Command;
        let channel = match action {
            Action::Reset => return,
            Action::RestoreProgram { channel, .. }
            | Action::RestoreBank { channel, .. }
            | Action::NoteOn { channel, .. }
            | Action::NoteOff { channel, .. } => Some(*channel),
            Action::Command(c) => match c {
                Command::Program { channel, .. }
                | Command::Controller { channel, .. }
                | Command::PitchBend { channel, .. }
                | Command::KeyPressure { channel, .. }
                | Command::ChannelPressure { channel, .. } => Some(*channel),
                Command::SystemExclusive { .. } => None,
            },
        };
        if channel.is_some_and(|c| !self.accepts_song_channel(c)) {
            return;
        }
        match action {
            Action::Reset => {}
            Action::RestoreProgram { channel, program } => self.program(*channel, *program),
            Action::RestoreBank { channel, msb, lsb } => {
                self.controller(*channel, 0, *msb);
                self.controller(*channel, 32, *lsb);
            }
            Action::NoteOn {
                channel,
                pitch,
                velocity,
            } => self.note_on(*channel, *pitch, *velocity),
            Action::NoteOff { channel, pitch } => self.note_off(*channel, *pitch),
            Action::Command(c) => match c {
                Command::Program { channel, program } => self.program(*channel, *program),
                Command::Controller {
                    channel,
                    controller,
                    value,
                } => self.controller(*channel, *controller, *value),
                Command::PitchBend { channel, value } => self.bend(*channel, *value),
                Command::KeyPressure {
                    channel,
                    key,
                    value,
                } => self.key_pressure(*channel, *key, *value),
                Command::ChannelPressure { channel, value } => {
                    self.channel_pressure(*channel, *value)
                }
                Command::SystemExclusive { status, data } => self.sysex(*status, data),
            },
        }
    }
    fn reapply_tuning(&mut self) {}
    fn reset(&mut self, bank_select: bool);
    fn note_on(&mut self, channel: u8, pitch: u8, velocity: u8);
    fn note_off(&mut self, channel: u8, pitch: u8);
    fn program(&mut self, channel: u8, program: u8);
    fn controller(&mut self, channel: u8, controller: u8, value: u8);
    fn bend(&mut self, channel: u8, value: i16);
    fn key_pressure(&mut self, channel: u8, key: u8, value: u8);
    fn channel_pressure(&mut self, channel: u8, value: u8);
    fn sysex(&mut self, status: u8, data: &[u8]);
}
impl MidiSink for midi_output::Router {
    fn accepts_song_channel(&self, channel: u8) -> bool {
        midi_output::Router::accepts_song_channel(self, channel)
    }
    fn song_action(&mut self, a: &Action) {
        use crate::midi::Command;
        let c = match a {
            Action::Reset => return,
            Action::RestoreProgram { channel, .. }
            | Action::RestoreBank { channel, .. }
            | Action::NoteOn { channel, .. }
            | Action::NoteOff { channel, .. } => *channel,
            Action::Command(Command::SystemExclusive { status, data }) => {
                self.sysex(*status, data);
                return;
            }
            Action::Command(
                Command::Program { channel, .. }
                | Command::Controller { channel, .. }
                | Command::PitchBend { channel, .. }
                | Command::KeyPressure { channel, .. }
                | Command::ChannelPressure { channel, .. },
            ) => *channel,
        };
        if !self.accepts_song_channel(c) {
            return;
        }
        let mapped = self.mapped_channel(c);
        match a {
            Action::NoteOn {
                pitch, velocity, ..
            } => self.aux_on(midi_output::AuxSource::Score, c, *pitch, *velocity),
            Action::NoteOff { pitch, .. } => self.aux_off(midi_output::AuxSource::Score, c, *pitch),
            Action::RestoreProgram { program, .. } => self.program(mapped, *program),
            Action::RestoreBank { msb, lsb, .. } => {
                self.controller(mapped, 0, *msb);
                self.controller(mapped, 32, *lsb);
            }
            Action::Command(Command::Program { program, .. }) => self.program(mapped, *program),
            Action::Command(Command::Controller {
                controller, value, ..
            }) => self.controller(mapped, *controller, *value),
            Action::Command(Command::PitchBend { value, .. }) => self.bend(mapped, *value),
            Action::Command(Command::KeyPressure { key, value, .. }) => {
                self.key_pressure(mapped, *key, *value)
            }
            Action::Command(Command::ChannelPressure { value, .. }) => {
                self.channel_pressure(mapped, *value)
            }
            _ => unreachable!(),
        }
    }
    fn metronome_on(&mut self, channel: u8, pitch: u8, velocity: u8) {
        self.aux_on(midi_output::AuxSource::Metronome, channel, pitch, velocity);
    }
    fn metronome_off(&mut self, channel: u8, pitch: u8) {
        self.aux_off(midi_output::AuxSource::Metronome, channel, pitch);
    }
    fn reapply_tuning(&mut self) {
        self.apply_tuning();
    }
    fn reset(&mut self, bank_select: bool) {
        self.all_off();
        // Return every hardware channel to the same baseline as FluidSynth.
        // Otherwise a seek into a different MIDI can inherit an old program
        // or pitch bend if its SMF omits an explicit initialization event.
        for channel in 0..16 {
            self.controller(channel, 121, 0);
            reset_external_patch(self, channel, bank_select);
        }
        self.apply_tuning();
    }
    fn note_on(&mut self, c: u8, p: u8, v: u8) {
        midi_output::Router::note_on(self, c, p, v);
    }
    fn note_off(&mut self, c: u8, p: u8) {
        midi_output::Router::note_off(self, c, p);
    }
    fn program(&mut self, c: u8, p: u8) {
        midi_output::Router::program(self, c, p);
    }
    fn controller(&mut self, c: u8, n: u8, v: u8) {
        midi_output::Router::controller(self, c, n, v);
    }
    fn bend(&mut self, c: u8, v: i16) {
        midi_output::Router::bend(self, c, v);
    }
    fn key_pressure(&mut self, c: u8, key: u8, value: u8) {
        midi_output::Router::key_pressure(self, c, key, value);
    }
    fn channel_pressure(&mut self, c: u8, value: u8) {
        midi_output::Router::channel_pressure(self, c, value);
    }
    fn sysex(&mut self, status: u8, data: &[u8]) {
        midi_output::Router::sysex(self, status, data);
    }
}

impl MidiSink for midi_output::OutputSet {
    fn song_action(&mut self, a: &Action) {
        self.each(|r| r.song_action(a));
    }
    fn metronome_on(&mut self, c: u8, p: u8, v: u8) {
        self.aux_on(midi_output::AuxSource::Metronome, c, p, v);
    }
    fn metronome_off(&mut self, c: u8, p: u8) {
        self.aux_off(midi_output::AuxSource::Metronome, c, p);
    }
    fn metronome_program(&mut self, c: u8, p: u8) {
        self.each_metronome(|r| r.program(r.mapped_channel(c), p));
    }
    fn reapply_tuning(&mut self) {
        self.each(|r| r.apply_tuning());
    }
    fn reset(&mut self, b: bool) {
        self.each(|r| MidiSink::reset(r, b));
    }
    fn note_on(&mut self, c: u8, p: u8, v: u8) {
        self.each(|r| r.note_on(c, p, v));
    }
    fn note_off(&mut self, c: u8, p: u8) {
        self.each(|r| r.note_off(c, p));
    }
    fn program(&mut self, c: u8, p: u8) {
        self.each(|r| r.program(c, p));
    }
    fn controller(&mut self, c: u8, n: u8, v: u8) {
        self.each(|r| r.controller(c, n, v));
    }
    fn bend(&mut self, c: u8, v: i16) {
        self.each(|r| r.bend(c, v));
    }
    fn key_pressure(&mut self, c: u8, k: u8, v: u8) {
        self.each(|r| r.key_pressure(c, k, v));
    }
    fn channel_pressure(&mut self, c: u8, v: u8) {
        self.each(|r| r.channel_pressure(c, v));
    }
    fn sysex(&mut self, status: u8, data: &[u8]) {
        self.each(|r| r.sysex(status, data));
    }
}

#[derive(Clone, Copy)]
struct MidiPermissions {
    sysex: bool,
    bank_select: bool,
    program_change: bool,
    program_override_mask: u16,
}

impl MidiPermissions {
    fn permits_program_change(self, channel: u8) -> bool {
        self.program_change || (channel < 16 && self.program_override_mask & (1u16 << channel) != 0)
    }
}

#[cfg(test)]
const ALL_MIDI_PERMISSIONS: MidiPermissions = MidiPermissions {
    sysex: true,
    bank_select: true,
    program_change: true,
    program_override_mask: u16::MAX,
};

#[derive(Default)]
struct SynthVoiceTracker {
    current: std::collections::HashMap<(u8, u8), usize>,
}

impl SynthVoiceTracker {
    fn note_on(&mut self, note_id: usize, channel: u8, pitch: u8) {
        self.current.insert((channel, pitch), note_id);
    }

    fn note_off(&mut self, note_id: usize, channel: u8, pitch: u8) -> bool {
        let key = (channel, pitch);
        if self.current.get(&key) == Some(&note_id) {
            self.current.remove(&key);
            true
        } else {
            false
        }
    }

    fn release_channel(&mut self, channel: u8) {
        self.current.retain(|(ch, _), _| *ch != channel);
    }

    fn clear(&mut self) {
        self.current.clear();
    }
}

#[cfg(test)]
mod synth_voice_tracker_tests {
    use super::SynthVoiceTracker;

    #[test]
    fn stale_noteoff_does_not_stop_the_latest_same_key_attack() {
        let mut tracker = SynthVoiceTracker::default();
        tracker.note_on(0, 0, 60);
        tracker.note_on(1, 0, 60);
        assert!(!tracker.note_off(0, 0, 60));
        assert_eq!(tracker.current.get(&(0, 60)), Some(&1));
        assert!(tracker.note_off(1, 0, 60));
        assert!(!tracker.current.contains_key(&(0, 60)));
    }

    #[test]
    fn channel_mode_clear_does_not_affect_other_channels() {
        let mut tracker = SynthVoiceTracker::default();
        tracker.note_on(0, 0, 60);
        tracker.note_on(1, 1, 60);
        tracker.release_channel(0);
        assert!(!tracker.current.contains_key(&(0, 60)));
        assert_eq!(tracker.current.get(&(1, 60)), Some(&1));
    }
}

fn emit_synth_actions(
    synth: Option<&Synth>,
    tracker: &mut SynthVoiceTracker,
    events: Vec<SynthAction>,
    voice_on: bool,
    permissions: MidiPermissions,
) {
    for event in events {
        match event {
            SynthAction::Reset => {
                if let Some(synth) = synth {
                    reset(synth);
                }
                tracker.clear();
            }
            SynthAction::RestoreProgram { channel, program } => {
                if voice_on
                    && permissions.permits_program_change(channel)
                    && let Some(synth) = synth
                {
                    synth.program(channel, program);
                }
            }
            SynthAction::RestoreBank { channel, msb, lsb } => {
                if voice_on
                    && permissions.bank_select
                    && let Some(synth) = synth
                {
                    synth.controller(channel, 0, msb);
                    synth.controller(channel, 32, lsb);
                }
            }
            SynthAction::NoteOn {
                note_id,
                channel,
                pitch,
                velocity,
            } => {
                if voice_on && let Some(synth) = synth {
                    synth.start(channel, pitch, velocity);
                    tracker.note_on(note_id, channel, pitch);
                }
            }
            SynthAction::NoteOff {
                note_id,
                channel,
                pitch,
            } => {
                if voice_on
                    && tracker.note_off(note_id, channel, pitch)
                    && let Some(synth) = synth
                {
                    synth.stop(channel, pitch);
                }
            }
            SynthAction::Command(command) => {
                if (matches!(command, crate::midi::Command::SystemExclusive { .. })
                    && !permissions.sysex)
                    || matches!(&command, crate::midi::Command::Program { channel, .. }
                        if !permissions.permits_program_change(*channel))
                    || (matches!(
                        command,
                        crate::midi::Command::Controller {
                            controller: 0 | 32,
                            ..
                        }
                    ) && !permissions.bank_select)
                {
                    continue;
                }
                if let Some(synth) = synth {
                    synth.command(&command);
                }
                if let crate::midi::Command::Controller {
                    channel,
                    controller: 120 | 123..=127,
                    ..
                } = command
                {
                    tracker.release_channel(channel);
                }
            }
        }
    }
}

fn emit_external_metronome_click<T: MidiSink>(
    sink: &mut T,
    sounding: &mut Option<(u8, u8)>,
    settings: &metronome::Settings,
    click: metronome::Click,
) {
    if let Some((channel, note)) = sounding.take() {
        sink.metronome_off(channel, note);
    }
    sink.metronome_on(settings.channel, click.note, click.velocity);
    *sounding = Some((settings.channel, click.note));
}

fn configure_external_metronome<T: MidiSink>(
    sink: &mut T,
    sounding: &mut Option<(u8, u8)>,
    settings: &metronome::Settings,
) {
    if let Some((channel, note)) = sounding.take() {
        sink.metronome_off(channel, note);
    }
    if let Some(program) = settings.program {
        sink.metronome_program(settings.channel, program);
    }
}

fn clear_part_preview_error(mailbox: &MailboxState) {
    mailbox
        .part_preview_error
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
}

fn emit_part_preview(
    synth: Option<&Synth>,
    router: &mut Option<midi_output::OutputSet>,
    events: Vec<Action>,
) {
    for event in events {
        match event {
            Action::NoteOn {
                channel,
                pitch,
                velocity,
            } => {
                if let Some(s) = synth {
                    s.start(16, pitch, velocity);
                }
                if let Some(out) = router {
                    out.part_preview_on(channel, pitch, velocity);
                }
            }
            Action::NoteOff { channel, pitch } => {
                if let Some(s) = synth {
                    s.stop(16, pitch);
                }
                if let Some(out) = router {
                    out.aux_off(midi_output::AuxSource::PartPreview, channel, pitch);
                }
            }
            _ => {}
        }
    }
}

fn emit_timeline<T: MidiSink>(
    synth: Option<&Synth>,
    tracker: &mut SynthVoiceTracker,
    router: &mut Option<T>,
    local: bool,
    events: TimelineOutput,
    voice_on: bool,
    permissions: MidiPermissions,
) {
    emit_midi_with_preferences(None, router, false, events.midi, voice_on, permissions);
    if local {
        emit_synth_actions(synth, tracker, events.synth, voice_on, permissions);
    }
}

fn emit_midi_with_preferences<T: MidiSink>(
    s: Option<&Synth>,
    router: &mut Option<T>,
    local: bool,
    events: Vec<Action>,
    voice_on: bool,
    permissions: MidiPermissions,
) {
    for a in events {
        match a {
            Action::Reset => {
                if let Some(s) = s {
                    reset(s);
                }
                if let Some(out) = router {
                    out.reset(permissions.bank_select);
                }
            }
            Action::RestoreProgram { channel, program } => {
                if voice_on && permissions.permits_program_change(channel) {
                    if local && let Some(s) = s {
                        s.program(channel, program);
                    }
                    if let Some(out) = router {
                        out.song_action(&a);
                    }
                }
            }
            Action::RestoreBank { channel, msb, lsb } => {
                if voice_on && permissions.bank_select {
                    if local && let Some(s) = s {
                        s.controller(channel, 0, msb);
                        s.controller(channel, 32, lsb);
                    }
                    if let Some(out) = router {
                        out.song_action(&a);
                    }
                }
            }
            Action::NoteOn {
                channel,
                pitch,
                velocity,
            } => {
                if voice_on {
                    if local && let Some(s) = s {
                        s.start(channel, pitch, velocity);
                    }
                    if let Some(out) = router {
                        out.song_action(&a);
                    }
                }
            }
            Action::NoteOff { channel, pitch } => {
                if voice_on {
                    if local && let Some(s) = s {
                        s.stop(channel, pitch);
                    }
                    if let Some(out) = router {
                        out.song_action(&a);
                    }
                }
            }
            Action::Command(ref c) => {
                if (matches!(c, crate::midi::Command::SystemExclusive { .. }) && !permissions.sysex)
                    || matches!(&c, crate::midi::Command::Program { channel, .. }
                        if !permissions.permits_program_change(*channel))
                    || (matches!(
                        c,
                        crate::midi::Command::Controller {
                            controller: 0 | 32,
                            ..
                        }
                    ) && !permissions.bank_select)
                {
                    continue;
                }
                if local && let Some(s) = s {
                    s.command(c);
                }
                if let Some(out) = router {
                    out.song_action(&a);
                }
            }
        }
    }
}

// Keep the default enabled for direct routing tests and synthetic callers.
// The audio worker passes the persisted user policy explicitly.
#[cfg(test)]
fn emit<T: MidiSink>(
    s: Option<&Synth>,
    router: &mut Option<T>,
    local: bool,
    events: Vec<Action>,
    voice_on: bool,
) {
    emit_midi_with_preferences(s, router, local, events, voice_on, ALL_MIDI_PERMISSIONS);
}
#[cfg(test)]
mod tests;

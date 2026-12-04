// SPDX-License-Identifier: AGPL-3.0-only
//! ALSA Sequencer capture: automatic MIDI source discovery and hotplug.
use crate::midi_devices::{DeviceSettings, Profiles};
use crate::midi_prefs::Mode;
use crate::synth::EXTERNAL_PERCUSSION_LANES;
use alsa::{
    Direction,
    seq::{
        Addr, ClientIter, EventType, PortCap, PortIter, PortSubscribe, PortSubscribeIter, PortType,
        QuerySubsType, Seq,
    },
};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Linux multi-window policy: only the most recently activated player
/// receives musical input. Losing desktop focus alone keeps the owner.
#[derive(Default)]
pub struct WindowOwner {
    next: u64,
    order: Vec<u64>,
    since: Option<Instant>,
}
impl WindowOwner {
    pub fn register(&mut self, now: Instant) -> u64 {
        self.next += 1;
        let id = self.next;
        self.order.push(id);
        self.since = Some(now);
        id
    }
    pub fn activate(&mut self, id: u64, now: Instant) {
        if self.order.last() != Some(&id) && self.order.contains(&id) {
            self.order.retain(|&entry| entry != id);
            self.order.push(id);
            self.since = Some(now);
        }
    }
    pub fn remove(&mut self, id: u64, now: Instant) {
        let was_owner = self.order.last() == Some(&id);
        self.order.retain(|&entry| entry != id);
        if was_owner {
            self.since = (!self.order.is_empty()).then_some(now);
        }
    }
    pub fn since(&self, id: u64) -> Option<Instant> {
        if self.order.last() == Some(&id) {
            self.since
        } else {
            None
        }
    }
}
/// Recognized broadcast MIDI Machine Control commands. No arbitrary SysEx
/// reaches the UI, synth or external outputs; addressed commands need an
/// explicit device-ID policy (not provided by this Linux port).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Play,
    FastForward,
    Rewind,
    RecordStrobe,
}
impl Transport {
    pub(crate) fn decode(data: &[u8]) -> Option<Self> {
        match data {
            [0xf0, 0x7f, 0x7f, 0x06, 0x02, 0xf7] => Some(Self::Play),
            [0xf0, 0x7f, 0x7f, 0x06, 0x04, 0xf7] => Some(Self::FastForward),
            [0xf0, 0x7f, 0x7f, 0x06, 0x05, 0xf7] => Some(Self::Rewind),
            [0xf0, 0x7f, 0x7f, 0x06, 0x06, 0xf7] => Some(Self::RecordStrobe),
            _ => None,
        }
    }
    pub(crate) fn shortcut_key(self) -> &'static str {
        match self {
            Self::Play => "mmc_play",
            Self::FastForward => "mmc_forward",
            Self::Rewind => "mmc_rewind",
            Self::RecordStrobe => "mmc_record",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MidiMessage {
    Transport(Transport),
    NoteOn {
        channel: u8,
        pitch: u8,
        velocity: u8,
    },
    NoteOff {
        channel: u8,
        pitch: u8,
    },
    Control {
        channel: u8,
        controller: u8,
        value: u8,
    },
    Program {
        channel: u8,
        program: u8,
    },
    PitchBend {
        channel: u8,
        value: i16,
    },
    KeyPressure {
        channel: u8,
        key: u8,
        value: u8,
    },
    ChannelPressure {
        channel: u8,
        value: u8,
    },
    DeviceCount(usize),
    DeviceList(Vec<String>),
    Inventory(Vec<String>, Vec<String>),
    DeviceLost,
    LiveLaneLimit,
}
#[derive(Clone, Debug)]
pub struct MidiPacket {
    pub message: MidiMessage,
    pub received_at: Instant,
    generation: u64,
    cleanup: bool,
}
impl MidiPacket {
    fn new(message: MidiMessage) -> Self {
        Self {
            message,
            received_at: Instant::now(),
            generation: 0,
            cleanup: false,
        }
    }
    pub fn discovery(&self) -> bool {
        matches!(
            &self.message,
            MidiMessage::DeviceCount(_) | MidiMessage::DeviceList(_) | MidiMessage::Inventory(..)
        )
    }
    pub fn cleanup(&self) -> bool {
        self.cleanup
    }
    pub fn accepts_generation(&self, requested: u64) -> bool {
        // Lane cleanup is ordered in the same FIFO as musical events and
        // must survive a second reconfiguration before GTK drains it.
        self.cleanup
            || self.discovery()
            || matches!(self.message, MidiMessage::DeviceLost)
            || self.generation == requested
    }
    pub fn age_seconds(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.received_at)
            .as_secs_f64()
    }
}
#[cfg(test)]
pub fn start() -> (MidiReceiver, MidiWorker) {
    start_with_mode(Mode::All)
}
#[cfg(test)]
pub fn start_isolated() -> (MidiReceiver, MidiWorker) {
    start_with_mode_and_isolation(Mode::All, true)
}
pub fn start_isolated_mode(mode: Mode) -> (MidiReceiver, MidiWorker) {
    start_with_mode_and_isolation(mode, true)
}
#[cfg(test)]
pub fn start_with_mode(initial_mode: Mode) -> (MidiReceiver, MidiWorker) {
    start_with_mode_and_isolation(initial_mode, false)
}
const MAX_INPUT_PACKETS: usize = 8192;
const MAX_DISCOVERY_BYTES: usize = 64 * 1024;
const MAX_DISCOVERY_NAMES: usize = 1024;

// Discovery is a replaceable snapshot, never an accumulating stream of
// heap-backed device lists. Musical events retain their independent FIFO.
#[derive(Default)]
struct Discovery {
    count: Option<usize>,
    names: Option<Vec<String>>,
    inventory: Option<(Vec<String>, Vec<String>)>,
}
impl Discovery {
    fn new(count: usize, mut names: Vec<String>) -> Self {
        names.sort();
        names.dedup();
        let unique = names.len();
        let mut bytes = 0usize;
        names.truncate(MAX_DISCOVERY_NAMES);
        names.retain(|name| {
            let next = bytes.saturating_add(name.len());
            if next > MAX_DISCOVERY_BYTES {
                return false;
            }
            bytes = next;
            true
        });
        if names.len() != unique {
            eprintln!(
                "MIDI : découverte limitée à {MAX_DISCOVERY_NAMES} noms / {MAX_DISCOVERY_BYTES} octets"
            );
        }
        names.shrink_to_fit();
        Self {
            count: Some(count),
            names: Some(names),
            inventory: None,
        }
    }
    fn pop(&mut self) -> Option<MidiPacket> {
        self.count
            .take()
            .map(MidiMessage::DeviceCount)
            .or_else(|| self.names.take().map(MidiMessage::DeviceList))
            .or_else(|| {
                self.inventory
                    .take()
                    .map(|(i, o)| MidiMessage::Inventory(i, o))
            })
            .map(MidiPacket::new)
    }
}
pub struct MidiReceiver {
    fifo: mpsc::Receiver<MidiPacket>,
    discovery: Arc<Mutex<Discovery>>,
}
impl MidiReceiver {
    pub fn try_recv(&self) -> Result<MidiPacket, mpsc::TryRecvError> {
        if let Some(packet) = self
            .discovery
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop()
        {
            return Ok(packet);
        }
        self.fifo.try_recv()
    }
    #[cfg(test)]
    pub(crate) fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<MidiPacket, mpsc::RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.try_recv() {
                Ok(packet) => return Ok(packet),
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(mpsc::RecvTimeoutError::Disconnected);
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(mpsc::RecvTimeoutError::Timeout);
            }
            // The GUI polls nonblocking; test consumers also need to
            // notice new discovery snapshots when the FIFO is empty.
            match self
                .fifo
                .recv_timeout(remaining.min(Duration::from_millis(5)))
            {
                Ok(packet) => return Ok(packet),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return self
                        .try_recv()
                        .map_err(|_| mpsc::RecvTimeoutError::Disconnected);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

// The worker must never block waiting for GTK, including on shutdown.
// If FIFO delivery becomes impossible, stop capture entirely so the GUI
// can release its notes and report an interrupted take instead of losing
// individual NoteOff/controller messages and carrying on.
struct PacketSender {
    sender: mpsc::SyncSender<MidiPacket>,
    running: Arc<AtomicBool>,
    overflow: Arc<AtomicBool>,
    generation: Cell<u64>,
    discovery: Arc<Mutex<Discovery>>,
}
impl PacketSender {
    fn publish_discovery(&self, count: usize, names: Vec<String>) {
        if self.running.load(Ordering::Acquire) {
            let snapshot = Discovery::new(count, names);
            *self.discovery.lock().unwrap_or_else(|e| e.into_inner()) = snapshot;
        }
    }
    fn publish_inventory(&self, count: usize, inputs: Vec<String>, mut outputs: Vec<String>) {
        if self.running.load(Ordering::Acquire) {
            let mut snapshot = Discovery::new(count, inputs);
            outputs.sort();
            outputs.truncate(MAX_DISCOVERY_NAMES);
            let mut bytes = 0usize;
            outputs.retain(|n| {
                bytes = bytes.saturating_add(n.len());
                bytes <= MAX_DISCOVERY_BYTES
            });
            snapshot.inventory = Some((snapshot.names.clone().unwrap_or_default(), outputs));
            *self.discovery.lock().unwrap_or_else(|e| e.into_inner()) = snapshot;
        }
    }
    fn reset(&self, message: MidiMessage) -> Result<(), ()> {
        let mut packet = MidiPacket::new(message);
        packet.cleanup = true;
        self.send(packet)
    }
    fn send(&self, mut packet: MidiPacket) -> Result<(), ()> {
        packet.generation = self.generation.get();
        if !self.running.load(Ordering::Acquire) {
            return Err(());
        }
        match self.sender.try_send(packet) {
            Ok(()) => Ok(()),
            Err(error) => {
                if matches!(error, mpsc::TrySendError::Full(_)) {
                    self.overflow.store(true, Ordering::Release);
                }
                self.running.store(false, Ordering::Release);
                Err(())
            }
        }
    }
}
#[derive(Default)]
struct RequestedSettings {
    generation: u64,
    mode: Option<Mode>,
    profiles: Option<Profiles>,
    reset_capture: bool,
    octave: Option<i8>,
}
#[derive(Default)]
struct PendingSettings {
    requested: Mutex<RequestedSettings>,
    generation: AtomicU64,
}
impl PendingSettings {
    fn update(&self, apply: impl FnOnce(&mut RequestedSettings)) {
        let mut requested = self.requested.lock().unwrap_or_else(|e| e.into_inner());
        apply(&mut requested);
        requested.generation = requested.generation.wrapping_add(1);
        self.generation
            .store(requested.generation, Ordering::Release);
    }
    fn take(&self) -> RequestedSettings {
        let mut requested = self.requested.lock().unwrap_or_else(|e| e.into_inner());
        RequestedSettings {
            generation: requested.generation,
            mode: requested.mode.take(),
            profiles: requested.profiles.take(),
            reset_capture: std::mem::take(&mut requested.reset_capture),
            octave: requested.octave.take(),
        }
    }
}
fn start_with_mode_and_isolation(initial_mode: Mode, isolated: bool) -> (MidiReceiver, MidiWorker) {
    let (tx, fifo) = mpsc::sync_channel(MAX_INPUT_PACKETS);
    let discovery = Arc::new(Mutex::new(Discovery::default()));
    let receiver = MidiReceiver {
        fifo,
        discovery: Arc::clone(&discovery),
    };
    let settings = Arc::new(PendingSettings::default());
    let worker_settings = Arc::clone(&settings);
    let running = Arc::new(AtomicBool::new(true));
    let overflow = Arc::new(AtomicBool::new(false));
    let sender = PacketSender {
        sender: tx,
        running: Arc::clone(&running),
        overflow: Arc::clone(&overflow),
        generation: Cell::new(0),
        discovery,
    };
    let stop = Arc::clone(&running);
    let task = thread::Builder::new()
        .name("osyn-midi-input".into())
        .spawn(move || run(stop, sender, worker_settings, initial_mode, isolated))
        .expect("MIDI input thread");
    (
        receiver,
        MidiWorker {
            running,
            overflow,
            settings,
            task: Some(task),
        },
    )
}
pub struct MidiWorker {
    running: Arc<AtomicBool>,
    overflow: Arc<AtomicBool>,
    settings: Arc<PendingSettings>,
    task: Option<JoinHandle<()>>,
}
impl MidiWorker {
    pub fn set_mode(&self, mode: Mode) {
        self.settings
            .update(|requested| requested.mode = Some(mode));
    }
    pub fn set_profiles(&self, profiles: Profiles) {
        self.settings
            .update(|requested| requested.profiles = Some(profiles));
    }
    pub fn set_input_octave(&self, octave: i8) {
        self.settings
            .update(|requested| requested.octave = Some(octave.clamp(-5, 5)));
    }
    pub fn reset_capture(&self) {
        self.settings
            .update(|requested| requested.reset_capture = true);
    }
    pub fn generation(&self) -> u64 {
        self.settings.generation.load(Ordering::Acquire)
    }
    pub fn overflowed(&self) -> bool {
        self.overflow.load(Ordering::Acquire)
    }
}
impl Drop for MidiWorker {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}
fn discover(
    seq: &Seq,
    own_client: i32,
    port: i32,
    subscribed: &mut HashSet<(i32, i32)>,
) -> HashMap<(i32, i32), String> {
    let mut found = HashMap::new();
    for client in ClientIter::new(seq) {
        let client_id = client.get_client();
        if client_id == own_client || client_id == 0 {
            continue;
        }
        for remote in PortIter::new(seq, client_id) {
            if remote
                .get_capability()
                .contains(PortCap::READ | PortCap::SUBS_READ)
                && (remote.get_type().contains(PortType::MIDI_GENERIC)
                    || remote.get_type().contains(PortType::MIDI_GM)
                    || remote.get_type().contains(PortType::SYNTHESIZER))
            {
                let address = (client_id, remote.get_port());
                let client_name = client.get_name().unwrap_or("Client MIDI");
                let port_name = remote.get_name().unwrap_or("Port MIDI");
                found.insert(address, format!("{client_name} / {port_name}"));
                if !subscribed.contains(&address) {
                    let subscription = PortSubscribe::empty();
                    if let Ok(sub) = subscription {
                        sub.set_sender(Addr {
                            client: client_id,
                            port: remote.get_port(),
                        });
                        sub.set_dest(Addr {
                            client: own_client,
                            port,
                        });
                        if seq.subscribe_port(&sub).is_ok() {
                            subscribed.insert(address);
                        }
                    }
                }
            }
        }
    }
    subscribed.retain(|address| found.contains_key(address));
    found.retain(|address, _| subscribed.contains(address));
    found
}
/// Only forward note-offs for note-ons admitted by this device profile.
/// The active set avoids stuck or unmatched releases when filtering by range.
fn filter_note(
    active: &mut HashSet<(i32, i32, u8, u8)>,
    source: (i32, i32),
    profile: DeviceSettings,
    msg: MidiMessage,
) -> Option<MidiMessage> {
    match msg {
        MidiMessage::NoteOn {
            channel,
            pitch,
            velocity,
        } => {
            let v = profile.note_on(pitch, velocity)?;
            let new_key = (source.0, source.1, channel, pitch);
            if !active.insert(new_key) {
                return None;
            }
            if active.iter().any(|&(client, port, ch, note)| {
                (client, port) != source && ch == channel && note == pitch
            }) {
                return None;
            }
            Some(MidiMessage::NoteOn {
                channel,
                pitch,
                velocity: v,
            })
        }
        MidiMessage::NoteOff { channel, pitch } => {
            if !active.remove(&(source.0, source.1, channel, pitch)) {
                return None;
            }
            if active
                .iter()
                .any(|&(_, _, ch, note)| ch == channel && note == pitch)
            {
                return None;
            }
            Some(MidiMessage::NoteOff { channel, pitch })
        }
        other => Some(other),
    }
}

/// MIDI sustain must be aggregated per channel. Otherwise releasing a
/// pedal on keyboard A abruptly releases the sustain of keyboard B.
fn filter_sustain(
    held: &mut HashSet<(i32, i32, u8)>,
    source: (i32, i32),
    msg: MidiMessage,
) -> Option<MidiMessage> {
    let MidiMessage::Control {
        channel,
        controller: 64,
        value,
    } = msg
    else {
        return Some(msg);
    };
    let before = held.iter().any(|&(_, _, ch)| ch == channel);
    let key = (source.0, source.1, channel);
    if value >= 64 {
        held.insert(key);
    } else {
        held.remove(&key);
    }
    let after = held.iter().any(|&(_, _, ch)| ch == channel);
    (before != after).then_some(MidiMessage::Control {
        channel,
        controller: 64,
        value: if after { 127 } else { 0 },
    })
}

/// Apply each device's profile before forwarding anything to FluidSynth.
/// Muting an input must mute its controls as well as its note attacks.
fn filter_input(
    notes: &mut HashSet<(i32, i32, u8, u8)>,
    pedals: &mut HashSet<(i32, i32, u8)>,
    source: (i32, i32),
    profile: DeviceSettings,
    msg: MidiMessage,
) -> Option<MidiMessage> {
    if profile.volume == 0 && !matches!(msg, MidiMessage::NoteOff { .. }) {
        return None;
    }
    filter_note(notes, source, profile, msg)
        .and_then(|filtered| filter_sustain(pedals, source, filtered))
}

/// Channel-mode MIDI controllers (120, 123-127) have a dangerous
/// channel-wide effect in FluidSynth. Translate them to per-source releases:
/// an emergency stop from one keyboard must not silence another keyboard
/// sharing the same MIDI channel. CC121 only releases that source's sustain.
fn route_channel_mode(
    notes: &mut HashSet<(i32, i32, u8, u8)>,
    pedals: &mut HashSet<(i32, i32, u8)>,
    source: (i32, i32),
    channel: u8,
    controller: u8,
) -> Vec<MidiMessage> {
    let release_notes = matches!(controller, 120 | 123..=127);
    let release_pedal = matches!(controller, 120 | 121);
    let mut out = Vec::new();
    if release_notes {
        let own: Vec<_> = notes
            .iter()
            .copied()
            .filter(|&(client, port, ch, _)| (client, port) == source && ch == channel)
            .collect();
        for key in own {
            notes.remove(&key);
            let pitch = key.3;
            if !notes
                .iter()
                .any(|&(_, _, ch, p)| ch == channel && p == pitch)
            {
                out.push(MidiMessage::NoteOff { channel, pitch });
            }
        }
    }
    if release_pedal {
        let was_on = pedals.iter().any(|&(_, _, ch)| ch == channel);
        pedals.remove(&(source.0, source.1, channel));
        let is_on = pedals.iter().any(|&(_, _, ch)| ch == channel);
        if was_on && !is_on {
            out.push(MidiMessage::Control {
                channel,
                controller: 64,
                value: 0,
            });
        }
    }
    // CC122 (local keyboard control) cannot be passed to a shared synth
    // without affecting unrelated inputs; ignore it.
    out
}

/// Channel-wide controllers/program changes coming from an idle keyboard
/// should not mutate the instruments or pitch of another active source.
fn controller_allowed(
    notes: &HashSet<(i32, i32, u8, u8)>,
    source: (i32, i32),
    msg: &MidiMessage,
) -> bool {
    let channel = match *msg {
        MidiMessage::Control { controller: 64, .. } => return true,
        MidiMessage::Control { channel, .. }
        | MidiMessage::Program { channel, .. }
        | MidiMessage::PitchBend { channel, .. }
        | MidiMessage::KeyPressure { channel, .. }
        | MidiMessage::ChannelPressure { channel, .. } => channel,
        _ => return true,
    };
    let other_active = notes
        .iter()
        .any(|&(client, port, ch, _)| ch == channel && (client, port) != source);
    let own_active = notes
        .iter()
        .any(|&(client, port, ch, _)| ch == channel && (client, port) == source);
    !other_active || own_active
}

fn route_input(
    notes: &mut HashSet<(i32, i32, u8, u8)>,
    pedals: &mut HashSet<(i32, i32, u8)>,
    source: (i32, i32),
    profile: DeviceSettings,
    msg: MidiMessage,
) -> Vec<MidiMessage> {
    if let MidiMessage::Control {
        channel,
        controller: controller @ 120..=127,
        ..
    } = msg
    {
        return route_channel_mode(notes, pedals, source, channel, controller);
    }
    if !controller_allowed(notes, source, &msg) {
        return Vec::new();
    }
    filter_input(notes, pedals, source, profile, msg)
        .into_iter()
        .collect()
}

/// Unplug one keyboard without silencing keys and pedals held by others.
/// A client/port reused under another name counts as a different source.
fn disconnect_sources(
    notes: &mut HashSet<(i32, i32, u8, u8)>,
    pedals: &mut HashSet<(i32, i32, u8)>,
    previous: &HashMap<(i32, i32), String>,
    found: &HashMap<(i32, i32), String>,
) -> Vec<MidiMessage> {
    let gone = |client: i32, port: i32| found.get(&(client, port)) != previous.get(&(client, port));
    let dropped_notes: Vec<_> = notes
        .iter()
        .copied()
        .filter(|&(client, port, _, _)| gone(client, port))
        .collect();
    let dropped_pedals: Vec<_> = pedals
        .iter()
        .copied()
        .filter(|&(client, port, _)| gone(client, port))
        .collect();
    for key in &dropped_notes {
        notes.remove(key);
    }
    for key in &dropped_pedals {
        pedals.remove(key);
    }
    let mut messages = Vec::new();
    for (_, _, channel, pitch) in dropped_notes {
        if !notes
            .iter()
            .any(|&(_, _, ch, note)| ch == channel && note == pitch)
            && !messages.contains(&MidiMessage::NoteOff { channel, pitch })
        {
            messages.push(MidiMessage::NoteOff { channel, pitch });
        }
    }
    for (_, _, channel) in dropped_pedals {
        if !pedals.iter().any(|&(_, _, ch)| ch == channel)
            && !messages.contains(&MidiMessage::Control {
                channel,
                controller: 64,
                value: 0,
            })
        {
            messages.push(MidiMessage::Control {
                channel,
                controller: 64,
                value: 0,
            });
        }
    }
    messages
}

fn source_was_lost(
    previous: &HashMap<(i32, i32), String>,
    found: &HashMap<(i32, i32), String>,
) -> bool {
    previous
        .iter()
        .any(|(address, name)| found.get(address) != Some(name))
}

/// FluidSynth provides 48 channels. The score occupies 0..15,
/// 16 is the audio test, 25 the metronome, and 32..47 are isolated
/// external percussion lanes. Melodic live lanes are allocated separately.
pub const LIVE_LANES: [u8; 14] = [17, 18, 19, 20, 21, 22, 23, 24, 26, 27, 28, 29, 30, 31];

fn select_live_lane(
    lanes: &mut HashMap<(i32, i32, u8), u8>,
    source: (i32, i32),
    channel: u8,
) -> Option<u8> {
    if channel >= 16 {
        return None;
    }
    let key = (source.0, source.1, channel);
    if let Some(&assigned) = lanes.get(&key) {
        return Some(assigned);
    }
    if channel == 9 {
        let available = EXTERNAL_PERCUSSION_LANES
            .into_iter()
            .find(|value| !lanes.values().any(|&used| used == *value))?;
        lanes.insert(key, available);
        return Some(available);
    }
    let available = LIVE_LANES
        .iter()
        .copied()
        .find(|value| !lanes.values().any(|&used| used == *value))?;
    lanes.insert(key, available);
    Some(available)
}
fn midi_channel(message: &MidiMessage) -> Option<u8> {
    match *message {
        MidiMessage::NoteOn { channel, .. }
        | MidiMessage::NoteOff { channel, .. }
        | MidiMessage::Control { channel, .. }
        | MidiMessage::Program { channel, .. }
        | MidiMessage::PitchBend { channel, .. }
        | MidiMessage::KeyPressure { channel, .. }
        | MidiMessage::ChannelPressure { channel, .. } => Some(channel),
        _ => None,
    }
}
/// Transposition after the physical key range filter. No wrapping or
/// clamping into a neighboring note; percussion and non-key controls are
/// untouched. The worker flushes the former generation before changing it.
pub(crate) fn transpose_message(message: MidiMessage, octave: i8) -> Option<MidiMessage> {
    let pitch = |channel: u8, pitch: u8| {
        if channel == 9 || EXTERNAL_PERCUSSION_LANES.contains(&channel) {
            Some(pitch)
        } else {
            u8::try_from(i16::from(pitch) + 12 * i16::from(octave))
                .ok()
                .filter(|&p| p < 128)
        }
    };
    match message {
        MidiMessage::NoteOn {
            channel,
            pitch: p,
            velocity,
        } => Some(MidiMessage::NoteOn {
            channel,
            pitch: pitch(channel, p)?,
            velocity,
        }),
        MidiMessage::NoteOff { channel, pitch: p } => Some(MidiMessage::NoteOff {
            channel,
            pitch: pitch(channel, p)?,
        }),
        MidiMessage::KeyPressure {
            channel,
            key,
            value,
        } => Some(MidiMessage::KeyPressure {
            channel,
            key: pitch(channel, key)?,
            value,
        }),
        other => Some(other),
    }
}
fn route_to_lane(message: MidiMessage, channel: u8) -> MidiMessage {
    match message {
        MidiMessage::NoteOn {
            pitch, velocity, ..
        } => MidiMessage::NoteOn {
            channel,
            pitch,
            velocity,
        },
        MidiMessage::NoteOff { pitch, .. } => MidiMessage::NoteOff { channel, pitch },
        MidiMessage::Control {
            controller, value, ..
        } => MidiMessage::Control {
            channel,
            controller,
            value,
        },
        MidiMessage::Program { program, .. } => MidiMessage::Program { channel, program },
        MidiMessage::PitchBend { value, .. } => MidiMessage::PitchBend { channel, value },
        MidiMessage::KeyPressure { key, value, .. } => MidiMessage::KeyPressure {
            channel,
            key,
            value,
        },
        MidiMessage::ChannelPressure { value, .. } => {
            MidiMessage::ChannelPressure { channel, value }
        }
        other => other,
    }
}

/// Free a virtual FluidSynth channel only when its ALSA source disappears.
/// Reset its patch, bend, and controllers so the next owner cannot inherit
/// the former device's instrument or tuning.
fn reclaim_lanes(
    lanes: &mut HashMap<(i32, i32, u8), u8>,
    old: &HashMap<(i32, i32), String>,
    current: &HashMap<(i32, i32), String>,
) -> Vec<MidiMessage> {
    let mut freed = Vec::new();
    lanes.retain(|&(client, port, _), channel| {
        let keep = current.get(&(client, port)) == old.get(&(client, port));
        if !keep {
            freed.push(*channel);
        }
        keep
    });
    // Preserve this guard even though each input source now owns a lane: it
    // prevents a future allocator change from resetting a live owner's lane.
    freed.retain(|channel| !lanes.values().any(|used| used == channel));
    freed.sort_unstable();
    freed.dedup();
    freed
        .into_iter()
        .flat_map(|channel| {
            [
                MidiMessage::Control {
                    channel,
                    controller: 120,
                    value: 0,
                },
                MidiMessage::Control {
                    channel,
                    controller: 121,
                    value: 0,
                },
                MidiMessage::Control {
                    channel,
                    controller: 0,
                    value: 0,
                },
                MidiMessage::Control {
                    channel,
                    controller: 32,
                    value: 0,
                },
                MidiMessage::Program {
                    channel,
                    program: 0,
                },
                MidiMessage::PitchBend { channel, value: 0 },
            ]
        })
        .collect()
}

fn run(
    running: Arc<AtomicBool>,
    sender: PacketSender,
    settings: Arc<PendingSettings>,
    mut mode: Mode,
    isolated: bool,
) {
    let Ok(seq) = Seq::open(None, Some(Direction::Capture), true) else {
        sender.publish_discovery(0, Vec::new());
        return;
    };
    let name = CString::new("OpenSynthesia Rust").expect("static name");
    if seq.set_client_name(&name).is_err() {
        return;
    }
    let pname = CString::new("Input").expect("static name");
    let Ok(port) = seq.create_simple_port(
        &pname,
        PortCap::WRITE | PortCap::SUBS_WRITE,
        PortType::MIDI_GENERIC | PortType::APPLICATION,
    ) else {
        return;
    };
    let own = seq.client_id().unwrap_or(-1);
    let mut devices = HashSet::new();
    let mut source_names = HashMap::new();
    let mut output_lanes = HashMap::<(i32, i32, u8), u8>::new();
    let mut warned_lanes = HashSet::<(i32, i32, u8)>::new();
    let mut profiles = Profiles::default();
    let mut active = HashSet::new();
    let mut pedals = HashSet::new();
    let mut octave = 0i8;
    use alsa::poll::Descriptors as _;
    let mut descriptors = (&seq, Some(Direction::Capture)).get().unwrap_or_default();
    let mut last = Instant::now() - Duration::from_secs(4);
    while running.load(Ordering::Relaxed) {
        let requested = settings.take();
        if requested.generation != sender.generation.get() {
            // No packet may be tagged with the new generation before
            // the coherent configuration has actually been applied.
            sender.generation.set(requested.generation);
            let reset_lanes =
                requested.reset_capture || requested.mode.is_some() || requested.octave.is_some();
            if let Some(updated) = requested.mode {
                mode = updated;
            }
            if reset_lanes {
                for reset in reclaim_lanes(&mut output_lanes, &source_names, &HashMap::new()) {
                    let _ = sender.reset(reset);
                }
                warned_lanes.clear();
            }
            if let Some(updated) = requested.profiles {
                profiles = updated;
            }
            if let Some(updated) = requested.octave {
                octave = updated;
            }
            active.clear();
            pedals.clear();
        }
        if last.elapsed() >= Duration::from_secs(1) {
            // ALSA destroys subscriptions when a port disappears. Its
            // numeric address may already have been reused before this
            // scan: verify actual subscriptions, then clean up old notes
            // and pedals even if the same name reappeared at that address.
            let subscribed: HashSet<_> =
                PortSubscribeIter::new(&seq, Addr { client: own, port }, QuerySubsType::WRITE)
                    .map(|s| {
                        let a = s.get_sender();
                        (a.client, a.port)
                    })
                    .collect();
            let lost: HashSet<_> = devices.difference(&subscribed).copied().collect();
            devices.retain(|a| subscribed.contains(a));
            let discovered = discover(&seq, own, port, &mut devices);
            let mut retained = discovered.clone();
            retained.retain(|a, _| !lost.contains(a));
            if source_was_lost(&source_names, &retained) {
                let _ = sender.send(MidiPacket::new(MidiMessage::DeviceLost));
            }
            for release in disconnect_sources(&mut active, &mut pedals, &source_names, &retained) {
                if let Some(release) = transpose_message(release, octave) {
                    let _ = sender.send(MidiPacket::new(release));
                }
            }
            warned_lanes.retain(|&(client, port, _)| {
                retained.get(&(client, port)) == source_names.get(&(client, port))
            });
            for reset in reclaim_lanes(&mut output_lanes, &source_names, &retained) {
                let _ = sender.reset(reset);
            }
            source_names = discovered;
            sender.publish_inventory(
                source_names.len(),
                source_names.values().cloned().collect(),
                crate::midi_output::available_from_seq(&seq),
            );
            last = Instant::now();
        }
        let mut input = seq.input();
        for _ in 0..2048 {
            if !running.load(Ordering::Relaxed) {
                return;
            }
            if settings.generation.load(Ordering::Acquire) != sender.generation.get() {
                break;
            }
            let Ok(event) = input.event_input() else {
                break;
            };
            // A reconfiguration concurrent with receipt cannot relabel
            // this event as belonging to the new configuration.
            if settings.generation.load(Ordering::Acquire) != sender.generation.get() {
                break;
            }
            let source = event.get_source();
            if !source_names
                .get(&(source.client, source.port))
                .is_some_and(|name| mode.accepts(name))
            {
                continue;
            }
            if event.get_type() == EventType::Sysex {
                if let Some(command) = event.get_ext().and_then(Transport::decode) {
                    let _ = sender.send(MidiPacket::new(MidiMessage::Transport(command)));
                }
                continue;
            }
            let channel_data =
                match event.get_type() {
                    EventType::Noteon => event.get_data::<alsa::seq::EvNote>().map(|n| {
                        if n.velocity == 0 {
                            MidiMessage::NoteOff {
                                channel: n.channel,
                                pitch: n.note,
                            }
                        } else {
                            MidiMessage::NoteOn {
                                channel: n.channel,
                                pitch: n.note,
                                velocity: n.velocity,
                            }
                        }
                    }),
                    EventType::Noteoff => {
                        event
                            .get_data::<alsa::seq::EvNote>()
                            .map(|n| MidiMessage::NoteOff {
                                channel: n.channel,
                                pitch: n.note,
                            })
                    }
                    EventType::Controller => {
                        event
                            .get_data::<alsa::seq::EvCtrl>()
                            .map(|c| MidiMessage::Control {
                                channel: c.channel,
                                controller: c.param as u8,
                                value: c.value as u8,
                            })
                    }
                    EventType::Pgmchange => {
                        event
                            .get_data::<alsa::seq::EvCtrl>()
                            .map(|c| MidiMessage::Program {
                                channel: c.channel,
                                program: c.value as u8,
                            })
                    }
                    EventType::Pitchbend => {
                        event
                            .get_data::<alsa::seq::EvCtrl>()
                            .map(|c| MidiMessage::PitchBend {
                                channel: c.channel,
                                value: c.value as i16,
                            })
                    }
                    EventType::Keypress => {
                        event
                            .get_data::<alsa::seq::EvNote>()
                            .map(|n| MidiMessage::KeyPressure {
                                channel: n.channel,
                                key: n.note,
                                value: n.velocity,
                            })
                    }
                    EventType::Chanpress => event.get_data::<alsa::seq::EvCtrl>().map(|c| {
                        MidiMessage::ChannelPressure {
                            channel: c.channel,
                            value: c.value.clamp(0, 127) as u8,
                        }
                    }),
                    _ => None,
                };
            if let Some(mut msg) = channel_data
                && let Some(name) = source_names.get(&(source.client, source.port))
            {
                if isolated {
                    let Some(raw) = midi_channel(&msg) else {
                        continue;
                    };
                    let Some(lane) =
                        select_live_lane(&mut output_lanes, (source.client, source.port), raw)
                    else {
                        if warned_lanes.insert((source.client, source.port, raw)) {
                            let _ = sender.send(MidiPacket::new(MidiMessage::LiveLaneLimit));
                        }
                        continue;
                    };
                    msg = route_to_lane(msg, lane);
                }
                for filtered in route_input(
                    &mut active,
                    &mut pedals,
                    (source.client, source.port),
                    profiles.get(name),
                    msg,
                ) {
                    if let Some(filtered) = transpose_message(filtered, octave) {
                        let _ = sender.send(MidiPacket::new(filtered));
                    }
                }
            }
        }
        if settings.generation.load(Ordering::Acquire) == sender.generation.get() {
            drop(input);
            if descriptors.is_empty() || alsa::poll::poll(&mut descriptors, 15).is_err() {
                thread::sleep(Duration::from_millis(15));
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hardware_octave_all_pitches_preserve_percussion_and_release() {
        for octave in -5..=5 {
            for channel in 0..48 {
                for pitch in 0..128u8 {
                    let expected = if channel == 9 || EXTERNAL_PERCUSSION_LANES.contains(&channel) {
                        Some(pitch)
                    } else {
                        u8::try_from(i16::from(pitch) + i16::from(octave) * 12)
                            .ok()
                            .filter(|&p| p < 128)
                    };
                    assert_eq!(
                        transpose_message(
                            MidiMessage::NoteOn {
                                channel,
                                pitch,
                                velocity: 99
                            },
                            octave
                        ),
                        expected.map(|pitch| MidiMessage::NoteOn {
                            channel,
                            pitch,
                            velocity: 99
                        })
                    );
                    assert_eq!(
                        transpose_message(MidiMessage::NoteOff { channel, pitch }, octave),
                        expected.map(|pitch| MidiMessage::NoteOff { channel, pitch })
                    );
                    assert_eq!(
                        transpose_message(
                            MidiMessage::KeyPressure {
                                channel,
                                key: pitch,
                                value: 70
                            },
                            octave
                        ),
                        expected.map(|key| MidiMessage::KeyPressure {
                            channel,
                            key,
                            value: 70
                        })
                    );
                }
                let cc = MidiMessage::Control {
                    channel,
                    controller: 64,
                    value: 127,
                };
                assert_eq!(transpose_message(cc.clone(), octave), Some(cc));
            }
        }
    }
    #[test]
    fn mmc_decoder_accepts_only_four_exact_broadcast_frames() {
        for id in 0..=127u8 {
            for cmd in 0..=127u8 {
                let expected = if id == 127 {
                    match cmd {
                        2 => Some(Transport::Play),
                        4 => Some(Transport::FastForward),
                        5 => Some(Transport::Rewind),
                        6 => Some(Transport::RecordStrobe),
                        _ => None,
                    }
                } else {
                    None
                };
                let raw = [0xf0, 0x7f, id, 0x06, cmd, 0xf7];
                assert_eq!(Transport::decode(&raw), expected);
                assert_eq!(Transport::decode(&raw[..5]), None);
            }
        }
        assert_eq!(Transport::decode(&[0xf0, 0x7e, 0x7f, 6, 2, 0xf7]), None);
        assert_eq!(Transport::decode(&[0xf0, 0x7f, 0x7f, 7, 2, 0xf7]), None);
        assert_eq!(Transport::decode(&[0xf0, 0x7f, 0x7f, 6, 2, 0, 0xf7]), None);
    }
    #[test]
    fn audit_regression_midi_queue_saturation_is_explicit_and_terminal() {
        let (tx, rx) = mpsc::sync_channel(1);
        let running = Arc::new(AtomicBool::new(true));
        let overflow = Arc::new(AtomicBool::new(false));
        let sender = PacketSender {
            sender: tx,
            running: Arc::clone(&running),
            overflow: Arc::clone(&overflow),
            generation: Cell::new(0),
            discovery: Arc::new(Mutex::new(Discovery::default())),
        };
        assert!(
            sender
                .send(MidiPacket::new(MidiMessage::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 80
                }))
                .is_ok()
        );
        assert!(
            sender
                .send(MidiPacket::new(MidiMessage::NoteOff {
                    channel: 0,
                    pitch: 60
                }))
                .is_err()
        );
        assert!(overflow.load(Ordering::Acquire));
        assert!(!running.load(Ordering::Acquire));
        assert!(matches!(
            rx.try_recv().unwrap().message,
            MidiMessage::NoteOn { pitch: 60, .. }
        ));
        assert!(
            sender
                .send(MidiPacket::new(MidiMessage::DeviceCount(1)))
                .is_err()
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn audit_regression_midi_generation_and_discovery_snapshot() {
        let settings = PendingSettings::default();
        settings.update(|requested| requested.mode = Some(Mode::Disabled));
        settings.update(|requested| requested.profiles = Some(Profiles::default()));
        settings.update(|requested| requested.mode = Some(Mode::All));
        let snapshot = settings.take();
        assert_eq!(snapshot.generation, 3);
        assert_eq!(snapshot.mode, Some(Mode::All));
        assert!(snapshot.profiles.is_some());
        assert_eq!(settings.take().generation, 3);
        let (tx, fifo) = mpsc::sync_channel(4);
        let discovery = Arc::new(Mutex::new(Discovery::default()));
        let rx = MidiReceiver {
            fifo,
            discovery: Arc::clone(&discovery),
        };
        let sender = PacketSender {
            sender: tx,
            running: Arc::new(AtomicBool::new(true)),
            overflow: Arc::new(AtomicBool::new(false)),
            generation: Cell::new(1),
            discovery,
        };
        sender
            .send(MidiPacket::new(MidiMessage::NoteOn {
                channel: 17,
                pitch: 60,
                velocity: 80,
            }))
            .unwrap();
        sender
            .send(MidiPacket::new(MidiMessage::Control {
                channel: 17,
                controller: 64,
                value: 127,
            }))
            .unwrap();
        sender.generation.set(2);
        sender
            .reset(MidiMessage::Control {
                channel: 17,
                controller: 120,
                value: 0,
            })
            .unwrap();
        sender.generation.set(3);
        sender
            .send(MidiPacket::new(MidiMessage::NoteOn {
                channel: 17,
                pitch: 65,
                velocity: 80,
            }))
            .unwrap();
        for i in 0..100 {
            sender.publish_discovery(i, vec![format!("Device {i}")]);
        }
        assert_eq!(rx.try_recv().unwrap().message, MidiMessage::DeviceCount(99));
        assert_eq!(
            rx.try_recv().unwrap().message,
            MidiMessage::DeviceList(vec!["Device 99".into()])
        );
        assert!(!rx.try_recv().unwrap().accepts_generation(3));
        assert!(!rx.try_recv().unwrap().accepts_generation(3));
        let cleanup = rx.try_recv().unwrap();
        assert!(cleanup.accepts_generation(3));
        assert!(matches!(
            cleanup.message,
            MidiMessage::Control {
                controller: 120,
                ..
            }
        ));
        assert!(rx.try_recv().unwrap().accepts_generation(3));
        assert!(rx.try_recv().is_err());
        assert!(!sender.overflow.load(Ordering::Acquire));
        sender.publish_discovery(
            2000,
            (0..2000)
                .map(|i| format!("{i:04}-{}", "é".repeat(100)))
                .collect(),
        );
        assert_eq!(
            rx.try_recv().unwrap().message,
            MidiMessage::DeviceCount(2000)
        );
        let MidiMessage::DeviceList(names) = rx.try_recv().unwrap().message else {
            panic!("device list");
        };
        assert!(names.len() <= MAX_DISCOVERY_NAMES);
        assert!(names.iter().map(String::len).sum::<usize>() <= MAX_DISCOVERY_BYTES);
    }

    #[test]
    fn audit_regression_window_midi_ownership() {
        let mut owner = WindowOwner::default();
        let first = Instant::now();
        let a = owner.register(first);
        assert_eq!(owner.since(a), Some(first));
        let later = first + Duration::from_millis(1);
        let b = owner.register(later);
        assert_eq!(owner.since(a), None);
        assert_eq!(owner.since(b), Some(later));
        owner.activate(a, later);
        assert_eq!(owner.since(b), None);
        assert_eq!(owner.since(a), Some(later));
        owner.remove(a, later);
        assert_eq!(owner.since(b), Some(later));
        owner.remove(b, later);
        assert_eq!(owner.since(b), None);
    }

    #[test]
    fn replacement_or_rename_still_reports_the_lost_source_at_constant_device_count() {
        let previous = HashMap::from([
            ((10, 1), "Keyboard A".to_owned()),
            ((10, 2), "Keyboard B".to_owned()),
        ]);
        let replaced = HashMap::from([
            ((10, 2), "Keyboard B".to_owned()),
            ((11, 1), "Keyboard C".to_owned()),
        ]);
        assert_eq!(previous.len(), replaced.len());
        assert!(source_was_lost(&previous, &replaced));

        let renamed = HashMap::from([
            ((10, 1), "Renamed keyboard".to_owned()),
            ((10, 2), "Keyboard B".to_owned()),
        ]);
        assert_eq!(previous.len(), renamed.len());
        assert!(source_was_lost(&previous, &renamed));
        assert!(!source_was_lost(&previous, &previous));
    }
    #[test]
    fn live_percussion_has_separate_kit_and_survives_other_drummers_disconnect() {
        let mut lanes = HashMap::new();
        let drum_a = select_live_lane(&mut lanes, (100, 1), 9).unwrap();
        let drum_b = select_live_lane(&mut lanes, (101, 1), 9).unwrap();
        assert_ne!(
            drum_a, drum_b,
            "each external drummer needs an isolated synth lane"
        );
        assert_eq!(select_live_lane(&mut lanes, (100, 1), 9), Some(drum_a));
        assert_eq!(select_live_lane(&mut lanes, (100, 1), 0), Some(17));
        assert_ne!(drum_a, 9);
        assert_ne!(drum_a, crate::synth::METRONOME_CHANNEL);
        assert_ne!(drum_b, crate::synth::METRONOME_CHANNEL);
        let mut notes = HashSet::new();
        let mut pedals = HashSet::new();
        let p = DeviceSettings::default();
        let kick_a = MidiMessage::NoteOn {
            channel: drum_a,
            pitch: 36,
            velocity: 100,
        };
        assert_eq!(
            route_input(&mut notes, &mut pedals, (100, 1), p, kick_a.clone()),
            vec![kick_a.clone()]
        );
        let kick_b = MidiMessage::NoteOn {
            channel: drum_b,
            pitch: 36,
            velocity: 80,
        };
        assert_eq!(
            route_input(&mut notes, &mut pedals, (101, 1), p, kick_b.clone()),
            vec![kick_b.clone()],
            "identical drum notes from different devices must have separate ownership"
        );
        for (source, channel, program, bend) in
            [((100, 1), drum_a, 8, 1200), ((101, 1), drum_b, 24, -900)]
        {
            assert_eq!(
                route_input(
                    &mut notes,
                    &mut pedals,
                    source,
                    p,
                    MidiMessage::Program { channel, program },
                ),
                vec![MidiMessage::Program { channel, program }]
            );
            assert_eq!(
                route_input(
                    &mut notes,
                    &mut pedals,
                    source,
                    p,
                    MidiMessage::PitchBend {
                        channel,
                        value: bend
                    },
                ),
                vec![MidiMessage::PitchBend {
                    channel,
                    value: bend
                }]
            );
        }
        let previous = HashMap::from([
            ((100, 1), "Drummer A".into()),
            ((101, 1), "Drummer B".into()),
        ]);
        let remaining = HashMap::from([((101, 1), "Drummer B".into())]);
        let offs = disconnect_sources(&mut notes, &mut pedals, &previous, &remaining);
        assert_eq!(
            offs,
            vec![MidiMessage::NoteOff {
                channel: drum_a,
                pitch: 36
            }]
        );
        let resets = reclaim_lanes(&mut lanes, &previous, &remaining);
        assert!(resets.iter().any(|msg| midi_channel(msg) == Some(drum_a)));
        assert!(!resets.iter().any(|msg| midi_channel(msg) == Some(drum_b)));
        assert_eq!(
            route_input(
                &mut notes,
                &mut pedals,
                (101, 1),
                p,
                MidiMessage::NoteOff {
                    channel: drum_b,
                    pitch: 36
                }
            ),
            vec![MidiMessage::NoteOff {
                channel: drum_b,
                pitch: 36
            }]
        );
        let all_gone = reclaim_lanes(&mut lanes, &remaining, &HashMap::new());
        assert!(all_gone.contains(&MidiMessage::Control {
            channel: drum_b,
            controller: 120,
            value: 0
        }));
    }

    #[test]
    fn aftertouch_is_filtered_routed_and_isolated_like_other_channel_controls() {
        let profile = DeviceSettings::default();
        let mut notes = HashSet::new();
        let mut pedals = HashSet::new();
        let key = MidiMessage::KeyPressure {
            channel: 0,
            key: 60,
            value: 91,
        };
        let channel = MidiMessage::ChannelPressure {
            channel: 0,
            value: 73,
        };

        for message in [key.clone(), channel.clone()] {
            assert_eq!(midi_channel(&message), Some(0));
            let remapped = route_to_lane(message.clone(), 18);
            assert_eq!(midi_channel(&remapped), Some(18));
            assert_eq!(
                filter_input(&mut notes, &mut pedals, (10, 1), profile, remapped.clone()),
                Some(remapped.clone())
            );
            assert_eq!(
                route_input(&mut notes, &mut pedals, (10, 1), profile, remapped.clone()),
                vec![remapped]
            );
        }

        assert_eq!(
            route_input(
                &mut notes,
                &mut pedals,
                (10, 1),
                profile,
                MidiMessage::NoteOn {
                    channel: 0,
                    pitch: 62,
                    velocity: 90
                },
            ),
            vec![MidiMessage::NoteOn {
                channel: 0,
                pitch: 62,
                velocity: 90
            }]
        );
        for message in [key, channel] {
            assert!(route_input(&mut notes, &mut pedals, (11, 1), profile, message).is_empty());
        }
    }
    #[test]
    fn recycled_live_lane_has_a_clean_program_and_pitch_bend() {
        let mut lanes = HashMap::new();
        assert_eq!(select_live_lane(&mut lanes, (60, 1), 0), Some(17));
        assert_eq!(select_live_lane(&mut lanes, (61, 1), 0), Some(18));
        let before = HashMap::from([((60, 1), "Old".into()), ((61, 1), "Still connected".into())]);
        let after = HashMap::from([((61, 1), "Still connected".into())]);
        let resets = reclaim_lanes(&mut lanes, &before, &after);
        assert_eq!(
            resets,
            vec![
                MidiMessage::Control {
                    channel: 17,
                    controller: 120,
                    value: 0
                },
                MidiMessage::Control {
                    channel: 17,
                    controller: 121,
                    value: 0
                },
                MidiMessage::Control {
                    channel: 17,
                    controller: 0,
                    value: 0
                },
                MidiMessage::Control {
                    channel: 17,
                    controller: 32,
                    value: 0
                },
                MidiMessage::Program {
                    channel: 17,
                    program: 0
                },
                MidiMessage::PitchBend {
                    channel: 17,
                    value: 0
                },
            ]
        );
        assert_eq!(select_live_lane(&mut lanes, (62, 1), 0), Some(17));
        assert_eq!(select_live_lane(&mut lanes, (61, 1), 0), Some(18));
    }
    #[test]
    fn isolated_input_lanes_separate_clashing_raw_channels_and_reserve_synth_services() {
        let mut lanes = HashMap::new();
        let a = select_live_lane(&mut lanes, (50, 0), 0).unwrap();
        let b = select_live_lane(&mut lanes, (51, 0), 0).unwrap();
        let c = select_live_lane(&mut lanes, (50, 0), 1).unwrap();
        assert_eq!((a, b, c), (17, 18, 19));
        assert_eq!(select_live_lane(&mut lanes, (50, 0), 0), Some(a));
        for lane in [a, b, c] {
            assert!((17..=31).contains(&lane) && lane != 25);
        }
        let mut active = HashSet::new();
        let mut pedals = HashSet::new();
        let defaults = DeviceSettings::default();
        let input = MidiMessage::NoteOn {
            channel: 0,
            pitch: 60,
            velocity: 102,
        };
        assert_eq!(
            route_input(
                &mut active,
                &mut pedals,
                (50, 0),
                defaults,
                route_to_lane(input.clone(), a)
            ),
            vec![MidiMessage::NoteOn {
                channel: a,
                pitch: 60,
                velocity: 102
            }]
        );
        assert_eq!(
            route_input(
                &mut active,
                &mut pedals,
                (51, 0),
                defaults,
                route_to_lane(input, b)
            ),
            vec![MidiMessage::NoteOn {
                channel: b,
                pitch: 60,
                velocity: 102
            }]
        );
        let pa = MidiMessage::Program {
            channel: a,
            program: 11,
        };
        let pb = MidiMessage::Program {
            channel: b,
            program: 22,
        };
        assert_eq!(
            route_input(&mut active, &mut pedals, (50, 0), defaults, pa.clone()),
            vec![pa]
        );
        assert_eq!(
            route_input(&mut active, &mut pedals, (51, 0), defaults, pb.clone()),
            vec![pb]
        );
        let ba = MidiMessage::PitchBend {
            channel: a,
            value: 2048,
        };
        let bb = MidiMessage::PitchBend {
            channel: b,
            value: -2048,
        };
        assert_eq!(
            route_input(&mut active, &mut pedals, (50, 0), defaults, ba.clone()),
            vec![ba]
        );
        assert_eq!(
            route_input(&mut active, &mut pedals, (51, 0), defaults, bb.clone()),
            vec![bb]
        );
        let off = MidiMessage::NoteOff {
            channel: 0,
            pitch: 60,
        };
        assert_eq!(
            route_input(
                &mut active,
                &mut pedals,
                (50, 0),
                defaults,
                route_to_lane(off.clone(), a)
            ),
            vec![MidiMessage::NoteOff {
                channel: a,
                pitch: 60
            }]
        );
        assert_eq!(
            route_input(
                &mut active,
                &mut pedals,
                (51, 0),
                defaults,
                route_to_lane(off, b)
            ),
            vec![MidiMessage::NoteOff {
                channel: b,
                pitch: 60
            }]
        );
        assert!(active.is_empty());
        for channel in (2..=13).filter(|&channel| channel != 9) {
            assert!(select_live_lane(&mut lanes, (60, 0), channel).is_some());
        }
        for expected in EXTERNAL_PERCUSSION_LANES {
            assert_eq!(
                select_live_lane(&mut lanes, (60, i32::from(expected)), 9),
                Some(expected)
            );
        }
        assert_eq!(select_live_lane(&mut lanes, (61, 1), 9), None);
        assert_eq!(
            select_live_lane(&mut lanes, (61, 0), 0),
            None,
            "Never share a lane when live channels are exhausted"
        );
        lanes.retain(|&(client, _, _), _| client != 50);
        assert_eq!(select_live_lane(&mut lanes, (61, 0), 0), Some(17));
    }
    #[test]
    fn channel_mode_all_notes_off_releases_only_its_own_keyboard() {
        let mut notes = HashSet::new();
        let mut pedals = HashSet::new();
        let p = DeviceSettings::default();
        let on = |pitch| MidiMessage::NoteOn {
            channel: 2,
            pitch,
            velocity: 95,
        };
        let cc = |controller, value| MidiMessage::Control {
            channel: 2,
            controller,
            value,
        };
        assert_eq!(
            route_input(&mut notes, &mut pedals, (10, 1), p, on(60)),
            vec![on(60)]
        );
        assert_eq!(
            route_input(&mut notes, &mut pedals, (11, 1), p, on(60)),
            Vec::new()
        );
        assert_eq!(
            route_input(&mut notes, &mut pedals, (10, 1), p, on(67)),
            vec![on(67)]
        );
        assert_eq!(
            route_input(&mut notes, &mut pedals, (10, 1), p, cc(64, 100)),
            vec![cc(64, 127)]
        );
        assert_eq!(
            route_input(&mut notes, &mut pedals, (11, 1), p, cc(64, 100)),
            Vec::new()
        );
        let result = route_input(&mut notes, &mut pedals, (10, 1), p, cc(120, 0));
        assert_eq!(
            result,
            vec![MidiMessage::NoteOff {
                channel: 2,
                pitch: 67
            }]
        );
        assert_eq!(notes, HashSet::from([(11, 1, 2, 60)]));
        assert_eq!(pedals, HashSet::from([(11, 1, 2)]));
        assert_eq!(
            route_input(
                &mut notes,
                &mut pedals,
                (11, 1),
                p,
                MidiMessage::NoteOff {
                    channel: 2,
                    pitch: 60
                }
            ),
            vec![MidiMessage::NoteOff {
                channel: 2,
                pitch: 60
            }]
        );
        assert_eq!(
            route_input(&mut notes, &mut pedals, (11, 1), p, cc(64, 0)),
            vec![cc(64, 0)]
        );
    }

    #[test]
    fn reset_controllers_does_not_reset_the_other_source() {
        let mut notes = HashSet::new();
        let mut pedals = HashSet::new();
        let p = DeviceSettings::default();
        let cc = |controller, value| MidiMessage::Control {
            channel: 4,
            controller,
            value,
        };
        assert_eq!(
            route_input(&mut notes, &mut pedals, (15, 2), p, cc(64, 127)),
            vec![cc(64, 127)]
        );
        assert_eq!(
            route_input(&mut notes, &mut pedals, (16, 2), p, cc(64, 127)),
            Vec::new()
        );
        assert_eq!(
            route_input(&mut notes, &mut pedals, (15, 2), p, cc(121, 0)),
            Vec::new()
        );
        assert_eq!(pedals, HashSet::from([(16, 2, 4)]));
        assert_eq!(
            route_input(&mut notes, &mut pedals, (16, 2), p, cc(121, 0)),
            vec![cc(64, 0)]
        );
        // Source-local CC123 releases pressed keys, but keeps sustain
        // until the source explicitly raises its pedal.
        assert_eq!(
            route_input(&mut notes, &mut pedals, (15, 2), p, cc(64, 127)),
            vec![cc(64, 127)]
        );
        assert_eq!(
            route_input(
                &mut notes,
                &mut pedals,
                (15, 2),
                p,
                MidiMessage::NoteOn {
                    channel: 4,
                    pitch: 65,
                    velocity: 100
                }
            ),
            vec![MidiMessage::NoteOn {
                channel: 4,
                pitch: 65,
                velocity: 100
            }]
        );
        assert_eq!(
            route_input(&mut notes, &mut pedals, (15, 2), p, cc(123, 0)),
            vec![MidiMessage::NoteOff {
                channel: 4,
                pitch: 65
            }]
        );
        assert_eq!(pedals, HashSet::from([(15, 2, 4)]));
        assert!(notes.is_empty());
        assert_eq!(
            route_input(&mut notes, &mut pedals, (15, 2), p, cc(64, 0)),
            vec![cc(64, 0)]
        );
        assert!(route_input(&mut notes, &mut pedals, (15, 2), p, cc(122, 127)).is_empty());
    }

    #[test]
    fn idle_source_cannot_change_another_active_instruments_patch_or_bend() {
        let mut notes = HashSet::new();
        let mut pedals = HashSet::new();
        let p = DeviceSettings::default();
        let on = MidiMessage::NoteOn {
            channel: 1,
            pitch: 72,
            velocity: 100,
        };
        assert_eq!(
            route_input(&mut notes, &mut pedals, (2, 0), p, on.clone()),
            vec![on]
        );
        for msg in [
            MidiMessage::Program {
                channel: 1,
                program: 31,
            },
            MidiMessage::PitchBend {
                channel: 1,
                value: 2048,
            },
            MidiMessage::Control {
                channel: 1,
                controller: 1,
                value: 80,
            },
        ] {
            assert!(route_input(&mut notes, &mut pedals, (3, 0), p, msg).is_empty());
        }
        let patch = MidiMessage::Program {
            channel: 1,
            program: 12,
        };
        assert_eq!(
            route_input(&mut notes, &mut pedals, (2, 0), p, patch.clone()),
            vec![patch]
        );
        assert_eq!(
            route_input(
                &mut notes,
                &mut pedals,
                (2, 0),
                p,
                MidiMessage::NoteOff {
                    channel: 1,
                    pitch: 72
                }
            ),
            vec![MidiMessage::NoteOff {
                channel: 1,
                pitch: 72
            }]
        );
        let bend = MidiMessage::PitchBend {
            channel: 1,
            value: -1024,
        };
        assert_eq!(
            route_input(&mut notes, &mut pedals, (3, 0), p, bend.clone()),
            vec![bend]
        );
    }
    #[test]
    fn pedals_are_aggregated_across_separate_keyboards() {
        let mut held = HashSet::new();
        let pedal = |value| MidiMessage::Control {
            channel: 0,
            controller: 64,
            value,
        };
        assert_eq!(
            filter_sustain(&mut held, (10, 1), pedal(90)),
            Some(pedal(127))
        );
        assert_eq!(filter_sustain(&mut held, (11, 2), pedal(110)), None);
        assert_eq!(filter_sustain(&mut held, (10, 1), pedal(0)), None);
        assert_eq!(held.len(), 1);
        assert_eq!(filter_sustain(&mut held, (11, 2), pedal(0)), Some(pedal(0)));
        assert!(held.is_empty());
        assert_eq!(filter_sustain(&mut held, (11, 2), pedal(0)), None);
        assert_eq!(
            filter_sustain(
                &mut held,
                (11, 2),
                MidiMessage::Control {
                    channel: 1,
                    controller: 1,
                    value: 45
                }
            ),
            Some(MidiMessage::Control {
                channel: 1,
                controller: 1,
                value: 45
            })
        );
    }
    #[test]
    fn disconnecting_one_keyboard_preserves_other_keys_and_sustain() {
        let mut notes = HashSet::new();
        let mut pedals = HashSet::new();
        let profile = DeviceSettings::default();
        let on = |pitch| MidiMessage::NoteOn {
            channel: 1,
            pitch,
            velocity: 100,
        };
        let pedal = |value| MidiMessage::Control {
            channel: 1,
            controller: 64,
            value,
        };
        assert_eq!(
            filter_input(&mut notes, &mut pedals, (20, 1), profile, on(60)),
            Some(on(60))
        );
        assert_eq!(
            filter_input(&mut notes, &mut pedals, (21, 2), profile, on(60)),
            None
        );
        assert_eq!(
            filter_input(&mut notes, &mut pedals, (20, 1), profile, on(67)),
            Some(on(67))
        );
        assert_eq!(
            filter_input(&mut notes, &mut pedals, (20, 1), profile, pedal(127)),
            Some(pedal(127))
        );
        assert_eq!(
            filter_input(&mut notes, &mut pedals, (21, 2), profile, pedal(127)),
            None
        );
        let prior = HashMap::from([
            ((20, 1), "First".to_string()),
            ((21, 2), "Second".to_string()),
        ]);
        let found = HashMap::from([((21, 2), "Second".to_string())]);
        assert_eq!(
            disconnect_sources(&mut notes, &mut pedals, &prior, &found),
            vec![MidiMessage::NoteOff {
                channel: 1,
                pitch: 67
            }]
        );
        assert_eq!(notes, HashSet::from([(21, 2, 1, 60)]));
        assert_eq!(pedals, HashSet::from([(21, 2, 1)]));
        assert_eq!(
            filter_input(
                &mut notes,
                &mut pedals,
                (21, 2),
                profile,
                MidiMessage::NoteOff {
                    channel: 1,
                    pitch: 60
                }
            ),
            Some(MidiMessage::NoteOff {
                channel: 1,
                pitch: 60
            })
        );
        assert_eq!(
            disconnect_sources(&mut notes, &mut pedals, &found, &HashMap::new()),
            vec![pedal(0)]
        );
        assert!(notes.is_empty() && pedals.is_empty());
    }
    #[test]
    fn reconnecting_with_recycled_alsa_port_does_not_reuse_old_holds() {
        let previous = HashMap::from([((34, 0), "Old MIDI keyboard".into())]);
        let found = HashMap::from([((34, 0), "Replacement keyboard".into())]);
        let mut notes = HashSet::from([(34, 0, 0, 65)]);
        let mut pedals = HashSet::from([(34, 0, 0)]);
        let events = disconnect_sources(&mut notes, &mut pedals, &previous, &found);
        assert!(events.contains(&MidiMessage::NoteOff {
            channel: 0,
            pitch: 65
        }));
        assert!(events.contains(&MidiMessage::Control {
            channel: 0,
            controller: 64,
            value: 0
        }));
        assert!(notes.is_empty() && pedals.is_empty());
    }
    #[test]
    fn muted_input_silences_expression_controllers_too() {
        let mut notes = HashSet::new();
        let mut pedals = HashSet::new();
        let muted = DeviceSettings {
            volume: 0,
            ..DeviceSettings::default()
        };
        let event = MidiMessage::Control {
            channel: 0,
            controller: 64,
            value: 127,
        };
        assert_eq!(
            filter_input(&mut notes, &mut pedals, (20, 0), muted, event),
            None
        );
        assert_eq!(
            filter_input(
                &mut notes,
                &mut pedals,
                (20, 0),
                muted,
                MidiMessage::Program {
                    channel: 0,
                    program: 12
                }
            ),
            None
        );
        assert_eq!(
            filter_input(
                &mut notes,
                &mut pedals,
                (20, 0),
                muted,
                MidiMessage::PitchBend {
                    channel: 0,
                    value: 1000
                }
            ),
            None
        );
        assert!(notes.is_empty() && pedals.is_empty());
    }
    #[test]
    fn two_sources_holding_same_note_do_not_release_each_other() {
        let mut active = HashSet::new();
        let default = DeviceSettings::default();
        let on = MidiMessage::NoteOn {
            channel: 0,
            pitch: 60,
            velocity: 100,
        };
        let off = MidiMessage::NoteOff {
            channel: 0,
            pitch: 60,
        };
        assert_eq!(
            filter_note(&mut active, (20, 1), default, on.clone()),
            Some(on.clone())
        );
        assert_eq!(filter_note(&mut active, (21, 1), default, on), None);
        assert_eq!(
            filter_note(&mut active, (20, 1), default, off.clone()),
            None
        );
        assert_eq!(
            filter_note(&mut active, (21, 1), default, off.clone()),
            Some(off)
        );
        assert!(active.is_empty());
    }
    #[test]
    fn device_velocity_range_and_note_off_are_consistent() {
        let source = (123, 4);
        let other = (124, 4);
        let mut held = HashSet::new();
        let p = DeviceSettings {
            volume: 50,
            low: 60,
            high: 72,
        };
        let on = |pitch, velocity| MidiMessage::NoteOn {
            channel: 0,
            pitch,
            velocity,
        };
        let off = |pitch| MidiMessage::NoteOff { channel: 0, pitch };
        assert_eq!(filter_note(&mut held, source, p, on(59, 100)), None);
        assert_eq!(filter_note(&mut held, source, p, off(59)), None);
        assert_eq!(
            filter_note(&mut held, source, p, on(60, 100)),
            Some(on(60, 50))
        );
        assert_eq!(filter_note(&mut held, other, p, off(60)), None);
        assert_eq!(filter_note(&mut held, source, p, off(60)), Some(off(60)));
        assert_eq!(filter_note(&mut held, source, p, off(60)), None);
        assert_eq!(
            filter_note(
                &mut held,
                source,
                DeviceSettings { volume: 0, ..p },
                on(65, 100)
            ),
            None
        );
        assert!(held.is_empty());
    }
    #[test]
    fn virtual_alsa_keyboard_roundtrip() {
        // The CI/desktop might not provide /dev/snd/seq. Treat that case as
        // explicitly skipped; still test actual routing whenever ALSA exists.
        let Ok(source) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        source
            .set_client_name(&CString::new("OpenSynthesia virtual input test").unwrap())
            .unwrap();
        let port = source
            .create_simple_port(
                &CString::new("Virtual MIDI keyboard").unwrap(),
                PortCap::READ | PortCap::SUBS_READ,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .unwrap();
        let (messages, _worker) = start();
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut attached = false;
        while Instant::now() < deadline {
            if let Ok(packet) = messages.recv_timeout(Duration::from_millis(250))
                && matches!(packet.message,MidiMessage::DeviceCount(count) if count>0)
            {
                attached = true;
                break;
            }
        }
        assert!(
            attached,
            "Input worker failed to subscribe to virtual ALSA source"
        );
        let mut on = alsa::seq::Event::new(
            EventType::Noteon,
            &alsa::seq::EvNote {
                channel: 1,
                note: 64,
                velocity: 96,
                ..Default::default()
            },
        );
        on.set_source(port);
        on.set_subs();
        on.set_direct();
        source.event_output_direct(&mut on).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut received = false;
        while Instant::now() < deadline {
            if let Ok(packet) = messages.recv_timeout(Duration::from_millis(250))
                && matches!(
                    packet.message,
                    MidiMessage::NoteOn {
                        channel: 1,
                        pitch: 64,
                        velocity: 96
                    }
                )
            {
                assert!(packet.age_seconds(Instant::now()) < 1.);
                received = true;
                break;
            }
        }
        assert!(
            received,
            "Virtual ALSA note did not reach the app input worker"
        );
        let mut profiles = Profiles::default();
        profiles
            .set(
                "OpenSynthesia virtual input test / Virtual MIDI keyboard",
                DeviceSettings {
                    volume: 150,
                    ..Default::default()
                },
            )
            .unwrap();
        _worker.set_profiles(profiles);
        let generation = _worker.generation();
        // A reconfiguration can deliberately discard the old generation's
        // input. Retry distinct notes until the new generation is observed.
        let mut confirmed = false;
        for pitch in 65..77 {
            let mut event = alsa::seq::Event::new(
                EventType::Noteon,
                &alsa::seq::EvNote {
                    channel: 1,
                    note: pitch,
                    velocity: 40,
                    ..Default::default()
                },
            );
            event.set_source(port);
            event.set_subs();
            event.set_direct();
            source.event_output_direct(&mut event).unwrap();
            let until = Instant::now() + Duration::from_millis(250);
            while Instant::now() < until {
                if let Ok(packet) = messages.recv_timeout(Duration::from_millis(30))
                    && let MidiMessage::NoteOn {
                        channel: 1,
                        pitch: p,
                        velocity,
                    } = packet.message
                    && p == pitch
                    && packet.accepts_generation(generation)
                {
                    assert_eq!(velocity, 123);
                    confirmed = true;
                    break;
                }
            }
            if confirmed {
                break;
            }
        }
        assert!(
            confirmed,
            "Native input gain not observed on virtual ALSA source"
        );
        eprintln!("ALSA native input gain: PASS");
    }
    #[test]
    fn named_input_filter_and_live_mode_changes() {
        let Ok(source) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        source
            .set_client_name(&CString::new("OpenSynthesia selective test").unwrap())
            .unwrap();
        let allowed = source
            .create_simple_port(
                &CString::new("Accepted").unwrap(),
                PortCap::READ | PortCap::SUBS_READ,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .unwrap();
        let other = source
            .create_simple_port(
                &CString::new("Blocked").unwrap(),
                PortCap::READ | PortCap::SUBS_READ,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .unwrap();
        let chosen = "OpenSynthesia selective test / Accepted".to_string();
        let (rx, worker) = start_with_mode(Mode::Named(chosen.clone()));
        let until = Instant::now() + Duration::from_secs(7);
        let mut discovered = false;
        while Instant::now() < until {
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(200))
                && let MidiMessage::DeviceList(names) = packet.message
                && names.contains(&chosen)
                && names.iter().any(|s| s.ends_with(" / Blocked"))
            {
                discovered = true;
                break;
            }
        }
        assert!(discovered, "Both virtual sources should be discoverable");
        let send = |port, pitch| {
            let mut event = alsa::seq::Event::new(
                EventType::Noteon,
                &alsa::seq::EvNote {
                    channel: 0,
                    note: pitch,
                    velocity: 92,
                    ..Default::default()
                },
            );
            event.set_source(port);
            event.set_subs();
            event.set_direct();
            source.event_output_direct(&mut event).unwrap();
        };
        let receive_note = |rx: &MidiReceiver, timeout: Duration| {
            let until = Instant::now() + timeout;
            while Instant::now() < until {
                if let Ok(packet) = rx.recv_timeout(Duration::from_millis(60))
                    && let MidiMessage::NoteOn { pitch, .. } = packet.message
                {
                    return Some(pitch);
                }
            }
            None
        };
        send(other, 65);
        assert_eq!(
            receive_note(&rx, Duration::from_millis(250)),
            None,
            "Unselected virtual port must not reach app"
        );
        send(allowed, 66);
        assert_eq!(receive_note(&rx, Duration::from_secs(2)), Some(66));
        worker.set_mode(Mode::Disabled);
        thread::sleep(Duration::from_millis(70));
        send(allowed, 67);
        assert_eq!(receive_note(&rx, Duration::from_millis(250)), None);
        worker.set_mode(Mode::All);
        thread::sleep(Duration::from_millis(70));
        send(other, 68);
        assert_eq!(receive_note(&rx, Duration::from_secs(2)), Some(68));
    }
    #[test]
    fn actual_alsa_hardware_octave_generation_and_percussion() {
        let Ok(seq) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA Sequencer unavailable");
            return;
        };
        let name = format!("OSYN Octave {}", std::process::id());
        seq.set_client_name(&CString::new(name.clone()).unwrap())
            .unwrap();
        let port = seq
            .create_simple_port(
                &CString::new("Source").unwrap(),
                PortCap::READ | PortCap::SUBS_READ,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .unwrap();
        let selected = format!("{name} / Source");
        let (rx, worker) = start_with_mode_and_isolation(Mode::Named(selected.clone()), true);
        let deadline = Instant::now() + Duration::from_secs(7);
        let mut ready = false;
        while Instant::now() < deadline {
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(160))
                && let MidiMessage::DeviceList(names) = packet.message
                && names.contains(&selected)
            {
                ready = true;
                break;
            }
        }
        assert!(ready);
        let send = |event_type, channel, pitch| {
            let mut event = alsa::seq::Event::new(
                event_type,
                &alsa::seq::EvNote {
                    channel,
                    note: pitch,
                    velocity: 90,
                    ..Default::default()
                },
            );
            event.set_source(port);
            event.set_subs();
            event.set_direct();
            seq.event_output_direct(&mut event).unwrap();
        };
        let receive = |timeout: Duration| {
            let until = Instant::now() + timeout;
            while Instant::now() < until {
                if let Ok(packet) = rx.recv_timeout(Duration::from_millis(60))
                    && packet.accepts_generation(worker.generation())
                    && matches!(
                        packet.message,
                        MidiMessage::NoteOn { .. }
                            | MidiMessage::NoteOff { .. }
                            | MidiMessage::KeyPressure { .. }
                    )
                {
                    return Some(packet.message);
                }
            }
            None
        };
        send(EventType::Noteon, 0, 60);
        let Some(MidiMessage::NoteOn {
            channel, pitch: 60, ..
        }) = receive(Duration::from_secs(2))
        else {
            panic!("original note missing");
        };
        send(EventType::Noteoff, 0, 60);
        assert_eq!(
            receive(Duration::from_secs(2)),
            Some(MidiMessage::NoteOff { channel, pitch: 60 })
        );
        worker.set_input_octave(1);
        thread::sleep(Duration::from_millis(90));
        send(EventType::Noteon, 0, 60);
        let Some(MidiMessage::NoteOn {
            channel, pitch: 72, ..
        }) = receive(Duration::from_secs(2))
        else {
            panic!("shifted note missing");
        };
        send(EventType::Keypress, 0, 60);
        assert_eq!(
            receive(Duration::from_secs(2)),
            Some(MidiMessage::KeyPressure {
                channel,
                key: 72,
                value: 90
            })
        );
        send(EventType::Noteoff, 0, 60);
        assert_eq!(
            receive(Duration::from_secs(2)),
            Some(MidiMessage::NoteOff { channel, pitch: 72 })
        );
        send(EventType::Noteon, 0, 125);
        send(EventType::Noteoff, 0, 125);
        assert_eq!(receive(Duration::from_millis(250)), None);
        send(EventType::Noteon, 9, 36);
        let Some(MidiMessage::NoteOn {
            channel, pitch: 36, ..
        }) = receive(Duration::from_secs(2))
        else {
            panic!("percussion missing");
        };
        assert!(EXTERNAL_PERCUSSION_LANES.contains(&channel));
        send(EventType::Noteoff, 9, 36);
        assert_eq!(
            receive(Duration::from_secs(2)),
            Some(MidiMessage::NoteOff { channel, pitch: 36 })
        );
        eprintln!("ALSA hardware octave, pressure, release, boundary and percussion: PASS");
    }
    #[test]
    fn actual_alsa_mmc_selected_source_and_isolated_lane_boundary() {
        let Ok(seq) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA Sequencer unavailable");
            return;
        };
        let name = format!("OSYN MMC {}", std::process::id());
        seq.set_client_name(&CString::new(name.clone()).unwrap())
            .unwrap();
        let port = |label| {
            seq.create_simple_port(
                &CString::new(label).unwrap(),
                PortCap::READ | PortCap::SUBS_READ,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .unwrap()
        };
        let accepted = port("Accepted");
        let blocked = port("Blocked");
        let selected = format!("{name} / Accepted");
        let (rx, worker) = start_with_mode_and_isolation(Mode::Named(selected.clone()), true);
        let deadline = Instant::now() + Duration::from_secs(7);
        let mut ready = false;
        while Instant::now() < deadline {
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(160))
                && let MidiMessage::DeviceList(names) = packet.message
                && names.contains(&selected)
            {
                ready = true;
                break;
            }
        }
        assert!(ready, "selected virtual source not discovered");
        let send = |port, bytes: &[u8]| {
            let mut event = alsa::seq::Event::new_ext(EventType::Sysex, bytes);
            event.set_source(port);
            event.set_subs();
            event.set_direct();
            seq.event_output_direct(&mut event).unwrap();
        };
        let receive = |timeout: Duration| {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                if let Ok(packet) = rx.recv_timeout(Duration::from_millis(60))
                    && let MidiMessage::Transport(command) = packet.message
                {
                    assert!(!packet.cleanup());
                    return Some(command);
                }
            }
            None
        };
        send(blocked, &[0xf0, 0x7f, 0x7f, 6, 2, 0xf7]);
        send(accepted, &[0xf0, 0x7f, 1, 6, 2, 0xf7]);
        send(accepted, &[0xf0, 0x7d, 1, 2, 0xf7]);
        assert_eq!(receive(Duration::from_millis(250)), None);
        for (code, command) in [
            (2, Transport::Play),
            (4, Transport::FastForward),
            (5, Transport::Rewind),
            (6, Transport::RecordStrobe),
        ] {
            send(accepted, &[0xf0, 0x7f, 0x7f, 6, code, 0xf7]);
            assert_eq!(receive(Duration::from_secs(2)), Some(command));
        }
        worker.set_mode(Mode::Disabled);
        thread::sleep(Duration::from_millis(100));
        send(accepted, &[0xf0, 0x7f, 0x7f, 6, 2, 0xf7]);
        assert_eq!(receive(Duration::from_millis(250)), None);
        eprintln!(
            "ALSA selected-source MMC broadcast capture, reject malformed/addressed/disabled: PASS"
        );
    }
    #[test]
    fn actual_alsa_drum_channel_routes_to_third_percussion_group() {
        let Ok(seq) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA Sequencer unavailable");
            return;
        };
        seq.set_client_name(&CString::new("OpenSynthesia isolated drum pad").unwrap())
            .unwrap();
        let port = seq
            .create_simple_port(
                &CString::new("Drum Pad").unwrap(),
                PortCap::READ | PortCap::SUBS_READ,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .unwrap();
        let (rx, _worker) = start_isolated();
        let deadline = Instant::now() + Duration::from_secs(7);
        let mut ready = false;
        while Instant::now() < deadline {
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(160))
                && let MidiMessage::DeviceList(names) = packet.message
                && names
                    .iter()
                    .any(|s| s.contains("OpenSynthesia isolated drum pad"))
            {
                ready = true;
                break;
            }
        }
        assert!(
            ready,
            "The drum pad must be connected to the ALSA sequencer"
        );
        let send = |kind: EventType| {
            let mut event = alsa::seq::Event::new(
                kind,
                &alsa::seq::EvNote {
                    channel: 9,
                    note: 36,
                    velocity: 108,
                    ..Default::default()
                },
            );
            event.set_source(port);
            event.set_subs();
            event.set_direct();
            seq.event_output_direct(&mut event).unwrap();
        };
        send(EventType::Noteon);
        send(EventType::Noteoff);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut events = Vec::new();
        while Instant::now() < deadline && events.len() < 2 {
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(80))
                && matches!(
                    packet.message,
                    MidiMessage::NoteOn { pitch: 36, .. } | MidiMessage::NoteOff { pitch: 36, .. }
                )
            {
                events.push(packet.message);
            }
        }
        assert_eq!(
            events,
            vec![
                MidiMessage::NoteOn {
                    channel: EXTERNAL_PERCUSSION_LANES[0],
                    pitch: 36,
                    velocity: 108
                },
                MidiMessage::NoteOff {
                    channel: EXTERNAL_PERCUSSION_LANES[0],
                    pitch: 36
                }
            ]
        );
    }
    #[test]
    fn isolated_alsa_sources_have_independent_real_program_and_bend_channels() {
        let Ok(a) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA Sequencer unavailable");
            return;
        };
        let Ok(b) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA Sequencer unavailable");
            return;
        };
        a.set_client_name(&CString::new("OpenSynthesia isolated source A").unwrap())
            .unwrap();
        b.set_client_name(&CString::new("OpenSynthesia isolated source B").unwrap())
            .unwrap();
        let cap = PortCap::READ | PortCap::SUBS_READ;
        let kind = PortType::MIDI_GENERIC | PortType::APPLICATION;
        let pa = a
            .create_simple_port(&CString::new("A").unwrap(), cap, kind)
            .unwrap();
        let pb = b
            .create_simple_port(&CString::new("B").unwrap(), cap, kind)
            .unwrap();
        let (rx, _worker) = start_isolated();
        let deadline = Instant::now() + Duration::from_secs(7);
        let mut ready = false;
        while Instant::now() < deadline {
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(160))
                && let MidiMessage::DeviceList(names) = packet.message
                && names
                    .iter()
                    .any(|s| s.contains("OpenSynthesia isolated source A"))
                && names
                    .iter()
                    .any(|s| s.contains("OpenSynthesia isolated source B"))
            {
                ready = true;
                break;
            }
        }
        assert!(ready);
        let note = |s: &Seq, port: i32, pitch: u8| {
            let mut e = alsa::seq::Event::new(
                EventType::Noteon,
                &alsa::seq::EvNote {
                    channel: 0,
                    note: pitch,
                    velocity: 100,
                    ..Default::default()
                },
            );
            e.set_source(port);
            e.set_subs();
            e.set_direct();
            s.event_output_direct(&mut e).unwrap();
        };
        let program = |s: &Seq, port: i32, value: i32| {
            let mut e = alsa::seq::Event::new(
                EventType::Pgmchange,
                &alsa::seq::EvCtrl {
                    channel: 0,
                    param: 0,
                    value,
                },
            );
            e.set_source(port);
            e.set_subs();
            e.set_direct();
            s.event_output_direct(&mut e).unwrap();
        };
        let bend = |s: &Seq, port: i32, value: i32| {
            let mut e = alsa::seq::Event::new(
                EventType::Pitchbend,
                &alsa::seq::EvCtrl {
                    channel: 0,
                    param: 0,
                    value,
                },
            );
            e.set_source(port);
            e.set_subs();
            e.set_direct();
            s.event_output_direct(&mut e).unwrap();
        };
        program(&a, pa, 12);
        program(&b, pb, 45);
        note(&a, pa, 60);
        note(&b, pb, 67);
        bend(&a, pa, 1300);
        bend(&b, pb, -1450);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut events = Vec::new();
        while Instant::now() < deadline {
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(100))
                && matches!(
                    packet.message,
                    MidiMessage::Program { .. }
                        | MidiMessage::NoteOn { .. }
                        | MidiMessage::PitchBend { .. }
                )
            {
                events.push(packet.message);
            }
        }
        let channel_of_pitch = |pitch| {
            events.iter().find_map(|ev| match ev {
                MidiMessage::NoteOn {
                    channel, pitch: p, ..
                } if *p == pitch => Some(*channel),
                _ => None,
            })
        };
        let ca = channel_of_pitch(60).expect("A note missing");
        let cb = channel_of_pitch(67).expect("B note missing");
        assert_ne!(
            ca, cb,
            "Two MIDI sources on same input channel must be isolated"
        );
        for channel in [ca, cb] {
            assert!(
                LIVE_LANES.contains(&channel),
                "Only reserved live lanes are allowed"
            );
        }
        assert!(
            events.contains(&MidiMessage::Program {
                channel: ca,
                program: 12
            }),
            "Events: {events:?}"
        );
        assert!(events.contains(&MidiMessage::Program {
            channel: cb,
            program: 45
        }));
        assert!(events.contains(&MidiMessage::PitchBend {
            channel: ca,
            value: 1300
        }));
        assert!(events.contains(&MidiMessage::PitchBend {
            channel: cb,
            value: -1450
        }));
    }
    #[test]
    fn real_alsa_cc123_from_a_cannot_stop_b_on_shared_channel() {
        let Ok(a) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let Ok(b) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        a.set_client_name(&CString::new("OpenSynthesia CC123 A").unwrap())
            .unwrap();
        b.set_client_name(&CString::new("OpenSynthesia CC123 B").unwrap())
            .unwrap();
        let cap = PortCap::READ | PortCap::SUBS_READ;
        let kind = PortType::MIDI_GENERIC | PortType::APPLICATION;
        let port_a = a
            .create_simple_port(&CString::new("Keyboard A").unwrap(), cap, kind)
            .unwrap();
        let port_b = b
            .create_simple_port(&CString::new("Keyboard B").unwrap(), cap, kind)
            .unwrap();
        let (rx, _worker) = start();
        let deadline = Instant::now() + Duration::from_secs(7);
        let mut connected = false;
        while Instant::now() < deadline {
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(160))
                && let MidiMessage::DeviceList(names) = packet.message
                && names.iter().any(|n| n.contains("OpenSynthesia CC123 A"))
                && names.iter().any(|n| n.contains("OpenSynthesia CC123 B"))
            {
                connected = true;
                break;
            }
        }
        assert!(connected, "Both virtual ALSA ports should be subscribed");
        let send_note = |seq: &Seq, port: i32, pitch: u8, kind: EventType| {
            let mut e = alsa::seq::Event::new(
                kind,
                &alsa::seq::EvNote {
                    channel: 3,
                    note: pitch,
                    velocity: 100,
                    ..Default::default()
                },
            );
            e.set_source(port);
            e.set_subs();
            e.set_direct();
            seq.event_output_direct(&mut e).unwrap();
        };
        send_note(&a, port_a, 60, EventType::Noteon);
        send_note(&b, port_b, 67, EventType::Noteon);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut notes = HashSet::new();
        while Instant::now() < deadline && notes.len() < 2 {
            if let Ok(p) = rx.recv_timeout(Duration::from_millis(80))
                && let MidiMessage::NoteOn {
                    channel: 3, pitch, ..
                } = p.message
            {
                notes.insert(pitch);
            }
        }
        assert_eq!(notes, HashSet::from([60, 67]));
        let mut cc = alsa::seq::Event::new(
            EventType::Controller,
            &alsa::seq::EvCtrl {
                channel: 3,
                param: 123,
                value: 0,
            },
        );
        cc.set_source(port_a);
        cc.set_subs();
        cc.set_direct();
        a.event_output_direct(&mut cc).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut released_a = false;
        while Instant::now() < deadline {
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(100)) {
                match packet.message {
                    MidiMessage::NoteOff {
                        channel: 3,
                        pitch: 60,
                    } => {
                        released_a = true;
                        break;
                    }
                    MidiMessage::NoteOff {
                        channel: 3,
                        pitch: 67,
                    } => {
                        panic!("Global CC123 from A interrupted B")
                    }
                    MidiMessage::Control {
                        controller: 123, ..
                    } => {
                        panic!("Unsafe channel-wide controller reached the application")
                    }
                    _ => {}
                }
            }
        }
        assert!(released_a, "A's local CC123 must release its own notes");
        send_note(&b, port_b, 67, EventType::Noteoff);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut released_b = false;
        while Instant::now() < deadline {
            if let Ok(packet) = rx.recv_timeout(Duration::from_millis(120))
                && packet.message
                    == (MidiMessage::NoteOff {
                        channel: 3,
                        pitch: 67,
                    })
            {
                released_b = true;
                break;
            }
        }
        assert!(released_b, "Keyboard B should continue to receive MIDI");
    }
    #[test]
    fn unplugging_a_real_alsa_port_only_releases_its_own_notes() {
        let Ok(first) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let Ok(second) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        first
            .set_client_name(&CString::new("OpenSynthesia unplug A").unwrap())
            .unwrap();
        second
            .set_client_name(&CString::new("OpenSynthesia unplug B").unwrap())
            .unwrap();
        let cap = PortCap::READ | PortCap::SUBS_READ;
        let kind = PortType::MIDI_GENERIC | PortType::APPLICATION;
        let a = first
            .create_simple_port(&CString::new("A").unwrap(), cap, kind)
            .unwrap();
        let b = second
            .create_simple_port(&CString::new("B").unwrap(), cap, kind)
            .unwrap();
        let (receiver, _worker) = start();
        let deadline = Instant::now() + Duration::from_secs(7);
        let mut found = false;
        while Instant::now() < deadline {
            if let Ok(packet) = receiver.recv_timeout(Duration::from_millis(180))
                && let MidiMessage::DeviceList(names) = packet.message
                && names.iter().any(|n| n.contains("OpenSynthesia unplug A"))
                && names.iter().any(|n| n.contains("OpenSynthesia unplug B"))
            {
                found = true;
                break;
            }
        }
        assert!(found, "Both ALSA instruments must be present");
        let note = |seq: &Seq, port: i32, pitch: u8, kind: EventType| {
            let mut event = alsa::seq::Event::new(
                kind,
                &alsa::seq::EvNote {
                    channel: 2,
                    note: pitch,
                    velocity: 100,
                    ..Default::default()
                },
            );
            event.set_source(port);
            event.set_subs();
            event.set_direct();
            seq.event_output_direct(&mut event).unwrap();
        };
        note(&first, a, 60, EventType::Noteon);
        note(&second, b, 67, EventType::Noteon);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut received = HashSet::new();
        while Instant::now() < deadline && received.len() < 2 {
            if let Ok(packet) = receiver.recv_timeout(Duration::from_millis(80))
                && let MidiMessage::NoteOn {
                    channel: 2, pitch, ..
                } = packet.message
            {
                received.insert(pitch);
            }
        }
        assert_eq!(received, HashSet::from([60, 67]));
        drop(first);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut release_a = false;
        while Instant::now() < deadline && !release_a {
            if let Ok(packet) = receiver.recv_timeout(Duration::from_millis(150)) {
                match packet.message {
                    MidiMessage::NoteOff {
                        channel: 2,
                        pitch: 60,
                    } => release_a = true,
                    MidiMessage::NoteOff {
                        channel: 2,
                        pitch: 67,
                    } => {
                        panic!("Disconnecting A must not release B")
                    }
                    _ => {}
                }
            }
        }
        assert!(release_a, "Hot-unplugged note must be released");
        note(&second, b, 67, EventType::Noteoff);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut release_b = false;
        while Instant::now() < deadline {
            if let Ok(packet) = receiver.recv_timeout(Duration::from_millis(100))
                && packet.message
                    == (MidiMessage::NoteOff {
                        channel: 2,
                        pitch: 67,
                    })
            {
                release_b = true;
                break;
            }
        }
        assert!(release_b, "Connected B must continue receiving MIDI");
    }
    #[test]
    fn source_hotplug_becomes_active_without_restart() {
        let Ok(source) = Seq::open(None, Some(Direction::Playback), false) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        source
            .set_client_name(&CString::new("OpenSynthesia hotplug test").unwrap())
            .unwrap();
        let label = "OpenSynthesia hotplug test / Hotplug Port".to_string();
        let (rx, _worker) = start_with_mode(Mode::Named(label.clone()));
        // Initial discovery runs immediately; the new port is created afterward.
        let mut initial = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(msg) = rx.recv_timeout(Duration::from_millis(150))
                && matches!(msg.message, MidiMessage::DeviceList(_))
            {
                initial = true;
                break;
            }
        }
        assert!(initial, "Initial ALSA inventory missing");
        let port = source
            .create_simple_port(
                &CString::new("Hotplug Port").unwrap(),
                PortCap::READ | PortCap::SUBS_READ,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .unwrap();
        let mut attached = false;
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            if let Ok(msg) = rx.recv_timeout(Duration::from_millis(200))
                && let MidiMessage::DeviceList(names) = msg.message
                && names.contains(&label)
            {
                attached = true;
                break;
            }
        }
        assert!(
            attached,
            "Hotplug port wasn't enumerated on the next ALSA poll"
        );
        let mut event = alsa::seq::Event::new(
            EventType::Noteon,
            &alsa::seq::EvNote {
                channel: 0,
                note: 71,
                velocity: 100,
                ..Default::default()
            },
        );
        event.set_source(port);
        event.set_subs();
        event.set_direct();
        source.event_output_direct(&mut event).unwrap();
        let mut note = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(msg) = rx.recv_timeout(Duration::from_millis(100))
                && matches!(msg.message, MidiMessage::NoteOn { pitch: 71, .. })
            {
                note = true;
                break;
            }
        }
        assert!(note, "Named hotplug MIDI input failed to deliver note");
    }
    #[test]
    fn timestamp_tracks_delivery_delay_without_wall_clock() {
        let at = Instant::now();
        let packet = MidiPacket {
            message: MidiMessage::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 100,
            },
            received_at: at,
            generation: 0,
            cleanup: false,
        };
        let sample = at + Duration::from_millis(27);
        assert!((packet.age_seconds(sample) - 0.027).abs() < 1e-8);
        assert_eq!(packet.age_seconds(at - Duration::from_millis(10)), 0.);
    }
    #[test]
    fn sequence_messages_have_expected_values() {
        assert_eq!(
            MidiMessage::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 127
            },
            MidiMessage::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 127
            }
        );
    }
}

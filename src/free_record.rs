// SPDX-License-Identifier: AGPL-3.0-only
//! Free-play MIDI recording. Each pass produces a take; SMF format 1 export
//! contains a conductor track followed by one track per take in recording order.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
#[cfg(test)]
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const MAX_EVENTS: usize = 200_000;
const MAX_TRACKS: usize = 6;
const EXPORT_PPQ: u16 = 24;
const FAITHFUL_PPQ: u16 = 960;
const MAX_MIDI_TICK: u64 = 0x0fff_ffff;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub channel: u8,
    source_channel: u8,
    pub pitch: u8,
    pub velocity: u8,
    pub start: f64,
    pub end: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RecordedEvent {
    at: f64,
    order: u64,
    /// Stable live lane before it is projected onto one of SMF's 16 channels.
    source_channel: u8,
    input_channel: u8,
    status: u8,
    data1: u8,
    data2: Option<u8>,
}
#[derive(Clone, Copy, Debug)]
struct HeldNote {
    start: f64,
    velocity: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quantization {
    Quarter,
    Eighth,
    Sixteenth,
}
impl Quantization {
    fn grid(self) -> u64 {
        let quarter = u64::from(EXPORT_PPQ);
        match self {
            Self::Quarter => quarter,
            Self::Eighth => quarter / 2,
            Self::Sixteenth => quarter / 4,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Quarter => "Noire (1/4)",
            Self::Eighth => "Croche (1/8)",
            Self::Sixteenth => "Double croche (1/16)",
        }
    }
    pub fn from_menu_index(index: u32) -> Self {
        match index {
            1 => Self::Eighth,
            2 => Self::Sixteenth,
            _ => Self::Quarter,
        }
    }
}
#[derive(Default)]
pub struct Recorder {
    started: Option<Instant>,
    input_time: Option<Instant>,
    pedals: BTreeMap<(u8, u8), u8>,
    elapsed: Duration,
    notes: Vec<Note>,
    events: Vec<RecordedEvent>,
    held: BTreeMap<(u8, u8), VecDeque<HeldNote>>,
    sources: BTreeSet<u8>,
    colors: BTreeMap<u8, u8>,
    program_overrides: BTreeMap<u8, u8>,
    next_order: u64,
    overflow: bool,
    take_order: Vec<u8>,
    take: Option<u8>,
}
impl Recorder {
    pub(crate) fn set_input_time(&mut self, time: Option<Instant>) {
        self.input_time = time;
    }
    fn capture_time(&self) -> Option<f64> {
        let start = self.started?;
        self.input_time
            .unwrap_or_else(Instant::now)
            .checked_duration_since(start)
            .map(|d| d.as_secs_f64())
    }
    pub fn recording(&self) -> bool {
        self.started.is_some()
    }
    pub fn has_notes(&self) -> bool {
        !self.notes.is_empty() || !self.events.is_empty() || !self.held.is_empty()
    }
    pub fn note_count(&self) -> usize {
        self.notes.len() + self.held.values().map(VecDeque::len).sum::<usize>()
    }
    pub fn track_count(&self) -> usize {
        self.sources.len()
    }
    pub fn elapsed(&self) -> Duration {
        self.elapsed + self.started.map_or(Duration::ZERO, |start| start.elapsed())
    }
    /// Start a new take, keeping previous ones. Refuse when six takes exist.
    pub fn start(&mut self) -> bool {
        if self.started.is_some() {
            return true;
        }
        let Some(lane) = (0..MAX_TRACKS as u8).find(|lane| !self.sources.contains(lane)) else {
            return false;
        };
        self.take = Some(lane);
        self.held.clear();
        self.pedals.clear();
        self.elapsed = Duration::ZERO;
        self.started = Some(Instant::now());
        true
    }
    fn take_channel(_lane: u8, input: u8) -> u8 {
        Self::recorded_channel(input)
    }
    /// MIDI can have 48 internal synthesis channels, but an exported SMF
    /// has only 16. External melodic lanes map to channels 1..15, while all
    /// per-source drum lanes map back to the standard percussion channel 9.
    fn recorded_channel(channel: u8) -> u8 {
        match channel {
            9 | 25 => 9,
            17..=24 => channel - 16,
            26..=31 => channel - 16,
            0..=15 => channel,
            _ if crate::synth::EXTERNAL_PERCUSSION_LANES.contains(&channel) => 9,
            _ => 0,
        }
    }
    pub fn note_on(&mut self, channel: u8, pitch: u8, velocity: u8) {
        if self.started.is_none() || pitch > 127 || velocity == 0 || channel > 47 {
            return;
        }
        let Some(at) = self.capture_time() else {
            return;
        };
        let Some(lane) = self.admit_source(channel) else {
            return;
        };
        let key = (channel, pitch);
        if self.events.len() < MAX_EVENTS * 2 {
            let order = self.order();
            self.held.entry(key).or_default().push_back(HeldNote {
                start: at,
                velocity,
            });
            self.events.push(RecordedEvent {
                at,
                order,
                source_channel: lane,
                input_channel: channel,
                status: 0x90 | Self::take_channel(lane, channel),
                data1: pitch,
                data2: Some(velocity),
            });
        } else {
            self.overflow = true;
        }
    }
    pub fn note_off(&mut self, channel: u8, pitch: u8) {
        if self.started.is_none() {
            return;
        }
        let Some(at) = self.capture_time() else {
            return;
        };
        self.close(channel, pitch, at);
    }
    fn close(&mut self, channel: u8, pitch: u8, at: f64) {
        let key = (channel, pitch);
        let held = self.held.get_mut(&key).and_then(VecDeque::pop_front);
        if self.held.get(&key).is_some_and(VecDeque::is_empty) {
            self.held.remove(&key);
        }
        let lane = self.take.unwrap_or(0);
        if let Some(HeldNote { start, velocity }) = held {
            if self.notes.len() < MAX_EVENTS && self.events.len() < MAX_EVENTS * 2 {
                let end = at.max(start + 0.001);
                self.notes.push(Note {
                    channel: Self::take_channel(lane, channel),
                    source_channel: lane,
                    pitch,
                    velocity,
                    start,
                    end,
                });
                let order = self.order();
                self.events.push(RecordedEvent {
                    at: end,
                    order,
                    source_channel: lane,
                    input_channel: channel,
                    status: 0x80 | Self::take_channel(lane, channel),
                    data1: pitch,
                    data2: Some(0),
                });
            } else {
                self.overflow = true;
            }
        }
    }
    pub fn stop(&mut self) {
        let lane = self.take.take().unwrap_or(0);
        if let Some(started) = self.started.take() {
            self.elapsed += started.elapsed();
            let end = self.elapsed.as_secs_f64();
            // Flush held notes deterministically, preventing endless output.
            let held = std::mem::take(&mut self.held);
            for ((channel, pitch), attacks) in held {
                for HeldNote { start, velocity } in attacks {
                    if self.notes.len() >= MAX_EVENTS || self.events.len() >= MAX_EVENTS * 2 {
                        self.overflow = true;
                        return;
                    }
                    let note_end = end.max(start + 0.001);
                    self.notes.push(Note {
                        channel: Self::take_channel(lane, channel),
                        source_channel: lane,
                        pitch,
                        velocity,
                        start,
                        end: note_end,
                    });
                    let order = self.order();
                    self.events.push(RecordedEvent {
                        at: note_end,
                        order,
                        source_channel: lane,
                        input_channel: channel,
                        status: 0x80 | Self::take_channel(lane, channel),
                        data1: pitch,
                        data2: Some(0),
                    });
                }
            }
            for ((channel, controller), _) in std::mem::take(&mut self.pedals) {
                if self.events.len() >= MAX_EVENTS * 2 {
                    self.overflow = true;
                    break;
                }
                let order = self.order();
                self.events.push(RecordedEvent {
                    at: end,
                    order,
                    source_channel: lane,
                    input_channel: channel,
                    status: 0xb0 | Self::take_channel(lane, channel),
                    data1: controller,
                    data2: Some(0),
                });
            }
        }
    }
    pub fn clear(&mut self) {
        self.started = None;
        self.take = None;
        self.elapsed = Duration::ZERO;
        self.held.clear();
        self.pedals.clear();
        self.input_time = None;
        self.sources.clear();
        self.take_order.clear();
        self.colors.clear();
        self.program_overrides.clear();
        self.notes.clear();
        self.events.clear();
        self.overflow = false;
        self.next_order = 0;
    }
    pub fn result(&self) -> Result<&[Note], String> {
        if self.started.is_some() {
            return Err("Arrêtez l'enregistrement avant la sauvegarde".into());
        }
        if self.overflow {
            return Err("La limite de six pistes ou de messages enregistrés a été atteinte".into());
        }
        if self.notes.is_empty() && self.events.is_empty() {
            return Err("Aucune note enregistrée".into());
        }
        Ok(&self.notes)
    }
    pub(crate) fn events(&self) -> &[RecordedEvent] {
        &self.events
    }

    /// Track program: an explicit override, otherwise the earliest recorded
    /// Program Change before the first attack, or acoustic grand piano (0).
    fn program_for(&self, source: u8) -> u8 {
        let first_attack = self
            .events
            .iter()
            .filter(|e| e.source_channel == source && e.status & 0xf0 == 0x90)
            .min_by(|a, b| a.at.total_cmp(&b.at).then_with(|| a.order.cmp(&b.order)));
        self.program_overrides
            .get(&source)
            .copied()
            .or_else(|| {
                self.events
                    .iter()
                    .filter(|event| {
                        event.source_channel == source
                            && event.status & 0xf0 == 0xc0
                            && first_attack.is_none_or(|attack| {
                                event.at < attack.at
                                    || (event.at == attack.at && event.order < attack.order)
                            })
                    })
                    .min_by(|left, right| {
                        left.at
                            .total_cmp(&right.at)
                            .then_with(|| left.order.cmp(&right.order))
                    })
                    .map(|event| event.data1)
            })
            .unwrap_or(0)
    }

    pub(crate) fn tracks(&self) -> Vec<(u8, u8, u8)> {
        self.takes()
            .into_iter()
            .map(|(source, program)| {
                (
                    source,
                    program,
                    self.colors.get(&source).copied().unwrap_or(0),
                )
            })
            .collect()
    }

    /// Takes with their saved program, in recording order.
    pub(crate) fn takes(&self) -> Vec<(u8, u8)> {
        self.take_order
            .iter()
            .filter(|&&source| self.sources.contains(&source))
            .map(|&source| (source, self.program_for(source)))
            .collect()
    }

    /// Color of the take receiving live input (every input belongs to it).
    pub(crate) fn live_color(&self) -> u8 {
        self.take
            .map_or(0, |lane| self.colors.get(&lane).copied().unwrap_or(lane))
    }

    #[cfg(test)]
    pub(crate) fn track_color(&self, source: u8) -> Option<u8> {
        self.sources
            .contains(&source)
            .then(|| self.colors.get(&source).copied().unwrap_or(0))
    }

    pub(crate) fn set_track_color(&mut self, source: u8, color: u8) -> bool {
        if color >= 6 || !self.sources.contains(&source) {
            return false;
        }
        self.colors.insert(source, color);
        true
    }

    pub(crate) fn set_track_program(&mut self, source: u8, program: u8) -> bool {
        if program > 127 || !self.sources.contains(&source) {
            return false;
        }
        self.events
            .retain(|event| event.source_channel != source || event.status & 0xf0 != 0xc0);
        self.program_overrides.insert(source, program);
        true
    }

    /// Remove one stopped take lane without disturbing other source lanes.
    pub(crate) fn delete_track(&mut self, source: u8) -> bool {
        if self.recording() || !self.sources.remove(&source) {
            return false;
        }
        self.events.retain(|event| event.source_channel != source);
        self.notes.retain(|note| note.source_channel != source);
        self.held.retain(|&(channel, _), _| channel != source);
        self.take_order.retain(|&lane| lane != source);
        self.colors.remove(&source);
        self.program_overrides.remove(&source);
        true
    }

    pub fn controller(&mut self, channel: u8, controller: u8, value: u8) {
        if self.capture_time().is_some() && channel <= 47 && value <= 127 {
            if matches!(controller, 64 | 66 | 69) {
                if value >= 64 {
                    self.pedals.insert((channel, controller), value);
                } else {
                    self.pedals.remove(&(channel, controller));
                }
            } else if matches!(controller, 120 | 121) {
                self.pedals.retain(|(ch, _), _| *ch != channel);
            }
        }
        self.record_message(channel, 0xb0, controller, Some(value));
    }
    pub fn program(&mut self, channel: u8, program: u8) {
        if self
            .take
            .is_some_and(|lane| self.program_overrides.contains_key(&lane))
        {
            return;
        }
        self.record_message(channel, 0xc0, program, None);
    }
    pub fn pitch_bend(&mut self, channel: u8, value: i16) {
        let bend = (i32::from(value).clamp(-8192, 8191) + 8192) as u16;
        self.record_message(channel, 0xe0, (bend & 0x7f) as u8, Some((bend >> 7) as u8));
    }
    pub fn key_pressure(&mut self, channel: u8, key: u8, value: u8) {
        self.record_message(channel, 0xa0, key, Some(value));
    }
    pub fn channel_pressure(&mut self, channel: u8, value: u8) {
        self.record_message(channel, 0xd0, value, None);
    }
    /// The first event of a take creates its track and appends it to the
    /// recording order. An empty pass creates no track.
    fn admit_source(&mut self, _channel: u8) -> Option<u8> {
        let lane = self.take?;
        if self.sources.insert(lane) {
            self.take_order.push(lane);
            self.colors.insert(lane, lane % MAX_TRACKS as u8);
        }
        Some(lane)
    }
    fn record_message(&mut self, channel: u8, status: u8, data1: u8, data2: Option<u8>) {
        if self.started.is_none()
            || channel > 47
            || data1 > 127
            || data2.is_some_and(|value| value > 127)
        {
            return;
        }
        let Some(at) = self.capture_time() else {
            return;
        };
        let Some(lane) = self.admit_source(channel) else {
            return;
        };
        if self.events.len() >= MAX_EVENTS * 2 {
            self.overflow = true;
            return;
        }
        let event = RecordedEvent {
            at,
            order: self.order(),
            source_channel: lane,
            input_channel: channel,
            status: status | Self::take_channel(lane, channel),
            data1,
            data2,
        };
        self.events.push(event);
    }
    fn order(&mut self) -> u64 {
        let order = self.next_order;
        self.next_order = self.next_order.saturating_add(1);
        order
    }
}
fn vlq(mut value: u32) -> Vec<u8> {
    let mut bytes = [0u8; 5];
    bytes[4] = (value & 0x7f) as u8;
    let mut offset = 4;
    value >>= 7;
    while value > 0 {
        offset -= 1;
        bytes[offset] = ((value & 0x7f) as u8) | 0x80;
        value >>= 7;
    }
    bytes[offset..].to_vec()
}
fn time_ticks(seconds: f64, bpm: u32) -> u64 {
    let bpm = if bpm == 0 { 120 } else { bpm };
    (seconds.max(0.) * f64::from(EXPORT_PPQ) * f64::from(bpm) / 60.)
        .round()
        .clamp(0., u32::MAX as f64) as u64
}
fn snap_tick(tick: u64, grid: u64) -> u64 {
    ((tick + grid / 2) / grid) * grid
}
#[cfg(test)]
const TEST_BPM: u32 = 120;
#[cfg(test)]
fn takes_for(notes: &[Note]) -> Vec<(u8, u8)> {
    let mut takes: Vec<(u8, u8)> = Vec::new();
    for note in notes {
        if !takes.iter().any(|&(lane, _)| lane == note.source_channel) {
            takes.push((note.source_channel, 0));
        }
    }
    takes
}
#[cfg(test)]
fn midi_bytes(notes: &[Note], quant: Option<Quantization>) -> Result<Vec<u8>, String> {
    encode_events(&notes_to_events(notes)?, &takes_for(notes), quant, TEST_BPM)
}

#[cfg(test)]
fn notes_to_events(notes: &[Note]) -> Result<Vec<RecordedEvent>, String> {
    if notes.is_empty() || notes.len() > MAX_EVENTS {
        return Err("Enregistrement vide ou trop long".into());
    }
    let mut events = Vec::with_capacity(notes.len() * 2);
    for (index, note) in notes.iter().enumerate() {
        if note.pitch > 127
            || note.channel > 15
            || note.velocity == 0
            || note.velocity > 127
            || !note.start.is_finite()
            || !note.end.is_finite()
            || note.end < note.start
            || note.start < 0.
        {
            return Err("Note enregistrée invalide".into());
        }
        if time_ticks(note.end, TEST_BPM) > MAX_MIDI_TICK {
            return Err("Enregistrement trop long".into());
        }
        events.push(RecordedEvent {
            at: note.start,
            order: (index as u64) * 2,
            source_channel: note.source_channel,
            input_channel: note.channel,
            status: 0x90 | note.channel,
            data1: note.pitch,
            data2: Some(note.velocity),
        });
        events.push(RecordedEvent {
            at: note.end,
            order: (index as u64) * 2 + 1,
            source_channel: note.source_channel,
            input_channel: note.channel,
            status: 0x80 | note.channel,
            data1: note.pitch,
            data2: Some(0),
        });
    }
    Ok(events)
}

/// One recorded message in export units: `raw` is its unquantized tick,
/// `tick` its final one.
#[derive(Clone, Copy)]
struct ExportEvent {
    raw: u64,
    tick: u64,
    order: u64,
    status: u8,
    data1: u8,
    data2: Option<u8>,
}
fn export_channel(index: usize) -> u8 {
    if index < 9 {
        index as u8
    } else {
        index as u8 + 1
    }
}
fn encode_events(
    events: &[RecordedEvent],
    takes: &[(u8, u8)],
    quant: Option<Quantization>,
    bpm: u32,
) -> Result<Vec<u8>, String> {
    if events.is_empty() || events.len() > MAX_EVENTS * 2 {
        return Err("Enregistrement vide ou trop long".into());
    }
    if takes.is_empty() || takes.len() > MAX_TRACKS {
        return Err("Nombre de pistes Free Play invalide".into());
    }
    let bpm = if bpm == 0 { 120 } else { bpm };
    let ppq = if quant.is_none() {
        FAITHFUL_PPQ
    } else {
        EXPORT_PPQ
    };
    let tempo = 60_000_000 / bpm;
    if tempo == 0 || tempo > 0x00ff_ffff {
        return Err("Tempo MIDI invalide".into());
    }
    let mut channels = BTreeMap::<u8, u8>::new();
    for (index, &(lane, program)) in takes.iter().enumerate() {
        if program > 127 || channels.insert(lane, export_channel(index)).is_some() {
            return Err("Piste Free Play invalide".into());
        }
    }
    let mut faithful_routes = BTreeMap::<(u8, u8), u8>::new();
    if quant.is_none() {
        let mut next = 0;
        let mut drum_owner = None;
        let inputs = events
            .iter()
            .map(|e| (e.source_channel, e.input_channel))
            .collect::<BTreeSet<_>>();
        for &(take, _) in takes {
            for &(_, input) in inputs.range((take, 0)..=(take, u8::MAX)) {
                let channel = if Recorder::recorded_channel(input) == 9 {
                    if drum_owner.replace((take, input)).is_some() {
                        return Err("Plusieurs sources de percussion indépendantes : le format MIDI 1 ne dispose que d'un canal de percussion".into());
                    }
                    9
                } else {
                    let channel = export_channel(next);
                    if channel >= 16 {
                        return Err(
                            "Plus de quinze voies mélodiques indépendantes pour un fichier MIDI"
                                .into(),
                        );
                    }
                    next += 1;
                    channel
                };
                faithful_routes.insert((take, input), channel);
            }
        }
    }
    let mut lanes = BTreeMap::<u8, Vec<ExportEvent>>::new();
    for event in events {
        let status = event.status & 0xf0;
        let needs_second = !matches!(status, 0xc0 | 0xd0);
        if !(0x80..=0xe0).contains(&status)
            || !event.at.is_finite()
            || event.at < 0.
            || event.data1 > 127
            || (needs_second != event.data2.is_some())
            || event.data2.is_some_and(|value| value > 127)
        {
            return Err("Message MIDI enregistré invalide".into());
        }
        let channel = if quant.is_none() {
            faithful_routes.get(&(event.source_channel, event.input_channel))
        } else {
            channels.get(&event.source_channel)
        }
        .copied()
        .ok_or("Message MIDI enregistré hors piste")?;
        // A recorded NoteOff becomes a NoteOn of velocity 0.
        let (status, data2) = if status == 0x80 {
            (0x90 | channel, Some(0))
        } else {
            (status | channel, event.data2)
        };
        lanes
            .entry(event.source_channel)
            .or_default()
            .push(ExportEvent {
                raw: if quant.is_none() {
                    (event.at * 1_000_000. * f64::from(ppq) / f64::from(tempo))
                        .round()
                        .clamp(0., u64::MAX as f64) as u64
                } else {
                    time_ticks(event.at, bpm)
                },
                tick: 0,
                order: event.order,
                status,
                data1: event.data1,
                data2,
            });
    }
    for lane in lanes.values_mut() {
        lane.sort_by_key(|event| (event.raw, event.order));
        quantize_lane(lane, quant)?;
        lane.sort_by_key(|event| (event.tick, event.order));
    }
    let mut tracks = vec![encode_conductor(tempo)];
    for &(lane, program) in takes {
        let mut track = Vec::new();
        if quant.is_none() {
            let take_events = events
                .iter()
                .filter(|e| e.source_channel == lane)
                .collect::<Vec<_>>();
            let has_program = take_events.iter().any(|e| e.status & 0xf0 == 0xc0);
            for (&(_, input), &channel) in faithful_routes.range((lane, 0)..=(lane, u8::MAX)) {
                let first_attack = take_events
                    .iter()
                    .filter(|e| e.input_channel == input && e.status & 0xf0 == 0x90)
                    .min_by(|a, b| a.at.total_cmp(&b.at).then_with(|| a.order.cmp(&b.order)));
                let initial = take_events
                    .iter()
                    .filter(|e| {
                        e.input_channel == input
                            && e.status & 0xf0 == 0xc0
                            && first_attack.is_none_or(|attack| {
                                e.at < attack.at || (e.at == attack.at && e.order < attack.order)
                            })
                    })
                    .min_by(|a, b| a.at.total_cmp(&b.at).then_with(|| a.order.cmp(&b.order)))
                    .map_or(if has_program { 0 } else { program }, |e| e.data1);
                track.extend([0x00, 0xc0 | channel, initial]);
            }
        } else {
            track.extend([0x00, 0xc0 | channels[&lane], program]);
        }
        let mut previous = 0u64;
        for event in lanes.get(&lane).map_or(&[][..], Vec::as_slice) {
            let delta =
                u32::try_from(event.tick - previous).map_err(|_| "Enregistrement trop long")?;
            track.extend(vlq(delta));
            previous = event.tick;
            track.push(event.status);
            track.push(event.data1);
            if let Some(data2) = event.data2 {
                track.push(data2);
            }
        }
        track.extend_from_slice(&[0x00, 0xff, 0x2f, 0x00]);
        tracks.push(track);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"MThd");
    out.extend_from_slice(&6u32.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(
        &u16::try_from(tracks.len())
            .map_err(|_| "Fichier MIDI trop volumineux")?
            .to_be_bytes(),
    );
    out.extend_from_slice(&ppq.to_be_bytes());
    for track in tracks {
        let len = u32::try_from(track.len()).map_err(|_| "Fichier MIDI trop volumineux")?;
        out.extend_from_slice(b"MTrk");
        out.extend_from_slice(&len.to_be_bytes());
        out.extend(track);
    }
    Ok(out)
}
fn quantize_lane(lane: &mut [ExportEvent], quant: Option<Quantization>) -> Result<(), String> {
    let Some(quant) = quant else {
        let mut active = BTreeMap::<(u8, u8), VecDeque<u64>>::new();
        for event in lane.iter_mut() {
            event.tick = event.raw;
            if event.status & 0xf0 == 0x90 {
                if event.data2.unwrap_or(0) > 0 {
                    active
                        .entry((event.status & 0xf, event.data1))
                        .or_default()
                        .push_back(event.raw);
                } else if let Some(start) = active
                    .get_mut(&(event.status & 0xf, event.data1))
                    .and_then(VecDeque::pop_front)
                {
                    event.tick = event.raw.max(start.saturating_add(1));
                }
            }
            if event.tick > MAX_MIDI_TICK {
                return Err("Enregistrement trop long".into());
            }
        }
        return Ok(());
    };
    let grid = quant.grid();
    let mut active = BTreeMap::<u8, VecDeque<(u64, u64)>>::new();
    for event in lane.iter_mut() {
        let is_note = event.status & 0xf0 == 0x90;
        let velocity = event.data2.unwrap_or(0);
        if is_note && velocity > 0 {
            let start = snap_tick(event.raw, grid);
            active
                .entry(event.data1)
                .or_default()
                .push_back((start, event.raw));
            event.tick = start;
        } else if is_note {
            event.tick = active
                .get_mut(&event.data1)
                .and_then(VecDeque::pop_front)
                .map_or_else(
                    || snap_tick(event.raw, grid),
                    |(start, raw)| start + snap_tick(event.raw.saturating_sub(raw), grid).max(grid),
                );
        } else {
            event.tick = snap_tick(event.raw, grid);
        }
        if event.tick > MAX_MIDI_TICK {
            return Err("Enregistrement trop long".into());
        }
    }
    Ok(())
}
fn encode_conductor(tempo: u32) -> Vec<u8> {
    let mut track = vec![0x00, 0xff, 0x51, 0x03];
    track.extend_from_slice(&tempo.to_be_bytes()[1..]);
    track.extend_from_slice(&[0x00, 0xff, 0x58, 0x04, 0x04, 0x02, 0x18, 0x08]);
    track.extend_from_slice(&[0x00, 0xff, 0x59, 0x02, 0x00, 0x00]);
    track.extend_from_slice(&[0x00, 0xff, 0x2f, 0x00]);
    track
}

fn safe_filename(name: &str) -> Result<String, String> {
    let mut cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(150)
        .collect();
    crate::persistence::truncate_filename(&mut cleaned);
    if cleaned.trim().is_empty() {
        return Err("Indiquez un nom de morceau".into());
    }
    Ok(cleaned)
}
pub(crate) fn save_in_library(
    events: &[RecordedEvent],
    takes: &[(u8, u8)],
    name: &str,
    quant: Option<Quantization>,
    bpm: u32,
) -> io::Result<PathBuf> {
    save_to_directory(
        events,
        takes,
        name,
        quant,
        bpm,
        &crate::imported::library_dir(),
    )
}
fn save_to_directory(
    events: &[RecordedEvent],
    takes: &[(u8, u8)],
    name: &str,
    quant: Option<Quantization>,
    bpm: u32,
    dir: &std::path::Path,
) -> io::Result<PathBuf> {
    let stem = safe_filename(name).map_err(io::Error::other)?;
    let bytes = encode_events(events, takes, quant, bpm).map_err(io::Error::other)?;
    crate::persistence::publish_unique(dir, &bytes, |index| {
        if index == 0 {
            format!("{stem}.mid")
        } else {
            format!("{stem}-{index:03}.mid")
        }
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    /// Encode a recorder's takes the way the save path does, at a fixed tempo.
    fn recorded_bytes(recorder: &Recorder, quant: Option<Quantization>) -> Result<Vec<u8>, String> {
        encode_events(recorder.events(), &recorder.takes(), quant, TEST_BPM)
    }

    #[test]
    fn save_quantization_menu_matches_original_note_values() {
        assert_eq!(Quantization::from_menu_index(0), Quantization::Quarter);
        assert_eq!(Quantization::from_menu_index(1), Quantization::Eighth);
        assert_eq!(Quantization::from_menu_index(2), Quantization::Sixteenth);
        assert_eq!(
            Quantization::from_menu_index(u32::MAX),
            Quantization::Quarter
        );
        assert_eq!(Quantization::Quarter.label(), "Noire (1/4)");
        assert_eq!(Quantization::Eighth.label(), "Croche (1/8)");
        assert_eq!(Quantization::Sixteenth.label(), "Double croche (1/16)");
    }
    #[test]
    fn faithful_record_uses_receipt_times_and_preserves_irregular_rhythm_pedal_velocity() {
        let mut r = Recorder::default();
        assert!(r.start());
        let start = Instant::now() - Duration::from_secs(3);
        r.started = Some(start);
        r.set_input_time(Some(start - Duration::from_millis(20)));
        r.note_on(17, 99, 100);
        for (ms, kind, pitch, value) in [
            (137, 0, 60, 37),
            (181, 0, 64, 92),
            (199, 1, 64, 127),
            (243, 2, 60, 0),
            (394, 2, 64, 0),
            (489, 0, 60, 115),
            (544, 2, 60, 0),
            (681, 1, 64, 0),
        ] {
            r.set_input_time(Some(start + Duration::from_millis(ms)));
            match kind {
                0 => r.note_on(17, pitch, value),
                1 => r.controller(17, pitch, value),
                _ => r.note_off(17, pitch),
            }
        }
        r.set_input_time(None);
        r.stop();
        let bytes = recorded_bytes(&r, None).unwrap();
        let song = crate::midi::parse(&bytes, "irregular").unwrap();
        assert_eq!(song.ppq, FAITHFUL_PPQ);
        assert_eq!(song.notes.len(), 3);
        for (note, (pitch, velocity, start, end)) in song.notes.iter().zip([
            (60, 37, 0.137, 0.243),
            (64, 92, 0.181, 0.394),
            (60, 115, 0.489, 0.544),
        ]) {
            assert_eq!((note.pitch, note.velocity), (pitch, velocity));
            assert!((note.start - start).abs() < 0.001, "{}", note.start - start);
            assert!((note.end - end).abs() < 0.001);
        }
        let pedals = song
            .commands
            .iter()
            .filter_map(|e| match e.command {
                crate::midi::Command::Controller {
                    controller: 64,
                    value,
                    ..
                } => Some((e.at, value)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(pedals.len(), 2);
        assert!((pedals[0].0 - 0.199).abs() < 0.001);
        assert!((pedals[1].0 - 0.681).abs() < 0.001);
    }
    #[test]
    fn quarter_quantization_exports_note_boundaries_on_beat_ticks() {
        let notes = [Note {
            channel: 0,
            source_channel: 0,
            pitch: 60,
            velocity: 100,
            start: 0.30,
            end: 0.80,
        }];
        let bytes = midi_bytes(&notes, Some(Quantization::Quarter)).unwrap();
        let song = crate::midi::parse(&bytes, "quantification noire").unwrap();
        assert_eq!(song.ppq, EXPORT_PPQ);
        assert_eq!(song.notes.len(), 1);
        assert!((song.notes[0].start - 0.5).abs() < 0.001);
        assert!((song.notes[0].end - 1.0).abs() < 0.001);
    }
    #[test]
    fn midi_format_roundtrips_with_existing_parser() {
        let notes = vec![
            Note {
                channel: 0,
                source_channel: 0,
                pitch: 60,
                velocity: 85,
                start: 0.,
                end: 1.,
            },
            Note {
                channel: 1,
                source_channel: 1,
                pitch: 64,
                velocity: 99,
                start: 0.,
                end: 0.25,
            },
        ];
        let bytes = midi_bytes(&notes, None).unwrap();
        let song = crate::midi::parse(&bytes, "Enregistrement").unwrap();
        assert_eq!(song.notes.len(), 2);
        let main = song.notes.iter().find(|note| note.pitch == 60).unwrap();
        assert_eq!(main.velocity, 85);
        assert_eq!(
            song.notes
                .iter()
                .find(|note| note.pitch == 64)
                .unwrap()
                .channel,
            1
        );
        assert!((main.end - 1.).abs() < 0.005);
        assert_eq!(song.ppq, FAITHFUL_PPQ);
    }
    #[test]
    fn quantized_notes_remain_positive_and_saved_file_is_non_destructive() {
        let notes = vec![Note {
            channel: 0,
            source_channel: 0,
            pitch: 60,
            velocity: 100,
            start: 0.12,
            end: 0.13,
        }];
        let bytes = midi_bytes(&notes, Some(Quantization::Sixteenth)).unwrap();
        let song = crate::midi::parse(&bytes, "Q").unwrap();
        assert!(song.notes[0].end > song.notes[0].start);
        let dir = std::env::temp_dir().join(format!("osynth-midi-save-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let events = notes_to_events(&notes).unwrap();
        let takes = takes_for(&notes);
        let first = save_to_directory(
            &events,
            &takes,
            "Mon enregistrement",
            Some(Quantization::Sixteenth),
            TEST_BPM,
            &dir,
        )
        .unwrap();
        let second = save_to_directory(
            &events,
            &takes,
            "Mon enregistrement",
            Some(Quantization::Sixteenth),
            TEST_BPM,
            &dir,
        )
        .unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), bytes);
        assert_eq!(fs::read(&second).unwrap(), bytes);
        assert_eq!(
            crate::midi::parse(&fs::read(&second).unwrap(), "copie")
                .unwrap()
                .notes
                .len(),
            1
        );
        assert!(safe_filename("../../").is_ok());
        assert!(safe_filename("").is_err());
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn recorder_handles_overlaps_key_repeats_and_stop_flush() {
        let mut rec = Recorder::default();
        rec.note_on(0, 60, 70);
        assert!(!rec.has_notes());
        rec.start();
        rec.note_on(0, 60, 70);
        rec.note_on(0, 60, 55);
        rec.note_on(17, 65, 90);
        rec.note_off(0, 60);
        rec.stop();
        assert_eq!(rec.result().unwrap().len(), 3);
        assert_eq!(rec.result().unwrap()[0].velocity, 70);
        assert_eq!(rec.result().unwrap()[1].velocity, 55);
        assert_eq!(rec.result().unwrap()[2].channel, 1);
        assert!(!rec.recording());
        rec.start();
        assert!(rec.result().is_err());
        rec.clear();
        assert!(!rec.has_notes());
    }

    #[test]
    fn recorder_exports_overlapping_repeated_attacks_on_the_same_key() {
        let mut recorder = Recorder::default();
        recorder.start();
        recorder.note_on(0, 60, 70);
        recorder.note_on(0, 60, 55);
        recorder.note_off(0, 60);
        recorder.note_off(0, 60);
        recorder.stop();

        let bytes = recorded_bytes(&recorder, None).unwrap();
        let song = crate::midi::parse(&bytes, "attaques superposées").unwrap();
        assert_eq!(song.notes.len(), 2);
        assert_eq!(
            song.notes
                .iter()
                .map(|note| note.velocity)
                .collect::<Vec<_>>(),
            vec![70, 55]
        );
        assert!(song.notes[0].start <= song.notes[0].end);
        assert!(song.notes[1].start <= song.notes[1].end);
    }

    #[test]
    fn faithful_multichannel_take_keeps_same_pitch_sources_and_percussion_independent() {
        let mut r = Recorder::default();
        r.start();
        let start = Instant::now() - Duration::from_secs(2);
        r.started = Some(start);
        for (ms, ch, pitch, v) in [
            (100, 17, 60, 37),
            (200, 18, 60, 92),
            (210, 32, 36, 110),
            (250, 17, 60, 0),
            (270, 32, 36, 0),
            (500, 18, 60, 0),
        ] {
            r.set_input_time(Some(start + Duration::from_millis(ms)));
            if v == 0 {
                r.note_off(ch, pitch);
            } else {
                r.note_on(ch, pitch, v);
            }
        }
        r.set_input_time(None);
        r.stop();
        let song = crate::midi::parse(&recorded_bytes(&r, None).unwrap(), "multi").unwrap();
        assert_eq!(song.notes.len(), 3);
        assert!(song.notes.iter().all(|n| n.track == 1));
        assert_eq!(
            song.notes
                .iter()
                .map(|n| (n.channel, n.pitch, n.velocity))
                .collect::<Vec<_>>(),
            vec![(0, 60, 37), (1, 60, 92), (9, 36, 110)]
        );
        assert!((song.notes[0].end - 0.25).abs() < 0.001);
        assert!((song.notes[1].end - 0.5).abs() < 0.001);
    }
    #[test]
    fn recorder_exports_controls_program_bend_and_both_aftertouch_messages() {
        let mut recorder = Recorder::default();
        recorder.start();
        recorder.controller(17, 64, 127);
        recorder.program(17, 40);
        recorder.pitch_bend(17, -8192);
        recorder.key_pressure(17, 60, 81);
        recorder.channel_pressure(17, 73);
        recorder.note_on(17, 60, 99);
        recorder.note_off(17, 60);
        recorder.stop();

        let bytes = recorded_bytes(&recorder, None).unwrap();
        let song = crate::midi::parse(&bytes, "commandes Free Play").unwrap();
        assert_eq!(song.notes.len(), 1);
        assert_eq!(song.notes[0].channel, 0);
        // The take track declares its instrument at delta 0, then carries the
        // take's own messages with their channel forced to the take channel.
        assert_eq!(song.commands.len(), 7);
        assert_eq!(
            song.commands
                .iter()
                .map(|event| event.command.clone())
                .collect::<Vec<_>>(),
            vec![
                crate::midi::Command::Program {
                    channel: 0,
                    program: 40,
                },
                crate::midi::Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127,
                },
                crate::midi::Command::Program {
                    channel: 0,
                    program: 40,
                },
                crate::midi::Command::PitchBend {
                    channel: 0,
                    value: -8192,
                },
                crate::midi::Command::KeyPressure {
                    channel: 0,
                    key: 60,
                    value: 81,
                },
                crate::midi::Command::ChannelPressure {
                    channel: 0,
                    value: 73,
                },
                crate::midi::Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 0
                },
            ]
        );
    }

    #[test]
    fn editing_track_program_and_color_affects_only_that_exported_lane() {
        let mut recorder = Recorder::default();
        recorder.start();
        recorder.program(17, 40);
        recorder.note_on(17, 60, 90);
        recorder.note_off(17, 60);
        recorder.stop();
        recorder.start();
        recorder.program(18, 41);
        recorder.note_on(18, 64, 85);
        recorder.note_off(18, 64);
        recorder.stop();

        assert!(recorder.set_track_program(0, 24));
        assert!(recorder.set_track_color(0, 5));
        assert_eq!(recorder.track_color(0), Some(5));
        let bytes = recorded_bytes(&recorder, None).unwrap();
        let song = crate::midi::parse(&bytes, "pistes Free Play modifiées").unwrap();
        assert!(song.commands.iter().any(|command| {
            command.track == 1
                && command.command
                    == crate::midi::Command::Program {
                        channel: 0,
                        program: 24,
                    }
        }));
        assert!(!song.commands.iter().any(|command| {
            command.track == 1
                && command.command
                    == crate::midi::Command::Program {
                        channel: 0,
                        program: 40,
                    }
        }));
        assert!(song.commands.iter().any(|command| {
            command.track == 2
                && command.command
                    == crate::midi::Command::Program {
                        channel: 1,
                        program: 41,
                    }
        }));
        assert_eq!(song.notes.len(), 2);
        assert_eq!(recorder.tracks(), vec![(0, 24, 5), (1, 41, 1)]);
    }

    #[test]
    fn explicit_track_program_override_survives_later_input_program_changes() {
        let mut recorder = Recorder::default();
        recorder.start();
        recorder.program(17, 40);
        recorder.note_on(17, 60, 90);
        assert!(recorder.set_track_program(0, 24));
        recorder.program(17, 41);
        recorder.note_on(17, 62, 90);
        recorder.note_off(17, 60);
        recorder.note_off(17, 62);
        recorder.stop();

        let bytes = recorded_bytes(&recorder, None).unwrap();
        let song = crate::midi::parse(&bytes, "override GM de piste").unwrap();
        let programs = song
            .commands
            .iter()
            .filter_map(|command| match command.command {
                crate::midi::Command::Program { channel, program } => Some((channel, program)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            programs,
            vec![(0, 24)],
            "override on the take's own channel"
        );
        assert_eq!(song.notes.len(), 2);
    }

    #[test]
    fn deleting_a_stopped_lane_removes_its_events_and_notes_only() {
        let mut recorder = Recorder::default();
        recorder.start();
        recorder.note_on(17, 60, 90);
        recorder.note_off(17, 60);
        recorder.stop();
        recorder.start();
        recorder.note_on(18, 64, 85);
        recorder.note_off(18, 64);
        assert!(!recorder.delete_track(0), "no deletion while recording");
        recorder.stop();

        assert!(recorder.delete_track(0));
        assert_eq!(recorder.track_count(), 1);
        assert!(recorder.notes.iter().all(|note| note.source_channel == 1));
        assert!(
            recorder
                .events()
                .iter()
                .all(|event| event.source_channel == 1)
        );
        let bytes = recorded_bytes(&recorder, None).unwrap();
        let song = crate::midi::parse(&bytes, "piste conservée").unwrap();
        assert_eq!(song.notes.len(), 1);
        assert_eq!(song.notes[0].pitch, 64);
        // Channels follow the position in the take list, so the surviving
        // take moves back to the first channel.
        assert_eq!(song.notes[0].channel, 0);
        // The freed slot is reused by the next take.
        assert!(recorder.start());
        recorder.note_on(17, 67, 80);
        recorder.note_off(17, 67);
        recorder.stop();
        assert_eq!(recorder.track_count(), 2);
    }

    #[test]
    fn recorded_bank_selects_keep_source_order_around_program_and_attack() {
        let mut recorder = Recorder::default();
        recorder.start();
        recorder.controller(17, 0, 2);
        recorder.controller(17, 32, 7);
        recorder.program(17, 40);
        recorder.note_on(17, 60, 96);
        recorder.controller(17, 0, 3);
        recorder.note_off(17, 60);
        recorder.stop();

        let bytes = recorded_bytes(&recorder, None).unwrap();
        let song = crate::midi::parse(&bytes, "banques enregistrées").unwrap();
        assert_eq!(
            song.commands.first().map(|event| event.command.clone()),
            Some(crate::midi::Command::Program {
                channel: 0,
                program: 40,
            }),
            "the take track declares its instrument at delta 0"
        );
        let commands = song.commands[1..].iter().collect::<Vec<_>>();
        assert_eq!(commands.len(), 4);
        assert!(matches!(
            commands[0].command,
            crate::midi::Command::Controller {
                channel: 0,
                controller: 0,
                value: 2
            }
        ));
        assert!(matches!(
            commands[1].command,
            crate::midi::Command::Controller {
                channel: 0,
                controller: 32,
                value: 7
            }
        ));
        assert!(matches!(
            commands[2].command,
            crate::midi::Command::Program {
                channel: 0,
                program: 40
            }
        ));
        assert!(matches!(
            commands[3].command,
            crate::midi::Command::Controller {
                channel: 0,
                controller: 0,
                value: 3
            }
        ));
        let attack = song.notes[0].source_order.unwrap().0;
        assert!(commands[2].source_order < Some(attack));
        assert!(Some(attack) < commands[3].source_order);
    }

    #[test]
    fn control_only_recordings_are_valid_smf_exports() {
        let mut recorder = Recorder::default();
        recorder.start();
        recorder.controller(0, 1, 42);
        recorder.stop();
        assert!(recorder.has_notes());
        assert!(recorder.result().unwrap().is_empty());
        let bytes = recorded_bytes(&recorder, None).unwrap();
        let song = crate::midi::parse(&bytes, "contrôle seulement").unwrap();
        assert!(song.notes.is_empty());
        assert!(song.commands.iter().any(|event| matches!(
            event.command,
            crate::midi::Command::Controller {
                channel: 0,
                controller: 1,
                value: 42,
            }
        )));
    }

    #[test]
    fn quantization_preserves_same_tick_source_order_for_controls_and_notes() {
        let mut recorder = Recorder::default();
        recorder.start();
        recorder.controller(0, 64, 127);
        recorder.note_on(0, 60, 100);
        recorder.controller(0, 64, 0);
        recorder.note_off(0, 60);
        recorder.stop();

        let bytes = recorded_bytes(&recorder, Some(Quantization::Sixteenth)).unwrap();
        let song = crate::midi::parse(&bytes, "ordre quantifié").unwrap();
        let commands = song
            .commands
            .iter()
            .filter(|event| matches!(event.command, crate::midi::Command::Controller { .. }))
            .map(|event| (event.source_order.unwrap(), event.command.clone()))
            .collect::<Vec<_>>();
        assert_eq!(commands.len(), 2);
        assert!(matches!(
            commands[0].1,
            crate::midi::Command::Controller {
                controller: 64,
                value: 127,
                ..
            }
        ));
        assert!(matches!(
            commands[1].1,
            crate::midi::Command::Controller {
                controller: 64,
                value: 0,
                ..
            }
        ));
        let note = &song.notes[0];
        let (note_on, note_off) = note.source_order.unwrap();
        assert!(commands[0].0 < note_on);
        assert!(note_on < commands[1].0);
        assert!(commands[1].0 < note_off.unwrap());
    }

    #[test]
    fn export_timing_follows_the_free_play_tempo() {
        // 24 PPQ and the selected BPM: one second is 24 * BPM / 60 ticks.
        assert_eq!(time_ticks(1., 120), 48);
        assert_eq!(time_ticks(1., 60), 24);
        assert_eq!(time_ticks(0.5, 125), 25);
        assert_eq!(time_ticks(0., 100), 0);
        assert_eq!(time_ticks(1., 0), 48);
    }

    #[test]
    fn quantization_snaps_attacks_and_keeps_one_grid_of_duration() {
        let mut recorder = Recorder::default();
        recorder.start();
        recorder.note_on(17, 60, 90);
        recorder.note_off(17, 60);
        recorder.stop();
        let mut events = recorder.events().to_vec();
        // A 3-tick attack and a 2-tick duration at 24 PPQ / 120 BPM.
        for event in &mut events {
            if event.status & 0xf0 == 0x90 {
                event.at = 3. / 48.;
            } else {
                event.at = 5. / 48.;
            }
        }
        let takes = recorder.takes();
        let bytes = encode_events(&events, &takes, Some(Quantization::Quarter), 120).unwrap();
        let song = crate::midi::parse(&bytes, "grille de 24").unwrap();
        assert_eq!(song.notes.len(), 1);
        assert!(
            (song.notes[0].start - 0.).abs() < 0.001,
            "attack snapped to 0"
        );
        assert!(
            (song.notes[0].end - 24. / 48.).abs() < 0.001,
            "duration raised to one grid of 24 ticks"
        );
    }
}

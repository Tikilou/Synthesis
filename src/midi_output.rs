// SPDX-License-Identifier: AGPL-3.0-only
//! Hardware MIDI output (ALSA sequencer). FluidSynth remains independent.
//! External destinations are selected by stable client/port names rather
//! than volatile ALSA numeric client IDs.
use alsa::{
    Direction,
    seq::{
        Addr, ClientIter, EvCtrl, EvNote, Event, EventType, PortCap, PortIter, PortSubscribe,
        PortSubscribeIter, PortType, QuerySubsType, Seq,
    },
};
#[cfg(test)]
use std::fs;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    ffi::CString,
    io,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

const MAX_SETTINGS_BYTES: u64 = 64 * 1024;
const MAX_SAVED_PROFILES: usize = 48;
const MAX_ACTIVE_OUTPUTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutputProfile {
    lights_channel: Option<u8>,
    light_protocol: Option<i8>,
    forced_channel: Option<u8>,
    tuning_hz: Option<u16>,
    metronome: bool,
    velocity_percent: u16,
    user_notes: bool,
    background_notes: bool,
    percussion: bool,
}
impl Default for OutputProfile {
    fn default() -> Self {
        Self {
            lights_channel: None,
            light_protocol: None,
            forced_channel: None,
            tuning_hz: None,
            metronome: true,
            velocity_percent: 100,
            user_notes: true,
            background_notes: true,
            percussion: true,
        }
    }
}
impl OutputProfile {
    fn valid(self) -> bool {
        (!matches!(self.light_protocol, Some(-3 | -2))
            || (!self.user_notes
                && !self.background_notes
                && !self.percussion
                && !self.metronome
                && self.forced_channel.is_none()
                && self.tuning_hz.is_none()))
            && self.lights_channel.is_none_or(|c| c < 16)
            && self
                .light_protocol
                .is_none_or(|p| matches!(p, -5..=-2) && self.lights_channel.is_none())
            && self
                .forced_channel
                .is_none_or(|c| c < 16 && Some(c) != self.lights_channel)
            && self.tuning_hz.is_none_or(valid_tuning_hz)
            && (1..=200).contains(&self.velocity_percent)
    }
    fn decode(raw: &str) -> Option<Self> {
        let mut fields = raw.split(',');
        let lights_channel = match fields.next()? {
            "-" => None,
            s => Some(s.parse::<u8>().ok()?),
        };
        let profile = Self {
            lights_channel,
            metronome: fields.next()?.parse().ok()?,
            velocity_percent: crate::native_midi_endpoint::stored_velocity(
                fields.next()?.parse().ok()?,
            )?,
            user_notes: fields.next()?.parse().ok()?,
            background_notes: fields.next()?.parse().ok()?,
            percussion: fields.next()?.parse().ok()?,
            forced_channel: match fields.next() {
                None | Some("-") => None,
                Some(s) => Some(s.parse().ok()?),
            },
            light_protocol: match fields.next() {
                None | Some("-") => None,
                Some(s) => Some(s.parse().ok()?),
            },
            tuning_hz: match fields.next() {
                None | Some("-") => None,
                Some(s) => Some(s.parse().ok()?),
            },
        };
        (fields.next().is_none() && profile.valid()).then_some(profile)
    }
    fn encode(self) -> String {
        format!(
            "{},{},{},{},{},{},{},{},{}",
            self.lights_channel.map_or("-".into(), |c| c.to_string()),
            self.metronome,
            self.velocity_percent,
            self.user_notes,
            self.background_notes,
            self.percussion,
            self.forced_channel.map_or("-".into(), |c| c.to_string()),
            self.light_protocol.map_or("-".into(), |c| c.to_string()),
            self.tuning_hz.map_or("-".into(), |v| v.to_string())
        )
    }
}
fn valid_tuning_hz(hz: u16) -> bool {
    (5..=20000).contains(&hz)
        && crate::native_midi_endpoint::Tuning::from_frequency(i64::from(hz)).wire_valid()
}
fn valid_device_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 512 && !name.chars().any(char::is_control)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub selected: Option<String>,
    pub local_audio: bool,
    pub lights_channel: Option<u8>,
    pub light_protocol: Option<i8>,
    pub forced_channel: Option<u8>,
    pub tuning_hz: Option<u16>,
    pub metronome: bool,
    /// External output attack gain, separate from local synthesis and LEDs.
    pub velocity_percent: u16,
    pub user_notes: bool,
    pub background_notes: bool,
    pub percussion: bool,
    pub(crate) profiles: BTreeMap<String, OutputProfile>,
    pub(crate) additional: BTreeSet<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            selected: None,
            local_audio: true,
            lights_channel: None,
            light_protocol: None,
            forced_channel: None,
            tuning_hz: None,
            metronome: true,
            velocity_percent: 100,
            user_notes: true,
            background_notes: true,
            percussion: true,
            profiles: Default::default(),
            additional: Default::default(),
        }
    }
}
impl Settings {
    pub fn default_path() -> PathBuf {
        crate::history::History::default_path().with_file_name("midi_output.tsv")
    }
    pub fn load(path: &std::path::Path) -> Self {
        crate::persistence::load_value(path, MAX_SETTINGS_BYTES, Self::decode)
    }
    fn decode(data: &str) -> Option<Self> {
        let mut settings = Self::default();
        let mut lines = data.lines();
        if lines.next()? != "OMOUT1" {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        for line in lines {
            let (key, val) = line.split_once('\t')?;
            if !seen.insert(key) {
                return None;
            }
            match key {
                "device" if val.len() <= 512 && val.chars().all(|c| !c.is_control()) => {
                    settings.selected = (!val.is_empty()).then(|| val.to_owned());
                }
                "local" => settings.local_audio = val.parse().ok()?,
                "lights" => {
                    settings.lights_channel = match val {
                        "-" => None,
                        _ => Some(val.parse::<u8>().ok().filter(|v| *v < 16)?),
                    }
                }
                "light_protocol" => {
                    settings.light_protocol = match val {
                        "-" => None,
                        _ => Some(val.parse::<i8>().ok().filter(|p| matches!(p, -5..=-2))?),
                    }
                }
                "tuning_hz" => {
                    settings.tuning_hz = match val {
                        "-" => None,
                        _ => Some(val.parse::<u16>().ok().filter(|hz| valid_tuning_hz(*hz))?),
                    }
                }
                "forced_channel" => {
                    settings.forced_channel = match val {
                        "-" => None,
                        _ => Some(val.parse::<u8>().ok().filter(|c| *c < 16)?),
                    }
                }
                "metronome" => settings.metronome = val.parse().ok()?,
                "user_notes" => settings.user_notes = val.parse().ok()?,
                "background_notes" => settings.background_notes = val.parse().ok()?,
                "percussion" => settings.percussion = val.parse().ok()?,
                "velocity" => {
                    // Migrate the port's former zero setting without losing the tuple.
                    settings.velocity_percent =
                        crate::native_midi_endpoint::stored_velocity(val.parse::<u16>().ok()?)?
                }
                key if key.starts_with("active:") => {
                    let encoded = key.strip_prefix("active:")?;
                    if encoded.len() > 1024
                        || val != "true"
                        || settings.additional.len() >= MAX_ACTIVE_OUTPUTS - 1
                    {
                        return None;
                    }
                    let name = crate::persistence::decode_hex(encoded)?;
                    if !valid_device_name(&name) || !settings.additional.insert(name) {
                        return None;
                    }
                }
                key if key.starts_with("profile:") => {
                    let encoded = key.strip_prefix("profile:")?;
                    if encoded.len() > 1024 || settings.profiles.len() >= MAX_SAVED_PROFILES {
                        return None;
                    }
                    let name = crate::persistence::decode_hex(encoded)?;
                    if !valid_device_name(&name)
                        || settings
                            .profiles
                            .insert(name, OutputProfile::decode(val)?)
                            .is_some()
                    {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        if settings
            .selected
            .as_ref()
            .is_some_and(|n| settings.profiles.contains_key(n))
        {
            return None;
        }
        if !settings.valid_active() || !settings.profile().valid() {
            return None;
        }
        Some(settings)
    }
    fn valid_active(&self) -> bool {
        self.additional.len() < MAX_ACTIVE_OUTPUTS
            && (self.additional.is_empty() || self.selected.is_some())
            && self
                .additional
                .iter()
                .all(|n| valid_device_name(n) && self.selected.as_ref() != Some(n))
    }
    pub(crate) fn heap_bytes(&self) -> usize {
        self.selected
            .as_ref()
            .map_or(0, String::capacity)
            .saturating_add(
                self.profiles
                    .keys()
                    .map(|k| k.capacity().saturating_add(128))
                    .sum::<usize>(),
            )
            .saturating_add(
                self.additional
                    .iter()
                    .map(|k| k.capacity().saturating_add(128))
                    .sum::<usize>(),
            )
    }
    pub(crate) fn active_names(&self) -> BTreeSet<String> {
        self.selected
            .iter()
            .cloned()
            .chain(self.additional.iter().cloned())
            .collect()
    }
    pub(crate) fn is_enabled(&self, name: &str) -> bool {
        self.selected.as_deref() == Some(name) || self.additional.contains(name)
    }
    fn endpoint_profile(&self, name: &str) -> OutputProfile {
        if self.selected.as_deref() == Some(name) {
            self.profile()
        } else {
            self.profiles.get(name).copied().unwrap_or_default()
        }
    }
    pub(crate) fn collapses_song_channels(&self) -> bool {
        self.active_names().iter().any(|n| {
            let p = self.endpoint_profile(n);
            p.background_notes && p.forced_channel.is_some()
        })
    }
    pub(crate) fn has_musical_output(&self) -> bool {
        self.active_names().iter().any(|n| {
            let p = self.endpoint_profile(n);
            p.user_notes || p.background_notes || p.percussion || p.metronome
        })
    }
    pub(crate) fn has_connected_musical_output(&self, connected: &BTreeSet<String>) -> bool {
        self.active_names().intersection(connected).any(|n| {
            let p = self.endpoint_profile(n);
            p.user_notes || p.background_notes || p.percussion || p.metronome
        })
    }
    pub(crate) fn has_lighting(&self) -> bool {
        self.active_names().iter().any(|n| {
            let p = self.endpoint_profile(n);
            p.lights_channel.is_some() || p.light_protocol.is_some()
        })
    }
    // Keep editor focus separate from the other enabled endpoints.
    pub(crate) fn enable_focus(&mut self, name: String) -> io::Result<()> {
        let mut next = self.clone();
        let old = next.selected.clone();
        next.additional.remove(&name);
        next.select_device(Some(name))?;
        if let Some(old) = old.filter(|n| next.selected.as_ref() != Some(n)) {
            next.additional.insert(old);
        }
        if !next.valid_active() {
            return Err(io::Error::other("Maximum de huit sorties MIDI actives"));
        }
        *self = next;
        Ok(())
    }
    pub(crate) fn disable_device(&mut self, name: &str) -> io::Result<()> {
        let mut next = self.clone();
        if next.selected.as_deref() == Some(name) {
            let focus = next.additional.pop_first();
            next.select_device(focus)?;
        } else {
            next.additional.remove(name);
        }
        *self = next;
        Ok(())
    }
    pub(crate) fn disable_all(&mut self) -> io::Result<()> {
        let mut next = self.clone();
        next.additional.clear();
        next.select_device(None)?;
        *self = next;
        Ok(())
    }
    fn profile(&self) -> OutputProfile {
        OutputProfile {
            lights_channel: self.lights_channel,
            light_protocol: self.light_protocol,
            forced_channel: self.forced_channel,
            tuning_hz: self.tuning_hz,
            metronome: self.metronome,
            velocity_percent: self.velocity_percent,
            user_notes: self.user_notes,
            background_notes: self.background_notes,
            percussion: self.percussion,
        }
    }
    /// Move the active profile into the inactive map and restore the
    /// selected destination's own preferences. No file or device I/O.
    pub(crate) fn select_device(&mut self, selected: Option<String>) -> io::Result<()> {
        if self.selected == selected {
            return Ok(());
        }
        if selected.as_deref().is_some_and(|n| !valid_device_name(n)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Nom de sortie MIDI invalide",
            ));
        }
        let mut profiles = self.profiles.clone();
        let next = selected
            .as_ref()
            .and_then(|n| profiles.remove(n))
            .unwrap_or_default();
        if let Some(old) = &self.selected {
            let profile = self.profile();
            if profile != OutputProfile::default() {
                profiles.insert(old.clone(), profile);
            }
        }
        if profiles.len() > MAX_SAVED_PROFILES {
            return Err(io::Error::other(
                "Limite de profils de sorties MIDI atteinte",
            ));
        }
        self.selected = selected;
        self.profiles = profiles;
        self.lights_channel = next.lights_channel;
        self.light_protocol = next.light_protocol;
        self.forced_channel = next.forced_channel;
        self.tuning_hz = next.tuning_hz;
        self.metronome = next.metronome;
        self.velocity_percent = next.velocity_percent;
        self.user_notes = next.user_notes;
        self.background_notes = next.background_notes;
        self.percussion = next.percussion;
        Ok(())
    }
    fn encode(&self) -> io::Result<String> {
        if self.selected.as_ref().is_some_and(|name| {
            name.is_empty() || name.len() > 512 || name.chars().any(char::is_control)
        }) || !self.profile().valid()
            || !self.valid_active()
            || self.profiles.len() > MAX_SAVED_PROFILES
            || self.profiles.iter().any(|(name, profile)| {
                !valid_device_name(name) || !profile.valid() || self.selected.as_ref() == Some(name)
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid MIDI output preferences",
            ));
        }
        let mut encoded = format!(
            "OMOUT1\ndevice\t{}\nlocal\t{}\nlights\t{}\nmetronome\t{}\nvelocity\t{}\nuser_notes\t{}\nbackground_notes\t{}\npercussion\t{}\nforced_channel\t{}\nlight_protocol\t{}\ntuning_hz\t{}\n",
            self.selected.as_deref().unwrap_or(""),
            self.local_audio,
            self.lights_channel.map_or("-".into(), |ch| ch.to_string()),
            self.metronome,
            self.velocity_percent,
            self.user_notes,
            self.background_notes,
            self.percussion,
            self.forced_channel.map_or("-".into(), |c| c.to_string()),
            self.light_protocol.map_or("-".into(), |c| c.to_string()),
            self.tuning_hz.map_or("-".into(), |v| v.to_string())
        );
        use std::fmt::Write as _;
        for (name, profile) in &self.profiles {
            let hex: String = name.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
            writeln!(encoded, "profile:{hex}\t{}", profile.encode()).expect("String write");
        }
        for name in &self.additional {
            let hex: String = name.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
            writeln!(encoded, "active:{hex}\ttrue").expect("String write");
        }
        if encoded.len() as u64 > MAX_SETTINGS_BYTES {
            return Err(io::Error::other("Profils de sortie MIDI trop volumineux"));
        }
        Ok(encoded)
    }

    /// An explicit selection is a write of the whole routing tuple, even
    /// when the user reselects the same device to retry a failed save.
    pub fn save_selection(&self, path: &std::path::Path, previous: &Self) -> io::Result<()> {
        crate::persistence::update_value(path, MAX_SETTINGS_BYTES, Self::decode, |stored: &mut Self| {
            if stored != previous && stored != self {
                return Err(io::Error::other("Configuration MIDI modifiée dans une autre fenêtre ; rouvrir les paramètres après redémarrage de la fenêtre."));
            }
            *stored = self.clone();
            Ok(())
        }, Self::encode).map(|_| ())
    }
    #[cfg(test)]
    fn save(&self, path: &std::path::Path) -> io::Result<()> {
        self.save_selection(path, &Self::load(path))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    pub name: String,
    pub addr: Addr,
}
fn ports(seq: &Seq) -> Vec<Port> {
    let own = seq.client_id().unwrap_or(-1);
    let mut found = Vec::new();
    for client in ClientIter::new(seq) {
        let id = client.get_client();
        if id == 0
            || id == own
            || client
                .get_name()
                .unwrap_or("")
                .starts_with("OpenSynthesia ")
        {
            continue;
        }
        for port in PortIter::new(seq, id) {
            if !port
                .get_capability()
                .contains(PortCap::WRITE | PortCap::SUBS_WRITE)
            {
                continue;
            }
            if !port
                .get_type()
                .intersects(PortType::MIDI_GENERIC | PortType::MIDI_GM | PortType::SYNTHESIZER)
            {
                continue;
            }
            let name = format!(
                "{} / {}",
                client.get_name().unwrap_or("Client MIDI"),
                port.get_name().unwrap_or("Port MIDI")
            );
            found.push(Port {
                name,
                addr: Addr {
                    client: id,
                    port: port.get_port(),
                },
            });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name).then(a.addr.client.cmp(&b.addr.client)));
    found
}
pub(crate) fn available_from_seq(seq: &Seq) -> Vec<String> {
    ports(seq).into_iter().map(|p| p.name).collect()
}
pub fn available() -> Vec<String> {
    Seq::open(None, Some(Direction::Playback), true)
        .map_or_else(|_| Vec::new(), |seq| available_from_seq(&seq))
}
#[derive(Clone, Debug)]
struct OutputFault {
    errno: i32,
    message: String,
}
impl OutputFault {
    fn transient(&self) -> bool {
        matches!(self.errno, libc::EAGAIN | libc::EINTR | libc::ENOSPC)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum AuxSource {
    Live(u8),
    Score,
    PartPreview,
    Metronome,
    Test,
}

// Keep historical ownership until an acknowledged all-off. Released
// voices may still be held by a channel pedal even after NoteOff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChannelUse {
    Unused,
    Live(u8),
    Shared,
}
impl ChannelUse {
    fn observe(self, lane: Option<u8>) -> Self {
        match (self, lane) {
            (Self::Unused, Some(lane)) => Self::Live(lane),
            (Self::Live(old), Some(lane)) if old == lane => self,
            _ => Self::Shared,
        }
    }
}

pub struct Router {
    seq: Seq,
    port: i32,
    target: Addr,
    source: Addr,
    target_name: String,
    armed: Cell<bool>,
    fault: RefCell<Option<OutputFault>>,
    fault_reported: bool,
    cleanup_attempts: u8,
    cleanup_after: Option<Instant>,
    retry_deadline: Rc<Cell<Option<Instant>>>,
    held: std::collections::BTreeMap<(u8, u8), usize>,
    aux_held: std::collections::BTreeMap<(AuxSource, u8, u8), usize>,
    part_preview_channel: Option<u8>,
    part_preview_previous_program: Option<u8>,
    part_preview_previous_volume: Option<u8>,
    channel_volumes: Cell<[Option<u8>; 16]>,
    channel_programs: Cell<[Option<u8>; 16]>,
    // Physical-channel ownership of explicitly submitted CC66/69. Keep
    // uncertain pedal-down attempts until an accepted release or reset.
    extra_pedals: Cell<[u16; 2]>,
    sustain_pedals: Cell<u16>,
    channel_use: Cell<[ChannelUse; 16]>,
    // Session-wide user-note channel, subordinate to the device override.
    player_channel: Option<u8>,
    lights: std::collections::BTreeSet<u8>,
    advanced_lights: crate::native_midi_routing::LightingFrame,
    lighting_dirty: bool,
    lights_channel: Option<u8>,
    light_protocol: Option<i8>,
    forced_channel: Option<u8>,
    tuning_hz: Option<u16>,
    velocity_percent: u16,
    metronome: bool,
    user_notes: bool,
    background_notes: bool,
    percussion: bool,
}
fn release_count(held: &mut std::collections::BTreeMap<(u8, u8), usize>, key: (u8, u8)) -> bool {
    match held.get_mut(&key) {
        Some(count) if *count > 1 => {
            *count -= 1;
            false
        }
        // Keep the last voice until its release has actually been sent.
        Some(_) | None => true,
    }
}
fn framed_sysex(status: u8, data: &[u8]) -> Option<Vec<u8>> {
    match (status, data.first(), data.last()) {
        (0xf0, _, Some(0xf7)) => {
            let mut message = Vec::with_capacity(data.len() + 1);
            message.push(0xf0);
            message.extend_from_slice(data);
            Some(message)
        }
        (0xf7, Some(0xf0), Some(0xf7)) => Some(data.to_vec()),
        // An SMF may split one SysEx packet over F0/F7 events. The parser
        // assembles these first; never emit an incomplete frame here.
        _ => None,
    }
}
impl Router {
    pub fn open(settings: &Settings) -> Result<Option<Self>, String> {
        if !settings.profile().valid() {
            return Err("Profil de sortie MIDI invalide (vélocité, canal ou éclairage)".into());
        }
        let Some(name) = settings.selected.as_deref() else {
            return Ok(None);
        };
        let seq = Seq::open(None, Some(Direction::Playback), true).map_err(|e| e.to_string())?;
        seq.set_client_name(&CString::new("OpenSynthesia MIDI Output").unwrap())
            .map_err(|e| e.to_string())?;
        let port = seq
            .create_simple_port(
                &CString::new("Output").unwrap(),
                PortCap::READ,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .map_err(|e| e.to_string())?;
        let mut matches = ports(&seq).into_iter().filter(|p| p.name == name);
        let destination = matches
            .next()
            .ok_or_else(|| format!("Sortie MIDI déconnectée : {name}"))?;
        if matches.next().is_some() {
            return Err(format!("Nom de sortie MIDI ambigu : {name}"));
        }
        // A kernel subscription is removed automatically on destination
        // deletion. Never send by a bare numeric address that ALSA can reuse.
        // Only the owner can subscribe this READ (not SUBS_READ) source.
        let source = Addr {
            client: seq.client_id().map_err(|e| e.to_string())?,
            port,
        };
        let subscription = PortSubscribe::empty().map_err(|e| e.to_string())?;
        subscription.set_sender(source);
        subscription.set_dest(destination.addr);
        seq.subscribe_port(&subscription)
            .map_err(|e| e.to_string())?;
        Ok(Some(Self {
            seq,
            port,
            target: destination.addr,
            source,
            target_name: destination.name,
            armed: Cell::new(false),
            fault: RefCell::new(None),
            fault_reported: false,
            cleanup_attempts: 0,
            cleanup_after: None,
            retry_deadline: Rc::new(Cell::new(None)),
            held: Default::default(),
            aux_held: Default::default(),
            part_preview_channel: None,
            part_preview_previous_program: None,
            part_preview_previous_volume: None,
            channel_volumes: Cell::new([None; 16]),
            channel_programs: Cell::new([None; 16]),
            extra_pedals: Cell::new([0; 2]),
            sustain_pedals: Cell::new(0),
            channel_use: Cell::new([ChannelUse::Unused; 16]),
            player_channel: None,
            lights: Default::default(),
            advanced_lights: Default::default(),
            lighting_dirty: true,
            lights_channel: settings.lights_channel,
            light_protocol: settings.light_protocol,
            forced_channel: settings.forced_channel,
            tuning_hz: settings.tuning_hz,
            velocity_percent: settings.velocity_percent,
            metronome: settings.metronome,
            user_notes: settings.user_notes,
            background_notes: settings.background_notes,
            percussion: settings.percussion,
        }))
    }
    // One bounded retry budget per worker iteration, not per event.
    // Preserve event order; a transient error during a reset burst should
    // not permanently disconnect a destination that is draining normally.
    pub(crate) fn begin_cycle(&self) {
        self.retry_deadline.set(None);
    }
    fn emit_direct<'a>(&self, mut ev: Event<'a>, allow_retry: bool) -> Result<(), OutputFault> {
        ev.set_source(self.port);
        ev.set_subs();
        ev.set_direct();
        loop {
            if !self.same_destination() {
                let fault = OutputFault {
                    errno: libc::ENODEV,
                    message: "Abonnement MIDI perdu ou destination modifiée".into(),
                };
                let mut first = self.fault.borrow_mut();
                if first.is_none() {
                    *first = Some(fault.clone());
                }
                return Err(fault);
            }
            self.armed.set(true);
            let error = match self.seq.event_output_direct(&mut ev) {
                Ok(_) => return Ok(()),
                Err(error) => error,
            };
            let fault = OutputFault {
                errno: error.errno(),
                message: error.to_string(),
            };
            if allow_retry && fault.transient() {
                let now = Instant::now();
                let deadline = self.retry_deadline.get().unwrap_or_else(|| {
                    let deadline = now + Duration::from_millis(25);
                    self.retry_deadline.set(Some(deadline));
                    deadline
                });
                if now < deadline {
                    std::thread::sleep(
                        deadline
                            .saturating_duration_since(now)
                            .min(Duration::from_millis(1)),
                    );
                    continue;
                }
            }
            let mut first = self.fault.borrow_mut();
            if first.is_none() {
                *first = Some(fault.clone());
            }
            return Err(fault);
        }
    }
    fn emit<'a>(&self, ev: Event<'a>) -> Result<(), OutputFault> {
        // Never continue sending attacks or configuration changes after
        // a failed event. Only the cleanup path can bypass this latch.
        if let Some(fault) = self.fault.borrow().clone() {
            return Err(fault);
        }
        self.emit_direct(ev, true)
    }
    fn same_destination(&self) -> bool {
        let mut subs = PortSubscribeIter::new(&self.seq, self.source, QuerySubsType::READ);
        if !subs.next().is_some_and(|s| s.get_dest() == self.target) || subs.next().is_some() {
            return false;
        }
        let Ok(client) = self.seq.get_any_client_info(self.target.client) else {
            return false;
        };
        let Ok(port) = self.seq.get_any_port_info(self.target) else {
            return false;
        };
        format!(
            "{} / {}",
            client.get_name().unwrap_or("Client MIDI"),
            port.get_name().unwrap_or("Port MIDI")
        ) == self.target_name
    }
    /// Report the first fault once, and retry silence only for transient
    /// failures and a still identifiable destination. A fault on the same
    /// endpoint requires explicit reselection; a lost subscription may
    /// reconnect to its uniquely recognized replacement.
    pub(crate) fn faulted(&self) -> bool {
        self.fault.borrow().is_some()
    }
    pub(crate) fn poll_fault(&mut self, now: Instant) -> Option<String> {
        let fault = self.fault.borrow().clone()?;
        if self.cleanup_attempts == 0 || self.cleanup_after.is_some_and(|at| now >= at) {
            self.cleanup_attempts += 1;
            let clean = !self.armed.get() || self.same_destination() && self.silence(true);
            self.cleanup_after = (!clean && fault.transient() && self.cleanup_attempts < 4)
                .then_some(now + Duration::from_millis(100));
        }
        if self.fault_reported {
            return None;
        }
        self.fault_reported = true;
        let action = if self.same_destination() {
            "sélectionnez de nouveau la sortie"
        } else {
            "reconnexion automatique lors du retour du périphérique"
        };
        Some(format!(
            "Sortie MIDI interrompue ({}) : {} ; {action}. Remise en silence tentée, état matériel non garanti.",
            self.target_name, fault.message
        ))
    }
    pub(crate) fn dedicated_lighting(&self) -> bool {
        matches!(self.light_protocol, Some(-3 | -2))
    }
    pub(crate) fn accepts_user_notes(&self) -> bool {
        self.user_notes
    }
    pub(crate) fn accepts_song_channel(&self, channel: u8) -> bool {
        crate::native_midi_routing::song_channel_enabled(
            self.mapped_channel(channel),
            self.background_notes,
            self.percussion,
        )
    }
    pub(crate) fn mapped_channel(&self, channel: u8) -> u8 {
        if channel < 16 {
            self.forced_channel.unwrap_or(channel)
        } else {
            channel
        }
    }
    pub(crate) fn mapped_live_channel(&self, channel: u8) -> u8 {
        if channel < 16 {
            self.mapped_channel(self.player_channel.unwrap_or(channel))
        } else {
            channel
        }
    }
    fn mapped_aux_channel(&self, source: AuxSource, channel: u8) -> u8 {
        if matches!(source, AuxSource::Live(_)) {
            self.mapped_live_channel(channel)
        } else {
            self.mapped_channel(channel)
        }
    }
    fn can_cycle_player_channel(&self) -> bool {
        !self
            .aux_held
            .keys()
            .any(|(source, _, _)| matches!(source, AuxSource::Live(_)))
            && self.sustain_pedals.get() == 0
            && self.extra_pedals.get() == [0; 2]
    }
    fn observe_channel(&self, physical: u8, lane: Option<u8>) {
        if physical < 16 && !self.faulted() {
            let mut uses = self.channel_use.get();
            uses[usize::from(physical)] = uses[usize::from(physical)].observe(lane);
            self.channel_use.set(uses);
        }
    }
    pub(crate) fn observe_live(&self, lane: u8, channel: u8) {
        if self.user_notes {
            self.observe_channel(self.mapped_live_channel(channel), Some(lane));
        }
    }
    /// Live keyboards and metronome must release only their own admitted
    /// attacks, especially after a seek or device reconfiguration.
    pub(crate) fn aux_on(&mut self, source: AuxSource, channel: u8, pitch: u8, velocity: u8) {
        if self.dedicated_lighting() || channel >= 16 || pitch > 127 || velocity > 127 {
            return;
        }
        if velocity == 0 {
            self.aux_off(source, channel, pitch);
            return;
        }
        if matches!(source, AuxSource::Live(_)) && !self.user_notes {
            return;
        }
        let physical = self.mapped_aux_channel(source, channel);
        if self.lights_channel == Some(physical) {
            if !self.lights.is_empty() {
                self.set_lights(&BTreeSet::new());
            }
            self.lighting_dirty = true;
        }
        self.observe_channel(
            physical,
            match source {
                AuxSource::Live(lane) => Some(lane),
                _ => None,
            },
        );
        if self.emit_attack(
            physical,
            pitch,
            crate::native_midi_routing::scale_attack_velocity(velocity, self.velocity_percent),
        ) {
            let count = self.aux_held.entry((source, channel, pitch)).or_default();
            *count = count.saturating_add(1);
        }
    }
    /// Replay a released live note after the caller has restored CC64.
    /// Never consume another owner's active physical voice or a lighting key.
    pub(crate) fn restore_live_tail(&mut self, lane: u8, channel: u8, pitch: u8, velocity: u8) {
        let physical = self.mapped_live_channel(channel);
        if !self.user_notes
            || physical >= 16
            || physical == 9
            || self.lights_channel == Some(physical)
            || self.held.contains_key(&(physical, pitch))
            || self.faulted()
            || self.channel_use.get()[usize::from(physical)] != ChannelUse::Live(lane)
            || self.sustain_pedals.get() & (1u16 << physical) == 0
        {
            return;
        }
        self.aux_on(AuxSource::Live(lane), channel, pitch, velocity);
        self.aux_off(AuxSource::Live(lane), channel, pitch);
    }
    pub(crate) fn aux_off(&mut self, source: AuxSource, channel: u8, pitch: u8) {
        let key = (source, channel, pitch);
        if !self.aux_held.contains_key(&key) || self.faulted() {
            return;
        }
        let physical = self.mapped_aux_channel(source, channel);
        if self.lights_channel == Some(physical) {
            self.lighting_dirty = true;
        }
        self.note_off(physical, pitch);
        if !self.faulted()
            && let Some(count) = self.aux_held.get_mut(&key)
        {
            *count -= 1;
            if *count == 0 {
                self.aux_held.remove(&key);
            }
        }
    }
    pub fn note_on(&mut self, channel: u8, pitch: u8, velocity: u8) {
        if self.dedicated_lighting() || channel >= 16 || pitch > 127 || velocity > 127 {
            return;
        }
        if velocity == 0 {
            self.note_off(channel, pitch);
            return;
        }
        self.observe_channel(channel, None);
        self.emit_attack(
            channel,
            pitch,
            crate::native_midi_routing::scale_attack_velocity(velocity, self.velocity_percent),
        );
    }
    fn emit_attack(&mut self, channel: u8, pitch: u8, velocity: u8) -> bool {
        let ev = Event::new(
            EventType::Noteon,
            &EvNote {
                channel,
                note: pitch,
                velocity,
                ..Default::default()
            },
        );
        if self.emit(ev).is_ok() {
            self.held
                .entry((channel, pitch))
                .and_modify(|count| *count = count.saturating_add(1))
                .or_insert(1);
            true
        } else {
            false
        }
    }
    pub fn note_off(&mut self, channel: u8, pitch: u8) {
        if self.dedicated_lighting() || channel >= 16 || pitch > 127 {
            return;
        }
        if !release_count(&mut self.held, (channel, pitch)) {
            return;
        }
        let ev = Event::new(
            EventType::Noteoff,
            &EvNote {
                channel,
                note: pitch,
                velocity: 0,
                ..Default::default()
            },
        );
        if self.emit(ev).is_ok() {
            self.held.remove(&(channel, pitch));
        }
    }
    /// Only explicit opt-in; never emit the internal FF queue marker
    /// or change local-control state. Reserve percussion and LED channels.
    pub(crate) fn apply_tuning(&self) {
        if self.dedicated_lighting() {
            return;
        }
        if let Some(controls) = self.tuning_hz.and_then(|hz| {
            crate::native_midi_endpoint::Tuning::from_frequency(i64::from(hz)).controls()
        }) {
            for c in 0..16 {
                if c == 9 || self.lights_channel == Some(c) {
                    continue;
                }
                for (n, v) in controls {
                    self.controller(c, n, v);
                }
            }
        }
    }
    pub fn program(&self, channel: u8, program: u8) {
        if self.dedicated_lighting() {
            return;
        }
        if channel < 16
            && program < 128
            && self
                .emit(Event::new(
                    EventType::Pgmchange,
                    &EvCtrl {
                        channel,
                        value: i32::from(program),
                        ..Default::default()
                    },
                ))
                .is_ok()
        {
            let mut programs = self.channel_programs.get();
            programs[usize::from(channel)] = Some(program);
            self.channel_programs.set(programs);
        }
    }
    fn extra_pedal_index(controller: u8) -> Option<usize> {
        match controller {
            66 => Some(0),
            69 => Some(1),
            _ => None,
        }
    }
    fn clear_extra_pedal(&self, channel: u8, index: usize) {
        let mut state = self.extra_pedals.get();
        state[index] &= !(1u16 << channel);
        self.extra_pedals.set(state);
    }
    pub fn controller(&self, channel: u8, controller: u8, value: u8) {
        if self.dedicated_lighting() {
            return;
        }
        // A non-live pedal activation may keep unrelated score or
        // device-test voices sounding on this channel.
        if matches!(controller, 64 | 66 | 69) && (64..128).contains(&value) {
            self.observe_channel(channel, None);
        }
        self.send_controller(channel, controller, value);
    }
    pub(crate) fn live_controller(&self, lane: u8, channel: u8, controller: u8, value: u8) {
        if !self.user_notes || controller >= 128 || value >= 128 {
            return;
        }
        self.observe_live(lane, channel);
        self.send_controller(self.mapped_live_channel(channel), controller, value);
    }
    fn send_controller(&self, channel: u8, controller: u8, value: u8) {
        if self.dedicated_lighting() {
            return;
        }
        if channel < 16 && controller < 128 && value < 128 {
            let pedal = Self::extra_pedal_index(controller);
            if controller == 64 && value >= 64 && !self.faulted() {
                self.sustain_pedals
                    .set(self.sustain_pedals.get() | (1u16 << channel));
            }
            // An already latched fault prevents submission altogether.
            if let Some(i) = pedal.filter(|_| value >= 64 && !self.faulted()) {
                let mut state = self.extra_pedals.get();
                state[i] |= 1u16 << channel;
                self.extra_pedals.set(state);
            }
            let accepted = self
                .emit(Event::new(
                    EventType::Controller,
                    &EvCtrl {
                        channel,
                        param: u32::from(controller),
                        value: i32::from(value),
                    },
                ))
                .is_ok();
            if accepted {
                if controller == 7 {
                    let mut volumes = self.channel_volumes.get();
                    volumes[usize::from(channel)] = Some(value);
                    self.channel_volumes.set(volumes);
                }
                if (controller == 64 && value < 64) || controller == 121 {
                    self.sustain_pedals
                        .set(self.sustain_pedals.get() & !(1u16 << channel));
                }
                if let Some(i) = pedal.filter(|_| value < 64) {
                    self.clear_extra_pedal(channel, i);
                }
                if controller == 121 {
                    self.clear_extra_pedal(channel, 0);
                    self.clear_extra_pedal(channel, 1);
                }
            }
        }
    }
    /// Release only pedals actually submitted to this physical endpoint,
    /// and only if no other lane or non-live voice has used this channel
    /// since its last acknowledged all-off.
    pub(crate) fn release_owned_live_pedals(&self, lane: u8, channel: u8) {
        let physical = self.mapped_live_channel(channel);
        if physical >= 16
            || physical == 9
            || self.lights_channel == Some(physical)
            || self.faulted()
            || !self.user_notes
            || self.channel_use.get()[usize::from(physical)] != ChannelUse::Live(lane)
        {
            return;
        }
        let bit = 1u16 << physical;
        let active = [
            self.sustain_pedals.get() & bit != 0,
            self.extra_pedals.get()[0] & bit != 0,
            self.extra_pedals.get()[1] & bit != 0,
        ];
        for (control, active) in [64, 66, 69].into_iter().zip(active) {
            if active {
                self.send_controller(physical, control, 0);
            }
        }
    }
    /// The endpoint ledger remains authoritative even when an input-mode
    /// command or soundfont change invalidated the reconstruction ledger.
    pub(crate) fn release_live_lane(&mut self, lane: u8) {
        let entries: Vec<_> = self
            .aux_held
            .iter()
            .filter_map(|(&(source, channel, pitch), &count)| {
                (source == AuxSource::Live(lane)).then_some((channel, pitch, count))
            })
            .collect();
        for (channel, pitch, count) in entries {
            for _ in 0..count {
                if self.faulted() {
                    return;
                }
                self.aux_off(AuxSource::Live(lane), channel, pitch);
            }
        }
    }
    pub fn bend(&self, channel: u8, value: i16) {
        if self.dedicated_lighting() {
            return;
        }
        if channel < 16 {
            let _ = self.emit(Event::new(
                EventType::Pitchbend,
                &EvCtrl {
                    channel,
                    value: i32::from(value),
                    ..Default::default()
                },
            ));
        }
    }
    pub fn key_pressure(&self, channel: u8, key: u8, value: u8) {
        if self.dedicated_lighting() {
            return;
        }
        if channel < 16 && key < 128 && value < 128 {
            let _ = self.emit(Event::new(
                EventType::Keypress,
                &EvNote {
                    channel,
                    note: key,
                    velocity: value,
                    ..Default::default()
                },
            ));
        }
    }
    pub fn channel_pressure(&self, channel: u8, value: u8) {
        if self.dedicated_lighting() {
            return;
        }
        if channel < 16 && value < 128 {
            let _ = self.emit(Event::new(
                EventType::Chanpress,
                &EvCtrl {
                    channel,
                    value: i32::from(value),
                    ..Default::default()
                },
            ));
        }
    }
    pub fn sysex(&self, status: u8, data: &[u8]) {
        if self.dedicated_lighting() {
            return;
        }
        let Some(message) = framed_sysex(status, data) else {
            return;
        };
        // Arbitrary wire SysEx may change pedal or voice state. Do not
        // infer exclusive live ownership after an unclassified message.
        if !self.faulted() {
            self.channel_use.set([ChannelUse::Shared; 16]);
            self.channel_programs.set([None; 16]);
            self.channel_volumes.set([None; 16]);
        }
        let event = Event::new_ext(EventType::Sysex, message);
        let _ = self.emit(event);
    }
    fn silence(&mut self, emergency: bool) -> bool {
        self.lighting_dirty = true;
        if self.dedicated_lighting() {
            let mut success = true;
            for pitch in self.advanced_lights.keys().copied().collect::<Vec<_>>() {
                if self.emit_advanced_light([0x80, pitch, 0], Some(!emergency)) {
                    self.advanced_lights.remove(&pitch);
                } else {
                    success = false;
                }
            }
            return success;
        }
        let mut success = true;
        if let Some(mode) = self.light_protocol {
            for pitch in self.lights.iter().copied().collect::<Vec<_>>() {
                if let Some(data) = crate::native_midi_routing::lighting_sysex(mode, pitch, false) {
                    if self
                        .emit_direct(Event::new_ext(EventType::Sysex, data), !emergency)
                        .is_ok()
                    {
                        self.lights.remove(&pitch);
                    } else {
                        success = false;
                    }
                }
            }
        }
        // Channel lighting attacks are tracked in held too. Send each release
        // once; retain any key whose NoteOff was not accepted by ALSA.
        let keys: Vec<_> = self.held.keys().copied().collect();
        for (channel, pitch) in keys {
            let event = Event::new(
                EventType::Noteoff,
                &EvNote {
                    channel,
                    note: pitch,
                    velocity: 0,
                    ..Default::default()
                },
            );
            if self.emit_direct(event, !emergency).is_ok() {
                self.held.remove(&(channel, pitch));
                let forced = self.forced_channel;
                let player = self.player_channel;
                self.aux_held.retain(|&(source, ch, key), _| {
                    let routed = if matches!(source, AuxSource::Live(_)) {
                        player.unwrap_or(ch)
                    } else {
                        ch
                    };
                    forced.unwrap_or(routed) != channel || key != pitch
                });
                if self.lights_channel == Some(channel) {
                    self.lights.remove(&pitch);
                }
            } else {
                success = false;
            }
        }
        // Unlike CC64, these context-dependent pedals are not replayed
        // into new outputs. Release only explicitly observed physical
        // channels, including on fault recovery; never flood untouched
        // channels with extra controller messages.
        for channel in 0..16 {
            for (i, control) in [66u8, 69].into_iter().enumerate() {
                if self.extra_pedals.get()[i] & (1u16 << channel) == 0 {
                    continue;
                }
                let event = Event::new(
                    EventType::Controller,
                    &EvCtrl {
                        channel,
                        param: u32::from(control),
                        value: 0,
                    },
                );
                if self.emit_direct(event, !emergency).is_ok() {
                    self.clear_extra_pedal(channel, i);
                } else {
                    success = false;
                }
            }
            for control in if emergency {
                &[64, 123, 120][..]
            } else {
                &[123, 64][..]
            } {
                let event = Event::new(
                    EventType::Controller,
                    &EvCtrl {
                        channel,
                        param: *control,
                        value: 0,
                    },
                );
                if self.emit_direct(event, !emergency).is_ok() {
                    if *control == 64 {
                        self.sustain_pedals
                            .set(self.sustain_pedals.get() & !(1u16 << channel));
                    }
                } else {
                    success = false;
                }
            }
        }
        if success {
            self.channel_use.set([ChannelUse::Unused; 16]);
        }
        success
    }
    pub fn all_off(&mut self) {
        // An already faulted output is cleaned by poll_fault on a bounded
        // retry schedule; repeated timeline resets must not flood it.
        let healthy = self.fault.borrow().is_none();
        if healthy {
            self.silence(false);
        }
    }
    // These events are deliberately outside the sounding-voice ledger.
    // Native -2 releases use channel zero, not the attack's channel.
    fn emit_advanced_light(&self, raw: [u8; 3], cleanup_retry: Option<bool>) -> bool {
        let Some([status, pitch, value]) = self
            .light_protocol
            .and_then(|mode| crate::native_midi_routing::lighting_channel_message(mode, raw, None))
        else {
            return false;
        };
        let ty = match status & 0xf0 {
            0x80 => EventType::Noteoff,
            0x90 => EventType::Noteon,
            0xa0 => EventType::Keypress,
            // CC16 mode provenance is not yet proved for the game's producer.
            _ => return false,
        };
        let event = Event::new(
            ty,
            &EvNote {
                channel: status & 15,
                note: pitch,
                velocity: value,
                ..Default::default()
            },
        );
        match cleanup_retry {
            Some(retry) => self.emit_direct(event, retry).is_ok(),
            None => self.emit(event).is_ok(),
        }
    }
    fn set_advanced_lights(&mut self, desired: &crate::native_midi_routing::LightingFrame) {
        self.lighting_dirty = false;
        if !self.dedicated_lighting() || self.faulted() {
            return;
        }
        for pitch in self.advanced_lights.keys().copied().collect::<Vec<_>>() {
            if desired.get(&pitch) != self.advanced_lights.get(&pitch) {
                if !self.emit_advanced_light([0x80, pitch, 0], None) {
                    return;
                }
                self.advanced_lights.remove(&pitch);
            }
        }
        for (&pitch, &pair) in desired {
            if !(21..=108).contains(&pitch) || self.advanced_lights.get(&pitch) == Some(&pair) {
                continue;
            }
            // Retain an uncertain attack for bounded emergency cleanup.
            self.advanced_lights.insert(pitch, pair);
            let status = 0x90 | crate::native_midi_routing::auxiliary_channel(pair.0, pair.1);
            if !self.emit_advanced_light([status, pitch, 1], None) {
                return;
            }
        }
    }
    pub fn set_lights(&mut self, notes: &std::collections::BTreeSet<u8>) {
        if self.dedicated_lighting() {
            return;
        }
        self.lighting_dirty = false;
        if self.faulted() {
            return;
        }
        if let Some(mode) = self.light_protocol {
            for pitch in self.lights.difference(notes).copied().collect::<Vec<_>>() {
                if let Some(data) = crate::native_midi_routing::lighting_sysex(mode, pitch, false)
                    && self.emit(Event::new_ext(EventType::Sysex, data)).is_ok()
                {
                    self.lights.remove(&pitch);
                }
            }
            for pitch in notes.difference(&self.lights).copied().collect::<Vec<_>>() {
                if let Some(data) = crate::native_midi_routing::lighting_sysex(mode, pitch, true) {
                    // A failed submission may be uncertain; retain the key for cleanup.
                    if !self.faulted() {
                        self.lights.insert(pitch);
                        let _ = self.emit(Event::new_ext(EventType::Sysex, data));
                    }
                }
            }
            return;
        }
        let Some(ch) = self.lights_channel else {
            return;
        };
        for pitch in self.lights.difference(notes).copied().collect::<Vec<_>>() {
            self.note_off(ch, pitch);
            if self.fault.borrow().is_none() {
                self.lights.remove(&pitch);
            }
        }
        for pitch in notes.difference(&self.lights).copied().collect::<Vec<_>>() {
            if ch >= 16 || pitch > 127 {
                continue;
            }
            // Native auxiliary lighting routes bypass the normal output gain.
            self.observe_channel(ch, None);
            self.emit_attack(ch, pitch, 1);
            if self.fault.borrow().is_none() {
                self.lights.insert(pitch);
            }
        }
    }
}
impl Drop for Router {
    fn drop(&mut self) {
        if !self.armed.get() {
            return;
        }
        if Rc::strong_count(&self.retry_deadline) == 1 {
            self.begin_cycle();
        }
        let healthy = self.fault.borrow().is_none();
        if healthy && self.same_destination() {
            self.silence(false);
        } else if self.same_destination() {
            let _ = self.silence(true);
        }
        if let Some(fault) = self.fault.borrow().as_ref() {
            eprintln!(
                "Sortie MIDI {} : {} ; état matériel non garanti",
                self.target_name, fault.message
            );
        }
    }
}
/// Independent output endpoints owned by the audio worker. A failed
/// destination never disables another, and the retry budget is shared.
pub(crate) struct OutputSet {
    routers: BTreeMap<String, Router>,
    missing: BTreeMap<String, String>,
    next_identity_check: Option<Instant>,
    focus: Option<String>,
    deadline: Rc<Cell<Option<Instant>>>,
}
impl OutputSet {
    fn new(focus: Option<String>) -> Self {
        Self {
            routers: BTreeMap::new(),
            missing: BTreeMap::new(),
            next_identity_check: None,
            focus,
            deadline: Rc::new(Cell::new(None)),
        }
    }
    // Open only new/changed/faulted devices. An unsuccessful preparation
    // leaves the old set untouched; unarmed candidates drop silently.
    #[cfg(test)]
    pub(crate) fn prepare(settings: &Settings, old: Option<&Self>) -> Result<Self, String> {
        Self::prepare_mode(settings, old, false)
    }
    pub(crate) fn prepare_mode(
        settings: &Settings,
        old: Option<&Self>,
        startup: bool,
    ) -> Result<Self, String> {
        if !settings.valid_active() || !settings.profile().valid() {
            return Err("Configuration des sorties MIDI invalide".into());
        }
        let mut pending = Self::new(settings.selected.clone());
        if let Some(old) = old {
            pending.deadline = old.deadline.clone();
        }
        for name in settings.active_names() {
            let profile = settings.endpoint_profile(&name);
            if !profile.valid() {
                return Err(format!("Profil MIDI invalide : {name}"));
            }
            let removed = old.is_some_and(|o| {
                o.routers
                    .keys()
                    .chain(o.missing.keys())
                    .any(|n| !settings.is_enabled(n))
            });
            if let Some(error) = old.and_then(|o| o.missing.get(&name))
                && !startup
                && (settings.selected.as_deref() != Some(name.as_str()) || removed)
            {
                pending.missing.insert(name, error.clone());
                continue;
            }
            if old.and_then(|o| o.routers.get(&name)).is_some_and(|r| {
                r.profile() == profile
                    && if startup {
                        r.same_destination()
                    } else {
                        settings.selected.as_deref() != Some(name.as_str())
                            || removed
                            || (!r.faulted() && r.same_destination())
                    }
            }) {
                continue;
            }
            let config = Settings {
                selected: Some(name.clone()),
                lights_channel: profile.lights_channel,
                light_protocol: profile.light_protocol,
                forced_channel: profile.forced_channel,
                tuning_hz: profile.tuning_hz,
                metronome: profile.metronome,
                velocity_percent: profile.velocity_percent,
                user_notes: profile.user_notes,
                background_notes: profile.background_notes,
                percussion: profile.percussion,
                ..Default::default()
            };
            let mut router = match Router::open(&config) {
                Ok(Some(router)) => router,
                Ok(None) => return Err("Sortie MIDI absente".into()),
                Err(error) if startup => {
                    pending.missing.insert(name, error);
                    continue;
                }
                Err(error) => return Err(error),
            };
            router.retry_deadline = pending.deadline.clone();
            pending.routers.insert(name, router);
        }
        Ok(pending)
    }
    // Retire changed and removed devices before restoring the new ones.
    // Healthy unchanged devices retain every sounding voice and subscription.
    pub(crate) fn retire(&mut self, settings: &Settings, pending: &Self) {
        self.routers
            .retain(|name, _| settings.is_enabled(name) && !pending.routers.contains_key(name));
    }
    pub(crate) fn merge(&mut self, mut pending: Self) {
        self.focus = pending.focus.take();
        self.routers.append(&mut pending.routers);
        self.missing = pending.missing;
    }
    pub(crate) fn set_focus(&mut self, focus: Option<String>) {
        self.focus = focus;
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.routers.is_empty() && self.missing.is_empty()
    }
    pub(crate) fn has_new_routers(&self) -> bool {
        !self.routers.is_empty()
    }
    pub(crate) fn connected(&self) -> BTreeSet<String> {
        self.routers
            .iter()
            .filter(|(_, r)| !r.faulted())
            .map(|(n, _)| n.clone())
            .collect()
    }
    pub(crate) fn unavailable(&self) -> Vec<String> {
        self.missing
            .iter()
            .map(|(n, e)| format!("{n} : {e}"))
            .chain(
                self.routers
                    .iter()
                    .filter(|(_, r)| r.faulted())
                    .map(|(n, _)| format!("{n} : interrompue")),
            )
            .collect()
    }
    pub(crate) fn active(&self) -> bool {
        self.routers.values().any(|r| !r.faulted())
    }
    pub(crate) fn new_router_faulted(&self) -> bool {
        self.routers.values().any(Router::faulted)
    }
    pub(crate) fn faulted(&self) -> bool {
        !self.missing.is_empty() || self.routers.values().any(Router::faulted)
    }
    pub(crate) fn focus_is_lighting_only(&self) -> bool {
        self.focus
            .as_ref()
            .and_then(|n| self.routers.get(n))
            .is_some_and(Router::dedicated_lighting)
    }
    pub(crate) fn focus_healthy(&self) -> bool {
        self.focus
            .as_ref()
            .and_then(|n| self.routers.get(n))
            .is_some_and(|r| !r.faulted())
    }
    /// Reopen only a uniquely recognized destination that was missing or
    /// actually lost its subscription. A transient fault on the same live
    /// endpoint still requires explicit reselection.
    pub(crate) fn reconnect_needed(&self) -> bool {
        if self.missing.is_empty()
            && !self
                .routers
                .values()
                .any(|r| r.faulted() && !r.same_destination())
        {
            return false;
        }
        let Ok(seq) = Seq::open(None, Some(Direction::Playback), true) else {
            return false;
        };
        let names = available_from_seq(&seq);
        let unique = |name: &str| names.iter().filter(|n| n.as_str() == name).count() == 1;
        self.missing.keys().any(|n| unique(n))
            || self
                .routers
                .iter()
                .any(|(n, r)| r.faulted() && !r.same_destination() && unique(n))
    }
    pub(crate) fn begin_cycle(&self) {
        self.deadline.set(None);
    }
    pub(crate) fn poll_fault(&mut self, now: Instant) -> Option<String> {
        if self.next_identity_check.is_none_or(|t| now >= t) {
            self.next_identity_check = Some(now + Duration::from_millis(250));
            for r in self.routers.values() {
                if !r.faulted() && !r.same_destination() {
                    *r.fault.borrow_mut() = Some(OutputFault {
                        errno: libc::ENODEV,
                        message: "Abonnement MIDI perdu ou destination modifiée".into(),
                    });
                }
            }
        }
        let reports: Vec<_> = self
            .routers
            .values_mut()
            .filter_map(|r| r.poll_fault(now))
            .collect();
        (!reports.is_empty()).then(|| reports.join(" ; "))
    }
    pub(crate) fn each(&mut self, mut f: impl FnMut(&mut Router)) {
        for router in self.routers.values_mut() {
            f(router);
        }
    }
    pub(crate) fn can_cycle_player_channel(&self) -> bool {
        self.routers.values().all(Router::can_cycle_player_channel)
    }
    /// The worker may call this only for fresh routers or after the
    /// quiescence check has succeeded for every existing endpoint.
    pub(crate) fn set_player_channel(&mut self, channel: Option<u8>) {
        debug_assert!(channel.is_none_or(|c| c < 5));
        self.each(|r| {
            r.player_channel = channel;
            r.lighting_dirty = true;
        });
    }
    pub(crate) fn each_user(&self, mut f: impl FnMut(&Router)) {
        for router in self.routers.values().filter(|r| r.accepts_user_notes()) {
            f(router);
        }
    }
    pub(crate) fn each_metronome(&mut self, mut f: impl FnMut(&mut Router)) {
        for router in self.routers.values_mut().filter(|r| r.metronome) {
            f(router);
        }
    }
    pub(crate) fn all_off(&mut self) {
        self.each(Router::all_off);
    }
    pub(crate) fn set_lights(
        &mut self,
        notes: &crate::native_midi_routing::LightingFrame,
        occupied: u16,
        metro_channel: u8,
    ) {
        self.each(|r| r.lighting_dirty = true);
        self.refresh_lights(notes, occupied, metro_channel);
    }
    pub(crate) fn refresh_lights(
        &mut self,
        notes: &crate::native_midi_routing::LightingFrame,
        occupied: u16,
        metro_channel: u8,
    ) {
        if !self.routers.values().any(|r| r.lighting_dirty) {
            return;
        }
        let pitches: BTreeSet<u8> = notes.keys().copied().collect();
        self.each(|r| {
            if !r.lighting_dirty {
                return;
            }
            if r.dedicated_lighting() {
                r.set_advanced_lights(notes);
                return;
            }
            let blocked = r.lights_channel.is_some_and(|ch| {
                (0..16).any(|c| {
                    occupied & (1u16 << c) != 0
                        && r.accepts_song_channel(c)
                        && r.mapped_channel(c) == ch
                }) || (r.metronome && r.mapped_channel(metro_channel) == ch)
                    || r.aux_held
                        .keys()
                        .any(|&(source, c, _)| r.mapped_aux_channel(source, c) == ch)
            });
            if blocked {
                r.set_lights(&BTreeSet::new());
            } else {
                r.set_lights(&pitches);
            }
        });
    }
    /// Audition only idle musical channels. A forced channel retains its
    /// configured mapping. Never repatch a sounding keyboard or LED channel.
    pub(crate) fn part_preview_active(&self) -> bool {
        self.routers
            .values()
            .any(|r| r.part_preview_channel.is_some() && !r.faulted())
    }
    /// Incoming live events can share a forced physical MIDI channel.
    /// Release the audition before a conflicting event, not an unrelated
    /// keyboard key on another channel.
    pub(crate) fn part_preview_conflicts_with_live(&self, channel: u8) -> bool {
        self.routers.values().any(|r| {
            r.user_notes
                && !r.faulted()
                && r.part_preview_channel
                    .is_some_and(|c| r.mapped_channel(c) == r.mapped_live_channel(channel))
        })
    }
    pub(crate) fn start_part_preview(
        &mut self,
        channel: u8,
        program: u8,
        change_program: bool,
        volume: u8,
    ) -> bool {
        if channel >= 16 || program >= 128 {
            return false;
        }
        let mut any = false;
        self.each(|r| {
            let physical = r.mapped_channel(channel);
            let bit = 1u16 << physical;
            if r.faulted()
                || r.dedicated_lighting()
                || !r.accepts_song_channel(channel)
                || r.lights_channel == Some(physical)
                || r.held.keys().any(|&(c, _)| c == physical)
                || (r.sustain_pedals.get() | r.extra_pedals.get()[0] | r.extra_pedals.get()[1])
                    & bit
                    != 0
            {
                return;
            }
            // Explicit audition patch, independent of file commands.
            r.part_preview_previous_program = None;
            if change_program {
                r.part_preview_previous_program = r.channel_programs.get()[usize::from(physical)];
                r.program(physical, program);
            }
            r.part_preview_previous_volume = None;
            if !r.faulted() {
                let previous = r.channel_volumes.get()[usize::from(physical)].unwrap_or(100);
                if previous != volume {
                    r.part_preview_previous_volume = Some(previous);
                    r.controller(physical, 7, volume);
                }
            }
            if !r.faulted() {
                r.part_preview_channel = Some(channel);
                any = true;
            }
        });
        any
    }
    pub(crate) fn part_preview_on(&mut self, channel: u8, pitch: u8, velocity: u8) {
        self.each(|r| {
            if r.part_preview_channel == Some(channel) {
                r.aux_on(AuxSource::PartPreview, channel, pitch, velocity);
            }
        });
    }
    pub(crate) fn stop_part_preview(&mut self) {
        self.each(|r| {
            let channel = r.part_preview_channel.take();
            let previous_program = r.part_preview_previous_program.take();
            let previous_volume = r.part_preview_previous_volume.take();
            let entries: Vec<_> = r
                .aux_held
                .iter()
                .filter_map(|(&(source, channel, pitch), &count)| {
                    (source == AuxSource::PartPreview).then_some((channel, pitch, count))
                })
                .collect();
            for (channel, pitch, count) in entries {
                for _ in 0..count {
                    r.aux_off(AuxSource::PartPreview, channel, pitch);
                }
            }
            if let (Some(channel), Some(volume)) = (channel, previous_volume) {
                r.controller(r.mapped_channel(channel), 7, volume);
            }
            if let (Some(channel), Some(program)) = (channel, previous_program) {
                let physical = r.mapped_channel(channel);
                if r.channel_programs.get()[usize::from(physical)] != Some(program) {
                    r.program(physical, program);
                }
            }
        });
    }
    pub(crate) fn aux_on(&mut self, source: AuxSource, c: u8, p: u8, v: u8) {
        if source == AuxSource::Test {
            if let Some(r) = self.focus.as_ref().and_then(|n| self.routers.get_mut(n)) {
                r.aux_on(source, c, p, v);
            }
        } else if source == AuxSource::Metronome {
            self.each_metronome(|r| r.aux_on(source, c, p, v));
        } else {
            self.each(|r| r.aux_on(source, c, p, v));
        }
    }
    pub(crate) fn aux_off(&mut self, source: AuxSource, c: u8, p: u8) {
        // Release the actual owner even if editor focus changed.
        self.each(|r| r.aux_off(source, c, p));
    }
}
impl Router {
    fn profile(&self) -> OutputProfile {
        OutputProfile {
            lights_channel: self.lights_channel,
            light_protocol: self.light_protocol,
            forced_channel: self.forced_channel,
            tuning_hz: self.tuning_hz,
            metronome: self.metronome,
            velocity_percent: self.velocity_percent,
            user_notes: self.user_notes,
            background_notes: self.background_notes,
            percussion: self.percussion,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channel_ownership_remains_ambiguous_until_an_explicit_reset() {
        use ChannelUse::*;
        assert_eq!(Unused.observe(Some(17)), Live(17));
        assert_eq!(Live(17).observe(Some(17)), Live(17));
        assert_eq!(Live(17).observe(Some(18)), Shared);
        assert_eq!(Live(17).observe(None), Shared);
        assert_eq!(Unused.observe(None), Shared);
        assert_eq!(Shared.observe(Some(17)), Shared);
        assert_eq!(Shared.observe(None), Shared);
    }
    #[test]
    fn active_output_profiles_focus_disable_and_capacity_roundtrip() {
        let mut s = Settings::default();
        s.enable_focus("Étage".into()).unwrap();
        s.velocity_percent = 150;
        s.lights_channel = Some(15);
        s.metronome = false;
        let a = s.profile();
        s.enable_focus("Second".into()).unwrap();
        s.velocity_percent = 50;
        s.percussion = false;
        let b = s.profile();
        assert_eq!(
            s.active_names(),
            BTreeSet::from(["Étage".into(), "Second".into()])
        );
        assert_eq!(s.endpoint_profile("Étage"), a);
        assert_eq!(s.endpoint_profile("Second"), b);
        assert!(s.has_lighting());
        assert_eq!(Settings::decode(&s.encode().unwrap()), Some(s.clone()));
        s.enable_focus("Étage".into()).unwrap();
        assert_eq!(s.profile(), a);
        assert_eq!(s.additional, BTreeSet::from(["Second".into()]));
        s.disable_device("Étage").unwrap();
        assert_eq!(s.selected.as_deref(), Some("Second"));
        assert_eq!(s.profile(), b);
        s.enable_focus("Étage".into()).unwrap();
        assert_eq!(s.profile(), a);
        for i in 0..6 {
            s.enable_focus(format!("extra{i}")).unwrap();
        }
        let before = s.clone();
        assert!(s.enable_focus("too many".into()).is_err());
        assert_eq!(s, before);
        s.disable_all().unwrap();
        assert!(s.active_names().is_empty());
        s.enable_focus("Second".into()).unwrap();
        assert_eq!(s.profile(), b);
        assert!(Settings::decode("OMOUT1\nactive:41\ttrue\n").is_none());
        assert!(Settings::decode("OMOUT1\ndevice\tA\nactive:41\ttrue\n").is_none());
        assert!(Settings::decode("OMOUT1\ndevice\tA\nactive:42\tfalse\n").is_none());
    }

    #[test]
    fn lighting_collision_is_isolated_per_output() {
        let Ok(a) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let b = Seq::open(None, Some(Direction::Capture), true).unwrap();
        let an = format!("OSYN collision A {}", std::process::id());
        let bn = format!("OSYN collision B {}", std::process::id());
        for (seq, name) in [(&a, &an), (&b, &bn)] {
            seq.set_client_name(&CString::new(name.as_str()).unwrap())
                .unwrap();
            seq.create_simple_port(
                &CString::new("Sink").unwrap(),
                PortCap::WRITE | PortCap::SUBS_WRITE,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .unwrap();
        }
        let an = format!("{an} / Sink");
        let bn = format!("{bn} / Sink");
        let mut config = Settings::default();
        config.enable_focus(an.clone()).unwrap();
        config.lights_channel = Some(2);
        config.enable_focus(bn.clone()).unwrap();
        config.lights_channel = Some(2);
        config.background_notes = false;
        let mut set = OutputSet::prepare(&config, None).unwrap();
        let drain = |seq: &Seq| {
            let mut input = seq.input();
            let mut notes = Vec::new();
            while let Ok(ev) = input.event_input() {
                if let Some(n) = ev.get_data::<EvNote>() {
                    notes.push((ev.get_type(), n.channel, n.note, n.velocity));
                } else {
                    assert!(matches!(
                        ev.get_type(),
                        EventType::PortSubscribed
                            | EventType::PortUnsubscribed
                            | EventType::Controller
                    ));
                }
            }
            notes
        };
        set.set_lights(&BTreeMap::from([(60, (0, -1))]), 1 << 2, 9);
        assert!(drain(&a).is_empty());
        assert_eq!(drain(&b), vec![(EventType::Noteon, 2, 60, 1)]);
        set.aux_on(AuxSource::Live(18), 2, 60, 80);
        assert_eq!(drain(&a), vec![(EventType::Noteon, 2, 60, 80)]);
        assert_eq!(
            drain(&b),
            vec![
                (EventType::Noteoff, 2, 60, 0),
                (EventType::Noteon, 2, 60, 80)
            ]
        );
        set.set_lights(&BTreeMap::from([(60, (0, -1)), (62, (1, -1))]), 1 << 2, 9);
        assert!(drain(&a).is_empty() && drain(&b).is_empty());
        set.aux_off(AuxSource::Live(18), 2, 60);
        assert_eq!(drain(&a), vec![(EventType::Noteoff, 2, 60, 0)]);
        assert_eq!(drain(&b), vec![(EventType::Noteoff, 2, 60, 0)]);
        set.refresh_lights(&BTreeMap::from([(60, (0, -1)), (62, (1, -1))]), 1 << 2, 9);
        assert!(drain(&a).is_empty());
        assert_eq!(
            drain(&b),
            vec![(EventType::Noteon, 2, 60, 1), (EventType::Noteon, 2, 62, 1)]
        );
        set.set_lights(&BTreeMap::new(), 1 << 2, 9);
        assert_eq!(
            drain(&b),
            vec![
                (EventType::Noteoff, 2, 60, 0),
                (EventType::Noteoff, 2, 62, 0)
            ]
        );
        eprintln!("ALSA per-device lighting collision and live ownership: PASS");
    }

    #[test]
    fn hardware_octave_lights_shift_on_two_virtual_outputs() {
        let Ok(a) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let b = Seq::open(None, Some(Direction::Capture), true).unwrap();
        let an = format!("OSYN octave LED A {}", std::process::id());
        let bn = format!("OSYN octave LED B {}", std::process::id());
        for (seq, name) in [(&a, &an), (&b, &bn)] {
            seq.set_client_name(&CString::new(name.as_str()).unwrap())
                .unwrap();
            seq.create_simple_port(
                &CString::new("Sink").unwrap(),
                PortCap::WRITE | PortCap::SUBS_WRITE,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .unwrap();
        }
        let an = format!("{an} / Sink");
        let bn = format!("{bn} / Sink");
        let mut config = Settings::default();
        config.enable_focus(an.clone()).unwrap();
        config.lights_channel = Some(2);
        config.background_notes = false;
        config.enable_focus(bn.clone()).unwrap();
        config.light_protocol = Some(-5);
        config.background_notes = false;
        let mut set = OutputSet::prepare(&config, None).unwrap();
        // A: channel-note lights, B: proprietary SysEx lights.
        let drain = |seq: &Seq| {
            let mut input = seq.input();
            let mut events = Vec::new();
            while let Ok(ev) = input.event_input() {
                match ev.get_type() {
                    EventType::Noteon | EventType::Noteoff => {
                        let n = ev.get_data::<EvNote>().unwrap();
                        assert_eq!(n.channel, 2);
                        events.push((n.note, ev.get_type() == EventType::Noteon));
                    }
                    EventType::Sysex => {
                        let data = ev.get_ext().unwrap().to_vec();
                        let pitch = data[5];
                        let on = data[6] == 1;
                        assert_eq!(
                            Some(data),
                            crate::native_midi_routing::lighting_sysex(-5, pitch, on)
                        );
                        events.push((pitch, on));
                    }
                    other => assert!(matches!(
                        other,
                        EventType::PortSubscribed
                            | EventType::PortUnsubscribed
                            | EventType::Controller
                    )),
                }
            }
            events
        };
        // Expected score attacks: 21, 60, 108 melodic, 36 on percussion.
        let score: crate::native_midi_routing::LightingFrame =
            BTreeMap::from([(21, (0, -1)), (36, (3, -1)), (60, (0, -1)), (108, (1, -1))]);
        let attacks = [(21, 0), (36, 9), (60, 0), (108, 0)];
        let frame =
            |octave| crate::output_screen::hardware_octave_lighting(score.clone(), attacks, octave);
        set.set_lights(&frame(0), 0, 9);
        let on = |p: &[u8]| p.iter().map(|&p| (p, true)).collect::<Vec<_>>();
        let off = |p: &[u8]| p.iter().map(|&p| (p, false)).collect::<Vec<_>>();
        for seq in [&a, &b] {
            assert_eq!(drain(seq), on(&[21, 36, 60, 108]));
        }
        // +1: key 9 does not exist, percussion 36 stays lit.
        set.set_lights(&frame(1), 0, 9);
        for seq in [&a, &b] {
            assert_eq!(drain(seq), [off(&[21, 60, 108]), on(&[48, 96])].concat());
        }
        // -1: key 120 does not exist.
        set.set_lights(&frame(-1), 0, 9);
        for seq in [&a, &b] {
            assert_eq!(drain(seq), [off(&[48, 96]), on(&[33, 72])].concat());
        }
        set.set_lights(&BTreeMap::new(), 0, 9);
        for seq in [&a, &b] {
            assert_eq!(drain(seq), off(&[33, 36, 72]));
        }
        eprintln!("ALSA hardware octave inverse lighting on two outputs: PASS");
    }

    #[test]
    fn native_channel_lighting_requires_exclusive_profile_and_cleans_raw_pairs() {
        let Ok(sink) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let name = format!("OSYN dedicated lights {}", std::process::id());
        sink.set_client_name(&CString::new(name.clone()).unwrap())
            .unwrap();
        sink.create_simple_port(
            &CString::new("Sink").unwrap(),
            PortCap::WRITE | PortCap::SUBS_WRITE,
            PortType::MIDI_GENERIC | PortType::APPLICATION,
        )
        .unwrap();
        let drain = || {
            let mut input = sink.input();
            let mut out = Vec::new();
            while let Ok(ev) = input.event_input() {
                let status = match ev.get_type() {
                    EventType::Noteon => 0x90,
                    EventType::Noteoff => 0x80,
                    EventType::Keypress => 0xa0,
                    EventType::PortSubscribed | EventType::PortUnsubscribed => continue,
                    ty => panic!("unexpected non-lighting wire event {ty:?}"),
                };
                let n = ev.get_data::<EvNote>().unwrap();
                out.push([status | n.channel, n.note, n.velocity]);
            }
            out
        };
        for mode in [-2, -3] {
            let mut config = Settings {
                selected: Some(format!("{name} / Sink")),
                light_protocol: Some(mode),
                velocity_percent: 200,
                ..Default::default()
            };
            assert!(config.encode().is_err());
            assert!(Router::open(&config).is_err());
            config.user_notes = false;
            config.background_notes = false;
            config.percussion = false;
            config.metronome = false;
            assert_eq!(
                Settings::decode(&config.encode().unwrap()),
                Some(config.clone())
            );
            for field in 0..6 {
                let mut mixed = config.clone();
                match field {
                    0 => mixed.user_notes = true,
                    1 => mixed.background_notes = true,
                    2 => mixed.percussion = true,
                    3 => mixed.metronome = true,
                    4 => mixed.forced_channel = Some(0),
                    _ => mixed.tuning_hz = Some(440),
                }
                assert!(mixed.encode().is_err());
                assert!(Router::open(&mixed).is_err());
            }
            let mut router = Router::open(&config).unwrap().unwrap();
            assert!(router.dedicated_lighting());
            assert!(
                !router.accepts_user_notes()
                    && !router.accepts_song_channel(0)
                    && !router.accepts_song_channel(9)
            );
            router.note_on(0, 60, 100);
            router.note_off(0, 60);
            for source in [
                AuxSource::Live(17),
                AuxSource::Score,
                AuxSource::Metronome,
                AuxSource::Test,
            ] {
                router.aux_on(source, 0, 60, 100);
                router.aux_off(source, 0, 60);
            }
            router.program(0, 5);
            router.controller(0, 64, 127);
            router.bend(0, 100);
            router.key_pressure(0, 60, 20);
            router.channel_pressure(0, 20);
            router.sysex(0xf0, &[0x7e, 0x7f, 9, 1, 0xf7]);
            router.all_off();
            assert!(drain().is_empty());
            let first = BTreeMap::from([
                (20, (0, -1)),
                (21, (0, -1)),
                (60, (1, -1)),
                (108, (3, -1)),
                (109, (0, -1)),
            ]);
            router.set_advanced_lights(&first);
            router.set_advanced_lights(&first);
            assert!(router.held.is_empty() && router.aux_held.is_empty());
            assert_eq!(router.advanced_lights.len(), 3);
            let second = BTreeMap::from([(60, (0, -1)), (108, (3, -1)), (72, (1, 2))]);
            router.set_advanced_lights(&second);
            router.all_off();
            let expected = if mode == -2 {
                vec![
                    [0x9b, 21, 1],
                    [0x9c, 60, 1],
                    [0x90, 108, 1],
                    [0x80, 21, 0],
                    [0x80, 60, 0],
                    [0x9b, 60, 1],
                    [0x98, 72, 1],
                    [0x80, 60, 0],
                    [0x80, 72, 0],
                    [0x80, 108, 0],
                ]
            } else {
                vec![
                    [0xa2, 0, 2],
                    [0xa2, 39, 1],
                    [0xa2, 87, 2],
                    [0xa2, 0, 0],
                    [0xa2, 39, 0],
                    [0xa2, 39, 2],
                    [0xa2, 51, 1],
                    [0xa2, 39, 0],
                    [0xa2, 51, 0],
                    [0xa2, 87, 0],
                ]
            };
            assert_eq!(drain(), expected);
            assert!(router.advanced_lights.is_empty());
            router.all_off();
            assert!(drain().is_empty());
            router.set_advanced_lights(&BTreeMap::from([(64, (1, -1))]));
            *router.fault.borrow_mut() = Some(OutputFault {
                errno: libc::EAGAIN,
                message: "injected".into(),
            });
            router.set_advanced_lights(&BTreeMap::from([(65, (0, -1))]));
            assert!(router.poll_fault(Instant::now()).is_some());
            assert!(router.advanced_lights.is_empty());
            assert_eq!(
                drain(),
                if mode == -2 {
                    vec![[0x9c, 64, 1], [0x80, 64, 0]]
                } else {
                    vec![[0xa2, 43, 1], [0xa2, 43, 0]]
                }
            );
            drop(router);
            assert!(drain().is_empty());
        }
        eprintln!(
            "ALSA dedicated native -2/-3 messages, hand transition, isolation and fault cleanup: PASS"
        );
    }

    #[test]
    fn native_lighting_sysex_opt_in_and_cleanup() {
        let Ok(sink) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let name = format!("OSYN SysEx lighting {}", std::process::id());
        sink.set_client_name(&CString::new(name.clone()).unwrap())
            .unwrap();
        sink.create_simple_port(
            &CString::new("Sink").unwrap(),
            PortCap::WRITE | PortCap::SUBS_WRITE,
            PortType::MIDI_GENERIC | PortType::APPLICATION,
        )
        .unwrap();
        let name = format!("{name} / Sink");
        let drain = || {
            let mut input = sink.input();
            let mut result = Vec::new();
            while let Ok(ev) = input.event_input() {
                if ev.get_type() == EventType::Sysex {
                    result.push(ev.get_ext().unwrap().to_vec());
                } else {
                    assert!(matches!(
                        ev.get_type(),
                        EventType::Controller
                            | EventType::PortSubscribed
                            | EventType::PortUnsubscribed
                    ));
                }
            }
            result
        };
        for mode in [-5, -4] {
            let mut settings = Settings {
                selected: Some(name.clone()),
                light_protocol: Some(mode),
                velocity_percent: 200,
                ..Default::default()
            };
            assert_eq!(
                Settings::decode(&settings.encode().unwrap()),
                Some(settings.clone())
            );
            let mut r = Router::open(&settings).unwrap().unwrap();
            let notes = BTreeSet::from([0, 20, 21, 60, 108, 109, 127]);
            r.set_lights(&notes);
            r.set_lights(&notes);
            assert_eq!(r.lights, BTreeSet::from([21, 60, 108]));
            assert!(r.held.is_empty());
            r.set_lights(&BTreeSet::from([60, 108]));
            r.all_off();
            let want = [
                (21, true),
                (60, true),
                (108, true),
                (21, false),
                (60, false),
                (108, false),
            ]
            .into_iter()
            .map(|(p, on)| crate::native_midi_routing::lighting_sysex(mode, p, on).unwrap())
            .collect::<Vec<_>>();
            assert_eq!(drain(), want);
            assert!(r.lights.is_empty());
            r.set_lights(&BTreeSet::from([64]));
            // Fault cleanup must send the proprietary release rather than
            // relying on CC123, and remove it only after kernel acceptance.
            *r.fault.borrow_mut() = Some(OutputFault {
                errno: libc::EAGAIN,
                message: "injected".into(),
            });
            assert!(r.poll_fault(Instant::now()).is_some());
            assert!(r.lights.is_empty());
            assert_eq!(
                drain(),
                vec![
                    crate::native_midi_routing::lighting_sysex(mode, 64, true).unwrap(),
                    crate::native_midi_routing::lighting_sysex(mode, 64, false).unwrap()
                ]
            );
            drop(r);
            drain();
            settings.lights_channel = Some(15);
            assert!(settings.encode().is_err());
            assert!(Router::open(&settings).is_err());
        }
        let mut disabled = Router::open(&Settings {
            selected: Some(name),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        disabled.set_lights(&BTreeSet::from([60]));
        drop(disabled);
        assert!(drain().is_empty());
        eprintln!("ALSA proprietary lighting SysEx exact frames and emergency cleanup: PASS");
    }

    #[test]
    fn tuning_profiles_roundtrip_and_validate_wire_range() {
        let mut config = Settings::decode(
            "OMOUT1\ndevice\tOld\nprofile:4f74686572\t-,true,100,true,true,true\n",
        )
        .unwrap();
        assert_eq!(config.tuning_hz, None);
        config.tuning_hz = Some(432);
        config.enable_focus("Other".into()).unwrap();
        assert_eq!(config.tuning_hz, None);
        config.tuning_hz = Some(442);
        config.enable_focus("Old".into()).unwrap();
        assert_eq!(config.tuning_hz, Some(432));
        assert_eq!(
            Settings::decode(&config.encode().unwrap()),
            Some(config.clone())
        );
        for hz in [0, 5, 20000, 65535] {
            config.tuning_hz = Some(hz);
            assert!(config.encode().is_err());
            assert!(Settings::decode(&format!("OMOUT1\ndevice\tOld\ntuning_hz\t{hz}\n")).is_none());
        }
        config.tuning_hz = Some(440);
        assert!(config.encode().is_ok());
    }

    #[test]
    fn forced_channel_profile_migrates_and_rejects_lighting_conflict() {
        let mut settings = Settings::decode(
            "OMOUT1\ndevice\tOld\nprofile:4f74686572\t-,true,100,true,true,true\n",
        )
        .unwrap();
        assert_eq!(settings.forced_channel, None);
        settings.forced_channel = Some(7);
        settings.enable_focus("Other".into()).unwrap();
        assert_eq!(settings.forced_channel, None);
        settings.forced_channel = Some(9);
        settings.enable_focus("Old".into()).unwrap();
        assert_eq!(settings.forced_channel, Some(7));
        assert_eq!(
            Settings::decode(&settings.encode().unwrap()),
            Some(settings.clone())
        );
        settings.lights_channel = Some(7);
        assert!(settings.encode().is_err());
        settings.lights_channel = None;
        settings.forced_channel = Some(16);
        assert!(settings.encode().is_err());
        assert!(Settings::decode("OMOUT1\ndevice\tOld\nforced_channel\t16\n").is_none());
        assert!(Settings::decode("OMOUT1\ndevice\tOld\nforced_channel\t3\nlights\t3\n").is_none());
    }

    #[test]
    fn merged_external_note_off_waits_for_every_source() {
        let mut held = std::collections::BTreeMap::from([((9, 36), 2)]);
        assert!(!release_count(&mut held, (9, 36)));
        assert_eq!(held.get(&(9, 36)), Some(&1));
        assert!(release_count(&mut held, (9, 36)));
        assert_eq!(
            held.get(&(9, 36)),
            Some(&1),
            "failed delivery must retain last voice"
        );
        // Removal happens only after a successful send.
        held.remove(&(9, 36));
        assert!(!held.contains_key(&(9, 36)));
    }
    #[test]
    fn ambiguous_and_recycled_endpoints_are_not_driven() {
        let Ok(first) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let name = format!("OSYN identity {}", std::process::id());
        let port_name = CString::new("Sink").unwrap();
        let client_name = CString::new(name.clone()).unwrap();
        let caps = PortCap::WRITE | PortCap::SUBS_WRITE;
        let kind = PortType::MIDI_GENERIC | PortType::APPLICATION;
        first.set_client_name(&client_name).unwrap();
        let port = first.create_simple_port(&port_name, caps, kind).unwrap();
        let second = Seq::open(None, Some(Direction::Capture), true).unwrap();
        second.set_client_name(&client_name).unwrap();
        second.create_simple_port(&port_name, caps, kind).unwrap();
        let config = Settings {
            selected: Some(format!("{name} / Sink")),
            ..Default::default()
        };
        assert!(matches!(Router::open(&config),Err(e) if e.contains("ambigu")));
        drop(second);
        // ALSA itself notifies the destination about subscription changes.
        // Ignore only those two administrative events, not MIDI messages.
        let musical = || {
            let mut input = first.input();
            let mut events = Vec::new();
            while let Ok(event) = input.event_input() {
                if !matches!(
                    event.get_type(),
                    EventType::PortSubscribed | EventType::PortUnsubscribed
                ) {
                    events.push((event.get_type(), event.get_data::<EvNote>().map(|n| n.note)));
                }
            }
            events
        };
        // Opening a candidate without sending must not emit any cleanup.
        drop(Router::open(&config).unwrap().unwrap());
        assert_eq!(musical(), vec![]);
        let mut router = Router::open(&config).unwrap().unwrap();
        let outsider = Seq::open(None, Some(Direction::Capture), true).unwrap();
        let outsider_port = outsider.create_simple_port(&port_name, caps, kind).unwrap();
        let extra = PortSubscribe::empty().unwrap();
        extra.set_sender(router.source);
        extra.set_dest(Addr {
            client: outsider.client_id().unwrap(),
            port: outsider_port,
        });
        assert!(
            outsider.subscribe_port(&extra).is_err(),
            "non-owner must not attach to the private source"
        );
        router.note_on(0, 60, 80);
        assert!(outsider.input().event_input().is_err());
        assert_eq!(musical(), vec![(EventType::Noteon, Some(60))]);
        first.delete_port(port).unwrap();
        let replacement = first.create_simple_port(&port_name, caps, kind).unwrap();
        assert_eq!(
            replacement, port,
            "fixture must recycle exact numeric ALSA address"
        );
        router.note_off(0, 60);
        assert!(router.faulted());
        assert_eq!(router.held.get(&(0, 60)), Some(&1));
        router.note_on(0, 62, 90);
        assert!(router.poll_fault(Instant::now()).is_some());
        drop(router);
        assert!(
            musical().is_empty(),
            "replacement received unsolicited events"
        );
        let mut new = Router::open(&config).unwrap().unwrap();
        new.note_on(0, 64, 70);
        assert_eq!(musical(), vec![(EventType::Noteon, Some(64))]);
        eprintln!("ALSA duplicate name, unarmed drop and recycled address: PASS");
    }

    #[test]
    fn audit_regression_midi_output_disconnect_retains_unconfirmed_releases() {
        let Ok(sink) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let name = format!("OSYN Audit output {}", std::process::id());
        sink.set_client_name(&CString::new(name.clone()).unwrap())
            .unwrap();
        sink.create_simple_port(
            &CString::new("Sink").unwrap(),
            PortCap::WRITE | PortCap::SUBS_WRITE,
            PortType::MIDI_GENERIC | PortType::APPLICATION,
        )
        .unwrap();
        let settings = Settings {
            selected: Some(format!("{name} / Sink")),
            ..Default::default()
        };
        let mut router = Router::open(&settings).unwrap().unwrap();
        router.note_on(1, 60, 80);
        assert_eq!(router.held.get(&(1, 60)), Some(&1));
        drop(sink);
        router.note_off(1, 60);
        assert!(router.fault.borrow().is_some());
        assert_eq!(router.held.get(&(1, 60)), Some(&1));
        router.note_on(1, 62, 80);
        assert!(!router.held.contains_key(&(1, 62)));
        let message = router.poll_fault(Instant::now()).unwrap();
        assert!(message.contains("état matériel non garanti"));
        assert!(router.poll_fault(Instant::now()).is_none());
        eprintln!("ALSA virtual disconnect: PASS");
    }

    #[test]
    fn audit_regression_midi_output_transient_fault_latches_until_reselect() {
        let Ok(sink) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let name = format!("OSYN Audit pressure {}", std::process::id());
        sink.set_client_name(&CString::new(name.clone()).unwrap())
            .unwrap();
        sink.create_simple_port(
            &CString::new("Sink").unwrap(),
            PortCap::WRITE | PortCap::SUBS_WRITE,
            PortType::MIDI_GENERIC | PortType::APPLICATION,
        )
        .unwrap();
        let settings = Settings {
            selected: Some(format!("{name} / Sink")),
            lights_channel: Some(15),
            ..Default::default()
        };
        let mut router = Router::open(&settings).unwrap().unwrap();
        router.note_on(1, 60, 80);
        router.set_lights(&std::collections::BTreeSet::from([67]));
        // Inject the transport error at the common latch, then exercise
        // actual ALSA cleanup on the still-present destination.
        *router.fault.borrow_mut() = Some(OutputFault {
            errno: libc::EAGAIN,
            message: "injected pressure".into(),
        });
        router.note_off(1, 60);
        router.set_lights(&std::collections::BTreeSet::from([70]));
        assert!(router.held.contains_key(&(1, 60)));
        assert_eq!(router.lights, std::collections::BTreeSet::from([67]));
        assert!(router.poll_fault(Instant::now()).is_some());
        assert!(router.held.is_empty());
        assert!(router.lights.is_empty());
        assert!(router.cleanup_after.is_none());
        router.note_on(1, 62, 80);
        assert!(router.held.is_empty());
        eprintln!("ALSA virtual injected pressure cleanup: PASS");
    }

    #[test]
    fn audit_regression_output_retry_keeps_last_committed_tuple() {
        let dir = std::env::temp_dir().join(format!("osyn-output-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.tsv");
        let saved = Settings::default();
        let desired = Settings {
            selected: Some("New".into()),
            ..saved.clone()
        };
        std::fs::write(&path, "invalid").unwrap();
        assert!(desired.save_selection(&path, &saved).is_err());
        saved.save_selection(&path, &saved).unwrap_err();
        std::fs::remove_file(&path).unwrap();
        desired.save_selection(&path, &saved).unwrap();
        assert_eq!(Settings::load(&path), desired);
        assert!(saved.save_selection(&path, &saved).is_err());
        assert_eq!(Settings::load(&path), desired);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sysex_framing_emits_only_complete_packets() {
        assert_eq!(
            framed_sysex(0xf0, &[0x7e, 0x7f, 0x09, 0x01, 0xf7]),
            Some(vec![0xf0, 0x7e, 0x7f, 0x09, 0x01, 0xf7])
        );
        assert_eq!(
            framed_sysex(0xf7, &[0xf0, 0x7e, 0x7f, 0x09, 0x01, 0xf7]),
            Some(vec![0xf0, 0x7e, 0x7f, 0x09, 0x01, 0xf7])
        );
        assert_eq!(framed_sysex(0xf0, &[0x7e, 0x7f]), None);
        assert_eq!(framed_sysex(0xf7, &[0x7e, 0x7f]), None);
    }
    #[test]
    fn virtual_alsa_output_receives_program_notes_controllers_and_lighting() {
        use std::{
            thread,
            time::{Duration, Instant},
        };
        let Ok(sink) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        sink.set_client_name(&CString::new("OSYN Virtual MIDI sink test").unwrap())
            .unwrap();
        sink.create_simple_port(
            &CString::new("Light Piano").unwrap(),
            PortCap::WRITE | PortCap::SUBS_WRITE,
            PortType::MIDI_GENERIC | PortType::APPLICATION,
        )
        .unwrap();
        let settings = Settings {
            selected: Some("OSYN Virtual MIDI sink test / Light Piano".into()),
            local_audio: true,
            lights_channel: Some(15),
            metronome: true,
            velocity_percent: 100,
            ..Default::default()
        };
        let mut router = Router::open(&settings).unwrap().unwrap();
        router.program(1, 40);
        router.note_on(1, 64, 109);
        router.note_on(1, 64, 82);
        router.controller(1, 64, 127);
        router.bend(1, 100);
        router.key_pressure(1, 64, 87);
        router.channel_pressure(1, 92);
        router.note_off(1, 64);
        router.note_off(1, 64);
        router.set_lights(&std::collections::BTreeSet::from([60, 67]));
        router.set_lights(&std::collections::BTreeSet::from([67]));
        router.all_off();
        let mut received = Vec::new();
        let limit = Instant::now() + Duration::from_secs(3);
        while Instant::now() < limit && received.len() < 20 {
            let mut input = sink.input();
            match input.event_input() {
                Ok(event) => {
                    let kind = event.get_type();
                    let note = event
                        .get_data::<EvNote>()
                        .map(|v| (v.channel, v.note, v.velocity));
                    let control = event
                        .get_data::<EvCtrl>()
                        .map(|v| (v.channel, v.param, v.value));
                    received.push((kind, note, control));
                }
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
        assert!(
            received
                .iter()
                .any(|(t, n, _)| *t == EventType::Noteon && *n == Some((1, 64, 109)))
        );
        assert!(
            received
                .iter()
                .any(|(t, n, _)| *t == EventType::Noteoff
                    && n.is_some_and(|v| v.0 == 1 && v.1 == 64))
        );
        assert_eq!(
            received
                .iter()
                .filter(|(kind, note, _)| {
                    *kind == EventType::Noteoff
                        && note.is_some_and(|(channel, pitch, _)| channel == 1 && pitch == 64)
                })
                .count(),
            1,
            "one source's release must not stop another source on the merged MIDI output channel"
        );
        assert!(received.iter().any(
            |(t, _, c)| *t == EventType::Pgmchange && c.is_some_and(|v| v.0 == 1 && v.2 == 40)
        ));
        assert!(
            received.iter().any(|(t, _, c)| *t == EventType::Controller
                && c.is_some_and(|v| v.1 == 64 && v.2 == 127))
        );
        assert!(
            received
                .iter()
                .any(|(t, n, _)| { *t == EventType::Keypress && *n == Some((1, 64, 87)) })
        );
        assert!(received.iter().any(|(t, _, c)| {
            *t == EventType::Chanpress && c.is_some_and(|v| v.0 == 1 && v.2 == 92)
        }));
        assert!(
            received
                .iter()
                .any(|(t, n, _)| *t == EventType::Noteon
                    && n.is_some_and(|v| v.0 == 15 && v.1 == 67))
        );
        assert!(
            received
                .iter()
                .any(|(t, n, _)| *t == EventType::Noteoff
                    && n.is_some_and(|v| v.0 == 15 && v.1 == 60))
        );
    }
    #[test]
    fn context_dependent_pedals_are_released_on_cleanup_only_if_observed() {
        let Ok(sink) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let name = format!("OSYN extra pedals {}", std::process::id());
        sink.set_client_name(&CString::new(name.clone()).unwrap())
            .unwrap();
        sink.create_simple_port(
            &CString::new("Sink").unwrap(),
            PortCap::WRITE | PortCap::SUBS_WRITE,
            PortType::MIDI_GENERIC | PortType::APPLICATION,
        )
        .unwrap();
        let settings = Settings {
            selected: Some(format!("{name} / Sink")),
            ..Default::default()
        };
        let mut router = Router::open(&settings).unwrap().unwrap();
        let drain = || {
            let mut input = sink.input();
            let mut events = Vec::new();
            while let Ok(ev) = input.event_input() {
                if ev.get_type() == EventType::Controller {
                    let c = ev.get_data::<EvCtrl>().unwrap();
                    if matches!(c.param, 66 | 69) {
                        events.push((c.channel, c.param, c.value));
                    }
                }
            }
            events
        };
        router.controller(3, 66, 127);
        router.controller(5, 69, 64);
        router.controller(7, 66, 127);
        router.controller(7, 121, 0);
        router.controller(9, 69, 127);
        router.controller(9, 69, 63);
        assert_eq!(router.extra_pedals.get(), [1 << 3, 1 << 5]);
        assert_eq!(
            drain(),
            vec![
                (3, 66, 127),
                (5, 69, 64),
                (7, 66, 127),
                (9, 69, 127),
                (9, 69, 63)
            ]
        );
        router.all_off();
        assert_eq!(router.extra_pedals.get(), [0, 0]);
        assert_eq!(drain(), vec![(3, 66, 0), (5, 69, 0)]);
        router.all_off();
        assert!(drain().is_empty());
        router.controller(4, 66, 127);
        router.controller(4, 69, 127);
        assert_eq!(drain(), vec![(4, 66, 127), (4, 69, 127)]);
        *router.fault.borrow_mut() = Some(OutputFault {
            errno: libc::EAGAIN,
            message: "injected".into(),
        });
        // A rejected post-fault attack must not create a false owner.
        router.controller(8, 66, 127);
        router.controller(4, 66, 0);
        assert_eq!(router.extra_pedals.get(), [1 << 4, 1 << 4]);
        assert!(drain().is_empty());
        assert!(router.poll_fault(Instant::now()).is_some());
        assert_eq!(router.extra_pedals.get(), [0, 0]);
        assert_eq!(drain(), vec![(4, 66, 0), (4, 69, 0)]);
        eprintln!("ALSA physical CC66/CC69 cleanup: PASS");
    }
    #[test]
    fn native_output_gain_and_zero_velocity_release_preserve_lighting() {
        let Ok(sink) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let name = format!("OSYN gain sink {}", std::process::id());
        sink.set_client_name(&CString::new(name.clone()).unwrap())
            .unwrap();
        sink.create_simple_port(
            &CString::new("Sink").unwrap(),
            PortCap::WRITE | PortCap::SUBS_WRITE,
            PortType::MIDI_GENERIC | PortType::APPLICATION,
        )
        .unwrap();
        let mut router = Router::open(&Settings {
            selected: Some(format!("{name} / Sink")),
            velocity_percent: 150,
            lights_channel: Some(15),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        router.note_on(1, 60, 40);
        router.note_on(1, 60, 0);
        assert!(!router.held.contains_key(&(1, 60)));
        router.set_lights(&std::collections::BTreeSet::from([67]));
        router.set_lights(&std::collections::BTreeSet::new());
        assert!(router.held.is_empty());
        assert!(router.lights.is_empty());
        let mut received = Vec::new();
        let limit = Instant::now() + Duration::from_secs(3);
        while received.len() < 4 && Instant::now() < limit {
            let mut input = sink.input();
            if let Ok(event) = input.event_input() {
                if let Some(note) = event.get_data::<EvNote>() {
                    received.push((event.get_type(), note.channel, note.note, note.velocity));
                }
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert_eq!(
            received,
            vec![
                (EventType::Noteon, 1, 60, 123),
                (EventType::Noteoff, 1, 60, 0),
                (EventType::Noteon, 15, 67, 1),
                (EventType::Noteoff, 15, 67, 0),
            ]
        );
        eprintln!("ALSA virtual native output gain: PASS");
    }

    #[test]
    fn player_channel_override_preserves_non_user_groups_and_cleanup() {
        let Ok(sink) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let name = format!("OSYN player groups {}", std::process::id());
        sink.set_client_name(&CString::new(name.clone()).unwrap())
            .unwrap();
        sink.create_simple_port(
            &CString::new("Sink").unwrap(),
            PortCap::WRITE | PortCap::SUBS_WRITE,
            PortType::MIDI_GENERIC | PortType::APPLICATION,
        )
        .unwrap();
        let mut router = Router::open(&Settings {
            selected: Some(format!("{name} / Sink")),
            lights_channel: Some(3),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        router.player_channel = Some(3);
        router.set_lights(&BTreeSet::from([60]));
        router.note_on(6, 61, 80);
        router.aux_on(AuxSource::Metronome, 2, 62, 90);
        router.aux_on(AuxSource::Test, 0, 63, 91);
        router.aux_on(AuxSource::Live(17), 1, 64, 92);
        assert!(router.lights.is_empty());
        assert_eq!(
            router.held.keys().copied().collect::<Vec<_>>(),
            vec![(0, 63), (2, 62), (3, 64), (6, 61)]
        );
        assert!(!router.can_cycle_player_channel());
        let drain = || {
            let mut input = sink.input();
            let mut messages = Vec::new();
            while let Ok(ev) = input.event_input() {
                if matches!(ev.get_type(), EventType::Noteon | EventType::Noteoff) {
                    let n = ev.get_data::<EvNote>().unwrap();
                    messages.push((ev.get_type(), n.channel, n.note, n.velocity));
                }
            }
            messages
        };
        assert_eq!(
            drain(),
            vec![
                (EventType::Noteon, 3, 60, 1),
                (EventType::Noteon, 6, 61, 80),
                (EventType::Noteon, 2, 62, 90),
                (EventType::Noteon, 0, 63, 91),
                (EventType::Noteoff, 3, 60, 0),
                (EventType::Noteon, 3, 64, 92),
            ]
        );
        router.all_off();
        assert_eq!(
            drain(),
            vec![
                (EventType::Noteoff, 0, 63, 0),
                (EventType::Noteoff, 2, 62, 0),
                (EventType::Noteoff, 3, 64, 0),
                (EventType::Noteoff, 6, 61, 0),
            ]
        );
        assert!(router.held.is_empty() && router.aux_held.is_empty());
        assert!(router.can_cycle_player_channel());
        eprintln!(
            "ALSA global player routing leaves score, test, metro and lighting groups independent: PASS"
        );
    }

    #[test]
    fn auxiliary_releases_never_consume_new_score_voices() {
        let Ok(sink) = Seq::open(None, Some(Direction::Capture), true) else {
            eprintln!("SKIP: ALSA sequencer unavailable");
            return;
        };
        let name = format!("OSYN source isolation {}", std::process::id());
        sink.set_client_name(&CString::new(name.clone()).unwrap())
            .unwrap();
        sink.create_simple_port(
            &CString::new("Sink").unwrap(),
            PortCap::WRITE | PortCap::SUBS_WRITE,
            PortType::MIDI_GENERIC | PortType::APPLICATION,
        )
        .unwrap();
        let mut router = Router::open(&Settings {
            selected: Some(format!("{name} / Sink")),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        router.aux_on(AuxSource::Live(17), 1, 60, 70);
        router.aux_on(AuxSource::Live(18), 1, 60, 80);
        router.aux_on(AuxSource::Metronome, 1, 60, 90);
        assert_eq!(router.held.get(&(1, 60)), Some(&3));
        router.aux_off(AuxSource::Live(17), 1, 60);
        router.aux_off(AuxSource::Live(17), 1, 60);
        assert_eq!(router.held.get(&(1, 60)), Some(&2));
        router.all_off();
        assert!(router.aux_held.is_empty() && router.held.is_empty());
        router.note_on(1, 60, 100);
        router.aux_off(AuxSource::Live(18), 1, 60);
        router.aux_off(AuxSource::Metronome, 1, 60);
        assert_eq!(router.held.get(&(1, 60)), Some(&1));
        router.user_notes = false;
        router.aux_on(AuxSource::Live(17), 1, 60, 70);
        router.aux_off(AuxSource::Live(17), 1, 60);
        assert_eq!(router.held.get(&(1, 60)), Some(&1));
        router.note_off(1, 60);
        assert!(router.held.is_empty() && router.aux_held.is_empty());
        let mut notes = Vec::new();
        let limit = Instant::now() + Duration::from_secs(2);
        while Instant::now() < limit {
            let mut input = sink.input();
            match input.event_input() {
                Ok(event) => {
                    if let Some(n) = event.get_data::<EvNote>() {
                        notes.push((event.get_type(), n.channel, n.note, n.velocity));
                    }
                }
                Err(_) => break,
            }
        }
        assert_eq!(
            notes,
            vec![
                (EventType::Noteon, 1, 60, 70),
                (EventType::Noteon, 1, 60, 80),
                (EventType::Noteon, 1, 60, 90),
                (EventType::Noteoff, 1, 60, 0),
                (EventType::Noteon, 1, 60, 100),
                (EventType::Noteoff, 1, 60, 0)
            ]
        );
        eprintln!("ALSA auxiliary source isolation: PASS");
    }
    #[test]
    fn output_profiles_restore_independent_devices_transactionally() {
        let path =
            std::env::temp_dir().join(format!("osyn-out-profiles-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        let mut settings = Settings::default();
        settings
            .select_device(Some("Piano Étage / USB".into()))
            .unwrap();
        settings.velocity_percent = 150;
        settings.lights_channel = Some(15);
        settings.metronome = false;
        settings.background_notes = false;
        let a = settings.profile();
        settings.select_device(Some("Second / USB".into())).unwrap();
        assert_eq!(settings.profile(), OutputProfile::default());
        settings.velocity_percent = 80;
        settings.user_notes = false;
        settings.percussion = false;
        let b = settings.profile();
        settings.save(&path).unwrap();
        let saved = Settings::load(&path);
        assert_eq!(saved, settings);
        settings
            .select_device(Some("Piano Étage / USB".into()))
            .unwrap();
        assert_eq!(settings.profile(), a);
        settings.save_selection(&path, &saved).unwrap();
        let mut restored = Settings::load(&path);
        restored.select_device(None).unwrap();
        assert_eq!(restored.profile(), OutputProfile::default());
        restored.select_device(Some("Second / USB".into())).unwrap();
        assert_eq!(restored.profile(), b);
        let bytes = fs::read(&path).unwrap();
        assert!(restored.save_selection(&path, &saved).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let encoded = settings.encode().unwrap();
        assert!(
            Settings::decode(&(encoded.clone() + "profile:41\t-,true,201,true,true,true\n"))
                .is_none()
        );
        assert!(Settings::decode(
            &(encoded
                + "profile:41\t-,true,100,true,true,true\nprofile:41\t-,true,100,true,true,true\n")
        )
        .is_none());
        let mut full = Settings {
            selected: Some("active".into()),
            velocity_percent: 150,
            ..Default::default()
        };
        for i in 0..MAX_SAVED_PROFILES {
            full.profiles.insert(format!("Device {i}"), a);
        }
        let before = full.clone();
        assert!(full.select_device(Some("New device".into())).is_err());
        assert_eq!(full, before);
        full.select_device(Some("Device 0".into())).unwrap();
        assert_eq!(full.profile(), a);
        assert_eq!(full.profiles.len(), MAX_SAVED_PROFILES);
        let _ = fs::remove_file(path);
    }
    #[test]
    fn settings_roundtrip_and_corrupt_values() {
        let path = std::env::temp_dir().join(format!("osyn-out-{}.tsv", std::process::id()));
        let _ = fs::remove_file(&path);
        let settings = Settings {
            selected: Some("Device / Port".into()),
            local_audio: false,
            lights_channel: Some(12),
            metronome: false,
            velocity_percent: 150,
            user_notes: false,
            background_notes: false,
            percussion: true,
            ..Default::default()
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
        // Files written before the option keep the original default (on).
        fs::write(&path, "OMOUT1\ndevice\tPort\nlocal\ttrue\nlights\t-\n").unwrap();
        assert!(Settings::load(&path).metronome);
        assert_eq!(Settings::load(&path).velocity_percent, 100);
        fs::write(
            &path,
            "OMOUT1\ndevice\tPort\nlocal\ttrue\nlights\t15\nmetronome\tfalse\nvelocity\t0\n",
        )
        .unwrap();
        let migrated = Settings::load(&path);
        assert_eq!(migrated.velocity_percent, 1);
        assert_eq!(migrated.selected.as_deref(), Some("Port"));
        assert_eq!(migrated.lights_channel, Some(15));
        assert!(!migrated.metronome);
        migrated.save(&path).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("velocity\t1\n"));
        assert!(
            Settings {
                velocity_percent: 0,
                ..migrated
            }
            .encode()
            .is_err()
        );
        fs::write(&path, "OMOUT1\nvelocity\t201\n").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        fs::write(&path, "OMOUT1\ndevice\tPort\nlights\t255\nlocal\ttrue\n").unwrap();
        assert_eq!(Settings::load(&path).lights_channel, None);
        assert!(Settings::load(&path).local_audio);
        let _ = fs::remove_file(path);
    }
}

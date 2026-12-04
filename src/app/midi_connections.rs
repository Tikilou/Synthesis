// SPDX-License-Identifier: AGPL-3.0-only
//! MIDI connection preferences and device selection.

use super::Screen;
use super::State;
use crate::audio;
use crate::midi;
use crate::midi_devices;
use crate::midi_hotplug;
use crate::midi_input;
use crate::midi_keyboard;
use crate::midi_output;
use crate::midi_prefs;
use crate::practice_input;
use std::collections::HashSet;
use std::time::Instant;

pub(crate) fn should_show_device_disconnect(screen: Screen, lost: bool) -> bool {
    screen == Screen::Play && lost
}

impl State {
    pub(crate) fn choose_midi_input(&mut self, mode: midi_prefs::Mode) {
        if mode == self.midi_input_state.midi_input_mode {
            return;
        }
        if let Err(e) = mode.save_changes(
            &midi_prefs::Mode::default_path(),
            &self.midi_input_state.midi_input_mode,
        ) {
            self.message = format!("Configuration MIDI non enregistrée : {e}");
            return;
        }
        self.midi_input_state.midi_input_mode = mode;
        self.sync_hotplug_input();
        self.message = format!(
            "Entrée MIDI : {}",
            self.midi_input_state.midi_input_mode.display()
        );
    }
    pub(crate) fn release_midi_notes(&mut self) {
        // A changed profile must not leave hanging notes or commit an
        // incomplete chord as though the user had released it deliberately.
        self.free_session.free_score.cancel_pending();
        let released: Vec<_> = self.midi_pressed.drain().collect();
        self.reconcile_caption_manual();
        for &(channel, pitch) in &released {
            if self.free_session.free_play {
                self.free_session.free_recorder.note_off(channel, pitch);
            }
            if (channel != 0 || !practice_input::manual_pitch_held(pitch, &self.pressed))
                && let Some(audio) = &self.audio_state.synth
            {
                audio.stop(channel, pitch);
            }
        }
        // Reconfiguration is a logical release, including the duration assessment.
        for pitch in released
            .iter()
            .map(|&(_, pitch)| pitch)
            .collect::<HashSet<_>>()
        {
            if !practice_input::pitch_held(pitch, &self.pressed, &self.midi_pressed) {
                self.learning_release(pitch);
            }
        }
        for channel in self.midi_input_state.midi_sustain.drain() {
            if self.free_session.free_play {
                self.free_session.free_recorder.controller(channel, 64, 0);
            }
            if let Some(audio) = &self.audio_state.synth {
                audio.controller(channel, 64, 0);
            }
        }
    }
    pub(crate) fn midi_keyboard_bounds(&self) -> midi_keyboard::Keyboard {
        let row = self.settings_item_rect(8);
        midi_keyboard::Keyboard {
            x: row.x + 8.,
            y: row.y + row.h + 44.,
            w: row.w - 16.,
            h: 75.,
        }
    }
    pub(crate) fn choose_midi_keyboard_pitch(&mut self, pitch: u8) {
        let Some(settings) = self.selected_midi_settings() else {
            return;
        };
        let (low, high) = self
            .midi_keyboard_bounds()
            .adjusted(settings.low, settings.high, pitch);
        if low != settings.low {
            self.set_midi_device_bounds(5, low);
        } else if high != settings.high {
            self.set_midi_device_bounds(6, high);
        }
    }
    pub(crate) fn set_midi_device_bounds(&mut self, index: usize, value: u8) {
        let midi_prefs::Mode::Named(name) = &self.midi_input_state.midi_input_mode else {
            return;
        };
        let name = name.clone();
        let mut profile = self.midi_input_state.midi_profiles.get(&name);
        match index {
            5 => profile.low = value.min(profile.high),
            6 => profile.high = value.max(profile.low),
            _ => return,
        }
        if !profile.valid() {
            return;
        }
        self.save_midi_profile(&name, profile);
    }
    pub(crate) fn save_midi_profile(&mut self, name: &str, settings: midi_devices::DeviceSettings) {
        let updated = match self.midi_input_state.midi_profiles.update(
            &midi_devices::Profiles::default_path(),
            name,
            settings,
        ) {
            Ok(updated) => updated,
            Err(e) => {
                self.message = format!("Réglage MIDI non enregistré : {e}");
                return;
            }
        };
        self.release_midi_notes();
        if let Some(worker) = &self.midi_input_state.midi_worker {
            worker.set_profiles(updated.clone());
        }
        self.midi_input_state.midi_profiles = updated;
        self.message = format!(
            "Clavier {} : volume {} %, notes MIDI {}..{}",
            name, settings.volume, settings.low, settings.high
        );
    }
    pub(crate) fn selected_midi_settings(&self) -> Option<midi_devices::DeviceSettings> {
        match &self.midi_input_state.midi_input_mode {
            midi_prefs::Mode::Named(name) => Some(self.midi_input_state.midi_profiles.get(name)),
            _ => None,
        }
    }
    pub(crate) fn adjust_midi_device(&mut self, field: usize, direction: i16) {
        let midi_prefs::Mode::Named(name) = &self.midi_input_state.midi_input_mode else {
            self.message = "Sélectionnez un clavier dans la ligne Périphériques".into();
            return;
        };
        let name = name.clone();
        let mut settings = self.midi_input_state.midi_profiles.get(&name);
        match field {
            4 => settings.volume = (i16::from(settings.volume) + direction * 5).clamp(0, 200) as u8,
            5 => {
                settings.low =
                    (i16::from(settings.low) + direction).clamp(0, i16::from(settings.high)) as u8
            }
            6 => {
                settings.high =
                    (i16::from(settings.high) + direction).clamp(i16::from(settings.low), 127) as u8
            }
            7 => settings = midi_devices::DeviceSettings::default(),
            _ => return,
        }
        self.save_midi_profile(&name, settings);
    }
}

pub(crate) struct MidiInputState {
    pub(crate) midi_rx: midi_input::MidiReceiver,
    pub(crate) midi_worker: Option<midi_input::MidiWorker>,
    pub(crate) midi_owner_since: Option<Instant>,
    pub(crate) midi_sustain: HashSet<u8>,
    pub(crate) midi_input_mode: midi_prefs::Mode,
    pub(crate) midi_hotplug: midi_hotplug::Hotplug,
    pub(crate) midi_profiles: midi_devices::Profiles,
    pub(crate) midi_device_names: Vec<String>,
    pub(crate) midi_devices: usize,
    pub(crate) midi_disconnect_visible: bool,
}

pub(crate) struct MidiOutputState {
    pub(crate) output_settings: midi_output::Settings,
    pub(crate) output_names: Vec<String>,
    pub(crate) output_page: usize,
    pub(crate) output_result:
        Option<std::sync::mpsc::Receiver<Result<audio::OutputChange, String>>>,
    pub(crate) output_pending: Option<midi_output::Settings>,
    pub(crate) output_saved: midi_output::Settings,
    pub(crate) output_active: bool,
    pub(crate) output_connected: std::collections::BTreeSet<String>,
    pub(crate) output_save_requested: bool,
    pub(crate) output_status: String,
    pub(crate) output_test_result: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    pub(crate) last_lights: crate::native_midi_routing::LightingFrame,
    pub(crate) last_lights_occupied: Option<u16>,
    pub(crate) lights_song: std::sync::Weak<midi::Song>,
    pub(crate) lights_mask: u16,
}

impl MidiInputState {
    pub(super) fn new(
        midi_rx: midi_input::MidiReceiver,
        midi_worker: midi_input::MidiWorker,
        midi_input_mode: midi_prefs::Mode,
        midi_hotplug: midi_hotplug::Hotplug,
        midi_profiles: midi_devices::Profiles,
    ) -> Self {
        Self {
            midi_rx,
            midi_worker: Some(midi_worker),
            midi_owner_since: None,
            midi_sustain: HashSet::new(),
            midi_input_mode,
            midi_hotplug,
            midi_profiles,
            midi_device_names: Vec::new(),
            midi_devices: 0,
            midi_disconnect_visible: false,
        }
    }
}

impl MidiOutputState {
    pub(super) fn new(
        output_settings: midi_output::Settings,
        output_saved: midi_output::Settings,
        output_result: Option<std::sync::mpsc::Receiver<Result<audio::OutputChange, String>>>,
        output_pending: Option<midi_output::Settings>,
    ) -> Self {
        Self {
            output_settings,
            output_names: Vec::new(),
            output_page: 0,
            output_result,
            output_pending,
            output_saved,
            output_active: false,
            output_connected: Default::default(),
            output_save_requested: false,
            output_status: "Sortie MIDI non confirmée".into(),
            output_test_result: None,
            last_lights: Default::default(),
            last_lights_occupied: None,
            lights_song: Default::default(),
            lights_mask: 0,
        }
    }
}

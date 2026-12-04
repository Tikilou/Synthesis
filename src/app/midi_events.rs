// SPDX-License-Identifier: AGPL-3.0-only
//! MIDI event receipt and batch processing.

use super::Screen;
use super::State;
use super::should_show_device_disconnect;
use crate::learning;
use crate::midi_input;
use crate::practice_input;
use std::time::Instant;

impl State {
    pub(crate) fn receive_midi(
        &mut self,
        message: midi_input::MidiMessage,
        input_age: f64,
        cleanup: bool,
    ) {
        use midi_input::MidiMessage as M;
        if cleanup || matches!(&message, M::DeviceLost) {
            self.free_session.free_score.cancel_pending();
        }
        if self.diagnostic_log.enabled() {
            let line = match &message {
                M::NoteOn {
                    channel,
                    pitch,
                    velocity,
                } => format!(
                    "MIDI NoteOn ch={channel} pitch={pitch} velocity={velocity} age_ms={:.1}",
                    input_age * 1000.
                ),
                M::NoteOff { channel, pitch } => format!(
                    "MIDI NoteOff ch={channel} pitch={pitch} age_ms={:.1}",
                    input_age * 1000.
                ),
                M::Control {
                    channel,
                    controller,
                    value,
                } => format!(
                    "MIDI Control ch={channel} cc={controller} value={value} age_ms={:.1}",
                    input_age * 1000.
                ),
                M::Program { channel, program } => format!(
                    "MIDI ProgramChange ch={channel} program={program} age_ms={:.1}",
                    input_age * 1000.
                ),
                M::PitchBend { channel, value } => format!(
                    "MIDI PitchBend ch={channel} value={value} age_ms={:.1}",
                    input_age * 1000.
                ),
                M::KeyPressure {
                    channel,
                    key,
                    value,
                } => format!(
                    "MIDI KeyPressure ch={channel} key={key} value={value} age_ms={:.1}",
                    input_age * 1000.
                ),
                M::ChannelPressure { channel, value } => format!(
                    "MIDI ChannelPressure ch={channel} value={value} age_ms={:.1}",
                    input_age * 1000.
                ),
                M::Transport(command) => format!("MIDI transport {command:?}"),
                M::DeviceCount(count) => format!("MIDI device count={count}"),
                M::DeviceList(names) => format!("MIDI device list={names:?}"),
                M::Inventory(..) => "MIDI inventory".into(),
                M::DeviceLost => "MIDI device lost".into(),
                M::LiveLaneLimit => "MIDI live lane limit reached".into(),
            };
            if let Err(error) = self.diagnostic_log.record(&line) {
                self.message = format!("Erreur du journal de diagnostic : {error}");
            }
        }
        match message {
            M::Transport(command) => {
                if !cleanup {self.dispatch_mmc(command);}
            }
            M::DeviceCount(count) => self.midi_input_state.midi_devices = count,
            M::DeviceList(names) => self.midi_input_state.midi_device_names = names,
            M::Inventory(inputs,outputs) => self.hotplug_inventory(inputs,outputs),
            M::DeviceLost => {
                if self.hotplug_input_lost() {
                    self.midi_notice("Connexion MIDI interrompue",self.visual_layout.theme.text("Le clavier est déconnecté. Il sera reconnecté automatiquement.").into(),false);
                    if should_show_device_disconnect(self.screen, true) {self.midi_input_state.midi_disconnect_visible=true;}
                }
            }
            M::LiveLaneLimit => {
                self.message = "Toutes les voies MIDI live disponibles sont utilisées : déconnectez une source inactive".into()
            }
            M::NoteOn {
                channel,
                pitch,
                velocity,
            } => {
                if self.screen == Screen::Play && channel < 48 && pitch < 128 {
                    let already_held =
                        practice_input::pitch_held(pitch, &self.pressed, &self.midi_pressed);
                    let fresh = self.midi_pressed.insert((channel, pitch));
                    if fresh {
                        if !crate::synth::EXTERNAL_PERCUSSION_LANES.contains(&channel) {
                            self.note_caption.press(true, channel, pitch, input_age);
                            if channel!=9 { self.free_score_attack(pitch,velocity); }
                            self.cinema_manual_attack(pitch,velocity,input_age);
                        }
                        if self.free_session.free_play {
                            self.free_session.free_recorder.note_on(channel, pitch, velocity);
                        }
                        if (channel != 0 || !practice_input::manual_pitch_held(pitch, &self.pressed))
                            && let Some(s) = &self.audio_state.synth {
                                s.start(channel, pitch, velocity.max(1));
                            }
                        if !already_held||(self.practice_session.rhythm.is_none()&&self.practice_session.lesson.as_ref().is_some_and(learning::Lesson::native_active)){
                            self.learning_hit(pitch,input_age);
                        }
                    }
                }
            }
            M::NoteOff { channel, pitch } => {
                if self.midi_pressed.remove(&(channel, pitch)) {
                    if self.free_session.free_play {
                        self.free_session.free_recorder.note_off(channel, pitch);
                    }
                    if (channel != 0 || !practice_input::manual_pitch_held(pitch, &self.pressed))
                        && let Some(s) = &self.audio_state.synth {
                            s.stop(channel, pitch);
                        }
                    if !practice_input::pitch_held(pitch,&self.pressed,&self.midi_pressed)
                        ||(self.practice_session.rhythm.is_none()&&self.practice_session.lesson.as_ref().is_some_and(learning::Lesson::native_active)){
                        self.learning_release_aged(pitch, input_age);
                    }
                }
            }
            M::Control {
                channel,
                controller,
                value,
            } => {
                if self.free_session.free_play && !cleanup {
                    self.free_session.free_recorder.controller(channel, controller, value);
                }
                if self.screen == Screen::Play && controller == 64 {
                    if value >= 64 { self.midi_input_state.midi_sustain.insert(channel); } else { self.midi_input_state.midi_sustain.remove(&channel); }
                }
                if controller==123&&!cleanup&&self.practice_session.rhythm.is_none(){
                    if let Some(lesson)=&mut self.practice_session.lesson{
                        let at=if self.midi_batch_active{lesson.current_wait_position().unwrap_or(self.transport_clock.seconds)}else{self.transport_clock.seconds};
                        lesson.all_off_at(at);
                    }
                    self.sync_native_feedback();
                }
                // A disconnected ALSA source sends CC120 before a virtual
                // lane is reused. Clear its logical pressed keys too, or
                // the next owner of that lane could have ignored NoteOns.
                if controller == 120 || controller == 123 {
                    let released: Vec<_> = self
                        .midi_pressed
                        .iter()
                        .copied()
                        .filter(|&(c, _)| c == channel)
                        .collect();
                    for (c, pitch) in released {
                        self.midi_pressed.remove(&(c, pitch));
                        if self.free_session.free_play {
                            self.free_session.free_recorder.note_off(c, pitch);
                        }
                        if (c != 0 || !practice_input::manual_pitch_held(pitch, &self.pressed))
                            && let Some(audio) = &self.audio_state.synth {
                                audio.stop(c, pitch);
                            }
                        if !practice_input::pitch_held(pitch, &self.pressed, &self.midi_pressed) {
                            self.learning_release_aged(pitch, input_age);
                        }
                    }
                }
                if cleanup {
                    if controller == 120 {
                        if self.midi_input_state.midi_sustain.remove(&channel) {
                            if self.free_session.free_play { self.free_session.free_recorder.controller(channel, 64, 0); }
                            if let Some(s) = &self.audio_state.synth { s.controller(channel, 64, 0); }
                        }
                        if let Some(s) = &self.audio_state.synth { s.reset_input_lane(channel); }
                    }
                } else if self.screen == Screen::Play
                    && let Some(s) = &self.audio_state.synth {
                        s.controller(channel, controller, value);
                    }
            }
            M::Program { channel, program } => {
                if cleanup { return; }
                if self.free_session.free_play {
                    self.free_session.free_recorder.program(channel, program);
                }
                if self.screen == Screen::Play
                    && let Some(s) = &self.audio_state.synth {
                        s.program(channel, program);
                    }
            }
            M::PitchBend { channel, value } => {
                if cleanup { return; }
                if self.free_session.free_play {
                    self.free_session.free_recorder.pitch_bend(channel, value);
                }
                if self.screen == Screen::Play
                    && let Some(s) = &self.audio_state.synth {
                        s.pitch_bend(channel, value);
                    }
            }
            M::KeyPressure {
                channel,
                key,
                value,
            } => {
                if self.free_session.free_play {
                    self.free_session.free_recorder.key_pressure(channel, key, value);
                }
                if self.screen == Screen::Play
                    && let Some(audio) = &self.audio_state.synth {
                        audio.key_pressure(channel, key, value);
                    }
            }
            M::ChannelPressure { channel, value } => {
                if self.free_session.free_play {
                    self.free_session.free_recorder.channel_pressure(channel, value);
                }
                if self.screen == Screen::Play
                    && let Some(audio) = &self.audio_state.synth {
                        audio.channel_pressure(channel, value);
                    }
            }
        }
        self.reconcile_caption_manual();
        self.free_score_reconcile();
        self.sync_free_roll();
    }

    pub(crate) fn drain_midi_packets(&mut self, midi_owner_since: Option<Instant>) -> bool {
        let mut changed = false;
        self.midi_batch_active = true;
        for _ in 0..2048 {
            let Ok(packet) = self.midi_input_state.midi_rx.try_recv() else {
                break;
            };
            // An MMC binding can reconfigure input while this FIFO is
            // draining. Re-read the requested generation for each packet.
            let requested_generation = self
                .midi_input_state
                .midi_worker
                .as_ref()
                .map_or(0, midi_input::MidiWorker::generation);
            if !packet.accepts_generation(requested_generation) {
                continue;
            }
            if !packet.discovery()
                && !midi_owner_since.is_some_and(|since| packet.received_at >= since)
            {
                continue;
            }
            let repeat = match &packet.message {
                midi_input::MidiMessage::DeviceCount(n) => *n == self.midi_input_state.midi_devices,
                midi_input::MidiMessage::DeviceList(names) => {
                    *names == self.midi_input_state.midi_device_names
                }
                midi_input::MidiMessage::Inventory(inputs, outputs) => {
                    self.hotplug_inventory_matches(inputs, outputs)
                }
                _ => false,
            };
            let age = packet.age_seconds(Instant::now());
            let cleanup = packet.cleanup();
            self.free_session
                .free_recorder
                .set_input_time(Some(packet.received_at));
            self.receive_midi(packet.message, age, cleanup);
            self.free_session.free_recorder.set_input_time(None);
            changed |= !repeat;
        }
        self.finish_midi_batch();
        changed
    }
}

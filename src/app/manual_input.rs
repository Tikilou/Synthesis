// SPDX-License-Identifier: AGPL-3.0-only
//! Manual note sources, free roll and release handling.

use super::Screen;
use super::SpeedInput;
use super::State;
use crate::practice_input;
use crate::synth;
use std::time::Instant;

impl State {
    pub(crate) fn manual_note_source(&mut self, pitch: u8, down: bool, source: u8) {
        self.manual_note_at(pitch, down, source, None);
    }
    pub(crate) fn manual_note_at(
        &mut self,
        pitch: u8,
        down: bool,
        source: u8,
        desktop_ms: Option<u32>,
    ) {
        if down {
            let already_held = practice_input::pitch_held(pitch, &self.pressed, &self.midi_pressed);
            let manual_held = practice_input::manual_pitch_held(pitch, &self.pressed);
            let fresh = self.pressed.insert((source, pitch));
            if fresh {
                self.note_caption.press_desktop(source, pitch, desktop_ms);
                self.free_score_attack(pitch, 100);
                self.cinema_manual_attack(pitch, 100, 0.);
                if !manual_held && self.free_session.free_play && self.screen == Screen::Play {
                    self.free_session.free_recorder.note_on(0, pitch, 100);
                }
                if !manual_held
                    && !self.midi_pressed.contains(&(0, pitch))
                    && let Some(s) = &self.audio_state.synth
                {
                    s.start(0, pitch, 100);
                }
                if !already_held {
                    self.learning_hit_at(pitch, 0., desktop_ms);
                }
            }
        } else if self.pressed.remove(&(source, pitch))
            && !practice_input::manual_pitch_held(pitch, &self.pressed)
        {
            if self.free_session.free_play {
                self.free_session.free_recorder.note_off(0, pitch);
            }
            if !self.midi_pressed.contains(&(0, pitch))
                && let Some(s) = &self.audio_state.synth
            {
                s.stop(0, pitch);
            }
            if !practice_input::pitch_held(pitch, &self.pressed, &self.midi_pressed) {
                self.learning_release_at(pitch, 0., desktop_ms);
            }
        }
        self.reconcile_caption_manual();
        self.free_score_reconcile();
        self.sync_free_roll();
    }
    pub(crate) fn sync_free_roll(&mut self) -> bool {
        if self.free_session.free_play && self.screen == Screen::Play {
            self.free_session.free_roll.sync_colored(
                Instant::now(),
                self.pressed
                    .iter()
                    .copied()
                    .chain(
                        self.midi_pressed
                            .iter()
                            .filter(|&&(s, _)| {
                                s != 9 && !synth::EXTERNAL_PERCUSSION_LANES.contains(&s)
                            })
                            .map(|&(s, p)| (s + 16, p)),
                    )
                    .chain(
                        self.free_session
                            .free_score_transport
                            .iter()
                            .flat_map(|t| t.active().map(|p| (255, p))),
                    ),
                self.free_session.free_recorder.live_color(),
            )
        } else {
            self.free_session.free_roll.clear();
            false
        }
    }
    pub(crate) fn release_mouse(&mut self) {
        self.commit_timbre_volume_drag();
        if self
            .transport_clock
            .speed_repeat
            .is_some_and(|r| r.input == SpeedInput::Mouse)
        {
            self.transport_clock.speed_repeat = None;
        }
        if let Some(pitch) = self.mouse_pitch.take() {
            self.manual_note_source(pitch, false, 1);
        }
    }
    pub(crate) fn release_desktop_inputs(&mut self) {
        self.part_editor.timbre_volume_drag = None;
        self.free_session.free_score.cancel_pending();
        self.free_session.free_score_keys.clear();
        self.transport_clock.speed_repeat = None;
        self.mouse_pitch = None;
        let held: Vec<_> = self.pressed.iter().copied().collect();
        for (source, pitch) in held {
            self.manual_note_source(pitch, false, source);
        }
    }
}

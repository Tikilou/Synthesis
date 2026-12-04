// SPDX-License-Identifier: AGPL-3.0-only
//! Piano coordinate mapping, range and zoom.

use super::State;
#[cfg(test)]
use super::UI_W;
use super::notify_shared_preferences;
use crate::keyboard_zoom;
use crate::midi_prefs;
use crate::visible_notes;

pub(crate) fn black(k: u8) -> bool {
    matches!(k % 12, 1 | 3 | 6 | 8 | 10)
}
pub(crate) fn white_before(k: u8) -> u16 {
    let map = [0, 1, 1, 2, 2, 3, 4, 4, 5, 5, 6, 6];
    (u16::from(k) / 12) * 7 + map[usize::from(k % 12)]
}
/// Count white keys in the inclusive range low..=high. white_before counts keys strictly below k,
/// so the upper endpoint counts only if it is white. Do not reserve an extra key when the range
/// ends on a black key.
pub(crate) fn white_count(low: u8, high: u8) -> u16 {
    if low > high {
        return 0;
    }
    white_before(high) + if black(high) { 0 } else { 1 } - white_before(low)
}
#[cfg(test)]
pub(crate) fn piano_hit(x: f64, y: f64, low: u8, high: u8) -> Option<u8> {
    piano_hit_width(x, y, low, high, UI_W)
}
/// The keyboard never exceeds the 88 piano keys (A0..C8). Its range is determined by the zoom mode,
/// not the screen width; a wider window makes keys wider.
pub(crate) fn expand_piano_range(low: u8, high: u8, _width: f64) -> (u8, u8) {
    let low = low.max(keyboard_zoom::LOWEST);
    let high = high.min(keyboard_zoom::HIGHEST);
    if low > high {
        (keyboard_zoom::LOWEST, keyboard_zoom::HIGHEST)
    } else {
        (low, high)
    }
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct PianoGeometry {
    pub(crate) first_white: u16,
    pub(crate) white_width: f64,
    pub(crate) origin: f64,
}
impl PianoGeometry {
    pub(crate) fn new(low: u8, high: u8, width: f64, limit_stretch: bool) -> Self {
        let leading = if black(low) { 0.33 } else { 0. };
        let trailing = if black(high) { 0.33 } else { 0. };
        let span = f64::from(white_count(low, high)) + leading + trailing;
        let white_width =
            (width / span.max(0.66)).min(if limit_stretch { 56. } else { f64::INFINITY });
        Self {
            first_white: white_before(low),
            white_width,
            origin: (width - span * white_width) / 2. + leading * white_width,
        }
    }
    pub(crate) fn x(self, pitch: u8) -> f64 {
        self.origin + f64::from(white_before(pitch) - self.first_white) * self.white_width
    }
}
#[cfg(test)]
pub(crate) fn piano_hit_width(x: f64, y: f64, low: u8, high: u8, width: f64) -> Option<u8> {
    piano_hit_geometry(
        x,
        y,
        low,
        high,
        width,
        PianoGeometry::new(low, high, width, false),
    )
}
pub(crate) fn piano_hit_geometry(
    x: f64,
    y: f64,
    low: u8,
    high: u8,
    width: f64,
    geometry: PianoGeometry,
) -> Option<u8> {
    if !(0. ..width).contains(&x) || !(620. ..766.).contains(&y) {
        return None;
    }
    let ww = geometry.white_width;
    // Black keys are painted above white keys, and must win hit-testing.
    if y < 710. {
        for pitch in low..=high {
            if !black(pitch) {
                continue;
            }
            let key_x = geometry.x(pitch) - ww * 0.33;
            if x >= key_x && x < key_x + ww * 0.66 {
                return Some(pitch);
            }
        }
    }
    for pitch in low..=high {
        if black(pitch) {
            continue;
        }
        let key_x = geometry.x(pitch);
        if x >= key_x && x < key_x + ww {
            return Some(pitch);
        }
    }
    None
}
pub(crate) fn hit(x: f64, y: f64, rx: f64, ry: f64, w: f64, h: f64) -> bool {
    x >= rx && x < rx + w && y >= ry && y < ry + h
}

impl State {
    /// Song note range, cached when loading MIDI.
    pub(crate) fn song_range(&self) -> (u8, u8) {
        self.visible_notes
            .as_ref()
            .map_or((36, 96), visible_notes::VisibleNotes::pitch_range)
    }
    pub(crate) fn note_range(&self) -> (u8, u8) {
        if self.zoom.mode == keyboard_zoom::Mode::MyKeys {
            let mut bounds: Option<(u8, u8)> = None;
            // The configured named keyboard remains the selected physical
            // range even before ALSA discovery completes or while disconnected.
            let names: Vec<&String> = match &self.midi_input_state.midi_input_mode {
                midi_prefs::Mode::Named(name) => vec![name],
                midi_prefs::Mode::All => self.midi_input_state.midi_device_names.iter().collect(),
                midi_prefs::Mode::Disabled => Vec::new(),
                midi_prefs::Mode::Selected(names) => names.iter().collect(),
            };
            for name in names {
                let settings = self.midi_input_state.midi_profiles.get(name);
                let delta = 12 * i16::from(self.hardware_octave);
                let low = (i16::from(settings.low) + delta).max(i16::from(keyboard_zoom::LOWEST));
                let high =
                    (i16::from(settings.high) + delta).min(i16::from(keyboard_zoom::HIGHEST));
                if low <= high {
                    let (low, high) = (low as u8, high as u8);
                    bounds = Some(bounds.map_or((low, high), |(a, b)| (a.min(low), b.max(high))));
                }
            }
            bounds.unwrap_or_else(|| self.desktop_key_range())
        } else {
            self.zoom.range(self.song_range())
        }
    }
    pub(crate) fn piano_geometry(&self, low: u8, high: u8) -> PianoGeometry {
        // Song framing historically fills the entire window. For an
        // explicitly selected physical/manual/fixed-size keyboard, cap
        // width rather than stretching a handful of keys into giant slabs.
        PianoGeometry::new(
            low,
            high,
            self.visual_layout.stage_width,
            !matches!(
                self.zoom.mode,
                keyboard_zoom::Mode::Song | keyboard_zoom::Mode::MyNotes
            ),
        )
    }
    pub(crate) fn desktop_key_range(&self) -> (u8, u8) {
        let base = (60i16 + 12 * i16::from(self.desktop_octave)) as u8;
        (base, base + 17)
    }
    pub(crate) fn shift_hardware_octave(&mut self, direction: i8) {
        if !self.midi_pressed.is_empty() {
            self.message = "Relâchez les notes MIDI avant de changer d'octave".into();
            return;
        }
        let next = (self.hardware_octave + direction.clamp(-1, 1)).clamp(-5, 5);
        if next == self.hardware_octave {
            return;
        }
        self.release_midi_notes();
        if let Some(worker) = &self.midi_input_state.midi_worker {
            worker.set_input_octave(next);
        }
        self.hardware_octave = next;
        // Keyboard lights follow the inverse shift; force the next refresh.
        self.midi_output_state.last_lights_occupied = None;
        self.message = format!(
            "Octave des entrées MIDI : {:+} (percussions inchangées)",
            next
        );
    }
    pub(crate) fn shift_desktop_octave(&mut self, direction: i8) {
        if self.pressed.iter().any(|&(source, _)| source == 0) {
            self.message = "Relâchez les touches de l'ordinateur avant de changer d'octave".into();
            return;
        }
        self.desktop_octave = (self.desktop_octave + direction.clamp(-1, 1)).clamp(-3, 2);
        self.message = format!("Octave du clavier ordinateur : {:+}", self.desktop_octave);
    }
    pub(crate) fn save_zoom(&mut self, previous: keyboard_zoom::Zoom) {
        if let Err(error) = self
            .zoom
            .save_changes(&keyboard_zoom::Zoom::default_path(), &previous)
        {
            self.zoom = previous;
            self.message = format!("Cadrage clavier non enregistré : {error}");
        } else {
            notify_shared_preferences();
        }
    }
}

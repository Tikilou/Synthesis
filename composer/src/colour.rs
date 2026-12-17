// SPDX-License-Identifier: MIT
//! What gives each style its own colour: the room it plays in (echoes in time with the music), an arpeggio that
//! ripples where the band thins out or gives everything, a second voice on the last theme, the voice of its pads and
//! its drums (the sound itself is left to FluidSynth). Consoles have no voice to spare for any of this.

use crate::conductor::{temper, Mood, Temper};
/// Whether the arpeggio sounds on this sixteenth. `within` is the bar of the section.
pub fn ripples(style: u8, mood: Mood, within: usize, step: u32) -> bool {
    // chiptune, classical, folk, game, synthwave, techno, lo-fi, celtic
    if !matches!(style % 16, 0 | 2 | 3 | 4 | 8 | 9 | 13 | 15) {
        return false;
    }
    match mood {
        Mood::Air => within >= 1 && step.is_multiple_of(2),
        Mood::Break => step.is_multiple_of(3),
        Mood::Peak if temper(style) == Temper::Electric => !step.is_multiple_of(4),
        Mood::Peak => step % 4 == 2,
        _ => false,
    }
}

/// The interval of the second voice that joins the melody in the last theme.
pub fn shine(style: u8) -> Option<i8> {
    match style % 16 {
        0 | 4 | 8 => Some(12),
        // the clang of the cowbell, a fifth above
        5 => Some(7),
        // the drone of the pipes, an octave below
        15 => Some(-12),
        _ => None,
    }
}

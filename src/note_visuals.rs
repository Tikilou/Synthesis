// SPDX-License-Identifier: AGPL-3.0-only
use crate::{
    Color, advanced_parts_screen,
    midi::Note,
    parts::{self, Assignments, Part},
};

/// Background of the falling-note area.
pub(crate) fn falling_background() -> Color {
    Color::rgba(48. / 255., 48. / 255., 48. / 255., 1.)
}
/// Relative contrast threshold for muted notes. Some palette colors cannot reach a fixed 3:1 ratio
/// even when opaque, so preserve a fraction of each color's original contrast.
pub(crate) const READABLE_FRACTION: f64 = 0.6;
/// Minimum opacity for background or muted notes, including on light themes.
const MIN_ALPHA: f64 = 0.45;
fn linear(value: f64) -> f64 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}
fn luminance(color: Color) -> f64 {
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}
fn over(foreground: Color, background: Color) -> Color {
    let a = foreground.a;
    Color::rgba(
        foreground.r * a + background.r * (1. - a),
        foreground.g * a + background.g * (1. - a),
        foreground.b * a + background.b * (1. - a),
        1.,
    )
}
/// WCAG contrast ratio between two opaque colors.
pub(crate) fn contrast(a: Color, b: Color) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}
/// Find the lowest opacity that preserves hue and achieves the target contrast against background;
/// return 1.0 if an opaque note cannot reach it.
fn readable_alpha(color: Color, background: Color, fraction: f64) -> f64 {
    let mut opaque = color;
    opaque.a = 1.;
    let wanted = contrast(opaque, background) * fraction;
    let mut alpha = MIN_ALPHA;
    while alpha < 1. {
        let mut candidate = color;
        candidate.a = alpha;
        if contrast(over(candidate, background), background) >= wanted {
            return alpha;
        }
        alpha += 0.01;
    }
    1.
}

pub(crate) fn shade(parts: Option<&Assignments>, note: &Note, active: bool) -> Option<Color> {
    let fallback = || {
        let index = (note.track % 6) as u8;
        let mut color = advanced_parts_screen::native_palette(index, false);
        if active {
            color = brighten(color);
        }
        color
    };
    if note.channel == 9 {
        return parts.is_none_or(|p| p.note_audible(note)).then(fallback);
    }
    let Some(parts) = parts else {
        return Some(fallback());
    };
    let part = Part::of(note);
    let Some(role) = parts.note_role(note) else {
        return Some(fallback());
    };
    if role == parts::Role::Discard {
        return None;
    }
    let prepared_color = parts.prepared_note_color(note);
    if role == parts::Role::Unassigned
        && prepared_color.is_none()
        && parts.effective_color_index(part, role).is_none()
        && parts.note_audible(note)
    {
        return Some(fallback());
    }
    let mut color = prepared_color
        .or_else(|| parts.split_note_color_index(note))
        .map(advanced_parts_screen::palette)
        .unwrap_or_else(|| advanced_parts_screen::part_color(parts, part, role));
    let background = falling_background();
    if role == parts::Role::Background {
        color.a = readable_alpha(color, background, 0.7);
    } else {
        color.a = 0.91;
    }
    if !parts.note_audible(note) {
        // Muting preserves the part's hue and reduces only opacity to the readable threshold.
        color.a = readable_alpha(color, background, READABLE_FRACTION);
    } else if active {
        // Highlight a currently sounding note without replacing its chosen
        // instrument identity with the single yellow legacy highlight.
        color = brighten(color);
        color.a = 1.;
    }
    Some(color)
}
/// Brighten an active note without changing its hue.
fn brighten(color: Color) -> Color {
    Color::rgba(
        color.r * 0.55 + 0.45,
        color.g * 0.55 + 0.45,
        color.b * 0.55 + 0.45,
        color.a,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::Song;
    use std::fs;
    fn note(track: u16, channel: u8, pitch: u8, start: f64) -> Note {
        Note {
            source_order: None,
            track,
            channel,
            pitch,
            velocity: 100,
            start,
            end: start + 0.7,
        }
    }
    fn song() -> Song {
        Song {
            name: "Palette test".into(),
            metadata: Vec::new(),
            notes: vec![
                note(0, 0, 48, 0.),
                note(0, 0, 76, 0.),
                note(1, 1, 64, 0.),
                note(2, 9, 37, 0.),
            ],
            commands: vec![],
            duration: 3.,
            tracks: 3,
            ppq: 480,
        }
    }
    fn same_color(a: Color, b: Color) -> bool {
        (a.r - b.r).abs() < 0.0001
            && (a.g - b.g).abs() < 0.0001
            && (a.b - b.b).abs() < 0.0001
            && (a.a - b.a).abs() < 0.0001
    }
    #[test]
    fn muted_notes_keep_their_hue_and_sixty_percent_of_their_contrast() {
        // Regression test: muted notes must preserve the part's hue rather than blend toward gray
        // and lose contrast.
        let dir = std::env::temp_dir().join(format!("osyn-muted-notes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let midi = song();
        let part = Part {
            track: 0,
            channel: 0,
        };
        let mut parts = Assignments::load("muted-midi", &midi, &dir);
        parts.set(part, parts::Role::Left).unwrap();
        let background = falling_background();
        for index in 0..6u8 {
            parts.set_color_index(part, Some(index)).unwrap();
            let note = &midi.notes[0];
            let audible = shade(Some(&parts), note, false).unwrap();
            assert!(parts.audible(part));
            parts.toggle_audible(part).unwrap();
            let muted = shade(Some(&parts), note, false).unwrap();
            parts.toggle_audible(part).unwrap();
            assert!(parts.audible(part));
            let opaque = contrast(over(audible, background), background);
            let dimmed = contrast(over(muted, background), background);
            assert!(
                dimmed >= opaque * READABLE_FRACTION * 0.98,
                "teinte {index} : contraste muet {dimmed:.2} < 60 % de {opaque:.2}"
            );
            assert!(
                muted.a < audible.a,
                "teinte {index} : le mute doit baisser l'opacité"
            );
            assert!(
                (muted.r - muted.g).abs() > 0.0 || (muted.g - muted.b).abs() > 0.0,
                "teinte {index} : le mute ne doit pas aplatir la couleur vers le gris"
            );
        }
        // A muted blue note stays blue.
        parts.set_color_index(part, Some(2)).unwrap();
        parts.toggle_audible(part).unwrap();
        let blue = shade(Some(&parts), &midi.notes[0], false).unwrap();
        assert!(
            blue.b > blue.r && blue.b > blue.g,
            "note muette bleue : {blue:?}"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn every_palette_colour_has_a_readable_muted_alpha() {
        let background = falling_background();
        for index in 0..6u8 {
            let colour = advanced_parts_screen::native_palette(index, false);
            let alpha = readable_alpha(colour, background, READABLE_FRACTION);
            let mut muted = colour;
            muted.a = alpha;
            let mut opaque = colour;
            opaque.a = 1.;
            assert!(
                contrast(over(muted, background), background)
                    >= contrast(opaque, background) * READABLE_FRACTION,
                "teinte {index}"
            );
            assert!(alpha >= MIN_ALPHA - f64::EPSILON);
        }
    }
    #[test]
    fn persisted_custom_instrument_color_is_used_on_falling_notes() {
        let dir = std::env::temp_dir().join(format!("osyn-note-colors-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let midi = song();
        let p = Part {
            track: 0,
            channel: 0,
        };
        let mut parts = Assignments::load("color-midi", &midi, &dir);
        parts.set(p, parts::Role::Left).unwrap();
        parts.set_color_index(p, Some(4)).unwrap();
        let expected = advanced_parts_screen::palette(4);
        let note = &midi.notes[0];
        let color = shade(Some(&parts), note, false).unwrap();
        assert!(same_color(
            Color::rgba(color.r, color.g, color.b, 1.),
            expected
        ));
        assert!(!same_color(color, shade(None, note, false).unwrap()));
        assert!(shade(Some(&parts), note, true).unwrap().r >= color.r);
        let again = Assignments::load("color-midi", &midi, &dir);
        let loaded = shade(Some(&again), note, false).unwrap();
        assert!(same_color(color, loaded));
        assert!(same_color(
            shade(Some(&again), &midi.notes[3], false).unwrap(),
            shade(None, &midi.notes[3], false).unwrap()
        ));
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn native_auto_color_switch_reaches_falling_note_renderer() {
        let dir =
            std::env::temp_dir().join(format!("osyn-render-autocolor-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let song = song();
        let mut parts = Assignments::load("render-auto.mid", &song, &dir);
        let first = Part::of(&song.notes[0]);
        let second = Part::of(&song.notes[2]);
        let original = shade(Some(&parts), &song.notes[0], false).unwrap();

        // Without any hand assignment, native AutoColor cycles instruments.
        parts.auto_colors(&song).unwrap();
        assert_eq!(parts.color_index(first), Some(0));
        assert_eq!(parts.color_index(second), Some(1));
        let cycled = shade(Some(&parts), &song.notes[0], false).unwrap();
        let expected = advanced_parts_screen::palette(0);
        assert!(same_color(
            Color::rgba(cycled.r, cycled.g, cycled.b, 1.),
            expected
        ));
        // Default colors already cycle; the explicit Auto command must reproduce them.
        assert!(same_color(original, cycled));
        let second_color = shade(Some(&parts), &song.notes[2], false).unwrap();
        assert!(!same_color(cycled, second_color));

        // With a right-hand part, color overrides disappear and its visual
        // hue follows the role; neither instrument roles nor notes are erased.
        parts.set(second, parts::Role::Right).unwrap();
        parts.auto_colors(&song).unwrap();
        assert_eq!(parts.color_index(first), None);
        assert_eq!(parts.color_index(second), None);
        let assigned = shade(Some(&parts), &song.notes[2], false).unwrap();
        let expected = advanced_parts_screen::color(parts::Role::Right);
        assert!(same_color(
            Color::rgba(assigned.r, assigned.g, assigned.b, 1.),
            expected
        ));
        assert_eq!(parts.role(second), Some(parts::Role::Right));
        let reload = Assignments::load("render-auto.mid", &song, &dir);
        assert_eq!(reload.color_index(first), None);
        assert_eq!(reload.role(second), Some(parts::Role::Right));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn split_notes_use_independent_left_and_right_native_palette_channels() {
        let dir =
            std::env::temp_dir().join(format!("osyn-split-native-colors-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let midi = song();
        let part = Part {
            track: 0,
            channel: 0,
        };
        let mut parts = Assignments::load("native-split-colors.mid", &midi, &dir);
        parts.set_color_index(part, Some(4)).unwrap();
        parts.set_hand_colors(part, 2, 5).unwrap();
        parts
            .split_with_roles(part, 0.5, 60, parts::Role::Left, parts::Role::Right)
            .unwrap();

        // Before the split, the primary persisted palette is still used.
        let before = shade(Some(&parts), &midi.notes[0], false).unwrap();
        let primary = advanced_parts_screen::palette(4);
        assert!(same_color(
            Color::rgba(before.r, before.g, before.b, 1.),
            primary
        ));
        parts
            .split_with_roles(part, 0., 60, parts::Role::Left, parts::Role::Right)
            .unwrap();
        let low = shade(Some(&parts), &midi.notes[0], false).unwrap();
        let high = shade(Some(&parts), &midi.notes[1], false).unwrap();
        let left = advanced_parts_screen::palette(2);
        let right = advanced_parts_screen::palette(5);
        assert!(same_color(Color::rgba(low.r, low.g, low.b, 1.), left));
        assert!(same_color(Color::rgba(high.r, high.g, high.b, 1.), right));
        let reloaded = Assignments::load("native-split-colors.mid", &midi, &dir);
        assert_eq!(reloaded.color_slots(part), Some([4, 2, 5]));
        let low_again = shade(Some(&reloaded), &midi.notes[0], false).unwrap();
        assert!(same_color(low, low_again));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_roles_muting_and_discard_are_not_silently_ignored() {
        let dir = std::env::temp_dir().join(format!("osyn-split-colors-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let midi = song();
        let part = Part {
            track: 0,
            channel: 0,
        };
        let mut parts = Assignments::load("split-colors", &midi, &dir);
        parts.set(part, parts::Role::Background).unwrap();
        parts
            .split_with_roles(part, 0., 60, parts::Role::Discard, parts::Role::Right)
            .unwrap();
        assert!(shade(Some(&parts), &midi.notes[0], false).is_none());
        let right = shade(Some(&parts), &midi.notes[1], false).unwrap();
        // A split right-hand note uses hand palette index 1 by default,
        // not the generic role color.
        let expected = advanced_parts_screen::palette(1);
        assert!(same_color(
            Color::rgba(right.r, right.g, right.b, 1.),
            expected
        ));
        parts.toggle_audible(part).unwrap();
        let muted = shade(Some(&parts), &midi.notes[1], false).unwrap();
        assert!(muted.a < right.a);
        assert!(!same_color(muted, right));
        // Muting also dims parts that are still unassigned.
        parts.reset_all().unwrap();
        parts.toggle_audible(part).unwrap();
        // Muted opacity follows each color's relative contrast rather than a fixed 0.40 value.
        assert!(shade(Some(&parts), &midi.notes[1], false).unwrap().a < 0.9);
        let _ = fs::remove_dir_all(dir);
    }
}

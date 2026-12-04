// SPDX-License-Identifier: AGPL-3.0-only
use crate::midi::Note;

pub const NOTE_PX_PER_SECOND: f64 = 110.;
pub const TOP: f64 = 79.;
pub const VISIBLE_BOTTOM: f64 = 588.;
pub const CINEMATIC_STRIKE: f64 = 620.;

/// Vertical projection is shared by scene drawing, note labels and picking.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub top: f64,
    pub bottom: f64,
    pub strike: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Projection {
    pub low: u8,
    pub high: u8,
    pub first_white: u16,
    pub origin_x: f64,
    pub white_width: f64,
    pub seconds: f64,
    pub extra_y: f64,
    pub scale: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProjectedNote {
    pub visible: NoteRect,
    pub top_cut: bool,
    pub bottom_cut: bool,
}
impl NoteRect {
    /// The exact same clipped surface bounds used in the Cairo renderer.
    pub fn hit(self, x: f64, y: f64) -> bool {
        x.is_finite()
            && y.is_finite()
            && self.x <= x
            && x <= self.x + self.w
            && self.y <= y
            && y <= self.y + self.h
    }
}
impl Projection {
    pub fn pixels_per_second(self) -> f64 {
        NOTE_PX_PER_SECOND * self.scale
    }
    pub fn horizon(self) -> f64 {
        (5.1 + self.extra_y / NOTE_PX_PER_SECOND) / self.scale
    }
    pub fn clip_bottom(self) -> f64 {
        VISIBLE_BOTTOM + self.extra_y
    }
    pub fn bounds(self, cinematic: bool, top: f64) -> Bounds {
        let bottom = if cinematic {
            CINEMATIC_STRIKE + self.extra_y
        } else {
            self.clip_bottom()
        };
        Bounds {
            top: top.clamp(0., bottom),
            bottom,
            // The audible attack must coincide with the visible edge,
            // not the keyboard behind the progress/toolbar strip.
            strike: bottom,
        }
    }
    pub fn horizon_for(self, bounds: Bounds) -> f64 {
        self.horizon()
            .max((bounds.strike - bounds.top) / self.pixels_per_second() + 0.1)
    }
    /// A live note grows away from the strike line, then travels upwards
    /// with its measured duration unchanged. Use the same key footprint,
    /// clipping and validation as a descending score note.
    pub fn project_ascending(
        self,
        pitch: u8,
        age: f64,
        released: f64,
        white_before: impl Fn(u8) -> u16,
        black: impl Fn(u8) -> bool,
        bounds: Bounds,
    ) -> Option<ProjectedNote> {
        if !age.is_finite() || !released.is_finite() || released < 0. || age <= released {
            return None;
        }
        let note = Note {
            pitch,
            start: released,
            end: age,
            track: 0,
            channel: 0,
            velocity: 100,
            source_order: None,
        };
        // A virtual future interval is geometrically equivalent, without
        // changing either the live note clock or the score transport.
        Self {
            seconds: 0.,
            ..self
        }
        .project_in(&note, white_before, black, bounds)
    }
    pub fn project(
        self,
        n: &Note,
        white_before: impl Fn(u8) -> u16,
        black: impl Fn(u8) -> bool,
    ) -> Option<NoteRect> {
        self.project_with_caps(n, white_before, black)
            .map(|projected| projected.visible)
    }
    pub fn project_with_caps(
        self,
        n: &Note,
        white_before: impl Fn(u8) -> u16,
        black: impl Fn(u8) -> bool,
    ) -> Option<ProjectedNote> {
        self.project_in(n, white_before, black, self.bounds(false, TOP))
    }
    pub fn project_in(
        self,
        n: &Note,
        white_before: impl Fn(u8) -> u16,
        black: impl Fn(u8) -> bool,
        bounds: Bounds,
    ) -> Option<ProjectedNote> {
        if n.pitch < self.low
            || n.pitch > self.high
            || !self.origin_x.is_finite()
            || !self.white_width.is_finite()
            || self.white_width <= 0.
            || !self.seconds.is_finite()
            || !self.extra_y.is_finite()
            || !self.scale.is_finite()
            || !(0.25..=4.).contains(&self.scale)
            || !n.start.is_finite()
            || !n.end.is_finite()
            || n.end < n.start
        {
            return None;
        }
        let is_black = black(n.pitch);
        let key = self.origin_x
            + f64::from(white_before(n.pitch).saturating_sub(self.first_white)) * self.white_width;
        let w = self.white_width * if is_black { 0.63 } else { 0.92 };
        // Center every bar over its actual key, including black edge keys.
        let x = key
            + if is_black {
                -w / 2.
            } else {
                (self.white_width - w) / 2.
            };
        let base = bounds.strike;
        let clip_bottom = bounds.bottom;
        // Anchor the leading edge to note-on, even for notes shorter
        // than the minimum drawable height. Extend only the trailing edge.
        let raw_bottom = base - (n.start - self.seconds) * self.pixels_per_second();
        let raw_top = raw_bottom - (n.end - n.start).max(0.03) * self.pixels_per_second();
        // Avoid phantom 2px blocks at the edge for notes wholly offscreen.
        if raw_bottom <= bounds.top || raw_top >= clip_bottom {
            return None;
        }
        let top = raw_top.max(bounds.top);
        let bottom = raw_bottom.min(clip_bottom);
        if bottom <= top {
            return None;
        }
        Some(ProjectedNote {
            visible: NoteRect {
                x,
                y: top,
                w,
                h: (bottom - top).min((clip_bottom - top).max(0.)),
            },
            top_cut: raw_top < bounds.top,
            bottom_cut: raw_bottom > clip_bottom,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn white_before(pitch: u8) -> u16 {
        (0..pitch)
            .filter(|k| !matches!(k % 12, 1 | 3 | 6 | 8 | 10))
            .count() as u16
    }
    fn black(p: u8) -> bool {
        matches!(p % 12, 1 | 3 | 6 | 8 | 10)
    }
    fn note(pitch: u8, start: f64, end: f64) -> Note {
        Note {
            source_order: None,
            pitch,
            start,
            end,
            track: 0,
            channel: 0,
            velocity: 100,
        }
    }
    fn view() -> Projection {
        Projection {
            low: 48,
            high: 84,
            first_white: white_before(48),
            origin_x: 0.,
            white_width: 18.,
            seconds: 5.,
            extra_y: 0.,
            scale: 1.,
        }
    }
    #[test]
    fn scale_applies_to_horizon_geometry_and_hit_test() {
        let p = view();
        let n = note(60, 5.5, 6.);
        for scale in [0.25, 0.5, 1., 2., 4.] {
            let q = Projection { scale, ..p };
            let r = q.project(&n, white_before, black).unwrap();
            assert!((q.horizon() * scale - p.horizon()).abs() < 1e-10);
            assert!(
                (r.y - (VISIBLE_BOTTOM - (n.end - p.seconds) * NOTE_PX_PER_SECOND * scale)).abs()
                    < 1e-8
            );
            assert!(r.hit(r.x + r.w / 2., r.y + r.h / 2.));
        }
        for scale in [0., f64::NAN, f64::INFINITY, 5.] {
            assert!(
                Projection { scale, ..p }
                    .project(&n, white_before, black)
                    .is_none()
            );
        }
    }

    #[test]
    fn visible_strike_is_exactly_note_on_at_all_scales_and_heights() {
        for cinematic in [false, true] {
            for extra_y in [0., 220.] {
                for scale in [0.25, 0.5, 1., 2., 4.] {
                    for duration in [0., 0.005, 0.03, 0.4, 1.] {
                        let n = note(60, 5., 5. + duration);
                        for delta in [-0.001, 0., 0.001] {
                            let p = Projection {
                                seconds: n.start + delta,
                                extra_y,
                                scale,
                                ..view()
                            };
                            let bounds = p.bounds(cinematic, TOP);
                            let r = p.project_in(&n, white_before, black, bounds).unwrap();
                            assert_eq!(bounds.strike, bounds.bottom);
                            let expected = bounds.bottom + (delta.min(0.) * p.pixels_per_second());
                            assert!((r.visible.y + r.visible.h - expected).abs() < 1e-8);
                            assert_eq!(r.bottom_cut, delta > 0.);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn score_timeline_attack_and_visible_strike_share_one_timestamp() {
        use crate::playback::{Action, Timeline};
        // SMF: note-on at one second, release half a second later.
        let track = b"\x87\x40\x90\x3c\x64\x83\x60\x80\x3c\0\0\xff\x2f\0";
        let bytes = [
            b"MThd".as_slice(),
            &6u32.to_be_bytes(),
            b"\0\0\0\x01\x01\xe0",
            b"MTrk",
            &(track.len() as u32).to_be_bytes(),
            track,
        ]
        .concat();
        let song = crate::midi::parse(&bytes, "strike.mid").unwrap();
        let n = &song.notes[0];
        let mut line = Timeline::new(&song);
        let hit = |actions: Vec<Action>| {
            actions
                .into_iter()
                .any(|a| matches!(a, Action::NoteOn { pitch: 60, .. }))
        };
        for scale in [0.25, 1., 4.] {
            line.seek(0.);
            let before = Projection {
                seconds: n.start - 0.001,
                scale,
                ..view()
            };
            assert!(!hit(line.advance(before.seconds)));
            let r = before.project(n, white_before, black).unwrap();
            assert!(r.y + r.h < before.clip_bottom());
            let at = Projection {
                seconds: n.start,
                ..before
            };
            assert!(hit(line.advance(at.seconds)));
            let r = at.project(n, white_before, black).unwrap();
            assert!((r.y + r.h - at.clip_bottom()).abs() < 1e-8);
        }
    }

    #[test]
    fn viewport_clip_marks_true_continuations_without_changing_hit_rectangles() {
        let p = view();
        for (n, top, bottom) in [
            (note(60, 5.4, 5.8), false, false),
            (note(60, 6., 11.), true, false),
            (note(60, 4.5, 5.8), false, true),
            (note(60, 4.5, 11.), true, true),
        ] {
            let rendered = p.project_with_caps(&n, white_before, black).unwrap();
            assert_eq!((rendered.top_cut, rendered.bottom_cut), (top, bottom));
            assert_eq!(Some(rendered.visible), p.project(&n, white_before, black));
            assert!(rendered.visible.y >= TOP);
            assert!(rendered.visible.y + rendered.visible.h <= p.clip_bottom() + 1e-8);
        }
        let fully_outside = note(60, 11., 12.);
        assert!(
            p.project_with_caps(&fully_outside, white_before, black)
                .is_none()
        );
    }
    #[test]
    fn render_hit_test_share_exact_visible_rectangle() {
        let view = view();
        for n in [
            note(60, 4.9, 5.6),
            note(61, 5.2, 6.),
            note(72, 5., 5.01),
            note(62, 6., 9.),
            note(65, 4., 5.001),
        ] {
            if let Some(r) = view.project(&n, white_before, black) {
                assert!(
                    r.h > 0. && r.w > 0. && r.y >= TOP && r.y + r.h <= view.clip_bottom() + 1e-9
                );
                assert!(r.hit(r.x + r.w / 2., r.y + r.h / 2.));
                assert!(!r.hit(r.x - 0.1, r.y + r.h / 2.));
                assert!(!r.hit(r.x + r.w / 2., r.y - 0.1));
            }
        }
    }
    #[test]
    fn notes_fully_clipped_or_after_horizon_are_never_clickable() {
        let p = view();
        assert!(
            p.project(&note(60, 11., 12.), white_before, black)
                .is_none()
        );
        assert!(p.project(&note(60, 0., 4.), white_before, black).is_none());
        assert!(p.project(&note(2, 5., 5.5), white_before, black).is_none());
        assert!(p.project(&note(60, 6., 5.), white_before, black).is_none());
        assert!(
            p.project(&note(60, f64::NAN, 6.), white_before, black)
                .is_none()
        );
        assert!(
            p.project(&note(60, 5., f64::INFINITY), white_before, black)
                .is_none()
        );
    }
    #[test]
    fn tall_viewport_and_short_notes_have_same_projected_hit_bounds() {
        let mut p = view();
        p.extra_y = 220.;
        let r = p
            .project(&note(61, 5.5, 5.505), white_before, black)
            .unwrap();
        assert!(r.h >= 3.);
        assert!(r.hit(r.x + 2., r.y + 2.));
        assert_eq!(p.clip_bottom(), 808.);
        assert!(p.project(&note(61, 7., 8.), white_before, black).is_some());
    }
}

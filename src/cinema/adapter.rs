// SPDX-License-Identifier: AGPL-3.0-only
//! GTK/application boundary: convert existing note and keyboard geometry
//! into a read-only cinematic scene. No second transport or MIDI scheduler.
use super::{
    preferences::{Mode, Quality},
    scene::{Primitive, Scene, Shape},
};
use crate::{
    Color, Screen, State, UI_H, black, expand_piano_range, falling_geometry, midi, note_visuals,
    white_before,
};
use gtk4::cairo::Context;
use std::time::Instant;

fn rgba(color: Color) -> [f32; 4] {
    [
        color.r as f32,
        color.g as f32,
        color.b as f32,
        color.a as f32,
    ]
}
impl State {
    // Capture visual events at input/transport boundaries, not at draw
    // time. The audio and practice engines remain authoritative.
    pub(crate) fn cinema_manual_attack(&mut self, pitch: u8, velocity: u8, age: f64) {
        if !self.cinema_requested() || pitch >= 128 {
            return;
        }
        let mut color = if self.free_session.free_play {
            rgba(crate::advanced_parts_screen::palette(
                self.free_session.free_recorder.live_color(),
            ))
        } else {
            [0.25, 0.72, 1., 1.]
        };
        if let (Some(song), Some(index)) = (&self.song, &self.visible_notes) {
            index.visit_timed(song, self.transport_clock.seconds, 0., |n, (start, end)| {
                if n.pitch == pitch
                    && start <= self.transport_clock.seconds
                    && self.transport_clock.seconds < end
                    && n.channel != 9
                    && let Some(c) = note_visuals::shade(self.parts.as_ref(), n, true)
                {
                    color = rgba(c);
                }
            });
        }
        let now = Instant::now();
        let age = if age.is_finite() {
            age.clamp(0., 1.4)
        } else {
            0.
        };
        let born = now
            .checked_sub(std::time::Duration::from_secs_f64(age))
            .unwrap_or(now);
        self.cinema
            .get_mut()
            .record_attack(pitch, born, color, f32::from(velocity) / 127.);
    }
    pub(crate) fn cinema_transport_attacks(&mut self, previous: f64, was_running: bool) {
        if !self.cinema_requested() {
            return;
        }
        let position = self.transport_clock.seconds;
        self.cinema.get_mut().observe_position(position);
        // Explicit seeks and large discontinuities have their own reset.
        // Collect all crossed onsets, including notes ending before the
        // next GTK tick. Do not replay a skipped song passage after a seek.
        let delta = position - previous;
        if !was_running || delta <= 0. || delta > 1. || self.free_session.free_play {
            return;
        }
        let (Some(song), Some(index)) = (&self.song, &self.visible_notes) else {
            return;
        };
        let exercise = self.practice_session.lesson.as_ref().map(|l| l.track());
        let now = Instant::now();
        let speed = self.transport_clock.speed.max(0.01);
        let mut events = Vec::new();
        index.visit_timed(song, previous, delta, |n, (start, _)| {
            if !(previous < start && start <= position) || n.channel == 9 || n.pitch >= 128 {
                return;
            }
            if !self.parts.as_ref().is_none_or(|parts| {
                parts.note_audible(n)
                    && parts.note_role(n) != Some(crate::parts::Role::Discard)
                    && !exercise.is_some_and(|track| {
                        (track == midi::ALL_TRACKS || n.track == track)
                            && parts
                                .note_role(n)
                                .is_some_and(|r| r.playable(self.practice_hand))
                    })
            }) {
                return;
            }
            if let Some(c) = note_visuals::shade(self.parts.as_ref(), n, true) {
                let age = ((position - start) / speed).clamp(0., 1.4);
                let born = now
                    .checked_sub(std::time::Duration::from_secs_f64(age))
                    .unwrap_or(now);
                events.push((n.pitch, born, rgba(c), f32::from(n.velocity) / 127.));
            }
        });
        let controller = self.cinema.get_mut();
        for (pitch, born, color, velocity) in events {
            controller.record_attack(pitch, born, color, velocity);
        }
    }
    pub(crate) fn cinema_requested(&self) -> bool {
        self.screen == Screen::Play && self.cinema_preferences.mode != Mode::Classic
    }
    pub(crate) fn cinema_hud_alpha(&self) -> f64 {
        if !self.cinema_requested()
            || !self.cinema.borrow().ready()
            || !self.cinema_preferences.auto_hide
            || self.popup.is_some()
            || self.game_help_open
            || self.loop_overlay
            || self.part_editor.parts_overlay
            || self.fingering_state.finger_edit
            || self.midi_input_state.midi_disconnect_visible
            || self.practice_session.lesson.is_some()
            || self.practice_session.rhythm.is_some()
            || self.free_score_visible()
        {
            return 1.;
        }
        let elapsed = self.cursor_last_motion.elapsed().as_secs_f64();
        if elapsed < 2.0 {
            return 1.;
        }
        let reduce = self
            .play_title_preferences
            .reduce_motion
            .unwrap_or_else(|| gtk4::is_initialized() && Self::system_reduce_motion());
        if reduce {
            0.
        } else {
            (1. - (elapsed - 2.) / 0.25).clamp(0., 1.)
        }
    }
    /// The visible strike line and note picking share this exact geometry.
    pub(crate) fn cinematic_bounds(
        &self,
        projection: falling_geometry::Projection,
    ) -> falling_geometry::Bounds {
        let top = self.sheet_view().map_or(
            if self.cinema_preferences.mode == Mode::Cinematic && !self.cinema_preferences.title {
                0.
            } else {
                falling_geometry::TOP
            },
            |v| {
                if v.mixed {
                    v.bottom()
                } else {
                    falling_geometry::CINEMATIC_STRIKE + projection.extra_y
                }
            },
        );
        projection.bounds(true, top)
    }
    pub(crate) fn paint_cinema(&self, ctx: &Context) -> bool {
        if !self.cinema_requested() {
            return false;
        }
        let prefs = self.cinema_preferences;
        let mut controller = self.cinema.borrow_mut();
        if controller.failed() {
            return false;
        }
        controller.observe_position(self.transport_clock.seconds);
        let w = self.visual_layout.stage_width;
        let h = self.visual_layout.stage_height;
        let rect = |x: f64, y: f64, width: f64, height: f64| {
            [
                (x / w) as f32,
                (y / h) as f32,
                (width / w) as f32,
                (height / h) as f32,
            ]
        };
        let (_, high) = self.note_range();
        let (low, high) = expand_piano_range(self.note_range().0, high, w);
        let g = self.piano_geometry(low, high);
        let ww = g.white_width;
        let extra = (h - UI_H).max(0.);
        let projection = falling_geometry::Projection {
            low,
            high,
            first_white: g.first_white,
            origin_x: g.origin,
            white_width: ww,
            seconds: self.transport_clock.seconds,
            extra_y: extra,
            scale: self.falling_scale,
        };
        let scale = if prefs.quality == Quality::Auto {
            controller.resolution_scale
        } else {
            1.
        };
        let (pixel_w, pixel_h) = controller.pixel_extent.unwrap_or((
            w * f64::from(self.render_cache.note_device_scale),
            h * f64::from(self.render_cache.note_device_scale),
        ));
        let (width, height) = Scene::dimensions(pixel_w, pixel_h, prefs.quality, scale);
        let now = Instant::now();
        let reduce = self
            .play_title_preferences
            .reduce_motion
            .unwrap_or_else(|| gtk4::is_initialized() && Self::system_reduce_motion());
        let mut effective = prefs;
        if reduce {
            effective.particles = false;
            effective.effects.0[3] = 0;
        }
        let mut scene = Scene {
            width,
            height,
            prefs: effective,
            time: if reduce {
                0.
            } else {
                now.saturating_duration_since(controller.animation_origin)
                    .as_secs_f32()
                    .rem_euclid(3600.)
            },
            items: Vec::new(),
            attacks: None,
            media: self
                .cinema_media
                .borrow()
                .as_ref()
                .and_then(|player| player.frame())
                .and_then(Result::ok),
        };
        let mut bounds = self.cinematic_bounds(projection);
        if self.free_score_visible() {
            bounds.top = crate::free_score_ui::BOTTOM.min(bounds.bottom);
        }
        let top = bounds.top;
        let mut colors = [[0.25, 0.72, 1., 1.]; 128];
        let mut velocities = [0.7; 128];
        let (active, _, _, _) = self.played_note_feedback();
        if prefs.guides {
            for pitch in low..=high {
                if !black(pitch) {
                    scene.push(Primitive::new(
                        rect(g.x(pitch), top, 1., (bounds.bottom - top).max(0.)),
                        [0.55, 0.72, 0.9, 0.10],
                        Shape::Guide,
                    ));
                }
            }
        }
        if let (Some(song), Some(index)) = (&self.song, &self.visible_notes) {
            index.visit_timed(
                song,
                self.transport_clock.seconds,
                projection.horizon_for(bounds),
                |note, (start, end)| {
                    let pressed =
                        start <= self.transport_clock.seconds && self.transport_clock.seconds < end;
                    let Some(color) = note_visuals::shade(self.parts.as_ref(), note, pressed)
                    else {
                        return;
                    };
                    if pressed {
                        colors[note.pitch as usize] = rgba(color);
                        velocities[note.pitch as usize] = f32::from(note.velocity) / 127.;
                    }
                    if !self.falling_notes || self.free_session.free_play {
                        return;
                    }
                    let geom = midi::Note {
                        start,
                        end,
                        ..note.clone()
                    };
                    let Some(p) = projection
                        .project_in(&geom, white_before, black, bounds)
                        .map(|p| p.visible)
                    else {
                        return;
                    };
                    let mut bar = Primitive::new(rect(p.x, p.y, p.w, p.h), rgba(color), Shape::Bar);
                    bar.seed = f32::from(note.pitch);
                    scene.push(bar);
                },
            );
        }
        // Free play uses exactly the same Vulkan Bar primitives/materials as
        // descending notes, before the keyboard and impact/particle passes.
        if self.free_session.free_play && self.falling_notes {
            for (color, pitch, age, released) in self.free_session.free_roll.bars(now) {
                let c = rgba(crate::advanced_parts_screen::palette(color));
                if released == 0. {
                    colors[pitch as usize] = c;
                }
                if let Some(p) =
                    projection.project_ascending(pitch, age, released, white_before, black, bounds)
                {
                    let r = p.visible;
                    let mut bar = Primitive::new(rect(r.x, r.y, r.w, r.h), c, Shape::Bar);
                    bar.seed = f32::from(pitch);
                    scene.push(bar);
                }
            }
        }
        // Key geometry and hit targets are shared with the classic renderer.
        scene.push(Primitive::new(
            rect(0., bounds.bottom, w, 148.),
            [0.025, 0.028, 0.04, 1.],
            Shape::Case,
        ));
        if scene.media.as_ref().is_some_and(|f| f.camera) {
            let left = (g.x(low) - if black(low) { ww * 0.33 } else { 0. }).max(0.);
            let right = (g.x(high) + if black(high) { ww * 0.33 } else { ww }).min(w);
            scene.push(Primitive::new(
                rect(left, 620. + extra, right - left, 146.),
                [1.; 4],
                Shape::Camera,
            ));
        }
        let sounding = self.sounding_keys();
        for is_black in [false, true] {
            for pitch in low..=high {
                if black(pitch) != is_black {
                    continue;
                }
                let x = g.x(pitch) - if is_black { ww * 0.33 } else { 0. };
                let kw = if is_black { ww * 0.66 } else { ww };
                let kh = if is_black { 90. } else { 146. };
                let mut key = Primitive::new(
                    rect(x + 0.5, 620. + extra, (kw - 1.).max(0.1), kh),
                    colors[pitch as usize],
                    if is_black {
                        Shape::BlackKey
                    } else {
                        Shape::WhiteKey
                    },
                );
                key.strength = if sounding[pitch as usize] { 1. } else { 0. };
                scene.push(key);
            }
        }
        for pitch in low..=high {
            let i = pitch as usize;
            let held = active.contains(&pitch) || sounding[pitch as usize];
            let serial = controller.journal.latest(pitch).map_or(0, |a| a.serial);
            // Seed held notes when switching modes or seeking. Real input
            // and crossed score attacks already have journal identities.
            if held && !controller.held[i] && serial == controller.drawn_serial[i] {
                controller.record_attack(pitch, now, colors[i], velocities[i]);
            }
            controller.drawn_serial[i] = controller.journal.latest(pitch).map_or(0, |a| a.serial);
            controller.held[i] = held;
            if let Some(impact) = controller.impacts[i] {
                let elapsed = now.saturating_duration_since(impact.born).as_secs_f32();
                if !held && elapsed > 1.4 {
                    controller.impacts[i] = None;
                    continue;
                }
                let center = g.x(pitch) + if black(pitch) { 0. } else { ww * 0.5 };
                let span = (ww * 5.).clamp(110., 240.);
                let mut light = Primitive::new(
                    rect(center - span / 2., bounds.strike - 165., span, 220.),
                    impact.color,
                    Shape::Impact,
                );
                light.age = if reduce { 1. } else { (elapsed / 1.1).min(1.) };
                light.strength = (0.35 + impact.velocity * 0.65)
                    * if held { 1. } else { (1. - light.age).max(0.) };
                light.seed = f32::from(pitch);
                scene.push(light);
            }
        }
        scene.attacks = Some(controller.journal.snapshot(now));
        controller.paint(ctx, scene, (w, h))
    }
}

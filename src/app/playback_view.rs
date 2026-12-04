// SPDX-License-Identifier: AGPL-3.0-only
//! Playback scene, staff view and title bar.

use super::Color;
use super::DARK;
use super::DEFAULT_BASE_HUE;
use super::Screen;
use super::State;
use super::UI_H;
use super::WHITE;
use super::black;
use super::draw_centered_song_caption;
use super::expand_piano_range;
use super::falling_note_name_fit;
use super::label;
use super::notify_shared_preferences;
use super::paint_falling_note_name;
use super::rect;
use super::rounded;
use super::single_line_size;
use super::text_width;
use super::title_credit_width;
use super::white_before;
use crate::advanced_parts_screen;
use crate::cinema;
use crate::falling_geometry;
use crate::fingering;
use crate::free_play_styles;
use crate::free_score_ui;
use crate::layout;
use crate::learning;
use crate::midi;
use crate::notation;
use crate::note_sprite;
use crate::note_visuals;
use crate::play_title_bar;
use crate::popups;
use crate::present_layers;
use crate::sheet_view;
use gtk4 as gtk;
use gtk4::cairo::Context;
use gtk4::prelude::*;
use std::time::Instant;

impl State {
    pub(crate) fn set_staff_size(&mut self, points: u8) {
        if points == self.staff_size_points {
            return;
        }
        if let Err(err) =
            notation::SizePreference(points).save(&notation::SizePreference::default_path())
        {
            self.message = format!("Impossible d'enregistrer la taille de partition : {err}");
            return;
        }
        self.staff_size_points = points;
        notify_shared_preferences();
        self.message = format!("Partition : {} pt", points);
    }
    pub(crate) fn sheet_view(&self) -> Option<sheet_view::View> {
        if !self.show_staff || self.free_session.free_play {
            return None;
        }
        let sheet = self.sheet.as_ref()?;
        if let (Some(score), Some(song), Some(parts)) =
            (&self.score_timing, &self.song, &self.parts)
        {
            sheet.sync_assignments(score, song, parts, self.native_source_times.as_ref());
        }
        sheet.view(
            self.score_timing.as_ref()?,
            self.visual_layout.stage_width,
            self.visual_layout.play_layout.timeline.y + self.visual_layout.play_layout.timeline.h,
            575. + (self.visual_layout.stage_height - UI_H).max(0.),
            self.falling_notes,
            self.staff_size_points,
        )
    }

    /// Restrict delayed sheet clicks and panning to the unobstructed
    /// full notation viewport; existing popup and exercise locks win.
    pub(crate) fn sheet_pan_view_at(&self, x: f64, y: f64) -> Option<sheet_view::View> {
        if self.screen != Screen::Play
            || self.free_score_visible()
            || self.game_help_open
            || self.midi_input_state.midi_disconnect_visible
            || self.practice_session.rhythm.is_some()
            || self.part_editor.parts_overlay
            || self.loop_overlay
            || self.popup.is_some()
            || self.fingering_state.finger_edit
        {
            return None;
        }
        self.sheet_view().filter(|v| !v.mixed && v.region.hit(x, y))
    }

    pub(crate) fn sheet_palette(&self) -> notation::SheetPalette {
        let ink = Color::rgba(0., 0., 0., 1.);
        let color = |name: &str, fallback: Color| {
            self.visual_layout
                .theme
                .colors
                .get(name)
                .copied()
                .unwrap_or(fallback)
        };
        notation::SheetPalette {
            paper: color("notationBackground", WHITE),
            active: color(
                "notationMeasureHighlight",
                Color::hsv(DEFAULT_BASE_HUE, 18., 100., 1.),
            ),
            division: color(
                "notationDivisionHighlight",
                Color::hsv(DEFAULT_BASE_HUE, 70., 100., 1.),
            ),
            ink,
            lines: ink,
        }
    }

    pub(crate) fn play(&self, ctx: &Context) {
        rect(
            ctx,
            0.,
            0.,
            self.visual_layout.stage_width,
            UI_H,
            self.visual_layout.theme.get("screenBackground"),
        );
        let cinematic = self.paint_cinema(ctx);
        let hud_alpha = if cinematic {
            self.cinema_hud_alpha()
        } else {
            1.
        };
        self.paint_play_header(ctx, cinematic, hud_alpha);
        let (auto_sheet_notes, matched_sheet_notes) = self.paint_play_caption(ctx, cinematic);
        let (base_low, base_high) = self.note_range();
        let (low, high) = expand_piano_range(base_low, base_high, self.visual_layout.stage_width);
        let geometry = self.piano_geometry(low, high);
        let ww = geometry.white_width;
        let extra_y = (self.visual_layout.stage_height - UI_H).max(0.);
        let projection = falling_geometry::Projection {
            low,
            high,
            first_white: geometry.first_white,
            origin_x: geometry.origin,
            white_width: ww,
            seconds: self.transport_clock.seconds,
            extra_y,
            scale: self.falling_scale,
        };
        let sheet_view = self.sheet_view();
        self.paint_falling_layer(ctx, cinematic, projection, &geometry, sheet_view);
        // Keyboard, progress, notation and HUD belong above the notes.
        let over = present_layers::begin_over(ctx);
        let ctx = over.as_ref().unwrap_or(ctx);
        let _ = ctx.save();
        ctx.translate(0., extra_y);
        self.paint_play_keyboard(ctx, cinematic, &geometry, low, high);
        self.paint_play_progress(ctx, cinematic, hud_alpha);
        let _ = ctx.restore();
        // Keep the title and metadata clear of the interactive reading and practice panels; avoid
        // unnecessary information above the notes.
        if !cinematic || self.cinema_preferences.title {
            self.draw_play_title_bar(ctx);
        }
        self.paint_play_notation(
            ctx,
            sheet_view,
            projection,
            &auto_sheet_notes,
            &matched_sheet_notes,
        );
        self.paint_loop_controls(ctx);
        self.paint_fingering(ctx);
        self.paint_parts(ctx);
        self.draw_free_score(ctx);
        self.paint_popup(ctx);
        self.draw_free_record_controls(ctx);
        self.draw_game_help(ctx);
    }

    fn paint_play_header(&self, ctx: &Context, cinematic: bool, hud_alpha: f64) {
        let ui = &self.visual_layout.play_layout;
        if cinematic && hud_alpha < 1. {
            let _ = ctx.save();
            ctx.rectangle(0., 0., self.visual_layout.stage_width, ui.header_h);
            ctx.clip();
            ctx.push_group();
        }
        rect(
            ctx,
            0.,
            0.,
            self.visual_layout.stage_width,
            ui.header_h,
            self.visual_layout.theme.get("header"),
        );
        if self.free_session.free_play {
            self.draw_free_play_header(ctx);
        } else {
            let back = ui.back;
            self.styled_window(
                ctx,
                "backButton",
                back.x,
                back.y,
                back.w,
                back.h,
                self.visual_layout.theme.get("buttonSunken"),
            );
            label(
                ctx,
                self.visual_layout.theme.tr("back", "Retour"),
                back.x + back.w / 2.,
                back.y + back.h / 2.,
                18.,
                self.visual_layout.theme.get("buttonText"),
                true,
                false,
            );
            let help = ui.help;
            self.styled_window(
                ctx,
                "headerTextButton",
                help.x,
                help.y,
                help.w,
                help.h,
                self.visual_layout.theme.get("buttonSunken"),
            );
            label(
                ctx,
                self.visual_layout.theme.tr("help", "Aide"),
                help.x + help.w / 2.,
                help.y + help.h / 2.,
                18.,
                self.visual_layout.theme.get("buttonText"),
                true,
                false,
            );
            if !self.free_session.free_play {
                let learned = ui.learned_toggle;
                self.button(
                    ctx,
                    learned.x,
                    learned.y,
                    learned.w,
                    learned.h,
                    "Appr.",
                    self.practice_session.lesson.is_some(),
                );
            }
            for tool in &ui.center {
                let running = if self.practice_session.lesson.is_some()
                    && self.practice_session.rhythm.is_none()
                {
                    !self.practice_session.melody_paused
                } else {
                    self.playing
                };
                let name = if tool.id == "playPause" && !running {
                    "interface_play"
                } else {
                    &tool.image
                };
                let size = tool.rect.w.min(tool.rect.h);
                self.icon(
                    ctx,
                    name,
                    tool.rect.x + (tool.rect.w - size) / 2.,
                    tool.rect.y,
                    size,
                );
            }
            let speed = ui.speed_box;
            let speed_text = if self.free_session.free_play {
                format!(
                    "{}",
                    (f64::from(free_play_styles::BASE_BPM) * self.transport_clock.speed).round()
                        as u32
                )
            } else {
                format!("{}%", (self.transport_clock.speed * 100.).round() as i32)
            };
            label(
                ctx,
                &speed_text,
                speed.x + speed.w / 2.,
                speed.y + 18.,
                20.,
                self.visual_layout.theme.get("headerText"),
                true,
                false,
            );
            label(
                ctx,
                if self.free_session.free_play {
                    "BPM"
                } else {
                    "Vitesse"
                },
                speed.x + speed.w / 2.,
                speed.y + 35.,
                10.,
                self.visual_layout.theme.get("headerText"),
                true,
                false,
            );
            for tool in &ui.toolbox {
                if (tool.id == "loops" && self.loop_state.loop_playback)
                    || (tool.id == "metronome" && self.metronome.enabled())
                    || (tool.id == "fingerHints" && self.fingering_state.finger_edit)
                    || (tool.id == "bookmarks"
                        && self
                            .popup
                            .is_some_and(|(kind, _)| kind == popups::Kind::Bookmarks))
                {
                    rounded(
                        ctx,
                        tool.rect.x + 1.,
                        tool.rect.y + 2.,
                        (tool.rect.w - 2.).max(1.),
                        tool.rect.h - 4.,
                        5.,
                        Color::rgba(0.2, 0.75, 0.3, 0.5),
                    );
                }
                let size = tool.rect.w.min(tool.rect.h);
                let asset = if tool.id == "screenSize" && self.fullscreen {
                    "interface_screen_restore"
                } else {
                    &tool.image
                };
                self.icon(
                    ctx,
                    asset,
                    tool.rect.x + (tool.rect.w - size) / 2.,
                    tool.rect.y,
                    size,
                );
            }
        }
        if cinematic && hud_alpha < 1. {
            let _ = ctx.pop_group_to_source();
            let _ = ctx.paint_with_alpha(hud_alpha);
            let _ = ctx.restore();
        }
    }

    fn paint_play_caption(
        &self,
        ctx: &Context,
        cinematic: bool,
    ) -> (
        crate::sheet_user_notes::UserNotes,
        crate::sheet_user_notes::UserNotes,
    ) {
        let timeline = self.visual_layout.play_layout.timeline;
        let show_caption = !cinematic
            || self.cinema_preferences.mode == cinema::preferences::Mode::Immersive
            || self.cinema_preferences.title;
        if show_caption {
            rect(
                ctx,
                timeline.x,
                timeline.y,
                timeline.w,
                timeline.h,
                Color::rgba(0., 0., 0., 0.25),
            );
        }
        let (played_notes, auto_sheet_notes, matched_sheet_notes, caption_attacks) =
            self.played_note_feedback();
        let song_caption = if self.free_session.free_play {
            self.visual_layout.theme.tr("freePlay", "Session libre")
        } else {
            self.song
                .as_ref()
                .map_or("Aucun morceau", |song| &song.name)
        };
        // Independent regions: the song title is centered on the complete
        // timeline, never on the width left over after the note caption.
        let (held, fresh) = self.note_caption.segments_for(&played_notes);
        let reduce_motion = self
            .play_title_preferences
            .reduce_motion
            .unwrap_or_else(|| gtk::is_initialized() && Self::system_reduce_motion());
        let details = self.caption_details(&played_notes, &caption_attacks);
        let mut visual = self.caption_visual.borrow_mut();
        visual.details = details;
        if show_caption && self.free_session.free_play {
            let center = timeline.x + timeline.w / 2.;
            let y = timeline.y + timeline.h / 2.;
            let title_size = single_line_size(ctx, song_caption, 17., timeline.w * 0.4, false);
            let left = timeline.x + 10.;
            let right = center - text_width(ctx, song_caption, title_size, false) / 2. - 12.;
            let caption = format!("{held}{fresh}");
            let _ = ctx.save();
            ctx.rectangle(left, timeline.y, (right - left).max(0.), timeline.h);
            ctx.clip();
            label(
                ctx,
                &caption,
                left,
                y,
                single_line_size(ctx, &caption, 15., (right - left).max(1.), true),
                WHITE,
                false,
                true,
            );
            let _ = ctx.restore();
            label(ctx, song_caption, center, y, title_size, WHITE, true, false);
            visual.needs_frame = false;
        } else if show_caption {
            draw_centered_song_caption(
                ctx,
                timeline,
                song_caption,
                (&held, &fresh),
                &mut visual,
                Instant::now(),
                reduce_motion,
            );
        }
        if self.cinema_requested() && self.cinema.borrow().failed() {
            label(
                ctx,
                &self.cinema.borrow().status(),
                10.,
                104.,
                12.,
                WHITE,
                false,
                false,
            );
        }
        if self.message.starts_with("Outil") || self.message.starts_with("Aide") {
            rounded(ctx, 270., 91., 580., 38., 5., Color::rgba(0., 0., 0., 0.75));
            label(ctx, &self.message, 280., 114., 15., WHITE, false, false);
        }
        (auto_sheet_notes, matched_sheet_notes)
    }

    fn paint_falling_layer(
        &self,
        ctx: &Context,
        cinematic: bool,
        projection: falling_geometry::Projection,
        geometry: &super::keyboard_geometry::PianoGeometry,
        sheet_view: Option<sheet_view::View>,
    ) {
        let low = projection.low;
        let high = projection.high;
        let extra_y = projection.extra_y;
        let falling_top = sheet_view.map_or(falling_geometry::TOP, |view| {
            if view.mixed {
                view.bottom()
            } else {
                projection.clip_bottom()
            }
        });
        let bounds = if cinematic {
            self.cinematic_bounds(projection)
        } else {
            projection.bounds(false, falling_geometry::TOP)
        };
        let falling_top = if cinematic { bounds.top } else { falling_top };
        let falling_bottom = bounds.bottom;
        let _ = ctx.save();
        ctx.rectangle(
            0.,
            falling_top,
            self.visual_layout.stage_width,
            (falling_bottom - falling_top).max(0.),
        );
        ctx.clip();
        // GSK presentation: render falling notes as native nodes with cached textures. A solid
        // lower-layer background becomes a color node.
        let mut native = present_layers::take();
        if self.falling_notes && !cinematic {
            for pitch in low..=high {
                if black(pitch) {
                    continue;
                }
                let guide_x = geometry.x(pitch);
                let tone = if pitch % 12 == 0 {
                    "fallingNoteGuide"
                } else {
                    "fallingNoteGuideAlt"
                };
                let guide = (
                    guide_x,
                    falling_geometry::TOP,
                    1.,
                    projection.clip_bottom() - falling_geometry::TOP,
                );
                let color = self.visual_layout.theme.get(tone);
                if !native.as_mut().is_some_and(|n| n.rect(ctx, guide, color)) {
                    rect(ctx, guide.0, guide.1, guide.2, guide.3, color);
                }
            }
        }
        if self.show_measure_lines {
            for mark in self.measure_marks.iter().copied().filter(|mark| {
                *mark >= self.transport_clock.seconds
                    && *mark <= self.transport_clock.seconds + projection.horizon()
            }) {
                let y = bounds.strike
                    - (mark - self.transport_clock.seconds) * projection.pixels_per_second();
                if (falling_top..=falling_bottom).contains(&y) {
                    let color = self.visual_layout.theme.get("fallingMeasureLine");
                    if !native.as_mut().is_some_and(|n| {
                        n.rect(ctx, (0., y, self.visual_layout.stage_width, 1.), color)
                    }) {
                        rect(ctx, 0., y, self.visual_layout.stage_width, 1., color);
                    }
                }
            }
        }
        if self.show_midi_markers
            && !self.free_session.free_play
            && self.falling_notes
            && let Some(song) = &self.song
        {
            for marker in song
                .metadata
                .iter()
                .flat_map(|track| track.marker_events.iter())
            {
                let y = bounds.strike
                    - (marker.at - self.transport_clock.seconds) * projection.pixels_per_second();
                if (falling_top..=falling_bottom).contains(&y) {
                    let color = self.visual_layout.theme.get("fallingText");
                    if !native.as_mut().is_some_and(|n| {
                        n.label(ctx, &marker.text, 8., y, 13., color, false, false)
                    }) {
                        label(ctx, &marker.text, 8., y, 13., color, false, false);
                    }
                }
            }
        }
        if self.show_metadata_bookmarks && !self.free_session.free_play && self.falling_notes {
            for bookmark in &self.metadata_bookmarks {
                let y = bounds.strike
                    - (bookmark.at - self.transport_clock.seconds) * projection.pixels_per_second();
                if (falling_top..=falling_bottom).contains(&y) {
                    let color = self.visual_layout.theme.get("bookmarkMetadata");
                    if !native.as_mut().is_some_and(|n| {
                        n.label(ctx, &bookmark.name, 8., y, 13., color, false, false)
                    }) {
                        label(ctx, &bookmark.name, 8., y, 13., color, false, false);
                    }
                }
            }
        }
        if let (Some(song), Some(index)) = (&self.song, &self.visible_notes)
            && !self.free_session.free_play
            && self.falling_notes
        {
            let note_texture = note_sprite::select(
                &self.render_cache.icons,
                self.render_cache.note_device_scale,
            );
            let mut tint_cache = self.render_cache.note_tints.borrow_mut();
            index.visit_timed(
                song,
                self.transport_clock.seconds,
                if cinematic {
                    projection.horizon_for(bounds)
                } else {
                    projection.horizon()
                },
                |n, (start, end)| {
                    let geometry_note = midi::Note {
                        start,
                        end,
                        ..n.clone()
                    };
                    let projected = if cinematic {
                        projection.project_in(&geometry_note, white_before, black, bounds)
                    } else {
                        projection.project_with_caps(&geometry_note, white_before, black)
                    };
                    let Some(projected) = projected else {
                        return;
                    };
                    let rectangle = projected.visible;
                    // Rendering and fingering now share precisely the same
                    // clipping rectangle, even for zero/short durations.
                    let Some(shade) = note_visuals::shade(
                        self.parts.as_ref(),
                        n,
                        start <= self.transport_clock.seconds && self.transport_clock.seconds < end,
                    ) else {
                        return;
                    };
                    if !cinematic {
                        if let Some(sprite) = note_texture {
                            if !native.as_mut().is_some_and(|n| {
                                n.note(
                                    ctx,
                                    sprite,
                                    &mut tint_cache,
                                    rectangle,
                                    projected.top_cut,
                                    projected.bottom_cut,
                                    shade,
                                )
                            }) {
                                note_sprite::paint_shaded(
                                    ctx,
                                    sprite,
                                    rectangle,
                                    projected.top_cut,
                                    projected.bottom_cut,
                                    shade,
                                    &mut tint_cache,
                                );
                            }
                        } else {
                            // Draw a rounded fallback when a note sprite is unavailable.
                            let r = rectangle;
                            if !native
                                .as_mut()
                                .is_some_and(|n| n.rounded(ctx, (r.x, r.y, r.w, r.h), 3., shade))
                            {
                                rounded(ctx, r.x, r.y, r.w, r.h, 3., shade);
                            }
                        }
                    }
                    if let Some(fingers) = self
                        .fingering_state
                        .finger_assignments
                        .as_ref()
                        .and_then(|f| f.get_all(n))
                        && rectangle.h >= 16.
                    {
                        let text = fingering::format_sequence(fingers);
                        let (x, y) = (rectangle.x + rectangle.w / 2., rectangle.y + 13.);
                        if !native
                            .as_mut()
                            .is_some_and(|n| n.label(ctx, &text, x, y, 12., WHITE, true, false))
                        {
                            label(ctx, &text, x, y, 12., WHITE, true, false);
                        }
                    }
                    if self.falling_labels
                        && (!self.labels_expected_only
                            || self.parts.as_ref().is_some_and(|parts| {
                                parts
                                    .note_role(n)
                                    .is_some_and(|role| role.playable(self.practice_hand))
                            }))
                    {
                        let name = if self.keyboard_label_numeric {
                            n.pitch.to_string()
                        } else {
                            learning::note_name(n.pitch)
                        };
                        let reserve = if self
                            .fingering_state
                            .finger_assignments
                            .as_ref()
                            .and_then(|f| f.get_all(n))
                            .is_some()
                        {
                            24.
                        } else {
                            0.
                        };
                        let region = layout::Rect {
                            x: 0.,
                            y: falling_top,
                            w: self.visual_layout.stage_width,
                            h: (falling_bottom - falling_top).max(0.),
                        };
                        if let Some(n) = native.as_mut() {
                            if let Some(fit) = falling_note_name_fit(
                                ctx,
                                rectangle,
                                region,
                                &name,
                                self.keyboard_label_size,
                                reserve,
                            ) && !n.note_name(ctx, &name, fit)
                            {
                                paint_falling_note_name(
                                    ctx,
                                    rectangle,
                                    region,
                                    &name,
                                    self.keyboard_label_size,
                                    reserve,
                                );
                            }
                        } else {
                            paint_falling_note_name(
                                ctx,
                                rectangle,
                                region,
                                &name,
                                self.keyboard_label_size,
                                reserve,
                            );
                        }
                    }
                    if self.fingering_state.finger_edit
                        && self.fingering_state.finger_selected
                            == Some(fingering::NoteId::from_note(n))
                    {
                        let bar = (rectangle.x - 1., rectangle.y, rectangle.w + 2., 3.);
                        let color = Color::rgba(1., 0.75, 0.16, 1.);
                        if !native.as_mut().is_some_and(|n| n.rect(ctx, bar, color)) {
                            rect(ctx, bar.0, bar.1, bar.2, bar.3, color);
                        }
                    }
                },
            );
        }
        let _ = ctx.restore();
        if self.free_session.free_play && self.falling_notes && !cinematic {
            let top = if self.free_score_visible() {
                free_score_ui::BOTTOM
            } else {
                falling_geometry::TOP
            };
            let bottom = 610. + extra_y;
            let bounds = falling_geometry::Bounds {
                top,
                bottom,
                strike: bottom,
            };
            for (color, pitch, age, released) in self.free_session.free_roll.bars(Instant::now()) {
                if let Some(p) =
                    projection.project_ascending(pitch, age, released, white_before, black, bounds)
                {
                    let r = p.visible;
                    let color = advanced_parts_screen::palette(color);
                    if !native
                        .as_mut()
                        .is_some_and(|n| n.rounded(ctx, (r.x, r.y, r.w, r.h), 3., color))
                    {
                        rounded(ctx, r.x, r.y, r.w, r.h, 3., color);
                    }
                }
            }
        }
        present_layers::restore(native);
    }

    fn paint_play_keyboard(
        &self,
        ctx: &Context,
        cinematic: bool,
        geometry: &super::keyboard_geometry::PianoGeometry,
        low: u8,
        high: u8,
    ) {
        let ww = geometry.white_width;
        if !cinematic {
            rect(
                ctx,
                0.,
                610.,
                self.visual_layout.stage_width,
                4.,
                self.visual_layout.theme.get("keyboardFelt"),
            );
            rect(
                ctx,
                0.,
                614.,
                self.visual_layout.stage_width,
                154.,
                Color::rgba(0.05, 0.05, 0.05, 1.),
            );
        }
        let sounding = self.sounding_keys();
        for pitch in low..=high {
            if black(pitch) {
                continue;
            }
            let x = geometry.x(pitch);
            let pressed = sounding[pitch as usize];
            // White-key atlas: 49x303px frames, ordered
            // C/D/E/F/G/A/B, including their characteristic black-key notches.
            let index = match pitch % 12 {
                0 => 0.,
                2 => 1.,
                4 => 2.,
                5 => 3.,
                7 => 4.,
                9 => 5.,
                11 => 6.,
                _ => 0.,
            };
            if !cinematic
                && !self.piano_tile(
                    ctx,
                    "play_KeysWhite",
                    index * 49.,
                    49.,
                    303.,
                    x,
                    620.,
                    ww,
                    146.,
                    pressed,
                )
            {
                rect(
                    ctx,
                    x + 1.,
                    620.,
                    (ww - 2.).max(1.),
                    146.,
                    if pressed {
                        Color::rgba(0.27, 0.73, 1., 1.)
                    } else {
                        Color::rgba(0.94, 0.94, 0.94, 1.)
                    },
                );
                rect(ctx, x, 620., 1., 146., Color::rgba(0., 0., 0., 1.));
            }
            self.draw_free_note_colors(ctx, pitch, x + 1., 759., (ww - 2.).max(1.));
            if self
                .practice_session
                .lesson
                .as_ref()
                .is_some_and(|lesson| lesson.is_expected(pitch))
            {
                rect(
                    ctx,
                    x + 3.,
                    755.,
                    (ww - 6.).max(2.),
                    6.,
                    Color::rgba(1., 0.77, 0.12, 1.),
                );
            }
            if self.keyboard_label_mode > 0
                && (self.keyboard_label_mode == 2 || pitch % 12 == 0)
                && (!self.labels_expected_only
                    || self
                        .practice_session
                        .lesson
                        .as_ref()
                        .is_some_and(|lesson| lesson.is_expected(pitch)))
            {
                let name = if self.keyboard_label_numeric {
                    pitch.to_string()
                } else {
                    learning::note_name(pitch)
                };
                // Recenter note-name text near the left edge so it stays inside the scene.
                let size = single_line_size(
                    ctx,
                    &name,
                    self.keyboard_label_size,
                    (ww - 2.).max(1.),
                    false,
                );
                let center = x + ww / 2.;
                label(ctx, &name, center, 746., size, DARK, true, false);
            }
        }
        for pitch in low..=high {
            if !black(pitch) {
                continue;
            }
            let x = geometry.x(pitch) - ww * 0.33;
            let pressed = sounding[pitch as usize];
            if !cinematic
                && !self.piano_tile(
                    ctx,
                    "play_KeysBlack",
                    182.,
                    26.,
                    200.,
                    x,
                    620.,
                    ww * 0.66,
                    90.,
                    pressed,
                )
            {
                rounded(
                    ctx,
                    x,
                    620.,
                    ww * 0.66,
                    90.,
                    3.,
                    if pressed {
                        Color::rgba(0.2, 0.6, 0.95, 1.)
                    } else {
                        Color::rgba(0.1, 0.1, 0.12, 1.)
                    },
                );
            }
            self.draw_free_note_colors(ctx, pitch, x + 1., 703., (ww * 0.66 - 2.).max(1.));
            if self
                .practice_session
                .lesson
                .as_ref()
                .is_some_and(|lesson| lesson.is_expected(pitch))
            {
                rect(
                    ctx,
                    x + 2.,
                    703.,
                    (ww * 0.66 - 4.).max(2.),
                    5.,
                    Color::rgba(1., 0.77, 0.12, 1.),
                );
            }
            if self.keyboard_label_mode == 2
                && (!self.labels_expected_only
                    || self
                        .practice_session
                        .lesson
                        .as_ref()
                        .is_some_and(|lesson| lesson.is_expected(pitch)))
            {
                let name = if self.keyboard_label_numeric {
                    pitch.to_string()
                } else {
                    learning::note_name(pitch)
                };
                label(
                    ctx,
                    &name,
                    x + ww * 0.33,
                    686.,
                    single_line_size(
                        ctx,
                        &name,
                        self.keyboard_label_size.min(14.),
                        (ww * 0.66 - 2.).max(1.),
                        false,
                    ),
                    WHITE,
                    true,
                    false,
                );
            }
        }
    }

    fn paint_play_progress(&self, ctx: &Context, cinematic: bool, hud_alpha: f64) {
        if cinematic && hud_alpha < 1. {
            let _ = ctx.save();
            ctx.rectangle(0., 579., self.visual_layout.stage_width, 31.);
            ctx.clip();
            ctx.push_group();
        }
        rect(
            ctx,
            0.,
            596.,
            self.visual_layout.stage_width,
            4.,
            Color::rgba(0.2, 0.7, 0.9, 1.),
        );
        if let Some(song) = &self.song {
            let progress = self.play_span.progress(self.transport_clock.seconds);
            rect(
                ctx,
                0.,
                588.,
                self.visual_layout.stage_width,
                5.,
                Color::rgba(0.3, 0.3, 0.3, 1.),
            );
            rect(
                ctx,
                0.,
                588.,
                self.visual_layout.stage_width * progress,
                5.,
                self.visual_layout.theme.get("buttonAccept"),
            );
            if self.show_user_bookmarks
                && let Some(marks) = &self.bookmarks
            {
                for &at in marks.points() {
                    if song.duration > 0. {
                        let x = self.play_span.progress(at) * self.visual_layout.stage_width;
                        rect(
                            ctx,
                            x - 2.,
                            579.,
                            4.,
                            18.,
                            self.visual_layout.theme.get("bookmarkUser"),
                        );
                    }
                }
            }
            if self.show_midi_markers {
                for marker in song
                    .metadata
                    .iter()
                    .flat_map(|track| track.marker_events.iter())
                {
                    if song.duration > 0. {
                        let x = self.play_span.progress(marker.at) * self.visual_layout.stage_width;
                        rect(
                            ctx,
                            x - 1.,
                            579.,
                            2.,
                            18.,
                            self.visual_layout.theme.get("bookmarkMidi"),
                        );
                    }
                }
            }
            if self.show_metadata_bookmarks {
                for bookmark in &self.metadata_bookmarks {
                    if song.duration > 0. {
                        let x =
                            self.play_span.progress(bookmark.at) * self.visual_layout.stage_width;
                        rect(
                            ctx,
                            x - 1.,
                            579.,
                            2.,
                            18.,
                            self.visual_layout.theme.get("bookmarkMetadata"),
                        );
                    }
                }
            }
            if self.show_key_signatures {
                for change in song
                    .metadata
                    .iter()
                    .flat_map(|track| track.key_signatures.iter())
                {
                    if song.duration > 0. {
                        let x = self.play_span.progress(change.at) * self.visual_layout.stage_width;
                        rect(
                            ctx,
                            x - 1.,
                            579.,
                            2.,
                            18.,
                            self.visual_layout.theme.get("bookmarkKeySignature"),
                        );
                    }
                }
            }
        }
        if cinematic && hud_alpha < 1. {
            let _ = ctx.pop_group_to_source();
            let _ = ctx.paint_with_alpha(hud_alpha);
            let _ = ctx.restore();
        }
    }

    fn paint_play_notation(
        &self,
        ctx: &Context,
        sheet_view: Option<sheet_view::View>,
        projection: falling_geometry::Projection,
        auto_sheet_notes: &crate::sheet_user_notes::UserNotes,
        matched_sheet_notes: &crate::sheet_user_notes::UserNotes,
    ) {
        if let (Some(view), Some(sheet), Some(score)) =
            (sheet_view, &self.sheet, &self.score_timing)
        {
            sheet.paint(
                ctx,
                score,
                view,
                self.transport_clock.seconds,
                self.sheet_palette(),
            );
            let mut markers = Vec::new();
            if let Some(range) = sheet.visible_time_range(score, view) {
                let mut append = |times: &[f64], name: &str| {
                    let color = self.visual_layout.theme.get(name);
                    markers.extend(
                        sheet_view::visible_markers(times, range)
                            .iter()
                            .map(|&at| (at, color)),
                    );
                };
                if self.show_user_bookmarks
                    && let Some(b) = &self.bookmarks
                {
                    append(b.points(), "bookmarkUser");
                }
                if let Some(song) = &self.song {
                    let times = sheet.markers(song, &self.metadata_bookmarks);
                    if self.show_midi_markers {
                        append(&times.midi, "bookmarkMidi");
                    }
                    if self.show_key_signatures {
                        append(&times.keys, "bookmarkKeySignature");
                    }
                    if self.show_metadata_bookmarks {
                        append(&times.metadata, "bookmarkMetadata");
                    }
                }
            }
            let loop_region = self
                .song
                .as_ref()
                .filter(|_| self.loop_state.loop_playback)
                .and_then(|song| self.loop_state.loop_controls.region(song.duration))
                .map(|(a, b)| (a, b, self.visual_layout.theme.get("timelineLoop")));
            sheet.paint_annotations(ctx, score, view, &markers, loop_region);
            sheet.paint_user_notes(
                ctx,
                score,
                view,
                self.transport_clock.seconds,
                if !self.playing && self.note_caption.is_frozen() {
                    &self.paused_sheet_auto
                } else {
                    auto_sheet_notes
                },
                Color::rgba(0.08, 0.38, 0.93, 1.),
                Color::rgba(0.08, 0.38, 0.93, 1.),
            );
            if self.show_user_notes {
                let user_notes = if self.practice_session.lesson.is_some()
                    || self.practice_session.rhythm.is_some()
                {
                    &self.sheet_user_notes
                } else {
                    matched_sheet_notes
                };
                sheet.paint_user_notes(
                    ctx,
                    score,
                    view,
                    self.transport_clock.seconds,
                    user_notes,
                    self.visual_layout.theme.get("notationNoteMatched"),
                    self.visual_layout.theme.get("notationNoteUnknown"),
                );
            }
            sheet.paint_flip(ctx, view, self.render_cache.icons.get("notation_flip"));
            let remaining = self.play_span.first_note - self.transport_clock.seconds;
            let width =
                sheet_view::count_in_width(view.region.w, remaining, self.transport_clock.speed);
            if width > 0. {
                let _ = ctx.save();
                ctx.rectangle(view.region.x, view.region.y, view.region.w, view.region.h);
                ctx.clip();
                rect(
                    ctx,
                    view.region.x,
                    view.region.y + 5.,
                    width,
                    10.,
                    self.visual_layout.theme.get("notationCountInBar"),
                );
                let _ = ctx.restore();
            }
            if view.mixed {
                let _ = ctx.save();
                ctx.rectangle(
                    0.,
                    view.bottom(),
                    self.visual_layout.stage_width,
                    (projection.clip_bottom() - view.bottom()).max(0.),
                );
                ctx.clip();
                ctx.translate(0., view.region.h);
                self.draw_learning_overlay(ctx);
                self.draw_praise(ctx);
                let _ = ctx.restore();
            }
        } else {
            self.draw_learning_overlay(ctx);
            self.draw_praise(ctx);
        }
    }
    pub(crate) fn draw_play_title_bar(&self, ctx: &Context) {
        if self.free_session.free_play
            || self.song.is_none()
            || !self.play_title_preferences.show_title
        {
            return;
        }
        let Some(title) = &self.play_title else {
            return;
        };

        let time_ms = (self.transport_clock.seconds - self.pre_roll_origin).max(0.) * 1_000.;
        let reduce_motion = gtk::is_initialized()
            && gtk::Settings::default()
                .is_some_and(|settings| !settings.property::<bool>("gtk-enable-animations"));
        let reduce_motion = self
            .play_title_preferences
            .reduce_motion
            .unwrap_or(reduce_motion);
        let opacity = play_title_bar::opacity_at(
            time_ms,
            !title.subtitle.is_empty(),
            !title.credits.is_empty(),
        );
        if time_ms > 4_500. {
            return;
        }
        rect(
            ctx,
            0.,
            215.,
            self.visual_layout.stage_width,
            6.,
            self.visual_layout.theme.get("titleBarLightAccent"),
        );
        rect(
            ctx,
            0.,
            221.,
            self.visual_layout.stage_width,
            6.,
            self.visual_layout.theme.get("titleBarDarkAccent"),
        );
        rect(
            ctx,
            0.,
            227.,
            self.visual_layout.stage_width,
            164.,
            self.visual_layout.theme.get("titleBarBackground"),
        );
        rect(
            ctx,
            0.,
            391.,
            self.visual_layout.stage_width,
            6.,
            self.visual_layout.theme.get("titleBarDarkAccent"),
        );
        rect(
            ctx,
            0.,
            397.,
            self.visual_layout.stage_width,
            6.,
            self.visual_layout.theme.get("titleBarLightAccent"),
        );

        let major_text = self
            .visual_layout
            .theme
            .get("titleBarMajorText")
            .with_opacity(opacity);
        let minor_text = self
            .visual_layout
            .theme
            .get("titleBarMinorText")
            .with_opacity(opacity);
        if !title.group.is_empty() {
            let width = title_credit_width(ctx, &title.group, 16.);
            let x = play_title_bar::horizontal_center(
                time_ms,
                self.visual_layout.stage_width,
                width,
                play_title_bar::motion_for_group(
                    !title.subtitle.is_empty(),
                    !title.credits.is_empty(),
                ),
                reduce_motion,
            );
            // Place this metadata group using the local vertical offset and
            // horizontal layout.
            label(ctx, &title.group, x, 252., 16., major_text, true, false);
        }
        if !title.main.is_empty() {
            let width = ctx
                .text_extents(&title.main)
                .map_or(0., |extents| extents.x_advance());
            let x = play_title_bar::horizontal_center(
                time_ms,
                self.visual_layout.stage_width,
                width,
                play_title_bar::motion_for_main(
                    !title.subtitle.is_empty(),
                    !title.credits.is_empty(),
                ),
                reduce_motion,
            );
            label(ctx, &title.main, x, 282., 44., major_text, true, false);
        }
        if !title.subtitle.is_empty() {
            let width = ctx
                .text_extents(&title.subtitle)
                .map_or(0., |extents| extents.x_advance());
            let x = play_title_bar::motion_for_subtitle(true, !title.credits.is_empty())
                .map(|motion| {
                    play_title_bar::horizontal_center(
                        time_ms,
                        self.visual_layout.stage_width,
                        width,
                        motion,
                        reduce_motion,
                    )
                })
                .unwrap_or(self.visual_layout.stage_width / 2.);
            label(ctx, &title.subtitle, x, 326., 26., major_text, true, false);
        }
        if (1..=3).contains(&title.credits.len()) {
            for (index, credit) in title.credits.iter().enumerate() {
                let name = self.visual_layout.theme.tr(credit.label, credit.label);
                let name_width = title_credit_width(ctx, name, 14.);
                let value_width = title_credit_width(ctx, &credit.value, 22.);
                let Some(position) = play_title_bar::credit_position(
                    time_ms,
                    self.visual_layout.stage_width,
                    name_width,
                    value_width,
                    index,
                    title.credits.len(),
                    !title.subtitle.is_empty(),
                    reduce_motion,
                ) else {
                    continue;
                };
                // Both credit fields share a 22 px frame with a three-unit baseline gap.
                // Use the local vertical placement.
                label(
                    ctx,
                    name,
                    position.label_x,
                    354.,
                    14.,
                    minor_text,
                    false,
                    false,
                );
                label(
                    ctx,
                    &credit.value,
                    position.value_x,
                    357.,
                    22.,
                    major_text,
                    false,
                    false,
                );
            }
        } else {
            // Special layouts cover one to three name/value pairs.
            // Use the general fallback for larger metadata sets.
            let columns = title.credits.len().max(1) as f64;
            for (index, credit) in title.credits.iter().enumerate() {
                let x = self.visual_layout.stage_width * (index as f64 + 0.5) / columns;
                label(
                    ctx,
                    self.visual_layout.theme.tr(credit.label, credit.label),
                    x,
                    354.,
                    14.,
                    minor_text,
                    true,
                    false,
                );
                label(ctx, &credit.value, x, 378., 22., major_text, true, false);
            }
        }
    }
}

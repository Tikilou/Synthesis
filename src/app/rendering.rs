// SPDX-License-Identifier: AGPL-3.0-only
//! Shared scene rendering and screen composition.

use super::Color;
use super::DisplayedLibrary;
use super::Screen;
use super::State;
use super::Theme;
use super::UI_H;
use super::UI_W;
use super::WHITE;
use super::label;
use super::rect;
use super::rounded;
use super::single_line_size;
use crate::free_play_layout;
use crate::layout;
use crate::popups;
use crate::present_layers;
use crate::settings_ui;
use crate::sheet_view;
use crate::ui_skin;
use crate::viewport;
use gtk4::cairo::Context;
use std::time::Instant;

impl State {
    pub(crate) fn update_stage_size(&mut self, width: f64, height: f64) {
        let width = width.max(UI_W);
        let height = height.max(UI_H);
        if (self.visual_layout.stage_width - width).abs() < 0.01
            && (self.visual_layout.stage_height - height).abs() < 0.01
        {
            return;
        }
        self.visual_layout.stage_width = width;
        self.visual_layout.stage_height = height;
        self.song_setup_layout.continue_button.x = width - 168.;
        self.library_data.folder_scroll = self
            .library_data
            .folder_scroll
            .min(self.folder_scroll_max());
        self.visual_layout.play_layout = self.visual_layout.play_layout_base.for_width(width);
        self.visual_layout.free_play_header =
            self.visual_layout.free_play_header_base.for_width(width);
        self.visual_layout.title_layout = self
            .visual_layout
            .title_layout_base
            .for_width(width)
            .for_height(height);
        self.visual_layout.library_layout = self
            .visual_layout
            .library_layout_base
            .for_width(width)
            .for_height(height);
        self.visual_layout.settings_layout = self
            .visual_layout
            .settings_layout_base
            .for_width(width)
            .for_height(height);
        self.settings_nav.settings_scroll_px = self
            .settings_nav
            .settings_scroll_px
            .min(self.settings_scroll_max());
        self.midi_output_state.output_page = self.midi_output_state.output_page.min(
            self.midi_output_state.output_names.len().saturating_sub(1) / self.output_page_size(),
        );
        if let Some((kind, _)) = self.popup {
            let id = match kind {
                popups::Kind::Display => "display",
                popups::Kind::Labels => "labels",
                popups::Kind::Zoom => "zoom",
                popups::Kind::Bookmarks => "bookmarks",
                popups::Kind::Metronome => "metronome",
            };
            if let Some(tool) = self
                .visual_layout
                .play_layout
                .toolbox
                .iter()
                .find(|t| t.id == id)
            {
                self.popup = Some((kind, tool.rect));
            }
        }
    }
    pub(crate) fn draw(&mut self, ctx: &Context, width: i32, height: i32) {
        self.fps_frames = self.fps_frames.saturating_add(1);
        let now = Instant::now();
        let elapsed = now.duration_since(self.fps_started).as_secs_f64();
        if elapsed >= 1. {
            self.fps_value = (f64::from(self.fps_frames) / elapsed).round() as u32;
            self.fps_frames = 0;
            self.fps_started = now;
        }
        let vp = viewport::Viewport::playback(width, height);
        self.update_stage_size(vp.scene_width(), vp.scene_height());
        self.library_data.displayed_library = if self.screen == Screen::Library {
            let view = self.library_view();
            self.library_data.offset = self.library_data.offset.min(
                view.len()
                    .saturating_sub(self.visual_layout.library_layout.visible_rows()),
            );
            Some(DisplayedLibrary {
                view,
                offset: self.library_data.offset,
            })
        } else {
            None
        };
        let device = self.render_cache.display_scale;
        self.cinema.get_mut().pixel_extent = Some((vp.width * device, vp.height * device));
        // Sample the worker's clock at presentation time, rather than
        // rendering the previous 16ms GTK timer sample. No practice or
        // scoring clock is advanced here.
        let model_position = self.transport_clock.seconds;
        if self.screen == Screen::Play
            && self.playing
            && !self.free_session.free_play
            && self.practice_session.lesson.is_none()
            && self.practice_session.rhythm.is_none()
            && self.accompaniment_until.is_none()
            && let Some(audio) = &self.audio_state.synth
        {
            let at = audio.position();
            if at.is_finite() && at >= model_position && at - model_position < 0.25 {
                self.transport_clock.seconds = at.min(self.play_span.end());
            }
        }
        let started = Instant::now();
        self.draw_scene(ctx, vp, width, height);
        self.render_cache.draw_profile.record(started.elapsed());
        self.transport_clock.seconds = model_position;
    }
    /// Off-screen rendering must not update the live FPS counters or leave
    /// alternate geometry, scroll limits or popup anchors on the input path.
    pub(crate) fn draw_capture(&mut self, ctx: &Context, width: i32, height: i32) {
        let saved_caption = self.caption_visual.borrow().clone();
        let dimensions = (
            self.visual_layout.stage_width,
            self.visual_layout.stage_height,
        );
        let scroll = self.settings_nav.settings_scroll_px;
        let folder_scroll = self.library_data.folder_scroll;
        let output_page = self.midi_output_state.output_page;
        let popup = self.popup;
        // Synchronize any pending role edit before moving the live
        // geometry out; capture must not restore an obsolete projection.
        let sheet_capture = if self.screen == Screen::Play && self.sheet_view().is_some() {
            self.sheet.as_ref().map(sheet_view::Sheet::begin_capture)
        } else {
            None
        };
        let vp = viewport::Viewport::playback(width, height);
        self.update_stage_size(vp.scene_width(), vp.scene_height());
        let previous_extent = self
            .cinema
            .get_mut()
            .pixel_extent
            .replace((f64::from(width), f64::from(height)));
        self.draw_scene(ctx, vp, width, height);
        self.cinema.get_mut().pixel_extent = previous_extent;
        self.caption_visual.replace(saved_caption);
        self.update_stage_size(dimensions.0, dimensions.1);
        self.settings_nav.settings_scroll_px = scroll;
        self.library_data.folder_scroll = folder_scroll;
        self.midi_output_state.output_page = output_page;
        self.popup = popup;
        if let (Some(sheet), Some(saved)) = (&self.sheet, sheet_capture) {
            sheet.end_capture(saved);
        }
    }
    pub(crate) fn draw_scene(
        &self,
        ctx: &Context,
        vp: viewport::Viewport,
        width: i32,
        height: i32,
    ) {
        let _ = ctx.save();
        // Use the GTK window's whole surface. Letterbox/pillarbox the
        // original aspect ratio instead of stretching the piano keys.
        rect(
            ctx,
            0.,
            0.,
            f64::from(width),
            f64::from(height),
            Color::rgba(0.035, 0.044, 0.062, 1.),
        );
        ctx.translate(vp.x, vp.y);
        ctx.scale(vp.scale, vp.scale);
        ctx.rectangle(0., 0., vp.scene_width(), vp.scene_height());
        ctx.clip();
        match self.screen {
            Screen::Home => self.home(ctx),
            Screen::Library => self.library(ctx),
            Screen::Folders => {
                self.draw_folder_screen(ctx);
                self.draw_keyboard_focus(ctx);
            }
            Screen::FolderHelp => {
                self.draw_folder_screen(ctx);
                self.draw_folder_help_screen(ctx);
                self.draw_keyboard_focus(ctx);
            }
            Screen::RecycleConfirm => {
                self.draw_recycle_dialog(ctx);
                self.draw_keyboard_focus(ctx);
            }
            Screen::SongSetup => self.song_setup(ctx),
            Screen::Benchmark => {
                self.draw_benchmark(ctx);
                self.draw_keyboard_focus(ctx);
            }
            Screen::PartSetup => {
                self.paint_advanced_parts(ctx);
                self.draw_keyboard_focus(ctx);
            }
            Screen::TimbreSetup => {
                self.draw_timbre_screen(ctx);
                self.draw_keyboard_focus(ctx);
            }
            Screen::SplitSetup => {
                self.draw_split_setup(ctx);
                self.draw_keyboard_focus(ctx);
            }
            Screen::Play => self.play(ctx),
            Screen::Settings => self.settings(ctx),
            Screen::Shortcuts => {
                self.draw_shortcuts(ctx);
                if self.settings_nav.shortcut_capture.is_none() {
                    self.draw_keyboard_focus(ctx);
                }
            }
            Screen::MidiOutputs => {
                self.draw_midi_outputs(ctx);
                self.draw_keyboard_focus(ctx);
            }
            Screen::KeyLights => {
                self.draw_key_lights(ctx);
                self.draw_keyboard_focus(ctx);
            }
            Screen::Profiles => {
                self.draw_profile_manager(ctx);
                self.draw_keyboard_focus(ctx);
            }
            Screen::ProfileDeleteConfirm => {
                self.draw_profile_delete(ctx);
                self.draw_keyboard_focus(ctx);
            }
        }
        // After drawing the playing area, draw overlays in the upper layer.
        let over = present_layers::overlay_context();
        let base = ctx;
        let ctx = over.as_ref().unwrap_or(ctx);
        if self.midi_input_state.midi_disconnect_visible {
            self.draw_device_disconnect(ctx);
        }
        self.draw_hotplug(ctx);
        self.draw_midi_notice(ctx);
        self.draw_ui_notice(ctx);
        self.draw_ui_tooltip(ctx);
        if self.show_fps && self.screen == Screen::Play {
            // Top-right corner: at the left it covered the position line.
            let x = self.visual_layout.stage_width - 102.;
            rounded(ctx, x, 48., 94., 27., 3., Color::rgba(0., 0., 0., 0.68));
            label(
                ctx,
                &format!("FPS {}", self.fps_value),
                x + 47.,
                62.,
                15.,
                WHITE,
                true,
                false,
            );
        }
        let _ = base.restore();
    }
    pub(crate) fn draw_device_disconnect(&self, ctx: &Context) {
        self.draw_midi_disconnect_dialog(ctx);
    }
    #[allow(clippy::too_many_arguments)] // Explicit rectangle geometry is intentional.
    pub(crate) fn styled_window(
        &self,
        ctx: &Context,
        style_name: &str,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        color: Color,
    ) {
        let result = self
            .visual_layout
            .skin
            .style(style_name)
            .is_some_and(|style| {
                self.render_cache.ui_style_cache.borrow_mut().paint(
                    ctx,
                    &style,
                    &self.render_cache.icons,
                    x,
                    y,
                    w,
                    h,
                    ui_skin::Rgba::new(color.r, color.g, color.b, color.a),
                )
            });
        if !result {
            rounded(ctx, x, y, w, h, 6., color);
        }
    }
    #[allow(clippy::too_many_arguments)] // Explicit button bounds and caption.
    pub(crate) fn button(
        &self,
        ctx: &Context,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        name: &str,
        accept: bool,
    ) {
        let color =
            self.visual_layout
                .theme
                .get(if accept { "buttonAccept" } else { "buttonFace" });
        self.styled_window(ctx, "sunkenButton", x, y, w, h, color);
        if matches!(name, "+" | "-" | "−") {
            super::paint_adjustment_symbol(
                ctx,
                x + w / 2.,
                y + h / 2.,
                16_f64.min(w * 0.5).min(h * 0.5),
                name == "+",
                WHITE,
            );
            return;
        }
        let name = self.visual_layout.theme.text(name);
        let size = single_line_size(ctx, name, 22., w - 12., false);
        label(ctx, name, x + w / 2., y + h / 2., size, WHITE, true, false);
    }
    pub(crate) fn backdrop(&self, ctx: &Context) {
        rect(
            ctx,
            0.,
            0.,
            self.visual_layout.stage_width,
            self.visual_layout.stage_height,
            self.visual_layout.theme.get("menuBackgroundAccent"),
        );
        rect(
            ctx,
            0.,
            0.,
            self.visual_layout.stage_width,
            44.,
            self.visual_layout.theme.get("header"),
        );
    }
    pub(crate) fn header(&self, ctx: &Context, title: &str) {
        self.backdrop(ctx);
        self.button(
            ctx,
            5.,
            3.,
            108.,
            38.,
            self.visual_layout.theme.tr("back", "Retour"),
            false,
        );
        label(
            ctx,
            &settings_ui::ellipsize(
                ctx,
                self.visual_layout.theme.text(title),
                24.,
                self.visual_layout.stage_width - 260.,
                false,
                false,
            ),
            self.visual_layout.stage_width / 2.,
            21.,
            24.,
            self.visual_layout.theme.get("headerText"),
            true,
            false,
        );
    }
}

pub(crate) struct VisualLayout {
    pub(crate) theme: Theme,
    pub(crate) theme_name: String,
    pub(crate) skin: ui_skin::UiSkin,
    pub(crate) title_layout: layout::TitleLayout,
    pub(crate) title_layout_base: layout::TitleLayout,
    pub(crate) library_layout: layout::LibraryLayout,
    pub(crate) library_layout_base: layout::LibraryLayout,
    pub(crate) play_layout: layout::PlayLayout,
    pub(crate) play_layout_base: layout::PlayLayout,
    /// Header of the Free Play screen.
    pub(crate) free_play_header: free_play_layout::FreePlayHeader,
    pub(crate) free_play_header_base: free_play_layout::FreePlayHeader,
    pub(crate) stage_width: f64,
    pub(crate) stage_height: f64,
    pub(crate) settings_layout: layout::SettingsLayout,
    pub(crate) settings_layout_base: layout::SettingsLayout,
    pub(crate) popup_display: popups::Layout,
    pub(crate) popup_display_simple: popups::Layout,
    pub(crate) popup_labels: popups::Layout,
    pub(crate) popup_zoom: popups::Layout,
    pub(crate) popup_bookmarks: popups::Layout,
    pub(crate) popup_metronome: popups::Layout,
}

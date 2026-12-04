// SPDX-License-Identifier: AGPL-3.0-only
//! GTK4 controls for free-play recording and editing.
use crate::{Color, Screen, State, WHITE, free_record, label, rounded};
use gtk4::cairo::Context;

impl State {
    pub(crate) fn remember_free_play_tempo(&mut self) {
        self.free_rhythm.free_play_tempo =
            crate::free_play_settings::Settings::from_factor(self.transport_clock.speed);
        match self.free_rhythm.free_play_tempo.save_changes(
            &crate::free_play_settings::Settings::default_path(),
            &self.free_rhythm.free_play_tempo_saved,
        ) {
            Ok(()) => self.free_rhythm.free_play_tempo_saved = self.free_rhythm.free_play_tempo,
            Err(error) => {
                self.message = format!("Tempo Free Play actif, mais non enregistré : {error}")
            }
        }
    }

    /// Header of `freePlayScreen` (see `free_play_layout`).
    pub(crate) fn draw_free_play_header(&self, ctx: &Context) {
        let ui = &self.visual_layout.free_play_header;
        self.styled_window(
            ctx,
            "backButton",
            ui.back.x,
            ui.back.y,
            ui.back.w,
            ui.back.h,
            self.visual_layout.theme.get("buttonSunken"),
        );
        let back_caption = if self.free_score_visible() {
            self.visual_layout.theme.text("Retour édition")
        } else {
            self.visual_layout.theme.tr("back", "Retour")
        };
        label(
            ctx,
            back_caption,
            ui.back.x + ui.back.w / 2.,
            ui.back.y + ui.back.h / 2.,
            crate::single_line_size(ctx, back_caption, 18., ui.back.w - 12., false),
            self.visual_layout.theme.get("buttonText"),
            true,
            false,
        );
        let icon = |name: &str, r: crate::layout::Rect| {
            let size = r.w.min(r.h);
            self.icon(ctx, name, r.x + (r.w - size) / 2., r.y, size);
        };
        let editing = self.free_score_visible();
        // Recording-only controls must not appear over the score editor.
        if !editing && self.free_play_take_ready() {
            icon("interface_share", ui.save);
            icon("interface_trash", ui.trash);
        }
        if !editing && self.free_session.free_recorder.recording() {
            crate::rounded(
                ctx,
                ui.record.x + 2.,
                ui.record.y + 3.,
                ui.record.w - 4.,
                ui.record.h - 6.,
                5.,
                self.visual_layout
                    .theme
                    .get("headerRecordIcon")
                    .with_alpha(0.45),
            );
        }
        let separator = |x: f64| {
            crate::rect(
                ctx,
                x,
                8.,
                2.,
                28.,
                self.visual_layout.theme.get("headerText").with_alpha(0.35),
            );
        };
        separator(ui.record.x - 2.);
        icon(
            if editing {
                if self.free_session.free_score.capture.is_some() {
                    "interface_stop"
                } else if self.free_session.free_score_transport.is_some() {
                    "interface_pause"
                } else {
                    "interface_play"
                }
            } else {
                "interface_record"
            },
            ui.record,
        );
        separator(ui.speed_down.x - 2.);
        icon("interface_minus", ui.speed_down);
        label(
            ctx,
            &format!(
                "{}",
                if editing {
                    self.free_session.free_score.bpm()
                } else {
                    (f64::from(crate::free_play_styles::BASE_BPM) * self.transport_clock.speed)
                        .round() as u32
                }
            ),
            ui.bpm.x + ui.bpm.w / 2.,
            ui.bpm.y + 18.,
            20.,
            self.visual_layout.theme.get("headerText"),
            true,
            false,
        );
        label(
            ctx,
            "BPM",
            ui.bpm.x + ui.bpm.w / 2.,
            ui.bpm.y + 35.,
            10.,
            self.visual_layout.theme.get("headerText"),
            true,
            false,
        );
        icon("interface_plus", ui.speed_up);
        separator(ui.style.x - 2.);
        // The style button carries the metronome icon in freePlayScreen; it
        // also shows an active metronome (M / Metronome shortcut).
        if if editing {
            self.free_session.free_score.click_track
        } else {
            self.free_rhythm.free_beat_popup
                || self.free_rhythm.free_beat_style.is_some()
                || self.metronome.enabled()
        } {
            crate::rounded(
                ctx,
                ui.style.x + 1.,
                ui.style.y + 2.,
                ui.style.w - 2.,
                ui.style.h - 4.,
                5.,
                Color::rgba(0.2, 0.75, 0.3, 0.5),
            );
        }
        icon("interface_metronome", ui.style);
        separator(ui.style.x + ui.style.w);
        let elapsed = if editing {
            self.free_session
                .free_score_transport
                .as_ref()
                .map_or(0., |t| t.score_seconds().max(0.))
        } else {
            self.free_session.free_recorder.elapsed().as_secs_f64()
        };
        label(
            ctx,
            &format!("{:02}:{:05.2}", (elapsed / 60.) as u64, elapsed % 60.),
            ui.time.0,
            ui.time.1,
            20.,
            self.visual_layout.theme.get("headerText"),
            false,
            false,
        );
        for tool in &ui.toolbox {
            let asset = if tool.id == "screenSize" && self.fullscreen {
                "interface_screen_restore"
            } else {
                &tool.image
            };
            icon(asset, tool.rect);
        }
    }

    /// Show share and trash controls for stopped takes containing notes.
    pub(crate) fn free_play_take_ready(&self) -> bool {
        !self.free_session.free_recorder.recording() && self.free_session.free_recorder.has_notes()
    }

    pub(crate) fn draw_free_record_controls(&self, ctx: &Context) {
        if !self.free_session.free_play || self.screen != Screen::Play {
            return;
        }
        // A playback popover owns its entire region, including its header.
        if self.popup.is_some() {
            return;
        }
        let tracks = self.visual_layout.free_play_header.tracks;
        self.button(
            ctx,
            tracks.x,
            tracks.y,
            tracks.w,
            tracks.h,
            "Pistes",
            self.free_rhythm.free_tracks_popup,
        );
        let (notes, count) = if self.free_score_visible() {
            let score = self.free_session.free_score.score();
            let notes = score.total_note_count();
            (notes, score.tracks.len().max(usize::from(notes > 0)))
        } else {
            (
                self.free_session.free_recorder.note_count(),
                self.free_session.free_recorder.track_count(),
            )
        };
        let counter = format!(
            "{notes} {} / {count} {}",
            self.visual_layout.theme.text("notes"),
            self.visual_layout.theme.text("Pistes")
        );
        let width = crate::text_width(ctx, &counter, 15., false);
        label(
            ctx,
            &counter,
            tracks.x - 12. - width,
            tracks.y + tracks.h / 2.,
            15.,
            WHITE,
            false,
            false,
        );
        if self.free_score_visible() {
            return;
        }
        if self.free_session.free_recorder.recording() {
            label(
                ctx,
                "ENREGISTREMENT",
                24.,
                105.,
                20.,
                self.visual_layout.theme.get("warnAgainstBackground"),
                false,
                true,
            );
        } else if self.free_session.free_recorder.has_notes() {
            label(
                ctx,
                "Prise prête : sauvegardez ou effacez-la.",
                24.,
                105.,
                18.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
        if self.message.starts_with("Enregistrement") || self.message.starts_with("Sauvegarde") {
            label(ctx, &self.message, 24., 137., 15., WHITE, false, false);
        }
        self.draw_free_tracks(ctx);
        self.draw_free_beat_style(ctx);
    }

    fn draw_free_tracks(&self, ctx: &Context) {
        if !self.free_rhythm.free_tracks_popup {
            return;
        }
        let (x, y, w) = (self.visual_layout.stage_width - 456., 48., 440.);
        self.styled_window(
            ctx,
            "softEdgeWindow",
            x,
            y,
            w,
            316.,
            self.visual_layout.theme.get("buttonFace"),
        );
        label(
            ctx,
            self.visual_layout.theme.text("Pistes MIDI - Session libre"),
            x + w / 2.,
            y + 22.,
            16.,
            self.visual_layout.theme.get("buttonText"),
            true,
            false,
        );
        let tracks = self.free_session.free_recorder.tracks();
        if tracks.is_empty() {
            label(
                ctx,
                "Jouez au clavier virtuel ou connectez une entrée MIDI.",
                x + 16.,
                y + 58.,
                13.,
                self.visual_layout.theme.get("buttonText"),
                false,
                false,
            );
            return;
        }
        for (index, (_, program, color)) in tracks.iter().copied().enumerate() {
            let row_y = y + 34. + index as f64 * 43.;
            rounded(
                ctx,
                x + 7.,
                row_y,
                w - 14.,
                39.,
                4.,
                self.visual_layout.theme.get("buttonSunken"),
            );
            let delete_enabled = !self.free_session.free_recorder.recording();
            self.button(ctx, x + 10., row_y + 4., 38., 30., "×", delete_enabled);
            label(
                ctx,
                &format!("Piste {}", index + 1),
                x + 55.,
                row_y + 20.,
                12.,
                self.visual_layout.theme.get("buttonText"),
                false,
                false,
            );
            self.button(
                ctx,
                x + 104.,
                row_y + 4.,
                190.,
                30.,
                self.visual_layout
                    .theme
                    .catalog
                    .locale
                    .program(usize::from(program)),
                false,
            );
            for swatch in 0..6u8 {
                let sx = x + 310. + f64::from(swatch) * 19.;
                rounded(
                    ctx,
                    sx,
                    row_y + 9.,
                    15.,
                    20.,
                    3.,
                    crate::advanced_parts_screen::palette(swatch),
                );
                if swatch == color {
                    rounded(
                        ctx,
                        sx - 2.,
                        row_y + 6.,
                        19.,
                        26.,
                        4.,
                        self.visual_layout.theme.get("buttonText"),
                    );
                    rounded(
                        ctx,
                        sx,
                        row_y + 8.,
                        15.,
                        22.,
                        3.,
                        crate::advanced_parts_screen::palette(swatch),
                    );
                }
            }
        }
        if let Some((source, family)) = self.free_rhythm.free_track_editor {
            self.draw_free_track_instrument(ctx, source, family);
        }
    }

    fn draw_free_track_instrument(&self, ctx: &Context, source: u8, family: usize) {
        let (x, y, w, h) = (self.visual_layout.stage_width - 456., 48., 440., 354.);
        self.styled_window(
            ctx,
            "softEdgeWindow",
            x,
            y,
            w,
            h,
            self.visual_layout.theme.get("buttonFace"),
        );
        let track_number = self
            .free_session
            .free_recorder
            .tracks()
            .iter()
            .position(|&(lane, _, _)| lane == source)
            .map_or(1, |index| index + 1);
        label(
            ctx,
            &format!("Instrument - piste {track_number}"),
            x + w / 2.,
            y + 20.,
            15.,
            self.visual_layout.theme.get("buttonText"),
            true,
            false,
        );
        for index in 0..16usize {
            let col = index % 4;
            let row = index / 4;
            let bx = x + 9. + col as f64 * 105.;
            let by = y + 31. + row as f64 * 30.;
            self.button(
                ctx,
                bx,
                by,
                101.,
                27.,
                self.visual_layout.theme.catalog.locale.family(index),
                family == index,
            );
        }
        for index in 0..8usize {
            let col = index % 2;
            let row = index / 2;
            let program = family * 8 + index;
            self.button(
                ctx,
                x + 9. + col as f64 * 211.,
                y + 158. + row as f64 * 36.,
                207.,
                32.,
                self.visual_layout.theme.catalog.locale.program(program),
                self.free_session
                    .free_recorder
                    .tracks()
                    .iter()
                    .any(|&(lane, current, _)| lane == source && current as usize == program),
            );
        }
    }

    fn draw_free_beat_style(&self, ctx: &Context) {
        if !self.free_rhythm.free_beat_popup {
            return;
        }
        let (x, y, w) = (568., 48., 330.);
        self.styled_window(
            ctx,
            "softEdgeWindow",
            x,
            y,
            w,
            376.,
            self.visual_layout.theme.get("buttonFace"),
        );
        label(
            ctx,
            "Style rythmique",
            x + 16.,
            y + 23.,
            16.,
            self.visual_layout.theme.get("buttonText"),
            true,
            false,
        );
        for (i, style) in crate::free_play_styles::STYLES.iter().enumerate() {
            let row_y = y + 34. + i as f64 * 36.;
            self.button(
                ctx,
                x + 10.,
                row_y,
                w - 20.,
                32.,
                style.label,
                self.free_rhythm.free_beat_style == Some(i),
            );
        }
        let slider_y = y + 34. + crate::free_play_styles::STYLES.len() as f64 * 36. + 6.;
        label(
            ctx,
            "Volume du beat",
            x + 14.,
            slider_y + 17.,
            14.,
            self.visual_layout.theme.get("buttonText"),
            false,
            false,
        );
        rounded(
            ctx,
            x + 170.,
            slider_y + 11.,
            146.,
            8.,
            4.,
            self.visual_layout.theme.get("buttonSunken"),
        );
        rounded(
            ctx,
            x + 170.,
            slider_y + 11.,
            146. * f64::from(self.free_rhythm.free_beat_volume) / 127.,
            8.,
            4.,
            self.visual_layout.theme.get("buttonAccept"),
        );
        let knob_x = x + 170. + 146. * f64::from(self.free_rhythm.free_beat_volume) / 127.;
        rounded(
            ctx,
            knob_x - 6.,
            slider_y + 6.,
            12.,
            18.,
            5.,
            self.visual_layout.theme.get("buttonText"),
        );
        label(
            ctx,
            &format!(
                "{}%",
                (u16::from(self.free_rhythm.free_beat_volume) * 100 / 127)
            ),
            x + 250.,
            slider_y + 30.,
            11.,
            self.visual_layout.theme.get("buttonText"),
            false,
            false,
        );
        self.button(
            ctx,
            x + 10.,
            y + 340.,
            w - 20.,
            30.,
            "Aucun",
            self.free_rhythm.free_beat_style.is_none(),
        );
    }

    /// Handles the Free Play style button and its compact style/volume panel.
    pub(crate) fn free_beat_style_click(&mut self, x: f64, y: f64) -> bool {
        if self.free_score_visible() || !self.free_session.free_play || self.screen != Screen::Play
        {
            return false;
        }
        if self.free_rhythm.free_beat_popup {
            let (left, top, width) = (568., 48., 330.);
            let slider_y = top + 34. + crate::free_play_styles::STYLES.len() as f64 * 36. + 6.;
            if (left..=left + width).contains(&x) && (top..=top + 376.).contains(&y) {
                if y >= top + 34.
                    && y < top + 34. + crate::free_play_styles::STYLES.len() as f64 * 36.
                {
                    let index = ((y - top - 34.) / 36.) as usize;
                    self.select_free_beat_style(Some(index));
                } else if (slider_y..slider_y + 30.).contains(&y)
                    && (left + 160. ..=left + 326.).contains(&x)
                {
                    let volume = (((x - left - 170.) / 146.).clamp(0., 1.) * 127.).round() as u8;
                    self.set_free_beat_volume(volume);
                } else if y >= top + 340. {
                    self.select_free_beat_style(None);
                }
                return true;
            }
            self.free_rhythm.free_beat_popup = false;
            return true;
        }
        if self.visual_layout.free_play_header.style.hit(x, y) {
            self.popup = None;
            self.free_rhythm.free_beat_popup = true;
            return true;
        }
        false
    }

    pub(crate) fn free_track_click(&mut self, x: f64, y: f64) -> bool {
        if self.free_score_visible() || !self.free_session.free_play || self.screen != Screen::Play
        {
            return false;
        }
        if let Some((source, family)) = self.free_rhythm.free_track_editor {
            let x = x - (self.visual_layout.stage_width - 1024.);
            let track_number = self
                .free_session
                .free_recorder
                .tracks()
                .iter()
                .position(|&(lane, _, _)| lane == source)
                .map_or(1, |index| index + 1);
            if (568. ..=1008.).contains(&x) && (48. ..=402.).contains(&y) {
                if (79. ..199.).contains(&y) {
                    let col = ((x - 577.) / 105.).floor() as usize;
                    let row = ((y - 79.) / 30.).floor() as usize;
                    if col < 4 && row < 4 {
                        self.free_rhythm.free_track_editor = Some((source, row * 4 + col));
                    }
                } else if (206. ..=350.).contains(&y) && (577. ..=1008.).contains(&x) {
                    let col = usize::from(x >= 788.);
                    let row = ((y - 206.) / 36.).floor() as usize;
                    let program = family * 8 + row * 2 + col;
                    if row < 4
                        && self
                            .free_session
                            .free_recorder
                            .set_track_program(source, program as u8)
                    {
                        if let Some(audio) = &self.audio_state.synth {
                            audio.program(source, program as u8);
                        }
                        self.message = format!(
                            "Instrument piste {track_number} modifié : {}",
                            self.visual_layout.theme.catalog.locale.program(program)
                        );
                        self.free_rhythm.free_track_editor = None;
                    }
                }
                return true;
            }
            self.free_rhythm.free_track_editor = None;
            return true;
        }
        if self.free_rhythm.free_tracks_popup {
            if self.visual_layout.free_play_header.tracks.hit(x, y) {
                self.free_rhythm.free_tracks_popup = false;
                return true;
            }
            let x = x - (self.visual_layout.stage_width - 1024.);
            if (568. ..=1008.).contains(&x) && (48. ..=364.).contains(&y) {
                let tracks = self.free_session.free_recorder.tracks();
                if y >= 82. {
                    let row = ((y - 82.) / 43.).floor() as usize;
                    if let Some(&(source, _, _)) = tracks.get(row) {
                        let row_x = x - 568.;
                        if row_x < 51. && !self.free_session.free_recorder.recording() {
                            if self.free_session.free_recorder.delete_track(source) {
                                self.message = format!("Piste {} supprimée de la prise", row + 1);
                            }
                        } else if (104. ..294.).contains(&row_x) {
                            self.free_rhythm.free_track_editor = Some((
                                source,
                                self.free_session
                                    .free_recorder
                                    .tracks()
                                    .iter()
                                    .find(|&&(lane, _, _)| lane == source)
                                    .map_or(0, |&(_, p, _)| usize::from(p) / 8),
                            ));
                        } else if (310. ..424.).contains(&row_x) {
                            let color = ((row_x - 310.) / 19.).floor() as u8;
                            self.free_session
                                .free_recorder
                                .set_track_color(source, color);
                        }
                    }
                }
                return true;
            }
            self.free_rhythm.free_tracks_popup = false;
            return true;
        }
        if self.popup.is_none() && self.visual_layout.free_play_header.tracks.hit(x, y) {
            self.popup = None;
            self.free_rhythm.free_beat_popup = false;
            self.free_rhythm.free_tracks_popup = true;
            return true;
        }
        false
    }

    fn select_free_beat_style(&mut self, index: Option<usize>) {
        self.stop_free_score_transport(false);
        self.free_rhythm.free_beat_style = index;
        if let Some(index) = index {
            match crate::free_play_styles::load(index) {
                Ok(song) => {
                    if let Some(audio) = &self.audio_state.synth {
                        audio.load(song, 0);
                        audio.loop_playback(true);
                        audio.speed(self.transport_clock.speed);
                        audio.controller(9, 7, self.free_rhythm.free_beat_volume);
                        audio.play();
                        let mut held = std::collections::HashSet::new();
                        held.extend(self.pressed.iter().map(|&(_, pitch)| (0, pitch)));
                        held.extend(self.midi_pressed.iter().copied());
                        for (channel, pitch) in held {
                            audio.start(channel, pitch, 100);
                        }
                    }
                    self.message = format!(
                        "Style rythmique : {}",
                        crate::free_play_styles::STYLES[index].label
                    );
                }
                Err(error) => self.message = format!("Motif rythmique invalide : {error}"),
            }
        } else {
            if let Some(audio) = &self.audio_state.synth {
                audio.pause();
                audio.all_off();
            }
            self.message = "Style rythmique désactivé".into();
        }
        self.free_rhythm.free_beat_popup = false;
    }

    fn set_free_beat_volume(&mut self, volume: u8) {
        self.free_rhythm.free_beat_volume = volume;
        if self.free_rhythm.free_beat_style.is_some()
            && let Some(audio) = &self.audio_state.synth
        {
            audio.controller(9, 7, volume);
        }
    }
    pub(crate) fn free_recorder_toggle(&mut self) {
        if self.free_session.free_score_transport.is_some() {
            self.message = "Arrêtez la lecture de la partition avant d’enregistrer.".into();
            return;
        }
        self.drain_midi_packets(self.midi_input_state.midi_owner_since);
        if self.free_session.free_recorder.recording() {
            self.free_session.free_recorder.stop();
            self.message = format!(
                "Enregistrement arrêté : {} notes / {} pistes",
                self.free_session.free_recorder.note_count(),
                self.free_session.free_recorder.track_count()
            );
            if let Err(error) = self.free_session.free_recorder.result() {
                self.message = format!("{} - {error}", self.message);
            }
        } else if self.free_session.free_recorder.start() {
            for &channel in &self.midi_input_state.midi_sustain {
                self.free_session.free_recorder.controller(channel, 64, 127);
            }
            // Each recording pass adds one track;
            // every input received meanwhile belongs to it.
            self.message = format!(
                "Enregistrement de la piste {} commencé",
                self.free_session.free_recorder.track_count() + 1
            );
        } else {
            self.message = "Six pistes au maximum : supprimez-en une pour enregistrer".into();
        }
    }
    pub(crate) fn free_record_click(&mut self, x: f64, y: f64) -> Option<crate::Action> {
        if self.free_score_visible()
            || !self.free_session.free_play
            || self.screen != Screen::Play
            || y >= 44.
        {
            return None;
        }
        let ui = &self.visual_layout.free_play_header;
        if self.free_play_take_ready() && ui.save.hit(x, y) {
            self.message = match self.free_session.free_recorder.result() {
                Ok(_) => "Enregistrement prêt pour la sauvegarde".into(),
                Err(error) => error.clone(),
            };
            if self.free_session.free_recorder.result().is_ok() {
                return Some(crate::Action::SaveRecording);
            }
            return Some(crate::Action::None);
        }
        if self.free_play_take_ready() && ui.trash.hit(x, y) {
            self.free_session.free_recorder.clear();
            self.message = "Enregistrement effacé".into();
            return Some(crate::Action::None);
        }
        if ui.record.hit(x, y) {
            self.free_recorder_toggle();
            return Some(crate::Action::None);
        }
        None
    }
    pub(crate) fn free_record_save(
        &mut self,
        name: &str,
        quant: Option<free_record::Quantization>,
    ) {
        if self.free_session.free_recorder.result().is_ok() {
            let takes = self.free_session.free_recorder.takes();
            let bpm = self.free_rhythm.free_play_tempo.bpm();
            match free_record::save_in_library(
                self.free_session.free_recorder.events(),
                &takes,
                name,
                quant,
                bpm,
            ) {
                Ok(path) => {
                    self.message = format!("Sauvegarde MIDI réussie : {}", path.display());
                    self.free_session.free_recorder.clear();
                    self.schedule_library_scan();
                }
                Err(error) => self.message = format!("Sauvegarde MIDI impossible : {error}"),
            }
        } else {
            self.message = "Aucune prise arrêtée n'est disponible".into();
        }
    }
    pub(crate) fn free_record_can_leave(&mut self) -> bool {
        if self.free_session.free_play
            && (self.free_session.free_recorder.recording()
                || self.free_session.free_recorder.has_notes())
        {
            self.message = "Sauvegardez ou effacez l'enregistrement avant de quitter.".into();
            return false;
        }
        true
    }
}

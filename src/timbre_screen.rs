// SPDX-License-Identifier: AGPL-3.0-only
//! General MIDI preset chooser, organized into 16 instrument families.
use crate::{Screen, State, WHITE, instrument_program as gm, label, parts};
use gtk4::cairo::Context;
impl State {
    pub(crate) fn instrument_volume_rects(&self) -> [crate::layout::Rect; 4] {
        let r = |x, y, w, h| crate::layout::Rect { x, y, w, h };
        let center = self.visual_layout.stage_width / 2.;
        [
            r(center - 266., 604., 44., 38.),
            r(center - 210., 604., 300., 38.),
            r(center + 102., 604., 44., 38.),
            r(center + 158., 604., 108., 38.),
        ]
    }
    pub(crate) fn commit_timbre_volume_drag(&mut self) {
        if let Some(gain) = self.part_editor.timbre_volume_drag.take()
            && self.screen == Screen::TimbreSetup
            && !self.part_editor.global_timbre_picker
            && let Some(part) = self.part_editor.timbre_selected
        {
            self.change_instrument_volume(part, gain);
        }
    }
    pub(crate) fn adjust_timbre_volume_key(&mut self, up: bool) -> bool {
        let Some(part) = self.part_editor.timbre_selected else {
            return false;
        };
        let Some(parts) = self.parts.as_ref() else {
            return false;
        };
        let old = parts.volume(part, self.part_editor.timbre_prepared);
        let gain = if up {
            old.saturating_add(1).min(100)
        } else {
            old.saturating_sub(1)
        };
        self.change_instrument_volume(part, gain);
        true
    }
    fn change_instrument_volume(&mut self, part: parts::Part, gain: u8) {
        if self.practice_session.lesson.is_some() || self.practice_session.rhythm.is_some() {
            self.message = "Quittez l’exercice avant de modifier le volume".into();
            return;
        }
        let (Some(parts), Some(song)) = (&mut self.parts, &self.song) else {
            return;
        };
        match if let Some(track) = self.part_editor.timbre_prepared {
            self.native_source_times
                .as_ref()
                .ok_or_else(|| std::io::Error::other("Piste préparée non vérifiée"))
                .and_then(|times| parts.set_prepared_volume(song, times, track, gain))
        } else {
            parts.set_volume(part, gain, song)
        } {
            Ok(()) => {
                self.message.clear();
                if self
                    .midi_output_state
                    .output_settings
                    .collapses_song_channels()
                    && gain != 100
                {
                    self.message="Une sortie MIDI impose un canal unique : son volume ne peut pas être séparé par instrument.".into();
                }
                self.refresh_part_audio();
            }
            Err(e) => self.message = format!("Volume non enregistré : {e}"),
        }
    }
    pub(crate) fn draw_timbre_screen(&self, ctx: &Context) {
        let part = self.part_editor.timbre_selected;
        if part.is_none() && !self.part_editor.global_timbre_picker {
            return;
        }
        let prepared = self.part_editor.timbre_prepared.and_then(|track| {
            self.part_editor
                .advanced_prepared_cards
                .as_ref()?
                .iter()
                .find(|c| c.track == track)
        });
        self.header(ctx, "Instruments GM");
        label(
            ctx,
            &if self.part_editor.global_timbre_picker {
                self.visual_layout
                    .theme
                    .text("Instrument global - toutes les pistes mélodiques")
                    .into()
            } else {
                prepared.map_or_else(
                    || {
                        part.map_or_else(String::new, |p| {
                            format!("Piste {} / Canal {}", p.track + 1, p.channel + 1)
                        })
                    },
                    |c| {
                        format!(
                            "Piste préparée {} / source {}",
                            u32::from(c.track) + 1,
                            u32::from(c.raw.track) + 1
                        )
                    },
                )
            },
            22.,
            90.,
            21.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        let family = self.part_editor.timbre_page.min(15);
        self.button(ctx, 22., 108., 56., 44., "<", false);
        label(
            ctx,
            &format!(
                "{} - {}",
                family + 1,
                self.visual_layout.theme.catalog.locale.family(family)
            ),
            self.visual_layout.stage_width / 2.,
            134.,
            22.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        self.button(
            ctx,
            self.visual_layout.stage_width - 78.,
            108.,
            56.,
            44.,
            ">",
            false,
        );
        let chosen = if self.part_editor.global_timbre_picker {
            Some(self.audio_state.global_instrument.program)
        } else if let Some(card) = prepared {
            Some(card.effective_program())
        } else {
            self.parts
                .as_ref()
                .zip(part)
                .and_then(|(p, part)| p.program_index(part))
        };
        for i in 0..8usize {
            let index = family * 8 + i;
            let x = 44. + (i % 2) as f64 * (self.visual_layout.stage_width - 80.) / 2.;
            let y = 174. + (i / 2) as f64 * 102.;
            self.styled_window(
                ctx,
                "sunkenButton",
                x,
                y,
                (self.visual_layout.stage_width - 112.) / 2.,
                86.,
                if chosen == Some(index as u8) {
                    self.visual_layout.theme.get("buttonAccept")
                } else {
                    self.visual_layout.theme.get("buttonFace")
                },
            );
            self.instrument_icon(ctx, index as u8, false, x + 11., y + 15., 54.);
            label(
                ctx,
                &format!(
                    "{:03} {}",
                    index + 1,
                    self.visual_layout.theme.catalog.locale.program(index)
                ),
                x + 72.,
                y + 45.,
                16.,
                WHITE,
                false,
                false,
            );
        }
        let displayed = chosen.map_or("Original MIDI".to_owned(), |index| {
            format!(
                "{:03} {}",
                usize::from(index) + 1,
                self.visual_layout
                    .theme
                    .catalog
                    .locale
                    .program(usize::from(index))
            )
        });
        label(
            ctx,
            &format!(
                "{} : {displayed}",
                self.visual_layout.theme.text("Timbre sélectionné")
            ),
            25.,
            668.,
            16.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        if let Some((parts, part)) = self
            .parts
            .as_ref()
            .zip(part)
            .filter(|_| !self.part_editor.global_timbre_picker)
        {
            let gain = self
                .part_editor
                .timbre_volume_drag
                .unwrap_or_else(|| parts.volume(part, self.part_editor.timbre_prepared));
            let [minus, slider, plus, reset] = self.instrument_volume_rects();
            let caption = format!(
                "{} : {gain} %",
                self.visual_layout.theme.text("Volume de l'instrument")
            );
            label(
                ctx,
                &caption,
                self.visual_layout.stage_width / 2.,
                590.,
                17.,
                self.visual_layout.theme.get("textAgainstBackground"),
                true,
                true,
            );
            self.draw_stepper(ctx, minus, true, gain > 0);
            self.draw_stepper(ctx, plus, false, gain < 100);
            crate::rounded(
                ctx,
                slider.x,
                slider.y + 9.,
                slider.w,
                20.,
                10.,
                self.visual_layout.theme.get("buttonSunken"),
            );
            crate::rounded(
                ctx,
                slider.x,
                slider.y + 9.,
                slider.w * f64::from(gain) / 100.,
                20.,
                10.,
                self.visual_layout.theme.get("buttonAccept"),
            );
            let marker = slider.x + slider.w * f64::from(gain) / 100.;
            crate::rounded(
                ctx,
                marker - 5.,
                slider.y + 4.,
                10.,
                30.,
                5.,
                self.visual_layout.theme.get("textAgainstBackground"),
            );
            self.button(ctx, reset.x, reset.y, reset.w, reset.h, "100 %", false);
        }
        self.button(
            ctx,
            25.,
            695.,
            168.,
            48.,
            if self.part_editor.global_timbre_picker {
                "Piano par défaut"
            } else if prepared.is_some() {
                "Timbre source"
            } else {
                "Original MIDI"
            },
            false,
        );
        self.button(
            ctx,
            self.visual_layout.stage_width - 196.,
            695.,
            169.,
            48.,
            "Retour",
            true,
        );
        if !self.message.is_empty() {
            let cropped = crate::settings_ui::ellipsize(
                ctx,
                &self.message,
                14.,
                self.visual_layout.stage_width - 240.,
                false,
                false,
            );
            label(
                ctx,
                &cropped,
                220.,
                747.,
                14.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
    }
    pub(crate) fn timbre_click(&mut self, x: f64, y: f64) {
        if self.part_editor.global_timbre_picker {
            if (y < 44. && x < 125.)
                || ((695. ..743.).contains(&y) && x >= self.visual_layout.stage_width - 196.)
            {
                self.part_editor.global_timbre_picker = false;
                self.screen = Screen::Settings;
            } else if (108. ..152.).contains(&y) {
                if x < 80. {
                    self.part_editor.timbre_page = (self.part_editor.timbre_page + 15) % 16;
                } else if x > self.visual_layout.stage_width - 80. {
                    self.part_editor.timbre_page = (self.part_editor.timbre_page + 1) % 16;
                }
            } else if (695. ..743.).contains(&y) && (25. ..193.).contains(&x) {
                self.set_global_instrument(crate::global_instrument::Settings {
                    program: 0,
                    ..self.audio_state.global_instrument
                });
                self.part_editor.timbre_page = 0;
                if let Some(audio) = &self.audio_state.synth {
                    audio.preview(self.audio_state.global_instrument.program, 60);
                }
            } else {
                for i in 0..8 {
                    if crate::hit(
                        x,
                        y,
                        44. + (i % 2) as f64 * (self.visual_layout.stage_width - 80.) / 2.,
                        174. + (i / 2) as f64 * 102.,
                        (self.visual_layout.stage_width - 112.) / 2.,
                        86.,
                    ) {
                        self.set_global_instrument(crate::global_instrument::Settings {
                            program: (self.part_editor.timbre_page * 8 + i) as u8,
                            ..self.audio_state.global_instrument
                        });
                        if let Some(audio) = &self.audio_state.synth {
                            audio.preview(self.audio_state.global_instrument.program, 60);
                        }
                        break;
                    }
                }
            }
            return;
        }
        if y < 44. && x < 125. {
            self.screen = Screen::PartSetup;
            self.part_editor.timbre_selected = None;
            self.part_editor.timbre_prepared = None;
            return;
        }
        let Some(part) = self.part_editor.timbre_selected else {
            return;
        };
        let [minus, slider, plus, reset] = self.instrument_volume_rects();
        let old = self
            .parts
            .as_ref()
            .map_or(100, |p| p.volume(part, self.part_editor.timbre_prepared));
        let gain = if minus.hit(x, y) {
            Some(old.saturating_sub(1))
        } else if plus.hit(x, y) {
            Some(old.saturating_add(1).min(100))
        } else if reset.hit(x, y) {
            Some(100)
        } else if slider.hit(x, y) {
            self.part_editor.timbre_volume_drag =
                Some(((x - slider.x) / slider.w * 100.).round().clamp(0., 100.) as u8);
            return;
        } else {
            None
        };
        if let Some(gain) = gain {
            self.change_instrument_volume(part, gain);
            return;
        }
        if (108. ..152.).contains(&y) {
            if x < 80. {
                self.part_editor.timbre_page = (self.part_editor.timbre_page + 15) % 16;
            }
            if x > self.visual_layout.stage_width - 80. {
                self.part_editor.timbre_page = (self.part_editor.timbre_page + 1) % 16;
            }
            return;
        }
        if (695. ..743.).contains(&y) {
            if x < 193. {
                self.save_timbre(part, None);
            } else if x >= self.visual_layout.stage_width - 196. {
                self.part_editor.timbre_selected = None;
                self.part_editor.timbre_prepared = None;
                self.screen = Screen::PartSetup;
            }
            return;
        }
        for i in 0..8usize {
            let left = 44. + (i % 2) as f64 * (self.visual_layout.stage_width - 80.) / 2.;
            let top = 174. + (i / 2) as f64 * 102.;
            if crate::hit(
                x,
                y,
                left,
                top,
                (self.visual_layout.stage_width - 112.) / 2.,
                86.,
            ) {
                self.save_timbre(part, Some((self.part_editor.timbre_page * 8 + i) as u8));
                return;
            }
        }
    }
    pub(crate) fn open_prepared_timbre(&mut self, card: &parts::PreparedCard) {
        self.part_editor.global_timbre_picker = false;
        self.part_editor.timbre_selected = Some(card.raw);
        self.part_editor.timbre_prepared = Some(card.track);
        self.part_editor.timbre_page = usize::from(card.effective_program()) / 8;
        self.message.clear();
        self.screen = Screen::TimbreSetup;
    }
    pub(crate) fn open_timbre(&mut self, part: parts::Part) {
        self.part_editor.global_timbre_picker = false;
        self.part_editor.timbre_prepared = None;
        let program = self
            .parts
            .as_ref()
            .and_then(|p| p.program_index(part).or_else(|| p.original_program(part)))
            .or_else(|| {
                self.song
                    .as_ref()
                    .map(|song| gm::program_for_part(song, part))
            })
            .unwrap_or(0);
        self.part_editor.timbre_selected = Some(part);
        self.part_editor.timbre_page = usize::from(program) / 8;
        self.message.clear();
        self.screen = Screen::TimbreSetup;
    }
    fn save_timbre(&mut self, part: parts::Part, program: Option<u8>) {
        if let Some(track) = self.part_editor.timbre_prepared {
            match self.edit_prepared_override(track, program, true) {
                Ok(()) => {
                    self.message = "Timbre préparé enregistré".into();
                    if let (Some(card), Some(audio)) = (
                        self.part_editor
                            .advanced_prepared_cards
                            .as_ref()
                            .and_then(|c| c.iter().find(|c| c.track == track)),
                        &self.audio_state.synth,
                    ) {
                        audio.preview(
                            self.audio_state
                                .global_instrument
                                .effective(card.effective_program(), card.raw.channel == 9),
                            card.first_pitch,
                        );
                    }
                }
                Err(e) => self.message = e,
            }
            return;
        }
        let (Some(parts), Some(song)) = (&mut self.parts, &self.song) else {
            return;
        };
        match parts.set_program_index(part, program, song) {
            Ok(()) => {
                self.message = program.map_or("Timbre original restauré".into(), |gm| {
                    format!("Programme {} enregistré", usize::from(gm) + 1)
                });
                self.refresh_part_audio();
                if let (Some(audio), Some(song)) = (&self.audio_state.synth, &self.song) {
                    let preset = program.unwrap_or_else(|| {
                        self.parts
                            .as_ref()
                            .and_then(|p| p.original_program(part))
                            .unwrap_or_else(|| gm::program_for_part(song, part))
                    });
                    let pitch = self
                        .parts
                        .as_ref()
                        .and_then(|p| p.preview_pitch(part))
                        .unwrap_or(72);
                    audio.preview(
                        self.audio_state
                            .global_instrument
                            .effective(preset, part.channel == 9),
                        pitch,
                    );
                }
            }
            Err(e) => self.message = format!("Choix refusé : {e}"),
        }
    }
}

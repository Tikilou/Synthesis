// SPDX-License-Identifier: AGPL-3.0-only
//! Playback popup layouts, actions and presentation.

use super::State;
use super::label;
use super::notify_shared_preferences;
use super::rounded;
use crate::cinema;
use crate::keyboard_zoom;
use crate::play_title_bar;
use crate::popups;
use crate::settings_ui;
use gtk4::cairo::Context;

impl State {
    pub(crate) fn popup_layout(&self, kind: popups::Kind) -> &popups::Layout {
        match kind {
            popups::Kind::Display if !self.settings_nav.settings_detail.0 => {
                &self.visual_layout.popup_display_simple
            }
            popups::Kind::Display => &self.visual_layout.popup_display,
            popups::Kind::Labels => &self.visual_layout.popup_labels,
            popups::Kind::Zoom => &self.visual_layout.popup_zoom,
            popups::Kind::Bookmarks => &self.visual_layout.popup_bookmarks,
            popups::Kind::Metronome => &self.visual_layout.popup_metronome,
        }
    }
    pub(crate) fn popup_row_info(&self, kind: popups::Kind, id: &str) -> (&'static str, String) {
        if kind == popups::Kind::Display {
            if id == "detailMode" {
                return (
                    if self.settings_nav.settings_detail.0 {
                        "Paramètres simples"
                    } else {
                        "Paramètres avancés"
                    },
                    String::new(),
                );
            }
            if id == "cinemaBackground"
                && let Some(player) = self.cinema_media.borrow().as_ref()
            {
                return ("Fond / caméra", player.description());
            }
            if let Some(row) = self.cinema_preferences.row(id) {
                return row;
            }
        }
        let check = |on: bool| if on { "Activé" } else { "Désactivé" }.to_owned();
        if kind == popups::Kind::Labels
            && let Some((i, &(_, name))) = play_title_bar::CAPTION_OPTIONS
                .iter()
                .enumerate()
                .find(|(_, (key, _))| *key == id)
        {
            return (name, check(self.caption_aids.0[i]));
        }
        match (kind, id) {
            (popups::Kind::Display, "falling") => (
                "Notes descendantes",
                if self.falling_notes {
                    "Activées"
                } else {
                    "Masquées"
                }
                .into(),
            ),
            (popups::Kind::Display, "sheet") => (
                "Partition musicale",
                if self.show_staff {
                    "Visible"
                } else {
                    "Masquée"
                }
                .into(),
            ),
            (popups::Kind::Display, "sheetSize") => (
                "Taille de la portée",
                format!("{} pt", self.staff_size_points),
            ),
            (popups::Kind::Labels, "fallingLabels") => (
                "Noms sur les notes",
                if self.falling_labels {
                    "Activés"
                } else {
                    "Désactivés"
                }
                .into(),
            ),
            (popups::Kind::Labels, "labelType") => (
                "Étiquettes du clavier",
                ["Aucune", "Do uniquement", "Toutes"][self.keyboard_label_mode as usize].into(),
            ),
            (popups::Kind::Labels, "labelMode") => (
                "Notation",
                if self.keyboard_label_numeric {
                    "Numéros MIDI"
                } else {
                    "Noms des notes"
                }
                .into(),
            ),
            (popups::Kind::Labels, "labelUpcomingOnly") => (
                "Notes à jouer seulement",
                if self.labels_expected_only {
                    "Oui"
                } else {
                    "Non"
                }
                .into(),
            ),
            (popups::Kind::Labels, "zoom") => (
                "Taille des étiquettes",
                format!("{} px", self.keyboard_label_size as i32),
            ),
            (popups::Kind::Zoom, "zoomMode") => ("Cadrage clavier", self.zoom.mode.label().into()),
            (popups::Kind::Zoom, "zoomOut") => ("−", String::new()),
            (popups::Kind::Zoom, "zoomIn") => ("+", String::new()),
            (popups::Kind::Zoom, "octaveLeft") => ("←", String::new()),
            (popups::Kind::Zoom, "octaveRight") => ("→", String::new()),
            (popups::Kind::Bookmarks, "bookmarkUserBookmarks") => (
                "Mes favoris",
                if self.show_user_bookmarks {
                    "Visible"
                } else {
                    "Masqué"
                }
                .into(),
            ),
            (popups::Kind::Bookmarks, "bookmarkMidiMarkers") => (
                "Marqueurs MIDI",
                if self.show_midi_markers {
                    "Visible"
                } else {
                    "Masqué"
                }
                .into(),
            ),
            (popups::Kind::Bookmarks, "bookmarkKeySignatures") => (
                "Tonalités",
                if self.show_key_signatures {
                    "Visible"
                } else {
                    "Masqué"
                }
                .into(),
            ),
            (popups::Kind::Bookmarks, "bookmarkMetadataBookmarks") => (
                "Favoris importés",
                if self.show_metadata_bookmarks {
                    "Visible"
                } else {
                    "Masqué"
                }
                .into(),
            ),
            (popups::Kind::Bookmarks, "clearAll") => ("Effacer tous les signets", String::new()),
            // French captions from language_fr.xml (metVolume, metAlways,
            // met2x, metFirst, choiceOff).
            (popups::Kind::Metronome, "metEnabled") => {
                ("Métronome", check(self.metronome.enabled()))
            }
            (popups::Kind::Metronome, "velocity") => (
                "Volume du métronome",
                self.metronome
                    .percent()
                    .map_or_else(|| "0%".to_owned(), |p| format!("{p}%")),
            ),
            (popups::Kind::Metronome, "metAlways") => {
                ("Pendant le morceau", check(self.metronome.always_running))
            }
            (popups::Kind::Metronome, "met2x") => {
                ("2 x : Double vitesse", check(self.metronome.double_speed))
            }
            (popups::Kind::Metronome, "metFirst") => (
                "Accentuer le premier battement",
                check(self.metronome.emphasize_first),
            ),
            _ => ("Option", String::new()),
        }
    }
    pub(crate) fn popup_action(&mut self, kind: popups::Kind, id: &str) {
        if kind == popups::Kind::Display {
            let previous = self.cinema_preferences;
            if self.cinema_preferences.change(id) {
                match self.cinema_preferences.save(previous) {
                    Ok(saved) => {
                        self.cinema_preferences = saved;
                        self.cinema.get_mut().reset();
                        notify_shared_preferences();
                    }
                    Err(e) => {
                        self.cinema_preferences = previous;
                        self.message = format!("Vulkan : {e}");
                    }
                }
                if self.cinema_preferences.mode == cinema::preferences::Mode::Classic {
                    self.cinema.get_mut().stop();
                    self.cinema_media.get_mut().take();
                }
                self.pointer_moved();
                return;
            }
        }
        if kind == popups::Kind::Labels
            && let Some(i) = play_title_bar::CAPTION_OPTIONS
                .iter()
                .position(|(key, _)| *key == id)
        {
            let previous = self.caption_aids;
            self.caption_aids.0[i] = !previous.0[i];
            if let Err(error) = self
                .caption_aids
                .save_changes(&play_title_bar::CaptionAids::path(), previous)
            {
                self.caption_aids = previous;
                self.message = format!("Aides de lecture : {error}");
            } else {
                notify_shared_preferences();
            }
            return;
        }
        match (kind, id) {
            (popups::Kind::Display, "falling") => self.falling_notes = !self.falling_notes,
            (popups::Kind::Display, "sheet") => {
                self.toggle_score_staff();
            }
            (popups::Kind::Labels, "fallingLabels") => {
                self.falling_labels = !self.falling_labels;
            }
            (popups::Kind::Labels, "labelType") => {
                self.keyboard_label_mode = (self.keyboard_label_mode + 1) % 3;
            }
            (popups::Kind::Labels, "labelMode") => {
                self.keyboard_label_numeric = !self.keyboard_label_numeric;
            }
            (popups::Kind::Labels, "labelUpcomingOnly") => {
                self.labels_expected_only = !self.labels_expected_only;
            }
            (popups::Kind::Labels, "zoom") => {
                self.keyboard_label_size = if self.keyboard_label_size >= 20. {
                    12.
                } else {
                    self.keyboard_label_size + 4.
                };
            }
            (popups::Kind::Zoom, "zoomMode") => {
                let previous = self.zoom;
                self.zoom.cycle(self.song_range());
                self.save_zoom(previous);
            }
            (popups::Kind::Zoom, "zoomOut") => {
                let previous = self.zoom;
                let (low, high) = self.note_range();
                self.zoom = keyboard_zoom::Zoom {
                    mode: keyboard_zoom::Mode::Custom,
                    low,
                    high,
                };
                self.zoom.wider((low, high));
                self.save_zoom(previous);
            }
            (popups::Kind::Zoom, "zoomIn") => {
                let previous = self.zoom;
                let (low, high) = self.note_range();
                self.zoom = keyboard_zoom::Zoom {
                    mode: keyboard_zoom::Mode::Custom,
                    low,
                    high,
                };
                self.zoom.narrower((low, high));
                self.save_zoom(previous);
            }
            (popups::Kind::Zoom, "octaveLeft") => {
                let previous = self.zoom;
                let (low, high) = self.note_range();
                self.zoom = keyboard_zoom::Zoom {
                    mode: keyboard_zoom::Mode::Custom,
                    low,
                    high,
                };
                self.zoom.shift_octave((low, high), -1);
                self.save_zoom(previous);
            }
            (popups::Kind::Zoom, "octaveRight") => {
                let previous = self.zoom;
                let (low, high) = self.note_range();
                self.zoom = keyboard_zoom::Zoom {
                    mode: keyboard_zoom::Mode::Custom,
                    low,
                    high,
                };
                self.zoom.shift_octave((low, high), 1);
                self.save_zoom(previous);
            }
            (popups::Kind::Bookmarks, "bookmarkUserBookmarks") => {
                self.show_user_bookmarks = !self.show_user_bookmarks;
            }
            (popups::Kind::Bookmarks, "bookmarkMidiMarkers") => {
                self.show_midi_markers = !self.show_midi_markers;
            }
            (popups::Kind::Bookmarks, "bookmarkKeySignatures") => {
                self.show_key_signatures = !self.show_key_signatures;
            }
            (popups::Kind::Bookmarks, "bookmarkMetadataBookmarks") => {
                self.show_metadata_bookmarks = !self.show_metadata_bookmarks;
            }
            (popups::Kind::Metronome, "metEnabled") => self.toggle_metronome(),
            (popups::Kind::Metronome, "metAlways") => {
                let mut settings = self.metronome;
                settings.always_running = !settings.always_running;
                self.set_metronome(settings);
            }
            (popups::Kind::Metronome, "met2x") => {
                let mut settings = self.metronome;
                settings.double_speed = !settings.double_speed;
                self.set_metronome(settings);
            }
            (popups::Kind::Metronome, "metFirst") => {
                let mut settings = self.metronome;
                settings.emphasize_first = !settings.emphasize_first;
                self.set_metronome(settings);
            }
            (popups::Kind::Bookmarks, "clearAll") => {
                if let Some(marks) = &mut self.bookmarks {
                    self.message = match marks.clear() {
                        Ok(()) => "Tous les signets du morceau sont effacés".into(),
                        Err(err) => format!("Erreur de sauvegarde des signets : {err}"),
                    };
                }
            }
            _ => {}
        }
    }
    pub(crate) fn paint_popup(&self, ctx: &Context) {
        let Some((kind, anchor)) = self.popup else {
            return;
        };
        let spec = self.popup_layout(kind);
        let panel = spec.bounds_in(anchor, self.visual_layout.stage_width);
        let _ = ctx.save();
        ctx.move_to(anchor.x + anchor.w / 2. - 10., panel.y + 1.);
        ctx.line_to(anchor.x + anchor.w / 2., panel.y - 8.);
        ctx.line_to(anchor.x + anchor.w / 2. + 10., panel.y + 1.);
        ctx.close_path();
        let color = self.visual_layout.theme.get("buttonFace");
        ctx.set_source_rgba(color.r, color.g, color.b, color.a);
        let _ = ctx.fill();
        self.styled_window(
            ctx,
            "softEdgeWindow",
            panel.x,
            panel.y,
            panel.w,
            panel.h,
            self.visual_layout.theme.get("buttonFace"),
        );
        rounded(
            ctx,
            panel.x + 9.,
            panel.y + 9.,
            panel.w - 18.,
            panel.h - 18.,
            4.,
            self.visual_layout.theme.get("menuBackgroundAccent"),
        );
        if kind == popups::Kind::Display && self.settings_nav.settings_detail.0 {
            let _ = ctx.save();
            ctx.rectangle(panel.x + 18., panel.y + 3., panel.w - 36., 22.);
            ctx.clip();
            self.button(
                ctx,
                panel.x + 18.,
                panel.y + 3.,
                panel.w - 36.,
                22.,
                "Paramètres simples",
                false,
            );
            let _ = ctx.restore();
        }
        for (i, row) in spec.rows.iter().enumerate() {
            let Some(rect) = spec.row_bounds(panel, i) else {
                continue;
            };
            self.styled_window(
                ctx,
                "settingsWindow",
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                self.visual_layout.theme.get("menuBackground"),
            );
            let (caption, mut value) = self.popup_row_info(spec.kind, &row.id);
            if matches!(row.id.as_str(), "zoomIn" | "zoomOut") {
                super::paint_adjustment_symbol(
                    ctx,
                    rect.x + rect.w / 2.,
                    rect.y + rect.h / 2.,
                    12.,
                    row.id == "zoomIn",
                    self.visual_layout.theme.get("textAgainstBackground"),
                );
                continue;
            }
            let short = matches!(
                row.id.as_str(),
                "zoomIn" | "zoomOut" | "octaveLeft" | "octaveRight"
            );
            label(
                ctx,
                &settings_ui::ellipsize(
                    ctx,
                    self.visual_layout.theme.text(caption),
                    16.,
                    if short {
                        rect.w - 8.
                    } else if value.is_empty() {
                        rect.w - 24.
                    } else {
                        rect.w * 0.54 - 15.
                    },
                    false,
                    false,
                ),
                rect.x + if short { rect.w / 2. } else { 12. },
                rect.y + rect.h / 2.,
                if short { 15. } else { 16. },
                self.visual_layout.theme.get("textAgainstBackground"),
                short,
                false,
            );
            let sheet_slider = spec.kind == popups::Kind::Display && row.id == "sheetSize";
            let slider =
                sheet_slider || (spec.kind == popups::Kind::Metronome && row.id == "velocity");
            if slider {
                // Colors from the original volumeSlider: foregroundColor
                // buttonFace over backgroundColor textAgainstBackgroundFaded.
                let track = Self::metronome_slider_track(rect);
                let fraction = if sheet_slider {
                    value = format!("{} pt", self.staff_size_points);
                    f64::from(self.staff_size_points - 16) / 48.
                } else {
                    (self.metronome.slider() / 200.).clamp(0., 1.)
                };
                let bar_y = track.y + track.h / 2. - 4.;
                rounded(
                    ctx,
                    track.x,
                    bar_y,
                    track.w,
                    8.,
                    4.,
                    self.visual_layout.theme.get("textAgainstBackgroundFaded"),
                );
                if fraction > 0. {
                    rounded(
                        ctx,
                        track.x,
                        bar_y,
                        track.w * fraction,
                        8.,
                        4.,
                        self.visual_layout.theme.get("buttonFace"),
                    );
                }
                rounded(
                    ctx,
                    track.x + track.w * fraction - 6.,
                    track.y + 8.,
                    12.,
                    track.h - 16.,
                    3.,
                    self.visual_layout.theme.get("buttonFace"),
                );
            }
            if !value.is_empty() {
                label(
                    ctx,
                    &settings_ui::ellipsize(
                        ctx,
                        self.visual_layout.theme.text(&value),
                        16.,
                        if slider { 62. } else { rect.w * 0.40 - 10. },
                        false,
                        false,
                    ),
                    rect.x + rect.w - if slider { 35. } else { 85. },
                    rect.y + rect.h / 2.,
                    16.,
                    self.visual_layout.theme.get("textAgainstBackground"),
                    true,
                    false,
                );
            }
        }
        let _ = ctx.restore();
    }
}

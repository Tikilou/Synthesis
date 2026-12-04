// SPDX-License-Identifier: AGPL-3.0-only
use crate::{Color, Screen, State, label, rect};
use gtk4::cairo::Context;
use std::path::PathBuf;

impl State {
    pub(crate) fn draw_recycle_dialog(&self, ctx: &Context) {
        self.library(ctx);
        rect(
            ctx,
            0.,
            0.,
            self.visual_layout.stage_width,
            self.visual_layout.stage_height,
            Color::rgba(0., 0., 0., 0.68),
        );
        let x = (self.visual_layout.stage_width - 800.) / 2.;
        let y = (self.visual_layout.stage_height - 340.) / 2.;
        self.styled_window(
            ctx,
            "softEdgeWindow",
            x,
            y,
            800.,
            340.,
            self.visual_layout.theme.get("menuBackground"),
        );
        label(
            ctx,
            self.visual_layout
                .theme
                .text("Déplacer ce morceau dans la corbeille ?"),
            x + 400.,
            y + 30.,
            23.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        if let Some(path) = &self.library_data.recycle_candidate {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let mut size = 16.;
            let mut lines = crate::settings_ui::wrap_text(ctx, &name, size, 752., false);
            while lines.len() > 7 && size > 12. {
                size -= 1.;
                lines = crate::settings_ui::wrap_text(ctx, &name, size, 752., false);
            }
            for (i, line) in lines.iter().take(7).enumerate() {
                label(
                    ctx,
                    line,
                    x + 400.,
                    y + 59. + i as f64 * 19.,
                    size,
                    self.visual_layout.theme.get("textAgainstBackground"),
                    true,
                    false,
                );
            }
            if let Some(parent) = path.parent() {
                label(
                    ctx,
                    &crate::settings_ui::ellipsize(
                        ctx,
                        &parent.to_string_lossy(),
                        12.,
                        752.,
                        false,
                        true,
                    ),
                    x + 400.,
                    y + 197.,
                    12.,
                    self.visual_layout.theme.get("textAgainstBackgroundFaded"),
                    true,
                    false,
                );
            }
        }
        let help = self
            .visual_layout
            .theme
            .text("Le fichier sera déplacé dans la corbeille du système.");
        label(
            ctx,
            &crate::settings_ui::ellipsize(ctx, help, 15., 752., false, false),
            x + 400.,
            y + 213.,
            15.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        self.button(ctx, x + 215., y + 225., 175., 48., "Annuler", false);
        self.button(ctx, x + 416., y + 225., 175., 48., "Corbeille", false);
    }
    pub(crate) fn recycle_click(&mut self, x: f64, y: f64) -> crate::Action {
        let cx = (self.visual_layout.stage_width - 800.) / 2.;
        let cy = (self.visual_layout.stage_height - 340.) / 2.;
        if (cy + 225. ..cy + 273.).contains(&y) {
            if (cx + 215. ..cx + 390.).contains(&x) {
                self.library_data.recycle_candidate = None;
                self.screen = Screen::Library;
            } else if (cx + 416. ..cx + 591.).contains(&x) {
                if let Some(path) = self.library_data.recycle_candidate.take() {
                    // Only a path drawn from the currently indexed library
                    // can reach the Gio trash operation.
                    if self.library_data.songs.contains(&path) {
                        return crate::Action::TrashSong(path);
                    }
                }
                self.screen = Screen::Library;
            }
        }
        crate::Action::None
    }
    pub(crate) fn recycle_finished(&mut self, result: Result<PathBuf, String>) {
        match result {
            Ok(path) => {
                self.message = format!(
                    "Morceau placé dans la corbeille : {}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                );
                self.library_data.recycle_candidate = None;
                self.screen = Screen::Library;
                self.schedule_library_scan();
            }
            Err(message) => {
                self.message = format!("Corbeille indisponible : {message}");
                self.library_data.recycle_candidate = None;
                self.screen = Screen::Library;
            }
        }
    }
}

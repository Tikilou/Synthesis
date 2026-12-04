// SPDX-License-Identifier: AGPL-3.0-only
//! Home screen rendering and version presentation.

use super::State;
use super::WHITE;
use super::label;
use super::rect;
use super::rounded;
use crate::history;
use crate::i18n;
use crate::settings_ui;
use gtk4::cairo::Context;

pub(crate) fn home_version_label() -> String {
    format!("Synthesis {}", env!("CARGO_PKG_VERSION"))
}

impl State {
    pub(crate) fn home(&self, ctx: &Context) {
        self.backdrop(ctx);
        let spec = &self.visual_layout.title_layout;
        rect(
            ctx,
            0.,
            0.,
            self.visual_layout.stage_width,
            spec.header_h,
            self.visual_layout.theme.get("header"),
        );
        rect(
            ctx,
            spec.footer.x,
            spec.footer.y,
            spec.footer.w,
            spec.footer.h,
            self.visual_layout.theme.get("header"),
        );
        label(
            ctx,
            i18n::PRODUCT,
            spec.logo_x + 3.,
            spec.logo_y + 26.,
            38.,
            WHITE,
            false,
            true,
        );
        label(
            ctx,
            &settings_ui::ellipsize(ctx, self.profile(), 24., spec.profile.w - 16., false, true),
            spec.profile.x + spec.profile.w / 2.,
            spec.profile.y + spec.profile.h / 2.,
            24.,
            self.visual_layout.theme.get(if self.profile_hover {
                "headerText"
            } else {
                "footerText"
            }),
            true,
            false,
        );
        let actions = [
            ("playSong", "Jouer un morceau"),
            ("freePlay", "Session libre"),
            ("", ""),
            ("settings", "Paramètres"),
            ("exit", "Quitter"),
        ];
        for (index, (id, fallback)) in actions.iter().enumerate() {
            if index == 2 {
                continue;
            } // No commercial licence screen in the free clone.
            let bounds = spec.buttons[index];
            let key = if self.title_hover == Some(index) {
                &spec.button_hovers[index]
            } else {
                &spec.button_colors[index]
            };
            let color = self.visual_layout.theme.get(key);
            // titleButton inherits the generic native button, not sunkenButton;
            // render its filled shape rather than borrowing the settings texture.
            rounded(ctx, bounds.x, bounds.y, bounds.w, bounds.h, 5., color);
            label(
                ctx,
                if *id == "exit" && self.visual_layout.theme.catalog.locale.is_french() {
                    "Quitter"
                } else {
                    self.visual_layout.theme.tr(id, fallback)
                },
                bounds.x + bounds.w / 2.,
                bounds.y + bounds.h / 2.,
                spec.button_font,
                self.visual_layout.theme.get("buttonText"),
                true,
                false,
            );
        }
        let _ = ctx.save();
        ctx.translate(spec.sidebar_x - 400., spec.sidebar_y - 94.);
        label(
            ctx,
            self.visual_layout.theme.tr("whatsNew", "Nouveautés"),
            410.,
            117.,
            21.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        self.styled_window(
            ctx,
            "settingsWindow",
            405.,
            140.,
            605.,
            130.,
            self.visual_layout.theme.get("menuBackground"),
        );
        label(
            ctx,
            self.visual_layout
                .theme
                .text("Synthesis - lecteur et apprentissage du piano"),
            420.,
            177.,
            16.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        label(
            ctx,
            self.visual_layout
                .theme
                .text("Interface native Rust + GTK4"),
            420.,
            207.,
            16.,
            self.visual_layout.theme.get("settingsDetail"),
            false,
            false,
        );
        label(
            ctx,
            self.visual_layout
                .theme
                .tr("recentlyPlayed", "Récemment joué"),
            410.,
            310.,
            21.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        self.styled_window(
            ctx,
            "settingsWindow",
            405.,
            332.,
            605.,
            120.,
            self.visual_layout.theme.get("menuBackground"),
        );
        let recent = self.profile_data.history.recent(self.profile());
        let recent_title =
            recent.map(|entry| history::short_song(std::path::Path::new(&entry.song)));
        label(
            ctx,
            &settings_ui::ellipsize(
                ctx,
                recent_title
                    .as_deref()
                    .unwrap_or(self.visual_layout.theme.text("Aucun exercice enregistré")),
                18.,
                575.,
                false,
                true,
            ),
            421.,
            368.,
            18.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        if let Some(result) = recent {
            label(
                ctx,
                &format!(
                    "{} - {} % de justesse, {}/{} étapes{}",
                    if result.completed {
                        "Terminé"
                    } else {
                        "Interrompu"
                    },
                    (result.accuracy() * 100.).round() as u32,
                    result.steps_done,
                    result.steps_total,
                    if result.errors > 0 { " (erreurs)" } else { "" }
                ),
                421.,
                408.,
                16.,
                self.visual_layout.theme.get("settingsDetail"),
                false,
                false,
            );
        }
        label(
            ctx,
            &format!(
                "{} | Ctrl+F4 : {}",
                self.visual_layout
                    .theme
                    .tr("songCount", "%1% morceaux")
                    .replace("%1%", &self.library_data.songs.len().to_string()),
                self.visual_layout.theme.text("Profil suivant")
            ),
            421.,
            435.,
            13.,
            self.visual_layout.theme.get("settingsDetail"),
            false,
            false,
        );
        let _ = ctx.restore();
        label(
            ctx,
            &home_version_label(),
            658.,
            spec.footer.y + 21.,
            13.,
            self.visual_layout.theme.get("footerText"),
            false,
            false,
        );
        let status: String = format!(
            "MIDI ALSA : {} entrée(s) | {}",
            self.midi_input_state.midi_devices, self.message
        )
        .chars()
        .take(77)
        .collect();
        label(
            ctx,
            &status,
            14.,
            spec.footer.y + 23.,
            12.,
            self.visual_layout.theme.get("footerText"),
            false,
            false,
        );
    }
}

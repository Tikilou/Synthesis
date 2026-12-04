// SPDX-License-Identifier: AGPL-3.0-only
use crate::{Color, Screen, State, WHITE, label, rect};
use gtk4::cairo::Context;

fn profile_at_row(page: usize, y: f64, profile_count: usize) -> Option<usize> {
    if !(139. ..703.).contains(&y) {
        return None;
    }
    let row = ((y - 139.) / 47.).floor() as usize;
    if row >= 12 {
        return None;
    }
    let index = page.saturating_mul(12).saturating_add(row);
    (index < profile_count).then_some(index)
}

impl State {
    pub(crate) fn draw_profile_manager(&self, ctx: &Context) {
        self.header(ctx, "Profils de joueurs");
        self.button(ctx, 23., 73., 192., 44., "Ajouter un profil", true);
        self.button(ctx, 229., 73., 195., 44., "Supprimer le profil", false);
        self.button(ctx, 436., 73., 180., 44., "Activer", true);
        if self.profile_data.profile_store.names().len() > 12 {
            self.button(ctx, 679., 73., 54., 44., "<", false);
            self.button(ctx, 860., 73., 54., 44., ">", false);
            label(
                ctx,
                &format!(
                    "Page {} / {}",
                    self.profile_data.profile_page + 1,
                    self.profile_data.profile_store.names().len().div_ceil(12)
                ),
                797.,
                98.,
                15.,
                WHITE,
                true,
                false,
            );
        }
        for (i, name) in self
            .profile_data
            .profile_store
            .names()
            .iter()
            .enumerate()
            .skip(self.profile_data.profile_page * 12)
            .take(12)
        {
            let y = 139. + (i - self.profile_data.profile_page * 12) as f64 * 47.;
            self.styled_window(
                ctx,
                "settingsWindow",
                23.,
                y,
                self.visual_layout.stage_width - 46.,
                42.,
                self.visual_layout
                    .theme
                    .get(if i == self.profile_data.profile_selected {
                        "buttonAccept"
                    } else {
                        "buttonFace"
                    }),
            );
            label(
                ctx,
                &format!(
                    "{}{}",
                    if self.profile_data.profile_idx == i {
                        "● "
                    } else {
                        "  "
                    },
                    name
                ),
                41.,
                y + 26.,
                19.,
                WHITE,
                false,
                false,
            );
        }
        label(
            ctx,
            self.visual_layout
                .theme
                .text("Sélectionnez un profil, puis Activer. Les anciens scores sont conservés."),
            30.,
            self.visual_layout.stage_height - 65.,
            17.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        if !self.message.is_empty() {
            label(
                ctx,
                &crate::settings_ui::ellipsize(
                    ctx,
                    &self.message,
                    14.,
                    self.visual_layout.stage_width - 60.,
                    false,
                    true,
                ),
                30.,
                self.visual_layout.stage_height - 30.,
                14.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
    }
    pub(crate) fn draw_profile_delete(&self, ctx: &Context) {
        self.draw_profile_manager(ctx);
        rect(
            ctx,
            0.,
            0.,
            self.visual_layout.stage_width,
            self.visual_layout.stage_height,
            Color::rgba(0., 0., 0., 0.6),
        );
        let y = self.visual_layout.stage_height / 2. - 110.;
        self.styled_window(
            ctx,
            "softEdgeWindow",
            (self.visual_layout.stage_width - 684.) / 2.,
            y,
            684.,
            222.,
            self.visual_layout.theme.get("menuBackground"),
        );
        let name = self
            .profile_data
            .profile_store
            .names()
            .get(self.profile_data.profile_selected)
            .map_or("?", String::as_str);
        label(
            ctx,
            self.visual_layout.theme.text("Supprimer le profil"),
            self.visual_layout.stage_width / 2.,
            y + 26.,
            21.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        let lines = crate::settings_ui::wrap_text(ctx, name, 19., 636., false);
        for (i, line) in lines.iter().take(2).enumerate() {
            label(
                ctx,
                line,
                self.visual_layout.stage_width / 2.,
                y + 54. + i as f64 * 21.,
                19.,
                self.visual_layout.theme.get("textAgainstBackground"),
                true,
                false,
            );
        }
        let help = self.visual_layout.theme.tr(
            "deleteUserHelp",
            "Les fichiers de scores ne seront pas effacés.",
        );
        let lines = crate::settings_ui::wrap_text(ctx, help, 15., 636., false);
        for (i, line) in lines.iter().take(2).enumerate() {
            label(
                ctx,
                line,
                self.visual_layout.stage_width / 2.,
                y + 101. + i as f64 * 17.,
                15.,
                self.visual_layout.theme.get("textAgainstBackground"),
                true,
                false,
            );
        }
        self.button(
            ctx,
            self.visual_layout.stage_width / 2. - 227.,
            y + 140.,
            170.,
            48.,
            "Annuler",
            false,
        );
        self.button(
            ctx,
            self.visual_layout.stage_width / 2. + 51.,
            y + 140.,
            170.,
            48.,
            "Confirmer",
            false,
        );
    }
    pub(crate) fn profile_manager_click(&mut self, x: f64, y: f64) -> crate::Action {
        if y < 44. && x < 126. {
            self.screen = self.profile_data.profile_return;
            return crate::Action::None;
        }
        if (73. ..117.).contains(&y) {
            if (23. ..215.).contains(&x) {
                return crate::Action::AddProfile;
            }
            if (229. ..424.).contains(&x) {
                if self.profile_data.profile_store.names().len() <= 1 {
                    self.message = "Le dernier profil ne peut pas être supprimé".into();
                } else if self.profile_data.profile_selected == self.profile_data.profile_idx {
                    self.message =
                        "Sélectionnez un autre profil actif avant de supprimer celui-ci".into();
                } else {
                    self.screen = Screen::ProfileDeleteConfirm;
                }
                return crate::Action::None;
            }
            if (679. ..733.).contains(&x) {
                self.profile_data.profile_page = self.profile_data.profile_page.saturating_sub(1);
                return crate::Action::None;
            }
            if (860. ..914.).contains(&x) {
                self.profile_data.profile_page = (self.profile_data.profile_page + 1).min(
                    self.profile_data
                        .profile_store
                        .names()
                        .len()
                        .saturating_sub(1)
                        / 12,
                );
                return crate::Action::None;
            }
            if (436. ..616.).contains(&x) {
                let index = self.profile_data.profile_selected;
                let target = self.profile_data.profile_store.names()[index].clone();
                self.finish_accompaniment();
                if self.practice_session.lesson.is_some() && !self.save_lesson_result() {
                    return crate::Action::None;
                }
                match self.profile_data.history.set_active_profile(&target) {
                    Ok(()) => {
                        self.practice_session.lesson = None;
                        self.profile_data.profile_idx = index;
                        crate::notify_shared_preferences();
                        self.inform("Profil actif", target);
                    }
                    Err(e) => self.message = format!("Profil non enregistré : {e}"),
                }
                return crate::Action::None;
            }
        }
        if x >= 23.
            && x < self.visual_layout.stage_width - 23.
            && (139. ..703.).contains(&y)
            && let Some(i) = profile_at_row(
                self.profile_data.profile_page,
                y,
                self.profile_data.profile_store.names().len(),
            )
        {
            self.profile_data.profile_selected = i;
        }
        crate::Action::None
    }
    pub(crate) fn profile_delete_click(&mut self, x: f64, y: f64) -> crate::Action {
        let top = self.visual_layout.stage_height / 2. - 110.;
        if (top + 140. ..top + 188.).contains(&y) {
            if (self.visual_layout.stage_width / 2. - 227.
                ..self.visual_layout.stage_width / 2. - 57.)
                .contains(&x)
            {
                self.screen = Screen::Profiles;
            } else if (self.visual_layout.stage_width / 2. + 51.
                ..self.visual_layout.stage_width / 2. + 221.)
                .contains(&x)
            {
                match self
                    .profile_data
                    .profile_store
                    .remove(self.profile_data.profile_selected)
                {
                    Ok(()) => {
                        if self.profile_data.profile_selected < self.profile_data.profile_idx {
                            self.profile_data.profile_idx -= 1;
                        }
                        self.profile_data.profile_selected = self.profile_data.profile_idx;
                        self.profile_data.profile_page = self.profile_data.profile_idx / 12;
                        crate::notify_shared_preferences();
                        self.message = "Profil retiré de la liste. Scores conservés.".into();
                    }
                    Err(e) => self.message = format!("Suppression refusée : {e}"),
                }
                self.screen = Screen::Profiles;
            }
        }
        crate::Action::None
    }
    pub(crate) fn profile_add(&mut self, name: &str) -> bool {
        self.finish_accompaniment();
        if self.practice_session.lesson.is_some() && !self.save_lesson_result() {
            return false;
        }
        match self.profile_data.profile_store.add(name) {
            Ok(index) => {
                crate::notify_shared_preferences();
                match self.profile_data.history.set_active_profile(name) {
                    Ok(()) => {
                        self.practice_session.lesson = None;
                        self.profile_data.profile_idx = index;
                        self.profile_data.profile_selected = index;
                        self.profile_data.profile_page = index / 12;
                        self.inform("Profil actif", name.to_owned());
                        true
                    }
                    Err(err) => {
                        self.message = format!("Profil créé, activation impossible : {err}");
                        true
                    }
                }
            }
            Err(e) => {
                self.message = format!("Profil non créé : {e}");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::profile_at_row;

    #[test]
    fn profile_rows_resolve_absolute_indices_on_later_pages() {
        assert_eq!(profile_at_row(0, 139., 13), Some(0));
        assert_eq!(profile_at_row(1, 139., 13), Some(12));
        assert_eq!(profile_at_row(1, 186., 14), Some(13));
        assert_eq!(profile_at_row(1, 186., 13), None);
        assert_eq!(profile_at_row(1, 703., 24), None);
    }
}

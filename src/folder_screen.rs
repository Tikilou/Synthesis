// SPDX-License-Identifier: AGPL-3.0-only
//! Watched-folder management. GTK FileDialog provides the native picker.
use crate::{Screen, State, WHITE, label};
use gtk4::cairo::Context;
use std::path::Path;

impl State {
    pub(crate) fn folder_visible_rows(&self) -> usize {
        ((self.visual_layout.stage_height - 95. - 165.) / 44.)
            .floor()
            .max(1.) as usize
    }
    pub(crate) fn folder_scroll_max(&self) -> usize {
        self.library_data
            .watched_folders
            .folders()
            .len()
            .saturating_sub(self.folder_visible_rows())
    }
    pub(crate) fn folder_row_visible(&self, index: usize) -> bool {
        let first = self
            .library_data
            .folder_scroll
            .min(self.folder_scroll_max());
        index >= first
            && index < first + self.folder_visible_rows()
            && index < self.library_data.watched_folders.folders().len()
    }
    pub(crate) fn folder_at(&self, x: f64, y: f64) -> Option<usize> {
        if !(18. ..self.visual_layout.stage_width - 20.).contains(&x)
            || !(165. ..165. + self.folder_visible_rows() as f64 * 44.).contains(&y)
        {
            return None;
        }
        let first = self
            .library_data
            .folder_scroll
            .min(self.folder_scroll_max());
        let index = first + ((y - 165.) / 44.).floor() as usize;
        (self.folder_row_visible(index) && y < 165. + (index - first) as f64 * 44. + 42.)
            .then_some(index)
    }
    pub(crate) fn scroll_folders(&mut self, dy: f64) {
        self.library_data.folder_scroll =
            (self.library_data.folder_scroll as isize + dy.clamp(-64., 64.).round() as isize)
                .clamp(0, self.folder_scroll_max() as isize) as usize;
        if self
            .library_data
            .folder_selected
            .is_some_and(|i| !self.folder_row_visible(i))
        {
            self.library_data.folder_selected = None;
        }
    }

    pub(crate) fn draw_folder_screen(&self, ctx: &Context) {
        self.header(ctx, "Dossiers musicaux surveillés");
        self.button(ctx, 18., 82., 175., 44., "Ajouter", true);
        self.button(ctx, 207., 82., 175., 44., "Retirer", false);
        self.button(ctx, 395., 82., 190., 44., "Actualiser", false);
        self.button(
            ctx,
            self.visual_layout.stage_width - 193.,
            82.,
            175.,
            44.,
            self.visual_layout.theme.tr("help", "Aide"),
            false,
        );
        let entries = self.library_data.watched_folders.folders();
        let first = self
            .library_data
            .folder_scroll
            .min(self.folder_scroll_max());
        for (i, path) in entries
            .iter()
            .enumerate()
            .skip(first)
            .take(self.folder_visible_rows())
        {
            let y = 165. + (i - first) as f64 * 44.;
            let selected = self.library_data.folder_selected == Some(i);
            self.styled_window(
                ctx,
                "settingsWindow",
                18.,
                y,
                self.visual_layout.stage_width - 38.,
                42.,
                self.visual_layout.theme.get(if selected {
                    "buttonAccept"
                } else {
                    "buttonFace"
                }),
            );
            let shown = path.to_string_lossy();
            let text = crate::settings_ui::ellipsize(
                ctx,
                &shown,
                16.,
                self.visual_layout.stage_width - 68.,
                false,
                true,
            );
            label(ctx, &text, 32., y + 23., 16., WHITE, false, false);
        }
        if self.folder_scroll_max() > 0 {
            self.button(
                ctx,
                self.visual_layout.stage_width - 235.,
                self.visual_layout.stage_height - 88.,
                42.,
                34.,
                "<",
                false,
            );
            self.button(
                ctx,
                self.visual_layout.stage_width - 62.,
                self.visual_layout.stage_height - 88.,
                42.,
                34.,
                ">",
                false,
            );
            label(
                ctx,
                &format!(
                    "{}–{} / {}",
                    first + 1,
                    (first + self.folder_visible_rows()).min(entries.len()),
                    entries.len()
                ),
                self.visual_layout.stage_width - 127.,
                self.visual_layout.stage_height - 70.,
                15.,
                self.visual_layout.theme.get("textAgainstBackground"),
                true,
                false,
            );
        }
        if entries.is_empty() {
            label(
                ctx,
                self.visual_layout.theme.text(
                    "Aucun dossier supplémentaire. La bibliothèque MIDI intégrée reste accessible.",
                ),
                32.,
                193.,
                16.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
        label(
            ctx,
            &format!(
                "{} / {} · {} / {}{}",
                self.visual_layout.theme.text("Dossiers"),
                entries.len(),
                self.visual_layout.theme.text("Morceaux"),
                self.library_data.songs.len(),
                self.library_data
                    .library_scan_limits
                    .status()
                    .map_or(String::new(), |status| format!(" - {status}"))
            ),
            24.,
            self.visual_layout.stage_height - 67.,
            17.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        if !self.message.is_empty() {
            let truncated = crate::settings_ui::ellipsize(
                ctx,
                &self.message,
                15.,
                self.visual_layout.stage_width - 48.,
                false,
                true,
            );
            label(
                ctx,
                &truncated,
                24.,
                self.visual_layout.stage_height - 28.,
                15.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
    }
    pub(crate) fn draw_folder_help_screen(&self, ctx: &Context) {
        // The original helpWindow is content-sized around a 682px text panel.
        // Keep the watched-folder screen visible behind this modal.
        let width = 700.;
        let height = 340.;
        let x = (self.visual_layout.stage_width - width) / 2.;
        let y = (self.visual_layout.stage_height - height) / 2.;
        self.styled_window(
            ctx,
            "helpWindow",
            x,
            y,
            width,
            height,
            self.visual_layout.theme.get("buttonFace"),
        );
        self.button(
            ctx,
            x + 9.,
            y + 5.,
            90.,
            36.,
            self.visual_layout.theme.tr("back", "Retour"),
            false,
        );
        let title = self.visual_layout.theme.tr("addFoldersT", "Dossiers MIDI");
        label(
            ctx,
            title,
            x + width / 2.,
            y + 27.,
            crate::fitted_size(ctx, title, 22., 500., true),
            self.visual_layout.theme.get("buttonText"),
            true,
            true,
        );
        self.styled_window(
            ctx,
            "softEdgeWindow",
            x + 9.,
            y + 49.,
            width - 18.,
            height - 58.,
            self.visual_layout.theme.get("menuBackground"),
        );
        let text_color = self.visual_layout.theme.get("textAgainstBackground");
        let first = self.visual_layout.theme.tr(
            "addFolders1",
            "Les fichiers musicaux sont recherchés dans les dossiers surveillés.",
        );
        let second = self.visual_layout.theme.tr(
            "addFolders2",
            "Ajoutez vos morceaux à un dossier surveillé pour les retrouver dans la bibliothèque.",
        );
        let mut size = 17.;
        let (mut a, mut b) = (Vec::new(), Vec::new());
        while size >= 12. {
            a = crate::settings_ui::wrap_text(ctx, first, size, width - 52., false);
            b = crate::settings_ui::wrap_text(ctx, second, size, width - 52., false);
            if (a.len() + b.len()) as f64 * (size + 5.) + 18. <= height - 80. {
                break;
            }
            size -= 1.;
        }
        let _ = ctx.save();
        ctx.rectangle(x + 20., y + 53., width - 40., height - 60.);
        ctx.clip();
        let mut at = y + 78.;
        for line in &a {
            label(ctx, line, x + 26., at, size, text_color, false, false);
            at += size + 5.;
        }
        at += 12.;
        for line in &b {
            label(ctx, line, x + 26., at, size, text_color, false, false);
            at += size + 5.;
        }
        let _ = ctx.restore();
    }
    pub(crate) fn folder_help_click(&mut self, x: f64, y: f64) -> crate::Action {
        let left = (self.visual_layout.stage_width - 700.) / 2.;
        let top = (self.visual_layout.stage_height - 340.) / 2.;
        if crate::hit(x, y, left + 9., top + 5., 90., 36.)
            || !crate::hit(x, y, left, top, 700., 340.)
        {
            self.screen = Screen::Folders;
        }
        crate::Action::None
    }
    pub(crate) fn folder_click(&mut self, x: f64, y: f64) -> crate::Action {
        if x < 128. && y < 44. {
            self.screen = Screen::Library;
            return crate::Action::None;
        }
        if (82. ..126.).contains(&y) {
            if (18. ..193.).contains(&x) {
                return crate::Action::ChooseFolder;
            }
            if (207. ..382.).contains(&x) {
                if let Some(index) = self
                    .library_data
                    .folder_selected
                    .filter(|i| self.folder_row_visible(*i))
                {
                    self.message = match self.library_data.watched_folders.remove(index) {
                        Ok(()) => {
                            self.library_data.folder_selected = None;
                            self.library_data.folder_scroll = self
                                .library_data
                                .folder_scroll
                                .min(self.folder_scroll_max());
                            self.schedule_library_scan();
                            self.inform(
                                "Dossiers",
                                "Dossier retiré de la surveillance, sans suppression de fichiers"
                                    .into(),
                            );
                            String::new()
                        }
                        Err(e) => format!("Suppression de la surveillance refusée : {e}"),
                    };
                }
                return crate::Action::None;
            }
            if (395. ..585.).contains(&x) {
                self.schedule_library_scan();
                self.inform(
                    "Dossiers",
                    "Actualisation de la bibliothèque demandée".into(),
                );
                return crate::Action::None;
            }
            if x >= self.visual_layout.stage_width - 193.
                && x < self.visual_layout.stage_width - 18.
            {
                self.screen = Screen::FolderHelp;
                return crate::Action::None;
            }
        }
        if self.folder_scroll_max() > 0
            && (self.visual_layout.stage_height - 88. ..self.visual_layout.stage_height - 54.)
                .contains(&y)
        {
            if (self.visual_layout.stage_width - 235. ..self.visual_layout.stage_width - 193.)
                .contains(&x)
            {
                self.scroll_folders(-(self.folder_visible_rows() as f64));
                return crate::Action::None;
            }
            if (self.visual_layout.stage_width - 62. ..self.visual_layout.stage_width - 20.)
                .contains(&x)
            {
                self.scroll_folders(self.folder_visible_rows() as f64);
                return crate::Action::None;
            }
        }
        self.library_data.folder_selected = self.folder_at(x, y);
        crate::Action::None
    }
    pub(crate) fn add_watch_folder(&mut self, path: &Path) {
        self.message = match self.library_data.watched_folders.add(path) {
            Ok(true) => {
                self.library_data.folder_selected =
                    Some(self.library_data.watched_folders.folders().len() - 1);
                self.library_data.folder_scroll = self.folder_scroll_max();
                self.schedule_library_scan();
                self.inform("Dossiers", path.display().to_string());
                String::new()
            }
            Ok(false) => {
                self.inform("Dossiers", "Ce dossier est déjà surveillé".into());
                String::new()
            }
            Err(e) => format!("Dossier non ajouté : {e}"),
        };
    }
    fn schedule_library_index(&mut self) {
        if let Some(job) = &self.library_data.library_index_job {
            if !job.matches(
                &self.library_data.songs,
                &self.library_data.library_sidecars,
            ) {
                job.cancel();
            }
            return;
        }
        self.library_data.library_index_job = crate::library_index::Job::start(
            self.library_data.songs.as_ref().clone(),
            self.library_data.library_sidecars.clone(),
            std::sync::Arc::clone(&self.library_data.library_index),
        )
        .map_err(|error| {
            eprintln!("Indexation bibliothèque : {error}");
        })
        .ok();
        self.library_data.library_index_failed = self.library_data.library_index_job.is_none();
    }
    fn poll_library_index(&mut self) -> bool {
        let Some(job) = &self.library_data.library_index_job else {
            return false;
        };
        let result = job.poll();
        if matches!(result, Err(std::sync::mpsc::TryRecvError::Empty)) {
            return false;
        }
        let current = job.matches(
            &self.library_data.songs,
            &self.library_data.library_sidecars,
        );
        self.library_data.library_index_job.take();
        if !current {
            self.schedule_library_index();
            return true;
        }
        match result {
            Ok(Some(snapshot)) => {
                self.library_data.library_index = snapshot;
                self.library_data.library_index_failed = false;
                if self.screen == Screen::Library {
                    self.library_data.offset = self
                        .library_data
                        .offset
                        .min(self.library_row_count().saturating_sub(1));
                }
            }
            _ => {
                self.library_data.library_index_failed = true;
            }
        }
        true
    }
    pub(crate) fn schedule_library_scan(&mut self) {
        if self.library_data.library_scan_rx.is_some() {
            self.library_data.library_scan_pending = true;
            return;
        }
        let mut watched = self.library_data.watched_folders.folders().to_vec();
        watched.push(crate::imported::library_dir());
        let root = crate::music_root();
        let (tx, rx) = std::sync::mpsc::channel();
        self.library_data.library_scan_rx = Some(rx);
        self.library_data.library_last_scan = std::time::Instant::now();
        let cache = std::mem::take(&mut self.library_data.library_scan_cache);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.library_data.library_scan_cancel = Some(std::sync::Arc::clone(&cancel));
        let spawned = std::thread::Builder::new()
            .name("osyn-library-scan".into())
            .spawn(move || {
                if let Some(found) =
                    crate::watched_folders::scan_cancelable(&root, &watched, cache, || {
                        cancel.load(std::sync::atomic::Ordering::Acquire)
                    })
                {
                    let _ = tx.send(found);
                }
            });
        if let Err(error) = spawned {
            self.library_data.library_scan_rx = None;
            self.library_data.library_scan_cancel = None;
            self.message = format!("Analyse de la bibliothèque impossible : {error}");
        }
    }
    pub(crate) fn poll_library_scan(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.library_data.library_scan_rx {
            match rx.try_recv() {
                Ok(found) => {
                    self.library_data.library_scan_cache = found.cache;
                    if !self.library_data.library_scan_pending {
                        self.library_data.library_scan_limits = found.limits;
                        if found.songs != *self.library_data.songs {
                            self.library_data.songs = std::sync::Arc::new(found.songs);
                            self.library_data.offset = self
                                .library_data
                                .offset
                                .min(self.library_data.songs.len().saturating_sub(1));
                        }
                        self.library_data.library_sidecars = found.sidecars;
                        self.schedule_library_index();
                        changed = true;
                    }
                    self.library_data.library_scan_rx = None;
                    self.library_data.library_scan_cancel = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.library_data.library_scan_rx = None;
                    self.library_data.library_scan_cancel = None;
                    self.library_data.library_index_failed = true;
                    changed = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.library_data.library_scan_rx.is_none() && self.library_data.library_scan_pending {
            self.library_data.library_scan_pending = false;
            self.schedule_library_scan();
        }
        let delay = if self.library_data.library_scan_limits.musicxml_pending > 0 {
            1
        } else {
            20
        };
        if self.library_data.library_scan_rx.is_none()
            && self.library_data.library_last_scan.elapsed()
                >= std::time::Duration::from_secs(delay)
        {
            self.schedule_library_scan();
        }
        changed | self.poll_library_index()
    }
}

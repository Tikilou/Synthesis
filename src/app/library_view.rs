// SPDX-License-Identifier: AGPL-3.0-only
//! Library navigation state and screen presentation.

use super::LibraryBreadcrumbTarget;
use super::LibraryEntry;
use super::LibraryView;
use super::LibraryViewKey;
use super::LibraryViewStatus;
use super::State;
use super::UI_H;
use super::fitted_size;
use super::label;
use super::rect;
use super::rounded;
use super::single_line_size;
use super::source;
use super::text_width;
use crate::layout;
use crate::library_feedback;
use crate::library_sort;
use gtk4::cairo;
use gtk4::cairo::Context;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;

impl State {
    pub(crate) fn library_view_key(&self) -> LibraryViewKey {
        self.library_data.view_key(&self.library_feedback_data)
    }
    pub(crate) fn library_view(&self) -> Rc<LibraryView> {
        self.library_data.view(&self.library_feedback_data)
    }
    /// Reconcile a selected song by identity, not its former list position.
    pub(crate) fn library_selected_row(&self, view: &LibraryView) -> Option<usize> {
        let feedback = &self.library_feedback_data;
        if let Some((path, _)) = &feedback.library_click {
            return view
                .songs
                .iter()
                .position(|song| song == path)
                .map(|i| i + view.groups.len());
        }
        feedback
            .library_nav
            .as_ref()
            .filter(|(key, index)| key.matches(&view.key) && *index < view.groups.len())
            .map(|(_, index)| *index)
    }
    pub(crate) fn poll_library_view(&mut self) -> bool {
        self.library_data.poll_view(&self.library_feedback_data)
    }
    #[cfg(test)]
    pub(crate) fn filtered_songs(&self) -> Vec<PathBuf> {
        self.library_view().songs.clone()
    }

    pub(crate) fn library_roots(&self) -> Vec<PathBuf> {
        self.library_data.roots()
    }
    pub(crate) fn library_row_count(&self) -> usize {
        self.library_view().len()
    }
    pub(crate) fn library_breadcrumb_parts(&self) -> Vec<(String, LibraryBreadcrumbTarget)> {
        if let Some(folder) = &self.library_data.retro_folder {
            return vec![
                ("‹ Retour".into(), LibraryBreadcrumbTarget::Root),
                (
                    folder
                        .source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    LibraryBreadcrumbTarget::Root,
                ),
            ];
        }
        let mut parts = vec![(
            "Bibliothèque de morceaux".to_owned(),
            LibraryBreadcrumbTarget::Root,
        )];
        if self.library_data.library_all_songs {
            parts.push((
                self.visual_layout
                    .theme
                    .tr("allGrouped", "All Songs (grouped by folder)")
                    .to_owned(),
                LibraryBreadcrumbTarget::AllSongs,
            ));
            if let Some(folder) = &self.library_data.library_folder
                && let Some(root) = self
                    .library_roots()
                    .into_iter()
                    .filter(|root| folder.starts_with(root))
                    .max_by_key(|root| root.components().count())
            {
                let root_name = root
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| root.display().to_string());
                parts.push((root_name, LibraryBreadcrumbTarget::Folder(root.clone())));
                let relative = folder.strip_prefix(&root).unwrap_or(Path::new(""));
                let mut prefix = root;
                for component in relative.components() {
                    prefix.push(component.as_os_str());
                    parts.push((
                        component.as_os_str().to_string_lossy().into_owned(),
                        LibraryBreadcrumbTarget::Folder(prefix.clone()),
                    ));
                }
            }
        } else {
            parts.extend(
                self.library_data
                    .library_group
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(index, name)| (name, LibraryBreadcrumbTarget::Metadata(index + 1))),
            );
        }
        parts
    }
    pub(crate) fn library_breadcrumb_target(&self, x: f64) -> Option<LibraryBreadcrumbTarget> {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).ok()?;
        let context = Context::new(&surface).ok()?;
        context.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        context.set_font_size(18.);
        let parts = self.library_breadcrumb_parts();
        let mut cursor = self.visual_layout.library_layout.breadcrumb.x + 17.;
        for (index, (part, target)) in parts.iter().enumerate() {
            let width = context.text_extents(part).ok()?.x_advance();
            if x >= cursor && x < cursor + width {
                return Some(target.clone());
            }
            cursor += width;
            if index + 1 < parts.len() {
                cursor += context.text_extents("  ›  ").ok()?.x_advance();
            }
        }
        None
    }
    pub(crate) fn library_display_title(&self, path: &Path) -> String {
        self.library_data.display_title(path)
    }
    pub(crate) fn library(&self, ctx: &Context) {
        let ui = &self.visual_layout.library_layout;
        self.header(
            ctx,
            self.visual_layout.theme.tr("playSong", "Jouer un morceau"),
        );
        rect(
            ctx,
            ui.rows.x,
            ui.rows.y,
            ui.rows.w,
            ui.rows.h,
            self.visual_layout.theme.get("menuBackground"),
        );
        self.styled_window(
            ctx,
            "settingsWindow",
            ui.breadcrumb.x,
            ui.breadcrumb.y,
            ui.breadcrumb.w,
            ui.breadcrumb.h,
            self.visual_layout.theme.get("menuBackground"),
        );
        let breadcrumb_parts = self.library_breadcrumb_parts();
        let mut crumb_x = ui.breadcrumb.x + 17.;
        for (index, (part, _target)) in breadcrumb_parts.iter().enumerate() {
            label(
                ctx,
                part,
                crumb_x,
                ui.breadcrumb.y + ui.breadcrumb.h / 2.,
                18.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
            let _ = ctx.save();
            ctx.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
            ctx.set_font_size(18.);
            crumb_x += ctx
                .text_extents(part)
                .map_or(0., |extents| extents.x_advance());
            if index + 1 < breadcrumb_parts.len() {
                label(
                    ctx,
                    "›",
                    crumb_x + 4.,
                    ui.breadcrumb.y + ui.breadcrumb.h / 2.,
                    16.,
                    self.visual_layout.theme.get("textAgainstBackgroundFaded"),
                    false,
                    false,
                );
                crumb_x += ctx
                    .text_extents("  ›  ")
                    .map_or(0., |extents| extents.x_advance());
            }
            let _ = ctx.restore();
        }
        self.styled_window(
            ctx,
            "settingsWindow",
            ui.search.x,
            ui.search.y,
            ui.search.w,
            ui.search.h,
            self.visual_layout.theme.get("menuBackground"),
        );
        label(
            ctx,
            if self.library_data.library_search.is_empty() {
                self.visual_layout
                    .theme
                    .tr("textboxHintSearch", "Rechercher...")
            } else {
                &self.library_data.library_search
            },
            ui.search.x + 12.,
            ui.search.y + ui.search.h / 2.,
            17.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        if !self.library_data.library_search.is_empty() {
            label(
                ctx,
                "×",
                ui.search.x + ui.search.w - 21.,
                ui.search.y + ui.search.h / 2.,
                22.,
                self.visual_layout.theme.get("textAgainstBackgroundFaded"),
                true,
                false,
            );
        }
        let view = self.library_view();
        let filtered = &view.songs;
        let _ = ctx.save();
        ctx.rectangle(ui.rows.x, ui.rows.y, ui.rows.w, ui.rows.h);
        ctx.clip();
        let all_songs_entry = view
            .groups
            .first()
            .filter(|entry| matches!(entry, LibraryEntry::AllSongs));
        let groups = &view.groups[usize::from(all_songs_entry.is_some())..];
        // All songs occupies the first row as a virtual library group.
        let base = usize::from(all_songs_entry.is_some());
        let start = self.library_data.offset;
        let end = start.saturating_add(ui.visible_rows());
        for (index, group) in groups
            .iter()
            .enumerate()
            .skip(start.saturating_sub(base))
            .take(end.saturating_sub(start.max(base)))
        {
            let global = base + index;
            let row = global - start;
            let y = ui.rows.y + row as f64 * ui.row_height;
            if row % 2 == 1 {
                rect(
                    ctx,
                    ui.rows.x,
                    y,
                    ui.rows.w,
                    ui.row_height,
                    self.visual_layout
                        .theme
                        .get("datagridRowBackgroundAlternating"),
                );
            }
            let name = match group {
                LibraryEntry::AllSongs => self
                    .visual_layout
                    .theme
                    .tr("allGrouped", "All Songs (grouped by folder)"),
                _ => group.label(),
            };
            label(
                ctx,
                &format!("▸ {name}"),
                ui.rows.x + 19.,
                y + ui.row_height / 2.,
                20.,
                self.visual_layout.theme.get("buttonAccept"),
                false,
                false,
            );
            rect(
                ctx,
                ui.rows.x,
                y + ui.row_height - 1.,
                ui.rows.w,
                1.,
                self.visual_layout.theme.get("separatorLine"),
            );
        }
        let first_song = base + groups.len();
        for (index, path) in filtered
            .iter()
            .enumerate()
            .skip(start.saturating_sub(first_song))
            .take(end.saturating_sub(start.max(first_song)))
        {
            let global = first_song + index;
            let row_index = global - start;
            let y = ui.rows.y + row_index as f64 * ui.row_height;
            if row_index % 2 == 1 {
                rect(
                    ctx,
                    ui.rows.x,
                    y,
                    ui.rows.w,
                    ui.row_height,
                    self.visual_layout
                        .theme
                        .get("datagridRowBackgroundAlternating"),
                );
            }
            if self
                .library_feedback_data
                .library_click
                .as_ref()
                .is_some_and(|(selected, _)| selected == path)
            {
                rect(
                    ctx,
                    ui.rows.x,
                    y,
                    ui.rows.w,
                    ui.row_height,
                    self.visual_layout
                        .theme
                        .get("datagridRowBackgroundSelected"),
                );
            }
            // Keep the extension visible even when the song title is long.
            let title = self.library_display_title(path);
            let suffix = if let Some(folder) = &self.library_data.retro_folder {
                folder.source.extension()
            } else {
                path.extension()
            }
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
            let available = (self.visual_layout.stage_width - 284. - (ui.rows.x + 19.)).max(16.);
            let mut display = title.clone();
            let container = self.library_data.retro_folder.is_none()
                && self.library_data.library_index.retro_info(path).is_some();
            if container {
                display = format!("▸ {display}");
            }
            if !suffix.is_empty()
                && !display
                    .to_ascii_lowercase()
                    .ends_with(&suffix.to_ascii_lowercase())
            {
                display.push_str(&suffix);
            }
            if text_width(ctx, &display, 20., false) > available {
                let base = display.strip_suffix(&suffix).unwrap_or(&display);
                let mut short = base.to_owned();
                while !short.is_empty()
                    && text_width(ctx, &format!("{short}…{suffix}"), 20., false) > available
                {
                    short.pop();
                }
                display = format!("{short}…{suffix}");
            }
            label(
                ctx,
                &display,
                ui.rows.x + 19.,
                y + ui.row_height / 2.,
                20.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
            let feedback = self
                .library_feedback_data
                .library_feedback
                .entry(&path.to_string_lossy());
            let row_slider_h = 40_f64.min(ui.row_height);
            let row_slider_y = y + (ui.row_height - row_slider_h) / 2.;
            self.paint_library_slider(
                ctx,
                "slider_DifficultyBackground",
                "slider_DifficultySelected",
                layout::Rect {
                    x: self.visual_layout.stage_width - 274.,
                    y: row_slider_y,
                    w: 70.,
                    h: row_slider_h,
                },
                f64::from(feedback.difficulty) / 100.,
            );
            self.paint_library_slider(
                ctx,
                "slider_RatingBackground",
                "slider_RatingSelected",
                layout::Rect {
                    x: self.visual_layout.stage_width - 166.,
                    y: row_slider_y,
                    w: 86.,
                    h: row_slider_h,
                },
                f64::from(feedback.rating) / 100.,
            );
            let play_count = self
                .library_feedback_data
                .library_stats
                .entry(&path.to_string_lossy())
                .play_count;
            if play_count > 0 {
                label(
                    ctx,
                    &format!("{play_count}×"),
                    self.visual_layout.stage_width - 83.,
                    y + ui.row_height / 2.,
                    13.,
                    self.visual_layout.theme.get("textAgainstBackgroundFaded"),
                    true,
                    false,
                );
            }
            if self.library_data.retro_folder.is_none() {
                self.styled_window(
                    ctx,
                    "sunkenButton",
                    self.visual_layout.stage_width - 58.,
                    y + 2.,
                    50.,
                    ui.row_height - 5.,
                    self.visual_layout.theme.get("buttonFace"),
                );
                label(
                    ctx,
                    "×",
                    self.visual_layout.stage_width - 33.,
                    y + ui.row_height / 2.,
                    22.,
                    self.visual_layout.theme.get("warnAgainstBackground"),
                    true,
                    false,
                );
            }
            rect(
                ctx,
                ui.rows.x,
                y + ui.row_height - 1.,
                ui.rows.w,
                1.,
                self.visual_layout.theme.get("separatorLine"),
            );
        }
        // Scrollbar length and position are proportional to the visible page and list offset.
        let total_rows = base + groups.len() + filtered.len();
        let visible_rows = (ui.rows.h / ui.row_height).max(1.);
        if total_rows as f64 > visible_rows {
            let track_x = ui.rows.x + ui.rows.w - 10.;
            rect(
                ctx,
                track_x,
                ui.rows.y,
                10.,
                ui.rows.h,
                self.visual_layout.theme.get("separatorLine"),
            );
            let thumb_h = (ui.rows.h * visible_rows / total_rows as f64).max(24.);
            let max_offset = (total_rows as f64 - visible_rows).max(1.);
            let thumb_y = ui.rows.y
                + (ui.rows.h - thumb_h)
                    * (self.library_data.offset as f64 / max_offset).clamp(0., 1.);
            rect(
                ctx,
                track_x + 1.,
                thumb_y,
                8.,
                thumb_h,
                self.visual_layout.theme.get("buttonFace"),
            );
        }
        if let Some(entry) = all_songs_entry
            && self.library_data.offset == 0
        {
            let local_row = 0;
            let y = ui.rows.y + local_row as f64 * ui.row_height;
            if local_row % 2 == 1 {
                rect(
                    ctx,
                    ui.rows.x,
                    y,
                    ui.rows.w,
                    ui.row_height,
                    self.visual_layout
                        .theme
                        .get("datagridRowBackgroundAlternating"),
                );
            }
            label(
                ctx,
                &format!(
                    "▸ {}",
                    self.visual_layout.theme.tr("allGrouped", entry.label())
                ),
                ui.rows.x + 19.,
                y + ui.row_height / 2.,
                20.,
                self.visual_layout.theme.get("buttonAccept"),
                false,
                false,
            );
            rect(
                ctx,
                ui.rows.x,
                y + ui.row_height - 1.,
                ui.rows.w,
                1.,
                self.visual_layout.theme.get("separatorLine"),
            );
        }
        if filtered.is_empty() && groups.is_empty() && all_songs_entry.is_none() {
            label(
                ctx,
                if view.status == LibraryViewStatus::Pending {
                    "Recherche en cours…"
                } else if view.status == LibraryViewStatus::Failed {
                    "Recherche interrompue : modifiez les critères"
                } else if self.library_data.library_scan_rx.is_some()
                    || self.library_data.library_index_job.is_some()
                {
                    "Indexation des métadonnées en cours…"
                } else if self.library_data.library_search.is_empty() {
                    "Aucun morceau dans la bibliothèque"
                } else {
                    "Aucun morceau pour cette recherche"
                },
                ui.rows.x + ui.rows.w / 2.,
                ui.rows.y + 192.,
                24.,
                self.visual_layout.theme.get("textAgainstBackgroundFaded"),
                true,
                false,
            );
        }
        if self.library_feedback_data.library_nav.is_some()
            && let Some(index) = self.library_selected_row(&view)
            && index >= start
            && index < end
            && index < view.len()
        {
            let y = ui.rows.y + (index - start) as f64 * ui.row_height;
            let color = self
                .visual_layout
                .theme
                .get("datagridRowBackgroundSelected");
            rect(ctx, ui.rows.x, y, ui.rows.w, 2., color);
            rect(ctx, ui.rows.x, y + ui.row_height - 2., ui.rows.w, 2., color);
            rect(ctx, ui.rows.x, y, 3., ui.row_height, color);
        }
        let _ = ctx.restore();
        self.paint_library_feedback_popup(ctx);
        // Conversion state must be visible in the library itself. Previously
        // a rejected extractor only changed an invisible status string.
        if self.library_data.retro_job.is_some()
            || self.library_data.retro_pending.is_some()
            || self.message.starts_with("Transcription")
            || self.message.starts_with("Double-cliquez")
        {
            let text = self.visual_layout.theme.text(&self.message);
            if !text.is_empty() {
                let w = (self.visual_layout.stage_width - 40.).min(820.);
                let x = (self.visual_layout.stage_width - w) / 2.;
                let y = ui.footer.y - 42.;
                rounded(
                    ctx,
                    x,
                    y,
                    w,
                    36.,
                    5.,
                    self.visual_layout.theme.get("menuBackgroundAccent"),
                );
                label(
                    ctx,
                    text,
                    x + w / 2.,
                    y + 18.,
                    single_line_size(ctx, text, 15., w - 20., false),
                    self.visual_layout.theme.get("textAgainstBackground"),
                    true,
                    false,
                );
            }
        }
        rect(
            ctx,
            ui.footer.x,
            ui.footer.y,
            ui.footer.w,
            ui.footer.h,
            self.visual_layout.theme.get("menuBackgroundAccent"),
        );
        rounded(
            ctx,
            ui.import.x,
            ui.import.y,
            ui.import.w,
            ui.import.h,
            4.,
            self.visual_layout.theme.get("buttonFace"),
        );
        label(
            ctx,
            "Importer un morceau",
            ui.import.x + ui.import.w / 2.,
            ui.import.y + ui.import.h / 2.,
            14.,
            self.visual_layout.theme.get("buttonText"),
            true,
            false,
        );

        self.button(
            ctx,
            ui.import.x + ui.import.w + 12.,
            ui.import.y,
            self.library_folders_button_width(ui),
            ui.import.h,
            "Dossiers",
            false,
        );
        if let Some((x, w)) = self.library_compose_button_span(ui) {
            self.button(ctx, x, ui.import.y, w, ui.import.h, "Composer", false);
        }
        let sort_x = (self.visual_layout.stage_width - 286.) / 2.;
        let sort_y = ui.footer.y + (ui.footer.h - 38.) / 2.;
        let column_label = match self.library_feedback_data.library_sort.column {
            library_sort::Column::Title => self.visual_layout.theme.tr("columnTitle", "Titre"),
            library_sort::Column::Folder => self.visual_layout.theme.tr("columnFolder", "Dossier"),
            library_sort::Column::Difficulty => self
                .visual_layout
                .theme
                .tr("columnDifficulty", "Difficulté"),
            library_sort::Column::Rating => self.visual_layout.theme.tr("columnRating", "Note"),
            library_sort::Column::PlayCount => {
                self.visual_layout.theme.tr("columnPlayCount", "Lectures")
            }
            library_sort::Column::LastPlayed => self
                .visual_layout
                .theme
                .tr("columnLastPlayed", "Dernière lecture"),
        };
        let direction = if self.library_feedback_data.library_sort.descending {
            "↓"
        } else {
            "↑"
        };
        self.button(
            ctx,
            sort_x,
            sort_y,
            286.,
            38.,
            &format!("Tri : {column_label}  {direction}"),
            false,
        );
        let index_status = self.library_data.library_scan_limits.status().or_else(|| {
            if self.library_data.library_scan_rx.is_some() {
                Some("Analyse des dossiers…")
            } else if self.library_data.library_index_job.is_some() {
                Some("Indexation des métadonnées…")
            } else if self.library_data.library_index_failed {
                Some("Indexation interrompue")
            } else if self.library_data.library_index.limited {
                Some("Index des métadonnées partiel")
            } else {
                None
            }
        });
        label(
            ctx,
            &format!(
                "{} / {} morceaux",
                filtered.len(),
                self.library_data.songs.len()
            ),
            ui.footer.x + ui.footer.w - 185.,
            ui.footer.y + ui.footer.h / 2. - if index_status.is_some() { 9. } else { 0. },
            16.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        if let Some(status) = index_status {
            label(
                ctx,
                status,
                ui.footer.x + ui.footer.w - 185.,
                ui.footer.y + ui.footer.h / 2. + 12.,
                fitted_size(ctx, status, 12., 180., false),
                self.visual_layout.theme.get("warnAgainstBackground"),
                false,
                false,
            );
        }
    }
    /// The folders button stops 12 px before the centered sort control.
    pub(crate) fn library_folders_button_width(&self, ui: &layout::LibraryLayout) -> f64 {
        let start = ui.import.x + ui.import.w + 12.;
        let sort_x = (self.visual_layout.stage_width - 286.) / 2.;
        (sort_x - 12. - start).clamp(60., 168.)
    }
    /// The compose button sits right of the centered sort control, before the status text; `None` when it does not fit.
    pub(crate) fn library_compose_button_span(
        &self,
        ui: &layout::LibraryLayout,
    ) -> Option<(f64, f64)> {
        let x = (self.visual_layout.stage_width + 286.) / 2. + 12.;
        let width = (ui.footer.x + ui.footer.w - 185. - 8. - x).min(150.);
        (width >= 90.).then_some((x, width))
    }
    pub(crate) fn paint_library_slider(
        &self,
        ctx: &Context,
        background: &str,
        foreground: &str,
        bounds: layout::Rect,
        value: f64,
    ) {
        let value = value.clamp(0., 1.);
        let layout::Rect { x, y, w, h } = bounds;
        let paint = |ctx: &Context, name: &str, fraction: f64| {
            // Library textures use the high-resolution variants. Fall back to those variants to
            // preserve the star rating graphics.
            let surface = match self
                .render_cache
                .icons
                .get(name)
                .or_else(|| self.render_cache.icons.get(&format!("{name}@2x")))
            {
                Some(surface) => surface,
                None => return false,
            };
            let _ = ctx.save();
            ctx.rectangle(x, y, w * fraction.clamp(0., 1.), h);
            ctx.clip();
            ctx.translate(x, y);
            ctx.scale(
                w / f64::from(surface.width()),
                h / f64::from(surface.height()),
            );
            let _ = ctx.set_source_surface(surface, 0., 0.);
            let _ = ctx.paint();
            let _ = ctx.restore();
            true
        };
        if !paint(ctx, background, 1.) {
            rounded(
                ctx,
                x,
                y + h * 0.35,
                w,
                h * 0.3,
                h * 0.15,
                self.visual_layout.theme.get("buttonSunken"),
            );
        }
        if !paint(ctx, foreground, value) && value > 0. {
            rounded(
                ctx,
                x,
                y + h * 0.35,
                w * value,
                h * 0.3,
                h * 0.15,
                self.visual_layout.theme.get("buttonAccept"),
            );
        }
    }
    pub(crate) fn library_feedback_popup_rects(
        &self,
        popup: &library_feedback::Popup,
    ) -> (layout::Rect, layout::Rect, layout::Rect) {
        let panel_w = 414.;
        let panel_h = 196.;
        let x = (popup.anchor.x + popup.anchor.w / 2. - panel_w / 2.)
            .clamp(8., (self.visual_layout.stage_width - panel_w - 8.).max(8.));
        let below = popup.anchor.y + popup.anchor.h + 8.;
        let row_bottom =
            self.visual_layout.library_layout.rows.y + self.visual_layout.library_layout.rows.h;
        let y = if below + panel_h <= row_bottom {
            below
        } else {
            popup.anchor.y - panel_h - 8.
        }
        .clamp(48., UI_H - panel_h - 8.);
        let panel = layout::Rect {
            x,
            y,
            w: panel_w,
            h: panel_h,
        };
        let slider_w = match popup.field {
            library_feedback::Field::Rating => 172.,
            library_feedback::Field::Difficulty => 140.,
        };
        let slider = layout::Rect {
            x: panel.x + (panel.w - slider_w) / 2.,
            y: panel.y + 45.,
            w: slider_w,
            h: 80.,
        };
        let clear = layout::Rect {
            x: panel.x + 16.,
            y: panel.y + 139.,
            w: panel.w - 32.,
            h: 44.,
        };
        (panel, slider, clear)
    }
    pub(crate) fn paint_library_feedback_popup(&self, ctx: &Context) {
        let Some(popup) = &self.library_feedback_data.library_feedback_popup else {
            return;
        };
        let (panel, slider, clear) = self.library_feedback_popup_rects(popup);
        let _ = ctx.save();
        let arrow_x = popup.anchor.x + popup.anchor.w / 2.;
        if panel.y > popup.anchor.y {
            ctx.move_to(arrow_x - 10., panel.y + 1.);
            ctx.line_to(arrow_x, panel.y - 8.);
            ctx.line_to(arrow_x + 10., panel.y + 1.);
        } else {
            ctx.move_to(arrow_x - 10., panel.y + panel.h - 1.);
            ctx.line_to(arrow_x, panel.y + panel.h + 8.);
            ctx.line_to(arrow_x + 10., panel.y + panel.h - 1.);
        }
        ctx.close_path();
        source(ctx, self.visual_layout.theme.get("buttonFace"));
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
        let (title, background, foreground, value) = match popup.field {
            library_feedback::Field::Rating => (
                self.visual_layout.theme.tr("columnRating", "Note"),
                "slider_RatingBackground@2x",
                "slider_RatingSelected@2x",
                self.library_feedback_data
                    .library_feedback
                    .entry(&popup.source.to_string_lossy())
                    .rating,
            ),
            library_feedback::Field::Difficulty => (
                self.visual_layout
                    .theme
                    .tr("columnDifficulty", "Difficulté"),
                "slider_DifficultyBackground@2x",
                "slider_DifficultySelected@2x",
                self.library_feedback_data
                    .library_feedback
                    .entry(&popup.source.to_string_lossy())
                    .difficulty,
            ),
        };
        label(
            ctx,
            title,
            panel.x + panel.w / 2.,
            panel.y + 25.,
            24.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        self.paint_library_slider(ctx, background, foreground, slider, f64::from(value) / 100.);
        self.styled_window(
            ctx,
            "settingsButton",
            clear.x,
            clear.y,
            clear.w,
            clear.h,
            self.visual_layout.theme.get("buttonDeny"),
        );
        label(
            ctx,
            self.visual_layout.theme.tr("clear", "Effacer"),
            clear.x + clear.w / 2.,
            clear.y + clear.h / 2.,
            18.,
            self.visual_layout.theme.get("buttonText"),
            true,
            false,
        );
        let _ = ctx.restore();
    }
}

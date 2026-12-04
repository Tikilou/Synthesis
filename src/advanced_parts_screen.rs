// SPDX-License-Identifier: AGPL-3.0-only
use crate::{
    Color, Screen, State, WHITE, advanced_parts as grid, hit, label, native_split, parts, rect,
    rounded,
};
use gtk4::cairo::Context;

/// Part card title from the SMF track name (FF 03), including MusicXML part-name metadata, or the
/// instrument name (FF 04) as a fallback.
pub fn part_title(song: &crate::midi::Song, part: crate::parts::Part) -> String {
    song.metadata
        .iter()
        .find(|meta| meta.track == part.track)
        .and_then(|meta| {
            meta.track_name
                .clone()
                .or_else(|| meta.instrument_name.clone())
        })
        .filter(|name| !name.trim().is_empty())
        .map_or_else(
            || default_part_title(part),
            |name| format!("{} - Piste {}", name.trim(), part.track + 1),
        )
}
pub fn default_part_title(part: crate::parts::Part) -> String {
    format!("Piste {} / Canal {}", part.track + 1, part.channel + 1)
}

#[derive(Clone, Copy)]
pub(crate) struct SplitDraft {
    pub part: parts::Part,
    pub seconds: f64,
    pub threshold: u8,
    pub lower: parts::Role,
    pub upper: parts::Role,
    pub audible: bool,
    /// Native splitDecision is initially offscreen; splitFromHere toggles it.
    pub confirming: bool,
    /// Optional native-style line gesture, staged until confirmation.
    pub stroke: Option<native_split::NativeStroke>,
}
pub(crate) fn color(role: parts::Role) -> Color {
    match role {
        parts::Role::Left => Color::rgba(0.20, 0.60, 0.92, 1.),
        parts::Role::Right => Color::rgba(0.28, 0.78, 0.42, 1.),
        parts::Role::Both => Color::rgba(0.72, 0.52, 0.90, 1.),
        parts::Role::Background => Color::rgba(0.83, 0.59, 0.24, 1.),
        parts::Role::Discard => Color::rgba(0.38, 0.40, 0.45, 1.),
        parts::Role::Unassigned => Color::rgba(0.44, 0.49, 0.55, 1.),
    }
}
const NATIVE_RGB: [[u8; 3]; 8] = [
    [0xae, 0x6b, 0x37],
    [0x11, 0x9d, 0x56],
    [0x00, 0x79, 0xf5],
    [0x38, 0xd0, 0xe2],
    [0x8d, 0x70, 0x8a],
    [0x46, 0x46, 0xe9],
    [0x78, 0x78, 0x78],
    [0x50, 0x50, 0x50],
];
const NATIVE_HOVER_RGB: [[u8; 3]; 8] = [
    [0xcf, 0xaa, 0x87],
    [0x5c, 0xe5, 0xa1],
    [0x3e, 0xaf, 0xfc],
    [0x57, 0xeb, 0xfc],
    [0xd0, 0x91, 0xcb],
    [0x78, 0x78, 0xee],
    [0x78, 0x78, 0x78],
    [0x50, 0x50, 0x50],
];
pub(crate) fn native_color_name_key(index: u8) -> Option<&'static str> {
    const NAMES: [&str; 7] = [
        "colorBlue",
        "colorGreen",
        "colorOrange",
        "colorYellow",
        "colorPurple",
        "colorRed",
        "choiceHidden",
    ];
    NAMES.get(index as usize).copied()
}
pub(crate) fn native_palette(index: u8, hovered: bool) -> Color {
    let table = if hovered {
        &NATIVE_HOVER_RGB
    } else {
        &NATIVE_RGB
    };
    let [r, g, b] = table[usize::from(index.min(7))];
    Color::rgba(
        f64::from(r) / 255.,
        f64::from(g) / 255.,
        f64::from(b) / 255.,
        1.,
    )
}
pub(crate) fn instrument_swatch(index: u8, hovered: bool, gray: Color, gray_hover: Color) -> Color {
    if index == 6 {
        if hovered { gray_hover } else { gray }
    } else {
        native_palette(index, hovered)
    }
}
pub(crate) fn palette(index: u8) -> Color {
    native_palette(index, false)
}
/// Do not alter part_color() used by the falling-note renderer; this is
/// the gray override applied to an explicit C=6 on an instrument *card*.
pub(crate) fn card_color(
    parts: &parts::Assignments,
    part: parts::Part,
    role: parts::Role,
    gray: Color,
) -> Color {
    match parts.color_index(part) {
        Some(6) => gray,
        _ => part_color(parts, part, role),
    }
}
pub(crate) fn part_color(
    parts: &parts::Assignments,
    part: parts::Part,
    role: parts::Role,
) -> Color {
    parts
        .effective_color_index(part, role)
        .map_or_else(|| color(role), palette)
}
impl State {
    /// Paint the independent 338x69 px card footer above the role tint.
    fn paint_track_box(&self, ctx: &Context, r: crate::layout::Rect) {
        if let Some(image) = self.render_cache.icons.get("ui_track_box") {
            let _ = ctx.save();
            ctx.translate(r.x + 1., r.y + 67.);
            ctx.scale(
                338. / f64::from(image.width()),
                69. / f64::from(image.height()),
            );
            let _ = ctx.set_source_surface(image, 0., 0.);
            let _ = ctx.paint();
            let _ = ctx.restore();
        }
    }

    fn paint_card_role_icons(&self, ctx: &Context, r: crate::layout::Rect, categories: [bool; 4]) {
        let icons = [
            (categories[1], "interface_part_left"),
            (categories[2], "interface_part_right"),
            (categories[0], "interface_owner_synthesia"),
            (categories[3], "fingering_remove"),
        ];
        let total = icons.iter().filter(|(show, _)| *show).count();
        if total == 0 {
            // Use the question glyph for the unassigned state.
            self.icon(ctx, "interface_icon_question", r.x + 77., r.y + 75., 36.);
        } else {
            let step = if total == 4 { 40. } else { 44. };
            for (i, (_, icon)) in icons.into_iter().filter(|(show, _)| *show).enumerate() {
                self.icon(
                    ctx,
                    icon,
                    r.x + 95. - step * total as f64 / 2. + step * i as f64,
                    r.y + 72.,
                    step,
                );
            }
        }
    }

    fn paint_card_swatch(
        &self,
        ctx: &Context,
        r: crate::layout::Rect,
        summary: parts::NativeCardPalette,
        hovered: bool,
    ) {
        let gray = self.visual_layout.theme.get("songSettingsGrayBox");
        let gray_hover = self.visual_layout.theme.get("songSettingsGrayBoxHover");
        let tint = |i| instrument_swatch(i, hovered, gray, gray_hover);
        let x = r.x + 208.;
        let y = r.y + 77.;
        let a = if summary.has_single_color() {
            summary.primary
        } else {
            summary.compare_a
        };
        let b = if summary.has_single_color() {
            summary.primary
        } else {
            summary.compare_b
        };
        // Native palette values and visibility assets; two colors make a
        // mixed swatch legible rather than pretending the primary is unique.
        rounded(
            ctx,
            x - 1.,
            y - 1.,
            34.,
            34.,
            3.,
            Color::rgba(0., 0., 0., 0.45),
        );
        rect(ctx, x, y, 16., 32., tint(a));
        rect(ctx, x + 16., y, 16., 32., tint(b));
        if a == 6 && b == 6 {
            self.icon(ctx, "interface_notes_hidden", x - 3.5, y - 3.5, 39.);
        } else {
            self.icon(ctx, "interface_notes_shown", x - 3.5, y - 3.5, 39.);
        }
    }

    fn audition_part(&mut self, part: parts::Part, prepared: Option<u16>, program: u8) {
        let selected = (part, prepared);
        let Some(audio) = self.audio_state.synth.as_ref() else {
            self.message = "Préécoute indisponible : moteur audio absent".into();
            return;
        };
        if self.part_editor.part_preview_selection == Some(selected)
            && audio.part_preview_requested_or_active()
        {
            audio.stop_part_preview();
            self.part_editor.part_preview_selection = None;
            self.message.clear();
            return;
        }
        let Some(song) = self.song.as_ref() else {
            return;
        };
        let clip = crate::part_preview::excerpt(song, part, |note| {
            prepared.is_none_or(|track| {
                self.native_source_times
                    .as_ref()
                    .and_then(|t| t.prepared_track(note))
                    == Some(track)
            })
        });
        if let Some(clip) = clip {
            self.part_editor.part_preview_selection = Some(selected);
            audio.preview_part_with_volume(
                clip,
                self.audio_state
                    .global_instrument
                    .effective(program, part.channel == 9),
                part.channel == 9,
                self.parts
                    .as_ref()
                    .map_or(100, |p| p.volume(part, prepared)),
            );
            self.message.clear();
        } else {
            self.message = "Aucune note à préécouter dans cette piste".into();
        }
    }
    pub(crate) fn poll_part_preview(&mut self) -> bool {
        if self.screen != Screen::PartSetup
            && self.part_editor.part_preview_selection.take().is_some()
            && let Some(audio) = &self.audio_state.synth
        {
            audio.stop_part_preview();
        }
        let active = self
            .audio_state
            .synth
            .as_ref()
            .is_some_and(crate::audio::AudioService::part_preview_active);
        let error = self
            .audio_state
            .synth
            .as_ref()
            .and_then(crate::audio::AudioService::take_part_preview_error);
        let changed = active != self.part_editor.part_preview_visible || error.is_some();
        if let Some(error) = error
            && self.screen == Screen::PartSetup
        {
            self.message = error;
        }

        self.part_editor.part_preview_visible = active;
        changed
    }
    fn part_preview_icon(&self, part: parts::Part, prepared: Option<u16>) -> &'static str {
        if self.part_editor.part_preview_selection == Some((part, prepared))
            && self.part_editor.part_preview_visible
        {
            "interface_stop"
        } else {
            "interface_play"
        }
    }
    /// Recompute exactly once after each saved role/color/split edit.
    /// Drawing and pointer movement access a cached per-part summary and
    /// never walk all notes for each frame.
    pub(crate) fn refresh_parts_card_palette(&mut self) {
        self.part_editor.parts_card_palettes = self
            .parts
            .as_ref()
            .zip(self.song.as_ref())
            .map_or_else(Default::default, |(parts, song)| {
                parts.native_card_palettes(song)
            });
        if self.part_editor.advanced_prepared_cards.is_some() {
            self.part_editor.advanced_prepared_cards =
                self.prepared_part_cards().filter(|c| !c.is_empty());
            if self.part_editor.advanced_prepared_cards.is_none() {
                self.reset_advanced_scroll();
            }
        }
        if self.part_editor.parts_prepared_cards.is_some() {
            self.part_editor.parts_prepared_cards = self.prepared_part_cards();
            if self.part_editor.parts_prepared_cards.is_none() {
                self.part_editor.parts_page = 0;
            }
        }
    }
    pub(crate) fn open_advanced_cards(&mut self) {
        if self.playing {
            self.pause();
        }
        // Split raw sources need independent cards by default. The raw view
        // remains available for legacy splits and percussion controls.
        self.part_editor.advanced_prepared_cards = self.prepared_part_cards().filter(|cards| {
            let mut owners = std::collections::BTreeSet::new();
            cards.iter().any(|c| !owners.insert(c.raw))
        });
        self.reset_advanced_scroll();
    }
    fn reset_advanced_scroll(&mut self) {
        self.part_editor.parts_page = 0;
        self.part_editor.parts_first_index = 0;
        self.part_editor.parts_scroll_px = 0.;
        self.part_editor.parts_mode_popup = None;
        self.part_editor.parts_color_popup = None;
        self.part_editor.advanced_prepared_popup = None;
        self.part_editor.parts_palette_hover = None;
    }
    pub(crate) fn advanced_card_count(&self) -> usize {
        self.part_editor
            .advanced_prepared_cards
            .as_ref()
            .map_or_else(|| self.parts.as_ref().map_or(0, |p| p.count()), |c| c.len())
    }
    fn prepared_popup_geometry(&self) -> Option<(crate::layout::Rect, &'static [u8], bool)> {
        let (track, color) = self.part_editor.advanced_prepared_popup?;
        let card = self
            .part_editor
            .advanced_prepared_cards
            .as_ref()?
            .iter()
            .skip(self.part_editor.parts_first_index)
            .take(grid::VISIBLE_WITH_PARTIAL_ROW)
            .position(|c| c.track == track)?;
        let selected = &self.part_editor.advanced_prepared_cards.as_ref()?
            [self.part_editor.parts_first_index + card];
        let columns = selected.palette_mode().columns();
        let r = if color {
            grid::color_picker_columns(
                self.visual_layout.stage_width,
                self.visual_layout.stage_height,
                card,
                columns,
            )
        } else {
            grid::role_picker(
                self.visual_layout.stage_width,
                self.visual_layout.stage_height,
                card,
            )
        };
        Some((
            grid::clamp_popup_to_pane(
                r,
                grid::scroll_offset_fraction(self.part_editor.parts_scroll_px),
            ),
            columns,
            color,
        ))
    }
    fn paint_prepared_advanced(&self, ctx: &Context, cards: &[parts::PreparedCard]) {
        let fraction = grid::scroll_offset_fraction(self.part_editor.parts_scroll_px);
        rect(
            ctx,
            0.,
            44.,
            self.visual_layout.stage_width,
            672.,
            self.visual_layout.theme.get("menuBackground"),
        );
        rect(
            ctx,
            0.,
            716.,
            self.visual_layout.stage_width,
            self.visual_layout.stage_height - 716.,
            self.visual_layout.theme.get("menuBackgroundAccent"),
        );
        let _ = ctx.save();
        ctx.rectangle(
            0.,
            grid::PANE_TOP,
            self.visual_layout.stage_width - 5.,
            grid::PANE_HEIGHT,
        );
        ctx.clip();
        ctx.translate(0., -fraction);
        for (slot, card) in cards
            .iter()
            .skip(self.part_editor.parts_first_index)
            .take(grid::VISIBLE_WITH_PARTIAL_ROW)
            .enumerate()
        {
            let r = grid::card(self.visual_layout.stage_width, slot);
            let summary = card.card_palette();
            let gray = self.visual_layout.theme.get("songSettingsGrayBox");
            let gray_hover = self.visual_layout.theme.get("songSettingsGrayBoxHover");
            let tint = instrument_swatch(summary.primary, false, gray, gray_hover);
            self.styled_window(
                ctx,
                "softEdgeWindow",
                r.x,
                r.y,
                r.w,
                r.h,
                self.visual_layout.theme.get("buttonFace"),
            );
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x,
                r.y,
                294.,
                66.,
                self.visual_layout.theme.get("buttonFace"),
            );
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x + 3.,
                r.y + 3.,
                51.,
                59.,
                self.visual_layout.theme.get("buttonFace"),
            );
            self.instrument_icon(
                ctx,
                card.effective_program(),
                card.raw.channel == 9,
                r.x + 5.,
                r.y + 9.,
                48.,
            );
            label(
                ctx,
                &format!(
                    "Piste préparée {} · source {}",
                    u32::from(card.track) + 1,
                    u32::from(card.raw.track) + 1
                ),
                r.x + 60.,
                r.y + 25.,
                16.,
                WHITE,
                false,
                false,
            );
            let name =
                crate::instrument_program::PROGRAM_LABELS[usize::from(card.effective_program())];
            label(
                ctx,
                &format!(
                    "{} notes · {} · {} %",
                    card.counts.iter().sum::<usize>(),
                    name.chars().take(15).collect::<String>(),
                    self.parts
                        .as_ref()
                        .map_or(100, |p| p.volume(card.raw, Some(card.track)))
                ),
                r.x + 60.,
                r.y + 51.,
                13.,
                WHITE,
                false,
                false,
            );
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x + 296.,
                r.y,
                44.,
                70.,
                self.visual_layout.theme.get("buttonFace"),
            );
            self.icon(
                ctx,
                self.part_preview_icon(card.raw, Some(card.track)),
                r.x + 298.,
                r.y + 12.,
                40.,
            );
            self.styled_window(ctx, "sunkenButton", r.x, r.y + 68., 184., 69., tint);
            self.paint_track_box(ctx, r);
            self.paint_card_role_icons(ctx, r, summary.categories);
            label(
                ctx,
                card.uniform_role()
                    .map_or("Personnaliser", parts::Role::name),
                r.x + 92.,
                r.y + 128.,
                14.,
                WHITE,
                true,
                false,
            );
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x + 184.,
                r.y + 68.,
                78.,
                69.,
                self.visual_layout.theme.get("buttonFace"),
            );
            self.paint_card_swatch(ctx, r, summary, false);
            label(
                ctx,
                if summary.has_single_color() {
                    native_color_name_key(summary.primary)
                        .map_or("Auto", |k| self.visual_layout.theme.tr(k, ""))
                } else {
                    "Perso"
                },
                r.x + 223.,
                r.y + 126.,
                12.,
                WHITE,
                true,
                false,
            );
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x + 262.,
                r.y + 68.,
                78.,
                69.,
                self.visual_layout.theme.get("buttonFace"),
            );
            self.icon(
                ctx,
                if card.source_muted || card.muted {
                    "interface_speaker_off"
                } else {
                    "interface_speaker_on"
                },
                r.x + 283.,
                r.y + 75.,
                36.,
            );
            label(
                ctx,
                if card.source_muted {
                    "Src muet"
                } else if card.muted {
                    "Muet"
                } else {
                    "Son ON"
                },
                r.x + 301.,
                r.y + 126.,
                13.,
                WHITE,
                true,
                false,
            );
        }
        if let Some((r, columns, color)) = self.prepared_popup_geometry() {
            self.styled_window(
                ctx,
                "tooltipWindow",
                r.x,
                r.y,
                r.w,
                r.h,
                self.visual_layout.theme.get("buttonFace"),
            );
            if color {
                for (position, &channel) in columns.iter().enumerate() {
                    let bx = r.x + grid::COLOR_PAD + position as f64 * grid::COLOR_COL_STEP;
                    let icon = match channel {
                        1 => "interface_part_left",
                        2 => "interface_part_right",
                        _ => "interface_owner_synthesia",
                    };
                    self.icon(ctx, icon, bx + 30., r.y + grid::COLOR_PAD + 18., 31.);
                    for choice in 0..grid::COLOR_OPTIONS {
                        let by = r.y
                            + grid::COLOR_PAD
                            + grid::COLOR_HEADER_H
                            + choice as f64 * grid::COLOR_ROW_STEP;
                        if choice == 0 {
                            self.styled_window(
                                ctx,
                                "sunkenButton",
                                bx,
                                by,
                                grid::COLOR_SWATCH_W,
                                grid::COLOR_SWATCH_H,
                                self.visual_layout.theme.get("buttonFace"),
                            );
                            label(ctx, "Source", bx + 30., by + 28., 13., WHITE, true, false);
                        } else {
                            rounded(
                                ctx,
                                bx,
                                by,
                                grid::COLOR_SWATCH_W,
                                grid::COLOR_SWATCH_H,
                                4.,
                                instrument_swatch(
                                    (choice - 1) as u8,
                                    self.part_editor.parts_palette_hover
                                        == Some((channel, choice as u8)),
                                    self.visual_layout.theme.get("songSettingsGrayBox"),
                                    self.visual_layout.theme.get("songSettingsGrayBoxHover"),
                                ),
                            );
                        }
                    }
                }
            } else {
                for (i, role) in grid::ROLE_CHOICES.iter().enumerate() {
                    let w = r.w / 6.;
                    let bx = r.x + i as f64 * w;
                    rounded(ctx, bx + 2., r.y + 4., w - 4., 40., 4., self::color(*role));
                    label(
                        ctx,
                        match role {
                            parts::Role::Unassigned => "?",
                            parts::Role::Left => "G",
                            parts::Role::Right => "D",
                            parts::Role::Both => "G+D",
                            parts::Role::Background => "Fond",
                            parts::Role::Discard => "Ign.",
                        },
                        bx + w / 2.,
                        r.y + 29.,
                        14.,
                        WHITE,
                        true,
                        false,
                    );
                }
            }
        }
        let _ = ctx.restore();
        if let Some((y, h)) = grid::scrollbar_thumb(cards.len(), self.part_editor.parts_scroll_px) {
            rect(
                ctx,
                self.visual_layout.stage_width - 13.,
                grid::PANE_TOP,
                8.,
                grid::PANE_HEIGHT,
                self.visual_layout.theme.get("scrollBackground"),
            );
            rounded(
                ctx,
                self.visual_layout.stage_width - 12.,
                y,
                6.,
                h,
                3.,
                self.visual_layout
                    .theme
                    .get(if self.part_editor.parts_scroll_hover {
                        "scrollForegroundHover"
                    } else {
                        "scrollForeground"
                    }),
            );
        }
        self.button(ctx, 9., 720., 132., 42., "Réinitialiser", false);
        self.draw_percussion_button(ctx, 152., 723., 205., 38.);
        self.button(
            ctx,
            self.visual_layout.stage_width - 390.,
            723.,
            210.,
            38.,
            "Couleurs automatiques",
            false,
        );
        let pages = grid::pages(cards.len());
        if pages > 1 {
            self.button(
                ctx,
                self.visual_layout.stage_width - 151.,
                723.,
                44.,
                38.,
                "<",
                false,
            );
            self.button(
                ctx,
                self.visual_layout.stage_width - 52.,
                723.,
                44.,
                38.,
                ">",
                false,
            );
            label(
                ctx,
                &format!("{}/{}", self.part_editor.parts_page + 1, pages),
                self.visual_layout.stage_width - 77.,
                746.,
                14.,
                WHITE,
                true,
                false,
            );
        }
        if !self.message.is_empty() {
            label(
                ctx,
                &crate::settings_ui::ellipsize(
                    ctx,
                    &self.message,
                    14.,
                    self.visual_layout.stage_width - 30.,
                    false,
                    false,
                ),
                15.,
                697.,
                14.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
    }
    fn prepared_advanced_click(&mut self, x: f64, y: f64) {
        if let Some((track, _)) = self.part_editor.advanced_prepared_popup {
            let geometry = self.prepared_popup_geometry();
            self.part_editor.advanced_prepared_popup = None;
            let yy = y + grid::scroll_offset_fraction(self.part_editor.parts_scroll_px);
            if (grid::PANE_TOP..grid::PANE_BOTTOM).contains(&y)
                && let Some((r, columns, color)) = geometry
            {
                let result = if color {
                    grid::color_popup_choice_columns(r, columns, x, yy).map(|(channel, choice)| {
                        let value = choice.checked_sub(1);
                        if channel == 0 {
                            self.edit_prepared_override(track, value, false)
                        } else {
                            self.edit_prepared_hand_color(track, channel, value)
                        }
                    })
                } else if r.hit(x, yy) {
                    let index = (((x - r.x) / (r.w / 6.)) as usize).min(5);
                    Some(self.edit_prepared_part(track, grid::ROLE_CHOICES[index]))
                } else {
                    None
                };
                if let Some(result) = result {
                    self.message =
                        result.map_or_else(|e| e, |()| "Piste préparée enregistrée".into());
                }
            }
            return;
        }
        if y < 44. {
            if x < 126. {
                self.screen = Screen::SongSetup;
            }
            return;
        }
        let count = self.advanced_card_count();
        if y >= 716. {
            let changes_settings = x < 145.
                || (self.visual_layout.stage_width - 390. ..self.visual_layout.stage_width - 180.)
                    .contains(&x);
            if changes_settings
                && (self.practice_session.lesson.is_some()
                    || self.practice_session.rhythm.is_some()
                    || self.practice_session.pending_lesson_score.is_some()
                    || self.practice_session.pending_rhythm_score.is_some())
            {
                self.message = "Quittez l'exercice avant de modifier ses instruments".into();
                return;
            }
            if (152. ..357.).contains(&x) && (723. ..761.).contains(&y) {
                self.toggle_song_percussion();
                return;
            }
            if x < 145. {
                if let Some(p) = &mut self.parts {
                    self.message = p
                        .reset_all()
                        .map_or_else(|e| e.to_string(), |()| "Affectations réinitialisées".into());
                }
                self.refresh_part_audio();
                self.refresh_parts_card_palette();
            } else if (self.visual_layout.stage_width - 390.
                ..self.visual_layout.stage_width - 180.)
                .contains(&x)
            {
                if let (Some(p), Some(song), Some(times)) =
                    (&mut self.parts, &self.song, &self.native_source_times)
                {
                    self.message = p.auto_prepared_colors(song, times).map_or_else(
                        |e| e.to_string(),
                        |()| "Couleurs automatiques recalculées".into(),
                    );
                }
                self.refresh_parts_card_palette();
            } else if x > self.visual_layout.stage_width - 152. {
                let pages = grid::pages(count);
                if x < self.visual_layout.stage_width - 103. {
                    self.part_editor.parts_page = self.part_editor.parts_page.saturating_sub(1);
                } else if x >= self.visual_layout.stage_width - 53. {
                    self.part_editor.parts_page = (self.part_editor.parts_page + 1).min(pages - 1);
                }
                self.part_editor.parts_first_index = self.part_editor.parts_page * grid::VISIBLE;
                self.part_editor.parts_scroll_px =
                    (self.part_editor.parts_first_index / 2) as f64 * grid::ROW_HEIGHT;
            }
            return;
        }
        if (self.visual_layout.stage_width - 13. ..self.visual_layout.stage_width - 5.).contains(&x)
        {
            if let Some(next) = grid::scrollbar_click(count, y) {
                self.part_editor.parts_scroll_px = next;
                self.part_editor.parts_first_index = grid::first_visible_at(next);
                self.part_editor.parts_page = self.part_editor.parts_first_index / grid::VISIBLE;
            }
            return;
        }
        let Some((slot, area)) = grid::hit_card(
            self.visual_layout.stage_width,
            x,
            y + grid::scroll_offset_fraction(self.part_editor.parts_scroll_px),
        ) else {
            return;
        };
        let Some(card) = self
            .part_editor
            .advanced_prepared_cards
            .as_ref()
            .and_then(|c| c.get(self.part_editor.parts_first_index + slot))
            .cloned()
        else {
            return;
        };
        match area {
            grid::Area::Mode => {
                self.part_editor.advanced_prepared_popup = Some((card.track, false))
            }
            grid::Area::Color => {
                self.part_editor.advanced_prepared_popup = Some((card.track, true))
            }
            grid::Area::Audible => {
                self.message = self
                    .edit_prepared_audible(card.track, card.muted)
                    .map_or_else(|e| e, |()| "Sourdine enregistrée".into())
            }
            grid::Area::Preview => {
                self.audition_part(card.raw, Some(card.track), card.effective_program())
            }
            grid::Area::Instrument => {
                self.open_prepared_timbre(&card);
            }
        }
    }
    pub(crate) fn paint_advanced_parts(&self, ctx: &Context) {
        self.header(ctx, "Instruments et mains");
        if self.native_source_times.is_some() {
            self.button(
                ctx,
                self.visual_layout.stage_width - 205.,
                3.,
                197.,
                38.,
                if self.part_editor.advanced_prepared_cards.is_some() {
                    "Pistes source"
                } else {
                    "Pistes préparées"
                },
                false,
            );
        }
        if let Some(cards) = &self.part_editor.advanced_prepared_cards {
            self.paint_prepared_advanced(ctx, cards);
            return;
        }

        let Some(parts) = self.parts.as_ref() else {
            return;
        };
        let all = parts.list();
        rect(
            ctx,
            0.,
            44.,
            self.visual_layout.stage_width,
            672.,
            self.visual_layout.theme.get("menuBackground"),
        );
        rect(
            ctx,
            0.,
            716.,
            self.visual_layout.stage_width,
            self.visual_layout.stage_height - 716.,
            self.visual_layout.theme.get("menuBackgroundAccent"),
        );
        // Clip to the 1019x672 px viewport, allowing a partially visible fifth
        // row without drawing over the footer.
        let fraction = grid::scroll_offset_fraction(self.part_editor.parts_scroll_px);
        let _ = ctx.save();
        ctx.rectangle(
            0.,
            grid::PANE_TOP,
            self.visual_layout.stage_width - 5.,
            grid::PANE_HEIGHT,
        );
        ctx.clip();
        ctx.translate(0., -fraction);
        for (slot, (part, role)) in all
            .iter()
            .skip(self.part_editor.parts_first_index)
            .take(grid::VISIBLE_WITH_PARTIAL_ROW)
            .enumerate()
        {
            let r = grid::card(self.visual_layout.stage_width, slot);
            let native_preview = self.part_editor.parts_card_palettes.get(part).copied();
            let gray = self.visual_layout.theme.get("songSettingsGrayBox");
            let gray_hover = self.visual_layout.theme.get("songSettingsGrayBoxHover");
            let card_tint = native_preview.map_or_else(
                || card_color(parts, *part, *role, gray),
                |summary| instrument_swatch(summary.primary, false, gray, gray_hover),
            );
            let card_label = native_preview.map_or_else(
                || {
                    parts
                        .color_index(*part)
                        .and_then(native_color_name_key)
                        .map_or("Auto", |key| self.visual_layout.theme.tr(key, "Perso"))
                },
                |summary| {
                    if summary.has_single_color() {
                        native_color_name_key(summary.primary)
                            .map_or("", |key| self.visual_layout.theme.tr(key, ""))
                    } else {
                        self.visual_layout.theme.tr("custom", "Personnaliser")
                    }
                },
            );
            self.styled_window(
                ctx,
                "softEdgeWindow",
                r.x,
                r.y,
                r.w,
                r.h,
                self.visual_layout.theme.get("buttonFace"),
            );
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x,
                r.y,
                294.,
                66.,
                self.visual_layout.theme.get("buttonFace"),
            );
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x + 3.,
                r.y + 3.,
                51.,
                59.,
                self.visual_layout.theme.get("buttonFace"),
            );
            let program = parts
                .program_index(*part)
                .or_else(|| parts.original_program(*part))
                .unwrap_or(0);
            self.instrument_icon(ctx, program, part.channel == 9, r.x + 5., r.y + 9., 48.);
            // Display the track name (FF 03) or instrument name (FF 04) on the part card.
            let title = self
                .song
                .as_ref()
                .map_or_else(|| default_part_title(*part), |song| part_title(song, *part));
            label(
                ctx,
                &crate::settings_ui::ellipsize(ctx, &title, 19., 228., false, false),
                r.x + 60.,
                r.y + 27.,
                19.,
                WHITE,
                false,
                false,
            );
            let count = parts.note_count(*part).unwrap_or(0);
            label(
                ctx,
                &format!(
                    "{count} notes - {} - {} %",
                    parts
                        .program_index(*part)
                        .map_or("Fractionner".to_string(), |i| {
                            crate::instrument_program::PROGRAM_LABELS[usize::from(i)]
                                .chars()
                                .take(12)
                                .collect()
                        }),
                    parts.volume(*part, None)
                ),
                r.x + 60.,
                r.y + 52.,
                13.,
                WHITE,
                false,
                false,
            );
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x + 296.,
                r.y,
                44.,
                70.,
                self.visual_layout.theme.get("buttonFace"),
            );
            self.icon(
                ctx,
                self.part_preview_icon(*part, None),
                r.x + 298.,
                r.y + 12.,
                40.,
            );
            self.styled_window(ctx, "sunkenButton", r.x, r.y + 68., 184., 69., card_tint);
            self.paint_track_box(ctx, r);
            let categories = native_preview.map_or_else(
                || {
                    [
                        *role == parts::Role::Background,
                        matches!(role, parts::Role::Left | parts::Role::Both),
                        matches!(role, parts::Role::Right | parts::Role::Both),
                        *role == parts::Role::Discard,
                    ]
                },
                |summary| summary.categories,
            );
            self.paint_card_role_icons(ctx, r, categories);
            label(
                ctx,
                if parts.has_prepared_roles(*part)
                    || parts.split_rule(*part).is_some()
                    || (categories.iter().filter(|&&active| active).count() > 1
                        && *role != parts::Role::Both)
                {
                    self.visual_layout.theme.tr("custom", "Personnaliser")
                } else {
                    role.name()
                },
                r.x + 92.,
                r.y + 128.,
                14.,
                WHITE,
                true,
                false,
            );
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x + 184.,
                r.y + 68.,
                78.,
                69.,
                self.visual_layout.theme.get("buttonFace"),
            );
            let summary = native_preview.unwrap_or_else(|| {
                parts::NativeCardPalette::from_native_counts(
                    parts.color_slots(*part).unwrap_or([6, 0, 1]),
                    categories[0],
                    categories[1],
                    categories[2],
                )
                .with_discard(categories[3])
            });
            // A color explicitly chosen before role assignment must still be
            // visible; it does not silently assign a hand or change playback.
            let summary = if !categories.iter().any(|&v| v) {
                parts
                    .color_index(*part)
                    .map_or(summary, |i| parts::NativeCardPalette {
                        primary: i,
                        compare_a: i,
                        compare_b: i,
                        ..summary
                    })
            } else {
                summary
            };
            self.paint_card_swatch(ctx, r, summary, false);
            label(
                ctx,
                if !categories.iter().any(|&v| v) {
                    parts
                        .color_index(*part)
                        .and_then(native_color_name_key)
                        .map_or(card_label, |k| self.visual_layout.theme.tr(k, card_label))
                } else {
                    card_label
                },
                r.x + 223.,
                r.y + 126.,
                12.,
                WHITE,
                true,
                false,
            );
            self.styled_window(
                ctx,
                "sunkenButton",
                r.x + 262.,
                r.y + 68.,
                78.,
                69.,
                self.visual_layout.theme.get("buttonFace"),
            );
            self.icon(
                ctx,
                if parts.audible(*part) {
                    "interface_speaker_on"
                } else {
                    "interface_speaker_off"
                },
                r.x + 283.,
                r.y + 75.,
                36.,
            );
            label(
                ctx,
                if parts.audible(*part) {
                    "Son ON"
                } else {
                    "Muet"
                },
                r.x + 301.,
                r.y + 126.,
                14.,
                WHITE,
                true,
                false,
            );
        }
        let _ = ctx.restore();
        if let Some((thumb_y, thumb_h)) =
            grid::scrollbar_thumb(parts.count(), self.part_editor.parts_scroll_px)
        {
            rect(
                ctx,
                self.visual_layout.stage_width - 13.,
                grid::PANE_TOP,
                8.,
                grid::PANE_HEIGHT,
                self.visual_layout.theme.get("scrollBackground"),
            );
            rounded(
                ctx,
                self.visual_layout.stage_width - 12.,
                thumb_y,
                6.,
                thumb_h,
                3.,
                self.visual_layout
                    .theme
                    .get(if self.part_editor.parts_scroll_hover {
                        "scrollForegroundHover"
                    } else {
                        "scrollForeground"
                    }),
            );
        }
        self.button(ctx, 9., 720., 132., 42., "Réinitialiser", false);
        self.draw_percussion_button(ctx, 152., 723., 205., 38.);
        // Automatic coloring is separate from Reset; Reset also resets roles,
        // splits, GM programs and mute state.
        self.button(
            ctx,
            self.visual_layout.stage_width - 390.,
            723.,
            210.,
            38.,
            "Couleurs automatiques",
            false,
        );
        let pages = grid::pages(parts.count());
        if pages > 1 {
            self.button(
                ctx,
                self.visual_layout.stage_width - 151.,
                723.,
                44.,
                38.,
                "<",
                false,
            );
            self.button(
                ctx,
                self.visual_layout.stage_width - 52.,
                723.,
                44.,
                38.,
                ">",
                false,
            );
            label(
                ctx,
                &format!("{}/{}", self.part_editor.parts_page + 1, pages),
                self.visual_layout.stage_width - 77.,
                746.,
                14.,
                WHITE,
                true,
                false,
            );
        }
        // Popups follow their originating cards but remain clipped to the
        // instrument pane, never obstructing the footer controls.
        let _ = ctx.save();
        ctx.rectangle(
            0.,
            grid::PANE_TOP,
            self.visual_layout.stage_width - 5.,
            grid::PANE_HEIGHT,
        );
        ctx.clip();
        ctx.translate(0., -fraction);
        if let Some(selected) = self.part_editor.parts_mode_popup
            && let Some(index) = all
                .iter()
                .skip(self.part_editor.parts_first_index)
                .take(grid::VISIBLE_WITH_PARTIAL_ROW)
                .position(|(part, _)| *part == selected)
        {
            let r = grid::clamp_popup_to_pane(
                grid::role_picker(
                    self.visual_layout.stage_width,
                    self.visual_layout.stage_height,
                    index,
                ),
                grid::scroll_offset_fraction(self.part_editor.parts_scroll_px),
            );
            self.styled_window(
                ctx,
                "tooltipWindow",
                r.x,
                r.y,
                r.w,
                r.h,
                self.visual_layout.theme.get("buttonFace"),
            );
            for (i, role) in grid::ROLE_CHOICES.iter().enumerate() {
                let w = r.w / 6.;
                let bx = r.x + i as f64 * w;
                rounded(ctx, bx + 2., r.y + 4., w - 4., 40., 4., color(*role));
                let short = match role {
                    parts::Role::Unassigned => "?",
                    parts::Role::Left => "G",
                    parts::Role::Right => "D",
                    parts::Role::Both => "G+D",
                    parts::Role::Background => "Fond",
                    parts::Role::Discard => "Ign.",
                };
                label(ctx, short, bx + w / 2., r.y + 29., 14., WHITE, true, false);
            }
        }
        if let Some(selected) = self.part_editor.parts_color_popup
            && let Some(index) = all
                .iter()
                .skip(self.part_editor.parts_first_index)
                .take(grid::VISIBLE_WITH_PARTIAL_ROW)
                .position(|(part, _)| *part == selected)
        {
            let columns = self
                .part_editor
                .parts_palette_mode
                .unwrap_or(parts::NativePaletteMode::Custom)
                .columns();
            let r = grid::clamp_popup_to_pane(
                grid::color_picker_columns(
                    self.visual_layout.stage_width,
                    self.visual_layout.stage_height,
                    index,
                    columns,
                ),
                grid::scroll_offset_fraction(self.part_editor.parts_scroll_px),
            );
            self.styled_window(
                ctx,
                "tooltipWindow",
                r.x,
                r.y,
                r.w,
                r.h,
                self.visual_layout.theme.get("buttonFace"),
            );
            for (position, &channel) in columns.iter().enumerate() {
                let bx = r.x + grid::COLOR_PAD + position as f64 * grid::COLOR_COL_STEP;
                let icon_name = match channel {
                    1 => "interface_part_left",
                    2 => "interface_part_right",
                    _ => "interface_owner_synthesia",
                };
                self.icon(ctx, icon_name, bx + 30., r.y + grid::COLOR_PAD + 18., 31.);
                for choice in 0..grid::COLOR_OPTIONS {
                    let by = r.y
                        + grid::COLOR_PAD
                        + grid::COLOR_HEADER_H
                        + choice as f64 * grid::COLOR_ROW_STEP;
                    if choice == 0 {
                        self.styled_window(
                            ctx,
                            "sunkenButton",
                            bx,
                            by,
                            grid::COLOR_SWATCH_W,
                            grid::COLOR_SWATCH_H,
                            self.visual_layout.theme.get("buttonFace"),
                        );
                        label(ctx, "Auto", bx + 30., by + 28., 13., WHITE, true, false);
                    } else {
                        rounded(
                            ctx,
                            bx,
                            by,
                            grid::COLOR_SWATCH_W,
                            grid::COLOR_SWATCH_H,
                            4.,
                            instrument_swatch(
                                (choice - 1) as u8,
                                self.part_editor.parts_palette_hover
                                    == Some((channel, choice as u8)),
                                self.visual_layout.theme.get("songSettingsGrayBox"),
                                self.visual_layout.theme.get("songSettingsGrayBoxHover"),
                            ),
                        );
                    }
                }
            }
        }
        let _ = ctx.restore();
        if !self.message.is_empty() {
            label(
                ctx,
                &crate::settings_ui::ellipsize(
                    ctx,
                    &self.message,
                    14.,
                    self.visual_layout.stage_width - 30.,
                    false,
                    false,
                ),
                15.,
                697.,
                14.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
    }
    /// Copy one instrument setting using the advanced-grid
    /// drag gesture. The source and target must be different visible cards,
    /// and must use the same control (role or color). No other property
    /// is modified, and each persistence failure rolls back atomically.
    /// Map a scrollbar drag or track click back into the same absolute
    /// instrument offset used by drawing, popups and drag-copy. Never allows
    /// the scroll control to masquerade as an instrument card.
    pub(crate) fn drag_instrument_scrollbar(&mut self, y: f64) -> bool {
        if self.screen != Screen::PartSetup {
            return false;
        }
        let count = self.advanced_card_count();
        let Some(next) = grid::scrollbar_drag_position(count, y) else {
            return false;
        };
        if (self.part_editor.parts_scroll_px - next).abs() < 0.000001 {
            return false;
        }
        self.part_editor.parts_scroll_px = next;
        self.part_editor.parts_first_index = grid::first_visible_at(next);
        self.part_editor.parts_page = self.part_editor.parts_first_index / grid::VISIBLE;
        self.part_editor.advanced_prepared_popup = None;
        self.part_editor.parts_mode_popup = None;
        self.part_editor.parts_color_popup = None;
        true
    }

    pub(crate) fn drag_copy_instrument(
        &mut self,
        from_x: f64,
        from_y: f64,
        to_x: f64,
        to_y: f64,
    ) -> bool {
        if self.screen != Screen::PartSetup
            || ![from_y, to_y]
                .iter()
                .all(|y| (grid::PANE_TOP..grid::PANE_BOTTOM).contains(y))
        {
            return false;
        }
        let fraction = grid::scroll_offset_fraction(self.part_editor.parts_scroll_px);
        if let Some(cards) = &self.part_editor.advanced_prepared_cards {
            let Some((from, to, area)) = grid::drag_copy_from_start(
                self.visual_layout.stage_width,
                self.part_editor.parts_first_index,
                cards.len(),
                (from_x, from_y + fraction),
                (to_x, to_y + fraction),
            ) else {
                return false;
            };
            let (source, target) = (&cards[from], cards[to].track);
            let role = source.uniform_role();
            let palette = source.color_slots().map(Some);
            self.part_editor.advanced_prepared_popup = None;
            let result = match area {
                grid::Area::Mode => role
                    .ok_or_else(|| "Rôle mixte : copie refusée".into())
                    .and_then(|r| self.edit_prepared_part(target, r)),
                grid::Area::Color => self.edit_prepared_palette(target, palette),
                _ => return false,
            };
            let ok = result.is_ok();
            self.message = result.map_or_else(|e| e, |()| "Réglage copié".into());
            return ok;
        }
        let Some(parts) = &mut self.parts else {
            return false;
        };
        let entries = parts.list();
        let Some((from_index, to_index, from_area)) = grid::drag_copy_from_start(
            self.visual_layout.stage_width,
            self.part_editor.parts_first_index,
            entries.len(),
            (from_x, from_y + fraction),
            (to_x, to_y + fraction),
        ) else {
            return false;
        };
        let (Some(&(source, role)), Some(&(target, _))) =
            (entries.get(from_index), entries.get(to_index))
        else {
            return false;
        };
        self.part_editor.parts_mode_popup = None;
        self.part_editor.parts_color_popup = None;
        let result = match from_area {
            grid::Area::Mode if parts.has_prepared_roles(source) => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "les rôles mixtes nécessitent une correspondance des pistes préparées",
            )),
            grid::Area::Mode => parts.set(target, role),
            grid::Area::Color => parts.copy_colors(source, target),
            _ => unreachable!(),
        };
        match result {
            Ok(()) => {
                self.message = if from_area == grid::Area::Mode {
                    format!("Rôle copié : {}", role.name())
                } else {
                    "Couleur copiée entre instruments".into()
                };
                if from_area == grid::Area::Mode {
                    self.refresh_part_audio();
                }
                self.refresh_parts_card_palette();
                true
            }
            Err(error) => {
                self.message = format!("Copie non sauvegardée : {error}");
                false
            }
        }
    }

    /// Avoid repainting the palette for every pointer pixel: only a change
    /// of the exact native 60x44 swatch requests a redraw.
    pub(crate) fn advanced_parts_palette_hover_at(&self, x: f64, y: f64) -> Option<(u8, u8)> {
        if self.screen != Screen::PartSetup || !(grid::PANE_TOP..grid::PANE_BOTTOM).contains(&y) {
            return None;
        }
        if self.part_editor.advanced_prepared_cards.is_some() {
            let (r, columns, color) = self.prepared_popup_geometry()?;
            return color
                .then(|| {
                    grid::color_popup_choice_columns(
                        r,
                        columns,
                        x,
                        y + grid::scroll_offset_fraction(self.part_editor.parts_scroll_px),
                    )
                })
                .flatten();
        }
        let part = self.part_editor.parts_color_popup?;
        let parts = self.parts.as_ref()?;
        let slot = parts
            .list()
            .iter()
            .skip(self.part_editor.parts_first_index)
            .take(grid::VISIBLE_WITH_PARTIAL_ROW)
            .position(|(p, _)| *p == part)?;
        let columns = self
            .part_editor
            .parts_palette_mode
            .unwrap_or(parts::NativePaletteMode::Custom)
            .columns();
        let fraction = grid::scroll_offset_fraction(self.part_editor.parts_scroll_px);
        let popup = grid::clamp_popup_to_pane(
            grid::color_picker_columns(
                self.visual_layout.stage_width,
                self.visual_layout.stage_height,
                slot,
                columns,
            ),
            fraction,
        );
        grid::color_popup_choice_columns(popup, columns, x, y + fraction)
    }

    pub(crate) fn refresh_part_audio(&self) {
        if let (Some(parts), Some(song), Some(audio)) =
            (&self.parts, &self.song, &self.audio_state.synth)
        {
            let (mut audible, mask, prepared) =
                self.project_audio(parts.audible_transport_projection(song));
            // The initial load extends the transport through the final bar
            // and tail; a role/timbre change must not shorten it.
            audible.duration = self.play_span.end();
            audio.replace_projection(audible, mask, prepared);
        }
    }
    pub(crate) fn advanced_parts_click(&mut self, x: f64, y: f64) {
        if y < 44.
            && x >= self.visual_layout.stage_width - 205.
            && self.native_source_times.is_some()
        {
            if self.part_editor.advanced_prepared_cards.is_some() {
                self.part_editor.advanced_prepared_cards = None;
            } else {
                self.part_editor.advanced_prepared_cards =
                    self.prepared_part_cards().filter(|c| !c.is_empty());
            }
            self.reset_advanced_scroll();
            return;
        }
        if self.part_editor.advanced_prepared_cards.is_some() {
            self.prepared_advanced_click(x, y);
            return;
        }
        if let Some(selected) = self.part_editor.parts_color_popup.take() {
            let all = self.parts.as_ref().map(|p| p.list()).unwrap_or_default();
            if let Some(slot) = all
                .iter()
                .skip(self.part_editor.parts_first_index)
                .take(grid::VISIBLE_WITH_PARTIAL_ROW)
                .position(|(part, _)| *part == selected)
            {
                let columns = self
                    .part_editor
                    .parts_palette_mode
                    .unwrap_or(parts::NativePaletteMode::Custom)
                    .columns();
                let r = grid::clamp_popup_to_pane(
                    grid::color_picker_columns(
                        self.visual_layout.stage_width,
                        self.visual_layout.stage_height,
                        slot,
                        columns,
                    ),
                    grid::scroll_offset_fraction(self.part_editor.parts_scroll_px),
                );
                let choice = if (grid::PANE_TOP..grid::PANE_BOTTOM).contains(&y) {
                    grid::color_popup_choice_columns(
                        r,
                        columns,
                        x,
                        y + grid::scroll_offset_fraction(self.part_editor.parts_scroll_px),
                    )
                } else {
                    None
                };
                if let Some((column, index)) = choice
                    && let Some(p) = &mut self.parts
                {
                    let value = if index == 0 { None } else { Some(index - 1) };
                    let result = match column {
                        1 | 2 => {
                            let slots = p.color_slots(selected).unwrap_or([6, 0, 1]);
                            let left = if column == 1 {
                                value.unwrap_or(0)
                            } else {
                                slots[1]
                            };
                            let right = if column == 2 {
                                value.unwrap_or(1)
                            } else {
                                slots[2]
                            };
                            p.set_hand_colors(selected, left, right)
                        }
                        _ => p.set_color_index(selected, value),
                    };
                    self.message = match result {
                        Ok(()) => "Palette de l'instrument enregistrée".into(),
                        Err(e) => format!("Couleur non sauvegardée : {e}"),
                    };
                }
            }
            self.refresh_parts_card_palette();
            return;
        }
        if let Some(selected) = self.part_editor.parts_mode_popup.take() {
            let all = self.parts.as_ref().map(|p| p.list()).unwrap_or_default();
            if let Some(slot) = all
                .iter()
                .skip(self.part_editor.parts_first_index)
                .take(grid::VISIBLE_WITH_PARTIAL_ROW)
                .position(|(part, _)| *part == selected)
            {
                let r = grid::clamp_popup_to_pane(
                    grid::role_picker(
                        self.visual_layout.stage_width,
                        self.visual_layout.stage_height,
                        slot,
                    ),
                    grid::scroll_offset_fraction(self.part_editor.parts_scroll_px),
                );
                if (grid::PANE_TOP..grid::PANE_BOTTOM).contains(&y)
                    && r.hit(
                        x,
                        y + grid::scroll_offset_fraction(self.part_editor.parts_scroll_px),
                    )
                {
                    let i = (((x - r.x) * 6. / r.w).floor() as usize).min(5);
                    let role = grid::ROLE_CHOICES[i];
                    if let Some(parts) = &mut self.parts {
                        self.message = match parts.set(selected, role) {
                            Ok(()) => format!("Rôle : {}", role.name()),
                            Err(e) => format!("Affectation impossible : {e}"),
                        };
                        // Role=Discard affects actual playback, not merely
                        // visual card coloring; apply it immediately.
                        self.refresh_part_audio();
                    }
                }
            }
            self.refresh_parts_card_palette();
            return;
        }
        if y < 44. {
            if x < 126. {
                self.screen = Screen::SongSetup;
            }
            return;
        }
        if y >= 716. {
            if (152. ..357.).contains(&x) && (723. ..761.).contains(&y) {
                self.toggle_song_percussion();
                return;
            }
            if x >= self.visual_layout.stage_width - 390.
                && x < self.visual_layout.stage_width - 180.
            {
                if let (Some(parts), Some(song)) = (&mut self.parts, &self.song) {
                    self.message = match parts.auto_colors(song) {
                        Ok(()) => "Couleurs automatiques recalculées".into(),
                        Err(e) => format!("Couleurs non sauvegardées : {e}"),
                    };
                }
            } else if x < 145. {
                if let Some(parts) = &mut self.parts {
                    self.message = match parts.reset_all() {
                        Ok(()) => "Affectations réinitialisées".into(),
                        Err(e) => format!("Réinitialisation impossible : {e}"),
                    };
                }
                self.refresh_part_audio();
            } else if x > self.visual_layout.stage_width - 152. {
                self.part_editor.parts_mode_popup = None;
                self.part_editor.parts_color_popup = None;
                let pages = self.parts.as_ref().map_or(1, |p| grid::pages(p.count()));
                if x < self.visual_layout.stage_width - 103. {
                    self.part_editor.parts_page = self.part_editor.parts_page.saturating_sub(1);
                    self.part_editor.parts_first_index =
                        self.part_editor.parts_page * grid::VISIBLE;
                    self.part_editor.parts_scroll_px =
                        (self.part_editor.parts_first_index / 2) as f64 * grid::ROW_HEIGHT;
                } else if x >= self.visual_layout.stage_width - 53. {
                    self.part_editor.parts_page = (self.part_editor.parts_page + 1).min(pages - 1);
                    self.part_editor.parts_first_index =
                        self.part_editor.parts_page * grid::VISIBLE;
                    self.part_editor.parts_scroll_px =
                        (self.part_editor.parts_first_index / 2) as f64 * grid::ROW_HEIGHT;
                }
            }
            self.refresh_parts_card_palette();
            return;
        }
        if (grid::PANE_TOP..grid::PANE_BOTTOM).contains(&y)
            && (self.visual_layout.stage_width - 13. ..self.visual_layout.stage_width - 5.)
                .contains(&x)
        {
            if let Some(next) = self
                .parts
                .as_ref()
                .and_then(|p| grid::scrollbar_click(p.count(), y))
            {
                self.part_editor.parts_scroll_px = next;
                self.part_editor.parts_first_index = grid::first_visible_at(next);
                self.part_editor.parts_page = self.part_editor.parts_first_index / grid::VISIBLE;
                self.part_editor.parts_mode_popup = None;
                self.part_editor.parts_color_popup = None;
            }
            return;
        }
        let Some((slot, area)) = grid::hit_card(
            self.visual_layout.stage_width,
            x,
            y + grid::scroll_offset_fraction(self.part_editor.parts_scroll_px),
        ) else {
            return;
        };
        let Some((part, _)) = self.parts.as_ref().and_then(|p| {
            p.list()
                .get(self.part_editor.parts_first_index + slot)
                .copied()
        }) else {
            return;
        };
        match area {
            grid::Area::Mode => {
                self.part_editor.parts_color_popup = None;
                self.part_editor.parts_mode_popup = Some(part);
            }
            grid::Area::Audible => {
                if let Some(p) = &mut self.parts {
                    self.message = match p.toggle_audible(part) {
                        Ok(()) => {
                            if p.audible(part) {
                                "Partie audible".into()
                            } else {
                                "Partie muette".into()
                            }
                        }
                        Err(e) => format!("Erreur audio : {e}"),
                    };
                }
                self.refresh_part_audio();
            }
            grid::Area::Preview => {
                let program = self
                    .parts
                    .as_ref()
                    .and_then(|p| p.program_index(part).or_else(|| p.original_program(part)))
                    .unwrap_or(0);
                self.audition_part(part, None, program);
            }
            grid::Area::Instrument => {
                let card = grid::card(self.visual_layout.stage_width, slot);
                if x < card.x + 43. {
                    self.open_timbre(part);
                } else {
                    self.open_split_setup(part);
                }
            }
            grid::Area::Color => {
                self.part_editor.parts_mode_popup = None;
                self.part_editor.parts_palette_mode = self
                    .parts
                    .as_ref()
                    .zip(self.song.as_ref())
                    .and_then(|(parts, song)| parts.native_palette_mode(part, song));
                self.part_editor.parts_color_popup = Some(part);
            }
        }
    }
    fn open_split_setup(&mut self, part: parts::Part) {
        let previous = self.parts.as_ref().and_then(|p| p.split_rule(part));
        self.part_editor.split_draft = Some(SplitDraft {
            part,
            seconds: previous
                .map_or(self.transport_clock.seconds, |r| r.from_ms as f64 / 1000.)
                .clamp(
                    0.,
                    self.song.as_ref().map_or(0., |song| song.duration.max(0.)),
                ),
            threshold: previous.map_or(self.part_editor.parts_split_pitch, |r| r.threshold),
            lower: previous.map_or(parts::Role::Left, |r| r.lower),
            upper: previous.map_or(parts::Role::Right, |r| r.upper),
            audible: self.parts.as_ref().is_none_or(|p| p.audible(part)),
            confirming: false,
            stroke: None,
        });
        self.screen = Screen::SplitSetup;
    }
    pub(crate) fn split_plot(&self) -> Option<grid::SplitPlot> {
        let draft = self.part_editor.split_draft?;
        let notes = self
            .parts
            .as_ref()
            .map_or(&[][..], |p| p.split_preview(draft.part));
        Some(grid::SplitPlot::new(
            self.visual_layout.stage_width,
            draft.threshold,
            notes.iter().map(|n| n.pitch),
        ))
    }
    pub(crate) fn draw_split_setup(&self, ctx: &Context) {
        let Some(d) = self.part_editor.split_draft else {
            return;
        };
        self.backdrop(ctx);
        self.button(ctx, 5., 3., 108., 38., "Retour", false);
        label(
            ctx,
            &format!("Piste {} - canal {}", d.part.track + 1, d.part.channel + 1),
            self.visual_layout.stage_width / 2.,
            112.,
            22.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        label(
            ctx,
            "ZONE A (graves)",
            182.,
            166.,
            16.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        label(
            ctx,
            "ZONE B (aiguës)",
            self.visual_layout.stage_width - 182.,
            166.,
            16.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        // The control groups are centered near x=250 and x=870 at y=22;
        // their order is intentionally asymmetric.
        let first = [
            parts::Role::Left,
            parts::Role::Right,
            parts::Role::Background,
            parts::Role::Discard,
        ];
        let second = [
            parts::Role::Discard,
            parts::Role::Background,
            parts::Role::Left,
            parts::Role::Right,
        ];
        for (i, role) in first.iter().enumerate() {
            let x = 158. + i as f64 * 46.;
            self.styled_window(
                ctx,
                "sunkenButton",
                x,
                3.,
                44.,
                38.,
                if *role == d.lower {
                    self.visual_layout.theme.get("buttonAccept")
                } else {
                    self.visual_layout.theme.get("buttonFace")
                },
            );
            let texture = match role {
                parts::Role::Left => "interface_part_left",
                parts::Role::Right => "interface_part_right",
                parts::Role::Background => "interface_owner_synthesia",
                _ => "fingering_remove",
            };
            self.icon(ctx, texture, x + 3., 5., 36.);
        }
        for (i, role) in second.iter().enumerate() {
            let x = self.visual_layout.stage_width - 246. + i as f64 * 46.;
            self.styled_window(
                ctx,
                "sunkenButton",
                x,
                3.,
                44.,
                38.,
                if *role == d.upper {
                    self.visual_layout.theme.get("buttonAccept")
                } else {
                    self.visual_layout.theme.get("buttonFace")
                },
            );
            let texture = match role {
                parts::Role::Left => "interface_part_left",
                parts::Role::Right => "interface_part_right",
                parts::Role::Background => "interface_owner_synthesia",
                _ => "fingering_remove",
            };
            self.icon(ctx, texture, x + 3., 5., 36.);
        }
        let apply = grid::split_apply_button(self.visual_layout.stage_width);
        self.button(
            ctx,
            apply.x,
            apply.y,
            apply.w,
            apply.h,
            "Séparer ici",
            false,
        );
        self.styled_window(
            ctx,
            "sunkenButton",
            self.visual_layout.stage_width - 47.,
            2.,
            45.,
            39.,
            self.visual_layout.theme.get("buttonFace"),
        );
        self.icon(
            ctx,
            if d.audible {
                "interface_speaker_on"
            } else {
                "interface_speaker_off"
            },
            self.visual_layout.stage_width - 43.,
            5.,
            36.,
        );
        let Some(plot) = self.split_plot() else {
            return;
        };
        let left = plot.rect.x;
        let width = plot.rect.w;
        let duration = self.song.as_ref().map_or(1., |s| s.duration.max(0.001));
        label(
            ctx,
            &format!(
                "Position {:.2} / {:.2} s - cliquez sur la frise",
                d.seconds, duration
            ),
            self.visual_layout.stage_width / 2.,
            138.,
            16.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        // Timeline reference geometry: (0,44), 1024x47.
        rect(
            ctx,
            0.,
            grid::TIMELINE_Y,
            self.visual_layout.stage_width,
            grid::TIMELINE_H,
            self.visual_layout.theme.get("buttonFace"),
        );
        rounded(
            ctx,
            grid::timeline_x(self.visual_layout.stage_width, d.seconds, duration) - 3.,
            grid::TIMELINE_Y,
            6.,
            grid::TIMELINE_H,
            2.,
            self.visual_layout.theme.get("buttonAccept"),
        );
        rect(
            ctx,
            left,
            plot.rect.y,
            width,
            plot.rect.h,
            self.visual_layout.theme.get("menuBackground"),
        );
        let row_h = plot.row_height();
        for pitch in plot.low..=plot.high {
            let key_y = plot.pitch_y(pitch);
            let black = native_split::native_black_key(pitch);
            rect(
                ctx,
                left - if black { 25. } else { 40. },
                key_y - row_h * 0.46,
                if black { 25. } else { 40. },
                row_h * 0.92,
                if black {
                    Color::rgba(0.22, 0.25, 0.30, 1.)
                } else {
                    Color::rgba(0.87, 0.90, 0.94, 1.)
                },
            );
            if pitch.is_multiple_of(12) {
                rect(
                    ctx,
                    left,
                    key_y,
                    width,
                    0.8,
                    self.visual_layout
                        .theme
                        .get("separatorLine")
                        .with_alpha(0.45),
                );
                if row_h >= 10. {
                    label(
                        ctx,
                        &crate::learning::note_name(pitch),
                        left - 22.,
                        key_y,
                        9.,
                        Color::rgba(0.1, 0.1, 0.1, 1.),
                        true,
                        false,
                    );
                }
            }
        }
        let _ = ctx.save();
        ctx.rectangle(plot.rect.x, plot.rect.y, plot.rect.w, plot.rect.h);
        ctx.clip();
        if let Some(parts) = &self.parts {
            for note in parts.split_preview(d.part) {
                let x = left + note.start / duration * width;
                let w = ((note.end - note.start) / duration * width).max(2.);
                let y = plot.pitch_y(note.pitch);
                let note_value = crate::midi::Note {
                    source_order: note.source_order,
                    track: d.part.track,
                    channel: d.part.channel,
                    pitch: note.pitch,
                    velocity: 100,
                    start: note.start,
                    end: note.end,
                };
                let role = parts
                    .preview_split_role(
                        &note_value,
                        d.seconds,
                        d.threshold,
                        d.lower,
                        d.upper,
                        d.stroke,
                    )
                    .unwrap_or(parts::Role::Unassigned);
                rect(
                    ctx,
                    x,
                    y - (row_h * 0.7).clamp(1.5, 12.) / 2.,
                    w.min(width - (x - left)).max(0.),
                    (row_h * 0.7).clamp(1.5, 12.),
                    color(role),
                );
            }
        }
        if let Some(stroke) = d.stroke {
            let x_of_time = |time: i64| left + time as f64 / (duration * 1_000_000.) * width;
            let y_of_key = |fraction: f32| plot.stored_y(fraction);
            ctx.set_source_rgba(1., 0.84, 0.2, 0.95);
            ctx.set_line_width(3.);
            ctx.move_to(x_of_time(stroke.start_us), y_of_key(stroke.start_x));
            ctx.line_to(x_of_time(stroke.end_us), y_of_key(stroke.end_x));
            let _ = ctx.stroke();
            label(
                ctx,
                "Geste spatial : affectations par note",
                self.visual_layout.stage_width / 2.,
                plot.rect.y + 13.,
                15.,
                WHITE,
                true,
                false,
            );
        }
        if d.stroke.is_none() {
            rect(
                ctx,
                left,
                plot.pitch_y(d.threshold) - row_h / 2.,
                width,
                1.5,
                self.visual_layout.theme.get("separatorLine"),
            );
            rect(
                ctx,
                left + d.seconds / duration * width,
                plot.rect.y,
                1.5,
                plot.rect.h,
                self.visual_layout.theme.get("buttonAccept"),
            );
        }
        let _ = ctx.restore();
        let [minus, plus] = grid::split_threshold_buttons(self.visual_layout.stage_width);
        self.draw_stepper(ctx, minus, true, d.threshold > 0);
        label(
            ctx,
            &format!(
                "Limite MIDI {} ({})",
                d.threshold,
                crate::learning::note_name(d.threshold)
            ),
            self.visual_layout.stage_width / 2.,
            minus.y + minus.h / 2.,
            18.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        self.draw_stepper(ctx, plus, false, d.threshold < 127);
        if d.confirming {
            self.styled_window(
                ctx,
                "tooltipWindow",
                self.visual_layout.stage_width - 332.,
                691.,
                330.,
                69.,
                self.visual_layout.theme.get("buttonFace"),
            );
            self.button(
                ctx,
                self.visual_layout.stage_width - 312.,
                701.,
                146.,
                48.,
                "Continuer",
                true,
            );
            self.button(
                ctx,
                self.visual_layout.stage_width - 154.,
                701.,
                146.,
                48.,
                "Annuler",
                false,
            );
        }
    }
    pub(crate) fn stage_native_split_drag(&mut self, start: (f64, f64), end: (f64, f64)) {
        if self.screen != Screen::SplitSetup {
            return;
        }
        let Some(mut draft) = self.part_editor.split_draft else {
            return;
        };
        let Some(song) = &self.song else {
            return;
        };
        let Some(plot) = self.split_plot() else {
            return;
        };
        if draft.confirming || song.duration <= 0. {
            return;
        }
        let to_point = |(x, y): (f64, f64)| {
            if !x.is_finite() || !y.is_finite() || !plot.contains(x, y) {
                return None;
            }
            let time_us = ((x - plot.rect.x) / plot.rect.w * song.duration * 1_000_000.).round();
            // The on-screen ordinate and saved gesture share the same direction.
            let key = (plot.ordinate_at(y) * 1000.).round() / 1000.;
            Some((time_us as i64, key))
        };
        let (Some((start_us, start_x)), Some((end_us, end_x))) = (to_point(start), to_point(end))
        else {
            return;
        };
        let stroke = native_split::NativeStroke {
            start_us,
            end_us,
            start_x,
            end_x,
        };
        if !stroke.valid() {
            self.message = "Geste trop court : 350 ms minimum".into();
            return;
        }
        draft.stroke = Some(stroke);
        self.part_editor.split_draft = Some(draft);
        self.message = "Séparation spatiale prête : « Séparer ici » pour valider".into();
    }

    pub(crate) fn split_setup_click(&mut self, x: f64, y: f64) {
        if y < 44. && x < 126. {
            self.part_editor.split_draft = None;
            self.screen = Screen::PartSetup;
            return;
        }
        let Some(mut d) = self.part_editor.split_draft else {
            return;
        };
        if d.confirming || y >= 701. {
            match grid::split_decision_hit(self.visual_layout.stage_width, d.confirming, x, y) {
                Some(grid::SplitDecisionButton::Cancel) => {
                    // Native cancel dismisses splitDecision, but back/Escape
                    // is a separate command that abandons the editor draft.
                    d.confirming = false;
                    self.part_editor.split_draft = Some(d);
                }
                Some(grid::SplitDecisionButton::Accept) => {
                    if let Some(parts) = &mut self.parts {
                        let result = if let Some(stroke) = d.stroke {
                            parts.paint_native_stroke(d.part, stroke, d.lower, d.upper, d.audible)
                        } else {
                            parts.split_with_roles_and_audible(
                                d.part,
                                d.seconds,
                                d.threshold,
                                d.lower,
                                d.upper,
                                d.audible,
                            )
                        };
                        match result {
                            Ok(()) => {
                                // Native accept does not call back-navigation.
                                d.confirming = false;
                                d.stroke = None;
                                self.part_editor.split_draft = Some(d);
                                self.message = "Séparation enregistrée".into();
                                self.refresh_parts_card_palette();
                                self.refresh_part_audio();
                            }
                            Err(e) => self.message = format!("Enregistrement impossible : {e}"),
                        }
                    }
                }
                None => {}
            }
            return;
        }
        if (2. ..44.).contains(&y) {
            let a = [
                parts::Role::Left,
                parts::Role::Right,
                parts::Role::Background,
                parts::Role::Discard,
            ];
            let b = [
                parts::Role::Discard,
                parts::Role::Background,
                parts::Role::Left,
                parts::Role::Right,
            ];
            for i in 0..4 {
                if hit(x, y, 158. + i as f64 * 46., 3., 44., 38.) {
                    d.lower = a[i];
                }
                if hit(
                    x,
                    y,
                    self.visual_layout.stage_width - 246. + i as f64 * 46.,
                    3.,
                    44.,
                    38.,
                ) {
                    d.upper = b[i];
                }
            }
            if grid::split_apply_button(self.visual_layout.stage_width).hit(x, y) {
                d.confirming = !d.confirming;
            }
            if hit(x, y, self.visual_layout.stage_width - 47., 2., 45., 39.) {
                d.audible = !d.audible;
                self.message = "Audibilité en attente de validation".into();
            }
        } else if (grid::TIMELINE_Y..grid::TIMELINE_Y + grid::TIMELINE_H).contains(&y) {
            let duration = self.song.as_ref().map_or(0., |s| s.duration);
            if let Some(seconds) =
                grid::timeline_seconds(self.visual_layout.stage_width, x, duration)
            {
                d.seconds = seconds;
                d.stroke = None;
            }
        } else if grid::split_threshold_buttons(self.visual_layout.stage_width)[0].hit(x, y) {
            d.threshold = d.threshold.saturating_sub(1);
            d.stroke = None;
        } else if grid::split_threshold_buttons(self.visual_layout.stage_width)[1].hit(x, y) {
            d.threshold = d.threshold.saturating_add(1).min(127);
            d.stroke = None;
        }
        self.part_editor.split_draft = Some(d);
    }
}
#[cfg(test)]
mod part_title_tests {
    use super::*;
    fn empty_song() -> crate::midi::Song {
        crate::midi::Song {
            name: String::new(),
            metadata: Vec::new(),
            notes: Vec::new(),
            commands: Vec::new(),
            duration: 0.,
            ppq: 96,
            tracks: 1,
        }
    }
    fn song_with(name: Option<&str>, instrument: Option<&str>) -> crate::midi::Song {
        let mut song = empty_song();
        song.metadata.push(crate::midi::TrackMetadata {
            track: 3,
            track_name: name.map(str::to_string),
            instrument_name: instrument.map(str::to_string),
            ..Default::default()
        });
        song
    }
    #[test]
    fn a_named_part_shows_its_name_and_falls_back_to_track_and_channel() {
        let part = crate::parts::Part {
            track: 3,
            channel: 1,
        };
        assert_eq!(
            part_title(&song_with(Some("Violon"), None), part),
            "Violon - Piste 4"
        );
        assert_eq!(
            part_title(&song_with(None, Some("Cello")), part),
            "Cello - Piste 4"
        );
        assert_eq!(
            part_title(&song_with(Some("   "), None), part),
            "Piste 4 / Canal 2"
        );
        assert_eq!(part_title(&empty_song(), part), default_part_title(part));
    }
}
#[cfg(test)]
mod original_palette_tests {
    use super::*;
    #[test]
    fn both_native_palette_tables_match_original_rgba_bytes() {
        let base = [
            [0xae, 0x6b, 0x37],
            [0x11, 0x9d, 0x56],
            [0x00, 0x79, 0xf5],
            [0x38, 0xd0, 0xe2],
            [0x8d, 0x70, 0x8a],
            [0x46, 0x46, 0xe9],
            [0x78, 0x78, 0x78],
            [0x50, 0x50, 0x50],
        ];
        let hover = [
            [0xcf, 0xaa, 0x87],
            [0x5c, 0xe5, 0xa1],
            [0x3e, 0xaf, 0xfc],
            [0x57, 0xeb, 0xfc],
            [0xd0, 0x91, 0xcb],
            [0x78, 0x78, 0xee],
            [0x78, 0x78, 0x78],
            [0x50, 0x50, 0x50],
        ];
        for (hovered, expected) in [(false, base), (true, hover)] {
            for (index, rgb) in expected.into_iter().enumerate() {
                let c = native_palette(index as u8, hovered);
                assert_eq!(
                    [
                        (c.r * 255.).round() as u8,
                        (c.g * 255.).round() as u8,
                        (c.b * 255.).round() as u8
                    ],
                    rgb,
                    "original swatch {index}, hovered={hovered}"
                );
                assert_eq!(c.a, 1.);
            }
        }
        let last = native_palette(7, false);
        let extra = native_palette(u8::MAX, false);
        assert_eq!((last.r, last.g, last.b), (extra.r, extra.g, extra.b));
    }
}

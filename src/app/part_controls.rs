// SPDX-License-Identifier: AGPL-3.0-only
//! Part preparation, editing and overlay interaction.

use super::Color;
use super::State;
use super::WHITE;
use super::hit;
use super::label;
use super::rect;
use super::rounded;
use crate::advanced_parts_screen;
use crate::parts;
use gtk4::cairo::Context;
use std::collections::BTreeMap;

impl State {
    /// Player's instrument/hand assignment editor, backed by OPART1.
    /// Both drawing and pointer targets use the same 12-row page geometry.
    pub(crate) fn paint_parts(&self, ctx: &Context) {
        if !self.part_editor.parts_overlay {
            return;
        }
        let x = (self.visual_layout.stage_width - 824.) / 2.;
        let y = 95.;
        rounded(
            ctx,
            x,
            y,
            824.,
            565.,
            9.,
            Color::rgba(0.03, 0.06, 0.12, 0.96),
        );
        self.styled_window(
            ctx,
            "tooltipWindow",
            x + 3.,
            y + 3.,
            818.,
            559.,
            self.visual_layout.theme.get("buttonFace"),
        );
        label(
            ctx,
            "Mains / Couleurs / Instruments",
            x + 412.,
            y + 28.,
            22.,
            WHITE,
            true,
            false,
        );
        label(
            ctx,
            "P : fermer | Ctrl+F1 : changer de main | Attribuez chaque instrument explicitement",
            x + 412.,
            y + 53.,
            14.,
            WHITE,
            false,
            false,
        );
        for (i, hand) in [parts::Hand::Both, parts::Hand::Left, parts::Hand::Right]
            .iter()
            .enumerate()
        {
            let bx = x + 240. + i as f64 * 123.;
            rounded(
                ctx,
                bx,
                y + 67.,
                119.,
                34.,
                5.,
                if *hand == self.practice_hand {
                    self.visual_layout.theme.get("buttonAccept")
                } else {
                    self.visual_layout.theme.get("buttonFace")
                },
            );
            label(ctx, hand.name(), bx + 59., y + 87., 16., WHITE, true, false);
        }
        self.button(
            ctx,
            x + 8.,
            y + 67.,
            215.,
            34.,
            if self.part_editor.parts_prepared_cards.is_some() {
                "Pistes source"
            } else {
                "Pistes préparées"
            },
            self.part_editor.parts_prepared_cards.is_some(),
        );
        if let Some(cards) = &self.part_editor.parts_prepared_cards {
            for (i, card) in cards
                .iter()
                .skip(self.part_editor.parts_page * 12)
                .take(12)
                .enumerate()
            {
                let cy = y + 112. + i as f64 * 29.;
                let uniform = card.uniform_role();
                if self.part_editor.parts_prepared_selected == Some(card.track) {
                    rounded(
                        ctx,
                        x + 8.,
                        cy,
                        225.,
                        26.,
                        3.,
                        self.visual_layout.theme.get("buttonAccept"),
                    );
                }
                if let Some(color) = card.color {
                    rect(
                        ctx,
                        x + 8.,
                        cy,
                        5.,
                        26.,
                        advanced_parts_screen::palette(color),
                    );
                }

                label(
                    ctx,
                    &format!(
                        "Prép. {} - src {}/{}{}",
                        u32::from(card.track) + 1,
                        u32::from(card.raw.track) + 1,
                        card.raw.channel + 1,
                        if uniform.is_none() { " *" } else { "" }
                    ),
                    x + 16.,
                    cy + 18.,
                    14.,
                    WHITE,
                    false,
                    false,
                );
                self.button(
                    ctx,
                    x + 237.,
                    cy,
                    66.,
                    26.,
                    match (card.source_muted, card.muted) {
                        (true, true) => "M + S",
                        (true, false) => "Src muet",
                        (false, true) => "Muet",
                        (false, false) => "Son",
                    },
                    !card.muted && !card.source_muted,
                );
                for (col, &role) in parts::Role::OPTIONS.iter().enumerate() {
                    let bx = x + 310. + col as f64 * 81.;
                    let caption = match role {
                        parts::Role::Unassigned => "?",
                        parts::Role::Left => "Gauche",
                        parts::Role::Right => "Droite",
                        parts::Role::Both => "Deux",
                        parts::Role::Background => "Fond",
                        parts::Role::Discard => "Ignorer",
                    };
                    self.button(ctx, bx, cy, 78., 26., caption, uniform == Some(role));
                }
            }
            let pages = cards.len().div_ceil(12).max(1);
            label(
                ctx,
                &format!(
                    "Page {} / {} - {} pistes préparées",
                    self.part_editor.parts_page + 1,
                    pages,
                    cards.len()
                ),
                x + 385.,
                y + 546.,
                15.,
                WHITE,
                false,
                false,
            );
            if let Some(card) = cards
                .iter()
                .find(|c| Some(c.track) == self.part_editor.parts_prepared_selected)
            {
                let program = card
                    .program
                    .or(card.source_program)
                    .unwrap_or(card.original_program);
                self.button(ctx, x + 8., y + 473., 36., 32., "-", false);
                self.button(
                    ctx,
                    x + 47.,
                    y + 473.,
                    200.,
                    32.,
                    &format!(
                        "{} · {}",
                        u16::from(program) + 1,
                        self.visual_layout
                            .theme
                            .catalog
                            .locale
                            .program(usize::from(program))
                    ),
                    card.program.is_some(),
                );
                self.button(ctx, x + 250., y + 473., 36., 32., "+", false);
                self.button(ctx, x + 290., y + 473., 85., 32., "Source", false);
                for color in 0..7u8 {
                    let bx = x + 385. + f64::from(color) * 43.;
                    rounded(
                        ctx,
                        bx,
                        y + 473.,
                        39.,
                        32.,
                        3.,
                        advanced_parts_screen::palette(color),
                    );
                    if card.color == Some(color) {
                        label(ctx, "✓", bx + 19., y + 495., 18., WHITE, true, false);
                    }
                }
                self.button(ctx, x + 688., y + 473., 125., 32., "Couleur source", false);
            } else {
                label(
                    ctx,
                    "Sélectionnez une piste à gauche pour régler son timbre et sa couleur.",
                    x + 412.,
                    y + 495.,
                    13.,
                    WHITE,
                    false,
                    false,
                );
            }
            if pages > 1 {
                self.button(ctx, x + 655., y + 519., 55., 32., "<", false);
                self.button(ctx, x + 716., y + 519., 55., 32., ">", false);
            }
            return;
        }
        let Some(parts) = &self.parts else {
            return;
        };
        let all = parts.list();
        for (i, (part, role)) in all
            .iter()
            .skip(self.part_editor.parts_page * 12)
            .take(12)
            .enumerate()
        {
            let cy = y + 112. + i as f64 * 29.;
            if self.part_editor.parts_selected == Some(*part) {
                rounded(
                    ctx,
                    x + 8.,
                    cy,
                    297.,
                    26.,
                    3.,
                    self.visual_layout.theme.get("buttonAccept"),
                );
            }
            label(
                ctx,
                &format!(
                    "Piste {} / Canal {}{}",
                    part.track + 1,
                    part.channel + 1,
                    if parts.has_prepared_roles(*part) {
                        " (mixte)"
                    } else {
                        ""
                    }
                ),
                x + 16.,
                cy + 18.,
                14.,
                WHITE,
                false,
                false,
            );
            for (col, choice) in parts::Role::OPTIONS.iter().enumerate() {
                let bx = x + 310. + col as f64 * 81.;
                rounded(
                    ctx,
                    bx,
                    cy,
                    78.,
                    26.,
                    3.,
                    if choice == role && !parts.has_prepared_roles(*part) {
                        self.visual_layout.theme.get("buttonAccept")
                    } else {
                        self.visual_layout.theme.get("buttonFace")
                    },
                );
                let caption = match choice {
                    parts::Role::Unassigned => "?",
                    parts::Role::Left => "Gauche",
                    parts::Role::Right => "Droite",
                    parts::Role::Both => "Deux",
                    parts::Role::Background => "Fond",
                    parts::Role::Discard => "Ignorer",
                };
                label(ctx, caption, bx + 39., cy + 17., 12., WHITE, true, false);
            }
        }
        let pages = all.len().div_ceil(12).max(1);
        label(
            ctx,
            &format!(
                "Page {} / {} - {} instruments",
                self.part_editor.parts_page + 1,
                pages,
                parts.count()
            ),
            x + 385.,
            y + 546.,
            15.,
            WHITE,
            false,
            false,
        );
        if pages > 1 {
            self.button(ctx, x + 655., y + 519., 55., 32., "<", false);
            self.button(ctx, x + 716., y + 519., 55., 32., ">", false);
        }
        let selection = self
            .part_editor
            .parts_selected
            .and_then(|p| parts.role(p).map(|_| p));
        if let Some(part) = selection {
            self.button(ctx, x + 13., y + 473., 36., 32., "-", false);
            self.button(
                ctx,
                x + 52.,
                y + 473.,
                104.,
                32.,
                &format!("MIDI {}", self.part_editor.parts_split_pitch),
                false,
            );
            self.button(ctx, x + 159., y + 473., 36., 32., "+", false);
            self.button(ctx, x + 201., y + 473., 178., 32., "Fractionner ici", true);
            self.button(
                ctx,
                x + 384.,
                y + 473.,
                173.,
                32.,
                "Effacer fraction",
                false,
            );
            if let Some(rule) = parts.split_rule(part) {
                label(
                    ctx,
                    &format!(
                        "Fraction : dès {:.2}s, G <= {}, D > {}",
                        rule.from_ms as f64 / 1000.,
                        rule.threshold,
                        rule.threshold
                    ),
                    x + 406.,
                    y + 524.,
                    14.,
                    WHITE,
                    false,
                    false,
                );
            } else {
                label(
                    ctx,
                    &format!(
                        "Position : {:.2}s - limite G/D MIDI {}",
                        self.transport_clock.seconds, self.part_editor.parts_split_pitch
                    ),
                    x + 400.,
                    y + 524.,
                    14.,
                    WHITE,
                    false,
                    false,
                );
            }
        } else {
            label(
                ctx,
                "Cliquez sur une piste à gauche pour régler son fractionnement",
                x + 405.,
                y + 495.,
                15.,
                WHITE,
                false,
                false,
            );
        }
    }
    pub(crate) fn prepared_part_cards(&self) -> Option<Vec<parts::PreparedCard>> {
        self.parts
            .as_ref()?
            .prepared_cards(self.song.as_ref()?, self.native_source_times.as_ref()?)
    }
    pub(crate) fn edit_prepared_part(
        &mut self,
        track: u16,
        role: parts::Role,
    ) -> Result<(), String> {
        if self.practice_session.lesson.is_some()
            || self.practice_session.rhythm.is_some()
            || self.practice_session.pending_lesson_score.is_some()
            || self.practice_session.pending_rhythm_score.is_some()
        {
            return Err("Quittez l'exercice avant de modifier ses instruments".into());
        }
        let (Some(parts), Some(song), Some(times)) =
            (&mut self.parts, &self.song, &self.native_source_times)
        else {
            return Err("Aucune projection de pistes préparées vérifiée".into());
        };
        parts
            .set_prepared_role(song, times, track, role)
            .map_err(|e| format!("Affectation impossible : {e}"))?;
        self.refresh_parts_card_palette();
        self.refresh_part_audio();
        Ok(())
    }
    pub(crate) fn edit_prepared_audible(
        &mut self,
        track: u16,
        audible: bool,
    ) -> Result<(), String> {
        if self.practice_session.lesson.is_some()
            || self.practice_session.rhythm.is_some()
            || self.practice_session.pending_lesson_score.is_some()
            || self.practice_session.pending_rhythm_score.is_some()
        {
            return Err("Quittez l'exercice avant de modifier ses instruments".into());
        }
        let (Some(parts), Some(song), Some(times)) =
            (&mut self.parts, &self.song, &self.native_source_times)
        else {
            return Err("Aucune projection de pistes préparées vérifiée".into());
        };
        parts
            .set_prepared_audible(song, times, track, audible)
            .map_err(|e| format!("Sourdine impossible : {e}"))?;
        self.refresh_parts_card_palette();
        self.refresh_part_audio();
        Ok(())
    }
    pub(crate) fn edit_prepared_override(
        &mut self,
        track: u16,
        value: Option<u8>,
        program: bool,
    ) -> Result<(), String> {
        if self.practice_session.lesson.is_some()
            || self.practice_session.rhythm.is_some()
            || self.practice_session.pending_lesson_score.is_some()
            || self.practice_session.pending_rhythm_score.is_some()
        {
            return Err("Quittez l'exercice avant de modifier ses instruments".into());
        }
        let (Some(parts), Some(song), Some(times)) =
            (&mut self.parts, &self.song, &self.native_source_times)
        else {
            return Err("Aucune projection de pistes préparées vérifiée".into());
        };
        parts
            .set_prepared_override(song, times, track, value, program)
            .map_err(|e| format!("Modification impossible : {e}"))?;
        self.refresh_parts_card_palette();
        if program {
            self.refresh_part_audio();
        }
        Ok(())
    }
    pub(crate) fn edit_prepared_hand_color(
        &mut self,
        track: u16,
        hand: u8,
        value: Option<u8>,
    ) -> Result<(), String> {
        if self.practice_session.lesson.is_some()
            || self.practice_session.rhythm.is_some()
            || self.practice_session.pending_lesson_score.is_some()
            || self.practice_session.pending_rhythm_score.is_some()
        {
            return Err("Quittez l'exercice avant de modifier ses instruments".into());
        }
        let (Some(parts), Some(song), Some(times)) =
            (&mut self.parts, &self.song, &self.native_source_times)
        else {
            return Err("Aucune projection vérifiée".into());
        };
        parts
            .set_prepared_hand_color(song, times, track, hand, value)
            .map_err(|e| e.to_string())?;
        self.refresh_parts_card_palette();
        Ok(())
    }
    pub(crate) fn edit_prepared_palette(
        &mut self,
        track: u16,
        values: [Option<u8>; 3],
    ) -> Result<(), String> {
        if self.practice_session.lesson.is_some()
            || self.practice_session.rhythm.is_some()
            || self.practice_session.pending_lesson_score.is_some()
            || self.practice_session.pending_rhythm_score.is_some()
        {
            return Err("Quittez l'exercice avant de modifier ses instruments".into());
        }
        let (Some(parts), Some(song), Some(times)) =
            (&mut self.parts, &self.song, &self.native_source_times)
        else {
            return Err("Aucune projection vérifiée".into());
        };
        parts
            .set_prepared_palette(song, times, track, values)
            .map_err(|e| e.to_string())?;
        self.refresh_parts_card_palette();
        Ok(())
    }
    pub(crate) fn parts_click(&mut self, x: f64, y: f64) -> bool {
        if !self.part_editor.parts_overlay {
            return false;
        }
        let ox = (self.visual_layout.stage_width - 824.) / 2.;
        let oy = 95.;
        if !hit(x, y, ox, oy, 824., 565.) {
            self.part_editor.parts_overlay = false;
            return true;
        }
        if hit(x, y, ox + 8., oy + 67., 215., 34.) {
            if self.part_editor.parts_prepared_cards.is_some() {
                self.part_editor.parts_prepared_cards = None;
                self.part_editor.parts_prepared_selected = None;
            } else {
                self.part_editor.parts_prepared_cards = self.prepared_part_cards();
                if self.part_editor.parts_prepared_cards.is_none() {
                    self.message = "Aucune projection de pistes préparées vérifiée".into();
                }
            }
            self.part_editor.parts_page = 0;
            self.part_editor.parts_selected = None;
            return true;
        }
        if (oy + 67. ..oy + 101.).contains(&y) {
            for (i, hand) in [parts::Hand::Both, parts::Hand::Left, parts::Hand::Right]
                .iter()
                .enumerate()
            {
                if hit(x, y, ox + 240. + i as f64 * 123., oy + 67., 119., 34.) {
                    self.change_practice_hand(*hand);
                    return true;
                }
            }
        }
        if let Some(cards) = &self.part_editor.parts_prepared_cards {
            if (oy + 473. ..oy + 505.).contains(&y) {
                if let Some(card) = cards
                    .iter()
                    .find(|c| Some(c.track) == self.part_editor.parts_prepared_selected)
                {
                    let track = card.track;
                    let program = card
                        .program
                        .or(card.source_program)
                        .unwrap_or(card.original_program);
                    let edit = if hit(x, y, ox + 8., oy + 473., 36., 32.) {
                        Some((Some(program.saturating_sub(1)), true))
                    } else if hit(x, y, ox + 250., oy + 473., 36., 32.) {
                        Some((Some(program.saturating_add(1).min(127)), true))
                    } else if hit(x, y, ox + 290., oy + 473., 85., 32.) {
                        Some((None, true))
                    } else if hit(x, y, ox + 688., oy + 473., 125., 32.) {
                        Some((None, false))
                    } else {
                        (0..7u8)
                            .find(|&i| {
                                hit(x, y, ox + 385. + f64::from(i) * 43., oy + 473., 39., 32.)
                            })
                            .map(|i| (Some(i), false))
                    };
                    if let Some((value, program)) = edit {
                        self.message = match self.edit_prepared_override(track, value, program) {
                            Ok(()) => "Piste préparée : réglage enregistré".into(),
                            Err(e) => e,
                        };
                    }
                }
                return true;
            }
            let pages = cards.len().div_ceil(12).max(1);
            if pages > 1 && (oy + 519. ..oy + 551.).contains(&y) {
                if hit(x, y, ox + 655., oy + 519., 55., 32.) {
                    self.part_editor.parts_page = self.part_editor.parts_page.saturating_sub(1);
                } else if hit(x, y, ox + 716., oy + 519., 55., 32.) {
                    self.part_editor.parts_page = (self.part_editor.parts_page + 1).min(pages - 1);
                }
                return true;
            }
            for (i, card) in cards
                .iter()
                .skip(self.part_editor.parts_page * 12)
                .take(12)
                .enumerate()
            {
                let cy = oy + 112. + i as f64 * 29.;
                if hit(x, y, ox + 8., cy, 225., 26.) {
                    self.part_editor.parts_prepared_selected = Some(card.track);
                    return true;
                }

                if hit(x, y, ox + 237., cy, 66., 26.) {
                    let (track, audible) = (card.track, card.muted);
                    self.message = match self.edit_prepared_audible(track, audible) {
                        Ok(()) => format!(
                            "Piste préparée {} : {}",
                            u32::from(track) + 1,
                            if audible { "son activé" } else { "muette" }
                        ),
                        Err(e) => e,
                    };
                    return true;
                }
                for (col, &role) in parts::Role::OPTIONS.iter().enumerate() {
                    if hit(x, y, ox + 310. + col as f64 * 81., cy, 78., 26.) {
                        let track = card.track;
                        self.message = match self.edit_prepared_part(track, role) {
                            Ok(()) => {
                                format!("Piste préparée {} : {}", u32::from(track) + 1, role.name())
                            }
                            Err(e) => e,
                        };
                        return true;
                    }
                }
            }
            return true;
        }
        let all = self.parts.as_ref().map(|p| p.list()).unwrap_or_default();
        let pages = all.len().div_ceil(12).max(1);
        if pages > 1 && (oy + 519. ..oy + 551.).contains(&y) {
            if hit(x, y, ox + 655., oy + 519., 55., 32.) {
                self.part_editor.parts_page = self.part_editor.parts_page.saturating_sub(1);
            } else if hit(x, y, ox + 716., oy + 519., 55., 32.) {
                self.part_editor.parts_page = (self.part_editor.parts_page + 1).min(pages - 1);
            }
            return true;
        }
        if self.practice_session.lesson.is_some() || self.practice_session.rhythm.is_some() {
            self.message = "Quittez l'exercice avant de modifier ses instruments".into();
            return true;
        }
        if (oy + 473. ..oy + 505.).contains(&y) {
            if let Some(part) = self.part_editor.parts_selected {
                if hit(x, y, ox + 13., oy + 473., 36., 32.) {
                    self.part_editor.parts_split_pitch =
                        self.part_editor.parts_split_pitch.saturating_sub(1);
                } else if hit(x, y, ox + 159., oy + 473., 36., 32.) {
                    self.part_editor.parts_split_pitch = self
                        .part_editor
                        .parts_split_pitch
                        .saturating_add(1)
                        .min(127);
                } else if hit(x, y, ox + 201., oy + 473., 178., 32.) {
                    let song_time = self.song_time();
                    if let Some(parts) = &mut self.parts {
                        let result =
                            parts.split_from(part, song_time, self.part_editor.parts_split_pitch);
                        let changed = result.is_ok();
                        self.message = match result {
                            Ok(()) => format!(
                                "Fraction à {:.2}s : G jusqu'à {}, D au-dessus",
                                song_time, self.part_editor.parts_split_pitch
                            ),
                            Err(e) => format!("Fraction non enregistrée : {e}"),
                        };
                        if changed {
                            self.refresh_part_audio();
                            self.refresh_parts_card_palette();
                        }
                    }
                } else if hit(x, y, ox + 384., oy + 473., 173., 32.)
                    && let Some(parts) = &mut self.parts
                {
                    let result = parts.clear_split(part);
                    let changed = result.is_ok();
                    self.message = match result {
                        Ok(()) => "Fraction effacée".into(),
                        Err(e) => format!("Impossible d'effacer la fraction : {e}"),
                    };
                    if changed {
                        self.refresh_part_audio();
                        self.refresh_parts_card_palette();
                    }
                }
            }
            return true;
        }
        for (i, (part, _)) in all
            .iter()
            .skip(self.part_editor.parts_page * 12)
            .take(12)
            .enumerate()
        {
            let cy = oy + 112. + i as f64 * 29.;
            if hit(x, y, ox + 8., cy, 297., 26.) {
                self.part_editor.parts_selected = Some(*part);
                if let Some(rule) = self.parts.as_ref().and_then(|p| p.split_rule(*part)) {
                    self.part_editor.parts_split_pitch = rule.threshold;
                }
                return true;
            }
            for (j, role) in parts::Role::OPTIONS.iter().enumerate() {
                if hit(x, y, ox + 310. + j as f64 * 81., cy, 78., 26.) {
                    if let Some(assignments) = &mut self.parts {
                        let result = assignments.set(*part, *role);
                        let changed = result.is_ok();
                        self.message = match result {
                            Ok(()) => format!(
                                "Piste {} / canal {} : {}",
                                part.track + 1,
                                part.channel + 1,
                                role.name()
                            ),
                            Err(err) => format!("Attribution non sauvegardée : {err}"),
                        };
                        if changed {
                            self.refresh_part_audio();
                            self.refresh_parts_card_palette();
                        }
                    }
                    return true;
                }
            }
        }
        true
    }
}

pub(crate) struct PartEditorState {
    pub(crate) parts_card_palettes: BTreeMap<parts::Part, parts::NativeCardPalette>,
    pub(crate) parts_overlay: bool,
    pub(crate) parts_prepared_cards: Option<Vec<parts::PreparedCard>>,
    pub(crate) parts_prepared_selected: Option<u16>,
    pub(crate) advanced_prepared_cards: Option<Vec<parts::PreparedCard>>,
    pub(crate) part_preview_selection: Option<(parts::Part, Option<u16>)>,
    pub(crate) part_preview_visible: bool,
    pub(crate) advanced_prepared_popup: Option<(u16, bool)>,
    pub(crate) timbre_prepared: Option<u16>,
    pub(crate) parts_page: usize,
    /// First visible instrument in the advanced editor (row-based scrolling).
    pub(crate) parts_first_index: usize,
    /// Absolute sub-row pixel scroll offset of the native-style instrument pane.
    pub(crate) parts_scroll_px: f64,
    pub(crate) parts_selected: Option<parts::Part>,
    pub(crate) parts_split_pitch: u8,
    pub(crate) parts_mode_popup: Option<parts::Part>,
    pub(crate) parts_color_popup: Option<parts::Part>,
    pub(crate) parts_palette_mode: Option<parts::NativePaletteMode>,
    pub(crate) parts_palette_hover: Option<(u8, u8)>,
    pub(crate) parts_scroll_hover: bool,
    pub(crate) timbre_selected: Option<parts::Part>,
    pub(crate) timbre_volume_drag: Option<u8>,
    pub(crate) global_timbre_picker: bool,
    pub(crate) timbre_page: usize,
    pub(crate) split_draft: Option<advanced_parts_screen::SplitDraft>,
}

impl PartEditorState {
    pub(super) fn new() -> Self {
        Self {
            parts_overlay: false,
            parts_prepared_cards: None,
            parts_prepared_selected: None,
            advanced_prepared_cards: None,
            part_preview_selection: None,
            part_preview_visible: false,
            advanced_prepared_popup: None,
            timbre_prepared: None,
            parts_card_palettes: BTreeMap::new(),
            parts_page: 0,
            parts_first_index: 0,
            parts_scroll_px: 0.,
            parts_selected: None,
            parts_split_pitch: 60,
            parts_mode_popup: None,
            parts_color_popup: None,
            parts_palette_mode: None,
            parts_palette_hover: None,
            parts_scroll_hover: false,
            timbre_selected: None,
            timbre_volume_drag: None,
            global_timbre_picker: false,
            timbre_page: 0,
            split_draft: None,
        }
    }
}

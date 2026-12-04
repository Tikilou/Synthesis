// SPDX-License-Identifier: AGPL-3.0-only
//! Fingering editing, hit testing and overlay.

use super::Color;
use super::State;
use super::UI_H;
use super::WHITE;
use super::black;
use super::expand_piano_range;
use super::hit;
use super::label;
use super::rounded;
use super::white_before;
use crate::falling_geometry;
use crate::fingering;
use crate::layout;
use crate::midi;
use crate::note_visuals;
use gtk4::cairo::Context;

impl State {
    /// Finger buttons and hit targets share the same source of geometry.
    /// The panel stays anchored above the piano in tall and wide viewports.
    pub(crate) fn finger_targets(&self) -> [(layout::Rect, fingering::Finger); 10] {
        std::array::from_fn(|i| {
            let hand = (i / 5) as u8;
            let finger = if hand == 0 {
                5 - (i % 5) as u8
            } else {
                1 + (i % 5) as u8
            };
            let x = self.visual_layout.stage_width - 395.
                + 20.
                + (i / 5) as f64 * 190.
                + (i % 5) as f64 * 32.;
            (
                layout::Rect {
                    x,
                    y: self.visual_layout.stage_height - UI_H + 481.,
                    w: 30.,
                    h: 46.,
                },
                fingering::Finger {
                    hand,
                    number: finger,
                },
            )
        })
    }
    pub(crate) fn finger_target_at(&self, x: f64, y: f64) -> Option<fingering::Finger> {
        self.finger_targets()
            .into_iter()
            .find_map(|(rect, finger)| rect.hit(x, y).then_some(finger))
    }
    /// Identical note rectangles to those rendered in the falling-note layer.
    pub(crate) fn falling_note_at(&self, x: f64, y: f64) -> Option<fingering::NoteId> {
        // The editor is above the falling notes. A click on a slot or
        // finger must not select the note underneath via GestureDrag.
        if self.fingering_state.finger_edit
            && hit(
                x,
                y,
                self.visual_layout.stage_width - 399.,
                self.visual_layout.stage_height - UI_H + 433.,
                389.,
                110.,
            )
        {
            return None;
        }
        if !self.falling_notes
            || self.free_session.free_play
            || self
                .sheet_view()
                .is_some_and(|view| !view.mixed || y < view.bottom())
        {
            return None;
        }
        let song = self.song.as_ref()?;
        let index = self.visible_notes.as_ref()?;
        let (base_low, base_high) = self.note_range();
        let (low, high) = expand_piano_range(base_low, base_high, self.visual_layout.stage_width);
        let geometry = self.piano_geometry(low, high);
        let ww = geometry.white_width;
        let extra = (self.visual_layout.stage_height - UI_H).max(0.);
        let projection = falling_geometry::Projection {
            low,
            high,
            first_white: geometry.first_white,
            origin_x: geometry.origin,
            white_width: ww,
            seconds: self.transport_clock.seconds,
            extra_y: extra,
            scale: self.falling_scale,
        };
        let cinematic = self.cinema_requested() && self.cinema.borrow().ready();
        let bounds = if cinematic {
            self.cinematic_bounds(projection)
        } else {
            projection.bounds(false, falling_geometry::TOP)
        };
        if !(bounds.top..bounds.bottom).contains(&y) {
            return None;
        }
        let mut found = None;
        index.visit_timed(
            song,
            self.transport_clock.seconds,
            if cinematic {
                projection.horizon_for(bounds)
            } else {
                projection.horizon()
            },
            |note, (start, end)| {
                if note_visuals::shade(self.parts.as_ref(), note, false).is_none() {
                    return;
                }
                let geometry_note = midi::Note {
                    start,
                    end,
                    ..note.clone()
                };
                let rect = if cinematic {
                    projection
                        .project_in(&geometry_note, white_before, black, bounds)
                        .map(|r| r.visible)
                } else {
                    projection.project(&geometry_note, white_before, black)
                };
                if rect.is_some_and(|r| r.hit(x, y)) {
                    found = Some(fingering::NoteId::from_note(note));
                }
            },
        );
        found
    }
    pub(crate) fn finger_slot_controls(&self) -> [layout::Rect; 4] {
        let x = self.visual_layout.stage_width - 389.;
        let y = self.visual_layout.stage_height - UI_H + 433. + 89.;
        std::array::from_fn(|i| layout::Rect {
            x: x + 27. * i as f64,
            y,
            w: 25.,
            h: 18.,
        })
    }
    pub(crate) fn finger_slot_action(&mut self, index: usize) {
        let (Some(note), Some(store)) = (
            self.fingering_state.finger_selected,
            &mut self.fingering_state.finger_assignments,
        ) else {
            self.message = "Sélectionnez une note descendante".into();
            return;
        };
        let len = store.sequence(note).len();
        match index {
            0 => {
                self.fingering_state.finger_slot =
                    self.fingering_state.finger_slot.saturating_sub(1)
            }
            1 => {
                self.fingering_state.finger_slot =
                    (self.fingering_state.finger_slot + 1).min(len.saturating_sub(1))
            }
            2 => {
                if len < 64 {
                    self.fingering_state.finger_slot = len;
                    self.message = "Choisissez le doigt de substitution à ajouter".into();
                } else {
                    self.message = "Limite de 64 substitutions ajoutées".into();
                }
            }
            3 if self.fingering_state.finger_slot < len => {
                match store.edit_slot(note, self.fingering_state.finger_slot, None) {
                    Ok(()) => {
                        self.fingering_state.finger_slot =
                            self.fingering_state.finger_slot.min(len.saturating_sub(2));
                        self.message = "Doigté de substitution retiré".into();
                    }
                    Err(e) => self.message = format!("Suppression impossible : {e}"),
                }
            }
            _ => {}
        }
    }
    pub(crate) fn choose_fingering_at(&mut self, x: f64, y: f64) -> bool {
        if !self.fingering_state.finger_edit {
            return false;
        }
        if let Some(index) = self.finger_slot_controls().iter().position(|r| r.hit(x, y)) {
            self.finger_slot_action(index);
            return true;
        }
        if let Some(finger) = self.finger_target_at(x, y) {
            if let (Some(note), Some(store)) = (
                self.fingering_state.finger_selected,
                &mut self.fingering_state.finger_assignments,
            ) {
                let result = store.edit_slot(note, self.fingering_state.finger_slot, Some(finger));
                self.message = match result {
                    Ok(()) => format!(
                        "Doigté {} enregistré ({} affectations)",
                        finger.label(),
                        store.count()
                    ),
                    Err(e) => format!("Sauvegarde des doigtés impossible : {e}"),
                };
            } else {
                self.message = "Sélectionnez une note descendante".into();
            }
            return true;
        }
        if let Some(note) = self.falling_note_at(x, y) {
            self.fingering_state.finger_selected = Some(note);
            self.fingering_state.finger_slot = 0;
            self.message = format!(
                "Note MIDI {} sélectionnée - choisissez un doigt",
                note.pitch
            );
            return true;
        }
        false
    }
    pub(crate) fn toggle_selected_finger(&mut self, finger: fingering::Finger) {
        if let (Some(note), Some(store)) = (
            self.fingering_state.finger_selected,
            &mut self.fingering_state.finger_assignments,
        ) {
            let was = store.sequence(note).get(self.fingering_state.finger_slot) == Some(&finger);
            self.message = match store.edit_slot(
                note,
                self.fingering_state.finger_slot,
                if was { None } else { Some(finger) },
            ) {
                Ok(()) if was => {
                    self.fingering_state.finger_slot = self
                        .fingering_state
                        .finger_slot
                        .min(store.sequence(note).len().saturating_sub(1));
                    "Doigté retiré de la note".into()
                }
                Ok(()) => format!("Doigté {} enregistré", finger.label()),
                Err(e) => format!("Sauvegarde des doigtés impossible : {e}"),
            };
        } else {
            self.message = "Sélectionnez une note descendante".into();
        }
    }
    pub(crate) fn toggle_finger_editor(&mut self) {
        if self.song.is_some() && !self.free_session.free_play {
            self.fingering_state.finger_edit = !self.fingering_state.finger_edit;
            self.fingering_state.finger_selected = None;
            self.fingering_state.finger_slot = 0;
            self.message = if self.fingering_state.finger_edit {
                "Doigtés : sélectionnez une note puis un doigt (ou glissez-la)".into()
            } else {
                "Éditeur des doigtés fermé".into()
            };
        } else {
            self.message = "Chargez un morceau pour éditer ses doigtés".into();
        }
    }

    pub(crate) fn clear_selected_fingering(&mut self) {
        if let (Some(note), Some(store)) = (
            self.fingering_state.finger_selected,
            &mut self.fingering_state.finger_assignments,
        ) {
            self.message = match store.assign(note, None) {
                Ok(()) => {
                    self.fingering_state.finger_slot = 0;
                    "Doigté retiré de la note".into()
                }
                Err(e) => format!("Suppression impossible : {e}"),
            };
        }
    }

    pub(crate) fn paint_fingering(&self, ctx: &Context) {
        if !self.fingering_state.finger_edit || self.song.is_none() {
            return;
        }
        let px = self.visual_layout.stage_width - 399.;
        let py = self.visual_layout.stage_height - UI_H + 433.;
        rounded(
            ctx,
            px,
            py,
            389.,
            110.,
            7.,
            Color::rgba(0.04, 0.07, 0.11, 0.94),
        );
        self.styled_window(
            ctx,
            "tooltipWindow",
            px + 3.,
            py + 3.,
            383.,
            104.,
            self.visual_layout.theme.get("buttonFace"),
        );
        label(
            ctx,
            "Main gauche",
            px + 99.,
            py + 26.,
            16.,
            WHITE,
            true,
            false,
        );
        label(
            ctx,
            "Main droite",
            px + 290.,
            py + 26.,
            16.,
            WHITE,
            true,
            false,
        );
        self.icon(ctx, "simple_hand_left", px + 27., py + 24., 115.);
        self.icon(ctx, "simple_hand_right", px + 217., py + 24., 115.);
        for (rect, finger) in self.finger_targets() {
            let (selected, other) = self
                .fingering_state
                .finger_selected
                .and_then(|note| {
                    let assignments = self.fingering_state.finger_assignments.as_ref()?;
                    Some((
                        assignments
                            .sequence(note)
                            .get(self.fingering_state.finger_slot)
                            == Some(&finger),
                        assignments.contains_id(note, finger),
                    ))
                })
                .unwrap_or((false, false));
            rounded(
                ctx,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                5.,
                if selected {
                    Color::rgba(0.18, 0.65, 0.3, 1.)
                } else if other {
                    Color::rgba(0.25, 0.42, 0.25, 1.)
                } else {
                    Color::rgba(0.15, 0.27, 0.42, 1.)
                },
            );
            label(
                ctx,
                &finger.number.to_string(),
                rect.x + rect.w / 2.,
                rect.y + 27.,
                18.,
                WHITE,
                true,
                false,
            );
        }
        for (bounds, caption) in self
            .finger_slot_controls()
            .into_iter()
            .zip(["‹", "›", "+", "−"])
        {
            self.button(ctx, bounds.x, bounds.y, bounds.w, bounds.h, caption, false);
        }
        let sequence = self
            .fingering_state
            .finger_selected
            .and_then(|note| {
                self.fingering_state
                    .finger_assignments
                    .as_ref()
                    .map(|store| store.sequence(note))
            })
            .unwrap_or(&[]);
        let description = if self.fingering_state.finger_selected.is_none() {
            "Sélectionnez une note".into()
        } else if self.fingering_state.finger_slot >= sequence.len() {
            format!(
                "Nouveau doigt ({}/{})",
                self.fingering_state.finger_slot + 1,
                sequence.len() + 1
            )
        } else {
            format!(
                "Doigt {}/{} : {}",
                self.fingering_state.finger_slot + 1,
                sequence.len(),
                sequence[self.fingering_state.finger_slot].label()
            )
        };
        label(
            ctx,
            &description,
            px + 249.,
            py + 101.,
            12.,
            WHITE,
            true,
            false,
        );
    }
}

pub(crate) struct FingeringState {
    pub(crate) finger_assignments: Option<fingering::Assignments>,
    pub(crate) finger_selected: Option<fingering::NoteId>,
    pub(crate) finger_slot: usize,
    pub(crate) finger_edit: bool,
}

impl FingeringState {
    pub(super) fn new() -> Self {
        Self {
            finger_assignments: None,
            finger_selected: None,
            finger_slot: 0,
            finger_edit: false,
        }
    }
}

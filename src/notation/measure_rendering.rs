// SPDX-License-Identifier: AGPL-3.0-only
//! Measure rendering and annotation overlays.

#[cfg(test)]
use super::PREVIEW_PALETTE;
use super::{
    Accidental, BTreeMap, ClefDrawingGeometry, Context, FontSlant, FontWeight, MeasureAxis,
    MeasureDrawing, NotationIndex, NoteGlyph, RestGlyph, RestKind, StaffGeometry,
    accidental_symbol, beam_groups, cancel_fifths_for_point, chord_origin, clef_bottom_reference,
    consume_accidental, draw_accidental, draw_beam_group, draw_clef_indicators, draw_clef_mark,
    draw_key_cancellation, draw_key_signature, draw_musicxml_key_elements,
    draw_musicxml_note_accidental, draw_native_beam, draw_native_chord, draw_sheet_note,
    draw_sheet_rest, effective_note_key, key_alteration, music_symbol, native_rest_glyph,
    note_key_alteration, note_staff_reference, note_treble_staff, render_spelling, rest_glyph,
    rest_symbol, stroke,
};

#[cfg(test)]
pub(super) fn draw_score_measure(
    ctx: &Context,
    score: &crate::midi::ScoreTiming,
    seconds: f64,
    x: f64,
    y: f64,
    width: f64,
    scale: f64,
) {
    let tick = score.tick_at_seconds(seconds);
    draw_sheet_measure(
        ctx,
        score,
        &NotationIndex::new(score),
        MeasureDrawing {
            x,
            y,
            width,
            scale,
            bounds: score.measure_bounds(tick),
            active_tick: Some(tick),
            highlighted: true,
            raster: None,
            number: 0,
            palette: PREVIEW_PALETTE,
            diagnostic: true,
            plan: None,
            geometry: None,
            native_rests: None,
            header: None,
            native_right_edge: false,
            staff_prepainted: false,
            signed_spacing: false,
        },
    );
}

/// The same header object supplies natural width, system packing and
/// actual glyph origins. The legacy MusicXML drawing is kept separate.
fn draw_native_header(
    ctx: &Context,
    x: f64,
    h: crate::sheet_header::Header,
    bottom: &dyn Fn(u32) -> f64,
    axis: &MeasureAxis,
) {
    use crate::{
        sheet_header::{self, Clef},
        sheet_metrics::{advance, logical},
    };
    let font = crate::music_font::bravura_registered();
    for (i, clef) in h.symbols.clefs.into_iter().enumerate() {
        let Some(clef) = clef else {
            continue;
        };
        let y = bottom(i as u32 + 1);
        if h.clef {
            draw_clef_mark(
                ctx,
                if clef == Clef::Treble { "G2" } else { "F4" },
                None,
                axis.raster_x(x + logical(250)),
                axis.raster_y(y, y - f64::from(clef.steps()) * 4.),
            );
        }
        if h.key {
            let (glyph, _) = h.key_pattern();
            let mut xx = x + logical(h.clef_width() + if h.clef { 125 } else { 375 });
            let step = logical(advance(glyph).expect("key glyph") + 50);
            for degree in h.key_steps(clef) {
                draw_accidental(
                    ctx,
                    axis.raster_x(xx),
                    axis.raster_y(y, y - f64::from(degree) * 4.),
                    match glyph {
                        '\u{e262}' => Accidental::Sharp,
                        '\u{e260}' => Accidental::Flat,
                        _ => Accidental::Natural,
                    },
                );
                xx += step;
            }
        }
        if h.meter {
            let preceding = h.clef_width() + h.key_width();
            let left = x + logical(preceding + if preceding == 0 { 250 } else { 0 });
            let center = left + logical(h.meter_glyph_width()) * 0.5;
            if font {
                match h.symbols.meter {
                    (4, 4) | (2, 2) => {
                        let glyph = if h.symbols.meter == (4, 4) {
                            '\u{e08a}'
                        } else {
                            '\u{e08b}'
                        };
                        music_symbol(ctx, glyph, axis.raster_x(left), axis.raster_y(y, y - 16.));
                    }
                    (n, d) => {
                        for (number, yy) in [(u16::from(n), y - 24.), (d, y - 8.)] {
                            let mut xx = center - sheet_header::digits_logical_width(number) * 0.5;
                            for glyph in sheet_header::meter_digits(number) {
                                music_symbol(ctx, glyph, axis.raster_x(xx), axis.raster_y(y, yy));
                                xx += logical(advance(glyph).expect("digit"));
                            }
                        }
                    }
                }
            } else {
                ctx.set_font_size(12.);
                for (number, yy) in [
                    (u16::from(h.symbols.meter.0), y - 22.),
                    (h.symbols.meter.1, y - 6.),
                ] {
                    let text = number.to_string();
                    let width = ctx.text_extents(&text).map_or(0., |e| e.x_advance());
                    ctx.move_to(center - width * 0.5, yy);
                    let _ = ctx.show_text(&text);
                    ctx.new_path();
                }
            }
        }
    }
}

pub fn draw_sheet_measure(
    ctx: &Context,
    score: &crate::midi::ScoreTiming,
    index: &NotationIndex,
    drawing: MeasureDrawing<'_>,
) -> MeasureAxis {
    let MeasureDrawing {
        x,
        y,
        width,
        scale,
        bounds: (measure_start, measure_end),
        active_tick,
        highlighted,
        raster,
        number,
        palette,
        diagnostic,
        plan,
        geometry,
        native_rests,
        header,
        native_right_edge,
        staff_prepainted,
        signed_spacing,
    } = drawing;
    let scale = if scale.is_finite() {
        scale.clamp(0.5, 2.0)
    } else {
        1.0
    };
    let paper = if highlighted || active_tick.is_some() {
        palette.active
    } else {
        palette.paper
    };
    let key = index.measure_key(measure_start);
    let fifths = key.map_or(0, |(fifths, _)| fifths);
    let staff_slots = &index.slots;
    let staff_count = index.staff_count;
    let fallback_key = key.map(|(sharps_flats, minor)| crate::midi::NotationKeySignature {
        sharps_flats,
        minor,
    });
    let mut staff_keys = BTreeMap::<
        u32,
        (
            Option<(u32, u32)>,
            Option<crate::midi::NotationKeySignature>,
            (u8, i16),
            bool,
        ),
    >::new();
    for slot in 1..=staff_count {
        let staff_identity = staff_slots
            .iter()
            .find_map(|(&identity, &candidate_slot)| (candidate_slot == slot).then_some(identity));
        let active_note = staff_identity.and_then(|(part, source_staff)| {
            let matching = index.lane((part, source_staff));
            let after =
                matching.partition_point(|&i| score.notes[i].start_tick as f64 <= measure_start);
            after
                .checked_sub(1)
                .map(|i| &score.notes[matching[i]])
                .or_else(|| matching.first().map(|&i| &score.notes[i]))
        });
        let lane = active_note.and_then(|note| note.notation_lane.as_ref());
        let signature = staff_identity
            .and_then(|(part, source_staff)| {
                score.notation_key_signature_at(part, source_staff, measure_start.max(0.0) as u64)
            })
            .unwrap_or_else(|| lane.and_then(|lane| lane.key_signature).or(fallback_key));
        let clef = lane.and_then(|lane| lane.clef);
        let default_bass = (staff_slots.is_empty() && slot == 2)
            || staff_slots
                .iter()
                .any(|(&(part, source_staff), &candidate_slot)| {
                    candidate_slot == slot && part == 0 && source_staff == 2
                });
        let bass = clef.map_or(default_bass, |clef| clef.sign == 2);
        let reference =
            clef.and_then(clef_bottom_reference)
                .unwrap_or(if bass { (4, 2) } else { (2, 4) });
        staff_keys.insert(slot, (staff_identity, signature, reference, bass));
    }
    let initial_key_width = staff_keys
        .values()
        .filter_map(|(_, signature, _, _)| signature.map(|key| key.sharps_flats.unsigned_abs()))
        .max()
        .unwrap_or_else(|| fifths.unsigned_abs())
        .min(7);
    let changing_key_width = score
        .notation_key_signatures
        .iter()
        .filter(|point| point.tick as f64 >= measure_start && (point.tick as f64) < measure_end)
        .filter_map(|point| {
            point
                .key_signature
                .map(|key| key.sharps_flats.unsigned_abs())
        })
        .max()
        .unwrap_or(0)
        .min(7);
    let initial_custom_key_width = staff_keys
        .values()
        .filter_map(|(identity, signature, _, _)| {
            let (part, staff) = (*identity)?;
            let shape = score.notation_key_shape_at(part, staff, measure_start.max(0.0) as u64)?;
            (signature.is_none()
                || shape
                    .elements
                    .iter()
                    .any(|element| element.octave.is_some()))
            .then_some(shape.elements.len() as f64 * 14.0)
        })
        .max_by(f64::total_cmp)
        .unwrap_or(0.0);
    let changing_custom_key_width = score
        .notation_key_signatures
        .iter()
        .filter(|point| point.tick as f64 >= measure_start && (point.tick as f64) < measure_end)
        .filter_map(|point| {
            let shape = point.key_shape.as_ref()?;
            (point.key_signature.is_none()
                || shape
                    .elements
                    .iter()
                    .any(|element| element.octave.is_some()))
            .then_some(shape.elements.len() as f64 * 14.0)
        })
        .max_by(f64::total_cmp)
        .unwrap_or(0.0);
    let key_width = (f64::from(initial_key_width.max(changing_key_width)) * 11.0)
        .max(initial_custom_key_width)
        .max(changing_custom_key_width);
    // A 10 px inset keeps the first note clear of the clef and key signature.
    let left = x + header.map_or(48.0 + key_width, |h| h.leading());
    let staff_right = x + width - header.map_or(14.0, |h| h.trailing());
    let trailing_cancel_width = staff_keys
        .iter()
        .filter_map(|(_, (identity, _, _, _))| {
            let (part, staff) = (*identity)?;
            score
                .notation_key_signatures
                .iter()
                .filter(|point| {
                    point.part_id == part
                        && (point.staff == 0 || point.staff == staff)
                        && point.tick as f64 == measure_end
                        && point.cancel_location
                            == crate::midi::NotationCancelLocation::BeforeBarline
                })
                .filter_map(|point| {
                    let active = score
                        .notation_key_signature_at(part, staff, point.tick.saturating_sub(1))
                        .flatten()
                        .or_else(|| {
                            index
                                .keys
                                .at(point.tick.saturating_sub(1))
                                .map(|(sharps_flats, _)| crate::midi::NotationKeySignature {
                                    sharps_flats,
                                    minor: false,
                                })
                        });
                    cancel_fifths_for_point(point, active).map(|fifths| {
                        let standard = f64::from(fifths.unsigned_abs().min(7)) * 11.0;
                        let octave_specific = point
                            .key_shape
                            .as_ref()
                            .filter(|shape| {
                                shape
                                    .cancelled_elements
                                    .iter()
                                    .any(|element| element.octave.is_some())
                            })
                            .map_or(0.0, |shape| shape.cancelled_elements.len() as f64 * 14.0);
                        standard.max(octave_specific)
                    })
                })
                .max_by(f64::total_cmp)
        })
        .max_by(f64::total_cmp)
        .unwrap_or(0.0);
    let right = staff_right
        - if trailing_cancel_width > 0.0 {
            trailing_cancel_width + 8.0
        } else {
            0.0
        };
    let span = if signed_spacing && header.is_some() {
        right - left
    } else {
        (right - left).max(1.0)
    };
    let raw = plan.map_or_else(
        || std::rc::Rc::from([]),
        |p| p.positioned(left, left + span, signed_spacing),
    );
    let raster = raster.filter(|_| header.is_some());
    let divisions = raster.map_or_else(
        || std::rc::Rc::clone(&raw),
        |r| {
            raw.iter()
                .map(|d| crate::sheet_layout::PositionedDivision {
                    tick: d.tick,
                    left: r.x(d.left),
                    right: r.x(d.right),
                })
                .collect::<Vec<_>>()
                .into()
        },
    );
    let axis = MeasureAxis {
        left,
        right: left + span,
        start: measure_start,
        end: measure_end,
        divisions,
        engraving: raster.map(|_| raw),
        raster,
    };
    let geometry = geometry.unwrap_or_else(|| StaffGeometry::normal(staff_count));
    let panel_height = geometry.height;
    let staff_bottom = |staff: u32| y + geometry.bottom(staff);
    let treble_bottom = staff_bottom(1);
    let bass_bottom = staff_bottom(2);

    let _ = ctx.save();
    // Native negative spacing may draw outside its measure. A neutral
    // prepainted system has a bounded backing surface; retain its clip,
    // rather than clipping glyphs at an artificial cell boundary.
    let system_clip = staff_prepainted && header.is_some();
    let _native_clip =
        (!system_clip).then(|| crate::sheet_blit::measure_clip(ctx, x, y, width, panel_height));
    if !system_clip {
        ctx.new_path();
        ctx.rectangle(x, y, width, panel_height);
        ctx.clip();
    }
    if !staff_prepainted {
        crate::source(ctx, paper);
        ctx.rectangle(x, y, width, panel_height);
        let _ = ctx.fill();
    }
    ctx.translate(x + width, y + panel_height);
    ctx.scale(scale, scale);
    ctx.translate(-x - width, -y - panel_height);

    if diagnostic {
        ctx.set_source_rgb(0.82, 0.9, 0.98);
    } else {
        crate::source(ctx, palette.ink);
    }
    ctx.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
    ctx.set_font_size(11.0);
    let meter = score
        .meters
        .iter()
        .rev()
        .find(|meter| meter.tick as f64 <= measure_start)
        .copied();
    if let Some(meter) = meter.filter(|_| header.is_none()) {
        ctx.move_to(x + 10.0, y + 19.0);
        let caption = if diagnostic {
            format!(
                "Mesure - {}/{} - ticks {:.0}–{:.0}",
                meter.numerator, meter.denominator, measure_start, measure_end
            )
        } else {
            format!("{number}   {}/{}", meter.numerator, meter.denominator)
        };
        let _ = ctx.show_text(&caption);
        ctx.new_path();
    }
    crate::source(ctx, palette.lines);
    ctx.set_line_width(1.0);
    if !staff_prepainted {
        for staff in 1..=staff_count {
            let bottom = staff_bottom(staff);
            for line in 0..5 {
                let line_y = bottom - f64::from(line) * 8.0;
                // Staff lines run under the clef and key signature.
                stroke(
                    ctx,
                    if diagnostic { x + 10.0 } else { x },
                    line_y,
                    if diagnostic { staff_right } else { x + width },
                    line_y,
                );
            }
        }
    }
    crate::source(ctx, palette.ink);
    if let Some(header) = header {
        draw_native_header(ctx, x, header, &staff_bottom, &axis);
    } else {
        draw_clef_indicators(
            ctx,
            score,
            index,
            measure_start,
            measure_end,
            &ClefDrawingGeometry {
                clef_x: x + 12.0,
                position: &|tick| axis.position(tick),
                staff_bottom: &staff_bottom,
            },
        );
        crate::source(ctx, palette.ink);
        if staff_slots.is_empty() {
            // Grand staff fallback of plain SMF scores: G clef on line 2 and F
            // clef on line 4, like the labelled MusicXML staves.
            draw_clef_mark(ctx, "G2", None, x + 12.0, treble_bottom - 8.0);
            draw_clef_mark(ctx, "F4", None, x + 12.0, bass_bottom - 24.0);
        }
        if staff_keys.is_empty() {
            draw_key_signature(ctx, x + 39.0, treble_bottom, (2, 4), false, fifths);
            draw_key_signature(ctx, x + 39.0, bass_bottom, (4, 2), true, fifths);
        } else {
            for (staff, (identity, signature, reference, bass)) in &staff_keys {
                let initial_shape = identity.and_then(|(part, source_staff)| {
                    score.notation_key_shape_at(part, source_staff, measure_start.max(0.0) as u64)
                });
                let use_ordered_shape = initial_shape.as_ref().is_some_and(|shape| {
                    signature.is_none()
                        || shape
                            .elements
                            .iter()
                            .any(|element| element.octave.is_some())
                });
                let start_change = identity.and_then(|(part_id, source_staff)| {
                    score
                        .notation_key_signatures
                        .iter()
                        .filter(|point| {
                            point.part_id == part_id
                                && (point.staff == 0 || point.staff == source_staff)
                                && point.tick as f64 == measure_start
                        })
                        .max_by_key(|point| point.source_order)
                        .map(|point| (point, part_id, source_staff))
                });
                let inferred_cancel = start_change.and_then(|(point, part_id, source_staff)| {
                    let previous = score
                        .notation_key_signature_at(
                            part_id,
                            source_staff,
                            point.tick.saturating_sub(1),
                        )
                        .flatten()
                        .or_else(|| {
                            index
                                .keys
                                .at(point.tick.saturating_sub(1))
                                .map(|(sharps_flats, _)| crate::midi::NotationKeySignature {
                                    sharps_flats,
                                    minor: false,
                                })
                        });
                    let cancel = cancel_fifths_for_point(point, previous);
                    (point.cancel_location != crate::midi::NotationCancelLocation::BeforeBarline
                        || measure_start <= 0.0)
                        .then_some(cancel)
                        .flatten()
                });
                let cancellation_width = inferred_cancel
                    .map_or(0.0, |fifths| f64::from(fifths.unsigned_abs().min(7)) * 11.0);
                let new_signature_width = signature
                    .map_or(0.0, |key| {
                        f64::from(key.sharps_flats.unsigned_abs().min(7)) * 11.0
                    })
                    .max(if use_ordered_shape {
                        initial_shape
                            .as_ref()
                            .map_or(0.0, |shape| shape.elements.len() as f64 * 14.0)
                    } else {
                        0.0
                    });
                let cancel_on_right = start_change.is_some_and(|(point, _, _)| {
                    point.cancel_location == crate::midi::NotationCancelLocation::Right
                });
                if let Some(cancel_fifths) = inferred_cancel {
                    let cancelled_elements = start_change
                        .and_then(|(point, _, _)| point.key_shape.as_ref())
                        .map(|shape| shape.cancelled_elements.as_slice())
                        .unwrap_or_default();
                    if cancelled_elements.is_empty() {
                        draw_key_cancellation(
                            ctx,
                            if cancel_on_right {
                                x + 39.0 + new_signature_width + 3.0
                            } else {
                                x + 39.0
                            },
                            staff_bottom(*staff),
                            *reference,
                            *bass,
                            cancel_fifths,
                        );
                    } else {
                        draw_musicxml_key_elements(
                            ctx,
                            if cancel_on_right {
                                x + 39.0 + new_signature_width + 3.0
                            } else {
                                x + 39.0
                            },
                            staff_bottom(*staff),
                            *reference,
                            cancelled_elements,
                            true,
                        );
                    }
                }
                if let Some(signature) = signature {
                    let signature_x = x
                        + 39.0
                        + if !cancel_on_right && cancellation_width > 0.0 {
                            cancellation_width + 3.0
                        } else {
                            0.0
                        };
                    if use_ordered_shape {
                        if let Some(shape) = &initial_shape {
                            draw_musicxml_key_elements(
                                ctx,
                                signature_x,
                                staff_bottom(*staff),
                                *reference,
                                &shape.elements,
                                false,
                            );
                        }
                    } else {
                        draw_key_signature(
                            ctx,
                            signature_x,
                            staff_bottom(*staff),
                            *reference,
                            *bass,
                            signature.sharps_flats,
                        );
                    }
                } else if let Some(shape) = &initial_shape {
                    draw_musicxml_key_elements(
                        ctx,
                        x + 39.0
                            + if !cancel_on_right && cancellation_width > 0.0 {
                                cancellation_width + 3.0
                            } else {
                                0.0
                            },
                        staff_bottom(*staff),
                        *reference,
                        &shape.elements,
                        false,
                    );
                }
            }
        }
        for (slot, (identity, initial, reference, bass)) in &staff_keys {
            let Some((part_id, source_staff)) = identity else {
                continue;
            };
            let mut changes = score
                .notation_key_signatures
                .iter()
                .filter(|point| {
                    point.part_id == *part_id
                        && (point.staff == 0 || point.staff == *source_staff)
                        && point.tick as f64 > measure_start
                        && (point.tick as f64) < measure_end
                })
                .collect::<Vec<_>>();
            changes.sort_by_key(|point| (point.tick, point.source_order));
            let mut active = *initial;
            let mut active_shape = identity.and_then(|(part, source_staff)| {
                score.notation_key_shape_at(part, source_staff, measure_start.max(0.0) as u64)
            });
            for point in changes {
                if point.key_signature == active
                    && point.key_shape == active_shape
                    && point.cancel_fifths.is_none()
                {
                    continue;
                }
                let marker_x = axis.position(point.tick as f64);
                let cancellation = cancel_fifths_for_point(point, active);
                let cancel_on_right =
                    point.cancel_location == crate::midi::NotationCancelLocation::Right;
                let cancellation_width = cancellation
                    .map_or(0.0, |fifths| f64::from(fifths.unsigned_abs().min(7)) * 11.0);
                let cancelled_elements = point
                    .key_shape
                    .as_ref()
                    .map(|shape| shape.cancelled_elements.as_slice())
                    .unwrap_or_default();
                let uses_ordered_shape = point.key_signature.is_none()
                    || point.key_shape.as_ref().is_some_and(|shape| {
                        shape
                            .elements
                            .iter()
                            .any(|element| element.octave.is_some())
                    });
                if let Some(signature) = point.key_signature {
                    let width = (f64::from(signature.sharps_flats.unsigned_abs().min(7)) * 11.0)
                        .max(if uses_ordered_shape {
                            point
                                .key_shape
                                .as_ref()
                                .map_or(0.0, |shape| shape.elements.len() as f64 * 14.0)
                        } else {
                            0.0
                        });
                    if let Some(cancel_fifths) = cancellation {
                        let cancel_x = if cancel_on_right {
                            (marker_x - cancellation_width - 5.0).max(left)
                        } else {
                            (marker_x - width - cancellation_width - 8.0).max(left)
                        };
                        if cancelled_elements.is_empty() {
                            draw_key_cancellation(
                                ctx,
                                cancel_x,
                                staff_bottom(*slot),
                                *reference,
                                *bass,
                                cancel_fifths,
                            );
                        } else {
                            draw_musicxml_key_elements(
                                ctx,
                                cancel_x,
                                staff_bottom(*slot),
                                *reference,
                                cancelled_elements,
                                true,
                            );
                        }
                    }
                    let key_x = (marker_x
                        - width
                        - if !cancel_on_right && cancellation_width > 0.0 {
                            5.0
                        } else {
                            cancellation_width + if cancellation_width > 0.0 { 8.0 } else { 5.0 }
                        })
                    .max(left);
                    if uses_ordered_shape {
                        if let Some(shape) = &point.key_shape {
                            draw_musicxml_key_elements(
                                ctx,
                                key_x,
                                staff_bottom(*slot),
                                *reference,
                                &shape.elements,
                                false,
                            );
                        }
                    } else {
                        draw_key_signature(
                            ctx,
                            key_x,
                            staff_bottom(*slot),
                            *reference,
                            *bass,
                            signature.sharps_flats,
                        );
                    }
                } else if let Some(shape) = &point.key_shape {
                    if let Some(cancel_fifths) = cancellation {
                        if cancelled_elements.is_empty() {
                            draw_key_cancellation(
                                ctx,
                                if cancel_on_right {
                                    marker_x + 3.0
                                } else {
                                    (marker_x - cancellation_width - 5.0).max(left)
                                },
                                staff_bottom(*slot),
                                *reference,
                                *bass,
                                cancel_fifths,
                            );
                        } else {
                            draw_musicxml_key_elements(
                                ctx,
                                if cancel_on_right {
                                    marker_x + 3.0
                                } else {
                                    (marker_x - cancelled_elements.len() as f64 * 14.0 - 5.0)
                                        .max(left)
                                },
                                staff_bottom(*slot),
                                *reference,
                                cancelled_elements,
                                true,
                            );
                        }
                    }
                    draw_musicxml_key_elements(
                        ctx,
                        (marker_x - shape.elements.len() as f64 * 14.0 - 5.0).max(left),
                        staff_bottom(*slot),
                        *reference,
                        &shape.elements,
                        false,
                    );
                } else if let Some(cancel_fifths) = cancellation {
                    draw_key_cancellation(
                        ctx,
                        if cancel_on_right {
                            marker_x + 3.0
                        } else {
                            (marker_x - cancellation_width - 5.0).max(left)
                        },
                        staff_bottom(*slot),
                        *reference,
                        *bass,
                        cancel_fifths,
                    );
                }
                active = point.key_signature;
                active_shape = point.key_shape.clone();
            }
            for point in score.notation_key_signatures.iter().filter(|point| {
                point.part_id == *part_id
                    && (point.staff == 0 || point.staff == *source_staff)
                    && point.tick as f64 == measure_end
                    && point.cancel_location == crate::midi::NotationCancelLocation::BeforeBarline
            }) {
                if let Some(cancel_fifths) = cancel_fifths_for_point(point, active) {
                    let cancelled_elements = point
                        .key_shape
                        .as_ref()
                        .map(|shape| shape.cancelled_elements.as_slice())
                        .unwrap_or_default();
                    if cancelled_elements
                        .iter()
                        .any(|element| element.octave.is_some())
                    {
                        draw_musicxml_key_elements(
                            ctx,
                            right + 8.0,
                            staff_bottom(*slot),
                            *reference,
                            cancelled_elements,
                            true,
                        );
                    } else {
                        draw_key_cancellation(
                            ctx,
                            right + 8.0,
                            staff_bottom(*slot),
                            *reference,
                            *bass,
                            cancel_fifths,
                        );
                    }
                }
            }
        }
    }
    crate::source(ctx, palette.ink);
    let mut measure_accidentals = BTreeMap::<(u32, i16, u8), i8>::new();
    let chords = plan.map_or(&[][..], |p| p.chords.as_slice());
    let outgoing: BTreeMap<_, _> = plan
        .into_iter()
        .flat_map(|p| p.beams.iter())
        .map(|&b| (b.from_note, b))
        .collect();

    let chord_at = |i: usize| {
        let n = chords.partition_point(|c| c.end() <= i);
        chords.get(n).filter(|c| c.first <= i)
    };
    let attack_owned = !diagnostic && plan.is_some_and(|p| p.native_body);
    let candidates = if attack_owned {
        score
            .notes
            .partition_point(|n| (n.start_tick as f64) < measure_start)
            ..score
                .notes
                .partition_point(|n| (n.start_tick as f64) < measure_end)
    } else {
        score.note_indices_overlapping(measure_start, measure_end)
    };
    let meter_for_beams = meter.unwrap_or(crate::midi::MeterPoint {
        tick: 0,
        numerator: 4,
        denominator: 4,
    });
    let native_pairs = !diagnostic && index.native_midi && plan.is_some();
    let mut beam_groups =
        if !native_pairs && measure_start.fract() == 0.0 && measure_end.fract() == 0.0 {
            beam_groups(
                &score.notes,
                candidates.clone(),
                measure_start as u64,
                measure_end as u64,
                score.ppq,
                meter_for_beams,
            )
        } else {
            Vec::new()
        };
    if !diagnostic {
        // Retain the old exact-duration grouping only for the legacy
        // non-native path. Native plans already carry pair connections.
        beam_groups.retain(|g| {
            g.note_indices
                .iter()
                .all(|&i| index.extension(i).end == 0 && chord_at(i).is_none())
        });
    }
    let beamed_notes = beam_groups
        .iter()
        .flat_map(|group| group.note_indices.iter().copied())
        .collect::<std::collections::BTreeSet<_>>();
    let paint_native_rest = |rest: &crate::sheet_rhythm::StaffRest| {
        let glyph = native_rest_glyph(rest);
        let width = crate::sheet_metrics::logical(
            crate::sheet_metrics::advance(rest_symbol(glyph)).unwrap_or(320),
        );
        let bottom = staff_bottom(rest.staff);
        // Native silence and note objects in a division share
        // the glyph origin, rather than independently centering.
        let chord = chords
            .binary_search_by_key(&rest.start, |c| c.tick)
            .ok()
            .map(|i| &chords[i]);
        let left_bound = chord.map_or(0, |c| c.bounds.left).min(0);
        let division_origin = axis
            .engraving
            .as_deref()
            .unwrap_or(&axis.divisions)
            .binary_search_by(|d| d.tick.total_cmp(&(rest.start as f64)))
            .ok()
            .map(|i| &axis.engraving.as_deref().unwrap_or(&axis.divisions)[i])
            .map_or_else(
                || axis.engraving_position(rest.start as f64) - width * 0.5,
                |d| d.left - crate::sheet_chord::logical(left_bound),
            );
        let origin = division_origin
            + if rest.full_measure
                && axis
                    .engraving
                    .as_deref()
                    .unwrap_or(&axis.divisions)
                    .first()
                    .is_some_and(|d| d.tick == rest.start as f64)
            {
                crate::sheet_header::whole_rest_center(0., span) - width * 0.5
            } else {
                0.
            };
        let x = axis.raster_x(origin);
        let y = axis.raster_y(bottom, bottom - 16.);
        music_symbol(ctx, rest_symbol(glyph), x, y);
        if rest.dotted {
            music_symbol(
                ctx,
                '\u{e1e7}',
                axis.raster_x(origin + width + 3.2),
                axis.raster_y(bottom, bottom - 20.),
            );
        }
    };
    let native_order = !diagnostic
        && header.is_some()
        && plan.is_some_and(|p| p.native_body)
        && crate::music_font::bravura_registered()
        && chords.iter().map(|c| c.heads.len()).sum::<usize>() == candidates.len()
        && native_rests.is_some();
    if native_order {
        let mut rests = native_rests.unwrap_or_default().iter().peekable();
        for chord in chords {
            while rests.peek().is_some_and(|r| r.start < chord.tick) {
                paint_native_rest(rests.next().unwrap());
            }
            draw_native_chord(ctx, chord, &axis, staff_bottom, paper, |note| {
                if let Some(&beam) = outgoing.get(&note) {
                    draw_native_beam(ctx, beam, chords, &axis, staff_bottom);
                }
            });
            while rests.peek().is_some_and(|r| r.start == chord.tick) {
                paint_native_rest(rests.next().unwrap());
            }
        }
        for rest in rests {
            paint_native_rest(rest);
        }
    }
    for note_index in candidates.clone().filter(|_| !native_order) {
        let note = &score.notes[note_index];
        if !attack_owned && note.end_tick as f64 <= measure_start {
            continue;
        }
        let onset = note.start_tick as f64;
        let written_end = if diagnostic {
            note.end_tick
        } else {
            index.written_end(note_index, note)
        };
        let end = (written_end as f64).max(onset).min(measure_end);
        let continuation = onset < measure_start;
        let nx = axis.position(onset.max(measure_start));
        let staff = note.notation_lane.as_ref().map_or_else(
            || if note_treble_staff(note) { 1 } else { 2 },
            |lane| {
                staff_slots
                    .get(&(lane.part_id, lane.staff))
                    .copied()
                    .unwrap_or(8)
            },
        );
        let (bottom_letter, bottom_octave) = note_staff_reference(note);
        let note_key = effective_note_key(score, note, key);
        let note_fifths = note_key.map_or(0, |(f, _)| f);
        let spelling = render_spelling(note, note_key, bottom_letter, bottom_octave, diagnostic);
        let steps = spelling.staff_steps;
        let bottom = staff_bottom(staff);
        let ny = bottom - f64::from(steps) * 4.0;
        let conventional = (attack_owned || written_end as f64 <= measure_end)
            .then(|| index.glyph(note_index, note, score.ppq, diagnostic))
            .flatten();
        if let Some(chord) = chord_at(note_index) {
            // Its accidental was already placed by the same measure
            // preparation. Advance local accidental state for subsequent
            // non-compound notes without painting twice.
            consume_accidental(
                &mut measure_accidentals,
                if native_pairs { 0 } else { staff },
                spelling,
                note_key_alteration(note, score, note_fifths, spelling.letter),
            );
            if note_index == chord.first {
                draw_native_chord(ctx, chord, &axis, staff_bottom, paper, |note| {
                    if let Some(&beam) = outgoing.get(&note) {
                        draw_native_beam(ctx, beam, chords, &axis, staff_bottom);
                    }
                });
            }
            continue;
        }
        if !diagnostic && !continuation {
            ctx.set_line_width(1.0);
            if steps >= 10 {
                for s in (10..=steps).step_by(2) {
                    let yy = bottom - f64::from(s) * 4.0;
                    stroke(ctx, nx - 8.0, yy, nx + 8.0, yy);
                }
            } else if steps <= -2 {
                for s in (steps..=-2).filter(|s| s % 2 == 0) {
                    let yy = bottom - f64::from(s) * 4.0;
                    stroke(ctx, nx - 8.0, yy, nx + 8.0, yy);
                }
            }
        }
        if continuation {
            let end_x = axis.position(end);
            if end_x > nx {
                ctx.set_line_width(2.0);
                stroke(ctx, nx, ny, end_x, ny);
            }
            continue;
        } else if let Some(glyph) = conventional {
            let up = if native_pairs { steps <= 4 } else { steps < 4 };
            if beamed_notes.contains(&note_index) {
                draw_sheet_note(
                    ctx,
                    (nx, ny),
                    NoteGlyph {
                        flags: 0,
                        stem: false,
                        ..glyph
                    },
                    up,
                    steps,
                    paper,
                    diagnostic,
                );
            } else {
                draw_sheet_note(ctx, (nx, ny), glyph, up, steps, paper, diagnostic);
            }
        } else {
            let _ = ctx.save();
            ctx.translate(nx, ny);
            ctx.rotate(-0.27);
            ctx.scale(1.12, 0.73);
            ctx.arc(0.0, 0.0, 4.5, 0.0, std::f64::consts::TAU);
            let _ = ctx.fill();
            let _ = ctx.restore();
        }
        if !diagnostic && index.extension(note_index).staccato {
            let mark_y = ny + if steps <= 4 { 8. } else { -8. };
            if crate::music_font::bravura_registered() {
                let mark = '\u{e4a3}';
                let w = crate::sheet_metrics::logical(
                    crate::sheet_metrics::advance(mark).unwrap_or(122),
                );
                music_symbol(ctx, mark, nx - w * 0.5, mark_y);
            } else {
                ctx.arc(nx, mark_y, 1.5, 0., std::f64::consts::TAU);
                let _ = ctx.fill();
            }
        }
        if conventional.is_none() && note.end_tick > note.start_tick {
            let end_x = axis.position(end);
            ctx.set_line_width(2.0);
            if end_x > nx + 5.0 {
                stroke(ctx, nx + 5.0, ny, end_x, ny);
            }
        }
        let inferred_accidental = consume_accidental(
            &mut measure_accidentals,
            if native_pairs { 0 } else { staff },
            spelling,
            note_key_alteration(note, score, note_fifths, spelling.letter),
        );
        let explicit_accidental = note
            .notation_lane
            .as_ref()
            .and_then(|lane| lane.pitch_spelling.as_ref())
            .and_then(|pitch| pitch.accidental.as_deref());
        if let Some(explicit) = explicit_accidental {
            let smufl = note
                .notation_lane
                .as_ref()
                .and_then(|lane| lane.pitch_spelling.as_ref())
                .and_then(|pitch| pitch.accidental_smufl.as_deref());
            draw_musicxml_note_accidental(ctx, nx - 14.0, ny, explicit, smufl);
        } else if let Some(accidental) = inferred_accidental {
            let offset = if !diagnostic && crate::music_font::bravura_registered() {
                accidental_symbol(accidental)
                    .and_then(crate::sheet_metrics::advance)
                    .map_or(14.0, |w| crate::sheet_metrics::logical(w) + 8.0)
            } else {
                14.0
            };
            draw_accidental(ctx, nx - offset, ny, accidental);
        }
    }
    for group in &beam_groups {
        let mut positions = Vec::with_capacity(group.note_indices.len());
        let mut staff_step_sum = 0_i64;
        for &index in &group.note_indices {
            let note = &score.notes[index];
            let staff = note.notation_lane.as_ref().map_or_else(
                || if note_treble_staff(note) { 1 } else { 2 },
                |lane| {
                    staff_slots
                        .get(&(lane.part_id, lane.staff))
                        .copied()
                        .unwrap_or(8)
                },
            );
            let (bottom_letter, bottom_octave) = note_staff_reference(note);
            let note_key = effective_note_key(score, note, key);
            let spelling =
                render_spelling(note, note_key, bottom_letter, bottom_octave, diagnostic);
            let bottom = staff_bottom(staff);
            let nx = axis.position(note.start_tick as f64);
            let ny = bottom - f64::from(spelling.staff_steps) * 4.0;
            staff_step_sum += i64::from(spelling.staff_steps);
            positions.push((nx, ny));
        }
        let average_staff_step = staff_step_sum as f64 / group.note_indices.len() as f64;
        draw_beam_group(ctx, &positions, group.flags, average_staff_step < 4.0);
    }
    if let Some(rests) = native_rests {
        for rest in rests.iter().filter(|_| !native_order) {
            let glyph = native_rest_glyph(rest);
            let width = crate::sheet_metrics::logical(
                crate::sheet_metrics::advance(rest_symbol(glyph)).unwrap_or(320),
            );
            let bottom = staff_bottom(rest.staff);
            if !diagnostic
                && header.is_some()
                && plan.is_some_and(|p| p.native_body)
                && crate::music_font::bravura_registered()
            {
                paint_native_rest(rest);
            } else {
                let x = if rest.full_measure {
                    left + span * 0.5
                } else {
                    axis.engraving_position(rest.start as f64)
                };
                let offset = if glyph.kind == RestKind::Whole {
                    8.
                } else {
                    0.
                };
                let x = axis.raster_x(x - width * 0.5) + width * 0.5;
                let y = axis.raster_y(bottom, bottom - 16. - offset) + offset;
                draw_sheet_rest(ctx, x, y, glyph, diagnostic);
            }
        }
    } else {
        let first_rest = score
            .rests
            .partition_point(|rest| rest.end_tick as f64 <= measure_start);
        for rest in score.rests[first_rest..]
            .iter()
            .take_while(|rest| (rest.start_tick as f64) < measure_end)
        {
            if rest.end_tick <= rest.start_tick {
                continue;
            }
            let covers_measure = (rest.start_tick as f64) <= measure_start
                && (rest.end_tick as f64) >= measure_end
                && measure_end > measure_start;
            let glyph = if covers_measure {
                Some(RestGlyph {
                    kind: RestKind::Whole,
                    dotted: false,
                })
            } else if (rest.start_tick as f64) >= measure_start
                && (rest.end_tick as f64) <= measure_end
            {
                rest_glyph(rest.end_tick - rest.start_tick, score.ppq)
            } else {
                None
            };
            if let Some(glyph) = glyph {
                let rest_x = if covers_measure {
                    left + span * 0.5
                } else {
                    axis.position(rest.start_tick as f64)
                };
                for staff in 1..=staff_count {
                    draw_sheet_rest(ctx, rest_x, staff_bottom(staff) - 16.0, glyph, diagnostic);
                }
            }
        }
    }
    // Native vertical coverage crosses fractional division boundaries.
    // The private system cache can paint it after restoring the measure
    // clip; direct rendering keeps the existing clipped Cairo path.
    let deferred_bars =
        !diagnostic && staff_prepainted && header.is_some() && active_tick.is_none() && scale == 1.;
    if !diagnostic && !deferred_bars {
        crate::source(ctx, palette.lines);
        if let Some(header) = header {
            let top = staff_bottom(1) - 32.;
            let bottom = staff_bottom(staff_count);
            for (origin, thickness) in crate::sheet_header::bars(
                width,
                header.symbols.key_changed,
                header.clef,
                native_right_edge,
                header.symbols.terminal,
                raster,
            ) {
                ctx.rectangle(x + origin, top, thickness, bottom - top);
                let _ = ctx.fill();
            }
        } else {
            ctx.set_line_width(1.0);
            stroke(
                ctx,
                x + width - 0.5,
                staff_bottom(1) - 32.,
                x + width - 0.5,
                staff_bottom(staff_count),
            );
        }
    }
    if let Some(tick) = active_tick {
        draw_sheet_cursor(
            ctx,
            &axis,
            tick,
            y,
            geometry,
            staff_count,
            header.is_some(),
            diagnostic,
            palette.division,
        );
    }
    let _ = ctx.restore();
    drop(_native_clip);
    if deferred_bars {
        let header = header.expect("native header");
        let _ = ctx.save();
        crate::source(ctx, palette.lines);
        for (origin, thickness) in crate::sheet_header::bars(
            width,
            header.symbols.key_changed,
            header.clef,
            native_right_edge,
            header.symbols.terminal,
            raster,
        ) {
            if !crate::sheet_blit::barline(
                ctx,
                x + origin,
                thickness,
                staff_bottom(1),
                staff_bottom(staff_count),
            ) {
                let _ = ctx.save();
                ctx.rectangle(x, y, width, panel_height);
                ctx.clip();
                let top = staff_bottom(1) - 32.;
                ctx.rectangle(x + origin, top, thickness, staff_bottom(staff_count) - top);
                let _ = ctx.fill();
                let _ = ctx.restore();
            }
        }
        let _ = ctx.restore();
    }
    axis
}

/// Draw user-note overlays over the same prepared heads and raster
/// coordinates as the neutral system. This never modifies a cached mask.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_user_notes(
    ctx: &Context,
    score: &crate::midi::ScoreTiming,
    index: &NotationIndex,
    plan: &crate::sheet_layout::MeasurePlan,
    axis: &MeasureAxis,
    geometry: StaffGeometry,
    slot: Option<usize>,
    mask: u8,
    notes: &crate::sheet_user_notes::UserNotes,
    matched: crate::Color,
    unknown: crate::Color,
) {
    use crate::sheet_chord::logical;
    let native = plan.native_body && crate::music_font::bravura_registered();
    let _ = ctx.save();
    crate::source(ctx, matched);
    if native {
        for chord in &plan.chords {
            let origin = chord_origin(chord, axis);
            for (i, h) in chord.heads.iter().enumerate() {
                let Some(note) = score.notes.get(chord.first + i) else {
                    continue;
                };
                if !notes.matched(note.pitch, note.source_order.0) {
                    continue;
                }
                let bottom = geometry.bottom(h.head.staff);
                let x = axis.raster_x(origin + logical(h.x));
                let y = axis.raster_y(bottom, bottom - logical(h.head.y()));
                music_symbol(ctx, h.head.symbol, x, y);
            }
        }
    }
    // MusicXML and other fallback engravings use the same staff reference,
    // spelling, and onset position as draw_sheet_measure. A colored ring
    // preserves the original black notehead, stems and accidentals.
    let first = score
        .notes
        .partition_point(|n| (n.start_tick as f64) < plan.bounds.0);
    let end = score
        .notes
        .partition_point(|n| (n.start_tick as f64) < plan.bounds.1)
        .max(first);
    let key = index.measure_key(plan.bounds.0);
    for (i, note) in score.notes[first..end].iter().enumerate() {
        if !notes.matched(note.pitch, note.source_order.0) {
            continue;
        }
        let note_index = first + i;
        if native
            && plan.chords.iter().any(|chord| {
                note_index >= chord.first && note_index < chord.first + chord.heads.len()
            })
        {
            continue;
        }
        let staff = index.note_staff(note);
        let (letter, octave) = note_staff_reference(note);
        let spelling = render_spelling(
            note,
            effective_note_key(score, note, key),
            letter,
            octave,
            false,
        );
        let y = geometry.bottom(staff) - f64::from(spelling.staff_steps) * 4.;
        let x = axis.position(note.start_tick as f64);
        ctx.set_line_width(1.8);
        let _ = ctx.save();
        ctx.translate(x, y);
        ctx.scale(1.25, 0.85);
        ctx.arc(0., 0., 6.5, 0., std::f64::consts::TAU);
        let _ = ctx.stroke();
        let _ = ctx.restore();
    }
    if let Some(slot) = slot.filter(|_| native && notes.unknown().next().is_some()) {
        let divisions = axis.engraving.as_deref().unwrap_or(&axis.divisions);
        if let Some(d) = divisions.get(slot) {
            let center = axis.raster_x(d.middle());
            let key = index.measure_key(plan.bounds.0);
            // Reconstruct measure-local accidental state from the same
            // attack-owned quantized source as the cached engraving.
            let first = score
                .notes
                .partition_point(|n| (n.start_tick as f64) < plan.bounds.0);
            let end = score
                .notes
                .partition_point(|n| (n.start_tick as f64) <= d.tick);
            let mut state = BTreeMap::new();
            for note in &score.notes[first..end.max(first)] {
                let p = crate::sheet_spelling::pitch(note.pitch, key);
                state.insert((p.octave, p.letter), p.alteration);
            }
            crate::source(ctx, unknown);
            for pitch in notes.unknown() {
                let (staff, steps, p) = crate::sheet_user_notes::unknown_geometry(pitch, key, mask);
                let bottom = geometry.bottom(staff);
                let y = axis.raster_y(bottom, bottom - f64::from(steps) * 4.);
                let x = axis.raster_x(
                    center
                        - crate::sheet_metrics::logical(
                            crate::sheet_metrics::advance('\u{e0a4}').expect("note head"),
                        ) * 0.5,
                );
                music_symbol(ctx, '\u{e0a4}', x, y);
                let current = state
                    .get(&(p.octave, p.letter))
                    .copied()
                    .unwrap_or_else(|| key_alteration(p.letter, key.map_or(0, |(f, _)| f)));
                if let Some((glyph, offset)) =
                    crate::sheet_user_notes::accidental(p.alteration, current)
                {
                    music_symbol(
                        ctx,
                        glyph,
                        axis.raster_x(x + f64::from(offset) * 32. / 1000.),
                        y,
                    );
                }
            }
        }
    }
    let _ = ctx.restore();
}

/// Cursor remains a dynamic overlay; cached measures contain the
/// correctly colored paper and glyph knockout, but no time-dependent ink.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_sheet_cursor(
    ctx: &Context,
    axis: &MeasureAxis,
    tick: f64,
    y: f64,
    geometry: StaffGeometry,
    staff_count: u32,
    native: bool,
    diagnostic: bool,
    color: crate::Color,
) {
    let _ = ctx.save();
    crate::source(ctx, color);
    ctx.set_line_width(1.5);
    let x = axis.position(tick);
    let top = if native {
        (y + geometry.bottom(1) - 40.).max(y)
    } else {
        y + 29.
    };
    let bottom = if diagnostic {
        y + 149.
    } else if native {
        (y + geometry.bottom(staff_count) + 8.).min(y + geometry.height)
    } else {
        y + geometry.bottom(staff_count) + 13.
    };
    stroke(ctx, x, top, x, bottom);
    let _ = ctx.restore();
}

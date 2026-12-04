// SPDX-License-Identifier: AGPL-3.0-only
//! Playback caption animation, note labels and typography layout.

use super::Color;
use super::Screen;
use super::State;
use super::WHITE;
use super::label;
use super::rect;
use super::rounded;
use super::select_ui_face;
use super::single_line_size;
use super::source;
use super::text_width;
use crate::falling_geometry;
use crate::layout;
use crate::learning;
use crate::midi;
use crate::note_visuals;
use crate::parts;
use crate::play_title_bar;
use crate::sheet_user_notes;
use gtk4::cairo;
use gtk4::cairo::Context;
use std::time::Instant;

pub(crate) const CAPTION_FADE_SECONDS: f64 = 0.09;

pub(crate) fn caption_color(held: bool) -> Color {
    if held {
        Color::rgba(0.72, 0.82, 0.92, 1.)
    } else {
        WHITE
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CaptionDetail {
    pub(crate) attack: Option<(u64, Option<u64>)>,
    pub(crate) remaining: Option<f64>,
    pub(crate) hand: Option<Color>,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct CaptionDetails {
    pub(crate) aids: play_title_bar::CaptionAids,
    pub(crate) speed: f64,
    pub(crate) notes: std::collections::BTreeMap<String, CaptionDetail>,
    pub(crate) chord: String,
    pub(crate) next: String,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CaptionMotion {
    pub(crate) from_x: f64,
    pub(crate) to_x: f64,
    pub(crate) started: Instant,
    pub(crate) seconds: f64,
    pub(crate) lift: f64,
}
impl CaptionMotion {
    pub(crate) fn progress(self, now: Instant, reduce: bool) -> f64 {
        if reduce {
            1.
        } else {
            (now.saturating_duration_since(self.started).as_secs_f64() / self.seconds.max(0.001))
                .clamp(0., 1.)
        }
    }
    pub(crate) fn position(self, now: Instant, reduce: bool) -> (f64, f64) {
        let t = self.progress(now, reduce);
        let eased = t * t * (3. - 2. * t);
        (
            self.from_x + (self.to_x - self.from_x) * eased,
            -self.lift * 4. * t * (1. - t),
        )
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CaptionInk {
    pub(crate) x: f64,
    pub(crate) width: f64,
    pub(crate) baseline: f64,
    pub(crate) size: f64,
    pub(crate) held: bool,
    pub(crate) from: Color,
    pub(crate) since: Instant,
    pub(crate) target: Color,
    pub(crate) attack: Option<(u64, Option<u64>)>,
    pub(crate) pulse_since: Option<Instant>,
}
impl CaptionInk {
    pub(crate) fn sample(&self, now: Instant, reduce: bool) -> Color {
        let t = if reduce {
            1.
        } else {
            (now.saturating_duration_since(self.since).as_secs_f64() / CAPTION_FADE_SECONDS)
                .clamp(0., 1.)
        };
        let target = self.target;
        if t >= 1. {
            return target;
        }
        Color::rgba(
            self.from.r + (target.r - self.from.r) * t,
            self.from.g + (target.g - self.from.g) * t,
            self.from.b + (target.b - self.from.b) * t,
            self.from.a + (1. - self.from.a) * t,
        )
    }
}

#[derive(Clone)]
pub(crate) struct CaptionRetiring {
    pub(crate) name: String,
    pub(crate) ink: CaptionInk,
    pub(crate) color: Color,
    pub(crate) since: Instant,
}
#[derive(Clone, Default)]
pub(crate) struct CaptionVisual {
    pub(crate) bounds: Option<(f64, f64, f64)>,
    pub(crate) active: std::collections::BTreeMap<String, CaptionInk>,
    pub(crate) retiring: Vec<CaptionRetiring>,
    pub(crate) needs_frame: bool,
    pub(crate) details: CaptionDetails,
    pub(crate) motions: std::collections::BTreeMap<String, CaptionMotion>,
    pub(crate) punctuation: std::collections::BTreeMap<String, CaptionMotion>,
}
impl CaptionVisual {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}
pub(crate) struct CaptionRun {
    pub(crate) text: String,
    pub(crate) note: bool,
    pub(crate) held: bool,
}
pub(crate) fn caption_runs(held: &str, fresh: &str) -> Vec<CaptionRun> {
    let mut runs = Vec::new();
    for (text, held) in [(held, true), (fresh, false)] {
        let mut name = String::new();
        for ch in text.chars() {
            if ch.is_whitespace() || matches!(ch, '(' | ')' | '+') {
                if !name.is_empty() {
                    runs.push(CaptionRun {
                        text: std::mem::take(&mut name),
                        note: true,
                        held,
                    });
                }
                runs.push(CaptionRun {
                    text: ch.to_string(),
                    note: false,
                    held,
                });
            } else {
                name.push(ch);
            }
        }
        if !name.is_empty() {
            runs.push(CaptionRun {
                text: name,
                note: true,
                held,
            });
        }
    }
    runs
}
pub(crate) fn caption_advances(ctx: &Context, runs: &[CaptionRun], size: f64) -> Vec<f64> {
    select_ui_face(ctx, "Sans", true);
    ctx.set_font_size(size);
    runs.iter()
        .map(|run| ctx.text_extents(&run.text).map_or(0., |e| e.x_advance()))
        .collect()
}
pub(crate) fn caption_origin(
    runs: &[CaptionRun],
    widths: &[f64],
    left: f64,
    right: f64,
    previous: &std::collections::BTreeMap<String, CaptionInk>,
) -> f64 {
    let natural = right - widths.iter().sum::<f64>();
    // Reserve at most a few note widths. Only genuinely retained notes
    // constrain placement; a historical offset cannot accumulate forever.
    // Reclaim the reserve on a new phrase or when the actual chord is dense.
    let slack = (right - left).max(0.) * 0.24;
    let mut x = natural;
    let mut offset = 0.;
    for (run, width) in runs.iter().zip(widths) {
        if run.note
            && let Some(old) = previous.get(&run.text)
        {
            x = x.min(old.x - offset);
        }
        offset += width;
    }
    x.max(natural - slack).max(left)
}

/// Title and note caption share a row, but never a horizontal allocation.
/// Retained pitches constrain the next origin: a shorter chord cannot
/// drag them back to the right. Reflow only at the finite left boundary.
pub(crate) fn draw_centered_song_caption(
    ctx: &Context,
    row: layout::Rect,
    title: &str,
    segments: (&str, &str),
    visual: &mut CaptionVisual,
    now: Instant,
    reduce: bool,
) {
    let (held, fresh) = segments;
    let center = row.x + row.w / 2.;
    let y = row.y + row.h / 2.;
    let title_size = single_line_size(ctx, title, 17., row.w * 0.48, false);
    let title_width = text_width(ctx, title, title_size, false);
    let _ = ctx.save();
    ctx.rectangle(row.x, row.y, row.w, row.h);
    ctx.clip();
    label(ctx, title, center, y, title_size, WHITE, true, false);
    let right = row.x + row.w - 10.;
    let left = center + title_width / 2. + 14.;
    let bounds = (left, right, y);
    if visual.bounds != Some(bounds) {
        let details = std::mem::take(&mut visual.details);
        visual.clear();
        visual.details = details;
        visual.bounds = Some(bounds);
    }
    visual.needs_frame = false;
    let previous = std::mem::take(&mut visual.active);
    let previous_motion = std::mem::take(&mut visual.motions);
    let previous_punctuation = std::mem::take(&mut visual.punctuation);
    let animate = visual.details.aids.0[0] && !reduce;
    let seconds = (0.13 / visual.details.speed.max(1.)).clamp(0.045, 0.13);
    let show_extra = !visual.details.chord.is_empty() || !visual.details.next.is_empty();
    // Reserve the auxiliary baseline even between chord names: notes must
    // not jump vertically merely because the next chord is outside the horizon.
    let reserve_extra = visual.details.aids.0[4] || visual.details.aids.0[5];
    let runs = caption_runs(held, fresh);
    let mut occupied = None;
    if right - left > 2. && !runs.is_empty() {
        let caption = format!("{held}{fresh}");
        // Fit only the CURRENT text. Historical placement never affects font size.
        let mut size = single_line_size(ctx, &caption, 15., right - left - 2., true);
        let mut widths = caption_advances(ctx, &runs, size);
        while size > 0.05 && widths.iter().sum::<f64>() > right - left {
            size *= 0.95;
            widths = caption_advances(ctx, &runs, size);
        }
        let mut x = caption_origin(&runs, &widths, left, right, &previous);
        if size > 0.05 {
            let baseline = ctx
                .font_extents()
                .map_or(y, |e| y + (e.ascent() - e.descent()) / 2.)
                - if reserve_extra { 7. } else { 0. };
            let end = x + widths.iter().sum::<f64>();
            occupied = Some((x, end));
            let _ = ctx.save();
            ctx.rectangle(left - 4., row.y, right + 10. - (left - 4.), row.h);
            ctx.clip();
            rect(
                ctx,
                (x - 6.).max(left - 4.),
                row.y,
                right + 10. - (x - 6.).max(left - 4.),
                row.h,
                Color::rgba(0., 0., 0., 0.32),
            );
            for (run, width) in runs.iter().zip(widths) {
                let mut draw_x = x;
                let mut dy = 0.;
                let mut pulse = 0.;
                let color = if run.note {
                    let detail = visual
                        .details
                        .notes
                        .get(&run.text)
                        .cloned()
                        .unwrap_or_default();
                    let base = caption_color(run.held);
                    let target = if visual.details.aids.0[3] {
                        detail.hand.map_or(base, |c| {
                            let weight = if run.held { 0.45 } else { 0.60 };
                            Color::rgba(
                                base.r * (1. - weight) + c.r * weight,
                                base.g * (1. - weight) + c.g * weight,
                                base.b * (1. - weight) + c.b * weight,
                                1.,
                            )
                        })
                    } else {
                        base
                    };
                    let mut ink =
                        if let Some(old) = previous.get(&run.text) {
                            let mut ink = old.clone();
                            if old.target != target || old.held != run.held {
                                ink.from = old.sample(now, reduce);
                                ink.target = target;
                                ink.held = run.held;
                                ink.since = now;
                            }
                            if detail.attack.zip(old.attack).is_some_and(|(new, old)| {
                                f64::from_bits(new.0) > f64::from_bits(old.0)
                            }) {
                                ink.pulse_since = Some(now);
                            }
                            ink
                        } else {
                            CaptionInk {
                                x,
                                width,
                                baseline,
                                size,
                                held: run.held,
                                from: target.with_alpha(0.70),
                                since: now,
                                target,
                                attack: detail.attack,
                                pulse_since: None,
                            }
                        };
                    ink.attack = detail.attack;
                    let moving = previous.get(&run.text).map(|old| {
                        let old_motion = previous_motion.get(&run.text);
                        let from = old_motion.map_or(old.x, |m| m.position(now, !animate).0);
                        if let Some(m) = old_motion.filter(|m| (m.to_x - x).abs() < 0.01) {
                            *m
                        } else {
                            CaptionMotion {
                                from_x: from,
                                to_x: x,
                                started: now,
                                seconds,
                                lift: if !old.held && run.held { 4. } else { 0. },
                            }
                        }
                    });
                    if let Some(m) = moving.filter(|m| animate && (m.to_x - m.from_x).abs() > 0.01)
                    {
                        (draw_x, dy) = m.position(now, false);
                        visual.needs_frame |= m.progress(now, false) < 1.;
                        visual.motions.insert(run.text.clone(), m);
                    }
                    if visual.details.aids.0[2]
                        && !reduce
                        && let Some(since) = ink.pulse_since
                    {
                        pulse = (1. - now.saturating_duration_since(since).as_secs_f64() / 0.12)
                            .clamp(0., 1.);
                        visual.needs_frame |= pulse > 0.;
                    }
                    ink.x = x;
                    ink.width = width;
                    ink.size = size;
                    ink.baseline = baseline;
                    let color = ink.sample(now, reduce);
                    visual.needs_frame |= !reduce && color != target;
                    visual.active.insert(run.text.clone(), ink);
                    color
                } else {
                    // The two parentheses move continuously with the group.
                    if animate && matches!(run.text.as_str(), "(" | ")") {
                        let motion = previous_punctuation.get(&run.text).map_or(
                            CaptionMotion {
                                from_x: x,
                                to_x: x,
                                started: now,
                                seconds,
                                lift: 0.,
                            },
                            |m| {
                                if (m.to_x - x).abs() < 0.01 {
                                    *m
                                } else {
                                    CaptionMotion {
                                        from_x: m.position(now, false).0,
                                        to_x: x,
                                        started: now,
                                        seconds,
                                        lift: 0.,
                                    }
                                }
                            },
                        );
                        draw_x = motion.position(now, false).0;
                        visual.needs_frame |= motion.progress(now, false) < 1.
                            && (motion.from_x - motion.to_x).abs() > 0.01;
                        visual.punctuation.insert(run.text.clone(), motion);
                    }
                    caption_color(run.held)
                };
                if pulse > 0. && run.note {
                    rounded(
                        ctx,
                        draw_x - 1.,
                        baseline + dy - size,
                        width + 2.,
                        size + 4.,
                        3.,
                        Color::rgba(1., 1., 1., 0.22 * pulse),
                    );
                }
                source(ctx, color);
                ctx.move_to(draw_x, baseline + dy);
                let _ = ctx.show_text(&run.text);
                if run.note
                    && visual.details.aids.0[1]
                    && let Some(fraction) = visual
                        .details
                        .notes
                        .get(&run.text)
                        .and_then(|d| d.remaining)
                {
                    let track_y = baseline + dy + 3.;
                    rect(
                        ctx,
                        draw_x,
                        track_y,
                        width,
                        1.8,
                        Color::rgba(1., 1., 1., 0.15),
                    );
                    rect(
                        ctx,
                        draw_x,
                        track_y,
                        width * fraction,
                        1.8,
                        color.with_alpha(0.8),
                    );
                }
                x += width;
            }
            let _ = ctx.restore();
        }
    }
    // Additional information uses a separate, small line: the active
    // note expression itself never wraps and the song title stays fixed.
    if show_extra {
        let auxiliary = [visual.details.chord.as_str(), visual.details.next.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ");
        let size = single_line_size(ctx, &auxiliary, 10., (right - left - 2.).max(0.), false);
        if size >= 5. {
            let width = text_width(ctx, &auxiliary, size, false);
            label(
                ctx,
                &auxiliary,
                right - width,
                row.y + row.h - 8.,
                size,
                Color::rgba(0.65, 0.73, 0.82, 1.),
                false,
                false,
            );
        }
    }
    // A released note can fade in its former, now vacant space. Never
    // overlay a newly played note or separator with an obsolete glyph.
    if reduce {
        visual.retiring.clear();
    } else {
        for (name, ink) in previous {
            if !visual.active.contains_key(&name) {
                visual.retiring.push(CaptionRetiring {
                    name,
                    color: ink.sample(now, false),
                    ink,
                    since: now,
                });
            }
        }
        visual.retiring.retain(|old| {
            now.saturating_duration_since(old.since).as_secs_f64() < CAPTION_FADE_SECONDS
                && !visual.active.contains_key(&old.name)
                && old.ink.x >= left
                && old.ink.x + old.ink.width <= right
                && occupied.is_none_or(|(a, b)| old.ink.x + old.ink.width <= a || old.ink.x >= b)
        });
        for old in &visual.retiring {
            let fade =
                1. - now.saturating_duration_since(old.since).as_secs_f64() / CAPTION_FADE_SECONDS;
            select_ui_face(ctx, "Sans", true);
            ctx.set_font_size(old.ink.size);
            source(ctx, old.color.with_alpha(fade));
            ctx.move_to(old.ink.x, old.ink.baseline);
            let _ = ctx.show_text(&old.name);
        }
        visual.needs_frame |= !visual.retiring.is_empty();
    }
    let _ = ctx.restore();
}

/// Centred white text with a dark outline (`fontEffect="outline"`).
pub(crate) fn outlined_label(ctx: &Context, s: &str, x: f64, y: f64, size: f64) {
    let outline = Color::rgba(0., 0., 0., 0.85);
    for (dx, dy) in [(-1.5, 0.), (1.5, 0.), (0., -1.5), (0., 1.5)] {
        label(ctx, s, x + dx, y + dy, size, outline, true, true);
    }
    label(ctx, s, x, y, size, WHITE, true, true);
}
/// Clip the label to the actual painted note and follow its lower end.
/// Note-name placement on its bar, including visible bounds and size.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FallingNameFit {
    pub(crate) x0: f64,
    pub(crate) y0: f64,
    pub(crate) x1: f64,
    pub(crate) y1: f64,
    pub(crate) size: f64,
}
pub(crate) fn falling_note_name_fit(
    ctx: &Context,
    note: falling_geometry::NoteRect,
    clip: layout::Rect,
    name: &str,
    preferred_size: f64,
    reserve: f64,
) -> Option<FallingNameFit> {
    let x0 = note.x.max(clip.x);
    let x1 = (note.x + note.w).min(clip.x + clip.w);
    let y0 = (note.y + reserve).max(clip.y);
    let y1 = (note.y + note.h).min(clip.y + clip.h);
    if x1 - x0 < 8. || y1 - y0 < 8. {
        return None;
    }
    // Measuring text changes the current font; isolate that operation.
    let _ = ctx.save();
    let size = single_line_size(
        ctx,
        name,
        preferred_size.min(16.).min(y1 - y0 - 3.),
        x1 - x0 - 4.,
        true,
    );
    let _ = ctx.restore();
    (size >= 5.).then_some(FallingNameFit {
        x0,
        y0,
        x1,
        y1,
        size,
    })
}
/// Outlined note-name glyphs without clipping; GSK applies the clip.
pub(crate) fn paint_falling_note_name_glyphs(ctx: &Context, name: &str, fit: FallingNameFit) {
    ctx.set_operator(cairo::Operator::Over);
    select_ui_face(ctx, "Sans", true);
    ctx.set_font_size(fit.size);
    if let Ok(ink) = ctx.text_extents(name) {
        // A single thin glyph outline, not four offset black copies.
        // Do not tint the texture, fill a background, or alter bar alpha.
        let x = (fit.x0 + fit.x1 - ink.width()) / 2. - ink.x_bearing();
        let y = fit.y1 - 2. - ink.height() - ink.y_bearing();
        ctx.move_to(x, y);
        ctx.text_path(name);
        ctx.set_line_join(cairo::LineJoin::Round);
        ctx.set_line_width((fit.size * 0.045).clamp(0.25, 0.65));
        source(ctx, Color::rgba(0., 0., 0., 0.65));
        let _ = ctx.stroke_preserve();
        source(ctx, WHITE);
        let _ = ctx.fill();
    }
    ctx.new_path();
}
pub(crate) fn paint_falling_note_name(
    ctx: &Context,
    note: falling_geometry::NoteRect,
    clip: layout::Rect,
    name: &str,
    preferred_size: f64,
    reserve: f64,
) {
    let Some(fit) = falling_note_name_fit(ctx, note, clip, name, preferred_size, reserve) else {
        return;
    };
    // Cairo save/restore does not preserve the current path. Isolate
    // even the measurement and path construction from the bar renderer.
    let Ok(path) = ctx.copy_path() else { return };
    let _ = ctx.save();
    ctx.new_path();
    ctx.rectangle(fit.x0, fit.y0, fit.x1 - fit.x0, fit.y1 - fit.y0);
    ctx.clip();
    paint_falling_note_name_glyphs(ctx, name, fit);
    ctx.new_path();
    let _ = ctx.restore();
    ctx.append_path(&path);
}

impl State {
    /// Derive visual feedback from the same source identities and projected
    /// time intervals as the falling-note layer, not a pitch-only lookup.
    pub(crate) fn played_note_feedback(
        &self,
    ) -> (
        std::collections::BTreeSet<u8>,
        sheet_user_notes::UserNotes,
        sheet_user_notes::UserNotes,
        std::collections::BTreeSet<(u8, u64)>,
    ) {
        let manual: std::collections::BTreeSet<u8> = self
            .pressed
            .iter()
            .chain(&self.midi_pressed)
            .filter_map(|&(channel, pitch)| {
                (!crate::synth::EXTERNAL_PERCUSSION_LANES.contains(&channel)).then_some(pitch)
            })
            .collect();
        let mut pitches = manual.clone();
        let mut caption_attacks = std::collections::BTreeSet::new();
        let mut auto = sheet_user_notes::UserNotes::default();
        let mut matched = sheet_user_notes::UserNotes::default();
        if let (Some(song), Some(index)) = (&self.song, &self.visible_notes) {
            let exercise = self.practice_session.lesson.as_ref().map(|l| l.track());
            let auto_playing = (self.playing
                && (exercise.is_none() || self.practice_session.rhythm.is_some()))
                || self.accompaniment_until.is_some();
            index.visit_timed(song, self.transport_clock.seconds, 0., |n, (start, end)| {
                if !(start <= self.transport_clock.seconds && self.transport_clock.seconds < end)
                    || n.channel == 9
                {
                    return;
                }
                if auto_playing
                    && self.parts.as_ref().is_none_or(|parts| {
                        parts.note_audible(n)
                            && parts.note_role(n) != Some(parts::Role::Discard)
                            && !exercise.is_some_and(|track| {
                                (track == midi::ALL_TRACKS || n.track == track)
                                    && parts
                                        .note_role(n)
                                        .is_some_and(|role| role.playable(self.practice_hand))
                            })
                    })
                {
                    pitches.insert(n.pitch);
                    caption_attacks.insert((n.pitch, start.to_bits()));
                    if let Some((order, _)) = n.source_order {
                        auto.press(n.pitch, Some(order));
                    }
                }
                if exercise.is_none()
                    && self.practice_session.rhythm.is_none()
                    && manual.contains(&n.pitch)
                    && let Some((order, _)) = n.source_order
                {
                    matched.press(n.pitch, Some(order));
                }
            });
        }
        (pitches, auto, matched, caption_attacks)
    }
    pub(crate) fn caption_details(
        &self,
        active: &std::collections::BTreeSet<u8>,
        attacks: &std::collections::BTreeSet<(u8, u64)>,
    ) -> CaptionDetails {
        let visible = self.note_caption.visible_pitches(active);
        let mut details = CaptionDetails {
            aids: self.caption_aids,
            speed: self.transport_clock.speed,
            ..Default::default()
        };
        for &pitch in &visible {
            details.notes.insert(
                learning::note_name(pitch),
                CaptionDetail {
                    attack: self.note_caption.attack_identity(pitch),
                    ..Default::default()
                },
            );
        }
        if self.caption_aids.0[4] {
            details.chord = play_title_bar::chord_name(&visible).unwrap_or_default();
        }
        if let (Some(song), Some(index)) = (&self.song, &self.visible_notes) {
            let mut next_at = f64::INFINITY;
            let mut next = std::collections::BTreeSet::new();
            let mut end_times = std::collections::BTreeMap::new();
            let mut ambiguous = std::collections::BTreeSet::new();
            let horizon = if self.caption_aids.0[5] && !self.free_session.free_play {
                self.transport_clock.speed.clamp(0., 5.) * 1.25
            } else {
                0.
            };
            index.visit_timed(
                song,
                self.transport_clock.seconds,
                horizon,
                |n, (start, end)| {
                    if n.channel == 9 {
                        return;
                    }
                    let role = self.parts.as_ref().and_then(|p| p.note_role(n));
                    if role == Some(parts::Role::Discard) {
                        return;
                    }
                    let audible = self.parts.as_ref().is_none_or(|p| p.note_audible(n));
                    let expected = role.is_some_and(|r| r.playable(self.practice_hand));
                    if start > self.transport_clock.seconds + 0.000001 {
                        if horizon > 0.
                            && (audible || expected)
                            && (self.practice_session.lesson.is_none() || expected)
                        {
                            if start < next_at {
                                next_at = start;
                                next.clear();
                            }
                            if (start - next_at).abs() < 0.000001 {
                                next.insert(n.pitch);
                            }
                        }
                        return;
                    }
                    if end <= self.transport_clock.seconds {
                        return;
                    }
                    // The playback snapshot can already contain a new automatic
                    // attack before the presentation tracker has observed it.
                    // Use the same authoritative snapshot for its duration;
                    // only a paused caption needs the frozen tracker.
                    let automatic = audible
                        && (attacks.contains(&(n.pitch, start.to_bits()))
                            || (!self.playing
                                && self.note_caption.is_frozen()
                                && self.note_caption.score_voice(n.pitch, start)));
                    let manual = self.pressed.iter().any(|&(_, p)| p == n.pitch)
                        || self.midi_pressed.iter().any(|&(_, p)| p == n.pitch);
                    if !automatic && !(manual && (audible || expected)) {
                        return;
                    }
                    let name = learning::note_name(n.pitch);
                    let Some(detail) = details.notes.get_mut(&name) else {
                        return;
                    };
                    if self.caption_aids.0[1]
                        && end > start
                        && end_times.get(&n.pitch).is_none_or(|last: &f64| end > *last)
                    {
                        end_times.insert(n.pitch, end);
                        detail.remaining = Some(
                            ((end - self.transport_clock.seconds) / (end - start)).clamp(0., 1.),
                        );
                    }
                    if self.caption_aids.0[3]
                        && matches!(
                            role,
                            Some(parts::Role::Left | parts::Role::Right | parts::Role::Both)
                        )
                    {
                        let color = note_visuals::shade(self.parts.as_ref(), n, false)
                            .map(|c| Color::rgba(c.r, c.g, c.b, 1.));
                        if detail.hand.is_some() && detail.hand != color {
                            ambiguous.insert(n.pitch);
                        }
                        if !ambiguous.contains(&n.pitch) {
                            detail.hand = color;
                        } else {
                            detail.hand = None;
                        }
                    }
                },
            );
            if !next.is_empty() {
                details.next = format!(
                    "À suivre : {}",
                    next.into_iter()
                        .map(learning::note_name)
                        .collect::<Vec<_>>()
                        .join(" + ")
                );
            }
        }
        details
    }
    pub(crate) fn reconcile_caption_manual(&mut self) {
        self.note_caption.retain_manual(|midi, source, pitch| {
            if midi {
                self.midi_pressed.contains(&(source, pitch))
            } else {
                self.pressed.contains(&(source, pitch))
            }
        });
    }
    pub(crate) fn refresh_note_caption(&mut self) {
        self.reconcile_caption_manual();
        // Reconcile from the complete held-key snapshot before publishing.
        // The event tracker alone may lag a reconstructed or replayed key.
        for &(source, pitch) in &self.pressed {
            self.note_caption.press(false, source, pitch, 0.);
        }
        for &(source, pitch) in &self.midi_pressed {
            if !crate::synth::EXTERNAL_PERCUSSION_LANES.contains(&source) {
                self.note_caption.press(true, source, pitch, 0.);
            }
        }
        if self.screen == Screen::Play && (self.playing || self.accompaniment_until.is_some()) {
            let (_, _, _, auto) = self.played_note_feedback();
            self.note_caption.sync_auto(
                &auto,
                self.transport_clock.seconds,
                self.transport_clock.speed,
            );
            self.paused_sheet_auto.clear();
        } else if self.screen != Screen::Play || !self.note_caption.is_frozen() {
            self.note_caption.reset_auto();
            self.paused_sheet_auto.clear();
            if self.screen != Screen::Play {
                self.caption_visual.get_mut().clear();
            }
        }
    }
}

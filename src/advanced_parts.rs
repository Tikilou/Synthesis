// SPDX-License-Identifier: AGPL-3.0-only
//! Instrument editor geometry and scrolling. Two 340 px cards fit per row.
use crate::layout::Rect;

pub const CARD_W: f64 = 340.;
pub const CARD_H: f64 = 137.;
pub const GAP: f64 = 20.;
pub const ROW_HEIGHT: f64 = CARD_H + GAP;
pub const PANE_TOP: f64 = 44.;
pub const PANE_HEIGHT: f64 = 672.;
pub const PANE_BOTTOM: f64 = PANE_TOP + PANE_HEIGHT;
pub const VISIBLE_WITH_PARTIAL_ROW: usize = 10;

/// The instrument list has 20 px top and bottom padding;
/// a partial bottom row is scrollable.
pub fn native_scroll_limit(count: usize) -> f64 {
    let rows = count.div_ceil(2);
    if rows == 0 {
        return 0.;
    }
    (64. + (rows - 1) as f64 * ROW_HEIGHT + CARD_H + 20. - PANE_BOTTOM).max(0.)
}
pub fn scroll_offset_fraction(scroll: f64) -> f64 {
    if !scroll.is_finite() || scroll < 0. {
        0.
    } else {
        scroll % ROW_HEIGHT
    }
}
pub fn first_visible_at(scroll: f64) -> usize {
    if !scroll.is_finite() || scroll < 0. {
        0
    } else {
        (scroll / ROW_HEIGHT).floor() as usize * 2
    }
}
pub fn scrollbar_thumb(count: usize, current: f64) -> Option<(f64, f64)> {
    let maximum = native_scroll_limit(count);
    if maximum <= 0. {
        return None;
    }
    let height = PANE_HEIGHT * PANE_HEIGHT / (PANE_HEIGHT + maximum);
    let travel = PANE_HEIGHT - height;
    let y = PANE_TOP + current.clamp(0., maximum) / maximum * travel;
    Some((y, height))
}
/// Cursor-based position for a scrollbar drag. Unlike track clicks, allow
/// the pointer to leave the track while still clamping at its endpoints.
pub fn scrollbar_drag_position(count: usize, y: f64) -> Option<f64> {
    let maximum = native_scroll_limit(count);
    if maximum <= 0. || !y.is_finite() {
        return None;
    }
    let (_, height) = scrollbar_thumb(count, 0.)?;
    let travel = PANE_HEIGHT - height;
    if travel <= 0. {
        return Some(0.);
    }
    Some(((y - PANE_TOP - height * 0.5) / travel).clamp(0., 1.) * maximum)
}
pub fn scrollbar_click(count: usize, y: f64) -> Option<f64> {
    if !(PANE_TOP..PANE_BOTTOM).contains(&y) {
        return None;
    }
    scrollbar_drag_position(count, y)
}
pub fn scroll_pixels(current: f64, count: usize, dy: f64) -> f64 {
    if !dy.is_finite() || !current.is_finite() || current < 0. {
        return current.max(0.);
    }
    if dy == 0. {
        return current;
    }
    let maximum = native_scroll_limit(count).max(current);
    (current + dy * 48.).clamp(0., maximum)
}
pub const VISIBLE: usize = 8;
/// Shared geometry for drawing, pointer input and keyboard focus.
pub(crate) fn split_threshold_buttons(width: f64) -> [Rect; 2] {
    [width / 2. - 175., width / 2. + 120.].map(|x| Rect {
        x,
        y: 614.,
        w: 55.,
        h: 40.,
    })
}

pub(crate) fn split_apply_button(width: f64) -> Rect {
    Rect {
        x: width / 2. - 102.5,
        y: 2.,
        w: 205.,
        h: 39.,
    }
}

/// The piano roll is a semitone grid. Its displayed range may be cropped,
/// but the persisted gesture coordinate is always the full MIDI 0..127 axis.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SplitPlot {
    pub rect: Rect,
    pub low: u8,
    pub high: u8,
}
impl SplitPlot {
    pub fn new(width: f64, threshold: u8, pitches: impl Iterator<Item = u8>) -> Self {
        let (low, high) =
            pitches.fold((threshold, threshold), |(lo, hi), p| (lo.min(p), hi.max(p)));
        let mut low = low.saturating_sub(6);
        let mut high = high.saturating_add(6).min(127);
        if high - low < 23 {
            let missing = 23 - (high - low);
            low = low.saturating_sub(missing / 2);
            high = low.saturating_add(23).min(127);
            low = high - 23;
        }
        Self {
            rect: Rect {
                x: 50.,
                y: 200.,
                w: width - 100.,
                h: 388.,
            },
            low,
            high,
        }
    }
    pub fn row_height(self) -> f64 {
        self.rect.h / (f64::from(self.high - self.low) + 1.)
    }
    pub fn stored_y(self, ordinate: f32) -> f64 {
        self.rect.y
            + (f64::from(ordinate) * 127. - f64::from(127 - self.high) + 0.5) * self.row_height()
    }
    pub fn pitch_y(self, pitch: u8) -> f64 {
        self.stored_y(crate::native_split::preview_y(pitch))
    }
    pub fn ordinate_at(self, y: f64) -> f32 {
        ((f64::from(127 - self.high) + (y - self.rect.y) / self.row_height() - 0.5) / 127.)
            .clamp(0., 1.) as f32
    }
    pub fn contains(self, x: f64, y: f64) -> bool {
        self.rect.hit(x, y)
    }
}

/// The full-width timeline is at y=44, height=47, without side margins.
pub const TIMELINE_Y: f64 = 44.;
pub const TIMELINE_H: f64 = 47.;
pub fn timeline_seconds(width: f64, x: f64, duration: f64) -> Option<f64> {
    if !width.is_finite()
        || width <= 0.
        || !x.is_finite()
        || !(0. ..width).contains(&x)
        || !duration.is_finite()
        || duration < 0.
    {
        return None;
    }
    Some((x / width * duration).clamp(0., duration))
}
pub fn timeline_x(width: f64, seconds: f64, duration: f64) -> f64 {
    if width <= 0. || duration <= 0. || !seconds.is_finite() {
        0.
    } else {
        (seconds / duration * width).clamp(0., width)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDecisionButton {
    Accept,
    Cancel,
}

/// The split decision popup remains hidden until explicitly opened.
/// Hit testing is shared by the editor and regressions, so a click at a former
/// button location cannot silently commit an unconfirmed split.
pub fn split_decision_hit(
    stage_width: f64,
    visible: bool,
    x: f64,
    y: f64,
) -> Option<SplitDecisionButton> {
    if !visible || !stage_width.is_finite() || !x.is_finite() || !y.is_finite() {
        return None;
    }
    let accept = Rect {
        x: stage_width - 312.,
        y: 701.,
        w: 146.,
        h: 48.,
    };
    let cancel = Rect {
        x: stage_width - 154.,
        y: 701.,
        w: 146.,
        h: 48.,
    };
    if accept.hit(x, y) {
        Some(SplitDecisionButton::Accept)
    } else if cancel.hit(x, y) {
        Some(SplitDecisionButton::Cancel)
    } else {
        None
    }
}

pub const ROLE_CHOICES: [crate::parts::Role; 6] = crate::parts::Role::OPTIONS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    Instrument,
    Preview,
    Mode,
    Color,
    Audible,
}
pub fn card(stage_width: f64, index: usize) -> Rect {
    let start = (stage_width - (2. * CARD_W + GAP)) / 2.;
    Rect {
        x: start + (index % 2) as f64 * (CARD_W + GAP),
        y: 64. + (index / 2) as f64 * (CARD_H + GAP),
        w: CARD_W,
        h: CARD_H,
    }
}
pub fn hit_card(stage_width: f64, x: f64, y: f64) -> Option<(usize, Area)> {
    for i in 0..VISIBLE_WITH_PARTIAL_ROW {
        let r = card(stage_width, i);
        if r.hit(x, y) {
            let dx = x - r.x;
            let dy = y - r.y;
            // The 44x70 px preview overlaps the controls by 2 px.
            // Resolve its top-right hit area first.
            let area = if dx >= 296. && dy < 70. {
                Area::Preview
            } else if dy < 68. {
                Area::Instrument
            } else if dx < 184. {
                Area::Mode
            } else if dx < 262. {
                Area::Color
            } else {
                Area::Audible
            };
            return Some((i, area));
        }
    }
    None
}
/// Absolute offset for an overlapping view, unlike the older discrete page
/// mapping. Preserve drag source identity while scrolling card rows.
pub fn drag_copy_from_start(
    stage_width: f64,
    first: usize,
    part_count: usize,
    source: (f64, f64),
    target: (f64, f64),
) -> Option<(usize, usize, Area)> {
    let (from_slot, from_area) = hit_card(stage_width, source.0, source.1)?;
    let (to_slot, to_area) = hit_card(stage_width, target.0, target.1)?;
    if from_slot == to_slot
        || from_area != to_area
        || !matches!(from_area, Area::Mode | Area::Color)
    {
        return None;
    }
    let from = first.checked_add(from_slot)?;
    let to = first.checked_add(to_slot)?;
    (from < part_count && to < part_count).then_some((from, to, from_area))
}

pub fn pages(count: usize) -> usize {
    count.div_ceil(VISIBLE).max(1)
}
/// Resolve a drag to absolute instrument indices, including the current page.
/// A drop onto another kind of control, an empty card or an out-of-bounds
/// page is not an instrument-copy action.
#[cfg(test)]
pub fn drag_copy_selection(
    stage_width: f64,
    page: usize,
    part_count: usize,
    source: (f64, f64),
    target: (f64, f64),
) -> Option<(usize, usize, Area)> {
    let (from_slot, from_area) = hit_card(stage_width, source.0, source.1)?;
    let (to_slot, to_area) = hit_card(stage_width, target.0, target.1)?;
    if from_slot == to_slot
        || from_area != to_area
        || !matches!(from_area, Area::Mode | Area::Color)
    {
        return None;
    }
    let base = page.checked_mul(VISIBLE)?;
    let from = base.checked_add(from_slot)?;
    let to = base.checked_add(to_slot)?;
    (from < part_count && to < part_count).then_some((from, to, from_area))
}
/// Color popup buttons are 60x44, in a column flow layout
/// padding 6 and horizontal column spacing 10. The outer popup has
/// softEdgeWindow border and three columns background/left/right when
/// multiple categories are present (excludeHidden=1).
pub const COLOR_SWATCH_W: f64 = 60.;
pub const COLOR_SWATCH_H: f64 = 44.;
pub const COLOR_ROW_STEP: f64 = 50.;
pub const COLOR_COL_STEP: f64 = 70.;
pub const COLOR_PAD: f64 = 20.;
pub const COLOR_HEADER_H: f64 = 40.;
pub const COLOR_OPTIONS: usize = 8; // automatic + seven legacy palette entries
#[cfg(test)]
pub fn color_picker(stage_width: f64, stage_height: f64, index: usize, split: bool) -> Rect {
    color_picker_columns(
        stage_width,
        stage_height,
        index,
        if split { &[0, 1, 2] } else { &[0] },
    )
}
pub fn color_picker_columns(
    stage_width: f64,
    _stage_height: f64,
    index: usize,
    columns: &[u8],
) -> Rect {
    let cell = card(stage_width, index);
    let count = columns.len().clamp(1, 3);
    let width = COLOR_PAD * 2.
        + count as f64 * COLOR_SWATCH_W
        + (count - 1) as f64 * (COLOR_COL_STEP - COLOR_SWATCH_W);
    let height = COLOR_PAD * 2.
        + COLOR_HEADER_H
        + COLOR_SWATCH_H
        + (COLOR_OPTIONS - 1) as f64 * COLOR_ROW_STEP;
    Rect {
        x: (cell.x + 184.).min(stage_width - width - 5.).max(0.),
        y: cell.y + 68.,
        w: width,
        h: height,
    }
}
/// Returns the actual category and palette choice. A gap, icon header, or
/// popup frame is not a color button, and must never save any setting.
#[cfg(test)]
pub fn color_popup_choice(popup: Rect, split: bool, x: f64, y: f64) -> Option<(u8, u8)> {
    color_popup_choice_columns(popup, if split { &[0, 1, 2] } else { &[0] }, x, y)
}
/// Return the *native channel ID* rather than its visible position.
/// When only Left/Right appears it occupies the first popup column.
pub fn color_popup_choice_columns(popup: Rect, columns: &[u8], x: f64, y: f64) -> Option<(u8, u8)> {
    if !popup.hit(x, y) {
        return None;
    }
    let dx = x - popup.x - COLOR_PAD;
    let dy = y - popup.y - COLOR_PAD - COLOR_HEADER_H;
    if dx < 0. || dy < 0. {
        return None;
    }
    let position = (dx / COLOR_COL_STEP).floor() as usize;
    let row = (dy / COLOR_ROW_STEP).floor() as usize;
    if position >= columns.len().min(3)
        || row >= COLOR_OPTIONS
        || dx - position as f64 * COLOR_COL_STEP >= COLOR_SWATCH_W
        || dy - row as f64 * COLOR_ROW_STEP >= COLOR_SWATCH_H
    {
        return None;
    }
    let channel = columns[position];
    (channel <= 2).then_some((channel, row as u8))
}
/// Keep a popup completely actionable inside the clipped instrument pane,
/// including when its owning card is only partially visible at the bottom.
pub fn clamp_popup_to_pane(mut popup: Rect, fraction: f64) -> Rect {
    let shift = if fraction.is_finite() { fraction } else { 0. };
    popup.y = popup
        .y
        .min(PANE_BOTTOM - popup.h + shift)
        .max(PANE_TOP + shift);
    popup
}
pub fn role_picker(stage_width: f64, stage_height: f64, index: usize) -> Rect {
    let cell = card(stage_width, index);
    Rect {
        x: cell.x,
        y: (cell.y + CARD_H - 7.).min(stage_height - 58.),
        w: CARD_W,
        h: 48.,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn popups_of_partial_bottom_cards_remain_wholly_inside_scroll_pane() {
        for fraction in [0., 1., 48., 133., 156.] {
            for split in [false, true] {
                let original = color_picker(1024., 768., 8, split);
                let popup = clamp_popup_to_pane(original, fraction);
                assert!(popup.y - fraction >= PANE_TOP);
                assert!(popup.y + popup.h - fraction <= PANE_BOTTOM);
                assert_eq!(popup.x, original.x);
                assert_eq!(popup.w, original.w);
            }
            let role = clamp_popup_to_pane(role_picker(1024., 768., 8), fraction);
            assert!(role.y - fraction >= PANE_TOP);
            assert!(role.y + role.h - fraction <= PANE_BOTTOM);
        }
        let before = role_picker(1024., 768., 0);
        assert_eq!(clamp_popup_to_pane(before, 0.), before);
        assert_eq!(clamp_popup_to_pane(before, f64::NAN), before);
    }

    #[test]
    fn native_row_scroll_overlaps_cards_and_preserves_absolute_drag_targets() {
        let first = card(1024., 0);
        let second = card(1024., 1);
        let role = |r: Rect| (r.x + 88., r.y + 105.);
        let color = |r: Rect| (r.x + 215., r.y + 105.);
        assert_eq!(native_scroll_limit(10), 133.);
        assert_eq!(native_scroll_limit(8), 0.);
        assert_eq!(scroll_pixels(0., 10, 1.), 48.);
        assert_eq!(scroll_pixels(48., 10, 1.), 96.);
        assert_eq!(scroll_pixels(96., 10, 1.), 133.);
        assert_eq!(scroll_pixels(133., 10, 1.), 133.);
        assert_eq!(scroll_pixels(133., 10, -1.), 85.);
        assert_eq!(scroll_pixels(628., 10, 1.), 628.);
        assert_eq!(scroll_pixels(628., 10, -1.), 580.);
        assert_eq!(scroll_pixels(0., 8, 1.), 0.);
        assert_eq!(scroll_pixels(0., 10, f64::NAN), 0.);
        assert_eq!(scroll_pixels(0., 10, f64::INFINITY), 0.);
        assert_eq!(first_visible_at(0.), 0);
        assert_eq!(first_visible_at(156.), 0);
        assert_eq!(first_visible_at(160.), 2);
        assert_eq!(first_visible_at(628.), 8);
        assert_eq!(scroll_offset_fraction(160.), 3.);
        assert_eq!(scroll_offset_fraction(628.), 0.);
        let (start, size) = scrollbar_thumb(10, 0.).unwrap();
        let (end, last_size) = scrollbar_thumb(10, 133.).unwrap();
        assert_eq!(start, PANE_TOP);
        assert_eq!(size, last_size);
        assert!((end + size - PANE_BOTTOM).abs() < 0.00001);
        assert!((scrollbar_click(10, 715.).unwrap() - 133.).abs() < 0.00001);
        assert_eq!(scrollbar_click(10, PANE_TOP), Some(0.));
        assert_eq!(scrollbar_thumb(8, 0.), None);
        assert_eq!(scrollbar_click(8, 200.), None);
        assert_eq!(scrollbar_click(10, f64::NAN), None);
        assert_eq!(scrollbar_click(10, PANE_BOTTOM), None);
        assert_eq!(scrollbar_drag_position(10, -50.), Some(0.));
        assert_eq!(scrollbar_drag_position(10, 10_000.), Some(133.));
        assert_eq!(scrollbar_drag_position(10, f64::NAN), None);
        assert_eq!(scrollbar_drag_position(8, 400.), None);
        assert_eq!(
            drag_copy_from_start(1024., 2, 10, role(first), role(second)),
            Some((2, 3, Area::Mode))
        );
        assert_eq!(
            drag_copy_from_start(1024., 2, 10, color(first), color(second)),
            Some((2, 3, Area::Color))
        );
        assert_eq!(
            drag_copy_from_start(1024., 8, 10, role(first), role(second)),
            Some((8, 9, Area::Mode))
        );
        assert_eq!(
            drag_copy_from_start(1024., 8, 9, role(first), role(second)),
            None
        );
        assert_eq!(
            drag_copy_from_start(1024., usize::MAX, 10, role(first), role(second)),
            None
        );
    }

    #[test]
    fn drag_copy_targets_are_page_aware_and_reject_partial_last_pages() {
        let first = card(1024., 0);
        let second = card(1024., 1);
        let role = |r: Rect| (r.x + 88., r.y + 105.);
        let tint = |r: Rect| (r.x + 214., r.y + 105.);
        assert_eq!(
            drag_copy_selection(1024., 0, 10, role(first), role(second)),
            Some((0, 1, Area::Mode))
        );
        assert_eq!(
            drag_copy_selection(1024., 1, 10, role(first), role(second)),
            Some((8, 9, Area::Mode))
        );
        assert_eq!(
            drag_copy_selection(1024., 1, 10, tint(first), tint(second)),
            Some((8, 9, Area::Color))
        );
        assert_eq!(
            drag_copy_selection(1024., 1, 9, role(first), role(second)),
            None,
            "The last partial page must not target a missing instrument"
        );
        assert_eq!(
            drag_copy_selection(1024., 2, 10, role(first), role(second)),
            None
        );
        assert_eq!(
            drag_copy_selection(1024., 1, 10, role(first), tint(second)),
            None
        );
        assert_eq!(
            drag_copy_selection(1024., 1, 10, role(first), role(first)),
            None
        );
        assert_eq!(
            drag_copy_selection(1024., usize::MAX, 10, role(first), role(second)),
            None
        );
    }

    #[test]
    fn native_split_decision_hit_requires_visible_popup_and_exact_buttons() {
        use SplitDecisionButton::{Accept, Cancel};
        assert_eq!(split_decision_hit(1024., false, 780., 722.), None);
        assert_eq!(split_decision_hit(1024., false, 915., 722.), None);
        assert_eq!(split_decision_hit(1024., true, 780., 722.), Some(Accept));
        assert_eq!(split_decision_hit(1024., true, 915., 722.), Some(Cancel));
        for (x, y) in [
            (610., 760.),
            (700., 760.),
            (700., 700.),
            (866., 722.),
            (1019., 722.),
            (780., 750.),
            (f64::NAN, 722.),
            (780., f64::INFINITY),
        ] {
            assert_eq!(split_decision_hit(1024., true, x, y), None);
        }
        assert_eq!(split_decision_hit(f64::NAN, true, 780., 722.), None);
        assert_eq!(split_decision_hit(1280., true, 1036., 722.), Some(Accept));
        assert_eq!(split_decision_hit(1280., true, 1180., 722.), Some(Cancel));
    }

    #[test]
    fn native_single_left_and_right_columns_keep_their_channel_identity() {
        for channel in [0, 1, 2] {
            let columns = [channel];
            let popup = color_picker_columns(1024., 768., 0, &columns);
            assert_eq!(popup.w, 100.);
            for row in 0..COLOR_OPTIONS {
                let x = popup.x + COLOR_PAD + 30.;
                let y = popup.y + COLOR_PAD + COLOR_HEADER_H + row as f64 * COLOR_ROW_STEP + 22.;
                assert_eq!(
                    color_popup_choice_columns(popup, &columns, x, y),
                    Some((channel, row as u8))
                );
            }
            assert_eq!(
                color_popup_choice_columns(
                    popup,
                    &columns,
                    popup.x + COLOR_PAD + COLOR_COL_STEP + 30.,
                    popup.y + COLOR_PAD + COLOR_HEADER_H + 22.
                ),
                None
            );
        }
        let all = [0, 1, 2];
        let popup = color_picker_columns(1024., 768., 0, &all);
        assert_eq!(popup.w, 240.);
        for (pos, ch) in all.into_iter().enumerate() {
            assert_eq!(
                color_popup_choice_columns(
                    popup,
                    &all,
                    popup.x + COLOR_PAD + pos as f64 * COLOR_COL_STEP + 30.,
                    popup.y + COLOR_PAD + COLOR_HEADER_H + 22.
                ),
                Some((ch, 0))
            );
        }
    }

    #[test]
    fn native_three_channel_palette_popup_is_clipped_and_row_aligned() {
        let normal = color_picker(1024., 768., 0, false);
        let split = color_picker(1024., 768., 0, true);
        assert_eq!(normal.h, 474.);
        assert_eq!(split.h, 474.);
        assert_eq!(normal.w, 100.);
        assert_eq!(split.w, 240.);
        assert_eq!(normal.x, split.x);
        assert_eq!(normal.y, split.y);
        // Vertical swatches are 60x44 px with 6 px gaps.
        let swatch = |col: f64, row: f64| {
            (
                split.x + COLOR_PAD + col * COLOR_COL_STEP + 30.,
                split.y + COLOR_PAD + COLOR_HEADER_H + row * COLOR_ROW_STEP + 22.,
            )
        };
        for channel in 0..3 {
            for choice in 0..COLOR_OPTIONS {
                let (x, y) = swatch(f64::from(channel), choice as f64);
                assert_eq!(
                    color_popup_choice(split, true, x, y),
                    Some((channel as u8, choice as u8))
                );
            }
        }
        assert_eq!(
            color_popup_choice(normal, false, swatch(0., 4.).0, swatch(0., 4.).1),
            Some((0, 4))
        );
        assert_eq!(
            color_popup_choice(normal, false, swatch(1., 4.).0, swatch(1., 4.).1),
            None
        );
        // Gaps and decorative heading icons must never save a palette.
        assert_eq!(
            color_popup_choice(split, true, split.x + COLOR_PAD + 61., swatch(0., 4.).1),
            None
        );
        assert_eq!(
            color_popup_choice(
                split,
                true,
                swatch(0., 0.).0,
                split.y + COLOR_PAD + COLOR_HEADER_H + COLOR_SWATCH_H + 2.
            ),
            None
        );
        assert_eq!(
            color_popup_choice(split, true, swatch(0., 0.).0, split.y + COLOR_PAD + 10.),
            None
        );
        assert_eq!(
            color_popup_choice(split, true, f64::NAN, swatch(0., 0.).1),
            None
        );
        let bottom = clamp_popup_to_pane(color_picker(1024., 768., 8, true), 133.);
        assert!(bottom.y - 133. >= PANE_TOP);
        assert!(bottom.y + bottom.h - 133. <= PANE_BOTTOM);
    }
}

#[cfg(test)]
#[test]
fn split_plot_and_threshold_controls_share_responsive_geometry() {
    use crate::native_split;
    for width in [1024., 1280., 1366., 1600., 1920., 2560.] {
        let [minus, plus] = split_threshold_buttons(width);
        assert_eq!(
            width / 2. - (minus.x + minus.w / 2.),
            plus.x + plus.w / 2. - width / 2.
        );
        assert!(minus.x + minus.w < width / 2. - 100.);
        assert!(plus.x > width / 2. + 100.);
        let apply = split_apply_button(width);
        assert_eq!(apply.x + apply.w / 2., width / 2.);
        for pitches in [[0, 1, 2], [57, 60, 65], [125, 126, 127], [0, 60, 127]] {
            let plot = SplitPlot::new(width, pitches[1], pitches.into_iter());
            assert!(plot.high - plot.low >= 23);
            for p in plot.low..=plot.high {
                let y = plot.pitch_y(p);
                assert!(plot.contains(100., y));
                assert!((plot.ordinate_at(y) - native_split::preview_y(p)).abs() < 1e-6);
                if p > plot.low {
                    assert!(plot.pitch_y(p - 1) > y);
                }
            }
        }
        let plot = SplitPlot::new(width, 60, [59, 60, 61, 62].into_iter());
        let y = (plot.pitch_y(60) + plot.pitch_y(61)) / 2.;
        let stroke = native_split::NativeStroke {
            start_us: 0,
            end_us: 1_000_000,
            start_x: plot.ordinate_at(y),
            end_x: plot.ordinate_at(y),
        };
        assert_eq!(
            stroke.classify(0, 500_000, native_split::preview_y(60)),
            Some(false)
        );
        assert_eq!(
            stroke.classify(0, 500_000, native_split::preview_y(61)),
            Some(true)
        );
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Keyboard focus geometry and navigation.

use super::Screen;
use super::SettingsRowZone;
use super::State;
use super::rect;
use crate::advanced_parts;
use crate::layout;
use crate::shortcuts;
use gtk4::cairo::Context;
use gtk4::gdk;

impl State {
    /// Keyboard focus indicator for screens without a highlighted list row.
    pub(crate) fn draw_keyboard_focus(&self, ctx: &Context) {
        if !self.settings_nav.keyboard_nav_visible
            || self.screen == Screen::Settings
            || self.screen != self.settings_nav.keyboard_focus_screen
        {
            return;
        }
        let targets = self.keyboard_target_rects();
        let Some(target) = targets.get(
            self.settings_nav
                .keyboard_focus
                .min(targets.len().saturating_sub(1)),
        ) else {
            return;
        };
        if target.y < 0.
            || target.y + target.h > self.visual_layout.stage_height
            || (self.screen == Screen::Folders
                && self.settings_nav.keyboard_focus >= 5
                && !self.folder_row_visible(self.settings_nav.keyboard_focus - 5))
            || (self.screen == Screen::Shortcuts
                && self.settings_nav.keyboard_focus >= 4
                && target.y < 143.)
            || (self.screen == Screen::PartSetup
                && self.settings_nav.keyboard_focus > 1
                && target.y < advanced_parts::PANE_TOP)
        {
            return;
        }
        let color = self
            .visual_layout
            .theme
            .get("datagridRowBackgroundSelected");
        let t = 3.;
        rect(ctx, target.x - t, target.y - t, target.w + 2. * t, t, color);
        rect(
            ctx,
            target.x - t,
            target.y + target.h,
            target.w + 2. * t,
            t,
            color,
        );
        rect(ctx, target.x - t, target.y, t, target.h, color);
        rect(ctx, target.x + target.w, target.y, t, target.h, color);
    }
    /// Keyboard targets in reading order. Their geometry matches pointer hit regions, so both input
    /// methods activate the same controls.
    pub(crate) fn keyboard_target_rects(&self) -> Vec<layout::Rect> {
        match self.screen {
            Screen::Settings => self
                .settings_visible_ids()
                .into_iter()
                .map(|index| self.settings_item_rect(index))
                .chain(std::iter::once(self.settings_toggle_rect()))
                .collect(),
            Screen::MidiOutputs => self.output_keyboard_targets(),
            Screen::KeyLights => {
                let r = |x, y, w, h| layout::Rect { x, y, w, h };
                let mut v = vec![
                    r(5., 3., 108., 38.),
                    self.settings_toggle_rect(),
                    r(32., 256., 184., 48.),
                ];
                if !self.settings_nav.settings_detail.0 {
                    return v;
                }
                v.extend([r(235., 256., 194., 48.), r(445., 256., 194., 48.)]);
                for ch in 0..16 {
                    v.push(r(
                        45. + (ch % 8) as f64 * 116.,
                        345. + (ch / 8) as f64 * 66.,
                        106.,
                        56.,
                    ));
                }
                v.extend([r(32., 600., 204., 44.), r(250., 600., 204., 44.)]);
                v
            }
            Screen::Benchmark => {
                vec![
                    layout::Rect {
                        x: 5.,
                        y: 3.,
                        w: 108.,
                        h: 38.,
                    },
                    layout::Rect {
                        x: self.visual_layout.stage_width - 222.,
                        y: 55.,
                        w: 200.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: 32.,
                        y: self.visual_layout.stage_height - 94.,
                        w: 160.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: 214.,
                        y: self.visual_layout.stage_height - 94.,
                        w: 160.,
                        h: 44.,
                    },
                ]
            }
            Screen::FolderHelp => vec![layout::Rect {
                x: (self.visual_layout.stage_width - 700.) / 2. + 9.,
                y: (self.visual_layout.stage_height - 340.) / 2. + 5.,
                w: 90.,
                h: 36.,
            }],
            Screen::ProfileDeleteConfirm => vec![
                layout::Rect {
                    x: self.visual_layout.stage_width / 2. - 227.,
                    y: self.visual_layout.stage_height / 2. + 30.,
                    w: 170.,
                    h: 48.,
                },
                layout::Rect {
                    x: self.visual_layout.stage_width / 2. + 51.,
                    y: self.visual_layout.stage_height / 2. + 30.,
                    w: 170.,
                    h: 48.,
                },
            ],
            Screen::SplitSetup => {
                let r = |x, y, w, h| layout::Rect { x, y, w, h };
                if self.part_editor.split_draft.is_some_and(|d| d.confirming) {
                    return vec![
                        r(self.visual_layout.stage_width - 312., 701., 146., 48.),
                        r(self.visual_layout.stage_width - 154., 701., 146., 48.),
                    ];
                }
                let mut v = vec![r(5., 3., 108., 38.)];
                for i in 0..4 {
                    v.push(r(158. + i as f64 * 46., 3., 44., 38.));
                }
                v.push(crate::advanced_parts::split_apply_button(
                    self.visual_layout.stage_width,
                ));
                for i in 0..4 {
                    v.push(r(
                        self.visual_layout.stage_width - 246. + i as f64 * 46.,
                        3.,
                        44.,
                        38.,
                    ));
                }
                v.extend([
                    r(self.visual_layout.stage_width - 47., 2., 45., 39.),
                    crate::advanced_parts::split_threshold_buttons(self.visual_layout.stage_width)
                        [0],
                    crate::advanced_parts::split_threshold_buttons(self.visual_layout.stage_width)
                        [1],
                ]);
                v
            }
            Screen::RecycleConfirm => {
                let x = (self.visual_layout.stage_width - 800.) / 2.;
                let y = (self.visual_layout.stage_height - 340.) / 2. + 225.;
                vec![
                    layout::Rect {
                        x: x + 215.,
                        y,
                        w: 175.,
                        h: 48.,
                    },
                    layout::Rect {
                        x: x + 416.,
                        y,
                        w: 175.,
                        h: 48.,
                    },
                ]
            }
            Screen::Shortcuts => {
                let r = |x, y, w, h| layout::Rect { x, y, w, h };
                let mut v = vec![
                    r(5., 3., 108., 38.),
                    r(28., 75., 172., 45.),
                    r(218., 75., 136., 45.),
                    r(366., 75., 148., 45.),
                ];
                let (h, _) = self.shortcut_rows();
                for i in 0..shortcuts::COMMANDS.len() {
                    v.push(r(
                        30.,
                        143. + (i as f64 - self.settings_nav.shortcut_scroll as f64) * h,
                        self.visual_layout.stage_width - 60.,
                        h - 4.,
                    ));
                }
                v
            }
            Screen::PartSetup => {
                let r = |x, y, w, h| layout::Rect { x, y, w, h };
                if self.part_editor.parts_mode_popup.is_some()
                    || self.part_editor.parts_color_popup.is_some()
                    || self.part_editor.advanced_prepared_popup.is_some()
                {
                    return Vec::new();
                }
                let mut v = vec![r(5., 3., 108., 38.)];
                if self.native_source_times.is_some() {
                    v.push(r(self.visual_layout.stage_width - 205., 2., 200., 39.));
                }
                // Use the same card geometry and exact five hit areas as the pointer.
                for i in 0..self.advanced_card_count() {
                    let c = advanced_parts::card(self.visual_layout.stage_width, i);
                    let y = c.y - self.part_editor.parts_scroll_px;
                    v.extend([
                        r(c.x, y, 296., 68.),
                        r(c.x + 296., y, 44., 70.),
                        r(c.x, y + 70., 184., 67.),
                        r(c.x + 184., y + 70., 78., 67.),
                        r(c.x + 262., y + 70., 78., 67.),
                    ]);
                }
                v
            }
            Screen::TimbreSetup => {
                let mut targets = vec![
                    layout::Rect {
                        x: 22.,
                        y: 108.,
                        w: 56.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: self.visual_layout.stage_width - 78.,
                        y: 108.,
                        w: 56.,
                        h: 44.,
                    },
                ];
                for i in 0..8 {
                    targets.push(layout::Rect {
                        x: 44. + (i % 2) as f64 * (self.visual_layout.stage_width - 80.) / 2.,
                        y: 174. + (i / 2) as f64 * 102.,
                        w: (self.visual_layout.stage_width - 112.) / 2.,
                        h: 86.,
                    });
                }
                if !self.part_editor.global_timbre_picker {
                    targets.extend(self.instrument_volume_rects());
                }
                targets.extend([
                    layout::Rect {
                        x: 25.,
                        y: 695.,
                        w: 168.,
                        h: 48.,
                    },
                    layout::Rect {
                        x: self.visual_layout.stage_width - 196.,
                        y: 695.,
                        w: 169.,
                        h: 48.,
                    },
                ]);
                targets
            }
            Screen::SongSetup => {
                let u = &self.song_setup_layout;
                let mut targets = vec![
                    u.back,
                    u.continue_button,
                    u.watch,
                    u.hands,
                    u.results_button(),
                ];
                for row in u.modes.iter() {
                    targets.extend(row.iter().copied());
                }
                for i in 0..6 {
                    targets.push(layout::Rect {
                        x: 7.,
                        y: u.details_top + 4. + i as f64 * 58.,
                        w: 167.,
                        h: 50.,
                    });
                }
                targets
            }
            // Use the same rectangles as profile_manager_click and folder_click for keyboard
            // activation.
            Screen::Profiles => {
                let width = self.visual_layout.stage_width;
                let mut targets = vec![
                    layout::Rect {
                        x: 0.,
                        y: 0.,
                        w: 126.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: 23.,
                        y: 73.,
                        w: 192.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: 229.,
                        y: 73.,
                        w: 195.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: 436.,
                        y: 73.,
                        w: 180.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: 679.,
                        y: 73.,
                        w: 54.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: 860.,
                        y: 73.,
                        w: 54.,
                        h: 44.,
                    },
                ];
                let start = self.profile_data.profile_page.saturating_mul(12);
                let visible = self
                    .profile_data
                    .profile_store
                    .names()
                    .len()
                    .saturating_sub(start)
                    .min(12);
                for row in 0..visible {
                    targets.push(layout::Rect {
                        x: 23.,
                        y: 139. + row as f64 * 47.,
                        w: width - 46.,
                        h: 47.,
                    });
                }
                targets
            }
            Screen::Folders => {
                let width = self.visual_layout.stage_width;
                let mut targets = vec![
                    layout::Rect {
                        x: 0.,
                        y: 0.,
                        w: 128.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: 18.,
                        y: 82.,
                        w: 175.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: 207.,
                        y: 82.,
                        w: 175.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: 395.,
                        y: 82.,
                        w: 190.,
                        h: 44.,
                    },
                    layout::Rect {
                        x: width - 193.,
                        y: 82.,
                        w: 175.,
                        h: 44.,
                    },
                ];
                for index in 0..self.library_data.watched_folders.folders().len() {
                    targets.push(layout::Rect {
                        x: 18.,
                        y: 165. + (index as f64 - self.library_data.folder_scroll as f64) * 44.,
                        w: width - 38.,
                        h: 44.,
                    });
                }
                targets
            }
            _ => Vec::new(),
        }
    }
    /// Keep the focused settings target inside the visible scrolling area.
    pub(crate) fn keyboard_reveal_focus(&mut self) {
        if self.screen == Screen::Folders {
            if let Some(i) = self.settings_nav.keyboard_focus.checked_sub(5) {
                let visible = self.folder_visible_rows();
                if i < self.library_data.folder_scroll {
                    self.library_data.folder_scroll = i;
                } else if i >= self.library_data.folder_scroll + visible {
                    self.library_data.folder_scroll = i + 1 - visible;
                }
                self.library_data.folder_scroll = self
                    .library_data
                    .folder_scroll
                    .min(self.folder_scroll_max());
            }
            return;
        }
        if self.screen == Screen::Shortcuts {
            if let Some(i) = self.settings_nav.keyboard_focus.checked_sub(4) {
                let (_, visible) = self.shortcut_rows();
                if i < self.settings_nav.shortcut_scroll {
                    self.settings_nav.shortcut_scroll = i;
                } else if i >= self.settings_nav.shortcut_scroll + visible {
                    self.settings_nav.shortcut_scroll = i + 1 - visible;
                }
            }
            return;
        }
        if self.screen == Screen::PartSetup {
            let header = 1 + usize::from(self.native_source_times.is_some());
            if let Some(i) = self.settings_nav.keyboard_focus.checked_sub(header) {
                let card = advanced_parts::card(self.visual_layout.stage_width, i / 5);
                let mut next = self.part_editor.parts_scroll_px;
                if card.y < advanced_parts::PANE_TOP + next {
                    next = card.y - advanced_parts::PANE_TOP;
                } else if card.y + card.h > advanced_parts::PANE_BOTTOM + next {
                    next = card.y + card.h - advanced_parts::PANE_BOTTOM;
                }
                self.part_editor.parts_scroll_px = next.clamp(
                    0.,
                    advanced_parts::native_scroll_limit(self.advanced_card_count()),
                );
                self.part_editor.parts_first_index =
                    advanced_parts::first_visible_at(self.part_editor.parts_scroll_px);
                self.part_editor.parts_page =
                    self.part_editor.parts_first_index / advanced_parts::VISIBLE;
            }
            return;
        }
        if self.screen != Screen::Settings {
            return;
        }
        let ids = self.settings_visible_ids();
        let Some(&index) = ids.get(self.settings_nav.keyboard_focus) else {
            return;
        };
        let top = self.visual_layout.settings_layout.content.y + 58.;
        let bottom = self.visual_layout.settings_layout.content.y
            + self.visual_layout.settings_layout.content.h
            - 74.;
        let row = self.settings_item_rect_without_scroll(index);
        if row.y < top + self.settings_nav.settings_scroll_px {
            self.settings_nav.settings_scroll_px = (row.y - top).max(0.);
        } else if row.y + row.h > bottom + self.settings_nav.settings_scroll_px {
            self.settings_nav.settings_scroll_px = row.y + row.h - bottom;
        }
        self.settings_nav.settings_scroll_px = self
            .settings_nav
            .settings_scroll_px
            .clamp(0., self.settings_scroll_max());
    }
    pub(crate) fn keyboard_navigate(&mut self, key: gdk::Key) -> bool {
        if self.screen != self.settings_nav.keyboard_focus_screen {
            self.settings_nav.keyboard_focus_screen = self.screen;
            self.settings_nav.keyboard_focus = 0;
        }
        if self.screen == Screen::Settings && matches!(key, gdk::Key::Left | gdk::Key::Right) {
            let count = Self::SETTINGS_TABS.len();
            let step = if key == gdk::Key::Right { 1 } else { count - 1 };
            self.settings_nav.settings_tab = (self.settings_nav.settings_tab + step) % count;
            self.settings_nav.settings_scroll_px = 0.;
            self.settings_nav.keyboard_focus = 0;
            self.settings_nav.keyboard_nav_visible = true;
            return true;
        }
        let targets = self.keyboard_target_rects();
        if targets.is_empty() {
            return false;
        }
        let last = targets.len() - 1;
        let last_row = if self.screen == Screen::Settings {
            last.saturating_sub(1)
        } else {
            last
        };
        match key {
            gdk::Key::Home | gdk::Key::End | gdk::Key::Page_Up | gdk::Key::Page_Down => {
                self.settings_nav.keyboard_focus = match key {
                    gdk::Key::Home => 0,
                    gdk::Key::End => last_row,
                    gdk::Key::Page_Up => self.settings_nav.keyboard_focus.saturating_sub(6),
                    _ => self
                        .settings_nav
                        .keyboard_focus
                        .saturating_add(6)
                        .min(last_row),
                };
                self.keyboard_reveal_focus();
                self.settings_nav.keyboard_nav_visible = true;
                true
            }
            gdk::Key::minus | gdk::Key::KP_Subtract | gdk::Key::plus | gdk::Key::KP_Add
                if self.screen == Screen::Settings
                    && self
                        .settings_visible_ids()
                        .get(self.settings_nav.keyboard_focus)
                        .is_some_and(|&i| self.settings_row_has_steppers(i)) =>
            {
                let zone = if matches!(key, gdk::Key::minus | gdk::Key::KP_Subtract) {
                    SettingsRowZone::Minus
                } else {
                    SettingsRowZone::Plus
                };
                self.settings_nav.keyboard_action = self.settings_row_action(
                    self.settings_visible_ids()[self.settings_nav.keyboard_focus],
                    zone,
                );
                true
            }
            gdk::Key::Down | gdk::Key::Tab => {
                self.settings_nav.keyboard_focus = if key == gdk::Key::Tab {
                    (self.settings_nav.keyboard_focus.min(last) + 1) % targets.len()
                } else {
                    (self.settings_nav.keyboard_focus.min(last_row) + 1).min(last_row)
                };
                self.keyboard_reveal_focus();
                self.settings_nav.keyboard_nav_visible = true;
                true
            }
            gdk::Key::Up | gdk::Key::ISO_Left_Tab => {
                self.settings_nav.keyboard_focus =
                    if key == gdk::Key::ISO_Left_Tab && self.settings_nav.keyboard_focus == 0 {
                        last
                    } else {
                        self.settings_nav.keyboard_focus.min(last).saturating_sub(1)
                    };
                self.keyboard_reveal_focus();
                self.settings_nav.keyboard_nav_visible = true;
                true
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                let index = self.settings_nav.keyboard_focus.min(last);
                self.keyboard_reveal_focus();
                let targets = self.keyboard_target_rects();
                if index >= targets.len() {
                    return true;
                }
                if self.screen == Screen::Settings {
                    let ids = self.settings_visible_ids();
                    let Some(&index) = ids.get(index) else {
                        self.toggle_settings_detail();
                        return true;
                    };
                    let zone = if self.settings_nav.settings_tab == 2 && index == 16 {
                        SettingsRowZone::Whole
                    } else {
                        SettingsRowZone::Plus
                    };
                    self.settings_nav.keyboard_action = self.settings_row_action(index, zone);
                } else {
                    let target = targets[index];
                    let before = self.screen;
                    self.settings_nav.keyboard_action =
                        Some(self.press(target.x + target.w / 2., target.y + target.h / 2.));
                    if self.screen == before {
                        self.settings_nav.keyboard_nav_visible = true;
                    }
                }
                true
            }
            _ => false,
        }
    }
}

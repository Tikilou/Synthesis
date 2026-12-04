// SPDX-License-Identifier: AGPL-3.0-only

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
impl Rect {
    pub fn hit(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct TitleLayout {
    pub buttons: [Rect; 5],
    pub button_colors: [String; 5],
    pub button_hovers: [String; 5],
    pub profile: Rect,
    pub logo_x: f64,
    pub logo_y: f64,
    pub header_h: f64,
    pub footer: Rect,
    pub sidebar_x: f64,
    pub sidebar_y: f64,
    pub button_font: f64,
}
impl Default for TitleLayout {
    fn default() -> Self {
        Self {
            button_colors: [
                "buttonAccept".into(),
                "buttonAccept".into(),
                "buttonFace".into(),
                "buttonFace".into(),
                "buttonFace".into(),
            ],
            button_hovers: [
                "buttonAcceptHover".into(),
                "buttonAcceptHover".into(),
                "buttonFaceHover".into(),
                "buttonFaceHover".into(),
                "buttonFaceHover".into(),
            ],
            buttons: [132., 199., 274., 341., 408.].map(|y| Rect {
                x: 14.,
                y,
                w: 350.,
                h: 55.,
            }),
            profile: Rect {
                x: 820.,
                y: 11.,
                w: 196.,
                h: 44.,
            },
            logo_x: 16.,
            logo_y: 14.,
            header_h: 88.,
            footer: Rect {
                x: 0.,
                y: 720.,
                w: 1024.,
                h: 48.,
            },
            sidebar_x: 400.,
            sidebar_y: 94.,
            button_font: 24.,
        }
    }
}

impl TitleLayout {
    pub fn for_height(&self, height: f64) -> Self {
        let delta = (height - 768.).max(0.);
        let mut layout = self.clone();
        layout.footer.y += delta;
        layout
    }
    pub fn for_width(&self, width: f64) -> Self {
        let delta = (width - 1024.).max(0.);
        let mut v = self.clone();
        v.profile.x += delta;
        v.footer.w += delta;
        v
    }

    /// Hide the unused licensing control and compact the remaining buttons
    /// without changing their action identifiers.
    pub fn without_unlock(mut self) -> Self {
        let gap = self.buttons[3].y - self.buttons[2].y;
        self.buttons[2].w = 0.;
        self.buttons[2].h = 0.;
        self.buttons[3].y -= gap;
        self.buttons[4].y -= gap;
        self
    }
    pub fn action_at(&self, x: f64, y: f64) -> Option<usize> {
        self.buttons.iter().position(|button| button.hit(x, y))
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryLayout {
    pub breadcrumb: Rect,
    pub search: Rect,
    pub rows: Rect,
    pub row_height: f64,
    pub footer: Rect,
    pub import: Rect,
}
impl Default for LibraryLayout {
    fn default() -> Self {
        Self {
            breadcrumb: Rect {
                x: 10.,
                y: 54.,
                w: 794.,
                h: 44.,
            },
            search: Rect {
                x: 814.,
                y: 54.,
                w: 200.,
                h: 44.,
            },
            rows: Rect {
                x: 0.,
                y: 108.,
                w: 1024.,
                h: 603.,
            },
            row_height: 40.,
            footer: Rect {
                x: 0.,
                y: 711.,
                w: 1024.,
                h: 57.,
            },
            import: Rect {
                x: 10.,
                y: 723.,
                w: 220.,
                h: 38.,
            },
        }
    }
}
impl LibraryLayout {
    pub fn for_height(&self, height: f64) -> Self {
        let delta = (height - 768.).max(0.);
        let mut layout = self.clone();
        layout.rows.h += delta;
        layout.footer.y += delta;
        layout.import.y += delta;
        layout
    }
    pub fn for_width(&self, width: f64) -> Self {
        let delta = (width - 1024.).max(0.);
        let mut l = self.clone();
        l.search.x += delta;
        l.breadcrumb.w += delta;
        l.rows.w += delta;
        l.footer.w += delta;
        l
    }
    pub fn visible_rows(&self) -> usize {
        (self.rows.h / self.row_height).floor().max(1.) as usize
    }
    pub fn row_at(&self, x: f64, y: f64) -> Option<usize> {
        if !self.rows.hit(x, y) {
            return None;
        }
        let i = ((y - self.rows.y) / self.row_height).floor() as usize;
        (i < self.visible_rows()).then_some(i)
    }
}

// Narrow-screen compression applies only when the right toolbox overlaps
// the centered playback controls in the 1024 px reference layout.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayTool {
    pub id: String,
    pub image: String,
    pub rect: Rect,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PlayLayout {
    pub back: Rect,
    pub help: Rect,
    pub header_h: f64,
    pub timeline: Rect,
    pub center: Vec<PlayTool>,
    pub speed_box: Rect,
    pub toolbox: Vec<PlayTool>,
    pub learned_toggle: Rect,
}
impl Default for PlayLayout {
    fn default() -> Self {
        let center = [
            ("playPause", "interface_pause", 360.),
            ("previousBookmark", "interface_previous_bookmark", 412.),
            ("nextBookmark", "interface_next_bookmark", 460.),
            ("speedDown", "interface_minus", 510.),
            ("speedUp", "interface_plus", 614.),
        ]
        .into_iter()
        .map(|(id, image, x)| PlayTool {
            id: id.into(),
            image: image.into(),
            rect: Rect {
                x,
                y: 0.,
                w: 48.,
                h: 44.,
            },
        })
        .collect();
        let tools = [
            "interface_settings",
            "interface_metronome",
            "interface_zoom",
            "interface_label",
            "interface_bookmark_edit",
            "interface_hand",
            "interface_loop",
            "interface_screen_full",
        ];
        let toolbox = tools
            .iter()
            .enumerate()
            .map(|(i, image)| PlayTool {
                id: [
                    "display",
                    "metronome",
                    "zoom",
                    "labels",
                    "bookmarks",
                    "fingerHints",
                    "loops",
                    "screenSize",
                ][i]
                    .into(),
                image: (*image).into(),
                rect: Rect {
                    x: 678. + i as f64 * 42.,
                    y: 0.,
                    w: 42.,
                    h: 44.,
                },
            })
            .collect();
        Self {
            back: Rect {
                x: 10.,
                y: 2.,
                w: 108.,
                h: 40.,
            },
            help: Rect {
                x: 124.,
                y: 2.,
                w: 78.,
                h: 40.,
            },
            header_h: 44.,
            timeline: Rect {
                x: 0.,
                y: 44.,
                w: 1024.,
                h: 47.,
            },
            center,
            speed_box: Rect {
                x: 558.,
                y: 0.,
                w: 56.,
                h: 44.,
            },
            toolbox,
            // Practice button with enough width for its full label.
            learned_toggle: Rect {
                x: 206.,
                y: 2.,
                w: 92.,
                h: 40.,
            },
        }
    }
}
impl PlayLayout {
    pub fn for_width(&self, width: f64) -> Self {
        if width <= 1024.01 {
            return self.clone();
        }
        let width = width.max(1024.);
        let shift = (width - 1024.) / 2.;
        let mut result = self.clone();
        for tool in &mut result.center {
            tool.rect.x += shift;
        }
        result.speed_box.x += shift;
        result.timeline.w = width;
        let right = width - 10.;
        let last_center = result
            .center
            .iter()
            .map(|c| c.rect.x + c.rect.w)
            .fold(0., f64::max)
            .max(result.speed_box.x + result.speed_box.w);
        let minimum_left = last_center + 12.;
        let count = result.toolbox.len();
        if count > 0 {
            let tool_w = 44f64.min(((right - minimum_left) / count as f64).max(24.));
            let first = right - tool_w * count as f64;
            for (index, tool) in result.toolbox.iter_mut().enumerate() {
                tool.rect.x = first + index as f64 * tool_w;
                tool.rect.w = tool_w;
            }
        }
        result
    }
    pub fn center_action(&self, x: f64, y: f64) -> Option<&str> {
        self.center
            .iter()
            .find(|tool| tool.rect.hit(x, y))
            .map(|tool| tool.id.as_str())
    }
    pub fn toolbox_action(&self, x: f64, y: f64) -> Option<&str> {
        self.toolbox
            .iter()
            .find(|tool| tool.rect.hit(x, y))
            .map(|tool| tool.id.as_str())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SettingsLayout {
    pub header: Rect,
    pub back: Rect,
    pub sidebar: Rect,
    pub separator: Rect,
    pub content: Rect,
    pub sidebar_row_h: f64,
    pub sidebar_selected_color: String,
    pub sidebar_selected_text_color: String,
    pub sidebar_unselected_text_color: String,
    pub sidebar_separator_color: String,
    pub detail_button_size: (f64, f64),
    pub detail_flow_origin: (f64, f64),
    pub detail_spacing: f64,
}
impl Default for SettingsLayout {
    fn default() -> Self {
        Self {
            header: Rect {
                x: 0.,
                y: 0.,
                w: 1024.,
                h: 44.,
            },
            back: Rect {
                x: 4.,
                y: 2.,
                w: 108.,
                h: 40.,
            },
            sidebar: Rect {
                x: 0.,
                y: 44.,
                w: 240.,
                h: 724.,
            },
            separator: Rect {
                x: 240.,
                y: 44.,
                w: 1.,
                h: 724.,
            },
            content: Rect {
                x: 241.,
                y: 44.,
                w: 783.,
                h: 724.,
            },
            sidebar_row_h: 44.,
            sidebar_selected_color: "buttonFaceHover".into(),
            sidebar_selected_text_color: "buttonText".into(),
            sidebar_unselected_text_color: "textAgainstBackground".into(),
            sidebar_separator_color: "separatorLine".into(),
            detail_button_size: (725., 44.),
            detail_flow_origin: (20., 64.),
            detail_spacing: 6.,
        }
    }
}
impl SettingsLayout {
    pub fn for_height(&self, height: f64) -> Self {
        let delta = (height - 768.).max(0.);
        let mut layout = self.clone();
        layout.sidebar.h += delta;
        layout.separator.h += delta;
        layout.content.h += delta;
        layout
    }
    pub fn for_width(&self, width: f64) -> Self {
        let delta = (width - 1024.).max(0.);
        let mut l = self.clone();
        l.header.w += delta;
        l.content.w += delta;
        l.detail_button_size.0 += delta;
        l
    }

    pub fn tab_at(&self, x: f64, y: f64, count: usize) -> Option<usize> {
        if !self.sidebar.hit(x, y) {
            return None;
        }
        let i = ((y - self.sidebar.y) / self.sidebar_row_h).floor() as usize;
        (i < count).then_some(i)
    }
    pub fn detail_row(&self, slot: usize) -> Rect {
        Rect {
            x: self.content.x + self.detail_flow_origin.0,
            y: self.content.y + self.detail_flow_origin.1 - self.header.h
                + (self.detail_button_size.1 + self.detail_spacing) * slot as f64,
            w: (self.content.w - self.detail_flow_origin.0 * 2.).min(self.detail_button_size.0),
            h: self.detail_button_size.1,
        }
    }
}

/// Bottom-anchored loop controls, based on playLoopingControls and
/// Geometry of the playback loop controls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoopLayout {
    pub button_w: f64,
    pub button_h: f64,
    pub from_bottom: f64,
    pub side_margin: f64,
    pub delay_slider_w: f64,
    pub delay_slider_h: f64,
    pub delay_offset: f64,
    pub errors_offset: f64,
}
impl Default for LoopLayout {
    fn default() -> Self {
        Self {
            button_w: 258.,
            button_h: 64.,
            from_bottom: 178.,
            side_margin: 50.,
            delay_slider_w: 400.,
            delay_slider_h: 24.,
            delay_offset: 99.,
            errors_offset: 50.,
        }
    }
}
impl LoopLayout {
    pub fn buttons(&self, width: f64, height: f64) -> [Rect; 3] {
        let y = (height - self.from_bottom - self.button_h).max(60.);
        let left = self.side_margin;
        let middle = (width - self.button_w) / 2.;
        let right = (width - self.side_margin - self.button_w).max(left);
        [left, middle, right].map(|x| Rect {
            x,
            y,
            w: self.button_w,
            h: self.button_h,
        })
    }
    pub fn step_buttons(&self, width: f64, height: f64) -> [[Rect; 2]; 3] {
        self.buttons(width, height).map(|button| {
            [button.x + 10., button.x + 204.].map(|x| Rect {
                x,
                y: button.y + 10.,
                w: 44.,
                h: 44.,
            })
        })
    }
    pub fn step_at(&self, width: f64, height: f64, x: f64, y: f64) -> Option<(usize, bool)> {
        self.step_buttons(width, height)
            .iter()
            .enumerate()
            .find_map(|(index, buttons)| {
                buttons
                    .iter()
                    .position(|button| button.hit(x, y))
                    .map(|side| (index, side == 1))
            })
    }
    pub fn delay_slider(&self, width: f64, height: f64) -> Rect {
        let buttons = self.buttons(width, height);
        Rect {
            x: (width - self.delay_slider_w) / 2.,
            y: buttons[1].y - self.delay_offset,
            w: self.delay_slider_w,
            h: self.delay_slider_h,
        }
    }
    pub fn errors_slider(&self, width: f64, height: f64) -> Rect {
        let mut rect = self.delay_slider(width, height);
        rect.y = self.buttons(width, height)[1].y - self.errors_offset;
        rect
    }
    pub fn errors_at(&self, width: f64, height: f64, x: f64, y: f64) -> Option<u8> {
        let slider = self.errors_slider(width, height);
        slider_value(slider, x, y, crate::loop_settings::MAX_ERRORS)
    }
    pub fn delay_at(&self, width: f64, height: f64, x: f64, y: f64) -> Option<u8> {
        let slider = self.delay_slider(width, height);
        slider_value(slider, x, y, crate::loop_settings::MAX_DELAY)
    }
    pub fn action_at(&self, width: f64, height: f64, x: f64, y: f64) -> Option<usize> {
        self.buttons(width, height)
            .iter()
            .position(|button| button.hit(x, y))
    }
}

fn slider_value(slider: Rect, x: f64, y: f64, max: u8) -> Option<u8> {
    // The final tick is drawn on the right edge, so both endpoints are selectable.
    (x >= slider.x && x <= slider.x + slider.w && y >= slider.y && y < slider.y + slider.h).then(
        || {
            (((x - slider.x) / slider.w * f64::from(max)).round() as i32).clamp(0, i32::from(max))
                as u8
        },
    )
}

#[cfg(test)]
#[test]
fn loop_slider_reaches_every_supported_value() {
    let layout = LoopLayout::default();
    let (width, height) = (1024., 768.);
    let errors = layout.errors_slider(width, height);
    let delay = layout.delay_slider(width, height);
    for value in 0..=crate::loop_settings::MAX_ERRORS {
        let x =
            errors.x + errors.w * f64::from(value) / f64::from(crate::loop_settings::MAX_ERRORS);
        assert_eq!(
            layout.errors_at(width, height, x, errors.y + 1.),
            Some(value)
        );
    }
    for value in 0..=crate::loop_settings::MAX_DELAY {
        let x = delay.x + delay.w * f64::from(value) / f64::from(crate::loop_settings::MAX_DELAY);
        assert_eq!(layout.delay_at(width, height, x, delay.y + 1.), Some(value));
    }
}

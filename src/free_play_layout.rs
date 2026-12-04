// SPDX-License-Identifier: AGPL-3.0-only
//! Free-play header layout: navigation, recording, tempo, rhythm and display controls.
//! Recording actions are visible when a take exists; the track editor supports six lanes.
use crate::layout::{PlayTool, Rect};

#[derive(Clone, Debug, PartialEq)]
pub struct FreePlayHeader {
    pub back: Rect,
    pub save: Rect,
    pub trash: Rect,
    pub record: Rect,
    pub speed_down: Rect,
    pub bpm: Rect,
    pub speed_up: Rect,
    pub style: Rect,
    /// Left edge and vertical centre of the recording time.
    pub time: (f64, f64),
    pub tracks: Rect,
    pub toolbox: Vec<PlayTool>,
}

const ICON: (f64, f64) = (48., 44.);
const SEPARATOR: f64 = 2.;
const BACK_WIDTH: f64 = 124.;

fn rect(x: f64, w: f64) -> Rect {
    Rect {
        x,
        y: 0.,
        w,
        h: ICON.1,
    }
}

impl Default for FreePlayHeader {
    fn default() -> Self {
        Self::from_geometry(
            4.,
            16.,
            512.,
            1014.,
            2.,
            &["display", "zoom", "labels", "screenSize"],
        )
    }
}

impl FreePlayHeader {
    fn from_geometry(
        left_x: f64,
        left_padding: f64,
        centre_x: f64,
        right_x: f64,
        spacer: f64,
        tools: &[&str],
    ) -> Self {
        let back = Rect {
            x: left_x + 4.,
            y: 2.,
            w: BACK_WIDTH,
            h: 40.,
        };
        let save = rect(back.x + back.w + left_padding, ICON.0);
        let trash = rect(save.x + save.w, ICON.0);
        // [sep, record] sep [minus, bpm, plus, sep, style, sep]
        let widths = [
            SEPARATOR, ICON.0, SEPARATOR, ICON.0, 56., ICON.0, SEPARATOR, ICON.0, SEPARATOR,
        ];
        let total: f64 = widths.iter().sum();
        let mut x = centre_x - total / 2.;
        let mut at = Vec::new();
        for w in widths {
            at.push(x);
            x += w;
        }
        let toolbox = tools
            .iter()
            .enumerate()
            .map(|(i, id)| PlayTool {
                id: (*id).into(),
                image: match *id {
                    "display" => "interface_settings",
                    "zoom" => "interface_zoom",
                    "labels" => "interface_label",
                    _ => "interface_screen_full",
                }
                .into(),
                rect: rect(right_x - spacer - ICON.0 * (tools.len() - i) as f64, ICON.0),
            })
            .collect();
        Self {
            back,
            save,
            trash,
            record: rect(at[1], ICON.0),
            speed_down: rect(at[3], ICON.0),
            bpm: rect(at[4], 56.),
            speed_up: rect(at[5], ICON.0),
            style: rect(at[7], ICON.0),
            time: (x + 12., 22.),
            tracks: Rect {
                x: 1024. - 110.,
                y: 50.,
                w: 96.,
                h: 34.,
            },
            toolbox,
        }
    }

    /// Wider stages: the centre flow stays centred, the toolbox stays
    /// right-anchored, the left buttons do not move.
    pub fn for_width(&self, width: f64) -> Self {
        let extra = (width - 1024.).max(0.);
        let mut out = self.clone();
        for r in [
            &mut out.record,
            &mut out.speed_down,
            &mut out.bpm,
            &mut out.speed_up,
            &mut out.style,
        ] {
            r.x += extra / 2.;
        }
        out.time.0 += extra / 2.;
        out.tracks.x += extra;
        for tool in &mut out.toolbox {
            tool.rect.x += extra;
        }
        out
    }

    pub fn toolbox_action(&self, x: f64, y: f64) -> Option<&str> {
        self.toolbox
            .iter()
            .find(|tool| tool.rect.hit(x, y))
            .map(|tool| tool.id.as_str())
    }
}

#[cfg(test)]
mod tests {}

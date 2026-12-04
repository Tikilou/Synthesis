// SPDX-License-Identifier: AGPL-3.0-only
//! Geometry and controls for playback popovers.
use crate::layout::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Display,
    Labels,
    Zoom,
    Bookmarks,
    Metronome,
}
impl Kind {}
/// Port rows of `playMetronomePopup`: the volume slider area, then one row
/// per checkbox found in the original "options" area.
pub const METRONOME_ROWS: [&str; 5] = ["metEnabled", "velocity", "metAlways", "met2x", "metFirst"];
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: String,
    pub rect: Rect,
}
#[derive(Debug, Clone)]
pub struct Layout {
    pub kind: Kind,
    pub size: (f64, f64),
    pub rows: Vec<Row>,
    pub padding: f64,
}
fn extra_rows(kind: Kind) -> Vec<&'static str> {
    match kind {
        Kind::Display => std::iter::once("sheetSize")
            .chain(crate::cinema::preferences::ROWS.iter().map(|(id, _)| *id))
            .collect(),
        Kind::Labels => std::iter::once("fallingLabels")
            .chain(
                crate::play_title_bar::CAPTION_OPTIONS
                    .iter()
                    .map(|(id, _)| *id),
            )
            .collect(),
        _ => vec![],
    }
}

impl Layout {
    pub(crate) fn simple_display(&self) -> Self {
        let mut result = self.clone();
        result.rows.retain(|row| {
            matches!(
                row.id.as_str(),
                "falling" | "sheet" | "sheetSize" | "cinemaMode" | "cinemaPreset"
            )
        });
        let mut last = result.rows.last().cloned().expect("display has rows");
        last.id = "detailMode".into();
        last.rect.y += last.rect.h + 10.;
        result.rows.push(last);
        result.size.1 = result
            .rows
            .last()
            .map_or(154., |r| r.rect.y + r.rect.h + 2. * (18. + result.padding));
        result
    }
    pub fn fallback(kind: Kind) -> Self {
        let ids: Vec<&str> = match kind {
            Kind::Display => vec!["falling", "sheet"],
            Kind::Labels => vec!["labelType", "labelMode", "labelUpcomingOnly", "zoom"],
            Kind::Zoom => vec!["zoomMode", "zoomOut", "zoomIn", "octaveLeft", "octaveRight"],
            Kind::Bookmarks => vec![
                "bookmarkUserBookmarks",
                "bookmarkMidiMarkers",
                "bookmarkMetadataBookmarks",
                "bookmarkKeySignatures",
                "clearAll",
            ],
            Kind::Metronome => METRONOME_ROWS.to_vec(),
        };
        let mut rows = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let rect = if kind == Kind::Zoom && i > 0 {
                Rect {
                    x: [0., 0., 54., 372., 426.][i],
                    y: 54.,
                    w: 44.,
                    h: 44.,
                }
            } else {
                Rect {
                    x: 0.,
                    y: i as f64 * 54.,
                    w: if kind == Kind::Labels {
                        420.
                    } else if kind == Kind::Bookmarks {
                        350.
                    } else {
                        470.
                    },
                    h: 44.,
                }
            };
            rows.push(Row {
                id: (*id).to_string(),
                rect,
            });
        }
        // Port additions keep the original row positions intact.
        let extras = extra_rows(kind);
        for id in extras {
            rows.push(Row {
                id: id.into(),
                rect: Rect {
                    x: 0.,
                    y: rows.len() as f64 * 54.,
                    w: if kind == Kind::Display { 470. } else { 420. },
                    h: 44.,
                },
            });
        }
        let w = if kind == Kind::Labels {
            476.
        } else if kind == Kind::Bookmarks {
            406.
        } else {
            526.
        };
        let h = if kind == Kind::Zoom {
            154.
        } else {
            rows.len() as f64 * 54. + 46.
        };
        Self {
            kind,
            size: (w, h),
            rows,
            padding: 10.,
        }
    }

    pub fn bounds_in(&self, anchor: Rect, stage_width: f64) -> Rect {
        let w = self.size.0;
        let right = (stage_width.max(1024.) - w - 8.).max(8.);
        let x = (anchor.x + anchor.w / 2. - w / 2.).clamp(8., right);
        Rect {
            x,
            y: (anchor.y + anchor.h + 8.).clamp(0., 768. - self.size.1 - 8.),
            w,
            h: self.size.1,
        }
    }
    pub fn row_bounds(&self, bounds: Rect, index: usize) -> Option<Rect> {
        let r = self.rows.get(index)?.rect;
        Some(Rect {
            x: bounds.x + 18. + self.padding + r.x,
            y: bounds.y + 18. + self.padding + r.y,
            w: r.w,
            h: r.h,
        })
    }
    pub fn action_at(&self, bounds: Rect, x: f64, y: f64) -> Option<&str> {
        self.rows
            .iter()
            .enumerate()
            .find(|(i, _)| self.row_bounds(bounds, *i).is_some_and(|r| r.hit(x, y)))
            .map(|(_, r)| r.id.as_str())
    }
}

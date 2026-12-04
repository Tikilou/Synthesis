// SPDX-License-Identifier: AGPL-3.0-only
//! Uniform viewport mapping for a 1024x768 reference surface with
//! responsive horizontal and vertical extension. Geometry and input share
//! exactly the same scale, offsets, and extended logical bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub scale: f64,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl Viewport {
    pub const DESIGN_W: f64 = 1024.;
    pub const DESIGN_H: f64 = 768.;
    pub fn new(width: i32, height: i32) -> Self {
        let width = f64::from(width.max(1));
        let height = f64::from(height.max(1));
        let scale = (width / Self::DESIGN_W).min(height / Self::DESIGN_H);
        let drawn_w = Self::DESIGN_W * scale;
        let drawn_h = Self::DESIGN_H * scale;
        Self {
            scale,
            x: (width - drawn_w) / 2.,
            y: (height - drawn_h) / 2.,
            width: drawn_w,
            height: drawn_h,
        }
    }
    /// Extend only the interactive playback scene horizontally while keeping
    /// the same uniform scale used at the reference resolution. This models
    /// the `anchor="both"` surfaces without distorting the piano tiles.
    pub fn playback(width: i32, height: i32) -> Self {
        let base = Self::new(width, height);
        let raw_w = f64::from(width.max(1));
        let raw_h = f64::from(height.max(1));
        Self {
            scale: base.scale,
            x: if raw_w > base.width + 1e-8 {
                0.
            } else {
                base.x
            },
            y: if raw_h > base.height + 1e-8 {
                0.
            } else {
                base.y
            },
            width: raw_w.max(base.width),
            height: raw_h.max(base.height),
        }
    }
    pub fn scene_width(self) -> f64 {
        self.width / self.scale
    }
    pub fn scene_height(self) -> f64 {
        self.height / self.scale
    }
    pub fn map_pointer(self, x: f64, y: f64) -> Option<(f64, f64)> {
        if !x.is_finite()
            || !y.is_finite()
            || x < self.x
            || y < self.y
            || x >= self.x + self.width
            || y >= self.y + self.height
        {
            return None;
        }
        let design_x = (x - self.x) / self.scale;
        let design_y = (y - self.y) / self.scale;
        if design_x >= self.scene_width() || design_y >= self.scene_height() {
            return None;
        }
        Some((design_x, design_y))
    }
    #[cfg(test)]
    pub fn to_widget(self, x: f64, y: f64) -> (f64, f64) {
        (self.x + x * self.scale, self.y + y * self.scale)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn same(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-8, "{a} != {b}");
    }
    #[test]
    fn original_dimensions_are_unchanged() {
        let v = Viewport::new(1024, 768);
        assert_eq!(
            v,
            Viewport {
                scale: 1.,
                x: 0.,
                y: 0.,
                width: 1024.,
                height: 768.
            }
        );
        assert_eq!(v.map_pointer(512., 384.), Some((512., 384.)));
    }
    #[test]
    fn sixteen_by_nine_creates_noninteractive_side_bars() {
        let v = Viewport::new(1600, 900);
        same(v.scale, 900. / 768.);
        same(v.x, 200.);
        same(v.y, 0.);
        same(v.width, 1200.);
        assert_eq!(v.map_pointer(100., 450.), None);
        assert_eq!(v.map_pointer(1500., 450.), None);
        let (x, y) = v.to_widget(512., 384.);
        same(x, 800.);
        same(y, 450.);
        let (px, py) = v.map_pointer(x, y).unwrap();
        same(px, 512.);
        same(py, 384.);
    }
    #[test]
    fn widescreen_playback_extends_stage_without_stretching() {
        let v = Viewport::playback(1600, 900);
        same(v.scale, 900. / 768.);
        same(v.x, 0.);
        same(v.y, 0.);
        same(v.scene_width(), 1600. / v.scale);
        assert!(v.scene_width() > 1300.);
        assert_eq!(v.map_pointer(5., 450.).unwrap().0, 5. / v.scale);
        let (wx, wy) = v.to_widget(v.scene_width() - 10., 740.);
        let (x, y) = v.map_pointer(wx, wy).unwrap();
        same(x, v.scene_width() - 10.);
        same(y, 740.);
        assert_eq!(v.map_pointer(1600., 450.), None);
    }
    #[test]
    fn tall_playback_expands_vertically_without_stretching() {
        let b = Viewport::playback(600, 1000);
        same(b.scale, 600. / 1024.);
        same(b.x, 0.);
        same(b.y, 0.);
        same(b.scene_width(), 1024.);
        same(b.scene_height(), 1000. / b.scale);
        assert!(b.scene_height() > 1600.);
        let (wx, wy) = b.to_widget(512., b.scene_height() - 10.);
        let (x, y) = b.map_pointer(wx, wy).unwrap();
        same(x, 512.);
        same(y, b.scene_height() - 10.);
        assert_eq!(b.map_pointer(250., 1000.), None);
    }
    #[test]
    fn reference_viewport_is_unchanged() {
        assert_eq!(Viewport::playback(1024, 768), Viewport::new(1024, 768));
        let wide = Viewport::playback(1600, 900);
        same(wide.scene_height(), 768.);
    }
    #[test]
    fn portrait_creates_top_and_bottom_bars() {
        let v = Viewport::new(600, 1000);
        same(v.scale, 600. / 1024.);
        same(v.x, 0.);
        same(v.y, 275.);
        assert_eq!(v.map_pointer(250., 60.), None);
        assert_eq!(v.map_pointer(250., 940.), None);
        let (x, y) = v.to_widget(600., 700.);
        let (px, py) = v.map_pointer(x, y).unwrap();
        same(px, 600.);
        same(py, 700.);
    }
    #[test]
    fn smaller_window_and_odd_sizes_have_reversible_coordinates() {
        for (w, h) in [
            (800, 600),
            (800, 480),
            (1387, 777),
            (1920, 1080),
            (320, 240),
            (100, 900),
        ] {
            let v = Viewport::new(w, h);
            for (x, y) in [(0., 0.), (512., 384.), (1023., 767.)] {
                let (wx, wy) = v.to_widget(x, y);
                let (ax, ay) = v.map_pointer(wx, wy).unwrap();
                same(ax, x);
                same(ay, y);
            }
            assert!(v.x >= 0. && v.y >= 0.);
            assert!(v.width <= f64::from(w) + 1e-8);
            assert!(v.height <= f64::from(h) + 1e-8);
        }
    }
    #[test]
    fn invalid_and_outside_points_can_never_click() {
        let v = Viewport::new(1280, 800);
        assert_eq!(v.map_pointer(f64::NAN, 100.), None);
        assert_eq!(v.map_pointer(f64::INFINITY, 100.), None);
        assert_eq!(v.map_pointer(v.x + v.width, 300.), None);
        assert_eq!(v.map_pointer(-1., 10.), None);
        let empty = Viewport::new(0, 0);
        assert!(empty.scale > 0.);
    }
}

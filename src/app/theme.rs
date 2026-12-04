// SPDX-License-Identifier: AGPL-3.0-only
//! Color model and theme selection.

use crate::i18n;
use crate::settings_ui;
use std::collections::HashMap;

#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub(crate) struct Color {
    pub(crate) r: f64,
    pub(crate) g: f64,
    pub(crate) b: f64,
    pub(crate) a: f64,
}
impl Color {
    pub(crate) const fn rgba(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }
    pub(crate) fn with_alpha(self, a: f64) -> Self {
        Self {
            a: self.a * a,
            ..self
        }
    }
    pub(crate) fn with_opacity(self, opacity: u8) -> Self {
        Self {
            a: self.a * f64::from(opacity) / 255.,
            ..self
        }
    }
    pub(crate) fn hsv(h: f64, s: f64, v: f64, a: f64) -> Self {
        let hh = h.rem_euclid(360.) / 60.;
        let ss = s / 100.;
        let vv = v / 100.;
        let chroma = vv * ss;
        let x = chroma * (1. - (hh % 2. - 1.).abs());
        let m = vv - chroma;
        let (r, g, b) = match hh {
            a if a < 1. => (chroma, x, 0.),
            a if a < 2. => (x, chroma, 0.),
            a if a < 3. => (0., chroma, x),
            a if a < 4. => (0., x, chroma),
            a if a < 5. => (x, 0., chroma),
            _ => (chroma, 0., x),
        };
        Self::rgba(r + m, g + m, b + m, a)
    }
}
pub(crate) const WHITE: Color = Color::rgba(1., 1., 1., 1.);
pub(crate) const DARK: Color = Color::rgba(0.19, 0.19, 0.19, 1.);
pub(crate) struct Theme {
    pub(crate) colors: HashMap<String, Color>,
    pub(crate) catalog: i18n::Catalog,
}
/// Default symbolic hues in colors.xml; theme scalar overrides replace these values.
pub(crate) const DEFAULT_BASE_HUE: f64 = 200.;
pub(crate) const DEFAULT_ACCEPT_HUE: f64 = 120.;
impl Theme {
    /// Resolved palette for a theme. Theme blocks override selected scalar values and colors; all
    /// other colors come from the default palette.
    pub(crate) fn named(name: &str) -> Self {
        let mut colors = HashMap::new();
        let catalog = i18n::Catalog::load(i18n::Locale::load());
        let colors_file = include_str!("../../assets/ui/colors.xml");
        let mut base_hue = DEFAULT_BASE_HUE;
        let mut accept_hue = DEFAULT_ACCEPT_HUE;
        if let Ok(doc) = roxmltree::Document::parse(colors_file) {
            let theme = doc
                .descendants()
                .find(|n| n.has_tag_name("theme") && n.attribute("id") == Some(name));
            if let Some(theme) = theme {
                for scalar in theme.children().filter(|n| n.has_tag_name("scalar")) {
                    let value = scalar
                        .attribute("value")
                        .and_then(|v| v.parse::<f64>().ok());
                    match (scalar.attribute("id"), value) {
                        (Some("baseHue"), Some(v)) => base_hue = v,
                        (Some("acceptHue"), Some(v)) => accept_hue = v,
                        _ => {}
                    }
                }
            }
            let resolve = |raw: &str, attribute: &str| -> Option<Color> {
                let vals: Vec<f64> = raw
                    .split(',')
                    .map(|s| {
                        let s = s.trim();
                        for (name, value) in [("baseHue", base_hue), ("acceptHue", accept_hue)] {
                            if let Some(suffix) = s.strip_prefix(name) {
                                let suffix = suffix.trim();
                                if suffix.is_empty() {
                                    return Some(value);
                                }
                                if let Some(offset) = suffix.strip_prefix('+') {
                                    return offset.trim().parse::<f64>().ok().map(|v| value + v);
                                }
                                if let Some(offset) = suffix.strip_prefix('-') {
                                    return offset.trim().parse::<f64>().ok().map(|v| value - v);
                                }
                                return None;
                            }
                        }
                        s.parse::<f64>().ok()
                    })
                    .collect::<Option<Vec<_>>>()?;
                if vals.len() < 3 {
                    return None;
                }
                let alpha = if vals.len() > 3 { vals[3] / 255. } else { 1. };
                Some(if attribute == "rgb" {
                    Color::rgba(vals[0] / 255., vals[1] / 255., vals[2] / 255., alpha)
                } else {
                    Color::hsv(vals[0], vals[1], vals[2], alpha)
                })
            };
            for node in doc.descendants().filter(|n| n.has_tag_name("color")) {
                if node.parent().is_some_and(|p| p.has_tag_name("theme")) {
                    continue;
                }
                let Some(id) = node.attribute("id") else {
                    continue;
                };
                if colors.contains_key(id) {
                    continue;
                }
                for attribute in ["rgb", "hsv"] {
                    if let Some(raw) = node.attribute(attribute)
                        && let Some(col) = resolve(raw, attribute)
                    {
                        colors.insert(id.to_string(), col);
                    }
                }
            }
            // Theme colors override the base palette.
            if let Some(theme) = doc
                .descendants()
                .find(|n| n.has_tag_name("theme") && n.attribute("id") == Some(name))
            {
                for node in theme.children().filter(|n| n.has_tag_name("color")) {
                    let Some(id) = node.attribute("id") else {
                        continue;
                    };
                    for attribute in ["rgb", "hsv"] {
                        if let Some(raw) = node.attribute(attribute)
                            && let Some(col) = resolve(raw, attribute)
                        {
                            colors.insert(id.to_string(), col);
                        }
                    }
                }
            }
        }
        settings_ui::ensure_ui_contrast(&mut colors);
        Self { colors, catalog }
    }
    pub(crate) fn get(&self, key: &str) -> Color {
        self.colors.get(key).copied().unwrap_or(DARK)
    }
    pub(crate) fn text<'a>(&'a self, fallback: &'a str) -> &'a str {
        self.catalog.text(fallback)
    }
    pub(crate) fn tr<'a>(&'a self, key: &str, fallback: &'a str) -> &'a str {
        self.catalog.key(key, fallback)
    }
}

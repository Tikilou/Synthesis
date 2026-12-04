// SPDX-License-Identifier: AGPL-3.0-only
use crate::layout::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Watch,
    Melody,
    Rhythm,
    Recital,
}
impl Mode {
    pub const ALL: [Self; 4] = [Self::Watch, Self::Melody, Self::Rhythm, Self::Recital];
    /// Resource IDs for the song setup mode buttons.
    pub fn title_key(self) -> Option<&'static str> {
        match self {
            Self::Watch => None,
            Self::Melody => Some("modeMelody1"),
            Self::Rhythm => Some("modeRhythm1"),
            Self::Recital => Some("modeRecital1"),
        }
    }
    /// Watch mode has no subtitle resource.
    pub fn detail_key(self) -> Option<&'static str> {
        match self {
            Self::Watch => None,
            Self::Melody => Some("modeMelody2"),
            Self::Rhythm => Some("modeRhythm2"),
            Self::Recital => Some("modeRecital2"),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Watch => "Regarder et écouter",
            Self::Melody => "Mélodie",
            Self::Rhythm => "Rythme",
            Self::Recital => "Récital",
        }
    }
    pub fn history_mode(self) -> Option<crate::hand_history::Mode> {
        match self {
            Self::Watch => None,
            Self::Melody => Some(crate::hand_history::Mode::Melody),
            Self::Rhythm => Some(crate::hand_history::Mode::Rhythm),
            Self::Recital => Some(crate::hand_history::Mode::Recital),
        }
    }
    pub fn instructions(self) -> &'static str {
        match self {
            Self::Watch => "Le morceau défile et joue à la vitesse choisie.",
            Self::Melody => "Jouez les notes attendues : l'avancement attend la bonne hauteur.",
            Self::Rhythm => "Jouez les notes au bon moment, sans pause pendant l'exercice.",
            Self::Recital => "Une seule tentative au tempo d'origine, avec résultats enregistrés.",
        }
    }
}
/// Break help into bounded lines so the instrument illustrations can occupy
/// the original right-hand 280px illustration area without text collision.
#[cfg(test)]
pub fn wrap_instructions(text: &str, line_limit: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate_len =
            line.chars().count() + usize::from(!line.is_empty()) + word.chars().count();
        if !line.is_empty() && candidate_len > line_limit {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}
/// Measure with the exact face used by the renderer (including fallback
/// fonts), not the nominal character count or a different font weight.
/// Prefer wrapping at a comfortable size, then reduce only if necessary.
pub(crate) fn caption_lines(
    ctx: &gtk4::cairo::Context,
    text: &str,
    bounds: Rect,
    max_size: f64,
    bold: bool,
) -> (f64, Vec<String>) {
    let width = (bounds.w - 16.).max(1.);
    let height = (bounds.h - 8.).max(1.);
    let min_size = max_size.min(10.);
    let mut size = max_size;
    loop {
        let lines = crate::settings_ui::wrap_text(ctx, text, size, width, bold);
        if lines.len() as f64 * (size + 4.) <= height
            && lines
                .iter()
                .all(|l| crate::text_width(ctx, l, size, bold) <= width)
        {
            return (size, lines);
        }
        if size <= min_size {
            let count = ((height / (size + 4.)).floor() as usize).max(1);
            let mut lines = lines;
            if lines.len() > count {
                lines.truncate(count);
                if let Some(last) = lines.last_mut() {
                    while !last.is_empty()
                        && crate::text_width(ctx, &format!("{last}…"), size, bold) > width
                    {
                        last.pop();
                    }
                    last.push('…');
                }
            }
            return (size, lines);
        }
        size = (size - 1.).max(min_size);
    }
}
/// A bounded text block with matching measurement and drawing. The clip is
/// a final safety margin for unusual fonts, not the normal fitting mechanism.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_caption(
    ctx: &gtk4::cairo::Context,
    text: &str,
    bounds: Rect,
    max_size: f64,
    color: crate::Color,
    centered: bool,
    bold: bool,
) {
    if text.is_empty() || bounds.w <= 16. || bounds.h <= 8. {
        return;
    }
    let (size, lines) = caption_lines(ctx, text, bounds, max_size, bold);
    let _ = ctx.save();
    ctx.rectangle(bounds.x + 4., bounds.y + 2., bounds.w - 8., bounds.h - 4.);
    ctx.clip();
    for (i, line) in lines.iter().enumerate() {
        let line_size = crate::single_line_size(ctx, line, size, bounds.w - 16., bold);
        crate::label(
            ctx,
            line,
            if centered {
                bounds.x + bounds.w / 2.
            } else {
                bounds.x + 8.
            },
            bounds.y
                + bounds.h / 2.
                + (i as f64 - lines.len().saturating_sub(1) as f64 / 2.) * (size + 4.),
            line_size,
            color,
            centered,
            bold,
        );
    }
    let _ = ctx.restore();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Select(Mode, crate::parts::Hand),
    Hands,
    Continue,
    Back,
}
#[derive(Clone, Debug)]
pub struct Layout {
    pub back: Rect,
    pub continue_button: Rect,
    pub watch: Rect,
    pub hands: Rect,
    pub modes: [[Rect; 3]; 3],
    pub title_y: f64,
    pub details_top: f64,
}
/// Reference geometry for the song setup screen.
impl Default for Layout {
    fn default() -> Self {
        let r = |x, y, w, h| Rect { x, y, w, h };
        Self {
            back: r(4., 2., 110., 40.),
            continue_button: r(856., 1., 160., 42.),
            watch: r(20.5, 112., 218., 97.),
            hands: r(20.5, 214., 218., 92.),
            modes: [
                [
                    r(275.5, 112., 106., 97.),
                    r(386.5, 112., 107., 97.),
                    r(275.5, 214., 218., 92.),
                ],
                [
                    r(530.5, 112., 106., 97.),
                    r(641.5, 112., 107., 97.),
                    r(530.5, 214., 218., 92.),
                ],
                [
                    r(785.5, 112., 106., 97.),
                    r(896.5, 112., 107., 97.),
                    r(785.5, 214., 218., 92.),
                ],
            ],
            title_y: 23.,
            details_top: 382.,
        }
    }
}
impl Layout {
    pub(crate) fn results_button(&self) -> Rect {
        Rect {
            x: self.continue_button.x - 134.,
            y: self.continue_button.y,
            w: 126.,
            h: self.continue_button.h,
        }
    }
    pub fn hit(&self, x: f64, y: f64) -> Option<Choice> {
        if self.back.hit(x, y) {
            return Some(Choice::Back);
        }
        if self.continue_button.hit(x, y) {
            return Some(Choice::Continue);
        }
        if self.watch.hit(x, y) {
            return Some(Choice::Select(Mode::Watch, crate::parts::Hand::Both));
        }
        if self.hands.hit(x, y) {
            return Some(Choice::Hands);
        }
        for (j, mode) in [Mode::Melody, Mode::Rhythm, Mode::Recital]
            .iter()
            .enumerate()
        {
            for (hand_idx, rect) in self.modes[j].iter().enumerate() {
                if rect.hit(x, y) {
                    return Some(match hand_idx {
                        0 => Choice::Select(*mode, crate::parts::Hand::Left),
                        1 => Choice::Select(*mode, crate::parts::Hand::Right),
                        _ => Choice::Select(*mode, crate::parts::Hand::Both),
                    });
                }
            }
        }
        None
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SimpleHands {
    last: [bool; 2],
    shadow: [bool; 2],
}
impl SimpleHands {
    pub fn hands(mode: Mode, hand: crate::parts::Hand) -> [bool; 2] {
        use crate::parts::Hand;
        if mode == Mode::Watch {
            return [false, false];
        }
        [hand != Hand::Right, hand != Hand::Left]
    }
    pub fn update(&mut self, on: [bool; 2]) {
        for ((on, last), shadow) in on.iter().zip(&mut self.last).zip(&mut self.shadow) {
            if *on != *last {
                *shadow = !*on;
                *last = *on;
            }
        }
    }
    /// Visible keyboard texture of hand 0 (left) or 1 (right).
    pub fn texture(&self, hand: usize) -> &'static str {
        match (hand, self.shadow[hand]) {
            (0, false) => "simple_keyboard_left",
            (0, true) => "simple_shadow_left",
            (_, false) => "simple_keyboard_right",
            (_, true) => "simple_shadow_right",
        }
    }
    /// Hand image shown (at y = 70 in the frame) once the hand is on.
    pub fn hand_visible(&self, hand: usize) -> bool {
        self.last[hand]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn simple_instruction_layers_follow_hand_transitions() {
        use crate::parts::Hand;
        let mut s = SimpleHands::default();
        s.update(SimpleHands::hands(Mode::Watch, Hand::Both));
        assert_eq!(
            [s.texture(0), s.texture(1)],
            ["simple_keyboard_left", "simple_keyboard_right"]
        );
        assert!(!s.hand_visible(0) && !s.hand_visible(1));
        s.update(SimpleHands::hands(Mode::Melody, Hand::Left));
        assert_eq!(
            [s.texture(0), s.texture(1)],
            ["simple_keyboard_left", "simple_keyboard_right"]
        );
        assert!(s.hand_visible(0) && !s.hand_visible(1));
        s.update(SimpleHands::hands(Mode::Rhythm, Hand::Right));
        assert_eq!(
            [s.texture(0), s.texture(1)],
            ["simple_shadow_left", "simple_keyboard_right"]
        );
        assert!(!s.hand_visible(0) && s.hand_visible(1));
        s.update(SimpleHands::hands(Mode::Watch, Hand::Right));
        assert_eq!(
            [s.texture(0), s.texture(1)],
            ["simple_shadow_left", "simple_shadow_right"]
        );
        s.update(SimpleHands::hands(Mode::Recital, Hand::Both));
        assert_eq!(
            [s.texture(0), s.texture(1)],
            ["simple_keyboard_left", "simple_keyboard_right"]
        );
        assert!(s.hand_visible(0) && s.hand_visible(1));
    }

    #[test]
    fn song_setup_captions_fit_all_locales_without_truncation() {
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 240, 100).unwrap();
        let ctx = gtk4::cairo::Context::new(&surface).unwrap();
        let mut locale = crate::i18n::Locale::default();
        for _ in 0..15 {
            let cat = crate::i18n::Catalog::load(locale);
            for (text, w, h, bold) in [
                (cat.text("Percussions"), 167., 50., true),
                (cat.text("Timbres MIDI"), 167., 50., true),
                (cat.text("Modulations"), 167., 50., true),
                (
                    cat.key("osynNoPercussion", "Sans percussion"),
                    167.,
                    50.,
                    true,
                ),
                (cat.text("Main gauche"), 106., 97., false),
                (cat.text("Main droite"), 107., 97., false),
                (cat.text("Deux mains"), 218., 92., false),
                (cat.text("Instruments et mains"), 218., 92., false),
                (
                    cat.key("watchAndListen", "Regarder et écouter seulement"),
                    218.,
                    97.,
                    false,
                ),
            ]
            .into_iter()
            .chain(
                crate::progress_breakdown::Tab::ALL
                    .into_iter()
                    .map(|tab| (cat.text(tab.title()), 167., 50., true)),
            ) {
                let (size, lines) =
                    caption_lines(&ctx, text, Rect { x: 0., y: 0., w, h }, 17., bold);
                assert!(
                    size >= 10. && !lines.is_empty(),
                    "{}: {text}",
                    locale.code()
                );
                assert!(
                    lines.len() as f64 * (size + 4.) <= h - 8.,
                    "{}: {text}",
                    locale.code()
                );
                assert!(
                    !lines.iter().any(|line| line.ends_with('…')),
                    "{}: {text}",
                    locale.code()
                );
                assert!(
                    lines
                        .iter()
                        .all(|l| crate::text_width(&ctx, l, size, bold) <= w - 16.),
                    "{}: {text}",
                    locale.code()
                );
                assert_eq!(
                    lines.join("").split_whitespace().collect::<String>(),
                    text.split_whitespace().collect::<String>(),
                    "{}: {text}",
                    locale.code()
                );
            }
            locale = locale.next(false);
        }
    }
    #[test]
    fn instruction_wrap_respects_visual_text_region() {
        for mode in Mode::ALL {
            let lines = wrap_instructions(mode.instructions(), 45);
            assert!(!lines.is_empty());
            assert!(lines.iter().all(|s| s.chars().count() <= 45));
            assert_eq!(lines.join(" "), mode.instructions());
        }
    }
    #[test]
    fn only_practice_modes_have_independent_score_histories() {
        assert_eq!(Mode::Watch.history_mode(), None);
        assert_eq!(
            Mode::Melody.history_mode(),
            Some(crate::hand_history::Mode::Melody)
        );
        assert_eq!(
            Mode::Rhythm.history_mode(),
            Some(crate::hand_history::Mode::Rhythm)
        );
        assert_eq!(
            Mode::Recital.history_mode(),
            Some(crate::hand_history::Mode::Recital)
        );
    }
    #[test]
    fn all_modes_have_distinct_names_and_help() {
        let mut names = std::collections::HashSet::new();
        for mode in Mode::ALL {
            assert!(names.insert(mode.name()));
            assert!(!mode.instructions().is_empty());
        }
    }
    #[test]
    fn mode_buttons_use_the_original_title_and_detail_resources() {
        assert_eq!(Mode::Watch.title_key(), None);
        assert_eq!(Mode::Watch.detail_key(), None);
        assert_eq!(Mode::Melody.title_key(), Some("modeMelody1"));
        assert_eq!(Mode::Melody.detail_key(), Some("modeMelody2"));
        assert_eq!(Mode::Rhythm.title_key(), Some("modeRhythm1"));
        assert_eq!(Mode::Rhythm.detail_key(), Some("modeRhythm2"));
        assert_eq!(Mode::Recital.title_key(), Some("modeRecital1"));
        assert_eq!(Mode::Recital.detail_key(), Some("modeRecital2"));
    }
}

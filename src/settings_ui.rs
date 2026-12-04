// SPDX-License-Identifier: AGPL-3.0-only
//! Presentation policy: stable setting identifiers, independent of visible rows.
//! Switching detail levels never modifies musical preferences.
use super::*;

pub(crate) fn simple_rows(tab: usize) -> &'static [usize] {
    match tab {
        0 => &[0, 1, 2, 3, 4],
        1 => &[0, 1, 4, 8],
        2 => &[3, 4, 5, 15, 16],
        3 => &[0, 1, 2, 4, 5],
        4 => &[0, 1, 2, 3],
        5 => &[0, 1],
        6 => &[0],
        _ => &[],
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DetailMode(pub bool);
impl DetailMode {
    fn path() -> PathBuf {
        app_paths::state_file("settings_detail.tsv")
    }
    fn decode(raw: &str) -> Option<Self> {
        match raw {
            "OSETUI1\nS\n" => Some(Self(false)),
            "OSETUI1\nA\n" => Some(Self(true)),
            _ => None,
        }
    }
    pub(crate) fn load() -> Self {
        persistence::load_value(&Self::path(), 64, Self::decode)
    }
    fn save(self, previous: Self) -> std::io::Result<()> {
        persistence::update_value(
            &Self::path(),
            64,
            Self::decode,
            |stored| persistence::merge_field(stored, &previous, &self),
            |stored| Ok(format!("OSETUI1\n{}\n", if stored.0 { "A" } else { "S" })),
        )
        .map(|_| ())
    }
}
/// Wrap using the same fallback fonts as label(), breaking long device
/// identifiers too. Each result fits the actual measured width.
pub(crate) fn wrap_text(
    ctx: &Context,
    text: &str,
    size: f64,
    width: f64,
    bold: bool,
) -> Vec<String> {
    let mut result = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if text_width(ctx, &candidate, size, bold) <= width {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                result.push(std::mem::take(&mut line));
            }
            for ch in word.chars() {
                line.push(ch);
                if text_width(ctx, &line, size, bold) > width && line.chars().count() > 1 {
                    line.pop();
                    result.push(std::mem::take(&mut line));
                    line.push(ch);
                }
            }
        }
        result.push(line);
    }
    result
}
/// Measure before truncating, keep readable font size. Middle ellipsis preserves
/// file extensions and path suffixes; no byte slicing of UTF-8.
pub(crate) fn ellipsize(
    ctx: &Context,
    text: &str,
    size: f64,
    width: f64,
    bold: bool,
    middle: bool,
) -> String {
    if text_width(ctx, text, size, bold) <= width {
        return text.to_owned();
    }
    if text_width(ctx, "…", size, bold) > width {
        return String::new();
    }
    let chars: Vec<_> = text.chars().collect();
    let candidate = |n: usize| {
        if middle {
            let left = n.div_ceil(2);
            let right = n / 2;
            format!(
                "{}…{}",
                chars[..left].iter().collect::<String>(),
                chars[chars.len() - right..].iter().collect::<String>()
            )
        } else {
            format!("{}…", chars[..n].iter().collect::<String>())
        }
    };
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let m = (lo + hi).div_ceil(2);
        if text_width(ctx, &candidate(m), size, bold) <= width {
            lo = m;
        } else {
            hi = m - 1;
        }
    }
    candidate(lo)
}
fn luminance(c: Color) -> f64 {
    let l = |v: f64| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * l(c.r) + 0.7152 * l(c.g) + 0.0722 * l(c.b)
}
fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
fn mix(a: Color, b: Color, t: f64) -> Color {
    Color::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        1.,
    )
}
fn contrast_color(color: Color, backgrounds: &[Color], target: Color, minimum: f64) -> Color {
    let mut color = Color { a: 1., ..color };
    for _ in 0..100 {
        if backgrounds.iter().all(|bg| contrast(color, *bg) >= minimum) {
            break;
        }
        color = mix(color, target, 0.07);
    }
    color
}
pub(crate) fn ensure_ui_contrast(colors: &mut HashMap<String, Color>) {
    let white = WHITE;
    let black = Color::rgba(0., 0., 0., 1.);
    for key in [
        "buttonAccept",
        "buttonAcceptHover",
        "buttonFace",
        "buttonFaceHover",
        "buttonSunken",
        "buttonSunkenHover",
        "buttonDeny",
        "buttonDenyHover",
    ] {
        if let Some(c) = colors.get_mut(key) {
            *c = contrast_color(*c, &[white], black, 5.);
        }
    }
    let backgrounds =
        ["menuBackground", "menuBackgroundAccent"].map(|k| colors.get(k).copied().unwrap_or(DARK));
    let target = if luminance(backgrounds[0]) > 0.25 {
        black
    } else {
        white
    };
    for key in [
        "textAgainstBackgroundFaded",
        "warnAgainstBackground",
        "settingsDetail",
        "accentAgainstBackground",
    ] {
        if let Some(c) = colors.get_mut(key) {
            let base = mix(backgrounds[1], *c, c.a);
            *c = contrast_color(base, &backgrounds, target, 4.5);
        }
    }
}
#[derive(Clone)]
pub(crate) struct UiNotice {
    title: &'static str,
    detail: String,
    expires: Instant,
    screen: Screen,
}
impl State {
    pub(crate) fn inform(&mut self, title: &'static str, detail: String) {
        self.message.clear();
        self.settings_nav.ui_notice = Some(UiNotice {
            title,
            detail,
            expires: Instant::now() + Duration::from_secs(4),
            screen: self.screen,
        });
    }
    pub(crate) fn poll_ui_notice(&mut self) -> bool {
        if self
            .settings_nav
            .ui_notice
            .as_ref()
            .is_some_and(|n| n.expires <= Instant::now() || n.screen != self.screen)
        {
            self.settings_nav.ui_notice = None;
            true
        } else {
            false
        }
    }
    pub(crate) fn draw_ui_notice(&self, ctx: &Context) {
        let Some(n) = self
            .settings_nav
            .ui_notice
            .as_ref()
            .filter(|n| n.screen == self.screen && n.expires > Instant::now())
        else {
            return;
        };
        if self.settings_nav.midi_notice.is_some()
            || self.midi_input_state.midi_disconnect_visible
            || self.hotplug_visible()
        {
            return;
        }
        let width = (self.visual_layout.stage_width - 40.).min(480.);
        let x = self.visual_layout.stage_width - width - 20.;
        let y = 56.;
        let detail = n.detail.as_str();
        let lines = wrap_text(ctx, detail, 15., width - 44., false);
        let h = 58. + lines.len().min(4) as f64 * 20.;
        rounded(
            ctx,
            x + 3.,
            y + 4.,
            width,
            h,
            8.,
            Color::rgba(0., 0., 0., 0.3),
        );
        rounded(
            ctx,
            x,
            y,
            width,
            h,
            8.,
            self.visual_layout.theme.get("menuBackground"),
        );
        rounded(
            ctx,
            x + 8.,
            y + 10.,
            5.,
            h - 20.,
            2.,
            self.visual_layout.theme.get("buttonFace"),
        );
        let c = self.visual_layout.theme.get("textAgainstBackground");
        label(
            ctx,
            &ellipsize(
                ctx,
                self.visual_layout.theme.text(n.title),
                18.,
                width - 40.,
                true,
                false,
            ),
            x + 24.,
            y + 23.,
            18.,
            c,
            false,
            true,
        );
        for (i, line) in lines.iter().take(4).enumerate() {
            let line = if i == 3 && lines.len() > 4 {
                format!("{line}…")
            } else {
                line.clone()
            };
            label(
                ctx,
                &ellipsize(ctx, &line, 15., width - 44., false, false),
                x + 24.,
                y + 48. + i as f64 * 20.,
                15.,
                c,
                false,
                false,
            );
        }
    }
    pub(crate) fn settings_display_value(&self, index: usize, value: &str) -> String {
        let tr = |s: &str| self.visual_layout.theme.text(s).to_owned();
        if self.visual_layout.theme.catalog.locale.is_french() {
            return value.to_owned();
        }
        // User-controlled values are separated from translatable format strings.
        match (self.settings_nav.settings_tab, index) {
            (0, 3) => return format!("{}   {}", self.profile(), tr("[Cliquer pour changer]")),
            (1, 1) => {
                let name = match &self.midi_input_state.midi_input_mode {
                    midi_prefs::Mode::Named(n) => {
                        if self.midi_input_state.midi_device_names.contains(n) {
                            n.clone()
                        } else {
                            format!("{} {}", n, tr("(déconnecté)"))
                        }
                    }
                    other => tr(&other.display()),
                };
                return format!(
                    "{}: {} · {} {}",
                    tr("Périphériques"),
                    self.midi_input_state.midi_devices,
                    name,
                    tr("[Cliquer pour choisir]")
                );
            }
            (1, 8) => {
                return format!(
                    "{} · {}",
                    self.midi_output_state
                        .output_settings
                        .selected
                        .clone()
                        .unwrap_or_else(|| tr("Aucune sortie MIDI")),
                    tr("[Configurer]")
                );
            }
            (2, 2) => {
                let name = self
                    .audio_state
                    .audio_preferences
                    .soundfont
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map_or_else(|| tr("Système"), |n| n.to_string_lossy().to_string());
                return format!(
                    "{name}{} {}",
                    if self.audio_state.audio_preferences.soundfont
                        != self.audio_state.soundfont_saved
                    {
                        format!(" {}", tr("(diffère du réglage enregistré)"))
                    } else {
                        String::new()
                    },
                    tr("[Cliquer pour choisir SF2/SF3]")
                );
            }
            (2, 5) => {
                let name = self
                    .midi_output_state
                    .output_settings
                    .selected
                    .clone()
                    .unwrap_or_else(|| tr("Désactivée"));
                let status = if self.midi_output_state.output_settings.selected.is_some()
                    && !self.midi_output_state.output_active
                {
                    tr("(non active)")
                } else if self.midi_output_state.output_settings
                    != self.midi_output_state.output_saved
                {
                    tr("(non enregistrée)")
                } else {
                    String::new()
                };
                return format!("{name} {status} {}", tr("[Configurer]"));
            }
            (2, 1) => {
                return value.strip_prefix("FluidSynth actif").map_or_else(
                    || tr(value),
                    |rest| format!("{}{}", tr("FluidSynth actif"), rest),
                );
            }
            (4, 2) => {
                return self
                    .visual_layout
                    .theme
                    .tr("songCount", "%1% morceaux")
                    .replace("%1%", &self.library_data.songs.len().to_string());
            }
            _ => {}
        }
        let exact = tr(value);
        if exact != value {
            return exact;
        }
        if let Some((first, tail)) = value.split_once(" [") {
            let hint = format!("[{tail}");
            return format!("{} {}", tr(first.trim()), tr(&hint));
        }
        exact
    }
}
/// Canvas-only help. A native tooltip window can steal the click which
/// follows a change of screen or a modal dialog in some GTK backends.
pub(crate) struct UiTooltip {
    screen: Screen,
    text: String,
    x: f64,
    y: f64,
    since: Instant,
    visible: bool,
}
impl State {
    pub(crate) fn update_ui_tooltip(&mut self, x: f64, y: f64) -> bool {
        let text = self.ui_tooltip_at(x, y);
        if self
            .settings_nav
            .ui_tooltip
            .as_ref()
            .is_some_and(|t| t.screen == self.screen && text.as_deref() == Some(t.text.as_str()))
        {
            return false;
        }
        let old = self
            .settings_nav
            .ui_tooltip
            .take()
            .is_some_and(|t| t.visible);
        self.settings_nav.ui_tooltip = text.map(|text| UiTooltip {
            screen: self.screen,
            text,
            x,
            y,
            since: Instant::now(),
            visible: false,
        });
        old
    }
    pub(crate) fn poll_ui_tooltip(&mut self) -> bool {
        let Some(t) = self.settings_nav.ui_tooltip.as_mut() else {
            return false;
        };
        if t.screen != self.screen {
            let old = t.visible;
            self.settings_nav.ui_tooltip = None;
            return old;
        }
        if !t.visible && t.since.elapsed() >= Duration::from_millis(700) {
            t.visible = true;
            return true;
        }
        false
    }
    pub(crate) fn draw_ui_tooltip(&self, ctx: &Context) {
        let Some(t) = self
            .settings_nav
            .ui_tooltip
            .as_ref()
            .filter(|t| t.screen == self.screen && t.visible)
        else {
            return;
        };
        if self.hotplug_visible() || self.midi_input_state.midi_disconnect_visible {
            return;
        }
        let width = (self.visual_layout.stage_width - 40.).min(580.);
        let lines = wrap_text(ctx, &t.text, 14., width - 24., false);
        let height = 24. + lines.len().min(7) as f64 * 18.;
        let x = (t.x + 12.).clamp(12., self.visual_layout.stage_width - width - 12.);
        let y = if t.y + height + 28. < self.visual_layout.stage_height {
            t.y + 20.
        } else {
            (t.y - height - 12.).max(12.)
        };
        rounded(
            ctx,
            x,
            y,
            width,
            height,
            6.,
            self.visual_layout.theme.get("menuBackground"),
        );
        for (i, line) in lines.iter().take(7).enumerate() {
            let line = if i == 6 && lines.len() > 7 {
                format!("{line}…")
            } else {
                line.clone()
            };
            label(
                ctx,
                &ellipsize(ctx, &line, 14., width - 24., false, false),
                x + 12.,
                y + 17. + i as f64 * 18.,
                14.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
    }
}
impl State {
    pub(crate) fn ui_tooltip_at(&self, x: f64, y: f64) -> Option<String> {
        match self.screen {
            Screen::Folders => self
                .folder_at(x, y)
                .and_then(|i| self.library_data.watched_folders.folders().get(i))
                .map(|p| p.display().to_string()),
            Screen::Home if self.visual_layout.title_layout.profile.hit(x, y) => {
                Some(self.profile().to_owned())
            }
            Screen::SongSetup
                if y < 44.
                    && x > self.song_setup_layout.back.x + self.song_setup_layout.back.w
                    && x < self.song_setup_layout.results_button().x =>
            {
                Some(history::short_song(std::path::Path::new(&self.song_source)))
            }
            Screen::PartSetup
                if (advanced_parts::PANE_TOP..advanced_parts::PANE_BOTTOM).contains(&y) =>
            {
                let (slot, _) = advanced_parts::hit_card(
                    self.visual_layout.stage_width,
                    x,
                    y + advanced_parts::scroll_offset_fraction(self.part_editor.parts_scroll_px),
                )?;
                let index = self.part_editor.parts_first_index + slot;
                let part = if let Some(cards) = &self.part_editor.advanced_prepared_cards {
                    cards.get(index)?.raw
                } else {
                    self.parts.as_ref()?.list().get(index)?.0
                };
                self.song
                    .as_ref()
                    .map(|song| advanced_parts_screen::part_title(song, part))
            }
            Screen::Benchmark
                if (60. ..150.).contains(&y) && x < self.visual_layout.stage_width - 245. =>
            {
                Some(history::short_song(std::path::Path::new(&self.song_source)))
            }
            Screen::RecycleConfirm
                if y > self.visual_layout.stage_height / 2. - 120.
                    && y < self.visual_layout.stage_height / 2. + 40. =>
            {
                self.library_data
                    .recycle_candidate
                    .as_ref()
                    .map(|p| p.display().to_string())
            }
            Screen::Shortcuts if y >= 143. => {
                let (h, count) = self.shortcut_rows();
                let row = ((y - 143.) / h).floor() as usize;
                if row >= count {
                    return None;
                }
                let c = *shortcuts::COMMANDS.get(self.settings_nav.shortcut_scroll + row)?;
                Some(format!(
                    "{} : {}",
                    self.visual_layout.theme.text(c.title()),
                    self.settings_nav
                        .shortcut_store
                        .bindings(c)
                        .iter()
                        .map(|v| v.localized_label(&self.visual_layout.theme.catalog))
                        .collect::<Vec<_>>()
                        .join(" / ")
                ))
            }
            Screen::TimbreSetup
                if self.instrument_volume_rects()[1].hit(x, y)
                    && !self.part_editor.global_timbre_picker =>
            {
                Some(
                    self.visual_layout
                        .theme
                        .text("Volume de l'instrument")
                        .to_owned(),
                )
            }
            _ => None,
        }
    }
}
#[derive(Clone)]
pub(crate) struct MidiNotice {
    title: &'static str,
    detail: String,
    expires: Instant,
    connected: bool,
}
impl State {
    pub(crate) fn settings_visible_ids(&self) -> Vec<usize> {
        if self.settings_nav.settings_detail.0 {
            (0..[5, 9, 21, 6, 4, 2, 1][self.settings_nav.settings_tab]).collect()
        } else {
            simple_rows(self.settings_nav.settings_tab).to_vec()
        }
    }
    pub(crate) fn settings_tab_name(&self, index: usize) -> &str {
        if index == 5 {
            self.visual_layout.theme.text("Affichage")
        } else {
            self.visual_layout.theme.text(Self::SETTINGS_TABS[index])
        }
    }
    pub(crate) fn settings_toggle_rect(&self) -> layout::Rect {
        layout::Rect {
            x: self.visual_layout.stage_width - 252.,
            y: 3.,
            w: 244.,
            h: 38.,
        }
    }
    pub(crate) fn draw_settings_toggle(&self, ctx: &Context) {
        let r = self.settings_toggle_rect();
        self.button(
            ctx,
            r.x,
            r.y,
            r.w,
            r.h,
            if self.settings_nav.settings_detail.0 {
                "Paramètres simples"
            } else {
                "Paramètres avancés"
            },
            false,
        );
    }
    pub(crate) fn toggle_settings_detail(&mut self) {
        let old = self.settings_nav.settings_detail;
        let next = DetailMode(!old.0);
        if let Err(e) = next.save(old) {
            self.message = format!("Mode d'affichage non enregistré : {e}");
            return;
        }
        self.settings_nav.settings_detail = next;
        self.settings_nav.settings_scroll_px = 0.;
        self.midi_output_state.output_page = 0;
        self.settings_nav.keyboard_focus = 0;
        self.settings_nav.keyboard_nav_visible = false;
        self.message.clear();
    }
    pub(crate) fn settings_row_step(&self) -> f64 {
        self.visual_layout
            .settings_layout
            .detail_button_size
            .1
            .max(50.)
            + self.visual_layout.settings_layout.detail_spacing.max(8.)
    }
    pub(crate) fn settings_viewport(&self) -> layout::Rect {
        let c = self.visual_layout.settings_layout.content;
        layout::Rect {
            x: c.x,
            y: c.y + 58.,
            w: c.w,
            h: (c.h - 132.).max(0.),
        }
    }
    pub(crate) fn settings_stepper_rects(&self, index: usize) -> [layout::Rect; 2] {
        let r = self.settings_item_rect(index);
        let right = r.x + r.w - 6.;
        [
            layout::Rect {
                x: right - 104.,
                y: r.y + 5.,
                w: 48.,
                h: r.h - 10.,
            },
            layout::Rect {
                x: right - 48.,
                y: r.y + 5.,
                w: 48.,
                h: r.h - 10.,
            },
        ]
    }
    pub(crate) fn draw_stepper(&self, ctx: &Context, r: layout::Rect, minus: bool, enabled: bool) {
        self.styled_window(
            ctx,
            "sunkenButton",
            r.x,
            r.y,
            r.w,
            r.h,
            self.visual_layout.theme.get(if enabled {
                "buttonFace"
            } else {
                "buttonSunken"
            }),
        );
        // Geometry instead of a font glyph: exact optical centering in
        // every theme, font, scale and locale.
        let c = self.visual_layout.theme.get(if enabled {
            "buttonText"
        } else {
            "textAgainstBackgroundFaded"
        });
        let x = r.x + r.w / 2.;
        let y = r.y + r.h / 2.;
        crate::app::paint_adjustment_symbol(ctx, x, y, 16., !minus, c);
    }
    pub(crate) fn output_list_top(&self) -> f64 {
        if self.settings_nav.settings_detail.0 {
            184.
        } else {
            139.
        }
    }
    pub(crate) fn output_page_size(&self) -> usize {
        (((self.visual_layout.stage_height - 106. - self.output_list_top()) / 48.).floor() as usize)
            .clamp(1, 10)
    }
    pub(crate) fn output_local_rect(&self) -> layout::Rect {
        layout::Rect {
            x: 125.,
            y: 3.,
            w: 220.,
            h: 38.,
        }
    }
    pub(crate) fn output_keyboard_targets(&self) -> Vec<layout::Rect> {
        let r = |x, y, w, h| layout::Rect { x, y, w, h };
        let mut v = vec![
            r(5., 3., 108., 38.),
            self.output_local_rect(),
            self.settings_toggle_rect(),
            r(25., 64., 180., 44.),
        ];
        if self.settings_nav.settings_detail.0 {
            v.extend([
                r(215., 64., 44., 44.),
                r(264., 64., 140., 44.),
                r(409., 64., 44., 44.),
            ]);
            for x in [466., 555., 644.] {
                v.push(r(x, 64., 85., 44.));
            }
            v.extend([
                r(self.visual_layout.stage_width - 285., 64., 258., 44.),
                r(350., 120., 40., 38.),
                r(395., 120., 150., 38.),
                r(550., 120., 40., 38.),
                r(self.visual_layout.stage_width - 300., 120., 273., 38.),
            ]);
        }
        let count = self.output_page_size();
        for i in 0..self
            .midi_output_state
            .output_names
            .len()
            .saturating_sub(self.midi_output_state.output_page * count)
            .min(count)
        {
            let y = self.output_list_top() + i as f64 * 48.;
            v.push(r(27., y, self.visual_layout.stage_width - 225., 44.));
            v.push(r(self.visual_layout.stage_width - 190., y + 3., 155., 38.));
        }
        for (x, w) in [(25., 200.), (246., 160.), (420., 160.), (595., 155.)] {
            v.push(r(x, self.visual_layout.stage_height - 94., w, 44.));
        }
        v
    }
    pub(crate) fn midi_keyboard_hit(&self, x: f64, y: f64) -> Option<u8> {
        (self.settings_nav.settings_tab == 1
            && self.settings_nav.settings_detail.0
            && self.settings_viewport().hit(x, y)
            && !self.hotplug_visible()
            && !self.midi_input_state.midi_disconnect_visible)
            .then(|| self.midi_keyboard_bounds().hit(x, y))
            .flatten()
    }
    pub(crate) fn midi_notice(&mut self, title: &'static str, detail: String, connected: bool) {
        self.settings_nav.midi_notice = Some(MidiNotice {
            title,
            detail,
            connected,
            expires: Instant::now() + Duration::from_secs(5),
        });
    }
    pub(crate) fn poll_midi_notice(&mut self) -> bool {
        if self
            .settings_nav
            .midi_notice
            .as_ref()
            .is_some_and(|n| Instant::now() >= n.expires)
        {
            self.settings_nav.midi_notice = None;
            true
        } else {
            false
        }
    }
    pub(crate) fn midi_notice_state(&self) -> serde_json::Value {
        self.settings_nav.midi_notice.as_ref().map_or(
            serde_json::Value::Null,
            |n| serde_json::json!({"title":n.title,"detail":n.detail,"connected":n.connected}),
        )
    }
    pub(crate) fn draw_midi_notice(&self, ctx: &Context) {
        let Some(n) = &self.settings_nav.midi_notice else {
            return;
        };
        if self.midi_input_state.midi_disconnect_visible || self.hotplug_visible() {
            return;
        }
        let width = (self.visual_layout.stage_width - 40.).min(490.);
        let lines = wrap_text(ctx, &n.detail, 16., width - 48., false);
        let shown = lines.len().min(5);
        let h = 58. + shown as f64 * 22.;
        let x = self.visual_layout.stage_width - width - 20.;
        let y = 60.;
        rounded(
            ctx,
            x + 3.,
            y + 5.,
            width,
            h,
            12.,
            Color::rgba(0., 0., 0., 0.35),
        );
        rounded(
            ctx,
            x,
            y,
            width,
            h,
            12.,
            self.visual_layout.theme.get("menuBackground"),
        );
        rounded(
            ctx,
            x + 8.,
            y + 12.,
            5.,
            h - 24.,
            2.,
            if n.connected {
                Color::rgba(0.23, 0.68, 0.43, 1.)
            } else {
                Color::rgba(0.85, 0.57, 0.20, 1.)
            },
        );
        let color = self.visual_layout.theme.get("textAgainstBackground");
        label(
            ctx,
            self.visual_layout.theme.text(n.title),
            x + 25.,
            y + 24.,
            single_line_size(
                ctx,
                self.visual_layout.theme.text(n.title),
                19.,
                width - 48.,
                true,
            ),
            color,
            false,
            true,
        );
        for (i, line) in lines.iter().take(shown).enumerate() {
            let line = if i == shown - 1 && lines.len() > shown {
                format!("{}…", line)
            } else {
                line.clone()
            };
            label(
                ctx,
                &line,
                x + 25.,
                y + 53. + i as f64 * 22.,
                single_line_size(ctx, &line, 16., width - 48., false),
                color,
                false,
                false,
            );
        }
    }
    pub(crate) fn midi_disconnect_rect(&self) -> layout::Rect {
        layout::Rect {
            x: (self.visual_layout.stage_width - 800.) / 2.,
            y: (self.visual_layout.stage_height - 440.) / 2.,
            w: 800.,
            h: 440.,
        }
    }
    pub(crate) fn draw_midi_disconnect_dialog(&self, ctx: &Context) {
        let r = self.midi_disconnect_rect();
        rect(
            ctx,
            0.,
            0.,
            self.visual_layout.stage_width,
            self.visual_layout.stage_height,
            Color::rgba(0., 0., 0., 0.45),
        );
        rounded(
            ctx,
            r.x,
            r.y,
            r.w,
            r.h,
            12.,
            self.visual_layout.theme.get("menuBackgroundAccent"),
        );
        let color = self.visual_layout.theme.get("textAgainstBackground");
        self.button(ctx, r.x + 20., r.y + 15., 108., 42., "Retour", false);
        label(
            ctx,
            self.visual_layout.theme.text("Connexion MIDI perdue"),
            r.x + 465.,
            r.y + 36.,
            single_line_size(
                ctx,
                self.visual_layout.theme.text("Connexion MIDI perdue"),
                24.,
                600.,
                true,
            ),
            color,
            true,
            true,
        );
        if let Some(image) = self.render_cache.icons.get("device_disconnect") {
            let _ = ctx.save();
            let scale = (440. / f64::from(image.width()))
                .min(210. / f64::from(image.height()))
                .min(1.);
            ctx.translate(
                r.x + (r.w - f64::from(image.width()) * scale) / 2.,
                r.y + 78.,
            );
            ctx.scale(scale, scale);
            let _ = ctx.set_source_surface(image, 0., 0.);
            let _ = ctx.paint();
            let _ = ctx.restore();
        }
        let text=self.visual_layout.theme.text("Vérifiez que votre piano est allumé et que le câble est branché. Synthesis le reconnectera automatiquement dès son retour.");
        let (size, lines) = (14..=21)
            .rev()
            .find_map(|size| {
                let size = f64::from(size);
                let lines = wrap_text(ctx, text, size, r.w - 64., false);
                (lines.len() as f64 * (size + 7.) <= 108.).then_some((size, lines))
            })
            .unwrap_or_else(|| (14., wrap_text(ctx, text, 14., r.w - 64., false)));
        let top = r.y + 366. - (lines.len().saturating_sub(1) as f64) * (size + 7.) / 2.;
        for (i, line) in lines.iter().enumerate() {
            label(
                ctx,
                line,
                r.x + r.w / 2.,
                top + i as f64 * (size + 7.),
                size,
                color,
                true,
                false,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_detail_default_and_wrap() {
        assert!(!DetailMode::default().0);
        assert!(DetailMode::decode("OSETUI1\nA\n").unwrap().0);
        assert!(DetailMode::decode("OSETUI1\nX\n").is_none());
        for tab in 0..7 {
            let ids = simple_rows(tab);
            assert!(!ids.is_empty());
            assert!(ids.windows(2).all(|p| p[0] < p[1]));
        }
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 400, 200).unwrap();
        let ctx = Context::new(&surface).unwrap();
        let text = "Un périphérique MIDI avec un identifiant très long : abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz";
        let lines = wrap_text(&ctx, text, 20., 180., false);
        assert!(lines.len() > 2);
        assert!(
            lines
                .iter()
                .all(|l| text_width(&ctx, l, 20., false) <= 180.)
        );
    }
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    #[test]
    fn audit_ellipsis_and_unicode_wrap_stay_inside_bounds() {
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1024, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        for text in [
            "W".repeat(240),
            "日本語の文章です".repeat(40),
            "繁體中文測試".repeat(50),
        ] {
            for width in [100., 240., 700.] {
                let short = ellipsize(&ctx, &text, 18., width, false, true);
                assert!(text_width(&ctx, &short, 18., false) <= width + 0.01);
                assert!(
                    wrap_text(&ctx, &text, 18., width, false)
                        .iter()
                        .all(|l| text_width(&ctx, l, 18., false) <= width + 0.01)
                );
            }
        }
    }
}

#[cfg(test)]
mod embedded_palette_tests {
    use super::*;
    #[test]
    fn all_palettes_provide_readable_text_and_distinct_selection() {
        for name in crate::theme_choice::NAMES {
            let theme = crate::Theme::named(name);
            for bg in ["menuBackground", "menuBackgroundAccent"] {
                for fg in [
                    "textAgainstBackground",
                    "textAgainstBackgroundFaded",
                    "settingsDetail",
                    "warnAgainstBackground",
                ] {
                    assert!(theme.colors.contains_key(bg) && theme.colors.contains_key(fg));
                    assert!(
                        contrast(theme.get(fg), theme.get(bg)) >= 4.5,
                        "{name} {fg} {bg}"
                    );
                }
            }
            assert!(contrast(theme.get("buttonText"), theme.get("buttonFace")) >= 4.5);
            assert!(contrast(theme.get("buttonText"), theme.get("buttonAccept")) >= 4.5);
            assert!(
                contrast(
                    theme.get("datagridRowBackgroundSelected"),
                    theme.get("menuBackground")
                ) > 1.3
            );
        }
    }
}

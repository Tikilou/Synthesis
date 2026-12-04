// SPDX-License-Identifier: AGPL-3.0-only
//! Persist recognition independently from ALSA's ephemeral addresses.
//! Input/output settings remain authoritative for the actual routing.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const LIMIT: u64 = 512 * 1024;
const MAX_KNOWN: usize = 256;
#[derive(Clone, Default)]
struct Known {
    initialized: bool,
    names: BTreeSet<String>,
}
fn valid(name: &str) -> bool {
    !name.is_empty() && name.len() <= 256 && !name.chars().any(char::is_control)
}
fn internal(name: &str) -> bool {
    name.starts_with("Midi Through / ")
        || name.starts_with("OpenSynthesia Rust / ")
        || name.starts_with("OpenSynthesia MIDI Output / ")
}
impl Known {
    fn path() -> PathBuf {
        app_paths::state_file("midi_hotplug.tsv")
    }
    fn decode(raw: &str) -> Option<Self> {
        let mut lines = raw.lines();
        if lines.next()? != "OMIDIHOT1" {
            return None;
        }
        let mut names = BTreeSet::new();
        for line in lines {
            if names.len() >= MAX_KNOWN || line.len() > 512 {
                return None;
            }
            let name = persistence::decode_hex(line)?;
            if !valid(&name) || !names.insert(name) {
                return None;
            }
        }
        Some(Self {
            initialized: true,
            names,
        })
    }
    fn encode(&self) -> std::io::Result<String> {
        use std::fmt::Write as _;
        if self.names.len() > MAX_KNOWN || self.names.iter().any(|n| !valid(n)) {
            return Err(std::io::Error::other(
                "Limite des périphériques MIDI mémorisés",
            ));
        }
        let mut raw = String::from("OMIDIHOT1\n");
        for name in &self.names {
            for b in name.bytes() {
                write!(raw, "{b:02x}").expect("String write");
            }
            raw.push('\n');
        }
        Ok(raw)
    }
    fn load() -> Self {
        persistence::load_value(&Self::path(), LIMIT, Self::decode)
    }
    fn remember(&mut self, names: BTreeSet<String>) -> std::io::Result<()> {
        if self.initialized && names.is_subset(&self.names) {
            return Ok(());
        }
        *self = persistence::update_value(
            &Self::path(),
            LIMIT,
            Self::decode,
            |stored: &mut Self| {
                stored.initialized = true;
                stored.names.extend(names);
                Ok(())
            },
            Self::encode,
        )?;
        Ok(())
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Caps {
    input: bool,
    output: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Input,
    Output,
    Both,
    Ignore,
}
impl Choice {
    fn input(self) -> bool {
        matches!(self, Self::Input | Self::Both)
    }
    fn output(self) -> bool {
        matches!(self, Self::Output | Self::Both)
    }
    fn label(self) -> &'static str {
        match self {
            Self::Input => "Entrée seule",
            Self::Output => "Sortie seule",
            Self::Both => "Entrée et sortie",
            Self::Ignore => "Ne pas connecter",
        }
    }
}
pub(crate) struct Hotplug {
    known: Known,
    present: BTreeMap<String, Caps>,
    snoozed: BTreeSet<String>,
    disconnected: BTreeSet<String>,
    focus: usize,
    waiting: Option<(String, Choice)>,
    error: Option<String>,
    effective: midi_prefs::Mode,
}
impl Hotplug {
    pub(crate) fn new(mode: &midi_prefs::Mode) -> Self {
        let known = Known::load();
        let effective = Self::effective_mode(mode, &known);
        Self {
            known,
            present: BTreeMap::new(),
            snoozed: BTreeSet::new(),
            disconnected: BTreeSet::new(),
            focus: 0,
            waiting: None,
            error: None,
            effective,
        }
    }
    fn effective_mode(mode: &midi_prefs::Mode, known: &Known) -> midi_prefs::Mode {
        if mode == &midi_prefs::Mode::All {
            // Legacy "all" includes recognized sources, not an unknown
            // hotplugged device before the user has made a choice.
            midi_prefs::Mode::from_names(known.names.clone())
        } else {
            mode.clone()
        }
    }
    pub(crate) fn effective(&self) -> midi_prefs::Mode {
        self.effective.clone()
    }
    fn inventory(inputs: &[String], outputs: &[String]) -> BTreeMap<String, Caps> {
        let mut result = BTreeMap::<String, Caps>::new();
        for n in inputs.iter().filter(|n| valid(n)) {
            result.entry(n.clone()).or_default().input = true;
        }
        for n in outputs.iter().filter(|n| valid(n)) {
            result.entry(n.clone()).or_default().output = true;
        }
        result
    }
    fn current(&self) -> Option<(&str, Caps)> {
        self.present
            .iter()
            .find(|(n, _)| {
                !internal(n) && !self.known.names.contains(*n) && !self.snoozed.contains(*n)
            })
            .map(|(n, c)| (n.as_str(), *c))
    }
    fn choices(caps: Caps) -> Vec<Choice> {
        let mut v = Vec::new();
        if caps.input && caps.output {
            v.push(Choice::Both);
        }
        if caps.input {
            v.push(Choice::Input);
        }
        if caps.output {
            v.push(Choice::Output);
        }
        v.push(Choice::Ignore);
        v
    }
    fn next_mode(&self, mode: &midi_prefs::Mode, name: &str, input: bool) -> midi_prefs::Mode {
        let mut names = match mode {
            midi_prefs::Mode::All => self.known.names.clone(),
            midi_prefs::Mode::Named(n) => BTreeSet::from([n.clone()]),
            midi_prefs::Mode::Selected(ns) => ns.clone(),
            midi_prefs::Mode::Disabled => BTreeSet::new(),
        };
        if *mode == midi_prefs::Mode::All && input {
            return mode.clone();
        }
        if input {
            names.insert(name.to_owned());
        } else {
            names.remove(name);
        }
        midi_prefs::Mode::from_names(names)
    }
}
impl State {
    pub(crate) fn sync_hotplug_input(&mut self) {
        let effective = Hotplug::effective_mode(
            &self.midi_input_state.midi_input_mode,
            &self.midi_input_state.midi_hotplug.known,
        );
        if effective != self.midi_input_state.midi_hotplug.effective {
            self.release_midi_notes();
            if let Some(worker) = &self.midi_input_state.midi_worker {
                worker.set_mode(effective.clone());
            }
            self.midi_input_state.midi_hotplug.effective = effective;
        }
    }
    pub(crate) fn hotplug_inventory(&mut self, inputs: Vec<String>, outputs: Vec<String>) {
        let hot = &mut self.midi_input_state.midi_hotplug;
        let old = hot.present.clone();
        let present = Hotplug::inventory(&inputs, &outputs);
        for (n, c) in &old {
            if c.input && hot.effective.accepts(n) && !present.get(n).is_some_and(|c| c.input) {
                hot.disconnected.insert(n.clone());
            }
        }
        let was_missing = !hot.disconnected.is_empty();
        hot.disconnected
            .retain(|n| hot.effective.accepts(n) && !present.get(n).is_some_and(|c| c.input));
        let restored = was_missing && hot.disconnected.is_empty();
        if restored {
            self.midi_input_state.midi_disconnect_visible = false;
        }
        hot.snoozed.retain(|n| present.contains_key(n));
        hot.present = present;
        if old != hot.present {
            hot.focus = 0;
            hot.error = None;
        }
        // Existing settings are authoritative, including devices absent
        // during migration. First launch after the update preserves
        // already-present devices instead of disrupting legacy workflows.
        let mut recognized: BTreeSet<_> = self
            .midi_output_state
            .output_saved
            .active_names()
            .into_iter()
            .filter(|n| valid(n))
            .collect();
        match &self.midi_input_state.midi_input_mode {
            midi_prefs::Mode::Named(n) if valid(n) => {
                recognized.insert(n.clone());
            }
            midi_prefs::Mode::Selected(ns) => {
                recognized.extend(ns.iter().filter(|n| valid(n)).cloned())
            }
            _ => {}
        }
        // Merge recognition from another window before opening a dialog.
        // Never discard an in-memory recognition if the file is unreadable.
        let stored = Known::load();
        if stored.initialized {
            hot.known.initialized = true;
            hot.known.names.extend(stored.names);
        }
        if !hot.known.initialized {
            recognized.extend(hot.present.keys().cloned());
        }
        recognized.extend(hot.present.keys().filter(|n| internal(n)).cloned());
        if let Some((name, _)) = &hot.waiting {
            recognized.remove(name);
        }
        if let Err(e) = hot.known.remember(recognized) {
            self.message = format!("Mémorisation MIDI impossible : {e}");
        }
        self.sync_hotplug_input();
        if restored {
            self.midi_notice(
                "MIDI reconnecté",
                self.visual_layout
                    .theme
                    .text("Le clavier MIDI est de nouveau disponible.")
                    .into(),
                true,
            );
        }
        if self.screen == Screen::MidiOutputs {
            let names: BTreeSet<_> = outputs
                .into_iter()
                .chain(self.midi_output_state.output_settings.active_names())
                .collect();
            self.midi_output_state.output_names = names.into_iter().collect();
            self.midi_output_state.output_page = self.midi_output_state.output_page.min(
                self.midi_output_state.output_names.len().saturating_sub(1)
                    / self.output_page_size(),
            );
        }
    }
    pub(crate) fn hotplug_input_lost(&self) -> bool {
        !self.midi_input_state.midi_hotplug.disconnected.is_empty()
    }
    pub(crate) fn hotplug_inventory_matches(&self, inputs: &[String], outputs: &[String]) -> bool {
        self.midi_input_state.midi_hotplug.present == Hotplug::inventory(inputs, outputs)
    }
    pub(crate) fn hotplug_visible(&self) -> bool {
        self.midi_input_state.midi_owner_since.is_some()
            && !self.midi_input_state.midi_disconnect_visible
            && !self.playing
            && self.practice_session.rhythm.is_none()
            && self.midi_input_state.midi_hotplug.current().is_some()
    }
    pub(crate) fn hotplug_state(&self) -> serde_json::Value {
        let pending = self.midi_input_state.midi_hotplug.current().map(|(n,c)| serde_json::json!({"name":n,"input":c.input,"output":c.output,"visible":self.hotplug_visible()}));
        serde_json::json!({"pending":pending,"input_mode":self.midi_input_state.midi_input_mode.display(),
            "inputs":self.midi_input_state.midi_device_names.iter().filter(|n|self.midi_input_state.midi_hotplug.effective.accepts(n)).collect::<Vec<_>>(),
            "known":self.midi_input_state.midi_hotplug.known.names,"waiting":self.midi_input_state.midi_hotplug.waiting.is_some()})
    }
    fn hotplug_finish(&mut self, name: String, choice: Choice) {
        {
            let mode = self.midi_input_state.midi_hotplug.next_mode(
                &self.midi_input_state.midi_input_mode,
                &name,
                choice.input(),
            );
            self.choose_midi_input(mode.clone());
            if self.midi_input_state.midi_input_mode != mode {
                self.midi_input_state.midi_hotplug.error = Some(self.message.clone());
                return;
            }
        }
        if let Err(e) = self
            .midi_input_state
            .midi_hotplug
            .known
            .remember(BTreeSet::from([name.clone()]))
        {
            self.message = format!("Mémorisation MIDI impossible : {e}");
            self.midi_input_state.midi_hotplug.error = Some(self.message.clone());
            return;
        }
        self.sync_hotplug_input();
        self.midi_input_state.midi_hotplug.focus = 0;
        self.midi_input_state.midi_hotplug.error = None;
        self.message.clear();
        self.midi_notice(
            "Périphérique MIDI configuré",
            format!(
                "{} : {}",
                name,
                self.visual_layout.theme.text(choice.label())
            ),
            choice != Choice::Ignore,
        );
    }
    fn hotplug_choose(&mut self, choice: Choice) {
        if self.midi_input_state.midi_hotplug.waiting.is_some()
            || self.midi_output_state.output_result.is_some()
        {
            return;
        }
        let Some((name, caps)) = self.midi_input_state.midi_hotplug.current() else {
            return;
        };
        let name = name.to_owned();
        self.midi_input_state.midi_hotplug.error = None;
        if choice.output()
            && caps.output
            && !self.midi_output_state.output_settings.is_enabled(&name)
        {
            let mut next = self.midi_output_state.output_settings.clone();
            if let Err(e) = next.enable_focus(name.clone()) {
                self.message = e.to_string();
                self.midi_input_state.midi_hotplug.error = Some(self.message.clone());
                return;
            }
            self.request_output_change(next);
            if self.midi_output_state.output_result.is_some() {
                self.midi_input_state.midi_hotplug.waiting = Some((name, choice));
            } else {
                self.midi_input_state.midi_hotplug.error = Some(self.message.clone());
            }
        } else {
            self.hotplug_finish(name, choice);
        }
    }
    pub(crate) fn poll_hotplug_choice(&mut self) -> bool {
        if self.midi_output_state.output_result.is_some() {
            return false;
        }
        let Some((name, choice)) = self.midi_input_state.midi_hotplug.waiting.take() else {
            return false;
        };
        if self.midi_output_state.output_saved.is_enabled(&name)
            && self.midi_output_state.output_connected.contains(&name)
        {
            self.hotplug_finish(name, choice);
        } else {
            self.midi_input_state.midi_hotplug.error =
                Some(self.midi_output_state.output_status.clone());
        }
        true
    }
    fn hotplug_geometry(&self) -> (f64, f64) {
        (
            (self.visual_layout.stage_width - 600.) / 2.,
            (self.visual_layout.stage_height - 300.) / 2.,
        )
    }
    pub(crate) fn draw_hotplug(&self, ctx: &Context) {
        if !self.hotplug_visible() {
            return;
        }
        let Some((name, caps)) = self.midi_input_state.midi_hotplug.current() else {
            return;
        };
        let (x, y) = self.hotplug_geometry();
        rect(
            ctx,
            0.,
            0.,
            self.visual_layout.stage_width,
            self.visual_layout.stage_height,
            Color::rgba(0., 0., 0., 0.46),
        );
        rounded(
            ctx,
            x,
            y,
            600.,
            300.,
            10.,
            self.visual_layout.theme.get("menuBackgroundAccent"),
        );
        rect(ctx, x, y, 600., 48., self.visual_layout.theme.get("header"));
        label(
            ctx,
            self.visual_layout.theme.text("Nouveau périphérique MIDI"),
            x + 300.,
            y + 24.,
            24.,
            WHITE,
            true,
            true,
        );
        label(
            ctx,
            name,
            x + 300.,
            y + 80.,
            single_line_size(ctx, name, 21., 560., true),
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            true,
        );
        label(
            ctx,
            self.visual_layout
                .theme
                .text("Comment souhaitez-vous utiliser ce périphérique ?"),
            x + 300.,
            y + 115.,
            18.,
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
        for (i, choice) in Hotplug::choices(caps).iter().enumerate() {
            let bx = x + 20. + (i % 2) as f64 * 285.;
            let by = y + 142. + (i / 2) as f64 * 56.;
            self.button(
                ctx,
                bx,
                by,
                275.,
                48.,
                choice.label(),
                i == self.midi_input_state.midi_hotplug.focus,
            );
        }
        let hint = if self.midi_input_state.midi_hotplug.waiting.is_some() {
            self.visual_layout.theme.text("Connexion en cours...")
        } else if let Some(error) = &self.midi_input_state.midi_hotplug.error {
            error
        } else {
            self.visual_layout
                .theme
                .text("Choix mémorisé. Échap : plus tard. Tab : changer de choix.")
        };
        label(
            ctx,
            hint,
            x + 300.,
            y + 277.,
            single_line_size(ctx, hint, 15., 560., false),
            self.visual_layout.theme.get("textAgainstBackground"),
            true,
            false,
        );
    }
    pub(crate) fn hotplug_press(&mut self, x: f64, y: f64) -> bool {
        if !self.hotplug_visible() {
            return false;
        }
        let Some((_, caps)) = self.midi_input_state.midi_hotplug.current() else {
            return false;
        };
        let (left, top) = self.hotplug_geometry();
        for (i, choice) in Hotplug::choices(caps).into_iter().enumerate() {
            if hit(
                x,
                y,
                left + 20. + (i % 2) as f64 * 285.,
                top + 142. + (i / 2) as f64 * 56.,
                275.,
                48.,
            ) {
                self.hotplug_choose(choice);
                break;
            }
        }
        true
    }
    pub(crate) fn hotplug_key(&mut self, key: gdk::Key) -> bool {
        if !self.hotplug_visible() {
            return false;
        }
        let Some((name, caps)) = self.midi_input_state.midi_hotplug.current() else {
            return false;
        };
        let choices = Hotplug::choices(caps);
        match key {
            gdk::Key::Escape => {
                if self.midi_input_state.midi_hotplug.waiting.is_none() {
                    self.midi_input_state
                        .midi_hotplug
                        .snoozed
                        .insert(name.to_owned());
                    self.midi_input_state.midi_hotplug.focus = 0;
                }
            }
            gdk::Key::Tab | gdk::Key::Right | gdk::Key::Down => {
                self.midi_input_state.midi_hotplug.focus =
                    (self.midi_input_state.midi_hotplug.focus + 1) % choices.len()
            }
            gdk::Key::ISO_Left_Tab | gdk::Key::Left | gdk::Key::Up => {
                self.midi_input_state.midi_hotplug.focus =
                    (self.midi_input_state.midi_hotplug.focus + choices.len() - 1) % choices.len()
            }
            gdk::Key::Return | gdk::Key::KP_Enter => self.hotplug_choose(
                choices[self
                    .midi_input_state
                    .midi_hotplug
                    .focus
                    .min(choices.len() - 1)],
            ),
            _ => {}
        }
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hotplug_known_roundtrip_and_selection_preserve_other_inputs() {
        let known = Known {
            initialized: true,
            names: BTreeSet::from(["old".into(), "other".into()]),
        };
        let raw = known.encode().unwrap();
        assert_eq!(Known::decode(&raw).unwrap().names, known.names);
        let hot = Hotplug {
            known,
            present: BTreeMap::new(),
            snoozed: BTreeSet::new(),
            disconnected: BTreeSet::new(),
            focus: 0,
            waiting: None,
            error: None,
            effective: midi_prefs::Mode::All,
        };
        let mode = hot.next_mode(&midi_prefs::Mode::All, "new", false);
        assert!(mode.accepts("old") && mode.accepts("other") && !mode.accepts("new"));
        let mode = hot.next_mode(&mode, "new", true);
        assert!(mode.accepts("old") && mode.accepts("other") && mode.accepts("new"));
        assert!(!mode.accepts("unknown"));
    }
    #[test]
    fn hotplug_inventory_combines_directions_and_ignores_internal_ports() {
        let present = Hotplug::inventory(
            &["both".into(), "input".into()],
            &["both".into(), "output".into()],
        );
        assert_eq!(Hotplug::choices(present["both"]).len(), 4);
        assert_eq!(Hotplug::choices(present["input"]).len(), 2);
        assert_eq!(Hotplug::choices(present["output"]).len(), 2);
        assert!(internal("Midi Through / Midi Through Port-0"));
    }
}

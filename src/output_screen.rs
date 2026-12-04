// SPDX-License-Identifier: AGPL-3.0-only
use crate::{Screen, State, WHITE, label, midi_output};
use gtk4::cairo::Context;
use std::collections::BTreeSet;
impl State {
    pub(crate) fn draw_midi_outputs(&self, ctx: &Context) {
        self.header(ctx, self.visual_layout.theme.text("Sorties MIDI et audio"));
        let local = self.output_local_rect();
        self.button(
            ctx,
            local.x,
            local.y,
            local.w,
            local.h,
            if self.midi_output_state.output_settings.local_audio {
                "Son de l'ordinateur : activé"
            } else {
                "Son de l'ordinateur : coupé"
            },
            self.midi_output_state.output_settings.local_audio,
        );
        self.draw_settings_toggle(ctx);
        self.button(ctx, 25., 64., 180., 44., "Actualiser", false);
        if self.settings_nav.settings_detail.0 {
            self.draw_stepper(
                ctx,
                crate::layout::Rect {
                    x: 350.,
                    y: 120.,
                    w: 40.,
                    h: 38.,
                },
                true,
                true,
            );
            self.button(
                ctx,
                395.,
                120.,
                150.,
                38.,
                &self
                    .midi_output_state
                    .output_settings
                    .tuning_hz
                    .map_or("Accordage : non géré".into(), |hz| {
                        format!("La : {hz} Hz")
                    }),
                false,
            );
            self.draw_stepper(
                ctx,
                crate::layout::Rect {
                    x: 550.,
                    y: 120.,
                    w: 40.,
                    h: 38.,
                },
                false,
                true,
            );
            self.button(
                ctx,
                self.visual_layout.stage_width - 300.,
                120.,
                273.,
                38.,
                &format!(
                    "Canal : {}",
                    self.midi_output_state
                        .output_settings
                        .forced_channel
                        .map_or("Original".into(), |c| (c + 1).to_string())
                ),
                false,
            );
            self.draw_stepper(
                ctx,
                crate::layout::Rect {
                    x: 215.,
                    y: 64.,
                    w: 44.,
                    h: 44.,
                },
                true,
                true,
            );
            self.button(
                ctx,
                264.,
                64.,
                140.,
                44.,
                &format!(
                    "Vélocité {} %",
                    self.midi_output_state.output_settings.velocity_percent
                ),
                false,
            );
            self.draw_stepper(
                ctx,
                crate::layout::Rect {
                    x: 409.,
                    y: 64.,
                    w: 44.,
                    h: 44.,
                },
                false,
                true,
            );
            self.button(
                ctx,
                self.visual_layout.stage_width - 285.,
                64.,
                258.,
                44.,
                if self.midi_output_state.output_settings.metronome {
                    "Métronome : Activé"
                } else {
                    "Métronome : Désactivé"
                },
                self.midi_output_state.output_settings.metronome,
            );
            for (x, label, enabled) in [
                (
                    466.,
                    "Joueur",
                    self.midi_output_state.output_settings.user_notes,
                ),
                (
                    555.,
                    "Fond",
                    self.midi_output_state.output_settings.background_notes,
                ),
                (
                    644.,
                    "Percuss.",
                    self.midi_output_state.output_settings.percussion,
                ),
            ] {
                self.button(ctx, x, 64., 85., 44., label, enabled);
            }
        } else {
            let text = self
                .visual_layout
                .theme
                .text("Activez votre piano dans la liste pour l'utiliser comme sortie sonore.");
            label(
                ctx,
                text,
                224.,
                86.,
                crate::single_line_size(
                    ctx,
                    text,
                    17.,
                    self.visual_layout.stage_width - 252.,
                    false,
                ),
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
        let count = self.output_page_size();
        let top = self.output_list_top();
        label(
            ctx,
            self.visual_layout.theme.text("Périphériques de sortie"),
            27.,
            top - 12.,
            16.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            true,
        );
        let start = self.midi_output_state.output_page * count;
        for (i, name) in self
            .midi_output_state
            .output_names
            .iter()
            .enumerate()
            .skip(start)
            .take(count)
        {
            let y = top + (i - start) as f64 * 48.;
            self.styled_window(
                ctx,
                "settingsWindow",
                27.,
                y,
                self.visual_layout.stage_width - 55.,
                44.,
                self.visual_layout.theme.get(
                    if self.midi_output_state.output_connected.contains(name) {
                        "buttonAccept"
                    } else if self.midi_output_state.output_settings.is_enabled(name) {
                        "menuBackground"
                    } else {
                        "buttonFace"
                    },
                ),
            );
            let focused = self.midi_output_state.output_settings.selected.as_deref() == Some(name);
            let enabled = self.midi_output_state.output_settings.is_enabled(name);
            let display = format!(
                "{}{}",
                if enabled
                    && self.midi_output_state.output_connected.contains(name)
                    && !self.settings_nav.settings_detail.0
                {
                    "[Connecté] "
                } else if focused
                    && enabled
                    && !self.midi_output_state.output_connected.contains(name)
                {
                    "[Réglages - absent] "
                } else if focused && self.settings_nav.settings_detail.0 {
                    "[Réglages] "
                } else if enabled && !self.midi_output_state.output_connected.contains(name) {
                    "[Absent] "
                } else {
                    ""
                },
                name
            );
            let lines = crate::settings_ui::wrap_text(
                ctx,
                &display,
                16.,
                self.visual_layout.stage_width - 250.,
                false,
            );
            for (i, line) in lines.iter().take(2).enumerate() {
                let line = if i == 1 && lines.len() > 2 {
                    format!("{line}…")
                } else {
                    line.clone()
                };
                label(
                    ctx,
                    &line,
                    42.,
                    y + 22. + (i as f64 - (lines.len().min(2) - 1) as f64 / 2.) * 17.,
                    crate::single_line_size(
                        ctx,
                        &line,
                        16.,
                        self.visual_layout.stage_width - 250.,
                        false,
                    ),
                    if enabled && !self.midi_output_state.output_connected.contains(name) {
                        self.visual_layout.theme.get("textAgainstBackground")
                    } else {
                        WHITE
                    },
                    false,
                    false,
                );
            }
            self.button(
                ctx,
                self.visual_layout.stage_width - 190.,
                y + 3.,
                155.,
                38.,
                if enabled {
                    self.visual_layout.theme.text("Désactiver")
                } else {
                    self.visual_layout.theme.text("Activer")
                },
                enabled,
            );
        }
        if self.midi_output_state.output_names.is_empty() {
            label(
                ctx,
                "Aucune sortie ALSA Sequencer disponible.",
                37.,
                top + 22.,
                19.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
        self.button(
            ctx,
            25.,
            self.visual_layout.stage_height - 94.,
            200.,
            44.,
            "Tout désactiver",
            false,
        );
        self.button(
            ctx,
            246.,
            self.visual_layout.stage_height - 94.,
            160.,
            44.,
            "Précédents",
            false,
        );
        self.button(
            ctx,
            420.,
            self.visual_layout.stage_height - 94.,
            160.,
            44.,
            "Suivants",
            false,
        );
        self.button(
            ctx,
            595.,
            self.visual_layout.stage_height - 94.,
            155.,
            44.,
            self.visual_layout.theme.text("Tester MIDI"),
            false,
        );
        label(
            ctx,
            &format!(
                "Page {} / {}",
                self.midi_output_state.output_page + 1,
                self.midi_output_state
                    .output_names
                    .len()
                    .max(1)
                    .div_ceil(count)
            ),
            788.,
            self.visual_layout.stage_height - 70.,
            16.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        let status = if self.message.is_empty() {
            format!(
                "{} sortie(s) connectée(s)",
                self.midi_output_state.output_connected.len()
            )
        } else {
            self.message.clone()
        };
        label(
            ctx,
            &status,
            25.,
            self.visual_layout.stage_height - 29.,
            crate::single_line_size(
                ctx,
                &status,
                15.,
                self.visual_layout.stage_width - 50.,
                false,
            ),
            self.visual_layout.theme.get("textAgainstBackgroundFaded"),
            false,
            false,
        );
    }
    pub(crate) fn draw_key_lights(&self, ctx: &Context) {
        self.header(ctx, "Clavier lumineux");
        self.draw_settings_toggle(ctx);
        if !self.settings_nav.settings_detail.0 {
            let text = self
                .visual_layout
                .theme
                .text("Les réglages du clavier lumineux sont disponibles en mode avancé.");
            label(
                ctx,
                text,
                self.visual_layout.stage_width / 2.,
                110.,
                crate::single_line_size(
                    ctx,
                    text,
                    20.,
                    self.visual_layout.stage_width - 60.,
                    false,
                ),
                self.visual_layout.theme.get("textAgainstBackground"),
                true,
                false,
            );
            self.button(ctx, 32., 256., 184., 48., "Désactiver", false);
            return;
        }
        label(
            ctx,
            "Éclaire les notes attendues pendant l'exercice Mélodie.",
            30.,
            94.,
            19.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        label(
            ctx,
            "Nécessite une sortie MIDI choisie et un clavier compatible.",
            30.,
            133.,
            17.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        self.styled_window(
            ctx,
            "settingsWindow",
            30.,
            174.,
            self.visual_layout.stage_width - 60.,
            52.,
            self.visual_layout.theme.get("buttonFace"),
        );
        label(
            ctx,
            &format!(
                "Éclairage : {}",
                if !self
                    .midi_output_state
                    .output_settings
                    .selected
                    .as_ref()
                    .is_some_and(|n| self.midi_output_state.output_connected.contains(n))
                {
                    "Sortie absente".into()
                } else if let Some(mode) = self.midi_output_state.output_settings.light_protocol {
                    match mode {
                        -5 => "SysEx A",
                        -4 => "SysEx B",
                        -3 => "Pression polyphonique (-3)",
                        -2 => "Notes auxiliaires (-2)",
                        _ => "Inconnu",
                    }
                    .into()
                } else {
                    self.midi_output_state
                        .output_settings
                        .lights_channel
                        .map_or("Désactivé".into(), |ch| (ch + 1).to_string())
                }
            ),
            56.,
            208.,
            21.,
            WHITE,
            false,
            false,
        );
        self.button(ctx, 32., 256., 184., 48., "Désactiver", false);
        for (x, mode, label) in [(235., -5, "Format SysEx A"), (445., -4, "Format SysEx B")] {
            self.button(
                ctx,
                x,
                256.,
                194.,
                48.,
                label,
                self.midi_output_state.output_settings.light_protocol == Some(mode),
            );
        }
        for ch in 0..16u8 {
            let x = 45. + (ch % 8) as f64 * 116.;
            let y = 345. + (ch / 8) as f64 * 66.;
            self.styled_window(
                ctx,
                "sunkenButton",
                x,
                y,
                106.,
                56.,
                self.visual_layout.theme.get(
                    if self.midi_output_state.output_settings.lights_channel == Some(ch) {
                        "buttonAccept"
                    } else {
                        "buttonFace"
                    },
                ),
            );
            label(
                ctx,
                &format!("{}", ch + 1),
                x + 53.,
                y + 30.,
                19.,
                WHITE,
                true,
                false,
            );
        }
        label(
            ctx,
            "Réserver un canal inutilisé par les instruments joués.",
            35.,
            533.,
            17.,
            self.visual_layout.theme.get("warnAgainstBackground"),
            false,
            false,
        );
        label(
            ctx,
            "Les claviers non compatibles peuvent jouer des notes au lieu d'allumer des LED.",
            35.,
            562.,
            15.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            false,
        );
        for (x, mode, title) in [
            (32., -3, "Pression poly. (-3)"),
            (250., -2, "Notes auxiliaires (-2)"),
        ] {
            self.button(
                ctx,
                x,
                600.,
                204.,
                44.,
                title,
                self.midi_output_state.output_settings.light_protocol == Some(mode),
            );
        }
        label(
            ctx,
            "Formats -3/-2 : sortie dédiée, sans notes musicales ni test sonore.",
            35.,
            668.,
            15.,
            self.visual_layout.theme.get("warnAgainstBackground"),
            false,
            false,
        );
        if !self.message.is_empty() {
            label(
                ctx,
                &self.message.chars().take(108).collect::<String>(),
                30.,
                self.visual_layout.stage_height - 38.,
                14.,
                self.visual_layout.theme.get("warnAgainstBackground"),
                false,
                false,
            );
        }
    }
    pub(crate) fn enter_output_settings(&mut self) {
        self.midi_output_state.output_names = midi_output::available()
            .into_iter()
            .chain(self.midi_output_state.output_settings.active_names())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        self.midi_output_state.output_page = 0;
        self.screen = Screen::MidiOutputs;
        self.message.clear();
    }
    pub(crate) fn midi_outputs_click(&mut self, x: f64, y: f64) {
        if x < 125. && y < 44. {
            self.screen = Screen::Settings;
            return;
        }
        if self.settings_toggle_rect().hit(x, y) {
            self.toggle_settings_detail();
            return;
        }
        if self.output_local_rect().hit(x, y) {
            let mut config = self.midi_output_state.output_settings.clone();
            if config.local_audio
                && !config.has_connected_musical_output(&self.midi_output_state.output_connected)
            {
                self.message = self
                    .visual_layout
                    .theme
                    .text("Activez d'abord une sortie MIDI musicale connectée.")
                    .into();
                return;
            }
            config.local_audio = !config.local_audio;
            self.request_output_change(config);
            return;
        }
        if self.settings_nav.settings_detail.0
            && (64. ..108.).contains(&y)
            && (215. ..453.).contains(&x)
        {
            let mut config = self.midi_output_state.output_settings.clone();
            if x < 259. {
                config.velocity_percent = config.velocity_percent.saturating_sub(10).max(1);
            } else if (264. ..404.).contains(&x) {
                config.velocity_percent = 100;
            } else if x >= 409. {
                config.velocity_percent = (config.velocity_percent + 10).min(200);
            } else {
                return;
            }
            if config != self.midi_output_state.output_settings {
                self.request_output_change(config);
            }
            return;
        }
        if self.settings_nav.settings_detail.0
            && (64. ..108.).contains(&y)
            && (466. ..729.).contains(&x)
        {
            let mut config = self.midi_output_state.output_settings.clone();
            if x < 551. {
                config.user_notes = !config.user_notes;
            } else if (555. ..640.).contains(&x) {
                config.background_notes = !config.background_notes;
            } else if x >= 644. {
                config.percussion = !config.percussion;
            } else {
                return;
            }
            self.request_output_change(config);
            return;
        }
        if self.settings_nav.settings_detail.0
            && (64. ..108.).contains(&y)
            && x >= self.visual_layout.stage_width - 285.
            && x < self.visual_layout.stage_width - 27.
        {
            let mut config = self.midi_output_state.output_settings.clone();
            config.metronome = !config.metronome;
            self.request_output_change(config);
            return;
        }
        if (64. ..108.).contains(&y) && (25. ..205.).contains(&x) {
            self.midi_output_state.output_names = midi_output::available()
                .into_iter()
                .chain(self.midi_output_state.output_settings.active_names())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            self.midi_output_state.output_page = 0;
            self.message = format!(
                "{} sortie(s) trouvée(s)",
                self.midi_output_state.output_names.len()
            );
            return;
        }
        if self.settings_nav.settings_detail.0
            && (120. ..158.).contains(&y)
            && (350. ..590.).contains(&x)
        {
            if self.midi_output_state.output_settings.selected.is_none() {
                self.message = "Choisissez une sortie MIDI".into();
                return;
            }
            let mut config = self.midi_output_state.output_settings.clone();
            config.tuning_hz = if x < 390. {
                Some(
                    config
                        .tuning_hz
                        .unwrap_or(440)
                        .clamp(400, 480)
                        .saturating_sub(1)
                        .max(400),
                )
            } else if x >= 550. {
                Some((config.tuning_hz.unwrap_or(440).clamp(400, 480) + 1).min(480))
            } else if config.tuning_hz == Some(440) {
                None
            } else {
                Some(440)
            };
            if config != self.midi_output_state.output_settings {
                self.request_output_change(config);
            }
            return;
        }
        if self.settings_nav.settings_detail.0
            && (120. ..158.).contains(&y)
            && x >= self.visual_layout.stage_width - 300.
            && x < self.visual_layout.stage_width - 27.
        {
            let mut config = self.midi_output_state.output_settings.clone();
            config.forced_channel = match config.forced_channel {
                None => Some(0),
                Some(15) => None,
                Some(c) => Some(c + 1),
            };
            if config.forced_channel.is_some() && config.forced_channel == config.lights_channel {
                config.forced_channel = match config.forced_channel {
                    Some(15) => None,
                    Some(c) => Some(c + 1),
                    None => None,
                };
            }
            self.request_output_change(config);
            return;
        }
        let count = self.output_page_size();
        let top = self.output_list_top();
        let bottom = self.visual_layout.stage_height - 94.;
        if (bottom..bottom + 44.).contains(&y) {
            if x < 225. {
                let mut config = self.midi_output_state.output_settings.clone();
                match config.disable_all() {
                    Ok(()) => self.request_output_change(config),
                    Err(e) => self.message = e.to_string(),
                }
            } else if (246. ..406.).contains(&x) {
                self.midi_output_state.output_page =
                    self.midi_output_state.output_page.saturating_sub(1);
            } else if (420. ..580.).contains(&x) {
                self.midi_output_state.output_page = (self.midi_output_state.output_page + 1)
                    .min(self.midi_output_state.output_names.len().saturating_sub(1) / count);
            } else if (595. ..750.).contains(&x) {
                if self
                    .midi_output_state
                    .output_settings
                    .selected
                    .as_ref()
                    .is_some_and(|n| self.midi_output_state.output_connected.contains(n))
                    && self.midi_output_state.output_result.is_none()
                    && self.midi_output_state.output_test_result.is_none()
                {
                    if let Some(audio) = &self.audio_state.synth {
                        self.midi_output_state.output_test_result = Some(audio.test_midi());
                        self.message = "Envoi de la note de test en cours...".into();
                    }
                } else {
                    self.message = "Aucune sortie MIDI confirmée ou opération déjà en cours".into();
                }
            }
            return;
        }
        if x >= 27.
            && x < self.visual_layout.stage_width - 28.
            && y >= top
            && y < top + count as f64 * 48.
            && (y - top) % 48. < 44.
        {
            let index =
                self.midi_output_state.output_page * count + ((y - top) / 48.).floor() as usize;
            if let Some(name) = self.midi_output_state.output_names.get(index).cloned() {
                let mut config = self.midi_output_state.output_settings.clone();
                let result =
                    if x >= self.visual_layout.stage_width - 190. && config.is_enabled(&name) {
                        config.disable_device(&name)
                    } else {
                        config.enable_focus(name)
                    };
                match result {
                    Ok(()) => self.request_output_change(config),
                    Err(e) => self.message = e.to_string(),
                }
            }
        }
    }
    pub(crate) fn key_lights_click(&mut self, x: f64, y: f64) {
        if x < 125. && y < 44. {
            self.screen = Screen::Settings;
            return;
        }
        if self.settings_toggle_rect().hit(x, y) {
            self.toggle_settings_detail();
            return;
        }
        if !self.settings_nav.settings_detail.0
            && !((256. ..304.).contains(&y) && (32. ..216.).contains(&x))
        {
            return;
        }
        if (600. ..644.).contains(&y) && ((32. ..236.).contains(&x) || (250. ..454.).contains(&x)) {
            if !self
                .midi_output_state
                .output_settings
                .selected
                .as_ref()
                .is_some_and(|n| self.midi_output_state.output_connected.contains(n))
            {
                self.message = "Choisissez une sortie MIDI dédiée compatible".into();
                return;
            }
            let mut config = self.midi_output_state.output_settings.clone();
            config.lights_channel = None;
            config.light_protocol = Some(if x < 236. { -3 } else { -2 });
            config.forced_channel = None;
            config.tuning_hz = None;
            config.user_notes = false;
            config.background_notes = false;
            config.percussion = false;
            config.metronome = false;
            self.request_output_change(config);
            return;
        }
        if (256. ..304.).contains(&y) && ((235. ..429.).contains(&x) || (445. ..639.).contains(&x))
        {
            if !self
                .midi_output_state
                .output_settings
                .selected
                .as_ref()
                .is_some_and(|n| self.midi_output_state.output_connected.contains(n))
            {
                self.message = "Choisissez d'abord une sortie MIDI connectée".into();
                return;
            }
            let mut config = self.midi_output_state.output_settings.clone();
            config.lights_channel = None;
            config.light_protocol = Some(if x < 429. { -5 } else { -4 });
            self.request_output_change(config);
            return;
        }
        let selected = if (256. ..304.).contains(&y) && x < 216. {
            Some(None)
        } else if (345. ..467.).contains(&y) {
            let col = ((x - 45.) / 116.).floor() as i32;
            let row = ((y - 345.) / 66.).floor() as i32;
            if !(0..8).contains(&col) || !(0..2).contains(&row) {
                None
            } else {
                let bx = 45. + f64::from(col) * 116.;
                let by = 345. + f64::from(row) * 66.;
                crate::hit(x, y, bx, by, 106., 56.).then_some(Some((row * 8 + col) as u8))
            }
        } else {
            None
        };
        if let Some(channel) = selected {
            if channel.is_some()
                && !self
                    .midi_output_state
                    .output_settings
                    .selected
                    .as_ref()
                    .is_some_and(|n| self.midi_output_state.output_connected.contains(n))
            {
                self.message = "Choisissez d'abord une sortie MIDI matérielle".into();
                return;
            }
            if let Some(ch) = channel {
                if self.midi_output_state.output_settings.forced_channel == Some(ch) {
                    self.message = "Canal réservé au routage forcé".into();
                    return;
                }
                if self
                    .song
                    .as_ref()
                    .is_some_and(|song| song.notes.iter().any(|note| note.channel == ch))
                {
                    self.message = format!("Canal {} occupé par la partition", ch + 1);
                    return;
                }
            }
            let mut config = self.midi_output_state.output_settings.clone();
            config.lights_channel = channel;
            config.light_protocol = None;
            self.request_output_change(config);
        }
    }
    pub(crate) fn request_output_change(&mut self, mut new_settings: midi_output::Settings) {
        if self.midi_output_state.output_result.is_some() {
            self.message = "Configuration MIDI déjà en cours".into();
            return;
        }
        // Do not leave an entirely unrouted configuration when the last
        // musical output is disabled (lighting-only ports are not audio).
        if !new_settings.has_musical_output() {
            new_settings.local_audio = true;
        }
        if let Some(audio) = &self.audio_state.synth {
            self.midi_output_state.output_result = Some(audio.set_output(new_settings.clone()));
            self.midi_output_state.output_pending = Some(new_settings);
            self.midi_output_state.output_save_requested = true;
            self.midi_output_state.output_test_result = None;
            self.message = "Configuration MIDI en cours...".into();
        } else {
            self.message = "Service audio indisponible".into();
        }
    }
    pub(crate) fn poll_output_change(&mut self) -> bool {
        let Some(rx) = self.midi_output_state.output_result.as_ref() else {
            return false;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.midi_output_state.output_active = false;
                self.midi_output_state.output_connected.clear();
                Err("Service de configuration MIDI interrompu".into())
            }
        };
        self.midi_output_state.output_result = None;
        let save = std::mem::take(&mut self.midi_output_state.output_save_requested);
        if let Some(next) = self.midi_output_state.output_pending.take() {
            let startup_ok = !save && result.as_ref().is_ok_and(|outcome| !outcome.faulted);
            let unavailable = result.as_ref().is_ok_and(|outcome| outcome.faulted);
            let applied = result
                .as_ref()
                .is_ok_and(|outcome| outcome.save_allowed && !outcome.faulted);
            self.midi_output_state.output_status = match result {
                Ok(outcome) => {
                    self.midi_output_state.output_active = outcome.active;
                    self.midi_output_state.output_connected = outcome.connected;
                    self.midi_output_state.output_settings = next;
                    if save && outcome.save_allowed {
                        match self.midi_output_state.output_settings.save_selection(
                            &midi_output::Settings::default_path(),
                            &self.midi_output_state.output_saved,
                        ) {
                            Ok(()) => {
                                self.midi_output_state.output_saved =
                                    self.midi_output_state.output_settings.clone();
                                outcome.message
                            }
                            Err(error) => format!(
                                "Configuration MIDI appliquée mais non sauvegardée : {error}"
                            ),
                        }
                    } else {
                        outcome.message
                    }
                }
                Err(error) => format!("Sortie non modifiée : {error}"),
            };
            if save
                && applied
                && self.midi_output_state.output_settings == self.midi_output_state.output_saved
            {
                self.message.clear();
                self.midi_notice(
                    "Configuration MIDI",
                    self.midi_output_state.output_status.clone(),
                    true,
                );
            } else if !save && unavailable {
                self.midi_notice(
                    "Connexion MIDI interrompue",
                    self.midi_output_state.output_status.clone(),
                    false,
                );
            } else if save || !startup_ok {
                if !save && !self.message.is_empty() {
                    self.message.push(' ');
                    self.message.push_str(&self.midi_output_state.output_status);
                } else {
                    self.message = self.midi_output_state.output_status.clone();
                }
            }
        }
        self.midi_output_state.last_lights_occupied = None;
        true
    }
    pub(crate) fn poll_output_test(&mut self) -> bool {
        let Some(rx) = self.midi_output_state.output_test_result.as_ref() else {
            return false;
        };
        self.message = match rx.try_recv() {
            Ok(Ok(())) => "Note MIDI de test transmise à ALSA".into(),
            Ok(Err(error)) => error,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => "Test MIDI interrompu".into(),
        };
        self.midi_output_state.output_test_result = None;
        true
    }
    pub(crate) fn update_key_lights(&mut self) {
        let expected = if self.screen == Screen::Play
            && self.midi_output_state.output_settings.has_lighting()
            && self.midi_output_state.output_active
            && !self.free_session.free_play
        {
            self.practice_session
                .lesson
                .as_ref()
                .filter(|_| !self.practice_session.recital_active)
                .map_or_else(crate::native_midi_routing::LightingFrame::new, |lesson| {
                    hardware_octave_lighting(
                        lesson.expected_lighting(),
                        lesson.expected_attacks().map(|n| (n.pitch, n.channel)),
                        self.hardware_octave,
                    )
                })
        } else {
            crate::native_midi_routing::LightingFrame::new()
        };
        let same = self.song.as_ref().map_or_else(
            || {
                self.midi_output_state
                    .lights_song
                    .ptr_eq(&std::sync::Weak::new())
            },
            |song| {
                self.midi_output_state
                    .lights_song
                    .ptr_eq(&std::sync::Arc::downgrade(song))
            },
        );
        if !same {
            self.midi_output_state.lights_song = self
                .song
                .as_ref()
                .map(std::sync::Arc::downgrade)
                .unwrap_or_default();
            self.midi_output_state.lights_mask = self.song.as_ref().map_or(0u16, |song| {
                use crate::midi::Command;
                let mut mask = 0u16;
                for n in &song.notes {
                    if n.channel < 16 {
                        mask |= 1u16 << n.channel;
                    }
                }
                for c in &song.commands {
                    let ch = match c.command {
                        Command::Program { channel, .. }
                        | Command::Controller { channel, .. }
                        | Command::PitchBend { channel, .. }
                        | Command::KeyPressure { channel, .. }
                        | Command::ChannelPressure { channel, .. } => Some(channel),
                        Command::SystemExclusive { .. } => None,
                    };
                    if let Some(ch) = ch.filter(|c| *c < 16) {
                        mask |= 1u16 << ch;
                    }
                }
                mask
            });
        }
        let occupied = self.midi_output_state.lights_mask;
        if !same
            || expected != self.midi_output_state.last_lights
            || Some(occupied) != self.midi_output_state.last_lights_occupied
        {
            self.midi_output_state.last_lights = expected.clone();
            self.midi_output_state.last_lights_occupied = Some(occupied);
            if let Some(audio) = &self.audio_state.synth {
                audio.set_lights(expected, occupied);
            }
        }
    }
}

/// Inverse of the hardware MIDI input transposition for keyboard lights.
/// Input maps a physical key `k` to `k + 12 × octave` (percussion lanes
/// untouched, `midi_input::transpose_message`), so the expected score pitch
/// `p` is lit on the physical key `p − 12 × octave`. Percussion attacks keep
/// their key. Shifted keys are re-filtered against the 88-key range 21..=108:
/// a key outside it does not exist on the keyboard and the note cannot be
/// reached with the current octave. Octave 0 returns the frame unchanged.
pub(crate) fn hardware_octave_lighting(
    frame: crate::native_midi_routing::LightingFrame,
    attacks: impl IntoIterator<Item = (i16, u8)>,
    octave: i8,
) -> crate::native_midi_routing::LightingFrame {
    if octave == 0 {
        return frame;
    }
    let mut percussion = BTreeSet::new();
    let mut melodic = BTreeSet::new();
    for (pitch, channel) in attacks {
        let Ok(pitch) = u8::try_from(pitch) else {
            continue;
        };
        if channel == 9 || crate::synth::EXTERNAL_PERCUSSION_LANES.contains(&channel) {
            percussion.insert(pitch);
        } else {
            melodic.insert(pitch);
        }
    }
    let delta = -12 * i16::from(octave);
    let mut lights = crate::native_midi_routing::LightingFrame::new();
    for (&pitch, &pair) in &frame {
        if percussion.contains(&pitch) && !melodic.contains(&pitch) {
            continue;
        }
        if let Some(key) = u8::try_from(i16::from(pitch) + delta)
            .ok()
            .filter(|key| (21..=108).contains(key))
        {
            lights.insert(key, pair);
        }
    }
    // A shifted melodic key wins over an unshifted percussion key.
    for (&pitch, &pair) in &frame {
        if percussion.contains(&pitch) {
            lights.entry(pitch).or_insert(pair);
        }
    }
    lights
}

#[cfg(test)]
mod tests {
    use super::hardware_octave_lighting;
    use crate::native_midi_routing::LightingFrame;

    fn frame(pitches: &[(u8, (i32, i32))]) -> LightingFrame {
        pitches.iter().copied().collect()
    }

    #[test]
    fn octave_zero_is_identity() {
        let f = frame(&[(10, (0, -1)), (60, (1, -1)), (120, (3, -1))]);
        assert_eq!(
            hardware_octave_lighting(f.clone(), [(10, 0), (60, 0), (120, 0)], 0),
            f
        );
    }

    #[test]
    fn lights_are_inverse_of_input_transposition() {
        let f = frame(&[(60, (0, -1)), (64, (1, -1))]);
        let attacks = [(60, 0), (64, 1)];
        // Octave +1: physical 48 is heard as 60, so 48 must light.
        assert_eq!(
            hardware_octave_lighting(f.clone(), attacks, 1),
            frame(&[(48, (0, -1)), (52, (1, -1))])
        );
        assert_eq!(
            hardware_octave_lighting(f.clone(), attacks, -1),
            frame(&[(72, (0, -1)), (76, (1, -1))])
        );
        assert_eq!(
            hardware_octave_lighting(f, attacks, 3),
            frame(&[(24, (0, -1)), (28, (1, -1))])
        );
        // Every shifted key maps back to the score pitch through the input path.
        for octave in -5i8..=5 {
            for pitch in 0u8..128 {
                let lit = hardware_octave_lighting(
                    frame(&[(pitch, (0, -1))]),
                    [(pitch.into(), 0)],
                    octave,
                );
                for &key in lit.keys() {
                    let heard = crate::midi_input::transpose_message(
                        crate::midi_input::MidiMessage::NoteOn {
                            channel: 0,
                            pitch: key,
                            velocity: 64,
                        },
                        octave,
                    );
                    assert!(
                        matches!(heard, Some(crate::midi_input::MidiMessage::NoteOn { pitch: p, .. }) if p == pitch),
                        "octave {octave} pitch {pitch} key {key}"
                    );
                }
            }
        }
    }

    #[test]
    fn shifted_keys_are_refiltered_to_88_keys() {
        let f = frame(&[(21, (0, -1)), (32, (0, -1)), (33, (0, -1)), (108, (1, -1))]);
        let attacks = [(21, 0), (32, 0), (33, 0), (108, 0)];
        assert_eq!(
            hardware_octave_lighting(f.clone(), attacks, 1),
            frame(&[(21, (0, -1)), (96, (1, -1))])
        );
        assert_eq!(
            hardware_octave_lighting(f, attacks, -1),
            frame(&[(33, (0, -1)), (44, (0, -1)), (45, (0, -1))])
        );
        // A pitch outside 21..=108 in the score may become a valid key.
        assert_eq!(
            hardware_octave_lighting(frame(&[(110, (0, -1))]), [(110, 0)], 1),
            frame(&[(98, (0, -1))])
        );
        assert!(hardware_octave_lighting(frame(&[(60, (0, -1))]), [(60, 0)], 5).is_empty());
        assert!(hardware_octave_lighting(frame(&[(60, (0, -1))]), [(60, 0)], -5).is_empty());
    }

    #[test]
    fn percussion_keeps_its_key() {
        let f = frame(&[(36, (3, -1)), (60, (0, -1))]);
        for lane in [9u8, 32, 47] {
            assert_eq!(
                hardware_octave_lighting(f.clone(), [(36, lane), (60, 0)], 1),
                frame(&[(36, (3, -1)), (48, (0, -1))]),
                "lane {lane}"
            );
        }
        // Same pitch on a melodic and a percussion lane lights both keys.
        assert_eq!(
            hardware_octave_lighting(frame(&[(60, (0, -1))]), [(60, 9), (60, 0)], -1),
            frame(&[(60, (0, -1)), (72, (0, -1))])
        );
        // A shifted melodic key wins a collision with a percussion key.
        assert_eq!(
            hardware_octave_lighting(
                frame(&[(48, (3, -1)), (60, (0, -1))]),
                [(48, 9), (60, 0)],
                1
            ),
            frame(&[(48, (0, -1))])
        );
    }

    #[test]
    fn octave_change_refreshes_state_lights() {
        let note = |start: f64, pitch: u8| crate::midi::Note {
            source_order: None,
            pitch,
            velocity: 100,
            track: 1,
            channel: 0,
            start,
            end: start + 0.4,
        };
        let song = crate::midi::Song {
            name: "led octave".into(),
            metadata: Vec::new(),
            notes: vec![note(1., 60), note(1., 64), note(2., 67)],
            commands: vec![],
            duration: 4.,
            ppq: 480,
            tracks: 2,
        };
        let mut state = crate::State::new();
        state.audio_state.synth = None;
        state.screen = crate::Screen::Play;
        state
            .midi_output_state
            .output_settings
            .select_device(Some("OSYN LED octave / Sink".into()))
            .unwrap();
        state.midi_output_state.output_settings.lights_channel = Some(15);
        assert!(state.midi_output_state.output_settings.has_lighting());
        state.midi_output_state.output_active = true;
        state.free_session.free_play = false;
        state.practice_session.lesson = crate::learning::Lesson::from_song(&song);
        let keys = |state: &crate::State| {
            state
                .midi_output_state
                .last_lights
                .keys()
                .copied()
                .collect::<Vec<_>>()
        };
        state.update_key_lights();
        assert_eq!(keys(&state), vec![60, 64]);
        assert_eq!(state.midi_output_state.last_lights_occupied, Some(0));
        state.shift_hardware_octave(1);
        assert_eq!(state.hardware_octave, 1);
        assert_eq!(state.midi_output_state.last_lights_occupied, None);
        state.update_key_lights();
        assert_eq!(keys(&state), vec![48, 52]);
        assert_eq!(state.midi_output_state.last_lights_occupied, Some(0));
        state.shift_hardware_octave(-1);
        state.shift_hardware_octave(-1);
        assert_eq!(state.hardware_octave, -1);
        state.update_key_lights();
        assert_eq!(keys(&state), vec![72, 76]);
        // A held MIDI note refuses the change and keeps the current lights.
        state.midi_pressed.insert((0, 72));
        state.shift_hardware_octave(1);
        assert_eq!(state.hardware_octave, -1);
        assert_eq!(state.midi_output_state.last_lights_occupied, Some(0));
    }
}

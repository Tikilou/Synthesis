// SPDX-License-Identifier: AGPL-3.0-only
//! Settings rows, actions and screen presentation.

use super::Action;
use super::Color;
use super::Screen;
use super::SettingsRowZone;
use super::State;
use super::Theme;
use super::label;
use super::notify_shared_preferences;
use super::rect;
use super::rounded;
use super::single_line_size;
use crate::audio;
use crate::cursor;
use crate::global_instrument;
use crate::i18n;
use crate::latency;
use crate::layout;
use crate::midi_keyboard;
use crate::midi_prefs;
use crate::play_title_bar;
use crate::settings_ui;
use crate::shortcuts;
use crate::theme_choice;
use gtk4 as gtk;
use gtk4::cairo::Context;
use gtk4::prelude::*;

impl State {
    pub(crate) const SETTINGS_TABS: [&'static str; 7] = [
        "Général",
        "Clavier MIDI",
        "Audio",
        "Apprentissage",
        "À propos",
        "Avancé",
        "Jeu",
    ];
    pub(crate) fn theme_for(name: &str) -> Theme {
        Theme::named(name)
    }
    pub(crate) fn settings_rows(&self) -> Vec<(&'static str, String)> {
        match self.settings_nav.settings_tab {
            0 => self.general_settings_rows(),
            1 => self.midi_input_settings_rows(),
            2 => self.audio_settings_rows(),
            3 => self.practice_settings_rows(),
            5 => self.title_settings_rows(),
            6 => vec![(
                "Masquer le curseur",
                format!(
                    "{}    [Cliquer pour basculer]",
                    if self.cursor_preferences.auto_hide {
                        "Activé après 3 s sans mouvement"
                    } else {
                        "Désactivé"
                    }
                ),
            )],
            _ => vec![
                ("Application", "Synthesis - Rust + GTK4".into()),
                ("Version", env!("CARGO_PKG_VERSION").into()),
                (
                    "Bibliothèque intégrée",
                    format!("{} morceaux", self.library_data.songs.len()),
                ),
                ("Statut", "Version expérimentale".into()),
            ],
        }
    }
    fn general_settings_rows(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "Langue",
                self.visual_layout.theme.catalog.locale.label().into(),
            ),
            (
                "Apparence",
                format!(
                    "{}   {}",
                    self.visual_layout
                        .theme
                        .text(theme_choice::label(&self.visual_layout.theme_name)),
                    self.visual_layout.theme.text("[Cliquer pour changer]")
                ),
            ),
            (
                "Résolution",
                format!(
                    "{} × {} px{}",
                    (f64::from(self.window_client_size.0) * self.render_cache.display_scale).round()
                        as i32,
                    (f64::from(self.window_client_size.1) * self.render_cache.display_scale).round()
                        as i32,
                    if self.fullscreen {
                        " (plein écran)"
                    } else {
                        " (fenêtre)"
                    }
                ),
            ),
            (
                "Profil actif",
                format!(
                    "{}   {}",
                    self.profile(),
                    self.visual_layout.theme.text("[Cliquer pour changer]")
                ),
            ),
            ("Raccourcis", "[Configurer les commandes clavier]".into()),
        ]
    }

    fn midi_input_settings_rows(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "Entrée MIDI",
                format!(
                    "{}   [Cliquer pour activer/désactiver]",
                    self.midi_input_state.midi_input_mode.display()
                ),
            ),
            (
                "Périphériques",
                format!(
                    "{} disponible(s)   -   {} [Cliquer pour choisir]",
                    self.midi_input_state.midi_devices,
                    match &self.midi_input_state.midi_input_mode {
                        midi_prefs::Mode::Named(name)
                            if !self.midi_input_state.midi_device_names.contains(name) =>
                            format!("{name} (déconnecté)"),
                        other => other.display(),
                    }
                ),
            ),
            ("Notes jouées", "Routage vers FluidSynth".into()),
            ("Synchronisation", "Horodatage des messages ALSA".into()),
            (
                "Volume du périphérique",
                self.selected_midi_settings()
                    .map_or("Sélectionnez un clavier".into(), |s| {
                        format!("{} %", s.volume)
                    }),
            ),
            (
                "Note minimale",
                self.selected_midi_settings()
                    .map_or("Sélectionnez un clavier".into(), |s| {
                        format!("MIDI {}", s.low)
                    }),
            ),
            (
                "Note maximale",
                self.selected_midi_settings()
                    .map_or("Sélectionnez un clavier".into(), |s| {
                        format!("MIDI {}", s.high)
                    }),
            ),
            (
                "Réinitialiser le clavier",
                "[Restaurer volume 100 %, notes 0..127]".into(),
            ),
            (
                "Sorties MIDI et audio",
                format!(
                    "{} - {}",
                    self.midi_output_state
                        .output_settings
                        .selected
                        .as_deref()
                        .unwrap_or("Aucune sortie MIDI"),
                    self.visual_layout.theme.text("[Configurer]")
                ),
            ),
        ]
    }

    fn audio_settings_rows(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "Synthétiseur",
                "FluidSynth avec banque SoundFont SF2".into(),
            ),
            (
                "État audio",
                self.audio_state
                    .synth
                    .as_ref()
                    .map_or("Indisponible".into(), |s| s.status.clone()),
            ),
            (
                "Banque SoundFont",
                format!(
                    "{}{} [Cliquer pour choisir SF2/SF3]",
                    self.audio_state
                        .audio_preferences
                        .soundfont
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map_or("Système".into(), |name| name.to_string_lossy().to_string()),
                    if self.audio_state.audio_preferences.soundfont
                        != self.audio_state.soundfont_saved
                    {
                        " (diffère du réglage enregistré)"
                    } else {
                        ""
                    }
                ),
            ),
            (
                "Volume général",
                format!(
                    "{} %{}",
                    (self.audio_state.audio_preferences.gain * 100.).round() as i32,
                    self.audio_state
                        .audio_setting_acks
                        .suffix(audio::Setting::Gain(
                            self.audio_state.audio_preferences.gain
                        ))
                ),
            ),
            (
                "Tester la sortie",
                "[Cliquer pour jouer une note de piano]".into(),
            ),
            (
                "Sortie MIDI externe",
                format!(
                    "{}{} [Configurer]",
                    self.midi_output_state
                        .output_settings
                        .selected
                        .as_deref()
                        .unwrap_or("Désactivée"),
                    if self.midi_output_state.output_settings.selected.is_some()
                        && !self.midi_output_state.output_active
                    {
                        " (non active)"
                    } else if self.midi_output_state.output_settings
                        != self.midi_output_state.output_saved
                    {
                        " (non enregistrée)"
                    } else {
                        ""
                    }
                ),
            ),
            (
                "Clavier lumineux",
                format!(
                    "{} [Configurer]",
                    if !self.midi_output_state.output_active {
                        "Désactivé".into()
                    } else if let Some(mode) = self.midi_output_state.output_settings.light_protocol
                    {
                        format!("Format {mode}")
                    } else {
                        self.midi_output_state
                            .output_settings
                            .lights_channel
                            .map_or("Désactivé".into(), |n| format!("Canal : {}", n + 1))
                    }
                ),
            ),
            (
                "Messages SysEx",
                format!(
                    "{}{} [Cliquer pour basculer]",
                    if self.audio_state.audio_preferences.allow_sysex {
                        "Autorisés"
                    } else {
                        "Ignorés"
                    },
                    self.audio_state
                        .audio_setting_acks
                        .suffix(audio::Setting::SysEx(
                            self.audio_state.audio_preferences.allow_sysex
                        ))
                ),
            ),
            (
                "Sélection des banques",
                format!(
                    "{}{} [Cliquer pour basculer]",
                    if self.audio_state.audio_preferences.allow_bank_select {
                        "Autorisée"
                    } else {
                        "Filtrée"
                    },
                    self.audio_state
                        .audio_setting_acks
                        .suffix(audio::Setting::BankSelect(
                            self.audio_state.audio_preferences.allow_bank_select
                        ))
                ),
            ),
            (
                "Changements de programme",
                format!(
                    "{}{} [Cliquer pour basculer]",
                    if self.audio_state.audio_preferences.allow_program_change {
                        "Autorisés"
                    } else {
                        "Ignorés"
                    },
                    self.audio_state
                        .audio_setting_acks
                        .suffix(audio::Setting::ProgramChange(
                            self.audio_state.audio_preferences.allow_program_change
                        ))
                ),
            ),
            (
                "Réinitialiser les banques",
                format!(
                    "{} [Bank Select 0 sur les 16 canaux entre écrans]",
                    if self.audio_state.audio_preferences.reset_bank_select {
                        "Activé"
                    } else {
                        "Désactivé"
                    }
                ),
            ),
            (
                "Réinitialiser volume et expression",
                format!(
                    "{} [CC7=100 et CC11=127 sur les 16 canaux entre écrans]",
                    if self.audio_state.audio_preferences.reset_volume {
                        "Activé"
                    } else {
                        "Désactivé"
                    }
                ),
            ),
            (
                "Réinitialiser les voix MIDI",
                format!(
                    "{} [All Sound Off, Hold Pedal Off, All Notes Off entre écrans]",
                    if self.audio_state.audio_preferences.reset_all_sound_off {
                        "Activé"
                    } else {
                        "Désactivé"
                    }
                ),
            ),
            (
                "Reset General MIDI 2",
                format!(
                    "{} [SysEx GM2 System On, au reset entre écrans]",
                    if self.audio_state.audio_preferences.reset_gm2 {
                        "Activé"
                    } else {
                        "Désactivé"
                    }
                ),
            ),
            (
                "Master Volume maximal",
                format!(
                    "{} [SysEx universel, au reset entre écrans]",
                    if self.audio_state.audio_preferences.reset_full_master_volume {
                        "Activé"
                    } else {
                        "Désactivé"
                    }
                ),
            ),
            (
                "Forcer un instrument global",
                if self.audio_state.global_instrument.enabled {
                    "Activé (pistes mélodiques)"
                } else {
                    "Désactivé (timbres d'origine)"
                }
                .into(),
            ),
            (
                "Instrument global",
                format!(
                    "{:03} - {}",
                    self.audio_state.global_instrument.program + 1,
                    self.visual_layout
                        .theme
                        .catalog
                        .locale
                        .program(usize::from(self.audio_state.global_instrument.program))
                ),
            ),
            (
                "Neutraliser les modulations MIDI",
                if self.audio_state.clean_expression_global.0 {
                    "Activé"
                } else {
                    "Désactivé"
                }
                .into(),
            ),
            // Advanced registry keys Metronome.Channel, .ProgramChange
            // and .LatencyOffsetUs (readme_desktop.html:315, 507, 777).
            (
                "Métronome : canal",
                format!(
                    "{}{}",
                    self.metronome.channel,
                    if self.metronome.percussion() {
                        " (percussion)"
                    } else {
                        ""
                    }
                ),
            ),
            (
                "Métronome : programme",
                self.metronome
                    .program
                    .map_or_else(|| "-1 (aucun)".to_owned(), |p| p.to_string()),
            ),
            (
                "Métronome : décalage",
                format!("{:+} µs", self.metronome.latency_us),
            ),
        ]
    }

    fn practice_settings_rows(&self) -> Vec<(&'static str, String)> {
        vec![
            ("Mode apprentissage", "W : attendre les notes".into()),
            ("Tenue des touches", "Ctrl+F5 : contrôle de durée".into()),
            ("Précision rythmique", "Ctrl+F7 : jouer au tempo".into()),
            (
                "Correction d'entrée",
                format!("{:+} ms", self.latency.get(self.profile())),
            ),
            (
                "Partition musicale",
                format!(
                    "{}    [Cliquer pour basculer]",
                    if self.show_staff {
                        "Visible"
                    } else {
                        "Masquée"
                    }
                ),
            ),
            (
                "Mélodie stricte",
                if self.strict_melody {
                    "Activé"
                } else {
                    "Désactivé"
                }
                .into(),
            ),
        ]
    }

    fn title_settings_rows(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "Bandeau titre du morceau",
                format!(
                    "{}    [Cliquer pour basculer]",
                    if self.play_title_preferences.show_title {
                        "Activé"
                    } else {
                        "Désactivé"
                    }
                ),
            ),
            (
                "Réduire les animations",
                match self.play_title_preferences.reduce_motion {
                    Some(true) => "Forcé activé [Cliquer pour continuer]".into(),
                    Some(false) => "Forcé désactivé [Cliquer pour continuer]".into(),
                    None => format!(
                        "Système ({}) [Cliquer : forcer]",
                        if Self::system_reduce_motion() {
                            "activé"
                        } else {
                            "désactivé"
                        }
                    ),
                },
            ),
        ]
    }

    pub(crate) fn toggle_play_title(&mut self) {
        let previous = self.play_title_preferences;
        self.play_title_preferences.show_title = !previous.show_title;
        if let Err(error) = self
            .play_title_preferences
            .save_changes(&play_title_bar::Preferences::default_path(), &previous)
        {
            self.play_title_preferences = previous;
            self.message = format!("Réglage du bandeau non enregistré : {error}");
            return;
        }
        self.message = format!(
            "Bandeau titre {}",
            if self.play_title_preferences.show_title {
                "activé"
            } else {
                "désactivé"
            }
        );
    }
    /// Cycle through the default palette and the two named themes.
    pub(crate) fn cycle_language(&mut self, reverse: bool) {
        let previous = self.visual_layout.theme.catalog.locale;
        let next = previous.next(reverse);
        if let Err(e) = next.save(previous) {
            self.message = format!("Langue non enregistrée : {e}");
            return;
        }
        self.visual_layout.theme.catalog = i18n::Catalog::load(next);
        self.inform("Langue", next.label().to_owned());
        notify_shared_preferences();
    }
    pub(crate) fn cycle_theme(&mut self) {
        let previous = self.visual_layout.theme_name.clone();
        let next = theme_choice::next(&self.visual_layout.theme_name).to_string();
        self.visual_layout.theme = Self::theme_for(&next);
        self.visual_layout.theme_name = next.clone();
        if let Err(error) =
            theme_choice::save_changes(&theme_choice::default_path(), &previous, &next)
        {
            self.visual_layout.theme_name = previous.clone();
            self.visual_layout.theme = Self::theme_for(&previous);
            self.message = format!("Thème non enregistré : {error}");
            return;
        }
        self.message = format!("Combinaison de couleurs : {}", theme_choice::label(&next));
    }
    pub(crate) fn toggle_auto_hide_cursor(&mut self) {
        let previous = self.cursor_preferences;
        self.cursor_preferences.auto_hide = !previous.auto_hide;
        if let Err(error) = self
            .cursor_preferences
            .save_changes(&cursor::Preferences::default_path(), &previous)
        {
            self.cursor_preferences = previous;
            self.message = format!("Réglage du curseur non enregistré : {error}");
            return;
        }
        self.message = format!(
            "Masquage du curseur {}",
            if self.cursor_preferences.auto_hide {
                "activé"
            } else {
                "désactivé"
            }
        );
    }
    pub(crate) fn system_reduce_motion() -> bool {
        gtk::Settings::default()
            .is_some_and(|settings| !settings.property::<bool>("gtk-enable-animations"))
    }
    pub(crate) fn toggle_reduce_motion(&mut self) {
        let previous = self.play_title_preferences;
        self.play_title_preferences
            .cycle_reduce_motion(Self::system_reduce_motion());
        if let Err(error) = self
            .play_title_preferences
            .save_changes(&play_title_bar::Preferences::default_path(), &previous)
        {
            self.play_title_preferences = previous;
            self.message = format!("Réglage des animations non enregistré : {error}");
            return;
        }
        self.message = match self.play_title_preferences.reduce_motion {
            Some(true) => "Animations réduites (forcé)".into(),
            Some(false) => "Animations complètes (forcé)".into(),
            None => "Animations selon le réglage système".into(),
        };
    }
    pub(crate) fn settings_item_rect(&self, index: usize) -> layout::Rect {
        let mut item = self.settings_item_rect_without_scroll(index);
        item.y -= self.settings_nav.settings_scroll_px;
        item
    }
    pub(crate) fn settings_scroll_max(&self) -> f64 {
        let ids = self.settings_visible_ids();
        let Some(&last) = ids.last() else {
            return 0.;
        };
        let row = self.settings_item_rect_without_scroll(last);
        let mut bottom = row.y + row.h;
        if self.settings_nav.settings_tab == 1 && self.settings_nav.settings_detail.0 {
            bottom += 44. + 75. + 22.;
        }
        let viewport = self.settings_viewport();
        (bottom - viewport.y - viewport.h + 8.).max(0.)
    }
    pub(crate) fn settings_item_rect_without_scroll(&self, index: usize) -> layout::Rect {
        let slot = self
            .settings_visible_ids()
            .iter()
            .position(|&id| id == index);
        let mut item = self.visual_layout.settings_layout.detail_row(0);
        item.y += self.visual_layout.settings_layout.header.h;
        item.y += slot.map_or(-10000., |slot| slot as f64 * self.settings_row_step());
        item.h = self
            .visual_layout
            .settings_layout
            .detail_button_size
            .1
            .max(50.);
        item
    }

    /// Return the current tab's row at (x, y), if any.
    pub(crate) fn settings_scrollbar(&self) -> Option<(layout::Rect, layout::Rect)> {
        let max = self.settings_scroll_max();
        if max <= 0. {
            return None;
        }
        let content = self.visual_layout.settings_layout.content;
        let track = layout::Rect {
            x: content.x + content.w - 14.,
            y: content.y + 58.,
            w: 10.,
            h: (content.h - 132.).max(1.),
        };
        let height = (track.h * track.h / (track.h + max)).clamp(20_f64.min(track.h), track.h);
        let thumb = layout::Rect {
            x: track.x,
            y: track.y
                + (track.h - height) * (self.settings_nav.settings_scroll_px / max).clamp(0., 1.),
            w: track.w,
            h: height,
        };
        Some((track, thumb))
    }
    pub(crate) fn scroll_settings_at(&mut self, y: f64) -> bool {
        let Some((track, thumb)) = self.settings_scrollbar() else {
            return false;
        };
        let travel = track.h - thumb.h;
        if travel > 0. {
            self.settings_nav.settings_scroll_px =
                ((y - track.y - thumb.h / 2.) / travel).clamp(0., 1.) * self.settings_scroll_max();
        }
        true
    }
    pub(crate) fn settings_row_at(&self, x: f64, y: f64) -> Option<usize> {
        let c = self.visual_layout.settings_layout.content;
        if y < c.y + 58. || y >= c.y + c.h - 74. {
            return None;
        }
        self.settings_visible_ids()
            .into_iter()
            .find(|&index| self.settings_item_rect(index).hit(x, y))
    }
    /// Separate minus and plus regions; pointer position selects the region and keyboard activation requests Plus.
    pub(crate) fn settings_row_has_steppers(&self, index: usize) -> bool {
        matches!(
            (self.settings_nav.settings_tab, index),
            (0, 0 | 2) | (1, 4..=6) | (2, 3 | 16) | (3, 3) | (2, 18..=20)
        )
    }
    pub(crate) fn settings_row_zone(&self, index: usize, x: f64) -> SettingsRowZone {
        if !self.settings_row_has_steppers(index) {
            return SettingsRowZone::Whole;
        }
        let [minus, plus] = self.settings_stepper_rects(index);
        if (minus.x..minus.x + minus.w).contains(&x) {
            SettingsRowZone::Minus
        } else if (plus.x..plus.x + plus.w).contains(&x) {
            SettingsRowZone::Plus
        } else {
            SettingsRowZone::Whole
        }
    }
    /// Shared settings action for pointer and keyboard navigation. Preserve explicit minus and plus
    /// regions instead of treating both as a single point.
    pub(crate) fn settings_row_action(
        &mut self,
        index: usize,
        zone: SettingsRowZone,
    ) -> Option<Action> {
        match (self.settings_nav.settings_tab, index) {
            (0, 0) => {
                self.cycle_language(zone == SettingsRowZone::Minus);
                None
            }
            (0, 1) => {
                self.cycle_theme();
                None
            }
            (0, 2) => {
                if self.fullscreen {
                    self.message =
                        "Quittez le plein écran pour modifier la taille de fenêtre.".into();
                    return None;
                }
                const SIZES: [(i32, i32); 8] = [
                    (800, 600),
                    (1024, 768),
                    (1280, 720),
                    (1366, 768),
                    (1600, 900),
                    (1920, 1080),
                    (2560, 1440),
                    (3840, 2160),
                ];
                let size = self.window_client_size;
                let next = if zone == SettingsRowZone::Minus {
                    SIZES
                        .iter()
                        .rev()
                        .find(|&&(w, _)| w < size.0)
                        .copied()
                        .unwrap_or(SIZES[0])
                } else {
                    SIZES
                        .iter()
                        .find(|&&(w, _)| w > size.0)
                        .copied()
                        .unwrap_or(SIZES[7])
                };
                Some(Action::ResizeWindow(next.0, next.1))
            }
            (0, 3) => {
                self.profile_data.profile_return = Screen::Settings;
                self.profile_data.profile_selected = self.profile_data.profile_idx;
                self.profile_data.profile_page = self.profile_data.profile_idx / 12;
                self.screen = Screen::Profiles;
                None
            }
            (0, 4) => {
                self.screen = Screen::Shortcuts;
                self.settings_nav.shortcut_capture = None;
                self.message.clear();
                None
            }
            (1, 0) => {
                let mode = if self.midi_input_state.midi_input_mode == midi_prefs::Mode::Disabled {
                    midi_prefs::Mode::All
                } else {
                    midi_prefs::Mode::Disabled
                };
                self.choose_midi_input(mode);
                None
            }
            (1, 1) => {
                let next = match &self.midi_input_state.midi_input_mode {
                    midi_prefs::Mode::Named(name) => self
                        .midi_input_state
                        .midi_device_names
                        .iter()
                        .position(|candidate| candidate == name)
                        .and_then(|i| self.midi_input_state.midi_device_names.get(i + 1))
                        .map_or(midi_prefs::Mode::All, |s| {
                            midi_prefs::Mode::Named(s.clone())
                        }),
                    _ => self
                        .midi_input_state
                        .midi_device_names
                        .first()
                        .map_or(midi_prefs::Mode::All, |s| {
                            midi_prefs::Mode::Named(s.clone())
                        }),
                };
                self.choose_midi_input(next);
                None
            }
            (1, index @ 4..=7) => {
                if index == 7 || zone != SettingsRowZone::Whole {
                    let delta = if index == 7 {
                        0
                    } else if zone == SettingsRowZone::Minus {
                        -1
                    } else {
                        1
                    };
                    self.adjust_midi_device(index, delta);
                }
                None
            }
            (1, 8) => {
                self.enter_output_settings();
                None
            }
            (2, 2) => {
                if self.audio_state.audio_loading {
                    self.message = "Un chargement SoundFont est déjà en cours".into();
                    None
                } else {
                    Some(Action::ChooseSoundfont)
                }
            }
            (2, 3) => {
                if zone != SettingsRowZone::Whole {
                    self.adjust_audio_gain(if zone == SettingsRowZone::Minus {
                        -0.05
                    } else {
                        0.05
                    });
                }
                None
            }
            (2, 4) => Some(Action::TestAudio),
            (2, 5) => {
                self.enter_output_settings();
                None
            }
            (2, 6) => {
                self.screen = Screen::KeyLights;
                self.message.clear();
                None
            }
            (2, 7) => {
                self.toggle_sysex();
                None
            }
            (2, 8) => {
                self.toggle_bank_select();
                None
            }
            (2, 9) => {
                self.toggle_program_change();
                None
            }
            (2, 10) => {
                self.toggle_reset_bank_select();
                None
            }
            (2, 11) => {
                self.toggle_reset_volume();
                None
            }
            (2, 12) => {
                self.toggle_reset_all_sound_off();
                None
            }
            (2, 13) => {
                self.toggle_reset_gm2();
                None
            }
            (2, 14) => {
                self.toggle_reset_full_master_volume();
                None
            }
            (2, 15) => {
                self.set_global_instrument(global_instrument::Settings {
                    enabled: !self.audio_state.global_instrument.enabled,
                    ..self.audio_state.global_instrument
                });
                None
            }
            (2, 16) => {
                if zone == SettingsRowZone::Whole {
                    self.part_editor.global_timbre_picker = true;
                    self.part_editor.timbre_selected = None;
                    self.part_editor.timbre_prepared = None;
                    self.part_editor.timbre_page =
                        usize::from(self.audio_state.global_instrument.program) / 8;
                    self.screen = Screen::TimbreSetup;
                } else {
                    let p = self.audio_state.global_instrument.program;
                    let program = if zone == SettingsRowZone::Minus {
                        p.saturating_sub(1)
                    } else {
                        (p + 1).min(127)
                    };
                    self.set_global_instrument(global_instrument::Settings {
                        program,
                        ..self.audio_state.global_instrument
                    });
                }
                None
            }
            (2, 17) => {
                self.toggle_clean_expression(true);
                None
            }
            (3, 3) => {
                if zone != SettingsRowZone::Whole {
                    let delta = if zone == SettingsRowZone::Minus {
                        -latency::STEP_MS
                    } else {
                        latency::STEP_MS
                    };
                    self.adjust_latency(delta);
                }
                None
            }
            (3, 4) => {
                self.show_staff = !self.show_staff;
                self.message = format!(
                    "Portée : {}",
                    if self.show_staff {
                        "visible"
                    } else {
                        "masquée"
                    }
                );
                None
            }
            (3, 5) => {
                let next = crate::melody_concurrent::StrictPreference(!self.strict_melody);
                match next.save() {
                    Ok(()) => {
                        self.strict_melody = next.0;
                        notify_shared_preferences();
                    }
                    Err(err) => {
                        self.message = format!("Impossible d’enregistrer la préférence : {err}")
                    }
                }
                None
            }
            (5, 0) => {
                self.toggle_play_title();
                None
            }
            (5, 1) => {
                self.toggle_reduce_motion();
                None
            }
            (2, index @ 18..=20) => {
                if zone != SettingsRowZone::Whole {
                    self.step_metronome_advanced(index - 16, zone == SettingsRowZone::Plus);
                }
                None
            }
            (6, 0) => {
                self.toggle_auto_hide_cursor();
                None
            }
            _ => None,
        }
    }

    pub(crate) fn settings(&self, ctx: &Context) {
        let ui = &self.visual_layout.settings_layout;
        rect(
            ctx,
            0.,
            0.,
            self.visual_layout.stage_width,
            self.visual_layout.stage_height,
            self.visual_layout.theme.get("menuBackground"),
        );
        rect(
            ctx,
            ui.header.x,
            ui.header.y,
            ui.header.w,
            ui.header.h,
            self.visual_layout.theme.get("header"),
        );
        self.styled_window(
            ctx,
            "backButton",
            ui.back.x,
            ui.back.y,
            ui.back.w,
            ui.back.h,
            self.visual_layout.theme.get("buttonSunken"),
        );
        label(
            ctx,
            self.visual_layout.theme.tr("back", "Retour"),
            ui.back.x + ui.back.w / 2.,
            ui.back.y + ui.back.h / 2.,
            18.,
            self.visual_layout.theme.get("headerText"),
            true,
            false,
        );
        label(
            ctx,
            self.visual_layout.theme.tr("settings", "Paramètres"),
            self.visual_layout.stage_width / 2.,
            ui.header.h / 2.,
            24.,
            self.visual_layout.theme.get("headerText"),
            true,
            false,
        );
        self.draw_settings_toggle(ctx);
        rect(
            ctx,
            ui.sidebar.x,
            ui.sidebar.y,
            ui.sidebar.w,
            ui.sidebar.h,
            self.visual_layout.theme.get("menuBackground"),
        );
        rect(
            ctx,
            ui.separator.x,
            ui.separator.y,
            ui.separator.w,
            ui.separator.h,
            self.visual_layout.theme.get("separatorLine"),
        );
        rect(
            ctx,
            ui.content.x,
            ui.content.y,
            ui.content.w,
            ui.content.h,
            self.visual_layout.theme.get("menuBackgroundAccent"),
        );
        for index in 0..Self::SETTINGS_TABS.len() {
            let y = ui.sidebar.y + index as f64 * ui.sidebar_row_h;
            if index == self.settings_nav.settings_tab {
                rect(
                    ctx,
                    ui.sidebar.x,
                    y,
                    ui.sidebar.w,
                    ui.sidebar_row_h,
                    self.visual_layout.theme.get(&ui.sidebar_selected_color),
                );
            }
            label(
                ctx,
                self.settings_tab_name(index),
                ui.sidebar.x + 10.,
                y + ui.sidebar_row_h / 2.,
                single_line_size(
                    ctx,
                    self.settings_tab_name(index),
                    18.,
                    ui.sidebar.w - 20.,
                    false,
                ),
                self.visual_layout
                    .theme
                    .get(if index == self.settings_nav.settings_tab {
                        &ui.sidebar_selected_text_color
                    } else {
                        &ui.sidebar_unselected_text_color
                    }),
                false,
                false,
            );
            rect(
                ctx,
                ui.sidebar.x,
                y + ui.sidebar_row_h - 1.,
                ui.sidebar.w,
                1.,
                self.visual_layout.theme.get(&ui.sidebar_separator_color),
            );
        }
        label(
            ctx,
            self.settings_tab_name(self.settings_nav.settings_tab),
            ui.content.x + 24.,
            ui.content.y + 31.,
            25.,
            self.visual_layout.theme.get("textAgainstBackground"),
            false,
            true,
        );
        let _ = ctx.save();
        ctx.rectangle(
            ui.content.x,
            ui.content.y + 58.,
            ui.content.w,
            (ui.content.h - 132.).max(0.),
        );
        ctx.clip();
        let rows = self.settings_rows();
        let ids = self.settings_visible_ids();
        for (slot, &index) in ids.iter().enumerate() {
            let (name, value) = &rows[index];
            let item = self.settings_item_rect(index);
            if item.y + item.h < self.settings_viewport().y
                || item.y > self.settings_viewport().y + self.settings_viewport().h
            {
                continue;
            }
            let informational = matches!(
                (self.settings_nav.settings_tab, index),
                (4, _) | (3, 0..=2) | (1, 2 | 3) | (2, 0 | 1)
            );
            if informational {
                rect(
                    ctx,
                    item.x,
                    item.y + item.h - 1.,
                    item.w,
                    1.,
                    self.visual_layout
                        .theme
                        .get("textAgainstBackgroundFaded")
                        .with_alpha(0.35),
                );
            } else {
                self.styled_window(
                    ctx,
                    "settingsWindow",
                    item.x,
                    item.y,
                    item.w,
                    item.h,
                    self.visual_layout.theme.get("menuBackground"),
                );
            }
            if self.settings_nav.keyboard_nav_visible && slot == self.settings_nav.keyboard_focus {
                rect(
                    ctx,
                    item.x,
                    item.y,
                    item.w,
                    item.h,
                    self.visual_layout
                        .theme
                        .get("datagridRowBackgroundSelected"),
                );
            }
            let name = self.visual_layout.theme.text(name);
            let translated_value = self.settings_display_value(index, value);
            let value = translated_value.as_str();
            let steppers = self.settings_row_has_steppers(index);
            let split = (item.w * 0.37).clamp(190., 330.);
            let left = item.x + 16.;
            let right = item.x + item.w - if steppers { 118. } else { 16. };
            let value_x = item.x + split + 12.;
            let color = self.visual_layout.theme.get("textAgainstBackground");
            for (text, x, width, bold) in [
                (name, left, split - 24., true),
                (value, value_x, right - value_x, false),
            ] {
                let lines = settings_ui::wrap_text(ctx, text, 16., width.max(1.), bold);
                let size = if lines.len() > 2 { 14. } else { 16. };
                let lines = settings_ui::wrap_text(ctx, text, size, width.max(1.), bold);
                let count = lines.len().min(3);
                let spacing = size + 2.;
                for (i, line) in lines.iter().take(count).enumerate() {
                    let line = if i == count - 1 && lines.len() > count {
                        format!("{line}…")
                    } else {
                        line.clone()
                    };
                    label(
                        ctx,
                        &line,
                        x,
                        item.y + item.h / 2. + (i as f64 - (count - 1) as f64 / 2.) * spacing,
                        single_line_size(ctx, &line, size, width.max(1.), bold),
                        color,
                        false,
                        bold,
                    );
                }
            }
            if steppers {
                let enabled =
                    self.settings_nav.settings_tab != 1 || self.selected_midi_settings().is_some();
                for (i, r) in self.settings_stepper_rects(index).into_iter().enumerate() {
                    self.draw_stepper(ctx, r, i == 0, enabled);
                }
            }
        }
        if self.settings_nav.settings_tab == 1 && self.settings_nav.settings_detail.0 {
            let keyboard = self.midi_keyboard_bounds();
            let settings = self.selected_midi_settings();
            label(
                ctx,
                self.visual_layout
                    .theme
                    .text("Étendue du clavier MIDI - cliquez près d'une borne pour la déplacer"),
                keyboard.x,
                keyboard.y - 20.,
                14.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
            rounded(
                ctx,
                keyboard.x - 4.,
                keyboard.y - 4.,
                keyboard.w + 8.,
                keyboard.h + 8.,
                4.,
                self.visual_layout.theme.get("menuBackground"),
            );
            // Render the white keys first; black keys overlap them, as on a
            // real piano and in the on-screen keyboard.
            for pitch in (0..=127).filter(|&p| !midi_keyboard::is_black(p)) {
                let key = keyboard.key_rect(pitch);
                let selected = settings.is_some_and(|s| pitch >= s.low && pitch <= s.high);
                let color = if settings.is_none() {
                    Color::rgba(0.45, 0.48, 0.5, 0.5)
                } else if selected {
                    Color::rgba(0.51, 0.83, 0.58, 1.)
                } else {
                    Color::rgba(0.78, 0.8, 0.82, 1.)
                };
                rect(ctx, key.x + 0.4, key.y, key.w - 0.8, key.h, color);
                rect(
                    ctx,
                    key.x,
                    key.y,
                    0.7,
                    key.h,
                    Color::rgba(0.08, 0.12, 0.17, 1.),
                );
                if pitch % 12 == 0 {
                    label(
                        ctx,
                        &format!("{pitch}"),
                        key.x + 1.,
                        keyboard.y + keyboard.h + 13.,
                        9.,
                        self.visual_layout.theme.get("textAgainstBackground"),
                        false,
                        false,
                    );
                }
            }
            for pitch in (0..=127).filter(|&p| midi_keyboard::is_black(p)) {
                let key = keyboard.key_rect(pitch);
                let selected = settings.is_some_and(|s| pitch >= s.low && pitch <= s.high);
                let color = if settings.is_none() {
                    Color::rgba(0.31, 0.32, 0.34, 1.)
                } else if selected {
                    Color::rgba(0.11, 0.48, 0.28, 1.)
                } else {
                    Color::rgba(0.11, 0.12, 0.15, 1.)
                };
                rounded(ctx, key.x, key.y, key.w, key.h, 1.6, color);
            }
            if let Some(s) = settings {
                for (pitch, name) in [(s.low, "MIN"), (s.high, "MAX")] {
                    let key = keyboard.key_rect(pitch);
                    let x = key.x + key.w / 2.;
                    rect(
                        ctx,
                        x - 1.5,
                        keyboard.y - 2.,
                        3.,
                        keyboard.h + 5.,
                        Color::rgba(0.95, 0.54, 0.16, 1.),
                    );
                    label(
                        ctx,
                        name,
                        x,
                        keyboard.y - 5.,
                        10.,
                        self.visual_layout.theme.get("textAgainstBackground"),
                        true,
                        true,
                    );
                }
            }
        }
        let _ = ctx.restore();
        if let Some((track, thumb)) = self.settings_scrollbar() {
            rounded(
                ctx,
                track.x,
                track.y,
                track.w,
                track.h,
                4.,
                self.visual_layout.theme.get("separatorLine"),
            );
            rounded(
                ctx,
                thumb.x,
                thumb.y,
                thumb.w,
                thumb.h,
                4.,
                self.visual_layout.theme.get("buttonFace"),
            );
        }
        if self.settings_nav.keyboard_nav_visible && self.settings_nav.keyboard_focus == ids.len() {
            let r = self.settings_toggle_rect();
            rect(
                ctx,
                r.x,
                r.y + r.h - 3.,
                r.w,
                3.,
                self.visual_layout.theme.get("buttonAccept"),
            );
        }
        let help = if !self.settings_nav.settings_detail.0 && self.settings_nav.settings_tab == 1 {
            "Choisissez votre clavier et où jouer le son. Les réglages détaillés sont dans le mode avancé."
        } else if !self.settings_nav.settings_detail.0 && self.settings_nav.settings_tab == 2 {
            "Réglez le volume, testez le son et choisissez votre instrument ou votre sortie MIDI."
        } else if self.settings_nav.settings_tab == 1 {
            "Cliquer sur Entrée MIDI pour couper/rétablir ; sur Périphériques pour changer de clavier."
        } else if self.settings_nav.settings_tab == 2 {
            "Banque SF2/SF3, volume, SysEx, et test de piano pour vérifier la sortie."
        } else if self.settings_nav.settings_tab == 3 {
            "La correction F8/F9 est propre au profil sélectionné."
        } else if self.settings_nav.settings_tab == 5 {
            "Les animations du bandeau suivent le réglage système par défaut."
        } else if self.settings_nav.settings_tab == 6 {
            "Le curseur se masque après 3 secondes sans mouvement en lecture."
        } else {
            "Les rubriques indisponibles restent en lecture seule."
        };
        let help = self.visual_layout.theme.text(help);
        let color = self.visual_layout.theme.get("textAgainstBackgroundFaded");
        let lines = settings_ui::wrap_text(ctx, help, 14., ui.content.w - 44., false);
        for (i, line) in lines.iter().take(2).enumerate() {
            label(
                ctx,
                line,
                ui.content.x + 22.,
                ui.content.y + ui.content.h - 56. + i as f64 * 17.,
                14.,
                color,
                false,
                false,
            );
        }
        if !self.message.is_empty() {
            label(
                ctx,
                &self.message,
                ui.content.x + 22.,
                ui.content.y + ui.content.h - 18.,
                single_line_size(ctx, &self.message, 14., ui.content.w - 44., false),
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                false,
            );
        }
    }
}

pub(crate) struct SettingsNavigation {
    pub(crate) settings_tab: usize,
    pub(crate) settings_detail: settings_ui::DetailMode,
    pub(crate) midi_notice: Option<settings_ui::MidiNotice>,
    pub(crate) ui_notice: Option<settings_ui::UiNotice>,
    pub(crate) ui_tooltip: Option<settings_ui::UiTooltip>,
    pub(crate) settings_scroll_px: f64,
    /// Keyboard focus index on screens without transport controls. Bound the index against
    /// keyboard_target_rects at every use, especially after changing screens.
    pub(crate) keyboard_focus: usize,
    pub(crate) keyboard_action: Option<Action>,
    /// Show the focus indicator only after the user navigates with the keyboard.
    pub(crate) keyboard_nav_visible: bool,
    /// Screen associated with keyboard_focus; entering a new screen resets focus to its first
    /// target.
    pub(crate) keyboard_focus_screen: Screen,
    pub(crate) shortcut_store: shortcuts::Store,
    pub(crate) shortcut_selected: usize,
    /// First visible row of the shortcut list.
    pub(crate) shortcut_scroll: usize,
    pub(crate) shortcut_capture: Option<shortcuts::Command>,
    pub(crate) shortcut_capture_add: bool,
}

impl SettingsNavigation {
    pub(super) fn new() -> Self {
        Self {
            settings_tab: 0,
            settings_detail: settings_ui::DetailMode::load(),
            midi_notice: None,
            ui_notice: None,
            ui_tooltip: None,
            settings_scroll_px: 0.,
            keyboard_focus: 0,
            keyboard_action: None,
            keyboard_nav_visible: false,
            keyboard_focus_screen: Screen::Home,
            shortcut_store: shortcuts::Store::user_default(),
            shortcut_selected: 0,
            shortcut_scroll: 0,
            shortcut_capture: None,
            shortcut_capture_add: false,
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Audio preferences, device acknowledgements and expression controls.

use super::Screen;
use super::State;
use super::notify_shared_preferences;
use crate::audio;
use crate::audio_prefs;
use crate::clean_expression;
use crate::global_instrument;
use crate::midi;
use std::path::PathBuf;

impl State {
    pub(crate) fn poll_soundfont_change(&mut self) -> bool {
        let Some((_, rx)) = self.audio_state.soundfont_result.as_ref() else {
            return false;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("Le thread audio ne répond plus".into())
            }
        };
        let (path, _) = self
            .audio_state
            .soundfont_result
            .take()
            .expect("pending SoundFont");
        self.audio_state.audio_loading = false;
        self.message = match result {
            Ok(status) if self.audio_state.synth.is_some() => {
                self.audio_state.audio_preferences.soundfont = Some(path.clone());
                if let Some(audio) = &mut self.audio_state.synth {
                    audio.status = status;
                }
                match audio_prefs::Preferences::save_soundfont(
                    &audio_prefs::Preferences::default_path(),
                    &self.audio_state.soundfont_saved,
                    &path,
                ) {
                    Ok(()) => {
                        self.audio_state.soundfont_saved = Some(path);
                        "Banque SoundFont chargée et mémorisée".into()
                    }
                    Err(e) => format!("Banque active, sauvegarde impossible : {e}"),
                }
            }
            Ok(_) => "Service audio indisponible ; SoundFont non mémorisée".into(),
            Err(e) => format!("SoundFont non modifiée : {e}"),
        };
        true
    }
    pub(crate) fn request_audio_setting(&mut self, setting: audio::Setting) {
        self.audio_state
            .audio_setting_acks
            .request(self.audio_state.synth.as_ref(), setting);
        self.message = if self.audio_state.synth.is_some() {
            "Audio : réglage mémorisé, application en attente".into()
        } else {
            "Audio : réglage mémorisé, service indisponible".into()
        };
    }
    pub(crate) fn cycle_player_channel(&mut self) {
        if self.audio_state.player_channel_result.is_some() {
            return;
        }
        if let Some(audio) = self.audio_state.synth.as_ref() {
            self.audio_state.player_channel_result = Some(audio.cycle_player_channel());
            self.message = "Canal MIDI du joueur : changement en attente".into();
        } else {
            self.message = "Service audio indisponible".into();
        }
    }
    pub(crate) fn poll_player_channel(&mut self) -> bool {
        let Some(rx) = self.audio_state.player_channel_result.as_ref() else {
            return false;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("Changement de canal non confirmé".into())
            }
        };
        self.audio_state.player_channel_result = None;
        match result {
            Ok(channel) => {
                self.audio_state.player_channel = Some(channel);
                self.message = format!(
                    "Canal MIDI du joueur : {} (sauf sorties à canal forcé)",
                    channel + 1
                );
            }
            Err(error) => self.message = error,
        }
        true
    }
    pub(crate) fn poll_audio_settings(&mut self) -> bool {
        let results = self.audio_state.audio_setting_acks.poll();
        if results.is_empty() {
            return false;
        }
        for result in results {
            match result {
                Ok(_) if self.message.starts_with("Audio : réglage mémorisé") => {
                    self.message = if self.screen == Screen::SongSetup {
                        String::new()
                    } else {
                        "Audio : réglage appliqué".into()
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    eprintln!("Audio : {error}");
                    if self.message.starts_with("Audio :") {
                        self.message = format!("Audio : réglage mémorisé, non confirmé : {error}");
                    }
                }
            }
        }
        true
    }
    pub(crate) fn adjust_audio_gain(&mut self, delta: f64) {
        let previous = self.audio_state.audio_preferences.clone();
        let current = self.audio_state.audio_preferences.gain;
        let target = ((current + delta).clamp(0.05, 1.) * 100.).round() / 100.;
        self.audio_state.audio_preferences.gain = target;
        if let Err(e) = self
            .audio_state
            .audio_preferences
            .save_changes(&audio_prefs::Preferences::default_path(), &previous)
        {
            self.audio_state.audio_preferences.gain = current;
            self.message = format!("Volume non enregistré : {e}");
            return;
        }
        self.request_audio_setting(audio::Setting::Gain(target));
    }
    pub(crate) fn toggle_sysex(&mut self) {
        let previous = self.audio_state.audio_preferences.clone();
        let current = self.audio_state.audio_preferences.allow_sysex;
        self.audio_state.audio_preferences.allow_sysex = !current;
        if let Err(e) = self
            .audio_state
            .audio_preferences
            .save_changes(&audio_prefs::Preferences::default_path(), &previous)
        {
            self.audio_state.audio_preferences.allow_sysex = current;
            self.message = format!("Réglage SysEx non enregistré : {e}");
            return;
        }
        self.request_audio_setting(audio::Setting::SysEx(!current));
    }
    pub(crate) fn toggle_bank_select(&mut self) {
        let previous = self.audio_state.audio_preferences.clone();
        let current = self.audio_state.audio_preferences.allow_bank_select;
        self.audio_state.audio_preferences.allow_bank_select = !current;
        if let Err(e) = self
            .audio_state
            .audio_preferences
            .save_changes(&audio_prefs::Preferences::default_path(), &previous)
        {
            self.audio_state.audio_preferences.allow_bank_select = current;
            self.message = format!("Réglage des banques non enregistré : {e}");
            return;
        }
        self.request_audio_setting(audio::Setting::BankSelect(!current));
    }
    pub(crate) fn clean_expression_enabled(&self) -> bool {
        self.audio_state
            .clean_expression_song
            .effective(self.audio_state.clean_expression_global)
    }
    pub(crate) fn project_audio(
        &self,
        projection: (midi::Song, u16, bool),
    ) -> (midi::Song, u16, bool) {
        clean_expression::project(
            self.clean_expression_enabled(),
            self.audio_state.global_instrument.project(projection),
        )
    }
    pub(crate) fn toggle_clean_expression(&mut self, global: bool) {
        if !global && self.song.is_none() {
            return;
        }
        let result = if global {
            let old = self.audio_state.clean_expression_global;
            let next = clean_expression::Preference(!old.0);
            next.save(&clean_expression::Preference::global_path(), old)
                .map(|()| {
                    self.audio_state.clean_expression_global = next;
                    notify_shared_preferences();
                })
        } else {
            let old = self.audio_state.clean_expression_song;
            let next = clean_expression::SongPreference(Some(!self.clean_expression_enabled()));
            next.save(
                &clean_expression::Preference::song_path(&self.song_source),
                old,
            )
            .map(|()| {
                self.audio_state.clean_expression_song = next;
            })
        };
        if let Err(e) = result {
            self.message = format!("Réglage non enregistré : {e}");
            return;
        }
        self.refresh_part_audio();
        self.message = if self.screen == Screen::SongSetup {
            ""
        } else if self.clean_expression_enabled() {
            "Modulations de hauteur et effets MIDI neutralisés"
        } else {
            "Expression MIDI originale"
        }
        .into();
    }
    pub(crate) fn set_global_instrument(&mut self, next: global_instrument::Settings) {
        let previous = self.audio_state.global_instrument;
        if let Err(e) = next.save(&global_instrument::Settings::path(), previous) {
            self.message = format!("Instrument global non enregistré : {e}");
            return;
        }
        self.audio_state.global_instrument = next;
        self.refresh_part_audio();
        notify_shared_preferences();
        self.message = if next.enabled {
            format!(
                "Instrument global : {}",
                self.visual_layout
                    .theme
                    .catalog
                    .locale
                    .program(usize::from(next.program))
            )
        } else {
            "Instruments d'origine restaurés".into()
        };
    }
    pub(crate) fn toggle_program_change(&mut self) {
        let previous = self.audio_state.audio_preferences.clone();
        let current = self.audio_state.audio_preferences.allow_program_change;
        self.audio_state.audio_preferences.allow_program_change = !current;
        if let Err(e) = self
            .audio_state
            .audio_preferences
            .save_changes(&audio_prefs::Preferences::default_path(), &previous)
        {
            self.audio_state.audio_preferences.allow_program_change = current;
            self.message = format!("Réglage des ProgramChange non enregistré : {e}");
            return;
        }
        self.request_audio_setting(audio::Setting::ProgramChange(!current));
    }
    pub(crate) fn toggle_reset_bank_select(&mut self) {
        let previous = self.audio_state.audio_preferences.clone();
        let current = self.audio_state.audio_preferences.reset_bank_select;
        self.audio_state.audio_preferences.reset_bank_select = !current;
        if let Err(e) = self
            .audio_state
            .audio_preferences
            .save_changes(&audio_prefs::Preferences::default_path(), &previous)
        {
            self.audio_state.audio_preferences.reset_bank_select = current;
            self.message = format!("Réglage de réinitialisation des banques non enregistré : {e}");
            return;
        }
        self.message = format!(
            "Réinitialisation des banques {}",
            if !current { "activée" } else { "désactivée" }
        );
    }
    pub(crate) fn toggle_reset_volume(&mut self) {
        let previous = self.audio_state.audio_preferences.clone();
        let current = self.audio_state.audio_preferences.reset_volume;
        self.audio_state.audio_preferences.reset_volume = !current;
        if let Err(e) = self
            .audio_state
            .audio_preferences
            .save_changes(&audio_prefs::Preferences::default_path(), &previous)
        {
            self.audio_state.audio_preferences.reset_volume = current;
            self.message = format!("Réglage de réinitialisation du volume non enregistré : {e}");
            return;
        }
        self.message = format!(
            "Réinitialisation du volume {}",
            if !current { "activée" } else { "désactivée" }
        );
    }
    pub(crate) fn toggle_reset_all_sound_off(&mut self) {
        let previous = self.audio_state.audio_preferences.clone();
        let current = self.audio_state.audio_preferences.reset_all_sound_off;
        self.audio_state.audio_preferences.reset_all_sound_off = !current;
        if let Err(e) = self
            .audio_state
            .audio_preferences
            .save_changes(&audio_prefs::Preferences::default_path(), &previous)
        {
            self.audio_state.audio_preferences.reset_all_sound_off = current;
            self.message = format!("Réglage All Sound Off non enregistré : {e}");
            return;
        }
        self.message = format!(
            "Réinitialisation All Sound Off {}",
            if !current { "activée" } else { "désactivée" }
        );
    }
    pub(crate) fn toggle_reset_gm2(&mut self) {
        let previous = self.audio_state.audio_preferences.clone();
        let current = self.audio_state.audio_preferences.reset_gm2;
        self.audio_state.audio_preferences.reset_gm2 = !current;
        if let Err(e) = self
            .audio_state
            .audio_preferences
            .save_changes(&audio_prefs::Preferences::default_path(), &previous)
        {
            self.audio_state.audio_preferences.reset_gm2 = current;
            self.message = format!("Réglage GM2 System On non enregistré : {e}");
            return;
        }
        self.message = format!(
            "GM2 System On {} au reset MIDI",
            if !current { "activé" } else { "désactivé" }
        );
    }
    pub(crate) fn toggle_reset_full_master_volume(&mut self) {
        let previous = self.audio_state.audio_preferences.clone();
        let current = self.audio_state.audio_preferences.reset_full_master_volume;
        self.audio_state.audio_preferences.reset_full_master_volume = !current;
        if let Err(e) = self
            .audio_state
            .audio_preferences
            .save_changes(&audio_prefs::Preferences::default_path(), &previous)
        {
            self.audio_state.audio_preferences.reset_full_master_volume = current;
            self.message = format!("Réglage Master Volume non enregistré : {e}");
            return;
        }
        self.message = format!(
            "Master Volume maximal {} au reset MIDI",
            if !current { "activé" } else { "désactivé" }
        );
    }
}

pub(crate) struct AudioState {
    pub(crate) synth: Option<audio::AudioService>,
    pub(crate) audio_preferences: audio_prefs::Preferences,
    pub(crate) global_instrument: global_instrument::Settings,
    pub(crate) clean_expression_global: clean_expression::Preference,
    pub(crate) clean_expression_song: clean_expression::SongPreference,
    pub(crate) audio_setting_acks: audio::SettingAcks,
    pub(crate) player_channel: Option<u8>,
    pub(crate) player_channel_result: Option<std::sync::mpsc::Receiver<Result<u8, String>>>,
    pub(crate) soundfont_saved: Option<PathBuf>,
    pub(crate) audio_loading: bool,
    pub(crate) soundfont_result:
        Option<(PathBuf, std::sync::mpsc::Receiver<Result<String, String>>)>,
}

impl AudioState {
    pub(super) fn new(
        synth: Option<audio::AudioService>,
        audio_preferences: audio_prefs::Preferences,
        soundfont_saved: Option<PathBuf>,
    ) -> Self {
        Self {
            audio_setting_acks: audio::SettingAcks::initial(synth.as_ref(), &audio_preferences),
            player_channel: None,
            player_channel_result: None,
            synth,
            audio_preferences,
            clean_expression_global: clean_expression::Preference::load(
                &clean_expression::Preference::global_path(),
            ),
            clean_expression_song: Default::default(),
            global_instrument: global_instrument::Settings::load(
                &global_instrument::Settings::path(),
            ),
            soundfont_saved,
            audio_loading: false,
            soundfont_result: None,
        }
    }
}

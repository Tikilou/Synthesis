// SPDX-License-Identifier: AGPL-3.0-only
//! Native Rust binding to the installed FluidSynth C library.
//! FluidSynth's internal audio thread produces sound directly using the OS audio backend.
//! No application C++ is used.
use libloading::Library;
use std::ffi::{CString, c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
/// The score uses the first group of 16 channels. The metronome uses the
/// percussion channel of FluidSynth's second, independent MIDI channel group.
pub const METRONOME_CHANNEL: u8 = 25;
/// Per-source percussion channels in FluidSynth's final 16-channel group.
/// The score, test tone, metronome and melodic live lanes use other channels.
pub const EXTERNAL_PERCUSSION_LANES: [u8; 16] = [
    32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47,
];
const SYNTH_CHANNELS: i32 = 48;
const SAMPLE_RATE: f64 = 48_000.;
const INTERPOLATION_ORDER: c_int = 7; // FLUID_INTERP_7THORDER
const DEFAULT_SOUNDFONTS: [&str; 2] = [
    "/usr/share/sounds/sf2/FluidR3_GM.sf2",
    "/usr/share/soundfonts/FluidR3_GM.sf2",
];
fn default_soundfont() -> Option<PathBuf> {
    std::env::var_os("SYNTHESIS_BUNDLE_SOUNDFONT")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file())
        .or_else(|| {
            DEFAULT_SOUNDFONTS
                .iter()
                .map(PathBuf::from)
                .find(|p| p.is_file())
        })
}
type SetInterpolation = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;

type NewSettings = unsafe extern "C" fn() -> *mut c_void;
type SetNum = unsafe extern "C" fn(*mut c_void, *const c_char, f64) -> c_int;
type SetInt = unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> c_int;
type SetStr = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type NewSynth = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type Soundfont = unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> c_int;
type UnloadSoundfont = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type SetGain = unsafe extern "C" fn(*mut c_void, f32);
type GetGain = unsafe extern "C" fn(*mut c_void) -> f32;
type NewDriver = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
type NoteOn = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int) -> c_int;
type NoteOff = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type AllOff = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type ProgramChange = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type ControlChange = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int) -> c_int;
#[cfg(test)]
type GetCc = unsafe extern "C" fn(*mut c_void, c_int, c_int, *mut c_int) -> c_int;
type PitchBend = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type KeyPressure = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int) -> c_int;
type ChannelPressure = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type SystemExclusive = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    c_int,
    *mut c_char,
    *mut c_int,
    *mut c_int,
    c_int,
) -> c_int;
type ProgramSelect = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int, c_int) -> c_int;
type GetSoundfont = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void;
type GetPreset = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> *mut c_void;
type Delete = unsafe extern "C" fn(*mut c_void);

fn has_gm_drums(
    synth: *mut c_void,
    id: c_int,
    get_soundfont: GetSoundfont,
    get_preset: GetPreset,
) -> bool {
    if id < 0 {
        return false;
    }
    // SAFETY: The soundfont pointer belongs to the live FluidSynth instance.
    unsafe {
        let soundfont = get_soundfont(synth, id);
        !soundfont.is_null() && !get_preset(soundfont, 128, 0).is_null()
    }
}
fn select_drum_preset(
    synth: *mut c_void,
    font_id: Option<c_int>,
    program_select: ProgramSelect,
) -> bool {
    let Some(id) = font_id else { return false };
    // Safety: MIDI channels are within synth.midi-channels=48.
    unsafe {
        [9, METRONOME_CHANNEL]
            .into_iter()
            .chain(EXTERNAL_PERCUSSION_LANES)
            .all(|channel| program_select(synth, i32::from(channel), id, 128, 0) >= 0)
    }
}

/// Prefer the active desktop sound server instead of FluidSynth's
/// platform-dependent ALSA default. Retry when a backend is compiled in but
/// cannot open the device (e.g. GNOME session on a virtual audio sink).
fn preferred_audio_drivers() -> Vec<String> {
    // Explicit override, e.g. `file` (silent, see below) for isolated
    // screen captures that must not play through the desktop session.
    if let Some(driver) = std::env::var_os("OPEN_SYNTHESIA_AUDIO_DRIVER") {
        return vec![driver.to_string_lossy().into_owned()];
    }
    default_audio_drivers().map(str::to_string).to_vec()
}
fn default_audio_drivers() -> [&'static str; 4] {
    let pulse_socket = std::env::var_os("XDG_RUNTIME_DIR")
        .is_some_and(|dir| std::path::Path::new(&dir).join("pulse/native").exists());
    if std::env::var_os("PULSE_SERVER").is_some() || pulse_socket {
        ["pulseaudio", "pipewire", "alsa", "sdl2"]
    } else {
        ["pipewire", "alsa", "pulseaudio", "sdl2"]
    }
}
pub struct Synth {
    _lib: Arc<Library>,
    settings: *mut c_void,
    synth: *mut c_void,
    driver: *mut c_void,
    delete_settings: Delete,
    delete_synth: Delete,
    delete_driver: Delete,
    note_on: NoteOn,
    note_off: NoteOff,
    all_off: AllOff,
    program: ProgramChange,
    control: ControlChange,
    #[cfg(test)]
    get_cc: GetCc,
    bend: PitchBend,
    key_pressure: KeyPressure,
    channel_pressure: ChannelPressure,
    sysex: SystemExclusive,
    program_select: ProgramSelect,
    get_soundfont: GetSoundfont,
    get_preset: GetPreset,
    system_font: Option<PathBuf>,
    drum_fallback_id: Option<c_int>,
    drum_font_id: Option<c_int>,
    sfload: Soundfont,
    sfunload: UnloadSoundfont,
    set_gain: SetGain,
    get_gain: GetGain,
    soundfont_id: c_int,
    audio_backend: Option<String>,
    pub status: String,
    pub loaded_soundfont: PathBuf,
}
impl Synth {
    #[cfg(test)]
    pub fn open() -> Result<Self, String> {
        let prefs =
            crate::audio_prefs::Preferences::load(&crate::audio_prefs::Preferences::default_path());
        Self::open_with_preferences(prefs)
    }
    pub(crate) fn open_with_preferences(
        prefs: crate::audio_prefs::Preferences,
    ) -> Result<Self, String> {
        // SAFETY: Symbols are resolved from the installed versioned FluidSynth binary;
        // function pointers only live while self._lib stays loaded.
        unsafe {
            // libinstpatch registers persistent GLib types. Repeated dlclose
            // and dlopen of FluidSynth can re-register those types and crash,
            // even in a serial Rust test run. Pin the library until process exit.
            static FLUID_LIBRARY: OnceLock<Result<Arc<Library>, String>> = OnceLock::new();
            let lib = FLUID_LIBRARY
                .get_or_init(|| {
                    Library::new("libfluidsynth.so.3")
                        .map(Arc::new)
                        .map_err(|e| e.to_string())
                })
                .as_ref()
                .map_err(Clone::clone)?
                .clone();
            macro_rules! get {
                ($name:expr,$ty:ty) => {
                    *lib.get::<$ty>(concat!($name, "\0").as_bytes())
                        .map_err(|e| e.to_string())?
                };
            }
            let new_settings: NewSettings = get!("new_fluid_settings", NewSettings);
            let setnum: SetNum = get!("fluid_settings_setnum", SetNum);
            let setint: SetInt = get!("fluid_settings_setint", SetInt);
            let setstr: SetStr = get!("fluid_settings_setstr", SetStr);
            let new_synth: NewSynth = get!("new_fluid_synth", NewSynth);
            let set_interpolation: SetInterpolation =
                get!("fluid_synth_set_interp_method", SetInterpolation);
            let sfload: Soundfont = get!("fluid_synth_sfload", Soundfont);
            let sfunload: UnloadSoundfont = get!("fluid_synth_sfunload", UnloadSoundfont);
            let set_gain: SetGain = get!("fluid_synth_set_gain", SetGain);
            let get_gain: GetGain = get!("fluid_synth_get_gain", GetGain);
            let new_driver: NewDriver = get!("new_fluid_audio_driver", NewDriver);
            let delete_settings: Delete = get!("delete_fluid_settings", Delete);
            let delete_synth: Delete = get!("delete_fluid_synth", Delete);
            let delete_driver: Delete = get!("delete_fluid_audio_driver", Delete);
            let note_on: NoteOn = get!("fluid_synth_noteon", NoteOn);
            let note_off: NoteOff = get!("fluid_synth_noteoff", NoteOff);
            let all_off: AllOff = get!("fluid_synth_all_sounds_off", AllOff);
            let program: ProgramChange = get!("fluid_synth_program_change", ProgramChange);
            let control: ControlChange = get!("fluid_synth_cc", ControlChange);
            let bend: PitchBend = get!("fluid_synth_pitch_bend", PitchBend);
            let key_pressure: KeyPressure = get!("fluid_synth_key_pressure", KeyPressure);
            let channel_pressure: ChannelPressure =
                get!("fluid_synth_channel_pressure", ChannelPressure);
            let sysex: SystemExclusive = get!("fluid_synth_sysex", SystemExclusive);
            let program_select: ProgramSelect = get!("fluid_synth_program_select", ProgramSelect);
            let get_soundfont: GetSoundfont = get!("fluid_synth_get_sfont_by_id", GetSoundfont);
            let get_preset: GetPreset = get!("fluid_sfont_get_preset", GetPreset);
            let system_font = default_soundfont();
            let mut candidates = Vec::new();
            if let Some(custom) = prefs.soundfont.clone() {
                candidates.push(custom);
            }
            if let Some(default) = system_font.clone()
                && !candidates.contains(&default)
            {
                candidates.push(default);
            }
            if candidates.is_empty() {
                return Err("Banque FluidR3 GM introuvable. Installez fluid-soundfont-gm ou choisissez une banque SF2/SF3.".into());
            }
            let settings = new_settings();
            if settings.is_null() {
                return Err("Configuration FluidSynth impossible".into());
            }
            let rate = c"synth.sample-rate";
            let gain = c"synth.gain";
            let polyphony = c"synth.polyphony";
            let channels = c"synth.midi-channels";
            if setnum(settings, rate.as_ptr(), SAMPLE_RATE) < 0
                || setnum(settings, gain.as_ptr(), prefs.gain) < 0
                || setint(settings, polyphony.as_ptr(), 256) < 0
            {
                delete_settings(settings);
                return Err("Configuration audio FluidSynth impossible".into());
            }
            // FluidSynth returns FLUID_OK (0) on success, FLUID_FAILED (-1) on error.
            if setint(settings, channels.as_ptr(), SYNTH_CHANNELS) < 0 {
                delete_settings(settings);
                return Err("FluidSynth ne peut pas réserver les canaux du métronome".into());
            }
            // Do not ask for a real-time audio thread. Under rtkit (most desktop sessions) the process may then
            // not run 200 ms of CPU without blocking, or the kernel kills it with SIGKILL: with 256 voices and
            // seventh-order interpolation the audio thread can do that, and playback ended in "Killed".
            // A failure here only means the setting does not exist: the default is then kept.
            let _ = setint(settings, c"audio.realtime-prio".as_ptr(), 0);
            let synth = new_synth(settings);
            if synth.is_null() {
                delete_settings(settings);
                return Err("Synthétiseur FluidSynth non créé".into());
            }
            // Apply high-quality interpolation to every MIDI channel,
            // including the independent percussion and live input lanes.
            if set_interpolation(synth, -1, INTERPOLATION_ORDER) < 0 {
                delete_synth(synth);
                delete_settings(settings);
                return Err("Interpolation audio FluidSynth indisponible".into());
            }
            // Invalid saved banks fall back to a system SoundFont without
            // preventing startup or silently losing the user's selection.
            let mut loaded = None;
            for candidate in candidates {
                if let Ok(name) = CString::new(candidate.to_string_lossy().as_bytes()) {
                    let id = sfload(synth, name.as_ptr(), 1);
                    if id >= 0 {
                        loaded = Some((candidate, id));
                        break;
                    }
                }
            }
            let Some((sf, font_id)) = loaded else {
                delete_synth(synth);
                delete_settings(settings);
                return Err("Aucune des banques SoundFont configurées n'a pu être chargée".into());
            };
            // Use the user's chosen SF2 for melodic instruments, and load
            // a system GM SoundFont only when its bank 128 is absent.
            let mut drum_fallback_id = None;
            let mut drum_font_id =
                has_gm_drums(synth, font_id, get_soundfont, get_preset).then_some(font_id);
            if drum_font_id.is_none()
                && let Some(system) = system_font.as_ref().filter(|p| **p != sf)
                && let Ok(cpath) = CString::new(system.to_string_lossy().as_bytes())
            {
                let id = sfload(synth, cpath.as_ptr(), 0);
                if has_gm_drums(synth, id, get_soundfont, get_preset) {
                    drum_fallback_id = Some(id);
                    drum_font_id = Some(id);
                } else if id >= 0 {
                    sfunload(synth, id, 0);
                }
            }
            if !select_drum_preset(synth, drum_font_id, program_select) {
                drum_font_id = None;
                if let Some(id) = drum_fallback_id.take() {
                    sfunload(synth, id, 0);
                }
            }
            // FluidSynth can default to ALSA even when the desktop is routed
            // through PipeWire/PulseAudio. Try a working backend explicitly.
            let audio_key = c"audio.driver";
            let mut driver = std::ptr::null_mut();
            let mut chosen = None;
            for candidate in preferred_audio_drivers() {
                let Ok(name) = CString::new(candidate.as_str()) else {
                    continue;
                };
                if setstr(settings, audio_key.as_ptr(), name.as_ptr()) < 0 {
                    continue;
                }
                if candidate == "file" {
                    // FluidSynth's file driver renders into /dev/null.
                    let file_key = c"audio.file.name";
                    let null = c"/dev/null";
                    setstr(settings, file_key.as_ptr(), null.as_ptr());
                }
                driver = new_driver(settings, synth);
                if !driver.is_null() {
                    chosen = Some(candidate);
                    break;
                }
            }
            // In a headless environment the synth still permits MIDI tests;
            // report loss of *output* distinctly from successful SF2 loading.
            let status = if let Some(backend) = chosen.as_deref() {
                format!(
                    "FluidSynth actif ({}) - sortie {backend}, 48 kHz",
                    sf.file_name().unwrap_or_default().to_string_lossy()
                )
            } else {
                format!(
                    "SF2 chargé ({}) - aucune sortie audio opérationnelle",
                    sf.display()
                )
            };
            let status = format!(
                "{status}{}",
                if drum_font_id.is_none() {
                    " - attention : percussion GM 128 absente"
                } else if drum_fallback_id.is_some() {
                    " - percussions : SF2 système complémentaire"
                } else {
                    ""
                }
            );
            Ok(Self {
                _lib: lib,
                settings,
                synth,
                driver,
                delete_settings,
                delete_synth,
                delete_driver,
                note_on,
                note_off,
                all_off,
                program,
                control,
                #[cfg(test)]
                get_cc: *FLUID_LIBRARY
                    .get()
                    .unwrap()
                    .as_ref()
                    .as_ref()
                    .unwrap()
                    .get::<GetCc>(b"fluid_synth_get_cc\0")
                    .map_err(|e| e.to_string())?,
                bend,
                key_pressure,
                channel_pressure,
                sysex,
                program_select,
                get_soundfont,
                get_preset,
                system_font,
                drum_fallback_id,
                drum_font_id,
                sfload,
                sfunload,
                set_gain,
                get_gain,
                soundfont_id: font_id,
                audio_backend: chosen,
                status,
                loaded_soundfont: sf,
            })
        }
    }
    pub fn has_output(&self) -> bool {
        !self.driver.is_null()
    }
    pub fn current_gain(&self) -> f64 {
        f64::from(unsafe { (self.get_gain)(self.synth) })
    }
    pub fn gain(&self, gain: f64) -> Result<f64, String> {
        let value = crate::audio_prefs::Preferences::clamp_gain(gain).ok_or("Volume invalide")?;
        unsafe {
            (self.set_gain)(self.synth, value as f32);
        }
        let actual = self.current_gain();
        if (actual - value).abs() <= 1e-6 {
            Ok(actual)
        } else {
            Err(format!(
                "FluidSynth : volume effectif {actual}, demandé {value}"
            ))
        }
    }
    pub fn load_soundfont(&mut self, path: &std::path::Path) -> Result<String, String> {
        if !crate::audio_prefs::Preferences::valid_soundfont(path) {
            return Err("Le fichier doit être une banque SF2/SF3 existante".into());
        }
        let name = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| "Chemin SoundFont non valide".to_string())?;
        // An invalid SF2 must not replace the currently working soundfont.
        let new_id = unsafe { (self.sfload)(self.synth, name.as_ptr(), 1) };
        if new_id < 0 {
            return Err(format!("FluidSynth n'a pas pu charger {}", path.display()));
        }
        // Keep the previously loaded working bank available until all three
        // percussion channels have a usable preset from the new or fallback SF2.
        let old_main = self.soundfont_id;
        let old_fallback = self.drum_fallback_id;
        let has_drums = |id| has_gm_drums(self.synth, id, self.get_soundfont, self.get_preset);
        let mut drum_id = has_drums(new_id).then_some(new_id);
        if drum_id.is_none() {
            drum_id = old_fallback
                .filter(|&id| has_drums(id))
                .or_else(|| has_drums(old_main).then_some(old_main));
        }
        let mut loaded_secondary = None;
        if drum_id.is_none()
            && let Some(system) = &self.system_font
            && let Ok(name) = CString::new(system.to_string_lossy().as_bytes())
        {
            let id = unsafe { (self.sfload)(self.synth, name.as_ptr(), 0) };
            if has_drums(id) {
                drum_id = Some(id);
                loaded_secondary = Some(id);
            } else if id >= 0 {
                unsafe {
                    (self.sfunload)(self.synth, id, 0);
                }
            }
        }
        self.all_off();
        if !select_drum_preset(self.synth, drum_id, self.program_select) {
            drum_id = None;
        }
        // Preserve only the newly selected SF2 and an optional secondary
        // percussion bank. Unload obsolete fonts after reselecting presets.
        for id in [Some(old_main), old_fallback].into_iter().flatten() {
            if id != new_id && Some(id) != drum_id {
                unsafe {
                    (self.sfunload)(self.synth, id, 0);
                }
            }
        }
        self.soundfont_id = new_id;
        self.drum_font_id = drum_id;
        self.drum_fallback_id = drum_id.filter(|&id| id != new_id);
        // If the freshly loaded secondary proved unusable, do not leak it.
        if let Some(id) = loaded_secondary
            && Some(id) != drum_id
        {
            unsafe {
                (self.sfunload)(self.synth, id, 0);
            }
        }
        self.loaded_soundfont = path.to_path_buf();
        let basename = path.file_name().unwrap_or_default().to_string_lossy();
        self.status = if let Some(backend) = self.audio_backend.as_deref() {
            format!("FluidSynth actif ({basename}) - sortie {backend}, 48 kHz")
        } else {
            format!("Banque {basename} chargée, aucune sortie audio opérationnelle")
        };
        if self.drum_font_id.is_none() {
            self.status
                .push_str(" - attention : percussion GM 128 absente");
        } else if self.drum_fallback_id.is_some() {
            self.status.push_str(" - percussions : SF2 complémentaire");
        }
        Ok(self.status.clone())
    }
    pub fn start(&self, channel: u8, pitch: u8, velocity: u8) {
        // SAFETY: FluidSynth synth and driver remain valid for self's entire lifetime.
        unsafe {
            (self.note_on)(
                self.synth,
                i32::from(channel),
                i32::from(pitch),
                i32::from(velocity),
            );
        }
    }
    pub fn stop(&self, channel: u8, pitch: u8) {
        unsafe {
            (self.note_off)(self.synth, i32::from(channel), i32::from(pitch));
        }
    }
    /// Stop score and metronome voices, keeping external keyboards alive.
    /// Live ALSA inputs are routed to channels 17..24 and 26..31.
    pub fn score_off(&self) {
        for c in 0..16 {
            unsafe {
                (self.all_off)(self.synth, c);
            }
        }
        unsafe {
            (self.all_off)(self.synth, i32::from(METRONOME_CHANNEL));
        }
    }
    pub fn all_off(&self) {
        for c in 0..SYNTH_CHANNELS {
            unsafe {
                (self.all_off)(self.synth, c);
            }
        }
    }
    pub fn program(&self, channel: u8, program: u8) {
        if EXTERNAL_PERCUSSION_LANES.contains(&channel)
            && let Some(font_id) = self.drum_font_id
        {
            // The GM percussion bank uses FluidSynth bank 128. Keep
            // external drum-kit selection on that bank even if a device
            // sent Bank Select values before its Program Change.
            let selected = unsafe {
                (self.program_select)(
                    self.synth,
                    i32::from(channel),
                    font_id,
                    128,
                    i32::from(program),
                )
            };
            if selected >= 0 {
                return;
            }
        }
        unsafe {
            (self.program)(self.synth, i32::from(channel), i32::from(program));
        }
    }
    /// Audition lane is independent from the score, live inputs and metronome.
    pub(crate) fn preview_patch(&self, program: u8, percussion: bool) -> bool {
        let font = if percussion {
            self.drum_font_id
        } else {
            Some(self.soundfont_id)
        };
        let Some(font) = font else {
            return false;
        };
        unsafe {
            (self.program_select)(
                self.synth,
                16,
                font,
                if percussion { 128 } else { 0 },
                i32::from(program),
            ) >= 0
        }
    }
    /// Patch of the local metronome lane. `Metronome.Channel` 9 keeps the GM
    /// percussion kit (bank 128); another channel selects a melodic patch.
    /// `Metronome.ProgramChange` (None for "-1") chooses the program.
    pub fn metronome_patch(&self, percussion: bool, program: Option<u8>) {
        let program = i32::from(program.unwrap_or(0));
        let channel = i32::from(METRONOME_CHANNEL);
        // SAFETY: FluidSynth synth remains valid for self's entire lifetime.
        unsafe {
            if percussion
                && let Some(font_id) = self.drum_font_id
                && (self.program_select)(self.synth, channel, font_id, 128, program) >= 0
            {
                return;
            }
            (self.program_select)(self.synth, channel, self.soundfont_id, 0, program);
        }
    }
    /// Current controller value for checking the actual synthesizer state.
    #[cfg(test)]
    pub fn controller_value(&self, channel: u8, number: u8) -> Option<i32> {
        let mut value: c_int = 0;
        let status = unsafe {
            (self.get_cc)(
                self.synth,
                i32::from(channel),
                i32::from(number),
                &raw mut value,
            )
        };
        (status == 0).then_some(value)
    }
    pub fn controller(&self, channel: u8, number: u8, value: u8) {
        unsafe {
            (self.control)(
                self.synth,
                i32::from(channel),
                i32::from(number),
                i32::from(value),
            );
        }
    }
    pub fn pitch_bend(&self, channel: u8, value: i16) {
        unsafe {
            (self.bend)(
                self.synth,
                i32::from(channel),
                (i32::from(value) + 8192).clamp(0, 16383),
            );
        }
    }
    pub fn reset_playback_channels(&self) {
        self.score_off();
        for channel in 0..16 {
            self.controller(channel, 121, 0);
            self.controller(channel, 64, 0);
            // RP-015 preserves Bank Select across CC121. Reset melodic
            // channels explicitly so the new Timeline's zero-bank state is
            // also the state FluidSynth will use on the next ProgramChange.
            if channel != 9 {
                self.controller(channel, 0, 0);
                self.controller(channel, 32, 0);
            }
            // MIDI CC91 controls reverb sends. FluidSynth defaults to 40, which can create unwanted
            // release tails. Reset the send to zero while allowing songs to request reverb
            // explicitly.
            self.controller(channel, 91, 0);
            if channel == 9 {
                // A score can select another drum-kit bank. CC121 and
                // ProgramChange alone retain that bank, so reselect the
                // GM drum preset explicitly after every transport reset.
                if let Some(font_id) = self.drum_font_id {
                    unsafe {
                        (self.program_select)(self.synth, i32::from(channel), font_id, 128, 0);
                    }
                } else {
                    self.program(channel, 0);
                }
            } else {
                self.program(channel, 0);
            }
            self.pitch_bend(channel, 0);
        }
    }
    pub fn key_pressure(&self, channel: u8, key: u8, value: u8) {
        unsafe {
            (self.key_pressure)(
                self.synth,
                i32::from(channel),
                i32::from(key),
                i32::from(value),
            );
        }
    }
    pub fn channel_pressure(&self, channel: u8, value: u8) {
        unsafe {
            (self.channel_pressure)(self.synth, i32::from(channel), i32::from(value));
        }
    }
    pub fn system_exclusive(&self, status: u8, data: &[u8]) {
        let body = match (status, data.first(), data.last()) {
            (0xf0, _, Some(0xf7)) => &data[..data.len().saturating_sub(1)],
            (0xf7, Some(0xf0), Some(0xf7)) => &data[1..data.len() - 1],
            _ => return,
        };
        let Ok(len) = c_int::try_from(body.len()) else {
            return;
        };
        let mut response_len = 0;
        let mut handled = 0;
        // FluidSynth expects the complete message body without F0/F7 framing.
        unsafe {
            (self.sysex)(
                self.synth,
                body.as_ptr().cast(),
                len,
                std::ptr::null_mut(),
                &mut response_len,
                &mut handled,
                0,
            );
        }
    }
    pub fn command(&self, command: &crate::midi::Command) {
        match *command {
            crate::midi::Command::Program { channel, program } => self.program(channel, program),
            crate::midi::Command::Controller {
                channel,
                controller,
                value,
            } => self.controller(channel, controller, value),
            crate::midi::Command::PitchBend { channel, value } => self.pitch_bend(channel, value),
            crate::midi::Command::KeyPressure {
                channel,
                key,
                value,
            } => self.key_pressure(channel, key, value),
            crate::midi::Command::ChannelPressure { channel, value } => {
                self.channel_pressure(channel, value)
            }
            crate::midi::Command::SystemExclusive { status, ref data } => {
                self.system_exclusive(status, data)
            }
        }
    }
}
impl Drop for Synth {
    fn drop(&mut self) {
        // SAFETY: Required destruction order is driver, synth, settings.
        unsafe {
            if !self.driver.is_null() {
                (self.delete_driver)(self.driver);
            }
            (self.delete_synth)(self.synth);
            (self.delete_settings)(self.settings);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reset_clears_a_reverb_send_left_by_the_previous_score() {
        // Reset MIDI reverb sends at transport reset so the previous song cannot extend the next
        // song's notes. Explicit CC91 events can restore reverb.
        let Ok(synth) = Synth::open() else {
            return; // FluidSynth is optional on systems without a soundfont.
        };
        for channel in [0u8, 3, 9] {
            synth.controller(channel, 91, 127);
            assert_eq!(synth.controller_value(channel, 91), Some(127));
        }
        synth.reset_playback_channels();
        for channel in 0..16u8 {
            assert_eq!(
                synth.controller_value(channel, 91),
                Some(0),
                "canal {channel} : envoi de réverbération remis à zéro"
            );
        }
        synth.controller(3, 91, 127);
        assert_eq!(synth.controller_value(3, 91), Some(127));
        synth.controller(3, 91, 0);
    }
    #[test]
    fn fluidsynth_settings_zero_means_success_not_failure() {
        // Regression: 0.19-0.22 incorrectly treated FLUID_OK (0) as failure
        // and disabled all audio before creating the synth.
        let Ok(lib) = (unsafe { Library::new("libfluidsynth.so.3") }) else {
            return; // FluidSynth is optional on build-only systems.
        };
        unsafe {
            let make = *lib.get::<NewSettings>(b"new_fluid_settings\0").unwrap();
            let set = *lib.get::<SetInt>(b"fluid_settings_setint\0").unwrap();
            let free = *lib.get::<Delete>(b"delete_fluid_settings\0").unwrap();
            let settings = make();
            assert!(!settings.is_null());
            assert_eq!(
                set(settings, c"synth.midi-channels".as_ptr(), SYNTH_CHANNELS),
                0
            );
            assert!(set(settings, c"this-setting-does-not-exist".as_ptr(), 32) < 0);
            free(settings);
        }
    }
    #[test]
    fn default_gm_bank_and_sample_rate_are_high_quality() {
        if std::env::var("OPEN_SYNTHESIA_AUDIO_DRIVER").as_deref() != Ok("file") {
            return;
        }
        let Some(path) = default_soundfont() else {
            return;
        };
        let synth = Synth::open_with_preferences(crate::audio_prefs::Preferences::default())
            .expect("installed default SoundFont must load");
        assert_eq!(synth.loaded_soundfont, path);
        assert!(synth.drum_font_id.is_some());
        assert!(synth.status.contains("48 kHz"));
        type GetNum = unsafe extern "C" fn(*mut c_void, *const c_char, *mut f64) -> c_int;
        let mut rate = 0.;
        unsafe {
            let get = synth
                ._lib
                .get::<GetNum>(b"fluid_settings_getnum\0")
                .unwrap();
            assert_eq!(
                get(synth.settings, c"synth.sample-rate".as_ptr(), &mut rate),
                0
            );
        }
        assert_eq!(rate, SAMPLE_RATE);
    }

    #[test]
    fn loaded_soundfont_produces_nonzero_pcm_samples() {
        // Unlike a GTK-only smoke test, this checks actual sample output.
        // Render offline: no sink, audible system setting, or sound device
        // is required. The user-facing driver is exercised separately.
        let font = default_soundfont();
        let Some(font) = font else {
            return;
        };
        let Ok(lib) = (unsafe { Library::new("libfluidsynth.so.3") }) else {
            return;
        };
        type WriteFloat = unsafe extern "C" fn(
            *mut c_void,
            c_int,
            *mut c_void,
            c_int,
            c_int,
            *mut c_void,
            c_int,
            c_int,
        ) -> c_int;
        unsafe {
            let new_settings = *lib.get::<NewSettings>(b"new_fluid_settings\0").unwrap();
            let delete_settings = *lib.get::<Delete>(b"delete_fluid_settings\0").unwrap();
            let new_synth = *lib.get::<NewSynth>(b"new_fluid_synth\0").unwrap();
            let delete_synth = *lib.get::<Delete>(b"delete_fluid_synth\0").unwrap();
            let setint = *lib.get::<SetInt>(b"fluid_settings_setint\0").unwrap();
            let sfload = *lib.get::<Soundfont>(b"fluid_synth_sfload\0").unwrap();
            let noteon = *lib.get::<NoteOn>(b"fluid_synth_noteon\0").unwrap();
            let render = *lib.get::<WriteFloat>(b"fluid_synth_write_float\0").unwrap();
            let settings = new_settings();
            assert!(!settings.is_null());
            assert_eq!(
                setint(settings, c"synth.midi-channels".as_ptr(), SYNTH_CHANNELS),
                0
            );
            let synth = new_synth(settings);
            assert!(!synth.is_null());
            let file = CString::new(font.to_string_lossy().as_bytes()).unwrap();
            assert!(sfload(synth, file.as_ptr(), 1) >= 0);
            assert_eq!(noteon(synth, 0, 60, 110), 0);
            let mut left = vec![0.0f32; 8192];
            let mut right = vec![0.0f32; 8192];
            assert_eq!(
                render(
                    synth,
                    8192,
                    left.as_mut_ptr().cast(),
                    0,
                    1,
                    right.as_mut_ptr().cast(),
                    0,
                    1
                ),
                0
            );
            let peak = left
                .iter()
                .chain(right.iter())
                .fold(0.0_f32, |max, &sample| max.max(sample.abs()));
            delete_synth(synth);
            delete_settings(settings);
            assert!(
                peak > 0.0001,
                "FluidSynth created MIDI notes but returned silent PCM"
            );
        }
    }
    #[test]
    fn preview_lane_renders_distinct_melodic_and_percussion_pcm_offline() {
        // This regression must never open a desktop or hardware audio device.
        if std::env::var("OPEN_SYNTHESIA_AUDIO_DRIVER").as_deref() != Ok("file") {
            return;
        }
        type WriteFloat = unsafe extern "C" fn(
            *mut c_void,
            c_int,
            *mut c_void,
            c_int,
            c_int,
            *mut c_void,
            c_int,
            c_int,
        ) -> c_int;
        type ChannelPreset = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void;
        type PresetNum = unsafe extern "C" fn(*mut c_void) -> c_int;
        let mut synth = Synth::open().expect("isolated FluidSynth preview");
        // Stop only this private /dev/null driver before synchronous rendering.
        unsafe {
            if !synth.driver.is_null() {
                (synth.delete_driver)(synth.driver);
                synth.driver = std::ptr::null_mut();
            }
        }
        let render = unsafe {
            *synth
                ._lib
                .get::<WriteFloat>(b"fluid_synth_write_float\0")
                .unwrap()
        };
        let preset = unsafe {
            *synth
                ._lib
                .get::<ChannelPreset>(b"fluid_synth_get_channel_preset\0")
                .unwrap()
        };
        let bank = unsafe {
            *synth
                ._lib
                .get::<PresetNum>(b"fluid_preset_get_banknum\0")
                .unwrap()
        };
        let number = unsafe {
            *synth
                ._lib
                .get::<PresetNum>(b"fluid_preset_get_num\0")
                .unwrap()
        };
        let patch = |channel| unsafe {
            let p = preset(synth.synth, channel);
            assert!(!p.is_null());
            (bank(p), number(p))
        };
        let score_patch = patch(0);
        let metro_patch = patch(i32::from(METRONOME_CHANNEL));
        let samples = || {
            let mut left = vec![0f32; 8192];
            let mut right = vec![0f32; 8192];
            assert_eq!(
                unsafe {
                    render(
                        synth.synth,
                        8192,
                        left.as_mut_ptr().cast(),
                        0,
                        1,
                        right.as_mut_ptr().cast(),
                        0,
                        1,
                    )
                },
                0
            );
            left.extend(right);
            assert!(left.iter().all(|s| s.is_finite()));
            left
        };
        let audition = |program, percussion, pitch| {
            assert!(synth.preview_patch(program, percussion));
            assert_eq!(
                patch(16),
                (if percussion { 128 } else { 0 }, i32::from(program))
            );
            assert_eq!(patch(0), score_patch);
            assert_eq!(patch(i32::from(METRONOME_CHANNEL)), metro_patch);
            synth.start(16, pitch, 100);
            let pcm = samples();
            assert!(pcm.iter().any(|s| s.abs() > 0.0001), "silent preview");
            synth.controller(16, 120, 0);
            // Drain the residual reverb before choosing the next patch.
            for _ in 0..16 {
                samples();
            }
            pcm
        };
        let piano = audition(0, false, 60);
        let violin = audition(40, false, 60);
        assert!(
            piano
                .iter()
                .zip(&violin)
                .any(|(a, b)| (a - b).abs() > 0.001)
        );
        if synth.drum_font_id.is_some() {
            let drums = audition(0, true, 36);
            assert!(drums.iter().zip(&piano).any(|(a, b)| (a - b).abs() > 0.001));
        }
    }

    #[test]
    fn metronome_patch_follows_channel_and_program_settings() {
        let Ok(synth) = Synth::open() else { return };
        if synth.drum_font_id.is_none() {
            return;
        }
        type ChannelPreset = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void;
        type PresetNum = unsafe extern "C" fn(*mut c_void) -> c_int;
        let preset = unsafe {
            *synth
                ._lib
                .get::<ChannelPreset>(b"fluid_synth_get_channel_preset\0")
                .unwrap()
        };
        let bank = unsafe {
            *synth
                ._lib
                .get::<PresetNum>(b"fluid_preset_get_banknum\0")
                .unwrap()
        };
        let number = unsafe {
            *synth
                ._lib
                .get::<PresetNum>(b"fluid_preset_get_num\0")
                .unwrap()
        };
        let current = || unsafe {
            let p = preset(synth.synth, i32::from(METRONOME_CHANNEL));
            (bank(p), number(p))
        };
        // Metronome.Channel other than 9 with a ProgramChange: melodic patch.
        synth.metronome_patch(false, Some(115));
        assert_eq!(current(), (0, 115));
        // Default channel 9 and program -1: the GM percussion kit.
        synth.metronome_patch(true, None);
        assert_eq!(current(), (128, 0));
    }

    #[test]
    fn playback_reset_returns_melodic_patch_to_bank_zero() {
        let Ok(synth) = Synth::open() else { return };
        let Some(drum_font) = synth.drum_font_id else {
            return;
        };
        type ChannelPreset = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void;
        type PresetBank = unsafe extern "C" fn(*mut c_void) -> c_int;
        let preset = unsafe {
            *synth
                ._lib
                .get::<ChannelPreset>(b"fluid_synth_get_channel_preset\0")
                .unwrap()
        };
        let bank = unsafe {
            *synth
                ._lib
                .get::<PresetBank>(b"fluid_preset_get_banknum\0")
                .unwrap()
        };
        assert!(unsafe { (synth.program_select)(synth.synth, 0, drum_font, 128, 0) } >= 0);
        assert_eq!(unsafe { bank(preset(synth.synth, 0)) }, 128);

        synth.reset_playback_channels();

        assert_eq!(
            unsafe { bank(preset(synth.synth, 0)) },
            0,
            "A timeline reset starts subsequent melodic ProgramChanges in bank zero"
        );
        assert_eq!(
            unsafe { bank(preset(synth.synth, 9)) },
            128,
            "Reset must preserve FluidSynth's dedicated percussion bank"
        );
    }

    #[test]
    fn playback_reset_restores_percussion_bank_after_score_changed_it() {
        let Ok(synth) = Synth::open() else { return };
        let Some(drum_font) = synth.drum_font_id else {
            return;
        };
        type ChannelPreset = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void;
        type PresetBank = unsafe extern "C" fn(*mut c_void) -> c_int;
        let preset = unsafe {
            *synth
                ._lib
                .get::<ChannelPreset>(b"fluid_synth_get_channel_preset\0")
                .unwrap()
        };
        let bank = unsafe {
            *synth
                ._lib
                .get::<PresetBank>(b"fluid_preset_get_banknum\0")
                .unwrap()
        };
        // Bank zero is present in this GM SoundFont, but the channel is
        // deliberately moved away from FluidSynth's dedicated drum bank.
        assert!(unsafe { (synth.program_select)(synth.synth, 9, drum_font, 0, 0) } >= 0);
        assert_eq!(unsafe { bank(preset(synth.synth, 9)) }, 0);

        synth.reset_playback_channels();

        assert_eq!(
            unsafe { bank(preset(synth.synth, 9)) },
            128,
            "A transport reset must restore the selected SoundFont's GM drum bank"
        );
    }

    #[test]
    fn external_drums_use_a_real_percussion_preset_not_piano() {
        let Ok(synth) = Synth::open() else { return };
        type GetPreset = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void;
        type GetBank = unsafe extern "C" fn(*mut c_void) -> c_int;
        let Ok(preset) = (unsafe {
            synth
                ._lib
                .get::<GetPreset>(b"fluid_synth_get_channel_preset\0")
        }) else {
            return;
        };
        let Ok(bank) = (unsafe { synth._lib.get::<GetBank>(b"fluid_preset_get_banknum\0") }) else {
            return;
        };
        unsafe {
            let keys = preset(synth.synth, 17);
            let drums = preset(synth.synth, i32::from(EXTERNAL_PERCUSSION_LANES[0]));
            let metronome = preset(synth.synth, i32::from(METRONOME_CHANNEL));
            assert!(!keys.is_null() && !drums.is_null() && !metronome.is_null());
            assert_ne!(
                bank(keys),
                bank(drums),
                "Melodic keyboard must not use the drum bank"
            );
            assert_eq!(
                bank(drums),
                bank(metronome),
                "External percussion and metronome must be percussion presets"
            );
            assert_eq!(
                bank(drums),
                128,
                "FluidSynth should select the GM percussion bank"
            );
            for channel in EXTERNAL_PERCUSSION_LANES {
                // Recycled percussion lanes must recover bank 128 before
                // program 0, even after selecting a different kit bank.
                synth.controller(channel, 0, 1);
                synth.controller(channel, 32, 0);
                synth.program(channel, 0);
                let selected = preset(synth.synth, i32::from(channel));
                assert!(!selected.is_null());
                assert_eq!(bank(selected), 128, "channel {channel}");
            }
            synth.controller(9, 121, 0);
            synth.program(9, 0);
            assert_eq!(
                bank(preset(synth.synth, 9)),
                128,
                "A score reset must preserve its percussion channel"
            );
        }
    }
    fn make_gm_font_without_drums(
        source: &std::path::Path,
        dest: &std::path::Path,
    ) -> std::io::Result<usize> {
        use std::io::{Read, Seek, SeekFrom, Write};
        std::fs::copy(source, dest)?;
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(dest)?;
        let size = file.metadata()?.len();
        let mut initial = [0u8; 12];
        file.read_exact(&mut initial)?;
        if &initial[0..4] != b"RIFF" || &initial[8..12] != b"sfbk" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Not an SF2 RIFF",
            ));
        }
        let mut offset = 12u64;
        let mut changed = 0;
        while offset + 12 <= size {
            file.seek(SeekFrom::Start(offset))?;
            let mut chunk = [0u8; 12];
            file.read_exact(&mut chunk)?;
            let length = u64::from(u32::from_le_bytes(chunk[4..8].try_into().unwrap()));
            let end = offset + 8 + length;
            if end > size {
                break;
            }
            if &chunk[..4] == b"LIST" && &chunk[8..12] == b"pdta" {
                let mut sub = offset + 12;
                while sub + 8 <= end {
                    file.seek(SeekFrom::Start(sub))?;
                    let mut h = [0u8; 8];
                    file.read_exact(&mut h)?;
                    let n = u64::from(u32::from_le_bytes(h[4..8].try_into().unwrap()));
                    if sub + 8 + n > end {
                        break;
                    }
                    if &h[..4] == b"phdr" && n % 38 == 0 {
                        for record in 0..n / 38 {
                            let bank_at = sub + 8 + record * 38 + 22;
                            file.seek(SeekFrom::Start(bank_at))?;
                            let mut bank = [0u8; 2];
                            file.read_exact(&mut bank)?;
                            if u16::from_le_bytes(bank) == 128 {
                                file.seek(SeekFrom::Start(bank_at))?;
                                file.write_all(&127u16.to_le_bytes())?;
                                changed += 1;
                            }
                        }
                    }
                    sub += 8 + n + (n & 1);
                }
            }
            offset += 8 + length + (length & 1);
        }
        file.sync_all()?;
        Ok(changed)
    }

    #[test]
    fn gm_drums_fall_back_to_existing_font_after_melodic_only_sf2_reload() {
        let font = default_soundfont();
        let Some(path) = font.as_deref() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("osynth-no-drum-sf2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let edited = dir.join("without-gm-drums.sf2");
        let changed = make_gm_font_without_drums(path, &edited).unwrap();
        assert!(
            changed > 0,
            "Input SoundFont must contain at least one GM percussion preset"
        );
        let Ok(mut synth) = Synth::open() else { return };
        synth.load_soundfont(&edited).unwrap();
        assert!(
            synth.drum_fallback_id.is_some(),
            "Keep the previous GM soundfont for drums"
        );
        assert_ne!(synth.drum_font_id, Some(synth.soundfont_id));
        assert!(has_gm_drums(
            synth.synth,
            synth.drum_font_id.unwrap(),
            synth.get_soundfont,
            synth.get_preset
        ));
        assert!(!has_gm_drums(
            synth.synth,
            synth.soundfont_id,
            synth.get_soundfont,
            synth.get_preset
        ));
        type ChannelPreset = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void;
        type PresetBank = unsafe extern "C" fn(*mut c_void) -> c_int;
        let selected = unsafe {
            *synth
                ._lib
                .get::<ChannelPreset>(b"fluid_synth_get_channel_preset\0")
                .unwrap()
        };
        let bank = unsafe {
            *synth
                ._lib
                .get::<PresetBank>(b"fluid_preset_get_banknum\0")
                .unwrap()
        };
        for c in [9, METRONOME_CHANNEL]
            .into_iter()
            .chain(EXTERNAL_PERCUSSION_LANES)
        {
            let current = unsafe { selected(synth.synth, i32::from(c)) };
            assert!(!current.is_null());
            assert_eq!(unsafe { bank(current) }, 128);
        }
        assert!(
            synth.status.contains("SF2 complémentaire"),
            "{}",
            synth.status
        );
        synth.load_soundfont(path).unwrap();
        assert_eq!(synth.drum_font_id, Some(synth.soundfont_id));
        assert_eq!(synth.drum_fallback_id, None);
        assert!(!synth.status.contains("SF2 complémentaire"));
        drop(synth);
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn stopping_score_does_not_silence_live_keyboard() {
        // Exercise the actual FluidSynth voice list, not merely a mocked call.
        let Ok(synth) = Synth::open() else { return };
        type ActiveVoices = unsafe extern "C" fn(*mut c_void) -> c_int;
        let Ok(counter) = (unsafe {
            synth
                ._lib
                .get::<ActiveVoices>(b"fluid_synth_get_active_voice_count\0")
        }) else {
            return;
        };
        // Bounded waits accommodate PulseAudio voice release phases that can exceed 150 ms.
        fn wait_until(
            counter: &ActiveVoices,
            synth: *mut c_void,
            done: impl Fn(i32) -> bool,
        ) -> i32 {
            let started = std::time::Instant::now();
            loop {
                let count = unsafe { counter(synth) };
                if done(count) || started.elapsed() > std::time::Duration::from_secs(3) {
                    return count;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        synth.start(0, 60, 110);
        synth.start(17, 67, 110);
        let before = wait_until(&counter, synth.synth, |count| count >= 2);
        assert!(
            before >= 2,
            "Expected both score and live voice, got {before}"
        );
        synth.score_off();
        let remaining = wait_until(&counter, synth.synth, |count| count <= 1);
        assert!(remaining >= 1, "Score reset stopped the live MIDI voice");
        synth.all_off();
        let remaining = wait_until(&counter, synth.synth, |count| count == 0);
        assert_eq!(remaining, 0, "Emergency reset should stop every voice");
    }
    #[test]
    fn desktop_audio_initializes_a_real_driver() {
        let pulse = std::env::var_os("XDG_RUNTIME_DIR")
            .is_some_and(|p| std::path::Path::new(&p).join("pulse/native").exists());
        let has_fonts = default_soundfont().is_some();
        if !pulse || !has_fonts {
            return; // Headless / build-only environment.
        }
        let synth = Synth::open().expect("FluidSynth should initialize with desktop audio");
        assert!(!synth.driver.is_null(), "{}", synth.status);
        assert!(synth.status.contains("sortie "), "{}", synth.status);
        synth.start(0, 60, 100);
        std::thread::sleep(std::time::Duration::from_millis(40));
        synth.stop(0, 60);
    }
}

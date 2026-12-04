// SPDX-License-Identifier: AGPL-3.0-only
//! User-editable shortcuts, stored per application rather than per profile.
use crate::persistence::Snapshot;
use gtk4::gdk;
#[cfg(test)]
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

const HEADER: &str = "OSKEYS4";
const V3_HEADER: &str = "OSKEYS3";
const V2_HEADER: &str = "OSKEYS2";
const LEGACY_HEADER: &str = "OSKEYS1";
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Pause,
    Hand,
    Learn,
    Rhythm,
    Loop,
    Metronome,
    Bookmark,
    Settings,
    Profile,
    Accompaniment,
    FullLogging,
    Fullscreen,
    Help,
    SheetMusic,
    NotationSize,
    MeasureLines,
    HideNotes,
    Fps,
    WalkLoopBackward,
    WalkLoopForward,
    ExtendLoopBackward,
    ExtendLoopForward,
    CyclePlayerChannel,
    StepBackward,
    StepForward,
    SpeedDown,
    SpeedUp,
    SpeedDownSmall,
    SpeedUpSmall,
    PreviousBookmark,
    NextBookmark,
    JumpStart,
    JumpBookmark1,
    JumpBookmark2,
    JumpBookmark3,
    JumpBookmark4,
    JumpBookmark5,
    JumpBookmark6,
    JumpBookmark7,
    JumpBookmark8,
    JumpBookmark9,
    RestartLoop,
    CompressFalling,
    StretchFalling,
    ResetFalling,
    BookmarkEditor,
    FingerEditor,
    LoopEditor,
    Record,
    RemoveFinger,
    FingerL1,
    FingerL2,
    FingerL3,
    FingerL4,
    FingerL5,
    FingerR1,
    FingerR2,
    FingerR3,
    FingerR4,
    FingerR5,
    DesktopOctaveDown,
    DesktopOctaveUp,
    HardwareOctaveDown,
    HardwareOctaveUp,
}
pub const COMMANDS: [Command; 64] = [
    Command::Pause,
    Command::Hand,
    Command::Learn,
    Command::Rhythm,
    Command::Loop,
    Command::Metronome,
    Command::Bookmark,
    Command::Settings,
    Command::Profile,
    Command::Accompaniment,
    Command::FullLogging,
    Command::Fullscreen,
    Command::Help,
    Command::SheetMusic,
    Command::NotationSize,
    Command::MeasureLines,
    Command::HideNotes,
    Command::Fps,
    Command::WalkLoopBackward,
    Command::WalkLoopForward,
    Command::ExtendLoopBackward,
    Command::ExtendLoopForward,
    Command::CyclePlayerChannel,
    Command::StepBackward,
    Command::StepForward,
    Command::SpeedDown,
    Command::SpeedUp,
    Command::SpeedDownSmall,
    Command::SpeedUpSmall,
    Command::PreviousBookmark,
    Command::NextBookmark,
    Command::JumpStart,
    Command::JumpBookmark1,
    Command::JumpBookmark2,
    Command::JumpBookmark3,
    Command::JumpBookmark4,
    Command::JumpBookmark5,
    Command::JumpBookmark6,
    Command::JumpBookmark7,
    Command::JumpBookmark8,
    Command::JumpBookmark9,
    Command::RestartLoop,
    Command::CompressFalling,
    Command::StretchFalling,
    Command::ResetFalling,
    Command::BookmarkEditor,
    Command::FingerEditor,
    Command::LoopEditor,
    Command::Record,
    Command::RemoveFinger,
    Command::FingerL1,
    Command::FingerL2,
    Command::FingerL3,
    Command::FingerL4,
    Command::FingerL5,
    Command::FingerR1,
    Command::FingerR2,
    Command::FingerR3,
    Command::FingerR4,
    Command::FingerR5,
    Command::DesktopOctaveDown,
    Command::DesktopOctaveUp,
    Command::HardwareOctaveDown,
    Command::HardwareOctaveUp,
];
impl Command {
    pub fn title(self) -> &'static str {
        match self {
            Self::Pause => "Lecture / pause",
            Self::Hand => "Choisir la main",
            Self::Learn => "Apprentissage",
            Self::Rhythm => "Exercice rythmique",
            Self::Loop => "Boucles",
            Self::Metronome => "Métronome",
            Self::Bookmark => "Signet",
            Self::Settings => "Paramètres",
            Self::Profile => "Profil suivant",
            Self::Accompaniment => "Accompagnement pédagogique",
            Self::FullLogging => "Journal de diagnostic",
            Self::Fullscreen => "Plein écran",
            Self::Help => "Aide de jeu",
            Self::SheetMusic => "Afficher la portée",
            Self::NotationSize => "Taille de notation",
            Self::MeasureLines => "Lignes de mesure",
            Self::HideNotes => "Masquer les notes",
            Self::Fps => "Afficher les FPS",
            Self::WalkLoopBackward => "Déplacer la boucle vers l'arrière",
            Self::WalkLoopForward => "Déplacer la boucle vers l'avant",
            Self::ExtendLoopBackward => "Étendre le début de boucle vers l'arrière",
            Self::ExtendLoopForward => "Étendre la fin de boucle vers l'avant",
            Self::CyclePlayerChannel => "Canal MIDI du joueur suivant",
            Self::StepBackward => "Mesure précédente",
            Self::StepForward => "Mesure suivante",
            Self::SpeedDown => "Réduire la vitesse",
            Self::SpeedUp => "Augmenter la vitesse",
            Self::SpeedDownSmall => "Réduire la vitesse (1 %)",
            Self::SpeedUpSmall => "Augmenter la vitesse (1 %)",
            Self::PreviousBookmark => "Signet précédent",
            Self::NextBookmark => "Signet suivant",
            Self::JumpStart => "Aller au début",
            Self::JumpBookmark1 => "Aller au signet 1",
            Self::JumpBookmark2 => "Aller au signet 2",
            Self::JumpBookmark3 => "Aller au signet 3",
            Self::JumpBookmark4 => "Aller au signet 4",
            Self::JumpBookmark5 => "Aller au signet 5",
            Self::JumpBookmark6 => "Aller au signet 6",
            Self::JumpBookmark7 => "Aller au signet 7",
            Self::JumpBookmark8 => "Aller au signet 8",
            Self::JumpBookmark9 => "Aller au signet 9",
            Self::RestartLoop => "Recommencer la boucle",
            Self::CompressFalling => "Comprimer les notes descendantes",
            Self::StretchFalling => "Étirer les notes descendantes",
            Self::ResetFalling => "Réinitialiser l'échelle des notes",
            Self::BookmarkEditor => "Éditeur des signets",
            Self::FingerEditor => "Éditeur des doigtés",
            Self::LoopEditor => "Éditeur de boucle",
            Self::Record => "Démarrer / arrêter l'enregistrement",
            Self::RemoveFinger => "Retirer le doigté (édition)",
            Self::FingerL1 => "Doigté G1 (édition)",
            Self::FingerL2 => "Doigté G2 (édition)",
            Self::FingerL3 => "Doigté G3 (édition)",
            Self::FingerL4 => "Doigté G4 (édition)",
            Self::FingerL5 => "Doigté G5 (édition)",
            Self::FingerR1 => "Doigté D1 (édition)",
            Self::FingerR2 => "Doigté D2 (édition)",
            Self::FingerR3 => "Doigté D3 (édition)",
            Self::FingerR4 => "Doigté D4 (édition)",
            Self::FingerR5 => "Doigté D5 (édition)",
            Self::DesktopOctaveDown => "Octave du clavier ordinateur −",
            Self::DesktopOctaveUp => "Octave du clavier ordinateur +",
            Self::HardwareOctaveDown => "Octave des entrées MIDI −",
            Self::HardwareOctaveUp => "Octave des entrées MIDI +",
        }
    }
    fn default_key(self) -> &'static str {
        match self {
            Self::Pause => "space",
            Self::Hand => "f1",
            Self::Learn => "w",
            Self::Rhythm => "f7",
            Self::Loop => "l",
            Self::Metronome => "m",
            Self::Bookmark => "question",
            Self::Settings => "f10",
            Self::Profile => "f4",
            Self::Accompaniment => "f3",
            Self::FullLogging => "f7",
            Self::Fullscreen => "f11",
            Self::Help => "f1",
            Self::SheetMusic => "f2",
            Self::NotationSize => "f3",
            Self::MeasureLines => "f4",
            Self::HideNotes => "f5",
            Self::Fps => "f6",
            Self::WalkLoopBackward => "less",
            Self::WalkLoopForward => "greater",
            Self::ExtendLoopBackward => "comma",
            Self::ExtendLoopForward => "period",
            Self::CyclePlayerChannel => "",
            Self::StepBackward => "left",
            Self::StepForward => "right",
            Self::SpeedDown => "down",
            Self::SpeedUp => "up",
            Self::SpeedDownSmall => "down",
            Self::SpeedUpSmall => "up",
            Self::PreviousBookmark => "comma",
            Self::NextBookmark => "period",
            Self::JumpStart => "1",
            Self::JumpBookmark1 => "2",
            Self::JumpBookmark2 => "3",
            Self::JumpBookmark3 => "4",
            Self::JumpBookmark4 => "5",
            Self::JumpBookmark5 => "6",
            Self::JumpBookmark6 => "7",
            Self::JumpBookmark7 => "8",
            Self::JumpBookmark8 => "9",
            Self::JumpBookmark9 => "0",
            Self::RestartLoop => "backspace",
            Self::CompressFalling => "page_down",
            Self::StretchFalling => "page_up",
            Self::ResetFalling => "",
            Self::BookmarkEditor => "b",
            Self::FingerEditor => "n",
            Self::LoopEditor => "v",
            Self::Record => "mmc_record",
            Self::RemoveFinger => "grave",
            Self::FingerL1 => "1",
            Self::FingerL2 => "2",
            Self::FingerL3 => "3",
            Self::FingerL4 => "4",
            Self::FingerL5 => "5",
            Self::FingerR1 => "6",
            Self::FingerR2 => "7",
            Self::FingerR3 => "8",
            Self::FingerR4 => "9",
            Self::FingerR5 => "0",
            Self::DesktopOctaveDown => "z",
            Self::DesktopOctaveUp => "x",
            Self::HardwareOctaveDown => "z",
            Self::HardwareOctaveUp => "x",
        }
    }
    pub(crate) fn finger_only(self) -> bool {
        self == Self::RemoveFinger || self.finger_index().is_some()
    }
    pub(crate) fn finger_index(self) -> Option<usize> {
        let id = self.id();
        let first = Self::FingerL1.id();
        (first..=Self::FingerR5.id())
            .contains(&id)
            .then(|| usize::from(id - first))
    }
    fn conflicts(self, other: Self) -> bool {
        self == other
            || matches!(self, Self::Fullscreen | Self::Rhythm | Self::FingerEditor)
            || matches!(other, Self::Fullscreen | Self::Rhythm | Self::FingerEditor)
            || self.finger_only() == other.finger_only()
    }
    fn optional(self) -> bool {
        matches!(self, Self::CyclePlayerChannel | Self::ResetFalling)
    }
    pub(crate) fn bookmark_index(self) -> Option<usize> {
        let id = self.id();
        let first = Self::JumpBookmark1.id();
        let last = Self::JumpBookmark9.id();
        (first..=last)
            .contains(&id)
            .then(|| usize::from(id - first))
    }
    fn id(self) -> u8 {
        COMMANDS.iter().position(|&v| v == self).unwrap() as u8
    }
}
fn defaults_for(cmd: Command) -> Vec<Chord> {
    // The native default_bindings.xml declares this action without a binding.
    if cmd.optional() {
        return Vec::new();
    }
    let first = Chord::default_for(cmd);
    if cmd == Command::Fullscreen {
        vec![
            first,
            Chord {
                key: "return".into(),
                ctrl: false,
                alt: true,
                shift: false,
            },
        ]
    } else {
        let mut bindings = vec![first];
        let alternatives: &[&str] = match cmd {
            Command::Pause => &["audio_play", "mmc_play"],
            Command::StepForward => &["audio_next", "mmc_forward"],
            Command::StepBackward => &["audio_prev", "mmc_rewind"],
            Command::Loop => &["slash"],
            Command::FingerR1 => &["exclam"],
            Command::FingerR2 => &["at"],
            Command::FingerR3 => &["numbersign"],
            Command::FingerR4 => &["dollar"],
            Command::FingerR5 => &["percent"],
            _ => &[],
        };
        bindings.extend(alternatives.iter().map(|key| Chord {
            key: (*key).into(),
            ctrl: false,
            alt: false,
            shift: cmd.finger_only(),
        }));
        bindings
    }
}
/// Readable name of a lowercase GDK key name for the shortcut tables
/// (port presentation; the stored binding keeps the GDK name).
fn key_display(key: &str) -> String {
    match key {
        "space" => "Espace",
        "return" | "kp_enter" => "Entrée",
        "backspace" => "Retour arrière",
        "delete" => "Suppr",
        "insert" => "Inser",
        "home" => "Début",
        "end" => "Fin",
        "page_up" | "prior" => "Page préc.",
        "page_down" | "next" => "Page suiv.",
        "left" => "←",
        "right" => "→",
        "up" => "↑",
        "down" => "↓",
        "less" => "<",
        "greater" => ">",
        "comma" => ",",
        "period" => ".",
        "semicolon" => ";",
        "colon" => ":",
        "apostrophe" => "'",
        "minus" => "-",
        "plus" => "+",
        "equal" => "=",
        "slash" => "/",
        "backslash" => "\\",
        "bracketleft" => "[",
        "bracketright" => "]",
        "question" => "?",
        "exclam" => "!",
        "asterisk" => "*",
        "numbersign" => "#",
        "audio_play" => "Lecture multimédia",
        "audio_next" => "Piste suivante",
        "audio_prev" => "Piste précédente",
        "mmc_play" => "MMC Lecture",
        "mmc_forward" => "MMC Avance",
        "mmc_rewind" => "MMC Retour",
        "mmc_record" => "MMC Enregistrement",
        "grave" => "`",
        "at" => "@",
        "dollar" => "$",
        "percent" => "%",
        other => return other.to_uppercase(),
    }
    .to_string()
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Chord {
    pub key: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}
impl Chord {
    pub fn from_event(key: gdk::Key, modifiers: gdk::ModifierType) -> Option<Self> {
        let name = key.name()?.to_ascii_lowercase();
        let key = match name.as_str() {
            "prior" => "page_up".into(),
            "next" => "page_down".into(),
            _ => name,
        };
        if matches!(
            key.as_str(),
            "shift_l"
                | "shift_r"
                | "control_l"
                | "control_r"
                | "alt_l"
                | "alt_r"
                | "super_l"
                | "super_r"
                | "meta_l"
                | "meta_r"
        ) {
            return None;
        }
        let ctrl = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
        let alt = modifiers.contains(gdk::ModifierType::ALT_MASK);
        let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
        Some(Self {
            key,
            ctrl,
            alt,
            shift,
        })
    }
    fn default_for(cmd: Command) -> Self {
        if cmd == Command::Fullscreen {
            return Self {
                key: "f11".into(),
                ctrl: false,
                alt: false,
                shift: false,
            };
        }
        let ctrl = matches!(
            cmd,
            Command::Hand
                | Command::Profile
                | Command::Accompaniment
                | Command::Rhythm
                | Command::ExtendLoopBackward
                | Command::ExtendLoopForward
                | Command::SpeedDownSmall
                | Command::SpeedUpSmall
                | Command::BookmarkEditor
                | Command::FingerEditor
                | Command::LoopEditor
                | Command::DesktopOctaveDown
                | Command::DesktopOctaveUp
                | Command::HardwareOctaveDown
                | Command::HardwareOctaveUp
        );
        let shift = matches!(cmd, Command::Bookmark | Command::BookmarkEditor);
        Self {
            key: cmd.default_key().into(),
            ctrl,
            alt: matches!(cmd, Command::HardwareOctaveDown | Command::HardwareOctaveUp),
            shift,
        }
    }
    fn legacy_default_for(cmd: Command) -> Self {
        Self {
            key: if cmd == Command::Bookmark {
                "f12"
            } else {
                cmd.default_key()
            }
            .into(),
            ctrl: false,
            alt: false,
            shift: false,
        }
    }
    pub(crate) fn localized_label(&self, catalog: &crate::i18n::Catalog) -> String {
        if catalog.locale.is_french() {
            return self.label();
        }
        if self.key == "question" && self.shift && !self.ctrl && !self.alt {
            return "?".into();
        }
        let mut out = String::new();
        if self.ctrl {
            out.push_str("Ctrl+");
        }
        if self.alt {
            out.push_str("Alt+");
        }
        if self.shift {
            out.push_str("Shift+");
        }
        let key = key_display(&self.key);
        out.push_str(catalog.text(&key));
        out
    }
    pub fn label(&self) -> String {
        if self.key == "question" && self.shift && !self.ctrl && !self.alt {
            return "?".into();
        }
        let mut out = String::new();
        if self.ctrl {
            out.push_str("Ctrl+");
        }
        if self.alt {
            out.push_str("Alt+");
        }
        if self.shift {
            out.push_str("Maj+");
        }
        out.push_str(&key_display(&self.key));
        out
    }
    fn valid(&self) -> bool {
        let special_question = self.key == "question" && self.shift;
        if self.key.len() > 40
            || self.key.is_empty()
            || (!special_question
                && !self
                    .key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_'))
        {
            return false;
        }
        if matches!(
            self.key.as_str(),
            "mmc_play" | "mmc_forward" | "mmc_rewind" | "mmc_record"
        ) {
            return !self.ctrl && !self.alt && !self.shift;
        }
        if matches!(self.key.as_str(), "escape" | "tab") {
            return false;
        }
        // Preserve the piano's bare keys and UI editing keys.
        if !self.ctrl && !self.alt && self.key != "question" {
            if matches!(
                self.key.as_str(),
                "escape"
                    | "return"
                    | "backspace"
                    | "delete"
                    | "tab"
                    | "r"
                    | "q"
                    | "z"
                    | "s"
                    | "x"
                    | "e"
                    | "d"
                    | "c"
                    | "f"
                    | "v"
                    | "t"
                    | "g"
                    | "b"
                    | "y"
                    | "h"
                    | "n"
                    | "j"
                    | "u"
            ) {
                return false;
            }
            if !self.key.starts_with('f')
                && !matches!(
                    self.key.as_str(),
                    "space"
                        | "w"
                        | "m"
                        | "l"
                        | "p"
                        | "left"
                        | "right"
                        | "up"
                        | "down"
                        | "page_up"
                        | "page_down"
                        | "comma"
                        | "period"
                        | "less"
                        | "greater"
                        | "backspace"
                        | "audio_play"
                        | "audio_next"
                        | "audio_prev"
                        | "slash"
                        | "grave"
                        | "0"
                        | "1"
                        | "2"
                        | "3"
                        | "4"
                        | "5"
                        | "6"
                        | "7"
                        | "8"
                        | "9"
                )
            {
                return false;
            }
        }
        // Ctrl+R is reserved for recital.
        !(self.ctrl && !self.alt && self.key == "r")
    }
}
#[derive(Clone)]
pub struct Store {
    path: PathBuf,
    snapshot: Snapshot,
    bindings: Vec<Vec<Chord>>,
}
impl Store {
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("shortcuts.tsv")
    }
    pub fn user_default() -> Self {
        Self::load(Self::default_path())
    }
    pub fn load(path: PathBuf) -> Self {
        let snapshot = Snapshot::load(
            &path,
            8192,
            &[HEADER, V3_HEADER, V2_HEADER, LEGACY_HEADER],
            None,
        );
        let data = snapshot.text().map(str::to_owned);
        let mut store = Self {
            path,
            snapshot,
            bindings: COMMANDS.iter().map(|c| defaults_for(*c)).collect(),
        };
        if let Some(data) = data {
            let mut lines = data.lines();
            let version = lines.next();
            if version == Some(HEADER)
                || version == Some(V3_HEADER)
                || version == Some(V2_HEADER)
                || version == Some(LEGACY_HEADER)
            {
                let multi = version == Some(HEADER) || version == Some(V3_HEADER);
                let legacy = version == Some(LEGACY_HEADER);
                let mut parsed_bindings = vec![Vec::new(); COMMANDS.len()];
                for line in lines.take(COMMANDS.len()) {
                    let Some((id, serialized)) = line.split_once('\t') else {
                        continue;
                    };
                    let Ok(i) = id.parse::<usize>() else { continue };
                    if i >= COMMANDS.len() {
                        continue;
                    }
                    let command = COMMANDS[i];
                    let mut loaded = Vec::new();
                    for item in serialized.split(';') {
                        let fields = item.split(',').collect::<Vec<_>>();
                        let parsed = if multi && fields.len() == 4 {
                            let (Ok(ctrl), Ok(alt), Ok(shift)) =
                                (fields[1].parse(), fields[2].parse(), fields[3].parse())
                            else {
                                continue;
                            };
                            Some(Chord {
                                key: fields[0].into(),
                                ctrl,
                                alt,
                                shift,
                            })
                        } else if !multi {
                            let parts = line.split('\t').collect::<Vec<_>>();
                            if let [_, key, ctrl, alt, shift] = parts.as_slice() {
                                match (ctrl.parse(), alt.parse(), shift.parse()) {
                                    (Ok(ctrl), Ok(alt), Ok(shift)) => Some(Chord {
                                        key: (*key).into(),
                                        ctrl,
                                        alt,
                                        shift,
                                    }),
                                    _ => None,
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        if let Some(chord) = parsed {
                            if !chord.valid() && !defaults_for(command).contains(&chord) {
                                continue;
                            }
                            let migrate = version != Some(HEADER)
                                && (legacy
                                    || matches!(command, Command::Bookmark | Command::Rhythm))
                                && chord == Chord::legacy_default_for(command);
                            loaded.push(if migrate {
                                Chord::default_for(command)
                            } else {
                                chord
                            });
                        }
                    }
                    if !loaded.is_empty() {
                        parsed_bindings[i] = loaded;
                    }
                }
                // Resolve explicit bindings before reserving any defaults.
                // A saved reassignment can use a key released by a later command.
                store.bindings.iter_mut().for_each(Vec::clear);
                for (command, chords) in COMMANDS.into_iter().zip(parsed_bindings) {
                    for chord in chords {
                        let _ = store.add_without_save(command, chord);
                    }
                }
                for command in COMMANDS {
                    if command.optional() {
                        continue;
                    }
                    if store.bindings(command).is_empty() {
                        for chord in defaults_for(command) {
                            let _ = store.add_without_save(command, chord);
                        }
                    }
                    if store.bindings(command).is_empty() {
                        // Legacy files can contain bindings for commands added later.
                        // Retain the established binding; find a free modifier variant.
                        for (ctrl, alt, shift) in [
                            (true, true, false),
                            (true, false, true),
                            (false, true, true),
                            (true, true, true),
                        ] {
                            let candidate = Chord {
                                ctrl,
                                alt,
                                shift,
                                ..Chord::default_for(command)
                            };
                            if store.add_without_save(command, candidate).is_ok() {
                                break;
                            }
                        }
                    }
                    if store.bindings(command).is_empty() {
                        // A malformed file can exhaust every variant. Never
                        // publish a conflicting or unusable command table.
                        store.bindings = COMMANDS.iter().map(|&c| defaults_for(c)).collect();
                        break;
                    }
                }
            }
        }
        store
    }
    #[cfg(test)]
    fn key(&self, cmd: Command) -> &Chord {
        self.bindings(cmd)
            .first()
            .expect("each command has a binding")
    }
    pub fn bindings(&self, cmd: Command) -> &[Chord] {
        &self.bindings[cmd.id() as usize]
    }
    pub fn matched(&self, chord: &Chord) -> Option<Command> {
        self.matched_scope(chord, false)
    }
    pub(crate) fn matched_scope(&self, chord: &Chord, finger: bool) -> Option<Command> {
        if let Some(command) = COMMANDS
            .iter()
            .copied()
            .find(|c| c.finger_only() == finger && self.bindings(*c).contains(chord))
        {
            return Some(command);
        }
        // Existing single-key shortcuts historically accept Shift too.
        // Prefer an explicit Shift binding over the legacy fallback.
        if chord.shift && !chord.ctrl && !chord.alt {
            let mut unshifted = chord.clone();
            unshifted.shift = false;
            return COMMANDS
                .iter()
                .copied()
                .find(|c| c.finger_only() == finger && self.bindings(*c).contains(&unshifted));
        }
        None
    }
    pub fn is_old_key_remapped(&self, chord: &Chord) -> bool {
        self.is_old_key_remapped_scope(chord, false)
    }
    pub(crate) fn is_old_key_remapped_scope(&self, chord: &Chord, finger: bool) -> bool {
        let mut plain = chord.clone();
        if !plain.ctrl && !plain.alt {
            plain.shift = false;
        }
        COMMANDS
            .iter()
            .copied()
            .filter(|c| c.finger_only() == finger)
            .any(|command| {
                defaults_for(command).into_iter().any(|default| {
                    (default == *chord || default == plain)
                        && !self.bindings(command).contains(&default)
                })
            })
    }
    fn set_without_save(&mut self, cmd: Command, chord: Chord) -> Result<(), String> {
        if cmd == Command::Fullscreen && chord.key.starts_with("mmc_") {
            return Err("Le plein écran nécessite une commande de fenêtre".into());
        }
        if !chord.valid() && !defaults_for(cmd).contains(&chord) {
            return Err("Combinaison réservée ou invalide".into());
        }
        if COMMANDS
            .iter()
            .copied()
            .any(|c| c != cmd && cmd.conflicts(c) && self.bindings(c).contains(&chord))
        {
            return Err("Cette combinaison est déjà utilisée".into());
        }
        if cmd != Command::Fullscreen
            && (chord.key == "f11" || (chord.alt && chord.key == "return"))
        {
            return Err("Cette combinaison est réservée au plein écran".into());
        }
        self.bindings[cmd.id() as usize] = vec![chord];
        Ok(())
    }
    fn add_without_save(&mut self, cmd: Command, chord: Chord) -> Result<(), String> {
        if cmd == Command::Fullscreen && chord.key.starts_with("mmc_") {
            return Err("Le plein écran nécessite une commande de fenêtre".into());
        }
        if !chord.valid() && !defaults_for(cmd).contains(&chord) {
            return Err("Combinaison réservée ou invalide".into());
        }
        if cmd != Command::Fullscreen
            && (chord.key == "f11" || (chord.alt && chord.key == "return"))
        {
            return Err("Cette combinaison est réservée au plein écran".into());
        }
        if COMMANDS
            .iter()
            .any(|&c| cmd.conflicts(c) && self.bindings(c).contains(&chord))
        {
            return Err("Cette combinaison est déjà utilisée".into());
        }
        self.bindings[cmd.id() as usize].push(chord);
        Ok(())
    }
    pub fn add(&mut self, cmd: Command, chord: Chord) -> Result<(), String> {
        let old = self.bindings.clone();
        self.add_without_save(cmd, chord)?;
        if let Err(err) = self.save() {
            self.bindings = old;
            return Err(err.to_string());
        }
        Ok(())
    }
    pub fn remove_last(&mut self, cmd: Command) -> Result<(), String> {
        if self.bindings(cmd).is_empty() {
            return Err("Aucun raccourci à supprimer".into());
        }
        if self.bindings(cmd).len() == 1 && !cmd.optional() {
            return Err("Une commande doit conserver au moins un raccourci".into());
        }
        let old = self.bindings.clone();
        self.bindings[cmd.id() as usize].pop();
        if let Err(err) = self.save() {
            self.bindings = old;
            return Err(err.to_string());
        }
        Ok(())
    }
    pub fn reset_command(&mut self, cmd: Command) -> io::Result<()> {
        let defaults = defaults_for(cmd);
        if COMMANDS.iter().copied().any(|other| {
            other != cmd
                && cmd.conflicts(other)
                && self
                    .bindings(other)
                    .iter()
                    .any(|chord| defaults.contains(chord))
        }) {
            return Err(io::Error::other(
                "Un raccourci par défaut est déjà utilisé par une autre commande.",
            ));
        }
        let old = self.bindings.clone();
        self.bindings[cmd.id() as usize] = defaults;
        if let Err(err) = self.save() {
            self.bindings = old;
            return Err(err);
        }
        Ok(())
    }
    pub fn set(&mut self, cmd: Command, chord: Chord) -> Result<(), String> {
        let old = self.bindings.clone();
        self.set_without_save(cmd, chord)?;
        if let Err(err) = self.save() {
            self.bindings = old;
            return Err(err.to_string());
        }
        Ok(())
    }
    pub fn reset(&mut self) -> io::Result<()> {
        let old = self.bindings.clone();
        self.bindings = COMMANDS.iter().map(|&c| defaults_for(c)).collect();
        if let Err(err) = self.save() {
            self.bindings = old;
            return Err(err);
        }
        Ok(())
    }
    fn save(&mut self) -> io::Result<()> {
        self.snapshot.replace(&self.path, 8192, |f| {
            writeln!(f, "{HEADER}")?;
            for (i, bindings) in self.bindings.iter().enumerate() {
                write!(f, "{i}\t")?;
                for (index, b) in bindings.iter().enumerate() {
                    if index > 0 {
                        write!(f, ";")?;
                    }
                    write!(f, "{},{},{},{}", b.key, b.ctrl, b.alt, b.shift)?;
                }
                writeln!(f)?;
            }
            Ok(())
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audit_regression_shortcut_reassignment_roundtrip_and_reset() {
        let dir =
            std::env::temp_dir().join(format!("osynth-audit-key-reassign-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("shortcuts.tsv");
        let mut store = Store::load(path.clone());
        store.set(Command::Metronome, chord("k", true)).unwrap();
        store.set(Command::Pause, chord("m", false)).unwrap();
        let mut loaded = Store::load(path.clone());
        assert_eq!(loaded.matched(&chord("m", false)), Some(Command::Pause));
        assert_eq!(loaded.matched(&chord("k", true)), Some(Command::Metronome));
        assert!(loaded.reset_command(Command::Metronome).is_err());
        assert_eq!(loaded.matched(&chord("k", true)), Some(Command::Metronome));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn chord_labels_show_readable_key_names() {
        let chord = |key: &str, ctrl: bool| Chord {
            key: key.into(),
            ctrl,
            alt: false,
            shift: false,
        };
        assert_eq!(chord("space", false).label(), "Espace");
        assert_eq!(chord("return", false).label(), "Entrée");
        assert_eq!(chord("less", false).label(), "<");
        assert_eq!(chord("greater", false).label(), ">");
        assert_eq!(chord("comma", true).label(), "Ctrl+,");
        assert_eq!(chord("period", true).label(), "Ctrl+.");
        assert_eq!(chord("left", false).label(), "←");
        assert_eq!(chord("f7", true).label(), "Ctrl+F7");
        assert_eq!(chord("w", false).label(), "W");
    }
    fn chord(name: &str, ctrl: bool) -> Chord {
        Chord {
            key: name.into(),
            ctrl,
            alt: false,
            shift: false,
        }
    }
    #[test]
    fn audit_regression_shortcut_conflict() {
        let dir =
            std::env::temp_dir().join(format!("osynth-audit-shortcuts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("shortcuts.tsv");
        let mut a = Store::load(path.clone());
        let mut b = Store::load(path.clone());
        a.set(Command::Metronome, chord("k", true)).unwrap();
        assert!(b.reset().is_err());
        assert_eq!(
            Store::load(path).matched(&chord("k", true)),
            Some(Command::Metronome)
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn custom_shortcuts_are_saved_and_reload_without_conflicts() {
        let dir = std::env::temp_dir().join(format!("osynth-keys-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut keys = Store::load(dir.join("shortcuts.tsv"));
        assert_eq!(keys.matched(&chord("m", false)), Some(Command::Metronome));
        assert!(keys.set(Command::Metronome, chord("f7", true)).is_err());
        assert!(keys.set(Command::Metronome, chord("q", false)).is_err());
        assert!(keys.set(Command::Metronome, chord("r", true)).is_err());
        assert!(keys.set(Command::Metronome, chord("f11", true)).is_err());
        assert!(
            keys.set(
                Command::Metronome,
                Chord {
                    alt: true,
                    ..chord("return", false)
                }
            )
            .is_err()
        );
        keys.set(Command::Metronome, chord("k", true)).unwrap();
        assert!(keys.is_old_key_remapped(&chord("m", false)));
        assert_eq!(
            Store::load(dir.join("shortcuts.tsv")).matched(&chord("k", true)),
            Some(Command::Metronome)
        );
        assert_eq!(
            Store::load(dir.join("shortcuts.tsv")).matched(&chord("f3", true)),
            Some(Command::Accompaniment),
            "the appended command must persist"
        );
        keys.reset().unwrap();
        assert_eq!(keys.matched(&chord("m", false)), Some(Command::Metronome));
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn shift_chords_remain_distinct_and_old_shifted_commands_still_work() {
        let dir = std::env::temp_dir().join(format!("osynth-shiftkeys-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut store = Store::load(dir.join("shortcuts.tsv"));
        let mut shifted = chord("k", true);
        shifted.shift = true;
        store.set(Command::Metronome, shifted.clone()).unwrap();
        assert_eq!(store.matched(&shifted), Some(Command::Metronome));
        assert_eq!(store.matched(&chord("k", true)), None);
        assert!(store.is_old_key_remapped(&chord("m", false)));
        assert_eq!(
            store.matched(&Chord {
                shift: true,
                ..chord("l", false)
            }),
            Some(Command::Loop)
        );
        assert_eq!(
            Store::load(dir.join("shortcuts.tsv")).key(Command::Metronome),
            &shifted
        );
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn corrupt_configuration_never_disables_the_default_bindings() {
        let dir = std::env::temp_dir().join(format!("osynth-invalidkeys-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keys");
        fs::write(&path, "OSKEYS2\n5\tm\tfalse\tfalse\tfalse\n").unwrap();
        assert_eq!(
            Store::load(path).matched(&chord("m", false)),
            Some(Command::Metronome)
        );
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn old_default_profile_and_hand_bindings_migrate_without_losing_custom_keys() {
        let dir = std::env::temp_dir().join(format!("osynth-keys-migrate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shortcuts.tsv");
        fs::write(
            &path,
            "OSKEYS1\n0\tspace\tfalse\tfalse\tfalse\n1\tf1\tfalse\tfalse\tfalse\n2\tw\ttrue\tfalse\tfalse\n3\tf7\tfalse\tfalse\tfalse\n4\tl\tfalse\tfalse\tfalse\n5\tm\tfalse\tfalse\tfalse\n6\tf12\tfalse\tfalse\tfalse\n7\tf10\tfalse\tfalse\tfalse\n8\tf4\tfalse\tfalse\tfalse\n",
        ).unwrap();
        let store = Store::load(path);
        assert_eq!(
            store.key(Command::Hand),
            &Chord {
                key: "f1".into(),
                ctrl: true,
                alt: false,
                shift: false
            }
        );
        assert_eq!(
            store.key(Command::Profile),
            &Chord {
                key: "f4".into(),
                ctrl: true,
                alt: false,
                shift: false
            }
        );
        assert_eq!(
            store.key(Command::Rhythm),
            &Chord::default_for(Command::Rhythm),
            "the legacy F7 rhythm default must migrate to Ctrl+F7"
        );
        assert_eq!(
            store.key(Command::Pause),
            &Chord::default_for(Command::Pause)
        );
        assert_eq!(
            store.key(Command::Learn),
            &Chord {
                key: "w".into(),
                ctrl: true,
                alt: false,
                shift: false
            },
            "custom bindings must survive the legacy-version migration"
        );
        assert_eq!(
            store.key(Command::Bookmark),
            &Chord::default_for(Command::Bookmark),
            "legacy F12 default must migrate to the documented question-mark key"
        );
        assert_eq!(
            store.key(Command::Bookmark),
            &Chord::default_for(Command::Bookmark)
        );
        assert_eq!(
            store.matched(
                &Chord::from_event(gdk::Key::question, gdk::ModifierType::SHIFT_MASK).unwrap()
            ),
            Some(Command::Bookmark)
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn question_mark_is_the_visible_bookmark_default_and_can_be_remapped() {
        let dir = std::env::temp_dir().join(format!("osynth-question-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut store = Store::load(dir.join("shortcuts.tsv"));
        let default = Chord::from_event(gdk::Key::question, gdk::ModifierType::SHIFT_MASK).unwrap();
        assert_eq!(default.label(), "?");
        assert_eq!(store.matched(&default), Some(Command::Bookmark));
        store.set(Command::Bookmark, chord("b", true)).unwrap();
        let loaded = Store::load(dir.join("shortcuts.tsv"));
        assert_eq!(loaded.matched(&chord("b", true)), Some(Command::Bookmark));
        assert_eq!(loaded.matched(&default), None);
        assert!(loaded.is_old_key_remapped(&default));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn accompaniment_uses_ctrl_f3_while_original_f3_controls_notation_size() {
        let store = Store::load(
            std::env::temp_dir().join(format!("osynth-accompaniment-keys-{}", std::process::id())),
        );
        assert_eq!(
            store.key(Command::Accompaniment),
            &Chord {
                key: "f3".into(),
                ctrl: true,
                alt: false,
                shift: false,
            }
        );
        assert_eq!(
            store.matched(&chord("f3", false)),
            Some(Command::NotationSize)
        );
        assert_eq!(
            store.matched(&chord("f3", true)),
            Some(Command::Accompaniment)
        );
    }

    #[test]
    fn previous_rhythm_f7_binding_migrates_to_ctrl_f7_and_f7_is_logging() {
        let dir = std::env::temp_dir().join(format!("osynth-rhythm-f7-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shortcuts.tsv");
        fs::write(
            &path,
            "OSKEYS2\n3\tf7\tfalse\tfalse\tfalse\n2\tw\ttrue\tfalse\tfalse\n",
        )
        .unwrap();
        let mut store = Store::load(path.clone());
        assert_eq!(
            store.key(Command::Rhythm),
            &Chord::default_for(Command::Rhythm)
        );
        assert_eq!(store.key(Command::Learn), &chord("w", true));
        assert_eq!(
            store.matched(&chord("f7", false)),
            Some(Command::FullLogging)
        );
        assert_eq!(store.matched(&chord("f7", true)), Some(Command::Rhythm));
        store.set(Command::Rhythm, chord("k", true)).unwrap();
        assert_eq!(Store::load(path).key(Command::Rhythm), &chord("k", true));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn previous_v2_f12_bookmark_default_migrates_but_custom_bindings_do_not() {
        let dir = std::env::temp_dir().join(format!("osynth-v2-keys-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shortcuts.tsv");
        fs::write(
            &path,
            "OSKEYS2\n6\tf12\tfalse\tfalse\tfalse\n2\tw\ttrue\tfalse\tfalse\n",
        )
        .unwrap();
        let store = Store::load(path);
        assert_eq!(
            store.key(Command::Bookmark),
            &Chord::default_for(Command::Bookmark)
        );
        assert_eq!(
            store.key(Command::Learn),
            &Chord {
                key: "w".into(),
                ctrl: true,
                alt: false,
                shift: false
            }
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn fullscreen_keeps_both_original_defaults_and_allows_custom_bindings() {
        let dir = std::env::temp_dir().join(format!("osynth-fullscreen-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("shortcuts.tsv");
        let mut store = Store::load(path.clone());
        assert_eq!(store.bindings(Command::Fullscreen).len(), 2);
        assert_eq!(
            store.matched(&chord("f11", false)),
            Some(Command::Fullscreen)
        );
        assert_eq!(
            store.matched(&Chord {
                key: "return".into(),
                ctrl: false,
                alt: true,
                shift: false
            }),
            Some(Command::Fullscreen)
        );
        store.add(Command::Fullscreen, chord("k", true)).unwrap();
        let loaded = Store::load(path.clone());
        assert_eq!(loaded.bindings(Command::Fullscreen).len(), 3);
        assert_eq!(loaded.matched(&chord("k", true)), Some(Command::Fullscreen));
        assert!(store.add(Command::Pause, chord("f11", false)).is_err());
        store.reset_command(Command::Fullscreen).unwrap();
        assert_eq!(
            store.bindings(Command::Fullscreen),
            defaults_for(Command::Fullscreen)
        );
        store.add(Command::Fullscreen, chord("k", true)).unwrap();
        store.remove_last(Command::Fullscreen).unwrap();
        store.remove_last(Command::Fullscreen).unwrap();
        assert!(store.remove_last(Command::Fullscreen).is_err());
        assert_eq!(store.bindings(Command::Fullscreen).len(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn oskeys2_single_bindings_migrate_to_oskeys3_without_losing_custom_values() {
        let dir = std::env::temp_dir().join(format!("osynth-v2-multi-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shortcuts.tsv");
        fs::write(&path, "OSKEYS2\n5\tk\ttrue\tfalse\tfalse\n").unwrap();
        let mut store = Store::load(path.clone());
        assert_eq!(store.key(Command::Metronome), &chord("k", true));
        assert_eq!(store.bindings(Command::Fullscreen).len(), 2);
        store.add(Command::Metronome, chord("u", true)).unwrap();
        assert!(fs::read_to_string(path).unwrap().starts_with("OSKEYS4\n"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn original_playback_display_bindings_are_configurable() {
        let dir = std::env::temp_dir().join(format!("osynth-original-keys-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut store = Store::load(dir.join("shortcuts.tsv"));
        for (key, command) in [
            ("f1", Command::Help),
            ("f2", Command::SheetMusic),
            ("f3", Command::NotationSize),
            ("f4", Command::MeasureLines),
            ("f5", Command::HideNotes),
            ("f6", Command::Fps),
        ] {
            assert_eq!(store.matched(&chord(key, false)), Some(command));
        }
        store.set(Command::Help, chord("h", true)).unwrap();
        assert_eq!(store.matched(&chord("h", true)), Some(Command::Help));
        assert!(store.is_old_key_remapped(&chord("f1", false)));
        assert_eq!(COMMANDS.len(), 64);
        assert!(store.bindings(Command::CyclePlayerChannel).is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn expanded_navigation_shortcuts_migrate_and_keep_unique_defaults() {
        let dir =
            std::env::temp_dir().join(format!("osyn-expanded-shortcuts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keys");
        fs::write(&path, "OSKEYS4\n5\tk,true,false,false\n22\t\n").unwrap();
        let mut store = Store::load(path.clone());
        assert_eq!(store.matched(&chord("k", true)), Some(Command::Metronome));
        for (cmd, key, ctrl) in [
            (Command::StepBackward, "left", false),
            (Command::StepForward, "right", false),
            (Command::SpeedDown, "down", false),
            (Command::SpeedUp, "up", false),
            (Command::SpeedDownSmall, "down", true),
            (Command::SpeedUpSmall, "up", true),
            (Command::PreviousBookmark, "comma", false),
            (Command::NextBookmark, "period", false),
            (Command::JumpStart, "1", false),
            (Command::JumpBookmark1, "2", false),
            (Command::JumpBookmark2, "3", false),
            (Command::JumpBookmark3, "4", false),
            (Command::JumpBookmark4, "5", false),
            (Command::JumpBookmark5, "6", false),
            (Command::JumpBookmark6, "7", false),
            (Command::JumpBookmark7, "8", false),
            (Command::JumpBookmark8, "9", false),
            (Command::JumpBookmark9, "0", false),
            (Command::RestartLoop, "backspace", false),
            (Command::CompressFalling, "page_down", false),
            (Command::StretchFalling, "page_up", false),
        ] {
            assert_eq!(store.matched(&chord(key, ctrl)), Some(cmd));
        }
        for (i, cmd) in COMMANDS
            .into_iter()
            .filter(|c| c.bookmark_index().is_some())
            .enumerate()
        {
            assert_eq!(cmd.bookmark_index(), Some(i));
        }
        assert!(store.bindings(Command::ResetFalling).is_empty());
        store
            .set(Command::StepForward, chord("k", false))
            .unwrap_err();
        store.set(Command::StepForward, chord("j", true)).unwrap();
        store.add(Command::ResetFalling, chord("h", true)).unwrap();
        let mut loaded = Store::load(path.clone());
        assert_eq!(
            loaded.matched(&chord("j", true)),
            Some(Command::StepForward)
        );
        assert!(loaded.is_old_key_remapped(&chord("right", false)));
        assert_eq!(
            loaded.matched(&chord("h", true)),
            Some(Command::ResetFalling)
        );
        loaded.remove_last(Command::ResetFalling).unwrap();
        assert!(Store::load(path).bindings(Command::ResetFalling).is_empty());
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn finger_scope_and_mmc_bindings_roundtrip_without_global_collisions() {
        let dir =
            std::env::temp_dir().join(format!("osyn-scoped-shortcuts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keys");
        let mut s = Store::load(path.clone());
        assert_eq!(s.matched(&chord("2", false)), Some(Command::JumpBookmark1));
        assert_eq!(
            s.matched_scope(&chord("2", false), true),
            Some(Command::FingerL2)
        );
        assert_eq!(
            s.matched_scope(
                &Chord {
                    shift: true,
                    ..chord("exclam", false)
                },
                true
            ),
            Some(Command::FingerR1)
        );
        assert_eq!(s.matched(&chord("mmc_play", false)), Some(Command::Pause));
        assert_eq!(
            s.matched(&chord("mmc_record", false)),
            Some(Command::Record)
        );
        assert_eq!(
            s.matched(&chord("audio_next", false)),
            Some(Command::StepForward)
        );
        assert!(s.set(Command::FingerL2, chord("1", false)).is_err());
        assert!(s.set(Command::FingerL2, chord("f11", false)).is_err());
        s.set(Command::FingerL2, chord("k", true)).unwrap();
        s.set(Command::JumpBookmark1, chord("k", true)).unwrap();
        let mut loaded = Store::load(path.clone());
        assert_eq!(
            loaded.matched_scope(&chord("k", true), true),
            Some(Command::FingerL2)
        );
        assert_eq!(
            loaded.matched(&chord("k", true)),
            Some(Command::JumpBookmark1)
        );
        assert!(loaded.is_old_key_remapped_scope(&chord("2", false), true));
        loaded.reset_command(Command::FingerL2).unwrap();
        assert_eq!(
            loaded.matched_scope(&chord("2", false), true),
            Some(Command::FingerL2)
        );
        loaded
            .set(Command::Record, chord("mmc_record", false))
            .unwrap();
        assert_eq!(
            Store::load(path).matched(&chord("mmc_record", false)),
            Some(Command::Record)
        );
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn optional_player_channel_binding_roundtrips_and_can_be_removed() {
        let dir = std::env::temp_dir().join(format!("osynth-cycle-channel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("shortcuts.tsv");
        let mut store = Store::load(path.clone());
        let action = Command::CyclePlayerChannel;
        assert_eq!(action.id(), 22);
        assert!(store.bindings(action).is_empty());
        assert!(store.remove_last(action).is_err());
        store.add(action, chord("k", true)).unwrap();
        let mut loaded = Store::load(path.clone());
        assert_eq!(loaded.matched(&chord("k", true)), Some(action));
        loaded.remove_last(action).unwrap();
        let mut loaded = Store::load(path.clone());
        assert!(loaded.bindings(action).is_empty());
        loaded.add(action, chord("k", true)).unwrap();
        loaded.reset_command(action).unwrap();
        assert!(Store::load(path).bindings(action).is_empty());
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn oskeys2_custom_original_function_key_survives_new_default_commands() {
        let dir = std::env::temp_dir().join(format!("osynth-v2-fkey-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shortcuts.tsv");
        fs::write(
            &path,
            "OSKEYS2\n1\tf1\tfalse\tfalse\tfalse\n2\tf1\ttrue\ttrue\tfalse\n",
        )
        .unwrap();
        let store = Store::load(path);
        assert_eq!(store.key(Command::Hand), &chord("f1", false));
        assert_eq!(
            store.key(Command::Learn),
            &Chord {
                key: "f1".into(),
                ctrl: true,
                alt: true,
                shift: false
            }
        );
        assert_eq!(
            store.key(Command::Help),
            &Chord {
                key: "f1".into(),
                ctrl: true,
                alt: false,
                shift: true
            },
            "the new help default yields to both established user bindings"
        );
        assert_eq!(store.matched(&chord("f1", false)), Some(Command::Hand));
        let _ = fs::remove_dir_all(dir);
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Application screen and action identifiers.

use std::path::PathBuf;

#[derive(Copy, Clone, PartialEq, Eq)]
pub(crate) enum Screen {
    Home,
    Library,
    Folders,
    FolderHelp,
    RecycleConfirm,
    SongSetup,
    Benchmark,
    PartSetup,
    TimbreSetup,
    SplitSetup,
    Play,
    Settings,
    Profiles,
    ProfileDeleteConfirm,
    MidiOutputs,
    KeyLights,
    Shortcuts,
}
/// Region of a settings row hit by a click. Keyboard navigation uses Whole and explicitly requests
/// Plus to change a value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsRowZone {
    Whole,
    Minus,
    Plus,
}
pub(crate) enum Action {
    None,
    OpenFile,
    SaveRecording,
    AddProfile,
    ChooseFolder,
    TrashSong(PathBuf),
    ChooseSoundfont,
    CinemaMedia,
    CinemaEffects,
    TestAudio,
    ToggleFullscreen,
    ResizeWindow(i32, i32),
    OpenFreeScore,
    Compose,
    FreeScoreHelp,
    FreeScoreCommand(crate::free_score_ui::ScoreCommand),
    Quit,
}

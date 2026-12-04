# Synthesis 2026.12.4

Initial release of the experimental native Linux piano player and practice application.

- MIDI, Karaoke, MusicXML and MXL playback and personal music library.
- Melody, rhythm and recital exercises, falling notes and sheet music.
- Free play, MIDI recording and score editing.
- ALSA MIDI input/output and FluidSynth audio synthesis at 48 kHz with seventh-order interpolation and FluidR3 GM as the default SoundFont.
- Optional Vulkan visual effects and experimental retro music transcription.
- Integrated Rust GSF/miniGSF selector without an external emulator.

The application includes embedded illustrations, translations, layouts, shaders
and the Bravura music font. Use your own music or the built-in free-play mode.
See README.md and ARCHITECTURE.md for features, limitations and validation.

## Downloads

- Debian package: synthesis_2026.12.4_amd64.deb.
- AppImage: Synthesis-2026.12.4-x86_64.AppImage.
- Source archive: corresponding Synthesis project sources.
- Cargo sources: verified registry archives for the locked Rust dependencies.
- AppImage runtime sources: corresponding source packages for bundled libraries
  and data.

The AppImage targets x86-64 glibc 2.41 or later, built on Debian 13 Trixie.
The project is licensed under AGPL-3.0-only; third-party components retain
their licenses and attribution notices. See INSTALL.md, RELEASE.md,
THIRD-PARTY.md and SHA256SUMS.

Configuration and local file selection are integrated into the main window. Selected library rows retain their visible titles.

Adjustment icons are geometrically centered. The metronome has an explicit on/off switch independent of volume and is initially disabled, including when migrating legacy preferences.

The track split editor uses shared responsive controls, a pitch-aligned preview and a bounded time cursor. Free-score entry shares engraving and hit geometry, preserves explicit staff choices and empty draft settings, and isolates document undo histories. Capture count-ins follow the selected measure; exports no longer mark the native document saved.

The free-score editor separates mouse insertion, selection/editing and explicit step-by-step piano entry. Manual note values remain single written notes; barline conflicts are refused instead of creating implicit ties. Keyboard repeat cannot duplicate edits, and changing the insertion duration does not modify existing chords. The larger score area includes a pointer preview and contextual instructions.

The score editor preserves remaining time at barlines, removes orphaned ties after edits, separates chromatic note heads across voices, previews keyboard entry and cancels interrupted step entry on MIDI disconnection.

The score editor adds a right-click context menu, multi-note selection by Ctrl-click, Shift-click, rectangle and Ctrl+A, atomic grouped editing and clipboard operations. The import dialog handles unsaved changes explicitly, and MIDI/MusicXML imports remain unsaved native documents. F1 opens a scrollable in-window guide and notation glossary.

The editor includes a dedicated eraser, pointer highlighting in the context menu, named native saves and MIDI/MusicXML exports, and a separate Management panel with confirmed destructive actions. Editor labels, feedback, file dialogs and the in-window help use the 15-language interface catalog.

Playback menus no longer overlap the free-play track counter and can be closed by clicking their own toolbar icons. The score editor remembers its last open directory, accepts the library retro formats, and offers contextual guidance with applicable corrective settings after a rejected edit.

The score editor preserves imported MIDI tracks and original timing, provides independent part selection, mute and solo controls, exact-note editing and original/edited/notation playback. Native documents retain source performances and edits. MIDI exports preserve source events, and MusicXML exports the notation of all parts. Imported notation expands to 4,096 measures where needed.

The editor now includes MIDI volume, pan and GM instrument mixing, exact channel-event automation, and isolation of a shared melodic track on an unused MIDI channel. Mute and solo update the running MIDI audition without restarting the transport. Source note timings, unrelated controller events and the original reference are retained. The controls use the 15-language interface catalog.

The Tracks panel uses a wider responsive layout with separate track cards, fully wrapped labels, a fixed global toolbar and vertical-only scrolling. Its layout is tested at three window sizes in all 15 interface languages.

Compact in-window dialogs now measure their translated content at the available width and expand vertically before scrolling. The unsaved-score confirmation is tested with all three actions visible at three viewport sizes in every interface language.

The score editor's header now controls its own tempo, audition, metronome and tracks, independently of the free-play recorder. Exact MIDI note edits preserve other tracks' written notation and match overlapping source attacks more accurately. Native document associations survive draft restoration, with external file changes protected against overwrites. Unchanged exact-note edits do not create undo entries.

Melody, rhythm and recital modes preserve their distinct transport and scoring
rules. Native melody practice waits for the selected notes and offers a strict
held-key check, enabled by default. Practice loops support a two-second default
delay and a configurable error limit of up to 30.

Falling-note leading edges, including very short notes, reach the visible strike
line at the scheduled MIDI attack. Measure markers use the same projection.
Actual sound-device and streaming latency depends on the output path.

MXL import now uses an updated ZIP reader with strict header consistency
and regular-file checks. The locked Rust dependencies were audited using
RustSec. See [SECURITY.md](SECURITY.md) for the dated audit scope. The
README now documents retro transcription, platform compatibility and local
MCP automation.

The declared Rust 1.88 minimum was checked with Rust 1.88.0 across all
targets, with all features and without default features. The release
qualification uses the Debian 13 build environment.

# Synthesis

**Experimental proof of concept for Linux**

Synthesis is a native Linux application for piano practice, MIDI playback, score editing and exploration of digital and retro game music. It is written in Rust using GTK4, Cairo and optional Vulkan effects. It is an independent, unofficial project with no affiliation with any commercial software publisher. It is provided for experimental use, without a guarantee of complete compatibility.

![Synthesis piano practice interface](screenshot.png)

[Download the latest release](https://github.com/Tikilou/Synthesis/releases/latest) | [Build and install](INSTALL.md) | [Architecture](ARCHITECTURE.md) | [Retro transcription](retro-midi/README.md) | [Local automation](MCP.md)

## Features

- MIDI and Karaoke playback, MusicXML and MXL import, personal music library and previews.
- Melody and rhythm practice, recital mode, sheet music and animated notes.
- Free play, MIDI recording and export, and a sheet music editor.
- A built-in composer: a small neural network writes a melody and its band in 16 styles; the piece is added to the library.
- ALSA MIDI connectivity, FluidSynth audio synthesis, and per-instrument and per-song settings.
- GTK4/Cairo rendering and optional Vulkan visual effects.
- Experimental transcription of retro music formats: NSF, NSFe, GBS, SPC, VGM, VGZ, GSF and miniGSF.
- Multilingual interface with simple and advanced settings.

## Practice controls

Melody exercises wait for the required notes. With **Strict melody** enabled
in the Learning settings (the default), a held incorrect key also freezes the
native melody transport until it is released. Rhythm and recital exercises
continue at the selected tempo; recital uses the original tempo and locks
transport controls. Practice loop settings provide a delay of 0 to 8 seconds
(default: 2) and an optional restart threshold of 1 to 30 errors (0 disables
error-triggered restarts).

## Retro music transcription

Convert supported retro music files into playable MIDI events, open them in
the library for piano practice, or import them into the score editor to
inspect, edit and export the reconstructed performance.

| System or format family | Input extensions |
|---|---|
| NES | NSF, NSFe |
| Game Boy | GBS |
| Super Nintendo | SPC |
| Game Boy Advance | GSF, miniGSF |
| Supported VGM sound chips | VGM, VGZ |

The independent [retro-midi](retro-midi/README.md) Rust library provides
bounded conversion to Standard MIDI Files without GTK4, ALSA or Vulkan.
It reconstructs musical events from supported formats and emulated sound
hardware, rather than performing acoustic recognition. Timbres, effects,
percussion and expressive nuances can differ from the original hardware.
GSF and miniGSF support recognized MP2K drivers only.

For an offline conversion from the source checkout:

```sh
cargo run --locked -p retro-midi --example transcribe -- music.spc output.mid 60
```

The example refuses to overwrite an existing output file. See the library
documentation for subsongs, duration limits and API usage.

## Local automation

Synthesis includes an optional stdio Model Context Protocol (MCP) interface
for local clients, state inspection, application control and reproducible
render captures. It is enabled explicitly with `--mcp`, not by opening a
network listener. See [MCP.md](MCP.md) for the supported protocol, example
requests and isolation requirements. It is an automation interface, not a
built-in AI piano teacher.

## Free-score editing

In Free Play, show the score with F2. Use **Insert** to choose a rhythmic
value and click the staff, **Select** to modify an existing note, or
**Step-by-step piano** to enter a note or chord with the piano keyboard,
computer keyboard or MIDI controller. A chord is committed when all its
keys are released. Existing notes are not replaced implicitly. Use **Eraser**
(Ctrl+Shift+E) to delete the exact note under the pointer with a left click.
Escape returns to Insert mode. Rests are generated from unoccupied time.

- F1 opens the in-window help and musical glossary.
- Right-click opens the score context menu, which highlights the available
  command under the pointer. Ctrl-click adds/removes notes;
  Shift-click selects a time range, and dragging in Select mode selects a rectangle.
- Ctrl+A selects all notes. Ctrl+C/X/V copy, cut and paste relative to the cursor;
  conflicts are rejected atomically. Delete removes the selection in one undoable operation.
- Tab switches between insertion and selection.
- In insertion mode, Up/Down choose pitch, Left/Right move time, Enter
  inserts and advances, and Shift+Enter adds a note at the current onset.
- In selection mode, click an existing note to select it. Up/Down change
  its pitch, Shift+Up/Down move by a semitone, Delete removes the note,
  and rhythmic-value buttons change the selected chord's duration.
- Ctrl+Z and Ctrl+Y undo and redo. Use the Files panel to save a native
  score or export MIDI or MusicXML with a chosen filename and destination.
  Existing unrelated files are never overwritten. The Management panel separates
  Clear all and Discard changes from file commands and requires confirmation.
  Ctrl+O and dropping a MIDI/MusicXML/native or supported retro music
  file on the editor open an editable document. Dirty documents prompt to save,
  continue without saving, or cancel. An unsuccessful import leaves the score intact.

The Tracks panel selects the part to edit and provides Sound, Solo and
All tracks controls. Its responsive, wide in-window modal uses individually
spaced track cards, wrapped labels and a single vertical scrolling area;
All tracks and Close remain visible while scrolling. These listening controls do not delete notes or exclude
them from exports. Exact notes edits the individual source events, including
events not represented on the staff, with start time, duration, pitch and
velocity. Playback can use the edited MIDI performance (automatic), the
original performance, or the notation of the selected part. Unmodified
source events keep their original MIDI timing and commands.

Native saves retain source data, edits and mute settings. MIDI export retains
all tracks and their exact events, whereas MusicXML exports the written
notation of all parts. Written notation can quantize timings and omit events
that cannot be engraved; the exact-note editor retains access to them.
Imported scores support up to 256 track/channel parts, 2 MiB of source MIDI,
four engraved voices per part and 4,096 measures. The exact MIDI editing
path does not support SMPTE timing or independent format-2 sequences.
Mute and Solo replace the audible MIDI projection without restarting the
transport. Held voices are reconstructed at the current position; this
is not a gapless audio-mixing guarantee. The notation-only mode auditions
the selected part, and switching that part stops the notation audition.

Mix opens volume (CC7), pan (CC10) and GM instrument settings. Explicitly
checked settings replace the corresponding channel automation throughout
the piece. MIDI automation edits individual controller, program, pitch
bend, polyphonic pressure and channel pressure events at native tick
precision. Other channel events, notes and raw metadata are preserved.
Shared channels are identified; the selected melodic part can be isolated
on an unused MIDI channel, with its source controllers duplicated in
order. A free channel is required, and General MIDI percussion remains
on channel 10. The reference performance is retained for comparison.
Global instrument, expression and MIDI output permissions still apply to
audition, not to exported source data. SysEx and arbitrary system messages
are retained but are not edited by the channel automation panel.

Unoccupied time is engraved as rests. Manual notes must fit within a
measure and not overlap another chord of the same voice; use explicit
ties for longer notes that cross a barline. The draft is retained when
the editor is closed. Piano entry is deliberately disarmed when opening
the editor again.

In the free-score editor, Open remembers the last successfully opened directory. Retro game music uses the same Rust transcription worker and subsong selection as the library, then imports the resulting MIDI into the editable score. Existing score changes are protected during transcription. A blocked insertion explains whether the note crosses a barline, overlaps its voice, or requires the chord duration; valid corrective settings can be applied directly from the guidance dialog.

## Installation

See the [releases](https://github.com/Tikilou/Synthesis/releases) for the Debian package, x86-64 AppImage and source archive. The AppImage bundles GTK4, FluidSynth, the free FluidR3 GM SoundFont and other application libraries. It targets x86-64 glibc-based Linux desktops with glibc 2.41 or later (Debian 13 Trixie ABI baseline).

See [INSTALL.md](INSTALL.md) for dependencies and build instructions. All resources needed by the interface and built-in features are provided by the project: SVG illustrations, Vulkan shaders, layouts, color palettes, translations, the free Bravura music font and rhythm patterns generated in Rust. These resources are embedded in the executable at build time.

No commercial software, external resource bundle or music collection is required. For the Debian package, standard Linux libraries and a free General MIDI soundfont are installed through the distribution's package manager. The AppImage bundles these application dependencies; the host supplies the kernel, glibc, basic C/C++ runtime and graphics driver interfaces. Use your own music or free play mode to practice.

The application and its retro transcription engines are compiled from Rust.
GTK4, Cairo, ALSA, FluidSynth, FreeType and other system libraries remain
external dependencies. Vulkan shaders are shipped as SPIR-V data; the
GSF selector interprets a small freely licensed guest BIOS image. Optional
video and camera import use an external FFmpeg executable.

### Platform compatibility

| Environment | Distribution |
|---|---|
| Debian 13, x86-64 | Native DEB and AppImage |
| Fedora 43, x86-64 | AppImage tested in an isolated userspace |
| Other x86-64 Linux systems with glibc 2.41 or later | AppImage, subject to host graphics and audio compatibility |
| Older glibc-based systems | Not supported by the published AppImage; native source builds are not qualified |

The AppImage supports direct FUSE mounting and extraction-based execution.
The Debian package resolves native system dependencies. No universal Linux
compatibility or qualification of all drivers is implied.

## Validation

The source checkout provides `make check` (formatting, compilation, tests,
strict Clippy and source-tree checks) and `make check-ui` (isolated GTK
recipes). Release qualification also exercises the packaged binaries.
See [ARCHITECTURE.md](ARCHITECTURE.md) and [RELEASE.md](RELEASE.md).

A dependency audit using RustSec is recorded with its database revision in
the [security notes](SECURITY.md). This covers the locked Rust dependencies, not
every system library, driver or possible security defect.

## Status and limitations

Synthesis is a proof of concept, not a commercial product or a guaranteed replacement for another application. Screen reader accessibility remains incomplete. The project includes catalogs for 15 languages, with English or French fallback where translations are unavailable. Performance depends on the graphics driver and compositor. Physical MIDI devices, audio configurations and supported file formats have not been exhaustively tested.

## Versioning

Synthesis uses calendar versions in the form `YYYY.M.D`, based on the
release date in Europe/Paris. For example, `2026.12.3` denotes 3 December
2026. The month and day have no leading zeros, as required by Cargo.
There is one public release per calendar day; local builds include a
separate build timestamp and profile. Both workspace crates share a version.

## Architecture

See [ARCHITECTURE.md](ARCHITECTURE.md) for the application and engine boundaries, threading model and validation workflow.

## Contribution policy

This repository is intended for sharing source code. Development is managed exclusively by the maintainer. External contributions, patches, pull requests and merge requests are not accepted.
This policy does not restrict the rights granted by the AGPL v3, including the right to modify the software, create independent forks and redistribute them in accordance with the license.

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

The project's original code is licensed under the **GNU Affero General Public License, version 3 only (AGPL-3.0-only)**. See [LICENSE](LICENSE). Third-party components retain their respective licenses, as documented in [THIRD-PARTY.md](THIRD-PARTY.md). This license does not alter the rights applicable to separately supplied resources.

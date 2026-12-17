# Synthesis architecture

Synthesis is a native Rust application. The executable is a small entry
point, and src/lib.rs composes the internal modules and exposes run().
The retro-midi workspace crate is a separate format decoder. Internal
modules are not a stable external Rust API.

## Application composition

The src/app directory separates GTK application composition from
domain algorithms. bootstrap.rs owns window setup, controller registration,
frame callbacks and service startup. Each drag family registers its own
callbacks on the shared primary-button gesture, preserving callback order.
initialization.rs assembles the application state. State remains the
coordinator for cross-cutting operations on the GTK main thread.

| Area | Main modules |
| --- | --- |
| Navigation and user actions | navigation, actions, pointer, keyboard_input, keyboard_navigation |
| Startup and lifecycle | bootstrap, initialization, lifecycle, paths |
| Library | library_model, library_query, library_view, loading |
| Playback | transport, transport_controls, playback_view, loop_controls |
| Practice and results | practice, practice_overlay, score_results, song_setup_controller |
| Rendering | rendering, theme, graphics, typography, keyboard_geometry, keyboard_rendering, caption |
| Instrument and input settings | part_controls, audio_settings, midi_connections, midi_events, manual_input, settings, fingering_controller |
| Free play | free_session and existing free_play / free_score modules |
| Automation | mcp_commands and the MCP transport module |

State aggregates typed components including visual layout, render caches,
settings navigation, library and library feedback, profiles, instrument
editing, practice, free play and rhythm, transport clock, loop control,
fingering, audio and MIDI input/output. Component constructors are kept
with their owners. Library view computation and asynchronous result
publication are owned by LibraryState. State still coordinates actions
that span components; some fields remain crate-visible to the existing
screen adapters and tests.

## Musical engines

- musicxml: bounded compressed archive extraction, score parsing,
  navigation expansion and SMF encoding are separate modules. The root
  coordinates the conversion and shares its intermediate score model.
- midi: the core SMF parser retains event ordering and resource budgets;
  versioned notation metadata and beat/measure grids are separate.
- notation: glyph drawing primitives and measure rendering are separate
  from shared geometry, spelling and staff layout.
- free_score_tracks: per-part notation projections and exact MIDI edits
  preserve untouched source events. The source performance and its original
  comparison are shared with undo snapshots; the native document persists
  them. Engraving, source-event editing and listening selection remain distinct.
- free_score_automation: channel events and mix controls use the validated
  raw SMF patcher, with a persistent mapping to original source channels
  when a shared melodic part is isolated. Live audition replacements use
  the audio worker's existing transport-preserving projection protocol.
- parts: instrument assignment operations remain on Assignments, with
  their versioned persistence implementation in a separate module.
- audio: the request API and mailbox remain distinct from the worker
  execution loop. The worker exclusively owns the synthesizer and
  output routing, and is not driven by GTK repaint timing.
- retro-midi: independent conversion and validation of retro formats.
- composer: independent crate, pure computation without GTK or audio. A small
  recurrent neural network (weights in `network.bin`) writes a melody over
  chords in one of 16 styles, an arranger adds bass, accompaniment and
  drums, and `composer::generate` returns a Standard MIDI file for a given
  settings value and seed; the same seed always gives the same file. The
  library's "Composer" dialog (`compose_ui`) runs it on a worker thread and
  saves the file in the library like any imported piece.
- cinema: optional graphics/media rendering remains separate.

Long stateful algorithms in the score parser, score conversion,
measure renderer and audio loop retain their sequential control flow.
They are not split mechanically merely to meet an arbitrary line limit.
Future changes should isolate testable policies where a meaningful
boundary is available, rather than duplicate or reorder state transitions.

## State and threading

GTK widgets and application State belong to the main thread. The audio
worker communicates through a bounded mailbox. MIDI input, library scans,
library indexing and view computation use their existing worker and
publication protocols. Do not introduce blocking I/O on frame callbacks,
share GTK objects with workers, or bypass the audio request and persistence
interfaces. Preserve cancellation, bounded queues, stale-result checks and
the existing transaction semantics.

## Compatibility and validation

The application keeps stable storage identifiers, versioned data formats,
keyboard shortcuts and MCP tool names. Package versions are independent
of persistence schemas.

Run on Debian 13 Trixie with the documented native dependencies:

```sh
make check
```

This checks formatting, all-targets compilation with both feature settings,
the isolated cumulative Rust test suite, strict Clippy and the publishable
source tree. Hardware-dependent ignored tests require their stated
prerequisites and are not represented as ordinary test passes.

Run the structural audit when reviewing module and function boundaries:

```sh
python3 tools/architecture_audit.py src/main.rs src/app/*.rs
```

The audit uses a temporary Rust project with pinned parser dependencies;
its build cache is excluded from the source distribution. It reports
item boundaries and field declarations without editing source files.

See RELEASE.md for the exact-index release build and binary verification.
Package qualification, live graphics and audio hardware measurements
are separate from the unit-test gate. Existing proof-of-concept
limitations remain documented in README.md.

## In-window configuration

Configuration forms and local file pickers are hosted by `src/modal.rs`
in the main application window. The host dims the existing screen, blocks
background pointer and keyboard input, preserves the active palette, and
restores focus on dismissal. Nested pickers disable their parent modal.
Escape cancels the top modal. Application configuration must not create
a separate GTK window or native dialog. The repository check enforces
this construction policy; `make check-ui` exercises the real GTK widgets
in an isolated display. MCP state reports `modal_open` and screenshots
include the overlay; background mutation commands are refused while open.

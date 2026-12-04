# MIDI-Ochre components

Upstream: https://github.com/mikeyvids/midi-ochre
Revision: 6bd1195956091629408221d6dbc7bf0901f81587
License: GPL-3.0-only. See LICENSE.

The Rust files src/driver_cpu.rs and src/console_apu.rs adapt the upstream
music-driver CPU algorithms and register-level transcription model.
They retain the upstream license. The adaptation replaces the JavaScript
execution path with bounded Rust CPU, register and note processing, with
additional validation, cancellation and timing tests (November 2026).
The VGM decoder also uses MIDI-Ochre as a behavioral reference.

Credits: MIDI-Ochre (mikeyvids and contributors). Upstream hardware and
format acknowledgements are available at:
https://github.com/mikeyvids/midi-ochre/blob/6bd1195956091629408221d6dbc7bf0901f81587/ACKNOWLEDGEMENTS.md

The relevant public references include the NESdev community, gbdev and
Pan Docs, Valley Bell and the VGMRips community, and the SN76489
documentation by Maxim at SMS Power. No JavaScript implementation or
browser library is distributed with Synthesis.

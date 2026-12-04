# SPC700 and S-DSP components

The Rust modules spc_smp.rs, spc_dsp.rs and spc_trace.rs are adapted from
Game Music Emu (copyright (C) 2004-2007 Shay Green for the CPU; copyright (C) 2007 Shay Green for the DSP), commit 579fc3b64ae20fe3c1adbd4561c44c9f222136b9.
Upstream source: https://github.com/libgme/game-music-emu

The Rust adaptation replaces the original C++ execution path with bounded
CPU and DSP modules and adds voice-state observation for MIDI transcription
(November 2026). The adapted core retains its LGPL-2.1-or-later license. The complete Rust
source of the adapted implementation and the license text are included.

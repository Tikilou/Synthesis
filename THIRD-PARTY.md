# Third-party components

The original Synthesis code is licensed under AGPL-3.0-only. Third-party files retain their respective licenses, copyrights and attribution notices. The project's main license does not replace the licenses of these files.

| Component | License and provenance |
|---|---|
| SPC700/S-DSP adaptation | Game Music Emu, copyright (C) 2004-2007 Shay Green for the CPU and copyright (C) 2007 Shay Green for the DSP. LGPL-2.1-or-later. See [LICENSE](retro-midi/backend/spc-gme/LICENSE) and [ORIGIN.md](retro-midi/backend/spc-gme/ORIGIN.md). |
| GBA selector and guest BIOS image | Rust adaptation of ARM/GBA behavior and freely licensed HLE image from mGBA 0.10.5, copyright (c) 2013-2018 Jeffrey Pfau, MPL-2.0 on the adapted modules. The image is interpreted as guest ARM instructions by the Rust engine, not linked or compiled as a host executable. See [LICENSE](retro-midi/backend/gba-hle/LICENSE), [ORIGIN.md](retro-midi/backend/gba-hle/ORIGIN.md) and [assembly source](retro-midi/backend/gba-hle/hle-bios.s). |
| MIDI-Ochre adaptation | The Rust CPU and console register transcription modules derive from MIDI-Ochre (mikeyvids and contributors), GPL-3.0-only. See [LICENSE](retro-midi/backend/midi-ochre/LICENSE) and [ORIGIN.md](retro-midi/backend/midi-ochre/ORIGIN.md). |
| Melody network and arranger | The [composer](composer/) crate: the neural network that writes melodies, its weights (`network.bin`), and the arranger that writes the band under them, from ZeroAIComposer by the same author, MIT license. See [LICENSE](composer/LICENSE) and [ORIGIN.md](composer/ORIGIN.md). |
| Bravura | Free music font under OFL-1.1, from the official Steinberg repository. See [LICENSE.txt](assets/fonts/bravura/LICENSE.txt) and [ORIGIN.md](assets/fonts/bravura/ORIGIN.md). |
| Cargo dependencies | Versions are locked in Cargo.lock. Each package retains the license specified in its manifest and notices. See [DEPENDENCIES.md](DEPENDENCIES.md). Both packages include original license and copyright notices from the exact registry archives, verified against Cargo.lock. The release includes the corresponding Cargo source archives. |
| AppImage runtime | Upstream type-2 runtime, MIT license, with its own build dependencies. See [runtime license](packaging/APPIMAGE-RUNTIME-LICENSE) and [source and build information](packaging/APPIMAGE-RUNTIME.md). |
| System and AppImage libraries | The Debian package uses system libraries. The AppImage includes the Trixie application runtime and its exact Debian package manifest, license notices, and a separate corresponding-source archive. Host glibc and graphics interfaces remain external. |
| FluidR3 GM | General MIDI SoundFont by Frank Wen and contributors, MIT license. Distributed as a separate data file in the AppImage. The corresponding Debian source package (Debian packaging GPL-2-or-later) and copyright notice accompany the release. |
| DejaVu fonts | Free fallback text fonts, distributed under their respective font licenses. Corresponding Debian source package and notices accompany the release. |

User-supplied music files are not included in this repository. The embedded Bravura font retains its OFL-1.1 license. The General MIDI soundfont is provided by the Linux distribution for the Debian package, and is bundled as separate data in the AppImage.

The release provides the complete application source tree, verified Cargo registry source archives, and the exact Debian sources for the bundled runtime. These materials are provided for rebuilding and relinking, including with modified LGPL components. Third-party terms continue to apply; distribution must preserve the applicable source, license, attribution and modification rights.

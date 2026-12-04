# GBA guest BIOS image

Upstream mGBA 0.10.5: https://github.com/mgba-emu/mgba/tree/0.10.5

The Rust GBA selector includes the freely licensed HLE BIOS image
(src/gba/hle_bios.rs), copyright (c) 2013-2014 Jeffrey Pfau, MPL-2.0.
It contains guest ARM instructions interpreted by the Rust CPU. No
proprietary BIOS, external GBA library, C helper or native assembly is
compiled or linked by Synthesis. The original corresponding assembly
source (hle-bios.s) is provided for licensing and inspection only.

The related ARM, Thumb, CPU, bus and BIOS Rust modules implement
behavior from the public mGBA ARM and GBA source modules. Preserve their
MPL-2.0 file-level licensing and Jeffrey Pfau attribution. The Rust
adaptation separates CPU and bus state, limits execution to selection of
recognized music drivers, and adds bounded execution and cancellation.

Upstream references: src/arm/arm.c, isa-arm.c, isa-thumb.c and the
corresponding headers; src/gba/bios.c, gba.c, memory.c, io.c, timer.c,
dma.c, video.c and overrides.c. Upstream copyright dates are retained in
the adapted file headers. See LICENSE for the applicable license.

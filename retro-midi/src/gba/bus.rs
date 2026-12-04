// SPDX-License-Identifier: MPL-2.0
// Based on mGBA, copyright (c) 2013-2018 Jeffrey Pfau.
// Rust adaptation, November 2026; see backend/gba-hle/ORIGIN.md and LICENSE.
//! Minimal GBA memory and peripherals for MP2K initialization: HLE BIOS, EWRAM, IWRAM, I/O,
//! palette, VRAM, OAM, ROM, SRAM, video timing, timers, DMA, IRQ, HALT and event scheduling.
//! Follows public mGBA semantics. Reject unmapped address ranges; audio FIFO and sound DMA are not
//! emulated. Save memory is 32 KiB SRAM. Cartridge prefetch and VRAM wait-state simulation are
//! omitted.
use super::{Gba, hle_bios};
use crate::Result;

pub(crate) const EVENT_COUNT: usize = 7;
const EV_IRQ: usize = 0;
const EV_VIDEO: usize = 1;
const EV_TIMER0: usize = 2;
const EV_DMA: usize = 6;
/// Event priorities for simultaneous events.
const PRIORITY: [u8; EVENT_COUNT] = [0, 8, 0x20, 0x21, 0x22, 0x23, 0x40];

pub(crate) const IRQ_VBLANK: u32 = 0;
pub(crate) const IRQ_HBLANK: u32 = 1;
pub(crate) const IRQ_VCOUNTER: u32 = 2;
pub(crate) const IRQ_TIMER0: u32 = 3;
pub(crate) const IRQ_DMA0: u32 = 8;
pub(crate) const IRQ_KEYPAD: u32 = 12;
const IRQ_DELAY: i64 = 7;

const HDRAW_LENGTH: i64 = 1008;
const HBLANK_LENGTH: i64 = 224;
const VISIBLE_LINES: u16 = 160;
const TOTAL_LINES: u16 = 228;

const SIZE_BIOS: usize = 0x4000;
const SIZE_EWRAM: usize = 0x40000;
const SIZE_IWRAM: usize = 0x8000;
const SIZE_VRAM: usize = 0x18000;
const SIZE_SRAM: usize = 0x8000;
/// Maximum HALT duration without wake-up (about 16 emulated seconds).
const HALT_LIMIT: u64 = 1 << 28;

// I/O register offsets.
const REG_DISPSTAT: u32 = 0x004;
const REG_VCOUNT: u32 = 0x006;
const REG_SOUNDCNT_HI: u32 = 0x082;
const REG_SOUNDCNT_X: u32 = 0x084;
const REG_SOUND3CNT_LO: u32 = 0x070;
const REG_KEYINPUT: u32 = 0x130;
const REG_KEYCNT: u32 = 0x132;
const REG_JOYSTAT: u32 = 0x158;
const REG_IE: u32 = 0x200;
const REG_IF: u32 = 0x202;
const REG_IME: u32 = 0x208;
const REG_POSTFLG: u32 = 0x300;
const REG_INTERNAL_EXWAITCNT: u32 = 0x210;

const BASE_WAIT_N16: [u64; 16] = [0, 0, 2, 0, 0, 0, 0, 0, 4, 4, 4, 4, 4, 4, 4, 0];
const BASE_WAIT_N32: [u64; 16] = [0, 0, 5, 0, 0, 1, 1, 0, 7, 7, 9, 9, 13, 13, 9, 0];
const BASE_WAIT_S16: [u64; 16] = [0, 0, 2, 0, 0, 0, 0, 0, 2, 2, 4, 4, 8, 8, 4, 0];
const BASE_WAIT_S32: [u64; 16] = [0, 0, 5, 0, 0, 1, 1, 0, 5, 5, 9, 9, 17, 17, 9, 0];
const ROM_WAIT: [u64; 4] = [4, 3, 2, 8];
const ROM_WAIT_SEQ: [u64; 6] = [2, 1, 4, 1, 8, 1];

/// Known wait loops from mGBA overrides. Enter HALT on the second jump to the specified address;
/// automatic detection is disabled.
const IDLE_LOOPS: &[(&[u8; 4], u32)] = &[
    (b"AWRE", 0x8038810),
    (b"AWRP", 0x8038810),
    (b"AW2E", 0x8036E08),
    (b"AW2P", 0x803719C),
    (b"AFXE", 0x8000428),
    (b"AGFE", 0x801353A),
    (b"AREE", 0x800032E),
    (b"AZCE", 0x80004E8),
    (b"BSME", 0x8000290),
    (b"BPEJ", 0x80008C6),
    (b"BPEE", 0x80008C6),
    (b"BPEP", 0x80008C6),
    (b"BPEI", 0x80008C6),
    (b"BPES", 0x80008C6),
    (b"BPED", 0x80008C6),
    (b"BPEF", 0x80008C6),
    (b"AA2J", 0x800052E),
    (b"AA2E", 0x800052E),
    (b"AA2P", 0x800052E),
    (b"A3AJ", 0x8002B9C),
    (b"A3AE", 0x8002B9C),
    (b"A3AP", 0x8002B9C),
    (b"AX4J", 0x800072A),
    (b"AX4E", 0x800072A),
    (b"AX4P", 0x800072A),
];
/// CRC32 values of Pokemon ROMs recognized by mGBA; other variants do not receive wait-loop
/// overrides.
const POKEMON_CRC: [u32; 17] = [
    0x4881F3F8, 0x8C4D3108, 0x1F1C08FB, 0x34C9DF89, 0xA3FDCCB1, 0xA0AEC80A, 0x1A81EEDF, 0x3B2056E9,
    0x5DC668F6, 0x73A72167, 0x84EE4776, 0x9F08064E, 0xBB640DF7, 0xDD88761C, 0x61641576, 0xAEAC73E6,
    0xF0815EE7,
];

#[derive(Clone, Copy, Default)]
struct Timer {
    reload: u16,
    last_event: i64,
    prescale: u32,
    count_up: bool,
    irq: bool,
    enable: bool,
}

#[derive(Clone, Copy, Default)]
struct Dma {
    reg: u16,
    source: u32,
    dest: u32,
    count: u32,
    next_source: u32,
    next_dest: u32,
    next_count: u32,
    when: u64,
}

pub(crate) struct Bus {
    bios: Vec<u8>,
    ewram: Vec<u8>,
    iwram: Vec<u8>,
    palette: Vec<u8>,
    vram: Vec<u8>,
    oam: Vec<u8>,
    rom: Vec<u8>,
    rom_mask: u32,
    sram: Option<Vec<u8>>,
    pub(crate) io: [u16; 0x200],
    /// Current execution region, usize::MAX before the first branch.
    pub(crate) active_region: usize,
    vram_high: bool,
    bios_prefetch: u32,
    wait_n16: [u64; 16],
    wait_s16: [u64; 16],
    wait_n32: [u64; 16],
    wait_s32: [u64; 16],
    timers: [Timer; 4],
    dma: [Dma; 4],
    active_dma: Option<usize>,
    dma_latch: u32,
    vcount: u16,
    hblank_next: bool,
    audio_enable: bool,
    wave: [[u8; 16]; 2],
    keys_last: u16,
    sio_cnt: u16,
    sio_rcnt: u16,
    debug: bool,
    pub(crate) bios_stall: u32,
    idle_loop: Option<u32>,
    halt_pending: bool,
}

fn rd16(b: &[u8], i: usize) -> u32 {
    u32::from(u16::from_le_bytes([b[i], b[i + 1]]))
}
fn rd32(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}
fn wr16(b: &mut [u8], i: usize, v: u32) {
    b[i..i + 2].copy_from_slice(&(v as u16).to_le_bytes());
}
fn wr32(b: &mut [u8], i: usize, v: u32) {
    b[i..i + 4].copy_from_slice(&v.to_le_bytes());
}

impl Bus {
    pub(crate) fn new(rom: &[u8]) -> Self {
        let mut bios = vec![0u8; SIZE_BIOS];
        for (i, w) in hle_bios::WORDS.iter().enumerate() {
            wr32(&mut bios, i * 4, *w);
        }
        let mut io = [0u16; 0x200];
        // Initialize GBA I/O without a real BIOS.
        io[0x000 >> 1] = 0x0080;
        io[REG_KEYINPUT as usize >> 1] = 0x3FF;
        io[0x088 >> 1] = 0x200;
        for r in [0x020, 0x026, 0x030, 0x036] {
            io[r >> 1] = 0x100;
        }
        io[REG_INTERNAL_EXWAITCNT as usize >> 1] = 0x20;
        io[(REG_INTERNAL_EXWAITCNT as usize + 2) >> 1] = 0xD00;
        io[REG_VCOUNT as usize >> 1] = 0x7E;
        io[REG_POSTFLG as usize >> 1] = 1;
        let mut dma = [Dma::default(); 4];
        for (i, d) in dma.iter_mut().enumerate() {
            d.count = if i == 3 { 0x10000 } else { 0x4000 };
        }
        let mut bus = Bus {
            bios,
            ewram: vec![0; SIZE_EWRAM],
            iwram: vec![0; SIZE_IWRAM],
            palette: vec![0; 0x400],
            vram: vec![0; SIZE_VRAM],
            oam: vec![0; 0x400],
            rom: rom.to_vec(),
            rom_mask: (rom.len().next_power_of_two() - 1) as u32,
            sram: None,
            io,
            active_region: usize::MAX,
            vram_high: false,
            bios_prefetch: 0,
            wait_n16: BASE_WAIT_N16,
            wait_s16: BASE_WAIT_S16,
            wait_n32: BASE_WAIT_N32,
            wait_s32: BASE_WAIT_S32,
            timers: [Timer::default(); 4],
            dma,
            active_dma: None,
            dma_latch: 0,
            vcount: 0x7E,
            hblank_next: true,
            audio_enable: false,
            wave: [[0; 16]; 2],
            keys_last: 0x400,
            sio_cnt: 0,
            sio_rcnt: 0x8000,
            debug: false,
            bios_stall: 0,
            idle_loop: idle_loop(rom),
            halt_pending: false,
        };
        bus.adjust_waitstates(0);
        bus.adjust_ewram(0x0D00);
        bus
    }

    pub(crate) fn active_n16(&self) -> u64 {
        self.wait_n16[self.active_region & 15]
    }
    pub(crate) fn active_s16(&self) -> u64 {
        self.wait_s16[self.active_region & 15]
    }
    pub(crate) fn active_n32(&self) -> u64 {
        self.wait_n32[self.active_region & 15]
    }
    pub(crate) fn active_s32(&self) -> u64 {
        self.wait_s32[self.active_region & 15]
    }

    /// `GBAAdjustWaitstates` (WAITCNT).
    fn adjust_waitstates(&mut self, p: u16) {
        let p = usize::from(p);
        let sram = p & 3;
        let ws0 = (p >> 2) & 3;
        let ws0s = (p >> 4) & 1;
        let ws1 = (p >> 5) & 3;
        let ws1s = (p >> 7) & 1;
        let ws2 = (p >> 8) & 3;
        let ws2s = (p >> 10) & 1;
        for r in [14, 15] {
            self.wait_n16[r] = ROM_WAIT[sram];
            self.wait_s16[r] = ROM_WAIT[sram];
            self.wait_n32[r] = 2 * ROM_WAIT[sram] + 1;
            self.wait_s32[r] = 2 * ROM_WAIT[sram] + 1;
        }
        for (base, ws, seq) in [(8, ws0, ws0s), (10, ws1, ws1s + 2), (12, ws2, ws2s + 4)] {
            for r in [base, base + 1] {
                self.wait_n16[r] = ROM_WAIT[ws];
                self.wait_s16[r] = ROM_WAIT_SEQ[seq];
                self.wait_n32[r] = self.wait_n16[r] + 1 + self.wait_s16[r];
                self.wait_s32[r] = 2 * self.wait_s16[r] + 1;
            }
        }
    }

    /// `GBAAdjustEWRAMWaitstates`.
    fn adjust_ewram(&mut self, p: u16) {
        let wait = 15 - u64::from((p >> 8) & 0xF);
        if wait != 0 {
            self.wait_n16[2] = wait;
            self.wait_s16[2] = wait;
            self.wait_n32[2] = 2 * wait + 1;
            self.wait_s32[2] = 2 * wait + 1;
        }
    }

    fn rom8(&self, off: u32) -> u32 {
        self.rom.get(off as usize).copied().map_or(0, u32::from)
    }
    fn rom16(&self, off: u32) -> u32 {
        self.rom8(off) | self.rom8(off + 1) << 8
    }
    fn rom32(&self, off: u32) -> u32 {
        self.rom16(off) | self.rom16(off + 2) << 16
    }
    fn in_rom(&self, address: u32) -> bool {
        ((address & 0x01FF_FFFF) as usize) < self.rom.len()
    }
    fn bitmap_mode(&self) -> bool {
        self.io[0] & 7 >= 3
    }
    /// VRAM read offset, including mirroring and the bitmap-mode gap.
    fn vram_offset(&self, address: u32, align: u32) -> Option<usize> {
        if address & 0x1FFFF >= SIZE_VRAM as u32 {
            if address & (SIZE_VRAM as u32 | 0x14000) == SIZE_VRAM as u32 && self.bitmap_mode() {
                return None;
            }
            Some((address & 0x17FFF & !align) as usize)
        } else {
            Some((address & 0x1FFFF & !align) as usize)
        }
    }
    #[cfg(test)]
    pub(crate) fn patch_rom(&mut self, at: usize, bytes: &[u8]) {
        self.rom[at..at + bytes.len()].copy_from_slice(bytes);
    }
    fn sram(&mut self) -> &mut Vec<u8> {
        self.sram.get_or_insert_with(|| vec![0xFF; SIZE_SRAM])
    }
}

/// Wait-loop override selected by the game code in the header.
fn idle_loop(rom: &[u8]) -> Option<u32> {
    let text = |at: usize, s: &[u8]| rom.get(at..at + s.len()) == Some(s);
    let pokemon = text(0x108, b"pokemon red version")
        || text(0x108, b"pokemon emerald version")
        || text(0xAC, b"AXVE");
    if pokemon && !POKEMON_CRC.contains(&crc32fast::hash(rom)) {
        return None;
    }
    let id = rom.get(0xAC..0xB0)?;
    IDLE_LOOPS
        .iter()
        .find(|(code, _)| code.as_slice() == id)
        .map(|(_, a)| *a)
}

fn unmapped(address: u32) -> String {
    format!("Accès mémoire hors carte GBA à 0x{address:08x}")
}

impl Gba {
    pub(crate) fn reset_devices(&mut self) {
        // After video reset and BIOS skip, the first scanline ends after 117 cycles.
        self.schedule(EV_VIDEO, 117);
    }

    // Active region and prefetch.

    /// Validate branch targets and handle known wait loops. Reject branches outside executable
    /// memory.
    pub(crate) fn set_active_region(&mut self, address: u32) -> Result<()> {
        let region = (address >> 24) as usize;
        if let Some(idle) = self.bus.idle_loop
            && self.bus.active_region != 0
            && address == idle
        {
            if self.bus.halt_pending {
                self.bus.halt_pending = false;
                self.halt();
            } else {
                self.bus.halt_pending = true;
            }
        }
        if region == self.bus.active_region && (region < 8 || self.bus.in_rom(address)) {
            return Ok(());
        }
        let valid = match region {
            0 | 2 | 3 | 5 | 7 => true,
            6 => {
                self.bus.vram_high = address & 0x10000 != 0;
                true
            }
            8..=13 => self.bus.in_rom(address),
            _ => false,
        };
        if !valid {
            return Err(format!(
                "Saut vers une adresse non exécutable 0x{address:08x}"
            ));
        }
        if self.bus.active_region == 0 {
            self.bus.bios_prefetch = self.prefetch[1];
        }
        self.bus.active_region = region;
        Ok(())
    }

    /// Read an ARM instruction in the active region using the region mask.
    pub(crate) fn fetch32(&self, address: u32) -> u32 {
        let a = address & !3;
        let b = &self.bus;
        match b.active_region {
            0 => rd32(&b.bios, (a & 0x3FFF) as usize),
            2 => rd32(&b.ewram, (a & 0x3FFFF) as usize),
            3 => rd32(&b.iwram, (a & 0x7FFF) as usize),
            5 => rd32(&b.palette, (a & 0x3FF) as usize),
            6 if b.vram_high => rd32(&b.vram, 0x10000 + (a & 0x7FFF) as usize),
            6 => rd32(&b.vram, (a & 0xFFFF) as usize),
            7 => rd32(&b.oam, (a & 0x3FF) as usize),
            _ => b.rom32(a & b.rom_mask),
        }
    }

    /// Read a Thumb instruction in the active region.
    pub(crate) fn fetch16(&self, address: u32) -> u32 {
        let a = address & !1;
        let b = &self.bus;
        match b.active_region {
            0 => rd16(&b.bios, (a & 0x3FFF) as usize),
            2 => rd16(&b.ewram, (a & 0x3FFFF) as usize),
            3 => rd16(&b.iwram, (a & 0x7FFF) as usize),
            5 => rd16(&b.palette, (a & 0x3FF) as usize),
            6 if b.vram_high => rd16(&b.vram, 0x10000 + (a & 0x7FFF) as usize),
            6 => rd16(&b.vram, (a & 0xFFFF) as usize),
            7 => rd16(&b.oam, (a & 0x3FF) as usize),
            _ => b.rom16(a & b.rom_mask),
        }
    }

    /// Open-bus behavior outside DMA for write-only or unused I/O registers.
    fn load_bad(&self) -> u32 {
        let value = self.prefetch[1];
        if !self.thumb {
            return value;
        }
        match self.r[15] >> 24 {
            0 | 7 => value << 16 | self.prefetch[0],
            3 if self.r[15] & 2 != 0 => value << 16 | self.prefetch[0],
            3 => value | self.prefetch[0] << 16,
            _ => value | value << 16,
        }
    }

    // Memory access: value and region-specific wait cycles.

    pub(crate) fn mem_load32(&mut self, address: u32) -> Result<(u32, u64)> {
        self.charge_work()?;
        let a = address;
        let mut wait = 0;
        let value = match a >> 24 {
            0 if a < SIZE_BIOS as u32 => {
                if self.bus.active_region == 0 {
                    rd32(&self.bus.bios, (a & 0x3FFC) as usize)
                } else {
                    self.bus.bios_prefetch
                }
            }
            2 => {
                wait = self.bus.wait_n32[2];
                rd32(&self.bus.ewram, (a & 0x3FFFC) as usize)
            }
            3 => rd32(&self.bus.iwram, (a & 0x7FFC) as usize),
            4 => {
                let lo = u32::from(self.io_read(a & 0xFF_FFFC));
                let hi = u32::from(self.io_read((a & 0xFF_FFFE) | 2));
                lo | hi << 16
            }
            5 => {
                wait = self.bus.wait_n32[5];
                rd32(&self.bus.palette, (a & 0x3FC) as usize)
            }
            6 => {
                wait = 1;
                match self.bus.vram_offset(a, 3) {
                    Some(o) => rd32(&self.bus.vram, o),
                    None => 0,
                }
            }
            7 => rd32(&self.bus.oam, (a & 0x3FC) as usize),
            8..=13 => {
                wait = self.bus.wait_n32[(a >> 24) as usize];
                if self.bus.in_rom(a) {
                    self.bus.rom32(a & 0x01FF_FFFC)
                } else {
                    let b = a & !3;
                    ((b >> 1) & 0xFFFF) | (b.wrapping_add(2) >> 1) << 16
                }
            }
            14 | 15 => {
                wait = self.bus.wait_n16[14];
                let v = u32::from(self.bus.sram()[(a & 0x7FFF) as usize]);
                v.wrapping_mul(0x0101_0101)
            }
            _ => return Err(unmapped(a)),
        };
        Ok((value.rotate_right((a & 3) * 8), wait))
    }

    pub(crate) fn mem_load16(&mut self, address: u32) -> Result<(u32, u64)> {
        self.charge_work()?;
        let a = address;
        let mut wait = 0;
        let value = match a >> 24 {
            0 if a < SIZE_BIOS as u32 => {
                if self.bus.active_region == 0 {
                    rd16(&self.bus.bios, (a & 0x3FFE) as usize)
                } else {
                    (self.bus.bios_prefetch >> ((a & 2) * 8)) & 0xFFFF
                }
            }
            2 => {
                wait = self.bus.wait_n16[2];
                rd16(&self.bus.ewram, (a & 0x3FFFE) as usize)
            }
            3 => rd16(&self.bus.iwram, (a & 0x7FFE) as usize),
            4 => u32::from(self.io_read(a & 0xFF_FFFE)),
            5 => rd16(&self.bus.palette, (a & 0x3FE) as usize),
            6 => match self.bus.vram_offset(a, 1) {
                Some(o) => rd16(&self.bus.vram, o),
                None => 0,
            },
            7 => rd16(&self.bus.oam, (a & 0x3FE) as usize),
            8..=13 => {
                wait = self.bus.wait_n16[(a >> 24) as usize];
                if self.bus.in_rom(a) {
                    self.bus.rom16(a & 0x01FF_FFFE)
                } else {
                    (a >> 1) & 0xFFFF
                }
            }
            14 | 15 => {
                wait = self.bus.wait_n16[14];
                let v = u32::from(self.bus.sram()[(a & 0x7FFF) as usize]);
                v | v << 8
            }
            _ => return Err(unmapped(a)),
        };
        Ok((value.rotate_right((a & 1) * 8), wait))
    }

    pub(crate) fn mem_load8(&mut self, address: u32) -> Result<(u32, u64)> {
        self.charge_work()?;
        let a = address;
        let mut wait = 0;
        let value = match a >> 24 {
            0 if a < SIZE_BIOS as u32 => {
                if self.bus.active_region == 0 {
                    u32::from(self.bus.bios[a as usize])
                } else {
                    (self.bus.bios_prefetch >> ((a & 3) * 8)) & 0xFF
                }
            }
            2 => {
                wait = self.bus.wait_n16[2];
                u32::from(self.bus.ewram[(a & 0x3FFFF) as usize])
            }
            3 => u32::from(self.bus.iwram[(a & 0x7FFF) as usize]),
            4 => (u32::from(self.io_read(a & 0xFFFE)) >> ((a & 1) * 8)) & 0xFF,
            5 => u32::from(self.bus.palette[(a & 0x3FF) as usize]),
            6 => match self.bus.vram_offset(a, 0) {
                Some(o) => u32::from(self.bus.vram[o]),
                None => 0,
            },
            7 => u32::from(self.bus.oam[(a & 0x3FF) as usize]),
            8..=13 => {
                wait = self.bus.wait_n16[(a >> 24) as usize];
                if self.bus.in_rom(a) {
                    self.bus.rom8(a & 0x01FF_FFFF)
                } else {
                    ((a >> 1) >> ((a & 1) * 8)) & 0xFF
                }
            }
            14 | 15 => {
                wait = self.bus.wait_n16[14];
                u32::from(self.bus.sram()[(a & 0x7FFF) as usize])
            }
            _ => return Err(unmapped(a)),
        };
        Ok((value, wait))
    }

    pub(crate) fn mem_store32(&mut self, address: u32, v: u32) -> Result<u64> {
        self.charge_work()?;
        let a = address;
        let mut wait = 0;
        match a >> 24 {
            0 if a < SIZE_BIOS as u32 => {}
            2 => {
                wait = self.bus.wait_n32[2];
                wr32(&mut self.bus.ewram, (a & 0x3FFFC) as usize, v);
            }
            3 => wr32(&mut self.bus.iwram, (a & 0x7FFC) as usize, v),
            4 => self.io_write32(a & 0xFF_FFFC, v)?,
            5 => {
                wait = self.bus.wait_n32[5];
                wr32(&mut self.bus.palette, (a & 0x3FC) as usize, v);
            }
            6 => {
                wait = 1;
                if let Some(o) = self.bus.vram_offset(a, 3) {
                    wr32(&mut self.bus.vram, o, v);
                }
            }
            7 => wr32(&mut self.bus.oam, (a & 0x3FC) as usize, v),
            8..=13 => wait = self.bus.wait_n32[(a >> 24) as usize],
            14 | 15 => {
                if a & 3 == 0 {
                    for i in 0..4 {
                        wait += self.mem_store8(a | i, v)? + 1;
                    }
                }
            }
            _ => return Err(unmapped(a)),
        }
        Ok(wait)
    }

    pub(crate) fn mem_store16(&mut self, address: u32, v: u32) -> Result<u64> {
        self.charge_work()?;
        let a = address;
        let mut wait = 0;
        match a >> 24 {
            0 if a < SIZE_BIOS as u32 => {}
            2 => {
                wait = self.bus.wait_n16[2];
                wr16(&mut self.bus.ewram, (a & 0x3FFFE) as usize, v);
            }
            3 => wr16(&mut self.bus.iwram, (a & 0x7FFE) as usize, v),
            4 => self.io_write(a & 0xFF_FFFE, v as u16)?,
            5 => wr16(&mut self.bus.palette, (a & 0x3FE) as usize, v),
            6 => {
                if let Some(o) = self.bus.vram_offset(a, 1) {
                    wr16(&mut self.bus.vram, o, v);
                }
            }
            7 => wr16(&mut self.bus.oam, (a & 0x3FE) as usize, v),
            8..=13 => {}
            14 | 15 => {
                if a & 1 == 0 {
                    wait += self.mem_store8(a, v)? + 1;
                    wait += self.mem_store8(a | 1, v)? + 1;
                }
            }
            _ => return Err(unmapped(a)),
        }
        Ok(wait)
    }

    pub(crate) fn mem_store8(&mut self, address: u32, v: u32) -> Result<u64> {
        self.charge_work()?;
        let a = address;
        let byte = v & 0xFF;
        let mut wait = 0;
        match a >> 24 {
            0 if a < SIZE_BIOS as u32 => {}
            2 => {
                wait = self.bus.wait_n16[2];
                self.bus.ewram[(a & 0x3FFFF) as usize] = byte as u8;
            }
            3 => self.bus.iwram[(a & 0x7FFF) as usize] = byte as u8,
            4 => self.io_write8(a & 0xFF_FFFF, byte as u8)?,
            5 => wait = self.mem_store16(a & !1, byte | byte << 8)? + 1,
            6 => {
                let limit = if self.bus.bitmap_mode() {
                    0x14000
                } else {
                    0x10000
                };
                if a & 0x1FFFF < limit {
                    wr16(&mut self.bus.vram, (a & 0x1FFFE) as usize, byte | byte << 8);
                }
            }
            7..=13 => {}
            14 | 15 => {
                wait = self.bus.wait_n16[14];
                self.bus.sram()[(a & 0x7FFF) as usize] = byte as u8;
            }
            _ => return Err(unmapped(a)),
        }
        Ok(wait)
    }

    /// Sequential 32-bit region wait cycles for LDM/STM.
    pub(crate) fn seq32_wait(&self, address: u32) -> u64 {
        match address >> 24 {
            2 | 5 | 8..=15 => self.bus.wait_s32[(address >> 24) as usize],
            6 => 1,
            _ => 0,
        }
    }

    /// Difference between sequential and nonsequential region timing.
    pub(crate) fn multiple_base_wait(&self, address: u32) -> i64 {
        let r = ((address >> 24) as usize).min(15);
        self.bus.wait_s32[r] as i64 - self.bus.wait_n32[r] as i64
    }

    // Input and output.

    fn io_get(&self, reg: u32) -> u16 {
        self.bus.io[(reg >> 1) as usize]
    }
    fn io_set(&mut self, reg: u32, v: u16) {
        self.bus.io[(reg >> 1) as usize] = v;
    }

    /// `GBAIORead`.
    fn io_read(&mut self, address: u32) -> u16 {
        const CONSTANT: [u32; 27] = [
            0x008, 0x00A, 0x00C, 0x00E, 0x048, 0x04A, 0x050, 0x052, 0x060, 0x062, 0x064, 0x068,
            0x06C, 0x070, 0x072, 0x074, 0x078, 0x07C, 0x080, 0x082, 0x102, 0x106, 0x10A, 0x10E,
            0x130, 0x132, 0x200,
        ];
        if !CONSTANT.contains(&address) {
            self.bus.halt_pending = false;
        }
        let mut reg = address;
        match address {
            0x100 | 0x104 | 0x108 | 0x10C => {
                self.timer_update_register(((address - 0x100) >> 2) as usize, 2)
            }
            REG_KEYINPUT => self.io_set(REG_KEYINPUT, 0x3FF),
            0x128 => return self.bus.sio_cnt,
            0x134 => return self.bus.sio_rcnt,
            0x010..=0x046
            | 0x04C
            | 0x054
            | 0x0A0..=0x0A6
            | 0x0B0..=0x0B6
            | 0x0BC..=0x0C2
            | 0x0C8..=0x0CE
            | 0x0D4..=0x0DA => {
                return self.load_bad() as u16;
            }
            0x0B8 | 0x0C4 | 0x0D0 | 0x0DC | 0x20A => return 0,
            0x150 | 0x152 => {
                let v = self.io_get(REG_JOYSTAT) & !2;
                self.io_set(REG_JOYSTAT, v);
            }
            0x090..=0x09E => {
                let bank = self.wave_bank();
                let i = (address - 0x90) as usize;
                return u16::from_le_bytes([self.bus.wave[bank][i], self.bus.wave[bank][i + 1]]);
            }
            0x060 | 0x062 | 0x064 | 0x068 | 0x06C | 0x070 | 0x072 | 0x074 | 0x078 | 0x07C
            | 0x080 => {
                if self.io_get(REG_SOUNDCNT_X) & 0x80 == 0 {
                    return 0;
                }
            }
            0x000 | 0x002 | REG_DISPSTAT | REG_VCOUNT | 0x008 | 0x00A | 0x00C | 0x00E | 0x048
            | 0x04A | 0x050 | 0x052 | REG_SOUNDCNT_HI | REG_SOUNDCNT_X | 0x088 | 0x0BA | 0x0C6
            | 0x0D2 | 0x0DE | 0x102 | 0x106 | 0x10A | 0x10E | REG_KEYCNT | 0x120 | 0x122
            | 0x124 | 0x126 | 0x12A | 0x140 | 0x154 | 0x156 | REG_JOYSTAT | REG_IE | REG_IF
            | 0x204 | REG_IME | REG_POSTFLG => {}
            0x066 | 0x06A | 0x06E | 0x076 | 0x07A | 0x07E | 0x086 | 0x08A | 0x136 | 0x142
            | 0x15A | 0x206 | 0x302 => return 0,
            0x800 | 0x802 => reg = address - 0x800 + REG_INTERNAL_EXWAITCNT,
            0xFF_F780 if self.bus.debug => return 0x1DEA,
            _ => return self.load_bad() as u16,
        }
        self.io_get(reg)
    }

    fn wave_bank(&self) -> usize {
        if self.io_get(REG_SOUND3CNT_LO) & 0x40 != 0 {
            0
        } else {
            1
        }
    }

    /// `GBAIOWrite` (16 bits).
    pub(crate) fn io_write(&mut self, address: u32, value: u16) -> Result<()> {
        let mut value = value;
        let mut reg = address;
        if address < 0x060 && !(REG_DISPSTAT..=REG_VCOUNT).contains(&address) {
            let masked = match address {
                0x000 => value & 0xFFF7,
                0x008 | 0x00A => value & 0xDFFF,
                0x010..=0x01E => value & 0x01FF,
                0x050 => value & 0x3FFF,
                0x052 => value & 0x1F1F,
                0x048 | 0x04A => value & 0x3F3F,
                _ => value,
            };
            self.io_set(address, masked);
            return Ok(());
        }
        if (0x060..=0x080).contains(&address) && !self.bus.audio_enable {
            return Ok(());
        }
        match address {
            REG_DISPSTAT => {
                let v = (self.io_get(REG_DISPSTAT) & 7) | (value & 0xFFF8);
                self.io_set(REG_DISPSTAT, v);
                return Ok(());
            }
            REG_VCOUNT => return Ok(()),
            0x060 => value &= 0x007F,
            0x062 | 0x068 => value &= 0xFFC0,
            0x064 | 0x06C | 0x074 => value &= 0x4000,
            0x070 => value &= 0x00E0,
            0x072 => value &= 0xE000,
            0x078 => value &= 0xFF00,
            0x07C => value &= 0x40FF,
            0x080 => value &= 0xFF77,
            REG_SOUNDCNT_HI => value &= 0x770F,
            REG_SOUNDCNT_X => {
                self.bus.audio_enable = value & 0x80 != 0;
                if !self.bus.audio_enable {
                    for r in (0x060..REG_SOUNDCNT_HI).step_by(2) {
                        self.io_set(r, 0);
                    }
                    let hi = self.io_get(REG_SOUNDCNT_HI) & 0xFF00;
                    self.io_set(REG_SOUNDCNT_HI, hi);
                }
                value = (value & 0x0080) | (self.io_get(REG_SOUNDCNT_X) & 0xF);
            }
            0x088 => value &= 0xC3FE,
            0x090..=0x09E => {
                let bank = self.wave_bank();
                let i = (address - 0x90) as usize;
                self.bus.wave[bank][i..i + 2].copy_from_slice(&value.to_le_bytes());
            }
            0x0A0..=0x0A6 => return Ok(()),
            0x0B0 | 0x0B4 | 0x0BC | 0x0C0 | 0x0C8 | 0x0CC | 0x0D4 | 0x0D8 => {
                let full = u32::from(self.io_get(address + 2)) << 16 | u32::from(value);
                self.io_write32(address, full)?;
            }
            0x0B2 | 0x0B6 | 0x0BE | 0x0C2 | 0x0CA | 0x0CE | 0x0D6 | 0x0DA => {
                let full = u32::from(self.io_get(address - 2)) | u32::from(value) << 16;
                self.io_write32(address - 2, full)?;
            }
            0x0B8 | 0x0C4 | 0x0D0 | 0x0DC => {
                let n = ((address - 0x0B8) / 12) as usize;
                let v = if n < 3 { value & 0x3FFF } else { value };
                self.bus.dma[n].count = match (v, n) {
                    (0, 3) => 0x10000,
                    (0, _) => 0x4000,
                    (v, _) => u32::from(v),
                };
            }
            0x0BA | 0x0C6 | 0x0D2 | 0x0DE => {
                let n = ((address - 0x0BA) / 12) as usize;
                value = self.dma_write_cnt_hi(n, value);
            }
            0x100 | 0x104 | 0x108 | 0x10C => {
                self.bus.timers[((address - 0x100) >> 2) as usize].reload = value;
                return Ok(());
            }
            0x102 | 0x106 | 0x10A | 0x10E => {
                value &= 0x00C7;
                self.timer_write_cnt_hi(((address - 0x102) >> 2) as usize, value);
            }
            0x128 => self.bus.sio_cnt = value,
            0x134 => {
                value &= 0xC1FF;
                self.bus.sio_rcnt = value;
            }
            0x154 | 0x156 => {
                let v = self.io_get(REG_JOYSTAT) | 8;
                self.io_set(REG_JOYSTAT, v);
            }
            0x120 | 0x122 | 0x12A | 0x140 | REG_JOYSTAT | 0x150 | 0x152 => {}
            REG_KEYCNT => {
                value &= 0xC3FF;
                if self.bus.keys_last < 0x400 {
                    self.bus.keys_last &= self.io_get(REG_KEYCNT) | !value;
                }
                self.io_set(REG_KEYCNT, value);
                self.test_keypad_irq();
                return Ok(());
            }
            0x204 => {
                value &= 0x5FFF;
                self.bus.adjust_waitstates(value);
            }
            REG_IE => {
                self.io_set(REG_IE, value);
                self.test_irq(1);
                return Ok(());
            }
            REG_IF => {
                let v = self.io_get(REG_IF) & !value;
                self.io_set(REG_IF, v);
                self.test_irq(1);
                return Ok(());
            }
            REG_IME => {
                self.io_set(REG_IME, value & 1);
                self.test_irq(1);
                return Ok(());
            }
            0x20A => {}
            REG_POSTFLG => {
                if self.bus.active_region != 0 {
                    return Ok(());
                }
                if self.io_get(REG_POSTFLG) != 0 {
                    // STOP has no observable effect without a host callback.
                    if value & 0x8000 == 0 {
                        self.halt();
                    }
                }
                value &= !0x8000;
            }
            0x802 => {
                reg = REG_INTERNAL_EXWAITCNT + 2;
                value &= 0xFF00;
                self.bus.adjust_ewram(value);
            }
            0xFF_F780 => {
                self.bus.debug = value == 0xC0DE;
                return Ok(());
            }
            _ => {
                if address >= 0x20A {
                    return Ok(());
                }
            }
        }
        self.io_set(reg, value);
        Ok(())
    }

    /// `GBAIOWrite8`.
    fn io_write8(&mut self, address: u32, value: u8) -> Result<()> {
        if address > 0x400 {
            return Ok(());
        }
        let v = u16::from(value);
        let set = |gba: &mut Self, reg: u32, f: &dyn Fn(u16) -> u16| {
            let old = gba.io_get(reg);
            gba.io_set(reg, f(old));
        };
        match address {
            0x062 => set(self, 0x062, &|o| (o & 0xFF00) | (v & 0xC0)),
            0x063 => set(self, 0x062, &|o| (o & 0x00C0) | v << 8),
            0x065 => self.io_set(0x064, (v & 0x40) << 8),
            0x068 => set(self, 0x068, &|o| (o & 0xFF00) | (v & 0xC0)),
            0x069 => set(self, 0x068, &|o| (o & 0x00C0) | v << 8),
            0x06D => self.io_set(0x06C, (v & 0x40) << 8),
            0x073 => self.io_set(0x072, (v & 0xE0) << 8),
            0x075 => self.io_set(0x074, (v & 0x40) << 8),
            0x079 => self.io_set(0x078, v << 8),
            0x07C => set(self, 0x07C, &|o| (o & 0x4000) | v),
            0x07D => set(self, 0x07C, &|o| (o & 0x00FF) | (v & 0x40) << 8),
            0x064 | 0x06C | 0x072 | 0x074 | 0x078 => {}
            _ => {
                let shift = 8 * (address & 1);
                let old = self.bus.io[((address & 0x3FF) >> 1) as usize];
                let merged = (v << shift) | (old & !(0xFF << shift));
                self.io_write(address & !1, merged)?;
            }
        }
        Ok(())
    }

    /// `GBAIOWrite32`.
    fn io_write32(&mut self, address: u32, value: u32) -> Result<()> {
        let stored = match address {
            0x090 | 0x094 | 0x098 | 0x09C => {
                let bank = self.wave_bank();
                let i = (address - 0x90) as usize;
                self.bus.wave[bank][i..i + 4].copy_from_slice(&value.to_le_bytes());
                value
            }
            0x0A0 | 0x0A4 => value,
            0x0B0 | 0x0BC | 0x0C8 | 0x0D4 => {
                let n = ((address - 0x0B0) / 12) as usize;
                let valid = !(n == 0 && (0x0800_0000..0x0E00_0000).contains(&value))
                    && value >= 0x0200_0000;
                self.bus.dma[n].source = if valid { value & 0x0FFF_FFFE } else { 0 };
                self.bus.dma[n].source
            }
            0x0B4 | 0x0C0 | 0x0CC | 0x0D8 => {
                let n = ((address - 0x0B4) / 12) as usize;
                let a = value & 0x0FFF_FFFE;
                if n == 3 || a < 0x0800_0000 {
                    self.bus.dma[n].dest = a;
                }
                self.bus.dma[n].dest
            }
            _ => {
                if address >= 0xFF_F600 {
                    return Ok(());
                }
                self.io_write(address, value as u16)?;
                return self.io_write(address | 2, (value >> 16) as u16);
            }
        };
        self.io_set(address, stored as u16);
        self.io_set(address + 2, (stored >> 16) as u16);
        Ok(())
    }

    // ------------------------------------------------------------------
    // Interruptions, HALT, ordonnanceur
    // ------------------------------------------------------------------

    pub(crate) fn halt(&mut self) {
        self.next_event = self.now;
        self.halted = true;
    }

    /// `GBARaiseIRQ`.
    pub(crate) fn raise_irq_flag(&mut self, irq: u32, late: i64) {
        let v = self.io_get(REG_IF) | (1 << irq);
        self.io_set(REG_IF, v);
        self.test_irq(late);
    }

    /// Schedule IRQ entry seven cycles later.
    pub(crate) fn test_irq(&mut self, late: i64) {
        if self.io_get(REG_IE) & self.io_get(REG_IF) != 0 && self.events[EV_IRQ].is_none() {
            self.schedule(EV_IRQ, IRQ_DELAY - late);
        }
    }

    fn test_keypad_irq(&mut self) {
        let keycnt = self.io_get(REG_KEYCNT);
        if keycnt & 0x4000 == 0 {
            return;
        }
        let last = self.bus.keys_last;
        self.bus.keys_last = 0;
        // No keys are pressed.
        if keycnt & 0x8000 != 0 && keycnt & 0x3FF == 0 {
            if last == 0 {
                return;
            }
            self.raise_irq_flag(IRQ_KEYPAD, 0);
        } else {
            self.bus.keys_last = 0x400;
        }
    }

    fn schedule(&mut self, event: usize, delay: i64) {
        let when = (self.now as i64 + delay).max(0) as u64;
        self.schedule_at(event, when);
    }

    fn schedule_at(&mut self, event: usize, when: u64) {
        self.events[event] = Some(when);
        self.next_event = self.next_event.min(when);
    }

    /// Process due events. During HALT, advance from event to event until wake-up.
    pub(crate) fn run_events(&mut self) -> Result<()> {
        let mut halted_for = 0u64;
        while self.now >= self.next_event {
            self.tick()?;
            if self.halted {
                if self.io_get(REG_IE) == 0 && self.events[EV_IRQ].is_none() {
                    return Err("CPU en HALT sans interruption activable".into());
                }
                let target = self.next_event;
                if target == u64::MAX {
                    return Err("CPU en HALT sans évènement".into());
                }
                halted_for += target.saturating_sub(self.now);
                if halted_for > HALT_LIMIT {
                    return Err("CPU en HALT sans réveil".into());
                }
                self.now = self.now.max(target);
            }
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<()> {
        loop {
            let mut best: Option<(u64, u8, usize)> = None;
            for (i, when) in self.events.iter().enumerate() {
                if let Some(w) = *when
                    && w <= self.now
                    && best.is_none_or(|b| (w, PRIORITY[i]) < (b.0, b.1))
                {
                    best = Some((w, PRIORITY[i], i));
                }
            }
            let Some((when, _, event)) = best else { break };
            self.charge_work()?;
            self.events[event] = None;
            let late = (self.now - when) as i64;
            match event {
                EV_IRQ => self.trigger_irq()?,
                EV_VIDEO => self.video_event(late),
                EV_DMA => self.dma_event(when)?,
                t => self.timer_overflow(t - EV_TIMER0, late),
            }
        }
        self.next_event = self
            .events
            .iter()
            .flatten()
            .copied()
            .min()
            .unwrap_or(u64::MAX);
        Ok(())
    }

    /// `_triggerIRQ`.
    fn trigger_irq(&mut self) -> Result<()> {
        self.halted = false;
        if self.io_get(REG_IE) & self.io_get(REG_IF) == 0 {
            return Ok(());
        }
        if self.io_get(REG_IME) != 0 && !self.flag(super::cpu::FLAG_I) {
            self.raise_irq()?;
        }
        Ok(())
    }

    // Video timing only.

    fn video_event(&mut self, late: i64) {
        if self.bus.hblank_next {
            self.start_hblank(late);
        } else {
            self.start_hdraw(late);
        }
    }

    fn start_hdraw(&mut self, late: i64) {
        self.bus.hblank_next = true;
        self.schedule(EV_VIDEO, HDRAW_LENGTH - late);
        self.bus.vcount += 1;
        if self.bus.vcount == TOTAL_LINES {
            self.bus.vcount = 0;
        }
        let vcount = self.bus.vcount;
        self.io_set(REG_VCOUNT, vcount);
        let mut dispstat = self.io_get(REG_DISPSTAT) & !2;
        if vcount == dispstat >> 8 {
            dispstat |= 4;
            if dispstat & 0x20 != 0 {
                self.raise_irq_flag(IRQ_VCOUNTER, late);
            }
        } else {
            dispstat &= !4;
        }
        self.io_set(REG_DISPSTAT, dispstat);
        if vcount == VISIBLE_LINES {
            self.io_set(REG_DISPSTAT, dispstat | 1);
            self.dma_trigger(1, -late);
            if dispstat & 8 != 0 {
                self.raise_irq_flag(IRQ_VBLANK, late);
            }
        } else if vcount == TOTAL_LINES - 1 {
            self.io_set(REG_DISPSTAT, dispstat & !1);
        }
    }

    fn start_hblank(&mut self, late: i64) {
        self.bus.hblank_next = false;
        self.schedule(EV_VIDEO, HBLANK_LENGTH - late);
        let dispstat = self.io_get(REG_DISPSTAT) | 2;
        let vcount = self.bus.vcount;
        if vcount < VISIBLE_LINES {
            self.dma_trigger(2, -late);
        }
        if (2..VISIBLE_LINES + 2).contains(&vcount) {
            self.dma_display_start(-late);
        }
        if dispstat & 0x10 != 0 {
            self.raise_irq_flag(IRQ_HBLANK, late - 6);
        }
        self.io_set(REG_DISPSTAT, dispstat);
    }

    // ------------------------------------------------------------------
    // Timers
    // ------------------------------------------------------------------

    /// `GBATimerUpdateRegister`.
    fn timer_update_register(&mut self, i: usize, late: i64) {
        let t = self.bus.timers[i];
        if !t.enable || t.count_up {
            return;
        }
        let mask = (1i64 << t.prescale) - 1;
        let mut current = (self.now as i64 - late) & !mask;
        let mut tick = (current - t.last_event) >> t.prescale;
        self.bus.timers[i].last_event = current;
        let reg = 0x100 + 4 * i as u32;
        tick += i64::from(self.io_get(reg));
        if tick >= 0x10000 {
            let span = 0x10000 - i64::from(t.reload);
            tick = i64::from(t.reload) + (tick - 0x10000) % span;
        }
        self.io_set(reg, tick as u16);
        current += (0x10000 - tick) << t.prescale;
        current &= !mask;
        self.events[EV_TIMER0 + i] = None;
        self.schedule_at(EV_TIMER0 + i, current.max(0) as u64);
    }

    /// `GBATimerWriteTMCNT_HI`.
    fn timer_write_cnt_hi(&mut self, i: usize, control: u16) {
        self.timer_update_register(i, 0);
        let old = self.bus.timers[i];
        let prescale = [0, 6, 8, 10][usize::from(control & 3)];
        let t = &mut self.bus.timers[i];
        t.prescale = prescale;
        t.count_up = i > 0 && control & 4 != 0;
        t.irq = control & 0x40 != 0;
        t.enable = control & 0x80 != 0;
        let t = *t;
        let mut reschedule = false;
        if old.enable != t.enable {
            reschedule = true;
            if t.enable {
                self.io_set(0x100 + 4 * i as u32, t.reload);
            }
        } else if old.count_up != t.count_up || old.prescale != t.prescale {
            reschedule = true;
        }
        if reschedule {
            self.events[EV_TIMER0 + i] = None;
            if t.enable && !t.count_up {
                let mask = (1i64 << prescale) - 1;
                self.bus.timers[i].last_event = self.now as i64 & !mask;
                self.timer_update_register(i, 0);
            }
        }
    }

    /// Timer overflow, IRQ and cascade.
    fn timer_overflow(&mut self, i: usize, late: i64) {
        let t = self.bus.timers[i];
        let reg = 0x100 + 4 * i as u32;
        if t.count_up {
            self.io_set(reg, t.reload);
        } else {
            self.timer_update_register(i, late);
        }
        if t.irq {
            self.raise_irq_flag(IRQ_TIMER0 + i as u32, late);
        }
        if i < 3 {
            let next = self.bus.timers[i + 1];
            if next.count_up && next.enable {
                let v = self.io_get(reg + 4).wrapping_add(1);
                self.io_set(reg + 4, v);
                if v == 0 {
                    self.timer_overflow(i + 1, late);
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // DMA
    // ------------------------------------------------------------------

    /// `GBADMAWriteCNT_HI`.
    fn dma_write_cnt_hi(&mut self, n: usize, control: u16) -> u16 {
        let was = self.bus.dma[n].reg & 0x8000 != 0;
        let control = control & if n < 3 { 0xF7E0 } else { 0xFFE0 };
        let d = &mut self.bus.dma[n];
        d.reg = control;
        if !was && control & 0x8000 != 0 {
            let width = 2u32 << ((control >> 10) & 1);
            d.next_source = d.source & !(width - 1);
            d.next_dest = d.dest & !(width - 1);
            // Defer VBlank, HBlank and special triggers. Sound DMA and FIFO are not emulated.
            if (control >> 12) & 3 == 0 {
                d.when = self.now + 3;
                d.next_count = d.count;
                self.dma_update();
            }
        }
        self.bus.dma[n].reg
    }

    /// `GBADMARunVblank` (timing 1) and `GBADMARunHblank` (timing 2).
    fn dma_trigger(&mut self, timing: u16, delay: i64) {
        let mut found = false;
        for d in self.bus.dma.iter_mut() {
            if d.reg & 0x8000 != 0 && (d.reg >> 12) & 3 == timing && d.next_count == 0 {
                d.when = (self.now as i64 + 3 + delay).max(0) as u64;
                d.next_count = d.count;
                found = true;
            }
        }
        if found {
            self.dma_update();
        }
    }

    /// DMA3 display capture.
    fn dma_display_start(&mut self, delay: i64) {
        let now = self.now as i64;
        let d = &mut self.bus.dma[3];
        if d.reg & 0x8000 != 0 && (d.reg >> 12) & 3 == 3 && d.next_count == 0 {
            d.when = (now + 3 + delay).max(0) as u64;
            d.next_count = d.count;
            self.dma_update();
        }
    }

    /// Select the oldest ready DMA transfer.
    fn dma_update(&mut self) {
        let mut best: Option<usize> = None;
        for (i, d) in self.bus.dma.iter().enumerate() {
            if d.reg & 0x8000 != 0
                && d.next_count != 0
                && best.is_none_or(|b| d.when < self.bus.dma[b].when)
            {
                best = Some(i);
            }
        }
        self.bus.active_dma = best;
        self.events[EV_DMA] = None;
        if let Some(b) = best {
            let when = self.bus.dma[b].when;
            self.schedule_at(EV_DMA, when);
        }
    }

    /// Run the full active DMA transfer, blocking the CPU for its duration, then complete the DMA
    /// event.
    fn dma_event(&mut self, when: u64) -> Result<()> {
        let Some(n) = self.bus.active_dma else {
            return Ok(());
        };
        let d = self.bus.dma[n];
        let width = 2u32 << ((d.reg >> 10) & 1);
        let src_ctrl = (d.reg >> 7) & 3;
        let dst_ctrl = (d.reg >> 5) & 3;
        let offset = |ctrl: u16| -> i64 {
            match ctrl {
                1 => -i64::from(width),
                2 => 0,
                _ => i64::from(width),
            }
        };
        let (mut source, mut dest) = (d.next_source, d.next_dest);
        let mut cycles = 0u64;
        let mut last_regions = (0usize, 0usize);
        for unit in 0..d.next_count {
            let (sr, dr) = (
                ((source >> 24) as usize).min(15),
                ((dest >> 24) as usize).min(15),
            );
            last_regions = (sr, dr);
            cycles += 2 + if unit == 0 {
                if width == 4 {
                    self.bus.wait_n32[sr] + self.bus.wait_n32[dr]
                } else {
                    self.bus.wait_n16[sr] + self.bus.wait_n16[dr]
                }
            } else if width == 4 {
                self.bus.wait_s32[sr] + self.bus.wait_s32[dr]
            } else {
                self.bus.wait_s16[sr] + self.bus.wait_s16[dr]
            };
            if width == 4 {
                if source != 0 {
                    self.bus.dma_latch = self.mem_load32(source)?.0;
                }
                let v = self.bus.dma_latch;
                self.mem_store32(dest, v)?;
            } else {
                if source != 0 {
                    let v = self.mem_load16(source)?.0 & 0xFFFF;
                    self.bus.dma_latch = v | v << 16;
                }
                let v = self.bus.dma_latch;
                self.mem_store16(dest, v)?;
            }
            let src_off = if (0x0800_0000..0x0E00_0000).contains(&source) && src_ctrl < 3 {
                i64::from(width)
            } else {
                offset(src_ctrl)
            };
            if source != 0 {
                source = (i64::from(source) + src_off) as u32;
            }
            dest = (i64::from(dest) + offset(dst_ctrl)) as u32;
        }
        if last_regions.0 < 8 || last_regions.1 < 8 {
            cycles += 2;
        }
        self.now = self.now.max(when + cycles);
        let timing = (d.reg >> 12) & 3;
        let no_repeat = d.reg & 0x0200 == 0
            || timing == 0
            || (n == 3 && timing == 3 && self.bus.vcount == VISIBLE_LINES + 1);
        let e = &mut self.bus.dma[n];
        e.next_source = source;
        e.next_dest = dest;
        e.next_count = 0;
        if no_repeat {
            e.reg &= !0x8000;
        }
        if dst_ctrl == 3 {
            e.next_dest = e.dest;
        }
        if no_repeat {
            let reg = 0x0BA + 12 * n as u32;
            let v = self.io_get(reg) & 0x7FE0;
            self.io_set(reg, v);
        }
        if d.reg & 0x4000 != 0 {
            self.raise_irq_flag(IRQ_DMA0 + n as u32, (self.now - when) as i64);
        }
        self.dma_update();
        Ok(())
    }

    // Access reserved for the HLE BIOS.

    pub(crate) fn clear_ewram(&mut self) {
        self.bus.ewram.fill(0);
    }
    pub(crate) fn clear_iwram(&mut self, len: usize) {
        self.bus.iwram[..len.min(SIZE_IWRAM)].fill(0);
    }
    pub(crate) fn clear_palette(&mut self) {
        self.bus.palette.fill(0);
    }
    pub(crate) fn clear_vram(&mut self) {
        self.bus.vram.fill(0);
    }
    pub(crate) fn clear_oam(&mut self) {
        self.bus.oam.fill(0);
    }
    pub(crate) fn clear_wave(&mut self) {
        self.bus.wave = [[0; 16]; 2];
    }
    pub(crate) fn iwram_byte(&self, offset: usize) -> u8 {
        self.bus.iwram[offset & (SIZE_IWRAM - 1)]
    }
    pub(crate) fn set_bios_prefetch(&mut self, v: u32) {
        self.bus.bios_prefetch = v;
    }
    pub(crate) fn set_active_bios_for_read(&mut self, on: Option<usize>) -> usize {
        let old = self.bus.active_region;
        if let Some(r) = on {
            self.bus.active_region = r;
        }
        old
    }
}

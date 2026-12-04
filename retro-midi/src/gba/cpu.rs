// SPDX-License-Identifier: MPL-2.0
// Based on mGBA, copyright (c) 2013-2014 Jeffrey Pfau.
// Rust adaptation, November 2026; see backend/gba-hle/ORIGIN.md and LICENSE.
//! ARM7TDMI core with banked registers, CPSR/SPSR, IRQ and SWI exceptions, two-word prefetch
//! pipeline and PC writes. Follows the public mGBA ARM core semantics.
use super::{Gba, bus};
use crate::Result;

pub(crate) const MODE_USER: u32 = 0x10;
pub(crate) const MODE_FIQ: u32 = 0x11;
pub(crate) const MODE_IRQ: u32 = 0x12;
pub(crate) const MODE_SVC: u32 = 0x13;
pub(crate) const MODE_ABORT: u32 = 0x17;
pub(crate) const MODE_UNDEF: u32 = 0x1B;
pub(crate) const MODE_SYSTEM: u32 = 0x1F;

pub(crate) const FLAG_N: u32 = 1 << 31;
pub(crate) const FLAG_Z: u32 = 1 << 30;
pub(crate) const FLAG_C: u32 = 1 << 29;
pub(crate) const FLAG_V: u32 = 1 << 28;
pub(crate) const FLAG_I: u32 = 1 << 7;
pub(crate) const FLAG_T: u32 = 1 << 5;

const BASE_SWI: u32 = 0x08;
const BASE_IRQ: u32 = 0x18;
const SP_IRQ: u32 = 0x0300_7FA0;
const SP_SVC: u32 = 0x0300_7FE0;
const SP_SYSTEM: u32 = 0x0300_7F00;

/// Register bank for a mode, using mGBA numbering.
fn bank(mode: u32) -> usize {
    match mode {
        MODE_FIQ => 1,
        MODE_IRQ => 2,
        MODE_SVC => 3,
        MODE_ABORT => 4,
        MODE_UNDEF => 5,
        _ => 0,
    }
}

/// True for modes that have an SPSR (all except User and System).
pub(crate) fn has_spsr(mode: u32) -> bool {
    mode != MODE_SYSTEM && mode != MODE_USER
}

impl Gba {
    /// Post-BIOS initial state: System mode, IRQ/FIQ unmasked, initialized IRQ/SVC/System stacks
    /// and ARM PC at 0x08000000.
    pub(crate) fn new(rom: &[u8]) -> Self {
        let mut gba = Gba {
            r: [0; 16],
            cpsr: MODE_SYSTEM,
            spsr: 0,
            banked: [[0; 7]; 6],
            banked_spsr: [0; 6],
            mode: MODE_SYSTEM,
            thumb: false,
            prefetch: [0; 2],
            shifter_carry: false,
            halted: false,
            now: 0,
            icycles: 0,
            next_event: 0,
            events: [None; bus::EVENT_COUNT],
            bus: bus::Bus::new(rom),
            work_remaining: super::MAX_WORK,
            cancel: crate::Cancellation::default(),
            deadline: None,
        };
        // ARMReset: PC starts at zero in the BIOS.
        let _ = gba.write_pc_arm();
        // GBAReset: initialize IRQ, SVC and System stacks.
        gba.set_privilege_mode(MODE_IRQ);
        gba.r[13] = SP_IRQ;
        gba.set_privilege_mode(MODE_SVC);
        gba.r[13] = SP_SVC;
        gba.set_privilege_mode(MODE_SYSTEM);
        gba.r[13] = SP_SYSTEM;
        gba.reset_devices();
        // GBASkipBIOS: branch directly to the cartridge.
        gba.r[15] = super::BASE_CART;
        let _ = gba.write_pc_arm();
        gba.now = 0;
        gba.next_event = 0;
        gba
    }

    pub(crate) fn flag(&self, f: u32) -> bool {
        self.cpsr & f != 0
    }

    pub(crate) fn set_flag(&mut self, f: u32, on: bool) {
        if on {
            self.cpsr |= f;
        } else {
            self.cpsr &= !f;
        }
    }

    /// N and Z from a 32-bit result.
    pub(crate) fn set_nz(&mut self, d: u32) {
        self.set_flag(FLAG_N, d >> 31 != 0);
        self.set_flag(FLAG_Z, d == 0);
    }

    /// Flags for m + n (+ carry) = d, including incoming carry.
    pub(crate) fn flags_add(&mut self, m: u32, n: u32, d: u32) {
        self.set_nz(d);
        self.set_flag(FLAG_C, (m >> 31) + (n >> 31) > (d >> 31));
        self.set_flag(FLAG_V, ((m ^ n) >> 31 == 0) && ((m ^ d) >> 31 != 0));
    }

    /// Flags for m - n - borrow = d.
    pub(crate) fn flags_sub(&mut self, m: u32, n: u32, d: u32, borrow: bool) {
        self.set_nz(d);
        self.set_flag(FLAG_C, u64::from(m) >= u64::from(n) + u64::from(borrow));
        self.set_flag(FLAG_V, ((m ^ n) >> 31 != 0) && ((m ^ d) >> 31 != 0));
    }

    /// Evaluate ARM condition bits 31 through 28.
    pub(crate) fn condition(&self, cond: u32) -> bool {
        let (n, z, c, v) = (
            self.flag(FLAG_N),
            self.flag(FLAG_Z),
            self.flag(FLAG_C),
            self.flag(FLAG_V),
        );
        match cond {
            0x0 => z,
            0x1 => !z,
            0x2 => c,
            0x3 => !c,
            0x4 => n,
            0x5 => !n,
            0x6 => v,
            0x7 => !v,
            0x8 => c && !z,
            0x9 => !c || z,
            0xA => n == v,
            0xB => n != v,
            0xC => !z && n == v,
            0xD => z || n != v,
            0xE => true,
            _ => false,
        }
    }

    /// ARMSetPrivilegeMode: exchange banked registers.
    pub(crate) fn set_privilege_mode(&mut self, mode: u32) {
        if mode == self.mode {
            return;
        }
        let new_bank = bank(mode);
        let old_bank = bank(self.mode);
        if new_bank != old_bank {
            if mode == MODE_FIQ || self.mode == MODE_FIQ {
                let old_fiq = usize::from(old_bank == 1);
                let new_fiq = usize::from(new_bank == 1);
                for i in 0..5 {
                    self.banked[old_fiq][2 + i] = self.r[8 + i];
                    self.r[8 + i] = self.banked[new_fiq][2 + i];
                }
            }
            self.banked[old_bank][0] = self.r[13];
            self.banked[old_bank][1] = self.r[14];
            self.r[13] = self.banked[new_bank][0];
            self.r[14] = self.banked[new_bank][1];
            self.banked_spsr[old_bank] = self.spsr;
            self.spsr = self.banked_spsr[new_bank];
        }
        self.mode = mode;
    }

    /// `_ARMSetMode` : bascule ARM/Thumb (bit T inclus).
    pub(crate) fn set_exec_thumb(&mut self, thumb: bool) {
        self.thumb = thumb;
        self.set_flag(FLAG_T, thumb);
    }

    /// Apply CPSR instruction state and mode, then check IRQs.
    pub(crate) fn read_cpsr(&mut self) {
        let thumb = self.flag(FLAG_T);
        self.thumb = thumb;
        self.set_privilege_mode(self.cpsr & 0x1F);
        self.test_irq(0);
    }

    /// Reload the ARM pipeline from r[15].
    pub(crate) fn write_pc_arm(&mut self) -> Result<u64> {
        let pc = self.r[15] & !1;
        self.set_active_region(pc)?;
        self.prefetch[0] = self.fetch32(pc);
        let pc = pc.wrapping_add(4);
        self.prefetch[1] = self.fetch32(pc);
        self.r[15] = pc;
        Ok(2 + self.bus.active_n32() + self.bus.active_s32())
    }

    /// Reload the Thumb pipeline from r[15].
    pub(crate) fn write_pc_thumb(&mut self) -> Result<u64> {
        let pc = self.r[15] & !1;
        self.set_active_region(pc)?;
        self.prefetch[0] = self.fetch16(pc);
        let pc = pc.wrapping_add(2);
        self.prefetch[1] = self.fetch16(pc);
        self.r[15] = pc;
        Ok(2 + self.bus.active_n16() + self.bus.active_s16())
    }

    /// Reload the pipeline for the current instruction state and charge the cycles to the current
    /// instruction.
    pub(crate) fn branch_current(&mut self) -> Result<()> {
        let cycles = if self.thumb {
            self.write_pc_thumb()?
        } else {
            self.write_pc_arm()?
        };
        self.icycles += cycles as i64;
        Ok(())
    }

    /// Raise an IRQ during event processing.
    pub(crate) fn raise_irq(&mut self) -> Result<()> {
        if self.flag(FLAG_I) {
            return Ok(());
        }
        let saved = self.cpsr;
        let width = if self.thumb { 2 } else { 4 };
        self.set_privilege_mode(MODE_IRQ);
        self.cpsr = (self.cpsr & !0x1F) | MODE_IRQ;
        self.r[14] = self.r[15].wrapping_sub(width).wrapping_add(4);
        self.r[15] = BASE_IRQ;
        self.set_exec_thumb(false);
        self.now += self.write_pc_arm()?;
        self.spsr = saved;
        self.cpsr |= FLAG_I;
        self.halted = false;
        Ok(())
    }

    /// Raise SWI and enter the HLE BIOS at vector 0x08.
    pub(crate) fn raise_swi(&mut self) -> Result<()> {
        let saved = self.cpsr;
        let width = if self.thumb { 2 } else { 4 };
        self.set_privilege_mode(MODE_SVC);
        self.cpsr = (self.cpsr & !0x1F) | MODE_SVC;
        self.r[14] = self.r[15].wrapping_sub(width);
        self.r[15] = BASE_SWI;
        self.set_exec_thumb(false);
        self.now += self.write_pc_arm()?;
        self.spsr = saved;
        self.cpsr |= FLAG_I;
        Ok(())
    }

    /// Restore CPSR from SPSR on exception return.
    pub(crate) fn restore_cpsr(&mut self) {
        self.cpsr = self.spsr;
        self.read_cpsr();
    }

    /// Reject undefined instructions rather than invoking an exception.
    pub(crate) fn undefined(&self, opcode: u32) -> String {
        let width = if self.thumb { 2 } else { 4 };
        format!(
            "Instruction {} indéfinie 0x{opcode:0w$x} à 0x{:08x}",
            if self.thumb { "Thumb" } else { "ARM" },
            self.r[15].wrapping_sub(2 * width),
            w = (width * 2) as usize
        )
    }
}

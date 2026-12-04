// SPDX-License-Identifier: MPL-2.0
// Based on mGBA, copyright (c) 2013-2014 Jeffrey Pfau.
// Rust adaptation, November 2026; see backend/gba-hle/ORIGIN.md and LICENSE.
//! ARMv4T instruction set: data processing and shifter, MRS/MSR, multiply instructions, single and
//! multiple transfers, SWP, B/BL/BX and SWI. Decode supported encodings according to the public
//! mGBA ARM implementation; reject undefined ARMv4T encodings.
use super::Gba;
use super::cpu::{FLAG_C, FLAG_N, FLAG_Z, MODE_SYSTEM, MODE_USER, has_spsr};
use crate::Result;

const PSR_USER: u32 = 0xF000_0000;
const PSR_PRIV: u32 = 0x0000_00CF;
const PSR_STATE: u32 = 0x0000_0020;

/// Signed multiplication wait cycles depend on significant bytes.
pub(crate) fn mul_wait_signed(r: u32) -> i64 {
    if r & 0xFFFF_FF00 == 0xFFFF_FF00 || r & 0xFFFF_FF00 == 0 {
        1
    } else if r & 0xFFFF_0000 == 0xFFFF_0000 || r & 0xFFFF_0000 == 0 {
        2
    } else if r & 0xFF00_0000 == 0xFF00_0000 || r & 0xFF00_0000 == 0 {
        3
    } else {
        4
    }
}

fn mul_wait_unsigned(r: u32) -> i64 {
    if r & 0xFFFF_FF00 == 0 {
        1
    } else if r & 0xFFFF_0000 == 0 {
        2
    } else if r & 0xFF00_0000 == 0 {
        3
    } else {
        4
    }
}

impl Gba {
    /// ARMStep: advance the pipeline, check the condition and execute.
    pub(crate) fn arm_step(&mut self) -> Result<()> {
        let opcode = self.prefetch[0];
        self.prefetch[0] = self.prefetch[1];
        self.r[15] = self.r[15].wrapping_add(4);
        self.prefetch[1] = self.fetch32(self.r[15]);
        self.icycles += 1 + self.bus.active_s32() as i64;
        let cond = opcode >> 28;
        if cond != 0xE && !self.condition(cond) {
            return Ok(());
        }
        self.arm_execute(opcode)
    }

    /// Add the nonsequential versus sequential timing difference at transfer completion.
    pub(crate) fn add_ns32(&mut self) {
        self.icycles += self.bus.active_n32() as i64 - self.bus.active_s32() as i64;
    }

    pub(crate) fn arm_execute(&mut self, op: u32) -> Result<()> {
        let hi = (op >> 20) & 0xFF;
        let lo = (op >> 4) & 0xF;
        match (op >> 25) & 7 {
            0 => {
                if lo & 9 == 9 {
                    if lo == 9 {
                        match hi {
                            0x00..=0x03 => self.arm_mul(op),
                            0x08..=0x0F => self.arm_mull(op),
                            0x10 | 0x14 => self.arm_swp(op, hi == 0x14),
                            _ => Err(self.undefined(op)),
                        }
                    } else {
                        self.arm_halfword(op, lo)
                    }
                } else if hi & 0x19 == 0x10 {
                    match (hi, lo) {
                        (0x10, 0) => {
                            self.r[((op >> 12) & 0xF) as usize] = self.cpsr;
                            Ok(())
                        }
                        (0x14, 0) => {
                            self.r[((op >> 12) & 0xF) as usize] = self.spsr;
                            Ok(())
                        }
                        (0x12, 0) => self.arm_msr(op, self.r[(op & 0xF) as usize], false),
                        (0x16, 0) => self.arm_msr(op, self.r[(op & 0xF) as usize], true),
                        (0x12, 1) => self.arm_bx(op),
                        _ => Err(self.undefined(op)),
                    }
                } else {
                    self.arm_alu(op)
                }
            }
            1 => {
                if hi & 0x19 == 0x10 {
                    let operand = (op & 0xFF).rotate_right((op >> 7) & 0x1E);
                    match hi {
                        0x32 => self.arm_msr(op, operand, false),
                        0x36 => self.arm_msr(op, operand, true),
                        _ => Err(self.undefined(op)),
                    }
                } else {
                    self.arm_alu(op)
                }
            }
            2 => self.arm_single(op),
            3 if lo & 1 == 0 => self.arm_single(op),
            4 => self.arm_block(op),
            5 => {
                if op & (1 << 24) != 0 {
                    self.r[14] = self.r[15].wrapping_sub(4);
                }
                let offset = ((op << 8) as i32 >> 6) as u32;
                self.r[15] = self.r[15].wrapping_add(offset);
                let c = self.write_pc_arm()?;
                self.icycles += c as i64;
                Ok(())
            }
            7 if op & (1 << 24) != 0 => self.swi((op & 0xFF_FFFF) >> 16),
            _ => Err(self.undefined(op)),
        }
    }

    /// Register-form shifter operand (addressing mode 1).
    fn arm_shifter(&mut self, op: u32) -> (u32, bool) {
        let rm = (op & 0xF) as usize;
        let kind = (op >> 5) & 3;
        let c = self.flag(FLAG_C);
        if op & 0x10 != 0 {
            let rs = ((op >> 8) & 0xF) as usize;
            self.icycles += 1;
            let mut v = self.r[rm];
            if rm == 15 {
                v = v.wrapping_add(4);
            }
            let s = self.r[rs] & 0xFF;
            match kind {
                0 => match s {
                    0 => (v, c),
                    1..=31 => (v << s, (v >> (32 - s)) & 1 != 0),
                    32 => (0, v & 1 != 0),
                    _ => (0, false),
                },
                1 => match s {
                    0 => (v, c),
                    1..=31 => (v >> s, (v >> (s - 1)) & 1 != 0),
                    32 => (0, v >> 31 != 0),
                    _ => (0, false),
                },
                2 => match s {
                    0 => (v, c),
                    1..=31 => (((v as i32) >> s) as u32, (v >> (s - 1)) & 1 != 0),
                    // Check the register here without the PC+4 adjustment.
                    _ if self.r[rm] >> 31 != 0 => (u32::MAX, true),
                    _ => (0, false),
                },
                _ => {
                    let rot = s & 0x1F;
                    if s == 0 {
                        (v, c)
                    } else if rot != 0 {
                        (v.rotate_right(rot), (v >> (rot - 1)) & 1 != 0)
                    } else {
                        (v, v >> 31 != 0)
                    }
                }
            }
        } else {
            let imm = (op >> 7) & 0x1F;
            let v = self.r[rm];
            match (kind, imm) {
                (0, 0) => (v, c),
                (0, i) => (v << i, (v >> (32 - i)) & 1 != 0),
                (1, 0) => (0, v >> 31 != 0),
                (1, i) => (v >> i, (v >> (i - 1)) & 1 != 0),
                (2, 0) => {
                    let sign = v >> 31 != 0;
                    (if sign { u32::MAX } else { 0 }, sign)
                }
                (2, i) => (((v as i32) >> i) as u32, (v >> (i - 1)) & 1 != 0),
                (_, 0) => (u32::from(c) << 31 | v >> 1, v & 1 != 0),
                (_, i) => (v.rotate_right(i), (v >> (i - 1)) & 1 != 0),
            }
        }
    }

    /// Data processing instructions AND through MVN, immediate and register forms.
    fn arm_alu(&mut self, op: u32) -> Result<()> {
        let (operand, carry) = if op & (1 << 25) != 0 {
            let rotate = (op >> 7) & 0x1E;
            let v = op & 0xFF;
            if rotate == 0 {
                (v, self.flag(FLAG_C))
            } else {
                let r = v.rotate_right(rotate);
                (r, r >> 31 != 0)
            }
        } else {
            self.arm_shifter(op)
        };
        self.shifter_carry = carry;
        let rd = ((op >> 12) & 0xF) as usize;
        let rn = ((op >> 16) & 0xF) as usize;
        let mut n = self.r[rn];
        if rn == 15 && op & 0x0200_0010 == 0x10 {
            n = n.wrapping_add(4);
        }
        let opcode = (op >> 21) & 0xF;
        let s = op & (1 << 20) != 0;
        let c = u32::from(self.flag(FLAG_C));
        let result = match opcode {
            0x0 | 0x8 => n & operand,
            0x1 | 0x9 => n ^ operand,
            0x2 | 0xA => n.wrapping_sub(operand),
            0x3 => operand.wrapping_sub(n),
            0x4 | 0xB => n.wrapping_add(operand),
            0x5 => n.wrapping_add(operand).wrapping_add(c),
            0x6 => n.wrapping_sub(operand).wrapping_sub(1 - c),
            0x7 => operand.wrapping_sub(n).wrapping_sub(1 - c),
            0xC => n | operand,
            0xD => operand,
            0xE => n & !operand,
            _ => !operand,
        };
        if !(0x8..=0xB).contains(&opcode) {
            self.r[rd] = result;
        }
        if s {
            if rd == 15 && has_spsr(self.cpsr & 0x1F) {
                self.restore_cpsr();
            } else {
                match opcode {
                    0x2 | 0xA => self.flags_sub(n, operand, result, false),
                    0x3 => self.flags_sub(operand, n, result, false),
                    0x4 | 0x5 | 0xB => self.flags_add(n, operand, result),
                    0x6 => self.flags_sub(n, operand, result, c == 0),
                    0x7 => self.flags_sub(operand, n, result, c == 0),
                    _ => {
                        self.set_nz(result);
                        self.set_flag(FLAG_C, carry);
                    }
                }
            }
        }
        if rd == 15 {
            self.branch_current()?;
        }
        Ok(())
    }

    /// MSR to CPSR or SPSR, register or immediate form.
    fn arm_msr(&mut self, op: u32, operand: u32, spsr: bool) -> Result<()> {
        let mut mask = 0;
        if op & (1 << 16) != 0 {
            mask |= 0xFF;
        }
        if op & (1 << 19) != 0 {
            mask |= 0xFF00_0000;
        }
        if spsr {
            mask &= PSR_USER | PSR_PRIV | PSR_STATE;
            self.spsr = (self.spsr & !mask) | (operand & mask) | 0x10;
            return Ok(());
        }
        if mask & PSR_USER != 0 {
            self.cpsr = (self.cpsr & !PSR_USER) | (operand & PSR_USER);
        }
        if mask & PSR_STATE != 0 {
            self.cpsr = (self.cpsr & !PSR_STATE) | (operand & PSR_STATE);
        }
        if self.mode != MODE_USER && mask & PSR_PRIV != 0 {
            self.set_privilege_mode((operand & 0xF) | 0x10);
            self.cpsr = (self.cpsr & !PSR_PRIV) | (operand & PSR_PRIV);
        }
        self.read_cpsr();
        if self.thumb {
            self.prefetch[0] = 0x46C0;
            self.prefetch[1] &= 0xFFFF;
            self.r[15] = self.r[15].wrapping_add(2);
        } else {
            self.prefetch[0] = self.fetch32(self.r[15].wrapping_sub(4));
            self.prefetch[1] = self.fetch32(self.r[15]);
        }
        Ok(())
    }

    fn arm_bx(&mut self, op: u32) -> Result<()> {
        let target = self.r[(op & 0xF) as usize];
        self.set_exec_thumb(target & 1 != 0);
        self.r[15] = target & !1;
        self.branch_current()
    }

    /// MUL / MLA.
    fn arm_mul(&mut self, op: u32) -> Result<()> {
        let rd = ((op >> 16) & 0xF) as usize;
        let rn = ((op >> 12) & 0xF) as usize;
        let rs = ((op >> 8) & 0xF) as usize;
        let rm = (op & 0xF) as usize;
        let accumulate = op & (1 << 21) != 0;
        if rd != 15 && !(accumulate && rn == 15) {
            self.icycles += mul_wait_signed(self.r[rs]) + i64::from(accumulate);
            let mut d = self.r[rm].wrapping_mul(self.r[rs]);
            if accumulate {
                d = d.wrapping_add(self.r[rn]);
            }
            self.r[rd] = d;
            if op & (1 << 20) != 0 {
                self.set_nz(d);
                self.set_flag(FLAG_C, self.shifter_carry);
            }
        }
        self.add_ns32();
        Ok(())
    }

    /// UMULL / UMLAL / SMULL / SMLAL.
    fn arm_mull(&mut self, op: u32) -> Result<()> {
        let lo = ((op >> 12) & 0xF) as usize;
        let hi = ((op >> 16) & 0xF) as usize;
        let rs = ((op >> 8) & 0xF) as usize;
        let rm = (op & 0xF) as usize;
        let signed = op & (1 << 22) != 0;
        let accumulate = op & (1 << 21) != 0;
        if hi != 15 && lo != 15 {
            let base = 1 + i64::from(accumulate);
            self.icycles += base
                + if signed {
                    mul_wait_signed(self.r[rs])
                } else {
                    mul_wait_unsigned(self.r[rs])
                };
            let product = if signed {
                (i64::from(self.r[rm] as i32) * i64::from(self.r[rs] as i32)) as u64
            } else {
                u64::from(self.r[rm]) * u64::from(self.r[rs])
            };
            let acc = if accumulate {
                u64::from(self.r[hi]) << 32 | u64::from(self.r[lo])
            } else {
                0
            };
            let d = product.wrapping_add(acc);
            self.r[lo] = d as u32;
            self.r[hi] = (d >> 32) as u32;
            if op & (1 << 20) != 0 {
                self.set_flag(FLAG_N, d >> 63 != 0);
                self.set_flag(FLAG_Z, d == 0);
            }
        }
        self.add_ns32();
        Ok(())
    }

    fn arm_swp(&mut self, op: u32, byte: bool) -> Result<()> {
        let rm = (op & 0xF) as usize;
        let rd = ((op >> 12) & 0xF) as usize;
        let rn = ((op >> 16) & 0xF) as usize;
        let address = self.r[rn];
        let value = self.r[rm];
        let d = if byte {
            let d = self.ld8(address)?;
            self.st8(address, value)?;
            d
        } else {
            let d = self.ld32(address)?;
            self.st32(address, value)?;
            d
        };
        self.r[rd] = d;
        Ok(())
    }

    /// Base register writeback, including PC.
    fn writeback(&mut self, rn: usize, value: u32) -> Result<()> {
        self.r[rn] = value;
        if rn == 15 {
            let c = self.write_pc_arm()?;
            self.icycles += c as i64;
        }
        Ok(())
    }

    /// Finish ARM load: N-S timing and pipeline reload when PC is the target.
    fn load_done(&mut self, rd: usize) -> Result<()> {
        self.add_ns32();
        if rd == 15 {
            let c = self.write_pc_arm()?;
            self.icycles += c as i64;
        }
        Ok(())
    }

    /// LDRH/STRH/LDRSB/LDRSH (mode d'adressage 3).
    fn arm_halfword(&mut self, op: u32, kind: u32) -> Result<()> {
        let pre = op & (1 << 24) != 0;
        let up = op & (1 << 23) != 0;
        let imm = op & (1 << 22) != 0;
        let wb = op & (1 << 21) != 0;
        let load = op & (1 << 20) != 0;
        if !load && kind != 0xB {
            return Err(self.undefined(op));
        }
        let rn = ((op >> 16) & 0xF) as usize;
        let rd = ((op >> 12) & 0xF) as usize;
        let offset = if imm {
            ((op >> 4) & 0xF0) | (op & 0xF)
        } else {
            self.r[(op & 0xF) as usize]
        };
        let base = self.r[rn];
        let indexed = if up {
            base.wrapping_add(offset)
        } else {
            base.wrapping_sub(offset)
        };
        let address = if pre { indexed } else { base };
        let write = !pre || wb;
        if load {
            if write {
                self.writeback(rn, indexed)?;
            }
            let v = match kind {
                0xB => self.ld16(address)?,
                0xD => self.ld8(address)? as u8 as i8 as i32 as u32,
                _ => {
                    let v = self.ld16(address)?;
                    if address & 1 != 0 {
                        v as u8 as i8 as i32 as u32
                    } else {
                        v as u16 as i16 as i32 as u32
                    }
                }
            };
            self.r[rd] = v;
            self.load_done(rd)
        } else {
            let mut d = self.r[rd];
            if rd == 15 {
                d = d.wrapping_add(4);
            }
            self.st16(address, d)?;
            self.add_ns32();
            if write {
                self.writeback(rn, indexed)?;
            }
            Ok(())
        }
    }

    /// LDR/STR/LDRB/STRB (mode d'adressage 2, dont LDRT/STRT).
    fn arm_single(&mut self, op: u32) -> Result<()> {
        let reg = op & (1 << 25) != 0;
        let pre = op & (1 << 24) != 0;
        let up = op & (1 << 23) != 0;
        let byte = op & (1 << 22) != 0;
        let wb = op & (1 << 21) != 0;
        let load = op & (1 << 20) != 0;
        let rn = ((op >> 16) & 0xF) as usize;
        let rd = ((op >> 12) & 0xF) as usize;
        let offset = if reg {
            let v = self.r[(op & 0xF) as usize];
            let i = (op >> 7) & 0x1F;
            match ((op >> 5) & 3, i) {
                (0, i) => v << i,
                (1, 0) => 0,
                (1, i) => v >> i,
                (2, 0) => ((v as i32) >> 31) as u32,
                (2, i) => ((v as i32) >> i) as u32,
                (_, 0) => u32::from(self.flag(FLAG_C)) << 31 | v >> 1,
                (_, i) => v.rotate_right(i),
            }
        } else {
            op & 0xFFF
        };
        let base = self.r[rn];
        let indexed = if up {
            base.wrapping_add(offset)
        } else {
            base.wrapping_sub(offset)
        };
        let address = if pre { indexed } else { base };
        let write = !pre || wb;
        if load {
            if write {
                self.writeback(rn, indexed)?;
            }
            let v = if byte {
                self.ld8(address)?
            } else {
                self.ld32(address)?
            };
            self.r[rd] = v;
            self.load_done(rd)
        } else {
            let mut d = self.r[rd];
            if rd == 15 {
                d = d.wrapping_add(4);
            }
            if byte {
                self.st8(address, d)?;
            } else {
                self.st32(address, d)?;
            }
            self.add_ns32();
            if write {
                self.writeback(rn, indexed)?;
            }
            Ok(())
        }
    }

    /// LDM/STM, including user-bank and exception-return variants.
    fn arm_block(&mut self, op: u32) -> Result<()> {
        let before = op & (1 << 24) != 0;
        let up = op & (1 << 23) != 0;
        let user = op & (1 << 22) != 0;
        let wb = op & (1 << 21) != 0;
        let load = op & (1 << 20) != 0;
        let rn = ((op >> 16) & 0xF) as usize;
        let list = op & 0xFFFF;
        let base = self.r[rn];
        if load {
            let switch = user && list & 0x8000 == 0 && list != 0;
            let saved = self.mode;
            if switch {
                self.set_privilege_mode(MODE_SYSTEM);
            }
            let address = self.load_multiple(base, list, !up, before)?;
            if wb && list & (1 << rn) == 0 {
                self.r[rn] = address;
            }
            if switch {
                self.set_privilege_mode(saved);
            } else if user && has_spsr(self.cpsr & 0x1F) {
                self.restore_cpsr();
            }
            self.add_ns32();
            if list & 0x8000 != 0 || list == 0 {
                self.branch_current()?;
            }
        } else {
            let saved = self.mode;
            if user {
                self.set_privilege_mode(MODE_SYSTEM);
            }
            let address = self.store_multiple(base, list, !up, before)?;
            if wb {
                self.r[rn] = address;
            }
            if user {
                self.set_privilege_mode(saved);
            }
            self.add_ns32();
        }
        Ok(())
    }

    /// `GBALoadMultiple`: addresses, empty register list (PC, +64) and wait cycles.
    pub(crate) fn load_multiple(
        &mut self,
        start: u32,
        mask: u32,
        dec: bool,
        before: bool,
    ) -> Result<u32> {
        let (mut address, pop, offset) = multiple_start(start, mask, dec, before);
        let misalign = address & 3;
        if address >> 24 < 14 {
            address &= !3;
        }
        let mut wait = self.multiple_base_wait(address);
        if mask == 0 {
            let (v, _) = self.mem_load32(address)?;
            self.r[15] = v;
            wait += 16 + self.seq32_wait(address) as i64;
            address = address.wrapping_add(64);
        }
        for i in 0..16 {
            if mask & (1 << i) != 0 {
                let (v, _) = self.mem_load32(address)?;
                self.r[i] = v;
                wait += 1 + self.seq32_wait(address) as i64;
                address = address.wrapping_add(4);
            }
        }
        self.icycles += wait + 1;
        Ok(multiple_end(address, pop, offset, dec, before) | misalign)
    }

    /// GBAStoreMultiple stores PC+4; empty register lists use PC plus instruction width.
    pub(crate) fn store_multiple(
        &mut self,
        start: u32,
        mask: u32,
        dec: bool,
        before: bool,
    ) -> Result<u32> {
        let (mut address, pop, offset) = multiple_start(start, mask, dec, before);
        let misalign = address & 3;
        if address >> 24 < 14 {
            address &= !3;
        }
        let mut wait = self.multiple_base_wait(address);
        if mask == 0 {
            let v = self.r[15].wrapping_add(if self.thumb { 2 } else { 4 });
            self.mem_store32(address, v)?;
            wait += 16 + self.seq32_wait(address) as i64;
            address = address.wrapping_add(64);
        }
        for i in 0..16 {
            if mask & (1 << i) != 0 {
                let mut v = self.r[i];
                if i == 15 {
                    v = v.wrapping_add(4);
                }
                self.mem_store32(address, v)?;
                wait += 1 + self.seq32_wait(address) as i64;
                address = address.wrapping_add(4);
            }
        }
        self.icycles += wait;
        Ok(multiple_end(address, pop, offset, dec, before) | misalign)
    }

    // Timed CPU accesses: region wait plus access cost.
    pub(crate) fn ld32(&mut self, a: u32) -> Result<u32> {
        let (v, w) = self.mem_load32(a)?;
        self.icycles += w as i64 + 2;
        Ok(v)
    }
    pub(crate) fn ld16(&mut self, a: u32) -> Result<u32> {
        let (v, w) = self.mem_load16(a)?;
        self.icycles += w as i64 + 2;
        Ok(v)
    }
    pub(crate) fn ld8(&mut self, a: u32) -> Result<u32> {
        let (v, w) = self.mem_load8(a)?;
        self.icycles += w as i64 + 2;
        Ok(v)
    }
    pub(crate) fn st32(&mut self, a: u32, v: u32) -> Result<()> {
        let w = self.mem_store32(a, v)?;
        self.icycles += w as i64 + 1;
        Ok(())
    }
    pub(crate) fn st16(&mut self, a: u32, v: u32) -> Result<()> {
        let w = self.mem_store16(a, v)?;
        self.icycles += w as i64 + 1;
        Ok(())
    }
    pub(crate) fn st8(&mut self, a: u32, v: u32) -> Result<()> {
        let w = self.mem_store8(a, v)?;
        self.icycles += w as i64 + 1;
        Ok(())
    }
}

fn multiple_start(start: u32, mask: u32, dec: bool, before: bool) -> (u32, u32, u32) {
    let pop = mask.count_ones();
    let mut address = start;
    let offset: u32 = if dec { 4u32.wrapping_neg() } else { 4 };
    if dec {
        address = address.wrapping_sub((pop << 2).wrapping_sub(4));
    }
    if before {
        address = address.wrapping_add(offset);
    }
    (address, pop, offset)
}

fn multiple_end(mut address: u32, pop: u32, offset: u32, dec: bool, before: bool) -> u32 {
    if before {
        address = address.wrapping_sub(offset);
    }
    if dec {
        address = address.wrapping_sub((pop << 2) + 4);
    }
    address
}

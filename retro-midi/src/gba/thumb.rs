// SPDX-License-Identifier: MPL-2.0
// Based on mGBA, copyright (c) 2013-2014 Jeffrey Pfau.
// Rust adaptation, November 2026; see backend/gba-hle/ORIGIN.md and LICENSE.
//! ARMv4T Thumb instruction set: shifts, arithmetic, immediate and register ALU operations, high
//! registers and BX, PC/SP-relative loads, transfers, stack operations, conditional and
//! unconditional branches, two-part BL and SWI. Follows the public mGBA instruction definitions.
use super::Gba;
use super::arm::mul_wait_signed;
use super::cpu::FLAG_C;
use crate::Result;

impl Gba {
    /// `ThumbStep`.
    pub(crate) fn thumb_step(&mut self) -> Result<()> {
        let opcode = self.prefetch[0];
        self.prefetch[0] = self.prefetch[1];
        self.r[15] = self.r[15].wrapping_add(2);
        self.prefetch[1] = self.fetch16(self.r[15]);
        self.icycles += 1 + self.bus.active_s16() as i64;
        self.thumb_execute(opcode & 0xFFFF)
    }

    fn add_ns16(&mut self) {
        self.icycles += self.bus.active_n16() as i64 - self.bus.active_s16() as i64;
    }

    fn thumb_branch(&mut self) -> Result<()> {
        let c = self.write_pc_thumb()?;
        self.icycles += c as i64;
        Ok(())
    }

    pub(crate) fn thumb_execute(&mut self, op: u32) -> Result<()> {
        let rd = (op & 7) as usize;
        let rs = ((op >> 3) & 7) as usize;
        match op >> 11 {
            0..=2 => {
                let imm = (op >> 6) & 0x1F;
                let v = self.r[rs];
                let c = self.flag(FLAG_C);
                let (d, c) = match (op >> 11, imm) {
                    (0, 0) => (v, c),
                    (0, i) => (v << i, (v >> (32 - i)) & 1 != 0),
                    (1, 0) => (0, v >> 31 != 0),
                    (1, i) => (v >> i, (v >> (i - 1)) & 1 != 0),
                    (_, 0) => {
                        let sign = v >> 31 != 0;
                        (if sign { u32::MAX } else { 0 }, sign)
                    }
                    (_, i) => (((v as i32) >> i) as u32, (v >> (i - 1)) & 1 != 0),
                };
                self.r[rd] = d;
                self.set_flag(FLAG_C, c);
                self.set_nz(d);
            }
            3 => {
                let n = self.r[rs];
                let m = if op & (1 << 10) != 0 {
                    (op >> 6) & 7
                } else {
                    self.r[((op >> 6) & 7) as usize]
                };
                if op & (1 << 9) != 0 {
                    let d = n.wrapping_sub(m);
                    self.r[rd] = d;
                    self.flags_sub(n, m, d, false);
                } else {
                    let d = n.wrapping_add(m);
                    self.r[rd] = d;
                    self.flags_add(n, m, d);
                }
            }
            4..=7 => {
                let rd = ((op >> 8) & 7) as usize;
                let imm = op & 0xFF;
                let n = self.r[rd];
                match op >> 11 {
                    4 => {
                        self.r[rd] = imm;
                        self.set_nz(imm);
                    }
                    5 => self.flags_sub(n, imm, n.wrapping_sub(imm), false),
                    6 => {
                        let d = n.wrapping_add(imm);
                        self.r[rd] = d;
                        self.flags_add(n, imm, d);
                    }
                    _ => {
                        let d = n.wrapping_sub(imm);
                        self.r[rd] = d;
                        self.flags_sub(n, imm, d, false);
                    }
                }
            }
            8 if op & (1 << 10) == 0 => self.thumb_alu(op, rd, rs),
            8 => return self.thumb_hi(op),
            9 => {
                let rd = ((op >> 8) & 7) as usize;
                let address = (self.r[15] & !3).wrapping_add((op & 0xFF) << 2);
                self.r[rd] = self.ld32(address)?;
                self.add_ns16();
            }
            10 | 11 => {
                let address = self.r[rs].wrapping_add(self.r[((op >> 6) & 7) as usize]);
                match (op >> 9) & 7 {
                    0 => self.st32(address, self.r[rd])?,
                    1 => self.st16(address, self.r[rd])?,
                    2 => self.st8(address, self.r[rd])?,
                    3 => self.r[rd] = self.ld8(address)? as u8 as i8 as i32 as u32,
                    4 => self.r[rd] = self.ld32(address)?,
                    5 => self.r[rd] = self.ld16(address)?,
                    6 => self.r[rd] = self.ld8(address)?,
                    _ => {
                        let v = self.ld16(address)?;
                        self.r[rd] = if address & 1 != 0 {
                            v as u8 as i8 as i32 as u32
                        } else {
                            v as u16 as i16 as i32 as u32
                        };
                    }
                }
                self.add_ns16();
            }
            12..=17 => {
                let imm = (op >> 6) & 0x1F;
                let base = self.r[rs];
                match op >> 11 {
                    12 => self.st32(base.wrapping_add(imm * 4), self.r[rd])?,
                    13 => self.r[rd] = self.ld32(base.wrapping_add(imm * 4))?,
                    14 => self.st8(base.wrapping_add(imm), self.r[rd])?,
                    15 => self.r[rd] = self.ld8(base.wrapping_add(imm))?,
                    16 => self.st16(base.wrapping_add(imm * 2), self.r[rd])?,
                    _ => self.r[rd] = self.ld16(base.wrapping_add(imm * 2))?,
                }
                self.add_ns16();
            }
            18..=21 => {
                let rd = ((op >> 8) & 7) as usize;
                let imm = (op & 0xFF) << 2;
                match op >> 11 {
                    18 => {
                        self.st32(self.r[13].wrapping_add(imm), self.r[rd])?;
                        self.add_ns16();
                    }
                    19 => {
                        self.r[rd] = self.ld32(self.r[13].wrapping_add(imm))?;
                        self.add_ns16();
                    }
                    20 => self.r[rd] = (self.r[15] & !3).wrapping_add(imm),
                    _ => self.r[rd] = self.r[13].wrapping_add(imm),
                }
            }
            22 | 23 => return self.thumb_misc(op),
            24 | 25 => {
                let rn = ((op >> 8) & 7) as usize;
                let list = op & 0xFF;
                if op >> 11 == 24 {
                    let address = self.store_multiple(self.r[rn], list, false, false)?;
                    self.add_ns16();
                    self.r[rn] = address;
                } else {
                    let address = self.load_multiple(self.r[rn], list, false, false)?;
                    self.add_ns16();
                    if list == 0 {
                        self.thumb_branch()?;
                    }
                    if list & (1 << rn) == 0 {
                        self.r[rn] = address;
                    }
                }
            }
            26 | 27 => {
                let cond = (op >> 8) & 0xF;
                match cond {
                    0xE => return Err(self.undefined(op)),
                    0xF => return self.swi(op & 0xFF),
                    _ => {
                        if self.condition(cond) {
                            let offset = ((op & 0xFF) as u8 as i8 as i32 as u32) << 1;
                            self.r[15] = self.r[15].wrapping_add(offset);
                            self.thumb_branch()?;
                        }
                    }
                }
            }
            28 => {
                let offset = ((((op & 0x7FF) << 5) as u16 as i16) as i32 >> 4) as u32;
                self.r[15] = self.r[15].wrapping_add(offset);
                self.thumb_branch()?;
            }
            // ARMv5 BLX suffix is treated as NOP, as in mGBA.
            29 if op & 0xFFC0 == 0xE800 => {}
            29 => return Err(self.undefined(op)),
            30 => {
                let offset = ((((op & 0x7FF) << 5) as u16 as i16) as i32) << 7;
                self.r[14] = self.r[15].wrapping_add(offset as u32);
            }
            _ => {
                let pc = self.r[15];
                self.r[15] = self.r[14].wrapping_add((op & 0x7FF) << 1);
                self.r[14] = pc.wrapping_sub(1);
                self.thumb_branch()?;
            }
        }
        Ok(())
    }

    /// Format 4: ALU operations between low registers.
    fn thumb_alu(&mut self, op: u32, rd: usize, rn: usize) {
        let d = self.r[rd];
        let n = self.r[rn];
        let c = self.flag(FLAG_C);
        match (op >> 6) & 0xF {
            0x0 => self.logic(rd, d & n),
            0x1 => self.logic(rd, d ^ n),
            kind @ 0x2..=0x4 | kind @ 0x7 => {
                let s = n & 0xFF;
                let (v, carry) = if s == 0 {
                    (d, c)
                } else {
                    match kind {
                        0x2 => match s {
                            1..=31 => (d << s, (d >> (32 - s)) & 1 != 0),
                            32 => (0, d & 1 != 0),
                            _ => (0, false),
                        },
                        0x3 => match s {
                            1..=31 => (d >> s, (d >> (s - 1)) & 1 != 0),
                            32 => (0, d >> 31 != 0),
                            _ => (0, false),
                        },
                        0x4 => match s {
                            1..=31 => (((d as i32) >> s) as u32, (d >> (s - 1)) & 1 != 0),
                            _ if d >> 31 != 0 => (u32::MAX, true),
                            _ => (0, false),
                        },
                        _ => match s & 0x1F {
                            0 => (d, d >> 31 != 0),
                            r => (d.rotate_right(r), (d >> (r - 1)) & 1 != 0),
                        },
                    }
                };
                self.icycles += 1;
                self.set_flag(FLAG_C, carry);
                self.logic(rd, v);
            }
            0x5 => {
                let r = d.wrapping_add(n).wrapping_add(u32::from(c));
                self.r[rd] = r;
                self.flags_add(d, n, r);
            }
            0x6 => {
                let r = d.wrapping_sub(n).wrapping_sub(u32::from(!c));
                self.r[rd] = r;
                self.flags_sub(d, n, r, !c);
            }
            0x8 => self.set_nz(d & n),
            0x9 => {
                let r = 0u32.wrapping_sub(n);
                self.r[rd] = r;
                self.flags_sub(0, n, r, false);
            }
            0xA => self.flags_sub(d, n, d.wrapping_sub(n), false),
            0xB => self.flags_add(d, n, d.wrapping_add(n)),
            0xC => self.logic(rd, d | n),
            0xD => {
                self.icycles += mul_wait_signed(d);
                self.logic(rd, d.wrapping_mul(n));
                self.add_ns16();
            }
            0xE => self.logic(rd, d & !n),
            _ => self.logic(rd, !n),
        }
    }

    fn logic(&mut self, rd: usize, v: u32) {
        self.r[rd] = v;
        self.set_nz(v);
    }

    /// Format 5: high-register ADD/CMP/MOV and BX.
    fn thumb_hi(&mut self, op: u32) -> Result<()> {
        let rd = ((op & 7) | ((op >> 4) & 8)) as usize;
        let rm = ((op >> 3) & 0xF) as usize;
        match (op >> 8) & 3 {
            0 => {
                self.r[rd] = self.r[rd].wrapping_add(self.r[rm]);
                if rd == 15 {
                    self.thumb_branch()?;
                }
            }
            1 => {
                let (d, m) = (self.r[rd], self.r[rm]);
                self.flags_sub(d, m, d.wrapping_sub(m), false);
            }
            2 => {
                self.r[rd] = self.r[rm];
                if rd == 15 {
                    self.thumb_branch()?;
                }
            }
            _ if op & 0x80 == 0 => {
                let target = self.r[rm];
                self.set_exec_thumb(target & 1 != 0);
                self.r[15] = target & !1;
                self.branch_current()?;
            }
            _ => return Err(self.undefined(op)),
        }
        Ok(())
    }

    /// Format 13/14 : ajustement de SP, PUSH/POP.
    fn thumb_misc(&mut self, op: u32) -> Result<()> {
        let list = op & 0xFF;
        match (op >> 8) & 0xF {
            0x0 => {
                let imm = (op & 0x7F) << 2;
                self.r[13] = if op & 0x80 == 0 {
                    self.r[13].wrapping_add(imm)
                } else {
                    self.r[13].wrapping_sub(imm)
                };
            }
            0x4 | 0x5 => {
                let mask = if op & 0x100 != 0 {
                    list | 1 << 14
                } else {
                    list
                };
                let address = self.store_multiple(self.r[13], mask, true, true)?;
                self.add_ns16();
                self.r[13] = address;
            }
            0xC | 0xD => {
                let pc = op & 0x100 != 0;
                let mask = if pc { list | 1 << 15 } else { list };
                let address = self.load_multiple(self.r[13], mask, false, false)?;
                self.add_ns16();
                self.r[13] = address;
                if pc {
                    self.thumb_branch()?;
                }
            }
            _ => return Err(self.undefined(op)),
        }
        Ok(())
    }
}

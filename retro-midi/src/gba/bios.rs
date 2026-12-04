// SPDX-License-Identifier: MPL-2.0
// Based on mGBA, copyright (c) 2013-2015 Jeffrey Pfau.
// Rust adaptation, November 2026; see backend/gba-hle/ORIGIN.md and LICENSE.
//! HLE BIOS SWI services. The ARM HLE image handles Halt, IntrWait, VBlankIntrWait, CpuSet,
//! CpuFastSet, SoundDriverGetJumpList and delay loops. Rust implements reset, arithmetic, affine
//! transforms, unpacking, decompression, differential decoding and MidiKey2Freq. Stop, SoundBias
//! and the other listed sound services are no-ops, matching mGBA stubs.
use super::Gba;
use super::cpu::{MODE_IRQ, MODE_SVC, MODE_SYSTEM};
use crate::Result;

const BIOS_CHECKSUM: u32 = 0xBAAE_187F;

impl Gba {
    /// GBASwi16 and GBASwi32 use an eight-bit service number.
    pub(crate) fn swi(&mut self, number: u32) -> Result<()> {
        match number {
            0xF0 => {
                self.r[11] = self.bus.bios_stall;
                return Ok(());
            }
            0xFA => return Ok(()),
            _ => {}
        }
        let (r0, r1, r2) = (self.r[0], self.r[1], self.r[2]);
        let mut stall = false;
        match number {
            0x00 => self.soft_reset()?,
            0x01 => self.register_ram_reset()?,
            0x02 | 0x04 | 0x05 | 0x2A => return self.raise_swi(),
            0x06 => {
                stall = true;
                self.div(r0 as i32, r1 as i32);
            }
            0x07 => {
                stall = true;
                self.div(r1 as i32, r0 as i32);
            }
            0x08 => {
                stall = true;
                let (v, c) = sqrt(r0);
                self.r[0] = v;
                self.bus.bios_stall = c;
            }
            0x09 => {
                stall = true;
                let (v, a, b, c) = arctan(r0 as i32);
                self.r[0] = v as i32 as u32;
                self.r[1] = a as u32;
                self.r[3] = b as u32;
                self.bus.bios_stall = c;
            }
            0x0A => {
                stall = true;
                let (v, a, c) = arctan2(r0 as i32, r1 as i32);
                self.r[0] = u32::from(v);
                if let Some(a) = a {
                    self.r[1] = a as u32;
                }
                if let Some(c) = c {
                    self.bus.bios_stall = c;
                }
                self.r[3] = 0x170;
            }
            0x0B | 0x0C => {
                // Ignore CpuSet calls with a BIOS source.
                if r0 >> 24 >= 2 {
                    return self.raise_swi();
                }
            }
            0x0D => {
                self.r[0] = BIOS_CHECKSUM;
                self.r[1] = 1;
                self.r[3] = 0x4000;
            }
            0x0E => self.bg_affine_set()?,
            0x0F => self.obj_affine_set()?,
            0x10 if r0 >= 0x0200_0000 => self.unbitpack()?,
            0x11 | 0x12 if r0 & 0x0E00_0000 != 0 => {
                stall = true;
                self.unlz77(if number == 0x11 { 1 } else { 2 })?;
            }
            0x13 if r0 & 0x0E00_0000 != 0 => self.unhuffman()?,
            0x14 | 0x15 if r0 & 0x0E00_0000 != 0 => {
                self.unrl(if number == 0x14 { 1 } else { 2 })?
            }
            0x16..=0x18 if r0 & 0x0E00_0000 != 0 => {
                let inwidth = if number == 0x18 { 2 } else { 1 };
                let outwidth = if number == 0x16 { 1 } else { 2 };
                self.unfilter(inwidth, outwidth)?;
            }
            0x1F => self.midi_key_2_freq(r1, r2)?,
            _ => {}
        }
        if stall {
            if self.bus.bios_stall >= 18 {
                self.bus.bios_stall -= 18;
                self.now += u64::from(self.bus.bios_stall & 3);
                self.bus.bios_stall &= !3;
                self.raise_swi()?;
            } else {
                self.now += u64::from(self.bus.bios_stall);
                stall = false;
            }
        }
        if !stall {
            let ret = if self.thumb {
                self.bus.active_n16() + self.bus.active_s16()
            } else {
                self.bus.active_n32() + self.bus.active_s32()
            };
            self.now += 45 + self.bus.active_n16() + ret;
        }
        self.set_bios_prefetch(0xE3A0_2004);
        Ok(())
    }

    fn soft_reset(&mut self) -> Result<()> {
        self.set_privilege_mode(MODE_IRQ);
        self.spsr = 0;
        self.r[14] = 0;
        self.r[13] = 0x0300_7FA0;
        self.set_privilege_mode(MODE_SVC);
        self.spsr = 0;
        self.r[14] = 0;
        self.r[13] = 0x0300_7FE0;
        self.set_privilege_mode(MODE_SYSTEM);
        self.r[14] = 0;
        self.r[13] = 0x0300_7F00;
        let flag = self.iwram_byte(0x7FFA) as i8;
        self.clear_iwram_tail();
        self.r[15] = if flag != 0 { 0x0200_0000 } else { 0x0800_0000 };
        self.set_exec_thumb(false);
        self.write_pc_arm()?;
        Ok(())
    }

    fn clear_iwram_tail(&mut self) {
        for a in 0x0300_7E00u32..0x0300_8000 {
            let _ = self.mem_store8(a, 0);
        }
    }

    fn register_ram_reset(&mut self) -> Result<()> {
        let regs = self.r[0];
        self.mem_store16(0x0400_0000, 0x0080)?;
        if regs & 0x01 != 0 {
            self.clear_ewram();
        }
        if regs & 0x02 != 0 {
            self.clear_iwram(0x8000 - 0x200);
        }
        if regs & 0x04 != 0 {
            self.clear_palette();
        }
        if regs & 0x08 != 0 {
            self.clear_vram();
        }
        if regs & 0x10 != 0 {
            self.clear_oam();
        }
        if regs & 0x20 != 0 {
            for (reg, v) in [(0x128, 0), (0x134, 0x8000), (0x12A, 0), (0x140, 0)] {
                self.mem_store16(0x0400_0000 | reg, v)?;
            }
            self.mem_store32(0x0400_0150, 0)?;
            self.mem_store32(0x0400_0154, 0)?;
        }
        if regs & 0x40 != 0 {
            for reg in [
                0x060, 0x062, 0x064, 0x068, 0x06C, 0x070, 0x072, 0x074, 0x078, 0x07C, 0x080, 0x082,
                0x084,
            ] {
                self.mem_store16(0x0400_0000 | reg, 0)?;
            }
            self.mem_store16(0x0400_0088, 0x200)?;
            self.clear_wave();
        }
        if regs & 0x80 != 0 {
            let mut writes: Vec<(u32, u32, bool)> = vec![(0x004, 0, false), (0x006, 0, false)];
            for reg in (0x008..=0x01E).step_by(2) {
                writes.push((reg, 0, false));
            }
            for (base, _) in [(0x020u32, 0), (0x030, 0)] {
                writes.extend([
                    (base, 0x100, false),
                    (base + 2, 0, false),
                    (base + 4, 0, false),
                    (base + 6, 0x100, false),
                    (base + 8, 0, true),
                    (base + 12, 0, true),
                ]);
            }
            for reg in [
                0x040, 0x042, 0x044, 0x046, 0x048, 0x04A, 0x04C, 0x050, 0x052, 0x054,
            ] {
                writes.push((reg, 0, false));
            }
            for reg in (0x0B0..=0x0DE).step_by(2) {
                writes.push((reg, 0, false));
            }
            for reg in (0x100..=0x10E).step_by(2) {
                writes.push((reg, 0, false));
            }
            writes.extend([
                (0x200, 0, false),
                (0x202, 0xFFFF, false),
                (0x204, 0, false),
                (0x208, 0, false),
            ]);
            for (reg, v, wide) in writes {
                if wide {
                    self.mem_store32(0x0400_0000 | reg, v)?;
                } else {
                    self.mem_store16(0x0400_0000 | reg, v)?;
                }
            }
        }
        Ok(())
    }

    fn div(&mut self, num: i32, denom: i32) {
        if denom == 0 {
            self.r[0] = if num < 0 { u32::MAX } else { 1 };
            self.r[1] = num as u32;
            self.r[3] = 1;
        } else if denom == -1 && num == i32::MIN {
            self.r[0] = i32::MIN as u32;
            self.r[1] = 0;
            self.r[3] = i32::MIN as u32;
        } else {
            let q = num.wrapping_div(denom);
            self.r[0] = q as u32;
            self.r[1] = num.wrapping_rem(denom) as u32;
            self.r[3] = q.unsigned_abs();
        }
        let loops = (denom as u32).leading_zeros() as i32 - (num as u32).leading_zeros() as i32;
        self.bus.bios_stall = (4 + 13 * loops.max(1) + 7) as u32;
    }

    // Untimed reads and writes, equivalent to a null cycleCounter.
    fn rd8(&mut self, a: u32) -> Result<u32> {
        Ok(self.mem_load8(a)?.0)
    }
    fn rd16(&mut self, a: u32) -> Result<u32> {
        Ok(self.mem_load16(a)?.0)
    }
    fn rd32(&mut self, a: u32) -> Result<u32> {
        Ok(self.mem_load32(a)?.0)
    }

    fn bg_affine_set(&mut self) -> Result<()> {
        let mut count = affine_count(self.r[2])?;
        let mut offset = self.r[0];
        let mut dest = self.r[1];
        while count != 0 {
            count -= 1;
            let ox = self.rd32(offset)? as i32 as f32 / 256.0;
            let oy = self.rd32(offset.wrapping_add(4))? as i32 as f32 / 256.0;
            let cx = f32::from(self.rd16(offset.wrapping_add(8))? as i16);
            let cy = f32::from(self.rd16(offset.wrapping_add(10))? as i16);
            let sx = f32::from(self.rd16(offset.wrapping_add(12))? as i16) / 256.0;
            let sy = f32::from(self.rd16(offset.wrapping_add(14))? as i16) / 256.0;
            let theta =
                (self.rd16(offset.wrapping_add(16))? >> 8) as f32 / 128.0 * std::f32::consts::PI;
            offset = offset.wrapping_add(20);
            let (a, b, c, d) = (
                theta.cos() * sx,
                theta.sin() * -sx,
                theta.sin() * sy,
                theta.cos() * sy,
            );
            let rx = ox - (a * cx + b * cy);
            let ry = oy - (c * cx + d * cy);
            self.mem_store16(dest, (a * 256.0) as i32 as u32)?;
            self.mem_store16(dest.wrapping_add(2), (b * 256.0) as i32 as u32)?;
            self.mem_store16(dest.wrapping_add(4), (c * 256.0) as i32 as u32)?;
            self.mem_store16(dest.wrapping_add(6), (d * 256.0) as i32 as u32)?;
            self.mem_store32(dest.wrapping_add(8), (rx * 256.0) as i32 as u32)?;
            self.mem_store32(dest.wrapping_add(12), (ry * 256.0) as i32 as u32)?;
            dest = dest.wrapping_add(16);
        }
        Ok(())
    }

    fn obj_affine_set(&mut self) -> Result<()> {
        let mut count = affine_count(self.r[2])?;
        let mut offset = self.r[0];
        let mut dest = self.r[1];
        let diff = self.r[3];
        while count != 0 {
            count -= 1;
            let sx = f32::from(self.rd16(offset)? as i16) / 256.0;
            let sy = f32::from(self.rd16(offset.wrapping_add(2))? as i16) / 256.0;
            let theta =
                (self.rd16(offset.wrapping_add(4))? >> 8) as f32 / 128.0 * std::f32::consts::PI;
            offset = offset.wrapping_add(8);
            let (a, b, c, d) = (
                theta.cos() * sx,
                theta.sin() * -sx,
                theta.sin() * sy,
                theta.cos() * sy,
            );
            self.mem_store16(dest, (a * 256.0) as i32 as u32)?;
            self.mem_store16(dest.wrapping_add(diff), (b * 256.0) as i32 as u32)?;
            self.mem_store16(
                dest.wrapping_add(diff.wrapping_mul(2)),
                (c * 256.0) as i32 as u32,
            )?;
            self.mem_store16(
                dest.wrapping_add(diff.wrapping_mul(3)),
                (d * 256.0) as i32 as u32,
            )?;
            dest = dest.wrapping_add(diff.wrapping_mul(4));
        }
        Ok(())
    }

    fn midi_key_2_freq(&mut self, r1: u32, r2: u32) -> Result<()> {
        let old = self.set_active_bios_for_read(Some(0));
        let key = self.rd32(self.r[0].wrapping_add(4));
        self.set_active_bios_for_read(Some(old));
        let key = key?;
        let exp = (180.0 - r1 as i32 as f32 - r2 as i32 as f32 / 256.0) / 12.0;
        self.r[0] = (key as f32 / exp.exp2()) as i64 as u32;
        Ok(())
    }

    fn unlz77(&mut self, width: u32) -> Result<()> {
        let mut source = self.r[0];
        let mut dest = self.r[1];
        let mut cycles: i64 = 20;
        let (header, w) = self.mem_load32(source)?;
        cycles += w as i64 + 2;
        let mut remaining = ((header & 0xFFFF_FF00) >> 8) as i32;
        source = source.wrapping_add(4);
        let mut blocks = 0;
        let mut blockheader = 0u32;
        let mut halfword = 0u32;
        let ld8 = |gba: &mut Self, a: u32, cycles: &mut i64| -> Result<u32> {
            let (v, w) = gba.mem_load8(a)?;
            *cycles += w as i64 + 2;
            Ok(v)
        };
        while remaining > 0 {
            cycles += 14;
            if blocks != 0 {
                cycles += 18;
                if blockheader & 0x80 != 0 {
                    let block = ld8(self, source.wrapping_add(1), &mut cycles)?
                        | ld8(self, source, &mut cycles)? << 8;
                    source = source.wrapping_add(2);
                    let mut disp = dest.wrapping_sub(block & 0x0FFF).wrapping_sub(1);
                    let mut bytes = (block >> 12) + 3;
                    while bytes > 0 {
                        bytes -= 1;
                        cycles += 10;
                        if remaining != 0 {
                            remaining -= 1;
                        }
                        if width == 2 {
                            let (v, w) = self.mem_load16(disp & !1)?;
                            cycles += w as i64 + 2;
                            let byte = (v as u16 as i16 as i32 >> ((disp & 1) * 8)) as u32;
                            if dest & 1 != 0 {
                                halfword |= byte << 8;
                                cycles += self.mem_store16(dest ^ 1, halfword)? as i64 + 1;
                            } else {
                                halfword = byte & 0xFF;
                            }
                            cycles += 4;
                        } else {
                            let byte = ld8(self, disp, &mut cycles)?;
                            cycles += self.mem_store8(dest, byte)? as i64 + 1;
                        }
                        disp = disp.wrapping_add(1);
                        dest = dest.wrapping_add(1);
                    }
                } else {
                    let byte = ld8(self, source, &mut cycles)?;
                    source = source.wrapping_add(1);
                    if width == 2 {
                        if dest & 1 != 0 {
                            halfword |= byte << 8;
                            cycles += self.mem_store16(dest ^ 1, halfword)? as i64 + 1;
                        } else {
                            halfword = byte;
                        }
                    } else {
                        cycles += self.mem_store8(dest, byte)? as i64 + 1;
                    }
                    dest = dest.wrapping_add(1);
                    remaining -= 1;
                }
                blockheader <<= 1;
                blocks -= 1;
            } else {
                blockheader = ld8(self, source, &mut cycles)?;
                source = source.wrapping_add(1);
                blocks = 8;
            }
        }
        self.r[0] = source;
        self.r[1] = dest;
        self.r[3] = 0;
        self.bus.bios_stall = cycles.clamp(0, i64::from(u32::MAX)) as u32;
        Ok(())
    }

    fn unhuffman(&mut self) -> Result<()> {
        let mut source = self.r[0] & !3;
        let mut dest = self.r[1];
        let header = self.rd32(source)?;
        let mut remaining = (header >> 8) as i32;
        let mut bits = header & 0xF;
        if bits == 0 {
            bits = 8;
        }
        if 32 % bits != 0 || bits == 1 {
            return Ok(());
        }
        let treesize = (self.rd8(source.wrapping_add(4))? << 1) + 1;
        let mut block = 0u32;
        let tree_base = source.wrapping_add(5);
        source = source.wrapping_add(5 + treesize);
        let mut pointer = tree_base;
        let mut node = self.rd8(pointer)?;
        let mut seen = 0;
        let mut words = 0u32;
        while remaining > 0 {
            words += 1;
            if words > 0x0100_0000 {
                return Err("Huffman BIOS : arbre ou flux invalide".into());
            }
            let mut stream = self.rd32(source)?;
            source = source.wrapping_add(4);
            let mut left = 32;
            while left > 0 && remaining > 0 {
                let next = (pointer & !1).wrapping_add((node & 0x3F) * 2 + 2);
                let read;
                if stream & 0x8000_0000 != 0 {
                    if node & 0x40 != 0 {
                        read = self.rd8(next.wrapping_add(1))?;
                    } else {
                        pointer = next.wrapping_add(1);
                        node = self.rd8(pointer)?;
                        left -= 1;
                        stream <<= 1;
                        continue;
                    }
                } else if node & 0x80 != 0 {
                    read = self.rd8(next)?;
                } else {
                    pointer = next;
                    node = self.rd8(pointer)?;
                    left -= 1;
                    stream <<= 1;
                    continue;
                }
                block |= (read & ((1 << bits) - 1)) << seen;
                seen += bits;
                pointer = tree_base;
                node = self.rd8(pointer)?;
                if seen == 32 {
                    seen = 0;
                    self.mem_store32(dest, block)?;
                    dest = dest.wrapping_add(4);
                    remaining -= 4;
                    block = 0;
                }
                left -= 1;
                stream <<= 1;
            }
        }
        self.r[0] = source;
        self.r[1] = dest;
        Ok(())
    }

    fn unrl(&mut self, width: u32) -> Result<()> {
        let mut source = self.r[0];
        let mut remaining = ((self.rd32(source & !3)? & 0xFFFF_FF00) >> 8) as i32;
        let mut padding = (4 - remaining) & 3;
        source = source.wrapping_add(4);
        let mut dest = self.r[1];
        let mut halfword = 0u32;
        while remaining > 0 {
            let mut header = self.rd8(source)?;
            source = source.wrapping_add(1);
            let compressed = header & 0x80 != 0;
            let block = if compressed {
                header = (header & 0x7F) + 3;
                let b = self.rd8(source)?;
                source = source.wrapping_add(1);
                b
            } else {
                header += 1;
                0
            };
            while header > 0 && remaining > 0 {
                header -= 1;
                remaining -= 1;
                let byte = if compressed {
                    block
                } else {
                    let b = self.rd8(source)?;
                    source = source.wrapping_add(1);
                    b
                };
                if width == 2 {
                    if dest & 1 != 0 {
                        halfword |= byte << 8;
                        self.mem_store16(dest ^ 1, halfword)?;
                    } else {
                        halfword = byte;
                    }
                } else {
                    self.mem_store8(dest, byte)?;
                }
                dest = dest.wrapping_add(1);
            }
        }
        if width == 2 {
            if dest & 1 != 0 {
                padding -= 1;
                dest = dest.wrapping_add(1);
            }
            while padding > 0 {
                self.mem_store16(dest, 0)?;
                padding -= 2;
                dest = dest.wrapping_add(2);
            }
        } else {
            while padding > 0 {
                padding -= 1;
                self.mem_store8(dest, 0)?;
                dest = dest.wrapping_add(1);
            }
        }
        self.r[0] = source;
        self.r[1] = dest;
        Ok(())
    }

    fn unfilter(&mut self, inwidth: u32, outwidth: u32) -> Result<()> {
        let mut source = self.r[0] & !3;
        let mut dest = self.r[1];
        let header = self.rd32(source)?;
        let mut remaining = (header >> 8) as i32;
        let mut halfword: u16 = 0;
        let mut old: u16 = 0;
        source = source.wrapping_add(4);
        while remaining > 0 {
            let mut new = if inwidth == 1 {
                self.rd8(source)? as u16
            } else {
                self.rd16(source)? as u16
            };
            new = new.wrapping_add(old);
            if outwidth > inwidth {
                halfword >>= 8;
                halfword |= new << 8;
                if source & 1 != 0 {
                    self.mem_store16(dest, u32::from(halfword))?;
                    dest = dest.wrapping_add(outwidth);
                    remaining -= outwidth as i32;
                }
            } else if outwidth == 1 {
                self.mem_store8(dest, u32::from(new))?;
                dest = dest.wrapping_add(outwidth);
                remaining -= outwidth as i32;
            } else {
                self.mem_store16(dest, u32::from(new))?;
                dest = dest.wrapping_add(outwidth);
                remaining -= outwidth as i32;
            }
            old = new;
            source = source.wrapping_add(inwidth);
        }
        self.r[0] = source;
        self.r[1] = dest;
        Ok(())
    }

    fn unbitpack(&mut self) -> Result<()> {
        let mut source = self.r[0];
        let mut dest = self.r[1];
        let info = self.r[2];
        let mut len = self.rd16(info)?;
        let src_width = self.rd8(info.wrapping_add(2))?;
        let dst_width = self.rd8(info.wrapping_add(3))?;
        if !matches!(src_width, 1 | 2 | 4 | 8) || !matches!(dst_width, 1 | 2 | 4 | 8 | 16 | 32) {
            return Ok(());
        }
        let bias = self.rd32(info.wrapping_add(4))?;
        let mut input = 0u32;
        let mut out = 0u32;
        let mut bits_left = 0i32;
        let mut eaten = 0u32;
        while len > 0 || bits_left != 0 {
            if bits_left == 0 {
                input = self.rd8(source)?;
                bits_left = 8;
                source = source.wrapping_add(1);
                len -= 1;
            }
            let mut scaled = input & ((1 << src_width) - 1);
            input >>= src_width;
            if scaled != 0 || bias & 0x8000_0000 != 0 {
                scaled = scaled.wrapping_add(bias & 0x7FFF_FFFF);
            }
            bits_left -= src_width as i32;
            out |= scaled.checked_shl(eaten).unwrap_or(0);
            eaten += dst_width;
            if eaten == 32 {
                self.mem_store32(dest, out)?;
                eaten = 0;
                out = 0;
                dest = dest.wrapping_add(4);
            }
        }
        self.r[0] = source;
        self.r[1] = dest;
        Ok(())
    }
}

fn mul_wait(r: i32) -> u32 {
    super::arm::mul_wait_signed(r as u32) as u32
}

/// ArcTan returns a 16-bit result, r1, r3 and cycle count.
fn arctan(i: i32) -> (i16, i32, i32, u32) {
    let mut cycles = 37 + mul_wait(i.wrapping_mul(i));
    let a = -(i.wrapping_mul(i) >> 14);
    cycles += mul_wait(0xA9i32.wrapping_mul(a));
    let mut b = (0xA9i32.wrapping_mul(a) >> 14) + 0x390;
    for k in [0x91C, 0xFB6, 0x16AA, 0x2081, 0x3651, 0xA2F9] {
        cycles += mul_wait(b.wrapping_mul(a));
        b = (b.wrapping_mul(a) >> 14).wrapping_add(k);
    }
    ((i.wrapping_mul(b) >> 16) as i16, a, b, cycles)
}

/// ArcTan2 returns a 16-bit result and optional r1 and cycle count.
fn arctan2(x: i32, y: i32) -> (u16, Option<i32>, Option<u32>) {
    if y == 0 {
        return (if x >= 0 { 0 } else { 0x8000 }, None, Some(11));
    }
    if x == 0 {
        return (if y >= 0 { 0x4000 } else { 0xC000 }, None, Some(11));
    }
    let ratio = |n: i32, d: i32| n.wrapping_shl(14).wrapping_div(d);
    // Base, sign, numerator and denominator following mGBA.
    let (base, sign, n, d) = if y >= 0 {
        if x >= 0 && x >= y {
            (0, 1, y, x)
        } else if x < 0 && x.wrapping_neg() >= y {
            (0x8000, 1, y, x)
        } else {
            (0x4000, -1, x, y)
        }
    } else if x <= 0 && x.wrapping_neg() > y.wrapping_neg() {
        (0x8000, 1, y, x)
    } else if x > 0 && x >= y.wrapping_neg() {
        (0x10000, 1, y, x)
    } else {
        (0xC000, -1, x, y)
    };
    let (v, a, _, c) = arctan(ratio(n, d));
    let value = base + sign * i32::from(v);
    ((value & 0xFFFF) as u16, Some(a), Some(c))
}

fn affine_count(r2: u32) -> Result<i32> {
    if r2 > 0xFFFF {
        return Err("Calcul affine BIOS : nombre d'éléments invalide".into());
    }
    Ok(r2 as i32)
}

/// `_Sqrt` : (racine, cycles).
fn sqrt(x: u32) -> (u32, u32) {
    if x == 0 {
        return (0, 53);
    }
    let mut cycles = 15u32;
    let mut upper = x;
    let mut bound = 1u32;
    while bound < upper {
        upper >>= 1;
        bound <<= 1;
        cycles += 6;
    }
    loop {
        cycles += 6;
        upper = x;
        let mut accum = 0u32;
        let mut lower = bound;
        loop {
            cycles += 5;
            let old = lower;
            if lower <= upper >> 1 {
                lower <<= 1;
            }
            if old >= upper >> 1 {
                break;
            }
        }
        loop {
            cycles += 8;
            accum <<= 1;
            if upper >= lower {
                accum += 1;
                upper -= lower;
            }
            if lower == bound {
                break;
            }
            lower >>= 1;
        }
        let old = bound;
        bound = bound.wrapping_add(accum) >> 1;
        if bound >= old {
            bound = old;
            break;
        }
    }
    (bound, cycles)
}

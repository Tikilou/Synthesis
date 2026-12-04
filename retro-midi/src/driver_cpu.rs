// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MIDI-Ochre (mikeyvids and contributors), November 2026.
// See backend/midi-ochre/ORIGIN.md and LICENSE.
//! Bounded CPU cores for music drivers. No original audio is rendered.
//! Register-level transcription, not a cycle-accurate console emulator.
//! Adaptation of the pinned MIDI-Ochre algorithms; GPL-3.0-only.
use crate::{Cancellation, Result};
pub trait Bus {
    fn read(&self, a: u16) -> u8;
    fn write(&mut self, a: u16, v: u8);
}
const C: u8 = 1;
const Z: u8 = 2;
const V: u8 = 64;
const N: u8 = 128;
pub struct Mos {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    s: u8,
    p: u8,
    pc: u16,
}
impl Default for Mos {
    fn default() -> Self {
        Self {
            a: 0,
            x: 0,
            y: 0,
            s: 0xfd,
            p: 0x24,
            pc: 0,
        }
    }
}
impl Mos {
    fn f(&mut self, b: &impl Bus) -> u8 {
        let v = b.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }
    fn word(&mut self, b: &impl Bus) -> u16 {
        u16::from_le_bytes([self.f(b), self.f(b)])
    }
    fn zpword(b: &impl Bus, a: u8) -> u16 {
        u16::from_le_bytes([b.read(a.into()), b.read(a.wrapping_add(1).into())])
    }
    fn addr(&mut self, b: &impl Bus, m: u8) -> u16 {
        match m {
            0 => Self::zpword(b, self.f(b).wrapping_add(self.x)),
            1 => self.f(b).into(),
            2 => {
                let a = self.pc;
                self.pc = self.pc.wrapping_add(1);
                a
            }
            3 => self.word(b),
            4 => Self::zpword(b, self.f(b)).wrapping_add(self.y.into()),
            5 => self.f(b).wrapping_add(self.x).into(),
            6 => self.word(b).wrapping_add(self.y.into()),
            7 => self.word(b).wrapping_add(self.x.into()),
            _ => unreachable!(),
        }
    }
    fn nz(&mut self, v: u8) -> u8 {
        self.p = (self.p & !(N | Z)) | (v & N) | if v == 0 { Z } else { 0 };
        v
    }
    fn flag(&mut self, f: u8, on: bool) {
        self.p = (self.p & !f) | if on { f } else { 0 }
    }
    fn push(&mut self, b: &mut impl Bus, v: u8) {
        b.write(0x100 + u16::from(self.s), v);
        self.s = self.s.wrapping_sub(1)
    }
    fn pop(&mut self, b: &impl Bus) -> u8 {
        self.s = self.s.wrapping_add(1);
        b.read(0x100 + u16::from(self.s))
    }
    fn cmp(&mut self, a: u8, v: u8) {
        self.flag(C, a >= v);
        self.nz(a.wrapping_sub(v));
    }
    fn add(&mut self, v: u8) {
        let a = self.a;
        let r = u16::from(a) + u16::from(v) + u16::from(self.p & C);
        self.flag(C, r > 255);
        self.flag(V, (!(a ^ v) & (a ^ r as u8) & 128) != 0);
        self.a = self.nz(r as u8);
    }
    fn shift(&mut self, op: u8, v: u8) -> u8 {
        let c = self.p & C;
        let (r, carry) = match op {
            0 => (v << 1, v & 128 != 0),
            1 => ((v << 1) | c, v & 128 != 0),
            2 => (v >> 1, v & 1 != 0),
            _ => (v >> 1 | c << 7, v & 1 != 0),
        };
        self.flag(C, carry);
        self.nz(r)
    }
    fn step(&mut self, b: &mut impl Bus) -> Result<bool> {
        let op = self.f(b);
        if op & 3 == 1 {
            let group = op >> 5;
            let m = (op >> 2) & 7;
            if group == 4 && m == 2 {
                return Err("Opcode NSF non documenté".into());
            }
            let a = self.addr(b, m);
            if group == 4 {
                b.write(a, self.a);
            } else {
                let v = b.read(a);
                match group {
                    0 => self.a = self.nz(self.a | v),
                    1 => self.a = self.nz(self.a & v),
                    2 => self.a = self.nz(self.a ^ v),
                    3 => self.add(v),
                    5 => self.a = self.nz(v),
                    6 => self.cmp(self.a, v),
                    7 => self.add(!v),
                    _ => unreachable!(),
                }
            }
            return Ok(true);
        }
        match op {
            0x00 => return Ok(false),
            0xea => {}
            0x10 | 0x30 | 0x50 | 0x70 | 0x90 | 0xb0 | 0xd0 | 0xf0 => {
                let d = self.f(b) as i8;
                let f = [N, V, C, Z][usize::from(op >> 6)];
                if (self.p & f != 0) == (op & 0x20 != 0) {
                    self.pc = self.pc.wrapping_add_signed(i16::from(d));
                }
            }
            0x20 => {
                let a = self.word(b);
                let [l, h] = self.pc.wrapping_sub(1).to_le_bytes();
                self.push(b, h);
                self.push(b, l);
                self.pc = a;
            }
            0x60 => self.pc = u16::from_le_bytes([self.pop(b), self.pop(b)]).wrapping_add(1),
            0x40 => {
                self.p = (self.pop(b) & !0x30) | 0x20;
                self.pc = u16::from_le_bytes([self.pop(b), self.pop(b)])
            }
            0x4c => self.pc = self.word(b),
            0x6c => {
                let a = self.word(b);
                self.pc = u16::from_le_bytes([
                    b.read(a),
                    b.read((a & 0xff00) | u16::from((a as u8).wrapping_add(1))),
                ])
            }
            0x24 | 0x2c => {
                let a = if op == 0x24 {
                    self.f(b).into()
                } else {
                    self.word(b)
                };
                let v = b.read(a);
                self.p =
                    (self.p & !(N | V | Z)) | (v & (N | V)) | if v & self.a == 0 { Z } else { 0 }
            }
            0x18 => self.p &= !C,
            0x38 => self.p |= C,
            0x58 => self.p &= !4,
            0x78 => self.p |= 4,
            0xd8 => self.p &= !8,
            0xf8 => self.p |= 8,
            0xb8 => self.p &= !V,
            0x48 => self.push(b, self.a),
            0x68 => {
                let v = self.pop(b);
                self.a = self.nz(v)
            }
            0x08 => self.push(b, self.p | 0x30),
            0x28 => self.p = (self.pop(b) & !0x30) | 0x20,
            0xaa => self.x = self.nz(self.a),
            0x8a => self.a = self.nz(self.x),
            0xa8 => self.y = self.nz(self.a),
            0x98 => self.a = self.nz(self.y),
            0xba => self.x = self.nz(self.s),
            0x9a => self.s = self.x,
            0xe8 => self.x = self.nz(self.x.wrapping_add(1)),
            0xc8 => self.y = self.nz(self.y.wrapping_add(1)),
            0xca => self.x = self.nz(self.x.wrapping_sub(1)),
            0x88 => self.y = self.nz(self.y.wrapping_sub(1)),
            0xa2 | 0xa6 | 0xb6 | 0xae | 0xbe | 0xa0 | 0xa4 | 0xb4 | 0xac | 0xbc | 0xe0 | 0xe4
            | 0xec | 0xc0 | 0xc4 | 0xcc | 0x86 | 0x96 | 0x8e | 0x84 | 0x94 | 0x8c => {
                let a = match op {
                    0xa2 | 0xa0 | 0xe0 | 0xc0 => self.addr(b, 2),
                    0xb6 | 0x96 => u16::from(self.f(b).wrapping_add(self.y)),
                    0xb4 | 0x94 => self.addr(b, 5),
                    0xbe => self.addr(b, 6),
                    0xbc => self.addr(b, 7),
                    0xae | 0xac | 0xec | 0xcc | 0x8e | 0x8c => self.addr(b, 3),
                    _ => self.addr(b, 1),
                };
                match op {
                    0x86 | 0x96 | 0x8e => b.write(a, self.x),
                    0x84 | 0x94 | 0x8c => b.write(a, self.y),
                    0xe0 | 0xe4 | 0xec => self.cmp(self.x, b.read(a)),
                    0xc0 | 0xc4 | 0xcc => self.cmp(self.y, b.read(a)),
                    0xa2 | 0xa6 | 0xb6 | 0xae | 0xbe => self.x = self.nz(b.read(a)),
                    _ => self.y = self.nz(b.read(a)),
                }
            }
            0x0a | 0x2a | 0x4a | 0x6a => self.a = self.shift(op >> 5, self.a),
            0x06 | 0x16 | 0x0e | 0x1e | 0x26 | 0x36 | 0x2e | 0x3e | 0x46 | 0x56 | 0x4e | 0x5e
            | 0x66 | 0x76 | 0x6e | 0x7e | 0xc6 | 0xd6 | 0xce | 0xde | 0xe6 | 0xf6 | 0xee | 0xfe => {
                let a = self.addr(b, (op >> 2) & 7);
                let v = b.read(a);
                let r = match op >> 5 {
                    6 => self.nz(v.wrapping_sub(1)),
                    7 => self.nz(v.wrapping_add(1)),
                    s => self.shift(s, v),
                };
                b.write(a, r)
            }
            // Well-defined unofficial NOPs only; reject other illegal
            // instructions instead of silently fabricating a transcription.
            0x1a | 0x3a | 0x5a | 0x7a | 0xda | 0xfa => {}
            0x80 | 0x82 | 0x89 | 0xc2 | 0xe2 | 0x04 | 0x44 | 0x64 | 0x14 | 0x34 | 0x54 | 0x74
            | 0xd4 | 0xf4 => {
                self.f(b);
            }
            0x0c | 0x1c | 0x3c | 0x5c | 0x7c | 0xdc | 0xfc => {
                self.word(b);
            }
            0xeb => {
                let v = self.f(b);
                self.add(!v);
            }
            _ => return Err(format!("Opcode NSF non pris en charge : {op:02x}")),
        }
        Ok(true)
    }
    pub fn call(
        &mut self,
        b: &mut impl Bus,
        addr: u16,
        budget: usize,
        cancel: &Cancellation,
    ) -> Result<()> {
        self.push(b, 0xff);
        self.push(b, 0xfe);
        self.pc = addr;
        for i in 0..budget {
            if self.pc == 0xffff {
                return Ok(());
            }
            if i % 4096 == 0 {
                cancel.check()?;
            }
            if !self.step(b)? {
                return Err("BRK inattendu dans le pilote NSF".into());
            }
        }
        Err("Budget d'instructions NSF dépassé".into())
    }
}
const GZ: u8 = 0x80;
const GN: u8 = 0x40;
const GH: u8 = 0x20;
const GC: u8 = 0x10;
#[derive(Default)]
pub struct Gb {
    pub a: u8,
    f: u8,
    r: [u8; 6],
    pub sp: u16,
    pc: u16,
}
fn flag(b: bool, f: u8) -> u8 {
    if b { f } else { 0 }
}
fn gz(v: u8) -> u8 {
    flag(v == 0, GZ)
}
impl Gb {
    fn fetch(&mut self, b: &impl Bus) -> u8 {
        let v = b.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }
    fn word(&mut self, b: &impl Bus) -> u16 {
        u16::from_le_bytes([self.fetch(b), self.fetch(b)])
    }
    fn pair(&self, i: u8) -> u16 {
        if i == 3 {
            self.sp
        } else {
            let j = usize::from(i) * 2;
            u16::from_be_bytes([self.r[j], self.r[j + 1]])
        }
    }
    fn setpair(&mut self, i: u8, v: u16) {
        if i == 3 {
            self.sp = v
        } else {
            let j = usize::from(i) * 2;
            self.r[j..j + 2].copy_from_slice(&v.to_be_bytes())
        }
    }
    fn get(&self, b: &impl Bus, i: u8) -> u8 {
        match i {
            6 => b.read(self.pair(2)),
            7 => self.a,
            _ => self.r[usize::from(i)],
        }
    }
    fn set(&mut self, b: &mut impl Bus, i: u8, v: u8) {
        match i {
            6 => b.write(self.pair(2), v),
            7 => self.a = v,
            _ => self.r[usize::from(i)] = v,
        }
    }
    fn push(&mut self, b: &mut impl Bus, v: u16) {
        for x in v.to_be_bytes() {
            self.sp = self.sp.wrapping_sub(1);
            b.write(self.sp, x);
        }
    }
    fn pop(&mut self, b: &impl Bus) -> u16 {
        let l = b.read(self.sp);
        self.sp = self.sp.wrapping_add(1);
        let h = b.read(self.sp);
        self.sp = self.sp.wrapping_add(1);
        u16::from_le_bytes([l, h])
    }
    fn cond(&self, i: u8) -> bool {
        match i {
            0 => self.f & GZ == 0,
            1 => self.f & GZ != 0,
            2 => self.f & GC == 0,
            _ => self.f & GC != 0,
        }
    }
    fn alu(&mut self, op: u8, v: u8) {
        let a = self.a;
        match op {
            0 | 1 => {
                let c = u8::from(op == 1 && self.f & GC != 0);
                let r = u16::from(a) + u16::from(v) + u16::from(c);
                self.a = r as u8;
                self.f = gz(self.a) | flag((a & 15) + (v & 15) + c > 15, GH) | flag(r > 255, GC)
            }
            2 | 3 | 7 => {
                let c = u8::from(op == 3 && self.f & GC != 0);
                let r = i16::from(a) - i16::from(v) - i16::from(c);
                self.f = gz(r as u8) | GN | flag((a & 15) < (v & 15) + c, GH) | flag(r < 0, GC);
                if op != 7 {
                    self.a = r as u8;
                }
            }
            4 => {
                self.a &= v;
                self.f = gz(self.a) | GH
            }
            5 => {
                self.a ^= v;
                self.f = gz(self.a)
            }
            6 => {
                self.a |= v;
                self.f = gz(self.a)
            }
            _ => unreachable!(),
        }
    }
    fn cb(&mut self, b: &mut impl Bus, op: u8) {
        let i = op & 7;
        let y = (op >> 3) & 7;
        let v = self.get(b, i);
        match op >> 6 {
            0 => {
                let c = u8::from(self.f & GC != 0);
                let (n, carry) = match y {
                    0 => (v.rotate_left(1), v & 128 != 0),
                    1 => (v.rotate_right(1), v & 1 != 0),
                    2 => (v << 1 | c, v & 128 != 0),
                    3 => (v >> 1 | c << 7, v & 1 != 0),
                    4 => (v << 1, v & 128 != 0),
                    5 => (v >> 1 | v & 128, v & 1 != 0),
                    6 => (v.rotate_left(4), false),
                    _ => (v >> 1, v & 1 != 0),
                };
                self.set(b, i, n);
                self.f = gz(n) | flag(carry, GC)
            }
            1 => self.f = self.f & GC | GH | flag(v & (1 << y) == 0, GZ),
            2 => self.set(b, i, v & !(1 << y)),
            _ => self.set(b, i, v | (1 << y)),
        }
    }
    fn step(&mut self, b: &mut impl Bus) -> Result<()> {
        let op = self.fetch(b);
        if (0x40..=0xbf).contains(&op) {
            if op == 0x76 {
                return Err("HALT dans le pilote GBS".into());
            }
            let v = self.get(b, op & 7);
            if op < 0x80 {
                self.set(b, (op >> 3) & 7, v)
            } else {
                self.alu((op >> 3) & 7, v)
            }
            return Ok(());
        }
        match op {
            0x00 | 0xf3 | 0xfb => {}
            0x01 | 0x11 | 0x21 | 0x31 => {
                let v = self.word(b);
                self.setpair(op >> 4, v)
            }
            0x02 | 0x12 => b.write(self.pair(op >> 4), self.a),
            0x0a | 0x1a => self.a = b.read(self.pair(op >> 4)),
            0x22 | 0x32 | 0x2a | 0x3a => {
                let a = self.pair(2);
                if op & 8 == 0 {
                    b.write(a, self.a)
                } else {
                    self.a = b.read(a)
                }
                self.setpair(
                    2,
                    if op & 16 == 0 {
                        a.wrapping_add(1)
                    } else {
                        a.wrapping_sub(1)
                    },
                )
            }
            0x03 | 0x13 | 0x23 | 0x33 => self.setpair(op >> 4, self.pair(op >> 4).wrapping_add(1)),
            0x0b | 0x1b | 0x2b | 0x3b => self.setpair(op >> 4, self.pair(op >> 4).wrapping_sub(1)),
            0x04 | 0x0c | 0x14 | 0x1c | 0x24 | 0x2c | 0x34 | 0x3c | 0x05 | 0x0d | 0x15 | 0x1d
            | 0x25 | 0x2d | 0x35 | 0x3d => {
                let i = (op >> 3) & 7;
                let old = self.get(b, i);
                let dec = op & 1 != 0;
                let v = if dec {
                    old.wrapping_sub(1)
                } else {
                    old.wrapping_add(1)
                };
                self.set(b, i, v);
                self.f = self.f & GC
                    | gz(v)
                    | flag(dec, GN)
                    | flag(if dec { old & 15 == 0 } else { old & 15 == 15 }, GH)
            }
            0x06 | 0x0e | 0x16 | 0x1e | 0x26 | 0x2e | 0x36 | 0x3e => {
                let v = self.fetch(b);
                self.set(b, (op >> 3) & 7, v)
            }
            0x07 | 0x0f | 0x17 | 0x1f => {
                let v = self.a;
                let c = u8::from(self.f & GC != 0);
                let (n, f) = match op {
                    7 => (v.rotate_left(1), v & 128 != 0),
                    15 => (v.rotate_right(1), v & 1 != 0),
                    23 => (v << 1 | c, v & 128 != 0),
                    _ => (v >> 1 | c << 7, v & 1 != 0),
                };
                self.a = n;
                self.f = flag(f, GC)
            }
            0x27 => {
                let mut a = self.a;
                let mut c = self.f & GC != 0;
                if self.f & GN == 0 {
                    if c || a > 0x99 {
                        a = a.wrapping_add(0x60);
                        c = true
                    }
                    if self.f & GH != 0 || a & 15 > 9 {
                        a = a.wrapping_add(6)
                    }
                } else {
                    if c {
                        a = a.wrapping_sub(0x60)
                    }
                    if self.f & GH != 0 {
                        a = a.wrapping_sub(6)
                    }
                }
                self.a = a;
                self.f = self.f & GN | gz(a) | flag(c, GC)
            }
            0x2f => {
                self.a = !self.a;
                self.f |= GN | GH
            }
            0x37 => self.f = self.f & GZ | GC,
            0x3f => self.f = (self.f & (GZ | GC)) ^ GC,
            0x08 => {
                let a = self.word(b);
                let [l, h] = self.sp.to_le_bytes();
                b.write(a, l);
                b.write(a.wrapping_add(1), h)
            }
            0x09 | 0x19 | 0x29 | 0x39 => {
                let a = self.pair(2);
                let v = self.pair(op >> 4);
                let r = u32::from(a) + u32::from(v);
                self.f =
                    self.f & GZ | flag((a & 0xfff) + (v & 0xfff) > 0xfff, GH) | flag(r > 65535, GC);
                self.setpair(2, r as u16)
            }
            0x18 | 0x20 | 0x28 | 0x30 | 0x38 => {
                let d = self.fetch(b) as i8;
                if op == 0x18 || self.cond((op >> 3) & 3) {
                    self.pc = self.pc.wrapping_add_signed(i16::from(d))
                }
            }
            0xc0 | 0xc8 | 0xd0 | 0xd8 => {
                if self.cond((op >> 3) & 3) {
                    self.pc = self.pop(b)
                }
            }
            0xc1 | 0xd1 | 0xe1 | 0xf1 => {
                let v = self.pop(b);
                if op == 0xf1 {
                    self.a = (v >> 8) as u8;
                    self.f = v as u8 & 0xf0
                } else {
                    self.setpair((op >> 4) & 3, v)
                }
            }
            0xc2 | 0xca | 0xd2 | 0xda | 0xc3 => {
                let a = self.word(b);
                if op == 0xc3 || self.cond((op >> 3) & 3) {
                    self.pc = a
                }
            }
            0xc4 | 0xcc | 0xd4 | 0xdc | 0xcd => {
                let a = self.word(b);
                if op == 0xcd || self.cond((op >> 3) & 3) {
                    self.push(b, self.pc);
                    self.pc = a
                }
            }
            0xc5 | 0xd5 | 0xe5 | 0xf5 => {
                let v = if op == 0xf5 {
                    u16::from_be_bytes([self.a, self.f & 0xf0])
                } else {
                    self.pair((op >> 4) & 3)
                };
                self.push(b, v)
            }
            0xc6 | 0xce | 0xd6 | 0xde | 0xe6 | 0xee | 0xf6 | 0xfe => {
                let v = self.fetch(b);
                self.alu((op >> 3) & 7, v)
            }
            0xc7 | 0xcf | 0xd7 | 0xdf | 0xe7 | 0xef | 0xf7 | 0xff => {
                self.push(b, self.pc);
                self.pc = u16::from(op & 0x38)
            }
            0xc9 | 0xd9 => self.pc = self.pop(b),
            0xcb => {
                let v = self.fetch(b);
                self.cb(b, v)
            }
            0xe0 | 0xf0 => {
                let a = 0xff00 + u16::from(self.fetch(b));
                if op == 0xe0 {
                    b.write(a, self.a)
                } else {
                    self.a = b.read(a)
                }
            }
            0xe2 => b.write(0xff00 + u16::from(self.r[1]), self.a),
            0xf2 => self.a = b.read(0xff00 + u16::from(self.r[1])),
            0xe8 | 0xf8 => {
                let v = self.fetch(b);
                let a = self.sp;
                self.f = flag((a & 15) + u16::from(v & 15) > 15, GH)
                    | flag((a & 255) + u16::from(v) > 255, GC);
                let r = a.wrapping_add_signed(i16::from(v as i8));
                if op == 0xe8 {
                    self.sp = r
                } else {
                    self.setpair(2, r)
                }
            }
            0xe9 => self.pc = self.pair(2),
            0xea | 0xfa => {
                let a = self.word(b);
                if op == 0xea {
                    b.write(a, self.a)
                } else {
                    self.a = b.read(a)
                }
            }
            0xf9 => self.sp = self.pair(2),
            _ => return Err(format!("Opcode GBS non pris en charge : {op:02x}")),
        }
        Ok(())
    }
    pub fn call(
        &mut self,
        b: &mut impl Bus,
        addr: u16,
        budget: usize,
        cancel: &Cancellation,
    ) -> Result<()> {
        self.push(b, 0xffff);
        self.pc = addr;
        for i in 0..budget {
            if self.pc == 0xffff {
                return Ok(());
            }
            if i % 4096 == 0 {
                cancel.check()?
            }
            self.step(b)?;
        }
        Err("Budget d'instructions GBS dépassé".into())
    }
}

// SPDX-License-Identifier: LGPL-2.1-or-later
// Adapted from Game Music Emu, copyright (c) 2004-2007 Shay Green. See backend/spc-gme/ORIGIN.md.
//! SPC700 CPU, RAM, ports, timers and DSP scheduling.
//! Based on the Game Music Emu core by Shay Green.
use crate::spc_dsp::{Dsp, DspObserver, R_EDL, R_ESA, R_FLG, RAM_SIZE};

const ROM_ADDR: usize = 0xFFC0;
const ROM_SIZE: usize = 0x40;
const CLOCKS_PER_SAMPLE: i32 = 32;
const MAX_REG_TIME: i32 = 29;
const TEMPO_UNIT: i32 = 0x100;
/// Added to data when a write is not preceded by a read.
const NO_READ_BEFORE_WRITE: i32 = 0x2000;
const CPU_PAD_FILL: u8 = 0xFF;

const R_TEST: usize = 0x0;
const R_CONTROL: usize = 0x1;
const R_DSPADDR: usize = 0x2;
const R_DSPDATA: usize = 0x3;
const R_CPUIO0: usize = 0x4;
const R_T0TARGET: usize = 0xA;
const R_T0OUT: usize = 0xD;

pub const SPC_MIN_FILE_SIZE: usize = 0x10180;
const SIGNATURE: &[u8; 27] = b"SNES-SPC700 Sound File Data";

/// Cycles per opcode, packed Snes_Spc::init table.
const CYCLE_TABLE_PACKED: [u8; 128] = [
    0x28, 0x47, 0x34, 0x36, 0x26, 0x54, 0x54, 0x68, // 0
    0x48, 0x47, 0x45, 0x56, 0x55, 0x65, 0x22, 0x46, // 1
    0x28, 0x47, 0x34, 0x36, 0x26, 0x54, 0x54, 0x74, // 2
    0x48, 0x47, 0x45, 0x56, 0x55, 0x65, 0x22, 0x38, // 3
    0x28, 0x47, 0x34, 0x36, 0x26, 0x44, 0x54, 0x66, // 4
    0x48, 0x47, 0x45, 0x56, 0x55, 0x45, 0x22, 0x43, // 5
    0x28, 0x47, 0x34, 0x36, 0x26, 0x44, 0x54, 0x75, // 6
    0x48, 0x47, 0x45, 0x56, 0x55, 0x55, 0x22, 0x36, // 7
    0x28, 0x47, 0x34, 0x36, 0x26, 0x54, 0x52, 0x45, // 8
    0x48, 0x47, 0x45, 0x56, 0x55, 0x55, 0x22, 0xC5, // 9
    0x38, 0x47, 0x34, 0x36, 0x26, 0x44, 0x52, 0x44, // A
    0x48, 0x47, 0x45, 0x56, 0x55, 0x55, 0x22, 0x34, // B
    0x38, 0x47, 0x45, 0x47, 0x25, 0x64, 0x52, 0x49, // C
    0x48, 0x47, 0x56, 0x67, 0x45, 0x55, 0x22, 0x83, // D
    0x28, 0x47, 0x34, 0x36, 0x24, 0x53, 0x43, 0x40, // E
    0x48, 0x47, 0x45, 0x56, 0x34, 0x54, 0x22, 0x60, // F
];

const fn unpack_cycles() -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 128 {
        t[i * 2] = CYCLE_TABLE_PACKED[i] >> 4;
        t[i * 2 + 1] = CYCLE_TABLE_PACKED[i] & 0x0F;
        i += 1;
    }
    t
}

pub const CYCLE_TABLE: [u8; 256] = unpack_cycles();

/// Clock offset by which each DSP register must be synchronized.
#[rustfmt::skip]
const REG_TIMES: [i8; 256] = [
     -1,  0,-11,-10,-15,-11, -2, -2,  4,  3, 14, 14, 26, 26, 14, 22,
      2,  3,  0,  1,-12,  0,  1,  1,  7,  6, 14, 14, 27, 14, 14, 23,
      5,  6,  3,  4, -1,  3,  4,  4, 10,  9, 14, 14, 26, -5, 14, 23,
      8,  9,  6,  7,  2,  6,  7,  7, 13, 12, 14, 14, 27, -4, 14, 24,
     11, 12,  9, 10,  5,  9, 10, 10, 16, 15, 14, 14, -2, -4, 14, 24,
     14, 15, 12, 13,  8, 12, 13, 13, 19, 18, 14, 14, -2,-36, 14, 24,
     17, 18, 15, 16, 11, 15, 16, 16, 22, 21, 14, 14, 28, -3, 14, 25,
     20, 21, 18, 19, 14, 18, 19, 19, 25, 24, 14, 14, 14, 29, 14, 25,
     29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29,
     29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29,
     29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29,
     29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29,
     29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29,
     29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29,
     29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29,
     29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29,
];

/// Eight-bit (n ? n : 256).
#[inline(always)]
fn if_0_then_256(n: i32) -> i32 {
    i32::from((n - 1) as u8) + 1
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Timer {
    pub next_time: i32,
    pub prescaler: i32,
    pub period: i32,
    pub divider: i32,
    pub enabled: i32,
    pub counter: i32,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct CpuRegs {
    pub pc: u16,
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub psw: u8,
    pub sp: u8,
}

/// Complete SPC: S-SMP, S-DSP and shared RAM.
pub struct Spc {
    pub dsp: Dsp,
    /// 64 KiB plus 256 guard bytes (see [`RAM_SIZE`]).
    pub ram: Box<[u8]>,
    pub timers: [Timer; 3],
    /// smp_regs[0], written by the CPU.
    pub regs: [u8; 16],
    /// `smp_regs[1]`, read by the CPU.
    pub regs_in: [u8; 16],
    pub cpu: CpuRegs,
    dsp_time: i32,
    spc_time: i32,
    tempo: i32,
    /// STOP or SLEEP executed since the last play call.
    cpu_error: bool,
    rom_enabled: i32,
    rom: [u8; ROM_SIZE],
    hi_ram: [u8; ROM_SIZE],
}

/// SPC700 flags represented as in GME, with separate nz, c and dp.
const N80: i32 = 0x80;
const V40: i32 = 0x40;
const P20: i32 = 0x20;
const B10: i32 = 0x10;
const H08: i32 = 0x08;
const I04: i32 = 0x04;
const Z02: i32 = 0x02;
const C01: i32 = 0x01;
const NZ_NEG_MASK: i32 = 0x880;

/// Continuation after an instruction.
enum Next {
    Loop,
    IncPc,
    CbranchTaken,
    Stop,
}

impl Default for Spc {
    fn default() -> Self {
        Self::new()
    }
}

impl Spc {
    /// `Snes_Spc::init()` (qui appelle `reset()`).
    pub fn new() -> Self {
        let mut rom = [0u8; ROM_SIZE];
        // Most SPC files require only these two ROM bytes.
        rom[0x3E] = 0xFF;
        rom[0x3F] = 0xC0;
        let mut s = Spc {
            dsp: Dsp::new(),
            ram: vec![0u8; RAM_SIZE].into_boxed_slice(),
            timers: [Timer::default(); 3],
            regs: [0; 16],
            regs_in: [0; 16],
            cpu: CpuRegs::default(),
            dsp_time: 0,
            spc_time: 0,
            tempo: TEMPO_UNIT,
            cpu_error: false,
            rom_enabled: 0,
            rom,
            hi_ram: [0; ROM_SIZE],
        };
        s.reset();
        s
    }

    fn set_tempo(&mut self, t: i32) {
        self.tempo = t;
        let t = if t == 0 { 1 } else { t };
        let timer2_rate = 1 << 4; // 64 kHz
        let mut rate = (timer2_rate * TEMPO_UNIT + (t >> 1)) / t;
        if rate < timer2_rate / 4 {
            rate = timer2_rate / 4;
        }
        self.timers[2].prescaler = rate;
        self.timers[1].prescaler = rate << 3;
        self.timers[0].prescaler = rate << 3;
    }

    fn timers_loaded(&mut self) {
        for i in 0..3 {
            let t = &mut self.timers[i];
            t.period = if_0_then_256(i32::from(self.regs[R_T0TARGET + i]));
            t.enabled = i32::from(self.regs[R_CONTROL] >> i & 1);
            t.counter = i32::from(self.regs_in[R_T0OUT + i] & 0x0F);
        }
        self.set_tempo(self.tempo);
    }

    fn load_regs(&mut self, input: [u8; 16]) {
        self.regs = input;
        self.regs_in = input;
        // Always read as zero.
        self.regs_in[R_TEST] = 0;
        self.regs_in[R_CONTROL] = 0;
        self.regs_in[R_T0TARGET] = 0;
        self.regs_in[R_T0TARGET + 1] = 0;
        self.regs_in[R_T0TARGET + 2] = 0;
    }

    fn ram_loaded(&mut self) {
        self.rom_enabled = 0;
        let mut r = [0u8; 16];
        r.copy_from_slice(&self.ram[0xF0..0x100]);
        self.load_regs(r);
        // STOP padding catches program counter overflow.
        self.ram[0x10000..].fill(CPU_PAD_FILL);
    }

    fn regs_loaded(&mut self) {
        self.enable_rom(i32::from(self.regs[R_CONTROL] & 0x80));
        self.timers_loaded();
    }

    fn reset_time_regs(&mut self) {
        self.cpu_error = false;
        self.spc_time = 0;
        // SPC_LESS_ACCURATE
        self.dsp_time = CLOCKS_PER_SAMPLE + 1;
        for t in &mut self.timers {
            t.next_time = 1;
            t.divider = 0;
        }
        self.regs_loaded();
    }

    fn reset_common(&mut self, timer_counter_init: u8) {
        for i in 0..3 {
            self.regs_in[R_T0OUT + i] = timer_counter_init;
        }
        // Execute the IPL ROM.
        self.cpu = CpuRegs {
            pc: ROM_ADDR as u16,
            ..CpuRegs::default()
        };
        self.regs[R_TEST] = 0x0A;
        self.regs[R_CONTROL] = 0xB0; // ROM enabled, ports cleared
        for i in 0..4 {
            self.regs_in[R_CPUIO0 + i] = 0;
        }
        self.reset_time_regs();
    }

    pub fn reset(&mut self) {
        self.ram[..0x10000].fill(0xFF);
        self.ram_loaded();
        self.reset_common(0x0F);
        self.dsp.reset();
    }

    /// Load CPU registers, RAM and DSP state from an SPC file.
    pub fn load_spc(&mut self, data: &[u8]) -> Result<(), &'static str> {
        if data.len() < 35 || &data[..27] != SIGNATURE {
            return Err("Not an SPC file");
        }
        if data.len() < SPC_MIN_FILE_SIZE {
            return Err("Corrupt SPC file");
        }
        self.cpu = CpuRegs {
            pc: u16::from(data[0x26]) * 0x100 + u16::from(data[0x25]),
            a: data[0x27],
            x: data[0x28],
            y: data[0x29],
            psw: data[0x2A],
            sp: data[0x2B],
        };
        self.ram[..0x10000].copy_from_slice(&data[0x100..0x10100]);
        self.ram_loaded();
        let mut regs = [0u8; 128];
        regs.copy_from_slice(&data[0x10100..0x10180]);
        self.dsp.load(&regs);
        self.reset_time_regs();
        Ok(())
    }

    /// Clear the echo buffer, which may contain stale data.
    pub fn clear_echo(&mut self) {
        if self.dsp.read(R_FLG) & 0x20 == 0 {
            let addr = 0x100 * usize::from(self.dsp.read(R_ESA));
            let end = (addr + 0x800 * usize::from(self.dsp.read(R_EDL) & 0x0F)).min(0x10000);
            self.ram[addr..end].fill(0xFF);
        }
    }

    /// Play count samples (two samples per stereo frame); return an error if the CPU executes STOP
    /// or SLEEP.
    pub fn play<O: DspObserver>(&mut self, count: i32, obs: &mut O) -> Result<(), &'static str> {
        if count != 0 {
            self.end_frame(count * (CLOCKS_PER_SAMPLE / 2), obs);
        }
        let err = self.cpu_error;
        self.cpu_error = false;
        if err {
            Err("SPC emulation error")
        } else {
            Ok(())
        }
    }

    // ---- Timers ----

    fn run_timer_(&mut self, i: usize, time: i32) {
        let t = &mut self.timers[i];
        let elapsed = (time - t.next_time) / t.prescaler + 1;
        t.next_time += elapsed * t.prescaler;
        if t.enabled != 0 {
            let remain = if_0_then_256(t.period - t.divider);
            let mut divider = t.divider + elapsed;
            let over = elapsed - remain;
            if over >= 0 {
                let n = over / t.period;
                t.counter = (t.counter + 1 + n) & 0x0F;
                divider = over - n * t.period;
            }
            t.divider = i32::from(divider as u8);
        }
    }

    #[inline(always)]
    fn run_timer(&mut self, i: usize, time: i32) {
        if time >= self.timers[i].next_time {
            self.run_timer_(i, time);
        }
    }

    // ---- ROM ----

    fn enable_rom(&mut self, enable: i32) {
        if self.rom_enabled != enable {
            self.rom_enabled = enable;
            if enable != 0 {
                self.hi_ram
                    .copy_from_slice(&self.ram[ROM_ADDR..ROM_ADDR + ROM_SIZE]);
            }
            let src = if enable != 0 { self.rom } else { self.hi_ram };
            self.ram[ROM_ADDR..ROM_ADDR + ROM_SIZE].copy_from_slice(&src);
        }
    }

    // ---- DSP ----

    /// RUN_DSP(time, offset); true if the DSP ran.
    #[inline(always)]
    fn run_dsp<O: DspObserver>(&mut self, time: i32, offset: i32, obs: &mut O) {
        let count = time - offset - self.dsp_time;
        if count >= 0 {
            let clock_count = (count & !(CLOCKS_PER_SAMPLE - 1)) + CLOCKS_PER_SAMPLE;
            self.dsp_time += clock_count;
            self.dsp.run(&mut self.ram, clock_count, obs);
        }
    }

    fn dsp_read<O: DspObserver>(&mut self, time: i32, obs: &mut O) -> i32 {
        let addr = usize::from(self.regs[R_DSPADDR] & 0x7F);
        self.run_dsp(time, i32::from(REG_TIMES[addr]), obs);
        i32::from(self.dsp.read(addr))
    }

    fn dsp_write<O: DspObserver>(&mut self, data: i32, time: i32, obs: &mut O) {
        let addr = usize::from(self.regs[R_DSPADDR]);
        self.run_dsp(time, i32::from(REG_TIMES[addr]), obs);
        // Skipped KON/KOFF tracking is unnecessary here.
        if addr <= 0x7F {
            self.dsp.write(addr, data);
        }
    }

    // CPU writes.

    fn cpu_write_smp_reg_<O: DspObserver>(
        &mut self,
        data: i32,
        time: i32,
        addr: usize,
        obs: &mut O,
    ) {
        let _ = obs;
        match addr {
            0xA..=0xC => {
                let i = addr - R_T0TARGET;
                let period = if_0_then_256(data);
                if self.timers[i].period != period {
                    self.run_timer(i, time);
                    self.timers[i].period = period;
                }
            }
            0xD..=0xF => {
                if data < NO_READ_BEFORE_WRITE / 2 {
                    let i = addr - R_T0OUT;
                    self.run_timer(i, time - 1);
                    self.timers[i].counter = 0;
                }
            }
            // Registers that behave as RAM
            0x8 | 0x9 => self.regs_in[addr] = data as u8,
            R_TEST => {}
            R_CONTROL => {
                // Clear ports.
                if data & 0x10 != 0 {
                    self.regs_in[R_CPUIO0] = 0;
                    self.regs_in[R_CPUIO0 + 1] = 0;
                }
                if data & 0x20 != 0 {
                    self.regs_in[R_CPUIO0 + 2] = 0;
                    self.regs_in[R_CPUIO0 + 3] = 0;
                }
                for i in 0..3 {
                    let enabled = data >> i & 1;
                    if self.timers[i].enabled != enabled {
                        self.run_timer(i, time);
                        let t = &mut self.timers[i];
                        t.enabled = enabled;
                        if enabled != 0 {
                            t.divider = 0;
                            t.counter = 0;
                        }
                    }
                }
                self.enable_rom(data & 0x80);
            }
            _ => {}
        }
    }

    #[inline(always)]
    fn cpu_write_smp_reg<O: DspObserver>(
        &mut self,
        data: i32,
        time: i32,
        addr: usize,
        obs: &mut O,
    ) {
        if addr == R_DSPDATA {
            self.dsp_write(data, time, obs);
        } else {
            self.cpu_write_smp_reg_(data, time, addr, obs);
        }
    }

    fn cpu_write_high(&mut self, data: i32, i: usize) {
        self.hi_ram[i] = data as u8;
        if self.rom_enabled != 0 {
            self.ram[i + ROM_ADDR] = self.rom[i]; // restore overwritten ROM
        }
    }

    #[inline(always)]
    fn cpu_write<O: DspObserver>(&mut self, data: i32, addr: u16, time: i32, obs: &mut O) {
        let addr = usize::from(addr);
        self.ram[addr] = data as u8;
        if addr >= 0xF0 {
            let reg = addr - 0xF0;
            if reg < 0x10 {
                self.regs[reg] = data as u8;
                // registers other than $F2 and $F4-$F7
                if reg != 2 && !(4..=7).contains(&reg) {
                    self.cpu_write_smp_reg(data, time, reg, obs);
                }
            } else if addr >= ROM_ADDR {
                self.cpu_write_high(data, addr - ROM_ADDR);
            }
        }
    }

    // ---- Lectures CPU ----

    #[inline(always)]
    fn cpu_read_smp_reg<O: DspObserver>(&mut self, reg: usize, time: i32, obs: &mut O) -> i32 {
        let mut result = i32::from(self.regs_in[reg]);
        if reg == R_DSPADDR {
            result = i32::from(self.regs[R_DSPADDR]);
        } else if reg == R_DSPDATA {
            result = self.dsp_read(time, obs);
        }
        result
    }

    /// CPU read, including the equivalent 16-bit timer read.
    #[inline(always)]
    fn cpu_read<O: DspObserver>(&mut self, addr: u16, time: i32, obs: &mut O) -> i32 {
        let addr = usize::from(addr);
        if (0xF0..0x100).contains(&addr) {
            if addr >= 0xFD {
                let i = addr - 0xFD;
                if time >= self.timers[i].next_time {
                    self.run_timer_(i, time);
                }
                let r = self.timers[i].counter;
                self.timers[i].counter = 0;
                r
            } else {
                self.cpu_read_smp_reg(addr - 0xF0, time, obs)
            }
        } else {
            i32::from(self.ram[addr])
        }
    }

    // Execution.

    /// `Snes_Spc::end_frame`.
    fn end_frame<O: DspObserver>(&mut self, end_time: i32, obs: &mut O) {
        // Advance the CPU as close to the deadline as possible without executing an instruction
        // that would exceed it.
        if end_time > self.spc_time {
            self.run_until(end_time, obs);
        }
        self.spc_time -= end_time;
        // Advance timers to the CPU time.
        for i in 0..3 {
            self.run_timer(i, 0);
        }
        // Advance DSP to CPU time
        if self.dsp_time < 0 {
            self.run_dsp(0, MAX_REG_TIME, obs);
        }
    }

    #[inline(always)]
    fn read_prog16(&self, addr: usize) -> i32 {
        i32::from(self.ram[addr & 0xFFFF]) | i32::from(self.ram[(addr + 1) & 0xFFFF]) << 8
    }

    /// Main CPU loop, with relative time ending at zero.
    pub fn run_until<O: DspObserver>(&mut self, end_time: i32, obs: &mut O) {
        let mut rel_time = self.spc_time - end_time;
        self.spc_time = end_time;
        self.dsp_time += rel_time;
        for t in &mut self.timers {
            t.next_time += rel_time;
        }

        let mut a: u8 = self.cpu.a;
        let mut x: u8 = self.cpu.x;
        let mut y: u8 = self.cpu.y;
        let mut pc: u16 = self.cpu.pc;
        let mut sp: u8 = self.cpu.sp;
        let mut psw: i32;
        let mut c: i32;
        let mut nz: i32;
        let mut dp: i32;
        macro_rules! set_psw {
            ($v:expr) => {{
                let v: i32 = $v;
                psw = v;
                c = v << 8;
                dp = v << 3 & 0x100;
                nz = (v << 4 & 0x800) | (!v & Z02);
            }};
        }
        macro_rules! get_psw {
            () => {{
                let mut out = psw & !(N80 | P20 | Z02 | C01);
                out |= c >> 8 & C01;
                out |= dp >> 3 & P20;
                out |= ((nz >> 4) | nz) & N80;
                if nz as u8 == 0 {
                    out |= Z02;
                }
                out
            }};
        }
        set_psw!(i32::from(self.cpu.psw));

        // Memory access time relative to the current instruction.
        macro_rules! read {
            ($t:expr, $addr:expr) => {
                self.cpu_read(($addr) as u16, rel_time + ($t), obs)
            };
        }
        macro_rules! write {
            ($t:expr, $addr:expr, $data:expr) => {{
                let d: i32 = $data;
                self.cpu_write(d, ($addr) as u16, rel_time + ($t), obs)
            }};
        }
        macro_rules! read_dp {
            ($t:expr, $addr:expr) => {
                read!($t, dp + ($addr) as i32)
            };
        }
        macro_rules! write_dp {
            ($t:expr, $addr:expr, $data:expr) => {
                write!($t, dp + ($addr) as i32, $data)
            };
        }
        macro_rules! read_pc {
            ($p:expr) => {
                i32::from(self.ram[($p) as usize])
            };
        }
        macro_rules! read_pc16 {
            ($p:expr) => {
                self.read_prog16(($p) as usize)
            };
        }
        macro_rules! push {
            ($v:expr) => {{
                let v: i32 = $v;
                self.ram[0x100 + usize::from(sp)] = v as u8;
                sp = sp.wrapping_sub(1);
            }};
        }
        macro_rules! push16 {
            ($v:expr) => {{
                let v: i32 = $v;
                push!((v & 0xFF00) >> 8);
                push!(v & 0xFF);
            }};
        }
        macro_rules! pop {
            () => {{
                sp = sp.wrapping_add(1);
                i32::from(self.ram[0x100 + usize::from(sp)])
            }};
        }
        macro_rules! mem_bit {
            ($t:expr) => {{
                let addr = read_pc16!(pc);
                let t = read!($t, addr & 0x1FFF) >> (addr >> 13);
                t << 8 & 0x100
            }};
        }
        // ADC/SBC: a negative addr refers to accumulator A.
        macro_rules! adc {
            ($opcode:expr, $data:expr, $nz:expr, $addr:expr) => {{
                let mut data: i32 = $data;
                nz = $nz;
                if $opcode >= 0xA0 {
                    data ^= 0xFF;
                }
                let mut flags = data ^ nz;
                nz += data + (c >> 8 & 1);
                flags ^= nz;
                psw = (psw & !(V40 | H08)) | (flags >> 1 & H08) | ((flags + 0x80) >> 2 & V40);
                c = nz;
                let addr: i32 = $addr;
                if addr < 0 {
                    a = nz as u8;
                } else {
                    write!(0, addr, nz);
                }
                Next::IncPc
            }};
        }

        let mut next = Next::Loop;
        loop {
            match next {
                Next::Loop => {}
                Next::IncPc => pc = pc.wrapping_add(1),
                Next::CbranchTaken => {
                    pc = pc.wrapping_add(self.ram[usize::from(pc)] as i8 as u16);
                    pc = pc.wrapping_add(1);
                }
                Next::Stop => break,
            }
            let opcode = self.ram[usize::from(pc)];
            rel_time += i32::from(CYCLE_TABLE[usize::from(opcode)]);
            if rel_time > 0 {
                // Undo the partial opcode execution.
                rel_time -= i32::from(CYCLE_TABLE[usize::from(self.ram[usize::from(pc)])]);
                break;
            }
            pc = pc.wrapping_add(1);
            let mut data: i32 = i32::from(self.ram[usize::from(pc)]);

            // Common addressing modes: data becomes the operand address; pc follows the core's
            // instruction convention.
            macro_rules! addr_mode {
                ($op:expr, $base:expr) => {{
                    let base: i32 = $base;
                    match $op as i32 - base {
                        -0x02 => {
                            // (X)
                            pc = pc.wrapping_sub(1);
                            i32::from(x) + dp
                        }
                        0x0F => self.read_prog16((data + dp) as usize) + i32::from(y), // (dp)+Y
                        -0x01 => {
                            self.read_prog16((i32::from((data + i32::from(x)) as u8) + dp) as usize)
                        } // (dp+X)
                        0x0E => {
                            // abs+Y
                            pc = pc.wrapping_add(1);
                            data + i32::from(y) + 0x100 * read_pc!(pc)
                        }
                        0x0D => {
                            // abs+X
                            pc = pc.wrapping_add(1);
                            data + i32::from(x) + 0x100 * read_pc!(pc)
                        }
                        -0x03 => {
                            // abs
                            pc = pc.wrapping_add(1);
                            data + 0x100 * read_pc!(pc)
                        }
                        0x0C => i32::from((data + i32::from(x)) as u8) + dp, // dp+X
                        -0x04 => data + dp,                                  // dp
                        _ => unreachable!(),
                    }
                }};
            }

            next = match opcode {
                // ---- Instructions courantes ----
                0xF0 | 0xD0 | 0x30 | 0x10 | 0xB0 | 0x90 | 0x70 | 0x50 => {
                    // BEQ BNE BMI BPL BCS BCC BVS BVC
                    let cond = match opcode {
                        0xF0 => nz as u8 == 0,
                        0xD0 => nz as u8 != 0,
                        0x30 => nz & NZ_NEG_MASK != 0,
                        0x10 => nz & NZ_NEG_MASK == 0,
                        0xB0 => c & 0x100 != 0,
                        0x90 => c & 0x100 == 0,
                        0x70 => psw & V40 != 0,
                        _ => psw & V40 == 0,
                    };
                    pc = pc.wrapping_add(1);
                    if cond {
                        pc = pc.wrapping_add(data as u8 as i8 as u16);
                    } else {
                        rel_time -= 2;
                    }
                    Next::Loop
                }
                0x3F => {
                    // CALL
                    let old_addr = i32::from(pc) + 2;
                    pc = read_pc16!(pc) as u16;
                    push16!(old_addr);
                    Next::Loop
                }
                0x6F => {
                    // RET
                    let l = pop!();
                    let h = pop!();
                    pc = (l | h << 8) as u16;
                    Next::Loop
                }
                0xE4 => {
                    // MOV A,dp
                    pc = pc.wrapping_add(1);
                    nz = read_dp!(0, data);
                    a = nz as u8;
                    Next::Loop
                }
                0xFA | 0x8F => {
                    // MOV dp,dp / MOV dp,#imm
                    if opcode == 0xFA {
                        let temp = read_dp!(-2, data);
                        data = temp + NO_READ_BEFORE_WRITE;
                    }
                    let temp = i32::from(self.ram[usize::from(pc) + 1]);
                    pc = pc.wrapping_add(2);
                    write!(0, dp + temp, data);
                    Next::Loop
                }
                0xC4 => {
                    // MOV dp,A
                    pc = pc.wrapping_add(1);
                    write!(0, dp + data, i32::from(a));
                    Next::Loop
                }

                // ---- 1. Transferts 8 bits, groupe I ----
                0xE6 | 0xF7 | 0xE7 | 0xF6 | 0xF5 | 0xE5 | 0xF4 => {
                    // MOV A,addr
                    let addr = addr_mode!(opcode, 0xE8);
                    nz = read!(0, addr);
                    a = nz as u8;
                    Next::IncPc
                }
                0xBF => {
                    // MOV A,(X)+
                    let temp = i32::from(x) + dp;
                    x = x.wrapping_add(1);
                    nz = read!(-1, temp);
                    a = nz as u8;
                    Next::Loop
                }
                0xE8 => {
                    // MOV A,#imm
                    a = data as u8;
                    nz = data;
                    Next::IncPc
                }
                0xF9 | 0xF8 => {
                    // MOV X,dp+Y / MOV X,dp
                    if opcode == 0xF9 {
                        data = i32::from((data + i32::from(y)) as u8);
                    }
                    nz = read_dp!(0, data);
                    x = nz as u8;
                    Next::IncPc
                }
                0xE9 | 0xCD => {
                    // MOV X,abs / MOV X,#imm
                    if opcode == 0xE9 {
                        data = read_pc16!(pc);
                        pc = pc.wrapping_add(1);
                        data = read!(0, data);
                    }
                    x = data as u8;
                    nz = data;
                    Next::IncPc
                }
                0xFB | 0xEB => {
                    // MOV Y,dp+X / MOV Y,dp
                    if opcode == 0xFB {
                        data = i32::from((data + i32::from(x)) as u8);
                    }
                    pc = pc.wrapping_add(1);
                    nz = read_dp!(0, data);
                    y = nz as u8;
                    Next::Loop
                }
                0xEC => {
                    // MOV Y,abs
                    let temp = read_pc16!(pc);
                    pc = pc.wrapping_add(2);
                    nz = read!(0, temp);
                    y = nz as u8;
                    Next::Loop
                }
                0x8D => {
                    // MOV Y,#imm
                    y = data as u8;
                    nz = data;
                    Next::IncPc
                }

                // ---- 2. Transferts 8 bits, groupe II ----
                0xC6 | 0xD7 | 0xC7 | 0xD6 | 0xD5 | 0xC5 | 0xD4 => {
                    // MOV addr,A
                    let addr = addr_mode!(opcode, 0xC8);
                    write!(0, addr, i32::from(a));
                    Next::IncPc
                }
                0xCC | 0xC9 => {
                    // MOV abs,Y / MOV abs,X
                    let temp = if opcode == 0xCC { y } else { x };
                    let addr = read_pc16!(pc);
                    write!(0, addr, i32::from(temp));
                    pc = pc.wrapping_add(2);
                    Next::Loop
                }
                0xD9 | 0xD8 => {
                    // MOV dp+Y,X / MOV dp,X
                    if opcode == 0xD9 {
                        data = i32::from((data + i32::from(y)) as u8);
                    }
                    write!(0, data + dp, i32::from(x));
                    Next::IncPc
                }
                0xDB | 0xCB => {
                    // MOV dp+X,Y / MOV dp,Y
                    if opcode == 0xDB {
                        data = i32::from((data + i32::from(x)) as u8);
                    }
                    write!(0, data + dp, i32::from(y));
                    Next::IncPc
                }

                // ---- 3. Transferts 8 bits, groupe III ----
                0x7D => {
                    a = x;
                    nz = i32::from(x);
                    Next::Loop
                }
                0xDD => {
                    a = y;
                    nz = i32::from(y);
                    Next::Loop
                }
                0x5D => {
                    x = a;
                    nz = i32::from(a);
                    Next::Loop
                }
                0xFD => {
                    y = a;
                    nz = i32::from(a);
                    Next::Loop
                }
                0x9D => {
                    x = sp;
                    nz = i32::from(sp);
                    Next::Loop
                }
                0xBD => {
                    sp = x;
                    Next::Loop
                }
                0xAF => {
                    // MOV (X)+,A
                    write_dp!(0, x, i32::from(a) + NO_READ_BEFORE_WRITE);
                    x = x.wrapping_add(1);
                    Next::Loop
                }

                // ---- 5. Logique 8 bits (AND, OR, EOR) ----
                0x28 | 0x08 | 0x48 => {
                    nz = logic(opcode, i32::from(a), data);
                    a = nz as u8;
                    Next::IncPc
                }
                0x26 | 0x37 | 0x27 | 0x36 | 0x35 | 0x25 | 0x34 | 0x24 | 0x06 | 0x17 | 0x07
                | 0x16 | 0x15 | 0x05 | 0x14 | 0x04 | 0x46 | 0x57 | 0x47 | 0x56 | 0x55 | 0x45
                | 0x54 | 0x44 => {
                    let base = i32::from(opcode & 0xE0) + 8;
                    let addr = addr_mode!(opcode, base);
                    let d = read!(0, addr);
                    nz = logic(opcode, i32::from(a), d);
                    a = nz as u8;
                    Next::IncPc
                }
                0x39 | 0x19 | 0x59 | 0x29 | 0x09 | 0x49 | 0x38 | 0x18 | 0x58 => {
                    let addr;
                    if opcode & 0x1F == 0x19 {
                        // (X),(Y)
                        data = read_dp!(-2, y);
                        addr = i32::from(x) + dp;
                    } else {
                        if opcode & 0x1F == 0x09 {
                            // dp,dp
                            data = read_dp!(-3, data);
                        }
                        // dp,#imm
                        let addr2 = pc.wrapping_add(1);
                        pc = pc.wrapping_add(2);
                        addr = read_pc!(addr2) + dp;
                    }
                    let m = read!(-1, addr);
                    nz = logic(opcode, data, m);
                    write!(0, addr, nz);
                    Next::Loop
                }

                // 4. Eight-bit arithmetic.
                0x66 | 0x77 | 0x67 | 0x76 | 0x75 | 0x65 | 0x74 | 0x64 | 0x68 => {
                    // CMP A,addr / CMP A,#imm
                    if opcode != 0x68 {
                        let addr = addr_mode!(opcode, 0x68);
                        data = read!(0, addr);
                    }
                    nz = i32::from(a) - data;
                    c = !nz;
                    nz &= 0xFF;
                    Next::IncPc
                }
                0x79 => {
                    // CMP (X),(Y)
                    data = read_dp!(-2, y);
                    nz = read_dp!(-1, x) - data;
                    c = !nz;
                    nz &= 0xFF;
                    Next::Loop
                }
                0x69 | 0x78 => {
                    // CMP dp,dp / CMP dp,#imm
                    if opcode == 0x69 {
                        data = read_dp!(-3, data);
                    }
                    pc = pc.wrapping_add(1);
                    let addr = read_pc!(pc);
                    nz = read_dp!(-1, addr) - data;
                    c = !nz;
                    nz &= 0xFF;
                    Next::IncPc
                }
                0x3E | 0x1E | 0xC8 | 0x7E | 0x5E | 0xAD => {
                    // CMP X/Y, dp/abs/#imm
                    match opcode {
                        0x3E | 0x7E => data = read!(0, data + dp),
                        0x1E | 0x5E => {
                            let addr = read_pc16!(pc);
                            pc = pc.wrapping_add(1);
                            data = read!(0, addr);
                        }
                        _ => {}
                    }
                    let reg = if matches!(opcode, 0x3E | 0x1E | 0xC8) {
                        x
                    } else {
                        y
                    };
                    nz = i32::from(reg) - data;
                    c = !nz;
                    nz &= 0xFF;
                    Next::IncPc
                }
                0xB9 | 0x99 => {
                    // ADC/SBC (X),(Y)
                    pc = pc.wrapping_sub(1); // compensate for final increment
                    data = read_dp!(-2, y);
                    let addr = i32::from(x) + dp;
                    let m = read!(-1, addr);
                    adc!(opcode, data, m, addr)
                }
                0xA9 | 0x89 | 0xB8 | 0x98 => {
                    // ADC/SBC dp,dp / dp,#imm
                    if opcode & 0x1F == 0x09 {
                        data = read_dp!(-3, data);
                    }
                    pc = pc.wrapping_add(1);
                    let addr = read_pc!(pc) + dp;
                    let m = read!(-1, addr);
                    adc!(opcode, data, m, addr)
                }
                0x86 | 0x97 | 0x87 | 0x96 | 0x95 | 0x85 | 0x94 | 0x84 | 0xA6 | 0xB7 | 0xA7
                | 0xB6 | 0xB5 | 0xA5 | 0xB4 | 0xA4 => {
                    // ADC/SBC A,addr
                    let base = i32::from(opcode & 0xE0) + 8;
                    let addr = addr_mode!(opcode, base);
                    data = read!(0, addr);
                    adc!(opcode, data, i32::from(a), -1)
                }
                0xA8 | 0x88 => adc!(opcode, data, i32::from(a), -1),

                // 6. Increment and decrement.
                0xBC => {
                    nz = i32::from(a) + 1;
                    a = nz as u8;
                    Next::Loop
                }
                0x3D => {
                    nz = i32::from(x) + 1;
                    x = nz as u8;
                    Next::Loop
                }
                0xFC => {
                    nz = i32::from(y) + 1;
                    y = nz as u8;
                    Next::Loop
                }
                0x9C => {
                    nz = i32::from(a) - 1;
                    a = nz as u8;
                    Next::Loop
                }
                0x1D => {
                    nz = i32::from(x) - 1;
                    x = nz as u8;
                    Next::Loop
                }
                0xDC => {
                    nz = i32::from(y) - 1;
                    y = nz as u8;
                    Next::Loop
                }
                0x9B | 0xBB | 0x8B | 0xAB | 0x8C | 0xAC => {
                    // DEC/INC dp+X, dp, abs
                    match opcode {
                        0x9B | 0xBB => data = i32::from((data + i32::from(x)) as u8) + dp,
                        0x8B | 0xAB => data += dp,
                        _ => {
                            data = read_pc16!(pc);
                            pc = pc.wrapping_add(1);
                        }
                    }
                    nz = (i32::from(opcode) >> 4 & 2) - 1;
                    nz += read!(-1, data);
                    write!(0, data, nz);
                    Next::IncPc
                }

                // 7. Shifts and rotates.
                0x5C | 0x7C => {
                    // LSR A / ROR A
                    if opcode == 0x5C {
                        c = 0;
                    }
                    nz = (c >> 1 & 0x80) | (i32::from(a) >> 1);
                    c = i32::from(a) << 8;
                    a = nz as u8;
                    Next::Loop
                }
                0x1C | 0x3C => {
                    // ASL A / ROL A
                    if opcode == 0x1C {
                        c = 0;
                    }
                    let temp = c >> 8 & 1;
                    c = i32::from(a) << 1;
                    nz = c | temp;
                    a = nz as u8;
                    Next::Loop
                }
                0x0B | 0x1B | 0x3B | 0x2B | 0x0C | 0x2C => {
                    // ASL/ROL dp, dp+X, abs
                    if matches!(opcode, 0x0B | 0x1B | 0x0C) {
                        c = 0;
                    }
                    match opcode {
                        0x1B | 0x3B => data = i32::from((data + i32::from(x)) as u8) + dp,
                        0x0B | 0x2B => data += dp,
                        _ => {
                            data = read_pc16!(pc);
                            pc = pc.wrapping_add(1);
                        }
                    }
                    nz = c >> 8 & 1;
                    c = read!(-1, data) << 1;
                    nz |= c;
                    write!(0, data, nz);
                    Next::IncPc
                }
                0x4B | 0x5B | 0x7B | 0x6B | 0x4C | 0x6C => {
                    // LSR/ROR dp, dp+X, abs
                    if matches!(opcode, 0x4B | 0x5B | 0x4C) {
                        c = 0;
                    }
                    match opcode {
                        0x5B | 0x7B => data = i32::from((data + i32::from(x)) as u8) + dp,
                        0x4B | 0x6B => data += dp,
                        _ => {
                            data = read_pc16!(pc);
                            pc = pc.wrapping_add(1);
                        }
                    }
                    let temp = read!(-1, data);
                    nz = (c >> 1 & 0x80) | (temp >> 1);
                    c = temp << 8;
                    write!(0, data, nz);
                    Next::IncPc
                }
                0x9F => {
                    // XCN
                    a = a.rotate_left(4);
                    nz = i32::from(a);
                    Next::Loop
                }

                // ---- 8. Transferts 16 bits ----
                0xBA => {
                    // MOVW YA,dp
                    let lo = read_dp!(-2, data);
                    a = lo as u8;
                    nz = (lo & 0x7F) | (lo >> 1);
                    let hi = read_dp!(0, (data + 1) as u8);
                    y = hi as u8;
                    nz |= hi;
                    Next::IncPc
                }
                0xDA => {
                    // MOVW dp,YA
                    write_dp!(-1, data, i32::from(a));
                    write_dp!(0, (data + 1) as u8, i32::from(y) + NO_READ_BEFORE_WRITE);
                    Next::IncPc
                }

                // 9. Sixteen-bit operations.
                0x3A | 0x1A => {
                    // INCW / DECW dp
                    data += dp;
                    let mut temp = read!(-3, data);
                    temp += (i32::from(opcode) >> 4 & 2) - 1;
                    nz = ((temp >> 1) | temp) & 0x7F;
                    write!(-2, data, temp);
                    data = i32::from((data + 1) as u8) + dp;
                    temp = i32::from(((temp >> 8) + read!(-1, data)) as u8);
                    nz |= temp;
                    write!(0, data, temp);
                    Next::IncPc
                }
                0x7A | 0x9A => {
                    // ADDW / SUBW YA,dp
                    let mut lo = read_dp!(-2, data);
                    let mut hi = read_dp!(0, (data + 1) as u8);
                    if opcode == 0x9A {
                        lo = (lo ^ 0xFF) + 1;
                        hi ^= 0xFF;
                    }
                    lo += i32::from(a);
                    let mut result = i32::from(y) + hi + (lo >> 8);
                    let flags = hi ^ i32::from(y) ^ result;
                    psw = (psw & !(V40 | H08)) | (flags >> 1 & H08) | ((flags + 0x80) >> 2 & V40);
                    c = result;
                    a = lo as u8;
                    result = i32::from(result as u8);
                    y = result as u8;
                    nz = (((lo >> 1) | lo) & 0x7F) | result;
                    Next::IncPc
                }
                0x5A => {
                    // CMPW YA,dp
                    let mut temp = i32::from(a) - read_dp!(-1, data);
                    nz = ((temp >> 1) | temp) & 0x7F;
                    temp = i32::from(y) + (temp >> 8);
                    temp -= read_dp!(0, (data + 1) as u8);
                    nz |= temp;
                    c = !temp;
                    nz &= 0xFF;
                    Next::IncPc
                }

                // ---- 10. Multiplication and division ----
                0xCF => {
                    // MUL YA
                    let temp = u32::from(y) * u32::from(a);
                    a = temp as u8;
                    nz = ((temp >> 1 | temp) & 0x7F) as i32;
                    y = (temp >> 8) as u8;
                    nz |= i32::from(y);
                    Next::Loop
                }
                0x9E => {
                    // DIV YA,X
                    let (na, ny, flags) = div_ya_x(a, y, x);
                    psw = (psw & !(H08 | V40)) | flags;
                    a = na;
                    y = ny;
                    nz = i32::from(a);
                    Next::Loop
                }

                // 11. Decimal adjustment.
                0xDF => {
                    // DAA
                    if a > 0x99 || c & 0x100 != 0 {
                        a = a.wrapping_add(0x60);
                        c = 0x100;
                    }
                    if (a & 0x0F) > 9 || psw & H08 != 0 {
                        a = a.wrapping_add(0x06);
                    }
                    nz = i32::from(a);
                    Next::Loop
                }
                0xBE => {
                    // DAS
                    if a > 0x99 || c & 0x100 == 0 {
                        a = a.wrapping_sub(0x60);
                        c = 0;
                    }
                    if (a & 0x0F) > 9 || psw & H08 == 0 {
                        a = a.wrapping_sub(0x06);
                    }
                    nz = i32::from(a);
                    Next::Loop
                }

                // ---- 12. Branchements ----
                0x2F => {
                    // BRA
                    pc = pc.wrapping_add(data as u8 as i8 as u16);
                    Next::IncPc
                }
                0x03 | 0x23 | 0x43 | 0x63 | 0x83 | 0xA3 | 0xC3 | 0xE3 | 0x13 | 0x33 | 0x53
                | 0x73 | 0x93 | 0xB3 | 0xD3 | 0xF3 => {
                    // BBS / BBC dp.bit,rel
                    let bit = read_dp!(-4, data) >> (opcode >> 5) & 1;
                    let cond = if opcode & 0x10 == 0 {
                        bit != 0
                    } else {
                        bit == 0
                    };
                    pc = pc.wrapping_add(1);
                    cbranch(cond, &mut rel_time)
                }
                0xDE | 0x2E => {
                    // CBNE dp+X,rel / CBNE dp,rel
                    if opcode == 0xDE {
                        data = i32::from((data + i32::from(x)) as u8);
                    }
                    let temp = read_dp!(-4, data);
                    pc = pc.wrapping_add(1);
                    cbranch(temp != i32::from(a), &mut rel_time)
                }
                0x6E => {
                    // DBNZ dp,rel
                    let temp = read_dp!(-4, data) - 1;
                    write_dp!(-3, data as u8, temp + NO_READ_BEFORE_WRITE);
                    pc = pc.wrapping_add(1);
                    cbranch(temp != 0, &mut rel_time)
                }
                0xFE => {
                    // DBNZ Y,rel
                    y = y.wrapping_sub(1);
                    pc = pc.wrapping_add(1);
                    if y != 0 {
                        pc = pc.wrapping_add(data as u8 as i8 as u16);
                    } else {
                        rel_time -= 2;
                    }
                    Next::Loop
                }
                0x1F | 0x5F => {
                    // JMP [abs+X] / JMP abs
                    if opcode == 0x1F {
                        pc = (read_pc16!(pc) + i32::from(x)) as u16;
                    }
                    pc = read_pc16!(pc) as u16;
                    Next::Loop
                }

                // ---- 13. Calls and returns ----
                0x0F => {
                    // BRK
                    let ret_addr = i32::from(pc);
                    pc = self.read_prog16(0xFFDE) as u16; // validated vector
                    push16!(ret_addr);
                    let temp = get_psw!();
                    psw = (psw | B10) & !I04;
                    push!(temp);
                    Next::Loop
                }
                0x4F => {
                    // PCALL
                    let ret_addr = i32::from(pc) + 1;
                    pc = 0xFF00 | data as u16;
                    push16!(ret_addr);
                    Next::Loop
                }
                0x01 | 0x11 | 0x21 | 0x31 | 0x41 | 0x51 | 0x61 | 0x71 | 0x81 | 0x91 | 0xA1
                | 0xB1 | 0xC1 | 0xD1 | 0xE1 | 0xF1 => {
                    // TCALL n
                    let ret_addr = i32::from(pc);
                    pc = self.read_prog16(0xFFDE - usize::from(opcode >> 3)) as u16;
                    push16!(ret_addr);
                    Next::Loop
                }

                // ---- 14. Pile ----
                0x7F => {
                    // RET1
                    let temp = pop!();
                    let l = pop!();
                    let h = pop!();
                    pc = (l | h << 8) as u16;
                    set_psw!(temp);
                    Next::Loop
                }
                0x8E => {
                    // POP PSW
                    let temp = pop!();
                    set_psw!(temp);
                    Next::Loop
                }
                0x0D => {
                    // PUSH PSW
                    let temp = get_psw!();
                    push!(temp);
                    Next::Loop
                }
                0x2D => {
                    push!(i32::from(a));
                    Next::Loop
                }
                0x4D => {
                    push!(i32::from(x));
                    Next::Loop
                }
                0x6D => {
                    push!(i32::from(y));
                    Next::Loop
                }
                0xAE => {
                    a = pop!() as u8;
                    Next::Loop
                }
                0xCE => {
                    x = pop!() as u8;
                    Next::Loop
                }
                0xEE => {
                    y = pop!() as u8;
                    Next::Loop
                }

                // 15. Bit operations.
                0x02 | 0x22 | 0x42 | 0x62 | 0x82 | 0xA2 | 0xC2 | 0xE2 | 0x12 | 0x32 | 0x52
                | 0x72 | 0x92 | 0xB2 | 0xD2 | 0xF2 => {
                    // SET1 / CLR1 dp.bit
                    let mut bit = 1 << (opcode >> 5);
                    let mask = !bit;
                    if opcode & 0x10 != 0 {
                        bit = 0;
                    }
                    data += dp;
                    let v = (read!(-1, data) & mask) | bit;
                    write!(0, data, v);
                    Next::IncPc
                }
                0x0E | 0x4E => {
                    // TSET1 / TCLR1 abs
                    data = read_pc16!(pc);
                    pc = pc.wrapping_add(2);
                    let mut temp = read!(-2, data);
                    nz = i32::from((i32::from(a) - temp) as u8);
                    temp &= !i32::from(a);
                    if opcode == 0x0E {
                        temp |= i32::from(a);
                    }
                    write!(0, data, temp);
                    Next::Loop
                }
                0x4A => {
                    // AND1 C,mem.bit
                    c &= mem_bit!(0);
                    pc = pc.wrapping_add(2);
                    Next::Loop
                }
                0x6A => {
                    // AND1 C,/mem.bit
                    c &= !mem_bit!(0);
                    pc = pc.wrapping_add(2);
                    Next::Loop
                }
                0x0A => {
                    // OR1 C,mem.bit
                    c |= mem_bit!(-1);
                    pc = pc.wrapping_add(2);
                    Next::Loop
                }
                0x2A => {
                    // OR1 C,/mem.bit
                    c |= !mem_bit!(-1);
                    pc = pc.wrapping_add(2);
                    Next::Loop
                }
                0x8A => {
                    // EOR1 C,mem.bit
                    c ^= mem_bit!(-1);
                    pc = pc.wrapping_add(2);
                    Next::Loop
                }
                0xEA => {
                    // NOT1 mem.bit
                    data = read_pc16!(pc);
                    pc = pc.wrapping_add(2);
                    let mut temp = read!(-1, data & 0x1FFF);
                    temp ^= 1 << (data >> 13);
                    write!(0, data & 0x1FFF, temp);
                    Next::Loop
                }
                0xCA => {
                    // MOV1 mem.bit,C
                    data = read_pc16!(pc);
                    pc = pc.wrapping_add(2);
                    let mut temp = read!(-2, data & 0x1FFF);
                    let bit = data >> 13;
                    temp = (temp & !(1 << bit)) | ((c >> 8 & 1) << bit);
                    write!(0, data & 0x1FFF, temp + NO_READ_BEFORE_WRITE);
                    Next::Loop
                }
                0xAA => {
                    // MOV1 C,mem.bit
                    c = mem_bit!(0);
                    pc = pc.wrapping_add(2);
                    Next::Loop
                }

                // ---- 16. Drapeaux ----
                0x60 => {
                    c = 0;
                    Next::Loop
                }
                0x80 => {
                    c = !0;
                    Next::Loop
                }
                0xED => {
                    c ^= 0x100;
                    Next::Loop
                }
                0xE0 => {
                    psw &= !(V40 | H08);
                    Next::Loop
                }
                0x20 => {
                    dp = 0;
                    Next::Loop
                }
                0x40 => {
                    dp = 0x100;
                    Next::Loop
                }
                0xA0 => {
                    psw |= I04;
                    Next::Loop
                }
                0xC0 => {
                    psw &= !I04;
                    Next::Loop
                }

                // ---- 17. Divers ----
                0x00 => Next::Loop,
                0xFF | 0xEF => {
                    // Ignore STOP reached through PC wraparound (opcode at $FFFF).
                    if opcode == 0xFF && pc == 0 {
                        Next::Loop
                    } else {
                        pc = pc.wrapping_sub(1);
                        rel_time = 0;
                        self.cpu_error = true;
                        Next::Stop
                    }
                }
            };
        }

        // Store CPU registers.
        self.cpu.pc = pc;
        self.cpu.sp = sp;
        self.cpu.a = a;
        self.cpu.x = x;
        self.cpu.y = y;
        self.cpu.psw = get_psw!() as u8;

        self.spc_time += rel_time;
        self.dsp_time -= rel_time;
        for t in &mut self.timers {
            t.next_time -= rel_time;
        }
    }
}

/// AND (0x2x), OR (0x0x), EOR (0x4x).
#[inline(always)]
fn logic(opcode: u8, l: i32, r: i32) -> i32 {
    match opcode & 0xE0 {
        0x20 => l & r,
        0x00 => l | r,
        _ => l ^ r,
    }
}

#[inline(always)]
fn cbranch(cond: bool, rel_time: &mut i32) -> Next {
    if cond {
        Next::CbranchTaken
    } else {
        *rel_time -= 2;
        Next::IncPc
    }
}

/// DIV YA,X following GME, including quotients above 255 and division by zero. Return (A, Y, V|H).
pub fn div_ya_x(a: u8, y: u8, x: u8) -> (u8, u8, i32) {
    let ya = u32::from(y) * 0x100 + u32::from(a);
    let xx = u32::from(x);
    let mut flags = 0;
    if y >= x {
        flags |= V40;
    }
    if (y & 15) >= (x & 15) {
        flags |= H08;
    }
    let (na, ny);
    if u32::from(y) < xx * 2 {
        na = (ya / xx) as u8;
        ny = ya.wrapping_sub(u32::from(na) * xx) as u8;
    } else {
        na = 255u32.wrapping_sub((ya - xx * 0x200) / (256 - xx)) as u8;
        ny = (xx + (ya - xx * 0x200) % (256 - xx)) as u8;
    }
    (na, ny, flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test machine with program at $0200, ROM disabled, timers stopped and silent DSP.
    fn machine(program: &[u8]) -> Spc {
        let mut f = vec![0u8; 0x10200];
        f[..33].copy_from_slice(b"SNES-SPC700 Sound File Data v0.30");
        f[0x25] = 0x00;
        f[0x26] = 0x02;
        f[0x2B] = 0xEF; // SP
        f[0x100 + 0x200..0x100 + 0x200 + program.len()].copy_from_slice(program);
        f[0x100 + 0xF1] = 0x00; // CONTROL : ROM off
        f[0x10100 + R_FLG] = 0xE0;
        let mut s = Spc::new();
        s.load_spc(&f).unwrap();
        s
    }

    /// Execute n instructions or stop at STOP, with ample time budget.
    fn step(s: &mut Spc, n: usize) {
        for _ in 0..n {
            let op = s.ram[usize::from(s.cpu.pc)];
            let t = s.spc_time + i32::from(CYCLE_TABLE[usize::from(op)]);
            s.run_until(t, &mut ());
        }
    }

    fn psw(s: &Spc) -> u8 {
        s.cpu.psw
    }

    #[test]
    fn cycle_table_matches_documented_counts() {
        // SPC700 manual examples, including a taken BEQ.
        assert_eq!(CYCLE_TABLE[0x00], 2); // NOP
        assert_eq!(CYCLE_TABLE[0xCF], 9); // MUL
        assert_eq!(CYCLE_TABLE[0x9E], 12); // DIV
        assert_eq!(CYCLE_TABLE[0x3F], 8); // CALL
        assert_eq!(CYCLE_TABLE[0xF0], 4); // BEQ prise
        assert_eq!(CYCLE_TABLE[0x2E], 7); // CBNE prise
        assert_eq!(CYCLE_TABLE[0x8F], 5); // MOV dp,#imm
        assert_eq!(CYCLE_TABLE[0x0F], 8); // BRK
    }

    #[test]
    fn every_opcode_executes_without_panic() {
        for op in 0..=255u8 {
            let mut s = machine(&[op, 0x10, 0x20, 0x30, 0x00, 0x00]);
            step(&mut s, 2);
        }
    }

    #[test]
    fn mov_and_flags() {
        // MOV A,#$00 ; MOV X,#$80 ; MOV Y,A
        let mut s = machine(&[0xE8, 0x00, 0xCD, 0x80, 0xFD]);
        step(&mut s, 1);
        assert_eq!(psw(&s) & 0x82, 0x02); // Z
        step(&mut s, 1);
        assert_eq!(s.cpu.x, 0x80);
        assert_eq!(psw(&s) & 0x82, 0x80); // N
        step(&mut s, 1);
        assert_eq!(s.cpu.y, 0);
        assert_eq!(psw(&s) & 0x82, 0x02);
        assert_eq!(s.cpu.pc, 0x205);
    }

    #[test]
    fn adc_sbc_flags() {
        // CLRC ; MOV A,#$7F ; ADC A,#$01 -> $80, V and H set, C clear
        let mut s = machine(&[0x60, 0xE8, 0x7F, 0x88, 0x01]);
        step(&mut s, 3);
        assert_eq!(s.cpu.a, 0x80);
        assert_eq!(psw(&s) & 0xCB, 0x80 | 0x40 | 0x08);
        // SETC; MOV A,#$00; SBC A,#$01 gives $FF, borrow (C=0), N set.
        let mut s = machine(&[0x80, 0xE8, 0x00, 0xA8, 0x01]);
        step(&mut s, 3);
        assert_eq!(s.cpu.a, 0xFF);
        assert_eq!(psw(&s) & 0x83, 0x80);
        // SETC ; MOV A,#$FF ; ADC A,#$00 -> $00, C and Z
        let mut s = machine(&[0x80, 0xE8, 0xFF, 0x88, 0x00]);
        step(&mut s, 3);
        assert_eq!(s.cpu.a, 0);
        assert_eq!(psw(&s) & 0x83, 0x03);
    }

    #[test]
    fn addressing_modes() {
        // Data: $0010 = $0300 (pointer), $0305 = $AB, $0020 = $CD.
        let mut s = machine(&[
            0xCD, 0x05, // MOV X,#5
            0x8D, 0x05, // MOV Y,#5
            0xF7, 0x10, // MOV A,(dp)+Y  -> [$0300+5]
            0xF4, 0x1B, // MOV A,dp+X    -> $0020
            0xF5, 0x00, 0x03, // MOV A,abs+X -> $0305
            0xCD, 0x0B, // MOV X,#$0B
            0xE7, 0x05, // MOV A,(dp+X) -> [$0010] = $0300 -> $00 ... then (X)
            0xCD, 0x20, // MOV X,#$20
            0xE6, // MOV A,(X)  -> $0020
            0xC6, // MOV (X),A
        ]);
        s.ram[0x10] = 0x00;
        s.ram[0x11] = 0x03;
        s.ram[0x305] = 0xAB;
        s.ram[0x300] = 0x5A;
        s.ram[0x20] = 0xCD;
        step(&mut s, 3);
        assert_eq!(s.cpu.a, 0xAB);
        step(&mut s, 1);
        assert_eq!(s.cpu.a, 0xCD);
        step(&mut s, 1);
        assert_eq!(s.cpu.a, 0xAB);
        step(&mut s, 2);
        assert_eq!(s.cpu.a, 0x5A);
        step(&mut s, 2);
        assert_eq!(s.cpu.a, 0xCD);
        assert_eq!(s.cpu.pc, 0x212);
        s.cpu.a = 0x11;
        step(&mut s, 1);
        assert_eq!(s.ram[0x20], 0x11);
        assert_eq!(s.cpu.pc, 0x213);
        // High direct page (SETP): MOV $10,#$77 writes to $0110.
        let mut s = machine(&[0x40, 0x8F, 0x77, 0x10]);
        step(&mut s, 2);
        assert_eq!(s.ram[0x110], 0x77);
        assert_eq!(s.ram[0x10], 0);
    }

    #[test]
    fn mul_and_div() {
        // MOV A,#$40 ; MOV Y,#$05 ; MUL YA -> $0140
        let mut s = machine(&[0xE8, 0x40, 0x8D, 0x05, 0xCF]);
        step(&mut s, 3);
        assert_eq!((s.cpu.y, s.cpu.a), (0x01, 0x40));
        assert_eq!(psw(&s) & 0x82, 0); // N/Z from Y
        // DIV: 1000 / 7 = 142 remainder 6
        assert_eq!(div_ya_x(0xE8, 0x03, 7), (142, 6, 0));
        // Quotient above 255: V set, with GME-compatible values.
        let (a, y, f) = div_ya_x(0x00, 0x10, 0x01);
        assert_eq!(f & V40, V40);
        assert_eq!(
            (a, y),
            (
                255 - ((0x1000 - 0x200) / 255) as u8,
                (1 + (0x1000 - 0x200) % 255) as u8
            )
        );
        // Division by zero.
        assert_eq!(div_ya_x(0x34, 0x12, 0), (0xFF - 0x12, 0x34, V40 | H08));
        // Through the CPU: MOV A,#$E8 ; MOV Y,#$03 ; MOV X,#$07 ; DIV YA,X
        let mut s = machine(&[0xE8, 0xE8, 0x8D, 0x03, 0xCD, 0x07, 0x9E]);
        step(&mut s, 4);
        assert_eq!((s.cpu.a, s.cpu.y), (142, 6));
    }

    #[test]
    fn daa_and_das() {
        // CLRC ; MOV A,#$19 ; ADC A,#$28 (=$41, H) ; DAA -> $47
        let mut s = machine(&[0x60, 0xE8, 0x19, 0x88, 0x28, 0xDF]);
        step(&mut s, 4);
        assert_eq!(s.cpu.a, 0x47);
        assert_eq!(psw(&s) & 1, 0);
        // CLRC ; MOV A,#$99 ; ADC A,#$01 (=$9A) ; DAA -> $00, C
        let mut s = machine(&[0x60, 0xE8, 0x99, 0x88, 0x01, 0xDF]);
        step(&mut s, 4);
        assert_eq!(s.cpu.a, 0x00);
        assert_eq!(psw(&s) & 3, 3);
        // SETC ; MOV A,#$47 ; SBC A,#$28 (=$1F, H=0) ; DAS -> $19
        let mut s = machine(&[0x80, 0xE8, 0x47, 0xA8, 0x28, 0xBE]);
        step(&mut s, 4);
        assert_eq!(s.cpu.a, 0x19);
        assert_eq!(psw(&s) & 1, 1);
    }

    #[test]
    fn branches_and_cycles() {
        // MOV A,#0; BEQ +2; (NOP NOP); BNE -2 not taken; MOV dp,#imm requires five cycles,
        // exceeding the remaining two.
        let mut s = machine(&[0xE8, 0x00, 0xF0, 0x02, 0x00, 0x00, 0xD0, 0xFE, 0x8F, 0, 0]);
        step(&mut s, 2);
        assert_eq!(s.cpu.pc, 0x206);
        let before = s.spc_time;
        step(&mut s, 1);
        assert_eq!(s.cpu.pc, 0x208);
        // not taken: 4 - 2 cycles
        assert_eq!(s.spc_time - before, 2);
    }

    #[test]
    fn call_ret_push_pop_and_stack() {
        // CALL $0300 ; ... $0300: PUSH A ; POP X ; RET
        let mut s = machine(&[0xE8, 0x42, 0x3F, 0x00, 0x03, 0x00]);
        s.ram[0x300..0x303].copy_from_slice(&[0x2D, 0xCE, 0x6F]);
        step(&mut s, 2);
        assert_eq!(s.cpu.pc, 0x300);
        assert_eq!(s.cpu.sp, 0xED);
        assert_eq!(s.ram[0x1EF], 0x02);
        assert_eq!(s.ram[0x1EE], 0x05);
        step(&mut s, 3);
        assert_eq!(s.cpu.x, 0x42);
        assert_eq!(s.cpu.pc, 0x205);
        assert_eq!(s.cpu.sp, 0xEF);
    }

    #[test]
    fn word_operations() {
        // $10/$11 = $12FF ; INCW $10 -> $1300 ; MOVW YA,$10 ; ADDW YA,$10
        let mut s = machine(&[0x3A, 0x10, 0xBA, 0x10, 0x60, 0x7A, 0x10, 0x5A, 0x10]);
        s.ram[0x10] = 0xFF;
        s.ram[0x11] = 0x12;
        step(&mut s, 1);
        assert_eq!((s.ram[0x10], s.ram[0x11]), (0x00, 0x13));
        step(&mut s, 1);
        assert_eq!((s.cpu.y, s.cpu.a), (0x13, 0x00));
        step(&mut s, 2);
        assert_eq!((s.cpu.y, s.cpu.a), (0x26, 0x00));
        step(&mut s, 1); // CMPW YA,$10 : $2600 > $1300 -> C
        assert_eq!(psw(&s) & 0x83, 0x01);
    }

    #[test]
    fn bit_operations() {
        // SET1 $10.3 ; CLR1 $10.0 ; TSET1 $0020 ; MOV1 C,$0010.3 ; NOT1 $0010.3
        let mut s = machine(&[
            0x62, 0x10, 0x12, 0x10, 0xE8, 0x0F, 0x0E, 0x20, 0x00, 0xAA, 0x10, 0x60, 0xEA, 0x10,
            0x60,
        ]);
        s.ram[0x10] = 0x01;
        s.ram[0x20] = 0xF0;
        step(&mut s, 2);
        assert_eq!(s.ram[0x10], 0x08);
        step(&mut s, 2);
        assert_eq!(s.ram[0x20], 0xFF);
        step(&mut s, 1);
        assert_eq!(psw(&s) & 1, 1);
        step(&mut s, 1);
        assert_eq!(s.ram[0x10], 0x00);
    }

    #[test]
    fn shifts_and_xcn() {
        // MOV A,#$81 ; ASL A -> $02 C ; ROR A -> $81 ; XCN -> $18
        let mut s = machine(&[0xE8, 0x81, 0x1C, 0x7C, 0x9F]);
        step(&mut s, 2);
        assert_eq!(s.cpu.a, 0x02);
        assert_eq!(psw(&s) & 1, 1);
        step(&mut s, 1);
        assert_eq!(s.cpu.a, 0x81);
        assert_eq!(psw(&s) & 1, 0);
        step(&mut s, 1);
        assert_eq!(s.cpu.a, 0x18);
    }

    #[test]
    fn timers_count_and_clear_on_read() {
        // CONTROL = 1 (timer 0), T0TARGET = 1: increment every 128 cycles.
        let mut s = machine(&[0x8F, 0x01, 0xFA, 0x8F, 0x01, 0xF1, 0x2F, 0xFE]);
        s.run_until(1280 + 10, &mut ());
        // Reading clears the counter. Timer times are relative to spc_time (zero means now).
        let n = s.cpu_read(0xFD, 0, &mut ());
        assert!((9..=11).contains(&n), "{n}");
        assert_eq!(s.cpu_read(0xFD, 0, &mut ()), 0);
    }

    #[test]
    fn dsp_registers_through_f2_f3() {
        // MOV $F2,#$0C ; MOV $F3,#$55 ; MOV $F2,#$0C ; MOV A,$F3
        let mut s = machine(&[0x8F, 0x0C, 0xF2, 0x8F, 0x55, 0xF3, 0xE4, 0xF3]);
        step(&mut s, 2);
        assert_eq!(s.dsp.read(0x0C), 0x55);
        step(&mut s, 2);
        assert_eq!(s.cpu.a, 0x55);
    }

    #[test]
    fn stop_reports_error() {
        let mut s = machine(&[0x00, 0xFF]);
        assert!(s.play(64, &mut ()).is_err());
        assert_eq!(s.cpu.pc, 0x201);
    }

    #[test]
    fn rom_shadow_and_hi_ram() {
        // CONTROL bit 7 exposes ROM at $FFC0; writes remain in hi_ram.
        let mut s = machine(&[
            0x8F, 0x80, 0xF1, 0xE8, 0x12, 0xC5, 0xC0, 0xFF, 0x8F, 0x00, 0xF1,
        ]);
        s.ram[0xFFC0] = 0x99;
        step(&mut s, 1);
        assert_eq!(s.ram[0xFFC0], 0x00);
        step(&mut s, 2);
        assert_eq!(s.ram[0xFFC0], 0x00);
        step(&mut s, 1);
        assert_eq!(s.ram[0xFFC0], 0x12);
    }
}

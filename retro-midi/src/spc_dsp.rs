// SPDX-License-Identifier: LGPL-2.1-or-later
// Adapted from Game Music Emu, copyright (c) 2007 Shay Green. See backend/spc-gme/ORIGIN.md.
//! SNES S-DSP voice processing and observation.
//! Integer arithmetic uses explicit wrapping where required.
//! DspObserver provides the information needed for MIDI transcription.

/// Shared RAM is 64 KiB plus 256 guard bytes (cpu_pad_fill). Unmasked reads at $FFFF or echo-buffer
/// reads near the RAM boundary can reach the guard area.
pub const RAM_SIZE: usize = 0x10000 + 0x100;

/// Voice observation after processing one DSP sample.
#[derive(Clone, Copy, Debug)]
pub struct VoiceSample {
    /// Raw 14-bit PITCH register, without PMON modulation.
    pub pitch: u32,
    /// Niveau d'enveloppe courant (0..=0x7FF).
    pub env: u32,
    /// Maximum absolute left or right volume after surround handling.
    pub volume: u32,
    /// Interpolated, enveloped voice output used by the next PMON stage.
    pub sample: i32,
    pub left: i32,
    pub right: i32,
    pub releasing: bool,
    /// FLG mute or reset flags (bits 6 and 7).
    pub muted: bool,
}

/// Unified DSP observation interface.
pub trait DspObserver {
    /// Start of a 32 kHz DSP sample, before processing.
    fn tick(&mut self);
    /// Effective KON (phase 4 of KON delay): BRR source of the new sample.
    fn key_on(&mut self, voice: usize, ram: &[u8], start: usize, loop_start: usize, noise: bool);
    /// Processed voice outside KON delay.
    fn voice(&mut self, voice: usize, s: &VoiceSample);
    /// After all voices and echo writes: global registers, echo frame read at a four-byte index,
    /// and effective volumes.
    fn mix(&mut self, regs: &[u8; 128], echo_index: usize, mvol: [i32; 2], evol: [i32; 2]);
}

/// No-op observer for tests and execution without tracing.
impl DspObserver for () {
    fn tick(&mut self) {}
    fn key_on(&mut self, _: usize, _: &[u8], _: usize, _: usize, _: bool) {}
    fn voice(&mut self, _: usize, _: &VoiceSample) {}
    fn mix(&mut self, _: &[u8; 128], _: usize, _: [i32; 2], _: [i32; 2]) {}
}

pub const R_MVOLL: usize = 0x0C;
pub const R_MVOLR: usize = 0x1C;
pub const R_EVOLL: usize = 0x2C;
pub const R_EVOLR: usize = 0x3C;
pub const R_KON: usize = 0x4C;
pub const R_KOFF: usize = 0x5C;
pub const R_FLG: usize = 0x6C;
pub const R_ENDX: usize = 0x7C;
pub const R_EFB: usize = 0x0D;
pub const R_PMON: usize = 0x2D;
pub const R_NON: usize = 0x3D;
pub const R_EON: usize = 0x4D;
pub const R_DIR: usize = 0x5D;
pub const R_ESA: usize = 0x6D;
pub const R_EDL: usize = 0x7D;
pub const R_FIR: usize = 0x0F;

const V_VOLL: usize = 0x00;
const V_VOLR: usize = 0x01;
const V_PITCHL: usize = 0x02;
const V_PITCHH: usize = 0x03;
const V_SRCN: usize = 0x04;
const V_ADSR0: usize = 0x05;
const V_ADSR1: usize = 0x06;
const V_GAIN: usize = 0x07;
const V_ENVX: usize = 0x08;
const V_OUTX: usize = 0x09;

pub const ENV_RELEASE: i32 = 0;
pub const ENV_ATTACK: i32 = 1;
pub const ENV_DECAY: i32 = 2;
pub const ENV_SUSTAIN: i32 = 3;

const BRR_BUF_SIZE: usize = 12;
const ECHO_HIST_SIZE: usize = 8;

const INITIAL_REGS: [u8; 128] = [
    0x45, 0x8B, 0x5A, 0x9A, 0xE4, 0x82, 0x1B, 0x78, 0x00, 0x00, 0xAA, 0x96, 0x89, 0x0E, 0xE0, 0x80,
    0x2A, 0x49, 0x3D, 0xBA, 0x14, 0xA0, 0xAC, 0xC5, 0x00, 0x00, 0x51, 0xBB, 0x9C, 0x4E, 0x7B, 0xFF,
    0xF4, 0xFD, 0x57, 0x32, 0x37, 0xD9, 0x42, 0x22, 0x00, 0x00, 0x5B, 0x3C, 0x9F, 0x1B, 0x87, 0x9A,
    0x6F, 0x27, 0xAF, 0x7B, 0xE5, 0x68, 0x0A, 0xD9, 0x00, 0x00, 0x9A, 0xC5, 0x9C, 0x4E, 0x7B, 0xFF,
    0xEA, 0x21, 0x78, 0x4F, 0xDD, 0xED, 0x24, 0x14, 0x00, 0x00, 0x77, 0xB1, 0xD1, 0x36, 0xC1, 0x67,
    0x52, 0x57, 0x46, 0x3D, 0x59, 0xF4, 0x87, 0xA4, 0x00, 0x00, 0x7E, 0x44, 0x9C, 0x4E, 0x7B, 0xFF,
    0x75, 0xF5, 0x06, 0x97, 0x10, 0xC3, 0x24, 0xBB, 0x00, 0x00, 0x7B, 0x7A, 0xE0, 0x60, 0x12, 0x0F,
    0xF7, 0x74, 0x1C, 0xE5, 0x39, 0x3D, 0x73, 0xC1, 0x00, 0x00, 0x7A, 0xB3, 0xFF, 0x4E, 0x7B, 0xFF,
];

/// `interleved_gauss[i] = gauss[(i & 1) * 256 + 255 - (i >> 1 & 0xFF)]`.
#[rustfmt::skip]
const GAUSS: [i16; 512] = [
 370,1305, 366,1305, 362,1304, 358,1304, 354,1304, 351,1304, 347,1304, 343,1303,
 339,1303, 336,1303, 332,1302, 328,1302, 325,1301, 321,1300, 318,1300, 314,1299,
 311,1298, 307,1297, 304,1297, 300,1296, 297,1295, 293,1294, 290,1293, 286,1292,
 283,1291, 280,1290, 276,1288, 273,1287, 270,1286, 267,1284, 263,1283, 260,1282,
 257,1280, 254,1279, 251,1277, 248,1275, 245,1274, 242,1272, 239,1270, 236,1269,
 233,1267, 230,1265, 227,1263, 224,1261, 221,1259, 218,1257, 215,1255, 212,1253,
 210,1251, 207,1248, 204,1246, 201,1244, 199,1241, 196,1239, 193,1237, 191,1234,
 188,1232, 186,1229, 183,1227, 180,1224, 178,1221, 175,1219, 173,1216, 171,1213,
 168,1210, 166,1207, 163,1205, 161,1202, 159,1199, 156,1196, 154,1193, 152,1190,
 150,1186, 147,1183, 145,1180, 143,1177, 141,1174, 139,1170, 137,1167, 134,1164,
 132,1160, 130,1157, 128,1153, 126,1150, 124,1146, 122,1143, 120,1139, 118,1136,
 117,1132, 115,1128, 113,1125, 111,1121, 109,1117, 107,1113, 106,1109, 104,1106,
 102,1102, 100,1098,  99,1094,  97,1090,  95,1086,  94,1082,  92,1078,  90,1074,
  89,1070,  87,1066,  86,1061,  84,1057,  83,1053,  81,1049,  80,1045,  78,1040,
  77,1036,  76,1032,  74,1027,  73,1023,  71,1019,  70,1014,  69,1010,  67,1005,
  66,1001,  65, 997,  64, 992,  62, 988,  61, 983,  60, 978,  59, 974,  58, 969,
  56, 965,  55, 960,  54, 955,  53, 951,  52, 946,  51, 941,  50, 937,  49, 932,
  48, 927,  47, 923,  46, 918,  45, 913,  44, 908,  43, 904,  42, 899,  41, 894,
  40, 889,  39, 884,  38, 880,  37, 875,  36, 870,  36, 865,  35, 860,  34, 855,
  33, 851,  32, 846,  32, 841,  31, 836,  30, 831,  29, 826,  29, 821,  28, 816,
  27, 811,  27, 806,  26, 802,  25, 797,  24, 792,  24, 787,  23, 782,  23, 777,
  22, 772,  21, 767,  21, 762,  20, 757,  20, 752,  19, 747,  19, 742,  18, 737,
  17, 732,  17, 728,  16, 723,  16, 718,  15, 713,  15, 708,  15, 703,  14, 698,
  14, 693,  13, 688,  13, 683,  12, 678,  12, 674,  11, 669,  11, 664,  11, 659,
  10, 654,  10, 649,  10, 644,   9, 640,   9, 635,   9, 630,   8, 625,   8, 620,
   8, 615,   7, 611,   7, 606,   7, 601,   6, 596,   6, 592,   6, 587,   6, 582,
   5, 577,   5, 573,   5, 568,   5, 563,   4, 559,   4, 554,   4, 550,   4, 545,
   4, 540,   3, 536,   3, 531,   3, 527,   3, 522,   3, 517,   2, 513,   2, 508,
   2, 504,   2, 499,   2, 495,   2, 491,   2, 486,   1, 482,   1, 477,   1, 473,
   1, 469,   1, 464,   1, 460,   1, 456,   1, 451,   1, 447,   1, 443,   1, 439,
   0, 434,   0, 430,   0, 426,   0, 422,   0, 418,   0, 414,   0, 410,   0, 405,
   0, 401,   0, 397,   0, 393,   0, 389,   0, 385,   0, 381,   0, 378,   0, 374,
];

const fn rate(rate: u32, div: u32) -> u32 {
    if rate >= div {
        rate / div * 8 - 1
    } else {
        rate - 1
    }
}

const COUNTER_MASK: [u32; 32] = [
    rate(2, 2),
    rate(2048, 4),
    rate(1536, 3),
    rate(1280, 5),
    rate(1024, 4),
    rate(768, 3),
    rate(640, 5),
    rate(512, 4),
    rate(384, 3),
    rate(320, 5),
    rate(256, 4),
    rate(192, 3),
    rate(160, 5),
    rate(128, 4),
    rate(96, 3),
    rate(80, 5),
    rate(64, 4),
    rate(48, 3),
    rate(40, 5),
    rate(32, 4),
    rate(24, 3),
    rate(20, 5),
    rate(16, 4),
    rate(12, 3),
    rate(10, 5),
    rate(8, 4),
    rate(6, 3),
    rate(5, 5),
    rate(4, 4),
    rate(3, 3),
    rate(2, 4),
    rate(1, 4),
];

/// BRR shifts: 0: >>1, 1: <<0, 2: <<1 through 12: <<11, 13-15: >>4 <<11.
const SHIFTS: [u8; 32] = [
    13, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 16, 16, 16, //
    0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 11, 11, 11,
];

/// CLAMP16 saturates to the signed 16-bit range.
#[inline(always)]
pub fn clamp16(io: i32) -> i32 {
    if io as i16 as i32 != io {
        (io >> 31) ^ 0x7FFF
    } else {
        io
    }
}

#[derive(Clone, Copy, Default)]
pub struct Voice {
    /// Decoded samples duplicated to simplify circular-buffer wraparound.
    pub buf: [i32; BRR_BUF_SIZE * 2],
    /// Index of the next group of four samples in buf.
    pub buf_pos: usize,
    /// Position fractionnaire relative (0x1000 = 1,0).
    pub interp_pos: i32,
    pub brr_addr: i32,
    pub brr_offset: i32,
    pub kon_delay: i32,
    pub env_mode: i32,
    pub env: i32,
    pub hidden_env: i32,
    pub volume: [i32; 2],
    pub enabled: i32,
}

#[derive(Clone)]
pub struct Dsp {
    pub regs: [u8; 128],
    echo_hist: [[i32; 2]; ECHO_HIST_SIZE * 2],
    echo_hist_pos: usize,
    every_other_sample: i32,
    kon: i32,
    noise: i32,
    echo_offset: i32,
    echo_length: i32,
    phase: i32,
    counters: [u32; 4],
    new_kon: i32,
    t_koff: i32,
    pub voices: [Voice; 8],
    counter_select: [usize; 32],
    mute_mask: i32,
    /// Value -0x4000 preserves surround.
    surround_threshold: i32,
    /// Echo remains enabled for observation.
    echo_enable: bool,
}

impl Default for Dsp {
    fn default() -> Self {
        Self::new()
    }
}

impl Dsp {
    /// Initialize the DSP with RAM supplied to each run, no muted voices, and surround and echo
    /// enabled.
    pub fn new() -> Self {
        let mut d = Dsp {
            regs: [0; 128],
            echo_hist: [[0; 2]; ECHO_HIST_SIZE * 2],
            echo_hist_pos: 0,
            every_other_sample: 0,
            kon: 0,
            noise: 0,
            echo_offset: 0,
            echo_length: 0,
            phase: 0,
            counters: [0; 4],
            new_kon: 0,
            t_koff: 0,
            voices: [Voice::default(); 8],
            counter_select: [0; 32],
            mute_mask: 0,
            surround_threshold: -0x4000,
            echo_enable: true,
        };
        d.mute_voices(0);
        d.load(&INITIAL_REGS);
        d
    }

    fn init_counter(&mut self) {
        self.counters = [1, 0, 0u32.wrapping_sub(0x20), 0x0B];
        let mut n = 2;
        for counter in self.counter_select.iter_mut().skip(1) {
            *counter = n;
            n -= 1;
            if n == 0 {
                n = 3;
            }
        }
        self.counter_select[0] = 0;
        self.counter_select[30] = 2;
    }

    #[inline(always)]
    fn run_counter(&mut self, i: usize) {
        let mut n = self.counters[i] as i32;
        let old = n;
        n = n.wrapping_sub(1);
        if old & 7 == 0 {
            n = n.wrapping_sub(6 - i as i32);
        }
        self.counters[i] = n as u32;
    }

    #[inline(always)]
    fn read_counter(&self, rate: usize) -> u32 {
        self.counters[self.counter_select[rate]] & COUNTER_MASK[rate]
    }

    fn update_voice_vol(&mut self, addr: usize) {
        let mut l = self.regs[addr + V_VOLL] as i8 as i32;
        let mut r = self.regs[addr + V_VOLR] as i8 as i32;
        if l * r < self.surround_threshold {
            // Opposite signs: negate the negative values.
            l ^= l >> 7;
            r ^= r >> 7;
        }
        let v = &mut self.voices[addr >> 4];
        v.volume[0] = l & v.enabled;
        v.volume[1] = r & v.enabled;
    }

    pub fn mute_voices(&mut self, mask: i32) {
        self.mute_mask = mask;
        for i in 0..8 {
            self.voices[i].enabled = (mask >> i & 1) - 1;
            self.update_voice_vol(i * 0x10);
        }
    }

    #[inline(always)]
    pub fn read(&self, addr: usize) -> u8 {
        self.regs[addr]
    }

    /// DSP write data may include the CPU no_read_before_write marker; only the lowest eight bits
    /// matter.
    pub fn write(&mut self, addr: usize, data: i32) {
        self.regs[addr] = data as u8;
        let low = addr & 0x0F;
        if low < 0x2 {
            self.update_voice_vol(low ^ addr);
        } else if low == 0xC {
            if addr == R_KON {
                self.new_kon = i32::from(data as u8);
            }
            if addr == R_ENDX {
                // Always cleared regardless of the written value.
                self.regs[R_ENDX] = 0;
            }
        }
    }

    fn soft_reset_common(&mut self) {
        self.noise = 0x4000;
        self.echo_hist_pos = 0;
        self.every_other_sample = 1;
        self.echo_offset = 0;
        self.phase = 0;
        self.init_counter();
    }

    /// Load the provided registers and reset all internal state from echo_hist through
    /// counter_select.
    pub fn load(&mut self, regs: &[u8; 128]) {
        self.regs = *regs;
        self.echo_hist = [[0; 2]; ECHO_HIST_SIZE * 2];
        self.echo_hist_pos = 0;
        self.every_other_sample = 0;
        self.kon = 0;
        self.noise = 0;
        self.echo_offset = 0;
        self.echo_length = 0;
        self.phase = 0;
        self.counters = [0; 4];
        self.new_kon = 0;
        self.t_koff = 0;
        self.voices = [Voice::default(); 8];
        self.counter_select = [0; 32];
        for v in &mut self.voices {
            v.brr_offset = 1;
            v.buf_pos = 0;
        }
        self.new_kon = i32::from(self.regs[R_KON]);
        self.mute_voices(self.mute_mask);
        self.soft_reset_common();
    }

    pub fn reset(&mut self) {
        self.load(&INITIAL_REGS);
    }

    /// Decode four BRR samples into the voice's ring buffer; nybbles contains four nibbles in
    /// 0xABCD order.
    #[inline(always)]
    pub fn decode_brr4(v: &mut Voice, brr_header: i32, mut nybbles: i32) {
        let scale = (brr_header >> 4) as usize;
        let right_shift = SHIFTS[scale] as u32;
        let left_shift = SHIFTS[scale + 16] as u32;
        let filter = brr_header & 0x0C;
        let mut pos = v.buf_pos;
        let end = pos + 4;
        while pos < end {
            // Each integer conversion is required.
            let mut s = ((((nybbles as i16 as i32) >> right_shift) as u16 as i32) << left_shift)
                as i16 as i32;
            let p1 = v.buf[pos + BRR_BUF_SIZE - 1];
            let p2 = v.buf[pos + BRR_BUF_SIZE - 2] >> 1;
            if filter >= 8 {
                s += p1;
                s -= p2;
                if filter == 8 {
                    // s += p1 * 0.953125 - p2 * 0.46875
                    s += p2 >> 4;
                    s += (p1 * -3) >> 6;
                } else {
                    // s += p1 * 0.8984375 - p2 * 0.40625
                    s += (p1 * -13) >> 7;
                    s += (p2 * 3) >> 4;
                }
            } else if filter != 0 {
                // s += p1 * 0.46875
                s += p1 >> 1;
                s += (-p1) >> 5;
            }
            s = clamp16(s);
            s = (s * 2) as i16 as i32;
            v.buf[pos + BRR_BUF_SIZE] = s;
            v.buf[pos] = s;
            pos += 1;
            nybbles = nybbles.wrapping_shl(4);
        }
        if pos >= BRR_BUF_SIZE {
            pos = 0;
        }
        v.buf_pos = pos;
    }

    /// Run clock_count DSP clocks (about 1,024,000 per second), with one sample every 32 clocks.
    /// RAM contains RAM_SIZE bytes.
    pub fn run<O: DspObserver>(&mut self, ram: &mut [u8], clock_count: i32, obs: &mut O) {
        let new_phase = self.phase + clock_count;
        let mut count = new_phase >> 5;
        self.phase = new_phase & 31;
        if count == 0 {
            return;
        }
        let ram = &mut ram[..RAM_SIZE];
        let slow_gaussian = i32::from(self.regs[R_PMON] >> 1) | i32::from(self.regs[R_NON]);
        let noise_rate = (self.regs[R_FLG] & 0x1F) as usize;

        // Master volumes remain constant throughout this call.
        let mut mvoll = self.regs[R_MVOLL] as i8 as i32;
        let mut mvolr = self.regs[R_MVOLR] as i8 as i32;
        let mut evoll = self.regs[R_EVOLL] as i8 as i32;
        let mut evolr = self.regs[R_EVOLR] as i8 as i32;
        if !self.echo_enable {
            mvoll = 127;
            mvolr = 127;
            evoll = 0;
            evolr = 0;
        }
        if mvoll * mvolr < self.surround_threshold {
            mvoll = -mvoll; // remove surround
        }

        loop {
            // TRACE: trace_tick()
            obs.tick();
            // Read KON/KOFF
            self.every_other_sample ^= 1;
            if self.every_other_sample != 0 {
                self.new_kon &= !self.kon;
                self.kon = self.new_kon;
                self.t_koff = i32::from(self.regs[R_KOFF]);
            }
            self.run_counter(1);
            self.run_counter(2);
            self.run_counter(3);

            // Bruit
            if self.read_counter(noise_rate) == 0 {
                let feedback = (self.noise << 13) ^ (self.noise << 14);
                self.noise = (feedback & 0x4000) ^ (self.noise >> 1);
            }

            let mut pmon_input: i32 = 0;
            let mut echo_out_l: i32 = 0;
            let mut echo_out_r: i32 = 0;
            for vi in 0..8usize {
                let vbit = 1i32 << vi;
                let vr = vi * 0x10;
                let mut sample_ptr_off = (usize::from(self.regs[R_DIR]) * 0x100
                    + usize::from(self.regs[vr + V_SRCN]) * 4)
                    & 0xFFFF;
                if sample_ptr_off >= 0xFFFD {
                    sample_ptr_off -= 0xFFFD; // stay within RAM
                }
                let sample_ptr = |ram: &[u8], i: usize| -> usize {
                    let a = sample_ptr_off + i * 2;
                    usize::from(ram[a]) | usize::from(ram[a + 1]) << 8
                };

                let v = &mut self.voices[vi];
                let mut brr_header = i32::from(ram[v.brr_addr as usize]);
                let mut kon_delay = v.kon_delay;

                // Hauteur
                let mut pitch = (i32::from(self.regs[vr + V_PITCHL])
                    | i32::from(self.regs[vr + V_PITCHH]) << 8)
                    & 0x3FFF;
                if i32::from(self.regs[R_PMON]) & vbit != 0 {
                    pitch += ((pmon_input >> 5) * pitch) >> 10;
                }

                // Phases KON
                kon_delay -= 1;
                if kon_delay >= 0 {
                    v.kon_delay = kon_delay;
                    // Prepare BRR decoding for the next sample.
                    if kon_delay == 4 {
                        let start = sample_ptr(ram, 0);
                        let lp = sample_ptr(ram, 1);
                        // TRACE: trace_begin(voice, ram, srcn, start, loop, noise)
                        obs.key_on(vi, ram, start, lp, i32::from(self.regs[R_NON]) & vbit != 0);
                        v.brr_addr = start as i32;
                        v.brr_offset = 1;
                        v.buf_pos = 0;
                        brr_header = 0; // ignore header for this sample
                    }
                    // L'enveloppe ne tourne jamais pendant KON
                    v.env = 0;
                    v.hidden_env = 0;
                    // Suspend BRR decoding except during the final three delay samples.
                    v.interp_pos = if kon_delay & 3 != 0 { 0x4000 } else { 0 };
                    // Pas d'avance de hauteur pendant KON
                    pitch = 0;
                }

                let mut env = v.env;

                // Interpolation gaussienne
                {
                    let mut output: i32 = 0;
                    self.regs[vr + V_ENVX] = (env >> 4) as u8;
                    if env != 0 {
                        let offset = ((v.interp_pos as u32) >> 3 & 0x1FE) as usize;
                        let fwd = offset;
                        let rev = 510 - offset;
                        let inp = v.buf_pos + ((v.interp_pos as u32) >> 12) as usize;
                        let g = |i: usize| i32::from(GAUSS[i]);
                        let b = &v.buf;
                        if slow_gaussian & vbit == 0 {
                            // approximation rapide (pas de PMON/bruit)
                            output = (g(fwd) * b[inp]
                                + g(fwd + 1) * b[inp + 1]
                                + g(rev + 1) * b[inp + 2]
                                + g(rev) * b[inp + 3])
                                >> 11;
                            output = (output * env) >> 11;
                        } else {
                            output = (self.noise * 2) as i16 as i32;
                            if i32::from(self.regs[R_NON]) & vbit == 0 {
                                output = (g(fwd) * b[inp]) >> 11;
                                output += (g(fwd + 1) * b[inp + 1]) >> 11;
                                output += (g(rev + 1) * b[inp + 2]) >> 11;
                                output = output as i16 as i32;
                                output += (g(rev) * b[inp + 3]) >> 11;
                                output = clamp16(output);
                                output &= !1;
                            }
                            output = (output * env) >> 11 & !1;
                        }
                        let l = output * v.volume[0];
                        let r = output * v.volume[1];
                        if i32::from(self.regs[R_EON]) & vbit != 0 {
                            echo_out_l = echo_out_l.wrapping_add(l);
                            echo_out_r = echo_out_r.wrapping_add(r);
                        }
                    }
                    pmon_input = output;
                    self.regs[vr + V_OUTX] = (output >> 8) as u8;
                }

                // Software reset or sample end.
                if self.regs[R_FLG] & 0x80 != 0 || (brr_header & 3) == 1 {
                    v.env_mode = ENV_RELEASE;
                    env = 0;
                }

                if self.every_other_sample != 0 {
                    if self.t_koff & vbit != 0 {
                        v.env_mode = ENV_RELEASE;
                    }
                    if self.kon & vbit != 0 {
                        v.kon_delay = 5;
                        v.env_mode = ENV_ATTACK;
                        self.regs[R_ENDX] &= !(vbit as u8);
                    }
                }

                // Update the envelope, pitch and BRR decoding. Skip BRR after the release finishes.
                let mut skip_brr = false;
                if v.kon_delay == 0 {
                    if v.env_mode == ENV_RELEASE {
                        env -= 0x8;
                        v.env = env;
                        if env <= 0 {
                            v.env = 0;
                            skip_brr = true;
                        }
                    } else {
                        Self::run_envelope(v, &self.regs[vr..vr + 0x10], env, |rate| {
                            self.counters[self.counter_select[rate]] & COUNTER_MASK[rate]
                        });
                    }
                }

                if !skip_brr {
                    // Apply pitch
                    let old_pos = v.interp_pos;
                    let mut interp_pos = (old_pos & 0x3FFF) + pitch;
                    if interp_pos > 0x7FFF {
                        interp_pos = 0x7FFF;
                    }
                    v.interp_pos = interp_pos;

                    // Decode BRR if needed.
                    if old_pos >= 0x4000 {
                        let nybbles =
                            i32::from(ram[((v.brr_addr + v.brr_offset) & 0xFFFF) as usize]) * 0x100
                                + i32::from(
                                    ram[((v.brr_addr + v.brr_offset + 1) & 0xFFFF) as usize],
                                );
                        let mut brr_offset = v.brr_offset;
                        brr_offset += 2;
                        if brr_offset >= 9 {
                            // next BRR block
                            let mut brr_addr = (v.brr_addr + 9) & 0xFFFF;
                            if brr_header & 1 != 0 {
                                brr_addr = sample_ptr(ram, 1) as i32;
                                if v.kon_delay == 0 {
                                    self.regs[R_ENDX] |= vbit as u8;
                                }
                            }
                            v.brr_addr = brr_addr;
                            brr_offset = 1;
                        }
                        v.brr_offset = brr_offset;
                        Self::decode_brr4(v, brr_header, nybbles);
                    }
                }

                // skip_brr:
                if v.kon_delay == 0 {
                    let (l, r) = (v.volume[0], v.volume[1]);
                    // TRACE: trace_voice(voice, pitch, env, volume, sample, left, right, releasing, muted)
                    obs.voice(
                        vi,
                        &VoiceSample {
                            pitch: (u32::from(self.regs[vr + V_PITCHL])
                                | u32::from(self.regs[vr + V_PITCHH]) << 8)
                                & 0x3FFF,
                            env: v.env as u32,
                            volume: l.unsigned_abs().max(r.unsigned_abs()),
                            sample: pmon_input,
                            left: l,
                            right: r,
                            releasing: v.env_mode == ENV_RELEASE,
                            muted: self.regs[R_FLG] & 0xC0 != 0,
                        },
                    );
                }
            }

            // Echo position.
            let trace_echo_index = (self.echo_offset >> 2) as usize;
            let mut echo_offset = self.echo_offset;
            let echo_ptr =
                ((usize::from(self.regs[R_ESA]) * 0x100) + echo_offset as usize) & 0xFFFF;
            if echo_offset == 0 {
                self.echo_length = i32::from(self.regs[R_EDL] & 0x0F) * 0x800;
            }
            echo_offset += 4;
            if echo_offset >= self.echo_length {
                echo_offset = 0;
            }
            self.echo_offset = echo_offset;

            // FIR
            let le16s = |a: usize| (u16::from(ram[a]) | u16::from(ram[a + 1]) << 8) as i16 as i32;
            let mut echo_in_l = le16s(echo_ptr);
            let mut echo_in_r = le16s(echo_ptr + 2);

            let mut hp = self.echo_hist_pos + 1;
            if hp >= ECHO_HIST_SIZE {
                hp = 0;
            }
            self.echo_hist_pos = hp;
            self.echo_hist[hp] = [echo_in_l, echo_in_r];
            self.echo_hist[hp + 8] = [echo_in_l, echo_in_r];

            let fir = |i: usize| i32::from(self.regs[R_FIR + i * 0x10] as i8);
            echo_in_l = echo_in_l.wrapping_mul(fir(7));
            echo_in_r = echo_in_r.wrapping_mul(fir(7));
            for i in 0..7 {
                let h = self.echo_hist[hp + i + 1];
                echo_in_l = echo_in_l.wrapping_add(h[0].wrapping_mul(fir(i)));
                echo_in_r = echo_in_r.wrapping_add(h[1].wrapping_mul(fir(i)));
            }

            // Echo output.
            if self.regs[R_FLG] & 0x20 == 0 {
                let efb = i32::from(self.regs[R_EFB] as i8);
                let l = (echo_out_l >> 7).wrapping_add(echo_in_l.wrapping_mul(efb) >> 14);
                let r = (echo_out_r >> 7).wrapping_add(echo_in_r.wrapping_mul(efb) >> 14);
                let l = clamp16(l);
                let r = clamp16(r);
                ram[echo_ptr] = l as u8;
                ram[echo_ptr + 1] = (l >> 8) as u8;
                ram[echo_ptr + 2] = r as u8;
                ram[echo_ptr + 3] = (r >> 8) as u8;
            }

            // TRACE: trace_mix(regs, echo_index, mvoll, mvolr, evoll, evolr)
            obs.mix(&self.regs, trace_echo_index, [mvoll, mvolr], [evoll, evolr]);

            // Final PCM output (MVOL, EVOL and FLG mute) is not computed because it is not
            // observed.
            count -= 1;
            if count == 0 {
                break;
            }
        }
    }

    /// ADSR/GAIN envelope outside the release phase.
    #[inline(always)]
    fn run_envelope(
        v: &mut Voice,
        vregs: &[u8],
        mut env: i32,
        read_counter: impl Fn(usize) -> u32,
    ) {
        let rate: i32;
        let adsr0 = i32::from(vregs[V_ADSR0]);
        let mut env_data = i32::from(vregs[V_ADSR1]);
        if adsr0 >= 0x80 {
            // ADSR
            if v.env_mode > ENV_DECAY {
                // Optimized sustain processing.
                env -= 1;
                env -= env >> 8;
                let rate = (env_data & 0x1F) as usize;
                v.hidden_env = env;
                if read_counter(rate) == 0 {
                    v.env = env;
                }
                return;
            } else if v.env_mode == ENV_DECAY {
                env -= 1;
                env -= env >> 8;
                rate = (adsr0 >> 3 & 0x0E) + 0x10;
            } else {
                // attaque
                rate = (adsr0 & 0x0F) * 2 + 1;
                env += if rate < 31 { 0x20 } else { 0x400 };
            }
        } else {
            // GAIN
            env_data = i32::from(vregs[V_GAIN]);
            let mode = env_data >> 5;
            if mode < 4 {
                // direct
                env = env_data * 0x10;
                rate = 31;
            } else {
                rate = env_data & 0x1F;
                if mode == 4 {
                    // 4: linear decrease.
                    env -= 0x20;
                } else if mode < 6 {
                    // 5: exponential decrease.
                    env -= 1;
                    env -= env >> 8;
                } else {
                    // 6 and 7: linear increase.
                    env += 0x20;
                    if mode > 6 && v.hidden_env as u32 >= 0x600 {
                        env += 0x8 - 0x20; // 7: two-slope increase
                    }
                }
            }
        }

        // Niveau de sustain
        if (env >> 8) == (env_data >> 5) && v.env_mode == ENV_DECAY {
            v.env_mode = ENV_SUSTAIN;
        }
        v.hidden_env = env;

        // Unsigned conversion also detects a negative linear decrease.
        if env as u32 > 0x7FF {
            env = if env < 0 { 0 } else { 0x7FF };
            if v.env_mode == ENV_ATTACK {
                v.env_mode = ENV_DECAY;
            }
        }
        if read_counter(rate as usize) == 0 {
            v.env = env; // the counter controls nothing else
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp16_saturates() {
        assert_eq!(clamp16(0x8000), 0x7FFF);
        assert_eq!(clamp16(-0x8001), -0x8000);
        assert_eq!(clamp16(1234), 1234);
        assert_eq!(clamp16(-32768), -32768);
    }

    #[test]
    fn counter_rates_match_hardware_periods() {
        // Envelope period in samples; masked bits of the selected counter reach zero once per
        // period.
        const PERIODS: [u32; 32] = [
            0, 2048, 1536, 1280, 1024, 768, 640, 512, 384, 320, 256, 192, 160, 128, 96, 80, 64, 48,
            40, 32, 24, 20, 16, 12, 10, 8, 6, 5, 4, 3, 2, 1,
        ];
        let mut d = Dsp::new();
        let mut hits = [0u32; 32];
        let n = 2048 * 3 * 5;
        for _ in 0..n {
            d.run_counter(1);
            d.run_counter(2);
            d.run_counter(3);
            for (r, h) in hits.iter_mut().enumerate() {
                if d.read_counter(r) == 0 {
                    *h += 1;
                }
            }
        }
        for r in 1..32 {
            assert_eq!(hits[r], n / PERIODS[r], "taux {r}");
        }
    }

    fn decode_block(v: &mut Voice, block: &[u8; 9]) -> Vec<i32> {
        let mut out = vec![];
        for k in 0..4 {
            let nyb = i32::from(block[1 + 2 * k]) * 0x100 + i32::from(block[2 + 2 * k]);
            let pos = v.buf_pos;
            Dsp::decode_brr4(v, i32::from(block[0]), nyb);
            out.extend_from_slice(&v.buf[pos..pos + 4]);
        }
        out
    }

    #[test]
    fn brr_scale_and_sign_extension() {
        let mut v = Voice::default();
        // Filter 0, scale 12: nibble 0x7 gives 7 << 11 = 0x3800, then double.
        let block = [0xC0, 0x7F, 0x80, 0x01, 0x00, 0, 0, 0, 0];
        let out = decode_block(&mut v, &block);
        assert_eq!(out[0], (7 << 11) * 2);
        assert_eq!(out[1], (-1i32 << 11) * 2);
        assert_eq!(out[2], (-8i32 << 11) * 2);
        assert_eq!(out[3], 0);
        assert_eq!(out[5], (1 << 11) * 2);
        // Scale 0: shift right by one bit.
        let mut v = Voice::default();
        let out = decode_block(&mut v, &[0x00, 0x7F, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(out[0], (7 >> 1) * 2);
        assert_eq!(out[1], (-1 >> 1) * 2);
        // Scales 13-15 retain only the sign (-2048 or 0).
        let mut v = Voice::default();
        let out = decode_block(&mut v, &[0xF0, 0x7F, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(out[0], 0);
        assert_eq!(out[1], -2048 * 2);
    }

    /// The DSP decoder must match the independent BRR decoder for pseudo-random blocks, including
    /// filters 0-3 and saturation.
    #[test]
    fn brr_filters_match_reference_decoder() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for filter in 0..4u8 {
            let mut v = Voice::default();
            let mut brr = vec![];
            let mut ours = vec![];
            for _ in 0..64 {
                let scale = (rnd() % 16) as u8;
                let mut block = [0u8; 9];
                block[0] = scale << 4 | filter << 2;
                for b in &mut block[1..] {
                    *b = rnd() as u8;
                }
                brr.extend_from_slice(&block);
                ours.extend(decode_block(&mut v, &block));
            }
            let reference = crate::brr::decode_for_tests(&brr);
            assert_eq!(ours.len(), reference.len());
            for (k, (&a, &b)) in ours.iter().zip(&reference).enumerate() {
                assert_eq!(f64::from(a), b, "filtre {filter}, échantillon {k}");
            }
        }
    }

    fn voice_with(adsr0: u8, adsr1: u8, gain: u8) -> [u8; 16] {
        let mut r = [0u8; 16];
        r[V_ADSR0] = adsr0;
        r[V_ADSR1] = adsr1;
        r[V_GAIN] = gain;
        r
    }

    fn step_env(v: &mut Voice, regs: &[u8], counter: impl Fn(usize) -> u32) {
        let env = v.env;
        Dsp::run_envelope(v, regs, env, counter);
    }

    #[test]
    fn adsr_attack_decay_sustain() {
        // Attack rate 15: add 0x400 per sample, counter always active.
        let regs = voice_with(0x8F, 0xE0 | 31, 0);
        let mut v = Voice {
            env_mode: ENV_ATTACK,
            ..Voice::default()
        };
        step_env(&mut v, &regs, |_| 0);
        assert_eq!(v.env, 0x400);
        step_env(&mut v, &regs, |_| 0);
        assert_eq!(v.env, 0x7FF);
        assert_eq!(v.env_mode, ENV_DECAY);
        // Exponential decay to sustain level 7 (0x700).
        let mut steps = 0;
        while v.env_mode == ENV_DECAY {
            step_env(&mut v, &regs, |_| 0);
            steps += 1;
            assert!(steps < 1000);
        }
        assert_eq!(v.env >> 8, 7);
        assert_eq!(v.env_mode, ENV_SUSTAIN);
        // Sustain: env -= 1 + env >> 8 while the counter is active.
        let before = v.env;
        step_env(&mut v, &regs, |_| 0);
        assert_eq!(v.env, before - 1 - ((before - 1) >> 8));
        // Inactive counter: update only the hidden level.
        let held = v.env;
        step_env(&mut v, &regs, |_| 1);
        assert_eq!(v.env, held);
        assert_eq!(v.hidden_env, held - 1 - ((held - 1) >> 8));
    }

    #[test]
    fn adsr_slow_attack_uses_0x20_steps() {
        let regs = voice_with(0x80 | 3, 0, 0);
        let mut v = Voice {
            env_mode: ENV_ATTACK,
            ..Voice::default()
        };
        Dsp::run_envelope(&mut v, &regs, 0, |_| 0);
        assert_eq!(v.env, 0x20);
    }

    #[test]
    fn gain_modes() {
        let run = |gain: u8, env: i32, hidden: i32| {
            let regs = voice_with(0, 0, gain);
            let mut v = Voice {
                env_mode: ENV_ATTACK,
                env,
                hidden_env: hidden,
                ..Voice::default()
            };
            Dsp::run_envelope(&mut v, &regs, env, |_| 0);
            v
        };
        // direct
        assert_eq!(run(0x7F, 0, 0).env, 0x7F0);
        assert_eq!(run(0x20, 0x500, 0).env, 0x200);
        // Linear decrease, saturated at zero.
        assert_eq!(run(0x80 | 31, 0x100, 0).env, 0xE0);
        assert_eq!(run(0x80 | 31, 0x10, 0).env, 0);
        // Exponential decrease.
        assert_eq!(run(0xA0 | 31, 0x400, 0).env, 0x3FF - (0x3FF >> 8));
        // Linear increase, saturated at 0x7FF.
        assert_eq!(run(0xC0 | 31, 0x100, 0).env, 0x120);
        assert_eq!(run(0xC0 | 31, 0x7F0, 0).env, 0x7FF);
        // Two slopes: add 0x20 below hidden level 0x600, then add 8.
        assert_eq!(run(0xE0 | 31, 0x100, 0x100).env, 0x120);
        assert_eq!(run(0xE0 | 31, 0x600, 0x600).env, 0x608);
        // Inactive counter: level unchanged.
        let regs = voice_with(0, 0, 0xC0 | 1);
        let mut v = Voice {
            env: 0x100,
            env_mode: ENV_ATTACK,
            ..Voice::default()
        };
        Dsp::run_envelope(&mut v, &regs, 0x100, |_| 3);
        assert_eq!(v.env, 0x100);
        assert_eq!(v.hidden_env, 0x120);
    }

    /// Minimal RAM with directory at $0100 and looping BRR source at $0200.
    fn ram_with_tone() -> Vec<u8> {
        let mut ram = vec![0u8; RAM_SIZE];
        ram[0x100..0x104].copy_from_slice(&[0x00, 0x02, 0x00, 0x02]);
        for b in 0..4 {
            let at = 0x200 + 9 * b;
            ram[at] = 0xB0 | if b == 3 { 3 } else { 0 };
            for j in 1..9 {
                ram[at + j] = if b % 2 == 0 { 0x77 } else { 0x99 };
            }
        }
        ram
    }

    #[derive(Default)]
    struct Log {
        ticks: u32,
        keys: Vec<(usize, usize, usize)>,
        voices: Vec<VoiceSample>,
        echo: Vec<usize>,
    }
    impl DspObserver for Log {
        fn tick(&mut self) {
            self.ticks += 1;
        }
        fn key_on(&mut self, v: usize, _: &[u8], s: usize, l: usize, _: bool) {
            self.keys.push((v, s, l));
        }
        fn voice(&mut self, v: usize, s: &VoiceSample) {
            if v == 0 {
                self.voices.push(*s);
            }
        }
        fn mix(&mut self, _: &[u8; 128], i: usize, _: [i32; 2], _: [i32; 2]) {
            self.echo.push(i);
        }
    }

    fn keyed_dsp(echo: bool) -> Dsp {
        let mut d = Dsp::new();
        let mut regs = [0u8; 128];
        regs[V_VOLL] = 100;
        regs[V_VOLR] = 50;
        regs[V_PITCHH] = 0x10;
        regs[V_GAIN] = 0x7F;
        regs[R_DIR] = 0x01;
        regs[R_MVOLL] = 127;
        regs[R_MVOLR] = 127;
        regs[R_FLG] = if echo { 0 } else { 0x20 };
        regs[R_ESA] = 0x80;
        regs[R_EDL] = 1;
        regs[R_EON] = 1;
        regs[R_FIR + 0x70] = 127;
        d.load(&regs);
        d.write(R_KON, 1);
        d
    }

    #[test]
    fn key_on_delay_then_direct_gain_output() {
        let mut d = keyed_dsp(false);
        let mut ram = ram_with_tone();
        let mut log = Log::default();
        d.run(&mut ram, 32 * 64, &mut log);
        assert_eq!(log.ticks, 64);
        assert_eq!(log.keys, vec![(0, 0x200, 0x200)]);
        // No observation during the five-sample KON delay.
        assert!(log.voices.len() >= 55 && log.voices.len() <= 60);
        let last = log.voices.last().unwrap();
        assert_eq!(last.env, 0x7F0);
        assert_eq!((last.left, last.right, last.volume), (100, 50, 100));
        assert!(log.voices.iter().any(|s| s.sample != 0));
        assert!(!last.releasing);
        // KOFF: linear release of eight units per sample.
        d.write(R_KOFF, 1);
        let mut log = Log::default();
        d.run(&mut ram, 32 * 4, &mut log);
        let envs: Vec<_> = log.voices.iter().map(|s| s.env).collect();
        assert!(log.voices.iter().any(|s| s.releasing));
        assert!(envs.windows(2).any(|w| w[0] == w[1] + 8), "{envs:?}");
    }

    #[test]
    fn echo_buffer_receives_voice_and_wraps() {
        let mut d = keyed_dsp(true);
        let mut ram = ram_with_tone();
        let mut log = Log::default();
        // EDL 1 = 0x800 bytes = 512 four-byte frames.
        d.run(&mut ram, 32 * 1100, &mut log);
        assert_eq!(log.echo[0], 0);
        assert_eq!(log.echo[511], 511);
        assert_eq!(log.echo[512], 0);
        assert!(ram[0x8000..0x8800].iter().any(|&b| b != 0));
        assert!(ram[0x8800..0x9000].iter().all(|&b| b == 0));
        // FLG bit 5 disables echo writes.
        let mut d = keyed_dsp(false);
        let mut ram = ram_with_tone();
        d.run(&mut ram, 32 * 1100, &mut ());
        assert!(ram[0x8000..0x8800].iter().all(|&b| b == 0));
    }

    #[test]
    fn echo_fir_and_feedback_follow_integer_formula() {
        // Echo alone: prefilled buffer through FIR (C7=64) and feedback (EFB=64), yielding
        // (in*64)*64 >> 14.
        let mut d = Dsp::new();
        let mut regs = [0u8; 128];
        regs[R_ESA] = 0x80;
        regs[R_EDL] = 1;
        regs[R_EFB] = 64;
        regs[R_FIR + 0x70] = 64;
        d.load(&regs);
        let mut ram = vec![0u8; RAM_SIZE];
        ram[0x8000..0x8002].copy_from_slice(&4000i16.to_le_bytes());
        ram[0x8002..0x8004].copy_from_slice(&(-4000i16).to_le_bytes());
        d.run(&mut ram, 32, &mut ());
        let l = i16::from_le_bytes([ram[0x8000], ram[0x8001]]);
        let r = i16::from_le_bytes([ram[0x8002], ram[0x8003]]);
        assert_eq!(i32::from(l), (4000 * 64 * 64) >> 14);
        assert_eq!(i32::from(r), (-4000 * 64 * 64) >> 14);
    }
}

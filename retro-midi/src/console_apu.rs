// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MIDI-Ochre (mikeyvids and contributors), November 2026.
// See backend/midi-ochre/ORIGIN.md and LICENSE.
//! Native register-level NES and Game Boy transcription (no JS runtime).
//! Derived from the pinned MIDI-Ochre register model, GPL-3.0-only.
//! Frame-level timing and register-derived dynamics are approximations;
//! length counters, sweep and envelope hardware are not cycle-accurate.
use crate::{
    Cancellation, Result,
    driver_cpu::{Bus, Gb, Mos},
    events::{self, Note, Score, Track},
};
use std::time::{Duration, Instant};
const MAX_WRITES: usize = 1_000_000;
const RATE: f64 = 44100.;
fn word(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn pitch(f: f64) -> f64 {
    (69. + 12. * (f / 440.).log2()).clamp(-2., 129.)
}
fn velocity(amp: f64) -> u8 {
    if amp <= 0. {
        0
    } else {
        (100. * amp.sqrt()).round().clamp(1., 127.) as u8
    }
}
fn duty(d: u8) -> f64 {
    let x = [0.125_f64, 0.25, 0.5, 0.75][usize::from(d & 3)];
    2. * (x * (1. - x)).sqrt()
}
struct Voice {
    track: Track,
    active: Option<Note>,
    drum: bool,
    level: u8,
    at: u32,
    energy: f64,
}
impl Voice {
    fn new(name: &str, drum: bool) -> Self {
        Self {
            track: Track {
                channel: 0,
                name: name.into(),
                notes: vec![],
            },
            active: None,
            drum,
            level: 0,
            at: 0,
            energy: 0.,
        }
    }
    fn on(&self) -> bool {
        self.active.is_some()
    }
    fn level(&mut self, t: u32, v: u8) {
        if self.on() {
            self.energy += f64::from(t.saturating_sub(self.at)) * f64::from(self.level).powi(4);
            self.at = t;
            self.level = v;
        }
    }
    fn stop(&mut self, t: u32) {
        self.level(t, self.level);
        if let Some(mut n) = self.active.take()
            && t > n.on
            && self.energy > 0.
        {
            n.off = t;
            n.velocity = (self.energy / f64::from(t - n.on))
                .powf(0.25)
                .round()
                .clamp(1., 127.) as u8;
            self.track.notes.push(n)
        }
    }
    fn start(&mut self, t: u32, p: f64, v: u8) {
        self.stop(t);
        let key = p.round().clamp(0., 127.) as u8;
        let bend = ((p - f64::from(key)) * 1e6).round().clamp(-2e6, 2e6) as i32;
        self.active = Some(Note {
            on: t,
            off: t,
            pitch: key,
            velocity: v,
            bends: if !self.drum && bend.abs() > 1000 {
                vec![(t, bend)]
            } else {
                vec![]
            },
        });
        self.at = t;
        self.level = v;
        self.energy = 0.;
    }
    fn change(&mut self, t: u32, p: f64, v: u8) {
        self.level(t, v);
        if let Some(n) = &mut self.active {
            let d = p - f64::from(n.pitch);
            if d.abs() > 2. {
                self.start(t, p, v)
            } else if !self.drum {
                let bend = (d * 1e6).round() as i32;
                if n.bends.last().map_or(0, |x| x.1).abs_diff(bend) > 5000 {
                    if n.bends.last().is_some_and(|x| x.0 == t) {
                        n.bends.pop();
                    }
                    n.bends.push((t, bend));
                }
            }
        }
    }
}
#[derive(Clone, Copy, Default)]
struct Reg {
    timer: u16,
    vol: u8,
    duty: u8,
    constant: bool,
    linear: u8,
    dac: bool,
    mode: u8,
    env_initial: u8,
    env_period: u8,
    env_up: bool,
    env_start: bool,
    env_div: u8,
    /// NES: length counter halt (pulse/noise bit 5, triangle control bit 7).
    /// Game Boy: length enable (NRx4 bit 6).
    halt: bool,
    length: u16,
    /// Game Boy: channel enabled flag (set by trigger, cleared by DAC off,
    /// length expiry, sweep overflow or NR52 power off).
    enabled: bool,
    sweep: u8,
    sweep_div: u8,
    sweep_reload: bool,
    sweep_on: bool,
    shadow: u16,
    lin_count: u8,
    lin_reload: bool,
}
/// NES length counter load table (index = register bits 7..3).
const NES_LENGTH: [u8; 32] = [
    10, 254, 20, 2, 40, 4, 80, 6, 160, 8, 60, 10, 14, 12, 26, 14, 12, 16, 24, 18, 48, 20, 96, 22,
    192, 24, 72, 26, 16, 28, 32, 30,
];
/// DMC output periods in CPU cycles per bit (NTSC, PAL).
const DMC_PERIOD: [[u16; 16]; 2] = [
    [
        428, 380, 340, 320, 286, 254, 226, 214, 190, 160, 142, 128, 106, 84, 72, 54,
    ],
    [
        398, 354, 316, 298, 276, 236, 210, 198, 176, 148, 132, 118, 98, 78, 66, 50,
    ],
];
/// Game Boy wave RAM after the GBS player start-up (same as GME).
const GB_WAVE_INIT: [u8; 16] = [
    0xac, 0xdd, 0xda, 0x48, 0x36, 0x02, 0xcf, 0x16, 0x2c, 0x04, 0xe5, 0x2c, 0xac, 0xdd, 0xda, 0x48,
];
/// DMC sample start requested by $4015; resolved by the bus, which can read
/// the sample bytes from CPU memory.
#[derive(Clone, Copy)]
pub(crate) struct DmcRequest {
    pub(crate) address: u16,
    pub(crate) bytes: u16,
    pub(crate) period: u16,
    pub(crate) looped: bool,
    pub(crate) dac: u8,
}
/// Output transfer of the reference playback chain (power gain): a
/// Blip_Buffer high-pass with a `highpass`-sample time constant and a band
/// limit of Butterworth magnitude `1/(1+(f/lowpass)^(2 order))`.
#[derive(Clone, Copy)]
struct Response {
    highpass: f64,
    lowpass: f64,
    order: i32,
}
impl Response {
    fn power(&self, frequency: f64) -> f64 {
        let cutoff = RATE / (std::f64::consts::TAU * self.highpass);
        let f2 = frequency * frequency;
        f2 / (f2 + cutoff * cutoff) / (1. + (frequency / self.lowpass).powi(2 * self.order))
    }
    /// Level of the calibration reference (50% pulse at 440 Hz) through this
    /// chain: velocities are expressed relative to it, as were the GME
    /// measurements. A single song-wide gain follows anyway.
    fn unit(self) -> f64 {
        Apu::pulse_fraction(440., 0.5, self).sqrt()
    }
}
// NSF: GME bass=80 -> bass_shift 7 (128 samples). Band limit fitted on GME
// renders of isolated constant voices (pulse 4 duties x 9 periods, triangle
// x 10, noise 2 modes x 16 periods): RMS residual 0.42 dB.
const NES_OUT: Response = Response {
    highpass: 128.,
    lowpass: 13500.,
    order: 4,
};
// GBS: GME bass=120 -> bass_shift 6 (64 samples, ~110 Hz). Fitted the
// same way on squares (4 duties x 9), wave (x 9) and noise (17 NR43
// values): RMS residual 0.41 dB.
const GB_OUT: Response = Response {
    highpass: 64.,
    lowpass: 13000.,
    order: 2,
};
fn sinc2(x: f64) -> f64 {
    let a = std::f64::consts::PI * x;
    if a.abs() < 1e-9 {
        1.
    } else {
        (a.sin() / a).powi(2)
    }
}
/// RMS (relative to the unfiltered value) of a random two-level sequence
/// clocked at `rate`: sinc^2 power spectrum through `out`.
fn random_nrz_level(rate: f64, out: Response) -> f64 {
    let steps = 6000;
    let top = (rate * 4.).min(80000.).max(rate);
    let df = top / f64::from(steps);
    let mut passed = 0.;
    for s in 0..steps {
        let f = (f64::from(s) + 0.5) * df;
        passed += sinc2(f / rate) * out.power(f) * df;
    }
    (2. / rate * passed).min(1.).sqrt()
}
/// Same for a periodic sequence of `lines.len()` steps whose DFT power per
/// line is `lines` (line k at k * rate / len, sinc^2 envelope).
fn periodic_nrz_level(rate: f64, lines: &[f64], out: Response) -> f64 {
    let n = lines.len();
    let (mut total, mut kept) = (0., 0.);
    for m in 1..n * 8 {
        let f = m as f64 * rate / n as f64;
        let w = lines[m % n] * sinc2(f / rate);
        total += w;
        kept += w * out.power(f);
    }
    (kept / total.max(1e-30)).sqrt()
}
/// Wave RAM, NR32 output level and period: key of the cached wave RMS.
type WaveKey = ([u8; 16], u8, u16);
pub(crate) struct Apu {
    voices: Vec<Voice>,
    r: [Reg; 7],
    enable: u8,
    clock: f64,
    vrc: bool,
    vrc_regs: [[u8; 3]; 3],
    vrc_global: u8,
    writes: usize,
    gb: bool,
    gb_master: u8,
    gb_route: u8,
    gb_wave: [u8; 16],
    /// Frame sequencer: time (samples) of the next clock, step and NES
    /// five-step mode. NES: quarter frames (~240 Hz); GB: 256 Hz ticks.
    seq_next: f64,
    seq_step: u8,
    seq_five: bool,
    noise_levels: [[f64; 16]; 2],
    levels: std::collections::HashMap<(u8, u16, u8), f64>,
    wave_cache: Option<(WaveKey, f64)>,
    dmc_regs: [u8; 4],
    dmc_dac: u8,
    dmc_end: f64,
    pub(crate) dmc_request: Option<DmcRequest>,
}
impl Apu {
    pub(crate) fn nes(clock: f64, vrc: bool) -> Self {
        let mut apu = Self {
            voices: [
                "NES Pulse 1",
                "NES Pulse 2",
                "NES Triangle",
                "NES Noise",
                "NES DPCM (drums)",
                "VRC6 Pulse 1",
                "VRC6 Pulse 2",
                "VRC6 Saw",
            ]
            .into_iter()
            .enumerate()
            .map(|(i, n)| Voice::new(n, i == 3 || i == 4))
            .collect(),
            r: [Reg::default(); 7],
            // Power-up: all channels disabled. The NSF player performs the
            // specified APU initialisation before INIT (see `nsf`).
            enable: 0,
            clock,
            vrc,
            vrc_regs: [[0; 3]; 3],
            vrc_global: 0,
            writes: 0,
            gb: false,
            gb_master: 0x77,
            gb_route: 0xff,
            gb_wave: [0; 16],
            seq_next: 0.,
            seq_step: 1,
            seq_five: false,
            noise_levels: Self::noise_levels(clock),
            levels: Default::default(),
            wave_cache: None,
            dmc_regs: [0; 4],
            dmc_dac: 0,
            dmc_end: 0.,
            dmc_request: None,
        };
        // Power-up/$4017=0: the first quarter frame comes one step later.
        apu.seq_next = apu.nes_quarter();
        apu
    }
    pub(crate) fn gb() -> Self {
        let mut r = [Reg::default(); 7];
        r[0].duty = 2;
        r[1].duty = 2;
        Self {
            voices: ["GB Square 1", "GB Square 2", "GB Wave", "GB Noise"]
                .into_iter()
                .enumerate()
                .map(|(i, n)| Voice::new(n, i == 3))
                .collect(),
            r,
            enable: 0,
            clock: 4194304.,
            vrc: false,
            vrc_regs: [[0; 3]; 3],
            vrc_global: 0,
            writes: 0,
            gb: true,
            // DMG boot ROM state: NR50=$77, NR51=$F3 (wave and noise left
            // only until the driver routes them).
            gb_master: 0x77,
            gb_route: 0xf3,
            gb_wave: GB_WAVE_INIT,
            seq_next: 0.,
            seq_step: 0,
            seq_five: false,
            noise_levels: [[1.; 16]; 2],
            levels: Default::default(),
            wave_cache: None,
            dmc_regs: [0; 4],
            dmc_dac: 0,
            dmc_end: 0.,
            dmc_request: None,
        }
    }
    fn nes_response(frequency: f64) -> f64 {
        NES_OUT.power(frequency)
    }
    /// Fraction of the AC power of a pulse (duty `d`, fundamental `f`)
    /// passed by the output chain `out`, all harmonics up to 60 kHz.
    fn pulse_fraction(f: f64, d: f64, out: Response) -> f64 {
        let total = d * (1. - d);
        let mut passed = 0.;
        let mut n = 1.;
        while n * f < 60000. || n < 2. {
            let s = (std::f64::consts::PI * n * d).sin();
            passed += 2. * s * s / (n * n * std::f64::consts::PI.powi(2)) * out.power(f * n);
            n += 1.;
        }
        (passed / total).min(1.)
    }
    /// Cached pulse fraction: the harmonic sum is re-evaluated at every
    /// frame-sequencer clock otherwise.
    fn pulse_level(&mut self, timer: u16, duty_code: u8) -> f64 {
        let key = (0, timer, duty_code & 3);
        if let Some(v) = self.levels.get(&key) {
            return *v;
        }
        let d = [0.125_f64, 0.25, 0.5, 0.75][usize::from(duty_code & 3)];
        let (f, out) = if self.gb {
            (131072. / f64::from(2048 - (timer & 0x7ff)), GB_OUT)
        } else {
            (self.clock / (16. * (f64::from(timer) + 1.)), NES_OUT)
        };
        let v = Self::pulse_fraction(f, d, out).sqrt() / out.unit();
        self.levels.insert(key, v);
        v
    }
    /// Fraction of the AC power of the 32-step triangle (odd harmonics,
    /// power ~ 1/n^4) passed by the output chain.
    fn triangle_fraction(f: f64) -> f64 {
        let mut passed = 0.;
        let mut n = 1.;
        while n * f < 60000. || n < 2. {
            passed += Self::nes_response(f * n) / n.powi(4);
            n += 2.;
        }
        passed / (std::f64::consts::PI.powi(4) / 96.)
    }
    /// Relative AC RMS of the noise channel at volume 15 for each mode and
    /// period: a random NRZ sequence clocked at `clock / period` (long mode,
    /// sinc^2 spectrum) or the 93-step short sequence (line spectrum, 16
    /// ones in 93 as produced by the 15-bit LFSR with tap 6).
    fn noise_levels(clock: f64) -> [[f64; 16]; 2] {
        const NTSC: [u16; 16] = [
            4, 8, 16, 32, 64, 96, 128, 160, 202, 254, 380, 508, 762, 1016, 2034, 4068,
        ];
        const PAL: [u16; 16] = [
            4, 8, 14, 30, 60, 88, 118, 148, 188, 236, 354, 472, 708, 944, 1890, 3778,
        ];
        let periods = if clock < 1700000. { PAL } else { NTSC };
        let mut lfsr: u16 = 1;
        let mut seq = [0_f64; 93];
        for _ in 0..1000 {
            let feedback = (lfsr ^ (lfsr >> 6)) & 1;
            lfsr = lfsr >> 1 | feedback << 14;
        }
        for x in &mut seq {
            *x = f64::from(lfsr & 1);
            let feedback = (lfsr ^ (lfsr >> 6)) & 1;
            lfsr = lfsr >> 1 | feedback << 14;
        }
        let mean = seq.iter().sum::<f64>() / 93.;
        let lines: Vec<f64> = (0..93)
            .map(|k| {
                let (mut re, mut im) = (0., 0.);
                for (j, x) in seq.iter().enumerate() {
                    let a = std::f64::consts::TAU * (k * j) as f64 / 93.;
                    re += (x - mean) * a.cos();
                    im -= (x - mean) * a.sin();
                }
                re * re + im * im
            })
            .collect();
        let short_rms = 2. * (mean * (1. - mean)).sqrt();
        let mut out = [[0.; 16]; 2];
        for (k, &period) in periods.iter().enumerate() {
            let rate = clock / f64::from(period);
            out[0][k] = random_nrz_level(rate, NES_OUT) / NES_OUT.unit();
            out[1][k] = short_rms * periodic_nrz_level(rate, &lines, NES_OUT) / NES_OUT.unit();
        }
        out
    }
    fn nes_volume(r: &Reg) -> u8 {
        if r.constant { r.vol } else { r.env_initial }
    }
    fn nes_vel(&mut self, r: Reg, noise: bool) -> u8 {
        let v = f64::from(Self::nes_volume(&r)) / 15.;
        let amplitude = if noise {
            v * (0.0741 / 0.1128)
                * self.noise_levels[usize::from(r.mode != 0)][usize::from(r.timer & 15)]
        } else {
            v * duty(r.duty) * self.pulse_level(r.timer, r.duty)
        };
        velocity(amplitude)
    }
    fn triangle_velocity(p: f64) -> u8 {
        let f = 440. * 2f64.powf((p - 69.) / 12.);
        // 16 equally spaced DAC steps, RMS sqrt(21.25); not a
        // full-range square wave. No arbitrary musical bass EQ.
        let level = Self::triangle_fraction(f).sqrt() / NES_OUT.unit();
        velocity((0.12765 / 0.1128) * 21.25_f64.sqrt() / 7.5 * level)
    }
    fn nes_envelope(r: &mut Reg, v: u8) {
        r.constant = v & 16 != 0;
        r.vol = v & 15;
        r.env_period = v & 15;
        r.halt = v & 32 != 0;
    }
    /// One frame-sequencer step lasts 7457.5 (NTSC) or 8313.5 (PAL) CPU
    /// cycles: about 240/200 Hz envelope and linear-counter clocks, half that
    /// for length counters and sweeps.
    fn nes_quarter(&self) -> f64 {
        (if self.clock < 1700000. {
            8313.5
        } else {
            7457.5
        }) * RATE
            / self.clock
    }
    fn nes_advance(&mut self, t: u32) {
        let q = self.nes_quarter();
        loop {
            let frame = self.seq_next;
            let dmc = self.dmc_end;
            if self.voices[4].on() && dmc <= frame && dmc <= f64::from(t) {
                // Non-looping DPCM sample exhausted: the channel goes idle.
                self.voices[4].stop(dmc.round() as u32);
                continue;
            }
            if frame > f64::from(t) {
                break;
            }
            let step = self.seq_step;
            self.nes_frame(frame.round() as u32, step.is_multiple_of(2));
            self.seq_step = (step + 1) % 4;
            self.seq_next = frame + if step == 3 && self.seq_five { 2. } else { 1. } * q;
        }
    }
    /// Quarter-frame clock (envelopes, triangle linear counter), plus the
    /// half-frame clock (length counters, sweeps) on even steps.
    fn nes_frame(&mut self, t: u32, half: bool) {
        for i in [0, 1, 3] {
            let r = &mut self.r[i];
            if r.env_start {
                r.env_start = false;
                r.env_div = r.env_period;
                r.env_initial = 15;
            } else if r.env_div == 0 {
                r.env_div = r.env_period;
                if r.env_initial > 0 {
                    r.env_initial -= 1;
                } else if r.halt {
                    r.env_initial = 15;
                }
            } else {
                r.env_div -= 1;
            }
        }
        let tri = &mut self.r[2];
        if tri.lin_reload {
            tri.lin_count = tri.linear;
        } else if tri.lin_count > 0 {
            tri.lin_count -= 1;
        }
        if !tri.halt {
            tri.lin_reload = false;
        }
        if half {
            for r in self.r.iter_mut().take(4) {
                if r.length > 0 && !r.halt {
                    r.length -= 1;
                }
            }
            for (i, r) in self.r.iter_mut().enumerate().take(2) {
                if r.sweep_div == 0 {
                    r.sweep_reload = true;
                    let shift = r.sweep & 7;
                    if shift > 0 && r.sweep & 0x80 != 0 && r.timer >= 8 {
                        let offset = i32::from(r.timer >> shift);
                        let offset = if r.sweep & 8 != 0 {
                            // Pulse 1 negates in one's complement.
                            -offset - i32::from(i == 0)
                        } else {
                            offset
                        };
                        let target = i32::from(r.timer) + offset;
                        if (0..0x800).contains(&target) {
                            r.timer = target as u16;
                        }
                    }
                } else {
                    r.sweep_div -= 1;
                }
                if r.sweep_reload {
                    r.sweep_reload = false;
                    r.sweep_div = (r.sweep >> 4) & 7;
                }
            }
        }
        for i in 0..4 {
            self.nes_sync(i, t);
        }
    }
    /// The sweep unit mutes a pulse whose target period overflows, even with
    /// the sweep disabled (shift 0 doubles the period: timer >= $400 mutes).
    fn sweep_muted(r: &Reg) -> bool {
        let offset = if r.sweep & 8 != 0 {
            0
        } else {
            r.timer >> (r.sweep & 7)
        };
        r.timer < 8 || r.timer + offset >= 0x800
    }
    /// Starts, updates or ends the MIDI note of channel `i` from the actual
    /// audibility of the hardware voice at `t`.
    fn nes_sync(&mut self, i: usize, t: u32) {
        let r = self.r[i];
        let audible = r.length > 0
            && match i {
                2 => r.lin_count > 0 && r.timer > 2,
                3 => Self::nes_volume(&r) > 0,
                _ => Self::nes_volume(&r) > 0 && !Self::sweep_muted(&r),
            };
        let voice = &mut self.voices[i];
        if !audible {
            voice.stop(t);
            return;
        }
        let (p, vel) = match i {
            2 => {
                let p = self.nes_pitch(2);
                (p, Self::triangle_velocity(p))
            }
            3 => (Self::noise_pitch(r), self.nes_vel(r, true)),
            _ => (self.nes_pitch(i), self.nes_vel(r, false)),
        };
        let voice = &mut self.voices[i];
        if !voice.on() {
            voice.start(t, p, vel)
        } else if i == 3 {
            voice.level(t, vel)
        } else {
            voice.change(t, p, vel)
        }
    }
    fn nes_pitch(&self, i: usize) -> f64 {
        pitch(self.clock / (if i == 2 { 32. } else { 16. } * (f64::from(self.r[i].timer) + 1.)))
    }
    fn noise_pitch(r: Reg) -> f64 {
        f64::from(
            if r.mode != 0 {
                [37, 39, 41, 43]
            } else {
                [35, 38, 42, 44]
            }[usize::from(r.timer >> 2).min(3)],
        )
    }
    pub(crate) fn write(&mut self, a: u8, v: u8, t: u32) {
        self.writes += 1;
        if self.writes > MAX_WRITES {
            return;
        }
        if self.gb {
            self.gb_advance(t);
            self.gb_write(a, v, t)
        } else {
            self.nes_advance(t);
            self.nes_write(a, v, t)
        }
    }
    fn nes_load_length(&mut self, i: usize, v: u8) {
        if self.enable & (1 << i) != 0 {
            self.r[i].length = u16::from(NES_LENGTH[usize::from(v >> 3)]);
        }
    }
    fn nes_write(&mut self, a: u8, v: u8, t: u32) {
        match a {
            0x15 => {
                self.enable = v;
                for i in 0..4 {
                    if v & (1 << i) == 0 {
                        self.r[i].length = 0;
                    }
                    self.nes_sync(i, t);
                }
                let playing = self.voices[4].on() && f64::from(t) < self.dmc_end;
                if v & 16 == 0 {
                    self.voices[4].stop(t);
                } else if !playing {
                    let pal = usize::from(self.clock < 1700000.);
                    self.dmc_request = Some(DmcRequest {
                        address: 0xc000 + u16::from(self.dmc_regs[2]) * 64,
                        bytes: u16::from(self.dmc_regs[3]) * 16 + 1,
                        period: DMC_PERIOD[pal][usize::from(self.dmc_regs[0] & 15)],
                        looped: self.dmc_regs[0] & 0x40 != 0,
                        dac: self.dmc_dac,
                    });
                }
            }
            0x17 => {
                self.seq_five = v & 0x80 != 0;
                if self.seq_five {
                    // Five-step mode clocks every unit immediately.
                    self.seq_step = 0;
                    self.seq_next = f64::from(t);
                    self.nes_advance(t);
                } else {
                    self.seq_step = 1;
                    self.seq_next = f64::from(t) + self.nes_quarter();
                }
            }
            0..=7 => {
                let i = usize::from(a >> 2);
                match a & 3 {
                    0 => {
                        let r = &mut self.r[i];
                        Self::nes_envelope(r, v);
                        r.duty = v >> 6;
                    }
                    1 => {
                        self.r[i].sweep = v;
                        self.r[i].sweep_reload = true;
                    }
                    2 => self.r[i].timer = self.r[i].timer & 0x700 | u16::from(v),
                    _ => {
                        let r = &mut self.r[i];
                        r.timer = r.timer & 255 | u16::from(v & 7) << 8;
                        // The envelope restarts at the next quarter frame.
                        r.env_start = true;
                        self.nes_load_length(i, v);
                        self.voices[i].stop(t);
                    }
                }
                self.nes_sync(i, t)
            }
            8..=11 => {
                let r = &mut self.r[2];
                match a {
                    8 => {
                        // Reload value and control flag only: the counter
                        // itself changes at the next quarter frame.
                        r.linear = v & 127;
                        r.halt = v & 128 != 0;
                    }
                    10 => r.timer = r.timer & 0x700 | u16::from(v),
                    11 => {
                        r.timer = r.timer & 255 | u16::from(v & 7) << 8;
                        r.lin_reload = true;
                        self.nes_load_length(2, v);
                        // No phase reset nor envelope on the triangle: a
                        // rewrite at the sounding pitch is inaudible and must
                        // not split a held note. A new pitch is a new note.
                        let key = self.nes_pitch(2).round().clamp(0., 127.) as u8;
                        if self.voices[2]
                            .active
                            .as_ref()
                            .is_none_or(|n| n.pitch != key)
                        {
                            self.voices[2].stop(t);
                        }
                    }
                    _ => {}
                }
                self.nes_sync(2, t)
            }
            12..=15 => {
                let r = &mut self.r[3];
                match a {
                    12 => Self::nes_envelope(r, v),
                    14 => {
                        r.timer = u16::from(v & 15);
                        r.mode = v >> 7
                    }
                    15 => {
                        r.env_start = true;
                        self.nes_load_length(3, v);
                        self.voices[3].stop(t);
                    }
                    _ => {}
                }
                self.nes_sync(3, t)
            }
            16..=19 => {
                self.dmc_regs[usize::from(a - 16)] = v;
                if a == 17 {
                    self.dmc_dac = v & 127;
                }
            }
            _ => {}
        }
    }
    /// Plays a DPCM sample whose bytes were read by the bus: `rms` is the AC
    /// level of the delta-modulated DAC (after the output high-pass) in DAC
    /// steps, `cycles` its duration in CPU cycles (`None`: looping).
    pub(crate) fn dmc_start(&mut self, t: u32, rms: f64, cycles: Option<f64>, end_dac: u8) {
        self.dmc_dac = end_dac;
        self.dmc_end = cycles.map_or(f64::INFINITY, |c| f64::from(t) + c * RATE / self.clock);
        // Same reference unit as the other voices: AC RMS of a 50% pulse at
        // volume 15 (GME .1128 / 2) versus DMC .42545 per 127 steps.
        let amplitude = rms * (0.42545 / 127.) / (0.1128 / 2.);
        let vel = velocity(amplitude);
        self.voices[4].stop(t);
        if vel > 0 {
            self.voices[4].start(t, 36., vel);
        }
    }
    fn gb_pitch(r: Reg, i: usize) -> f64 {
        pitch(if i == 2 { 65536. } else { 131072. } / f64::from(2048 - (r.timer & 0x7ff)))
    }
    fn gb_gain(&self, i: usize) -> f64 {
        // NR50 controls left/right DAC gain independently (0 still has
        // gain 1); NR51 routes each voice to either or both sides.
        let left = if self.gb_route & (1 << (i + 4)) != 0 {
            f64::from((self.gb_master >> 4 & 7) + 1) / 8.
        } else {
            0.
        };
        let right = if self.gb_route & (1 << i) != 0 {
            f64::from((self.gb_master & 7) + 1) / 8.
        } else {
            0.
        };
        ((left * left + right * right) * 0.5).sqrt()
    }
    /// Unfiltered wave RMS (reference for the filtered level).
    #[cfg(test)]
    fn gb_wave_rms(wave: &[u8; 16], shift: u8) -> f64 {
        if shift == 0 {
            return 0.;
        }
        let mut sum = 0.;
        let mut sum2 = 0.;
        for &b in wave {
            for sample in [b >> 4, b & 15] {
                let x = f64::from(sample >> (shift - 1));
                sum += x;
                sum2 += x * x;
            }
        }
        ((sum2 / 32. - (sum / 32_f64).powi(2)).max(0.)).sqrt() / 7.5
    }
    /// Wave channel level through the GBS output chain: the 32 held
    /// samples form a line spectrum (DFT x sinc), weighted by GB_OUT.
    fn gb_wave_level(&mut self, shift: u8, timer: u16) -> f64 {
        if shift == 0 {
            return 0.;
        }
        let key = (self.gb_wave, shift, timer);
        if let Some((k, v)) = self.wave_cache
            && k == key
        {
            return v;
        }
        let samples: Vec<f64> = self
            .gb_wave
            .iter()
            .flat_map(|b| [b >> 4, b & 15])
            .map(|x| f64::from(x >> (shift - 1)))
            .collect();
        let mean = samples.iter().sum::<f64>() / 32.;
        let lines: Vec<f64> = (0..32)
            .map(|k| {
                let (mut re, mut im) = (0., 0.);
                for (j, x) in samples.iter().enumerate() {
                    let a = std::f64::consts::TAU * (k * j) as f64 / 32.;
                    re += (x - mean) * a.cos();
                    im -= (x - mean) * a.sin();
                }
                (re * re + im * im) / 1024.
            })
            .collect();
        let f = 65536. / f64::from(2048 - (timer & 0x7ff));
        let mut power = 0.;
        let mut m = 1_u32;
        while f64::from(m) * f < 60000. || m < 32 {
            let x = f64::from(m);
            power += 2. * lines[m as usize % 32] * sinc2(x / 32.) * GB_OUT.power(x * f);
            m += 1;
        }
        let v = power.sqrt() / 7.5 / GB_OUT.unit();
        self.wave_cache = Some((key, v));
        v
    }
    /// Noise level (NR43): random NRZ at the LFSR clock (15-bit) or the
    /// 127-step sequence of the 7-bit mode, through GB_OUT.
    fn gb_noise_level(&mut self, poly: u8) -> f64 {
        const DIV: [u32; 8] = [8, 16, 32, 48, 64, 80, 96, 112];
        let key = (1, u16::from(poly), 0);
        if let Some(v) = self.levels.get(&key) {
            return *v;
        }
        let shift = poly >> 4;
        let v = if shift >= 14 {
            0.
        } else {
            let rate = 4194304. / f64::from(DIV[usize::from(poly & 7)] << shift);
            if poly & 8 != 0 {
                let lines = [1.; 127];
                let mut flat = lines;
                flat[0] = 0.;
                2. * (64_f64 * 63.).sqrt() / 127. * periodic_nrz_level(rate, &flat, GB_OUT)
            } else {
                random_nrz_level(rate, GB_OUT)
            }
        };
        let v = v / GB_OUT.unit();
        self.levels.insert(key, v);
        v
    }
    fn gb_vel(&mut self, r: Reg, i: usize, gain: f64) -> u8 {
        let amplitude = match i {
            2 => self.gb_wave_level(r.mode, r.timer),
            3 => f64::from(r.vol) / 15. * self.gb_noise_level(r.linear),
            _ => f64::from(r.vol) / 15. * duty(r.duty) * self.pulse_level(r.timer, r.duty),
        };
        velocity(amplitude * gain)
    }
    /// NRx2: initial volume, direction and period. The current volume only
    /// changes on trigger or envelope clocks; a DAC switched off (upper five
    /// bits zero) disables the channel at once.
    fn gb_envelope(r: &mut Reg, value: u8) {
        r.env_initial = value >> 4;
        r.env_period = value & 7;
        r.env_up = value & 8 != 0;
        r.dac = value & 0xf8 != 0;
        if !r.dac {
            r.enabled = false;
        }
    }
    fn gb_sweep_target(r: &Reg) -> u16 {
        let d = r.shadow >> (r.sweep & 7);
        if r.sweep & 8 != 0 {
            r.shadow.saturating_sub(d)
        } else {
            r.shadow + d
        }
    }
    fn gb_trigger(r: &mut Reg, i: usize) {
        r.enabled = r.dac;
        if r.length == 0 {
            r.length = if i == 2 { 256 } else { 64 };
        }
        r.vol = r.env_initial;
        r.env_div = r.env_period;
        if i == 0 {
            let period = (r.sweep >> 4) & 7;
            r.shadow = r.timer & 0x7ff;
            r.sweep_div = if period == 0 { 8 } else { period };
            r.sweep_on = period != 0 || r.sweep & 7 != 0;
            if r.sweep & 7 != 0 && Self::gb_sweep_target(r) > 2047 {
                r.enabled = false;
            }
        }
    }
    /// 256 Hz frame sequencer (GME phase: first tick at power-up): length
    /// counters every tick, sweep at 128 Hz, envelopes at 64 Hz.
    fn gb_advance(&mut self, t: u32) {
        let tick = RATE / 256.;
        while self.seq_next <= f64::from(t) {
            let at = self.seq_next;
            for r in self.r.iter_mut().take(4) {
                if r.halt && r.length > 0 {
                    r.length -= 1;
                    if r.length == 0 {
                        r.enabled = false;
                    }
                }
            }
            self.seq_step = (self.seq_step + 1) & 3;
            if self.seq_step == 0 {
                for i in [0, 1, 3] {
                    let r = &mut self.r[i];
                    if r.env_div > 0 {
                        r.env_div -= 1;
                        if r.env_div == 0 {
                            r.env_div = r.env_period;
                            if r.env_up && r.vol < 15 {
                                r.vol += 1;
                            } else if !r.env_up && r.vol > 0 {
                                r.vol -= 1;
                            }
                        }
                    }
                }
            }
            if self.seq_step & 1 == 1 {
                let r = &mut self.r[0];
                if r.sweep_div > 0 {
                    r.sweep_div -= 1;
                    if r.sweep_div == 0 {
                        let period = (r.sweep >> 4) & 7;
                        r.sweep_div = if period == 0 { 8 } else { period };
                        if r.sweep_on && period != 0 {
                            let target = Self::gb_sweep_target(r);
                            if target > 2047 {
                                r.enabled = false;
                            } else if r.sweep & 7 != 0 {
                                r.shadow = target;
                                r.timer = target;
                                if Self::gb_sweep_target(r) > 2047 {
                                    r.enabled = false;
                                }
                            }
                        }
                    }
                }
            }
            for i in 0..4 {
                self.gb_sync(i, at.round() as u32);
            }
            self.seq_next = at + tick;
        }
    }
    /// Starts, updates or ends the MIDI note of channel `i` from the actual
    /// audibility of the Game Boy voice (enabled, DAC, volume, routing).
    fn gb_sync(&mut self, i: usize, t: u32) {
        let r = self.r[i];
        let gain = self.gb_gain(i);
        let audible = r.enabled
            && gain > 0.
            && match i {
                // Frequencies above 2041/2045 only produce DC.
                2 => r.dac && r.mode != 0 && r.timer & 0x7ff <= 2045,
                3 => r.vol > 0,
                _ => r.vol > 0 && r.timer & 0x7ff <= 2041,
            };
        if !audible {
            self.voices[i].stop(t);
            return;
        }
        let vel = self.gb_vel(r, i, gain);
        let p = if i == 3 {
            if r.mode < 4 {
                42.
            } else if r.mode < 8 {
                44.
            } else if r.mode < 11 {
                38.
            } else {
                35.
            }
        } else {
            Self::gb_pitch(r, i)
        };
        let voice = &mut self.voices[i];
        if !voice.on() {
            voice.start(t, p, vel)
        } else if i == 3 {
            voice.level(t, vel)
        } else {
            voice.change(t, p, vel)
        }
    }
    fn gb_write(&mut self, a: u8, v: u8, t: u32) {
        match a {
            20 | 21 => {
                if a == 20 {
                    self.gb_master = v;
                } else {
                    self.gb_route = v;
                }
            }
            22 => {
                if v & 128 == 0 {
                    for r in &mut self.r {
                        r.enabled = false;
                    }
                }
            }
            32..=47 => self.gb_wave[usize::from(a - 32)] = v,
            0..=4 | 6..=9 => {
                let i = usize::from(a >= 5);
                let r = &mut self.r[i];
                match a % 5 {
                    0 => r.sweep = v,
                    1 => {
                        r.duty = v >> 6;
                        r.length = 64 - u16::from(v & 63);
                    }
                    2 => Self::gb_envelope(r, v),
                    3 => r.timer = r.timer & 0x700 | u16::from(v),
                    _ => {
                        r.timer = r.timer & 255 | u16::from(v & 7) << 8;
                        r.halt = v & 64 != 0;
                        if v & 128 != 0 {
                            Self::gb_trigger(r, i);
                            self.voices[i].stop(t);
                        }
                    }
                }
            }
            10..=14 => {
                let r = &mut self.r[2];
                match a {
                    10 => {
                        r.dac = v & 128 != 0;
                        if !r.dac {
                            r.enabled = false;
                        }
                    }
                    11 => r.length = 256 - u16::from(v),
                    12 => r.mode = (v >> 5) & 3,
                    13 => r.timer = r.timer & 0x700 | u16::from(v),
                    _ => {
                        r.timer = r.timer & 255 | u16::from(v & 7) << 8;
                        r.halt = v & 64 != 0;
                        if v & 128 != 0 {
                            Self::gb_trigger(r, 2);
                            self.voices[2].stop(t);
                        }
                    }
                }
            }
            16..=19 => {
                let r = &mut self.r[3];
                match a {
                    16 => r.length = 64 - u16::from(v & 63),
                    17 => Self::gb_envelope(r, v),
                    18 => {
                        r.mode = v >> 4;
                        r.linear = v;
                    }
                    _ => {
                        r.halt = v & 64 != 0;
                        if v & 128 != 0 {
                            Self::gb_trigger(r, 3);
                            self.voices[3].stop(t);
                        }
                    }
                }
            }
            _ => return,
        }
        for i in 0..4 {
            self.gb_sync(i, t);
        }
    }
    fn expansion(&mut self, a: u16, v: u8, t: u32) {
        if !self.vrc {
            return;
        }
        self.writes += 1;
        if self.writes > MAX_WRITES {
            return;
        }
        if a == 0x9003 {
            self.vrc_global = v;
            for i in 0..3 {
                self.update_vrc(i, t)
            }
        } else {
            let i = (a >> 12).wrapping_sub(9) as usize;
            let j = usize::from(a & 4095);
            if i < 3 && j < 3 {
                self.vrc_regs[i][j] = v;
                self.update_vrc(i, t)
            }
        }
    }
    fn update_vrc(&mut self, i: usize, t: u32) {
        let r = self.vrc_regs[i];
        let vol = r[0] & if i == 2 { 63 } else { 15 };
        let period = (u16::from(r[2] & 15) << 8 | u16::from(r[1]))
            >> if self.vrc_global & 4 != 0 {
                8
            } else if self.vrc_global & 2 != 0 {
                4
            } else {
                0
            };
        let w = &mut self.voices[i + 5];
        if r[2] & 128 == 0
            || self.vrc_global & 1 != 0
            || vol == 0
            || i != 2 && r[0] & 128 != 0
            || period == 0
        {
            w.stop(t);
            return;
        }
        let p = pitch(self.clock / (if i == 2 { 14. } else { 16. } * (f64::from(period) + 1.)));
        let d = f64::from((r[0] >> 4 & 7) + 1) / 16.;
        let vel = velocity(if i == 2 {
            f64::from(vol) / 63. * 0.85
        } else {
            f64::from(vol) / 15. * 2. * (d * (1. - d)).sqrt() * 0.8
        });
        if w.on() {
            w.level(t, vel);
            w.change(t, p, vel)
        } else {
            w.start(t, p, vel)
        }
    }
    fn check(&self, start: Instant, cancel: &Cancellation) -> Result<()> {
        cancel.check()?;
        if start.elapsed() > Duration::from_secs(40) || self.writes > MAX_WRITES {
            return Err("Budget de transcription rétro dépassé".into());
        }
        Ok(())
    }
    pub(crate) fn finish(mut self, t: u32) -> Result<Vec<Track>> {
        // Writes past the budget were not applied: the end of the piece
        // would silently be missing.
        if self.writes > MAX_WRITES {
            return Err("Budget d'écritures APU dépassé : fin du morceau non transcrite".into());
        }
        if self.gb {
            self.gb_advance(t);
        } else {
            self.nes_advance(t);
        }
        let mut tracks = vec![];
        let mut ch = 0;
        let mut notes = 0;
        let mut bends = 0;
        for mut v in self.voices.drain(..) {
            v.stop(t);
            if v.track.notes.is_empty() {
                continue;
            }
            v.track.channel = if v.drum {
                9
            } else {
                if ch == 9 {
                    ch += 1
                }
                let c = ch;
                ch += 1;
                c
            };
            notes += v.track.notes.len();
            bends += v.track.notes.iter().map(|n| n.bends.len()).sum::<usize>();
            tracks.push(v.track)
        }
        if notes > 300000 || bends > 500000 {
            return Err("Budget de notes rétro dépassé".into());
        }
        Ok(tracks)
    }
}
struct NesBus {
    ram: Vec<u8>,
    wram: Vec<u8>,
    rom: Vec<u8>,
    flat: Vec<u8>,
    banks: [u8; 8],
    banked: bool,
    apu: Apu,
    t: u32,
}
impl Bus for NesBus {
    fn read(&self, a: u16) -> u8 {
        let a = usize::from(a);
        match a {
            0..=0x1fff => self.ram[a & 0x7ff],
            0x6000..=0x7fff => self.wram[a - 0x6000],
            0x8000..=0xffff => {
                if self.banked {
                    self.rom
                        .get(usize::from(self.banks[(a - 0x8000) >> 12]) * 4096 + (a & 4095))
                        .copied()
                        .unwrap_or(0)
                } else {
                    self.flat[a]
                }
            }
            0x4015 => 0x0f,
            _ => 0,
        }
    }
    fn write(&mut self, a: u16, v: u8) {
        match a {
            0..=0x1fff => self.ram[usize::from(a & 0x7ff)] = v,
            0x6000..=0x7fff => self.wram[usize::from(a - 0x6000)] = v,
            0x5ff8..=0x5fff => self.banks[usize::from(a - 0x5ff8)] = v,
            0x4000..=0x4017 => {
                self.apu.write((a - 0x4000) as u8, v, self.t);
                if let Some(req) = self.apu.dmc_request.take() {
                    let (rms, end_dac) = self.dmc_render(req);
                    let cycles =
                        (!req.looped).then(|| f64::from(req.bytes) * 8. * f64::from(req.period));
                    self.apu.dmc_start(self.t, rms, cycles, end_dac)
                }
            }
            _ => self.apu.expansion(a, v, self.t),
        }
    }
}
impl NesBus {
    /// Decodes the delta-modulated DPCM sample from CPU memory and returns
    /// the AC RMS of the DAC (in DAC steps) after the same 128-sample
    /// output high-pass as the tone channels, and the final DAC level.
    fn dmc_render(&self, req: DmcRequest) -> (f64, u8) {
        let clock = self.apu.clock;
        let dt = f64::from(req.period) / clock;
        let alpha = (-dt * RATE / 128.).exp();
        let mut dac = i32::from(req.dac);
        let mut low = f64::from(dac);
        let mut sum = 0.;
        let mut address = req.address;
        for _ in 0..req.bytes {
            let mut bits = self.read(address);
            address = address.checked_add(1).unwrap_or(0x8000);
            for _ in 0..8 {
                let step = if bits & 1 != 0 { 2 } else { -2 };
                bits >>= 1;
                if (0..=127).contains(&(dac + step)) {
                    dac += step;
                }
                low = low * alpha + f64::from(dac) * (1. - alpha);
                sum += (f64::from(dac) - low).powi(2);
            }
        }
        let n = f64::from(req.bytes) * 8.;
        ((sum / n).sqrt(), dac as u8)
    }
}
struct GbBus {
    rom: Vec<u8>,
    bank: usize,
    ram: Vec<u8>,
    apu: Apu,
    t: u32,
}
impl Bus for GbBus {
    fn read(&self, a: u16) -> u8 {
        let a = usize::from(a);
        match a {
            0..=0x3fff => self.rom[a],
            0x4000..=0x7fff => self.rom[self.bank * 0x4000 + a - 0x4000],
            0xa000..=0xdfff | 0xff80..=0xfffe => self.ram[a],
            0xe000..=0xfdff => self.ram[a - 0x2000],
            _ => 0,
        }
    }
    fn write(&mut self, a: u16, v: u8) {
        let a = usize::from(a);
        match a {
            0x2000..=0x3fff => self.bank = (usize::from(v) % (self.rom.len() / 0x4000)).max(1),
            0xa000..=0xdfff | 0xff80..=0xfffe => self.ram[a] = v,
            0xe000..=0xfdff => self.ram[a - 0x2000] = v,
            0xff10..=0xff3f => self.apu.write((a - 0xff10) as u8, v, self.t),
            _ => {}
        }
    }
}
fn encode(tracks: Vec<Track>, end: u32, title: &str) -> Result<Vec<u8>> {
    if tracks.is_empty() {
        return Err("Aucune note musicale extraite".into());
    }
    events::score_to_midi(
        events::normalize_console(Score {
            end,
            loop_start: None,
            fallback: 0,
            estimated: 0,
            tracks,
        }),
        title,
    )
}
/// PLAY period in output samples. The standard header rates stand for the
/// real vertical blank: 262x341 PPU dots minus 2 every 4 frames (29780.5
/// CPU cycles, 60.0988 Hz) on NTSC, 33247 cycles on PAL. The rounded
/// microsecond value drifts by about 1.6 ms per second against the console
/// (and against GME, which uses the same rule).
fn nsf_play_period(pal: bool, us: u16, clock: f64) -> f64 {
    match (pal, us) {
        (false, 0 | 16666) => 29780.5 * RATE / clock,
        (true, 0 | 20000) => 33247. * RATE / clock,
        _ => f64::from(us) * RATE / 1e6,
    }
}
pub fn nsf(
    data: &[u8],
    song: u16,
    seconds: u16,
    title: &str,
    cancel: &Cancellation,
) -> Result<Vec<u8>> {
    if data.len() < 128 {
        return Err("NSF tronqué".into());
    }
    let load = word(data, 8);
    let init = word(data, 10);
    let play = word(data, 12);
    if load < 0x6000 || init < 0x6000 || play < 0x6000 || data[0x7b] & !1 != 0 {
        return Err("Pilote ou extension NSF non pris en charge".into());
    }
    let pal = data[0x7a] & 3 == 1;
    let clock = if pal { 1662607. } else { 1789772. };
    let banks: [u8; 8] = data[0x70..0x78].try_into().unwrap();
    let banked = banks.iter().any(|b| *b != 0);
    let mut b = NesBus {
        ram: vec![0; 2048],
        wram: vec![0; 8192],
        rom: vec![],
        flat: vec![0; 65536],
        banks,
        banked,
        apu: Apu::nes(clock, data[0x7b] & 1 != 0),
        t: 0,
    };
    if banked {
        b.rom.resize(usize::from(load & 4095), 0);
        b.rom.extend_from_slice(&data[128..]);
    } else {
        for (a, v) in (usize::from(load)..65536).zip(&data[128..]) {
            if a < 0x8000 {
                b.wram[a - 0x6000] = *v
            } else {
                b.flat[a] = *v
            }
        }
    }
    // APU initialisation required by the NSF specification before INIT:
    // channels off, $4000-$4013 cleared, then $4015=$0F and $4017=$40.
    // Drivers that never write $4015 (e.g. SMB3 sound effects) rely on it.
    b.apu.write(0x15, 0, 0);
    for a in 0..0x14 {
        b.apu.write(a, 0, 0);
    }
    b.apu.write(0x15, 0x0f, 0);
    b.apu.write(0x17, 0x40, 0);
    let mut cpu = Mos::default();
    cpu.a = (song - 1) as u8;
    cpu.x = u8::from(pal);
    let start = Instant::now();
    cpu.call(&mut b, init, 2_000_000, cancel)?;
    let period = nsf_play_period(pal, word(data, if pal { 0x78 } else { 0x6e }), clock);
    let calls = (f64::from(seconds) * RATE / period).floor() as u32;
    if calls > 1_200_000 {
        return Err("Fréquence NSF excessive".into());
    }
    for i in 0..calls {
        b.apu.check(start, cancel)?;
        // The first PLAY follows INIT by one period (next NMI).
        b.t = (f64::from(i + 1) * period).round() as u32;
        cpu.call(&mut b, play, 250000, cancel)?;
    }
    let end = (f64::from(calls) * period).round() as u32;
    encode(b.apu.finish(end)?, end, title)
}
pub fn gbs(
    data: &[u8],
    song: u16,
    seconds: u16,
    title: &str,
    cancel: &Cancellation,
) -> Result<Vec<u8>> {
    if data.len() < 112 {
        return Err("GBS tronqué".into());
    }
    let load = usize::from(word(data, 6));
    let init = word(data, 8);
    let play = word(data, 10);
    let size = (load + data.len() - 112).div_ceil(16384).max(2) * 16384;
    let mut rom = vec![0; size];
    rom[load..load + data.len() - 112].copy_from_slice(&data[112..]);
    let mut b = GbBus {
        rom,
        bank: 1,
        ram: vec![0; 65536],
        apu: Apu::gb(),
        t: 0,
    };
    let mut cpu = Gb::default();
    cpu.a = (song - 1) as u8;
    cpu.sp = word(data, 12);
    if cpu.sp == 0 {
        cpu.sp = 0xfffe;
    }
    let start = Instant::now();
    cpu.call(&mut b, init, 2_000_000, cancel)?;
    let tac = data[15];
    let hz = if tac & 4 != 0 {
        [4096., 262144., 65536., 16384.][usize::from(tac & 3)]
            / f64::from(256 - u16::from(data[14]))
            * if tac & 128 != 0 { 2. } else { 1. }
    } else {
        59.7275_f64
    };
    let hz = hz.clamp(1., 4000.);
    let calls = (f64::from(seconds) * hz).floor() as u32;
    let period = RATE / hz;
    for i in 0..calls {
        b.apu.check(start, cancel)?;
        // The first PLAY follows INIT by one timer/vblank period.
        b.t = (f64::from(i + 1) * period).round() as u32;
        cpu.call(&mut b, play, 250000, cancel)?;
    }
    let end = (f64::from(calls) * period).round() as u32;
    encode(b.apu.finish(end)?, end, title)
}

#[cfg(test)]
mod dynamics_tests {
    use super::*;
    fn square(apu: &mut Apu, base: u8, volume: u8, t: u32) {
        apu.write(base + 1, 0x80, t);
        apu.write(base + 2, volume, t);
        apu.write(base + 3, 0xd6, t);
        apu.write(base + 4, 0x86, t);
    }
    #[test]
    fn gb_mix_preserves_routed_energy_and_mutes() {
        let mut a = Apu::gb();
        a.write(22, 0x80, 0);
        a.write(20, 0x77, 0);
        a.write(21, 0x11, 0); // both sides of square 1, square 2 muted
        square(&mut a, 0, 0xf0, 0);
        square(&mut a, 5, 0xf0, 0);
        let tracks = a.finish(44100).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].name, "GB Square 1");
        assert_eq!(tracks[0].notes[0].velocity, 100);
        let mut a = Apu::gb();
        a.write(21, 0x13, 0); // square 2 right only
        square(&mut a, 0, 0xf0, 0);
        square(&mut a, 5, 0xf0, 0);
        let tracks = a.finish(44100).unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].notes[0].velocity, 100);
        assert_eq!(tracks[1].notes[0].velocity, 84);
    }
    #[test]
    fn gb_envelope_and_wave_level_are_not_fixed_velocities() {
        let mut a = Apu::gb();
        square(&mut a, 0, 0xf1, 0);
        square(&mut a, 5, 0xf0, 0);
        let tracks = a.finish(44100 / 4).unwrap();
        assert!(tracks[0].notes[0].velocity < tracks[1].notes[0].velocity);
        let wave = [0x0f; 16];
        assert_eq!(Apu::gb_wave_rms(&wave, 1), 1.);
        assert!((Apu::gb_wave_rms(&wave, 2) - 7. / 15.).abs() < 1e-8);
        assert_eq!(Apu::gb_wave_rms(&[0x77; 16], 1), 0.);
    }
    #[test]
    fn nes_envelope_decay_and_triangle_response() {
        let mut a = Apu::nes(1789772., false);
        a.write(0x15, 3, 0);
        for (base, volume) in [(0, 0x80), (4, 0xbf)] {
            a.write(base, volume, 0);
            a.write(base + 2, 253, 0);
            a.write(base + 3, 0, 0);
        }
        let tracks = a.finish(44100 / 4).unwrap();
        assert_eq!(tracks.len(), 2);
        assert!(tracks[0].notes[0].off < tracks[1].notes[0].off);
        assert!(tracks[0].notes[0].velocity < tracks[1].notes[0].velocity);
        assert!(Apu::triangle_velocity(36.) < Apu::triangle_velocity(69.));
    }

    fn notes(tracks: &[Track], name: &str) -> Vec<(u32, u32, u8, u8)> {
        tracks
            .iter()
            .filter(|t| t.name == name)
            .flat_map(|t| t.notes.iter().map(|n| (n.on, n.off, n.pitch, n.velocity)))
            .collect()
    }
    // NTSC frame-sequencer step: 7457.5 CPU cycles = 183.75 samples.
    const Q: f64 = 7457.5 * RATE / 1789772.;
    #[test]
    fn nes_length_counter_ends_the_note_unless_halted() {
        for (reg0, expect) in [(0x9f, Some(20. * Q)), (0xbf, None)] {
            let mut a = Apu::nes(1789772., false);
            a.write(0x15, 1, 0);
            a.write(0, reg0, 0); // 50% duty, constant volume 15
            a.write(2, 0xfd, 0);
            a.write(3, 0x00, 0); // length index 0: 10 half frames
            let n = notes(&a.finish(44100).unwrap(), "NES Pulse 1");
            assert_eq!(n.len(), 1);
            match expect {
                Some(off) => assert!((f64::from(n[0].1) - off).abs() < 2., "{n:?}"),
                None => assert_eq!(n[0].1, 44100),
            }
        }
    }
    #[test]
    fn nes_triangle_linear_counter_and_inaudible_rewrites() {
        // Control clear, reload 16: silent 16 quarter frames after the
        // first reload, long before the length counter (30 half frames).
        let mut a = Apu::nes(1789772., false);
        a.write(0x15, 0x0f, 0);
        a.write(8, 0x10, 0);
        a.write(10, 0xfd, 0);
        a.write(11, 0xf8, 0);
        let n = notes(&a.finish(44100).unwrap(), "NES Triangle");
        assert_eq!(n.len(), 1);
        assert!((f64::from(n[0].1) - 17. * Q).abs() < 2., "{n:?}");
        // Control set: held; a $400B rewrite at the same pitch has no audible
        // effect on hardware and must not split the note; a new pitch does.
        let mut a = Apu::nes(1789772., false);
        a.write(0x15, 0x0f, 0);
        a.write(8, 0xff, 0);
        a.write(10, 0xfd, 0);
        a.write(11, 0xf8, 0);
        a.write(11, 0xf8, 10000);
        a.write(10, 0x7e, 20000);
        a.write(11, 0xf8, 20000);
        let n = notes(&a.finish(44100).unwrap(), "NES Triangle");
        assert_eq!(n.len(), 2, "{n:?}");
        assert_eq!((n[0].1, n[1].0, n[1].1), (20000, 20000, 44100));
        assert_ne!(n[0].2, n[1].2);
    }
    #[test]
    fn nes_sweep_overflow_mutes_low_pulses() {
        for (sweep, sounding) in [(0x00, false), (0x08, true)] {
            let mut a = Apu::nes(1789772., false);
            a.write(0x15, 0x0f, 0);
            a.write(1, sweep, 0);
            a.write(0, 0xbf, 0);
            a.write(2, 0x00, 0);
            a.write(3, 0x04, 0); // timer $400: target $800 unless negated
            assert_eq!(
                !notes(&a.finish(4410).unwrap(), "NES Pulse 1").is_empty(),
                sounding
            );
        }
        // An enabled upward sweep raises the pitch until the target overflows.
        let mut a = Apu::nes(1789772., false);
        a.write(0x15, 0x0f, 0);
        a.write(1, 0x81, 0); // enabled, period 0, shift 1
        a.write(0, 0xbf, 0);
        a.write(2, 0x00, 0);
        a.write(3, 0x01, 0);
        let n = notes(&a.finish(44100).unwrap(), "NES Pulse 1");
        assert!(n.len() >= 2 && n[1].2 < n[0].2, "{n:?}");
        assert!(n.last().unwrap().1 < 44100);
    }
    #[test]
    fn nes_noise_level_follows_the_measured_band_limit() {
        let a = Apu::nes(1789772., false);
        let db = |x: f64| 20. * x.log10();
        // GME renders: period index 0 is 12.4 dB below index 8, short mode
        // 2.5 dB below long mode at index 8 (16 ones in 93 steps).
        let long = a.noise_levels[0];
        assert!((db(long[0]) - db(long[8]) + 12.3).abs() < 1.5, "{long:?}");
        assert!((db(a.noise_levels[1][8]) - db(long[8]) + 2.5).abs() < 0.6);
        assert!((db(long[8])).abs() < 0.5);
        // Pulses: high 12.5% pulses lose harmonics, 440 Hz 50% does not.
        assert!(Apu::pulse_fraction(440., 0.5, NES_OUT) > 0.97);
        assert!(db(Apu::pulse_fraction(12429., 0.125, NES_OUT).sqrt()) < -4.);
    }
    #[test]
    fn nes_dmc_sample_level_and_duration_come_from_memory() {
        let render = |byte: u8| {
            let mut flat = vec![0; 65536];
            flat[0xc000..0xc011].fill(byte);
            let mut b = NesBus {
                ram: vec![0; 2048],
                wram: vec![0; 8192],
                rom: vec![],
                flat,
                banks: [0; 8],
                banked: false,
                apu: Apu::nes(1789772., false),
                t: 0,
            };
            b.write(0x4010, 0x0f); // fastest rate: 54 cycles per bit
            b.write(0x4011, 64);
            b.write(0x4012, 0); // $C000
            b.write(0x4013, 1); // 17 bytes
            b.write(0x4015, 0x10);
            notes(&b.apu.finish(44100).unwrap(), "NES DPCM (drums)")
        };
        let ramp = render(0xff);
        let flat = render(0x55);
        assert_eq!(ramp.len(), 1);
        let cycles = 17. * 8. * 54.;
        assert!(
            (f64::from(ramp[0].1) - cycles * RATE / 1789772.).abs() < 2.,
            "{ramp:?}"
        );
        assert!(
            flat.is_empty() || flat[0].3 < ramp[0].3,
            "{flat:?} {ramp:?}"
        );
    }
    #[test]
    fn nsf_standard_rate_is_the_real_vertical_blank() {
        assert!((nsf_play_period(false, 16666, 1789772.) - 29780.5 * RATE / 1789772.).abs() < 1e-9);
        assert!((nsf_play_period(true, 20000, 1662607.) - 33247. * RATE / 1662607.).abs() < 1e-9);
        assert!((nsf_play_period(false, 10000, 1789772.) - 441.).abs() < 1e-9);
    }
    #[test]
    fn gb_length_counter_dac_and_envelope_registers() {
        // Length 16/256 s with NR14 bit 6; without it the note is held.
        for (nr14, expect) in [(0xc6, Some(16. * RATE / 256.)), (0x86, None)] {
            let mut a = Apu::gb();
            a.write(1, 0x80 | 48, 0);
            a.write(2, 0xf0, 0);
            a.write(3, 0xd6, 0);
            a.write(4, nr14, 0);
            let n = notes(&a.finish(44100).unwrap(), "GB Square 1");
            assert_eq!(n.len(), 1);
            match expect {
                Some(off) => assert!((f64::from(n[0].1) - off).abs() < 2., "{n:?}"),
                None => assert_eq!(n[0].1, 44100),
            }
        }
        // NRx2 without trigger keeps the current volume; DAC off stops.
        let mut a = Apu::gb();
        square(&mut a, 0, 0xf0, 0);
        a.write(2, 0x30, 10000);
        a.write(2, 0x00, 20000);
        let n = notes(&a.finish(44100).unwrap(), "GB Square 1");
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].1, 20000);
        assert_eq!(n[0].3, 100);
    }
    #[test]
    fn gb_output_highpass_and_noise_band_limit() {
        let mut a = Apu::gb();
        a.gb_wave = [
            0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54,
            0x32, 0x10,
        ];
        let db = |x: f64| 20. * x.log10();
        // GME: 33 Hz wave 10.4 dB below 1 kHz; unfiltered RMS at 1 kHz.
        let low = a.gb_wave_level(1, 44);
        let mid = a.gb_wave_level(1, 1985);
        assert!((db(low) - db(mid) + 10.4).abs() < 0.6, "{low} {mid}");
        assert!((mid * GB_OUT.unit() / Apu::gb_wave_rms(&a.gb_wave, 1) - 1.).abs() < 0.02);
        // GME: NR43=$00 noise 13 dB below NR43=$70.
        let d = db(a.gb_noise_level(0x00)) - db(a.gb_noise_level(0x70));
        assert!((d + 13.).abs() < 1.5, "{d}");
        // Boot state routes the noise to the left output only.
        assert!((a.gb_gain(3) - 0.5_f64.sqrt()).abs() < 1e-12);
    }
    #[test]
    fn nsf_spec_init_enables_channels_without_driver_4015_write() {
        // INIT: constant-volume pulse, never touches $4015.
        let code = [
            0xa9, 0x3f, 0x8d, 0, 0x40, 0xa9, 0xfd, 0x8d, 2, 0x40, 0xa9, 0, 0x8d, 3, 0x40, 0x60,
            0x60,
        ];
        let mut b = vec![0; 128];
        b[..8].copy_from_slice(b"NESM\x1a\x01\x01\x01");
        b[8..10].copy_from_slice(&0x8000_u16.to_le_bytes());
        b[10..12].copy_from_slice(&0x8000_u16.to_le_bytes());
        b[12..14].copy_from_slice(&(0x8000 + 16_u16).to_le_bytes());
        b[0x6e..0x70].copy_from_slice(&16666_u16.to_le_bytes());
        b.extend(code);
        let midi = nsf(&b, 1, 1, "t", &Cancellation::default()).unwrap();
        assert!(
            midi.windows(3)
                .any(|w| w[0] & 0xf0 == 0x90 && w[1] == 69 && w[2] > 0)
        );
    }
    #[test]
    fn write_budget_overflow_is_an_explicit_error() {
        let mut a = Apu::gb();
        a.write(22, 0x80, 0);
        square(&mut a, 0, 0xf0, 0);
        assert!(a.finish(100).is_ok());
        let mut a = Apu::nes(1789772., false);
        for _ in 0..=MAX_WRITES {
            a.write(0x15, 1, 0);
        }
        let err = a.finish(100).err().expect("budget overflow must fail");
        assert!(err.to_string().contains("Budget"), "{err}");
    }
}

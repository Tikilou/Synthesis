// SPDX-License-Identifier: AGPL-3.0-only
//! Native register-stream decoder for SN76489, YM2612 and YM2413.
//! Unknown chip commands are rejected, never silently skipped.
//! Event semantics are tested against the
//! pinned MIDI-Ochre reference (GPL-3.0-only).
use crate::{
    Cancellation, Result,
    events::{Note, Score, Track},
};
const MAX_TIME: u32 = 44100 * 3600;
// Chip mix ratios measured on the Game Music Emu reference implementation (Vgm_Emu, 44.1 kHz)
// with synthetic VGM probes, RMS of a full-level voice relative to one
// YM2612 sine carrier at TL 0: SN76489 square at attenuation 0 is -6.70 dB,
// a full-scale YM2612 DAC square is +5.14 dB, and four in-phase carriers of
// algorithm 7 only reach +2.52 dB (output saturation). Velocities encode
// sqrt(amplitude), hence the /40 exponents. Applied only when both chips
// share the mix; a lone SN76489 keeps its own scale.
const PSG_VS_YM2612_DB: f64 = -6.70;
const DAC_VS_FM_DB: f64 = 5.14;
const FM_CARRIER_SUM_CEILING_DB: f64 = 2.52;
fn pitch(freq: f64) -> f64 {
    69. + 12. * (freq / 440.).log2()
}
fn attenuation_velocity(att: u8, db_per_step: f64) -> u8 {
    (100. * 10f64.powf(-f64::from(att) * db_per_step / 40.))
        .round()
        .clamp(1., 127.) as u8
}
struct Voice {
    track: Track,
    active: Option<usize>,
    drum: bool,
    bend_count: usize,
    level_at: u32,
    level_value: u8,
    energy: f64,
}
impl Voice {
    fn new(name: String, drum: bool) -> Self {
        Self {
            track: Track {
                channel: 0,
                name,
                notes: Vec::new(),
            },
            active: None,
            drum,
            bend_count: 0,
            level_at: 0,
            level_value: 0,
            energy: 0.,
        }
    }
    fn level(&mut self, t: u32, v: u8) {
        if self.active.is_none() {
            return;
        }
        self.energy +=
            f64::from(t.saturating_sub(self.level_at)) * f64::from(self.level_value).powi(4);
        self.level_at = t;
        self.level_value = v.min(127);
    }
    fn stop(&mut self, t: u32) {
        if let Some(i) = self.active {
            self.level(t, self.level_value);
            self.active = None;
            let n = &mut self.track.notes[i];
            if self.energy == 0. || t <= n.on {
                self.track.notes.pop();
                return;
            }
            if t > n.on {
                n.velocity = (self.energy / f64::from(t - n.on))
                    .powf(0.25)
                    .round()
                    .clamp(1., 127.) as u8;
            }
            n.off = t;
        }
    }
    fn start(&mut self, t: u32, p: f64, v: u8) {
        self.stop(t);
        let key = p.round().clamp(0., 127.) as u8;
        let bend = p - f64::from(key);
        let bends = if !self.drum && bend.abs() > 0.001 {
            vec![(t, (bend * 1e6).round().clamp(-2e6, 2e6) as i32)]
        } else {
            vec![]
        };
        self.bend_count += bends.len();
        self.active = Some(self.track.notes.len());
        self.level_at = t;
        self.level_value = v.min(127);
        self.energy = 0.;
        self.track.notes.push(Note {
            on: t,
            off: t,
            pitch: key,
            velocity: v.clamp(1, 127),
            bends,
        });
    }
    fn change(&mut self, t: u32, p: f64, v: u8) {
        let Some(i) = self.active else {
            return;
        };
        let n = &mut self.track.notes[i];
        let delta = p - f64::from(n.pitch);
        if delta.abs() <= 2. {
            let last = n.bends.last().map_or(0, |(_, v)| *v);
            let new = (delta * 1e6).round() as i32;
            if new.abs_diff(last) > 5000 {
                n.bends.push((t, new));
                self.bend_count += 1;
            }
        } else {
            self.start(t, p, v);
        }
    }
    fn hit(&mut self, t: u32, p: u8, v: u8) {
        self.track.notes.push(Note {
            on: t,
            off: t + 2205,
            pitch: p,
            velocity: v.clamp(1, 127),
            bends: vec![],
        });
    }
}
#[derive(Clone, Copy, Default)]
struct FmState {
    block: u8,
    fnum: u16,
    on: bool,
}
struct Synth {
    sn_clock: f64,
    ym_clock: f64,
    opll_clock: f64,
    fm: [Voice; 6],
    dac: Voice,
    regs: [[u8; 256]; 2],
    fm_state: [FmState; 6],
    fm_pan: [u8; 6],
    sn_pan: u8,
    dac_enabled: bool,
    last_dac: Option<u32>,
    sn: [Voice; 4],
    period: [u16; 4],
    att: [u8; 4],
    latch: usize,
    volume: bool,
    noise: u8,
    opll: [Voice; 9],
    rhythm: Voice,
    opregs: [u8; 64],
    opstate: [FmState; 9],
    rhythm_mode: bool,
    rhythm_bits: u8,
    psg_gain: f64,
}
impl Synth {
    fn new(sn_clock: f64, ym_clock: f64, opll_clock: f64) -> Self {
        Self {
            sn_clock,
            ym_clock,
            opll_clock,
            fm: std::array::from_fn(|i| Voice::new(format!("FM {}", i + 1), false)),
            dac: Voice::new("DAC (drums)".into(), true),
            regs: [[0; 256]; 2],
            fm_state: [FmState::default(); 6],
            fm_pan: [0xc0; 6],
            sn_pan: 0xff,
            dac_enabled: false,
            last_dac: None,
            sn: std::array::from_fn(|i| {
                Voice::new(
                    if i == 3 {
                        "PSG Noise".into()
                    } else {
                        format!("PSG {}", i + 1)
                    },
                    i == 3,
                )
            }),
            period: [0; 4],
            att: [15; 4],
            latch: 0,
            volume: false,
            noise: 0,
            opll: std::array::from_fn(|i| Voice::new(format!("OPLL {}", i + 1), false)),
            rhythm: Voice::new("OPLL Rhythm".into(), true),
            opregs: [0; 64],
            opstate: [FmState::default(); 9],
            rhythm_mode: false,
            rhythm_bits: 0,
            psg_gain: 1.,
        }
    }
    fn sn_pitch(&self, i: usize) -> Option<f64> {
        let period = self.period[i];
        if period == 0 || period >= 1023 {
            return None;
        }
        let p = pitch(self.sn_clock / (32. * f64::from(period)));
        (0.0..=127.).contains(&p).then_some(p)
    }
    fn sn_noise(&self) -> f64 {
        f64::from(
            if self.noise & 4 != 0 {
                [42, 44, 46, 38]
            } else {
                [37, 39, 41, 43]
            }[usize::from(self.noise & 3)],
        )
    }
    fn sn_velocity(&self, i: usize) -> u8 {
        if self.att[i] == 15 {
            return 0;
        }
        let sides = (u8::from(self.sn_pan & (1 << i) != 0)
            + u8::from(self.sn_pan & (1 << (i + 4)) != 0)) as f64;
        (f64::from(attenuation_velocity(self.att[i], 2.)) * (sides / 2.).powf(0.25) * self.psg_gain)
            .round()
            .clamp(0., 127.) as u8
    }
    fn sn_stereo(&mut self, v: u8, t: u32) {
        self.sn_pan = v;
        for i in 0..4 {
            let vel = self.sn_velocity(i);
            self.sn[i].level(t, vel);
        }
    }
    fn sn_write(&mut self, v: u8, t: u32) {
        if v & 128 != 0 {
            self.latch = usize::from((v >> 5) & 3);
            self.volume = v & 16 != 0;
        }
        let i = self.latch;
        if self.volume {
            self.att[i] = v & 15;
            if self.att[i] == 15 {
                self.sn[i].stop(t);
            } else if self.sn[i].active.is_some() {
                let vel = self.sn_velocity(i);
                self.sn[i].level(t, vel);
            } else {
                let p = if i == 3 {
                    Some(self.sn_noise())
                } else {
                    self.sn_pitch(i)
                };
                if let Some(p) = p {
                    let vel = self.sn_velocity(i);
                    self.sn[i].start(t, p, vel);
                }
            }
        } else if i == 3 {
            self.noise = v & 7;
            if self.sn[3].active.is_some() {
                let p = self.sn_noise();
                let vel = self.sn_velocity(3);
                self.sn[3].start(t, p, vel);
            }
        } else {
            self.period[i] = if v & 128 != 0 {
                (self.period[i] & 0x3f0) | u16::from(v & 15)
            } else {
                (self.period[i] & 15) | (u16::from(v & 63) << 4)
            };
            if let Some(p) = self.sn_pitch(i) {
                let vel = self.sn_velocity(i);
                if self.sn[i].active.is_some() {
                    self.sn[i].change(t, p, vel);
                } else if self.att[i] < 15 {
                    self.sn[i].start(t, p, vel);
                }
            }
        }
    }
    fn fm_pitch(&self, i: usize) -> Option<f64> {
        let s = self.fm_state[i];
        (s.fnum > 0).then(|| {
            pitch(f64::from(s.fnum) * self.ym_clock / 144. / 2f64.powi(21 - i32::from(s.block)))
        })
    }
    fn fm_vel(&self, i: usize) -> u8 {
        let p = i / 3;
        let c = i % 3;
        let carriers: &[usize] = match self.regs[p][0xb0 + c] & 7 {
            0..=3 => &[3],
            4 => &[1, 3],
            5 | 6 => &[1, 2, 3],
            _ => &[0, 1, 2, 3],
        };
        let slots = [0, 8, 4, 12];
        let energy: f64 = carriers
            .iter()
            .map(|&op| {
                10f64.powf(-f64::from(self.regs[p][0x40 + slots[op] + c] & 127) * 0.75 / 10.)
            })
            .sum::<f64>()
            .min(10f64.powf(FM_CARRIER_SUM_CEILING_DB / 10.));
        let sides = (self.fm_pan[i] & 0xc0).count_ones();
        (100. * (energy * f64::from(sides) / 2.).powf(0.25))
            .round()
            .clamp(0., 127.) as u8
    }
    fn dac_hit(&mut self, t: u32, sample: u8) {
        let sides = (self.fm_pan[5] & 0xc0).count_ones();
        let amp = f64::from(sample.abs_diff(128)) / 128.;
        let vel = (100.
            * amp.sqrt()
            * (f64::from(sides) / 2.).powf(0.25)
            * 10f64.powf(DAC_VS_FM_DB / 40.))
        .round()
        .clamp(0., 127.) as u8;
        if self
            .last_dac
            .is_none_or(|last| t.saturating_sub(last) > 1323)
            || self.dac.active.is_none()
        {
            if let Some(last) = self.last_dac {
                self.dac.stop((last + 441).min(t));
            }
            self.dac.start(t, 36., vel);
        } else {
            self.dac.level(t, vel);
        }
        self.last_dac = Some(t);
    }
    fn ym_write(&mut self, port: usize, a: u8, v: u8, t: u32) {
        self.regs[port][usize::from(a)] = v;
        if (0xb4..=0xb6).contains(&a) {
            let i = port * 3 + usize::from(a - 0xb4);
            self.fm_pan[i] = v;
            let vel = self.fm_vel(i);
            self.fm[i].level(t, vel);
        }
        if ((0x40..=0x4e).contains(&a) || (0xb0..=0xb2).contains(&a)) && a & 3 != 3 {
            let i = port * 3 + usize::from(a & 3);
            let vel = self.fm_vel(i);
            self.fm[i].level(t, vel);
        }
        if port == 0 {
            match a {
                0x2a => {
                    if self.dac_enabled {
                        self.dac_hit(t, v);
                    }
                    return;
                }
                0x2b => {
                    self.dac_enabled = v & 128 != 0;
                    if !self.dac_enabled {
                        self.dac.stop(t);
                    }
                    return;
                }
                0x28 => {
                    let c = v & 7;
                    if c & 3 == 3 {
                        return;
                    }
                    let i = usize::from(c & 3) + if c & 4 != 0 { 3 } else { 0 };
                    if i == 5 && self.dac_enabled {
                        return;
                    }
                    if v & 0xf0 != 0 {
                        if let Some(p) = self.fm_pitch(i) {
                            let vel = self.fm_vel(i);
                            self.fm[i].start(t, p, vel);
                            self.fm_state[i].on = true;
                        }
                    } else {
                        self.fm[i].stop(t);
                        self.fm_state[i].on = false;
                    }
                    return;
                }
                _ => {}
            }
        }
        if (0xa0..=0xa2).contains(&a) {
            let c = usize::from(a - 0xa0);
            let i = port * 3 + c;
            let hi = self.regs[port][0xa4 + c];
            self.fm_state[i].fnum = (u16::from(hi & 7) << 8) | u16::from(v);
            self.fm_state[i].block = (hi >> 3) & 7;
            if self.fm_state[i].on
                && !(i == 5 && self.dac_enabled)
                && let Some(p) = self.fm_pitch(i)
            {
                let vel = self.fm_vel(i);
                self.fm[i].change(t, p, vel);
            }
        }
    }
    fn op_pitch(&self, i: usize) -> Option<f64> {
        let s = self.opstate[i];
        (s.fnum > 0).then(|| {
            pitch(f64::from(s.fnum) * self.opll_clock / 72. / 2f64.powi(19 - i32::from(s.block)))
        })
    }
    fn op_vel(&self, i: usize) -> u8 {
        attenuation_velocity(self.opregs[0x30 + i] & 15, 3.)
    }
    fn op_write(&mut self, a: u8, v: u8, t: u32) {
        self.opregs[usize::from(a & 63)] = v;
        if (0x30..=0x38).contains(&a) {
            let i = usize::from(a - 0x30);
            let vel = self.op_vel(i);
            self.opll[i].level(t, vel);
        }
        if a == 0x0e {
            let enabled = v & 32 != 0;
            let bits = if enabled { v & 31 } else { 0 };
            for (i, &note) in [42, 49, 45, 38, 36].iter().enumerate() {
                if bits & !self.rhythm_bits & (1 << i) != 0 {
                    let att = match i {
                        0 => self.opregs[0x37] >> 4,
                        1 => self.opregs[0x38] & 15,
                        2 => self.opregs[0x38] >> 4,
                        3 => self.opregs[0x37] & 15,
                        _ => self.opregs[0x36] & 15,
                    };
                    self.rhythm.hit(t, note, attenuation_velocity(att, 3.));
                }
            }
            self.rhythm_mode = enabled;
            self.rhythm_bits = bits;
            return;
        }
        if (0x10..=0x18).contains(&a) {
            let i = usize::from(a - 0x10);
            self.opstate[i].fnum = (self.opstate[i].fnum & 256) | u16::from(v);
            if self.opstate[i].on
                && !(self.rhythm_mode && i >= 6)
                && let Some(p) = self.op_pitch(i)
            {
                let vel = self.op_vel(i);
                self.opll[i].change(t, p, vel);
            }
        } else if (0x20..=0x28).contains(&a) {
            let i = usize::from(a - 0x20);
            self.opstate[i].fnum = (u16::from(v & 1) << 8) | u16::from(self.opregs[0x10 + i]);
            self.opstate[i].block = (v >> 1) & 7;
            let key = v & 16 != 0;
            if self.rhythm_mode && i >= 6 {
                self.opstate[i].on = key;
                return;
            }
            if !key {
                self.opll[i].stop(t);
                self.opstate[i].on = false;
            } else if let Some(p) = self.op_pitch(i) {
                let vel = self.op_vel(i);
                if self.opstate[i].on {
                    self.opll[i].change(t, p, vel);
                } else {
                    self.opll[i].start(t, p, vel);
                    self.opstate[i].on = true;
                }
            }
        }
    }
    fn check_budget(&self) -> Result<()> {
        let (mut notes, mut bends) = (0, 0);
        for voice in self
            .fm
            .iter()
            .chain([&self.dac])
            .chain(self.sn.iter())
            .chain(self.opll.iter())
            .chain([&self.rhythm])
        {
            notes += voice.track.notes.len();
            bends += voice.bend_count;
        }
        if notes > 300000 || bends > 500000 {
            return Err("Budget d'événements VGM dépassé".into());
        }
        Ok(())
    }
    fn finish(self, t: u32, loop_start: Option<u32>, extras: Vec<Track>) -> Result<Score> {
        let mut tracks = Vec::new();
        let mut next = 0u8;
        let mut notes = 0;
        let mut bends = 0;
        for mut v in self
            .fm
            .into_iter()
            .chain([self.dac])
            .chain(self.sn)
            .chain(self.opll)
            .chain([self.rhythm])
        {
            v.stop(t);
            if v.track.notes.is_empty() {
                continue;
            }
            v.track.channel = if v.drum {
                9
            } else {
                if next == 9 {
                    next += 1;
                }
                if next > 15 {
                    return Err("Trop de voix mélodiques VGM".into());
                }
                let c = next;
                next += 1;
                c
            };
            notes += v.track.notes.len();
            bends += v.track.notes.iter().map(|n| n.bends.len()).sum::<usize>();
            tracks.push(v.track);
        }
        for mut track in extras {
            if track.channel != 9 {
                if next == 9 {
                    next += 1;
                }
                if next > 15 {
                    return Err("Trop de voix mélodiques VGM".into());
                }
                track.channel = next;
                next += 1;
            }
            notes += track.notes.len();
            bends += track.notes.iter().map(|n| n.bends.len()).sum::<usize>();
            tracks.push(track);
        }
        if notes == 0 || notes > 300000 || bends > 500000 {
            return Err("Flux VGM vide ou trop complexe".into());
        }
        Ok(Score {
            end: t,
            loop_start,
            fallback: 0,
            estimated: 0,
            tracks,
        })
    }
}
// HuC6280 register-level model: six independent melodic/noise voices,
// DDA bursts are mapped to percussion, not replayed as original audio.
#[derive(Clone, Copy, Default)]
struct PceReg {
    period: u16,
    vol: u8,
    enabled: bool,
    noise: bool,
    dda: bool,
    balance: u8,
    wave: [u8; 32],
    wave_at: usize,
}
struct Pce {
    clock: f64,
    selected: usize,
    master: u8,
    regs: [PceReg; 6],
    voices: [Voice; 6],
    noise: [Voice; 2],
    sample: Voice,
    last_sample: Option<u32>,
}
impl Pce {
    fn new(clock: f64) -> Self {
        Self {
            clock,
            selected: 0,
            master: 0xff,
            regs: [PceReg {
                balance: 0xff,
                ..Default::default()
            }; 6],
            voices: std::array::from_fn(|i| Voice::new(format!("PCE {}", i + 1), false)),
            noise: std::array::from_fn(|i| Voice::new(format!("PCE Noise {}", i + 5), true)),
            sample: Voice::new("PCE Samples (drums)".into(), true),
            last_sample: None,
        }
    }
    fn velocity(&self, i: usize, amplitude: f64) -> u8 {
        let r = self.regs[i];
        // HuC6280 channel volume and the master/channel L/R
        // attenuators are logarithmic. A balance step is two volume steps.
        let side = |shift: u8| {
            10f64.powf(
                -1.5 * (f64::from(31 - r.vol)
                    + 2. * f64::from(15 - (self.master >> shift & 15))
                    + 2. * f64::from(15 - (r.balance >> shift & 15)))
                    / 20.,
            )
        };
        let gain = ((side(0).powi(2) + side(4).powi(2)) / 2.).sqrt();
        (100. * (amplitude * gain).sqrt()).round().clamp(0., 127.) as u8
    }
    fn update(&mut self, i: usize, t: u32) {
        let r = self.regs[i];
        let mean = r.wave.iter().map(|&v| f64::from(v)).sum::<f64>() / 32.;
        let amp = (r
            .wave
            .iter()
            .map(|&v| (f64::from(v) - mean).powi(2))
            .sum::<f64>()
            / 32.)
            .sqrt()
            / 15.5;
        let vel = self.velocity(i, if r.noise { 1. } else { amp });
        let audible = r.enabled && r.vol > 0 && !r.dda;
        let p = pitch(self.clock / (32. * f64::from(if r.period == 0 { 4096 } else { r.period })));
        let v = &mut self.voices[i];
        if audible && !r.noise && (0.0..=127.0).contains(&p) {
            if v.active.is_some() {
                v.level(t, vel);
                v.change(t, p, vel)
            } else {
                v.start(t, p, vel)
            }
        } else {
            v.stop(t)
        }
        if i >= 4 {
            let n = &mut self.noise[i - 4];
            if audible && r.noise {
                if n.active.is_some() {
                    n.level(t, vel)
                } else {
                    n.start(t, 38., vel)
                }
            } else {
                n.stop(t)
            }
        }
    }
    fn write(&mut self, a: u8, v: u8, t: u32) {
        if a == 0 {
            self.selected = usize::from(v & 7);
            return;
        }
        if a == 1 {
            self.master = v;
            for i in 0..6 {
                self.update(i, t);
            }
            return;
        }
        let i = self.selected;
        if i >= 6 {
            return;
        }
        let r = &mut self.regs[i];
        match a {
            2 => r.period = r.period & 0xf00 | u16::from(v),
            3 => r.period = r.period & 255 | u16::from(v & 15) << 8,
            4 => {
                r.enabled = v & 128 != 0;
                r.dda = v & 64 != 0;
                r.vol = v & 31;
            }
            5 => r.balance = v,
            6 if r.dda => {
                let vel = self.velocity(i, f64::from((v & 31).abs_diff(16)) / 16.);
                if self
                    .last_sample
                    .is_none_or(|last| t.saturating_sub(last) > 2205)
                {
                    if let Some(last) = self.last_sample {
                        self.sample.stop((last + 441).min(t));
                    }
                    self.sample.start(t, 36., vel);
                } else {
                    self.sample.level(t, vel);
                }
                self.last_sample = Some(t);
                return;
            }
            6 if !r.enabled => {
                r.wave[r.wave_at] = v & 31;
                r.wave_at = (r.wave_at + 1) % 32;
            }
            7 if i >= 4 => r.noise = v & 128 != 0,
            _ => return,
        }
        self.update(i, t);
    }
    fn finish(mut self, t: u32) -> Result<Vec<Track>> {
        if let Some(last) = self.last_sample {
            self.sample.stop(t.min(last + 441));
        }
        let mut tracks = Vec::new();
        for mut v in self
            .voices
            .into_iter()
            .chain(self.noise)
            .chain([self.sample])
        {
            v.stop(t);
            if v.track.notes.is_empty() {
                continue;
            }
            v.track.channel = if v.drum { 9 } else { 0 };
            tracks.push(v.track);
        }
        Ok(tracks)
    }
}
/// VGM 1.60 DAC Stream Control (commands 0x90–0x95).  A stream replays bytes
/// of the YM2612 PCM bank (data block type 0) into a chip register at its
/// own frequency; each emitted byte goes through the same register path as
/// an explicit `0x52 0x2A` write, so the DAC dynamics stay identical.
#[derive(Clone, Default)]
struct DacStream {
    configured: bool,
    port: u8,
    register: u8,
    step_size: usize,
    step_base: usize,
    freq: u32,
    /// Bank offset of the next command, step base excluded.
    pos: usize,
    /// First position of the played range (its last element in reverse).
    start: usize,
    length: u32,
    remaining: u32,
    looped: bool,
    reverse: bool,
    active: bool,
    next_t: f64,
}
impl DacStream {
    /// `start` is the lowest bank offset of the range in both directions
    /// (VGM 1.71: reverse mode plays the same range backwards).
    fn begin(&mut self, t: u32, start: usize, commands: u32, looped: bool, reverse: bool) {
        let span = (commands.saturating_sub(1) as usize).saturating_mul(self.step_size);
        let first = if reverse {
            start.saturating_add(span)
        } else {
            start
        };
        self.start = first;
        self.pos = first;
        self.length = commands;
        self.remaining = commands;
        self.looped = looped;
        self.reverse = reverse;
        self.active = commands > 0;
        self.next_t = f64::from(t);
    }
}
const MAX_STREAM_WRITES: u64 = 40_000_000;
/// Emits every stream byte whose time falls in `[from, until)`, all streams
/// merged in time order (several streams may feed the same DAC register).
fn advance_streams(
    streams: &mut [DacStream],
    syn: &mut Synth,
    pcm: &[u8],
    until: u32,
    budget: &mut u64,
    cancel: &Cancellation,
) -> Result<()> {
    let live: Vec<usize> = (0..streams.len())
        .filter(|&i| streams[i].active && streams[i].freq > 0)
        .collect();
    loop {
        let Some(i) = live
            .iter()
            .copied()
            .filter(|&i| streams[i].active && streams[i].next_t < f64::from(until))
            .min_by(|&a, &b| streams[a].next_t.total_cmp(&streams[b].next_t))
        else {
            return Ok(());
        };
        let s = &mut streams[i];
        let at = s.pos.checked_add(s.step_base).filter(|p| *p < pcm.len());
        let Some(at) = at else {
            s.active = false;
            continue;
        };
        syn.ym_write(usize::from(s.port), s.register, pcm[at], s.next_t as u32);
        *budget += 1;
        if (*budget).is_multiple_of(65536) {
            cancel.check()?;
        }
        if *budget > MAX_STREAM_WRITES {
            return Err("Budget de flux DAC VGM dépassé".into());
        }
        s.next_t += 44100. / f64::from(s.freq);
        s.remaining -= 1;
        let moved = if s.reverse {
            s.pos.checked_sub(s.step_size)
        } else {
            s.pos.checked_add(s.step_size)
        };
        match moved {
            Some(p) if s.remaining > 0 => s.pos = p,
            _ if s.looped && s.length > 0 => {
                s.pos = s.start;
                s.remaining = s.length;
            }
            _ => s.active = false,
        }
    }
}
fn u32at(b: &[u8], i: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        b.get(i..i + 4)
            .ok_or("Entête VGM tronqué")?
            .try_into()
            .unwrap(),
    ))
}
/// Every chip, command, data-block type or stream mode outside the decoded
/// subset is refused with an explicit message; nothing is skipped silently.
pub fn convert(b: &[u8], title: &str, cancel: &Cancellation) -> Result<Vec<u8>> {
    convert_mix(b, title, cancel, true)
}
/// `calibrated_mix: false` keeps the uncalibrated chip scales of the pinned
/// MIDI-Ochre reference, so the differential test checks event semantics
/// (timing, pitch, note boundaries) independently of the measured mix.
pub(crate) fn convert_mix(
    b: &[u8],
    title: &str,
    cancel: &Cancellation,
    calibrated_mix: bool,
) -> Result<Vec<u8>> {
    if !b.starts_with(b"Vgm ") || b.len() < 64 {
        return Err("Entête VGM invalide".into());
    }
    let version = u32at(b, 8)?;
    let end = (u32at(b, 4)? as usize).checked_add(4).ok_or("Taille VGM")?;
    if end > b.len() || end < 64 {
        return Err("Taille VGM invalide".into());
    }
    let data = if version >= 0x150 {
        let v = u32at(b, 0x34)?;
        if v == 0 { 64 } else { v as usize + 0x34 }
    } else {
        64
    };
    if !(64..end).contains(&data) {
        return Err("Offset VGM invalide".into());
    }
    let lp = u32at(b, 0x1c)?;
    let loop_pos = if lp == 0 {
        None
    } else {
        let p = lp as usize + 0x1c;
        if !(data..end).contains(&p) {
            return Err("Boucle VGM invalide".into());
        }
        Some(p)
    };
    let raw_sn = u32at(b, 0xc)?;
    let raw_op = u32at(b, 0x10)?;
    let raw_fm = u32at(b, if version >= 0x110 { 0x2c } else { 0x10 })?;
    if [raw_sn, raw_op, raw_fm].iter().any(|c| c & 0xc0000000 != 0) {
        return Err(
            "VGM : double puce ou variante SN76489/YM2413/YM2612 non prise en charge".into(),
        );
    }
    let clock = |v: u32, default: u32| f64::from(if v == 0 { default } else { v });
    let mut syn = Synth::new(
        clock(raw_sn, 3579545),
        clock(raw_fm, 7670454),
        clock(raw_op, 3579545),
    );
    if calibrated_mix && version >= 0x110 && raw_fm != 0 && raw_sn != 0 {
        syn.psg_gain = 10f64.powf(PSG_VS_YM2612_DB / 40.);
    }
    let extended_clock = |at: usize, default: u32| -> Result<u32> {
        if data >= at + 4 {
            let value = u32at(b, at)?;
            if value & 0xc0000000 != 0 {
                return Err("Double puce VGM non prise en charge".into());
            }
            Ok(if value == 0 { default } else { value })
        } else {
            Ok(default)
        }
    };
    let mut nes = crate::console_apu::Apu::nes(f64::from(extended_clock(0x84, 1789772)?), false);
    let mut gb = crate::console_apu::Apu::gb();
    let mut pce = Pce::new(f64::from(extended_clock(0xa4, 3579545)?));
    let (mut pos, mut t, mut loop_start, mut commands) = (data, 0u32, None, 0usize);
    let read = |p: &mut usize, n: usize| -> Result<&[u8]> {
        let e = p.checked_add(n).ok_or("Commande VGM")?;
        if e > end {
            return Err("Commande VGM tronquée".into());
        }
        let r = &b[*p..e];
        *p = e;
        Ok(r)
    };
    let mut ended = false;
    let mut pcm = Vec::<u8>::new();
    let mut pcm_at = 0usize;
    let mut blocks = Vec::<(usize, usize)>::new();
    let mut streams = vec![DacStream::default(); 256];
    let mut stream_budget = 0u64;
    // console_apu::Apu silently drops writes past its own budget; the VGM
    // path never polls it, so the same limit is enforced (and reported) here.
    let mut apu_writes = 0usize;
    while pos < end {
        commands += 1;
        if commands % 1024 == 0 {
            cancel.check()?;
            syn.check_budget()?;
        }
        if commands > 2_000_000 {
            return Err("Budget de commandes VGM dépassé".into());
        }
        if loop_pos == Some(pos) {
            loop_start = Some(t);
        }
        let cmd = read(&mut pos, 1)?[0];
        let wait = match cmd {
            0x66 => {
                ended = true;
                break;
            }
            0x50 => {
                syn.sn_write(read(&mut pos, 1)?[0], t);
                0
            }
            0x4f => {
                syn.sn_stereo(read(&mut pos, 1)?[0], t);
                0
            }
            0x51..=0x53 => {
                let v = read(&mut pos, 2)?;
                if cmd == 0x51 {
                    syn.op_write(v[0], v[1], t);
                } else {
                    syn.ym_write(usize::from(cmd - 0x52), v[0], v[1], t);
                }
                0
            }
            0xb3 | 0xb4 | 0xb9 => {
                let v = read(&mut pos, 2)?;
                if v[0] & 128 != 0 {
                    return Err(format!(
                        "VGM : seconde puce (commande 0x{cmd:02x}) non prise en charge"
                    ));
                }
                if cmd != 0xb9 {
                    apu_writes += 1;
                    if apu_writes > 1_000_000 {
                        return Err("Budget d'écritures APU VGM dépassé".into());
                    }
                }
                match cmd {
                    0xb3 => gb.write(v[0], v[1], t),
                    0xb4 => nes.write(v[0], v[1], t),
                    _ => pce.write(v[0], v[1], t),
                }
                0
            }
            0x61 => u32::from(u16::from_le_bytes(read(&mut pos, 2)?.try_into().unwrap())),
            0x62 => 735,
            0x63 => 882,
            0x70..=0x7f => u32::from(cmd & 15) + 1,
            0x80..=0x8f => {
                let sample = *pcm.get(pcm_at).ok_or("Échantillon DAC VGM hors banque")?;
                pcm_at += 1;
                if syn.dac_enabled {
                    syn.dac_hit(t, sample);
                }
                u32::from(cmd & 15)
            }
            0x67 => {
                let h = read(&mut pos, 6)?;
                if h[0] != 0x66 {
                    return Err("Bloc VGM invalide".into());
                }
                if h[1] != 0 {
                    return Err(format!(
                        "VGM : bloc de données de type 0x{:02x} non pris en charge",
                        h[1]
                    ));
                }
                let raw = u32::from_le_bytes(h[2..6].try_into().unwrap());
                if raw & 0x8000_0000 != 0 {
                    return Err(
                        "VGM : bloc de données pour une seconde puce non pris en charge".into(),
                    );
                }
                let n = raw as usize;
                if pcm.len().saturating_add(n) > crate::MAX_INPUT {
                    return Err("Banque PCM VGM trop grande".into());
                }
                blocks.push((pcm.len(), n));
                pcm.extend_from_slice(read(&mut pos, n)?);
                0
            }
            0x90 => {
                let v = read(&mut pos, 4)?;
                // Only the first YM2612 is decoded; its DAC is register 0x2A.
                if v[0] == 0xff {
                    return Err("VGM : identifiant de flux DAC 0xFF réservé".into());
                }
                if v[1] != 0x02 || v[2] > 1 {
                    return Err(format!(
                        "VGM : flux DAC vers la puce 0x{:02x} port {} non pris en charge",
                        v[1], v[2]
                    ));
                }
                let s = &mut streams[usize::from(v[0])];
                s.configured = true;
                s.port = v[2];
                s.register = v[3];
                0
            }
            0x91 => {
                let v = read(&mut pos, 4)?;
                if v[1] != 0 {
                    return Err(format!(
                        "VGM : banque de flux DAC de type 0x{:02x} non prise en charge",
                        v[1]
                    ));
                }
                if v[2] == 0 {
                    return Err("VGM : pas de flux DAC nul".into());
                }
                let s = &mut streams[usize::from(v[0])];
                s.step_size = usize::from(v[2]);
                s.step_base = usize::from(v[3]);
                0
            }
            0x92 => {
                let v = read(&mut pos, 5)?;
                let s = &mut streams[usize::from(v[0])];
                let freq = u32::from_le_bytes(v[1..5].try_into().unwrap());
                if freq > 1_000_000 {
                    return Err("Fréquence de flux DAC VGM invalide".into());
                }
                // A stream at frequency 0 is paused, not stopped; resuming
                // schedules the next write from the current time.
                if s.freq == 0 && freq > 0 {
                    s.next_t = f64::from(t);
                }
                s.freq = freq;
                0
            }
            0x93 => {
                let v = read(&mut pos, 10)?;
                let s = &mut streams[usize::from(v[0])];
                if !s.configured || s.step_size == 0 {
                    return Err("Flux DAC VGM démarré sans configuration".into());
                }
                let offset = u32::from_le_bytes(v[1..5].try_into().unwrap());
                let start = if offset == u32::MAX {
                    s.pos
                } else {
                    offset as usize
                };
                let mode = v[5];
                // VGM 1.71 defines length modes 0..3, bit 4 (reverse) and
                // bit 7 (loop) only.
                if mode & 0x6c != 0 {
                    return Err(format!(
                        "VGM : mode de flux DAC 0x{mode:02x} non pris en charge"
                    ));
                }
                let len = u32::from_le_bytes(v[6..10].try_into().unwrap());
                let commands = match mode & 3 {
                    0 => {
                        s.pos = start;
                        None
                    }
                    1 => Some(len),
                    2 => Some(
                        (u64::from(len) * u64::from(s.freq) / 1000).min(u64::from(u32::MAX)) as u32,
                    ),
                    _ => Some(
                        (pcm.len().saturating_sub(start) / s.step_size).min(u32::MAX as usize)
                            as u32,
                    ),
                };
                if let Some(commands) = commands {
                    let reverse = mode & 0x10 != 0;
                    // Offset -1 keeps the current position as the first
                    // command; in reverse mode that is the top of the range.
                    let start = if offset == u32::MAX && reverse {
                        start.saturating_sub(
                            (commands.saturating_sub(1) as usize).saturating_mul(s.step_size),
                        )
                    } else {
                        start
                    };
                    s.begin(t, start, commands, mode & 0x80 != 0, reverse);
                }
                0
            }
            0x94 => {
                let id = read(&mut pos, 1)?[0];
                for (i, s) in streams.iter_mut().enumerate() {
                    if id == 0xff || i == usize::from(id) {
                        s.active = false;
                    }
                }
                0
            }
            0x95 => {
                let v = read(&mut pos, 4)?;
                let s = &mut streams[usize::from(v[0])];
                let block = usize::from(u16::from_le_bytes([v[1], v[2]]));
                let &(start, len) = blocks.get(block).ok_or("Bloc de flux DAC VGM absent")?;
                if !s.configured || s.step_size == 0 {
                    return Err("Flux DAC VGM démarré sans configuration".into());
                }
                if v[3] & !0x11 != 0 {
                    return Err(format!(
                        "VGM : options de flux DAC 0x{:02x} non prises en charge",
                        v[3]
                    ));
                }
                let commands = (len / s.step_size).min(u32::MAX as usize) as u32;
                s.begin(t, start, commands, v[3] & 1 != 0, v[3] & 0x10 != 0);
                0
            }
            0xe0 => {
                pcm_at = u32::from_le_bytes(read(&mut pos, 4)?.try_into().unwrap()) as usize;
                if pcm_at > pcm.len() {
                    return Err("Position PCM VGM hors banque".into());
                }
                0
            }
            _ => {
                return Err(format!(
                    "VGM : commande 0x{cmd:02x} non prise en charge (offset 0x{:x})",
                    pos - 1
                ));
            }
        };
        if wait > 0 {
            advance_streams(
                &mut streams,
                &mut syn,
                &pcm,
                t.saturating_add(wait),
                &mut stream_budget,
                cancel,
            )?;
        }
        t = t
            .checked_add(wait)
            .filter(|t| *t <= MAX_TIME)
            .ok_or("Durée VGM excessive")?;
    }
    if !ended || loop_pos.is_some() && loop_start.is_none() {
        return Err("Fin ou boucle VGM invalide".into());
    }
    cancel.check()?;
    crate::events::score_to_midi(
        crate::events::normalize_console(syn.finish(t, loop_start, {
            let mut tracks = nes.finish(t)?;
            tracks.extend(gb.finish(t)?);
            tracks.extend(pce.finish(t)?);
            tracks
        })?),
        title,
    )
}

#[cfg(test)]
mod dynamics_tests {
    use super::*;
    #[test]
    fn sn_stereo_and_fm_pan_preserve_power() {
        let mut s = Synth::new(3579545., 7670454., 3579545.);
        s.sn_write(0x8e, 0);
        s.sn_write(0x0f, 0);
        s.sn_write(0x90, 0);
        assert_eq!(s.sn_velocity(0), 100);
        s.sn_stereo(0x01, 0);
        assert_eq!(s.sn_velocity(0), 84);
        s.sn_stereo(0, 0);
        assert_eq!(s.sn_velocity(0), 0);
        assert_eq!(s.fm_vel(0), 100);
        s.ym_write(0, 0xb4, 0x80, 0);
        assert_eq!(s.fm_vel(0), 84);
        s.ym_write(0, 0xb4, 0, 0);
        assert_eq!(s.fm_vel(0), 0);
    }
    #[test]
    fn dac_amplitude_not_fixed_and_silence_omitted() {
        let mut s = Synth::new(3579545., 7670454., 3579545.);
        s.dac_hit(0, 128);
        s.dac_hit(100, 128);
        s.dac_hit(2000, 160);
        s.dac_hit(2100, 96);
        s.dac_hit(4000, 255);
        s.dac_hit(4100, 0);
        s.dac.stop(4400);
        assert_eq!(s.dac.track.notes.len(), 2);
        // +5.14 dB DAC/FM ratio measured on GME: sqrt-amplitude 50 -> 67.
        assert_eq!(s.dac.track.notes[0].velocity, 67);
        assert_eq!(s.dac.track.notes[1].velocity, 127);
    }
    #[test]
    fn measured_psg_fm_ratio_and_carrier_ceiling() {
        let mut s = Synth::new(3579545., 7670454., 3579545.);
        s.psg_gain = 10f64.powf(PSG_VS_YM2612_DB / 40.);
        s.sn_write(0x8e, 0);
        s.sn_write(0x0f, 0);
        s.sn_write(0x90, 0);
        // -6.70 dB of amplitude = factor 0.680 on sqrt-amplitude velocity.
        assert_eq!(s.sn_velocity(0), 68);
        assert_eq!(s.fm_vel(0), 100);
        // Algorithm 7, four carriers at TL 0: saturates at +2.52 dB, not +6.
        s.ym_write(0, 0xb0, 7, 0);
        assert_eq!(s.fm_vel(0), 116);
    }
    #[test]
    fn dac_stream_replays_bank_bytes_at_stream_rate() {
        let mut syn = Synth::new(3579545., 7670454., 3579545.);
        syn.ym_write(0, 0x2b, 0x80, 0);
        let pcm = [255u8, 0, 255, 0];
        let mut streams = vec![DacStream {
            configured: true,
            register: 0x2a,
            step_size: 1,
            freq: 22050,
            ..DacStream::default()
        }];
        streams[0].begin(0, 0, 4, false, false);
        let mut budget = 0;
        let cancel = Cancellation::default();
        advance_streams(&mut streams, &mut syn, &pcm, 100, &mut budget, &cancel).unwrap();
        assert_eq!(budget, 4);
        assert!(!streams[0].active);
        // Looping keeps writing until the requested time.
        streams[0].begin(100, 0, 4, true, false);
        advance_streams(&mut streams, &mut syn, &pcm, 120, &mut budget, &cancel).unwrap();
        assert_eq!(budget, 14);
        assert!(streams[0].active);
    }
    fn played(s: DacStream, pcm: &[u8], until: u32) -> Vec<u8> {
        // Each emitted byte is visible as the YM2612 register value; step
        // one sample at a time to record the sequence.
        let mut syn = Synth::new(3579545., 7670454., 3579545.);
        let mut streams = [s];
        let mut out = vec![];
        let mut budget = 0;
        for t in 1..=until {
            let before = budget;
            advance_streams(
                &mut streams,
                &mut syn,
                pcm,
                t,
                &mut budget,
                &Cancellation::default(),
            )
            .unwrap();
            if budget > before {
                out.push(syn.regs[0][0x2a]);
            }
        }
        out
    }
    fn stream(step: usize, base: usize) -> DacStream {
        DacStream {
            configured: true,
            register: 0x2a,
            step_size: step,
            step_base: base,
            freq: 44100,
            ..Default::default()
        }
    }
    #[test]
    fn dac_stream_reverse_loop_step_and_base() {
        let pcm: Vec<u8> = (0..100).collect();
        // 0x93 offset 10, 5 commands, reverse: the SAME range backwards.
        let mut s = stream(1, 0);
        s.begin(0, 10, 5, false, true);
        assert_eq!(played(s, &pcm, 8), [14, 13, 12, 11, 10]);
        // Forward, interleaved stream (step 2, base 1), looping.
        let mut s = stream(2, 1);
        s.begin(0, 20, 3, true, false);
        assert_eq!(played(s, &pcm, 7), [21, 23, 25, 21, 23, 25, 21]);
        // Reverse with step 2: last command first.
        let mut s = stream(2, 0);
        s.begin(0, 40, 3, false, true);
        assert_eq!(played(s, &pcm, 5), [44, 42, 40]);
        // Range clipped at the bank end stops the stream.
        let mut s = stream(1, 0);
        s.begin(0, 98, 5, false, false);
        assert_eq!(played(s, &pcm, 6), [98, 99]);
    }
    #[test]
    fn huc6280_master_and_channel_balance_and_wave() {
        let mut p = Pce::new(3579545.);
        p.write(4, 31, 0);
        for _ in 0..16 {
            p.write(6, 0, 0);
            p.write(6, 31, 0);
        }
        p.write(2, 253, 0);
        p.write(4, 0x9f, 0);
        assert_eq!(p.velocity(0, 1.), 100);
        p.write(5, 0xee, 0);
        assert_eq!(p.velocity(0, 1.), 84);
        p.write(1, 0xee, 0);
        assert_eq!(p.velocity(0, 1.), 71);
        assert_eq!(p.finish(44100).unwrap()[0].notes[0].velocity, 71);
    }
}

// SPDX-License-Identifier: LGPL-2.1-or-later
// Adapted from Game Music Emu (Shay Green). See backend/spc-gme/ORIGIN.md.
//! SPT3 voice-state trace for MIDI transcription.
//! The trace records sample data, attacks, pitch changes, releases and levels.
use crate::{
    Cancellation, Result,
    spc_dsp::{DspObserver, VoiceSample},
    spc_smp::Spc,
};
use std::time::{Duration, Instant};

/// Level envelope frame: 10 ms of 32 kHz DSP samples.
const FRAME: u32 = 320;
const ECHO_LEN: usize = 0x7800 / 4 + 1;
const MAX_BYTES: usize = 30 * 1024 * 1024;
const MAX_EVENTS: u32 = 800_000;
const MAX_FRAMES: u32 = 1_100_000;
const MAX_SAMPLES: usize = 512;
/// Wall-clock deadline.
const DEADLINE: Duration = Duration::from_secs(42);

struct Sample {
    brr: Vec<u8>,
    lp: u16,
}

#[derive(Clone, Copy)]
struct Voice {
    id: u16,
    pending: bool,
    active: bool,
    pitch: u32,
    candidate: u32,
    changed: u32,
    velocity: u32,
    energy: f64,
    observations: u32,
    frame_energy: f64,
    frame_wet: f64,
    frame_observations: u32,
    dry_l: f32,
    dry_r: f32,
}

impl Default for Voice {
    fn default() -> Self {
        Voice {
            id: 65535,
            pending: false,
            active: false,
            pitch: 0,
            candidate: 0,
            changed: 0,
            velocity: 0,
            energy: 0.,
            observations: 0,
            frame_energy: 0.,
            frame_wet: 0.,
            frame_observations: 0,
            dry_l: 0.,
            dry_r: 0.,
        }
    }
}

/// The S-DSP echo is linear (FIR plus feedback). Sum the independent echo buffers of each voice
/// using identical EON, EFB, FIR, EVOL and EDL registers.
struct Echo {
    l: Vec<f32>,
    r: Vec<f32>,
    hl: [f32; 8],
    hr: [f32; 8],
    hp: usize,
}

impl Default for Echo {
    fn default() -> Self {
        Echo {
            l: vec![0.; ECHO_LEN],
            r: vec![0.; ECHO_LEN],
            hl: [0.; 8],
            hr: [0.; 8],
            hp: 0,
        }
    }
}

/// Reason for terminating observation early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
    Bytes,
    Events,
    Frames,
}

/// State of the DSP observation process.
pub struct Probe {
    samples: Vec<Sample>,
    voices: [Voice; 8],
    echoes: [Echo; 8],
    tick: u32,
    events: u32,
    frames: u32,
    out: Vec<u8>,
    overflow: Option<Overflow>,
}

impl Default for Probe {
    fn default() -> Self {
        Self::new()
    }
}

fn rms256(energy: f64, n: u32) -> u16 {
    (256.0 * (energy / f64::from(n)).sqrt())
        .round()
        .clamp(0., 65535.) as u16
}

impl Probe {
    pub fn new() -> Self {
        Probe {
            samples: Vec::new(),
            voices: [Voice::default(); 8],
            echoes: std::array::from_fn(|_| Echo::default()),
            tick: 0,
            events: 0,
            frames: 0,
            out: Vec::with_capacity(1 << 16),
            overflow: None,
        }
    }

    pub fn overflow(&self) -> Option<Overflow> {
        self.overflow
    }

    fn output(&mut self, b: &[u8]) {
        if self.overflow.is_some() {
            return;
        }
        if self.out.len() + b.len() > MAX_BYTES {
            self.overflow = Some(Overflow::Bytes);
            return;
        }
        self.out.extend_from_slice(b);
    }

    fn u8(&mut self, n: u8) {
        self.output(&[n]);
    }

    fn u16(&mut self, n: u32) {
        self.output(&(n as u16).to_le_bytes());
    }

    fn u32(&mut self, n: u32) {
        self.output(&n.to_le_bytes());
    }

    fn event(&mut self, kind: u8, voice: usize, time: u32, id: u16, pitch: u32, volume: u32) {
        self.events += 1;
        if self.events > MAX_EVENTS {
            self.overflow.get_or_insert(Overflow::Events);
            return;
        }
        let mut b = [0u8; 12];
        b[0] = kind;
        b[1] = voice as u8;
        b[2..6].copy_from_slice(&time.to_le_bytes());
        b[6..8].copy_from_slice(&id.to_le_bytes());
        b[8..10].copy_from_slice(&(pitch as u16).to_le_bytes());
        b[10..12].copy_from_slice(&(volume as u16).to_le_bytes());
        self.output(&b);
    }

    fn frame(&mut self, i: usize) {
        let v = self.voices[i];
        if v.frame_observations == 0 {
            return;
        }
        self.frames += 1;
        if self.frames > MAX_FRAMES {
            self.overflow.get_or_insert(Overflow::Frames);
            return;
        }
        let dry = rms256(v.frame_energy, v.frame_observations);
        let wet = rms256(v.frame_wet, v.frame_observations);
        let mut b = [5u8, i as u8, 0, 0, 0, 0];
        b[2..4].copy_from_slice(&dry.to_le_bytes());
        b[4..6].copy_from_slice(&wet.to_le_bytes());
        self.output(&b);
        let v = &mut self.voices[i];
        v.frame_energy = 0.;
        v.frame_wet = 0.;
        v.frame_observations = 0;
    }

    fn stop(&mut self, i: usize) {
        if self.voices[i].active {
            self.frame(i);
            let v = self.voices[i];
            let level = if v.observations != 0 {
                u32::from(rms256(v.energy, v.observations))
            } else {
                v.velocity
            };
            self.event(4, i, self.tick, v.id, 0, level);
            self.voices[i].active = false;
        }
    }

    /// Finish the trace by stopping each voice and writing the final record. Return the bytes or
    /// the limit that interrupted processing.
    pub fn finish(mut self) -> std::result::Result<Vec<u8>, Overflow> {
        for i in 0..8 {
            self.stop(i);
        }
        self.u8(0);
        self.u32(self.tick);
        match self.overflow {
            Some(o) => Err(o),
            None => Ok(self.out),
        }
    }
}

impl DspObserver for Probe {
    #[inline(always)]
    fn tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
    }

    fn key_on(&mut self, i: usize, ram: &[u8], start: usize, lp: usize, noise: bool) {
        self.stop(i);
        let v = &mut self.voices[i];
        v.pending = true;
        v.id = 65535;
        if noise {
            v.id = 65534;
            return;
        }
        let mut s = Sample {
            brr: Vec::new(),
            lp: 65535,
        };
        let mut a = start;
        for n in 0..4096u32 {
            if a == lp {
                s.lp = n as u16;
            }
            let h = ram[a];
            for j in 0..9 {
                s.brr.push(ram[(a + j) & 0xFFFF]);
            }
            a = (a + 9) & 0xFFFF;
            if h & 1 != 0 {
                if h & 2 == 0 {
                    s.lp = 65535;
                }
                break;
            }
            if n == 4095 {
                s.brr.clear();
                break;
            }
        }
        if s.brr.is_empty() {
            return;
        }
        if let Some(j) = self
            .samples
            .iter()
            .position(|x| x.lp == s.lp && x.brr == s.brr)
        {
            self.voices[i].id = j as u16;
            return;
        }
        if self.samples.len() >= MAX_SAMPLES {
            return;
        }
        let id = self.samples.len();
        self.voices[i].id = id as u16;
        self.u8(1);
        self.u16(id as u32);
        self.u16(u32::from(s.lp));
        self.u16((s.brr.len() / 9) as u32);
        self.output(&s.brr);
        self.samples.push(s);
    }

    fn voice(&mut self, i: usize, o: &VoiceSample) {
        let tick = self.tick;
        {
            let v = &mut self.voices[i];
            // Dry voice contribution to main and echo inputs, including release.
            v.dry_l = o.sample as f32 * o.left as f32;
            v.dry_r = o.sample as f32 * o.right as f32;
        }
        if o.releasing || o.muted || o.pitch == 0 || o.volume == 0 {
            self.stop(i);
            if o.releasing {
                self.voices[i].pending = false;
            }
            return;
        }
        if o.env == 0 {
            if self.voices[i].active {
                self.stop(i);
            }
            return;
        }
        if self.voices[i].pending {
            let v = &mut self.voices[i];
            v.pending = false;
            v.active = true;
            v.pitch = o.pitch;
            v.candidate = o.pitch;
            v.changed = tick;
            v.velocity = (o.volume * 256).min(65535);
            v.energy = 0.;
            v.observations = 0;
            v.frame_energy = 0.;
            v.frame_wet = 0.;
            v.frame_observations = 0;
            let (id, pitch, velocity) = (v.id, v.pitch, v.velocity);
            self.event(2, i, tick, id, pitch, velocity);
        }
        if !self.voices[i].active {
            return;
        }
        // Use the actual interpolated and enveloped sample before mixing. Stereo power avoids
        // attenuating strongly panned instruments twice.
        let s = f64::from(o.sample) / 32768.0;
        let e = s * s * f64::from(o.left * o.left + o.right * o.right) / 2.0;
        let v = &mut self.voices[i];
        v.energy += e;
        v.observations += 1;
        v.frame_energy += e;
        // Ignore brief intermediate register values to avoid false attacks or pitch changes.
        if o.pitch != v.candidate {
            v.candidate = o.pitch;
            v.changed = tick;
        }
        if v.candidate != v.pitch && tick.wrapping_sub(v.changed) >= 32 {
            v.pitch = v.candidate;
            let (changed, id, pitch, velocity) = (v.changed, v.id, v.pitch, v.velocity);
            self.event(3, i, changed, id, pitch, velocity);
        }
    }

    fn mix(&mut self, regs: &[u8; 128], idx: usize, mvol: [i32; 2], evol: [i32; 2]) {
        let efb = regs[0x0D] as i8 as f32;
        let eon = regs[0x4D];
        let write = regs[0x6C] & 0x20 == 0;
        let idx = idx.min(0x7800 / 4);
        for i in 0..8 {
            let e = &mut self.echoes[i];
            e.hp = (e.hp + 1) & 7;
            e.hl[e.hp] = e.l[idx];
            e.hr[e.hp] = e.r[idx];
            let mut fl = 0f32;
            let mut fr = 0f32;
            for k in 0..8 {
                let j = (e.hp + 1 + k) & 7;
                let c = regs[0x0F + k * 0x10] as i8 as f32;
                fl += e.hl[j] * c;
                fr += e.hr[j] * c;
            }
            let v = &mut self.voices[i];
            if write {
                let send = if eon >> i & 1 != 0 { 1. / 128. } else { 0f32 };
                e.l[idx] = (v.dry_l * send + fl * efb / 16384.).clamp(-32768., 32767.);
                e.r[idx] = (v.dry_r * send + fr * efb / 16384.).clamp(-32768., 32767.);
            }
            let mut flush = false;
            if v.active {
                // Same units as dry level with MVOL=128 and no echo.
                let ol = (f64::from(v.dry_l) * f64::from(mvol[0])
                    + f64::from(fl) * f64::from(evol[0]))
                    / (16384.0 * 256.0);
                let or = (f64::from(v.dry_r) * f64::from(mvol[1])
                    + f64::from(fr) * f64::from(evol[1]))
                    / (16384.0 * 256.0);
                v.frame_wet += (ol * ol + or * or) / 2.0;
                v.frame_observations += 1;
                flush = v.frame_observations == FRAME;
            }
            if flush {
                self.frame(i);
            }
            let v = &mut self.voices[i];
            v.dry_l = 0.;
            v.dry_r = 0.;
        }
    }
}

/// Execute the SPC for the requested seconds and return the bounded SPT3 voice trace.
pub fn trace(source: &[u8], seconds: u16, cancel: &Cancellation) -> Result<Vec<u8>> {
    let refused = |why: &str| format!("Exécution SPC refusée : {why}");
    cancel.check()?;
    if source.len() > 2 * 1024 * 1024 {
        return Err("SPC trop volumineux pour l'extracteur".into());
    }
    if source.len() < crate::spc_smp::SPC_MIN_FILE_SIZE || !(1..=300).contains(&seconds) {
        return Err(refused(""));
    }
    let start = Instant::now();
    let mut spc = Spc::new();
    spc.load_spc(source).map_err(refused)?;
    // Clear invalid initial echo RAM, matching GME behavior.
    spc.clear_echo();
    let mut probe = Probe::new();
    probe.output(b"SPT3");
    for _ in 0..seconds {
        cancel.check()?;
        if start.elapsed() > DEADLINE {
            return Err("Délai SPC dépassé".into());
        }
        spc.play(64000, &mut probe).map_err(refused)?;
        if probe.overflow().is_some() {
            return Err(refused(""));
        }
    }
    probe.finish().map_err(|_| refused(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_rounds_half_away_from_zero_and_clamps() {
        assert_eq!(rms256(0., 1), 0);
        // 256 * sqrt(1/4) = 128
        assert_eq!(rms256(1., 4), 128);
        assert_eq!(rms256(1e12, 1), 65535);
        // 256 * 0.5 / 256 gives a half unit: round up.
        assert_eq!(rms256((0.5f64 / 256.).powi(2), 1), 1);
    }

    #[test]
    fn invalid_inputs_are_refused_like_the_helper() {
        let c = Cancellation::default();
        assert!(trace(&[0; 16], 1, &c).is_err());
        let mut f = vec![0u8; 0x10200];
        assert_eq!(
            trace(&f, 1, &c).unwrap_err(),
            "Exécution SPC refusée : Not an SPC file"
        );
        f[..33].copy_from_slice(b"SNES-SPC700 Sound File Data v0.30");
        assert!(trace(&f, 0, &c).is_err());
        assert!(trace(&f, 301, &c).is_err());
        let t = trace(&f, 1, &c).unwrap();
        assert_eq!(&t[..4], b"SPT3");
        // End: 32,000 DSP samples per second, within one batch.
        let end = u32::from_le_bytes(t[t.len() - 4..].try_into().unwrap());
        assert!((31_990..=32_010).contains(&end), "{end}");
    }

    #[test]
    fn sample_records_and_deduplication() {
        let mut p = Probe::new();
        let mut ram = vec![0u8; crate::spc_dsp::RAM_SIZE];
        // two blocks, looping over the second
        ram[0x200] = 0x00;
        ram[0x209] = 0x03;
        p.key_on(0, &ram, 0x200, 0x209, false);
        p.key_on(1, &ram, 0x200, 0x209, false);
        p.key_on(2, &ram, 0x200, 0x200, false);
        p.key_on(3, &ram, 0x200, 0x209, true);
        assert_eq!(p.voices[0].id, 0);
        assert_eq!(p.voices[1].id, 0);
        assert_eq!(p.voices[2].id, 1);
        assert_eq!(p.voices[3].id, 65534);
        assert_eq!(&p.out[..7], &[1, 0, 0, 1, 0, 2, 0]);
        assert_eq!(p.out.len(), 2 * (7 + 18));
    }
}

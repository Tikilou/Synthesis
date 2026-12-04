// SPDX-License-Identifier: AGPL-3.0-only
//! BRR decoding and robust sample-root estimation for SPC transcription.
//! Decode each distinct instrument once; use normalized autocorrelation of
//! multiple attack/sustain windows, not the DSP pitch register alone.
use crate::{Cancellation, Result};
#[derive(Clone, Copy, Debug)]
pub enum Character {
    Pitched {
        root: f64,
        confidence: f64,
    },
    Percussion(u8),
    Ambiguous {
        root: Option<f64>,
        drum: u8,
        looped: bool,
        /// Virtual pitch (subharmonic summation) of the attack spectrum:
        /// only a hypothesis for inharmonic or missing-fundamental tones
        /// (timpani, mallets); it must be corroborated by the music.
        virtual_root: Option<f64>,
    },
    Unknown,
}
#[derive(Default)]
struct Decoder {
    p1: i32,
    p2: i32,
}
impl Decoder {
    fn block(&mut self, b: &[u8], out: &mut Vec<f64>) {
        let h = b[0];
        let scale = h >> 4;
        for j in 0..16 {
            let nib = (b[1 + j / 2] >> if j % 2 == 0 { 4 } else { 0 }) & 15;
            let q = i32::from(nib) - if nib >= 8 { 16 } else { 0 };
            let mut s = if scale <= 12 {
                (q * (1 << scale)) >> 1
            } else if q < 0 {
                -2048
            } else {
                0
            };
            let p1 = self.p1;
            let p2 = self.p2 >> 1;
            match (h >> 2) & 3 {
                1 => s += (p1 >> 1) + ((-p1) >> 5),
                2 => s += p1 - p2 + (p2 >> 4) + ((-3 * p1) >> 6),
                3 => s += p1 - p2 + ((-13 * p1) >> 7) + ((3 * p2) >> 4),
                _ => {}
            }
            let value = (s.clamp(-32768, 32767) * 2) as i16 as i32;
            self.p2 = self.p1;
            self.p1 = value;
            out.push(f64::from(value));
        }
    }
}
/// Reference decoding of whole BRR blocks (cross-checks the S-DSP decoder).
#[cfg(test)]
pub(crate) fn decode_for_tests(brr: &[u8]) -> Vec<f64> {
    let mut d = Decoder::default();
    let mut out = Vec::new();
    for b in brr.as_chunks::<9>().0 {
        d.block(b, &mut out);
    }
    out
}
fn fft(a: &mut [(f64, f64)], inverse: bool) {
    let n = a.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            a.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let theta = std::f64::consts::TAU / (len as f64) * if inverse { 1. } else { -1. };
        let (wi, wr) = theta.sin_cos();
        for base in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1., 0.);
            for k in 0..len / 2 {
                let (u, v) = (a[base + k], a[base + k + len / 2]);
                let tr = v.0 * cr - v.1 * ci;
                let ti = v.0 * ci + v.1 * cr;
                a[base + k] = (u.0 + tr, u.1 + ti);
                a[base + k + len / 2] = (u.0 - tr, u.1 - ti);
                (cr, ci) = (cr * wr - ci * wi, cr * wi + ci * wr);
            }
        }
        len *= 2;
    }
    if inverse {
        for p in a {
            p.0 /= n as f64;
            p.1 /= n as f64;
        }
    }
}
/// The MPM/NSDF criterion is insensitive to decay and avoids treating
/// the full BRR loop length as necessarily one period.
fn window_pitch(data: &[f64], relaxed: bool) -> Option<(f64, f64)> {
    if data.len() < 64 {
        return None;
    }
    let n = data.len();
    let mean = data.iter().sum::<f64>() / n as f64;
    let mut a = vec![(0., 0.); (2 * n).next_power_of_two()];
    let mut sums = Vec::with_capacity(n + 1);
    sums.push(0.);
    for (i, &x) in data.iter().enumerate() {
        let y = x - mean;
        a[i] = (y, 0.);
        sums.push(sums[i] + y * y);
    }
    let power = sums[n];
    if power / (n as f64) < 64. {
        return None;
    }
    fft(&mut a, false);
    for p in &mut a {
        *p = (p.0 * p.0 + p.1 * p.1, 0.);
    }
    fft(&mut a, true);
    let maxlag = (n / 2).min(1800);
    let nsdf: Vec<f64> = (0..=maxlag)
        .map(|k| 2. * a[k].0 / (sums[n - k] + power - sums[k]).max(1.))
        .collect();
    let peaks: Vec<usize> = (8..maxlag)
        .filter(|&k| {
            nsdf[k] >= nsdf[k - 1]
                && nsdf[k] > nsdf[k + 1]
                && nsdf[k] > if relaxed { 0.30 } else { 0.5 }
        })
        .collect();
    let best = peaks.iter().map(|&k| nsdf[k]).fold(0., f64::max);
    let k = *peaks
        .iter()
        .find(|&&k| nsdf[k] >= (if relaxed { 0.42f64 } else { 0.65f64 }).max(best * 0.90))?;
    let den = nsdf[k - 1] - 2. * nsdf[k] + nsdf[k + 1];
    let offset = if den.abs() > 1e-9 {
        (0.5 * (nsdf[k - 1] - nsdf[k + 1]) / den).clamp(-0.5, 0.5)
    } else {
        0.
    };
    let period = k as f64 + offset;
    // A tiny looping noise buffer also correlates with itself at its full
    // length. Demand a concentrated harmonic spectrum before calling it tonal.
    let mut tonal = 0.;
    for h in 1..=8 {
        let angle = std::f64::consts::TAU * h as f64 / period;
        if angle >= std::f64::consts::PI {
            break;
        }
        let (si, co) = angle.sin_cos();
        let (mut c, mut s) = (1., 0.);
        let (mut re, mut im) = (0., 0.);
        for &x in data {
            let y = x - mean;
            re += y * c;
            im += y * s;
            (c, s) = (c * co - s * si, c * si + s * co);
        }
        tonal += 2. * (re * re + im * im) / (n as f64 * power);
    }
    if tonal < if relaxed { 0.20 } else { 0.40 } {
        return None;
    }
    let confidence = (nsdf[k] * 0.75 + tonal.min(1.) * 0.25).clamp(0., 1.);
    Some((69. + 12. * (32000. / period / 440.).log2(), confidence))
}
/// Subharmonic summation (Hermes 1988) on the attack spectrum: the f0 whose
/// harmonic comb (decaying weights) collects the most compressed spectral
/// amplitude. Handles a missing fundamental and the near-harmonic partials of
/// pitched drums, where autocorrelation finds no single period. Returns a
/// MIDI number at the native rate (DSP pitch 0x1000), 40 Hz..2 kHz.
fn virtual_pitch(data: &[f64]) -> Option<f64> {
    const N: usize = 1 << 15;
    let n = data.len().min(4096);
    if n < 512 {
        return None;
    }
    let mean = data[..n].iter().sum::<f64>() / n as f64;
    let mut a = vec![(0., 0.); N];
    for (i, &x) in data[..n].iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / (n - 1) as f64).cos();
        a[i] = ((x - mean) * w, 0.);
    }
    fft(&mut a, false);
    let bin = 32000. / N as f64;
    let amp: Vec<f64> = a[..N / 2].iter().map(|p| p.0.hypot(p.1).sqrt()).collect();
    if amp.iter().all(|&x| x == 0.) {
        return None;
    }
    let mut best = (0., None);
    let mut m = 69. + 12. * (40f64 / 440.).log2();
    while 440. * 2f64.powf((m - 69.) / 12.) <= 2000. {
        let f0 = 440. * 2f64.powf((m - 69.) / 12.);
        let mut score = 0.;
        let mut weight = 1.;
        for k in 1..=10 {
            let f = f0 * f64::from(k);
            if f > 6000. {
                break;
            }
            let lo = ((f * 0.985) / bin).floor() as usize;
            let hi = (((f * 1.015) / bin).ceil() as usize).min(N / 2 - 1);
            score += weight * amp[lo..=hi].iter().copied().fold(0., f64::max);
            weight *= 0.84;
        }
        if score > best.0 {
            best = (score, Some(m));
        }
        m += 0.125;
    }
    // Refine: amplitude-weighted mean of (peak frequency / harmonic rank)
    // over the comb's actual spectral peaks (parabolic interpolation).
    let f0 = 440. * 2f64.powf((best.1? - 69.) / 12.);
    let (mut num, mut den) = (0., 0.);
    for k in 1..=10 {
        let f = f0 * f64::from(k);
        if f > 6000. {
            break;
        }
        let lo = ((f * 0.985) / bin).floor() as usize;
        let hi = (((f * 1.015) / bin).ceil() as usize).min(N / 2 - 2);
        let i = (lo.max(1)..=hi).max_by(|&x, &y| amp[x].total_cmp(&amp[y]))?;
        let (l, c, r) = (amp[i - 1], amp[i], amp[i + 1]);
        let d = l - 2. * c + r;
        let offset = if d.abs() > 1e-12 {
            (0.5 * (l - r) / d).clamp(-0.5, 0.5)
        } else {
            0.
        };
        let w = c * c * 0.84f64.powi(k - 1);
        num += w * (i as f64 + offset) * bin / f64::from(k);
        den += w;
    }
    (den > 0.).then(|| 69. + 12. * (num / den / 440.).log2())
}
/// Recover a slowly drifting periodic instrument whose long-window harmonic
/// concentration is too low. Require independent short-window agreement and
/// retain the strict noise discrimination of window_pitch.
fn short_sustain_pitch(data: &[f64], cancel: &Cancellation) -> Result<Option<(f64, f64)>> {
    let n = data.len();
    if n < 2048 {
        return Ok(None);
    }
    for size in [1024, 512] {
        let mut short = Vec::new();
        for index in 0..5 {
            cancel.check()?;
            let start = (n - size) * index / 4;
            if let Some((root, confidence)) = window_pitch(&data[start..start + size], false)
                && confidence >= 0.85
            {
                short.push((root, confidence));
            }
        }
        if short.len() >= 4 {
            short.sort_by(|a, b| a.0.total_cmp(&b.0));
            if short.last().unwrap().0 - short[0].0 <= 0.50 {
                let weight: f64 = short.iter().map(|p| p.1).sum();
                return Ok(Some((
                    short.iter().map(|p| p.0 * p.1).sum::<f64>() / weight,
                    weight / short.len() as f64,
                )));
            }
        }
    }
    Ok(None)
}
pub fn analyze(brr: &[u8], loop_block: Option<usize>, cancel: &Cancellation) -> Result<Character> {
    if brr.is_empty() || !brr.len().is_multiple_of(9) || brr.len() > 4096 * 9 {
        return Ok(Character::Unknown);
    }
    let mut decoder = Decoder::default();
    let mut samples = Vec::with_capacity(brr.len() / 9 * 16);
    for b in brr.as_chunks::<9>().0 {
        decoder.block(b, &mut samples);
    }
    let loop_at = loop_block.and_then(|n| (n < brr.len() / 9).then_some(n));
    let mut sustain = Vec::new();
    let data = if let Some(start) = loop_at {
        let tail = &brr[start * 9..];
        let length = tail.len() / 9 * 16;
        if length < 4096 {
            // Continue through the actual IIR decoder, rather than repeating
            // a buffer whose first samples might still be a filter transient.
            for _ in 0..(4096 / length + 3) {
                for b in tail.as_chunks::<9>().0 {
                    decoder.block(b, &mut sustain);
                }
            }
            &sustain[sustain.len() - 4096..]
        } else {
            &samples[start * 16..]
        }
    } else {
        &samples[..]
    };
    let n = data.len();
    let size = n.min(4096);
    let mut candidates = Vec::new();
    if size >= 64 {
        let offsets = [
            0,
            (n - size) / 4,
            (n - size) / 2,
            (n - size) * 3 / 4,
            n - size,
        ];
        let mut last = None;
        for start in offsets {
            if last == Some(start) {
                continue;
            }
            last = Some(start);
            cancel.check()?;
            if let Some(p) = window_pitch(&data[start..start + size], false) {
                candidates.push(p);
            }
        }
    }
    // Choose a coherent group, not a random transient or isolated high
    // harmonic. Require agreement when multiple windows are available.
    let mut best = (0usize, 0., 0.);
    for &(root, _) in &candidates {
        let mut count = 0;
        let mut weight = 0.;
        let mut total = 0.;
        for &(r, c) in &candidates {
            if (r - root).abs() < 0.65 {
                count += 1;
                weight += c;
                total += r * c;
            }
        }
        if count > best.0 || (count == best.0 && weight > best.1) {
            best = (count, weight, total);
        }
    }
    if best.0 > 0 && (best.0 >= 2 || n <= 4096) && best.1 / best.0 as f64 >= 0.68 {
        return Ok(Character::Pitched {
            root: best.2 / best.1,
            confidence: best.1 / best.0 as f64,
        });
    }
    // No invented C4. Aperiodic samples become approximate GM percussion,
    // based on broad spectral character rather than pretending to be tuned.
    let z = samples.len().min(4096);
    if z < 32 {
        return Ok(Character::Unknown);
    }
    let attack_data = &samples[..z];
    let power = attack_data.iter().map(|x| x * x).sum::<f64>();
    if power / (z as f64) < 64. {
        return Ok(Character::Unknown);
    }
    let high = attack_data
        .windows(2)
        .map(|w| (w[1] - w[0]).powi(2))
        .sum::<f64>()
        / power;
    let drum = if high < 0.08 {
        36
    } else if high > 1.2 {
        42
    } else {
        38
    };
    // Keep a weaker root hypothesis for later validation against how the
    // driver actually transposes this sample. It is not yet a drum or note.
    let mut tentative = None;
    if size >= 64 {
        for start in [0, (n - size) / 2, n - size] {
            cancel.check()?;
            if let Some(p) = window_pitch(&data[start..start + size], true)
                && tentative.is_none_or(|(_, c)| p.1 > c)
            {
                tentative = Some(p);
            }
        }
    }
    if tentative.is_none()
        && loop_at.is_some()
        && let Some((root, confidence)) = short_sustain_pitch(data, cancel)?
    {
        return Ok(Character::Pitched { root, confidence });
    }
    let virtual_root = if tentative.is_none() {
        cancel.check()?;
        virtual_pitch(attack_data)
    } else {
        None
    };
    Ok(Character::Ambiguous {
        root: tentative.map(|p| p.0),
        drum,
        looped: loop_at.is_some(),
        virtual_root,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sine(period: usize, blocks: usize, looped: bool) -> Vec<u8> {
        let mut b = Vec::new();
        for block in 0..blocks {
            b.push(
                0x90 | if block + 1 == blocks {
                    if looped { 3 } else { 1 }
                } else {
                    0
                },
            );
            for j in 0..8 {
                let q = |k: usize| {
                    ((7. * (std::f64::consts::TAU * k as f64 / period as f64).sin()).round() as i8
                        as u8)
                        & 15
                };
                b.push(q(block * 16 + j * 2) << 4 | q(block * 16 + j * 2 + 1));
            }
        }
        b
    }
    #[test]
    fn pitched_loop_and_nonloop_are_calibrated() {
        let c = Cancellation::default();
        for (period, blocks, lp) in [
            (64, 4, Some(0)),
            (122, 61, Some(0)),
            (77, 256, None),
            (512, 256, None),
        ] {
            let v = analyze(&sine(period, blocks, lp.is_some()), lp, &c).unwrap();
            let Character::Pitched { root, confidence } = v else {
                panic!("{period}: {v:?}")
            };
            let expected = 69. + 12. * (32000. / period as f64 / 440.).log2();
            assert!(
                (root - expected).abs() < 0.18,
                "{period}: {root} expected {expected}, {confidence}"
            );
        }
    }
    #[test]
    fn short_sustain_recovers_drifting_pitch_but_not_noise() {
        let cancel = Cancellation::default();
        let hz = 1050.;
        let mut phase = 0.;
        let tone: Vec<f64> = (0..4096)
            .map(|i| {
                phase += std::f64::consts::TAU
                    * hz
                    * (1. + 0.012 * (std::f64::consts::TAU * i as f64 / 4096.).sin())
                    / 32000.;
                10000. * phase.sin()
            })
            .collect();
        let (root, confidence) = short_sustain_pitch(&tone, &cancel).unwrap().unwrap();
        let expected = 69. + 12. * (hz / 440_f64).log2();
        assert!((root - expected).abs() < 0.25, "{root} vs {expected}");
        assert!(confidence >= 0.85);
        let mut seed = 0x7fa30122u32;
        let noise: Vec<f64> = (0..4096)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                f64::from((seed >> 16) as i32 - 32768)
            })
            .collect();
        assert!(short_sustain_pitch(&noise, &cancel).unwrap().is_none());
        assert!(
            short_sustain_pitch(&tone[..1024], &cancel)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn noise_does_not_receive_a_fake_note() {
        let mut b = vec![];
        let mut seed = 0x7fa30122u32;
        for i in 0..256 {
            b.push(if i == 255 { 0x91 } else { 0x90 });
            for _ in 0..8 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                b.push((seed >> 24) as u8);
            }
        }
        assert!(matches!(
            analyze(&b, None, &Cancellation::default()).unwrap(),
            Character::Ambiguous { root: None, .. }
        ));
    }

    /// BRR-encode (filter 0, shift 11) a signal already in [-1, 1].
    fn encode(x: &[f64]) -> Vec<u8> {
        let mut b = vec![];
        for (n, block) in x.chunks(16).enumerate() {
            let last = (n + 1) * 16 >= x.len();
            b.push(0xb0 | if last { 1 } else { 0 });
            for j in 0..8 {
                let q = |k: usize| {
                    ((block.get(k).copied().unwrap_or(0.) * 7.).round() as i8 as u8) & 15
                };
                b.push(q(2 * j) << 4 | q(2 * j + 1));
            }
        }
        b
    }
    #[test]
    fn virtual_pitch_finds_missing_fundamental_and_drum_modes() {
        // Partials 2, 3, 4 of 150 Hz, no energy at 150 Hz itself.
        let tone: Vec<f64> = (0..4096)
            .map(|i| {
                let t = i as f64 / 32000.;
                [2., 3., 4.]
                    .iter()
                    .map(|k| (std::f64::consts::TAU * 150. * k * t).sin() / 3.)
                    .sum()
            })
            .collect();
        let m = virtual_pitch(&tone).unwrap();
        let expected = 69. + 12. * (150f64 / 440.).log2();
        assert!((m - expected).abs() < 0.25, "{m} vs {expected}");
        assert!(virtual_pitch(&tone[..100]).is_none());
        // Timpani-like modes 1 : 1.5 : 2.44 of a 250 Hz principal, decaying,
        let drum: Vec<f64> = (0..8192)
            .map(|i| {
                let t = i as f64 / 32000.;
                (-t * 6.).exp()
                    * [(1., 0.6), (1.5, 0.3), (2.44, 0.25), (3.4, 0.2)]
                        .iter()
                        .map(|(r, a)| a * (std::f64::consts::TAU * 250. * r * t).sin())
                        .sum::<f64>()
            })
            .collect();
        // non-looped: not a calibrated root, but a pitch hypothesis (relaxed
        // autocorrelation or virtual pitch) kept for musical corroboration.
        match analyze(&encode(&drum), None, &Cancellation::default()).unwrap() {
            Character::Ambiguous {
                root,
                virtual_root,
                looped: false,
                ..
            } => {
                let v = root.or(virtual_root).expect("pitch hypothesis");
                assert!(v > 40. && v < 70., "{v}");
            }
            other => panic!("{other:?}"),
        }
    }
}

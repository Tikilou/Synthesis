// SPDX-License-Identifier: AGPL-3.0-only
//! SPC voice-state extraction and reconstruction of MIDI notes.
//! Uses the Rust SPC700 and S-DSP core.
use crate::{
    Cancellation, Result,
    brr::{self, Character},
    events::{self, Note, Score, Track},
};
const MAX_TIME: u32 = 32000 * 300 + 64;
/// SPT3 trace of `seconds` seconds of the SPC, computed in-process.
fn trace(source: &[u8], seconds: u16, cancel: &Cancellation) -> Result<Vec<u8>> {
    crate::spc_trace::trace(source, seconds, cancel)
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}
impl<'a> Reader<'a> {
    fn read(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.i.checked_add(n).ok_or("Trace SPC invalide")?;
        let b = self.b.get(self.i..end).ok_or("Trace SPC tronquée")?;
        self.i = end;
        Ok(b)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.read(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.read(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.read(4)?.try_into().unwrap()))
    }
}
struct Attack {
    voice: usize,
    id: u16,
    on: u32,
    off: u32,
    velocity: u16,
    pitches: Vec<(u32, u16)>,
    /// RMS of the dry voice output (enveloped sample x VOL L/R), x256,
    /// one value per `FRAME` DSP samples from `on`; the last one may be
    /// partial and ends at `off`.
    levels: Vec<u16>,
    /// Same frames, as heard in the mix: dry x MVOL plus this voice's own
    /// share of the echo (EON/EFB/FIR/EVOL), in the same units.
    wet: Vec<u16>,
}
/// Level-envelope frame length in 32 kHz DSP samples (10 ms).
const FRAME: u32 = 320;
struct Trace {
    samples: Vec<Character>,
    attacks: Vec<Attack>,
    end: u32,
}
fn decode(bytes: &[u8], cancel: &Cancellation) -> Result<Trace> {
    let mut r = Reader { b: bytes, i: 0 };
    if r.read(4)? != b"SPT3" {
        return Err("Signature trace SPC invalide".into());
    }
    let mut samples = Vec::new();
    let mut active: [Option<Attack>; 8] = std::array::from_fn(|_| None);
    let mut attacks = Vec::new();
    let mut records = 0;
    let mut terminal_extra_frame_at = None;
    let end = loop {
        records += 1;
        if records % 512 == 0 {
            cancel.check()?;
        }
        if records > 1_900_513 {
            return Err("Trop d'événements SPC".into());
        }
        match r.u8()? {
            0 => break r.u32()?,
            1 => {
                let id = r.u16()? as usize;
                let lp = r.u16()?;
                let count = r.u16()? as usize;
                if id != samples.len()
                    || id >= 512
                    || count == 0
                    || count > 4096
                    || lp != 65535 && usize::from(lp) >= count
                {
                    return Err("Échantillon SPC invalide".into());
                }
                let b = r.read(count * 9)?;
                samples.push(brr::analyze(
                    b,
                    (lp != 65535).then_some(usize::from(lp)),
                    cancel,
                )?);
            }
            k @ 2..=4 => {
                let v = r.u8()? as usize;
                let t = r.u32()?;
                let id = r.u16()?;
                let pitch = r.u16()?;
                let velocity = r.u16()?;
                if v >= 8
                    || t > MAX_TIME
                    || (id < 65534 && usize::from(id) >= samples.len())
                    || pitch > 0x3fff
                {
                    return Err("Événement SPC invalide".into());
                }
                match k {
                    2 => {
                        if active[v].is_some() || pitch == 0 || velocity == 0 {
                            return Err("Déclenchement SPC invalide".into());
                        }
                        active[v] = Some(Attack {
                            voice: v,
                            id,
                            on: t,
                            off: t,
                            velocity,
                            pitches: vec![(t, pitch)],
                            levels: vec![],
                            wet: vec![],
                        });
                    }
                    3 => {
                        let a = active[v].as_mut().ok_or("Variation SPC sans note")?;
                        if a.id != id || pitch == 0 || t < a.pitches.last().unwrap().0 {
                            return Err("Variation SPC invalide".into());
                        }
                        a.pitches.push((t, pitch));
                    }
                    4 => {
                        let mut a = active[v].take().ok_or("Fin SPC sans note")?;
                        if a.id != id || t < a.pitches.last().unwrap().0 {
                            return Err("Fin SPC invalide".into());
                        }
                        a.off = t;
                        a.velocity = velocity;
                        let duration = t - a.on;
                        let expected = duration.div_ceil(FRAME) as usize;
                        if a.levels.len() != expected {
                            // Both SPT3 producers flush an inclusive last DSP sample
                            // at EOF. The historical note end is exclusive; at an
                            // exact 10 ms boundary this leaves one extra one-sample
                            // frame. Accept only this case, and check the final
                            // timestamp below before publishing any decoded notes.
                            if duration % FRAME != 0
                                || a.levels.len() != expected + 1
                                || terminal_extra_frame_at.is_some_and(|at| at != t)
                            {
                                return Err("Enveloppe SPC incohérente".into());
                            }
                            terminal_extra_frame_at = Some(t);
                            a.levels.truncate(expected);
                            a.wet.truncate(expected);
                        }
                        if t > a.on && velocity > 0 {
                            attacks.push(a);
                        }
                    }
                    _ => unreachable!(),
                }
            }
            5 => {
                let v = r.u8()? as usize;
                let level = r.u16()?;
                let wet = r.u16()?;
                let a = active
                    .get_mut(v)
                    .and_then(Option::as_mut)
                    .ok_or("Niveau SPC sans note")?;
                if a.levels.len() >= 30_100 {
                    return Err("Enveloppe SPC trop longue".into());
                }
                a.levels.push(level);
                a.wet.push(wet);
            }
            _ => return Err("Type d'événement SPC invalide".into()),
        }
    };
    if terminal_extra_frame_at.is_some_and(|at| at != end) {
        return Err("Enveloppe SPC incohérente".into());
    }
    if end > MAX_TIME
        || r.i != bytes.len()
        || active.iter().any(Option::is_some)
        || attacks.iter().any(|a| a.off > end)
    {
        return Err("Trace SPC incomplète".into());
    }
    attacks.sort_by_key(|a| (a.on, a.voice));
    Ok(Trace {
        samples,
        attacks,
        end,
    })
}
fn note_at(root: f64, pitch: u16) -> f64 {
    root + 12. * (f64::from(pitch) / 4096.).log2()
}
fn time(t: u32) -> u32 {
    ((u64::from(t) * 44100 + 16000) / 32000) as u32
}
fn new_note(t: u32, p: f64, v: u8) -> Note {
    let pitch = p.round().clamp(0., 127.) as u8;
    let bend = ((p - f64::from(pitch)) * 1e6).round() as i32;
    Note {
        on: time(t),
        off: time(t),
        pitch,
        velocity: v,
        bends: if bend.abs() >= 15000 {
            vec![(time(t), bend)]
        } else {
            vec![]
        },
    }
}
fn power(level: u16) -> f64 {
    let x = f64::from(level);
    x * x
}
/// Audible span of a DSP voice: a note is no longer heard once its dry
/// output stays more than `floor_db` below the note's loudest 10 ms frame
/// (ADSR sustain-rate/GAIN decay, BRR sample fading inside its loop, VOL
/// fade). Returns the end of the last frame still above that floor; the
/// KOFF/release time stays an upper bound. Echo is a mix effect, not a
/// note: it never extends the note.
fn audible_end(a: &Attack, floor_db: f64) -> u32 {
    let peak = a.levels.iter().map(|&l| power(l)).fold(0., f64::max);
    if peak <= 0. {
        return a.on;
    }
    let threshold = peak * 10f64.powf(-floor_db / 10.);
    a.levels
        .iter()
        .rposition(|&l| power(l) >= threshold)
        .map_or(a.on, |k| (a.on + FRAME * (k as u32 + 1)).min(a.off))
}
/// Linear RMS (x256) of the measured dry output over DSP ticks `[s, e)`.
fn span_level(a: &Attack, frames: &[u16], s: u32, e: u32) -> f64 {
    let (s, e) = (s.max(a.on), e.min(a.off));
    if e <= s {
        return 0.;
    }
    let mut sum = 0.;
    for (k, &l) in frames
        .iter()
        .enumerate()
        .skip(((s - a.on) / FRAME) as usize)
    {
        let fs = a.on + FRAME * k as u32;
        if fs >= e {
            break;
        }
        let overlap = (fs + FRAME).min(e) - fs.max(s);
        sum += power(l) * f64::from(overlap);
    }
    (sum / f64::from(e - s)).sqrt()
}
/// A SNES voice-volume register controls approximately linear amplitude.
/// MIDI velocity is a nonlinear attack control (GM banks commonly use a
/// squared or steeper amplitude response). Convert relative amplitudes
/// globally, with a robust upper reference rather than treating DSP 0..127
/// as MIDI velocity 0..127. Keep the same mapping for every voice and drum.
struct VelocityCurve {
    reference: f64,
}
/// Lowest common reference: RMS of 1/4 of a VOL step (x256 units), i.e.
/// about 50 dB below a full-level voice.
const LEVEL_FLOOR: f64 = 64.;
impl VelocityCurve {
    /// `levels` are (is percussion, measured level) of the notes actually
    /// transcribed; omitted samples never set the reference. As in
    /// `dynamics`, the common gain is anchored on the loudest *pitched*
    /// note: GM percussion is not level-comparable with the piano, and a
    /// louder drum hit must not push every melodic note down (it is clipped
    /// at the ceiling instead). Percussion-only material uses its own peak.
    /// The floor only guards near-silent material: measured levels include
    /// MVOL, so a quiet master volume must not depress the whole song.
    fn from_levels(levels: impl Iterator<Item = (bool, f64)>) -> Self {
        let (mut pitched, mut all) = (0f64, 0f64);
        for (drum, level) in levels {
            all = all.max(level);
            if !drum {
                pitched = pitched.max(level);
            }
        }
        Self {
            reference: if pitched > 0. { pitched } else { all }.max(LEVEL_FLOOR),
        }
    }
    fn map(&self, level: f64) -> u8 {
        crate::dynamics::amplitude_velocity(level, self.reference)
    }
}
/// A held DSP note stops being heard once its dry output stays this far
/// below its loudest 10 ms frame: -30 dB is masked within a game mix, and
/// a piano key held longer only smears it like a sustain pedal.
const AUDIBLE_FLOOR_DB: f64 = 30.;
/// Note-off: end of the audible part, never later than KOFF/release.
fn note_end(a: &Attack) -> u32 {
    audible_end(a, AUDIBLE_FLOOR_DB)
}
/// Note level: RMS over the note's audible span of what this voice puts in
/// the mix (dry x MVOL plus its own echo share). The echo is part of the
/// voice's loudness; ignoring it underrates echoed (often melodic) voices.
fn note_level(a: &Attack, s: u32, e: u32) -> f64 {
    span_level(a, &a.wet, s, e)
}
/// Longest typical audible length of a looped percussion hit (3 s).
const HIT_MAX: u32 = 3 * 32000;
/// Corroborate weak BRR spectral evidence with the driver's musical use.
/// Returns the rootless samples that the driver plays melodically but whose
/// pitch is only a spectral hypothesis (`virtual_root`); they are decided by
/// [`corroborate_virtual_roots`] against the rest of the music.
fn resolve_sample_roles(trace: &mut Trace) -> Vec<(usize, f64, u8, bool)> {
    let mut pitches = vec![Vec::<f64>::new(); trace.samples.len()];
    let mut lengths = vec![Vec::<u32>::new(); trace.samples.len()];
    for a in &trace.attacks {
        if let Some(p) = pitches.get_mut(usize::from(a.id)) {
            p.push(12. * (f64::from(a.pitches[0].1) / 4096.).log2());
            lengths[usize::from(a.id)].push(note_end(a) - a.on);
        }
    }
    let mut candidates = vec![];
    for (i, ((character, p), mut length)) in trace
        .samples
        .iter_mut()
        .zip(pitches)
        .zip(lengths)
        .enumerate()
    {
        let Character::Ambiguous {
            root,
            drum,
            looped,
            virtual_root,
        } = *character
        else {
            continue;
        };
        let (mut s, mut c) = (0., 0.);
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut distinct = std::collections::BTreeSet::new();
        for x in &p {
            low = low.min(*x);
            high = high.max(*x);
            distinct.insert(x.round() as i32);
            let (si, co) = (std::f64::consts::TAU * x).sin_cos();
            s += si;
            c += co;
        }
        let melodic = p.len() >= 3
            && distinct.len() >= 3
            && high - low >= 2.0
            && s.hypot(c) / p.len() as f64 >= 0.80;
        *character = match (root, virtual_root) {
            (Some(root), _) if melodic || looped => Character::Pitched {
                root,
                confidence: 0.68,
            },
            (None, Some(v)) if melodic => {
                candidates.push((i, v, drum, looped));
                Character::Unknown
            }
            _ if melodic => Character::Unknown,
            // A looped aperiodic sample (cymbal, shaker) played at one or
            // two pitches is a percussion hit; one that is typically heard
            // for seconds (wind, sea, noise wash) is ambience, not a hit.
            _ if looped && {
                length.sort_unstable();
                length.get(length.len() / 2).copied().unwrap_or(0) > HIT_MAX
            } =>
            {
                Character::Unknown
            }
            _ => Character::Percussion(drum),
        };
    }
    candidates
}
/// A common game-driver pitch table uses equally tempered semitone ratios,
/// but the recorded BRR root may be a few cents detuned. Estimate that small
/// offset using the *attacks of that specific sample* (circular mean of the
/// fractional semitone), for every sample with a root.
fn tuning_offsets(trace: &Trace) -> Vec<f64> {
    let mut tuning = vec![(0., 0., 0u32); trace.samples.len()];
    for a in &trace.attacks {
        if let Some(Character::Pitched { root, .. }) = trace.samples.get(usize::from(a.id)) {
            let p = note_at(*root, a.pitches[0].1);
            let (s, c) = (std::f64::consts::TAU * p).sin_cos();
            let v = &mut tuning[usize::from(a.id)];
            v.0 += s;
            v.1 += c;
            v.2 += 1;
        }
    }
    tuning
        .iter()
        .map(|&(s, c, n)| {
            if n >= 3 && s.hypot(c) / f64::from(n) > 0.70 {
                s.atan2(c) / std::f64::consts::TAU
            } else {
                0.
            }
        })
        .collect()
}
/// A rootless one-shot played on a semitone grid (timpani, mallet, pitched
/// tom) becomes melodic only if its virtual pitch agrees with the harmony
/// actually sounding in the other voices at its attacks, clearly better than
/// any other transposition. Otherwise a one-shot stays a percussion sound,
/// and a looped one (wind, noise wash) is omitted as before.
fn corroborate_virtual_roots(
    trace: &mut Trace,
    candidates: &[(usize, f64, u8, bool)],
    cancel: &Cancellation,
) -> Result<()> {
    if candidates.is_empty() {
        return Ok(());
    }
    // Pitch classes of the confidently pitched notes: (voice, on, end, pc).
    let offsets = tuning_offsets(trace);
    let sounding: Vec<(usize, u32, u32, i32)> = trace
        .attacks
        .iter()
        .filter_map(|a| match trace.samples.get(usize::from(a.id)) {
            Some(Character::Pitched { root, confidence }) if *confidence >= 0.68 => {
                let p = note_at(*root - offsets[usize::from(a.id)], a.pitches[0].1).round() as i32;
                Some((a.voice, a.on, note_end(a), p.rem_euclid(12)))
            }
            _ => None,
        })
        .collect();
    // Build the harmonic context once in chronological order. The former
    // implementation rescanned every sounding attack for every ambiguous
    // attack, and recomputed every sample's tuning once per candidate.
    // A sliding set with an end-time heap preserves the exact lookahead
    // (30 ms) and exclusive end boundary, even for overlapping voices.
    let mut hypotheses = vec![None; trace.samples.len()];
    for &(id, virtual_root, _, _) in candidates {
        hypotheses[id] = Some(virtual_root);
        trace.samples[id] = Character::Pitched {
            root: virtual_root,
            confidence: 0.68,
        };
    }
    let offsets = tuning_offsets(trace);
    let mut agree = vec![[0u32; 12]; trace.samples.len()];
    let mut counts = vec![0u32; trace.samples.len()];
    let mut active = [[0u32; 12]; 8];
    let mut expires = std::collections::BinaryHeap::new();
    let mut next = 0;
    for (i, a) in trace.attacks.iter().enumerate() {
        if i % 256 == 0 {
            cancel.check()?;
        }
        let id = usize::from(a.id);
        let Some(Some(root)) = hypotheses.get(id) else {
            continue;
        };
        while next < sounding.len() && sounding[next].1 <= a.on + 960 {
            let (voice, _, end, pc) = sounding[next];
            next += 1;
            if end > a.on {
                active[voice][pc as usize] += 1;
                expires.push(std::cmp::Reverse((end, voice, pc)));
            }
        }
        while let Some(&std::cmp::Reverse((end, voice, pc))) = expires.peek() {
            if end > a.on {
                break;
            }
            expires.pop();
            active[voice][pc as usize] -= 1;
        }
        let pcs: [bool; 12] = std::array::from_fn(|pc| {
            active
                .iter()
                .enumerate()
                .any(|(voice, notes)| voice != a.voice && notes[pc] > 0)
        });
        if !pcs.contains(&true) {
            continue;
        }
        counts[id] += 1;
        let m = note_at(*root - offsets[id], a.pitches[0].1).round() as i32;
        for (shift, count) in agree[id].iter_mut().enumerate() {
            *count += u32::from(pcs[(m + shift as i32).rem_euclid(12) as usize]);
        }
    }
    for &(id, virtual_root, drum, looped) in candidates {
        let n = counts[id];
        let agree = agree[id];
        let rate = |s: usize| f64::from(agree[s]) / f64::from(n.max(1));
        let others = (1..12).map(rate).sum::<f64>() / 11.;
        let corroborated = n >= 5
            && rate(0) >= 0.6
            && rate(0) >= 2. * others
            // Ties: a static chord fits its root, third and fifth equally;
            // the independent spectral estimate then decides.
            && (1..12).all(|s| agree[s] <= agree[0]);
        trace.samples[id] = if corroborated {
            Character::Pitched {
                root: virtual_root,
                confidence: 0.68,
            }
        } else if looped {
            Character::Unknown
        } else {
            Character::Percussion(drum)
        };
    }
    Ok(())
}
fn reconstruct(mut trace: Trace, cancel: &Cancellation) -> Result<Score> {
    if !trace
        .attacks
        .windows(2)
        .all(|pair| pair[0].on <= pair[1].on)
    {
        trace.attacks.sort_by_key(|a| (a.on, a.voice));
    }
    let candidates = resolve_sample_roles(&mut trace);
    corroborate_virtual_roots(&mut trace, &candidates, cancel)?;
    let offsets = tuning_offsets(&trace);
    let mut tracks: Vec<Track> = (0..8)
        .map(|i| Track {
            channel: i,
            name: format!("SPC voix {}", i + 1),
            notes: vec![],
        })
        .collect();
    let mut drums = Track {
        channel: 9,
        name: "SPC percussions (approximation GM)".into(),
        notes: vec![],
    };
    let (mut estimated, mut fallback, mut bends) = (0u32, 0u32, 0usize);
    // (track index, note, measured linear level); 8 = percussion.
    let mut measured: Vec<(usize, Note, f64)> = vec![];
    for (i, a) in trace.attacks.iter().enumerate() {
        if i % 256 == 0 {
            cancel.check()?;
        }
        let character = if a.id == 65534 {
            Character::Percussion(42)
        } else {
            trace
                .samples
                .get(usize::from(a.id))
                .copied()
                .unwrap_or(Character::Unknown)
        };
        let end = note_end(a);
        match character {
            Character::Pitched { root, confidence } => {
                if confidence < 0.68 {
                    fallback += 1;
                    continue;
                }
                estimated += 1;
                let root = root - offsets[usize::from(a.id)];
                let first = note_at(root, a.pitches[0].1);
                if !(0.0..=127.).contains(&first) {
                    fallback += 1;
                    continue;
                }
                let mut base = first;
                let mut start = a.on;
                let mut n = new_note(a.on, first, 0);
                bends += n.bends.len();
                let mut last_bend = n.bends.last().map_or(0, |b| b.1);
                for (j, &(at, pitch)) in a.pitches.iter().enumerate().skip(1) {
                    if at <= a.on || at >= end {
                        continue;
                    }
                    let p = note_at(root, pitch);
                    if !(0.0..=127.).contains(&p) {
                        continue;
                    }
                    let delta = p - base;
                    let next = a.pitches.get(j + 1).map_or(a.off, |x| x.0);
                    let plateau = next.saturating_sub(at);
                    // Legato steps are notes if a new semitone lasts, not
                    // a permanently wrong note with a hidden pitch bend.
                    // Short vibrato/glissando remains expressive modulation.
                    if (delta.abs() >= 0.80
                        && plateau >= 640
                        && (delta - delta.round()).abs() < 0.20)
                        || (p - f64::from(n.pitch)).abs() > 2.0
                    {
                        n.off = time(at).max(n.on + 1);
                        measured.push((a.voice, n, note_level(a, start, at)));
                        n = new_note(at, p, 0);
                        start = at;
                        base = p;
                        bends += n.bends.len();
                        last_bend = n.bends.last().map_or(0, |b| b.1);
                    } else {
                        let b = ((p - f64::from(n.pitch)) * 1e6).round().clamp(-2e6, 2e6) as i32;
                        if b.abs_diff(last_bend) >= 15000 {
                            bends += 1;
                            if bends > 500000 {
                                return Err("Trop de modulations SPC".into());
                            }
                            n.bends.push((time(at), b));
                            last_bend = b;
                        }
                    }
                }
                if bends > 500000 {
                    return Err("Trop de modulations SPC".into());
                }
                n.off = time(end).max(n.on + 1);
                measured.push((a.voice, n, note_level(a, start, end)));
            }
            Character::Percussion(key) => {
                fallback += 1;
                let end = end.min(a.on + 3200);
                measured.push((
                    8,
                    Note {
                        on: time(a.on),
                        off: time(end).max(time(a.on) + 1),
                        pitch: key,
                        velocity: 0,
                        bends: vec![],
                    },
                    note_level(a, a.on, end),
                ));
            }
            Character::Unknown | Character::Ambiguous { .. } => {
                fallback += 1;
            }
        }
    }
    // One common reference for every transcribed note, drums included.
    let velocity_curve = VelocityCurve::from_levels(measured.iter().map(|m| (m.0 == 8, m.2)));
    for (track, mut n, level) in measured {
        n.velocity = velocity_curve.map(level);
        // A note whose measured output is silent is not a note.
        if n.velocity == 0 {
            continue;
        }
        if track == 8 {
            drums.notes.push(n);
        } else {
            tracks[track].notes.push(n);
        }
    }
    if !drums.notes.is_empty() {
        tracks.push(drums);
    }
    tracks.retain(|t| !t.notes.is_empty());
    if tracks.is_empty() {
        return Err("Aucune note SPC fiable extraite".into());
    }
    if tracks.iter().map(|t| t.notes.len()).sum::<usize>() > 300000 {
        return Err("Trop de notes SPC".into());
    }
    Ok(Score {
        end: time(trace.end),
        loop_start: None,
        estimated,
        fallback,
        tracks,
    })
}
pub fn convert(source: &[u8], seconds: u16, title: &str, cancel: &Cancellation) -> Result<Vec<u8>> {
    let raw = trace(source, seconds, cancel)?;
    let trace = decode(&raw, cancel)?;
    if std::env::var_os("OSYN_SPC_DIAGNOSTICS").is_some() {
        eprintln!(
            "SPC: {} samples, {} attacks, {} seconds",
            trace.samples.len(),
            trace.attacks.len(),
            trace.end as f64 / 32000.
        );
        for (i, s) in trace.samples.iter().enumerate() {
            eprintln!(
                "SPC sample {i}: {s:?}, {} attacks",
                trace
                    .attacks
                    .iter()
                    .filter(|a| usize::from(a.id) == i)
                    .count()
            );
        }
    }
    events::score_to_midi(reconstruct(trace, cancel)?, title)
}
#[cfg(test)]
mod velocity_tests {
    use super::*;

    fn attack(id: u16, velocity: u8, on: u32) -> Attack {
        Attack {
            voice: 0,
            id,
            on,
            off: on + 1000,
            velocity: u16::from(velocity) * 256,
            pitches: vec![(on, 4096)],
            levels: vec![u16::from(velocity) * 256; 4],
            wet: vec![u16::from(velocity) * 256; 4],
        }
    }

    /// Reference over the attacks that `reconstruct` transcribes.
    fn curve_of(trace: &Trace) -> VelocityCurve {
        VelocityCurve::from_levels(
            trace
                .attacks
                .iter()
                .filter(|a| {
                    a.id == 65534
                        || matches!(
                            trace.samples.get(usize::from(a.id)),
                            Some(Character::Pitched { .. } | Character::Percussion(_))
                        )
                })
                .map(|a| {
                    let drum = a.id == 65534
                        || matches!(
                            trace.samples.get(usize::from(a.id)),
                            Some(Character::Percussion(_))
                        );
                    (drum, f64::from(a.velocity))
                }),
        )
    }

    #[test]
    fn pitched_notes_set_the_reference_drums_are_clipped() {
        let trace = Trace {
            samples: vec![
                Character::Pitched {
                    root: 60.,
                    confidence: 1.,
                },
                Character::Percussion(38),
                Character::Unknown,
            ],
            attacks: vec![
                attack(0, 8, 0),
                attack(0, 16, 2000),
                attack(0, 24, 4000),
                attack(1, 120, 6000),
                attack(2, 127, 8000),
            ],
            end: 10000,
        };
        let curve = curve_of(&trace);
        // Neither the louder drum nor the omitted sample sets the gain.
        assert_eq!(curve.reference, 24. * 256.);
        assert_eq!(curve.map(f64::from(24 * 256)), 112);
        assert_eq!(curve.map(f64::from(6 * 256)), 56);
        assert!(curve.map(f64::from(8 * 256)) < curve.map(f64::from(16 * 256)));
        assert!(curve.map(f64::from(16 * 256)) < curve.map(f64::from(24 * 256)));
        for v in 1..127 {
            assert!(curve.map(f64::from(v * 256)) <= curve.map(f64::from((v + 1) * 256)));
            assert!((1..=112).contains(&curve.map(f64::from(v * 256))));
        }
        let score = reconstruct(trace, &Cancellation::default()).unwrap();
        assert_eq!(score.tracks.len(), 2);
        assert_eq!(score.tracks[0].notes.len(), 3);
        for (i, n) in score.tracks[0].notes.iter().enumerate() {
            assert_eq!(n.pitch, 60);
            assert_eq!(n.on, time(i as u32 * 2000));
            assert_eq!(n.off, time(i as u32 * 2000 + 1000));
        }
        assert_eq!(score.tracks[1].channel, 9);
        // Pitched ratios kept (A ~ v^2), the drum clipped at the ceiling.
        let v: Vec<u8> = score.tracks[0].notes.iter().map(|n| n.velocity).collect();
        assert_eq!(v, [curve.map(8. * 256.), curve.map(16. * 256.), 112]);
        assert_eq!(score.tracks[1].notes[0].velocity, 112);
    }

    #[test]
    fn percussion_only_and_tiny_reference_are_bounded() {
        let trace = Trace {
            samples: vec![Character::Percussion(36)],
            attacks: vec![attack(0, 1, 0), attack(65534, 3, 2000)],
            end: 4000,
        };
        // Percussion-only: its own peak is the reference.
        let curve = curve_of(&trace);
        assert_eq!(curve.reference, 3. * 256.);
        assert!(curve.map(f64::from(256)) < curve.map(f64::from(3 * 256)));
        assert_eq!(curve.map(f64::from(3 * 256)), 112);
        // Near-silent material is bounded by the floor, not amplified to
        // full velocity.
        let quiet = VelocityCurve::from_levels([(false, 16.)].into_iter());
        assert_eq!(quiet.reference, LEVEL_FLOOR);
        assert_eq!(quiet.map(16.), 56);
    }

    #[test]
    fn rare_melodic_accent_retains_its_relative_level() {
        let mut attacks = (0..19).map(|i| attack(0, 20, i * 2000)).collect::<Vec<_>>();
        attacks.push(attack(0, 127, 40000));
        let curve = curve_of(&Trace {
            samples: vec![Character::Pitched {
                root: 60.,
                confidence: 1.,
            }],
            attacks,
            end: 42000,
        });
        assert_eq!(curve.reference, 127. * 256.);
        assert_eq!(curve.map(f64::from(127 * 256)), 112);
        assert_eq!(curve.map(f64::from(20 * 256)), 44);
    }

    /// Note held (no KOFF) while its output decays by `db` per 10 ms frame.
    fn decaying(on: u32, frames: u32, db: f64) -> Attack {
        let levels: Vec<u16> = (0..frames)
            .map(|k| (10000. * 10f64.powf(-db * f64::from(k) / 20.)).round() as u16)
            .collect();
        Attack {
            voice: 0,
            id: 0,
            on,
            off: on + FRAME * frames,
            velocity: 10000,
            pitches: vec![(on, 4096)],
            wet: levels.clone(),
            levels,
        }
    }

    #[test]
    fn audible_end_follows_decay_not_late_key_off() {
        // 0.7 dB per frame: frame 42 is -29.4 dB, frame 43 is -30.1 dB.
        let a = decaying(1000, 100, 0.7);
        assert_eq!(audible_end(&a, 30.), 1000 + FRAME * 43);
        // A genuinely sustained note is never shortened.
        let held = decaying(0, 100, 0.);
        assert_eq!(audible_end(&held, 30.), held.off);
        // A swell back above the floor keeps the whole note.
        let mut swell = decaying(0, 60, 1.);
        swell.levels[59] = 9000;
        assert_eq!(audible_end(&swell, 30.), swell.off);
        // KOFF/release stays an upper bound (partial last frame).
        let mut cut = decaying(0, 3, 0.);
        cut.off = 2 * FRAME + 100;
        assert_eq!(audible_end(&cut, 30.), cut.off);
        // A silent note has no audible span.
        let mut silent = decaying(0, 4, 0.);
        silent.levels = vec![0; 4];
        assert_eq!(audible_end(&silent, 30.), 0);
    }

    #[test]
    fn span_level_weights_partial_frames() {
        let mut a = decaying(0, 2, 0.);
        a.levels = vec![300, 600];
        a.off = FRAME + FRAME / 2;
        let expected = ((300f64.powi(2) * 320. + 600f64.powi(2) * 160.) / 480.).sqrt();
        assert!((span_level(&a, &a.levels, 0, a.off) - expected).abs() < 1e-9);
        assert!((span_level(&a, &a.levels, FRAME, a.off) - 600.).abs() < 1e-9);
        assert!((span_level(&a, &a.levels, 100, 200) - 300.).abs() < 1e-9);
        assert_eq!(span_level(&a, &a.levels, 200, 200), 0.);
        assert_eq!(span_level(&a, &a.levels, a.off, a.off + 50), 0.);
    }

    #[test]
    fn decayed_note_ends_and_legato_steps_take_their_own_level() {
        let mut a = decaying(0, 200, 0.7);
        // Two-semitone legato step at frame 10, then a step after the
        // voice has become inaudible (frame 100): the latter is no note.
        a.pitches = vec![(0, 4096), (FRAME * 10, 4598), (FRAME * 100, 5161)];
        let trace = Trace {
            samples: vec![Character::Pitched {
                root: 60.,
                confidence: 1.,
            }],
            attacks: vec![a],
            end: FRAME * 200,
        };
        let score = reconstruct(trace, &Cancellation::default()).unwrap();
        let notes = &score.tracks[0].notes;
        assert_eq!(notes.len(), 2);
        assert_eq!((notes[0].pitch, notes[1].pitch), (60, 62));
        assert_eq!(notes[0].off, time(FRAME * 10));
        assert_eq!(notes[1].off, time(FRAME * 43));
        // The second segment is measured on its own decayed frames.
        assert!(notes[1].velocity < notes[0].velocity);
        assert_eq!(notes[0].velocity, 112);
    }

    #[test]
    fn bends_follow_the_written_midi_key_including_fractional_attack() {
        let mut a = att(0, 0, 4096, 0, FRAME * 20);
        a.pitches.push((FRAME * 2, 4200));
        a.pitches.push((FRAME * 4, 4550));
        a.pitches.push((FRAME * 10, 4700));
        let expected = a.pitches.clone();
        let score = reconstruct(
            Trace {
                samples: vec![Character::Pitched {
                    root: 60.4,
                    confidence: 1.,
                }],
                attacks: vec![a],
                end: FRAME * 20,
            },
            &Cancellation::default(),
        )
        .unwrap();
        let notes = &score.tracks[0].notes;
        assert!(notes.len() >= 2, "bend beyond 2 semitones must reattack");
        for (t, reg) in expected {
            let at = time(t);
            let note = notes.iter().find(|n| n.on <= at && at < n.off).unwrap();
            let bend = note
                .bends
                .iter()
                .rev()
                .find(|b| b.0 <= at)
                .map_or(0, |b| b.1);
            let sounding = f64::from(note.pitch) + f64::from(bend) / 1e6;
            assert!((sounding - note_at(60.4, reg)).abs() < 0.016, "{sounding}");
        }
    }

    #[test]
    fn echo_share_raises_the_voice_as_heard_in_the_mix() {
        let dry = decaying(0, 20, 0.);
        let mut echoed = decaying(0, 20, 0.);
        echoed.wet = vec![20000; 20];
        assert!(
            (note_level(&echoed, 0, echoed.off) / note_level(&dry, 0, dry.off) - 2.).abs() < 1e-9
        );
        // Note length still follows the dry voice, not the echo tail.
        echoed.levels[10..].fill(0);
        assert_eq!(note_end(&echoed), FRAME * 10);
        // Same dry level, one voice with twice the amplitude in the mix:
        // one common reference, so the echoed voice is louder (A ~ v^2).
        let mut wet = decaying(0, 20, 0.);
        wet.voice = 1;
        wet.wet = vec![20000; 20];
        let score = reconstruct(
            Trace {
                samples: vec![Character::Pitched {
                    root: 60.,
                    confidence: 1.,
                }],
                attacks: vec![decaying(0, 20, 0.), wet],
                end: FRAME * 20,
            },
            &Cancellation::default(),
        )
        .unwrap();
        assert_eq!(score.tracks[1].notes[0].velocity, 112);
        assert_eq!(score.tracks[0].notes[0].velocity, 79);
    }

    fn trace_bytes(frames: &[(u16, u16)], off: u32) -> Vec<u8> {
        let mut b = b"SPT3".to_vec();
        let event = |b: &mut Vec<u8>, kind: u8, t: u32, pitch: u16| {
            b.extend([kind, 0]);
            b.extend(t.to_le_bytes());
            b.extend(65534u16.to_le_bytes());
            b.extend(pitch.to_le_bytes());
            b.extend(256u16.to_le_bytes());
        };
        event(&mut b, 2, 10, 4096);
        for &(d, w) in frames {
            b.extend([5, 0]);
            b.extend(d.to_le_bytes());
            b.extend(w.to_le_bytes());
        }
        event(&mut b, 4, off, 0);
        b.push(0);
        b.extend(2000u32.to_le_bytes());
        b
    }

    #[test]
    fn trace_level_frames_are_validated() {
        let c = Cancellation::default();
        let t = decode(&trace_bytes(&[(5, 6), (7, 8)], 10 + FRAME + 1), &c).unwrap();
        assert_eq!(t.attacks[0].levels, [5, 7]);
        assert_eq!(t.attacks[0].wet, [6, 8]);
        assert!(decode(&trace_bytes(&[(5, 6)], 10 + FRAME + 1), &c).is_err());
        assert!(decode(&trace_bytes(&[(5, 6); 3], 10 + FRAME + 1), &c).is_err());
        let mut old = trace_bytes(&[(5, 6), (7, 8)], 10 + FRAME + 1);
        old[3] = b'2';
        assert!(decode(&old, &c).is_err());
    }

    #[test]
    fn inclusive_terminal_sample_does_not_invalidate_envelope() {
        let c = Cancellation::default();
        let end = 10 + 2 * FRAME;
        let mut b = trace_bytes(&[(5, 6), (7, 8), (60000, 60000)], end);
        let pos = b.len() - 4;
        b[pos..].copy_from_slice(&end.to_le_bytes());
        let t = decode(&b, &c).unwrap();
        assert_eq!(t.end, end);
        assert_eq!(t.attacks[0].off, end);
        assert_eq!(t.attacks[0].levels, [5, 7]);
        assert_eq!(t.attacks[0].wet, [6, 8]);
        // The extra frame must be at the actual terminal timestamp.
        b[pos..].copy_from_slice(&(end + 1).to_le_bytes());
        assert!(decode(&b, &c).is_err());
        // Still reject two extra frames or a non-integral frame duration.
        for (off, count) in [(end, 4), (end - 1, 3)] {
            let mut b = trace_bytes(&vec![(5, 6); count], off);
            let pos = b.len() - 4;
            b[pos..].copy_from_slice(&off.to_le_bytes());
            assert!(decode(&b, &c).is_err());
        }
    }

    /// Minimal SPC: voice 0 keyed on, looped BRR tone, given ADSR and
    /// echo registers (DSP register image at file offset 0x10100).
    fn spc(adsr: (u8, u8), echo: bool) -> Vec<u8> {
        let mut b = vec![0; 0x10200];
        let sig = b"SNES-SPC700 Sound File Data v0.30";
        b[..sig.len()].copy_from_slice(sig);
        b[0x25..0x27].copy_from_slice(&0x200u16.to_le_bytes());
        b[0x300..0x308].copy_from_slice(&[0x8f, 0x4c, 0xf2, 0x8f, 1, 0xf3, 0x2f, 0xfe]);
        let r = 0x10100;
        b[r] = 96;
        b[r + 1] = 96;
        b[r + 3] = 0x10;
        b[r + 5] = adsr.0;
        b[r + 6] = adsr.1;
        b[r + 7] = 0x7f; // direct GAIN when ADSR is off
        b[r + 0x0c] = 127;
        b[r + 0x1c] = 127;
        b[r + 0x5d] = 0x10;
        if echo {
            // Only the echo is heard: MVOL 0, no feedback, single FIR tap.
            b[r + 0x0c] = 0;
            b[r + 0x1c] = 0;
            b[r + 0x4d] = 1; // EON voice 0
            b[r + 0x2c] = 100; // EVOL
            b[r + 0x3c] = 100;
            b[r + 0x7f] = 0x7f; // FIR C7 (current tap)
            b[r + 0x6d] = 0x80; // ESA $8000
            b[r + 0x7d] = 2; // EDL 32 ms
        } else {
            b[r + 0x6c] = 0x20; // echo writes disabled
        }
        b[0x1100..0x1102].copy_from_slice(&0x2000u16.to_le_bytes());
        b[0x1102..0x1104].copy_from_slice(&0x2000u16.to_le_bytes());
        for block in 0..61 {
            let at = 0x2100 + 9 * block;
            b[at] = 0x90 | if block == 60 { 3 } else { 0 };
            for j in 0..8 {
                let q = |k: usize| {
                    ((7. * (std::f64::consts::TAU * k as f64 / 122.).sin()).round() as i8 as u8)
                        & 15
                };
                b[at + 1 + j] = q(block * 16 + j * 2) << 4 | q(block * 16 + j * 2 + 1);
            }
        }
        b
    }

    fn run(source: &[u8], seconds: u16) -> Attack {
        let c = Cancellation::default();
        let mut t = decode(&trace(source, seconds, &c).unwrap(), &c).unwrap();
        assert_eq!(t.attacks.len(), 1);
        t.attacks.pop().unwrap()
    }

    #[test]
    fn native_adsr_decay_ends_note_before_envelope_reaches_zero() {
        // ADSR on, instant attack, sustain level 7/8, slow exponential
        // sustain rate 14: measured -30 dB after 1.90 s, while the envelope
        // only reaches zero (the former note end) 0.18 s later.
        let a = run(&spc((0x8f, 0xe0 | 14), false), 4);
        let end = audible_end(&a, 30.);
        assert!((a.on + 54400..a.on + 64000).contains(&end), "{end}");
        assert!(a.off >= end + 5000, "{} {end}", a.off);
        assert_eq!(a.levels.len(), (a.off - a.on).div_ceil(FRAME) as usize);
        // Without echo, the heard level is the dry level x MVOL 127/128.
        for (&d, &w) in a.levels.iter().zip(&a.wet) {
            assert!((f64::from(w) - f64::from(d) * 127. / 128.).abs() <= 1.5);
        }
    }

    #[test]
    fn native_echo_is_attributed_to_its_voice() {
        // Direct GAIN, held for the whole run; EDL 2 = 1024-sample delay.
        let a = run(&spc((0, 0), true), 1);
        assert!(a.levels.iter().all(|&l| l > 0));
        // Before the delay, nothing of this voice is heard in the mix.
        assert!(a.wet[..3].iter().all(|&w| w == 0), "{:?}", &a.wet[..4]);
        // Afterwards: dry/128 into the buffer, x FIR 127, x EVOL 100
        // (>>14 each), i.e. 0.775 of the dry level.
        for (k, (&d, &w)) in a.levels.iter().zip(&a.wet).enumerate().skip(4) {
            let ratio = f64::from(w) / f64::from(d);
            assert!((0.75..0.80).contains(&ratio), "frame {k}: {ratio}");
        }
    }

    fn att(voice: usize, id: u16, reg: u16, on: u32, len: u32) -> Attack {
        let frames = len.div_ceil(FRAME) as usize;
        Attack {
            voice,
            id,
            on,
            off: on + len,
            velocity: 4096,
            pitches: vec![(on, reg)],
            levels: vec![4096; frames],
            wet: vec![4096; frames],
        }
    }

    fn rootless(virtual_root: f64, looped: bool) -> Character {
        Character::Ambiguous {
            root: None,
            drum: 36,
            looped,
            virtual_root: Some(virtual_root),
        }
    }

    #[test]
    fn rootless_melodic_samples_need_harmonic_corroboration() {
        // Voices 0 and 2 hold C4 and G4 for the whole excerpt.
        let mut attacks = vec![att(0, 0, 4096, 0, 64000), att(2, 0, 6137, 0, 64000)];
        // Voice 1 plays three rootless samples, each on C, G and the G below
        // (DSP pitch 4096, 6137, 3069: 0, +7, -5 semitones).
        for id in 1..=3u16 {
            for (k, reg) in [4096u16, 6137, 3069, 4096, 6137, 3069]
                .into_iter()
                .enumerate()
            {
                attacks.push(att(
                    1,
                    id,
                    reg,
                    1000 + 9000 * k as u32 + u32::from(id) * 100,
                    2000,
                ));
            }
        }
        // A looped rootless sample played at a single pitch, as a hit and
        // as a 10 s ambience (wind).
        attacks.push(att(3, 4, 4096, 500, 3000));
        attacks.push(att(4, 5, 4096, 500, 320000));
        attacks.sort_by_key(|a| (a.on, a.voice));
        let mut trace = Trace {
            samples: vec![
                Character::Pitched {
                    root: 60.,
                    confidence: 1.,
                },
                rootless(48., false), // C: consonant with the C/G harmony
                rootless(49., false), // C#: never consonant
                rootless(49., true),  // same, but a looped sound
                rootless(70., true),
                rootless(70., true),
            ],
            attacks,
            end: 320500,
        };
        let candidates = resolve_sample_roles(&mut trace);
        assert_eq!(candidates.len(), 3);
        // Looped aperiodic sound at one pitch: sustained percussion.
        assert!(matches!(trace.samples[4], Character::Percussion(36)));
        assert!(matches!(trace.samples[5], Character::Unknown));
        corroborate_virtual_roots(&mut trace, &candidates, &Cancellation::default()).unwrap();
        assert!(matches!(trace.samples[1], Character::Pitched { root, .. } if root == 48.));
        // Not corroborated: a one-shot stays percussion, a loop is omitted.
        assert!(matches!(trace.samples[2], Character::Percussion(36)));
        assert!(matches!(trace.samples[3], Character::Unknown));
        let score = reconstruct(trace, &Cancellation::default()).unwrap();
        let voice1: Vec<u8> = score
            .tracks
            .iter()
            .find(|t| t.channel == 1)
            .unwrap()
            .notes
            .iter()
            .map(|n| n.pitch)
            .collect();
        assert_eq!(voice1, [48, 55, 43, 48, 55, 43]);
    }
}

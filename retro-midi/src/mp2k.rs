// SPDX-License-Identifier: AGPL-3.0-only
//! Conservative MP2K (Sappy) sequence extraction, not ARM emulation.
//! A selected song is accepted only when a unique valid sequence is
//! found in a recognised song table. Ambiguous driver selection is refused.
use crate::{
    Result,
    psf::Image,
    smf::{self, Event},
};
use std::collections::{BTreeMap, BTreeSet};
const LEN: [u32; 49] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 28,
    30, 32, 36, 40, 42, 44, 48, 52, 54, 56, 60, 64, 66, 68, 72, 76, 78, 80, 84, 88, 90, 92, 96,
];
const SIG1: &[u8] = &[
    0, 0xb5, 0, 4, 7, 0x4a, 8, 0x49, 0x40, 0x0b, 0x40, 0x18, 0x83, 0x88, 0x59, 0, 0xc9, 0x18, 0x89,
    0, 0x89, 0x18, 0x0a, 0x68, 1, 0x68, 0x10, 0x1c, 0, 0xf0,
];
const SIG2: &[u8] = &[
    0, 0xb5, 0, 4, 7, 0x4b, 8, 0x49, 0x40, 0x0b, 0x40, 0x18, 0x82, 0x88, 0x51, 0, 0x89, 0x18, 0x89,
    0, 0xc9, 0x18, 0x0a, 0x68, 1, 0x68, 0x10, 0x1c, 0, 0xf0,
];
fn ptr(rom: &[u8], at: usize) -> Result<usize> {
    let value = u32::from_le_bytes(
        rom.get(at..at + 4)
            .ok_or("Pointeur MP2K tronqué")?
            .try_into()
            .unwrap(),
    );
    if !(0x08000000..0x0a000000).contains(&value) {
        return Err("Pointeur MP2K hors ROM".into());
    }
    let offset = (value - 0x08000000) as usize;
    if offset >= rom.len() {
        return Err("Pointeur MP2K hors ROM".into());
    }
    Ok(offset)
}
fn tracks(rom: &[u8], header: usize) -> Result<Vec<usize>> {
    let count = *rom.get(header).ok_or("Entête de morceau MP2K")? as usize;
    if !(1..=15).contains(&count) {
        return Err("Nombre de pistes MP2K non couvert (1–15)".into());
    }
    let _bank = ptr(rom, header + 4)?;
    (0..count).map(|i| ptr(rom, header + 8 + i * 4)).collect()
}
pub(crate) fn table(rom: &[u8]) -> Result<(usize, usize)> {
    let mut results = BTreeSet::new();
    for (i, window) in rom.windows(SIG1.len()).enumerate() {
        if i % 2 == 0
            && (window == SIG1 || window == SIG2)
            && let Ok(table) = ptr(rom, i + 40)
        {
            results.insert((table, i));
        }
    }
    if results.len() != 1 {
        return Err("Moteur MP2K absent ou sélecteur de morceaux ambigu".into());
    }
    Ok(*results.first().unwrap())
}
fn choose(image: &Image, cancel: &crate::Cancellation) -> Result<usize> {
    cancel.check()?;
    let (table, selector) = table(&image.rom)?;
    let mut candidates = Vec::new();
    for i in 0..1024 {
        let at = table + i * 8;
        if at + 8 > image.rom.len() {
            break;
        }
        let Ok(p) = ptr(&image.rom, at) else {
            if image.rom[at..at + 4] == [0; 4] {
                continue;
            }
            break;
        };
        if tracks(&image.rom, p).is_err() {
            break;
        }
        if !candidates.contains(&p) {
            candidates.push(p);
        }
    }
    // A miniGSF may contain a direct replacement of a song table pointer.
    // Only accept that structurally verifiable case; a driver patch's
    // arbitrary integer is not enough to identify the selected song.
    if let (Some(base), Some((offset, patch))) = (&image.base, &image.patch)
        && patch.len() == 4
        && *offset >= table
        && (*offset - table) % 8 == 0
        && base.get(*offset..offset + 4) != Some(patch)
    {
        let p = ptr(&image.rom, *offset)?;
        if candidates.contains(&p) {
            return Ok(p);
        }
    }
    if candidates.len() == 1 {
        return Ok(candidates[0]);
    }
    // For a genuine driver patch, observe the selected index during
    // ARM/Thumb execution rather than interpreting arbitrary patch bytes.
    let index = crate::gba::select(&image.rom, selector, cancel)?;
    if index >= 1024 {
        return Err("Index MP2K hors table".into());
    }
    let selected = ptr(&image.rom, table + index * 8)?;
    if !candidates.contains(&selected) {
        return Err("Sélection MP2K hors table reconnue".into());
    }
    Ok(selected)
}
fn byte(rom: &[u8], pc: &mut usize) -> Result<u8> {
    let b = *rom.get(*pc).ok_or("Séquence MP2K tronquée")?;
    *pc += 1;
    Ok(b)
}
fn arg(rom: &[u8], pc: &mut usize) -> Option<u8> {
    let b = *rom.get(*pc)?;
    if b < 128 {
        *pc += 1;
        Some(b)
    } else {
        None
    }
}
fn decode(
    rom: &[u8],
    mut pc: usize,
    ch: u8,
    max_tick: u32,
    cancel: &crate::Cancellation,
) -> Result<(Vec<Event>, Vec<Event>)> {
    let mut ev = vec![(0, 0, smf::text(3, &format!("MP2K voix {}", ch + 1)))];
    let mut tempos = Vec::new();
    let (mut t, mut last, mut key, mut vel, mut shift) = (0u32, 0u8, 60u8, 100u8, 0i16);
    let mut stack = Vec::new();
    let mut visited = BTreeMap::new();
    let mut ties = BTreeMap::new();
    let mut finished = false;
    for step in 0..200000 {
        if step % 256 == 0 {
            cancel.check()?;
        }
        if t >= max_tick {
            finished = true;
            break;
        }
        if let Some(start) = visited.insert((pc, stack.clone()), t) {
            if t <= start {
                return Err("Boucle MP2K sans progression temporelle".into());
            }
            ev.push((start, 1, smf::text(6, "LOOP START")));
            ev.push((t, 1, smf::text(6, "LOOP END")));
            finished = true;
            break;
        }
        let b = byte(rom, &mut pc)?;
        let cmd = if b < 128 {
            pc -= 1;
            if last == 0 {
                return Err("Running status MP2K absent".into());
            }
            last
        } else {
            b
        };
        match cmd {
            0x80..=0xb0 => t = t.saturating_add(LEN[(cmd - 0x80) as usize]),
            0xb1 => {
                finished = true;
                break;
            }
            0xb2 => {
                pc = ptr(rom, pc)?;
            }
            0xb3 => {
                if stack.len() >= 8 {
                    return Err("Appels MP2K trop profonds".into());
                }
                stack.push(pc + 4);
                pc = ptr(rom, pc)?;
            }
            0xb4 => {
                pc = stack.pop().ok_or("Retour MP2K sans appel")?;
            }
            0xbb => {
                tempos.push((t, 0, smf::tempo(byte(rom, &mut pc)?)?));
            }
            0xbc..=0xc5 | 0xc8 => {
                if cmd >= 0xbd {
                    last = cmd;
                }
                let a = byte(rom, &mut pc)?;
                if cmd != 0xbc && a >= 128 {
                    return Err("Argument MP2K invalide".into());
                }
                match cmd {
                    0xbc => shift = i16::from(a as i8),
                    0xbd => ev.push((t, 1, vec![0xc0 | ch, a])),
                    0xbe | 0xbf | 0xc4 => ev.push((
                        t,
                        1,
                        vec![
                            0xb0 | ch,
                            match cmd {
                                0xbe => 7,
                                0xbf => 10,
                                _ => 1,
                            },
                            a,
                        ],
                    )),
                    0xc0 => ev.push((t, 1, vec![0xe0 | ch, 0, a])),
                    0xc1 => {
                        for (cc, v) in [(101, 0), (100, 0), (6, a), (38, 0), (101, 127), (100, 127)]
                        {
                            ev.push((t, 1, vec![0xb0 | ch, cc, v]));
                        }
                    }
                    0xc2 | 0xc3 | 0xc5 | 0xc8 => {}
                    _ => unreachable!(),
                }
            }
            0xce => {
                last = cmd;
                if let Some(k) = arg(rom, &mut pc) {
                    key = k;
                }
                let pitch = (i16::from(key) + shift).clamp(0, 127) as u8;
                if ties.remove(&pitch).is_some() {
                    ev.push((t, 0, vec![0x80 | ch, pitch, 0]));
                }
            }
            0xcf..=0xff => {
                last = cmd;
                if let Some(k) = arg(rom, &mut pc) {
                    key = k;
                    if let Some(v) = arg(rom, &mut pc) {
                        vel = v;
                    }
                }
                let pitch = (i16::from(key) + shift).clamp(0, 127) as u8;
                if let Some(start) = ties.remove(&pitch) {
                    ev.push((t.max(start + 1), 0, vec![0x80 | ch, pitch, 0]));
                }
                ev.push((t, 2, vec![0x90 | ch, pitch, vel.max(1)]));
                if cmd == 0xcf {
                    ties.insert(pitch, t);
                } else {
                    let duration =
                        LEN[(cmd - 0xd0 + 1) as usize] + u32::from(arg(rom, &mut pc).unwrap_or(0));
                    ev.push((
                        t.saturating_add(duration.max(1)),
                        0,
                        vec![0x80 | ch, pitch, 0],
                    ));
                }
            }
            _ => return Err(format!("Commande MP2K 0x{cmd:02x} non prise en charge")),
        }
        if ev.len() > 300000 {
            return Err("Trop d'événements MP2K".into());
        }
    }
    if !finished {
        return Err("Budget de commandes MP2K dépassé".into());
    }
    for (pitch, start) in ties {
        ev.push((t.max(start + 1), 0, vec![0x80 | ch, pitch, 0]));
    }
    Ok((ev, tempos))
}
pub fn convert(
    image: &Image,
    title: &str,
    seconds: u16,
    cancel: &crate::Cancellation,
) -> Result<Vec<u8>> {
    let header = choose(image, cancel)?;
    convert_header(&image.rom, header, title, seconds, cancel)
}
fn convert_header(
    rom: &[u8],
    header: usize,
    title: &str,
    seconds: u16,
    cancel: &crate::Cancellation,
) -> Result<Vec<u8>> {
    let pointers = tracks(rom, header)?;
    let mut all = vec![vec![(0, 0, smf::text(3, title)), (0, 0, smf::tempo(60)?)]];
    for (i, p) in pointers.into_iter().enumerate() {
        let ch = if i >= 9 { i + 1 } else { i } as u8;
        // Conservative upper tick bound (maximum tempo 510 BPM, 24 PPQ).
        let (events, tempos) = decode(rom, p, ch, u32::from(seconds) * 204, cancel)?;
        all[0].extend(tempos);
        all.push(events);
    }
    if !all
        .iter()
        .flatten()
        .any(|e| e.2.first().is_some_and(|s| s & 0xf0 == 0x90))
    {
        return Err("Aucune note MP2K".into());
    }
    // MP2K already supplies a musical attack velocity and independent
    // track volume (CC7). Renormalising velocity here changes their product
    // and compresses accents even though no amplitude estimation is needed.
    smf::write(all, 24)
}

#[cfg(test)]
mod dynamics_tests {
    use super::*;
    #[test]
    fn original_track_volume_and_attack_velocities_are_independent() {
        let mut rom = vec![0; 128];
        rom[0] = 1;
        rom[4..8].copy_from_slice(&0x08000060u32.to_le_bytes());
        rom[8..12].copy_from_slice(&0x08000020u32.to_le_bytes());
        let seq = [
            0xbe, 40, 0xd3, 60, 24, 0x84, 0xbe, 100, 0xd3, 72, 108, 0x84, 0xb1,
        ];
        rom[32..32 + seq.len()].copy_from_slice(&seq);
        let out = convert_header(&rom, 0, "mix", 1, &crate::Cancellation::default()).unwrap();
        for msg in [
            [0xb0, 7, 40],
            [0xb0, 7, 100],
            [0x90, 60, 24],
            [0x90, 72, 108],
        ] {
            assert!(out.windows(3).any(|w| w == msg), "{msg:?}");
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! NSFe chunk validation and conversion to the equivalent NSF program.
use crate::{Info, Result};
pub struct Nsfe<'a> {
    pub info: Info,
    head: &'a [u8],
    count: u8,
    rate: Option<&'a [u8]>,
    data: &'a [u8],
    bank: Option<&'a [u8]>,
    playlist: Vec<u8>,
    times: Vec<i32>,
    fades: Vec<i32>,
}
pub fn parse(source: &[u8]) -> Result<Nsfe<'_>> {
    if !source.starts_with(b"NSFE") {
        return Err("Signature NSFe invalide".into());
    }
    let (mut pos, mut head, mut data, mut bank, mut playlist, mut times, mut title, mut end) =
        (4, None, None, None, None, None, None, false);
    let mut fades: Option<Vec<i32>> = None;
    let mut rate = None;
    let mut labels: Option<Vec<String>> = None;
    while pos < source.len() {
        let header = source.get(pos..pos + 8).ok_or("Chunk NSFe tronqué")?;
        let len = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        let id = &header[4..];
        pos += 8;
        let body = source
            .get(pos..pos.checked_add(len).ok_or("Taille NSFe")?)
            .ok_or("Chunk NSFe tronqué")?;
        pos += len;
        match id {
            b"INFO" if head.is_none() && body.len() >= 8 => head = Some(body),
            b"RATE" if rate.is_none() && matches!(body.len(), 2 | 4 | 6) => rate = Some(body),
            b"DATA" if data.is_none() && !body.is_empty() => data = Some(body),
            b"BANK" if bank.is_none() && body.len() <= 8 => bank = Some(body),
            b"plst" if playlist.is_none() => playlist = Some(body.to_vec()),
            b"time" if times.is_none() && body.len() % 4 == 0 => {
                times = Some(
                    body.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| i32::from_le_bytes(*b))
                        .collect(),
                )
            }
            b"fade" if fades.is_none() && body.len() % 4 == 0 => {
                fades = Some(
                    body.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| i32::from_le_bytes(*b))
                        .collect(),
                )
            }
            b"auth" if title.is_none() => title = Some(crate::text(body)),
            b"tlbl" if labels.is_none() && body.len() <= 256 * 1024 => {
                labels = Some(body.split(|b| *b == 0).take(255).map(crate::text).collect());
            }
            b"NEND" if len == 0 && pos == source.len() => {
                end = true;
                break;
            }
            _ if id[0].is_ascii_lowercase() => {}
            _ => return Err("Chunk NSFe obligatoire inconnu, dupliqué ou invalide".into()),
        }
    }
    let head = head.ok_or("INFO NSFe absent")?;
    let data = data.ok_or("DATA NSFe absent")?;
    let count = head.get(8).copied().unwrap_or(1);
    let start = head.get(9).copied().unwrap_or(0);
    if let Some(e) = crate::nsf_expansion_error(head[7]) {
        return Err(e);
    }
    if !end || count == 0 || start >= count {
        return Err("NSFe incomplet (NEND absent) ou index de morceaux invalide".into());
    }
    let playlist = playlist.unwrap_or_else(|| (0..count).collect());
    if playlist.is_empty() || playlist.len() > 255 || playlist.iter().any(|v| *v >= count) {
        return Err("Playlist NSFe invalide".into());
    }
    let default = playlist.iter().position(|v| *v == start).unwrap_or(0) + 1;
    let track_titles = playlist
        .iter()
        .map(|&i| {
            labels
                .as_ref()
                .and_then(|v| v.get(i as usize))
                .cloned()
                .unwrap_or_default()
        })
        .collect();
    Ok(Nsfe {
        info: Info {
            tracks: playlist.len() as u16,
            default_track: default as u16,
            title: title.unwrap_or_default(),
            track_titles,
        },
        head,
        count,
        rate,
        data,
        bank,
        playlist,
        times: times.unwrap_or_default(),
        fades: fades.unwrap_or_default(),
    })
}
impl Nsfe<'_> {
    pub fn nsf(&self, song: u16) -> Result<(Vec<u8>, u16, Option<u16>)> {
        let index = usize::from(song.checked_sub(1).ok_or("Index NSFe")?);
        let real = *self.playlist.get(index).ok_or("Index NSFe")?;
        let mut out = vec![0; 128];
        out[..5].copy_from_slice(b"NESM\x1a");
        out[5] = 1;
        out[6] = self.count;
        out[7] = real + 1;
        out[8..14].copy_from_slice(&self.head[..6]);
        out[0x6e..0x70].copy_from_slice(&16666u16.to_le_bytes());
        out[0x78..0x7a].copy_from_slice(&20000u16.to_le_bytes());
        if let Some(rate) = self.rate {
            out[0x6e..0x70].copy_from_slice(&rate[..2]);
            if rate.len() >= 4 {
                out[0x78..0x7a].copy_from_slice(&rate[2..4]);
            }
        }
        out[0x7a] = self.head[6];
        out[0x7b] = self.head[7];
        if let Some(bank) = self.bank {
            out[0x70..0x70 + bank.len()].copy_from_slice(bank)
        }
        out.extend_from_slice(self.data);
        // Negative or absent values mean "player default" (NSFe spec);
        // the fade is played after the tagged length.
        let fade = self
            .fades
            .get(real as usize)
            .copied()
            .filter(|f| *f > 0)
            .map_or(0, |f| f as u32);
        let time = self
            .times
            .get(real as usize)
            .copied()
            .filter(|t| *t > 0)
            .map(|t| ((t as u32).saturating_add(fade).div_ceil(1000)).min(300) as u16);
        Ok((out, u16::from(real) + 1, time))
    }
}

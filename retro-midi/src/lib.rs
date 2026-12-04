// SPDX-License-Identifier: AGPL-3.0-only
//! Retro formats are input adapters only. No audio rendering, GTK, ALSA
//! or Vulkan dependencies. All consumers receive a standard MIDI file.

mod brr;
mod cancel;
mod console_apu;
mod driver_cpu;
mod spc;
mod spc_dsp;
mod spc_smp;
mod spc_trace;
pub use cancel::Cancellation;

#[cfg(test)]
mod audit_tests;
mod dynamics;
mod events;
mod gba;
mod mp2k;
mod nsfe;
mod psf;
mod smf;
#[cfg(test)]
mod tests;
mod vgm;
use std::{
    io::{self, Read},
    path::Path,
};
pub const MAX_INPUT: usize = 64 * 1024 * 1024;
pub const MAX_MIDI: usize = 32 * 1024 * 1024;
pub const EXTENSIONS: &[&str] = &["nsf", "nsfe", "spc", "gbs", "gsf", "minigsf", "vgm", "vgz"];
pub type Result<T> = std::result::Result<T, String>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Nsf,
    Nsfe,
    Spc,
    Gbs,
    Gsf,
    MiniGsf,
    Vgm,
    Vgz,
}
impl Format {
    pub fn from_path(path: &Path) -> Option<Self> {
        Some(
            match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
                "nsf" => Self::Nsf,
                "nsfe" => Self::Nsfe,
                "spc" => Self::Spc,
                "gbs" => Self::Gbs,
                "gsf" => Self::Gsf,
                "minigsf" => Self::MiniGsf,
                "vgm" => Self::Vgm,
                "vgz" => Self::Vgz,
                _ => return None,
            },
        )
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// One-based subsong; None means the file's designated initial song.
    pub song: Option<u16>,
    /// Duration cap in seconds for executable formats; tags take precedence
    /// only when no explicit duration was provided.
    pub seconds: Option<u16>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub tracks: u16,
    pub default_track: u16,
    pub title: String,
    pub track_titles: Vec<String>,
}
impl Info {
    pub fn track_title(&self, song: u16) -> String {
        self.track_titles
            .get(usize::from(song.saturating_sub(1)))
            .filter(|s| !s.is_empty())
            .map(|s| format!("{song:03} - {s}"))
            .unwrap_or_else(|| format!("Morceau {song:03}"))
    }
}
fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b.split(|v| *v == 0).next().unwrap_or_default())
        .trim()
        .to_owned()
}
fn checked_info(tracks: u8, start: u8, title: &[u8]) -> Result<Info> {
    if tracks == 0 || start == 0 || start > tracks {
        return Err("Nombre ou index de morceaux invalide".into());
    }
    Ok(Info {
        tracks: tracks.into(),
        default_track: start.into(),
        title: text(title),
        track_titles: Vec::new(),
    })
}
pub fn info(format: Format, source: &[u8]) -> Result<Info> {
    if source.len() > MAX_INPUT {
        return Err("Fichier rétro trop volumineux".into());
    }
    match format {
        Format::Nsf if source.starts_with(b"NESM\x1a") && source.len() > 128 => {
            if source[5] != 1 {
                return Err(format!(
                    "NSF version {} (NSF2 ou ultérieure) non prise en charge",
                    source[5]
                ));
            }
            checked_info(source[6], source[7], &source[14..46])
        }
        Format::Nsfe => Ok(nsfe::parse(source)?.info),
        Format::Gbs if source.starts_with(b"GBS\x01") && source.len() > 112 => {
            checked_info(source[4], source[5], &source[16..48])
        }
        Format::Spc
            if source.starts_with(b"SNES-SPC700 Sound File Data") && source.len() >= 0x10180 =>
        {
            Ok(Info {
                tracks: 1,
                default_track: 1,
                title: text(&source[0x2e..0x4e]),
                track_titles: Vec::new(),
            })
        }
        Format::Vgm if source.starts_with(b"Vgm ") && source.len() >= 64 => Ok(Info {
            tracks: 1,
            default_track: 1,
            title: String::new(),
            track_titles: Vec::new(),
        }),
        Format::Vgz if source.starts_with(&[31, 139]) => info(Format::Vgm, &inflate_gzip(source)?),
        Format::Gsf | Format::MiniGsf => {
            let p = psf::parse(source)?;
            Ok(Info {
                tracks: 1,
                default_track: 1,
                title: p.title,
                track_titles: Vec::new(),
            })
        }
        _ => Err(format!(
            "En-tête {format:?} invalide ou version non prise en charge"
        )),
    }
}
/// Explicit refusal for NSF/NSFe expansion chips other than VRC6.
pub(crate) fn nsf_expansion_error(bits: u8) -> Option<String> {
    const NAMES: [&str; 8] = [
        "VRC6",
        "VRC7",
        "FDS",
        "MMC5",
        "Namco 163",
        "Sunsoft 5B",
        "VT02+",
        "bit 7 réservé",
    ];
    let unsupported: Vec<_> = (1..8)
        .filter(|i| bits & (1 << i) != 0)
        .map(|i| NAMES[i])
        .collect();
    (!unsupported.is_empty()).then(|| {
        format!(
            "NSF : puce d'extension non couverte par cet extracteur : {}",
            unsupported.join(", ")
        )
    })
}
/// ID666 play length plus fade, in whole seconds, from either the text or
/// the binary tag layout (same disambiguation heuristic as game-music-emu).
/// None when no tag is present or the length is unusable.
fn spc_tag_seconds(s: &[u8]) -> Option<u16> {
    if s.len() < 0x100 || s[0x23] != 26 {
        return None;
    }
    let author = [s[0xb0], s[0xb1]];
    let decode = |tag: &[u8]| -> u32 {
        let mut v = 0u32;
        for (i, &c) in tag.iter().enumerate() {
            let n = c.wrapping_sub(b'0');
            if n > 9 {
                // A single leading digit is ambiguous with binary data.
                if i == 1 && (author[0] != 0 || author[1] == 0) {
                    v = 0;
                }
                break;
            }
            v = v * 10 + u32::from(n);
        }
        v
    };
    let mut seconds = decode(&s[0xa9..0xac]);
    let mut fade_ms = decode(&s[0xac..0xb1]);
    if seconds == 0 || seconds > 0x1fff {
        // Binary layout: 24-bit seconds at 0xA9, 32-bit fade (ms) at 0xAC.
        seconds = u32::from(u16::from_le_bytes([s[0xa9], s[0xaa]]));
        fade_ms = u32::from_le_bytes([s[0xac], s[0xad], s[0xae], s[0xaf]]);
    }
    if seconds == 0 || seconds >= 0x1fff {
        return None;
    }
    let fade = if fade_ms <= 60_000 {
        fade_ms.div_ceil(1000)
    } else {
        0
    };
    Some((seconds + fade).min(300) as u16)
}
fn inflate_gzip(source: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::MultiGzDecoder::new(source)
        .take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() > MAX_INPUT {
        return Err("VGZ décompressé trop volumineux".into());
    }
    Ok(out)
}
pub fn convert(path: &Path, source: &[u8], options: Options) -> Result<Vec<u8>> {
    convert_cancelled(path, source, options, &Cancellation::default())
}
pub fn convert_cancelled(
    path: &Path,
    source: &[u8],
    options: Options,
    cancel: &Cancellation,
) -> Result<Vec<u8>> {
    cancel.check()?;
    if source.len() > MAX_INPUT {
        return Err("Fichier rétro trop volumineux".into());
    }
    let format = Format::from_path(path).ok_or("Extension rétro inconnue")?;
    if format == Format::Vgz {
        let decoded = inflate_gzip(source)?;
        return convert_cancelled(&path.with_extension("vgm"), &decoded, options, cancel);
    }
    let meta = info(format, source)?;
    let song = options.song.unwrap_or(meta.default_track);
    if song == 0 || song > meta.tracks {
        return Err("Sous-morceau hors limites".into());
    }
    if options.seconds.is_some_and(|s| s == 0 || s > 300) {
        return Err("Durée autorisée : 1 à 300 secondes".into());
    }
    let mut title = if meta.title.is_empty() {
        path.file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    } else {
        meta.title.clone()
    };
    if meta.tracks > 1 {
        title = format!("{} - {}", title, meta.track_title(song));
    }
    if matches!(format, Format::Gsf | Format::MiniGsf) {
        return prepare_gsf(path, source, options)?.convert_cancelled(cancel);
    }
    let bytes = match format {
        Format::Nsfe => {
            let n = nsfe::parse(source)?;
            let (nsf, real, duration) = n.nsf(song)?;
            console_apu::nsf(
                &nsf,
                real,
                options.seconds.or(duration).unwrap_or(90),
                &title,
                cancel,
            )?
        }
        Format::Vgz => unreachable!("VGZ normalized before validation"),
        Format::Nsf => {
            if let Some(e) = nsf_expansion_error(source[0x7b]) {
                return Err(e);
            }
            console_apu::nsf(source, song, options.seconds.unwrap_or(90), &title, cancel)?
        }
        Format::Gbs => {
            console_apu::gbs(source, song, options.seconds.unwrap_or(90), &title, cancel)?
        }
        Format::Spc => {
            let tag = spc_tag_seconds(source).unwrap_or(150);
            spc::convert(source, options.seconds.unwrap_or(tag), &title, cancel)?
        }
        Format::Vgm => vgm::convert(source, &title, cancel)?,
        Format::Gsf | Format::MiniGsf => unreachable!("GSF handled by prepared conversion"),
    };
    cancel.check()?;
    if bytes.len() > MAX_MIDI || !bytes.starts_with(b"MThd") {
        return Err("Sortie MIDI invalide ou trop volumineuse".into());
    }
    Ok(bytes)
}
/// Immutable GSF snapshot: cache identity and conversion use the same ROM
/// and the same primary-library patch state. No second graph read on cache miss.
pub struct PreparedGsf {
    image: psf::Image,
    title: String,
    seconds: u16,
    key: String,
}
impl PreparedGsf {
    pub fn cache_key(&self) -> &str {
        &self.key
    }
    pub fn convert(&self) -> Result<Vec<u8>> {
        self.convert_cancelled(&Cancellation::default())
    }
    pub fn convert_cancelled(&self, cancel: &Cancellation) -> Result<Vec<u8>> {
        cancel.check()?;
        mp2k::convert(&self.image, &self.title, self.seconds, cancel)
    }
}
pub fn prepare_gsf(path: &Path, source: &[u8], options: Options) -> Result<PreparedGsf> {
    use sha2::{Digest, Sha256};
    if !matches!(Format::from_path(path), Some(Format::Gsf | Format::MiniGsf))
        || options.song.is_some_and(|n| n != 1)
        || options.seconds.is_some_and(|n| n == 0 || n > 300)
    {
        return Err("Options GSF invalides".into());
    }
    let meta = info(Format::Gsf, source)?;
    let title = if meta.title.is_empty() {
        path.file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    } else {
        meta.title
    };
    let seconds = options.seconds.unwrap_or(180);
    let image = psf::assemble(path, source)?;
    let mut hash = Sha256::new();
    hash.update(b"retro-midi-engine:");
    hash.update(CACHE_ENGINE_VERSION.to_le_bytes());
    hash.update(env!("CARGO_PKG_VERSION").as_bytes());
    for s in [
        include_bytes!("psf.rs").as_slice(),
        include_bytes!("mp2k.rs").as_slice(),
        include_bytes!("smf.rs").as_slice(),
        include_bytes!("dynamics.rs").as_slice(),
        include_bytes!("lib.rs").as_slice(),
        include_bytes!("cancel.rs").as_slice(),
    ] {
        hash.update(s);
    }
    hash.update(b"gsf-cache-rust-arm7tdmi-v2");
    for source in [
        include_bytes!("gba/mod.rs").as_slice(),
        include_bytes!("gba/arm.rs").as_slice(),
        include_bytes!("gba/thumb.rs").as_slice(),
        include_bytes!("gba/cpu.rs").as_slice(),
        include_bytes!("gba/bus.rs").as_slice(),
        include_bytes!("gba/bios.rs").as_slice(),
        include_bytes!("gba/hle_bios.rs").as_slice(),
    ] {
        hash.update(source);
    }
    hash.update(seconds.to_le_bytes());
    hash.update((title.len() as u64).to_le_bytes());
    hash.update(title.as_bytes());
    hash.update((source.len() as u64).to_le_bytes());
    hash.update(source);
    hash.update((image.rom.len() as u64).to_le_bytes());
    hash.update(&image.rom);
    if let Some(base) = &image.base {
        hash.update((base.len() as u64).to_le_bytes());
        hash.update(base);
    }
    if let Some((offset, patch)) = &image.patch {
        hash.update(offset.to_le_bytes());
        hash.update(patch);
    }
    Ok(PreparedGsf {
        image,
        title,
        seconds,
        key: format!("{:x}", hash.finalize()),
    })
}
/// Explicit transcription-engine version, part of every cache key. Bump it
/// whenever the MIDI produced for an unchanged input may differ (driver
/// tables, timing or dynamics heuristics, selector changes): consumers use
/// it to invalidate whole cache generations, not only individual keys.
/// The source fingerprints hashed below are a second safety net for
/// edits that forget the bump.
pub const CACHE_ENGINE_VERSION: u32 = 4;
/// Content-based cache key for self-contained inputs. GSF uses the
/// separate prepared snapshot above, never a key based on the root file alone.
pub fn cache_key(path: &Path, source: &[u8], options: Options) -> Option<String> {
    use sha2::{Digest, Sha256};
    let format = Format::from_path(path)?;
    if matches!(format, Format::Gsf | Format::MiniGsf) {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(b"retro-midi-cache-v1");
    hash.update(b"retro-midi-engine:");
    hash.update(CACHE_ENGINE_VERSION.to_le_bytes());
    hash.update(env!("CARGO_PKG_VERSION").as_bytes());
    hash.update(include_bytes!("lib.rs"));
    hash.update(include_bytes!("nsfe.rs"));
    hash.update(include_bytes!("driver_cpu.rs"));
    hash.update(include_bytes!("console_apu.rs"));
    hash.update(include_bytes!("cancel.rs"));
    hash.update(include_bytes!("events.rs"));
    hash.update(include_bytes!("dynamics.rs"));
    hash.update(include_bytes!("vgm.rs"));
    hash.update(include_bytes!("spc.rs"));
    hash.update(include_bytes!("brr.rs"));
    hash.update(include_bytes!("spc_dsp.rs"));
    hash.update(include_bytes!("spc_smp.rs"));
    hash.update(include_bytes!("spc_trace.rs"));
    hash.update(include_bytes!("smf.rs"));

    hash.update(format!("{format:?}:{options:?}").as_bytes());
    hash.update(source.len().to_le_bytes());
    hash.update(source);
    hash.update(path.file_stem().unwrap_or_default().as_encoded_bytes());
    Some(format!("{:x}", hash.finalize()))
}
/// Read only an ordinary file (no symlinks, FIFO or device), with a hard cap.
pub fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    use std::os::unix::fs::MetadataExt;
    let before = f.metadata()?;
    if !before.is_file() || before.len() > MAX_INPUT as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Fichier non ordinaire",
        ));
    }
    let mut data = Vec::new();
    (&f).take(MAX_INPUT as u64 + 1).read_to_end(&mut data)?;
    let after = f.metadata()?;
    let current = std::fs::symlink_metadata(path)?;
    let identity = |m: &std::fs::Metadata| {
        (
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    };
    if data.len() > MAX_INPUT
        || data.len() as u64 != before.len()
        || identity(&before) != identity(&after)
        || identity(&before) != identity(&current)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Fichier trop volumineux",
        ));
    }
    Ok(data)
}

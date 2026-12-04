// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use std::{io::Write, path::PathBuf};
pub(crate) fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
pub(crate) fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
pub(crate) fn nsf() -> Vec<u8> {
    // A minimal driver uses the subsong accumulator to choose one of
    // two timer periods. Both hold a constant-volume pulse.
    let init = [
        0x85, 0, 0xa9, 1, 0x8d, 0x15, 0x40, 0xa9, 0x3f, 0x8d, 0, 0x40, 0xa5, 0, 0xf0, 4, 0xa9,
        0x7e, 0xd0, 2, 0xa9, 0xfd, 0x8d, 2, 0x40, 0xa9, 0, 0x8d, 3, 0x40, 0x60,
    ];
    let mut b = vec![0; 128];
    b[..8].copy_from_slice(b"NESM\x1a\x01\x02\x01");
    put16(&mut b, 8, 0x8000);
    put16(&mut b, 10, 0x8000);
    put16(&mut b, 12, 0x8000 + init.len() as u16);
    put16(&mut b, 0x6e, 16666);
    b.extend(init);
    b.push(0x60);
    b
}
pub(crate) fn nsfe() -> Vec<u8> {
    let n = nsf();
    let mut b = b"NSFE".to_vec();
    fn chunk(b: &mut Vec<u8>, id: &[u8; 4], data: &[u8]) {
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(id);
        b.extend_from_slice(data);
    }
    chunk(
        &mut b,
        b"INFO",
        &[0, 0x80, 0, 0x80, n[12], n[13], 0, 0, 2, 1],
    );
    chunk(&mut b, b"DATA", &n[128..]);
    chunk(&mut b, b"plst", &[1, 0]);
    chunk(&mut b, b"tlbl", b"First title\0Second title\0");
    chunk(&mut b, b"time", &[0xe8, 3, 0, 0, 0xe8, 3, 0, 0]);
    chunk(&mut b, b"NEND", &[]);
    b
}
pub(crate) fn gbs() -> Vec<u8> {
    let code = [
        0x3e, 0x80, 0xe0, 0x26, 0x3e, 0xf0, 0xe0, 0x12, 0x3e, 0xd6, 0xe0, 0x13, 0x3e, 0x86, 0xe0,
        0x14, 0xc9, 0xc9,
    ];
    let mut b = vec![0; 112];
    b[..6].copy_from_slice(b"GBS\x01\x01\x01");
    put16(&mut b, 6, 0x400);
    put16(&mut b, 8, 0x400);
    put16(&mut b, 10, 0x400 + code.len() as u16 - 1);
    put16(&mut b, 12, 0xfffe);
    b.extend(code);
    b
}
pub(crate) fn spc() -> Vec<u8> {
    let mut b = vec![0; 0x10200];
    let sig = b"SNES-SPC700 Sound File Data v0.30";
    b[..sig.len()].copy_from_slice(sig);
    put16(&mut b, 0x25, 0x200);
    // DSP register 4C (key-on), then spin with a live voice.
    b[0x300..0x308].copy_from_slice(&[0x8f, 0x4c, 0xf2, 0x8f, 1, 0xf3, 0x2f, 0xfe]);
    b[0x10100] = 96;
    b[0x10101] = 96;
    b[0x10103] = 0x10;
    b[0x10107] = 0x7f; // audible direct gain
    b[0x1010c] = 127;
    b[0x1011c] = 127;
    b[0x1015d] = 0x10;
    put16(&mut b, 0x1100, 0x2000);
    put16(&mut b, 0x1102, 0x2000);
    // A genuinely pitched loop: eight periods of 122 samples,
    // 262.295 Hz at DSP pitch 0x1000, nearest MIDI C4.
    for block in 0..61 {
        let at = 0x2100 + 9 * block;
        b[at] = 0x90 | if block == 60 { 3 } else { 0 };
        for j in 0..8 {
            let q = |k: usize| {
                ((7. * (std::f64::consts::TAU * k as f64 / 122.).sin()).round() as i8 as u8) & 15
            };
            b[at + 1 + j] = q(block * 16 + j * 2) << 4 | q(block * 16 + j * 2 + 1);
        }
    }
    b
}
pub(crate) fn vgm() -> Vec<u8> {
    let mut b = vec![0; 64];
    b[..4].copy_from_slice(b"Vgm ");
    put32(&mut b, 8, 0x150);
    put32(&mut b, 0xc, 3579545);
    put32(&mut b, 0x34, 0xc);
    put32(&mut b, 0x18, 44100);
    b.extend([
        0x50, 0x8e, 0x50, 0x0f, 0x50, 0x90, 0x61, 0x44, 0xac, 0x50, 0x9f, 0x66,
    ]);
    let len = b.len() as u32;
    put32(&mut b, 4, len - 4);
    b
}
pub(crate) fn compress(data: &[u8], gzip: bool) -> Vec<u8> {
    if gzip {
        let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        w.write_all(data).unwrap();
        w.finish().unwrap()
    } else {
        let mut w = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        w.write_all(data).unwrap();
        w.finish().unwrap()
    }
}
pub(crate) fn psf(offset: u32, data: &[u8], tags: &str) -> Vec<u8> {
    let mut program = vec![];
    program.extend(0x08000000u32.to_le_bytes());
    program.extend(offset.to_le_bytes());
    program.extend((data.len() as u32).to_le_bytes());
    program.extend(data);
    let compressed = compress(&program, false);
    let mut b = b"PSF\x22".to_vec();
    b.extend([0; 4]);
    b.extend((compressed.len() as u32).to_le_bytes());
    b.extend(crc32fast::hash(&compressed).to_le_bytes());
    b.extend(compressed);
    if !tags.is_empty() {
        b.extend(b"[TAG]");
        b.extend(tags.as_bytes());
    }
    b
}
pub(crate) fn rom() -> Vec<u8> {
    let mut r = vec![0; 0x300];
    let sig = [
        0, 0xb5, 0, 4, 7, 0x4a, 8, 0x49, 0x40, 0x0b, 0x40, 0x18, 0x83, 0x88, 0x59, 0, 0xc9, 0x18,
        0x89, 0, 0x89, 0x18, 0x0a, 0x68, 1, 0x68, 0x10, 0x1c, 0, 0xf0,
    ];
    r[..sig.len()].copy_from_slice(&sig);
    put32(&mut r, 40, 0x08000100);
    put32(&mut r, 0x100, 0x08000180);
    put32(&mut r, 0x108, u32::MAX);
    for (h, p, pitch) in [(0x180, 0x200, 60), (0x190, 0x220, 67)] {
        r[h] = 1;
        put32(&mut r, h + 4, 0x08000240);
        put32(&mut r, h + 8, 0x08000000 + p as u32);
        r[p..p + 8].copy_from_slice(&[0xbb, 60, 0xe7, pitch, 90, 0x98, 0xb1, 0]);
    }
    r
}
pub(crate) fn notes(midi: &[u8]) -> Vec<u8> {
    assert_eq!(&midi[..4], b"MThd");
    let mut p = 14;
    let mut result = Vec::new();
    fn vlq(data: &[u8], p: &mut usize) -> usize {
        let mut v = 0;
        for _ in 0..4 {
            let b = data[*p];
            *p += 1;
            v = (v << 7) | usize::from(b & 127);
            if b & 128 == 0 {
                return v;
            }
        }
        panic!("VLQ");
    }
    while p < midi.len() {
        assert_eq!(&midi[p..p + 4], b"MTrk");
        let n = u32::from_be_bytes(midi[p + 4..p + 8].try_into().unwrap()) as usize;
        p += 8;
        let end = p + n;
        while p < end {
            vlq(midi, &mut p);
            let status = midi[p];
            p += 1;
            if status == 255 {
                p += 1;
                let n = vlq(midi, &mut p);
                p += n;
            } else if status == 0xf0 || status == 0xf7 {
                let n = vlq(midi, &mut p);
                p += n;
            } else if status & 0xf0 == 0xc0 || status & 0xf0 == 0xd0 {
                p += 1;
            } else {
                if status & 0xf0 == 0x90 && midi[p + 1] > 0 {
                    result.push(midi[p]);
                }
                p += 2;
            }
        }
        assert_eq!(p, end);
    }
    result
}
fn opts(song: Option<u16>) -> Options {
    Options {
        song,
        seconds: Some(1),
    }
}
#[test]
fn register_formats_and_exact_pitch() {
    for (name, data, pitch) in [
        ("a.nsf", nsf(), 69),
        ("a.gbs", gbs(), 69),
        ("a.spc", spc(), 60),
        ("a.vgm", vgm(), 69),
        ("a.vgz", compress(&vgm(), true), 69),
    ] {
        let midi =
            convert(Path::new(name), &data, opts(None)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(notes(&midi).contains(&pitch), "{name}: {:?}", notes(&midi));
        println!("{name}: expected MIDI pitch {pitch}, {} bytes", midi.len());
    }
}
#[test]
fn subsongs_nsfe_and_nsf() {
    let n = nsf();
    let a = convert(Path::new("test.nsf"), &n, opts(Some(1))).unwrap();
    let b = convert(Path::new("test.nsf"), &n, opts(Some(2))).unwrap();
    assert!(notes(&a).contains(&69));
    assert!(notes(&b).contains(&81));
    let n = nsfe();
    let i = info(Format::Nsfe, &n).unwrap();
    assert_eq!((i.tracks, i.default_track), (2, 1));
    assert_eq!(i.track_title(1), "001 - Second title");
    assert_eq!(i.track_title(2), "002 - First title");
    assert!(notes(&convert(Path::new("test.nsfe"), &n, opts(None)).unwrap()).contains(&81));
    assert!(notes(&convert(Path::new("test.nsfe"), &n, opts(Some(2))).unwrap()).contains(&69));
    assert!(convert(Path::new("test.nsfe"), &n, opts(Some(3))).is_err());
}
#[test]
fn subsongs_gbs_and_cache_isolation() {
    let code = [
        0x47, 0x3e, 0x80, 0xe0, 0x26, 0x3e, 0xf0, 0xe0, 0x12, 0x78, 0xb7, 0x28, 4, 0x3e, 0xeb,
        0x18, 2, 0x3e, 0xd6, 0xe0, 0x13, 0x3e, 0x86, 0xe0, 0x14, 0xc9, 0xc9,
    ];
    let mut b = vec![0; 112];
    b[..6].copy_from_slice(b"GBS\x01\x02\x02");
    put16(&mut b, 6, 0x400);
    put16(&mut b, 8, 0x400);
    put16(&mut b, 10, 0x400 + code.len() as u16 - 1);
    put16(&mut b, 12, 0xfffe);
    b.extend(code);
    let path = Path::new("Morceaux (été) #1.gbs");
    let meta = info(Format::Gbs, &b).unwrap();
    assert_eq!((meta.tracks, meta.default_track), (2, 2));
    let a = convert(path, &b, opts(Some(1))).unwrap();
    let second = convert(path, &b, opts(Some(2))).unwrap();
    assert_eq!(notes(&a), vec![69]);
    assert_eq!(notes(&second), vec![70]);
    assert_eq!(convert(path, &b, opts(None)).unwrap(), second);
    assert_ne!(
        cache_key(path, &b, opts(Some(1))),
        cache_key(path, &b, opts(Some(2)))
    );
    assert!(convert(path, &b, opts(Some(3))).is_err());
}
pub(crate) struct Scratch(pub(crate) PathBuf);
impl Scratch {
    pub(crate) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "retro-midi-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[test]
fn gsf_and_minigsf_native_mp2k() {
    let r = rom();
    let g = psf(0, &r, "title=Test\n");
    let a = convert(Path::new("test.gsf"), &g, opts(None)).unwrap();
    assert_eq!(notes(&a), [60]);
    let scratch = Scratch::new();
    std::fs::write(scratch.0.join("music.gsflib"), &g).unwrap();
    let mini = psf(0x100, &0x08000190u32.to_le_bytes(), "_lib=music.gsflib\n");
    let b = convert(&scratch.0.join("test.minigsf"), &mini, opts(None)).unwrap();
    assert_eq!(notes(&b), [67]);
    let mut bad = g.clone();
    bad[16] ^= 1;
    assert!(convert(Path::new("bad.gsf"), &bad, opts(None)).is_err());
    for tag in [
        "_lib=../outside.gsflib",
        "_lib=/tmp/outside.gsflib",
        "_lib=missing.gsflib",
    ] {
        assert!(
            convert(
                &scratch.0.join("bad.minigsf"),
                &psf(0, &[], tag),
                opts(None)
            )
            .is_err()
        );
    }
    let cycle = psf(0, &[], "_lib=cycle.gsflib\n");
    std::fs::write(scratch.0.join("cycle.gsflib"), cycle).unwrap();
    assert!(
        convert(
            &scratch.0.join("bad.minigsf"),
            &psf(0, &[], "_lib=cycle.gsflib"),
            opts(None)
        )
        .is_err()
    );
}
#[test]
fn gsf_arm_driver_selects_actual_song() {
    let mut image = rom();
    let code = image[..44].to_vec();
    image[..44].fill(0);
    image[0x40..0x40 + 44].copy_from_slice(&code);
    for (at, word) in [
        (0, 0xe3a00001),
        (4, 0xe59f1000),
        (8, 0xe12fff11),
        (12, 0x08000041),
    ] {
        put32(&mut image, at, word);
    }
    put32(&mut image, 0x108, 0x08000190);
    put32(&mut image, 0x110, u32::MAX);
    assert_eq!(
        crate::gba::select(&image, 0x40, &Cancellation::default()).unwrap(),
        1
    );
    assert_eq!(
        notes(&convert(Path::new("driver.gsf"), &psf(0, &image, ""), opts(None)).unwrap()),
        [67]
    );
    let scratch = Scratch::new();
    std::fs::write(scratch.0.join("driver.gsflib"), psf(0, &image, "")).unwrap();
    let patch = psf(0, &0xe3a00000u32.to_le_bytes(), "_lib=driver.gsflib");
    assert_eq!(
        notes(&convert(&scratch.0.join("driver.minigsf"), &patch, opts(None)).unwrap()),
        [60]
    );
}
#[test]
fn pal_vrc6_and_brr_fundamentals() {
    let mut n = nsf();
    n[0x7a] = 1;
    put16(&mut n, 0x78, 20000);
    assert_eq!(
        notes(&convert(Path::new("pal.nsf"), &n, opts(None)).unwrap()),
        [68]
    );
    let mut n = nsf();
    n.truncate(128);
    n[0x7b] = 1;
    let code = [
        0xa9, 0x0f, 0x8d, 0, 0x90, 0xa9, 0xfd, 0x8d, 1, 0x90, 0xa9, 0x80, 0x8d, 2, 0x90, 0x60,
    ];
    put16(&mut n, 12, 0x8000 + code.len() as u16);
    n.extend(code);
    n.push(0x60);
    assert_eq!(
        notes(&convert(Path::new("vrc6.nsf"), &n, opts(None)).unwrap()),
        [69]
    );
    // BRR loop, four blocks / 64 samples, 500 Hz at native pitch.
    let mut s = spc();
    s[0x1015d] = 0x10;
    put16(&mut s, 0x1100, 0x2000);
    put16(&mut s, 0x1102, 0x2000);
    for block in 0..4 {
        let at = 0x2100 + 9 * block;
        s[at] = 0x80 | if block == 3 { 3 } else { 0 };
        for j in 0..8 {
            let f = |k: usize| {
                ((7.0 * (std::f64::consts::TAU * k as f64 / 64.).sin()).round() as i8 as u8) & 15
            };
            s[at + 1 + j] = (f(block * 16 + j * 2) << 4) | f(block * 16 + j * 2 + 1);
        }
    }
    assert_eq!(
        notes(&convert(Path::new("periodic.spc"), &s, opts(None)).unwrap()),
        [71]
    );
}
#[test]
fn gsf_cache_snapshot_tracks_library_content() {
    let scratch = Scratch::new();
    let lib = scratch.0.join("music.gsflib");
    let path = scratch.0.join("music.minigsf");
    let original = rom();
    std::fs::write(&lib, psf(0, &original, "")).unwrap();
    let mini = psf(0x100, &0x08000190u32.to_le_bytes(), "_lib=music.gsflib");
    let old = prepare_gsf(&path, &mini, opts(None)).unwrap();
    let mut changed = original;
    changed[0x220 + 3] = 72;
    std::fs::write(&lib, psf(0, &changed, "")).unwrap();
    let new = prepare_gsf(&path, &mini, opts(None)).unwrap();
    assert_ne!(old.cache_key(), new.cache_key());
    assert_eq!(notes(&old.convert().unwrap()), [67]);
    assert_eq!(notes(&new.convert().unwrap()), [72]);
}
#[test]
fn cancelled_conversion_does_not_wait_for_decoder() {
    let token = Cancellation::default();
    token.cancel();
    assert!(
        convert_cancelled(Path::new("cancel.nsf"), &nsf(), opts(None), &token)
            .unwrap_err()
            .contains("annulée")
    );
    // A long running SPC loop is interrupted without waiting for its
    // requested musical duration or the 45s backend deadline.
    let token = Cancellation::default();
    let child_token = token.clone();
    let source = spc();
    let start = std::time::Instant::now();
    let worker = std::thread::spawn(move || {
        convert_cancelled(
            Path::new("cancel.spc"),
            &source,
            Options {
                song: None,
                seconds: Some(300),
            },
            &child_token,
        )
    });
    std::thread::sleep(std::time::Duration::from_millis(25));
    token.cancel();
    assert!(worker.join().unwrap().unwrap_err().contains("annulée"));
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}
#[test]
fn retro_conversion_bench() {
    if std::env::var_os("OSYN_RETRO_BENCH").is_none() {
        return;
    }
    let mut stream = vgm();
    stream.truncate(64);
    for _ in 0..360 {
        stream.extend([
            0x50, 0x8e, 0x50, 0x0f, 0x50, 0x90, 0x61, 0x22, 0x56, 0x50, 0x9f, 0x70,
        ]);
    }
    stream.push(0x66);
    let len = stream.len() as u32;
    put32(&mut stream, 4, len - 4);
    put32(&mut stream, 0x18, 360 * 22051);
    let scratch = Scratch::new();
    let image = rom();
    let g = psf(0, &image, "");
    std::fs::write(scratch.0.join("music.gsflib"), &g).unwrap();
    let mini = psf(0x100, &0x08000190u32.to_le_bytes(), "_lib=music.gsflib");
    let cases = [
        ("bench.nsf", nsf()),
        ("bench.nsfe", nsfe()),
        ("bench.gbs", gbs()),
        ("bench.spc", spc()),
        ("bench.vgm", stream.clone()),
        ("bench.vgz", compress(&stream, true)),
        ("bench.gsf", g),
        ("bench.minigsf", mini),
    ];
    for (name, source) in cases {
        let path = scratch.0.join(name);
        let mut times = Vec::new();
        let mut note_count = 0;
        for _ in 0..3 {
            let start = std::time::Instant::now();
            let midi = convert(
                &path,
                &source,
                Options {
                    song: None,
                    seconds: Some(180),
                },
            )
            .unwrap();
            times.push(start.elapsed().as_secs_f64() * 1000.);
            note_count = notes(&midi).len();
        }
        times.sort_by(f64::total_cmp);
        println!(
            "BENCH {name}: median {:.2} ms, max {:.2} ms, {note_count} notes, synthetic workload",
            times[1], times[2]
        );
    }
}

#[test]
fn rejects_truncated_and_unsupported_and_cache_keys() {
    for ext in EXTENSIONS {
        assert!(convert(Path::new(&format!("bad.{ext}")), b"bad", opts(None)).is_err());
    }
    let mut n = nsf();
    let p = Path::new("a.nsf");
    let a = cache_key(p, &n, opts(None));
    assert_ne!(a, cache_key(p, &n, opts(Some(2))));
    n[0x7b] = 2;
    assert!(convert(p, &n, opts(None)).is_err());
    assert_ne!(a, cache_key(p, &n, opts(None)));
    assert!(cache_key(Path::new("x.gsf"), b"test", opts(None)).is_none());
}

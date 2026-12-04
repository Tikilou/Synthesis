// SPDX-License-Identifier: AGPL-3.0-only
//! Audit regressions: explicit refusals, VGM DAC streams, container tags
//! and deterministic corrupted-input sweeps (no panic, bounded work).
use super::*;
use crate::tests::{Scratch, compress, gbs, nsf, nsfe, psf, put32, rom};
use std::panic::{AssertUnwindSafe, catch_unwind};

fn vgm_body(body: &[u8]) -> Vec<u8> {
    let mut b = vec![0; 64];
    b[..4].copy_from_slice(b"Vgm ");
    put32(&mut b, 8, 0x160);
    put32(&mut b, 0xc, 3579545);
    put32(&mut b, 0x2c, 7670454);
    put32(&mut b, 0x34, 0xc);
    b.extend_from_slice(body);
    b.push(0x66);
    let len = b.len() as u32;
    put32(&mut b, 4, len - 4);
    b
}
fn block(data: &[u8]) -> Vec<u8> {
    let mut v = vec![0x67, 0x66, 0x00];
    v.extend((data.len() as u32).to_le_bytes());
    v.extend_from_slice(data);
    v
}
fn stream_setup(id: u8, freq: u32) -> Vec<u8> {
    let mut v = vec![
        0x90, id, 0x02, 0x00, 0x2a, 0x91, id, 0x00, 0x01, 0x00, 0x92, id,
    ];
    v.extend(freq.to_le_bytes());
    v
}
fn pcm_bursts() -> Vec<u8> {
    (0..4000)
        .map(|i| if (i / 50) % 2 == 0 { 0x10 } else { 0xf0 })
        .collect()
}
fn conv(name: &str, data: &[u8]) -> Result<Vec<u8>> {
    convert(
        Path::new(name),
        data,
        Options {
            song: None,
            seconds: Some(1),
        },
    )
}

#[test]
fn vgm_two_dac_streams_are_merged_in_time_order() {
    // Two streams feeding the same DAC register used to be replayed one
    // after the other within a wait, sending time backwards (u32
    // underflow panic in debug builds).
    let mut body = vec![0x52, 0x2b, 0x80];
    body.extend(block(&pcm_bursts()));
    for id in [0, 1] {
        body.extend(stream_setup(id, 8000));
        body.extend([0x95, id, 0, 0, 0]);
    }
    body.extend([0x61, 0x44, 0xac]);
    let midi = conv("streams.vgm", &vgm_body(&body)).unwrap();
    assert!(crate::tests::notes(&midi).contains(&36));
}

#[test]
fn vgm_refusals_are_explicit() {
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (vec![0x54, 0x20, 0x00], "0x54"),
        (vec![0xa0, 0x00, 0x00], "0xa0"),
        (
            {
                let mut v = vec![0x67, 0x66, 0x00];
                v.extend(0x8000_0004u32.to_le_bytes());
                v.extend([0; 4]);
                v
            },
            "seconde puce",
        ),
        (vec![0x67, 0x66, 0xc2, 2, 0, 0, 0, 0, 0], "type 0xc2"),
        (vec![0x90, 0, 0x0a, 0, 0], "puce 0x0a"),
        (vec![0x90, 0, 0x82, 0, 0x2a], "puce 0x82"),
        (vec![0x90, 0xff, 0x02, 0, 0x2a], "0xFF"),
        (
            vec![0x90, 0, 0x02, 0, 0x2a, 0x91, 0, 0x01, 1, 0],
            "type 0x01",
        ),
        (
            {
                let mut v = block(&[1, 2, 3, 4]);
                v.extend(stream_setup(0, 8000));
                v.extend([0x93, 0, 0, 0, 0, 0, 0x05, 2, 0, 0, 0]);
                v
            },
            "mode de flux DAC 0x05",
        ),
        (
            {
                let mut v = block(&[1, 2, 3, 4]);
                v.extend(stream_setup(0, 8000));
                v.extend([0x95, 0, 0, 0, 0x02]);
                v
            },
            "options de flux DAC 0x02",
        ),
        (vec![0xb4, 0x80, 0x00], "seconde puce"),
    ];
    for (body, expected) in cases {
        let err = conv("refuse.vgm", &vgm_body(&body)).unwrap_err();
        assert!(err.contains(expected), "{expected}: {err}");
    }
    let mut dual = vgm_body(&[0x50, 0x9f]);
    put32(&mut dual, 0xc, 3579545 | 0x4000_0000);
    assert!(conv("dual.vgm", &dual).unwrap_err().contains("double puce"));
}

#[test]
fn vgm_apu_write_budget_is_reported_not_truncated() {
    // console_apu::Apu ignores writes beyond 1M without error; the VGM
    // decoder must refuse rather than silently drop the end of the song.
    let mut body = Vec::with_capacity(3_000_010);
    for i in 0..1_000_001u32 {
        body.extend([0xb4, 0x15, (i & 1) as u8]);
    }
    let err = conv("budget.vgm", &vgm_body(&body)).unwrap_err();
    assert!(err.contains("Budget d'écritures APU"), "{err}");
}

#[test]
fn spc_id666_text_binary_and_absent_lengths() {
    let base = crate::tests::spc();
    let with = |len: &[u8], fade: &[u8], author: &[u8]| {
        let mut s = base.clone();
        s[0x23] = 26;
        s[0xa9..0xa9 + len.len()].copy_from_slice(len);
        s[0xac..0xac + fade.len()].copy_from_slice(fade);
        s[0xb1..0xb1 + author.len()].copy_from_slice(author);
        spc_tag_seconds(&s)
    };
    // Text, NUL padded (FF6 corpus): previously parsed as "no tag" (150 s).
    assert_eq!(with(b"73\0", b"0\0\0\0\0", b"\0Uematsu"), Some(73));
    assert_eq!(with(b"115", b"10000", b"\0Uematsu"), Some(125));
    // Binary layout (Kirby's Dream Land 3 corpus): 81 s + 1210 ms fade.
    assert_eq!(with(b"Q\0\0", &[0xba, 4, 0, 0], b"Ab"), Some(83));
    // Unusable or absent.
    assert_eq!(with(b"\0ir", b"\0irb\0", b"x"), None);
    assert_eq!(with(b"\0\0\0", b"\0\0\0\0\0", b""), None);
    let mut untagged = base.clone();
    untagged[0x23] = 27;
    untagged[0xa9..0xac].copy_from_slice(b"060");
    assert_eq!(spc_tag_seconds(&untagged), None);
    assert_eq!(with(b"999", b"99999", b"x"), Some(300));
}

#[test]
fn nsfe_fade_and_nsf_variants() {
    let mut n = nsfe();
    let end = n.len() - 8;
    let mut fade = 2500i32.to_le_bytes().to_vec();
    fade.extend((-1i32).to_le_bytes());
    let mut chunk = (fade.len() as u32).to_le_bytes().to_vec();
    chunk.extend(b"fade");
    chunk.extend(fade);
    n.splice(end..end, chunk);
    let parsed = nsfe::parse(&n).unwrap();
    // Playlist entry 2 is real track 0: 1000 ms + 2500 ms fade.
    assert_eq!(parsed.nsf(2).unwrap().2, Some(4));
    assert_eq!(parsed.nsf(1).unwrap().2, Some(1));
    let mut v2 = nsf();
    v2[5] = 2;
    assert!(info(Format::Nsf, &v2).unwrap_err().contains("NSF2"));
    let mut fds = nsf();
    fds[0x7b] = 0x05;
    let err = conv("fds.nsf", &fds).unwrap_err();
    assert!(err.contains("FDS") && !err.contains("VRC6"), "{err}");
    let mut e = nsfe();
    // INFO byte 7 = expansion chips.
    e[4 + 8 + 7] = 0x20;
    assert!(conv("x.nsfe", &e).unwrap_err().contains("Sunsoft 5B"));
}

#[test]
fn gsf_secondary_libraries_follow_psf_order() {
    // PSF/gsfopt order: _lib, then the file itself, then _lib2.._libN.
    let scratch = Scratch::new();
    std::fs::write(scratch.0.join("base.gsflib"), psf(0, &rom(), "")).unwrap();
    std::fs::write(
        scratch.0.join("second.gsflib"),
        psf(0x100, &0x08000190u32.to_le_bytes(), ""),
    )
    .unwrap();
    let own = psf(
        0x100,
        &0x08000180u32.to_le_bytes(),
        "_lib=base.gsflib\n_lib2=second.gsflib\n",
    );
    let midi = convert(
        &scratch.0.join("order.minigsf"),
        &own,
        Options {
            song: None,
            seconds: Some(1),
        },
    )
    .unwrap();
    assert_eq!(crate::tests::notes(&midi), [67]);
    // Opt-in: write a synthetic GSF set for end-to-end CLI checks.
    if let Some(dir) = std::env::var_os("OSYN_WRITE_GSF_FIXTURES") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::write(dir.join("synthetic.gsflib"), psf(0, &rom(), "")).unwrap();
        for (name, song) in [
            ("song1.minigsf", 0x08000180u32),
            ("song2.minigsf", 0x08000190),
        ] {
            std::fs::write(
                dir.join(name),
                psf(
                    0x100,
                    &song.to_le_bytes(),
                    "_lib=synthetic.gsflib\ntitle=Synthétique\n",
                ),
            )
            .unwrap();
        }
        std::fs::write(dir.join("whole.gsf"), psf(0, &rom(), "title=Complet\n")).unwrap();
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}
fn mutate(rng: &mut Rng, base: &[u8], header: usize) -> Vec<u8> {
    let mut b = base.to_vec();
    match rng.below(4) {
        0 => b.truncate(rng.below(b.len() + 1)),
        1 => {
            for _ in 0..1 + rng.below(8) {
                let i = rng.below(b.len());
                b[i] = rng.next() as u8;
            }
        }
        2 => {
            // Extreme 32-bit field inside the header.
            let i = rng.below(header.min(b.len()).saturating_sub(3)) & !3;
            let v = [0u32, u32::MAX, 0x8000_0000, 0x7fff_ffff][rng.below(4)];
            if i + 4 <= b.len() {
                b[i..i + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        _ => {
            let i = rng.below(b.len());
            let extra: Vec<u8> = (0..rng.below(64)).map(|_| rng.next() as u8).collect();
            b.splice(i..i, extra);
        }
    }
    b
}

#[test]
fn corrupted_inputs_never_panic() {
    let rounds: usize = std::env::var("OSYN_FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(120);
    let mut stream_body = vec![0x52, 0x2b, 0x80, 0x52, 0x28, 0xf0, 0x50, 0x8e, 0x50, 0x90];
    stream_body.extend(block(&pcm_bursts()));
    stream_body.extend(stream_setup(0, 16000));
    stream_body.extend([0x93, 0, 0, 0, 0, 0, 0x91, 100, 0, 0, 0, 0x61, 0x10, 0x27]);
    stream_body.extend([0x95, 0, 0, 0, 0x10, 0x62, 0x80, 0x20, 0x63, 0x94, 0xff]);
    let mut inputs: Vec<(&str, Vec<u8>, usize)> = vec![
        ("f.nsf", nsf(), 128),
        ("f.nsfe", nsfe(), 64),
        ("f.gbs", gbs(), 112),
        ("f.vgm", vgm_body(&stream_body), 64),
        ("f.vgm", crate::tests::vgm(), 64),
    ];
    if let Some(p) = std::env::var_os("OSYN_FUZZ_VGZ") {
        let raw = read_file(Path::new(&p)).unwrap();
        let mut out = Vec::new();
        flate2::read::MultiGzDecoder::new(&raw[..])
            .read_to_end(&mut out)
            .unwrap();
        inputs.push(("f.vgm", out, 0x100));
    }
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut panics = Vec::new();
    let (mut ok, mut refused) = (0, 0);
    let started = std::time::Instant::now();
    for (name, base, header) in &inputs {
        for round in 0..rounds {
            let data = mutate(&mut rng, base, *header);
            let r = catch_unwind(AssertUnwindSafe(|| {
                let _ = info(Format::from_path(Path::new(name)).unwrap(), &data);
                conv(name, &data)
            }));
            match r {
                Ok(Ok(_)) => ok += 1,
                Ok(Err(_)) => refused += 1,
                Err(_) => panics.push((name.to_string(), round, data)),
            }
        }
    }
    // GSF: mutate the decompressed program (a raw PSF mutation almost
    // always stops at the CRC) and the MP2K song data inside the ROM.
    for round in 0..rounds {
        let image = mutate(&mut rng, &rom(), 0x300);
        let g = psf(0, &image, "");
        let r = catch_unwind(AssertUnwindSafe(|| conv("f.gsf", &g)));
        match r {
            Ok(Ok(_)) => ok += 1,
            Ok(Err(_)) => refused += 1,
            Err(_) => panics.push(("f.gsf".into(), round, image)),
        }
    }
    // Container headers without execution.
    for round in 0..rounds * 4 {
        let mut b = vec![0u8; 0x10200];
        b[..33].copy_from_slice(b"SNES-SPC700 Sound File Data v0.30");
        for _ in 0..64 {
            let i = 0x23 + rng.below(0xd0);
            b[i] = rng.next() as u8;
        }
        if catch_unwind(|| (spc_tag_seconds(&b), info(Format::Spc, &b))).is_err() {
            panics.push(("f.spc".into(), round, b[..0x100].to_vec()));
        }
        let p = mutate(&mut rng, &compress(&nsf(), true), 16);
        if catch_unwind(|| info(Format::Vgz, &p)).is_err() {
            panics.push(("f.vgz".into(), round, p));
        }
    }
    println!(
        "FUZZ: {ok} accepted, {refused} refused, {} panics, {:.1}s",
        panics.len(),
        started.elapsed().as_secs_f64()
    );
    for (name, round, data) in &panics {
        println!("PANIC {name} round {round}: {} bytes", data.len());
    }
    assert!(panics.is_empty());
}

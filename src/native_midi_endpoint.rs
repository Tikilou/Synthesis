// SPDX-License-Identifier: AGPL-3.0-only
//! Native endpoint reset/descriptor/queue evidence. The queue model does not
//! replicate the original allocator or introduce an unbounded hardware queue.
pub(crate) fn stored_velocity(value: u16) -> Option<u16> {
    (value <= 200).then_some(value.max(1))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tuning {
    coarse: i64,
    fine: i64,
}
impl Tuning {
    pub(crate) fn from_frequency(frequency: i64) -> Self {
        let hz = frequency.clamp(5, 20000);
        let units = ((hz as f64 / 440.).log2() * 98304.).round() as i64;
        Self {
            coarse: 64 + units.signum() * (units.abs() / 8192),
            fine: 8192 + units.signum() * (units.abs() % 8192),
        }
    }
    pub(crate) fn wire_valid(self) -> bool {
        (0..=127).contains(&self.coarse) && (0..=16383).contains(&self.fine)
    }
    /// Reproduce the original record representation, even if it contains
    /// out-of-range data. Never use this unchecked representation for I/O.
    pub(crate) fn raw_controls(self) -> [(u8, u8); 9] {
        [
            (101, 0),
            (100, 2),
            (6, self.coarse as u8),
            (101, 0),
            (100, 1),
            (6, (self.fine / 128) as u8),
            (38, (self.fine % 128) as u8),
            (101, 127),
            (100, 127),
        ]
    }
    /// Validated MIDI only. Explicit 440 Hz restores equal-tempered A440,
    /// unlike the original reset, which omits tuning for the default.
    pub(crate) fn controls(self) -> Option<[(u8, u8); 9]> {
        self.wire_valid().then(|| self.raw_controls())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResetRecord {
    Controller(u8, u8, u8),
    Program(u8, u8),
    SysEx(&'static [u8]),
    QueueBarrier,
    LocalOff,
}
#[derive(Default, Clone, Copy)]
pub(crate) struct ResetOptions {
    pub all_notes_sound_off: bool,
    pub controllers: bool,
    pub banks: bool,
    pub program: bool,
    pub program_allowed: bool,
    pub volume: bool,
    pub gm1: bool,
    pub gm2: bool,
    pub gs: bool,
    pub xg: bool,
    pub master_volume: bool,
}
pub(crate) fn raw_reset(
    ch: Option<u8>,
    opts: ResetOptions,
    frequency: i64,
    local: bool,
) -> Vec<ResetRecord> {
    use ResetRecord::*;
    let channels = (0..16).filter(|&c| ch.is_none_or(|x| c == x));
    let mut out = Vec::new();
    for c in channels.clone() {
        if opts.all_notes_sound_off {
            out.extend([Controller(c, 123, 0), Controller(c, 120, 0)]);
        }
        if opts.controllers {
            out.push(Controller(c, 121, 0));
        }
        if opts.banks {
            out.extend([Controller(c, 0, 0), Controller(c, 32, 0)]);
        }
        if opts.program && opts.program_allowed {
            out.push(Program(c, 0));
        }
        if opts.volume {
            for (n, v) in [(7, 100), (39, 0), (11, 127), (43, 127)] {
                out.push(Controller(c, n, v));
            }
        }
    }
    for (enabled, data) in [
        (opts.gm1, &[0xf0, 0x7e, 0x7f, 9, 1, 0xf7][..]),
        (opts.gm2, &[0xf0, 0x7e, 0x7f, 9, 3, 0xf7][..]),
        (
            opts.gs,
            &[0xf0, 0x41, 0x10, 0x42, 0x12, 0x40, 0, 0x7f, 0, 0x41, 0xf7][..],
        ),
        (opts.xg, &[0xf0, 0x43, 0x10, 0x4c, 0, 0, 0x7e, 0, 0xf7][..]),
        (
            opts.master_volume,
            &[0xf0, 0x7f, 0x7f, 4, 1, 0x7f, 0x7f, 0xf7][..],
        ),
    ] {
        if enabled {
            out.push(SysEx(data));
        }
    }
    out.push(QueueBarrier);
    if frequency.clamp(5, 20000) != 440 {
        for c in channels.filter(|&c| c != 9) {
            for (n, v) in Tuning::from_frequency(frequency).raw_controls() {
                out.push(Controller(c, n, v));
            }
        }
    }
    if !local {
        out.push(LocalOff);
    }
    out
}

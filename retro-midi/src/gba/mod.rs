// SPDX-License-Identifier: AGPL-3.0-only
//! Pure Rust GSF song selector: ARM7TDMI interpreter (ARM and Thumb) and minimal GBA memory map
//! using an HLE BIOS. Start at 0x08000000 in ARM state and stop before executing the Thumb
//! instruction at the recognized MP2K selector address, returning r0. The execution budget is
//! 8,000,000 steps, each processing due events and one instruction. CPU, instruction decoding,
//! memory, timing, interrupts and BIOS services are separated into their respective modules.
mod arm;
mod bios;
mod bus;
mod cpu;
mod hle_bios;
#[cfg(test)]
mod tests;
mod thumb;

use crate::{Cancellation, Result};
use std::time::{Duration, Instant};

const MAX_WORK: u32 = 64_000_000;

/// Maximum number of execution steps.
pub const BUDGET: u32 = 8_000_000;
/// Maximum GBA ROM size (32 MiB).
pub const ROM_MAX: usize = 32 * 1024 * 1024;
const BASE_CART: u32 = 0x0800_0000;

/// Run the ROM until the MP2K selector at target and return its song index from r0.
pub fn select(rom: &[u8], target: usize, cancel: &Cancellation) -> Result<usize> {
    cancel.check()?;
    if rom.len() < 192 || rom.len() > ROM_MAX || target >= rom.len() || !target.is_multiple_of(2) {
        return Err("ROM ou sélecteur GSF invalide".into());
    }
    let mut gba = Gba::new(rom);
    gba.cancel = cancel.clone();
    gba.deadline = Some(Instant::now() + Duration::from_secs(18));
    let selector = BASE_CART + target as u32;
    for step in 0..BUDGET {
        if step % 0x4000 == 0 {
            cancel.check()?;
        }
        if gba.thumb && gba.next_address() == selector {
            let index = gba.r[0];
            if index > 65535 {
                return Err("Index de sélecteur MP2K invalide".into());
            }
            return Ok(index as usize);
        }
        gba.step()?;
    }
    Err("Sélecteur MP2K non atteint dans le budget d'instructions".into())
}

/// Complete machine state; implementations are split among the CPU, instruction, bus and BIOS
/// modules.
pub(crate) struct Gba {
    // CPU registers; r[15] equals the current instruction address plus two instruction widths
    // during execution.
    pub(crate) r: [u32; 16],
    pub(crate) cpsr: u32,
    pub(crate) spsr: u32,
    /// Banked registers: [bank][0]=SP, [1]=LR, [2..7]=R8..R12 (FIQ).
    banked: [[u32; 7]; 6],
    banked_spsr: [u32; 6],
    /// Current five-bit privilege mode, which can be invalid if software writes an unknown mode.
    mode: u32,
    pub(crate) thumb: bool,
    prefetch: [u32; 2],
    /// Shifter carry retained between instructions; MUL/MLA with S copy it into C.
    shifter_carry: bool,
    halted: bool,
    // Committed cycles at the end of the last instruction.
    now: u64,
    /// Current instruction cycles committed at step completion.
    icycles: i64,
    next_event: u64,
    events: [Option<u64>; bus::EVENT_COUNT],
    // Memory and peripherals.
    bus: bus::Bus,
    work_remaining: u32,
    cancel: Cancellation,
    deadline: Option<Instant>,
}

impl Gba {
    /// Count internal operations as well as instructions. A malicious BIOS
    /// stream or repeating DMA must not bypass cancellation or the budget.
    fn charge_work(&mut self) -> Result<()> {
        self.work_remaining = self
            .work_remaining
            .checked_sub(1)
            .ok_or("Sélecteur MP2K : budget de travail dépassé")?;
        if self.work_remaining & 0xFFF == 0 {
            self.cancel.check()?;
            if self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
            {
                return Err("Sélecteur MP2K : budget temporel dépassé".into());
            }
        }
        Ok(())
    }

    /// Address of the next executed instruction: PC minus instruction width.
    pub(crate) fn next_address(&self) -> u32 {
        self.r[15].wrapping_sub(if self.thumb { 2 } else { 4 })
    }

    /// Process due events, then execute one instruction.
    pub(crate) fn step(&mut self) -> Result<()> {
        self.charge_work()?;
        self.run_events()?;
        self.icycles = 0;
        if self.thumb {
            self.thumb_step()?;
        } else {
            self.arm_step()?;
        }
        self.now += self.icycles.max(0) as u64;
        self.icycles = 0;
        Ok(())
    }
}

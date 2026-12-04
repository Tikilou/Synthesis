// SPDX-License-Identifier: AGPL-3.0-only
use super::cpu::{FLAG_C, FLAG_N, FLAG_T, FLAG_V, FLAG_Z, MODE_IRQ, MODE_SVC, MODE_SYSTEM};
use super::*;

const IWRAM: u32 = 0x0300_0000;

// ----------------------------------------------------------------------
// Encodeurs ARM
// ----------------------------------------------------------------------
const AND: u32 = 0;
const EOR: u32 = 1;
const SUB: u32 = 2;
const RSB: u32 = 3;
const ADD: u32 = 4;
const ADC: u32 = 5;
const SBC: u32 = 6;
const RSC: u32 = 7;
const TST: u32 = 8;
const TEQ: u32 = 9;
const CMP: u32 = 10;
const CMN: u32 = 11;
const ORR: u32 = 12;
const MOV: u32 = 13;
const BIC: u32 = 14;
const MVN: u32 = 15;
const LSL: u32 = 0;
const LSR: u32 = 1;
const ASR: u32 = 2;
const ROR: u32 = 3;

/// Data processing with rotated immediate operand (imm8 ror 2*rot).
fn dpi(op: u32, s: bool, rn: u32, rd: u32, imm: u32, rot: u32) -> u32 {
    0xE200_0000 | op << 21 | u32::from(s) << 20 | rn << 16 | rd << 12 | rot << 8 | imm
}
/// Data processing with a register shifted by a constant.
fn dpr(op: u32, s: bool, rn: u32, rd: u32, rm: u32, kind: u32, amount: u32) -> u32 {
    0xE000_0000 | op << 21 | u32::from(s) << 20 | rn << 16 | rd << 12 | amount << 7 | kind << 5 | rm
}
/// Data processing with a register shifted by a register.
fn dprs(op: u32, s: bool, rn: u32, rd: u32, rm: u32, kind: u32, rs: u32) -> u32 {
    0xE000_0010 | op << 21 | u32::from(s) << 20 | rn << 16 | rd << 12 | rs << 8 | kind << 5 | rm
}
fn cond(c: u32, op: u32) -> u32 {
    (op & 0x0FFF_FFFF) | c << 28
}

fn arm(code: &[u32]) -> Gba {
    let mut rom = vec![0u8; 0x400];
    for (i, w) in code.iter().enumerate() {
        rom[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    Gba::new(&rom)
}

fn thumb(code: &[u16]) -> Gba {
    let mut rom = vec![0u8; 0x400];
    for (i, h) in code.iter().enumerate() {
        rom[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&h.to_le_bytes());
    }
    let mut g = Gba::new(&rom);
    g.r[15] = 0x0800_0100;
    g.set_exec_thumb(true);
    g.write_pc_thumb().unwrap();
    g
}

fn run(g: &mut Gba, steps: usize) {
    for _ in 0..steps {
        g.step().unwrap();
    }
}

fn flags(g: &Gba) -> (bool, bool, bool, bool) {
    (
        g.flag(FLAG_N),
        g.flag(FLAG_Z),
        g.flag(FLAG_C),
        g.flag(FLAG_V),
    )
}

fn poke32(g: &mut Gba, a: u32, v: u32) {
    g.mem_store32(a, v).unwrap();
}
fn peek32(g: &mut Gba, a: u32) -> u32 {
    g.mem_load32(a).unwrap().0
}

// Initial state after BIOS skip.

#[test]
fn post_bios_state_matches_cartridge_entry() {
    let mut g = arm(&[]);
    assert_eq!(g.next_address(), 0x0800_0000);
    assert!(!g.thumb);
    assert_eq!(g.cpsr, MODE_SYSTEM);
    assert_eq!(g.r[13], 0x0300_7F00);
    assert_eq!(g.r[..13], [0; 13]);
    g.set_privilege_mode(MODE_IRQ);
    assert_eq!(g.r[13], 0x0300_7FA0);
    g.set_privilege_mode(MODE_SVC);
    assert_eq!(g.r[13], 0x0300_7FE0);
    g.set_privilege_mode(MODE_SYSTEM);
    // VCOUNT = 0x7E, POSTFLG = 1, DISPCNT = 0x80, KEYINPUT = 0x3FF.
    assert_eq!(g.mem_load16(0x0400_0006).unwrap().0, 0x7E);
    assert_eq!(g.mem_load8(0x0400_0300).unwrap().0, 1);
    assert_eq!(g.mem_load16(0x0400_0000).unwrap().0, 0x80);
    assert_eq!(g.mem_load16(0x0400_0130).unwrap().0, 0x3FF);
    // Read BIOS outside the BIOS region: last prefetched BIOS word.
    assert_eq!(peek32(&mut g, 0), 0xEA00_0066);
}

// ARM data processing and NZCV flags.

#[test]
fn arm_data_processing_and_nzcv() {
    let mut g = arm(&[
        dpi(MOV, false, 0, 0, 0xFF, 0),    // r0 = 0xFF
        dpi(MOV, false, 0, 1, 1, 1),       // r1 = 0x40000000 (1 ror 2)
        dpr(ADD, true, 1, 2, 1, LSL, 0),   // r2 = 0x80000000 : N, V
        dpr(SUB, true, 2, 3, 2, LSL, 0),   // r3 = 0 : Z, C
        dpi(ADD, false, 0, 4, 1, 0),       // r4 = 0x100
        dpr(AND, false, 0, 5, 4, LSL, 0),  // r5 = 0xFF & 0x100 = 0
        dpr(ORR, false, 0, 6, 4, LSL, 0),  // r6 = 0x1FF
        dpr(EOR, false, 6, 7, 0, LSL, 0),  // r7 = 0x100
        dpr(BIC, false, 6, 8, 0, LSL, 0),  // r8 = 0x100
        dpr(MVN, false, 0, 9, 0, LSL, 0),  // r9 = !0xFF
        dpr(RSB, false, 0, 10, 4, LSL, 0), // r10 = 0x100 - 0xFF = 1
    ]);
    run(&mut g, 3);
    assert_eq!(g.r[2], 0x8000_0000);
    assert_eq!(flags(&g), (true, false, false, true));
    run(&mut g, 1);
    assert_eq!(g.r[3], 0);
    assert_eq!(flags(&g), (false, true, true, false));
    run(&mut g, 7);
    assert_eq!(g.r[4..11], [0x100, 0, 0x1FF, 0x100, 0x100, 0xFFFF_FF00, 1]);
}

#[test]
fn arm_carry_chain_compare_and_test() {
    let mut g = arm(&[
        dpr(ADD, true, 0, 2, 1, LSL, 0),  // 0xFFFFFFFF + 1 : C=1, Z=1
        dpr(ADC, true, 3, 4, 3, LSL, 0),  // r4 = r3 + r3 + C
        dpr(SBC, true, 5, 6, 5, LSL, 0),  // r6 = r5 - r5 - !C (C=0 ici) = -1
        dpr(RSC, false, 5, 7, 3, LSL, 0), // r7 = r3 - r5 - !C
        dpr(CMP, true, 0, 0, 1, LSL, 0),  // 0xFFFFFFFF - 1 : N, C
        dpr(CMN, true, 0, 0, 1, LSL, 0),  // 0xFFFFFFFF + 1 : Z, C
        dpr(TST, true, 0, 0, 1, LSL, 0),  // 0xFFFFFFFF & 1 : pas Z
        dpr(TEQ, true, 0, 0, 0, LSL, 0),  // x ^ x = 0 : Z
    ]);
    g.r[0] = u32::MAX;
    g.r[1] = 1;
    g.r[3] = 0x10;
    g.r[5] = 7;
    run(&mut g, 1);
    assert_eq!((g.r[2], flags(&g)), (0, (false, true, true, false)));
    run(&mut g, 1);
    assert_eq!(g.r[4], 0x21);
    assert_eq!(flags(&g), (false, false, false, false));
    run(&mut g, 1);
    assert_eq!(g.r[6], u32::MAX);
    assert_eq!(flags(&g), (true, false, false, false));
    run(&mut g, 1);
    assert_eq!(g.r[7], 0x10 - 7 - 1);
    run(&mut g, 1);
    assert_eq!(flags(&g), (true, false, true, false));
    run(&mut g, 1);
    assert_eq!(flags(&g), (false, true, true, false));
    run(&mut g, 1);
    assert!(!g.flag(FLAG_Z));
    run(&mut g, 1);
    assert!(g.flag(FLAG_Z));
}

#[test]
fn arm_conditions_cover_all_codes() {
    // (N, Z, C, V) -> true conditions.
    let cases = [
        ((false, false, false, false), [1, 3, 5, 7, 9, 10, 12, 14]),
        ((true, true, true, true), [0, 2, 4, 6, 9, 10, 13, 14]),
    ];
    for ((n, z, c, v), expected) in cases {
        let mut g = arm(&[]);
        g.set_flag(FLAG_N, n);
        g.set_flag(FLAG_Z, z);
        g.set_flag(FLAG_C, c);
        g.set_flag(FLAG_V, v);
        let truth: Vec<u32> = (0..16).filter(|&k| g.condition(k)).collect();
        assert_eq!(truth, expected, "{n} {z} {c} {v}");
    }
    // Mixed HI/LS and GT/LT conditions.
    let mut g = arm(&[
        cond(0x8, dpi(MOV, false, 0, 0, 1, 0)),
        cond(0xB, dpi(MOV, false, 0, 1, 1, 0)),
    ]);
    g.set_flag(FLAG_C, true);
    g.set_flag(FLAG_N, true);
    run(&mut g, 2);
    assert_eq!((g.r[0], g.r[1]), (1, 1));
    // NV is never executed.
    let mut g = arm(&[cond(0xF, dpi(MOV, false, 0, 0, 1, 0))]);
    run(&mut g, 1);
    assert_eq!(g.r[0], 0);
}

// ARM barrel shifter.

#[test]
fn arm_barrel_shifter_immediate_forms() {
    let mut g = arm(&[
        dpr(MOV, true, 0, 1, 0, LSL, 0), // LSL #0: C unchanged
        dpr(MOV, true, 0, 2, 0, LSL, 4), // C = bit 28
        dpr(MOV, true, 0, 3, 0, LSR, 0), // LSR #32 : 0, C = bit 31
        dpr(MOV, true, 0, 4, 0, ASR, 0), // ASR #32 : signe
        dpr(MOV, true, 0, 5, 0, ROR, 0), // RRX
        dpr(MOV, true, 0, 6, 0, ROR, 8),
        dpi(MOV, true, 0, 7, 0x3F, 1), // 0xC000000F, C = 1
    ]);
    g.r[0] = 0x9000_0001;
    g.set_flag(FLAG_C, true);
    run(&mut g, 1);
    assert!(g.flag(FLAG_C));
    assert_eq!(g.r[1], 0x9000_0001);
    run(&mut g, 1);
    assert_eq!((g.r[2], g.flag(FLAG_C)), (0x0000_0010, true));
    run(&mut g, 1);
    assert_eq!((g.r[3], g.flag(FLAG_C), g.flag(FLAG_Z)), (0, true, true));
    run(&mut g, 1);
    assert_eq!((g.r[4], g.flag(FLAG_C)), (u32::MAX, true));
    g.set_flag(FLAG_C, false);
    run(&mut g, 1);
    assert_eq!((g.r[5], g.flag(FLAG_C)), (0x4800_0000, true));
    run(&mut g, 1);
    assert_eq!(g.r[6], 0x0190_0000);
    run(&mut g, 1);
    assert_eq!((g.r[7], g.flag(FLAG_C)), (0xC000_000F, true));
}

#[test]
fn arm_barrel_shifter_register_forms() {
    let mut g = arm(&[
        dprs(MOV, true, 0, 2, 0, LSL, 1),    // r1 = 0: unchanged
        dprs(MOV, true, 0, 3, 0, LSL, 4),    // r4 = 32 : 0, C = bit 0
        dprs(MOV, true, 0, 5, 0, LSR, 6),    // r6 = 33 : 0, C = 0
        dprs(MOV, true, 0, 7, 0, ASR, 6),    // 33 : signe
        dprs(MOV, true, 0, 8, 0, ROR, 4),    // ROR 32: unchanged, C = bit 31
        dprs(ADD, false, 15, 9, 15, LSL, 1), // read PC+12 (register shift)
    ]);
    g.r[0] = 0x8000_0001;
    g.r[1] = 0x100; // only the low byte matters: 0
    g.r[4] = 32;
    g.r[6] = 33;
    run(&mut g, 1);
    assert_eq!(g.r[2], 0x8000_0001);
    run(&mut g, 1);
    assert_eq!((g.r[3], g.flag(FLAG_C)), (0, true));
    run(&mut g, 1);
    assert_eq!((g.r[5], g.flag(FLAG_C)), (0, false));
    run(&mut g, 1);
    assert_eq!((g.r[7], g.flag(FLAG_C)), (u32::MAX, true));
    run(&mut g, 1);
    assert_eq!((g.r[8], g.flag(FLAG_C)), (0x8000_0001, true));
    run(&mut g, 1);
    // Instruction at 0x08000014: Rn and Rm equal PC+12.
    assert_eq!(g.r[9], 2 * 0x0800_0020);
}

// ----------------------------------------------------------------------
// ARM : multiplications
// ----------------------------------------------------------------------

fn mul(a: bool, s: bool, rd: u32, rn: u32, rs: u32, rm: u32) -> u32 {
    0xE000_0090 | u32::from(a) << 21 | u32::from(s) << 20 | rd << 16 | rn << 12 | rs << 8 | rm
}
fn mull(signed: bool, a: bool, s: bool, hi: u32, lo: u32, rs: u32, rm: u32) -> u32 {
    0xE080_0090
        | u32::from(signed) << 22
        | u32::from(a) << 21
        | u32::from(s) << 20
        | hi << 16
        | lo << 12
        | rs << 8
        | rm
}

#[test]
fn arm_multiply_family() {
    let mut g = arm(&[
        mul(false, true, 2, 0, 1, 0),         // MULS r2 = r0*r1
        mul(true, false, 3, 2, 1, 0),         // MLA r3 = r0*r1 + r2
        mull(false, false, true, 5, 4, 1, 0), // UMULLS
        mull(false, true, false, 5, 4, 1, 0), // UMLAL
        mull(true, false, true, 7, 6, 8, 0),  // SMULLS (negative)
        mull(true, true, false, 7, 6, 8, 0),  // SMLAL
    ]);
    g.r[0] = 0xFFFF_FFFF;
    g.r[1] = 2;
    g.r[8] = 3;
    run(&mut g, 1);
    assert_eq!(g.r[2], 0xFFFF_FFFE);
    assert!(g.flag(FLAG_N) && !g.flag(FLAG_Z));
    run(&mut g, 1);
    assert_eq!(g.r[3], 0xFFFF_FFFC);
    run(&mut g, 1);
    assert_eq!((g.r[5], g.r[4]), (1, 0xFFFF_FFFE));
    assert!(!g.flag(FLAG_N));
    run(&mut g, 1);
    assert_eq!((g.r[5], g.r[4]), (3, 0xFFFF_FFFC));
    run(&mut g, 1);
    assert_eq!((g.r[7], g.r[6]), (u32::MAX, 0xFFFF_FFFD));
    assert!(g.flag(FLAG_N));
    run(&mut g, 1);
    assert_eq!((g.r[7], g.r[6]), (u32::MAX, 0xFFFF_FFFA));
}

// ARM single transfers, halfwords and signed values.

// Test-only ARM instruction encoder: keep individual opcode fields visible.
#[allow(clippy::too_many_arguments)]
fn ldr_imm(
    load: bool,
    byte: bool,
    pre: bool,
    up: bool,
    wb: bool,
    rn: u32,
    rd: u32,
    off: u32,
) -> u32 {
    0xE400_0000
        | u32::from(pre) << 24
        | u32::from(up) << 23
        | u32::from(byte) << 22
        | u32::from(wb) << 21
        | u32::from(load) << 20
        | rn << 16
        | rd << 12
        | off
}
// Test-only ARM instruction encoder: keep individual opcode fields visible.
#[allow(clippy::too_many_arguments)]
fn half(load: bool, sh: u32, pre: bool, up: bool, wb: bool, rn: u32, rd: u32, off: u32) -> u32 {
    0xE040_0090
        | u32::from(pre) << 24
        | u32::from(up) << 23
        | u32::from(wb) << 21
        | u32::from(load) << 20
        | rn << 16
        | rd << 12
        | (off & 0xF0) << 4
        | sh << 5
        | (off & 0xF)
}

#[test]
fn arm_single_transfers_and_addressing() {
    let mut g = arm(&[
        ldr_imm(false, false, true, true, false, 0, 1, 4), // STR r1,[r0,#4]
        ldr_imm(true, false, true, true, true, 0, 2, 4),   // LDR r2,[r0,#4]!
        ldr_imm(true, true, false, true, false, 0, 3, 1),  // LDRB r3,[r0],#1
        ldr_imm(true, false, true, false, false, 0, 4, 4), // LDR r4,[r0,#-4] (unaligned)
        0xE790_5106,                                       // LDR r5,[r0,r6,LSL #2]
        ldr_imm(false, true, true, true, false, 0, 15, 8), // STRB pc,[r0,#8]
    ]);
    g.r[0] = IWRAM;
    g.r[1] = 0x1122_3344;
    g.r[6] = 1;
    poke32(&mut g, IWRAM, 0xAABB_CCDD);
    run(&mut g, 2);
    assert_eq!((g.r[0], g.r[2]), (IWRAM + 4, 0x1122_3344));
    run(&mut g, 1);
    assert_eq!((g.r[0], g.r[3]), (IWRAM + 5, 0x44));
    run(&mut g, 1);
    // Unaligned word: rotate by eight bits at IWRAM+1.
    assert_eq!(g.r[4], 0xDDAA_BBCC);
    poke32(&mut g, IWRAM + 8, 0xCAFE_F00D);
    run(&mut g, 1);
    // IWRAM+9: aligned word rotated by eight bits.
    assert_eq!(g.r[5], 0xCAFE_F00Du32.rotate_right(8));
    run(&mut g, 1);
    // Instruction at 0x08000014 stores PC as instruction address plus 12.
    assert_eq!(g.mem_load8(IWRAM + 13).unwrap().0, 0x20);
}

#[test]
fn arm_halfword_and_signed_transfers() {
    let mut g = arm(&[
        half(false, 1, true, true, false, 0, 1, 2), // STRH r1,[r0,#2]
        half(true, 1, true, true, false, 0, 2, 2),  // LDRH
        half(true, 2, true, true, false, 0, 3, 3),  // LDRSB [r0,#3]
        half(true, 3, true, true, false, 0, 4, 2),  // LDRSH
        half(true, 3, true, true, false, 0, 5, 3),  // unaligned LDRSH reads a signed byte
        half(true, 1, false, false, true, 0, 6, 2), // LDRH r6,[r0],#-2 (post)
    ]);
    g.r[0] = IWRAM;
    g.r[1] = 0xFFFF_8081;
    run(&mut g, 6);
    assert_eq!(g.r[2], 0x8081);
    assert_eq!(g.r[3], 0xFFFF_FF80);
    assert_eq!(g.r[4], 0xFFFF_8081);
    assert_eq!(g.r[5], 0xFFFF_FF80);
    assert_eq!(g.r[0], IWRAM - 2);
    assert_eq!(g.r[6], 0);
}

// ----------------------------------------------------------------------
// ARM : LDM/STM, SWP
// ----------------------------------------------------------------------

fn block(load: bool, pre: bool, up: bool, s: bool, wb: bool, rn: u32, list: u32) -> u32 {
    0xE800_0000
        | u32::from(pre) << 24
        | u32::from(up) << 23
        | u32::from(s) << 22
        | u32::from(wb) << 21
        | u32::from(load) << 20
        | rn << 16
        | list
}

#[test]
fn arm_load_store_multiple_modes() {
    let mut g = arm(&[
        block(false, true, false, false, true, 13, 0b1110), // STMDB sp!,{r1-r3}
        block(true, false, true, false, true, 13, 0b111_0000), // LDMIA sp!,{r4-r6}
        block(false, false, true, false, false, 0, 0b1100), // STMIA r0,{r2,r3}
        block(false, true, true, false, true, 0, 0b0011),   // STMIB r0!,{r0,r1}
        block(true, false, false, false, true, 0, 0b0101),  // LDMDA r0!,{r0,r2} (base in list)
    ]);
    g.r[0] = IWRAM;
    g.r[1] = 11;
    g.r[2] = 22;
    g.r[3] = 33;
    run(&mut g, 1);
    assert_eq!(g.r[13], 0x0300_7F00 - 12);
    run(&mut g, 1);
    assert_eq!((g.r[4], g.r[5], g.r[6], g.r[13]), (11, 22, 33, 0x0300_7F00));
    run(&mut g, 1);
    assert_eq!((peek32(&mut g, IWRAM), peek32(&mut g, IWRAM + 4)), (22, 33));
    run(&mut g, 1);
    // STMIB: store the base before deferred writeback.
    assert_eq!(peek32(&mut g, IWRAM + 4), IWRAM);
    assert_eq!(peek32(&mut g, IWRAM + 8), 11);
    assert_eq!(g.r[0], IWRAM + 8);
    run(&mut g, 1);
    // LDMDA r0!,{r0,r2} from IWRAM+8 loads r0 from IWRAM+4 and r2 from IWRAM+8; suppress deferred
    // writeback because r0 is in the list.
    assert_eq!((g.r[0], g.r[2]), (IWRAM, 11));
}

#[test]
fn arm_ldm_with_pc_and_user_bank() {
    // LDMIA r0,{r1,pc}: branch, then STMIA^ in IRQ mode using User registers.
    let mut g = arm(&[block(true, false, true, false, false, 0, 0x8002)]);
    poke32(&mut g, IWRAM, 5);
    poke32(&mut g, IWRAM + 4, 0x0800_0040);
    g.r[0] = IWRAM;
    run(&mut g, 1);
    assert_eq!((g.r[1], g.next_address()), (5, 0x0800_0040));

    let mut g = arm(&[block(false, false, true, true, false, 0, 0x2000)]);
    g.set_privilege_mode(MODE_IRQ);
    g.cpsr = (g.cpsr & !0x1F) | MODE_IRQ;
    g.r[0] = IWRAM;
    run(&mut g, 1);
    assert_eq!(peek32(&mut g, IWRAM), 0x0300_7F00);
}

#[test]
fn arm_swap_word_and_byte() {
    let mut g = arm(&[0xE100_2091, 0xE140_4093]); // SWP r2,r1,[r0] ; SWPB r4,r3,[r0]
    g.r[0] = IWRAM;
    g.r[1] = 0xAABB_CCDD;
    g.r[3] = 0x77;
    poke32(&mut g, IWRAM, 0x1234_5678);
    run(&mut g, 1);
    assert_eq!((g.r[2], peek32(&mut g, IWRAM)), (0x1234_5678, 0xAABB_CCDD));
    run(&mut g, 1);
    assert_eq!((g.r[4], peek32(&mut g, IWRAM)), (0xDD, 0xAABB_CC77));
}

// ----------------------------------------------------------------------
// ARM: branches, BX, MRS/MSR, exceptions
// ----------------------------------------------------------------------

#[test]
fn arm_branch_link_and_bx_interworking() {
    let mut g = arm(&[
        0xEB00_0002, // BL +8 → 0x08000010
        0,
        0,
        0,
        0xE12F_FF11, // BX r1 → Thumb
    ]);
    g.r[1] = 0x0800_0101;
    run(&mut g, 1);
    assert_eq!((g.r[14], g.next_address()), (0x0800_0004, 0x0800_0010));
    run(&mut g, 1);
    assert!(g.thumb && g.flag(FLAG_T));
    assert_eq!(g.next_address(), 0x0800_0100);
    // Backward branch.
    let mut g = arm(&[0, 0xEAFF_FFFE]); // B . (at 0x08000004)
    run(&mut g, 3);
    assert_eq!(g.next_address(), 0x0800_0004);
}

#[test]
fn arm_psr_transfer_and_banking() {
    let mut g = arm(&[
        0xE10F_0000, // MRS r0, CPSR
        0xE329_F012, // MSR CPSR_fc, #0x12 (mode IRQ)
        0xE1A0_D001, // MOV sp, r1
        0xE329_F01F, // MSR CPSR_fc, #0x1F
        0xE328_F20F, // MSR CPSR_f, #0xF0000000
        0xE169_F002, // MSR SPSR_fc, r2 (ignored in System mode, which has no SPSR)
    ]);
    g.r[1] = 0x0300_1234;
    run(&mut g, 1);
    assert_eq!(g.r[0], MODE_SYSTEM);
    run(&mut g, 2);
    assert_eq!(g.cpsr & 0x1F, MODE_IRQ);
    run(&mut g, 1);
    assert_eq!((g.cpsr & 0x1F, g.r[13]), (MODE_SYSTEM, 0x0300_7F00));
    g.set_privilege_mode(MODE_IRQ);
    assert_eq!(g.r[13], 0x0300_1234);
    g.set_privilege_mode(MODE_SYSTEM);
    run(&mut g, 1);
    assert_eq!(flags(&g), (true, true, true, true));
}

#[test]
fn arm_undefined_and_coprocessor_are_refused() {
    for op in [
        0xE7F0_00F0u32,
        0xEE00_0000,
        0xEC00_0000,
        0xE120_0070,
        0xE000_00D0,
    ] {
        let mut g = arm(&[op]);
        let e = g.step().unwrap_err();
        assert!(e.contains("indéfinie"), "{op:08x}: {e}");
    }
}

// ----------------------------------------------------------------------
// Thumb
// ----------------------------------------------------------------------

#[test]
fn thumb_shift_add_sub_immediates() {
    let mut g = thumb(&[
        0x2005, // MOV r0,#5
        0x0081, // LSL r1,r0,#2 = 20
        0x0842, // LSR r2,r0,#1 = 2 (C=1)
        0x1003, // ASR r3,r0,#32 (imm 0) = 0
        0x1844, // ADD r4,r0,r1 = 25
        0x1A65, // SUB r5,r4,r1 = 5
        0x1DE6, // ADD r6,r4,#7 = 32
        0x1FF7, // SUB r7,r6,#7 = 25
        0x2819, // CMP r0,#25: negative
        0x3010, // ADD r0,#16 = 21
        0x3815, // SUB r0,#21 = 0 (Z)
    ]);
    run(&mut g, 3);
    assert_eq!((g.r[1], g.r[2], g.flag(FLAG_C)), (20, 2, true));
    run(&mut g, 5);
    assert_eq!(g.r[3..8], [0, 25, 5, 32, 25]);
    run(&mut g, 1);
    assert!(g.flag(FLAG_N) && !g.flag(FLAG_C));
    run(&mut g, 2);
    assert_eq!(g.r[0], 0);
    assert!(g.flag(FLAG_Z) && g.flag(FLAG_C));
}

#[test]
fn thumb_alu_operations() {
    let alu = |op: u16, rs: u16, rd: u16| 0x4000 | op << 6 | rs << 3 | rd;
    let mut g = thumb(&[
        alu(0x0, 1, 0), // AND
        alu(0x1, 1, 2), // EOR
        alu(0x2, 4, 3), // LSL r3,r4 (32)
        alu(0x5, 1, 5), // ADC
        alu(0x6, 1, 6), // SBC
        alu(0x7, 4, 7), // ROR r7, r4 (32): unchanged, C = bit 31
        alu(0x9, 1, 0), // NEG r0, r1
        alu(0xD, 1, 2), // MUL
        alu(0xE, 1, 5), // BIC
        alu(0xF, 1, 6), // MVN
        alu(0x8, 1, 1), // TST
        alu(0xB, 1, 1), // CMN
        alu(0xC, 1, 0), // ORR
        alu(0xA, 1, 1), // CMP
        alu(0x3, 4, 3), // LSR r3,r4
        alu(0x4, 4, 7), // ASR r7,r4 (32)
    ]);
    g.r[0] = 0xF0F0;
    g.r[1] = 0x0FF0;
    g.r[2] = 0xFFFF;
    g.r[3] = 3;
    g.r[4] = 32;
    g.r[5] = 1;
    g.r[6] = 10;
    g.r[7] = 0x8000_0001;
    run(&mut g, 1);
    assert_eq!(g.r[0], 0x00F0);
    run(&mut g, 1);
    assert_eq!(g.r[2], 0xF00F);
    run(&mut g, 1);
    assert_eq!((g.r[3], g.flag(FLAG_C), g.flag(FLAG_Z)), (0, true, true));
    run(&mut g, 1);
    assert_eq!(g.r[5], 1 + 0x0FF0 + 1);
    run(&mut g, 1);
    assert_eq!(g.r[6], 10u32.wrapping_sub(0x0FF0).wrapping_sub(1));
    run(&mut g, 1);
    assert_eq!((g.r[7], g.flag(FLAG_C)), (0x8000_0001, true));
    run(&mut g, 1);
    assert_eq!(g.r[0], 0u32.wrapping_sub(0x0FF0));
    run(&mut g, 1);
    assert_eq!(g.r[2], 0xF00F * 0x0FF0);
    run(&mut g, 1);
    assert_eq!(g.r[5], 0x0FF2 & !0x0FF0);
    run(&mut g, 1);
    assert_eq!(g.r[6], !0x0FF0);
    run(&mut g, 1);
    assert!(!g.flag(FLAG_Z));
    run(&mut g, 2);
    assert_eq!(g.r[0], 0u32.wrapping_sub(0x0FF0) | 0x0FF0);
    run(&mut g, 1);
    assert!(g.flag(FLAG_Z));
    run(&mut g, 2);
    assert_eq!((g.r[3], g.r[7]), (0, u32::MAX));
}

#[test]
fn thumb_high_registers_and_bx() {
    let mut g = thumb(&[
        0x4641, // MOV r1, r8
        0x44C8, // ADD r8, r9
        0x45C8, // CMP r8, r9
        0x46C0, // MOV r8, r8 (NOP)
        0x4778, // BX pc (at 0x08000108): ARM at 0x0800010C
        0x46C0,
    ]);
    g.r[8] = 40;
    g.r[9] = 2;
    run(&mut g, 3);
    assert_eq!((g.r[1], g.r[8]), (40, 42));
    assert!(!g.flag(FLAG_Z) && g.flag(FLAG_C));
    run(&mut g, 2);
    assert!(!g.thumb);
    assert_eq!(g.next_address(), 0x0800_010C);
}

#[test]
fn thumb_loads_stores_all_forms() {
    let mut g = thumb(&[
        0x4807, // LDR r0,[pc,#28]: literal at 0x08000120
        0x6008, // STR r0,[r1,#0]
        0x804B, // STRH r3,[r1,#2]
        0x710B, // STRB r3,[r1,#4]
        0x508B, // STR r3,[r1,r2]
        0x5E8C, // LDRSH r4,[r1,r2]
        0x568D, // LDRSB r5,[r1,r2]
        0x884E, // LDRH r6,[r1,#2]
        0x790F, // LDRB r7,[r1,#4]
        0x9001, // STR r0,[sp,#4]
        0x9A01, // LDR r2,[sp,#4]
        0xA301, // ADD r3,pc,#4
        0xAC02, // ADD r4,sp,#8
        0xE7FE, // B .
        0x0000, 0x0000, 0x5678, // literal
        0x1234,
    ]);
    g.r[1] = IWRAM;
    g.r[2] = 0x10;
    g.r[3] = 0xFFFF_8180;
    run(&mut g, 2);
    assert_eq!((g.r[0], peek32(&mut g, IWRAM)), (0x1234_5678, 0x1234_5678));
    run(&mut g, 3);
    assert_eq!(peek32(&mut g, IWRAM), 0x8180_5678);
    assert_eq!(g.mem_load8(IWRAM + 4).unwrap().0, 0x80);
    assert_eq!(peek32(&mut g, IWRAM + 0x10), 0xFFFF_8180);
    run(&mut g, 4);
    assert_eq!(g.r[4..8], [0xFFFF_8180, 0xFFFF_FF80, 0x8180, 0x80]);
    run(&mut g, 2);
    assert_eq!(g.r[2], 0x1234_5678);
    run(&mut g, 2);
    assert_eq!((g.r[3], g.r[4]), (0x0800_011C, 0x0300_7F08));
}

#[test]
fn thumb_push_pop_and_multiple() {
    let mut g = thumb(&[
        0xB081, // SUB sp,#4
        0xB001, // ADD sp,#4
        0xB503, // PUSH {r0,r1,lr}
        0xBC0C, // POP {r2,r3}
        0xBD00, // POP {pc}
    ]);
    g.r[0] = 7;
    g.r[1] = 9;
    g.r[14] = 0x0800_0141;
    run(&mut g, 2);
    assert_eq!(g.r[13], 0x0300_7F00);
    run(&mut g, 1);
    assert_eq!(g.r[13], 0x0300_7F00 - 12);
    run(&mut g, 1);
    assert_eq!((g.r[2], g.r[3]), (7, 9));
    run(&mut g, 1);
    assert_eq!((g.r[13], g.next_address()), (0x0300_7F00, 0x0800_0140));
    assert!(g.thumb);

    let mut g = thumb(&[0xC00C, 0xC90C]); // STMIA r0!,{r2,r3} ; LDMIA r1!,{r2,r3}
    g.r[0] = IWRAM;
    g.r[1] = IWRAM;
    g.r[2] = 1;
    g.r[3] = 2;
    run(&mut g, 1);
    assert_eq!(g.r[0], IWRAM + 8);
    g.r[2] = 0;
    g.r[3] = 0;
    run(&mut g, 1);
    assert_eq!((g.r[1], g.r[2], g.r[3]), (IWRAM + 8, 1, 2));
}

#[test]
fn thumb_branches_conditional_long_and_bl() {
    let mut g = thumb(&[
        0x2800, // CMP r0,#0
        0xD001, // BEQ +2 → 0x08000108
        0x2001, // (skipped)
        0x2002, // (skipped)
        0xF000, // BL to 0x08000120 (two-part form)
        0xF80A,
    ]);
    run(&mut g, 2);
    assert_eq!(g.next_address(), 0x0800_0108);
    run(&mut g, 2);
    assert_eq!(g.next_address(), 0x0800_0120);
    assert_eq!(g.r[14], 0x0800_010D);

    // Unconditional backward B and long backward BL (-0x100).
    let mut g = thumb(&[0xE7FE]); // B .
    run(&mut g, 3);
    assert_eq!(g.next_address(), 0x0800_0100);
    let mut g = thumb(&[0xF7FF, 0xFF80]); // BL backward by 0x100 to 0x08000004
    run(&mut g, 2);
    assert_eq!((g.next_address(), g.r[14]), (0x0800_0004, 0x0800_0105));
}

#[test]
fn thumb_undefined_is_refused_but_blx_suffix_is_nop() {
    let mut g = thumb(&[0xDE00]);
    assert!(g.step().unwrap_err().contains("Thumb"));
    let mut g = thumb(&[0xB100]);
    assert!(g.step().is_err());
    let mut g = thumb(&[0xE800, 0x2007]);
    run(&mut g, 2);
    assert_eq!(g.r[0], 7);
}

// ----------------------------------------------------------------------
// BIOS HLE, interruptions, DMA, timers
// ----------------------------------------------------------------------

#[test]
fn swi_div_sqrt_through_hle_bios_stall_loop() {
    // Thumb: SWI 6 (Div), then SWI 8 (Sqrt), followed by a self-branch.
    let mut g = thumb(&[0xDF06, 0x1C06, 0x2031, 0xDF08, 0xE7FE]);
    g.r[0] = (-100i32) as u32;
    g.r[1] = 7;
    for _ in 0..4000 {
        g.step().unwrap();
        if g.thumb && g.next_address() == 0x0800_0108 {
            break;
        }
    }
    assert_eq!(g.r[6], (-14i32) as u32);
    assert_eq!(g.r[1], (-2i32) as u32);
    assert_eq!(g.r[3], 14);
    assert_eq!(g.r[0], 7);
    assert!(g.thumb && g.cpsr & 0x1F == MODE_SYSTEM);
}

#[test]
fn swi_cpuset_lz77_and_checksum() {
    // ARM: CpuSet (16-bit copy), LZ77 WRAM, GetBiosChecksum.
    let mut g = arm(&[0xEF0B_0000, 0xEF11_0000, 0xEF0D_0000, 0xEAFF_FFFE]);
    // CpuSet ROM source: four halfwords at 0x08000100.
    g.bus_rom_patch(0x100, &[1, 0, 2, 0, 3, 0, 4, 0]);
    g.r[0] = 0x0800_0100;
    g.r[1] = 0x0200_0000;
    g.r[2] = 4;
    let mut steps = 0;
    while g.next_address() != 0x0800_0004 {
        g.step().unwrap();
        steps += 1;
        assert!(steps < 1000);
    }
    assert_eq!(peek32(&mut g, 0x0200_0000), 0x0002_0001);
    assert_eq!(g.r[3], 0x170);
    // LZ77: bytes 1,2,3,4 followed by a four-byte copy at distance four.
    g.bus_rom_patch(0x200, &[0x10, 8, 0, 0, 0x08, 1, 2, 3, 4, 0x10, 0x03]);
    g.r[0] = 0x0800_0200;
    g.r[1] = 0x0200_0100;
    while g.next_address() != 0x0800_0008 {
        g.step().unwrap();
    }
    assert_eq!(peek32(&mut g, 0x0200_0104), 0x0403_0201);
    run(&mut g, 1);
    assert_eq!(g.r[0], 0xBAAE_187F);
}

#[test]
fn vblank_irq_wakes_vblankintrwait_and_runs_user_handler() {
    let rom = driver_rom(Driver::VBlank, 1);
    let mut g = Gba::new(&rom);
    let mut steps = 0;
    while !(g.thumb && g.next_address() == 0x0800_0000 + SELECTOR as u32) {
        g.step().unwrap();
        steps += 1;
        assert!(steps < BUDGET);
    }
    // IRQ handler frame counter and BIOS flag.
    assert!(peek32(&mut g, 0x0300_0100) >= 5);
    assert_eq!(g.r[0], 1);
    assert!(g.now > 4 * 280_896);
}

#[test]
fn timer_irq_wakes_halt() {
    let rom = driver_rom(Driver::Timer, 2);
    assert_eq!(select(&rom, SELECTOR, &Cancellation::default()), Ok(2));
}

#[test]
fn dma3_immediate_copy_and_timer_counter() {
    // ARM: STR r2,[r0,#8] (DMA3CNT), then read timer 0.
    let mut g = arm(&[0xE580_2008, 0xE1D1_30B0, 0, 0, 0, 0, 0xE1D1_40B0]);
    poke32(&mut g, 0x0200_0000, 0x1111_2222);
    poke32(&mut g, 0x0200_0004, 0x3333_4444);
    poke32(&mut g, 0x0400_00D4, 0x0200_0000);
    poke32(&mut g, 0x0400_00D8, IWRAM + 0x40);
    // Timer 0 enabled without a preset.
    poke32(&mut g, 0x0400_0100, 0x0080_0000);
    g.r[0] = 0x0400_00D4;
    g.r[1] = 0x0400_0100;
    g.r[2] = 0x8400_0002; // two 32-bit words, immediate
    run(&mut g, 3);
    assert_eq!(peek32(&mut g, IWRAM + 0x44), 0x3333_4444);
    assert_eq!(g.mem_load16(0x0400_00DE).unwrap().0 & 0x8000, 0);
    run(&mut g, 4);
    assert!(g.r[4] > g.r[3]);
}

// Robustness: unmapped accesses, invalid branches, budget and cancellation.

#[test]
fn out_of_map_accesses_and_jumps_are_explicit_errors() {
    let mut g = arm(&[ldr_imm(true, false, true, true, false, 0, 1, 0)]);
    g.r[0] = 0x1000_0000;
    assert!(g.step().unwrap_err().contains("hors carte"));
    let mut g = arm(&[ldr_imm(false, false, true, true, false, 0, 1, 0)]);
    g.r[0] = 0x0100_0000;
    assert!(g.step().unwrap_err().contains("hors carte"));
    let mut g = arm(&[0xE12F_FF10]); // BX r0 → IO
    g.r[0] = 0x0400_0000;
    assert!(g.step().unwrap_err().contains("non exécutable"));
    let mut g = arm(&[0xE12F_FF10]); // beyond ROM
    g.r[0] = 0x0800_1000;
    assert!(g.step().is_err());
}

#[test]
fn select_validates_input_budget_and_cancellation() {
    let rom = driver_rom(Driver::VBlank, 0);
    assert!(select(&rom[..100], 0, &Cancellation::default()).is_err());
    assert!(select(&rom, 1, &Cancellation::default()).is_err());
    assert!(select(&rom, rom.len(), &Cancellation::default()).is_err());
    // Selector never reached because of an ARM self-branch; budget exhausted.
    let e = select(&spin_rom(), 0x10, &Cancellation::default()).unwrap_err();
    assert!(e.contains("budget"), "{e}");
    let cancel = Cancellation::default();
    cancel.cancel();
    assert!(
        select(&rom, SELECTOR, &cancel)
            .unwrap_err()
            .contains("annulée")
    );
    // Reject indices greater than 65535.
    let rom = driver_rom(Driver::VBlank, 70000);
    assert!(select(&rom, SELECTOR, &Cancellation::default()).is_err());
}

/// Minimal ROM containing an ARM self-branch at entry.
fn spin_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 192];
    put32(&mut rom, 0, 0xEAFF_FFFE);
    rom
}

#[test]
fn malformed_roms_never_panic() {
    let mut seed = 0x1234_5678_9ABC_DEF0u64;
    let base = driver_rom(Driver::VBlank, 1);
    for round in 0..60 {
        let mut rom = base.clone();
        for _ in 0..(8 + round * 4) {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let i = (seed as usize >> 8) % rom.len();
            rom[i] = seed as u8;
        }
        let r = std::panic::catch_unwind(|| {
            let mut g = Gba::new(&rom);
            for _ in 0..300_000 {
                if g.step().is_err() {
                    break;
                }
            }
        });
        assert!(r.is_ok(), "panique au tour {round}");
    }
}

// Synthetic MP2K drivers with realistic Thumb initialization.

/// Selector offset, identified by the m4aSongNumStart signature.
pub(crate) const SELECTOR: usize = 0x400;
const SONG_VAR: usize = 0x500;

#[derive(Clone, Copy)]
pub(crate) enum Driver {
    /// VBlank IRQ: two VBlankIntrWait calls, then busy-wait on the counter.
    VBlank,
    /// Timer 1 IRQ: repeat SWI Halt until the counter reaches its target.
    Timer,
}

/// Assembleur Thumb minimal (adresses ROM absolues).
struct Thumb {
    base: usize,
    code: Vec<u16>,
}
impl Thumb {
    fn at(&self) -> usize {
        self.base + 2 * self.code.len()
    }
    fn op(&mut self, h: u16) -> &mut Self {
        self.code.push(h);
        self
    }
    /// LDR rd,[pc,#..] loads a literal at ROM offset lit.
    fn lit(&mut self, rd: u16, lit: usize) -> &mut Self {
        let pc = (self.at() + 4) & !3;
        assert!(lit >= pc && (lit - pc).is_multiple_of(4) && (lit - pc) / 4 < 256);
        self.op(0x4800 | rd << 8 | ((lit - pc) / 4) as u16)
    }
    fn bcond(&mut self, c: u16, target: usize) -> &mut Self {
        let off = (target as i64 - (self.at() as i64 + 4)) / 2;
        assert!((-128..128).contains(&off));
        self.op(0xD000 | c << 8 | (off as u8) as u16)
    }
    fn bl(&mut self, target: usize) -> &mut Self {
        let off = (target as i64 - (self.at() as i64 + 4)) / 2;
        self.op(0xF000 | ((off >> 11) as u16 & 0x7FF));
        self.op(0xF800 | (off as u16 & 0x7FF))
    }
}

fn put32(rom: &mut [u8], at: usize, v: u32) {
    rom[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// Synthetic ROM with header, ARM startup, stacks and IRQ handler copied into IWRAM. Thumb
/// initialization sets audio registers, timer and DMA, exercises BIOS services and interrupts, then
/// calls the selector with an index derived from the song variable and BIOS results.
pub(crate) fn driver_rom(kind: Driver, song: u32) -> Vec<u8> {
    let mut rom = vec![0u8; 0x900];
    put32(&mut rom, 0, 0xEA00_002E); // B 0xC0
    rom[0xA0..0xAC].copy_from_slice(b"OSYN SYNTH\0\0");
    rom[0xAC..0xB0].copy_from_slice(b"ZOSY");
    rom[0xB2] = 0x96;
    // crt0 ARM.
    let crt0 = [
        0xE3A0_0012, // mov r0,#0x12
        0xE129_F000, // msr cpsr_fc,r0
        0xE59F_D0F0, // ldr sp,=0x03007FA0
        0xE3A0_001F, // mov r0,#0x1F
        0xE129_F000, // msr cpsr_fc,r0
        0xE59F_D0E8, // ldr sp,=0x03007F00
        0xE59F_00E8, // ldr r0,=0x08000200
        0xE3A0_1403, // mov r1,#0x03000000
        0xE59F_20E4, // ldr r2,=0x04000012
        0xEF0B_0000, // swi CpuSet
        0xE3A0_0403, // mov r0,#0x03000000
        0xE59F_10DC, // ldr r1,=0x03007FFC
        0xE581_0000, // str r0,[r1]
        0xE59F_00D8, // ldr r0,=main|1
        0xE12F_FF10, // bx r0
    ];
    for (i, w) in crt0.iter().enumerate() {
        put32(&mut rom, 0xC0 + 4 * i, *w);
    }
    for (i, w) in [
        0x0300_7FA0u32,
        0x0300_7F00,
        0x0800_0200,
        0x0400_0012,
        0x0300_7FFC,
        0x0800_0301,
    ]
    .iter()
    .enumerate()
    {
        put32(&mut rom, 0x1C0 + 4 * i, *w);
    }
    // ARM IRQ handler copied into IWRAM.
    let irq = [
        0xE3A0_C301, // mov r12,#0x04000000
        0xE28C_3C02, // add r3,r12,#0x200
        0xE1D3_20B2, // ldrh r2,[r3,#2]  IF
        0xE1D3_10B0, // ldrh r1,[r3]     IE
        0xE001_1002, // and r1,r1,r2
        0xE1C3_10B2, // strh r1,[r3,#2]  acquittement
        0xE59F_0024, // ldr r0,=0x03007FF8
        0xE1D0_30B0, // ldrh r3,[r0]
        0xE183_3001, // orr r3,r3,r1
        0xE1C0_30B0, // strh r3,[r0]     indicateur BIOS
        0xE59F_0010, // ldr r0,=0x03000100
        0xE590_1000, // ldr r1,[r0]
        0xE281_1001, // add r1,r1,#1
        0xE580_1000, // str r1,[r0]      compteur de trames
        0xE12F_FF1E, // bx lr
        0,
        0x0300_0100,
        0x0300_7FF8,
    ];
    for (i, w) in irq.iter().enumerate() {
        put32(&mut rom, 0x200 + 4 * i, *w);
    }
    // Thumb literals at 0x3C0.
    let lits: [u32; 12] = [
        0x0000_A90E,                   // 0x3C0 SOUNDCNT_H
        0x0080_FB2B,                   // 0x3C4 TM0CNT (reload + enable)
        0x0200_0000,                   // 0x3C8 tampon PCM
        0x0400_00A0,                   // 0x3CC FIFO A
        0xB600_0004,                   // 0x3D0 DMA1CNT
        0x0800_0880,                   // 0x3D4 zero word (CpuFastSet source)
        0x0100_0020,                   // 0x3D8 CpuFastSet : remplissage, 32 mots
        0x0800_0860,                   // 0x3DC LZ77 data
        0x0300_0100,                   // 0x3E0 compteur de trames
        0x0800_0000 + SONG_VAR as u32, // 0x3E4 variable de morceau
        0x0403_0201,                   // 0x3E8 expected LZ77 result
        0x00C1_C000,                   // 0x3EC TM1CNT : reload 0xC000, /64, IRQ, actif
    ];
    for (i, w) in lits.iter().enumerate() {
        put32(&mut rom, 0x3C0 + 4 * i, *w);
    }
    let mut t = Thumb {
        base: 0x300,
        code: vec![],
    };
    t.op(0x2404).op(0x0624); // r4 = 0x04000000
    // SOUNDCNT_X = 0x80, SOUNDCNT_H.
    t.op(0x2084).op(0x1900); // r0 = r4 + 0x84
    t.op(0x2180).op(0x8001); // strh r1,[r0]
    t.op(0x3802); // r0 -= 2
    t.lit(1, 0x3C0).op(0x8001);
    // Timer 0 sample frequency: 32-bit store to TM0CNT.
    t.op(0x2001).op(0x0200).op(0x1900); // r0 = 0x100 + r4
    t.lit(1, 0x3C4).op(0x6001);
    // DMA1 to FIFO A, special trigger.
    t.op(0x20BC).op(0x1900); // r0 = r4 + 0xBC
    t.lit(1, 0x3C8).op(0x6001); // SAD
    t.lit(1, 0x3CC).op(0x6041); // DAD
    t.lit(1, 0x3D0).op(0x6081); // CNT
    // Div(-100, 7) → r5 = -14 ; Sqrt(49) → r6 = 7.
    t.op(0x2064).op(0x4240).op(0x2107).op(0xDF06).op(0x1C05); // neg r0,r0 ; mov r5,r0
    t.op(0x2031).op(0xDF08).op(0x1C06);
    // CpuFastSet fills 0x02000000 with zeroes.
    t.lit(0, 0x3D4).lit(1, 0x3C8).lit(2, 0x3D8).op(0xDF0C);
    // LZ77 output at 0x02000100; expected word in r7.
    t.lit(0, 0x3DC).lit(1, 0x3C8).op(0x3101 + 0xFF - 1); // add r1,#0xFF
    t.op(0x3101).op(0xDF11);
    t.lit(1, 0x3C8).op(0x3180).op(0x3180); // r1 = 0x02000100
    t.op(0x684F); // ldr r7,[r1,#4]
    t.lit(1, 0x3E8).op(0x1A7F); // r7 = r7 - r1
    match kind {
        Driver::VBlank => {
            // DISPSTAT |= VBlank IRQ ; IE = VBlank ; IME = 1.
            t.op(0x2108).op(0x80A1); // strh r1,[r4,#4]
            t.op(0x2001).op(0x0240).op(0x1900); // r0 = 0x200 + r4
            t.op(0x2101).op(0x8001).op(0x8101); // IE ; IME (r0+8)
            // Two VBlankIntrWait calls.
            t.op(0xDF05).op(0xDF05);
            // Busy-wait for up to five frames.
            let wait = t.at();
            t.lit(0, 0x3E0).op(0x6800).op(0x2805);
            t.bcond(0xB, wait);
        }
        Driver::Timer => {
            // Timer 1 with IRQ; IE enables timer 1 and IME is one.
            t.op(0x2001).op(0x0200).op(0x1900).op(0x3004); // r0 = r4 + 0x104
            t.lit(1, 0x3EC).op(0x6001);
            t.op(0x2001).op(0x0240).op(0x1900); // r0 = r4 + 0x200
            t.op(0x2110).op(0x8001).op(0x2101).op(0x8101);
            // Halt until three overflows occur.
            let wait = t.at();
            t.op(0xDF02);
            t.lit(0, 0x3E0).op(0x6800).op(0x2803);
            t.bcond(0xB, wait);
        }
    }
    // Index = morceau + (Div + 14) + (Sqrt - 7) + (LZ77 - attendu).
    t.lit(0, 0x3E4).op(0x6800);
    t.op(0x1940).op(0x300E); // + r5 ; + 14
    t.op(0x1980).op(0x3807); // + r6 ; - 7
    t.op(0x19C0); // + r7
    t.bl(SELECTOR);
    t.op(0xE7FE);
    assert!(t.at() <= 0x3C0, "code Thumb trop long : {:x}", t.at());
    for (i, h) in t.code.iter().enumerate() {
        rom[0x300 + 2 * i..0x302 + 2 * i].copy_from_slice(&h.to_le_bytes());
    }
    // MP2K selector with SIG1 and a three-song table.
    let sig = [
        0, 0xb5, 0, 4, 7, 0x4a, 8, 0x49, 0x40, 0x0b, 0x40, 0x18, 0x83, 0x88, 0x59, 0, 0xc9, 0x18,
        0x89, 0, 0x89, 0x18, 0x0a, 0x68, 1, 0x68, 0x10, 0x1c, 0, 0xf0,
    ];
    rom[SELECTOR..SELECTOR + sig.len()].copy_from_slice(&sig);
    put32(&mut rom, SELECTOR + 40, 0x0800_0700);
    put32(&mut rom, SONG_VAR, song);
    for (i, pitch) in [60u8, 67, 72].iter().enumerate() {
        let header = 0x780 + 0x10 * i;
        let seq = 0x800 + 0x18 * i;
        put32(&mut rom, 0x700 + 8 * i, 0x0800_0000 + header as u32);
        rom[header] = 1;
        put32(&mut rom, header + 4, 0x0800_0740);
        put32(&mut rom, header + 8, 0x0800_0000 + seq as u32);
        rom[seq..seq + 8].copy_from_slice(&[0xbb, 60, 0xe7, *pitch, 90, 0x98, 0xb1, 0]);
    }
    put32(&mut rom, 0x718, u32::MAX);
    rom[0x860..0x86B].copy_from_slice(&[0x10, 8, 0, 0, 0x08, 1, 2, 3, 4, 0x10, 0x03]);
    rom
}

impl Gba {
    fn bus_rom_patch(&mut self, at: usize, bytes: &[u8]) {
        self.bus.patch_rom(at, bytes);
    }
}

#[test]
fn synthetic_drivers_reach_selector_with_patched_song() {
    for kind in [Driver::VBlank, Driver::Timer] {
        for song in 0..3 {
            let rom = driver_rom(kind, song);
            assert_eq!(crate::mp2k::table(&rom), Ok((0x700, SELECTOR)));
            assert_eq!(
                select(&rom, SELECTOR, &Cancellation::default()),
                Ok(song as usize)
            );
        }
    }
}

#[test]
fn end_to_end_minigsf_conversion_uses_rust_selector() {
    use crate::tests::{Scratch, notes, psf};
    let scratch = Scratch::new();
    for (name, kind) in [("vblank", Driver::VBlank), ("timer", Driver::Timer)] {
        let library = format!("{name}.gsflib");
        std::fs::write(scratch.0.join(&library), psf(0, &driver_rom(kind, 0), "")).unwrap();
        for (song, pitch) in [(0u32, 60u8), (1, 67), (2, 72)] {
            let mini = psf(
                SONG_VAR as u32,
                &song.to_le_bytes(),
                &format!("_lib={library}"),
            );
            let midi = crate::convert(
                &scratch.0.join(format!("{name}-{song}.minigsf")),
                &mini,
                crate::Options {
                    song: None,
                    seconds: Some(1),
                },
            )
            .unwrap();
            assert_eq!(notes(&midi), [pitch]);
        }
    }
}

#[test]
fn internal_work_budget_and_cancel_cover_memory_operations() {
    let mut machine = Gba::new(&[0; 192]);
    machine.work_remaining = 1;
    machine.mem_load8(0x0200_0000).unwrap();
    assert!(
        machine
            .mem_load8(0x0200_0000)
            .unwrap_err()
            .to_lowercase()
            .contains("budget")
    );
    machine.work_remaining = 4097;
    machine.cancel.cancel();
    assert!(
        machine
            .mem_store8(0x0200_0000, 0)
            .unwrap_err()
            .contains("annulée")
    );
}

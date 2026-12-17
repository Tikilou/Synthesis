// SPDX-License-Identifier: MIT
//! The network that writes the melodies, trained on the pieces of our teacher (`training/`). It is told where it is
//! (beat, bar, section, style, the chord of this bar and of the next) and what it wrote last; a GRU keeps the memory;
//! one head scores the pitches, a second one, which also sees the pitch chosen, scores the lengths.
//! A piece is 32 bars in the form A A' B A'. As for the teacher, the first six bars of A' and of the last A are A's.

use std::sync::OnceLock;

use crate::arrange::{Chord, KINDS};
use crate::dice::Dice;
use crate::music::{BAR, DURATIONS};
use crate::network_data::{E, EP, INPUTS, LOW, MODES, PITCHES, STYLES};

pub use crate::network_data::HIDDEN;

pub const STYLE_COUNT: usize = STYLES.len();
pub const INPUT_COUNT: usize = INPUTS.len();
const SECTION_BARS: usize = 8;
const SECTIONS: usize = 4;
/// Bars of the pieces it writes.
pub const PIECE_BARS: usize = SECTIONS * SECTION_BARS;
/// The bars of A that A' and the last A repeat.
const REPEATED: usize = 6;
const DEGREES: usize = 12;
/// Which inputs are the style (it can be a mix) and the root of the chord.
const MODE_INPUT: usize = 5;
const ROOT_INPUT: usize = 6;

static FILE: &[u8] = include_bytes!("network.bin");

/// A table of weights, row after row.
struct Grid {
    cells: Vec<f32>,
    width: usize,
}

impl Grid {
    fn row(&self, i: usize) -> &[f32] {
        &self.cells[i * self.width..(i + 1) * self.width]
    }
}

struct Linear {
    grid: Grid,
    bias: Vec<f32>,
}

impl Linear {
    fn apply<const N: usize>(&self, x: &[f32]) -> [f32; N] {
        std::array::from_fn(|r| {
            self.bias[r]
                + self
                    .grid
                    .row(r)
                    .iter()
                    .zip(x)
                    .map(|(w, v)| w * v)
                    .sum::<f32>()
        })
    }
}

struct Weights {
    /// One table per input; their rows are added up.
    inputs: Vec<Grid>,
    /// What the length head is told of the pitch chosen.
    chosen: Grid,
    /// Both gates and the new memory, from the inputs and from the old memory.
    enter: Linear,
    recall: Linear,
    pitch: Linear,
    degree: Linear,
    length: Linear,
}

/// What is left to read of the file: for each table a scale per row, then its rows in int8.
struct Unread(&'static [u8]);

impl Unread {
    fn take(&mut self, n: usize) -> &'static [u8] {
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        head
    }

    fn floats(&mut self, n: usize) -> Vec<f32> {
        self.take(n * 4)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect()
    }

    fn grid(&mut self, rows: usize, width: usize) -> Grid {
        let scales = self.floats(rows);
        let bytes = self.take(rows * width);
        let cells = bytes
            .chunks_exact(width)
            .zip(scales)
            .flat_map(|(row, s)| row.iter().map(move |&b| f32::from(b as i8) * s))
            .collect();
        Grid { cells, width }
    }

    fn linear(&mut self, rows: usize, width: usize) -> Linear {
        Linear {
            grid: self.grid(rows, width),
            bias: self.floats(rows),
        }
    }
}

fn weights() -> &'static Weights {
    static W: OnceLock<Weights> = OnceLock::new();
    W.get_or_init(|| {
        let mut f = Unread(FILE);
        let w = Weights {
            inputs: INPUTS.iter().map(|&n| f.grid(n, E)).collect(),
            chosen: f.grid(PITCHES, EP),
            enter: f.linear(3 * HIDDEN, E),
            recall: f.linear(3 * HIDDEN, HIDDEN),
            pitch: f.linear(PITCHES, HIDDEN),
            degree: f.linear(DEGREES, HIDDEN),
            length: f.linear(DURATIONS.len(), HIDDEN + EP),
        };
        assert!(f.0.is_empty(), "network.bin does not match the network");
        w
    })
}

/// Where pitch token `token` (0 = rest) stands above `root`; 12 for a rest or no note yet.
fn degree_of(token: usize, root: usize) -> usize {
    if token == 0 || token >= PITCHES {
        return DEGREES;
    }
    (token as i32 - 1 + i32::from(LOW) - root as i32).rem_euclid(12) as usize
}

fn logistic(v: f32) -> f32 {
    1.0 / (1.0 + (-v).exp())
}

/// The memory of the network.
pub struct Brain {
    pub memory: [f32; HIDDEN],
}

impl Default for Brain {
    fn default() -> Self {
        Self {
            memory: [0.0; HIDDEN],
        }
    }
}

impl Brain {
    /// Takes in one step and scores the pitch tokens. `modes` replaces the style input: modes and their shares.
    pub fn listen(
        &mut self,
        inputs: &[usize; INPUT_COUNT],
        modes: &[(usize, f32)],
    ) -> [f32; PITCHES] {
        let w = weights();
        let mut x = [0.0f32; E];
        for (i, table) in w.inputs.iter().enumerate() {
            let one = [(inputs[i], 1.0)];
            for &(row, share) in if i == MODE_INPUT { modes } else { &one } {
                for (v, cell) in x.iter_mut().zip(table.row(row)) {
                    *v += share * cell;
                }
            }
        }
        // the GRU as PyTorch defines it: reset gate, update gate, candidate
        let seen: [f32; 3 * HIDDEN] = w.enter.apply(&x);
        let known: [f32; 3 * HIDDEN] = w.recall.apply(&self.memory);
        for (i, held) in self.memory.iter_mut().enumerate() {
            let reset = logistic(seen[i] + known[i]);
            let keep = logistic(seen[HIDDEN + i] + known[HIDDEN + i]);
            let fresh = (seen[2 * HIDDEN + i] + reset * known[2 * HIDDEN + i]).tanh();
            *held = fresh + keep * (*held - fresh);
        }
        let mut scores: [f32; PITCHES] = w.pitch.apply(&self.memory);
        let by_degree: [f32; DEGREES] = w.degree.apply(&self.memory);
        for (token, score) in scores.iter_mut().enumerate().skip(1) {
            *score += by_degree[degree_of(token, inputs[ROOT_INPUT])];
        }
        scores
    }

    /// Scores the lengths for pitch token `token`; after [`Brain::listen`].
    pub fn lengths(&self, token: usize) -> [f32; DURATIONS.len()] {
        let w = weights();
        let mut input = [0.0f32; HIDDEN + EP];
        input[..HIDDEN].copy_from_slice(&self.memory);
        input[HIDDEN..].copy_from_slice(w.chosen.row(token));
        w.length.apply(&input)
    }
}

/// Picks an entry with probability softmax(scores / temperature) among the allowed ones: the highest score once
/// Gumbel noise is added to each.
fn draw(
    scores: &[f32],
    temperature: f32,
    allowed: impl Fn(usize) -> bool,
    dice: &mut Dice,
) -> usize {
    scores
        .iter()
        .enumerate()
        .filter(|(i, _)| allowed(*i))
        .map(|(i, s)| (i, s / temperature - (-dice.unit().ln()).ln()))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0, |best| best.0)
}

/// What to ask for.
#[derive(Debug, Clone, Copy)]
pub struct Order {
    /// Main style: its chords and its swing.
    pub style: usize,
    /// A second style and its share, 0..1.
    pub blend: Option<(usize, f32)>,
    pub temperature: f32,
    pub seed: u32,
    /// The mode to write in, to go on from another piece; the seed picks one otherwise.
    pub mode: Option<usize>,
}

/// A note or a rest: semitones around the tonic, and sixteenths.
pub type Written = (Option<i8>, u8);

/// 32 bars in C: the chords, then the notes of A, A', B and the last A.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// The mode it is written in: scale and chord progressions.
    pub mode: usize,
    pub bpm: u16,
    pub swing: u8,
    pub chords: Vec<Chord>,
    pub sections: [Vec<Written>; SECTIONS],
    /// The memory of the network after each of these notes, each value in -127..127: the help shows it.
    pub memory: [Vec<[i8; HIDDEN]>; SECTIONS],
}

fn chord((root, kind): (u8, u8)) -> Chord {
    Chord {
        root,
        kind: KINDS[usize::from(kind)],
    }
}

fn kind_index(c: Chord) -> usize {
    KINDS.iter().position(|k| *k == c.kind).unwrap_or(0)
}

/// What the network is told before the note at `beat` of bar `whole`; `last` is the token and length it wrote before.
fn inputs(
    chords: &[Chord],
    whole: usize,
    beat: usize,
    last: Option<(usize, usize)>,
) -> [usize; INPUT_COUNT] {
    let (now, next) = (chords[whole], chords[(whole + 1).min(chords.len() - 1)]);
    let (token, length) = last.unwrap_or((PITCHES, DURATIONS.len()));
    let root = usize::from(now.root % 12);
    [
        token,
        length,
        beat,
        whole % SECTION_BARS,
        whole / SECTION_BARS,
        0, // the style, given as a mix
        root,
        kind_index(now),
        usize::from(next.root % 12),
        kind_index(next),
        degree_of(token, root),
    ]
}

/// The last sounding note moves to the nearest tonic.
fn come_home(notes: &mut [Written]) {
    if let Some(p) = notes.iter_mut().rev().find_map(|n| n.0.as_mut()) {
        let v = i32::from(*p);
        let down = v - v.rem_euclid(12);
        let nearest = if v - down <= 6 { down } else { down + 12 };
        *p = nearest.clamp(i32::from(LOW), i32::from(LOW) + PITCHES as i32 - 2) as i8;
    }
}

pub fn compose(order: &Order) -> Piece {
    compose_sections(order, SECTIONS)
}

/// The same piece, but only its first `count` sections: the others stay empty.
pub fn compose_sections(order: &Order, count: usize) -> Piece {
    let mut dice = Dice::new(u64::from(order.seed));
    let style = &STYLES[order.style % STYLE_COUNT];
    let drawn = style.first_mode + dice.below(style.modes);
    let mode = order.mode.unwrap_or(drawn);
    let mut modes = vec![(mode, 1.0)];
    let mut bpm =
        f32::from(style.bpm.0) + dice.below(usize::from(style.bpm.1 - style.bpm.0) + 1) as f32;
    if let Some((other, share)) = order.blend {
        let second = &STYLES[other % STYLE_COUNT];
        let share = share.clamp(0.0, 1.0);
        modes = vec![
            (mode, 1.0 - share),
            (second.first_mode + dice.below(second.modes), share),
        ];
        bpm += (f32::from(second.bpm.0 + second.bpm.1) / 2.0 - bpm) * share;
    }

    let data = &MODES[mode];
    let a: [(u8, u8); SECTION_BARS] = data.a[dice.below(data.a.len())];
    let b: [(u8, u8); SECTION_BARS] = data.b[dice.below(data.b.len())];
    // the version of A that comes home
    let mut home = a;
    home[6] = if a[6] != data.tonic { a[6] } else { a[5] };
    home[7] = data.tonic;
    let chords: Vec<Chord> = [a, home, b, home]
        .into_iter()
        .flatten()
        .map(chord)
        .collect();

    let melody = order.temperature.max(0.05);
    // however bold the melody, the rhythm stays within what the teacher writes
    let rhythm = melody.min(1.0);
    let mut brain = Brain::default();
    let mut last = None;
    let mut sections: [Vec<Written>; SECTIONS] = Default::default();
    let mut memory: [Vec<[i8; HIDDEN]>; SECTIONS] = Default::default();
    let mut first_a: Vec<(usize, usize)> = Vec::new();
    for (section, (notes, kept)) in sections.iter_mut().zip(&mut memory).enumerate().take(count) {
        let mut repeats = first_a.clone().into_iter();
        for bar in 0..SECTION_BARS {
            let mut beat = 0;
            while beat < BAR {
                let scores = brain.listen(
                    &inputs(&chords, section * SECTION_BARS + bar, beat, last),
                    &modes,
                );
                // A' and the last A read the first bars of A instead of writing them
                let copied = (section == 1 || section == 3) && bar < REPEATED;
                let (token, length) =
                    copied.then(|| repeats.next()).flatten().unwrap_or_else(|| {
                        let token = draw(&scores, melody, |_| true, &mut dice);
                        let fits = |d: usize| beat + usize::from(DURATIONS[d]) <= BAR;
                        (token, draw(&brain.lengths(token), rhythm, fits, &mut dice))
                    });
                last = Some((token, length));
                if section == 0 {
                    first_a.push((token, length));
                }
                let semitones = (token > 0).then(|| (token as i32 - 1 + i32::from(LOW)) as i8);
                notes.push((semitones, DURATIONS[length]));
                kept.push(brain.memory.map(|v| (v.clamp(-1.0, 1.0) * 127.0) as i8));
                beat += usize::from(DURATIONS[length]);
            }
        }
        if section == 1 || section == 3 {
            come_home(notes);
        }
    }
    Piece {
        mode,
        bpm: bpm.round() as u16,
        swing: style.swing,
        chords,
        sections,
        memory,
    }
}

// SPDX-License-Identifier: MIT
//! Several pieces are written for each one asked for, and the best is kept: the one whose strong notes sit on the
//! chords, whose bars come back, which neither leaps about nor falls silent.

use crate::arrange::Chord;
use crate::music::BAR;
use crate::network::{self, Order, Piece, Written};

/// How many pieces are written for one that is kept (about 0.1 s each on one core of the device).
pub const CANDIDATES: u32 = 6;

/// Higher is better. `chords` are those of the eight bars of `notes`.
fn section_worth(notes: &[Written], chords: &[Chord]) -> f32 {
    let mut at = 0;
    let (mut strong, mut held, mut moves, mut far, mut same, mut rest) = (0, 0, 0, 0, 0, 0);
    let mut rhythms: [Vec<(bool, u8)>; 8] = Default::default();
    let mut last = None;
    for &(pitch, len) in notes {
        let bar = (at / BAR).min(7);
        rhythms[bar].push((pitch.is_some(), len));
        match pitch {
            None => rest += usize::from(len),
            Some(p) => {
                if at % 8 == 0 || len >= 6 {
                    strong += 1;
                    held += i32::from(chords[bar].holds((60 + i32::from(p)) as u8));
                }
                if let Some(before) = last {
                    moves += 1;
                    far += i32::from(p.abs_diff(before) > 7);
                    same += i32::from(p == before);
                }
                last = Some(p);
            }
        }
        at += usize::from(len);
    }
    let share = |n: i32, of: i32| n as f32 / of.max(1) as f32;
    // rhythms heard again two or four bars later
    let back = (0..8)
        .flat_map(|b| [b + 2, b + 4].map(|c| (b, c)))
        .filter(|&(b, c)| c < 8 && rhythms[b] == rhythms[c])
        .count();
    let silent = rhythms.iter().filter(|r| r.iter().all(|n| !n.0)).count();
    let resting = rest as f32 / (8 * BAR) as f32;
    6.0 * share(held, strong) + 2.5 * (back as f32 / 4.0).min(1.0)
        - 4.0 * (share(far, moves) - 0.05).max(0.0)
        - 3.0 * (share(same, moves) - 0.3).max(0.0)
        - 4.0 * (resting - 0.3).max(0.0)
        - 1.5 * silent as f32
}

/// A, B and the version of A that comes home each count; the copies do not count twice.
pub fn worth(piece: &Piece) -> f32 {
    [0, 2, 3]
        .iter()
        .map(|&s| section_worth(&piece.sections[s], &piece.chords[s * 8..(s + 1) * 8]))
        .sum()
}

/// The best of [`CANDIDATES`] pieces, written side by side; the same order always gives the same one.
pub fn compose(order: &Order) -> Piece {
    let write = |i: u32| {
        network::compose(&Order {
            seed: order.seed.wrapping_add(i.wrapping_mul(0x9E37_79B9)),
            ..*order
        })
    };
    let pieces: Vec<Piece> = std::thread::scope(|scope| {
        let others: Vec<_> = (1..CANDIDATES)
            .map(|i| scope.spawn(move || write(i)))
            .collect();
        let first = write(0);
        // a thread that failed only leaves one piece fewer to choose from
        std::iter::once(first)
            .chain(others.into_iter().filter_map(|t| t.join().ok()))
            .collect()
    });
    let mut best = 0;
    let mut high = f32::MIN;
    for (i, piece) in pieces.iter().enumerate() {
        let score = worth(piece);
        if score > high {
            (best, high) = (i, score);
        }
    }
    pieces.into_iter().nth(best).unwrap_or_else(|| write(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::STYLE_COUNT;

    #[test]
    fn the_piece_kept_is_never_worse_than_the_first_and_is_the_same_each_time() {
        let mut gained = 0.0;
        for style in 0..STYLE_COUNT {
            let order = Order {
                style,
                blend: None,
                temperature: 0.95,
                seed: 40 + style as u32,
                mode: None,
            };
            let kept = compose(&order);
            assert_eq!(kept, compose(&order));
            let gain = worth(&kept) - worth(&network::compose(&order));
            assert!(gain >= 0.0);
            gained += gain;
        }
        assert!(gained > 0.0);
    }
}

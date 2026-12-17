// SPDX-License-Identifier: MIT
//! The melody network of ZeroAIComposer and the band that plays under it: pure computation, no sound and no files.
pub mod arrange;
pub mod choose;
pub mod colour;
pub mod conductor;
pub mod dice;
pub mod midi;
pub mod music;
pub mod network;
// written by training/export.py, and left as it writes it
#[rustfmt::skip]
mod network_data;
pub mod settings;
pub mod song;

/// A piece written for `settings` and `seed`, as its title and a Standard MIDI file. The same two always give the same
/// file. This takes a second or so: the network writes several candidates and keeps the best.
pub fn generate(settings: &settings::Settings, seed: u64) -> (String, Vec<u8>) {
    let tune = song::compose(settings, seed);
    (tune.title.clone(), midi::smf(&tune))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_always_gives_the_same_file() {
        let s = settings::Settings {
            style: 7,
            form: music::Form::Long,
            ..Default::default()
        };
        let (title, a) = generate(&s, 5);
        assert_eq!(title, "Jazz");
        assert_eq!((title, a.clone()), generate(&s, 5));
        assert_ne!(a, generate(&s, 6).1);
    }
}

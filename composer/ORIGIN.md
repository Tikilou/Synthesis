# Origin of the composer crate

The melody network and the band that plays under it come from ZeroAIComposer
(<https://github.com/sukoshi1507/zeroaicomposer>, MIT, same author), crate `zeroaicomposer-core`.
This crate keeps its files as they are, except:

- `colour.rs` keeps only `ripples` and `shine` (what the arranger decides). The drum and pad voices, the echoes and the
  console sound chips belong to the sound engine of that application and are left out: Synthesis plays through FluidSynth.
- `midi.rs` is the Standard MIDI writer of its `export::midi`, without the text event that holds the piece for that
  application's own files.
- `lib.rs` and `Cargo.toml` are new; `settings.rs` tests use the standard library instead of `tempfile`.

`src/network.bin` holds the weights of the network (int8, one scale per row), written by `training/export.py` of the
upstream repository together with `src/network_data.rs`. It was trained, on another machine, on freely licensed
pieces; the training scripts are upstream. `network.rs` refuses a `network.bin` whose size does not match
`network_data.rs`.

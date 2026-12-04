# retro-midi

The independent Rust library converts supported retro music files into
Standard MIDI Files (SMF). It does not depend on GTK4, ALSA or Vulkan, and
does not render PCM audio. It can be used without the Synthesis application.

## Offline conversion

From the workspace root, with the locked Rust dependencies available:

```sh
cargo run --locked -p retro-midi --example transcribe -- input.spc output.mid 60
cargo run --locked -p retro-midi --example transcribe -- input.nsf output.mid 60 2
```

The final optional argument selects a one-based subsong; without it the
file's designated initial song is used. The duration argument is in seconds
(1 to 300). The example creates a new file and refuses to overwrite it.
A miniGSF may require its companion library files, which must be supplied
locally alongside the source as required by the format.

## Library API

A consumer can depend on the local crate with a Cargo path dependency.
The crate shares the workspace edition and version and is not published
separately to crates.io. The public API includes:

- `Format::from_path` and `info` for identification and subsong metadata.
- `read_file` for bounded input.
- `convert` and `convert_cancelled` for conversion with `Options`.
- `Cancellation` for cooperative cancellation.
- `cache_key` for conversion cache identity.

```rust
use std::path::Path;
use retro_midi::{Options, convert, read_file};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = Path::new("input.spc");
    let bytes = read_file(source)?;
    let midi = convert(source, &bytes, Options {
        song: None,
        seconds: Some(60),
    })?;
    let mut output = std::fs::OpenOptions::new()
        .write(true).create_new(true).open("output.mid")?;
    std::io::Write::write_all(&mut output, &midi)?;
    Ok(())
}
```

The input and output limits are 64 MiB and 32 MiB respectively. Conversion
can fail for invalid files, unsupported drivers or chips, or resource
limits. NSF version 1, NSFe, GBS, SPC, VGM/VGZ and recognized MP2K-based
GSF/miniGSF are supported experimentally. Conversion reconstructs MIDI
events; it is not lossless audio reproduction. The API is experimental.

Run `cargo test --locked -p retro-midi` from the workspace. See the
workspace's [license notices](../THIRD-PARTY.md) and the component licenses
in `backend/` before redistributing this crate.

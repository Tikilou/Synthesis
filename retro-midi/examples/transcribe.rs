// SPDX-License-Identifier: AGPL-3.0-only
//! Local offline diagnostic: convert a file to SMF without opening the UI.
use std::path::Path;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().collect();
    if !(4..=5).contains(&args.len()) {
        return Err("Usage: transcribe SOURCE OUTPUT SECONDS [SONG]".into());
    }
    let song = args
        .get(4)
        .map(|s| {
            s.to_str()
                .ok_or("Invalid song")?
                .parse::<u16>()
                .map_err(|_| "Invalid song")
        })
        .transpose()?;
    let path = Path::new(&args[1]);
    let seconds = args[3].to_str().ok_or("Invalid seconds")?.parse::<u16>()?;
    let data = retro_midi::read_file(path)?;
    let midi = retro_midi::convert(
        path,
        &data,
        retro_midi::Options {
            song,
            seconds: Some(seconds),
        },
    )?;
    let out = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&args[2])?;
    std::io::Write::write_all(&mut &out, &midi)?;
    Ok(())
}

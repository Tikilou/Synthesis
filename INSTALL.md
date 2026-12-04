# Installation and usage

Synthesis 2026.12.4 is a Linux proof of concept. The following instructions target Debian 13 (amd64). Other distributions have not been exhaustively tested.

## Dependencies

The workspace uses Rust edition 2024. Install Rust 1.88 or later (for example via rustup). The locked dependency graph requires at least Rust 1.88.

```bash
sudo apt install build-essential pkg-config libgtk-4-dev libasound2-dev \
    libfreetype-dev libfluidsynth3 fontconfig libvulkan1 \
    fluid-soundfont-gm python3
```

GTK 4.10 or later is required. Vulkan effects require a compatible graphics driver. GSF and miniGSF use the integrated Rust selector. No external GBA emulator or compiled helper is required. Only recognized MP2K drivers are supported; unsupported or ambiguous inputs are refused.

## Building

```bash
cargo build --locked --release
./target/release/open-synthesia
```

The workspace disables native C/C++ compilation by build scripts. Install the system development libraries above (in particular FreeType); the system linker remains required.

The initial download of Cargo dependencies may require an internet connection. Once the dependencies are cached, add `--offline` to build without network access. The `./run.sh` script also provides a choice between Release and Debug builds. Set `SYNTHESIS_BUILD_PROFILE=debug` to select Debug without an interactive prompt.

Vulkan shaders are included along with their source files. To regenerate them, install `glslang-tools` and `spirv-tools` and run `./tools/build_shaders.sh`. The shipped shaders were reproduced byte-for-byte with glslangValidator 15.2.0 targeting Vulkan 1.1, without optimization flags.

## Embedded resources

Synthesis embeds its layouts, color palettes, illustrations, translation catalogs, shaders and the Bravura music font (OFL-1.1). All seven rhythm styles are generated directly by Rust code. No resource extraction or download takes place at startup.

Audio synthesis uses 48 kHz and seventh-order interpolation. Local audio synthesis requires a free General MIDI soundfont (FluidR3 GM), installed by the dependency command above. System text fonts provide support for different writing systems. On Debian, additional Noto fonts can be installed as needed:

```bash
sudo apt install fonts-noto-core fonts-noto-cjk
```

The technical identifier `open-synthesia` and existing XDG paths are retained for compatibility with data from earlier installations. Configuration and scores are stored in the user's XDG directories, and caches in XDG_CACHE_HOME. These files are not included in the repository.

## Music and MIDI

Add your own music folders to the library. MIDI, MusicXML and supported retro music files can also be opened directly:

```bash
./target/release/open-synthesia /path/to/song.mid
```

MIDI inputs and outputs can be configured in the settings. Install `alsa-utils` if needed and run `aconnect -l` to list ALSA MIDI ports. Optional video and camera import requires the external `ffmpeg` package. No physical MIDI device is required to build the application or run its standalone tests.

## Local Debian package

```bash
sudo apt install dpkg-dev binutils
cargo fetch --locked
./build-deb.sh release
```

The package and its SHA-256 checksum are generated in `build/deb/`. The package contains the executable with all embedded resources and the original license notices for the locked Rust dependencies. It is intended for local testing. Binary redistribution must also comply with the applicable corresponding source and third-party license obligations.

## AppImage

The bundled x86-64 AppImage is built on Debian 13 Trixie. It embeds GTK4,
FluidSynth, the FluidR3 GM General MIDI
soundfont, fallback fonts, and their application runtime dependencies.
A compatible glibc-based Linux desktop with glibc 2.41 or later, the
basic C/C++ runtime, working graphics drivers and their loader libraries
is required. No separately installed GTK4, FluidSynth or soundfont
is required. Older glibc releases and musl distributions are outside the
supported baseline.

```bash
chmod +x Synthesis-2026.12.4-x86_64.AppImage
./Synthesis-2026.12.4-x86_64.AppImage
```

If FUSE is unavailable, use
`APPIMAGE_EXTRACT_AND_RUN=1 ./Synthesis-2026.12.4-x86_64.AppImage`.

Build on Debian 13 Trixie with the development dependencies above, plus
curl, libglib2.0-bin, libgdk-pixbuf-2.0-bin,
librsvg2-common, fonts-dejavu-core, fonts-dejavu-extra, fonts-dejavu-mono,
adwaita-icon-theme, hicolor-icon-theme, xkb-data, and debian-archive-keyring.
Run `cargo fetch --locked` once if needed, then:

```bash
./build-appimage.sh release
```

The output and corresponding Debian runtime source archive are in
`build/appimage/`. The builder uses isolated signed Debian archive
indices and verifies the hashes of downloaded sources. It rejects a
build base other than Trixie and fails if any exact source version is
unavailable. The initial downloads require network access. See
[RELEASE.md](RELEASE.md) for all release assets.

## Tests

```bash
make check
```

Use `make check` rather than running the application tests against your regular XDG directories. The isolated test runner also supplies a private temporary directory. Run `make check-ui` with `xvfb`, `xauth` and `dbus-run-session` installed to exercise the in-window configuration forms and file pickers. The public tests do not include commercial music collections. They require no external interface resource bundle or commercial software installation. MIDI and audio tests may require the installed system libraries. Some physical device tests are ignored by default.

The local `--mcp` control protocol uses standard input and output, without a network server.

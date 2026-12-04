# Release procedure

Synthesis binary releases are built on Debian 13 Trixie (x86-64).
The Debian package uses the distribution's libraries. The bundled
AppImage targets glibc 2.41 or later with the host's kernel, basic
C/C++ runtime and graphics driver interfaces. It includes the remaining
application runtime and a libre General MIDI soundfont.

## Build locally

Install the build dependencies in INSTALL.md, plus git, dpkg-dev and
binutils. Use Debian 13 Trixie, either natively or in a build container.
Run cargo fetch --locked once if the Cargo cache is empty.

- ./build-deb.sh release builds a Debian package in build/deb/.
- ./build-appimage.sh release builds a bundled AppImage and the matching
  runtime source archive in build/appimage/.
- ./build-release.sh exports the staged Git tree and builds both
  binaries and all corresponding release assets under build/releases/vVERSION/.

The AppImage builder verifies fixed upstream tool digests. It collects the ELF dependency closure and records the exact
Debian package and source versions, including their license notices.
Official Debian archive indices are fetched in a private APT cache,
without changing the host's package manager settings. All corresponding
Debian source files are verified against the signed archive metadata.
The two known deb-multimedia replacements are retrieved directly from
the official archive, without modifying installed packages.

Each binary package includes the original license and copyright notices
from every locked registry crate. The release asset
Synthesis-VERSION-cargo-sources.tar contains the complete registry archives
and a manifest with their Cargo.lock checksums.

The executable hashes are recorded separately in BUILD-INFO.txt; both
packages are built from the same Rust project source tree. Release builds remap
absolute builder paths and check the resulting executables for private paths.

SYNTHESIS_OFFLINE=1 requires the verified tool and source caches and
previously retrieved signed APT indices. Cache paths can be selected
with SYNTHESIS_APPIMAGE_TOOLS_DIR,
SYNTHESIS_DEBIAN_APT_CACHE, SYNTHESIS_APPIMAGE_TARGET_DIR and
CARGO_TARGET_DIR. Build caches are excluded from Git.

The version in Cargo.toml is the release date in Europe/Paris, written
as YYYY.M.D without leading zeros. Both crates inherit this value.
Set it once for a new release, synchronize Cargo.lock and RELEASE-NOTES.md,
and run make check. A public release is immutable; local build timestamps
distinguish multiple development builds on the same day.

Stage and review the intended files before building the release.
Existing release directories are never overwritten.

## Publish a release

Check the exact source tree and release assets, then commit and tag:

```bash
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["workspace"]["package"]["version"])')
release="build/releases/v$version"
python3 tools/check_repository.py
git diff --cached --check
test "$(git write-tree)" = "$(cat "$release/SOURCE-TREE")"
(cd "$release" && sha256sum -c SHA256SUMS)
git commit -m "Synthesis $version release"
git tag -a "v$version" -m "Synthesis $version"
git push origin main
git push origin "v$version"
gh release create "v$version" --verify-tag --title "Synthesis $version" --notes-file RELEASE-NOTES.md "$release"/*
```

Upload all release assets, including the corresponding Cargo and Debian runtime sources.
Do not upload build caches or downloaded build tools. Keep corresponding
source archives available. Third-party notices and licenses are included
in the binary packages.

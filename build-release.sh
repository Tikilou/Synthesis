#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Build all release assets from a single checked Git index snapshot.
set -euo pipefail
umask 022
cd "$(dirname "${BASH_SOURCE[0]}")"
root=$PWD
if [[ "${1:-}" == --help || "${1:-}" == -h ]]; then
  printf 'Usage: ./build-release.sh\nStage all intended source files first. Output: build/releases/vVERSION/\n'
  exit 0
fi
[[ $# == 0 ]] || exit 2
for cmd in git cargo python3 tar gzip sha256sum dpkg-deb; do
  command -v "$cmd" >/dev/null || { echo "Missing tool: $cmd" >&2; exit 1; }
done
git diff --quiet || { echo 'Stage all intended changes first' >&2; exit 1; }
[[ -z "$(git ls-files --others --exclude-standard)" ]] || { echo 'Unexpected untracked files; review them first' >&2; exit 1; }
python3 tools/check_repository.py
git diff --cached --check
tree=$(git write-tree)
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["workspace"]["package"]["version"])')
python3 - "$version" <<'PYVERSION'
import datetime
import sys
version = sys.argv[1]
try:
    year, month, day = map(int, version.split("."))
    datetime.date(year, month, day)
    if year < 2000 or version != f"{year}.{month}.{day}":
        raise ValueError
except ValueError:
    raise SystemExit("Expected a calendar release version YYYY.M.D")
PYVERSION
mkdir -p build/releases
dest="$root/build/releases/v$version"
[[ ! -e "$dest" ]] || { echo "Release directory already exists: $dest" >&2; exit 1; }
work=$(mktemp -d "$root/build/releases/.release.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/assets" "$work/source"
archive="Synthesis-$version-source.tar.gz"
git archive --format=tar --prefix="Synthesis-$version/" "$tree" | gzip -n -9 >"$work/assets/$archive"
tar -xzf "$work/assets/$archive" -C "$work/source"
snapshot="$work/source/Synthesis-$version"
(cd "$snapshot" && python3 tools/check_repository.py)
export CARGO_TARGET_DIR=$(realpath -m "${CARGO_TARGET_DIR:-$root/build/release-target}")
export SYNTHESIS_APPIMAGE_TOOLS_DIR=$(realpath -m "${SYNTHESIS_APPIMAGE_TOOLS_DIR:-$root/build/appimage/tools}")
export SYNTHESIS_DEBIAN_APT_CACHE=$(realpath -m "${SYNTHESIS_DEBIAN_APT_CACHE:-$root/build/appimage/debian-apt}")
export SYNTHESIS_APPIMAGE_TARGET_DIR=$(realpath -m "${SYNTHESIS_APPIMAGE_TARGET_DIR:-$root/build/appimage/target}")
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-1}
export SYNTHESIS_PUBLIC_RELEASE=1
# Remap absolute builder paths before compiling redistributable binaries.
cargo_home=$(realpath -m "${CARGO_HOME:-$HOME/.cargo}")
home_dir=$(realpath -m "$HOME")
release_flags=()
if [[ ${CARGO_ENCODED_RUSTFLAGS+x} ]]; then
  IFS=$'\x1f' read -r -a release_flags <<< "$CARGO_ENCODED_RUSTFLAGS"
else
  read -r -a release_flags <<< "${RUSTFLAGS:-}"
fi
release_flags+=(
  "--remap-path-prefix=$home_dir=/build/home"
  "--remap-path-prefix=$cargo_home=/build/cargo"
  "--remap-path-prefix=$root=/build/project"
  "--remap-path-prefix=$snapshot=/src/synthesis"
  "--remap-path-prefix=$CARGO_TARGET_DIR=/build/native-target"
  "--remap-path-prefix=$SYNTHESIS_APPIMAGE_TARGET_DIR=/build/portable-target"
)
printf -v encoded '%s\x1f' "${release_flags[@]}"
export CARGO_ENCODED_RUSTFLAGS="${encoded%$'\x1f'}"

# Compile and package from the exported tree, not the live working tree.
deb=$(cd "$snapshot" && ./build-deb.sh release)
image=$(cd "$snapshot" && ./build-appimage.sh release)
cp "$deb" "$image" "$work/assets/"
cp "$image.runtime-sources.tar" "$work/assets/Synthesis-$version-appimage-runtime-sources.tar"
cp "$image.runtime-packages.tsv" "$work/assets/RUNTIME-PACKAGES.tsv"
cargo_sources="Synthesis-$version-cargo-sources.tar"
(cd "$snapshot" && python3 tools/collect_cargo_sources.py --archive "$work/assets/$cargo_sources")
mkdir "$work/verify"
dpkg-deb -x "$deb" "$work/verify/deb"
(cd "$work/verify" && "$image" --appimage-extract >/dev/null)
# Both executables are built from the same source tree; record each digest.
binary_sha=$(sha256sum "$work/verify/deb/usr/bin/synthesis" | cut -d' ' -f1)
image_sha=$(sha256sum "$work/verify/squashfs-root/usr/bin/synthesis" | cut -d' ' -f1)
# Check the distributed executables for the builder's absolute paths.
python3 - "$work/verify/deb/usr/bin/synthesis" "$work/verify/squashfs-root/usr/bin/synthesis" "$home_dir" "$cargo_home" "$root" "$CARGO_TARGET_DIR" "$SYNTHESIS_APPIMAGE_TARGET_DIR" <<'PYVERIFY'
import sys
from pathlib import Path
paths = [p.rstrip('/').encode() + b'/' for p in sys.argv[3:] if p != '/']
for name in sys.argv[1:3]:
    if any(prefix in Path(name).read_bytes() for prefix in paths):
        raise SystemExit('Private build path found in release executable')
print('Release executable path audit: PASS')
PYVERIFY
cmp "$work/assets/RUNTIME-PACKAGES.tsv" "$work/verify/squashfs-root/usr/share/doc/synthesis/RUNTIME-PACKAGES.tsv"
test -f "$work/verify/squashfs-root/usr/lib/libgtk-4.so.1"
test -f "$work/verify/squashfs-root/usr/lib/libfluidsynth.so.3"
# Reject any legacy GSF selector or mGBA runtime in either distribution.
python3 - "$work/verify/deb" "$work/verify/squashfs-root" "$work/assets/RUNTIME-PACKAGES.tsv" <<'PYRUNTIME'
from pathlib import Path
import subprocess
import sys
for root in map(Path, sys.argv[1:3]):
    binary = root / "usr/bin/synthesis"
    data = binary.read_bytes()
    if any(token in data for token in (b"libmgba.so", b"retro-gba-selector", b"gba-selector")):
        raise SystemExit("Legacy compiled GSF helper found")
    for path in root.rglob("*"):
        if path.name.startswith("libmgba") or path.name == "gba-selector":
            raise SystemExit(f"Legacy runtime dependency: {path.name}")
    needed = subprocess.check_output(["readelf", "-d", str(binary)], text=True)
    if "libmgba" in needed:
        raise SystemExit("Legacy linked GSF library")
if "mgba" in Path(sys.argv[3]).read_text().lower():
    raise SystemExit("Legacy runtime package found")
print("Standalone Rust GSF runtime: PASS")
PYRUNTIME
if dpkg-deb -f "$deb" Depends | grep -qi 'mgba'; then
    echo 'Legacy package dependency' >&2
    exit 1
fi
test -f "$work/verify/squashfs-root/usr/share/sounds/sf2/FluidR3_GM.sf2"
test ! -e "$work/verify/squashfs-root/usr/share/sounds/sf2/TimGM6mb.sf2"
test -f "$work/verify/squashfs-root/usr/share/doc/synthesis/runtime-licenses/fluid-soundfont-gm/copyright"
cmp /usr/share/sounds/sf2/FluidR3_GM.sf2 "$work/verify/squashfs-root/usr/share/sounds/sf2/FluidR3_GM.sf2"
dpkg-deb -f "$deb" Depends | grep -qw fluid-soundfont-gm
grep -q '^fluid-soundfont-gm' "$work/assets/RUNTIME-PACKAGES.tsv"
# Both package formats must carry identical original dependency notices.
diff -qr "$work/verify/deb/usr/share/doc/synthesis/third-party/cargo" "$work/verify/squashfs-root/usr/share/doc/synthesis/third-party/cargo"
tar -xOf "$work/assets/$cargo_sources" MANIFEST.tsv | cmp - "$work/verify/deb/usr/share/doc/synthesis/third-party/cargo/MANIFEST.tsv"

[[ "$(git write-tree)" == "$tree" ]] && git diff --quiet || { echo 'Sources changed while building' >&2; exit 1; }
printf '%s\n' "$tree" >"$work/assets/SOURCE-TREE"
printf 'Synthesis %s\nSource tree: %s\nDebian binary SHA-256: %s\nAppImage binary SHA-256: %s\nArchitecture: x86-64\nBuild base: Debian 13 Trixie\nAppImage host ABI: glibc 2.41 or later\nBuild completed UTC: %s\n' "$version" "$tree" "$binary_sha" "$image_sha" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" >"$work/assets/BUILD-INFO.txt"
(cd "$work/assets" && sha256sum "$archive" "$(basename "$deb")" "$(basename "$image")" "Synthesis-$version-appimage-runtime-sources.tar" "$cargo_sources" RUNTIME-PACKAGES.tsv SOURCE-TREE BUILD-INFO.txt >SHA256SUMS && sha256sum -c SHA256SUMS)
mv -T "$work/assets" "$dest"
printf 'Release ready: %s\n' "$dest"

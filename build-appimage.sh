#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Build a bundled type-2 AppImage on Debian 13 Trixie.
set -euo pipefail
umask 022
cd "$(dirname "${BASH_SOURCE[0]}")"
root=$PWD
profile=${SYNTHESIS_BUILD_PROFILE:-release}
case "${1:-}" in
  -h|--help) printf 'Usage: ./build-appimage.sh [release|debug]\nOutput: build/appimage/\n'; exit 0 ;;
  release|debug|--release|--debug) profile=${1#--}; shift ;;
esac
[[ $# == 0 && ( "$profile" == release || "$profile" == debug ) ]] || { echo 'Invalid build profile' >&2; exit 2; }
[[ "$(uname -m)" == x86_64 ]] || { echo 'Only the x86-64 AppImage build is qualified' >&2; exit 1; }
. /etc/os-release
[[ "$ID" == debian && "$VERSION_ID" == 13 && "$(getconf GNU_LIBC_VERSION)" == "glibc 2.41" ]] || {
    echo 'Build this AppImage on Debian 13 Trixie (native or container).' >&2; exit 1;
}
for cmd in cargo python3 readelf sha256sum curl glib-compile-schemas; do
  command -v "$cmd" >/dev/null || { echo "Missing tool: $cmd" >&2; exit 1; }
done
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-1}
mkdir -p build/appimage
work=$(mktemp -d "$root/build/appimage/.stage.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
tools=${SYNTHESIS_APPIMAGE_TOOLS_DIR:-$root/build/appimage/tools}
python3 tools/fetch_appimage_tools.py "$tools" >&2
tools=$(realpath "$tools")
# Keep the portable build cache isolated from the native Debian package.
export CARGO_TARGET_DIR="${SYNTHESIS_APPIMAGE_TARGET_DIR:-$root/build/appimage/target}"
opts=(--locked --offline --bin open-synthesia)
[[ "$profile" != release ]] || opts+=(--release)
cargo build "${opts[@]}" --message-format=json-render-diagnostics >"$work/cargo.json"
binary=$(python3 - "$work/cargo.json" <<'PY'
import json,sys
paths=set()
for line in open(sys.argv[1]):
    m=json.loads(line)
    if m.get("reason")=="compiler-message":
        print(m.get("message",{}).get("rendered",""),end="",file=sys.stderr)
    if m.get("reason")=="compiler-artifact" and m.get("target",{}).get("name")=="open-synthesia" and m.get("executable"):
        paths.add(m["executable"])
if len(paths)!=1:
    raise SystemExit("Missing or ambiguous application binary")
print(paths.pop())
PY
)
LC_ALL=C readelf -h "$binary" | grep -q 'Advanced Micro Devices X86-64'
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["workspace"]["package"]["version"])')
if [[ "${SYNTHESIS_PUBLIC_RELEASE:-0}" == 1 ]]; then
  [[ "$profile" == release ]] || { echo 'Public releases require the release profile' >&2; exit 2; }
else
  version="$version+$(date -u +%Y%m%d.%H%M%S)+$profile"
fi
appdir="$work/Synthesis.AppDir"
install -d "$appdir/usr/bin" "$appdir/usr/share/doc/synthesis" "$appdir/usr/share/applications" "$appdir/usr/share/icons/hicolor/scalable/apps"
install -m755 "$binary" "$appdir/usr/bin/synthesis"
install -m755 packaging/AppRun "$appdir/AppRun"
install -m644 packaging/synthesis.desktop "$appdir/synthesis.desktop"
install -m644 packaging/synthesis.desktop "$appdir/usr/share/applications/synthesis.desktop"
install -m644 packaging/synthesis.svg "$appdir/synthesis.svg"
install -m644 packaging/synthesis.svg "$appdir/usr/share/icons/hicolor/scalable/apps/synthesis.svg"
ln -s synthesis.svg "$appdir/.DirIcon"
install -m644 INSTALL.md LICENSE THIRD-PARTY.md DEPENDENCIES.md "$appdir/usr/share/doc/synthesis/"
python3 tools/collect_cargo_sources.py --notices "$appdir/usr/share/doc/synthesis/third-party/cargo" >&2
for vendor in retro-midi/backend/{gba-hle,spc-gme,midi-ochre} assets/fonts/bravura; do
  dest="$appdir/usr/share/doc/synthesis/third-party/${vendor##*/}"
  install -d "$dest"
  for file in "$vendor"/LICENSE* "$vendor"/DEBIAN-COPYRIGHT "$vendor"/ACKNOWLEDGEMENTS.md "$vendor"/README.md "$vendor"/ORIGIN.md; do
    [[ ! -f "$file" ]] || install -m644 "$file" "$dest/"
  done
done
install -m644 packaging/APPIMAGE-RUNTIME-LICENSE "$appdir/usr/share/doc/synthesis/"
install -m644 packaging/APPIMAGE-RUNTIME.md "$appdir/usr/share/doc/synthesis/"
printf 'Profile: %s\nBinary SHA256: %s\n' "$profile" "$(sha256sum "$binary" | cut -d' ' -f1)" >"$appdir/usr/share/doc/synthesis/build-info"
install -Dm644 packaging/fonts.conf "$appdir/usr/etc/fonts/fonts.conf"
apt_cache=${SYNTHESIS_DEBIAN_APT_CACHE:-$root/build/appimage/debian-apt}
python3 tools/bundle_appimage.py "$appdir" "$apt_cache" >&2
filename="Synthesis-${version}-x86_64.AppImage"
out="$root/build/appimage/$filename"
[[ ! -e "$out" && ! -e "$out.runtime-sources.tar" && ! -e "$out.runtime-packages.tsv" ]] || { echo "Refusing to overwrite: $out" >&2; exit 1; }
ARCH=x86_64 VERSION="$version" APPIMAGE_EXTRACT_AND_RUN=1 "$tools/appimagetool-x86_64.AppImage" --runtime-file "$tools/runtime-x86_64" --no-appstream --comp zstd --mksquashfs-opt=-processors --mksquashfs-opt=2 "$appdir" "$work/$filename" >&2
chmod 755 "$work/$filename"
# Verify the actual payload format before delivering.
"$work/$filename" --appimage-offset >/dev/null
# The corresponding Debian library sources are mandatory for redistribution.
python3 tools/debian_runtime_sources.py "$appdir/usr/share/doc/synthesis/RUNTIME-PACKAGES.tsv" "$apt_cache" "$work/runtime-sources.tar" >&2
install -m644 "$appdir/usr/share/doc/synthesis/RUNTIME-PACKAGES.tsv" "$work/runtime-packages.tsv"
mv -T -- "$work/runtime-sources.tar" "$out.runtime-sources.tar"
mv -T -- "$work/runtime-packages.tsv" "$out.runtime-packages.tsv"
mv -T -- "$work/$filename" "$out"
(cd "$(dirname "$out")" && sha256sum "$filename" "$filename.runtime-sources.tar" "$filename.runtime-packages.tsv" >"$filename.sha256")
printf '%s\n' "$out"

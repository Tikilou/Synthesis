#!/usr/bin/env bash
# Build a local Synthesis package with embedded resources.
set -euo pipefail
umask 022
cd "$(dirname "${BASH_SOURCE[0]}")"
root=$PWD
profile=${SYNTHESIS_BUILD_PROFILE:-${OPEN_SYNTHESIA_PROFIL:-}}
case "${1:-}" in
  -h|--help) printf 'Usage: ./build-deb.sh [release|debug]\nRelease by default; package in build/deb/.\n'; exit 0;;
  release|debug|--release|--debug) profile=${1#--}; shift;;
esac
if (( $# )); then echo 'Usage: ./build-deb.sh [release|debug]' >&2; exit 2; fi
if [[ -z "$profile" ]]; then
  profile=release
  if [[ -t 0 && -t 2 ]]; then
    read -r -p 'Build profile: 1. Release (default)  2. Debug [1/2]: ' choice || choice=''
    case "${choice,,}" in ''|1|release|r) ;; 2|debug|d) profile=debug;; *) echo 'Invalid choice' >&2; exit 2;; esac
  fi
fi
case "$profile" in release|debug) ;; *) echo 'Invalid profile' >&2; exit 2;; esac
for cmd in cargo python3 dpkg-deb dpkg-shlibdeps dpkg-architecture readelf sha256sum; do
  command -v "$cmd" >/dev/null || { echo "Missing tool: $cmd" >&2; exit 1; }
done
unset SYNTHESIS_BUNDLE_LIB SYNTHESIS_BUNDLE_SOUNDFONT
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-1}
mkdir -p build/deb
work=$(mktemp -d "$root/build/deb/.stage.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
opts=(--locked --offline --bin open-synthesia)
[[ "$profile" == release ]] && opts+=(--release)
echo "Incremental $profile build (offline)..." >&2
if ! cargo build "${opts[@]}" --message-format=json-render-diagnostics >"$work/cargo.json"; then
  python3 - "$work/cargo.json" <<'PY'
import json,sys
for line in open(sys.argv[1]):
    m=json.loads(line)
    if m.get('reason')=='compiler-message': print(m.get('message',{}).get('rendered',''),file=sys.stderr,end='')
PY
  exit 1
fi
# Cargo provides the single Rust executable.
binary=$(python3 - "$work/cargo.json" <<'PYARTIFACT'
import json,sys
exe=set()
for line in open(sys.argv[1]):
    m=json.loads(line)
    if m.get("reason")=="compiler-message":
        print(m.get("message",{}).get("rendered",""),file=sys.stderr,end="")
    if m.get("reason")=="compiler-artifact" and m.get("target",{}).get("name")=="open-synthesia" and m.get("executable"):
        exe.add(m["executable"])
if len(exe)!=1: raise SystemExit("Missing or ambiguous application binary")
print(exe.pop())
PYARTIFACT
)
arch=$(dpkg-architecture -qDEB_HOST_ARCH)
# Never label a native test package with an architecture different from its ELF files.
case "$arch" in amd64) machine='Advanced Micro Devices X86-64';; arm64) machine='AArch64';; *) echo "Unsupported architecture: $arch" >&2; exit 1;; esac
LC_ALL=C readelf -h "$binary" | grep -F "$machine" >/dev/null || { echo "Incompatible ELF architecture: $binary" >&2; exit 1; }
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["workspace"]["package"]["version"])')
if [[ "${SYNTHESIS_PUBLIC_RELEASE:-0}" == 1 ]]; then
  [[ "$profile" == release ]] || { echo 'Public releases require the release profile' >&2; exit 2; }
else
  version="$version+$(date -u +%Y%m%d.%H%M%S)+$profile"
fi
stage="$work/package"
install -d "$stage/DEBIAN" "$stage/usr/bin" "$stage/usr/share/applications" "$stage/usr/share/icons/hicolor/scalable/apps" "$stage/usr/share/doc/synthesis"
install -m755 "$binary" "$stage/usr/bin/synthesis"
ln -s synthesis "$stage/usr/bin/open-synthesia"
install -m644 INSTALL.md LICENSE THIRD-PARTY.md DEPENDENCIES.md "$stage/usr/share/doc/synthesis/"
python3 tools/collect_cargo_sources.py --notices "$stage/usr/share/doc/synthesis/third-party/cargo" >&2
for vendor in retro-midi/backend/{gba-hle,spc-gme,midi-ochre} assets/fonts/bravura; do
  dest="$stage/usr/share/doc/synthesis/third-party/${vendor##*/}"
  install -d "$dest"
  for file in "$vendor"/LICENSE* "$vendor"/DEBIAN-COPYRIGHT "$vendor"/ACKNOWLEDGEMENTS.md "$vendor"/README.md "$vendor"/ORIGIN.md; do
    [[ ! -f "$file" ]] || install -m644 "$file" "$dest/"
  done
done
install -m644 packaging/synthesis.desktop "$stage/usr/share/applications/org.opensynthesia.player.desktop"
install -m644 packaging/synthesis.svg "$stage/usr/share/icons/hicolor/scalable/apps/synthesis.svg"
# Resolve actual shared-library dependencies of the executable.
mkdir "$work/debian"
printf 'Source: synthesis\nSection: sound\nPriority: optional\nMaintainer: Synthesis <local@localhost>\n\nPackage: synthesis\nArchitecture: any\nDescription: Synthesis local build\n' >"$work/debian/control"
deps=$(cd "$work" && dpkg-shlibdeps -O -e"$binary")
deps=${deps#shlibs:Depends=}
[[ -n "$deps" && "$deps" != *$'\n'* ]] || { echo 'Invalid ELF dependencies' >&2; exit 1; }
# dpkg-shlibdeps cannot detect dlopen dependencies.
deps="$deps, libfluidsynth3, fontconfig, libvulkan1, fluid-soundfont-gm"
# Keep the stronger of the inferred GTK requirement and the API baseline.
if [[ "$deps" =~ libgtk-4-1\ \(\>=\ ([^\)]+)\) ]]; then
  gtk_version=${BASH_REMATCH[1]}
  if dpkg --compare-versions "$gtk_version" lt 4.10; then deps=${deps/"libgtk-4-1 (>= $gtk_version)"/"libgtk-4-1 (>= 4.10)"}; fi
else
  deps="$deps, libgtk-4-1 (>= 4.10)"
fi
size=$(du -sk "$stage/usr" | cut -f1)
cat >"$stage/DEBIAN/control" <<EOF
Package: synthesis
Version: $version
Architecture: $arch
Maintainer: Synthesis <local@localhost>
Section: sound
Priority: optional
Installed-Size: $size
Depends: $deps
Suggests: ffmpeg, alsa-utils
Description: Synthesis - native piano player ($profile)
 GTK4 piano practice, MIDI playback, notation and retro music transcription.
 Experimental proof of concept with embedded resources.
EOF
printf 'Synthesis proof of concept. Original code: AGPL-3.0-only; see LICENSE.\nThird-party notices are in THIRD-PARTY.md and third-party/. Embedded font: see third-party/bravura/.\n' >"$stage/usr/share/doc/synthesis/copyright"
printf 'Profile: %s\nBinary SHA256: %s\n' "$profile" "$(sha256sum "$binary" | cut -d' ' -f1)" >"$stage/usr/share/doc/synthesis/build-info"
(cd "$stage" && find usr -type f -print0 | LC_ALL=C sort -z | xargs -0 md5sum >DEBIAN/md5sums)
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$stage/usr/share/applications/org.opensynthesia.player.desktop" >&2; fi
filename="synthesis_${version}_${arch}.deb"
dpkg-deb --root-owner-group -Zxz -z6 --build "$stage" "$work/$filename" >&2
dpkg-deb --info "$work/$filename" >&2
out="$root/build/deb/$filename"
[[ ! -e "$out" ]] || { echo "Refusing to overwrite: $out" >&2; exit 1; }
mv -T -- "$work/$filename" "$out"
(cd "$(dirname "$out")" && sha256sum "$filename" >"$filename.sha256")
printf '%s\n' "$out"

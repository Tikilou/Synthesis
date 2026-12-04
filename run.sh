#!/bin/bash
# Build incrementally, then launch Synthesis.
# Usage: ./run.sh [APPLICATION OPTIONS...]
#   ./run.sh                  Home screen
#   ./run.sh song.mid         Open a song
#   ./run.sh --mcp            MCP over standard input/output
# Interactive profile selection defaults to Release.
# SYNTHESIS_BUILD_PROFILE=debug ./run.sh selects Debug without prompting.
# MCP and non-interactive sessions never consume stdin for profile selection.
# Cargo reuses existing artifacts and rebuilds only changed inputs.
set -euo pipefail
root=$(cd "$(dirname "$0")" && pwd)
profile=${SYNTHESIS_BUILD_PROFILE:-${OPEN_SYNTHESIA_PROFIL:-}}
mcp=false
for arg in "$@"; do
  if [[ "$arg" == --mcp ]]; then mcp=true; fi
done
if [[ -z "$profile" ]]; then
  profile=release
  if [[ -t 0 && -t 2 && "$mcp" == false ]]; then
    while true; do
      printf '\nBuild profile:\n  1. Release (optimized, default)\n  2. Debug (development)\nChoice [1/2]: ' >&2
      if ! IFS= read -r choice; then break; fi
      case "${choice,,}" in
        ""|1|r|release) break ;;
        2|d|debug) profile=debug; break ;;
        *) printf 'Invalid choice, select 1 or 2.\n' >&2 ;;
      esac
    done
  fi
fi
cargo_opts=(--locked --manifest-path "$root/Cargo.toml" --bin open-synthesia)
case "$profile" in
  debug) ;;
  release) cargo_opts+=(--release) ;;
  *) echo "Unknown profile: $profile (debug or release)" >&2; exit 2 ;;
esac
echo "== incremental build ($profile) ==" >&2
start=$(date +%s)
# Cargo discovers .cargo/config.toml relative to its working directory.
cd "$root"
# Ask Cargo for the actual executable (custom target-dir, target triple,
# configuration and profile). Never launch a stale conventional path.
artifact() {
  python3 -c '
import json, os, sys
paths = set()
for line in sys.stdin:
    try:
        msg = json.loads(line)
    except ValueError:
        print(line, end="", file=sys.stderr)
        continue
    if msg.get("reason") == "compiler-message":
        rendered = msg.get("message", {}).get("rendered")
        if rendered:
            print(rendered, end="", file=sys.stderr)
    if (msg.get("reason") == "compiler-artifact"
        and msg.get("target", {}).get("name") == "open-synthesia"
        and "bin" in msg.get("target", {}).get("kind", [])
        and msg.get("executable")):
        paths.add(os.path.abspath(msg["executable"]))
if len(paths) != 1:
    print("Cargo: missing or ambiguous executable", file=sys.stderr)
    sys.exit(1)
print(paths.pop())
'
}
build() {
  cargo build "$@" --message-format=json-render-diagnostics "${cargo_opts[@]}" | artifact
}
if ! binary=$(build --offline); then
  echo "== Offline build failed; retrying with network access ==" >&2
  binary=$(build)
fi
echo "== build completed in $(($(date +%s) - start)) s ==" >&2
if [ ! -x "$binary" ]; then
  echo "Executable not found: $binary" >&2
  exit 1
fi
if [[ -z "${OPEN_SYNTHESIA_MUSIC_DIR:-}" && -d "$root/music" ]]; then
  export OPEN_SYNTHESIA_MUSIC_DIR="$root/music"
fi
echo "== launch: $binary $* ==" >&2
exec "$binary" "$@"

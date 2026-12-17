#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Check that the publishable source tree contains only intended files."""
import datetime
import hashlib
from pathlib import Path
import re
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
SCREENSHOT = "screenshot.png"
SCREENSHOT_SHA = "34792f8baccc62a9e39664c2f7d8edf5f8d5b405f21256c1f1bfd2dbe2cd30f3"
FONT = "assets/fonts/bravura/Bravura.otf"
FONT_SHA = "cdf0f893ee1fdb64b7f6713d71ee0dcfc349c0ac01429a8e451b01a9e79f5f3b"
NETWORK = "composer/src/network.bin"
NETWORK_SHA = "ccbdcb911c5aa3d60fb5f283bf684d42ac9c42f7b77d23f8f3783d13a4471e5e"
FORBIDDEN_DIRS = {"target", "build", "analysis", "resources", "music", "__pycache__", ".git"}
FORBIDDEN_SUFFIXES = {".pem", ".key", ".p12", ".pfx", ".tar", ".7z", ".rar", ".dmg", ".deb", ".appimage", ".apk", ".exe", ".dll", ".so", ".a", ".o", ".pyc", ".log", ".mid", ".midi", ".kar", ".rmi", ".musicxml", ".mxl", ".spc", ".nsf", ".nsfe", ".gbs", ".vgm", ".vgz", ".gsf", ".minigsf", ".gsflib", ".sf2", ".sf3", ".ttf", ".otf", ".tga", ".png", ".jpg", ".jpeg", ".pdf", ".zip", ".gz"}
PRIVATE = re.compile(r"(?:FUN_[0-9a-f]{6,}|notation-oracle|/home/[^/\s]+/\.[^/\s]+/|/media/[^/\s]+/Documents/|192\.168\.\d{1,3}\.\d{1,3}|OPEN_SYNTHESIA_RESOURCES_DIR|SYNTHESIS_TEXTURES)", re.I)


def paths():
    if (ROOT / ".git").exists():
        data = subprocess.check_output(["git", "-C", str(ROOT), "ls-files", "-z"])
        return [ROOT / x.decode() for x in data.split(b"\0") if x]
    return [p for p in ROOT.rglob("*") if p.is_file() or p.is_symlink()]


def check_workspace():
    """Require a single calendar version and edition for the shipped crates."""
    errors = []
    root = tomllib.loads((ROOT / "Cargo.toml").read_text())
    shared = root["workspace"]["package"]
    version = shared["version"]
    try:
        year, month, day = map(int, version.split("."))
        datetime.date(year, month, day)
        if year < 2000 or version != f"{year}.{month}.{day}":
            raise ValueError
    except ValueError:
        errors.append("Cargo.toml: expected YYYY.M.D calendar version")
    if shared["edition"] != "2024" or root["workspace"]["resolver"] != "3":
        errors.append("Cargo.toml: expected Rust edition 2024 and resolver 3")
    for path in ("Cargo.toml", "retro-midi/Cargo.toml"):
        package = tomllib.loads((ROOT / path).read_text())["package"]
        for key in ("version", "edition", "rust-version"):
            if package.get(key) != {"workspace": True}:
                errors.append(f"{path}: {key} must inherit workspace metadata")
    policy = tomllib.loads((ROOT / ".cargo/config.toml").read_text())["env"]
    for compiler in ("CC", "CXX"):
        if policy.get(compiler) != {"value": "/bin/false", "force": True}:
            errors.append("Cargo configuration must prohibit bundled native compilation")
    retro = tomllib.loads((ROOT / "retro-midi/Cargo.toml").read_text())
    if retro.get("build-dependencies") or retro.get("features") or (ROOT / "retro-midi/build.rs").exists():
        errors.append("retro-midi: unexpected build script or optional selector")
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    for name in ("open-synthesia", "retro-midi"):
        entries = [p for p in lock["package"] if p["name"] == name]
        if len(entries) != 1 or entries[0]["version"] != version:
            errors.append(f"Cargo.lock: inconsistent {name} version")
    if (ROOT / "RELEASE-NOTES.md").read_text().splitlines()[0] != f"# Synthesis {version}":
        errors.append("RELEASE-NOTES.md: version differs from Cargo.toml")
    return errors


def main():
    errors = check_workspace()
    items = paths()
    for path in items:
        rel = path.relative_to(ROOT).as_posix()
        if path.is_symlink() or not path.is_file():
            errors.append(f"{rel}: not a regular file")
            continue
        if rel != ".cargo/config.toml" and any(x in FORBIDDEN_DIRS or x.startswith(".") for x in path.relative_to(ROOT).parts[:-1]):
            errors.append(f"{rel}: excluded directory")
        if path.suffix.lower() in {".c", ".cc", ".cpp", ".cxx", ".h", ".hpp", ".s", ".asm"} and rel != "retro-midi/backend/gba-hle/hle-bios.s":
            errors.append(f"{rel}: unexpected non-Rust native source")
        if path.name.startswith(".") and rel not in {".gitignore", ".gitattributes", ".cargo/config.toml"}:
            errors.append(f"{rel}: unexpected hidden file")
        if path.name.startswith(".env") or path.suffix.lower() in FORBIDDEN_SUFFIXES and rel not in {FONT, SCREENSHOT}:
            errors.append(f"{rel}: excluded file")
        data = path.read_bytes()
        if bytes.fromhex("e28094") in data or chr(0x2014) in rel:
            errors.append(f"{rel}: forbidden Unicode punctuation")
        if rel == SCREENSHOT:
            if not data.startswith(bytes.fromhex("89504e470d0a1a0a")) or hashlib.sha256(data).hexdigest() != SCREENSHOT_SHA:
                errors.append(f"{rel}: unexpected screenshot contents")
            continue
        if rel == FONT:
            if hashlib.sha256(data).hexdigest() != FONT_SHA:
                errors.append(f"{rel}: unexpected font digest")
            continue
        if rel == NETWORK:
            if hashlib.sha256(data).hexdigest() != NETWORK_SHA:
                errors.append(f"{rel}: unexpected network weights digest")
            continue
        if rel.startswith("src/cinema/") and path.suffix == ".spv":
            if data[:4] != bytes.fromhex("03022307") or not path.with_suffix(".comp").is_file():
                errors.append(f"{rel}: invalid shader or missing source")
            continue
        try:
            content = data.decode("utf-8")
        except UnicodeDecodeError:
            errors.append(f"{rel}: unexpected binary")
            continue
        if path.suffix == ".rs":
            for match in re.finditer(r"\b(ApplicationWindow|Window|Dialog|NativeDialog|FileChooserWidget|FileChooserDialog|FileChooserNative|FileDialog|AlertDialog|MessageDialog|ColorChooserDialog|FontChooserDialog|ColorDialog|FontDialog|AboutDialog|PrintUnixDialog)\s*::\s*(?:new|builder|default|with_buttons)\b", content):
                test_start = content.find("#[cfg(test)]\nmod tests")
                test_window = rel in {"src/app/actions.rs", "src/cinema/editor.rs", "src/cinema/vulkan.rs"} and test_start >= 0 and match.start() > test_start
                main_window = rel == "src/app/bootstrap.rs" and match.group(1) == "ApplicationWindow"
                if not (test_window or main_window):
                    errors.append(f"{rel}: configuration must use the in-window modal host")
        if path.suffix == ".rs" and not content.startswith("// SPDX-License-Identifier: "):
            errors.append(f"{rel}: missing source license identifier")
        if rel != "tools/check_repository.py" and re.search(r"-----BEGIN (?:[A-Z]+ )?PRIVATE KEY-----", content):
            errors.append(f"{rel}: private key material")
        if rel != "tools/check_repository.py" and PRIVATE.search(content):
            errors.append(f"{rel}: excluded private reference")
    for required in (".gitignore", ".gitattributes", ".cargo/config.toml", "retro-midi/backend/gba-hle/hle-bios.s", "retro-midi/backend/gba-hle/LICENSE", "retro-midi/backend/gba-hle/ORIGIN.md", "retro-midi/backend/spc-gme/LICENSE", "retro-midi/backend/spc-gme/ORIGIN.md", "retro-midi/backend/midi-ochre/LICENSE", "retro-midi/backend/midi-ochre/ORIGIN.md", "THIRD-PARTY.md", "DEPENDENCIES.md", "LICENSE", "assets/fonts/bravura/LICENSE.txt", FONT, "assets/ui/colors.xml", "assets/ui/skin.xml", "assets/ui/labels.tsv", "src/i18n_extensions.tsv"):
        if ROOT / required not in items:
            errors.append(f"missing tracked file: {required}")
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"Repository check: {len(items)} files, PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main())

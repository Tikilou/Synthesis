#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Download fixed upstream tool versions and verify their published SHA-256."""
import hashlib
import pathlib
import sys
import urllib.request
import tempfile
import os

TOOLS = {
    "appimagetool-x86_64.AppImage": (
        "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage",
        "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0",
    ),
    "runtime-x86_64": (
        "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64",
        "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d",
    ),
}


def main():
    directory = pathlib.Path(sys.argv[1]).resolve()
    directory.mkdir(parents=True, exist_ok=True)
    for name, (url, digest) in TOOLS.items():
        path = directory / name
        if not path.exists():
            if os.environ.get("SYNTHESIS_OFFLINE") == "1":
                raise SystemExit(f"Offline build: missing verified tool {name}")
            with urllib.request.urlopen(url, timeout=90) as response:
                data = response.read(64 * 1024 * 1024 + 1)
            if hashlib.sha256(data).hexdigest() != digest:
                raise SystemExit(f"Checksum mismatch: {name}")
            with tempfile.NamedTemporaryFile(dir=directory, delete=False) as file:
                file.write(data)
                temporary = pathlib.Path(file.name)
            temporary.chmod(0o755)
            temporary.replace(path)
        if not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise SystemExit(f"Checksum mismatch: {name}")
        print(path)


if __name__ == "__main__":
    main()

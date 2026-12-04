#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Run the Rust tests with fresh application data, configuration and cache directories."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def main():
    with tempfile.TemporaryDirectory(prefix="synthesis-tests-") as directory:
        root = Path(directory)
        env = os.environ.copy()
        for key, name in (
            ("TMPDIR", "tmp"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_CONFIG_HOME", "config"),
            ("OPEN_SYNTHESIA_MUSIC_DIR", "music"),
        ):
            path = root / name
            path.mkdir()
            env[key] = str(path)
        # Keep the host audio session and Cargo toolchain available. Hardware
        # integration tests remain explicitly ignored by the normal suite.
        result = subprocess.run(
            ["cargo", "test", "--locked", *sys.argv[1:]], env=env, check=False
        )
        return result.returncode


if __name__ == "__main__":
    sys.exit(main())

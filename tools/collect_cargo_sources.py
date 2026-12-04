#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Collect verified registry source archives and their original notices."""
import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import subprocess
import tarfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
NOTICE_PREFIXES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT",
                   "UNLICENSE", "AUTHORS")


def verified_packages():
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    locked = {(p["name"], p["version"], p.get("source")): p
              for p in lock["package"] if "source" in p}
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--offline", "--locked", "--format-version", "1"],
        cwd=ROOT, text=True))
    packages = {}
    for package in metadata["packages"]:
        source = package.get("source")
        if not source:
            continue
        key = (package["name"], package["version"], source)
        entry = locked[key]
        if source != "registry+https://github.com/rust-lang/crates.io-index":
            raise ValueError(f"Unexpected dependency source: {key}")
        root = Path(package["manifest_path"]).parent
        name = f"{key[0]}-{key[1]}"
        if root.name != name:
            raise ValueError(f"Unexpected registry location: {name}")
        archive = root.parents[2] / "cache" / root.parent.name / f"{name}.crate"
        data = archive.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        if digest != entry["checksum"]:
            raise ValueError(f"Registry checksum mismatch: {name}")
        packages[key] = (name, data, digest, package["license"])
    if packages.keys() != locked.keys():
        raise ValueError("Cargo metadata and lockfile disagree")
    return [packages[key] for key in sorted(packages)]


def collect(notices, archive):
    packages = verified_packages()
    rows = ["package\tversion\tsha256\tlicense"]
    count = 0
    if notices is not None:
        notices.mkdir(parents=True, exist_ok=True)
    for name, data, digest, license_text in packages:
        # Keep the original archive bytes, with no rewritten source files.
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as source:
            manifest = source.extractfile(f"{name}/Cargo.toml")
            if manifest is None:
                raise ValueError(f"Missing registry manifest: {name}")
            package = tomllib.loads(manifest.read().decode("utf-8"))["package"]
            crate, version = package["name"], package["version"]
            if f"{crate}-{version}" != name:
                raise ValueError(f"Registry identity mismatch: {name}")
            rows.append(f"{crate}\t{version}\t{digest}\t{license_text}")
            found = set()
            for item in source.getmembers():
                path = PurePosixPath(item.name)
                if (not item.isfile()
                        or not path.name.upper().startswith(NOTICE_PREFIXES)):
                    continue
                if (path.is_absolute() or ".." in path.parts
                        or len(path.parts) < 2 or path.parts[0] != name
                        or path in found):
                    raise ValueError(f"Invalid notice path: {item.name}")
                found.add(path)
                count += 1
                if notices is not None:
                    destination = notices.joinpath(*path.parts)
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    with destination.open("xb") as output:
                        output.write(source.extractfile(item).read())
            if not found:
                raise ValueError(f"Missing original license notice: {name}")
    manifest = ("\n".join(rows) + "\n").encode()
    if notices is not None:
        (notices / "MANIFEST.tsv").write_bytes(manifest)
    if archive is not None:
        with tarfile.open(archive, "x") as output:
            def add(name, data):
                info = tarfile.TarInfo(name)
                info.mode = 0o644
                info.size = len(data)
                output.addfile(info, io.BytesIO(data))
            add("MANIFEST.tsv", manifest)
            for name, data, _, _ in packages:
                add(f"crates/{name}.crate", data)
    print(f"Verified {len(packages)} registry packages, {count} original notices")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--notices", type=Path)
    parser.add_argument("--archive", type=Path)
    args = parser.parse_args()
    if args.notices is None and args.archive is None:
        parser.error("Specify --notices and/or --archive")
    collect(args.notices, args.archive)


if __name__ == "__main__":
    main()

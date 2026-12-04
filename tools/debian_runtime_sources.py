#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Isolated official Debian 13 APT indices and corresponding runtime sources."""
import argparse
import concurrent.futures
import csv
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import urllib.request

REPOS = (
    "https://deb.debian.org/debian",
    "https://deb.debian.org/debian-security",
)

def apt_arguments(cache):
    cache = Path(cache).resolve()
    for path in ("lists/partial", "cache/archives/partial"):
        (cache / path).mkdir(parents=True, exist_ok=True)
    lines = []
    for kind in ("deb", "deb-src"):
        for repo, suite in ((REPOS[0], "trixie"), (REPOS[0], "trixie-updates"), (REPOS[1], "trixie-security")):
            lines.append(f"{kind} [signed-by=/usr/share/keyrings/debian-archive-keyring.gpg] {repo} {suite} main")
    (cache / "sources.list").write_text("\n".join(lines) + "\n")
    return [
        "-o", f"Dir::Etc::sourcelist={cache}/sources.list",
        "-o", "Dir::Etc::sourceparts=-",
        "-o", f"Dir::State::lists={cache}/lists",
        "-o", f"Dir::Cache={cache}/cache",
        "-o", f"Dir::Cache::pkgcache={cache}/pkgcache.bin",
        "-o", f"Dir::Cache::srcpkgcache={cache}/srcpkgcache.bin",
        "-o", "APT::Get::List-Cleanup=0",
        "-o", "Acquire::Languages=none",
        "-o", "Acquire::Retries=2",
    ]

def refresh(cache):
    args = apt_arguments(cache)
    if os.environ.get("SYNTHESIS_OFFLINE") != "1":
        subprocess.run(["apt-get", *args, "-o", "APT::Update::Error-Mode=any", "update"], check=True)
    return args

def control(text):
    result = {}
    key = None
    for line in text.splitlines():
        if line.startswith((" ", "\t")) and key:
            result[key] += "\n" + line.strip()
        elif ": " in line:
            key, value = line.split(": ", 1)
            result[key] = value
        elif line.endswith(":"):
            key = line[:-1]
            result[key] = ""
    return result

def digest_file(path, digest, size):
    if not path.is_file() or path.stat().st_size != int(size):
        return False
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest() == digest

def fetch(urls, dest, digest, size):
    if digest_file(dest, digest, size):
        return
    if os.environ.get("SYNTHESIS_OFFLINE") == "1":
        raise RuntimeError(f"Missing verified offline source: {dest}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    temp = dest.with_name(dest.name + ".partial")
    error = None
    for url in urls:
        try:
            with urllib.request.urlopen(url, timeout=90) as response, temp.open("wb") as file:
                shutil.copyfileobj(response, file, 1024 * 1024)
            if not digest_file(temp, digest, size):
                raise RuntimeError(f"Digest mismatch: {url}")
            temp.replace(dest)
            return
        except Exception as exc:
            error = exc
        finally:
            temp.unlink(missing_ok=True)
    raise RuntimeError(f"Unable to obtain {dest.name}: {error}")

def official_binary(package, cache):
    args = apt_arguments(cache)
    # Select an archive version, not the locally installed third-party version.
    output = subprocess.check_output(["apt-cache", *args, "show", package], text=True)
    records = [control(s) for s in output.split("\n\n")]
    records = [r for r in records if r.get("Filename") and r.get("SHA256") and r.get("Architecture") in ("amd64", "all")]
    if not records:
        raise RuntimeError(f"No official Debian package: {package}")
    record = records[0]
    for candidate in records[1:]:
        if subprocess.run(["dpkg", "--compare-versions", candidate["Version"], "gt", record["Version"]]).returncode == 0:
            record = candidate
    filename = record["Filename"]
    path = Path(cache) / "packages" / Path(filename).name
    fetch([f"{repo}/{filename}" for repo in REPOS], path, record["SHA256"], record["Size"])
    root = Path(cache) / "extracted" / path.stem
    root.mkdir(parents=True, exist_ok=True)
    subprocess.run(["dpkg-deb", "-x", str(path), str(root)], check=True)
    source = record.get("Source", package)
    m = re.fullmatch(r"([^ ]+)(?: \(([^)]+)\))?", source)
    metadata = (package + ":amd64", record["Version"], m[1], m[2] or record["Version"])
    return root, metadata

def sources(manifest, cache, dest):
    args = refresh(cache)
    with Path(manifest).open() as f:
        required = {(r["source_package"], r["source_version"]) for r in csv.DictReader(f, delimiter="\t")}
    output = subprocess.check_output(["apt-cache", *args, "showsrc", *sorted({n for n, _ in required})], text=True)
    records = {}
    for stanza in output.split("\n\n"):
        r = control(stanza)
        key = (r.get("Package"), r.get("Version"))
        if key in required and r.get("Checksums-Sha256"):
            records[key] = r
    missing = required - records.keys()
    if missing:
        raise RuntimeError(f"Exact Debian source versions unavailable: {sorted(missing)}")
    download = Path(cache) / "source-files"
    jobs = []
    for (name, version), r in sorted(records.items()):
        for line in r["Checksums-Sha256"].splitlines():
            if not line.strip():
                continue
            digest, size, filename = line.split()
            assert Path(filename).name == filename
            relative = Path(name) / filename
            urls = [f"{repo}/{r['Directory']}/{filename}" for repo in REPOS]
            jobs.append((urls, download / relative, digest, size, relative))
    print(f"Obtaining {len(required)} exact source packages ({sum(int(j[3]) for j in jobs)/2**20:.1f} MiB)", flush=True)
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as executor:
        for i, _ in enumerate(executor.map(lambda j: fetch(*j[:4]), jobs), 1):
            if i % 25 == 0 or i == len(jobs):
                print(f"Verified {i}/{len(jobs)} source files", flush=True)
    dest = Path(dest)
    if dest.exists():
        raise RuntimeError(f"Refusing to overwrite {dest}")
    temp = dest.with_suffix(dest.suffix + ".partial")
    try:
        # Debian source files are already compressed. Do not recompress them.
        with tarfile.open(temp, "w") as archive:
            for _, path, digest, size, relative in jobs:
                if not digest_file(path, digest, size):
                    raise RuntimeError(f"Source changed: {path}")
                archive.add(path, arcname=str(relative), recursive=False)
            archive.add(manifest, arcname="RUNTIME-PACKAGES.tsv")
        temp.replace(dest)
    finally:
        temp.unlink(missing_ok=True)

if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("manifest")
    p.add_argument("cache")
    p.add_argument("destination")
    a = p.parse_args()
    sources(a.manifest, a.cache, a.destination)

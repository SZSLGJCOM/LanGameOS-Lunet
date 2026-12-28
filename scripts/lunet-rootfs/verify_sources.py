#!/usr/bin/env python3
"""Audit a frozen Debian main snapshot and the accompanying Lunet source volumes."""
import argparse
import hashlib
import json
import lzma
from pathlib import Path
import re
import subprocess

from build_debian import LOCK, digest, read_packages


# Debian 13 primary fingerprints, https://ftp-master.debian.org/keys.html
ARCHIVE = "04B54C3CDCA79751B16BC6B5225629DF75B188BD"
SECURITY = "5E04A1E3223A19A20706E20F9904613D4CCE68C6"
RELEASE = "41587F7DB8C774BCCF131416762F67A0B2C39DE4"
CHANNELS = [
    ("debian", "trixie", {ARCHIVE, RELEASE}),
    ("debian", "trixie-updates", {ARCHIVE}),
    ("debian-security", "trixie-security", {SECURITY}),
]
FEX_SELECTION = "60796fd6d1f23021bf6da4aa6ee28ff36a90d4148b1f661aefcdb4e0c0a05d65"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def verify_file(path, size, sha):
    require(path.stat().st_size == int(size) and digest(path) == sha, f"Size or SHA-256 mismatch: {path}")


def signed_indexes(meta, keyring):
    for origin, suite, expected in CHANNELS:
        directory = meta / origin / "dists" / suite
        release = directory / "InRelease"
        result = subprocess.run(["gpgv", "--keyring", keyring.resolve(), "--status-fd", "1", release],
                                capture_output=True, text=True, check=True)
        signatures = {line.split()[-1] for line in result.stdout.splitlines()
                      if line.startswith("[GNUPG:] VALIDSIG ")}
        require(expected <= signatures, f"Wrong archive signing key: {suite}")
        data = release.read_text(encoding="utf-8")
        require(f"\nCodename: {suite}\n" in data, f"Wrong distribution: {suite}")
        hashes = {name: (size, sha) for sha, size, name in
                  re.findall(r"(?m)^ ([a-f0-9]{64})\s+([0-9]+) (\S+)$", data)}
        for entry in ("main/source/Sources.xz", "main/binary-arm64/Packages.xz",
                      "main/binary-i386/Packages.xz", "main/binary-amd64/Packages.xz"):
            path = directory / entry
            verify_file(path, *hashes[entry])
            yield origin, suite, path


def paragraphs(index):
    with lzma.open(index) as source:
        tail = b""
        while data := source.read(1 << 20):
            *blocks, tail = (tail + data).split(b"\n\n")
            yield from blocks
        if tail.strip():
            yield tail


def field(block, key, default=None):
    match = re.search(rb"(?m)^" + key + rb": *(.*(?:\n .*)*)", block)
    if match:
        return match[1].decode("utf-8").strip()
    if default is not None:
        return default
    raise ValueError(f"Missing field: {key!r}")


def verify_binaries(indexes, packages):
    pending = {row["sha256"]: row for row in packages}
    required = set()
    for origin, suite, index in indexes:
        if index.name != "Packages.xz":
            continue
        for block in paragraphs(index):
            sha = field(block, b"SHA256")
            row = pending.get(sha)
            if row is None or suite != row["suite"]:
                continue
            name = field(block, b"Package")
            version = field(block, b"Version")
            src = field(block, b"Source", name)
            if " (" in src:
                src, source_version = src.removesuffix(")").split(" (")
            else:
                source_version = version
            binary = dict(archive=origin + "/" + field(block, b"Filename"), sha256=sha, name=name,
                          version=version, size=int(field(block, b"Size")), arch=field(block, b"Architecture"),
                          source=src, source_version=source_version, suite=suite)
            require(binary == row, f"Package record differs from signed index: {name}")
            pending.pop(sha)
            required.add((src, source_version))
            for key in (b"Built-Using", b"Static-Built-Using"):
                for ref in field(block, key, "").split(","):
                    if ref.strip():
                        match = re.fullmatch(r"([a-z0-9.+-]+) \(= ([^)]+)\)", ref.strip())
                        require(match, f"Unrecognized {key!r}: {ref}")
                        required.add(match.groups())
    require(not pending, f"{len(pending)} unverified binary packages")
    return required


def source_files(block, directory):
    records = []
    for line in field(block, b"Checksums-Sha256").splitlines():
        sha, size, name = line.split()
        require(re.fullmatch("[0-9a-f]{64}", sha) and "/" not in name and name not in (".", ".."),
                f"Invalid source entry: {name}")
        records.append([directory + "/" + name, int(size), sha])
    return records


def verify_sources(indexes, required, selected, pool):
    require(set(selected) == required, "Source selection differs from required packages")
    pending = set(required)
    count = 0
    for origin, suite, index in indexes:
        if index.name != "Sources.xz":
            continue
        for block in paragraphs(index):
            key = field(block, b"Package"), field(block, b"Version")
            if key not in pending or selected[key]["suite"] != suite:
                continue
            directory = origin + "/" + field(block, b"Directory")
            files = source_files(block, directory)
            require(files == selected[key]["files"], f"Unverified source selection: {key}")
            for filename, size, sha in files:
                verify_file(pool / filename, size, sha)
            dsc, = [filename for filename, _, _ in files if filename.endswith(".dsc")]
            control = (pool / dsc).read_bytes()
            require((field(control, b"Source"), field(control, b"Version")) == key, f"Wrong descriptor: {key}")
            # Older 1.0 descriptors may not have SHA-256. Their files are still
            # individually authenticated by the SHA-256 table of signed Sources.
            if b"\nChecksums-Sha256:" in control:
                entries = sorted(source_files(control, directory))
                require(entries == sorted(x for x in files if x[0] != dsc), f"Descriptor differs: {key}")
            pending.remove(key)
            count += len(files)
    require(not pending, f"{len(pending)} unverified source versions")
    return count


def audit(root, pool, keyring):
    indexes = list(signed_indexes(root / "meta", keyring))
    packages, selected = {}, {}
    for profile in ("base", "steam", "fex"):
        lock = json.loads((root / "locks" / f"{profile}.json").read_bytes())
        rows = sorted(lock["binary"], key=lambda p: p["archive"])
        if profile == "fex":
            encoded = json.dumps(rows, sort_keys=True, separators=(",", ":")).encode()
            require(hashlib.sha256(encoded).hexdigest() == FEX_SELECTION, "FEX package selection changed")
        else:
            expected = read_packages(LOCK, profile)
            for row in expected:
                row.pop("rootfs_steam_only")
                row["size"] = int(row["size"])
            require(rows == sorted(expected, key=lambda p: p["archive"]), f"Changed {profile} package set")
        for row in rows:
            require(packages.setdefault(row["sha256"], row) == row, "Conflicting binary package records")
        for source in lock["source"]:
            key = source["source"], source["version"]
            require(selected.setdefault(key, source) == source, f"Conflicting source records: {key}")
    for source in json.loads((root / "locks/built-using.json").read_bytes()):
        selected[source["source"], source["version"]] = source
    required = verify_binaries(indexes, packages.values())
    count = verify_sources(indexes, required, selected, pool)
    print(f"Verified {len(indexes)} signed indexes, {len(packages)} binaries, "
          f"{len(required)} source versions, {count} source files")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="directory containing the extracted indexes and sources")
    parser.add_argument("--keyring", type=Path, default=Path("/usr/share/keyrings/debian-archive-keyring.gpg"))
    parser.add_argument("--pool", type=Path, help="separate source cache, if the volumes are not extracted here")
    args = parser.parse_args()
    audit(args.root, args.pool or args.root / "pool", args.keyring)

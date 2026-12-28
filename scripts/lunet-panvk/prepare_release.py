#!/usr/bin/env python3
"""Reconstruct the release PanVK source tree from two content-addressed archives."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile


HERE = Path(__file__).resolve().parent
PATCHES = HERE / "patches"
RELEASE = PATCHES / "release"
MESA = "5a07217f034b3e50d8c7c7794f97a2df1742613b"
KBASE = "cf70e02b918e1864cbcd746a7fefa57b96c673ce"
TURNIP_SHA = "a4414e104814f815d496714ed733ac205617b2975634f172aa4fb26b9abd2595"
MESA_SHA = "5b1fadb9f8d790ef9adc36c37c115634b8cc051c9cded05a31d941671f1cec2e"
KBASE_SHA = "3d80ca424b4e4fba9d5e62fb958cea472b8f3bcd6377741b9fef7294ca9e4143"
TREE_SHA = "b6256739e68add28493676e31ebed47d164881c5d7ddb9d9ce725f246fc9b5c5"

# g615-v11-csf includes the two JM families for the universal ICD.
FAMILIES = ("common", "android", "kbase-common", "app-loader", "wsi", "csf", "csf-v11", "jm-v9", "jm-v7")
SKIPPED = {("csf-v11", number) for number in (*range(55, 65), 103, 229)}
EXCLUDED = ("src/panfrost/libpan/vp_runs.cl", "src/panfrost/lib/pan_trace_gate.h")
# Without optional GPU queue waits these ten hunks need different context.
# Keys are family and patch number. Values are file and original hunk line.
REBASE = {
    ("csf-v11", 75): {("panvk_physical_device.h", 116)},
    ("csf-v11", 102): {("csf/panvk_queue.h", 138)},
    ("csf-v11", 105): {("csf/panvk_vX_gpu_queue.c", 2794)},
    ("csf-v11", 107): {("csf/panvk_queue.h", 143)},
    ("csf-v11", 150): {("panvk_instance.c", 65), ("panvk_instance.h", 40)},
    ("csf-v11", 200): {("panvk_instance.c", 67), ("panvk_instance.h", 42)},
    ("jm-v9", 2): {("panvk_physical_device.c", 784), ("panvk_physical_device.h", 121)},
}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify(path, expected):
    if digest(path) != expected:
        raise ValueError(f"SHA-256 mismatch: {path.name}")


def download_turnip(directory):
    """The GitHub and GitCode release mirrors must yield exactly the same bytes."""
    name = "Lunet-0.0.1-Turnip-5a07217f-arm64-Sources.zip"
    dest = directory / name
    for host in ("github.com", "gitcode.com"):
        url = f"https://{host}/SZSLGJCOM/LanGameOS-Lunet/releases/download/v0.0.1/{name}"
        with dest.open("xb") as stream:
            result = subprocess.run(["curl", "--proto", "=https", "--connect-timeout", "15", "-fsSL", url],
                                    stdout=stream)
        if result.returncode == 0 and digest(dest) == TURNIP_SHA:
            return dest
        dest.unlink()
    raise ValueError("Neither release mirror provided the pinned Turnip source ZIP")


def tree_digest(root):
    """Hash all inputs, including files added by patches, symlinks and executable bits."""
    result = hashlib.sha256()
    count = 0
    for path in sorted(root.rglob("*")):
        if path.is_symlink():
            kind, sha = "L", hashlib.sha256(os.readlink(path).encode()).hexdigest()
        elif path.is_dir():
            continue
        else:
            kind, sha = ("X" if path.stat().st_mode & 0o111 else "F"), digest(path)
        result.update(f"{kind} {sha} {path.relative_to(root).as_posix()}\n".encode())
        count += 1
    return count, result.hexdigest()


def without_rebased_hunks(data, expected):
    """Remove only the enumerated hunks, dropping headers for now-empty diffs."""
    removed = set()
    fragments = re.split(rb"(?m)(?=^diff --git )", data)
    kept = [fragments[0]]
    for fragment in fragments[1:]:
        sections = re.split(rb"(?m)(?=^@@ -)", fragment)
        path = re.search(rb"(?m)^\+\+\+ b/src/panfrost/vulkan/(\S+)", sections[0])
        if not path:
            kept.append(fragment)
            continue
        remaining = []
        for hunk in sections[1:]:
            match = re.match(rb"@@ -(\d+)[, ]", hunk)
            if not match:
                raise ValueError("Invalid unified diff header")
            key = path[1].decode(), int(match[1])
            if key not in expected:
                remaining.append(hunk)
            elif key in removed:
                raise ValueError(f"Duplicate rebase hunk: {key}")
            else:
                removed.add(key)
        if remaining or len(sections) == 1:
            kept.extend((sections[0], *remaining))
    if removed != expected:
        raise ValueError(f"Missing rebase hunks: {expected - removed}")
    return b"".join(kept)


def apply(root, patch, *, rebase=None, flags=()):
    data = patch.read_bytes()
    if rebase:
        data = without_rebased_hunks(data, rebase)
    # A build directory inside another working tree must not inherit its prefix.
    command = ["git", "-C", root, "apply", "--whitespace=nowarn", *flags]
    env = dict(os.environ, GIT_CEILING_DIRECTORIES=str(root.resolve().parent))
    try:
        subprocess.run(command, input=data, check=True, env=env)
    except subprocess.CalledProcessError as error:
        raise ValueError(f"Patch did not apply: {patch.name}") from error


def apply_kbase(host, mesa):
    applied = copied = moved = 0
    skipped = set()
    for family in FAMILIES:
        directory = host / "patches" / family
        for patch in sorted(directory.glob("*.patch")):
            key = family, int(patch.name.split("-", 1)[0])
            if key in SKIPPED:
                skipped.add(key)
                continue
            flags = [f"--exclude={path}" for path in EXCLUDED]
            # Only this upstream patch has stale line counts in the selected profile.
            if key == ("csf", 7):
                flags.append("--recount")
            apply(mesa, patch, rebase=REBASE.get(key), flags=flags)
            moved += len(REBASE.get(key, ()))
            applied += 1
        files = directory / "files"
        for path in sorted(files.rglob("*")):
            if path.is_file() and path.name != "README":
                output = mesa / path.relative_to(files)
                output.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, output)
                copied += 1
    if skipped != SKIPPED or (applied, moved, copied) != (216, 10, 10):
        raise ValueError("Unexpected kbase patch, hunk or overlay count")


def prepare(turnip, kbase, target):
    verify(turnip, TURNIP_SHA)
    verify(kbase, KBASE_SHA)
    target.mkdir()
    host = target / "panvk-kbase-android"
    mesa = host / "work/mesa"
    mesa.mkdir(parents=True)
    # Extract just the build script and patch families. Do not unpack snapshots,
    # device logs or binaries from the upstream kbase project.
    prefix = f"panvk-kbase-android-{KBASE}"
    subprocess.run(["tar", "-xzf", kbase, "--strip-components=1", "-C", host,
                    f"{prefix}/scripts/bootstrap-host-tools.sh",
                    *(f"{prefix}/patches/{family}" for family in FAMILIES)], check=True)
    archive = target / "mesa.tar.gz"
    with zipfile.ZipFile(turnip) as bundle, bundle.open(f"upstream/mesa-{MESA}.tar.gz") as raw:
        with archive.open("xb") as out:
            shutil.copyfileobj(raw, out, 1 << 20)
    verify(archive, MESA_SHA)
    subprocess.run(["tar", "-xzf", archive, "--strip-components=1", "-C", mesa], check=True)
    archive.unlink()
    shutil.copyfile(HERE / "aarch64-gnu.ini", target / "aarch64-gnu.ini")

    verify(PATCHES / "series", "7a7b5c41b2215414f2a739385f5ef98135ba23e17f15e53546f4ed01b20e4c81")
    series = [line.split() for line in (PATCHES / "series").read_text().splitlines()
              if line.strip() and not line.startswith("#")]
    for tree, name in series:
        if tree == "zb":
            apply(host, PATCHES / name)
    apply_kbase(host, mesa)
    for tree, name in series:
        # The target of 0007 belonged to csf-v11/059, omitted above.
        if tree == "mesa" and name != "0007-kbase-ring-wait-deferred-sync.diff":
            apply(mesa, PATCHES / name)
    apply(mesa, RELEASE / "0001-rebase-csf-and-jm.patch")
    if any((mesa / path).exists() for path in EXCLUDED):
        raise ValueError("Excluded source present before installing the viewport implementation")
    shutil.copyfile(RELEASE / "vp_runs.cl", mesa / EXCLUDED[0])
    count, sha = tree_digest(mesa)
    if (count, sha) != (12967, TREE_SHA):
        raise ValueError(f"Unexpected Mesa input tree: {count} files, SHA-256 {sha}")
    print(f"Verified {count} Mesa inputs, SHA-256 {sha}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("turnip", type=Path, help="Lunet 0.0.1 Turnip Sources ZIP, or - to download")
    parser.add_argument("kbase", type=Path, help="pinned panvk-kbase-android GitHub source archive")
    parser.add_argument("target", type=Path, help="new directory for the complete build inputs")
    args = parser.parse_args()
    if args.turnip == Path("-"):
        with tempfile.TemporaryDirectory(dir=args.target.parent) as temp:
            prepare(download_turnip(Path(temp)), args.kbase, args.target)
    else:
        prepare(args.turnip, args.kbase, args.target)

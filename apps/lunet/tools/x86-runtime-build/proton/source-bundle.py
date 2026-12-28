#!/usr/bin/env python3
"""Collect corresponding source for a verified build, excluding the Steam SDK."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile

HERE = Path(__file__).resolve().parent
RECIPE = HERE.parent
ROOT = HERE.parents[4]

from verify import TOOL, WINE, digest, verify_archive

sys.path.insert(0, str(RECIPE / "mobile"))
from source import ROOTS, export_tree


README = """# Lunet Wine and Proton Mobile corresponding source

Check the extracted files with `sha256sum -c SHA256SUMS`. Each binary
receipt in `receipts/` identifies its archive and the payload inventory. The package's `notices/DISTRIBUTION.md` lists modifications,
applicable licenses and the separate Steam installation requirements.

## Building

Use an x86-64 Linux build host with Python 3.12, Git, GNU make, patch, tar,
zstd, CMake, Autoconf, Perl, a C/C++ compiler and Wine's host prerequisites.
Set WORK to a new absolute directory without spaces. Run the following from
the extracted source root. The build downloads the pinned SDK and upstream
sources. The proprietary Steamworks SDK and client bridges are excluded from
this source distribution. The upstream Proton fetch is larger than the
selected files consumed by the build.

```sh
export WORK="$(mktemp -d)"
export JOBS=4
mkdir -p "$WORK/dl"
cp upstream/*.tar.gz "$WORK/dl/"
cd apps/lunet/tools/x86-runtime-build
bash build.sh proton-full
bash build.sh proton-verify
```

For a local build using only the included Proton files, first make a working
copy of this source tree. In that copy, archive `upstream/Proton` with
`tar -C upstream -czf "$WORK/dl/Proton-11.0-3.tar.gz" Proton`. Set the hash
on the Proton line of `proton/sources.lock` to that archive's SHA-256 in the
working copy. The source pin and resulting package receipts will change.
The normal build uses the original upstream pins. Rebuilding the SDK still
requires the toolchain and system packages listed in the build locks.

## Contents

* `upstream/` contains the pinned Valve Wine, FFmpeg and GStreamer trees
  in their original archives and the Proton launcher and helper inputs.
  The patch files and the media build flags are under
  `apps/lunet/tools/x86-runtime-build/`.
* `upstream/mobile/` contains pristine FEX, DXVK and VKD3D-Proton sources
  with the exact submodules used. Their commits are in `receipts/`.
  `mobile/source.py` applies the patches and stamps build identifiers.
* `upstream/vendor/` contains ICU source and the Ubuntu source packages
  for Python 3.12, libvpx and libtheora. The corresponding Debian changes
  and upstream archives match the checksums in each source description.
  Use `dpkg-source -x` on the relevant .dsc to extract a patched tree.
* `proton/source-bundle.py` collects the source tree. Supply the build
  directory, the download cache, verified mobile build and its Git cache,
  the unpacked vendor source directory and a new output directory. Pins
  for the vendor source packages are in `proton/vendor.lock`.
"""


def copy(src, dst, sha=None):
    if src.is_symlink() or not src.is_file():
        raise ValueError(f"missing regular file: {src}")
    dst.parent.mkdir(parents=True, exist_ok=True)
    with src.open("rb") as source, dst.open("xb") as output:
        shutil.copyfileobj(source, output)
    if sha and digest(dst) != sha:
        raise ValueError(f"source hash mismatch: {src.name}")
    dst.chmod(0o755 if src.suffix == ".sh" else 0o644)


def copy_proton(src, dst):
    # LICENSE.proton covers the launcher. Do not distribute the SDK headers,
    # generated client bindings or unused third-party projects from this tar.
    required = {"LICENSE", "LICENSE.proton", "proton", "filelock.py", "default_pfx.py",
                "proton_3.7_tracked_files", "FEX_Config.json", "steam_helper/steam.c",
                "steam_helper/Makefile.in", "media/blank.mka", "media/blank.mkv",
                "media/blank.ptna", "media/make_blank_ptna.c", "media/Makefile",
                "fonts/noto/LICENSE", "icu/LICENSE", "icu/README.md",
                "icu/icu-6.8.2-x86.tar.xz", "icu/icu-6.8.2-x86_64.tar.xz"}
    with tarfile.open(src) as archive:
        for item in archive:
            name = item.name.partition("/")[2]
            if name not in required and not re.fullmatch(r"fonts/noto/[\w-]+\.ttf", name):
                continue
            if not item.isfile():
                raise ValueError(f"unexpected Proton link: {name}")
            output = dst / name
            output.parent.mkdir(parents=True, exist_ok=True)
            with archive.extractfile(item) as content, output.open("xb") as stream:
                shutil.copyfileobj(content, stream)
            required.discard(name)
    if required:
        raise ValueError(f"missing Proton sources: {sorted(required)}")


def vendor_sources(vendor, dest):
    for line in (HERE / "vendor.lock").read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        sha, url = line.split()
        src = vendor / url.rsplit("/", 1)[1]
        copy(src, dest / src.name, sha)
        if src.suffix != ".dsc":
            continue
        # Each signed Ubuntu source description names both upstream and Debian inputs.
        checksums = src.read_text().split("Checksums-Sha256:\n", 1)[1].split("\nFiles:", 1)[0]
        for row in checksums.strip().splitlines():
            checksum, _, name = row.split()
            if not re.fullmatch(r"[\w.+-]+\.tar\.(?:xz|gz)", name):
                raise ValueError(f"unexpected source name: {name}")
            copy(vendor / name, dest / name, checksum)


def check_inputs(archive, recipe, mobile):
    def notice(name):
        return subprocess.check_output(["tar", "-xOf", archive, "notices/" + name])

    if notice("mobile-manifest.json") != (mobile / "manifest.json").read_bytes():
        raise ValueError(f"mobile build changed since packaging: {archive.name}")
    for line in notice("proton-inputs.sha256").decode().splitlines():
        sha, name = line.split()
        path = (recipe / name).resolve(strict=True)
        if not path.is_relative_to(recipe.resolve()) or digest(path) != sha:
            raise ValueError(f"build input changed since packaging: {name}")


def assemble(args):
    subprocess.run([sys.executable, "-B", RECIPE / "mobile/verify.py", args.mobile], check=True)
    dest = args.output
    dest.mkdir()
    for name in ("LICENSE", "NOTICE"):
        copy(ROOT / name, dest / name)
    for name in ("Linux-6.14-GPL-2.0.txt", "Linux-6.14-syscall-note.txt"):
        rel = Path("apps/lunet/licenses") / name
        copy(ROOT / rel, dest / rel)
    manifests = dest / "receipts"
    staged = dest / RECIPE.relative_to(ROOT)
    for filename in ("sources.lock", "debs.lock", "build.sh", "dxvk.pins",
                     "tools/proton-prefix.py", "tools/check-wine-mobile.py"):
        copy(RECIPE / filename, staged / filename)
    for folder in ("cross", "patches", "mobile", "proton"):
        for src in sorted((RECIPE / folder).iterdir()):
            if src.suffix in {".sh", ".py", ".c", ".cpp", ".patch", ".lock", ".h", ".ini", ".md"}:
                copy(src, staged / folder / src.name)
    (dest / "README.md").write_text(README)
    for name in (TOOL, WINE):
        archive = args.work / "out" / (name + ".tar.zst")
        receipt = args.work / "out" / (name + ".lock")
        if verify_archive(archive, name) != json.loads(receipt.read_text()):
            raise ValueError(f"archive receipt mismatch: {name}")
        check_inputs(archive, staged, args.mobile)
        copy(receipt, manifests / receipt.name)
    for line in (HERE / "sources.lock").read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        sha, name, _ = line.split()
        src = args.dl / name
        if name.startswith("Proton-"):
            if digest(src) != sha:
                raise ValueError("Proton input mismatch")
            copy_proton(src, dest / "upstream/Proton")
        else:
            copy(src, dest / "upstream" / name, sha)

    vendor_sources(args.vendor, dest / "upstream/vendor")
    copy(args.mobile / "manifest.json", manifests / "mobile-manifest.json")
    mobile = dest / "upstream/mobile"
    mobile.mkdir()
    for project, (rev, url) in ROOTS.items():
        commits = export_tree(project, mobile / project, args.mobile_cache, None, rev, url)
        (manifests / f"{project}-commits.json").write_text(json.dumps(commits, indent=2, sort_keys=True) + "\n")

    with (dest / "SHA256SUMS").open("x") as hashes:
        for path in sorted(dest.rglob("*")):
            if path.is_symlink():
                raise ValueError(f"unexpected source link: {path}")
            if path.is_file() and path != dest / "SHA256SUMS":
                hashes.write(f"{digest(path)}  {path.relative_to(dest).as_posix()}\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("work", "dl", "mobile", "mobile-cache", "vendor", "output"):
        parser.add_argument("--" + option, type=Path, required=True)
    assemble(parser.parse_args())

"""Stage unsigned Linux FEX components and a matching source archive."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from x86_rootfs import assemble, digest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "lunet-devcomp"))
import release_catalog

FEX = dict(id="lunet-fex", slot="x86Emulator", version="2611.1-lunet",
           file="lunet-fex-2611.1-arm64.tar.zst", abi="arm64-v8a", entry="bin/FEXInterpreter")
ROOT = dict(id="lunet-fex-trixie", slot="fexRootfsDir", version="13.8-20261228",
            file="lunet-fex-trixie-20261228-x86_64.tar.zst", abi="x86_64-rootfs-dir", entry=".")
SOURCES = "lunet-fex-2611.1-sources.tar.zst"


def copy(src, dest):
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dest)
    dest.chmod(0o644)


def lunet_notices(dest):
    for name in ("LICENSE", "NOTICE"):
        copy(HERE.parent.parent / name, dest / "Lunet" / name)


def translator(work, dest):
    src = work / "src/fex"
    binaries = {
        "bin/FEXInterpreter": work / "build/Bin/FEX",
        "bin/FEXServer": work / "build/Bin/FEXServer",
    }
    for lib in ("GL", "vulkan"):
        binaries[f"lib/fex-emu/HostThunks/lib{lib}-host.so"] = work / f"thunks/lib{lib}-host.so"
        binaries[f"share/fex-emu/GuestThunks/lib{lib}-guest.so"] = work / f"thunks/lib{lib}-guest.so"
    for name, path in binaries.items():
        data = path.read_bytes()
        machine = 62 if name.endswith("-guest.so") else 183
        if data[:6] != b"\x7fELF\x02\x01" or int.from_bytes(data[18:20], "little") != machine:
            raise ValueError(f"Wrong ELF architecture: {name}")
        if any(marker in data for marker in (b"/root/", b"/mnt/", b"/home/", str(work).encode())):
            raise ValueError(f"Build directory recorded in {name}")
        if machine == 183:
            text = subprocess.check_output(["readelf", "-lW", path], text=True)
            align = [int(s.split()[-1], 16) for s in text.splitlines() if s.strip().startswith("LOAD ")]
            if not align or min(align) < 16384:
                raise ValueError(f"Insufficient ELF alignment: {name}")
        copy(path, dest / name)
        (dest / name).chmod(0o755)
    copy(src / "Data/ThunksDB.json", dest / "share/fex-emu/ThunksDB.json")

    notices = dest / "share/doc/lunet-fex"
    for path in src.rglob("*"):
        if path.is_file() and (path.name.startswith(("LICENSE", "COPYING", "UNLICENSE", "NOTICE"))
                               or path.parent.name == "LICENSES"):
            copy(path, notices / path.relative_to(src))
    # These sources carry their own copyright terms in the file headers.
    for relative in ("External/SoftFloat-3e", "External/cephes/src", "External/drm-headers/include",
                     "ThunkLibs/libGL/glcorearb.h"):
        directory = src / relative
        files = directory.rglob("*") if directory.is_dir() else [directory]
        for path in files:
            if path.is_file():
                copy(path, notices / path.relative_to(src))
    for pkg in ("libx11-dev", "libxcb1-dev", "libgl-dev", "libglx-dev"):
        copy(Path("/usr/share/doc") / pkg / "copyright", notices / "headers" / pkg / "copyright")
    copy(Path("/usr/share/common-licenses/GPL-2"), notices / "GPL-2")
    copy(HERE / "NOTICE", notices / "NOTICE")
    lunet_notices(notices)


def sources(work, dest):
    # Omit unused test trees, GUI artwork and the Windows builtin marker.
    shutil.copytree(work / "src", dest / "src",
                    ignore=shutil.ignore_patterns(".github", ".gitlab-ci.yml", "unittests", "*.png", "*.bin"))
    for name in ("build.sh", "thunks.sh", "NOTICE", "README.md", "x86_rootfs.py", "package.py",
                 "smoke.sh", "probe.c", "generator-order.patch"):
        copy(HERE / name, dest / name)
    copy(HERE.parent.parent / "apps/lunet/tools/x86-runtime-build/mobile/fex.patch", dest / "fex.patch")
    lunet_notices(dest)


def archive(root, path):
    # GNU tar stores hard links by default. Only regular files and child-relative
    # symlinks are valid in bound Lunet components.
    names = sorted(p.name for p in root.iterdir())
    command = ["tar", "--sort=name", "--format=gnu", "--mtime=@0", "--numeric-owner", "--owner=0",
               "--group=0", "--hard-dereference", "--mode=u+rwX,go+rX,go-w", "-cf", "-", "--", *names]
    with path.open("xb") as output, subprocess.Popen(command, cwd=root, stdout=subprocess.PIPE) as tar:
        subprocess.run(["zstd", "-q", "-T2", "-12"], stdin=tar.stdout, stdout=output, check=True)
        if tar.wait():
            raise ValueError(f"Failed to archive {root.name}")
    return {"size": path.stat().st_size, "sha256": digest(path)}


def component(root, out, item):
    unpacked = sum(p.stat().st_size for p in root.rglob("*") if not p.is_symlink() and p.is_file())
    path = out / item["file"]
    record = dict(item, unpackedSize=unpacked, **archive(root, path))
    release_catalog.catalog.entry(record, out, "main")
    release_catalog.check_archive(path, record)
    return record


def package(work, lock, cache, out):
    out.mkdir()
    payloads = out / "payloads"
    payloads.mkdir()
    with tempfile.TemporaryDirectory(dir=work) as temp:
        stage = Path(temp)
        assemble(lock, cache, stage / "x86")
        lunet_notices(stage / "x86/usr/share/doc/lunet-fex")
        translator(work, stage / "emulator")
        entries = [component(stage / "emulator", payloads, FEX), component(stage / "x86", payloads, ROOT)]
        sources(work, stage / "sources")
        matching = archive(stage / "sources", out / SOURCES)
    (out / "components.json").write_text(json.dumps({"components": entries}, indent=2) + "\n")
    (out / "SHA256SUMS").write_text("".join(f"{item['sha256']}  payloads/{item['file']}\n" for item in entries)
                                   + f"{matching['sha256']}  {SOURCES}\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("work", "lock", "cache", "out"):
        parser.add_argument(arg, type=Path)
    args = parser.parse_args()
    package(args.work, args.lock, args.cache, args.out)

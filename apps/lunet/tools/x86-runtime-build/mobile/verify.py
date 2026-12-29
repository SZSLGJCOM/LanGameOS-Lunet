#!/usr/bin/env python3
"""Package or recheck a local mobile build without running its binaries."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile

from source import HERE, RECIPE, ROOTS

ARCHIVES = {
    "dxvk": "lunet-dxvk-3.1.1-mobile-arm64ec.tar.zst",
    "fex": "lunet-fex-2611.1-mobile-arm64ec.tar.zst",
    "vkd3d": "lunet-vkd3d-proton-3.1-mobile-arm64x.tar.zst",
}
EXPORTS = {
    "libarm64ecfex": "BTCpu64NotifyReadFile", "libwow64fex": "BTCpuNotifyReadFile",
    "d3d8": "Direct3DCreate8", "d3d9": "Direct3DCreate9", "d3d10core": "D3D10CoreCreateDevice",
    "d3d11": "D3D11CreateDevice", "dxgi": "CreateDXGIFactory",
    "d3d12": "D3D12CreateDevice", "d3d12core": "D3D12GetInterface",
}
ABI = {"arm64ec": "ARM64EC", "arm64x": "ARM64X", "x86": "i386", "x32": "i386", "x64": "x86-64"}
DXVK = ("d3d9", "d3d10core", "d3d11", "dxgi")
FILES = {
    **{f"dxvk/{abi}/{dll}.dll": ABI[abi] for abi in ("arm64ec", "arm64x", "x32", "x64") for dll in DXVK},
    **{f"dxvk/{abi}/d3d8.dll": ABI[abi] for abi in ("arm64x", "x32")},
    **{f"vkd3d/{abi}/{dll}.dll": ABI[abi] for abi in ("arm64x", "x86", "x64") for dll in ("d3d12", "d3d12core")},
    "fex/aarch64-windows/libarm64ecfex.dll": "ARM64EC",
    "fex/aarch64-windows/libwow64fex.dll": "ARM64",
    "fex/aarch64-unix/libarm64ecfex.so": "AArch64",
    "fex/aarch64-unix/libwow64fex.so": "AArch64",
}
NOTICES = {"fex/LICENSE", "fex/FEXCore/LICENSE", "dxvk/LICENSE", "vkd3d/AUTHORS",
           "vkd3d/COPYING", "vkd3d/LICENSE", "llvm-mingw/LICENSE.TXT"}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def inputs():
    paths = [RECIPE / name for name in ("sources.lock", "debs.lock", "dxvk.pins", "patches/dxvk-sm3.patch",
             "cross/dxvk-arm64ec.ini", "cross/dxvk-i686.ini", "cross/dxvk-x86_64.ini")]
    paths += [HERE / name for name in ("build.sh", "source.py", "verify.py", "fex.patch", "dxvk.patch",
              "vkd3d.patch", "test-runtime.py", "test-fex.cpp", "test-dxvk.cpp", "test-vkd3d.c", "test-unixlib.cpp")]
    return {p.relative_to(RECIPE).as_posix(): digest(p) for p in paths}


def inventory(folder, expected=None):
    if folder.is_symlink() or not folder.is_dir():
        raise ValueError(f"missing or linked directory: {folder}")
    result = {}
    for path in folder.rglob("*"):
        if path.is_symlink() or not (path.is_file() or path.is_dir()):
            raise ValueError(f"unexpected link or special file: {path}")
        if path.is_file():
            result[path.relative_to(folder).as_posix()] = {"sha256": digest(path), "size": path.stat().st_size}
    if expected is not None and set(result) != set(expected):
        raise ValueError(f"unexpected {folder} layout: {sorted(set(result) ^ set(expected))}")
    return result


def check_pe(path, abi):
    # Raw IMAGE_FILE_HEADER.Machine alone aliases ARM64EC to x86-64 and
    # ARM64X to ARM64. Check both views, including each view's export table.
    llvm = os.environ.get("LLVM_READOBJ", "llvm-readobj")
    info = subprocess.check_output([llvm, "--file-header", "--coff-exports", "--coff-imports", path], text=True)
    views = re.split(r"(?m)^[ \t]*Format: COFF-", info)[1:]
    if [v.splitlines()[0] for v in views] != ([abi, "ARM64EC"] if abi == "ARM64X" else [abi]):
        raise ValueError(f"wrong PE architecture: {path}")
    for view in views:
        exports = re.findall(r"Export \{\s+Ordinal: \d+\s+Name: (\S+)", view)
        if EXPORTS[path.stem] not in exports or not re.search(r"TimeDateStamp: .* \(0x0\)", view):
            raise ValueError(f"wrong PE export or timestamp: {path}")
    if path.stem.startswith("lib"):
        raw = path.read_bytes()
        if (raw[64:80] != b"Wine builtin DLL" or b"__wine_unix_call_dispatcher" not in raw
                or path.stem.encode("utf-16-le") not in raw or "Name: ntdll.dll" not in info):
            raise ValueError(f"invalid FEX Wine binding: {path}")


def check_unixlib(path):
    info = subprocess.check_output(["readelf", "-W", "-h", "-l", "-d", "--dyn-syms", path],
                                   text=True, env={**os.environ, "LC_ALL": "C"})
    alignment = [int(line.split()[-1], 16) for line in info.splitlines() if line.strip().startswith("LOAD ")]
    if (not re.search(r"Machine:\s+AArch64", info) or not alignment or min(alignment) < 16384
            or f"Library soname: [{path.name}]" not in info
            or not re.search(r"\b72 OBJECT\s+GLOBAL DEFAULT\s+\d+ __wine_unix_call_funcs\b", info)):
        raise ValueError(f"invalid AArch64 Wine UnixLib: {path}")


def component_tar(stage, name, output):
    with tarfile.open(fileobj=output, mode="w", format=tarfile.GNU_FORMAT) as tar:
        for relative in sorted(FILES):
            component, abi, file = relative.split("/")
            # D3D8 and ARM64X DXVK belong to Proton only. Keep the existing
            # three-directory DXVK component compatible with direct launch.
            if name != component or (name == "dxvk" and (abi == "arm64x" or file == "d3d8.dll")):
                continue
            entry = tarfile.TarInfo(f"{abi}/{file}")
            entry.size = (stage / relative).stat().st_size
            entry.mtime = 1793577600
            with (stage / relative).open("rb") as data:
                tar.addfile(entry, data)


def check_archive(stage, name, path, create):
    # Compare the entire decoded stream, including paths, type, size and
    # padding. Never extract or trust a list of members from the archive.
    with tempfile.TemporaryFile() as expected:
        component_tar(stage, name, expected)
        expected.seek(0)
        if create:
            with path.open("xb") as out:
                subprocess.run(["zstd", "-q", "-T1", "-19", "-c"], stdin=expected, stdout=out, check=True)
            expected.seek(0)
        with subprocess.Popen(["zstd", "-qdc", "--", path], stdout=subprocess.PIPE) as proc:
            while chunk := expected.read(1024 * 1024):
                if proc.stdout.read(len(chunk)) != chunk:
                    raise ValueError(f"archive differs from stage: {path}")
            if proc.stdout.read(1) or proc.wait():
                raise ValueError(f"invalid archive: {path}")


def verify(root, package=None):
    if root.is_symlink() or not root.is_dir():
        raise ValueError(f"missing or linked build: {root}")
    current = inputs()
    if package and json.loads(package.read_bytes()) != current:
        raise ValueError("recipe changed during build")
    files = inventory(root / "stage", FILES)
    notices = inventory(root / "notices")
    if not NOTICES <= notices.keys():
        raise ValueError(f"missing notices: {sorted(NOTICES - notices.keys())}")
    archives = root / "archives"
    if package:
        archives.mkdir()
    else:
        inventory(archives, ARCHIVES.values())
    for relative, abi in FILES.items():
        path = root / "stage" / relative
        if abi == "AArch64":
            check_unixlib(path)
        else:
            check_pe(path, abi)
    for name, archive in ARCHIVES.items():
        check_archive(root / "stage", name, archives / archive, package is not None)
    data = {"schema": 1, "sources": {key: ref[0] for key, ref in ROOTS.items()}, "inputs": current,
            "files": files, "notices": notices, "archives": inventory(archives, ARCHIVES.values())}
    manifest = root / "manifest.json"
    encoded = (json.dumps(data, sort_keys=True, indent=2) + "\n").encode()
    if package:
        with manifest.open("xb") as out:
            out.write(encoded)
    elif manifest.is_symlink() or not manifest.is_file() or manifest.read_bytes() != encoded:
        raise ValueError(f"stale or invalid manifest: {manifest}")
    print(f"PASS {len(files)} binaries, {len(notices)} notices, {len(ARCHIVES)} archives")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("directory", type=Path, nargs="?")
    mode.add_argument("--inputs", action="store_true")
    parser.add_argument("--package", type=Path, metavar="INPUTS")
    args = parser.parse_args()
    if args.inputs:
        print(json.dumps(inputs(), sort_keys=True))
    else:
        verify(args.directory, args.package)

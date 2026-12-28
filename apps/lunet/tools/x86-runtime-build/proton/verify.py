"""Check a fresh Steam tool or a component archive without extracting it."""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import struct
import subprocess
import tarfile

TOOL = "proton-lunet-mobile-arm64"
WINE = "lunet-wine-mobile-arm64"
VERSION = "11.0-3.3"
MANIFEST = "lunet-manifest.json"
MAX_MANIFEST = 2 << 20
MAX_TOTAL = 2 << 30
MAX_FILE = 128 << 20
MAX_ENTRIES = 10000


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check(condition, message):
    if not condition:
        raise ValueError(message)


def valid_name(name):
    path = PurePosixPath(name)
    return (0 < len(name) <= 240 and path.parts and not path.is_absolute() and
            path.as_posix() == name and ".." not in path.parts and
            all(ord(ch) >= 32 and ch not in "\\:" for ch in name))


def required(tool):
    files = "" if tool == WINE else "files/"
    names = {"notices/Lunet/LICENSE", "notices/Lunet/NOTICE", "notices/DISTRIBUTION.md",
             "notices/Proton/steam.LICENSE", "notices/Proton/LICENSE.proton",
             "notices/mobile-manifest.json", "notices/Wine/COPYING.LIB", "notices/sources.lock",
             "notices/proton-inputs.sha256"}
    names.update(files + path for path in ("bin-arm64/wine", "bin-arm64/wineserver",
                 "share/wine/wine.inf", "lib/wine/aarch64-windows/wineboot.exe"))
    if tool == TOOL:
        names.update({"compatibilitytool.vdf", "toolmanifest.vdf", "lunet-proton", "proton",
                      "proton-prefix.py", "lunet_bootstrap.py", "version", "default_pfx.py", "filelock.py",
                      "files/python/bin/python3.12", "files/python/lib/python312.zip",
                      "files/share/fex-emu/Config.json", "files/share/media/blank.mkv",
                      "files/share/fonts/NotoSans-Regular.ttf"})
    for arch in ("aarch64-windows", "i386-windows"):
        for name in ("kernel32.dll", "ntdll.dll", "steam.exe",
                     "winewayland.drv", "winebus.sys", "mfplat.dll", "xinput1_3.dll", "winevulkan.dll"):
            names.add(f"{files}lib/wine/{arch}/{name}")
        if tool == WINE:
            continue
        for group, dlls in (("dxvk", ("d3d8", "d3d9", "d3d10core", "d3d11", "dxgi")),
                            ("vkd3d-proton", ("d3d12", "d3d12core")),
                            ("icu", ("icudt68", "icuuc68", "icuin68"))):
            names.update(f"files/lib/wine/{group}/{arch}/{dll}.dll" for dll in dlls)
    for dll in ("libarm64ecfex", "libwow64fex"):
        names.add(f"{files}lib/wine/aarch64-windows/{dll}.dll")
        names.add(f"{files}lib/wine/aarch64-unix/{dll}.so")
    for name in ("wine", "ntdll.so", "winebus.so", "winewayland.so", "winevulkan.so",
                 "winedmo.so", "winegstreamer.so", "winepulse.so", "winealsa.so"):
        names.add(files + "lib/wine/aarch64-unix/" + name)
    media = "lib/wine/media/" if tool == WINE else "files/lib/aarch64-linux-gnu/"
    plugins = "lib/wine/" if tool == WINE else media
    for name in ("libavcodec.so.58", "libavformat.so.58", "libavutil.so.56", "libgstreamer-1.0.so.0",
                 "libtheoradec.so.1", "libtheoraenc.so.1", "libvpx.so.9"):
        names.add(media + name)
    for plugin in ("libav", "playback", "coreelements", "audioconvert", "audioresample", "videoconvertscale",
                   "isomp4", "matroska", "videoparsersbad"):
        names.add(f"{plugins}gstreamer-1.0/libgst{plugin}.so")
    return names


def check_header(name, header, executable):
    check(PurePosixPath(name).name.lower() not in {
        "lsteamclient.dll", "lsteamclient.so", "steamclient.so", "steamclient.dll",
        "steamclient64.dll", "steam.dll", "steam_api.dll", "steam_api64.dll",
    }, f"Steam-managed file in component: {name}")
    if header.startswith(b"\x7fELF"):
        check(header[:6] == b"\x7fELF\x02\x01" and header[18:20] == b"\xb7\0",
              f"not AArch64 ELF: {name}")
        check(executable, f"non-executable ELF: {name}")
    elif name.startswith(("files/bin-arm64/", "files/lib/wine/aarch64-unix/",
                          "files/lib/wine/media/", "files/lib/wine/gstreamer-1.0/",
                          "files/lib/aarch64-linux-gnu/", "files/python/bin/")):
        check(False, f"missing ELF header: {name}")
    elif name.startswith("files/lib/wine/") and name.endswith((".dll", ".exe", ".sys", ".drv")):
        check(len(header) >= 64 and header[:2] == b"MZ", f"invalid PE: {name}")
        offset = struct.unpack_from("<I", header, 60)[0]
        check(offset + 6 <= len(header) and header[offset:offset + 4] == b"PE\0\0",
              f"missing PE header: {name}")
        # An ARM64EC-only DLL uses the x64 machine number and describes EC
        # in LoadConfig. The mobile verifier separately checks its EC exports.
        ec_only = name in ("files/lib/wine/aarch64-windows/libarm64ecfex.dll",
                           "files/lib/wine/aarch64-windows/xtajit64.dll")
        expected = 0x14C if "/i386-windows/" in name else 0x8664 if "/icu/" in name or ec_only else 0xAA64
        check(struct.unpack_from("<H", header, offset + 4)[0] == expected, f"wrong PE machine: {name}")
    elif name == "lunet-proton":
        check(executable and header.startswith(b"#!/bin/sh\n"), "invalid launcher")
    elif name == "compatibilitytool.vdf":
        check(f'"{TOOL}"'.encode() in header, "wrong tool id")
    elif name == "toolmanifest.vdf":
        check(b'"/lunet-proton %verb%"' in header and b"require_tool_appid" not in header,
              "unexpected Steam dependencies")
    elif name == "version":
        check(header.strip().endswith(f" {TOOL}-{VERSION}".encode()), "wrong version")


def verify_files(entries, tool=TOOL):
    found, seen, total, data = {}, set(), 0, None
    for name, size, mode, stream in entries:
        check(valid_name(name) and name not in seen and len(seen) < MAX_ENTRIES, f"invalid or duplicate path: {name}")
        seen.add(name)
        if stream is None:
            check(mode == 0o755 and not size, f"unexpected directory: {name}")
            continue
        total += size
        check(0 <= size <= MAX_FILE and total <= MAX_TOTAL and mode in (0o644, 0o755), f"invalid file: {name}")
        if name == MANIFEST:
            check(size <= MAX_MANIFEST and mode == 0o644, "invalid manifest")
            data = stream.read()
            continue
        check(not name.startswith(("files/share/default_pfx", "dist/", "user_settings.")),
              f"mutable Steam data in component: {name}")
        head = stream.read(65536)
        check_header("files/" + name if tool == WINE else name, head, bool(mode & 0o100))
        sha = hashlib.sha256(head)
        length = len(head)
        while block := stream.read(1 << 20):
            length += len(block)
            sha.update(block)
        check(length == size, f"truncated file: {name}")
        found[name] = [name, size, mode == 0o755, sha.hexdigest()]
    missing = required(tool).difference(found)
    check(not missing, f"missing modules: {sorted(missing)}")
    check(data, "missing manifest")
    expected = dict(schema=1, id=tool, version=VERSION, files=[found[key] for key in sorted(found)])
    check(data == (json.dumps(expected, separators=(",", ":")) + "\n").encode(), "manifest mismatch")
    return {"schema": 1, "id": tool, "version": VERSION, "manifestSha256": hashlib.sha256(data).hexdigest(),
            "files": len(found), "unpackedBytes": total}


def verify_tree(root, tool=TOOL):
    def entries():
        for path in sorted(root.rglob("*")):
            check(not path.is_symlink(), f"unexpected symlink: {path}")
            info = path.stat()
            name = path.relative_to(root).as_posix()
            if path.is_dir():
                yield name, 0, info.st_mode & 0o7777, None
            else:
                check(path.is_file() and info.st_nlink == 1, f"unexpected special file: {path}")
                with path.open("rb") as stream:
                    yield name, info.st_size, info.st_mode & 0o7777, stream
    return verify_files(entries(), tool)


def verify_archive(path, tool=TOOL):
    def entries(archive):
        for entry in archive:
            check(entry.isdir() or entry.isfile(), f"unexpected archive link: {entry.name}")
            stream = archive.extractfile(entry) if entry.isfile() else None
            yield entry.name, entry.size, entry.mode, stream

    with subprocess.Popen(["zstd", "-qdc", "--", path], stdout=subprocess.PIPE) as proc:
        try:
            with tarfile.open(fileobj=proc.stdout, mode="r|") as tar:
                result = verify_files(entries(tar), tool)
            while tail := proc.stdout.read(1 << 20):
                check(not tail.strip(b"\0"), "unexpected trailing data")
        finally:
            proc.stdout.close()
        check(proc.wait() == 0, "invalid zstd archive")
    result["archiveSha256"] = digest(path)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wine", action="store_const", dest="tool", const=WINE, default=TOOL)
    parser.add_argument("path", type=Path)
    parser.add_argument("receipt", type=Path, nargs="?")
    args = parser.parse_args()
    verify = verify_tree if args.path.is_dir() else verify_archive
    receipt = verify(args.path, args.tool)
    if args.receipt:
        expected = json.loads(args.receipt.read_text())
        # The app lists older installed trees as well. Only current can be installed.
        check(receipt == expected.get("current", expected), "build receipt mismatch")
    print(json.dumps(receipt, indent=2))

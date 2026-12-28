"""Run trusted, self-built PE probes in a fresh Lunet cache. No APK install."""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import shlex
import struct
import subprocess
import tarfile
import tempfile
import zlib

from verify import TOOL, check, digest, verify_files

APP = "com.langame.lunet"
HERE = Path(__file__).resolve().parent
CACHE = re.compile(r"/data/(?:user/0|data)/com\.langame\.lunet/cache/lunet-proton\.[a-zA-Z0-9]{8}")


def verify_bundle(path, receipt):
    def entries(archive):
        for item in archive:
            if item.name == TOOL and item.isdir():
                continue
            check(item.name.startswith(TOOL + "/") and (item.isfile() or item.isdir()), "foreign member")
            yield (item.name[len(TOOL) + 1:], item.size, item.mode,
                   archive.extractfile(item) if item.isfile() else None)
    with tarfile.open(path, "r:gz") as archive:
        result = verify_files(entries(archive))
    check(all(receipt.get(k) == v for k, v in result.items()), "wrong tool receipt")


def verify_frame(png):
    # wl_smoke uses RGBA8, filter 0 and a single IDAT chunk. Wine may pad
    # the buffer on all sides, so verify all 320x200 client pixels by row.
    check(png.startswith(b"\x89PNG\r\n\x1a\n") and png[24:26] == b"\x08\x06", "unexpected frame format")
    width, height = struct.unpack_from(">II", png, 16)
    check(320 <= width <= 4096 and 200 <= height <= 4096, "unexpected buffer size")
    stride = width * 4 + 1
    start = png.index(b"IDAT") + 4
    raw = zlib.decompressobj().decompress(png[start:], height * stride + 1)
    check(len(raw) == height * stride and not any(raw[::stride]), "invalid RGBA rows")
    target = bytes.fromhex("115395ff") * 160 + bytes.fromhex("efb135ff") * 160
    positions = [(y, raw[y * stride + 1:(y + 1) * stride].find(target)) for y in range(height)]
    rows = [(y, x) for y, x in positions if x >= 0 and x % 4 == 0]
    check(len(rows) == 200 and all(p == (rows[0][0] + i, rows[0][1]) for i, p in enumerate(rows)),
          "GDI pixels did not match the Wayland buffer")
    print(f"Wayland {width}x{height}, 64000/64000 client pixels verified")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--serial", required=True)
    parser.add_argument("--tool", type=Path, required=True, help="standalone .tar.gz, never a Steam library")
    parser.add_argument("--receipt", type=Path, required=True, help="corresponding component .lock")
    parser.add_argument("--probes", type=Path, required=True, help="trusted build-probes.sh output")
    parser.add_argument("--wl-smoke", type=Path, help="Lunet wl_smoke (guest glibc ARM64 executable)")
    parser.add_argument("--steam-bridge", action="store_true",
                        help="test steam.exe offline with the installed Steam client and official ARM64 Proton bridge")
    parser.add_argument("--rootfs-sha", help="choose a particular installed SteamOS root if several exist")
    parser.add_argument("--keep", action="store_true", help="keep the isolated cache for diagnostics")
    args = parser.parse_args()
    if args.steam_bridge and not args.wl_smoke:
        parser.error("--steam-bridge needs --wl-smoke")
    adb = [args.adb, "-s", args.serial, "shell", "-T"]

    def command(*argv, source=None, timeout=300):
        proc = subprocess.run(adb + [shlex.join(argv)], stdin=source, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, timeout=timeout)
        output = proc.stdout.decode("utf-8", "replace").strip()
        if proc.returncode:
            raise RuntimeError(f"device command failed ({proc.returncode})\n{output[-4000:]}")
        return output

    def shell(script, *params, source=None):
        return command("run-as", APP, "/system/bin/sh", "-c",
                       "set -eu; umask 077; " + script, "probe", *params, source=source)

    receipt = json.loads(args.receipt.read_text())
    verify_bundle(args.tool, receipt)
    checksum = digest(args.tool)
    probes = dict(line.split()[::-1] for line in (args.probes / "SHA256SUMS").read_text().splitlines())
    check(set(probes) == {"arm64.exe", "x64.exe", "x86.exe", "window.exe", "check-media"}, "unexpected probes")
    for name, sha in probes.items():
        check(digest(args.probes / name) == sha, f"stale probe {name}")
    base = command("pm", "path", APP).splitlines()[0]
    check(base.startswith("package:/data/app/") and base.endswith("/base.apk"), "missing native helper")
    native = base[8:-len("/base.apk")] + "/lib/arm64"
    roots = shell('for r in "$PWD"/files/components/trees/lunet-rootfs-steamos-aarch64/*; do '
                  '[ ! -L "$r" ] && [ -f "$r/usr/lib/ld-linux-aarch64.so.1" ] && echo "$r"; done').splitlines()
    if args.rootfs_sha:
        roots = [root for root in roots if root.endswith("/" + args.rootfs_sha)]
    check(len(roots) == 1 and re.fullmatch(r"[a-f0-9]{64}", roots[0].split("/")[-1]), "ambiguous guest root")
    root = roots[0]
    cache = shell('mktemp -d "$PWD/cache/lunet-proton.XXXXXXXX"')
    check(CACHE.fullmatch(cache), f"unexpected cache path {cache!r}")
    print(f"Cache {cache}", flush=True)
    shell('cd "$1"; echo "$2" > .probe; mkdir -p root/work', cache, checksum)

    def transfer(path, rel, sha):
        with path.open("rb") as data:
            if os.name == "nt":
                # Windows adb can interpret 0x1a as EOF on the shell input.
                # Use a bounded-memory text stream, then verify the real bytes.
                with tempfile.TemporaryFile() as encoded:
                    while block := data.read(3 * 1024 * 1024):
                        encoded.write(base64.b64encode(block))
                    encoded.seek(0)
                    result = shell('set -C; base64 -d > "$1"; sha256sum "$1"', cache + "/" + rel, source=encoded)
            else:
                result = shell('set -C; cat > "$1"; sha256sum "$1"', cache + "/" + rel, source=data)
        check(result.split()[0] == sha, f"transfer failed for {path.name}")

    transfer(args.tool, "tool.tar.gz", checksum)
    for name, sha in probes.items():
        transfer(args.probes / name, "root/work/" + name, sha)
    if args.wl_smoke:
        transfer(args.wl_smoke, "root/work/wl_smoke", digest(args.wl_smoke))
    print("Verified transfer", flush=True)
    shell('''
        set -o pipefail
        cd "$1"
        mkdir -p root/root root/tmp root/run/lunet root/dev/shm root/var/tmp root/home root/usr root/bin \\
            root/lib root/etc root/opt/steam/steamapps/compatdata/0 root/opt/steam/compatibilitytools.d
        for f in passwd group nsswitch.conf; do cp "$2/etc/$f" "root/etc/$f"; done
        echo 00000000000040008000000000000001 > root/etc/machine-id
        chmod 755 root/work/check-media root/work/*.exe
        gzip -dc tool.tar.gz | tar -xf - -C root/opt/steam/compatibilitytools.d
        rm tool.tar.gz
    ''', cache, root)
    print("Running isolated checks", flush=True)
    output = shell((HERE / "check-device.sh").read_text(), native, cache, root,
                   "bridge" if args.steam_bridge else "standalone")
    print(output)
    check(output.endswith("LUNET_DEVICE_OK"), "incomplete device run")
    if args.wl_smoke:
        verify_frame(base64.b64decode(shell('base64 "$1/root/work/probe.png"', cache)))
    if not args.keep:
        shell('test ! -L "$1" && test "$(cat "$1/.probe")" = "$2" && rm -rf -- "$1"', cache, checksum)


if __name__ == "__main__":
    main()

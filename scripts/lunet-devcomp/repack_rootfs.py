#!/usr/bin/env python3
"""Append files to a rootfs .tar.zst (root-owned, fixed mtime) and recompress. Needs the zstd CLI.

usage: repack_rootfs.py [--replace] IN.tar.zst OUT.tar.zst HOST_FILE:/guest/path[:mode] ...

--replace drops existing entries at the given guest paths (e.g. a library symlink) instead of
refusing them; without it an existing path is an error.
"""
import io, os, subprocess, sys, tarfile

MTIME = 1793404800  # 2026-10-31T00:00:00Z, keeps output reproducible


def add_dirs(tar, seen, guest):
    parts = guest.strip("/").split("/")[:-1]
    for i in range(1, len(parts) + 1):
        name = "./" + "/".join(parts[:i])
        if name in seen:
            continue
        info = tarfile.TarInfo(name)
        info.type, info.mode, info.mtime = tarfile.DIRTYPE, 0o755, MTIME
        tar.addfile(info)
        seen.add(name)


def main():
    args = sys.argv[1:]
    replace = bool(args) and args[0] == "--replace"
    if replace:
        args = args[1:]
    if len(args) < 3:
        sys.exit(__doc__)
    src, dst, specs = args[0], args[1], args[2:]
    raw = subprocess.run(["zstd", "-dc", src], check=True, capture_output=True).stdout
    buf = io.BytesIO(raw)
    if replace:
        drop = {"." + s.split(":")[1] for s in specs}
        out = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="r:") as t, tarfile.open(fileobj=out, mode="w:", format=tarfile.GNU_FORMAT) as o:
            for m in t.getmembers():
                if m.name.rstrip("/") not in drop:
                    o.addfile(m, t.extractfile(m) if m.isfile() else None)
        buf = io.BytesIO(out.getvalue())
    with tarfile.open(fileobj=buf, mode="r:") as t:
        seen = {m.name.rstrip("/") for m in t.getmembers()}
    buf.seek(0)
    with tarfile.open(fileobj=buf, mode="a:", format=tarfile.GNU_FORMAT) as t:
        for spec in specs:
            host, guest, *mode = spec.split(":")
            name = "." + guest
            if name in seen:
                sys.exit(f"{guest} already in archive")
            add_dirs(t, seen, guest)
            info = t.gettarinfo(host, arcname=name)
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            info.mtime = MTIME
            info.mode = int(mode[0], 8) if mode else 0o644
            with open(host, "rb") as f:
                t.addfile(info, f)
    subprocess.run(["zstd", "-19", "-T0", "-q", "-f", "-o", dst], input=buf.getvalue(), check=True)
    print(f"wrote {dst}")


if __name__ == "__main__":
    main()

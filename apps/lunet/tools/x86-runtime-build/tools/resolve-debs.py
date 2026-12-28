#!/usr/bin/env python3
"""Regenerate debs.lock from Debian/Ubuntu Packages indexes (maintainer tool).

Usage: resolve-debs.py ARCH MIRROR INDEX[,INDEX...] PKG... >> debs.lock
Later indexes override earlier ones (pass main first, then -updates).
Only the named packages are resolved; dependencies are listed explicitly in
build.sh so the sysroot stays minimal and reviewable.
"""
import lzma
import sys


def parse(path):
    with lzma.open(path, "rt", encoding="utf-8") as fh:
        for stanza in fh.read().split("\n\n"):
            fields = {}
            for line in stanza.splitlines():
                if line[:1] not in (" ", "") and ":" in line:
                    key, value = line.split(":", 1)
                    fields[key] = value.strip()
            if "Package" in fields:
                yield fields


def main():
    arch, mirror, indexes, pkgs = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4:]
    best = {}
    for index in indexes.split(","):
        for fields in parse(index):
            best[fields["Package"]] = fields
    missing = [p for p in pkgs if p not in best]
    if missing:
        sys.exit(f"not in index: {' '.join(missing)}")
    for pkg in pkgs:
        f = best[pkg]
        print(f"{arch} {pkg} {f['Version']} {f['SHA256']} {mirror}/{f['Filename']}")


if __name__ == "__main__":
    main()

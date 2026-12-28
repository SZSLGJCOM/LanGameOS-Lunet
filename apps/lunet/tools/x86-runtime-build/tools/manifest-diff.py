#!/usr/bin/env python3
"""Compare a rebuilt w11pkg tree with the baseline, entry by entry.

Usage: manifest-diff.py BASELINE_ROOT NEW_ROOT LLVM_BIN_DIR > manifest-diff.tsv
Columns: category, path, baseline, new. Categories: missing, extra, type, link,
size, exports (PE export names or ELF defined dynamic symbols differ),
same-size (different contents), identical (byte-for-byte match).
A summary per category and top-level directory is printed to stderr.
"""
import collections
import filecmp
import os
import subprocess
import sys


def walk(root):
    def fail(error):
        raise error

    out = {}
    for dirpath, dirnames, filenames in os.walk(root, onerror=fail):
        for name in dirnames + filenames:
            full = os.path.join(dirpath, name)
            rel = os.path.relpath(full, root)
            if os.path.islink(full):
                out[rel] = ("link", os.readlink(full))
            elif os.path.isdir(full):
                out[rel] = ("dir", None)
            else:
                out[rel] = ("file", os.path.getsize(full))
    return out


def symbols(path, llvm):
    with open(path, "rb") as fh:
        magic = fh.read(4)
        if magic[:2] == b"MZ":
            # Wine's bitmap fonts are 16-bit NE files, not COFF images.
            fh.seek(0x3C)
            fh.seek(int.from_bytes(fh.read(4), "little"))
            if fh.read(2) == b"NE":
                return None
    if magic[:2] == b"MZ":
        cmd = [f"{llvm}/llvm-readobj", "--coff-exports", path]
        text = subprocess.check_output(cmd, text=True)
        return sorted(line.split(":", 1)[1].strip() for line in text.splitlines() if line.strip().startswith("Name:"))
    if magic == b"\x7fELF":
        cmd = [f"{llvm}/llvm-nm", "-D", "--defined-only", "--format=just-symbols", path]
        return sorted(subprocess.check_output(cmd, text=True).split())
    return None


def main():
    base_root, new_root, llvm = sys.argv[1:4]
    base, new = walk(base_root), walk(new_root)
    counts = collections.Counter()
    for rel in sorted(set(base) | set(new)):
        b, n = base.get(rel), new.get(rel)
        if n is None:
            cat = "missing"
        elif b is None:
            cat = "extra"
        elif b[0] != n[0]:
            cat = "type"
        elif b[0] == "link":
            cat = "link" if b[1] != n[1] else None
        elif b[0] == "dir":
            cat = None
        elif filecmp.cmp(os.path.join(base_root, rel), os.path.join(new_root, rel), shallow=False):
            cat = "identical"
        else:
            sb = symbols(os.path.join(base_root, rel), llvm)
            sn = symbols(os.path.join(new_root, rel), llvm)
            if sb != sn:
                cat = "exports"
                gone = sorted(set(sb or []) - set(sn or []))
                added = sorted(set(sn or []) - set(sb or []))
                b = (b[1], "-" + ",".join(gone[:8]))
                n = (n[1], "+" + ",".join(added[:8]))
            else:
                cat = "size" if b[1] != n[1] else "same-size"
        if cat is None:
            continue
        top = "/".join(rel.split("/")[:4])
        counts[(cat, top)] += 1
        print(f"{cat}\t{rel}\t{b[1] if b else ''}\t{n[1] if n else ''}")
    print(f"baseline entries: {len(base)}, new entries: {len(new)}", file=sys.stderr)
    for (cat, top), num in sorted(counts.items()):
        print(f"{cat:10} {num:5}  {top}", file=sys.stderr)


if __name__ == "__main__":
    main()

"""Check the default host-export series against an already profile-patched Mesa tree.

Only affected source files are copied into a new destination; the reference tree
is never edited. This validates patch application, not driver compilation/device use.
"""

import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess


PATCHES = Path(__file__).resolve().parents[1] / "patches"


def verify(source: Path, destination: Path):
    series = []
    for line in (PATCHES / "series").read_text(encoding="utf-8").splitlines():
        line = line.split("#", 1)[0].strip()
        if line:
            tree, filename = line.split()
            if tree == "mesa":
                series.append(PATCHES / filename)
    hostexport = [path for path in series if path.parent.name == "hostexport"]
    if [path.name[:4] for path in hostexport] != [f"{number:04}" for number in range(1, 14)]:
        raise ValueError("The default Mesa series must include hostexport 0001-0013 in order")
    files = set()
    for patch in series:
        for relative in re.findall(r"^--- a/(.+)$", patch.read_text(encoding="utf-8"), re.M):
            path = Path(relative)
            if path.is_absolute() or ".." in path.parts:
                raise ValueError(f"Unsafe patch source path: {relative}")
            if (source / path).is_file():
                files.add(path)
    if destination.exists() or destination.is_relative_to(source) or source.is_relative_to(destination):
        raise ValueError("Choose a new destination outside the reference Mesa tree")
    destination.mkdir(parents=True, exist_ok=False)
    source_hashes = {}
    for relative in sorted(files):
        original = source / relative
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(original, target)
        source_hashes[relative.as_posix()] = hashlib.sha256(original.read_bytes()).hexdigest()
    applied = []
    for patch in series:
        for arguments in (("--check",), ()):
            subprocess.run(["git", "apply", *arguments, str(patch)], cwd=destination, check=True)
        applied.append({"path": patch.relative_to(PATCHES).as_posix(),
                        "sha256": hashlib.sha256(patch.read_bytes()).hexdigest()})
    receipt = {"scope": "patch-application-only", "reference_tree": str(source),
               "source_files": source_hashes, "applied": applied,
               "driver_compiled": False, "device_validated": False}
    (destination / "patch-application.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"destination": str(destination), "files": len(files), "applied": len(applied)}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mesa-tree", required=True, type=Path)
    parser.add_argument("--destination", required=True, type=Path)
    args = parser.parse_args()
    verify(args.mesa_tree.resolve(strict=True), args.destination.resolve())

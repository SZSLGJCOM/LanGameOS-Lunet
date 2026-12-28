#!/usr/bin/env python3
"""List the files and declared licenses in a PanVK-kbase profile's patches."""

import json
from pathlib import Path
import re
import sys


# Both git and plain unified diffs occur upstream. Some headers have no hunk.
HEADER = re.compile(
    r"^--- (a/[^\t\n]+|/dev/null)(?:\t.*)?\n"
    r"\+\+\+ (b/[^\t\n]+|/dev/null)(?:\t.*)?\n(?=@@ )",
    re.MULTILINE,
)
SPDX = re.compile(r"SPDX-License-Identifier:\s*([^*\n]+?)\s*(?:\*/)?$")
GPL = re.compile(r"\bGPL\b|General Public")


def profile_series(root, profile):
    config = json.loads((root / "profiles" / f"{profile}.json").read_text(encoding="utf-8"))
    families = ["common", "android", "kbase-common", "app-loader", "wsi"]
    arch = config["panArch"]
    if config["frontend"] == "CSF":
        families.extend(["csf", f"csf-v{arch}"])
    else:
        families.append(f"jm-v{arch}")
    if profile == "g615-v11-csf":
        families.extend(["jm-v9", "jm-v7"])
    return families


def patch_rows(patch):
    text = patch.read_text(encoding="utf-8", errors="replace")
    headers = list(HEADER.finditer(text))
    if not headers:
        raise ValueError(f"{patch}: no unified diff hunks found")

    files = {}
    notes = []
    for i, header in enumerate(headers):
        before, after = header.groups()
        if after == "/dev/null":
            name, kind = before[2:], "deleted"
        else:
            name, kind = after[2:], "new" if before == "/dev/null" else "modified"
        _, licenses = files.setdefault(name, (kind, set()))
        end = headers[i + 1].start() if i + 1 < len(headers) else len(text)
        for line in text[header.end():end].splitlines():
            if not line.startswith("+") or line.startswith("+++ "):
                continue
            if match := SPDX.search(line):
                licenses.add(match[1])
            if GPL.search(line) and len(notes) < 4:
                notes.append(line[:100].expandtabs())

    for name, (kind, licenses) in files.items():
        yield name, kind, ";".join(sorted(licenses)) or "-"
    if notes:
        yield "<added lines mentioning GPL>", "note", " | ".join(notes)


def copied_rows(folder):
    for path in sorted(folder.rglob("*")):
        if not path.is_file() or path.name == "README":
            continue
        head = path.read_text(encoding="utf-8", errors="replace").splitlines()[:15]
        licenses = [m[1] for line in head if (m := SPDX.search(line))]
        notice = next((line.strip(" */") for line in head if "Copyright" in line), "")
        detail = ";".join(licenses) or "NONE"
        if notice:
            detail += " | " + notice.expandtabs()
        yield path.relative_to(folder).as_posix(), "copied", detail


def audit(root, profile):
    families = profile_series(root, profile)
    print("series:", *families)
    for family in families:
        folder = root / "patches" / family
        for patch in sorted(folder.glob("*.patch")):
            for row in patch_rows(patch):
                print(family, patch.name, *row, sep="\t")
        for row in copied_rows(folder / "files"):
            print(family, "files/", *row, sep="\t")


if __name__ == "__main__":
    audit(Path(sys.argv[1]), sys.argv[2])

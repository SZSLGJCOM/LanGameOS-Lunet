#!/usr/bin/env python3
"""Exercise rejection paths in a private copy of a real mobile package."""

from contextlib import contextmanager
import json
from pathlib import Path
import shutil
import sys
import tempfile

import verify


@contextmanager
def reject(reason):
    try:
        yield
    except ValueError as error:
        if reason not in str(error):
            raise
        print(f"PASS reject {reason}")
    else:
        raise AssertionError(f"accepted {reason}")


def main(build):
    verify.verify(build)
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp) / "mobile"
        root.mkdir()
        for name in ("stage", "notices", "archives"):
            shutil.copytree(build / name, root / name)
        manifest = root / "manifest.json"
        original = (build / "manifest.json").read_bytes()
        manifest.write_bytes(original)

        stage = root / "stage"
        extra = stage / "dxvk/x32/unexpected.dll"
        extra.touch()
        with reject("layout"):
            verify.verify(root)
        extra.unlink()
        extra.symlink_to("dxgi.dll")
        with reject("link"):
            verify.verify(root)
        extra.unlink()

        license = root / "notices/fex/LICENSE"
        license.unlink()
        with reject("missing notices"):
            verify.verify(root)
        shutil.copyfile(build / "notices/fex/LICENSE", license)

        # These two PE headers both report AMD64 before parsing the load config.
        dll = stage / "dxvk/arm64ec/d3d11.dll"
        shutil.copyfile(stage / "dxvk/x64/d3d11.dll", dll)
        with reject("wrong PE architecture"):
            verify.verify(root)
        shutil.copyfile(build / "stage/dxvk/arm64ec/d3d11.dll", dll)

        archive = root / "archives" / verify.ARCHIVES["fex"]
        shutil.copyfile(root / "archives" / verify.ARCHIVES["dxvk"], archive)
        with reject("archive differs from stage"):
            verify.verify(root)
        shutil.copyfile(build / "archives" / archive.name, archive)

        data = json.loads(original)
        data["sources"]["fex"] = "0" * 40
        manifest.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        with reject("invalid manifest"):
            verify.verify(root)

        stale = Path(temp) / "inputs.json"
        stale.write_text("{}", encoding="utf-8")
        with reject("recipe changed"):
            verify.verify(root, stale)


if __name__ == "__main__":
    main(Path(sys.argv[1]))

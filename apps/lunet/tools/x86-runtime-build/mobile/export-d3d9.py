"""Stage the verified Mobile D3D9 pair for APKs that support existing Steam tools."""
import argparse
import json
from pathlib import Path
import shutil

from verify import digest, verify


def export(build, dest):
    verify(build)
    root = Path(__file__).resolve().parents[5]
    pins = json.loads((root / "crates/lunet-core/src/steam_proton/mobile-d3d9.json").read_bytes())
    files = {}
    for entry in pins:
        abi = {"aarch64-windows": "arm64x", "i386-windows": "x32"}[entry["arch"]]
        dll = build / "stage/dxvk" / abi / "d3d9.dll"
        if dll.stat().st_size != entry["size"] or digest(dll) != entry["sha256"]:
            raise ValueError(f"{abi} D3D9 does not match the reviewed Mobile build")
        files[entry["file"]] = dll
    dest.mkdir()
    for name, dll in files.items():
        shutil.copyfile(dll, dest / name)
    with (dest / "dxvk-d3d9-notices.txt").open("xb") as out:
        out.write(b"DXVK (Lunet build). Source and changes: apps/lunet/tools/x86-runtime-build\n")
        for group in ("dxvk", "llvm-mingw"):
            for path in sorted((build / "notices" / group).rglob("*")):
                if path.is_file():
                    out.write(b"\n--- " + path.relative_to(build / "notices").as_posix().encode() + b" ---\n")
                    out.write(path.read_bytes())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mobile_build", type=Path)
    parser.add_argument("new_output_dir", type=Path)
    args = parser.parse_args()
    export(args.mobile_build, args.new_output_dir)

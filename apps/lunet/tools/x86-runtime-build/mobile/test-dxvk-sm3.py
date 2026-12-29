#!/usr/bin/env python3
"""Exercise the patched D3D9 constant layout and converter on x86_64 Linux."""

import argparse
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile


def build(dxvk, tmp):
    dxbc = dxvk / "subprojects/dxbc-spirv"
    build_dir = tmp / "compiler"
    subprocess.run(["meson", "setup", build_dir, dxbc, "--wrap-mode=nodownload",
                    "--buildtype=debug", "-Db_ndebug=false", "-Denable_tools=true"],
                   env={**os.environ, "CC": "gcc", "CXX": "g++"}, check=True)
    subprocess.run(["ninja", "-C", build_dir, "-j", os.environ.get("JOBS", "4"),
                    "tools/dxbc_compiler"], check=True)
    analysis = tmp / "analysis"
    # Use DXVK's own native D3D headers and constant layout, no Windows runtime.
    subprocess.run(["g++", "-std=c++17", "-msse3", "-pthread", "-I.", "-Iinclude",
                    "-Iinclude/spirv/include", "-Iinclude/native", "-Iinclude/native/windows",
                    "-Iinclude/native/directx", "-Iinclude/vulkan/include", "-I", dxbc,
                    Path(__file__).resolve().with_suffix(".cpp"),
                    "src/d3d9/d3d9_shader_analysis.cpp", "src/d3d9/d3d9_constant_copy.cpp",
                    build_dir / "libdxbc_spv.a", "-o", analysis], cwd=dxvk, check=True)
    return build_dir / "tools/dxbc_compiler", analysis


def shader(model, inline, indirect, swizzle):
    # def c7, 1, -1, 2, 3. The negative channel is lost if dst.xyzw
    # (mask 0xf) is incorrectly decoded as the source swizzle .wwxx.
    words = [0xffff0000 | model << 8]
    if inline:
        words += [0x05000051, 0xa00f0007, 0x3f800000, 0xbf800000, 0x40000000, 0x40400000]
    if indirect:
        words += [0x02000001, 0x800f0000, 0xa0e40007]  # mov r0, c7
    words += [0x01000041, 0x800f0000 if indirect else 0xa00f0007]  # texkill r0 / c7
    words += [0x02000001, 0x800f0800, 0xa0000001 | swizzle << 16]  # mov oC0, c1
    words += [0x0000ffff]
    return struct.pack(f"<{len(words)}I", *words)


def test(dxvk, tmp):
    compiler, analysis = build(dxvk, tmp)
    validator = shutil.which("spirv-val")

    def compile_shader(code):
        src, dst = tmp / "shader.ps", tmp / "shader.spv"
        src.write_bytes(code)
        dst.unlink(missing_ok=True)
        # Omit shader debug names for comparison. Host assertions stay enabled.
        subprocess.run([compiler, "--no-debug", "--spv", dst, src], cwd=tmp, check=True)
        subprocess.run([analysis], input=code, cwd=tmp, check=True)
        if validator:
            subprocess.run([validator, dst], check=True)
        binary = dst.read_bytes()
        if not binary.startswith(b"\x03\x02\x23\x07"):
            raise ValueError("missing SPIR-V magic")
        return binary

    for model in (2, 3):
        for inline in (False, True):
            name = f"ps_{model}_0 {'immediate' if inline else 'uniform'}"
            direct = compile_shader(shader(model, inline, False, 0x1b))  # c1.wzyx
            via_temp = compile_shader(shader(model, inline, True, 0x1b))
            identity = compile_shader(shader(model, inline, False, 0xe4))  # c1.xyzw
            if direct != via_temp:
                raise ValueError(f"{name}: texkill c7 must match mov r0, c7 + texkill r0")
            if direct == identity:
                raise ValueError(f"{name}: lost source swizzle")
            print(f"PASS {name}", flush=True)
    print("PASS 12 SPIR-V validations" if validator else "spirv-val unavailable, skipped validation")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dxvk", type=Path, help="patched DXVK source tree")
    with tempfile.TemporaryDirectory() as tmp:
        test(parser.parse_args().dxvk.resolve(strict=True), Path(tmp))

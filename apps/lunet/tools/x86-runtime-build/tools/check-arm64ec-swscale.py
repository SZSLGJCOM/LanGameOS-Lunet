#!/usr/bin/env python3
"""Exercise Wine's ARM64EC YUV-to-RGB assembly against the separate AArch64 kernels."""
import argparse
import platform
import shutil
import subprocess
import tempfile
from pathlib import Path


def kernels(source, prefix):
    # Only translate the symbol declarations from FFmpeg's object format to ELF.
    # Arithmetic, stack argument offsets, loop bodies, pixel stores and strides stay intact.
    macros = r"""
.macro function name, export=0
.text
.p2align 2
.global \name
\name:
.endm
.macro endfunc
.endm
"""
    text = source.read_text().replace('#include "libavutil/aarch64/asm.S"', macros)
    return text.replace("function ff_", f"function {prefix}_").replace("# from here use", "// from here use")


def harness():
    formats = ["argb", "rgba", "abgr", "bgra", "gbrp", "rgb24", "bgr24"]
    declarations, cases = [], []
    for src in ["nv12", "nv21", "yuv420p", "yuv422p", "yuva420p"]:
        for dst in formats[:4] if src == "yuva420p" else formats:
            name = f"{src}_to_{dst}_neon"
            channels = 1 if dst == "gbrp" else 3 if dst.endswith("24") else 4
            stride = 32 * channels + 16
            args = [("int", "32"), ("int", "4"), ("unsigned char *", "out[0]"), ("int", str(stride)),
                    ("const unsigned char *", "y"), ("int", "48"), ("const unsigned char *", "u"),
                    ("int", "48" if src.startswith("nv") else "24")]
            if not src.startswith("nv"):
                args += [("const unsigned char *", "v"), ("int", "24")]
            args += [("const short *", "table"), ("int", "128"), ("int", "9539")]
            if src == "yuva420p":
                args += [("const unsigned char *", "alpha"), ("int", "48")]
            if dst == "gbrp":
                args += [("unsigned char *", "out[1]"), ("int", str(stride)),
                         ("unsigned char *", "out[2]"), ("int", str(stride))]
            types = ", ".join(t for t, _ in args)
            for variant in ["reference", "candidate"]:
                declarations.append(f"extern int {variant}_{name}({types});")
            calls = []
            for variant, buffer in [("reference", "expected"), ("candidate", "actual")]:
                argv = ", ".join(v.replace("out[", buffer + "[") for _, v in args)
                calls.append(f"{variant}_{name}({argv});")
            cases.append(f'CLEAR(); {" ".join(calls)} CHECK("{src}/{dst}");')
    return r"""
#include <stdio.h>
#include <string.h>
""" + "\n".join(declarations) + r"""
static unsigned char expected[3][640], actual[3][640], y[192], u[192], v[96], alpha[192];
static const short table[] = {13074, -3203, -6660, 16525};
#define CLEAR() do { memset(expected, 0x5a, sizeof(expected)); memset(actual, 0x5a, sizeof(actual)); } while (0)
#define CHECK(name) do { \
    cases++; if (memcmp(expected, actual, sizeof(actual))) { fprintf(stderr, "pixel mismatch %s\n", name); failures++; } \
} while (0)
int main(void)
{
    unsigned cases = 0, failures = 0;
    for (unsigned i = 0; i < sizeof(y); ++i) {
        y[i] = i * 17 + 19; u[i] = i * 7 + 39; alpha[i] = i * 5 + 3;
    }
    for (unsigned i = 0; i < sizeof(v); ++i) v[i] = i * 13 + 15;
""" + "\n".join(cases) + r"""
    printf("%u/%u ARM64EC kernels match AArch64, including alpha, planes and row padding\n", cases - failures, cases);
    return !!failures;
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("wine_source", type=Path, help="Wine 11.21 source tree with the patch to test")
    args = parser.parse_args()
    native = platform.machine() == "aarch64"
    compiler = "cc" if native else "aarch64-linux-gnu-gcc"
    runner = [] if native else [shutil.which("qemu-aarch64-static") or "qemu-aarch64"]
    root = args.wine_source / "libs/ffmpeg/libswscale"
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp)
        for arch, prefix in [("aarch64", "reference"), ("arm64ec", "candidate")]:
            (work / f"{arch}.S").write_text(kernels(root / arch / "yuv2rgb_neon.S", prefix))
        (work / "check.c").write_text(harness())
        subprocess.run([compiler, "-static", "-O2", "check.c", "aarch64.S", "arm64ec.S", "-o", "check"],
                       cwd=work, check=True)
        subprocess.run([*runner, "./check"], cwd=work, check=True)


if __name__ == "__main__":
    main()

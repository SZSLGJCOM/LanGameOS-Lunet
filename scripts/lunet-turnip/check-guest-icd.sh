#!/usr/bin/env bash
# Resolve the packaged ICD with the supplied ARM64 guest userspace, without a GPU.
set -euo pipefail
root=$(realpath -e -- "${1:?usage: check-guest-icd.sh <extracted guest rootfs> <component.tar.zst> [freedreno|panfrost]}")
archive=$(realpath -e -- "${2:?missing component archive}")
case "${3:-freedreno}" in
  freedreno) name=libvulkan_freedreno.so ;;
  panfrost) name=libvulkan_panfrost.so ;;
  *) echo "Expected freedreno or panfrost" >&2; exit 2 ;;
esac
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
tar --no-same-owner --no-same-permissions --zstd -xf "$archive" -C "$tmp" ./icd.json "./$name" ./lib
python3 - "$tmp/icd.json" "$name" <<'PY'
import json
import sys
from pathlib import Path

icd = json.loads(Path(sys.argv[1]).read_text())["ICD"]
if icd["library_path"] != "./" + sys.argv[2] or icd["library_arch"] != "64":
    raise ValueError(f"Unexpected guest ICD manifest: {icd}")
PY
cat > "$tmp/load.c" <<'C'
#include <dlfcn.h>
#include <stdio.h>

int main(int argc, char **argv)
{
    if (argc != 2)
        return 2;
    void *driver = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!driver) {
        fprintf(stderr, "%s\n", dlerror());
        return 1;
    }
    int (*negotiate)(unsigned *) = dlsym(driver, "vk_icdNegotiateLoaderICDInterfaceVersion");
    unsigned version = 7;
    if (!negotiate || !dlsym(driver, "vk_icdGetInstanceProcAddr") || negotiate(&version))
        return 1;
    printf("Guest loader resolved all ICD symbols, interface %u\n", version);
    dlclose(driver);
    return 0;
}
C
aarch64-linux-gnu-gcc -Wall -Werror -O2 "$tmp/load.c" -ldl -o "$tmp/load"
loader=$(find "$root/usr/lib" -type f -name ld-linux-aarch64.so.1 -print -quit)
[[ -n "$loader" ]] || { echo "Missing ARM64 glibc loader under $root/usr/lib" >&2; exit 1; }
guestlibs="$root/usr/lib/aarch64-linux-gnu:$root/usr/lib"
probe() {
  echo "Checking $name ($1)"
  qemu-aarch64-static -L "$root" "$loader" --inhibit-cache --library-path "$2" \
    "$tmp/load" "$tmp/$name"
}
probe component-first "$tmp/lib:$guestlibs"
probe guest-first "$guestlibs:$tmp/lib"

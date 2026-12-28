#!/usr/bin/env python3
"""Exercise the patched Wine routines on Linux without launching or touching a Wine prefix."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile


def function(source, signature):
    start = source.index(signature)
    return source[start:source.index("\n}\n", start) + 3]


def prepare(source, out):
    sync = (source / "dlls/ntdll/unix/sync.c").read_text()
    start = sync.index("#if defined(__linux__) && defined(HAVE_SCHED_YIELD) && defined(RUSAGE_THREAD)")
    end = sync.index("NTSTATUS WINAPI NtYieldExecution(void)", start)
    (out / "yield.inc").write_text(sync[start:end] + function(sync[end:], "NTSTATUS WINAPI NtYieldExecution"))

    server = (source / "server/mapping.c").read_text()
    (out / "store.inc").write_text(
        function(server, "static void shared_map_destroy( struct object *obj )\n{")
        + function(server, "static struct shared_map *get_shared_file( struct fd *fd, int image )")
        + function(server, "static void lunet_offer_image_store("))
    virtual = (source / "dlls/ntdll/unix/virtual.c").read_text()
    start = virtual.index("struct lunet_image_span\n{")
    end = virtual.index("static NTSTATUS lunet_share_image(", start)
    (out / "image.inc").write_text(
        function(virtual, "void *anon_mmap_fixed( void *start,")
        + virtual[start:end] + function(virtual[end:], "static NTSTATUS lunet_share_image("))

    xinput = (source / "dlls/xinput1_3/main.c").read_text()
    read = function(xinput, "static void read_controller_state(")
    (out / "read.inc").write_text(read[read.index("    if (!controller->enabled) return;"):
                                      read.index("    button_length = ARRAY_SIZE(buttons);")])
    init = function(xinput, "static void start_update_thread(void)")
    create = function(xinput, "static BOOL WINAPI start_update_thread_once(")
    (out / "create.inc").write_text(create[create.index("    thread = CreateThread("):])
    if "steam_overlay_event" in xinput:
        init += "#define VALVE_XINPUT 1\n" + function(xinput, "static void try_remove_device(")
    (out / "xinput.inc").write_text(init)
    sdl = (source / "dlls/winebus.sys/bus_sdl.c").read_text()
    (out / "sdl.inc").write_text(function(sdl, "NTSTATUS sdl_bus_wait(void *args)"))

    media = (source / "dlls/mfplat/mediatype.c").read_text()
    (out / "media.inc").write_text(
        function(media, "HRESULT WINAPI MFCreateWaveFormatExFromMFMediaType(")
        + function(media, "HRESULT WINAPI MFCreateMFVideoFormatFromMFMediaType("))


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: check-wine-mobile.py PATCHED_WINE_SOURCE")
    source = Path(sys.argv[1]).resolve()
    tools = Path(__file__).resolve().parent
    env = os.environ.copy()
    for key in ("WINE_LUNET_SHARE_IMAGES", "WINE_IMAGE_MMAP", "WINE_IDLE_YIELD_SLEEP_US"):
        env.pop(key, None)
    with tempfile.TemporaryDirectory(prefix="lunet-wine-patches-") as temporary:
        out = Path(temporary)
        prepare(source, out)
        for name in ("image", "yield", "input", "media"):
            binary = out / name
            subprocess.run([env.get("HOST_CC", "cc"), "-std=gnu11", "-O2", "-pthread",
                            "-iquote", str(out), "-iquote", str(source / "include"),
                            str(tools / f"check-wine-{name}.c"), "-o", str(binary)], check=True)
            subprocess.run([str(binary)], env=env, check=True, timeout=15, cwd=out)
            if name == "yield":
                for setting, expected in (("0", "0"), ("137", "137"), ("1001", "50"), ("4x", "50")):
                    subprocess.run([str(binary), expected], check=True, timeout=15, cwd=out,
                                   env=dict(env, WINE_IDLE_YIELD_SLEEP_US=setting))
            print("Wine mobile:", name, "OK", flush=True)


if __name__ == "__main__":
    main()

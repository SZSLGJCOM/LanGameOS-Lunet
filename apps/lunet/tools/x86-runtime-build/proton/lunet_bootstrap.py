"""Prepare the ARM64 prefix, Steam bridge and each game's FEX cache."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile

import default_pfx


def link_steam_bridge(compatdata, env):
    """Called under Proton's prefix lock. Leave the signed tool tree immutable."""
    steam = Path(env["STEAM_COMPAT_CLIENT_INSTALL_PATH"])
    valve = steam / "steamapps/common/Proton 11.0 (ARM64)"
    version = valve / "version"
    if not version.is_file() or version.read_text().strip() != "1795447101 proton-11.0-3-arm64":
        raise SystemExit("lunet-proton-mobile: install the matching Proton 11.0 (ARM64) in Steam")

    wine = valve / "files/lib/wine"
    windows = Path(compatdata.prefix_dir) / "drive_c/windows"
    bridge = Path(compatdata.base_dir) / "lunet-steam"
    links = {
        windows / "system32/lsteamclient.dll": wine / "aarch64-windows/lsteamclient.dll",
        windows / "syswow64/lsteamclient.dll": wine / "i386-windows/lsteamclient.dll",
        bridge / "lsteamclient.so": wine / "aarch64-unix/lsteamclient.so",
    }
    if any(not src.is_file() or not src.stat().st_size for src in links.values()):
        raise SystemExit("lunet-proton-mobile: repair Proton 11.0 (ARM64) in Steam")

    # Limit the extra Wine search path to the Unix bridge. Steam's other
    # builtins, drivers and codecs must not shadow the running Wine build.
    bridge.mkdir(exist_ok=True)
    if bridge.is_symlink() or any(item not in links for item in bridge.iterdir()):
        raise SystemExit("lunet-proton-mobile: unexpected Steam bridge directory")
    missing = []
    for dst, src in links.items():
        if dst.is_symlink() and dst.exists() and dst.samefile(src):
            continue
        if dst.is_symlink() or dst.exists():
            raise SystemExit(f"lunet-proton-mobile: conflicting {dst.name} in game prefix")
        missing.append((dst, src))
    for dst, src in missing:
        dst.symlink_to(os.path.relpath(src, dst.parent))
    env["WINEDLLPATH"] += ":" + str(bridge)
    bind_steam_compilers(steam, windows, env)


# Steamworks Shared, DirectX End-User Runtimes (June 2010). Only the 32-bit
# compiler is needed for FX 2.0. Keep Wine's D3DX and the selected D3D driver.
_COMPILERS = (
    ("Aug2009_D3DCompiler_42_x86.cab", "d3dcompiler_42.dll",
     "36c9be8c55f721c38110d56a6ccada672e7566d89f77c738c94fcdf1a584ecf4",
     "6c976311406c23aa71018d274da0ecdef43b6e3a3b0b01e941a5e8e4e974386c"),
    ("Jun2010_D3DCompiler_43_x86.cab", "d3dcompiler_43.dll",
     "417eebd5b19f45c67c94c2d2ba8b774c0fc6d958b896d7b1ac12cf5a0ea06e0e",
     "2f23182ec6f4889397ac4bf03d62536136c5bdba825c7d2c4ef08c827f3a8a1c"),
)


def _compiler_bytes(cabinet, dll):
    """Read the first entry of a pinned cabinet using the Steam rootfs's libarchive."""
    import ctypes as c

    lib = c.CDLL("libarchive.so.13")
    ptr = c.c_void_p
    lib.archive_read_new.restype = ptr
    lib.archive_read_support_format_cab.argtypes = [ptr]
    lib.archive_read_open_memory.argtypes = [ptr, ptr, c.c_size_t]
    lib.archive_read_next_header.argtypes = [ptr, c.POINTER(ptr)]
    lib.archive_entry_pathname.argtypes = [ptr]
    lib.archive_entry_pathname.restype = c.c_char_p
    lib.archive_read_data.argtypes = [ptr, ptr, c.c_size_t]
    lib.archive_read_data.restype = c.c_ssize_t
    lib.archive_read_free.argtypes = [ptr]

    archive = lib.archive_read_new()
    if not archive:
        raise OSError("cannot allocate CAB reader")
    try:
        entry = ptr()
        if (lib.archive_read_support_format_cab(archive) != 0
                or lib.archive_read_open_memory(archive, cabinet, len(cabinet)) != 0
                or lib.archive_read_next_header(archive, c.byref(entry)) != 0
                or (lib.archive_entry_pathname(entry) or b"").lower() != dll.encode("ascii")):
            raise OSError("unexpected compiler cabinet")
        buf = c.create_string_buffer(3 << 20)
        size = lib.archive_read_data(archive, buf, len(buf))
        if size <= 0:
            raise OSError("cannot extract compiler")
        return buf[:size]
    finally:
        lib.archive_read_free(archive)


def _cache_compiler(source, dest, cab_hash, dll_hash):
    if source.is_symlink() or not source.is_file() or dest.parent.is_symlink():
        return False
    if not dest.is_symlink() and dest.is_file():
        with dest.open("rb") as stream:
            if hashlib.sha256(stream.read(3 << 20)).hexdigest() == dll_hash:
                return True

    # Authenticate the same bytes passed to the decoder. Never run DXSETUP
    # or unpack arbitrary cabinet paths into the prefix.
    with source.open("rb") as stream:
        cabinet = stream.read(1 << 20)
    if hashlib.sha256(cabinet).hexdigest() != cab_hash:
        return False
    data = _compiler_bytes(cabinet, dest.name)
    if hashlib.sha256(data).hexdigest() != dll_hash:
        raise OSError("unexpected compiler digest")
    dest.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as staging:
        file = Path(staging) / dest.name
        file.write_bytes(data)
        os.replace(file, dest)
    return True


def bind_steam_compilers(steam, windows, env):
    """Use the shared redistributable only in this game's native VFS view."""
    binds = env.get("LUNET_VFS_BINDS", "")
    cache = Path("/opt/lunet/cache")
    host = next((s.split("=", 1)[0] for s in binds.split(";") if s.endswith(f"={cache}")), None)
    if not host:
        return
    redist = steam / "steamapps/common/Steamworks Shared/_CommonRedist/DirectX/Jun2010"
    overrides = env.get("WINEDLLOVERRIDES", "").lower()
    for name, dll, cab_hash, dll_hash in _COMPILERS:
        target = windows / "syswow64" / dll
        if dll.removesuffix(".dll") in overrides or f"={target};" in binds + ";":
            continue
        if target.is_symlink() or not target.is_file():
            continue
        try:
            with target.open("rb") as stream:
                stream.seek(0x40)
                if not stream.read(20).startswith((b"Wine builtin DLL", b"Wine placeholder DLL")):
                    continue
            if _cache_compiler(redist / name, cache / "directx" / dll, cab_hash, dll_hash):
                binds += f";{host}/directx/{dll}={target}"
        except (ImportError, OSError, AttributeError) as error:
            print(f"lunet-proton: {dll} unavailable ({error}), keeping Wine's compiler", file=sys.stderr)
    env["LUNET_VFS_BINDS"] = binds


def configure_fex_directory(proton, compatdata, env):
    # FEX creates AppConfig/ beside Config.json even on a read-only lookup.
    # Keep those writes out of the signed tool, including during wineboot.
    defaults = (Path(proton.dist_dir) / "share/fex-emu/Config.json").read_bytes()
    key = hashlib.sha256(defaults).hexdigest()[:16]
    root = Path(compatdata.base_dir) / f"lunet-fex-{key}"
    config = root / "Config.json"
    with compatdata.prefix_lock:
        if root.is_symlink() or config.is_symlink():
            raise SystemExit("lunet-proton-mobile: unexpected FEX settings link")
        root.mkdir(exist_ok=True)
        if not config.exists():
            with tempfile.NamedTemporaryFile(dir=root, delete=False) as temp:
                temp.write(defaults)
            os.replace(temp.name, config)
    env["FEX_APP_CONFIG_LOCATION"] = f"{root}/"


def configure_fex_cache(proton, env):
    # FEX reads environment settings after the per-game configuration. Do
    # not mask an explicit file. Keep the writer opt-in for Wine helpers.
    if not env.get("FEX_APP_CONFIG"):
        env.setdefault("FEX_DISKCACHE", "0")
        env.setdefault("FEX_DISKCACHEANONCACHING", "0")
    if env.get("FEX_DISKCACHEPATH"):
        # FEX prunes every sibling of the current machine bucket. A custom
        # directory may also contain unrelated files and subdirectories.
        env.setdefault("FEX_DISKCACHEPRUNESTALEENTRIES", "0")
        return
    if env.get("FEX_DISKCACHE") == "0":
        return

    # Proton supplies its own Config.json, bypassing the one generated for
    # direct Wine launches. Include this tool's actual binaries and Steam's
    # per-game overrides. FEX adds machine, bitness and codegen buckets.
    data = Path(env["STEAM_COMPAT_DATA_PATH"])
    managed = env.get("LUNET_FEX_CACHE_DIR")
    root = Path(managed or env.get("FEX_APP_CACHE_LOCATION") or data)
    # Steam can start another title without restarting the guest. Match the
    # store's per-game cache accounting using the verified compatdata ID.
    if managed and root.parent == Path("/opt/lunet/cache/fex") and (
            root.name == "steam" or root.name.startswith("game-")):
        root = root.with_name("steam" if data.name == "0" else f"game-{data.name}")
    options = {k: v for k, v in env.items() if k == "STEAM_COMPAT_FEX_CONFIG"
               or (k.startswith(("FEX_", "STEAM_FEX_")) and not k.endswith("_LOCATION"))}
    # A reader with a zero write budget must still find the warmed cache.
    options.pop("FEX_DISKCACHEMAXFILESIZE", None)
    options.pop("FEX_DISKCACHEMEMORYSIZE", None)
    with open(proton.path("lunet-manifest.json"), "rb") as manifest:
        key = hashlib.file_digest(manifest, "sha256")
    key.update(json.dumps(options, sort_keys=True).encode())
    # DiskCachePath in a user's config still wins over the app cache root.
    # The trailing slash is required by FEX's GetCacheDirectory() + "DiskCache/".
    location = root / f"lunet-{data.name}-{key.hexdigest()}"
    env["FEX_APP_CACHE_LOCATION"] = f"{location}/"


def make_template(proton, session):
    # Called under Valve's dist.lock. Never treat an interrupted wineboot as a
    # template and never use the game's prefix or an existing Steam directory.
    dest = Path(proton.default_pfx_dir)
    if dest.is_symlink() or dest.exists():
        raise RuntimeError("unexpected default prefix")
    temp = Path(tempfile.mkdtemp(prefix=".lunet-wineboot-", dir=dest.parent))
    try:
        env = dict(session.env, WINEPREFIX=str(temp), WINEDEBUG="-all",
                   WINEDLLOVERRIDES="mscoree,mshtml,winemenubuilder.exe,tabtip.exe=d")
        # A template never belongs to a particular game or its disk cache.
        env.pop("FEX_APP_CONFIG", None)
        env["FEX_DISKCACHE"] = "0"
        boot = session.run_proc([proton.wine_bin, "wineboot"], env)
        wait = session.run_proc([proton.wineserver_bin, "-w"], env)
        if boot or wait:
            raise RuntimeError(f"Wine template creation failed ({boot}, {wait})")
        default_pfx.setup_dll_symlinks(str(temp), proton.dist_dir, True)
        default_pfx.fixup_drive_links(str(temp))
        for reg in ("system.reg", "user.reg"):
            default_pfx.filter_registry(str(temp / reg))
        for name in ("system.reg", "user.reg", "drive_c/windows/system32/kernel32.dll",
                     "drive_c/windows/system32/steam.exe", "drive_c/windows/syswow64/kernel32.dll"):
            file = temp / name
            if not file.is_file() or not file.stat().st_size:
                raise RuntimeError(f"Wine template missing {name}")
        os.rename(temp, dest)
    except BaseException:
        if temp.is_dir():
            shutil.rmtree(temp)
        raise

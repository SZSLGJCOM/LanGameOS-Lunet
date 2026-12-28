"""Prepare the ARM64 prefix template and each game's FEX cache."""
import json
import os
from pathlib import Path
import shutil
import tempfile

import default_pfx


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
    import hashlib
    data = Path(env["STEAM_COMPAT_DATA_PATH"])
    root = Path(env.get("LUNET_FEX_CACHE_DIR") or env.get("FEX_APP_CACHE_LOCATION") or data)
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

"""Assemble Lunet's glibc tool. No system libraries, user prefixes or Steam client."""
from pathlib import Path
import json
import os
import py_compile
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

from verify import TOOL, WINE, VERSION, MANIFEST, digest, verify_tree

HERE = Path(__file__).resolve().parent
TRIPLET = "aarch64-linux-gnu"


def put(source, out, executable=False):
    out.parent.mkdir(parents=True, exist_ok=True)
    with source.open("rb") as src, out.open("xb") as dst:
        shutil.copyfileobj(src, dst)
    out.chmod(0o755 if executable else 0o644)


def install_wine(src, dest):
    for folder in ("bin-arm64", "lib/wine", "share/wine"):
        root = src / folder
        for item in sorted(root.rglob("*")):
            if item.is_dir() and not item.is_symlink():
                continue
            if not item.is_file() or not item.resolve().is_relative_to(src):
                raise ValueError(f"unexpected Wine link: {item}")
            put(item, dest / item.relative_to(src), folder != "share/wine")


def install_python(usr, dest):
    # Wine needs only the interpreter at launch. Keep Python's own import path
    # separate from the game's LD_LIBRARY_PATH and the Steam client's Python.
    put(usr / "bin/python3.12", dest / "bin/python3.12", True)
    lib = usr / "lib/python3.12"
    (dest / "lib").mkdir()
    if sys.version_info[:2] != (3, 12):
        raise RuntimeError("Python 3.12 is needed to compile the guest standard library")
    with tempfile.TemporaryDirectory() as tmp, zipfile.ZipFile(dest / "lib/python312.zip", "x") as archive:
        for path in sorted(lib.rglob("*.py")):
            rel = path.relative_to(lib)
            if rel.name == "sitecustomize.py":
                continue  # distro-specific symlink into /etc
            if any(part in rel.parts for part in ("test", "tests", "idlelib", "tkinter", "ensurepip")):
                continue
            if not path.resolve().is_relative_to(lib):
                raise ValueError(f"unexpected Python source: {rel}")
            # Avoid reparsing the standard library for every Steam probe. The
            # archive is authenticated as a whole, and -B never writes to it.
            compiled = Path(tmp) / "module.pyc"
            py_compile.compile(str(path), cfile=str(compiled), dfile=rel.as_posix(),
                               doraise=True, optimize=0,
                               invalidation_mode=py_compile.PycInvalidationMode.UNCHECKED_HASH)
            archive.writestr(zipfile.ZipInfo(rel.with_suffix(".pyc").as_posix()), compiled.read_bytes())
    for name in ("_ctypes", "_json", "_bz2", "_lzma", "resource", "mmap", "termios",
                 "_multibytecodec", "_codecs_cn", "_codecs_tw", "_codecs_hk",
                 "_codecs_jp", "_codecs_kr", "_codecs_iso2022"):
        path = lib / f"lib-dynload/{name}.cpython-312-{TRIPLET}.so"
        put(path, dest / "lib/python3.12/lib-dynload" / path.name, True)


def needed(objects):
    text = subprocess.check_output(["readelf", "-d", *objects], text=True)
    return set(re.findall(r"\(NEEDED\).*?\[([^\]]+)\]", text))


def install_media(usr, files, direct):
    src = usr / "lib" / TRIPLET
    unix = files / "lib/wine/aarch64-unix"
    out = unix.parent / "media" if direct else files / "lib" / TRIPLET
    plugin_dir = unix.parent if direct else out
    plugins = sorted((src / "gstreamer-1.0").glob("libgst*.so"))
    for plugin in plugins:
        put(plugin, plugin_dir / "gstreamer-1.0" / plugin.name, True)
    # Resolve only the guest's missing codecs and the locally built media
    # stack. EGL, GL, Vulkan, GLib, libc and Wayland are provided by Lunet.
    pending = needed([*plugins, unix / "winegstreamer.so", unix / "winedmo.so"])
    seen = set()
    while pending:
        name = pending.pop()
        if name in seen or not name.startswith(("libgst", "libav", "libswresample",
                                               "libswscale", "libtheora", "libvpx")):
            continue
        entry = src / name
        if not entry.resolve().is_relative_to(src):
            raise ValueError(f"invalid media SONAME: {name}")
        put(entry, out / name, True)
        seen.add(name)
        pending.update(needed([entry]))


def install_mobile(stage, wine, direct):
    for arch, ext in (("aarch64-unix", "so"), ("aarch64-windows", "dll")):
        for base in ("libarm64ecfex", "libwow64fex"):
            name = f"{base}.{ext}"
            put(stage / "fex" / arch / name, wine / arch / name, True)
    if direct:
        return  # The direct launcher selects DXVK and VKD3D from the component store.
    for arch, dx, vkd in (("aarch64-windows", "arm64x", "arm64x"),
                          ("i386-windows", "x32", "x86")):
        for module in ("dxgi", "d3d8", "d3d9", "d3d10core", "d3d11"):
            name = f"{module}.dll"
            put(stage / "dxvk" / dx / name, wine / "dxvk" / arch / name, True)
        for name in ("d3d12.dll", "d3d12core.dll"):
            put(stage / "vkd3d" / vkd / name, wine / "vkd3d-proton" / arch / name, True)


def install_upstream(src, dst):
    for file in ("proton", "filelock.py", "default_pfx.py", "proton_3.7_tracked_files"):
        put(src / file, dst / file)
    subprocess.run(["patch", "--fuzz=0", "--batch", "--forward", "-p1", "-d", dst,
                    "-i", HERE / "launcher.patch"], check=True)
    put(HERE / "launcher.sh", dst / "lunet-proton", True)
    put(HERE / "lunet_bootstrap.py", dst / "lunet_bootstrap.py")
    put(HERE.parent / "tools/proton-prefix.py", dst / "proton-prefix.py")
    share = dst / "files/share"
    put(src / "FEX_Config.json", share / "fex-emu/Config.json")
    for path in sorted((src / "media").glob("blank.*")):
        put(path, share / "media" / path.name)
    for path in sorted((src / "fonts/noto").glob("*.ttf")):
        put(path, share / "fonts" / path.name)
    for arch, cpu in (("aarch64-windows", "x86_64"), ("i386-windows", "x86")):
        out = dst / "files/lib/wine/icu" / arch
        out.mkdir(parents=True)
        with tarfile.open(src / f"icu/icu-6.8.2-{cpu}.tar.xz") as archive:
            for name in ("icuin68.dll", "icuuc68.dll", "icudt68.dll"):
                member = archive.getmember(name)
                if not member.isfile():
                    raise ValueError(f"invalid ICU file: {name}")
                with archive.extractfile(member) as reader, (out / name).open("xb") as stream:
                    shutil.copyfileobj(reader, stream)
    (dst / "version").write_text(f"{os.environ['SOURCE_DATE_EPOCH']} {TOOL}-{VERSION}\n")
    (dst / "compatibilitytool.vdf").write_text(f'''"compatibilitytools"
{{
  "compat_tools"
  {{
    "{TOOL}"
    {{
      "install_path" "."
      "display_name" "Lunet Proton Mobile 11 (ARM64)"
      "from_oslist" "windows"
      "to_oslist" "linux"
    }}
  }}
}}
''')
    (dst / "toolmanifest.vdf").write_text('''"manifest"
{
  "version" "2"
  "commandline" "/lunet-proton %verb%"
  "compatmanager_layer_name" "proton"
}
''')


def install_notices(tmp, media, mobile, usr, dest, direct):
    for name in ("LICENSE", "NOTICE"):
        put(HERE.parents[4] / name, dest / "Lunet" / name)
    put(HERE / "DISTRIBUTION.md", dest / "DISTRIBUTION.md")
    for name in ("LICENSE.proton", "LICENSE", "icu/LICENSE", "icu/README.md", "fonts/noto/LICENSE"):
        put(tmp / "proton" / name, dest / "Proton" / name)
    for name in ("steam_helper/steam.c", "media/make_blank_ptna.c"):
        source = (tmp / "proton" / name).read_text()
        notice, end, _ = source.partition("*/")
        if not end or "Redistribution and use" not in notice:
            raise ValueError(f"missing Valve notice: {name}")
        (dest / "Proton" / (Path(name).stem + ".LICENSE")).write_text(notice + end + "\n")
    for name in ("AUTHORS", "LICENSE", "LICENSE.OLD", "COPYING.LIB"):
        put(tmp / "src" / name, dest / "Wine" / name)
    for notice in sorted((tmp / "src/libs").glob("*/*")):
        if notice.name.startswith(("COPYING", "LICENSE", "AUTHORS")) and notice.is_file():
            put(notice, dest / "Wine" / notice.relative_to(tmp / "src"))
    put(media / "ffmpeg/COPYING.LGPLv2.1", dest / "FFmpeg/COPYING.LGPLv2.1")
    put(media / "ffmpeg/LICENSE.md", dest / "FFmpeg/LICENSE.md")
    for name in ("gstreamer", "gst-plugins-base", "gst-plugins-good", "gst-plugins-bad", "gst-libav"):
        put(media / "gst/subprojects" / name / "COPYING", dest / name / "COPYING")
    packages = ["libvpx9", "libtheora0"]
    if not direct:
        packages.append("python3.12-minimal")
    for package in packages:
        put(usr / "share/doc" / package / "copyright", dest / package / "copyright")
    for entry in sorted((mobile / "notices").rglob("*")):
        rel = entry.relative_to(mobile / "notices")
        if entry.is_file() and (not direct or rel.parts[0] in {"fex", "llvm-mingw"}):
            put(entry, dest / "mobile" / rel)
    # Component manifest includes all source and patch pins, without host paths.
    put(mobile / "manifest.json", dest / "mobile-manifest.json")
    # Paths in the build record are relative to the recipe or its patches/
    # subdirectory. Record the exact driver, Wine and launcher inputs too.
    inputs = {}
    for line in (tmp / "inputs").read_text().splitlines():
        sha, path = line.split()
        if path.endswith(".patch"):
            path = "patches/" + path
        if digest(HERE.parent / path) != sha:
            raise ValueError(f"Wine input changed during packaging: {path}")
        inputs[path] = sha
    for path in ("build.sh", "proton/build.sh", "proton/launcher.patch", "proton/launcher.sh",
                 "proton/lunet_bootstrap.py", "proton/package.py", "proton/package.sh",
                 "proton/verify.py", "proton/DISTRIBUTION.md", "tools/proton-prefix.py"):
        inputs[path] = digest(HERE.parent / path)
    (dest / "proton-inputs.sha256").write_text("".join(f"{inputs[p]}  {p}\n" for p in sorted(inputs)))
    for lock in ("sources.lock", "debs.lock"):
        put(HERE / lock, dest / lock)
        put(HERE.parent / lock, dest / ("sdk-" + lock))


def assemble(root, mobile, dst, tool):
    tmp = Path((root / "wine/current").read_text().strip())
    media = Path((root / "media/current").read_text().strip())
    # A shared SDK root may be a symlink. Check every library against the
    # same physical tree that check_media hashed, including its subdirectories.
    usr = (root / "sysroot").resolve(strict=True) / "usr"
    dst.mkdir()
    direct = tool == WINE
    files = dst if direct else dst / "files"
    install_wine(tmp / "install/opt/lunet-proton", files)
    install_media(usr, files, direct)
    install_mobile(mobile / "stage", files / "lib/wine", direct)
    if not direct:
        install_python(usr, files / "python")
        install_upstream(tmp / "proton", dst)
    install_notices(tmp, media, mobile, usr, dst / "notices", direct)
    records = []
    for path in sorted(dst.rglob("*")):
        if path.is_file():
            records.append([path.relative_to(dst).as_posix(), path.stat().st_size,
                            bool(path.stat().st_mode & 0o100), digest(path)])
    manifest = {"schema": 1, "id": tool, "version": VERSION, "files": sorted(records)}
    (dst / MANIFEST).write_text(json.dumps(manifest, separators=(",", ":")) + "\n")
    verify_tree(dst, tool)


if __name__ == "__main__":
    root, mobile, dest = (Path(arg).resolve() for arg in sys.argv[1:])
    for tool in (TOOL, WINE):
        assemble(root, mobile, dest / tool, tool)

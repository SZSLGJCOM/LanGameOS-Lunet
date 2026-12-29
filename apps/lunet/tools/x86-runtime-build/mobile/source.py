"""Export clean trees from exact Git objects. Never patch a download cache in place."""

import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
RECIPE = HERE.parent
DXVK_PINS = {
    path: (commit, url)
    for line in (RECIPE / "dxvk.pins").read_text(encoding="utf-8").splitlines()
    if line.strip() and not line.lstrip().startswith("#")
    for path, commit, url in [line.split()]
}
ROOTS = {
    "dxvk": DXVK_PINS["."],
    "fex": ("4f9c1f1e36443d22d7655477e34f51b95b685bf1", "https://github.com/FEX-Emu/FEX.git"),
    "vkd3d": ("4522cc1a8b1347f1ab1b0f7b14a23ed9444d95d1", "https://github.com/HansKristian-Work/vkd3d-proton.git"),
}
# No Linux syscall thunks, docs or precompiled test suites in the Windows target.
FEX_LINKS = {
    "External/fmt", "External/range-v3", "External/rpmalloc", "External/unordered_dense",
    "External/xxhash", "Source/Common/cpp-optparse",
}


def git(repo, *args):
    return ["git", "--no-replace-objects", "-c", "core.autocrlf=false", "-C", str(repo), *args]


def checkout_object(cache, local, oid, url):
    if not re.fullmatch(r"[a-f0-9]{40}", oid):
        raise ValueError(f"invalid object ID {oid!r}")
    if local is not None:
        repo = local
    else:
        if not re.fullmatch(r"https://github\.com/[\w.-]+/[\w.-]+", url):
            raise ValueError(f"unexpected submodule URL {url!r}")
        repo = cache / (oid + ".git")
        if not repo.exists():
            repo.mkdir(parents=True)
            subprocess.run(git(repo, "init", "--quiet", "--bare"), check=True)
        if subprocess.run(git(repo, "cat-file", "-e", oid), stderr=subprocess.DEVNULL).returncode:
            subprocess.run(git(repo, "fetch", "--no-tags", "--depth=1", url, oid), check=True)
    if subprocess.check_output(git(repo, "cat-file", "-t", oid)).strip() != b"commit":
        raise ValueError(f"missing pinned commit {oid} in {repo}")
    return repo


def submodule_urls(repo, oid):
    opts = {}
    config = subprocess.check_output(git(repo, "config", "--blob", f"{oid}:.gitmodules", "--list"), text=True)
    for line in config.splitlines():
        name, _, value = line.partition("=")
        key, _, field = name.rpartition(".")
        if key.startswith("submodule."):
            opts.setdefault(key, {})[field] = value
    return {entry["path"]: entry["url"] for entry in opts.values()}


def export_tree(name, dest, cache, local, oid, url, path="."):
    repo = checkout_object(cache, local, oid, url)
    dest.mkdir(exist_ok=True)
    # Archive the commit, not the caller's working tree (which can be dirty).
    with tempfile.TemporaryFile(dir=dest.parent) as archive:
        subprocess.run(git(repo, "archive", "--format=tar", oid), stdout=archive, check=True)
        archive.seek(0)
        subprocess.run(["tar", "--no-same-owner", "-C", dest, "-xf", "-"], stdin=archive, check=True)

    links = {path: oid}
    entries = subprocess.check_output(git(repo, "ls-tree", "-rz", oid)).split(b"\0")
    urls = None
    for entry in entries:
        if not entry.startswith(b"160000 commit "):
            continue
        meta, _, folder = entry.decode().partition("\t")
        child = str(Path(path) / folder)
        if name == "fex" and child not in FEX_LINKS:
            continue
        if urls is None:
            urls = submodule_urls(repo, oid)
        subdir = local / folder if local is not None else None
        links.update(export_tree(name, dest / folder, cache, subdir, meta.split()[2], urls[folder], child))
    return links


def prepare(name, dest, cache):
    override = os.environ.get(name.upper() + "_SRC")
    if not override and name == "dxvk" and (cache / "dxvk.git" / ".git").exists():
        override = cache / "dxvk.git"
    local = Path(override).resolve(strict=True) if override else None
    target = dest / name
    target.mkdir()  # An existing tree might contain stale or partially patched sources.
    links = export_tree(name, target, cache / "mobile", local, *ROOTS[name])
    if name == "dxvk" and links != {key: value[0] for key, value in DXVK_PINS.items()}:
        raise ValueError("DXVK gitlinks do not match dxvk.pins")
    if name == "fex" and links.keys() != FEX_LINKS | {"."}:
        raise ValueError("FEX module set changed")
    # Upstream Meson falls back to a constant when run outside a checkout.
    # Include the Lunet patch identity so cache keys cannot alias upstream builds.
    identity = hashlib.sha256(ROOTS[name][0].encode())
    patches = [HERE / f"{name}.patch"]
    if name == "dxvk":
        patches.append(RECIPE / "patches/dxvk-sm3.patch")
    for path in patches:
        patch = path.read_bytes()
        subprocess.run(["patch", "--batch", "--forward", "--fuzz=0", "-p1"], cwd=target, input=patch, check=True)
        identity.update(patch)
    build = identity.hexdigest()
    if name == "fex":
        (dest / "fex-build-id").write_text(build[:40], encoding="ascii")
    if name == "dxvk":
        stamp(target / "version.h.in", "v3.1.1-lunet-" + build[:12])
    if name == "vkd3d":
        stamp(target / "vkd3d_build.h.in", build[:15])
        stamp(target / "vkd3d_version.h.in", "v3.1-lunet-" + build[:12])


def stamp(path, version):
    header = path.read_text(encoding="utf-8")
    if header.count("@VCS_TAG@") != 1:
        raise ValueError(f"missing version placeholder in {path}")
    path.write_text(header.replace("@VCS_TAG@", version), encoding="utf-8")


def collect_notices(src, llvm, dest):
    # Keep notices out of the installer's strict DLL archive layouts.
    dest.mkdir()
    for root, prefix in ((src, dest), (llvm, dest / "llvm-mingw")):
        for file in root.rglob("*"):
            name = file.name.upper()
            if not (name.startswith(("LICENSE", "COPYING", "UNLICENSE", "NOTICE", "COPYRIGHT", "AUTHORS"))
                    or file.parent.name == "LICENSES"):
                continue
            if file.is_symlink() or not file.is_file():
                continue
            target = prefix / file.relative_to(root)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(file, target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dest", type=Path)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--notices", type=Path)
    parser.add_argument("--llvm", type=Path)
    args = parser.parse_args()
    if bool(args.notices) != bool(args.llvm):
        parser.error("pass --notices and --llvm together")
    for component in ROOTS:
        prepare(component, args.dest, args.cache)
    if args.notices:
        collect_notices(args.dest, args.llvm, args.notices)

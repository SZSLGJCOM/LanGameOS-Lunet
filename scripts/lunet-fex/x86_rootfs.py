"""Build FEX's read-only amd64/i386 overlay from the shared Debian source lock."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tarfile


# Debian trixie, trixie-updates, trixie-security (main), 2026-12-28.
# Bind the reviewed APT selection separately from the source archive's layout.
SELECTION = "60796fd6d1f23021bf6da4aa6ee28ff36a90d4148b1f661aefcdb4e0c0a05d65"
LIBRARIES = ("usr/lib/x86_64-linux-gnu/", "usr/lib/i386-linux-gnu/")
DATA = ("usr/share/common-licenses/", "usr/share/glvnd/", "usr/share/drirc.d/",
        "usr/share/alsa/", "usr/share/openal/", "usr/share/libdrm/", "usr/lib/file/")
COMMANDS = {"bash", "dash", "coreutils", "gawk", "grep", "sed", "findutils", "file",
            "gzip", "xz-utils", "tar", "unzip", "procps"}


def read_lock(lock):
    packages = sorted(json.loads(lock.read_bytes())["binary"], key=lambda row: row["archive"])
    data = json.dumps(packages, sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(data).hexdigest() != SELECTION:
        raise ValueError("Debian binary selection changed. Review the indexes and source mapping.")
    return packages


def include(name, package):
    if name.startswith("usr/share/doc/"):
        return name.endswith("/copyright") or name.count("/") == 3
    if name.startswith("usr/bin/"):
        return package in COMMANDS
    return name.startswith(LIBRARIES + DATA) or name == "usr/lib/ld-linux.so.2"


def digest(file):
    with file.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def extract(package, cache, root, links):
    archive = cache / package["archive"]
    if archive.stat().st_size != package["size"] or digest(archive) != package["sha256"]:
        raise ValueError(f"Invalid Debian package: {archive.name}")
    # Read only data.tar. Do not run package scripts or write the host dpkg database.
    with subprocess.Popen(["dpkg-deb", "--fsys-tarfile", archive], stdout=subprocess.PIPE) as proc:
        with tarfile.open(fileobj=proc.stdout, mode="r|") as tar:
            for member in tar:
                name = member.name.removeprefix("./")
                if member.isdir() or not include(name, package["name"]):
                    continue
                if ".." in Path(name).parts or member.mode & 0o6000:
                    raise ValueError(f"Unexpected runtime path or mode: {name}")
                path = root / name
                if member.issym() or member.islnk():
                    target = Path(member.linkname)
                    # zipinfo is a hard link to unzip. Store a same-directory alias.
                    if member.islnk():
                        target = target.relative_to(Path(name).parent)
                    if (target.is_absolute() or ".." in target.parts or
                            links.setdefault(path, target) != target):
                        raise ValueError(f"Invalid runtime link: {name}")
                elif member.isfile():
                    stream = tar.extractfile(member)
                    if path.exists():
                        if digest(path) != hashlib.file_digest(stream, "sha256").hexdigest():
                            raise ValueError(f"Conflicting multiarch files: {name}")
                        continue
                    path.parent.mkdir(parents=True, exist_ok=True)
                    with path.open("xb") as dest:
                        shutil.copyfileobj(stream, dest)
                    path.chmod(0o755 if member.mode & 0o111 else 0o644)
                else:
                    raise ValueError(f"Unsupported runtime file: {name}")
        proc.stdout.read()
        if proc.wait():
            raise ValueError(f"Failed to read {archive.name}")


def assemble(lock, cache, root):
    packages = read_lock(lock)
    root.mkdir()
    # Install all ordinary files first. Archive members never write through symlinks.
    links = {}
    for package in packages:
        extract(package, cache, root, links)
    # The upstream lib64 symlink points to ../lib/. Lunet accepts only child-relative
    # symlinks in bound components, so install the authenticated loader bytes here.
    loader = root / "usr/lib64/ld-linux-x86-64.so.2"
    loader.parent.mkdir()
    shutil.copyfile(root / LIBRARIES[0] / loader.name, loader)
    loader.chmod(0o755)
    for folder in ("bin", "lib", "lib64"):
        links[root / folder] = Path("usr") / folder
    links[root / "usr/bin/awk"] = Path("gawk")
    for path, target in links.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.symlink_to(target)
    for path in links:
        path.resolve(strict=True).relative_to(root.resolve())
    for package in packages:
        if not (root / "usr/share/doc" / package["name"] / "copyright").is_file():
            raise ValueError(f"Missing copyright for {package['name']}")
    notice = root / "usr/share/doc/lunet-fex"
    notice.mkdir()
    (notice / "packages.json").write_text(json.dumps(packages, indent=2) + "\n", encoding="utf-8")
    (notice / "README").write_text(
        "Debian trixie amd64 and i386 overlay for FEX. The binaries are unmodified.\n"
        "See packages.json and ../<package>/copyright. License texts are in /usr/share/common-licenses.\n"
        "Download the corresponding source archives and signed indexes from the same Lunet release.\n",
        encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lock", type=Path)
    parser.add_argument("cache", type=Path)
    parser.add_argument("root", type=Path)
    args = parser.parse_args()
    assemble(args.lock, args.cache, args.root)

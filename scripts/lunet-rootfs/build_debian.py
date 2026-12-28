#!/usr/bin/env python3
"""Build complete Lunet rootfs and rootfsSteam archives from locked Debian main packages."""
import argparse
import csv
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tempfile
import urllib.request

HERE = Path(__file__).resolve().parent
VERSION = "20261228.2"
TRIPLET = "aarch64-linux-gnu"
LOCK = HERE / "debian-arm64.lock"
SLOTS = {"base": "rootfs", "steam": "rootfsSteam"}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def read_packages(lock, profile):
    selected = {}
    with lock.open(encoding="utf-8", newline="") as stream:
        for row in csv.DictReader(stream, delimiter="\t"):
            name = row["name"]
            if (name in selected or not re.fullmatch(r"[a-z0-9][a-z0-9+.-]+", name)
                    or row["rootfs_steam_only"] not in ("0", "1")
                    or row["arch"] not in ("arm64", "all")
                    or not re.fullmatch(r"[0-9a-f]{64}", row["sha256"])
                    or not re.fullmatch(r"(debian/pool|debian-security/pool/updates)/main/"
                                        r"[a-z0-9]+/[a-z0-9+.-]+/[A-Za-z0-9_.+~-]+\.deb", row["archive"])
                    or ".." in row["archive"] or int(row["size"]) < 1):
                raise ValueError(f"Invalid package record for {name}")
            if profile == "steam" or row["rootfs_steam_only"] == "0":
                selected[name] = row
    if not {"base-files", "bash", "libc6", "xwayland", "vulkan-tools"}.issubset(selected):
        raise ValueError("Incomplete rootfs package set")
    # usrmerge installs the top-level lib/bin/sbin symlinks before all other packages.
    return sorted(selected.values(), key=lambda item: (item["name"] != "base-files", item["name"]))


def package_file(cache, row, offline):
    path = cache / row["archive"]
    if not path.exists() and not offline:
        path.parent.mkdir(parents=True, exist_ok=True)
        url = "https://deb.debian.org/" + row["archive"]
        with tempfile.TemporaryDirectory(dir=path.parent) as temp:
            partial = Path(temp) / "package"
            with urllib.request.urlopen(url, timeout=90) as source, partial.open("xb") as dst:
                shutil.copyfileobj(source, dst, 1 << 20)
            if partial.stat().st_size != int(row["size"]) or digest(partial) != row["sha256"]:
                raise ValueError(f"Download does not match lock: {row['name']}")
            partial.rename(path)
    if path.stat().st_size != int(row["size"]) or digest(path) != row["sha256"]:
        raise ValueError(f"Cache does not match lock: {row['name']}")
    return path


def prepare_tree(root, packages):
    # Convert absolute guest links before using the unpacked tree from the host.
    for item in root.rglob("*"):
        mode = item.lstat().st_mode
        if stat.S_ISLNK(mode):
            target = os.readlink(item)
            if target.startswith("/"):
                item.unlink()
                item.symlink_to(os.path.relpath(root / target.lstrip("/"), item.parent))
        elif not (stat.S_ISREG(mode) or stat.S_ISDIR(mode)):
            raise ValueError(f"Unsupported file type: {item.relative_to(root)}")
        elif mode & 0o6000:
            item.chmod(mode & 0o777)
    for item in root.rglob("*"):
        if item.is_symlink() and not item.resolve().is_relative_to(root):
            raise ValueError(f"Escaping symlink: {item.relative_to(root)}")
    for name in ("home/lunet", "root", "run/lunet", "run/dbus", "var/lib/dbus", "var/lib/lunet",
                 "opt/lunet", "opt/steam", "usr/local/bin", "usr/lib/alsa-lib", "usr/lib/lunet",
                 "usr/share/doc/lunet-runtime", "tmp/.X11-unix", "etc/ssl/certs", "var/tmp"):
        (root / name).mkdir(parents=True, exist_ok=True)
    for name in ("tmp", "tmp/.X11-unix", "var/tmp"):
        (root / name).chmod(0o1777)
    for name in ("passwd", "group"):
        shutil.copyfile(root / f"usr/share/base-passwd/{name}.master", root / "etc" / name)
    for name, value in {
        "hosts": "127.0.0.1 localhost lunet\n::1 localhost\n",
        "hostname": "lunet\n",
        "nsswitch.conf": "passwd: files\ngroup: files\nhosts: files dns\n",
        "timezone": "Etc/UTC\n",
        # Guest DNS / per-device machine identity come from the launcher at runtime.
        "resolv.conf": "",
        "machine-id": "",
    }.items():
        (root / "etc" / name).write_text(value, encoding="ascii")
    for name, target in {
        "etc/localtime": "../usr/share/zoneinfo/Etc/UTC",
        "usr/bin/which": "which.debianutils",
        "usr/bin/awk": "gawk",
        "usr/lib/dri": f"{TRIPLET}/dri",
        "var/lib/dbus/machine-id": "../../../etc/machine-id",
    }.items():
        (root / name).symlink_to(target)
    # Keep the app-injected PCM plugin directory real and expose Debian plugins beside it.
    for module in sorted((root / f"usr/lib/{TRIPLET}/alsa-lib").glob("*.so")):
        (root / "usr/lib/alsa-lib" / module.name).symlink_to(f"../{TRIPLET}/alsa-lib/{module.name}")

    certificates = sorted((root / "usr/share/ca-certificates/mozilla").glob("*.crt"))
    if not certificates:
        raise ValueError("Missing CA certificates")
    cert_dir = root / "etc/ssl/certs"
    with (cert_dir / "ca-certificates.crt").open("xb") as bundle:
        for cert in certificates:
            bundle.write(cert.read_bytes().rstrip() + b"\n")
            (cert_dir / (cert.stem + ".pem")).symlink_to(os.path.relpath(cert, cert_dir))
    subprocess.run(["openssl", "rehash", str(cert_dir)], check=True)
    doc = root / "usr/share/doc/lunet-runtime"
    shutil.copyfile(HERE / "NOTICE.txt", doc / "NOTICE.txt")
    with (doc / "packages.tsv").open("w", encoding="utf-8", newline="") as output:
        writer = csv.DictWriter(output, fieldnames=packages[0].keys(), delimiter="\t", lineterminator="\n")
        writer.writeheader()
        for row in packages:
            path = root / "usr/share/doc" / row["name"] / "copyright"
            if not path.is_file() or not path.stat().st_size:
                raise ValueError(f"Missing Debian notice for {row['name']}")
            writer.writerow(row)

def generate_data(root):
    # Use the exact target glibc/GLib instead of the builder's databases. No binfmt
    # registration or maintainer scripts, mounts, service activation or host home.
    qemu = root / ".build-qemu"
    shutil.copyfile(shutil.which("qemu-aarch64-static"), qemu)
    qemu.chmod(0o755)

    def run(program, *args, output=None):
        env = dict(PATH="/usr/bin:/bin", HOME="/home/lunet", LC_ALL="C.UTF-8", TZ="UTC",
                   SOURCE_DATE_EPOCH="0")
        subprocess.run([shutil.which("chroot"), root, "/.build-qemu", program, *args],
                       env=env, check=True, timeout=300, stdout=output)

    # localedef normally runs gzip, which is a foreign executable in this chroot.
    charmap = root / "usr/share/i18n/charmaps/UTF-8"
    with gzip.open(str(charmap) + ".gz", "rb") as source, charmap.open("xb") as target:
        shutil.copyfileobj(source, target)
    for locale in ("zh_CN", "en_US"):
        run("/usr/bin/localedef", "--no-archive", "-i", locale, "-f", "UTF-8", locale + ".utf8")
    charmap.unlink()
    lib = "/usr/lib/" + TRIPLET
    run(lib + "/glib-2.0/glib-compile-schemas", "/usr/share/glib-2.0/schemas")
    modules = lib + "/gio/modules"
    if (root / modules[1:]).is_dir():
        run(lib + "/glib-2.0/gio-querymodules", modules)
    pixbuf = lib + "/gdk-pixbuf-2.0"
    if (root / pixbuf[1:]).is_dir():
        with (root / pixbuf[1:] / "2.10.0/loaders.cache").open("xb") as output:
            run(pixbuf + "/gdk-pixbuf-query-loaders", output=output)
    if (root / "usr/bin/update-mime-database").is_file():
        run("/usr/bin/update-mime-database", "/usr/share/mime")
    qemu.unlink()


def pack(root, path):
    for name in ("usr/lib/os-release", "usr/lib/ld-linux-aarch64.so.1", "usr/bin/bash",
                 "usr/bin/python3", "usr/bin/Xwayland", "usr/bin/dbus-daemon", "usr/bin/vkcube",
                 "usr/bin/xkbcomp", "usr/bin/vulkaninfo", "etc/ssl/certs/ca-certificates.crt"):
        if not (root / name).is_file() or not (root / name).stat().st_size:
            raise ValueError(f"Missing required file: {name}")
    for name in ("opt/steam", "home/lunet", "root"):
        if any((root / name).iterdir()):
            raise ValueError(f"Unexpected user data: {name}")
    installed = sum(p.stat().st_size for p in root.rglob("*") if not p.is_symlink() and p.is_file())
    with subprocess.Popen(["tar", "-C", root, "--sort=name", "--format=gnu", "--owner=0",
                           "--group=0", "--numeric-owner", "--mtime=@0", "-cf", "-", "."],
                          stdout=subprocess.PIPE) as tar:
        with tar.stdout:
            subprocess.run(["zstd", "-T2", "-6", "-q", "-o", path], stdin=tar.stdout, check=True)
        if tar.wait():
            raise ValueError("Failed to write tar")
    return installed


def build(profile, cache, output, offline):
    packages = read_packages(LOCK, profile)
    name = f"lunet-rootfs-{profile}-arm64"
    filename = f"{name}-{VERSION}.tar.zst"
    destination = output / filename
    print(f"{name}: verifying and unpacking {len(packages)} packages", flush=True)
    with tempfile.TemporaryDirectory(prefix="lunet-rootfs-") as temp:
        root = Path(temp).resolve() / "root"
        root.mkdir()
        for row in packages:
            deb = package_file(cache, row, offline)
            subprocess.run(["dpkg-deb", "--threads-max=2", "-x", deb, root], check=True)
        prepare_tree(root, packages)
        print(f"{name}: generating guest databases", flush=True)
        generate_data(root)
        print(f"{name}: compressing", flush=True)
        installed = pack(root, destination)
    component = dict(id=name, slot=SLOTS[profile], abi="aarch64-rootfs", entry=".", file=filename,
                     version=VERSION, unpackedSize=installed, size=destination.stat().st_size,
                     sha256=digest(destination))
    print(json.dumps(component), flush=True)
    return component


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new output directory")
    parser.add_argument("--cache", type=Path, required=True, help="Debian pool cache")
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--profile", choices=["all", *SLOTS], default="all")
    args = parser.parse_args()
    os.umask(0o022)
    os.environ.update({"LC_ALL": "C.UTF-8", "TZ": "UTC"})
    args.output.mkdir()
    profiles = ["steam", "base"] if args.profile == "all" else [args.profile]
    components = [build(profile, args.cache, args.output, args.offline) for profile in profiles]
    (args.output / "components.json").write_text(json.dumps(components, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()

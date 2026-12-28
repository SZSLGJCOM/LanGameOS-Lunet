#!/usr/bin/env python3
"""Stage or independently verify a Lunet component release without network access."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from urllib.parse import urlsplit

import build_catalog as catalog


TIERS = {"adrenoA6xx", "adrenoA7xx", "adrenoA8xx", "mali", "other"}
ROOTFS = {"rootfs", "rootfsSteam", "rootfsDesktop"}
# Commands used by the session and its ready signal in guest/lunet-plasma.
DESKTOP_COMMANDS = {
    "usr/local/bin/lunet-plasma", "usr/bin/bash", "usr/bin/dbus-run-session", "usr/bin/dbus-uuidgen",
    "usr/bin/xauth", "usr/bin/Xwayland", "usr/bin/xset", "usr/bin/kwin_x11", "usr/bin/kded5",
    "usr/bin/plasmashell", "usr/lib/qt5/bin/qdbus",
}
META = {"catalog.json", "catalog.sig", "sources.json", "setup.json"}
CORE_FIELDS = {"file", "id", "slot", "version"}
OPTIONAL_FIELDS = {"abi", "gpuTiers", "sha256", "size", "priority", "entry", "unpackedSize", "driverCompat", "partSize"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique_keys(pairs):
    data = dict(pairs)
    require(len(data) == len(pairs), "duplicate JSON key")
    return data


def https_host(base):
    # Matches DefaultCatalogPolicy's exact domain rules. Paths name directories
    # because the app appends each catalog file name to the configured base.
    require(isinstance(base, str) and base.startswith("https://") and base.isascii() and
            not any(c.isspace() or ord(c) < 32 or c in "@?#\\" for c in base),
            "release sources require an HTTPS directory without credentials, query or fragment")
    uri = urlsplit(base)
    host = uri.hostname or ""
    require(uri.port != 0 and not uri.netloc.endswith(":") and 1 <= len(host) <= 253 and "." in host
            and all(re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", label)
                    for label in host.split("."))
            and re.search(r"[a-z]", host.split(".")[-1]) and not host.endswith((".local", ".localhost"))
            and not host.startswith("127.")
            and not any(marker in host for marker in ("xiaoji.com", "masnet.cn", "vgabc.com", "gamehub-cdn")),
            "source host is not permitted by the Android product policy")
    require(all(re.fullmatch(r"[A-Za-z0-9._~-]+", s) and s not in (".", "..")
                for s in uri.path.rstrip("/").split("/")[1:]), "expected plain HTTPS directory segments")
    return host


def read_spec(path):
    with path.open("rb") as stream:
        raw = stream.read(catalog.SETUP_MAX_BYTES + 1)
    require(len(raw) <= catalog.SETUP_MAX_BYTES, "release spec exceeds 1 MiB")
    return json.loads(raw.decode("utf-8"), object_pairs_hook=unique_keys)


def trusted_hosts(hosts):
    require(isinstance(hosts, list) and 1 <= len(hosts) <= 32
            and all(isinstance(host, str) and https_host("https://" + host) == host for host in hosts)
            and len(set(hosts)) == len(hosts), "expected up to 32 unique exact lowercase trustedHosts")
    return set(hosts)


def load_spec(path):
    spec = read_spec(path)
    require(isinstance(spec, dict) and set(spec) - {"mirrors", "trustedHosts"} == {"source", "base_url", "components"}
            and catalog.safe_name(spec["source"], 64) and isinstance(spec.get("mirrors", []), list),
            "spec requires source, base_url, components and optional mirrors and trustedHosts")
    hosts = {https_host(url) for url in [spec["base_url"], *spec.get("mirrors", [])]}
    if "trustedHosts" in spec:
        require(hosts <= trusted_hosts(spec["trustedHosts"]), "source missing from trustedHosts")
    validate_components(spec["components"])
    return spec


def validate_components(components):
    require(isinstance(components, list) and components, "empty or malformed component list")
    layouts = {}
    for item in components:
        require(isinstance(item, dict) and CORE_FIELDS <= item.keys() <= CORE_FIELDS | OPTIONAL_FIELDS
                and all(isinstance(item[k], str) for k in CORE_FIELDS)
                and all(v is not None for v in item.values()), "invalid component fields")
        name = item["file"]
        require(catalog.safe_name(name, 128) and name.lower() not in META and not name.endswith("."),
                "unsafe or reserved payload file name")
        if "partSize" in item:
            require(type(item["partSize"]) is int and 0 < item["partSize"] <= catalog.PART_MAX,
                    "invalid component partSize")
        require(layouts.setdefault(name, item.get("partSize")) == item.get("partSize"),
                "shared payload must have the same partSize")
        require(isinstance(item.get("abi", ""), str) and isinstance(item.get("gpuTiers", []), list)
                and all(isinstance(t, str) and t in TIERS for t in item.get("gpuTiers", [])),
                "invalid ABI or GPU tiers")
        slot = item["slot"]
        if "entry" in item:
            entry = item["entry"]
            directory = slot in ROOTFS or slot == "fexRootfsDir"
            require(isinstance(entry, str) and len(entry) <= 512 and (
                (directory and entry in ("", ".")) or
                all(catalog.safe_name(s, 128) for s in entry.split("/"))), "unsafe component entry")
        elif slot in {"vulkanDriver", "wine", "x86Emulator", "steamProton"}:
            raise ValueError(f"{slot} requires entry")
    names = {item["file"] for item in components}
    require(len({name.lower() for name in names}) == len(names), "case-colliding payload names")
    split = {name.lower() for name, part in layouts.items() if part}
    require(not any(name[:-9].lower() in split and re.search(r"\.part\d{4}$", name, re.I) for name in names),
            "payload name conflicts with a split component")


def source_text(spec):
    source = spec["source"]
    config = {"sources": {source: spec["base_url"]}}
    if spec.get("mirrors"):
        config["mirrors"] = {source: spec["mirrors"]}
    return json.dumps(config)


def apk_files(spec, public_key, setup, bundled):
    files = {"trusted_keys.json": json.dumps([public_key])}
    if bundled:
        files["default-setup.json"] = setup
    else:
        hosts = sorted(spec.get("trustedHosts") or
                       {https_host(url) for url in [spec["base_url"], *spec.get("mirrors", [])]})
        descriptor = json.dumps({"url": spec["base_url"].rstrip("/") + "/setup.json",
                                 "trustedHosts": hosts, "requireSignature": True})
        require(len(descriptor.encode()) <= 65536, "remote-catalog.json exceeds 64 KiB")
        files["remote-catalog.json"] = descriptor
    return files


def feed_archive(paths, target):
    with target:
        for path in paths:
            with path.open("rb") as source:
                shutil.copyfileobj(source, target, 1 << 20)


@contextmanager
def decompressed(paths):
    # One zstd frame may cross any number of part boundaries. Feed stdin while
    # draining stdout so verification needs neither a full-size copy nor RAM.
    with subprocess.Popen(["zstd", "-qdc", "-M128MB"], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc, \
            ThreadPoolExecutor(max_workers=1) as pool:
        writer = pool.submit(feed_archive, paths, proc.stdin)
        with proc.stdout as stream:
            yield stream
            while stream.read(1 << 20):
                pass
        writer.result()
        require(proc.wait() == 0, "zstd decompression failed")


def check_desktop(files, component):
    for name in sorted(DESKTOP_COMMANDS | {"usr/lib/lunet/desktop-qt.so"}):
        size, mode = files.get(name, (0, 0))
        require(size > 0 and (name not in DESKTOP_COMMANDS or mode & 0o111),
                f"{component['id']}: missing or invalid desktop file {name}")
    if "unpackedSize" in component:
        require(sum(size for size, _ in files.values()) == component["unpackedSize"],
                f"{component['id']}: desktop unpackedSize differs from the archive")


def check_archive(path, component):
    # Dry scan only. Match lunet-rootfs and lunet-components/extract without
    # unpacking binaries, following guest links or buffering a whole rootfs.
    rootfs = component["slot"] in ROOTFS
    directory = rootfs or component["slot"] == "fexRootfsDir"
    entry = component.get("entry", "")
    found = entry in ("", ".")
    required = {"usr/lib/os-release", "usr/lib/ld-linux-aarch64.so.1"} if rootfs else set()
    desktop = {} if component["slot"] == "rootfsDesktop" else None
    paths = path if isinstance(path, list) else [path]
    prefix = b""
    for part in paths:
        with part.open("rb") as stream:
            prefix += stream.read(4 - len(prefix))
        if len(prefix) == 4:
            break
    require(prefix == b"\x28\xb5\x2f\xfd", "expected a zstd archive")
    with decompressed(paths) as stream:
        with tarfile.open(fileobj=stream, mode="r|") as archive:
            count = 0
            for member in archive:
                count += 1
                require(rootfs or count <= 500_000, "too many component archive entries")
                name = PurePosixPath(member.name)
                require(member.name and not name.is_absolute() and ".." not in name.parts,
                        "unsafe archive path")
                require(member.type in (tarfile.REGTYPE, tarfile.AREGTYPE, tarfile.DIRTYPE,
                                        tarfile.SYMTYPE) or rootfs and member.islnk(),
                        "unsupported component archive entry type")
                if member.islnk() or member.issym() and not rootfs:
                    target = PurePosixPath(member.linkname)
                    require(member.linkname and not target.is_absolute() and ".." not in target.parts,
                            "unsafe archive link")
                if desktop is not None:
                    require(str(name) not in desktop, "duplicate desktop file")
                    if member.isreg():
                        desktop[str(name)] = (member.size, member.mode)
                    elif member.islnk():
                        # Android materializes hard links as copies. Count each such path as
                        # build-desktop.sh's find -type f does and require an earlier target.
                        require(str(target) in desktop, "missing desktop hard link target")
                        desktop[str(name)] = desktop[str(target)]
                required.discard(str(name))
                if str(name) == entry:
                    found = member.issym() or member.isdir() == directory
                elif directory and entry and name.is_relative_to(entry):
                    found = True
                archive.members.clear()
    require(count and found and not required, f"{component['id']}: incomplete archive or missing entry")
    if desktop is not None:
        check_desktop(desktop, component)


def file_set(directory, names):
    require(directory.is_dir() and not directory.is_symlink() and
            {p.name for p in directory.iterdir()} == set(names), "unexpected or missing release entries")
    for path in directory.iterdir():
        require(not path.is_symlink() and path.is_file(), "expected regular release files")


def check_text(directory, files):
    for name, text in files.items():
        expected = text.encode("utf-8")
        with (directory / name).open("rb") as stream:
            require(stream.read(len(expected) + 1) == expected, f"{name} does not match the reviewed inputs")


def text_receipts(files):
    receipts = {}
    for name, text in files.items():
        raw = text.encode("utf-8")
        receipts[name] = {"size": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}
    return receipts


def file_receipt(path):
    sha = hashlib.sha256()
    size = 0
    with path.open("rb") as stream:
        while block := stream.read(1 << 20):
            sha.update(block)
            size += len(block)
    return {"size": size, "sha256": sha.hexdigest()}


def staged_files(site, components):
    # Derive names only from reviewed inputs. Neither the staged catalog nor
    # directory entries can select an arbitrary path for verification.
    counts = {}
    for path in site.iterdir():
        if match := re.fullmatch(r"(.+)\.part[0-9]{4}", path.name):
            counts[match[1]] = counts.get(match[1], 0) + 1
    staged = {}
    for item in components:
        name = item["file"]
        if "partSize" not in item:
            staged[name] = [site / name]
        elif name not in staged:
            count = counts.get(name, 0)
            require(2 <= count <= catalog.PART_COUNT_MAX, "missing or excessive component parts")
            staged[name] = [site / f"{name}.part{i:04d}" for i in range(1, count + 1)]
    file_set(site, META | {path.name for paths in staged.values() for path in paths})
    for item in components:
        if "partSize" in item:
            paths = staged[item["file"]]
            part = item["partSize"]
            require(all(path.stat().st_size == part for path in paths[:-1])
                    and 0 < paths[-1].stat().st_size <= part, "invalid component part boundaries")
    return staged


def stage_payload(site, path, item):
    if "partSize" not in item:
        shutil.copyfile(path, site / path.name)
        return
    with path.open("rb") as source:
        size = item["size"]
        part = item["partSize"]
        for index, offset in enumerate(range(0, size, part), 1):
            with (site / f"{path.name}.part{index:04d}").open("xb") as target:
                remaining = min(part, size - offset)
                while remaining:
                    block = source.read(min(remaining, 1 << 20))
                    require(block, "payload truncated while splitting")
                    target.write(block)
                    remaining -= len(block)
        require(not source.read(1), "payload grew while splitting")


def authentic_catalog(public_key, text, signature):
    from cryptography.exceptions import InvalidSignature
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

    try:
        Ed25519PublicKey.from_public_bytes(bytes.fromhex(public_key)).verify(
            bytes.fromhex(signature), catalog.DOMAIN + text.encode("utf-8"))
    except InvalidSignature:
        return False
    return True


def verify(root, spec, public_key, bundled):
    require(re.fullmatch(r"[0-9a-f]{64}", public_key), "expected an independently trusted Ed25519 public key")
    site, assets = root / "site", root / "assets"
    staged = staged_files(site, spec["components"])
    require(assets.is_dir() and not assets.is_symlink() and list(assets.iterdir()) == [assets / "lunet-setup"],
            "unexpected APK asset root")
    _, count, text = catalog.catalog_text(spec, site, staged)
    with (site / "catalog.sig").open("rb") as stream:
        sig = stream.read(129)
    require(re.fullmatch(b"[a-f0-9]{128}", sig), "invalid catalog signature encoding")
    signature = sig.decode("ascii")
    require(authentic_catalog(public_key, text, signature),
            "catalog signature, payloads or trusted public key do not match")
    sources = source_text(spec)
    setup = catalog.setup_text(text, sources, signature)
    metadata = {"setup.json": setup, "catalog.json": text, "catalog.sig": signature, "sources.json": sources}
    check_text(site, metadata)
    apk = apk_files(spec, public_key, setup, bundled)
    file_set(assets / "lunet-setup", apk)
    check_text(assets / "lunet-setup", apk)
    components = json.loads(text)["components"]
    downloads = []
    for item in components:
        paths = staged[item["file"]]
        check_archive(paths, item)
        for path in paths:
            info = file_receipt(path) if len(paths) > 1 else {"sha256": item["sha256"], "size": item["size"]}
            downloads.append({"id": item["id"], **info, "url": spec["base_url"].rstrip("/") + "/" + path.name})
    receipts = text_receipts(metadata)
    return {"components": count, "publicKey": public_key, "bundled": bundled,
            "catalogSha256": receipts["catalog.json"]["sha256"],
            "setupSha256": receipts["setup.json"]["sha256"],
            "siteMetadata": receipts, "apkAssets": text_receipts(apk),
            "downloadBytes": sum(c["size"] for c in components),
            "files": downloads}


def write_files(directory, files):
    directory.mkdir(parents=True)
    for name, value in files.items():
        (directory / name).write_bytes(value.encode("utf-8"))


def build(root, spec, key_file, payload_dir, bundled):
    # Copy only explicitly selected payloads. Check the archive before staging,
    # including when an input name is a second link to the key file.
    for item in spec["components"]:
        path = payload_dir / item["file"]
        require(path.is_file() and not path.is_symlink() and catalog.separate_payload(path, key_file),
                "expected a regular payload separate from the signing key")
        require(0 < path.stat().st_size <= catalog.PAYLOAD_MAX, "payload size out of range")
        with path.open("rb") as stream:
            require(stream.read(4) == b"\x28\xb5\x2f\xfd", "expected a zstd archive")
    key = catalog.signing_key(key_file)
    public = key.public_key().public_bytes_raw().hex()
    _, _, text = catalog.catalog_text(spec, payload_dir)
    signed = catalog.signed_files(key, text, source_text(spec))
    apk = apk_files(spec, public, signed["setup.json"], bundled)
    root.mkdir()
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        stage = Path(tmp)
        write_files(stage / "site", signed)
        write_files(stage / "assets" / "lunet-setup", apk)
        for file, item in {c["file"]: c for c in json.loads(text)["components"]}.items():
            stage_payload(stage / "site", payload_dir / file, item)
        result = verify(stage, spec, public, bundled)
        (stage / "assets").rename(root / "assets")
        (stage / "site").rename(root / "site")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("build", "verify"))
    parser.add_argument("--spec", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--key", type=Path, help="build only, raw 32-byte Ed25519 seed file")
    parser.add_argument("--payload-dir", type=Path)
    parser.add_argument("--public-key", help="verify only, trusted public key in lowercase hex")
    parser.add_argument("--bundled", action="store_true", help="embed setup in the APK instead of a remote descriptor")
    args = parser.parse_args()
    spec = load_spec(args.spec)
    if args.command == "build":
        if not args.key or not args.payload_dir or args.public_key:
            parser.error("build requires --key and --payload-dir")
        report = build(args.out, spec, args.key, args.payload_dir, args.bundled)
    else:
        if not args.public_key or args.key or args.payload_dir:
            parser.error("verify requires --public-key and no private key")
        report = verify(args.out, spec, args.public_key, args.bundled)
    print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except ImportError:
        sys.exit("requires cryptography with Ed25519 support")
    except (OSError, ValueError, tarfile.TarError, EOFError) as exc:
        sys.exit(f"release failed: {exc}")

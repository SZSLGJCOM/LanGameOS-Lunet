#!/usr/bin/env python3
"""Build a private, debug-only asset set and independently check the resulting APK."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import tarfile
import tempfile
import zipfile

import build_catalog as catalog
import release_catalog as release
from release_catalog import require


SOURCES = '{"sources":{"bundled":"apk://lunet-offline"}}'
SETUP = "lunet-setup/default-setup.json"
PUBLIC = "lunet-offline/public-key.hex"
PREVIOUS = "lunet-offline/previous-setup.sha256"
ANCESTORS = "lunet-offline/ancestor-setups.sha256"
MAX_ANCESTORS = 16


def inputs(spec, payload_dir, staged=None):
    require(isinstance(spec, dict) and set(spec) == {"source", "components"} and spec["source"] == "bundled",
            "offline specs require only source=bundled and components")
    release.validate_components(spec["components"])
    files = {}
    for item in spec["components"]:
        require({"size", "sha256"} <= item.keys(), "pin every offline component by size and sha256")
        require("partSize" not in item, "partSize only applies to hosted components")
        path = staged[item["file"]][0] if staged else payload_dir / item["file"]
        require(path.is_file() and not path.is_symlink(), "expected a regular payload")
    _, count, text = catalog.catalog_text(spec, payload_dir, staged)
    for item in json.loads(text)["components"]:
        name = "lunet-offline/" + item["sha256"] + ".bin"
        path = staged[item["file"]][0] if staged else payload_dir / item["file"]
        files[name] = (path, item["size"], item["sha256"])
    return text, count, files


def check_bytes(stream, size, digest):
    actual = hashlib.sha256()
    remaining = size
    while chunk := stream.read(min(remaining + 1, 1 << 20)):
        remaining -= len(chunk)
        require(remaining >= 0, "oversized APK payload")
        actual.update(chunk)
    require(remaining == 0 and actual.hexdigest() == digest, "APK payload differs from the spec")


def receipt(public, text, count, files):
    return {"debugOnly": True, "publicKey": public, "components": count,
            "catalogSha256": hashlib.sha256(text.encode()).hexdigest(),
            "payloadBytes": sum(size for _, size, _ in files.values())}


def previous_setup(previous_assets):
    """Check the original setup bytes, including the fixed local-only source."""
    from cryptography.exceptions import InvalidSignature
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

    require(previous_assets.is_dir() and not previous_assets.is_symlink() and
            all(not (previous_assets / folder).is_symlink() for folder in ("lunet-offline", "lunet-setup")),
            "invalid previous kit directory")
    path, key = previous_assets / SETUP, previous_assets / PUBLIC
    for file, limit in ((path, catalog.SETUP_MAX_BYTES), (key, 64)):
        require(file.is_file() and not file.is_symlink() and 0 < file.stat().st_size <= limit,
                "invalid previous kit input")
    raw, public = path.read_bytes(), key.read_bytes()
    old = json.loads(raw.decode("utf-8"), object_pairs_hook=release.unique_keys)
    require(isinstance(old, dict) and isinstance(old.get("catalog"), str) and
            isinstance(old.get("signature"), str) and re.fullmatch("[a-f0-9]{128}", old["signature"]) and
            raw == catalog.setup_text(old["catalog"], SOURCES, old["signature"]).encode() and
            re.fullmatch(b"[a-f0-9]{64}", public), "expected a canonical signed previous offline setup")
    try:
        Ed25519PublicKey.from_public_bytes(bytes.fromhex(public.decode())).verify(
            bytes.fromhex(old["signature"]), catalog.DOMAIN + old["catalog"].encode())
    except InvalidSignature:
        raise ValueError("invalid previous signature") from None
    original = json.loads(old["catalog"], object_pairs_hook=release.unique_keys)
    require(isinstance(original, dict) and set(original) == {"schema", "components"} and
            original["schema"] == 1 and isinstance(original["components"], list) and original["components"] and
            all(isinstance(item, dict) and item.get("schema") == 1 and item.get("source") == "bundled"
                for item in original["components"]), "invalid previous catalog")
    return original, hashlib.sha256(raw).hexdigest()


def check_preserved(original, current):
    require(original["schema"] == current["schema"] and
            all(item in current["components"] for item in original["components"]),
            "a successor kit must preserve every previous component unchanged")


def predecessor(previous_assets, text):
    """Pin one exact, previously signed offline setup, never a second general-purpose key."""
    if previous_assets is None:
        return {}
    original, pin = previous_setup(previous_assets)
    check_preserved(original, json.loads(text))
    return {PREVIOUS: pin}


def desktop_predecessors(previous_assets, ancestors):
    require(len(ancestors) <= MAX_ANCESTORS, "at most 16 ancestor kits are supported")
    original, pin = previous_setup(previous_assets)
    successor, directory = original, previous_assets
    chain = []
    for ancestor in ancestors:
        older, digest = previous_setup(ancestor)
        link = directory / PREVIOUS
        require(link.is_file() and not link.is_symlink() and link.stat().st_size == 64 and
                link.read_bytes() == digest.encode("ascii") and digest != pin and digest not in chain,
                "ancestor does not match its immediate successor")
        check_preserved(older, successor)
        chain.append(digest)
        successor, directory = older, ancestor
    pins = {PREVIOUS: pin}
    if chain:
        pins[ANCESTORS] = "\n".join(chain)
    return original, pins


def desktop_inputs(previous_assets, desktop_dir, ancestors):
    """Rebuild the reviewed spec in memory. Old file names never select filesystem paths."""
    original, pins = desktop_predecessors(previous_assets, ancestors)
    components = []
    staged = {}
    for item in original["components"]:
        require(item.get("slot") != "rootfsDesktop", "previous kit already contains a desktop")
        digest = item.get("sha256")
        require(isinstance(digest, str) and re.fullmatch("[a-f0-9]{64}", digest) and
                isinstance(item.get("file"), str), "invalid previous payload reference")
        staged[item["file"]] = [previous_assets / "lunet-offline" / (digest + ".bin")]
        components.append({k: v for k, v in item.items() if k not in ("schema", "source")})

    archive = desktop_dir / "desktop.tar.zst"
    checksum = desktop_dir / "desktop.sha256"
    installed = desktop_dir / "installed-bytes"
    for path, limit in ((archive, catalog.PAYLOAD_MAX), (checksum, 128), (installed, 32)):
        require(path.is_file() and not path.is_symlink() and 0 < path.stat().st_size <= limit,
                f"missing or invalid desktop build output: {path.name}")
    match = re.fullmatch(rb"([0-9a-f]{64})  desktop[.]tar[.]zst\n?", checksum.read_bytes())
    require(match, "invalid desktop.sha256 from build-desktop.sh")
    digest = match[1].decode("ascii")
    unpacked = installed.read_bytes()
    require(re.fullmatch(rb"[1-9][0-9]*\n?", unpacked), "invalid installed-bytes from build-desktop.sh")
    require(archive.name not in staged, "desktop file name conflicts with an existing component")
    staged[archive.name] = [archive]
    components.append({"id": "lunet-rootfs-desktop-aarch64", "slot": "rootfsDesktop",
                       "version": "plasma-" + digest[:12], "abi": "aarch64-rootfs", "file": archive.name,
                       "size": archive.stat().st_size, "sha256": digest, "unpackedSize": int(unpacked)})
    text, count, files = inputs({"source": "bundled", "components": components}, desktop_dir, staged)
    check_preserved(original, json.loads(text))
    return text, count, files, pins


def kit_inputs(spec, payload_dir, previous_assets, desktop_dir, ancestors):
    if desktop_dir is not None:
        require(previous_assets is not None and spec is None and payload_dir is None,
                "--desktop-dir requires --previous-assets and replaces --spec and --payload-dir")
        return desktop_inputs(previous_assets, desktop_dir, ancestors)
    require(spec is not None and payload_dir is not None and not ancestors,
            "use --spec with --payload-dir, or --desktop-dir with --previous-assets and optional --ancestor-assets")
    text, count, files = inputs(release.read_spec(spec), payload_dir)
    return text, count, files, predecessor(previous_assets, text)


def build(spec, payload_dir, out, previous_assets=None, desktop_dir=None, ancestors=()):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

    require(not out.exists() and not out.is_symlink(), "use a new directory or reuse the existing signed assets")
    text, count, files, pins = kit_inputs(spec, payload_dir, previous_assets, desktop_dir, ancestors)
    # Reuse the resulting folder for repeat APK builds. No private seed is persisted.
    key = Ed25519PrivateKey.generate()
    public = key.public_key().public_bytes_raw().hex()
    signed = catalog.signed_files(key, text, SOURCES)
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        stage = Path(tmp) / "assets"
        release.write_files(stage / "lunet-setup", {"default-setup.json": signed["setup.json"]})
        release.write_files(stage / "lunet-offline", {"public-key.hex": public})
        for name, pin in pins.items():
            (stage / name).write_bytes(pin.encode("ascii"))
        for name, (path, size, digest) in files.items():
            shutil.copyfile(path, stage / name)
            with (stage / name).open("rb") as stream:
                check_bytes(stream, size, digest)
        for item in json.loads(text)["components"]:
            release.check_archive(stage / "lunet-offline" / (item["sha256"] + ".bin"), item)
        stage.rename(out)
    return receipt(public, text, count, files)


def verify(spec, payload_dir, apk, public, previous_assets=None, desktop_dir=None, ancestors=()):
    from cryptography.exceptions import InvalidSignature
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

    require(re.fullmatch(r"[a-f0-9]{64}", public), "pin the public key from the local build receipt")
    text, count, files, pins = kit_inputs(spec, payload_dir, previous_assets, desktop_dir, ancestors)
    for item in json.loads(text)["components"]:
        if item["slot"] == "rootfsDesktop":
            release.check_archive(files["lunet-offline/" + item["sha256"] + ".bin"][0], item)
    with zipfile.ZipFile(apk) as archive:
        names = [n[7:] for n in archive.namelist() if n.startswith(("assets/lunet-setup/", "assets/lunet-offline/"))]
        require(len(names) == len(set(names)) and set(names) == {PUBLIC, SETUP, *files, *pins},
                "duplicate, unexpected or missing setup/offline assets")
        for name, pin in pins.items():
            with archive.open("assets/" + name) as stream:
                require(stream.read(len(pin) + 1) == pin.encode("ascii"), "previous setup pin mismatch")
        with archive.open("assets/" + PUBLIC) as stream:
            require(stream.read(65) == public.encode("ascii"), "APK public key differs from build receipt")
        with archive.open("assets/" + SETUP) as stream:
            raw = stream.read(catalog.SETUP_MAX_BYTES + 1)
        require(len(raw) <= catalog.SETUP_MAX_BYTES, "setup too large")
        setup = json.loads(raw.decode("utf-8"), object_pairs_hook=release.unique_keys)
        sig = setup.get("signature") if isinstance(setup, dict) else None
        require(isinstance(sig, str) and re.fullmatch(r"[a-f0-9]{128}", sig)
                and raw == catalog.setup_text(text, SOURCES, sig).encode(), "unexpected APK setup")
        try:
            Ed25519PublicKey.from_public_bytes(bytes.fromhex(public)).verify(
                bytes.fromhex(sig), catalog.DOMAIN + text.encode())
        except InvalidSignature:
            raise ValueError("invalid catalog signature") from None
        for name, (_, size, digest) in files.items():
            with archive.open("assets/" + name) as stream:
                check_bytes(stream, size, digest)
    return receipt(public, text, count, files)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    create = commands.add_parser("build")
    create.add_argument("--out", type=Path, required=True)
    check = commands.add_parser("verify")
    check.add_argument("--apk", type=Path, required=True)
    check.add_argument("--public-key", required=True)
    for cmd in (create, check):
        cmd.add_argument("--previous-assets", type=Path, help="reviewed prior offline kit, retained in full")
        source = cmd.add_mutually_exclusive_group(required=True)
        source.add_argument("--spec", type=Path, help="reviewed offline component spec")
        source.add_argument("--desktop-dir", type=Path, help="append build-desktop.sh outputs to --previous-assets")
        cmd.add_argument("--payload-dir", type=Path, help="payload directory for --spec")
        cmd.add_argument("--ancestor-assets", type=Path, action="append", default=[],
                         help="earlier kit linked by the last kit, newest first (only with --desktop-dir)")
    args = parser.parse_args()
    try:
        kit = (args.previous_assets, args.desktop_dir, args.ancestor_assets)
        result = (build(args.spec, args.payload_dir, args.out, *kit) if args.command == "build" else
                  verify(args.spec, args.payload_dir, args.apk, args.public_key, *kit))
    except (ValueError, zipfile.BadZipFile, tarfile.TarError, OSError) as exc:
        parser.error(str(exc))
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()

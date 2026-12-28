#!/usr/bin/env python3
"""Build and sign a Lunet *development* component catalog.

The private key never lives in the repo: pass its path with --key (raw 32-byte Ed25519 seed).
Signature = Ed25519 over b"lunet-catalog-v1\\0" + catalog.json bytes, hex-encoded.

spec.json:
  {"source": "dev", "base_url": "http://127.0.0.1:8765",
   "components": [{"id": "...", "slot": "rootfs", "version": "...", "file": "x.tar.zst",
                   "entry": "icd.json" (optional), "gpuTiers": [] (optional),
                   "abi": "arm64-v8a" (optional, default), "priority": 0 (optional, omitted = 0),
                   "unpackedSize": 1269566006 (optional; bytes of the unpacked tree),
                   "sha256": "<64 lowercase hex>" (optional pin; the payload must match),
                   "size": 147580277 (optional pin; the payload must match)}]}
"""
import argparse, hashlib, json, os, re, sys

DOMAIN = b"lunet-catalog-v1\0"
SETUP_MAX_BYTES = 1 << 20  # setup_bundle.rs MAX_BYTES

# Mirrors crates/lunet-components/src/manifest.rs: Slot names/aliases and
# ComponentManifest::abi_matches_device. Keep in sync with that file.
SLOTS = {"rootfs", "rootfsSteam", "vulkanDriver", "dxvk", "vkd3d", "x86Emulator", "fexRootfs",
         "fexRootfsDir", "smokeHello", "wine", "rootfsDesktop", "fexDll", "steamProton"}
SLOT_ALIASES = {"vkd3dProton": "vkd3d", "vkd3d-proton": "vkd3d",
                "fex-dll": "fexDll", "fexArm64ec": "fexDll"}
# ABIs ComponentManager.abi() reports; an entry tagged with one must equal the device's ABI.
DEVICE_ABIS = {"arm64-v8a", "armeabi-v7a", "x86_64", "x86"}
# Foreign ABI tags the parser accepts on any device, per slot.
FOREIGN_ABIS = {
    "vulkanDriver": {"aarch64-glibc", "aarch64-linux-gnu"},
    "rootfs": {"aarch64-rootfs"},
    "rootfsSteam": {"aarch64-rootfs"},
    "rootfsDesktop": {"aarch64-rootfs"},
    "fexRootfs": {"x86_64-rootfs"},
    "fexRootfsDir": {"x86_64-rootfs-dir", "x86_64-rootfs"},
    "smokeHello": {"x86_64-static"},
    "wine": {"x86_64-linux", "aarch64-linux", "arm64ec-linux", "arm64x-linux"},
    "steamProton": {"aarch64-linux"},
    "dxvk": {"win-dll-x64-x32", "win-dll-arm64ec", "win-dll-arm64x"},
    "vkd3d": {"win-dll-x64-x86", "win-dll-arm64ec", "win-dll-arm64x"},
    "fexDll": {"win-dll-fex", "win-dll-arm64ec"},
}
DEFAULT_ABI = "arm64-v8a"
PRIORITY_MAX = 2**32 - 1  # Rust field is u32; omitted means 0
UNPACKED_MAX = 64 << 30  # manifest.rs MAX_UNPACKED_BYTES; omitted means unknown
PAYLOAD_MAX = 16 << 30  # manifest.rs MAX_COMPONENT_BYTES
PART_MAX = (2 << 30) - 1
PART_COUNT_MAX = 9999


def safe_name(value, limit):
    return isinstance(value, str) and 0 < len(value) <= limit and not value.startswith(".") and bool(
        re.fullmatch(r"[a-zA-Z0-9._-]+", value))


def driver_compat(value, slot, abi):
    # The Android Bionic host ICD and the glibc guest ICD are not interchangeable.
    if slot != "vulkanDriver" or not isinstance(value, dict):
        sys.exit("driverCompat requires a vulkanDriver component")
    for key, field in value.items():
        if key == "driverKind":
            valid = field == ("android-bionic" if abi in DEVICE_ABIS else "guest-glibc")
        elif key == "mesaCommit":
            valid = isinstance(field, str) and re.fullmatch(r"[a-fA-F0-9]{8,64}", field)
        elif key in ("chipIds", "gpuIds"):
            valid = isinstance(field, list) and all(type(v) is int and 0 < v <= PRIORITY_MAX for v in field)
        elif key == "minKbaseUapi":
            valid = isinstance(field, list) and len(field) == 2 and all(type(v) is int and 0 <= v <= 65535 for v in field)
        elif key in ("dxvkMinVersion", "vkd3dMinVersion"):
            valid = safe_name(field, 32)
        else:
            sys.exit("unknown driverCompat field")
        if not valid:
            sys.exit(f"invalid driverCompat.{key} for this component")
    return value


def entry(spec, payload_dir, source, paths=None):
    cid = spec["id"]
    if not (safe_name(cid, 64) and safe_name(source, 64) and safe_name(spec["version"], 32)
            and safe_name(spec["file"], 128)):
        sys.exit("invalid component id, source, version or file")
    slot = SLOT_ALIASES.get(spec["slot"], spec["slot"])
    if slot not in SLOTS:
        sys.exit(f"{cid}: unknown slot {spec['slot']!r}")
    abi = spec.get("abi", DEFAULT_ABI)
    if slot == "steamProton" and (abi != "aarch64-linux" or spec.get("entry") != "lunet-proton"):
        sys.exit(f"{cid}: steamProton requires abi aarch64-linux and entry lunet-proton")
    if abi not in DEVICE_ABIS and abi not in FOREIGN_ABIS.get(slot, ()):
        sys.exit(f"{cid}: abi {abi!r} is not accepted for slot {slot}")
    priority = spec.get("priority")
    if priority is not None and (type(priority) is not int or not 0 <= priority <= PRIORITY_MAX):
        sys.exit(f"{cid}: priority must be an integer in 0..={PRIORITY_MAX}")
    unpacked = spec.get("unpackedSize")
    if unpacked is not None and (type(unpacked) is not int or not 0 < unpacked <= UNPACKED_MAX):
        sys.exit(f"{cid}: unpackedSize must be an integer in 1..={UNPACKED_MAX}")
    pin = spec.get("sha256")
    if pin is not None and (type(pin) is not str or not re.fullmatch(r"[0-9a-f]{64}", pin)):
        sys.exit(f"{cid}: sha256 pin must be 64 lowercase hex characters")
    size_pin = spec.get("size")
    if size_pin is not None and (type(size_pin) is not int or size_pin <= 0):
        sys.exit(f"{cid}: size pin must be a positive integer")
    sha = hashlib.sha256()
    size = 0
    for path in paths or [os.path.join(payload_dir, spec["file"])]:
        with open(path, "rb") as f:
            while chunk := f.read(1 << 20):
                size += len(chunk)
                if size > PAYLOAD_MAX:
                    sys.exit(f"{cid}: payload exceeds 16 GiB")
                sha.update(chunk)
    if not size:
        sys.exit(f"{cid}: empty payload")
    digest = sha.hexdigest()
    if pin is not None and digest != pin:
        sys.exit(f"{cid}: payload sha256 {digest} does not match the spec pin {pin}")
    if size_pin is not None and size != size_pin:
        sys.exit(f"{cid}: payload size {size} does not match the spec pin {size_pin}")
    e = {"id": cid, "slot": spec["slot"], "version": spec["version"], "schema": 1,
         "abi": abi, "sha256": digest, "size": size,
         "file": spec["file"], "source": source, "gpuTiers": spec.get("gpuTiers", [])}
    if priority is not None:
        e["priority"] = priority
    if "entry" in spec:
        e["entry"] = spec["entry"]
    if unpacked is not None:
        e["unpackedSize"] = unpacked
    if "driverCompat" in spec:
        e["driverCompat"] = driver_compat(spec["driverCompat"], slot, abi)
    if "partSize" in spec:
        part = spec["partSize"]
        if type(part) is not int or not 0 < part < size or part > PART_MAX or size > part * PART_COUNT_MAX:
            sys.exit(f"{cid}: invalid partSize, expected 2..{PART_COUNT_MAX} parts below 2 GiB")
        e["partSize"] = part
    return e


def catalog_text(spec, payload_dir, staged=None):
    source = spec.get("source", "dev")
    comps = [entry(c, payload_dir, source, staged[c["file"]] if staged else None) for c in spec["components"]]
    if not comps or len({c["id"] for c in comps}) != len(comps):
        sys.exit("catalog requires nonempty components with unique IDs")
    device = sorted({c["abi"] for c in comps if c["abi"] in DEVICE_ABIS})
    if len(device) > 1:
        sys.exit(f"device ABIs {device} in one catalog: no device can parse it")
    return source, len(comps), json.dumps({"schema": 1, "components": comps}, indent=1)


def setup_text(catalog, sources, signature):
    # Keep the exact signed catalog text; the bundle never supplies its own trust keys.
    text = json.dumps({"schema": 1, "catalog": catalog, "sources": sources, "signature": signature}, indent=1)
    if len(text.encode("utf-8")) > SETUP_MAX_BYTES:
        sys.exit("setup.json exceeds the app's 1 MiB import limit")
    return text


def signing_key(path):
    """Accept a CLI seed file or an Ed25519 key already unlocked by the caller."""
    try:
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    except ImportError:
        sys.exit("needs the 'cryptography' package")
    if isinstance(path, Ed25519PrivateKey):
        return path
    with open(path, "rb") as f:
        seed = f.read(33)
    if len(seed) != 32:
        sys.exit("key must be a raw 32-byte seed")
    return Ed25519PrivateKey.from_private_bytes(seed)


def separate_payload(payload, key):
    # A protected in-memory signing key has no filesystem alias.
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    return isinstance(key, Ed25519PrivateKey) or not payload.samefile(key)


def signed_files(key, text, sources):
    signature = key.sign(DOMAIN + text.encode("utf-8")).hex()
    setup = setup_text(text, sources, signature)
    return {"catalog.json": text, "catalog.sig": signature, "sources.json": sources, "setup.json": setup}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--key", required=True, help="path to raw 32-byte Ed25519 dev seed (not in repo)")
    ap.add_argument("--spec", required=True)
    ap.add_argument("--payload-dir", required=True)
    ap.add_argument("--out", required=True, help="writes catalog.json, catalog.sig, sources.json and importable setup.json")
    a = ap.parse_args()
    with open(a.spec) as f:
        spec = json.load(f)
    if any("partSize" in item for item in spec["components"]):
        ap.error("use release_catalog.py build to stage split components")
    source, count, text = catalog_text(spec, a.payload_dir)
    key = signing_key(a.key)
    files = signed_files(key, text, json.dumps({"sources": {source: spec["base_url"]}}))
    os.makedirs(a.out, exist_ok=True)
    for name, value in files.items():
        with open(os.path.join(a.out, name), "w", encoding="utf-8", newline="\n") as f:
            f.write(value)
    pub = key.public_key().public_bytes_raw().hex()
    print(f"signed {count} components; public key {pub}")


if __name__ == "__main__":
    main()

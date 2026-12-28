#!/usr/bin/env python3
"""Stage and independently verify signed Lunet app and component updates."""
import argparse
import json
from pathlib import Path
import re
import shutil
import stat
import sys
import tempfile
from urllib.parse import urlsplit
import zipfile

import check_release as check
import release_catalog as release
from release_catalog import require


DOMAIN = b"lunet-update-v1\0"
DOCUMENT_MAX = 65536
HOST_ZIP_MAX = 512 << 20
HOST_FILES = {"lunet-host.exe", "lunet-hostw.exe", "lunet-host-ui.exe"}
TARGETS = {"windows-x64", "android-arm64-v8a", "android-x86_64"}
META = {"target", "channel", "revision", "notes"}
CONFIG = {"feeds", "trustedHosts"}
KINDS = ("app", "components")
# Match feed order to release order only after exact-domain checks. These
# aliases grant no trust to an otherwise unlisted host.
PROVIDERS = {"raw.githubusercontent.com": "github.com", "api.gitcode.com": "gitcode.com"}


def encode(value):
    text = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    require(len(text.encode()) <= DOCUMENT_MAX, "update document exceeds 64 KiB")
    return text


def positive(n, limit):
    return type(n) is int and 0 < n <= limit


def semver(version, channel):
    match = re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
                         r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
                         r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?", version)
    require(match and all(int(n) < 2**64 for n in match.groups()[:3]), "expected a SemVer version without v")
    pre = match[4]
    require(not pre or channel == "beta", "prerelease versions require the beta channel")
    identifiers = pre.split(".") if pre else []
    require(all(not p.isdigit() or str(int(p)) == p for p in identifiers), "invalid numeric prerelease")
    return (int(match[1]), int(match[2]), int(match[3]), not pre,
            [(0, int(p)) if p.isdigit() else (1, p) for p in identifiers])


def validate_urls(urls, hosts, name=None):
    require(isinstance(urls, list) and 2 <= len(urls) <= 8, "expected 2..8 update sources")
    origins = []
    for url in urls:
        host = release.https_host(url)
        parsed = urlsplit(url)
        require(host in hosts and len(url) <= 4096 and parsed.port in (None, 443), "untrusted update URL")
        require(name is None or parsed.path.endswith("/" + name), "URL must end with the release file name")
        origins.append(PROVIDERS.get(host, host))
    require(len(set(urls)) == len(urls) and len(set(origins)) >= 2, "expected two distinct HTTPS sources")
    return origins


def validate_artifact(kind, item, spec, hosts, origins):
    windows = spec["target"] == "windows-x64"
    mandatory = {"file", "urls"}
    if kind == "app":
        mandatory.add("version")
        if not windows:
            mandatory.add("versionCode")
    require(isinstance(item, dict) and mandatory <= item.keys() <= mandatory | {"size", "sha256"},
            f"invalid {kind} fields")
    name = item["file"]
    require(release.catalog.safe_name(name, 160), "invalid release file name")
    if kind == "components":
        require(name == "setup.json", "components must use setup.json")
    else:
        version = item["version"]
        require(isinstance(version, str) and version.strip() and len(version.encode()) <= 128
                and not re.search(r"[\x00-\x1f\x7f-\x9f]", version), "invalid app version")
        if windows:
            require(name.endswith(".zip"), "Windows app must be a ZIP")
            semver(version, spec["channel"])
        else:
            require(name.endswith(".apk") and positive(item["versionCode"], 2_100_000_000),
                    "expected an APK and versionCode in 1..2100000000")
    require(validate_urls(item["urls"], hosts, name) == origins, "use the same source order as feeds")


def load_spec(path, *, config_only=False):
    spec = release.read_spec(path)
    optional = {"feedFile", "app", "components", "componentPublicKey"}
    require(isinstance(spec, dict) and CONFIG <= spec.keys() <= CONFIG | META | optional,
            "invalid update spec fields")
    hosts = release.trusted_hosts(spec["trustedHosts"])
    feeds = spec["feeds"]
    require(isinstance(feeds, dict) and {"stable"} <= feeds.keys() <= {"stable", "beta"},
            "feeds must include stable and may include beta")
    sources = {key: validate_urls(urls, hosts) for key, urls in feeds.items()}
    for urls in feeds.values():
        names = {urlsplit(url).path.rsplit("/", 1)[-1] for url in urls}
        require(len(names) == 1 and all(release.catalog.safe_name(n, 160) and n.endswith(".json") for n in names),
                "all mirrors of a channel must serve the same JSON file name")
    require(len({url for urls in feeds.values() for url in urls}) == sum(map(len, feeds.values())),
            "stable and beta feeds must have distinct URLs")
    if config_only and spec.keys() == CONFIG:
        return spec
    require(META <= spec.keys() and isinstance(spec["target"], str) and spec["target"] in TARGETS
            and isinstance(spec["channel"], str) and spec["channel"] in feeds
            and positive(spec["revision"], 2**63 - 1) and isinstance(spec["notes"], str)
            and len(spec["notes"].encode()) <= 4096, "invalid target, channel, revision or notes")
    kinds = set(KINDS).intersection(spec)
    require(kinds and (spec["target"] != "windows-x64" or kinds == {"app"}), "invalid artifacts for target")
    if "componentPublicKey" in spec:
        key = spec["componentPublicKey"]
        require("components" in kinds and isinstance(key, str) and re.fullmatch("[0-9a-f]{64}", key),
                "componentPublicKey requires components and the reviewed lowercase Ed25519 public key")
    feed = spec.setdefault("feedFile", f"{spec['target']}-{spec['channel']}.json")
    require(release.catalog.safe_name(feed, 160) and feed.endswith(".json") and feed.lower() not in release.META,
            "invalid feedFile")
    validate_urls(feeds[spec["channel"]], hosts, feed)
    for kind in kinds:
        validate_artifact(kind, spec[kind], spec, hosts, sources[spec["channel"]])
    return spec


def config_files(spec, public):
    require(re.fullmatch(r"[a-f0-9]{64}", public), "expected the reviewed Ed25519 public key in lowercase hex")
    return {"config.json": encode({"schema": 1, "publicKey": public, "feeds": spec["feeds"],
                                   "trustedHosts": spec["trustedHosts"]})}


def host_archive(path):
    with zipfile.ZipFile(path) as archive:
        require(sorted(archive.namelist()) == sorted(HOST_FILES), "expected exactly the three Lunet Host executables")
        require(sum(f.file_size for f in archive.infolist()) <= HOST_ZIP_MAX * 2, "unpacked Host exceeds 1 GiB")
        for entry in archive.infolist():
            require(entry.orig_filename == entry.filename and 0 < entry.file_size <= HOST_ZIP_MAX
                    and not entry.flag_bits & 1 and entry.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                    and stat.S_IFMT(entry.external_attr >> 16) in (0, stat.S_IFREG), "invalid ZIP entry")
            with archive.open(entry) as stream:
                header = stream.read(64)
                offset = int.from_bytes(header[60:64], "little")
                require(header.startswith(b"MZ") and 64 <= offset <= entry.file_size - 26, "invalid DOS header")
                stream.seek(offset)
                pe = stream.read(26)
                require(pe[:6] == b"PE\0\0\x64\x86" and pe[24:] == b"\x0b\x02",
                        "expected an AMD64 Windows PE32+ file")
                while stream.read(1 << 20):
                    pass  # Check the ZIP CRC without extracting or running any binary.


def check_input_size(path, kind, spec):
    limit = release.catalog.SETUP_MAX_BYTES
    if kind == "app":
        limit = HOST_ZIP_MAX if spec["target"] == "windows-x64" else (1 << 31) - 1
    require(path.is_file() and not path.is_symlink() and positive(path.stat().st_size, limit),
            "missing, empty or oversized update artifact")


def check_setup(path, spec):
    setup = release.read_spec(path)
    require(isinstance(setup, dict) and set(setup) == {"schema", "sources", "catalog", "signature"}
            and type(setup["schema"]) is int and setup["schema"] == 1
            and all(isinstance(setup[k], str) for k in ("sources", "catalog", "signature"))
            and re.fullmatch(r"[a-f0-9]{128}", setup["signature"]), "expected a signed setup.json")
    keys = []
    if "app" in spec:
        # Both artifacts must work together. The APK certificate and the full
        # component inventory are independently checked by check_release.py.
        with zipfile.ZipFile(path.parent / spec["app"]["file"]) as apk:
            matches = [e for e in apk.infolist() if e.filename == "assets/lunet-setup/trusted_keys.json"]
            require(len(matches) == 1 and matches[0].file_size <= release.catalog.SETUP_MAX_BYTES
                    and not matches[0].flag_bits & 1
                    and matches[0].compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED),
                    "missing, duplicate or oversized APK component trust file")
            keys = json.loads(apk.read(matches[0]).decode("utf-8"))
            require(isinstance(keys, list) and keys and all(isinstance(k, str) and re.fullmatch("[0-9a-f]{64}", k)
                                                           for k in keys), "invalid APK component keys")
    if "componentPublicKey" in spec:
        require(not keys or spec["componentPublicKey"] in keys, "APK does not trust componentPublicKey")
        keys = [spec["componentPublicKey"]]
    if keys:
        require(any(release.authentic_catalog(k, setup["catalog"], setup["signature"]) for k in keys),
                "component catalog signature does not match the component key")


def artifact_info(path, kind, spec, config):
    check_input_size(path, kind, spec)
    if kind == "components":
        check_setup(path, spec)
    elif spec["target"] == "windows-x64":
        host_archive(path)
    else:
        check.check_apk(path, release.text_receipts(config), production=True, prefix="assets/lunet-update/")
    info = release.file_receipt(path)
    item = spec[kind]
    for field, observed in info.items():
        if field in item:
            require(type(item[field]) is type(observed) and item[field] == observed, f"{kind} {field} pin mismatch")
    return {**{k: v for k, v in item.items() if k != "file"}, **info}


def manifest(spec, site, config):
    doc = {"schema": 1, **{k: spec[k] for k in META}}
    for kind in KINDS:
        if kind in spec:
            doc[kind] = artifact_info(site / spec[kind]["file"], kind, spec, config)
    return doc


def authenticate(path, public):
    from cryptography.exceptions import InvalidSignature
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

    require(path.stat().st_size <= DOCUMENT_MAX, "update envelope exceeds 64 KiB")
    wire = release.read_spec(path)
    require(isinstance(wire, dict) and wire.keys() == {"manifest", "signature"}
            and isinstance(wire["manifest"], str) and isinstance(wire["signature"], str)
            and re.fullmatch("[0-9a-f]{128}", wire["signature"]), "invalid update envelope")
    try:
        Ed25519PublicKey.from_public_bytes(bytes.fromhex(public)).verify(
            bytes.fromhex(wire["signature"]), DOMAIN + wire["manifest"].encode())
    except InvalidSignature:
        raise ValueError("invalid update signature or public key") from None
    return wire


def check_previous(path, public, doc):
    old = json.loads(authenticate(path, public)["manifest"], object_pairs_hook=release.unique_keys)
    require(isinstance(old, dict) and old.get("schema") == 1 and old.get("target") == doc["target"]
            and old.get("channel") == doc["channel"] and positive(old.get("revision"), doc["revision"] - 1),
            "expected a previous signed revision on the same target and channel")
    if "app" in old and "app" in doc:
        before, after = old["app"], doc["app"]
        require(isinstance(before, dict) and isinstance(before.get("sha256"), str)
                and isinstance(before.get("version"), str), "invalid previous app")
        if doc["target"] == "windows-x64":
            last, current = (semver(app["version"], doc["channel"]) for app in (before, after))
        else:
            require(positive(before.get("versionCode"), 2_100_000_000), "invalid previous versionCode")
            last, current = before["versionCode"], after["versionCode"]
        require(current > last or (current == last and before["sha256"] == after["sha256"]),
                "app version decreased or an existing version was replaced")


def verify(root, spec, public, *, previous=None, cert=None, tools=None, expect_plan=None, online=False):
    config = config_files(spec, public)
    assets, site = root / "assets", root / "site"
    require(not assets.is_symlink() and list(assets.iterdir()) == [assets / "lunet-update"],
            "unexpected update asset root")
    release.file_set(assets / "lunet-update", config)
    release.check_text(assets / "lunet-update", config)
    feed = spec["feedFile"]
    release.file_set(site, {feed, *(spec[k]["file"] for k in KINDS if k in spec)})
    wire = authenticate(site / feed, public)
    doc = manifest(spec, site, config)
    require(wire["manifest"] == encode(doc), "signed update differs from the reviewed spec or payloads")
    release.check_text(site, {feed: encode(wire)})
    if previous:
        check_previous(previous, public, doc)
    info = release.file_receipt(site / feed)
    checks = [{"type": "metadata", "url": url, **info} for url in spec["feeds"][spec["channel"]]]
    for kind in KINDS:
        if kind in doc:
            item = doc[kind]
            checks.extend({"type": "payload" if kind == "app" else "metadata", "url": url,
                           "size": item["size"], "sha256": item["sha256"]} for url in item["urls"])
    plan = {"schema": 1, "target": doc["target"], "channel": doc["channel"], "revision": doc["revision"],
            "feedFile": feed, "checks": checks, "assets": release.text_receipts(config), "publicKey": public,
            "trustedHosts": spec["trustedHosts"]}
    if "componentPublicKey" in spec:
        plan["componentPublicKey"] = spec["componentPublicKey"]
    if cert is not None:
        require("app" in doc and doc["target"].startswith("android-") and re.fullmatch(r"[a-fA-F0-9]{64}", cert),
                "--apk-cert-sha256 requires an Android app and its certificate SHA-256")
        checked = check.production_apk(site / spec["app"]["file"], plan["assets"], cert, tools,
                                       update=doc["app"], abi=doc["target"].removeprefix("android-"))
        require(checked["sha256"] == doc["app"]["sha256"], "APK changed during verification")
        plan["productionApk"] = checked
    return check.verify_plan(plan, expect_plan, online)


def build(root, spec, key_file, payload_dir, previous=None):
    key = release.catalog.signing_key(key_file)
    public = key.public_key().public_bytes_raw().hex()
    config = config_files(spec, public)
    root.mkdir()
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        stage = Path(tmp)
        site = stage / "site"
        site.mkdir()
        release.write_files(stage / "assets" / "lunet-update", config)
        for kind in KINDS:
            if kind in spec:
                path = payload_dir / spec[kind]["file"]
                check_input_size(path, kind, spec)
                require(release.catalog.separate_payload(path, key_file), "payload must be separate from the signing key")
                shutil.copyfile(path, site / path.name)
        doc = manifest(spec, site, config)
        if previous:
            check_previous(previous, public, doc)
        text = encode(doc)
        signed = encode({"manifest": text, "signature": key.sign(DOMAIN + text.encode()).hex()})
        (site / spec["feedFile"]).write_bytes(signed.encode())
        result = verify(stage, spec, public)
        (stage / "assets").rename(root / "assets")
        site.rename(root / "site")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    commands = parser.add_subparsers(dest="command", required=True)
    config = commands.add_parser("config", allow_abbrev=False)
    create = commands.add_parser("build", allow_abbrev=False)
    review = commands.add_parser("verify", allow_abbrev=False)
    for command in (config, create, review):
        command.add_argument("--spec", type=Path, required=True)
        command.add_argument("--out", type=Path, required=True)
    for command in (config, review):
        command.add_argument("--public-key", required=True)
    for command in (create, review):
        command.add_argument("--previous", type=Path, help="previously published signed envelope")
    create.add_argument("--key", type=Path, required=True, help="raw 32-byte Ed25519 seed stored outside the repo")
    create.add_argument("--payload-dir", type=Path, required=True)
    review.add_argument("--apk-cert-sha256")
    review.add_argument("--sdk-build-tools", type=Path)
    review.add_argument("--online", action="store_true")
    review.add_argument("--expect-plan")
    args = parser.parse_args()
    spec = load_spec(args.spec, config_only=args.command == "config")
    if args.command == "config":
        files = config_files(spec, args.public_key)
        args.out.mkdir()
        release.write_files(args.out / "assets" / "lunet-update", files)
        result = {"assets": release.text_receipts(files)}
    elif args.command == "build":
        result = build(args.out, spec, args.key, args.payload_dir, args.previous)
    else:
        if args.online and not args.expect_plan:
            parser.error("--online requires --expect-plan from offline verification")
        if args.sdk_build_tools and not args.apk_cert_sha256:
            parser.error("--sdk-build-tools requires --apk-cert-sha256")
        result = verify(args.out, spec, args.public_key, previous=args.previous, cert=args.apk_cert_sha256,
                        tools=args.sdk_build_tools, expect_plan=args.expect_plan, online=args.online)
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except ImportError:
        sys.exit("requires cryptography with Ed25519 support")
    except (OSError, ValueError, EOFError, zipfile.BadZipFile) as exc:
        sys.exit(f"update release failed: {exc}")

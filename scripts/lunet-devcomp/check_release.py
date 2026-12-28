#!/usr/bin/env python3
"""Rehearse a reviewed Lunet release locally. Only --online makes HTTPS GET requests."""
import argparse
from contextlib import closing
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import ssl
import subprocess
import sys
import tarfile
import time
from urllib.parse import urljoin, urlsplit
import zipfile

import release_catalog as release
from release_catalog import require

COMMUNITY_LIMIT = 128 << 10
READ_SIZE = 256 << 10
PACKAGE_NAME = "com.langame.lunet"


def check_bytes(stream, expected, deadline=None):
    """Bound unknown-length bodies too, even if a server ignores the requested object."""
    digest = hashlib.sha256()
    remaining = expected["size"]
    while True:
        block = stream.read1(min(remaining + 1, READ_SIZE))
        require(deadline is None or time.monotonic() <= deadline, "document deadline exceeded")
        if not block:
            break
        remaining -= len(block)
        require(remaining >= 0, "content exceeds approved length")
        digest.update(block)
    require(remaining == 0, "truncated content")
    require(digest.hexdigest() == expected["sha256"], "SHA-256 mismatch")


def check_apk(path, assets, *, production=False, prefix="assets/lunet-setup/"):
    """Inspect APK asset bytes without extracting or installing anything."""
    with zipfile.ZipFile(path) as apk:
        if production:
            require(not any(e.filename.startswith("assets/lunet-offline/") for e in apk.infolist()),
                    "production APK contains test assets under assets/lunet-offline/")
        entries = [e for e in apk.infolist() if e.filename.startswith(prefix) and not e.is_dir()]
        require(sorted(e.filename for e in entries) == sorted(prefix + name for name in assets),
                "missing, unexpected or duplicate APK setup assets")
        for entry in entries:
            expected = assets[entry.filename[len(prefix):]]
            require(not entry.flag_bits & 1 and entry.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED),
                    "unsupported APK asset encoding")
            require(entry.file_size == expected["size"], "APK asset size mismatch")
            with apk.open(entry) as stream:
                check_bytes(stream, expected)


def sdk_output(directory, name, *args):
    executable = name
    if os.name == "nt":
        executable += ".bat" if name == "apksigner" else ".exe"
    if directory:
        executable = str(directory.absolute() / executable)
    try:
        result = subprocess.run([executable, *args], capture_output=True, timeout=120)
    except OSError as exc:
        raise ValueError(f"cannot run Android SDK {name} ({exc.strerror}), check --sdk-build-tools or PATH") from None
    except subprocess.TimeoutExpired:
        raise ValueError(f"Android SDK {name} timed out checking the APK") from None
    require(result.returncode == 0, f"Android SDK {name} {args[0]} failed (exit {result.returncode})")
    return result.stdout.decode("utf-8", errors="replace").splitlines()


def verified_signer(signing, cert_sha256):
    # Build Tools 37 names the scheme ("V3.0 Signer:" or "V2 Signer:").
    # Older releases number signers. Accept only one certificate in either format.
    require([line for line in signing if line.startswith("Number of signers:")] == ["Number of signers: 1"],
            "production APK must have exactly one verified signer")
    records = [line for line in signing if " certificate SHA-256 digest:" in line]
    pattern = r"(Signer #1|V[123](?:\.[01])? Signer:) certificate SHA-256 digest: ([0-9a-fA-F]{64})"
    match = re.fullmatch(pattern, records[0]) if len(records) == 1 else None
    require(match and match[2].lower() == cert_sha256.lower(), "APK signer does not match --apk-cert-sha256")
    names = [line for line in signing if line.startswith(match[1] + " certificate DN:")]
    require(len(names) == 1 and "CN=Android Debug" not in names[0],
            "production APK uses the Android debug certificate or has no unique signer DN")
    return match[2].lower()


def production_apk(path, assets, cert_sha256, tools, *, update=None, abi=None):
    """Verify the distributed binary. No signing key or keystore is needed."""
    before = path.stat()
    prefix = "assets/lunet-update/" if update else "assets/lunet-setup/"
    check_apk(path, assets, production=True, prefix=prefix)
    apk = str(path.absolute())
    signing = sdk_output(tools, "apksigner", "verify", "--verbose", "--print-certs", apk)
    fingerprint = verified_signer(signing, cert_sha256)
    badging = sdk_output(tools, "aapt", "dump", "badging", apk)
    packages = [line for line in badging if line.startswith("package:")]
    require(len(packages) == 1 and packages[0].startswith(f"package: name='{PACKAGE_NAME}'"),
            f"expected production APK package {PACKAGE_NAME}")
    require(any(line.startswith("application:") for line in badging), "aapt reported no APK application")
    require(not any(line.strip().startswith("application-debuggable") for line in badging),
            "production APK is debuggable")
    if update:
        attrs = dict(re.findall(r"(versionName|versionCode)='([^']+)'", packages[0]))
        require(attrs == {"versionName": update["version"], "versionCode": str(update["versionCode"])},
                "APK versionName/versionCode differ from the update manifest")
        require(any(line.startswith("native-code:") and f"'{abi}'" in line for line in badging),
                "APK does not contain native code for the target ABI")
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        while block := stream.read(READ_SIZE):
            digest.update(block)
    after = path.stat()
    require(os.path.samestat(before, after) and before.st_size == after.st_size
            and before.st_mtime_ns == after.st_mtime_ns, "APK changed during production checks")
    return {"package": PACKAGE_NAME, "debuggable": False, "certSha256": fingerprint,
            "sha256": digest.hexdigest(), "size": after.st_size}


def component_plan(root, spec, public_key, bundled, *, production=False):
    # verify reconstructs and authenticates the exact signed catalog and the
    # independently reviewed source URLs. Never use a fetched URL to choose a new origin.
    receipt = release.verify(root, spec, public_key, bundled)
    primary = spec["base_url"].rstrip("/")
    checks = []
    # A catalog can share a payload between multiple component IDs.
    seen = set()
    for base in [primary, *spec.get("mirrors", [])]:
        if base == primary or production or "trustedHosts" in spec:
            checks.extend({"type": "metadata", "url": base.rstrip("/") + "/" + name, **expected}
                          for name, expected in receipt["siteMetadata"].items())
        for item in receipt["files"]:
            url = base.rstrip("/") + "/" + item["url"].rsplit("/", 1)[1]
            if url not in seen:
                checks.append({"type": "payload", "url": url, "size": item["size"], "sha256": item["sha256"]})
                seen.add(url)
    return checks, receipt["apkAssets"]


def folders(root):
    require(root.is_dir() and not root.is_symlink(), "expected a regular compatibility directory")
    entries = sorted(root.iterdir())
    require(entries, "empty compatibility directory")
    return entries


def load_compat_db():
    # The game compatibility library applies to Android releases.
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lunet-perf"))
    try:
        import compat_db
        return compat_db
    finally:
        sys.path.pop(0)


def community_plan(root, base):
    """Validate each reviewed collection using the same title/setting rules as the site builder."""
    compat_db = load_compat_db()
    release.https_host(base)
    require(len(base) <= 1024 and "//" not in urlsplit(base).path, "invalid Android community base")
    version = root / "v1"
    require(folders(root) == [version], "community root must contain only v1")
    checks = []
    for platform in folders(version):
        for path in folders(platform):
            require(path.is_file() and not path.is_symlink() and path.suffix == ".json",
                    "expected only regular compatibility JSON files")
            with path.open("rb") as stream:
                raw = stream.read(COMMUNITY_LIMIT + 1)
            require(0 < len(raw) <= COMMUNITY_LIMIT, "empty or oversized compatibility file")
            doc = json.loads(raw.decode("utf-8"), object_pairs_hook=release.unique_keys)
            require(isinstance(doc, dict) and set(doc) == {"format", "records"}
                    and doc["format"] == "lunet-compat-library-1" and isinstance(doc["records"], list)
                    and 1 <= len(doc["records"]) <= 32, "invalid compatibility collection")
            for record in doc["records"]:
                compat_db.validate(record)
                require(record["source"] == platform.name and record["game"] + ".json" == path.name,
                        "collection contains a report for another title")
            checks.append({"type": "community", "url": base.rstrip("/") + "/" + path.relative_to(root).as_posix(),
                           "size": len(raw), "sha256": hashlib.sha256(raw).hexdigest()})
    return checks


def check_response(response, item, deadline):
    require(response.status == 200, f"expected HTTP 200, received {response.status}")
    require(response.getheader("Content-Encoding", "identity").strip().lower() == "identity",
            "unexpected content encoding")
    if item["type"] == "community":
        mime = response.getheader("Content-Type", "").split(";")[0].strip().lower()
        require(mime == "application/json", "community response must be application/json")
    length = response.getheader("Content-Length")
    transfer = response.getheader("Transfer-Encoding")
    if transfer is not None:
        require(length is None and transfer.strip().lower() == "chunked", "ambiguous HTTP framing")
    if length is not None:
        require(re.fullmatch(r"[0-9]{1,20}", length) and int(length) == item["size"],
                "Content-Length differs from reviewed bytes")
    check_bytes(response, item, deadline)


def redirect_target(previous, location, hosts):
    # CDN links can have a transient signature in the query. Never persist or
    # echo the redirected URL and never let a remote add a trusted host.
    require(isinstance(location, str) and 0 < len(location) <= 16384 and location.isascii()
            and not any(c.isspace() or c in "#\\" or ord(c) < 32 or ord(c) == 127 for c in location),
            "invalid redirect location")
    try:
        url = urljoin(previous, location)
        dest = urlsplit(url)
        valid = (dest.scheme == "https" and dest.hostname in hosts and dest.port in (None, 443)
                 and dest.username is None and not dest.netloc.endswith(":") and not dest.path.startswith("//"))
    except ValueError:
        raise ValueError("invalid redirect location") from None
    require(valid, "redirect must use an explicitly trusted HTTPS host")
    return url


def get_and_check(item, context, hosts=()):
    url = item["url"]
    release.https_host(url)
    kind = item["type"]
    start = time.monotonic()
    deadline = None if kind == "payload" else start + (20 if kind == "community" else 25)
    headers = {"Accept-Encoding": "identity", "Cache-Control": "no-cache",
               "User-Agent": "Lunet-Compatibility/1" if kind == "community" else "Lunet-Release-Check/1"}
    if url.endswith(".json"):
        headers["Accept"] = "application/json"
    for hops in range(6):
        parsed = urlsplit(url)
        path = (parsed.path or "/") + ("?" + parsed.query if parsed.query else "")
        with closing(http.client.HTTPSConnection(parsed.hostname, parsed.port, timeout=8, context=context)) as conn:
            conn.request("GET", path, headers=headers)
            with conn.getresponse() as response:
                if kind != "community" and hosts and response.status in (301, 302, 303, 307, 308):
                    require(hops < 5, "too many redirects")
                    locations = response.headers.get_all("Location", [])
                    require(len(locations) == 1, "invalid redirect count")
                    url = redirect_target(url, locations[0], hosts)
                    continue
                check_response(response, item, deadline)
                return


def run(args):
    checks, assets = [], {}
    production = getattr(args, "production", False)
    if production:
        require(args.release and args.spec and args.public_key and args.apk,
                "--production requires --release, --spec, --public-key and --apk")
        require(re.fullmatch(r"[0-9a-fA-F]{64}", args.apk_cert_sha256 or ""),
                "--production requires an independently trusted 64-digit hex --apk-cert-sha256")
        require(args.apk.is_file() and not args.apk.is_symlink(), "--production requires a regular APK file")
    if args.release:
        spec = release.load_spec(args.spec)
        if production:
            hosts = {release.https_host(base) for base in [spec["base_url"], *spec.get("mirrors", [])]}
            require(len(hosts) >= 2, "--production requires at least two distinct HTTPS source hosts")
        checks, assets = component_plan(args.release, spec, args.public_key, args.bundled, production=production)
        if args.apk and not production:
            check_apk(args.apk, assets)
    if args.compat_site:
        checks.extend(community_plan(args.compat_site, args.compat_base))
    manifest = {"schema": 1, "checks": checks, "assets": assets, "apkAssetsChecked": bool(args.apk)}
    if args.release and "trustedHosts" in spec:
        manifest["trustedHosts"] = sorted(spec["trustedHosts"])
    if production:
        manifest["productionApk"] = production_apk(args.apk, assets, args.apk_cert_sha256, args.sdk_build_tools)
    return verify_plan(manifest, args.expect_plan, args.online)


def verify_plan(manifest, expect_plan=None, online=False):
    checks = manifest["checks"]
    require(checks and len({i["url"] for i in checks}) == len(checks), "empty or conflicting release targets")
    digest = hashlib.sha256(json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    if expect_plan is not None:
        require(expect_plan == digest, "release differs from the reviewed plan")
    if online:
        context = ssl.create_default_context()
        for item in checks:
            try:
                get_and_check(item, context, manifest.get("trustedHosts", ()))
            except (OSError, http.client.HTTPException) as exc:
                # Never include remote response content in diagnostics.
                raise ValueError(f"{item['url']}: {type(exc).__name__}") from None
            except ValueError as exc:
                raise ValueError(f"{item['url']}: {exc}") from None
    return {**manifest, "mode": "https-verified" if online else "offline",
            "planSha256": digest,
            "plannedBytes": sum(c["size"] for c in checks), "verifiedGets": len(checks) if online else 0}


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--release", type=Path, help="directory created by release_catalog.py build")
    parser.add_argument("--spec", type=Path)
    parser.add_argument("--public-key", help="independently trusted lowercase Ed25519 public key")
    parser.add_argument("--bundled", action="store_true")
    parser.add_argument("--apk", type=Path, help="also verify the setup assets packaged in this APK")
    parser.add_argument("--production", action="store_true",
                        help="require two HTTPS hosts and a signed, non-debuggable Lunet APK. "
                             "Licensing, live availability and device acceptance require separate checks.")
    parser.add_argument("--apk-cert-sha256", help="independently pinned distribution certificate SHA-256 in hex")
    parser.add_argument("--sdk-build-tools", type=Path, help="Android SDK build-tools directory with apksigner and aapt (default PATH)")
    parser.add_argument("--compat-site", type=Path, help="reviewed local site generated by compat_db.py")
    parser.add_argument("--compat-base", help="HTTPS root entered in Android, without v1")
    parser.add_argument("--expect-plan", help="reject a changed plan before sending any requests")
    parser.add_argument("--online", action="store_true", help="download and verify every planned URL, including mirrors")
    args = parser.parse_args()
    if not args.production and (args.apk_cert_sha256 is not None or args.sdk_build_tools is not None):
        parser.error("--apk-cert-sha256 and --sdk-build-tools apply only with --production")
    if args.production and not args.release:
        parser.error("--production requires --release, --spec, --public-key and --apk")
    if not args.release and not args.compat_site:
        parser.error("select a component release, a community site, or both")
    if args.release or args.spec or args.public_key or args.bundled or args.apk:
        if not (args.release and args.spec and args.public_key):
            parser.error("component checks require --release, --spec and --public-key")
    if bool(args.compat_site) != bool(args.compat_base):
        parser.error("supply --compat-site and --compat-base together")
    print(json.dumps(run(args), sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except ImportError:
        sys.exit("requires cryptography with Ed25519 support for component verification")
    except (OSError, ValueError, EOFError, tarfile.TarError, zipfile.BadZipFile) as exc:
        sys.exit(f"release check failed: {exc}")

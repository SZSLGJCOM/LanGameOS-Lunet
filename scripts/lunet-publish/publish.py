#!/usr/bin/env python3
"""Prepare a reproducible two-platform plan. Network and writes require explicit --execute and a pinned plan."""
import argparse
import hashlib
import http.client
import json
from pathlib import Path
import ssl
import sys
import tempfile

from platforms import Platform, asset_name, plain, repo_name, require

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lunet-devcomp"))
import check_release
import release_catalog
import update_release


def release_bases(args, tag):
    require(plain(tag), "invalid release tag")
    return [f"https://github.com/{repo_name(args.github)}/releases/download/{tag}",
            f"https://gitcode.com/{repo_name(args.gitcode)}/releases/download/{tag}"]


def feed_urls(args, feed):
    gh = repo_name(args.github)
    gc = repo_name(args.gitcode)
    require(plain(args.branch) and asset_name(feed), "invalid default branch or feed name")
    return [f"https://raw.githubusercontent.com/{gh}/{args.branch}/updates/{feed}",
            f"https://api.gitcode.com/api/v5/repos/{gc}/raw/updates/{feed}"]


def prepare(args):
    groups = [(args.spec, args.release), *getattr(args, "include", [])]
    specs = [(update_release.load_spec(path), root) for path, root in groups]
    primary = specs[0][0]
    channel = primary["channel"]
    hosts = primary["trustedHosts"]
    bases = release_bases(args, args.tag)
    component_tag = getattr(args, "component_tag", None)
    component_bases = bases if component_tag is None else release_bases(args, component_tag)
    if component_tag:
        require(component_tag != args.tag and not args.bundled, "expected a separate hosted component release")
    files, assets, names, updates = {}, {}, {}, {}
    roots = []
    for spec, root in specs:
        target = spec["target"]
        require(target not in updates and spec["channel"] == channel and spec["trustedHosts"] == hosts,
                "each target needs one feed on the same channel with the same trusted hosts")
        feed = spec["feedFile"]
        require(all(feed != item["feed"] for item in updates.values()), "duplicate update file")
        pointers = feed_urls(args, feed)
        require(spec["feeds"][channel] == pointers, "feed URLs must identify both repositories and updates/ path")
        cert = None
        if "app" in spec and target.startswith("android-"):
            cert = args.apk_cert_sha256
            require(cert, "Android release requires --apk-cert-sha256")
        update_release.verify(root, spec, args.public_key, cert=cert, tools=args.sdk_build_tools)
        for kind in update_release.KINDS:
            if kind in spec:
                name = spec[kind]["file"]
                origins = component_bases if kind == "components" else bases
                require(spec[kind]["urls"] == [base + "/" + name for base in origins],
                        "signed asset URLs differ from release")
        roots.append(root / "site")
        updates[target] = {"revision": spec["revision"], "feed": feed, "pointers": pointers}

    runtime = (args.components, args.component_spec, args.component_key)
    if any("components" in spec for spec, _ in specs):
        require(all(runtime), "need component site, reviewed specification and public key")
        catalog = release_catalog.load_spec(args.component_spec)
        require([catalog["base_url"], *catalog.get("mirrors", [])] == component_bases,
                "component origins differ from target")
        require(set(catalog.get("trustedHosts", [])) <= set(hosts), "unreviewed component hosts")
        release_catalog.verify(args.components, catalog, args.component_key, args.bundled)
        roots.append(args.components / "site")
    else:
        require(not any(runtime) and not args.bundled and not component_tag, "unexpected component input")

    def add_file(path):
        name = path.name
        require(asset_name(name) and path.is_file() and not path.is_symlink(), "unsafe release file")
        require(names.setdefault(name.lower(), name) == name, "case conflict in release")
        receipt = release_catalog.file_receipt(path)
        require(0 < receipt["size"] < 2**31, "empty or oversized file, split large components first")
        require(assets.setdefault(name, receipt) == receipt, "conflicting site files")
        files[name] = path

    pinned = {}
    for root in roots:
        require(not root.is_symlink(), "linked site root")
        for path in sorted(root.iterdir()):
            add_file(path)
            # Compare both copies of setup.json before excluding the pinned site from uploads.
            if component_tag and root == args.components / "site":
                pinned[path.name] = assets[path.name]
    for path in getattr(args, "attachment", []):
        # Attachments go to both sites. Corresponding source belongs on GitHub only.
        require(path.name.endswith(("-Notices.zip", ".txt", ".sig")) and path.name not in files,
                "expected a notice or checksum attachment; link to source on GitHub")
        add_file(path)
    require(len(files) <= 1000, "too many release assets")
    for name in pinned:
        del assets[name], files[name]
    notes = getattr(args, "notes", None)
    if notes is not None:
        require(notes.strip() and len(notes.encode()) <= 4096, "invalid release notes")
    plan = {"github": args.github, "gitcode": args.gitcode, "branch": args.branch, "tag": args.tag,
            "channel": channel, "updates": updates, "notes": notes,
            "publicKey": args.public_key, "componentKey": args.component_key,
            "certificate": args.apk_cert_sha256, "trustedHosts": hosts, "bases": bases, "assets": assets}
    if component_tag:
        plan["componentRelease"] = {"tag": component_tag, "bases": component_bases, "assets": pinned}
    encoded = json.dumps(plan, sort_keys=True, separators=(",", ":")).encode()
    return {**plan, "planSha256": hashlib.sha256(encoded).hexdigest()}, files


def check_previous(plan, previous, payload):
    if previous is None or previous == payload:
        return
    with tempfile.TemporaryDirectory() as directory:
        old = Path(directory) / "previous.json"
        old.write_bytes(previous)
        update_release.check_previous(old, plan["publicKey"], json.loads(json.loads(payload)["manifest"]))


def public_check(url, item, hosts):
    # Anonymous verification exercises the same URLs and explicit CDN list as the clients.
    check_release.get_and_check({"type": "payload", "url": url, **item}, ssl.create_default_context(), hosts)


def execute(plan, files, platforms, verify=public_check):
    require(len(platforms) == 2, "two publishing destinations are required")
    require(files.keys() == plan["assets"].keys(), "release files changed")
    for name, file in files.items():
        require(file.is_file() and not file.is_symlink() and file.name == name
                and release_catalog.file_receipt(file) == plan["assets"][name], "asset changed before publication")
    feeds = {item["feed"]: item["pointers"] for item in plan["updates"].values()}
    payloads = {feed: files[feed].read_bytes() for feed in feeds}
    tag = plan["tag"]
    marker = plan["notes"] or f"Lunet {plan['channel']}\n\nSHA-256 {plan['planSha256']}"
    before = []
    for api in platforms:
        api.check_target()
        current = {feed: api.read_feed(feed) for feed in feeds}
        for feed, (_, previous) in current.items():
            check_previous(plan, previous, payloads[feed])
        before.append(current)

    releases = [api.release(tag, marker) for api in platforms]
    for i, api in enumerate(platforms):
        for name, file in files.items():
            require(release_catalog.file_receipt(file) == plan["assets"][name], "asset changed before upload")
            api.upload(releases[i], file)

    # Never publish a pointer until both copies, including each split volume, read back in full.
    releases_to_check = [plan]
    if "componentRelease" in plan:
        releases_to_check.append(plan["componentRelease"])
    for site in releases_to_check:
        for base in site["bases"]:
            for name, expected in site["assets"].items():
                verify(base + "/" + name, expected, plan["trustedHosts"])
    for api, initial in zip(platforms, before):
        for feed in feeds:
            require(api.read_feed(feed) == initial[feed],
                    "another publisher changed the channel while assets were uploading")
    if plan["channel"] == "stable":
        for api, release in zip(platforms, releases):
            api.promote(release, marker)
    for api, initial in zip(platforms, before):
        for feed, (sha, previous) in initial.items():
            if previous != payloads[feed]:
                api.set_feed(feed, payloads[feed], sha)
    for feed, urls in feeds.items():
        for url in urls:
            verify(url, plan["assets"][feed], plan["trustedHosts"])


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("github", "gitcode", "branch", "tag", "public-key"):
        parser.add_argument("--" + name, required=True)
    for name in ("spec", "release", "component-spec", "components", "sdk-build-tools"):
        parser.add_argument("--" + name, type=Path, required=name in {"spec", "release"})
    parser.add_argument("--include", nargs=2, type=Path, metavar=("SPEC", "RELEASE"), action="append", default=[],
                        help="add another signed target to the same release")
    parser.add_argument("--attachment", type=Path, action="append", default=[],
                        help="notice bundle (*-Notices.zip), text notice or signed checksum file")
    parser.add_argument("--notes", help="release description as shown on both platforms")
    parser.add_argument("--component-key")
    parser.add_argument("--component-tag", help="verify and reuse an existing component release on both sites")
    parser.add_argument("--apk-cert-sha256")
    parser.add_argument("--bundled", action="store_true")
    parser.add_argument("--expect-plan")
    parser.add_argument("--execute", action="store_true")
    args = parser.parse_args()
    plan, files = prepare(args)
    if args.execute or args.expect_plan:
        require(args.expect_plan == plan["planSha256"], "recheck the offline plan before publishing")
    if args.execute:
        apis = [Platform(True, args.github, args.branch), Platform(False, args.gitcode, args.branch)]
        try:
            execute(plan, files, apis)
        except (OSError, http.client.HTTPException, json.JSONDecodeError, KeyError, TypeError) as error:
            # Never include a signed ticket, server body or API headers in diagnostics.
            raise ValueError(f"remote operation incomplete ({type(error).__name__}), check both releases before retry") from None
    print(json.dumps({"mode": "published-and-verified" if args.execute else "offline", **plan}, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError) as failure:
        sys.exit(str(failure))

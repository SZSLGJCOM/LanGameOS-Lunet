"""Local publisher integration tests. Only synthetic assets and in-memory API responses."""
import argparse
import base64
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock
import zipfile

import platforms
import publish


REPOS = ["global-demo/lunet", "cn-demo/lunet"]
HOSTS = ["raw.githubusercontent.com", "api.gitcode.com", "github.com", "gitcode.com"]
BASES = [f"https://{host}/{repo}/releases/download/v1.2.0" for host, repo in zip(HOSTS[2:], REPOS)]
BUCKET = "objects.myhuaweicloud.com"


class InMemorySites:
    """Keep the real clients, replacing the HTTP transport and anonymous reads only."""
    def __init__(self, test, plan):
        self.test = test
        self.plan = plan
        self.assets = [{}, {}]
        self.releases = [None, None]
        self.feeds = {item["feed"]: [None, None] for item in plan["updates"].values()}
        self.pointers = {url: (item["feed"], i) for item in plan["updates"].values()
                         for i, url in enumerate(item["pointers"])}
        self.events = []
        self.fail_write = None
        self.targets = [{"default_branch": "main", "private": False, "full_name": name} for name in REPOS]
        fake_env = {"LUNET_GITHUB_TOKEN": "fixture-gh", "LUNET_GITCODE_TOKEN": "fixture-gc"}
        with mock.patch.object(platforms.os, "getenv", side_effect=fake_env.get):
            self.apis = [platforms.Platform(i == 0, repo, "main") for i, repo in enumerate(REPOS)]

    def request(self, host, method, path, headers, body=None, *, missing=False, upload=False):
        assert_eq = self.test.assertEqual
        if upload:
            index = ["uploads.github.com", BUCKET].index(host)
            if index == 0:
                assert_eq(method, "POST")
                assert_eq(headers["Authorization"], "Bearer fixture-gh")
                prefix = f"/repos/{REPOS[0]}/releases/7/assets?name="
                self.test.assertTrue(path.startswith(prefix))
                name = path[len(prefix):]
            else:
                assert_eq(method, "PUT")
                assert_eq(set(headers), {"Content-Type", "Content-Length"})
                self.test.assertNotIn("fixture-gc", json.dumps(headers) + path)
                self.test.assertTrue(path.endswith("?part=1"))
                name = path.split("?")[0].removeprefix("/files/")
            self.test.assertNotIn(name, self.assets[index])
            data = body.read()
            assert_eq(int(headers["Content-Length"]), len(data))
            self.assets[index][name] = data
            self.events.append(("upload", index, name))
            return

        i = ["api.github.com", "api.gitcode.com"].index(host)
        assert_eq(headers["Authorization"], ["Bearer fixture-gh", "Bearer fixture-gc"][i])
        root = ["/repos/", "/api/v5/repos/"][i] + REPOS[i]
        self.test.assertTrue(path.startswith(root))
        route = path[len(root):]
        data = json.loads(body) if body else None
        tag = self.plan["tag"]
        if method == "GET" and not route:
            return self.targets[i]
        if method == "GET" and route == "/releases/tags/" + tag:
            self.test.assertTrue(missing)
            if self.releases[i] is None:
                return None
            return {**self.releases[i], "assets": [{"name": name} for name in self.assets[i]]}
        if method == "POST" and route == "/releases":
            self.test.assertIsNone(self.releases[i])
            assert_eq(data["target_commitish"], "main")
            assert_eq(data["tag_name"], tag)
            assert_eq(data["release_status"] if i else data["prerelease"], "pre" if i else True)
            self.events.append(("create", i))
            self.releases[i] = {**data, "id": 7, "draft": False, "assets": []}
            return self.releases[i]
        ticket = f"/releases/{tag}/upload_url?file_name="
        if i == 1 and method == "GET" and route.startswith(ticket):
            return {"url": f"https://{BUCKET}/files/{route[len(ticket):]}?part=1",
                    "headers": {"Content-Type": "application/octet-stream"}}
        if method == "PATCH" and route == "/releases/" + (tag if i else "7"):
            assert_eq(data["release_status"] if i else data["prerelease"], "latest" if i else False)
            self.events.append(("promote", i))
            self.releases[i].update(data)
            return self.releases[i]
        feed = route.split("?")[0].rsplit("/", 1)[-1]
        pointer = "/contents/updates/" + feed
        current = self.feeds[feed][i]
        sha = hashlib.sha256(current).hexdigest() if current is not None else None
        if method == "GET" and route == pointer + "?ref=main":
            self.test.assertTrue(missing)
            if current is None:
                return None
            return {"sha": sha, "path": "updates/" + feed, "type": "file", "encoding": "base64",
                    "content": base64.b64encode(current).decode()}
        if route == pointer:
            assert_eq(method, "POST" if i == 1 and sha is None else "PUT")
            assert_eq(data["branch"], "main")
            assert_eq(data.get("sha"), sha)
            if self.fail_write == i:
                raise OSError("interrupted before second pointer")
            self.feeds[feed][i] = base64.b64decode(data["content"], validate=True)
            self.events.append(("point", i))
            return {}
        self.test.fail(f"unexpected route: {host} {method} {route}")

    def read(self, url, expected, hosts):
        self.test.assertEqual(set(hosts), set(HOSTS))
        if url in self.pointers:
            feed, i = self.pointers[url]
            data = self.feeds[feed][i]
            self.events.append(("pointer-read", i))
        else:
            base, name = url.rsplit("/", 1)
            i = self.plan["bases"].index(base)
            data = self.assets[i][name]
            self.events.append(("asset-read", i, name))
        if expected != {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}:
            raise ValueError("different bytes on mirror")

    def run(self, files, verify=None):
        with mock.patch.object(platforms, "request", side_effect=self.request):
            publish.execute(self.plan, files, self.apis, verify=verify or self.read)


class Offline(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        network = mock.patch("http.client.HTTPSConnection", side_effect=AssertionError("network disabled"))
        network.start()
        self.addCleanup(network.stop)


@unittest.skipUnless(importlib.util.find_spec("cryptography"), "requires cryptography")
class Publisher(Offline):
    def setUp(self):
        super().setUp()
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
        key = Ed25519PrivateKey.generate()
        self.key = self.root / "test.raw"
        self.key.write_bytes(key.private_bytes_raw())
        self.public = key.public_key().public_bytes_raw().hex()
        self.payload = self.root / "payload"
        self.payload.mkdir()
        exe = (b"MZ" + bytes(58) + (64).to_bytes(4, "little") + b"PE\0\0\x64\x86" + bytes(18) + b"\x0b\x02")
        with zipfile.ZipFile(self.payload / "host.zip", "x", zipfile.ZIP_DEFLATED) as archive:
            for name in ("lunet-host.exe", "lunet-hostw.exe", "lunet-host-ui.exe"):
                archive.writestr(name, exe)

    def build(self, label="current", *, channel="stable", revision=5, version="1.2.0", components=None):
        target = "android-arm64-v8a" if components else "windows-x64"
        feeds = {}
        for key in {"stable", channel}:
            feed = f"{target}-{key}.json"
            feeds[key] = [f"https://raw.githubusercontent.com/{REPOS[0]}/main/updates/{feed}",
                          f"https://api.gitcode.com/api/v5/repos/{REPOS[1]}/raw/updates/{feed}"]
        spec = {"trustedHosts": HOSTS, "target": target, "channel": channel, "revision": revision,
                "notes": label, "feeds": feeds}
        if components:
            spec["components"] = {"file": "setup.json", "urls": [base + "/setup.json" for base in BASES]}
            spec["componentPublicKey"] = self.public
            payload = components / "site"
        else:
            spec["app"] = {"version": version, "file": "host.zip", "urls": [base + "/host.zip" for base in BASES]}
            payload = self.payload
        path = self.root / (label + ".json")
        path.write_text(json.dumps(spec))
        release = self.root / label
        publish.update_release.build(release, publish.update_release.load_spec(path), self.key, payload)
        return argparse.Namespace(github=REPOS[0], gitcode=REPOS[1], tag="v1.2.0", branch="main",
                                  spec=path, release=release, public_key=self.public, apk_cert_sha256=None,
                                  sdk_build_tools=None, bundled=False, components=components,
                                  component_key=self.public if components else None,
                                  component_spec=self.root / "component.json" if components else None)

    def test_offline_command_pins_plan_before_loading_clients(self):
        args = self.build()
        cli = ["publish.py", "--spec", str(args.spec), "--release", str(args.release), "--public-key", self.public,
               "--github", args.github, "--gitcode", args.gitcode, "--branch", "main", "--tag", args.tag]
        with mock.patch.object(publish, "Platform") as client, mock.patch.object(sys, "argv", cli), \
                mock.patch.object(sys, "stdout", io.StringIO()) as output:
            publish.main()
            report = json.loads(output.getvalue())
            self.assertEqual(report, {"mode": "offline", **publish.prepare(args)[0]})
            self.assertNotIn(str(self.root), output.getvalue())
            self.assertNotIn(self.key.read_bytes().hex(), output.getvalue())
            for flags in (["--execute"], ["--execute", "--expect-plan", "0" * 64]):
                with mock.patch.object(sys, "argv", cli + flags), self.assertRaises(ValueError):
                    publish.main()
            client.assert_not_called()

    def test_same_target_twice_and_private_attachment_fail_before_publishing(self):
        args = self.build()
        args.include = [(args.spec, args.release)]
        with self.assertRaisesRegex(ValueError, "each target"):
            publish.prepare(args)
        args.include = []
        for path in (self.key, self.root / "Sources.zip", self.root / "runtime-source.tar.zst"):
            with self.subTest(name=path.name):
                if path != self.key:
                    path.write_bytes(b"source archive")
                args.attachment = [path]
                with self.assertRaisesRegex(ValueError, "attachment"):
                    publish.prepare(args)

    def test_stable_reads_both_releases_before_promoting_and_committing_pointers(self):
        plan, files = publish.prepare(self.build())
        feed = plan["updates"]["windows-x64"]["feed"]
        remote = InMemorySites(self, plan)
        remote.run(files)
        reads = [("asset-read", i, name) for i in range(2) for name in (feed, "host.zip")]
        self.assertCountEqual([event for event in remote.events if event[0] == "asset-read"], reads)
        self.assertLess(max(remote.events.index(e) for e in reads), remote.events.index(("promote", 0)))
        self.assertEqual(remote.events[-6:], [("promote", 0), ("promote", 1), ("point", 0), ("point", 1),
                                              ("pointer-read", 0), ("pointer-read", 1)])
        self.assertEqual(remote.feeds[feed], [files[feed].read_bytes()] * 2)

    def test_beta_can_advance_existing_signed_feeds_without_promotion(self):
        plan, files = publish.prepare(self.build(channel="beta", version="1.2.0-beta.3"))
        feed = plan["updates"]["windows-x64"]["feed"]
        old = self.build("older", channel="beta", revision=4, version="1.2.0-beta.2")
        remote = InMemorySites(self, plan)
        remote.feeds[feed] = [(old.release / "site" / feed).read_bytes()] * 2
        remote.run(files)
        self.assertNotIn("promote", [e[0] for e in remote.events])
        self.assertEqual(remote.feeds[feed], [files[feed].read_bytes()] * 2)

    def test_interrupted_second_site_recovers_once_without_replacing_files(self):
        plan, files = publish.prepare(self.build())
        feed = plan["updates"]["windows-x64"]["feed"]
        remote = InMemorySites(self, plan)
        remote.fail_write = 1
        with self.assertRaises(OSError):
            remote.run(files)
        self.assertEqual(remote.feeds[feed], [files[feed].read_bytes(), None])
        remote.fail_write = None
        for expected in ([("point", 1)], []):
            remote.events.clear()
            remote.run(files)
            self.assertEqual([e for e in remote.events if e[0] not in ("asset-read", "pointer-read")], expected)
            self.assertEqual(sum(e[0] == "asset-read" for e in remote.events), 2 * len(files))

    def test_wrong_repositories_branch_tag_and_changed_local_payload_are_rejected(self):
        args = self.build()
        for change in ({"github": "other/repo"}, {"gitcode": "other/repo"}, {"github": "../name"},
                       {"branch": "dev"}, {"branch": "../master"}, {"tag": "v1.9.0"}, {"tag": "invalid?name"}):
            with self.subTest(change=change), mock.patch.multiple(args, **change), self.assertRaises(ValueError):
                publish.prepare(args)
        (args.release / "site/host.zip").write_bytes(b"not an archive")
        with self.assertRaises((ValueError, zipfile.BadZipFile)):
            publish.prepare(args)

    def test_changed_or_missing_asset_after_planning_stops_before_any_request(self):
        plan, files = publish.prepare(self.build())
        feed = plan["updates"]["windows-x64"]["feed"]
        remote = InMemorySites(self, plan)
        with mock.patch.object(platforms, "request") as send:
            with self.assertRaises(ValueError):
                publish.execute(plan, {feed: files[feed]}, remote.apis, verify=remote.read)
            package = files["host.zip"]
            package.write_bytes(b"x" * package.stat().st_size)
            with self.assertRaises(ValueError):
                publish.execute(plan, files, remote.apis, verify=remote.read)
            send.assert_not_called()

    def test_remote_rollbacks_same_revision_conflicts_and_invalid_signatures_prevent_writes(self):
        plan, files = publish.prepare(self.build())
        feed = plan["updates"]["windows-x64"]["feed"]
        for label, revision, version in (("later", 6, "1.2.1"), ("conflict", 5, "1.2.0"), ("newer", 4, "1.3.0")):
            old = self.build(label, revision=revision, version=version)
            remote = InMemorySites(self, plan)
            remote.feeds[feed][1] = (old.release / "site" / feed).read_bytes()
            with self.subTest(label=label), self.assertRaises(ValueError):
                remote.run(files)
            self.assertEqual(remote.events, [])
        remote.feeds[feed][1] = remote.feeds[feed][1].replace(b"newer", b"other")
        with self.assertRaisesRegex(ValueError, "signature"):
            remote.run(files)
        self.assertEqual(remote.events, [])

    def test_private_wrong_branch_and_foreign_release_are_never_adopted(self):
        plan, files = publish.prepare(self.build())
        for changes in ({"private": True}, {"default_branch": "unexpected"}):
            remote = InMemorySites(self, plan)
            remote.targets[1].update(changes)
            with self.assertRaises(ValueError):
                remote.run(files)
            self.assertEqual(remote.events, [])
        remote = InMemorySites(self, plan)
        remote.releases[0] = {"tag_name": plan["tag"], "body": "unrelated"}
        with self.assertRaises(ValueError):
            remote.run(files)
        self.assertEqual(remote.events, [])

    def test_corrupt_existing_bytes_or_concurrent_change_stop_before_promotion(self):
        plan, files = publish.prepare(self.build())
        feed = plan["updates"]["windows-x64"]["feed"]
        for drift in ("bytes", "channel"):
            remote = InMemorySites(self, plan)

            def intervene(url, expected, hosts):
                if url == BASES[1] + "/host.zip":
                    if drift == "bytes":
                        remote.assets[1]["host.zip"] = b"wrong"
                    else:
                        remote.feeds[feed][0] = b"published elsewhere"
                remote.read(url, expected, hosts)

            with self.subTest(drift=drift), self.assertRaises(ValueError):
                remote.run(files, verify=intervene)
            self.assertFalse(any(event[0] in ("point", "promote") for event in remote.events))

    @unittest.skipUnless(shutil.which("zstd"), "requires zstd for the split archive fixture")
    def split_driver(self):
        buffer = io.BytesIO()
        with tarfile.open(fileobj=buffer, mode="w") as archive:
            entry = tarfile.TarInfo("icd.json")
            entry.size = 2
            archive.addfile(entry, io.BytesIO(b"{}"))
        data = subprocess.check_output(["zstd", "-qc"], input=buffer.getvalue())
        (self.payload / "driver.tar.zst").write_bytes(data)
        item = {"id": "gpu", "file": "driver.tar.zst", "slot": "vulkanDriver", "version": "1",
                "entry": "icd.json", "partSize": 32}
        spec = {"source": "main", "base_url": BASES[0], "mirrors": BASES[1:], "components": [item]}
        site = self.root / "components"
        path = self.root / "component.json"
        path.write_text(json.dumps(spec))
        publish.release_catalog.build(site, publish.release_catalog.load_spec(path), self.key, self.payload, False)
        return site, data

    def test_pinned_components_are_checked_before_promotion_without_uploading_again(self):
        site, _ = self.split_driver()
        old, old_files = publish.prepare(self.build("previous", components=site))
        previous = InMemorySites(self, old)
        previous.run(old_files)
        previous.events.clear()
        args = self.build(components=site, revision=6)
        args.tag = "v1.2.1"
        for invalid in ("v1.2.1", "v1.1.0", "../v1.2.0"):
            args.component_tag = invalid
            with self.subTest(tag=invalid), self.assertRaises(ValueError):
                publish.prepare(args)
        args.component_tag = "v1.2.0"
        plan, files = publish.prepare(args)
        feed = plan["updates"]["android-arm64-v8a"]["feed"]
        self.assertEqual(list(files), [feed])
        pinned = plan["componentRelease"]
        self.assertEqual(pinned["bases"], BASES)
        self.assertEqual(set(pinned["assets"]), set(old_files) - {feed})
        current = InMemorySites(self, plan)
        current.feeds[feed] = previous.feeds[feed].copy()

        def read(url, expected, hosts):
            source = previous if url.rsplit("/", 1)[0] in BASES else current
            source.read(url, expected, hosts)

        part = next(n for n in pinned["assets"] if ".part" in n)
        saved = previous.assets[1][part]
        previous.assets[1][part] = b"corrupt"
        with self.assertRaisesRegex(ValueError, "different bytes"):
            current.run(files, verify=read)
        self.assertFalse(any(e[0] in {"promote", "point"} for e in current.events))
        self.assertEqual(current.feeds, previous.feeds)
        previous.assets[1][part] = saved
        previous.events.clear()
        current.run(files, verify=read)
        self.assertCountEqual(previous.events, [("asset-read", i, n) for i in range(2) for n in pinned["assets"]])
        self.assertEqual(current.feeds[feed], [files[feed].read_bytes()] * 2)
        self.assertEqual(current.assets, [{feed: files[feed].read_bytes()}] * 2)

    def test_android_split_payloads_and_consistent_setup_on_both_sites(self):
        site, data = self.split_driver()
        args = self.build(components=site)
        plan, files = publish.prepare(args)
        remote = InMemorySites(self, plan)
        remote.run(files)
        self.assertNotIn("driver.tar.zst", files)
        for i in range(2):
            parts = sorted(n for n in remote.assets[i] if n.startswith("driver.tar.zst.part"))
            self.assertGreater(len(parts), 1)
            self.assertEqual(b"".join(remote.assets[i][part] for part in parts), data)
            self.assertEqual(sum(e == ("asset-read", i, "setup.json") for e in remote.events), 1)
        host = self.build("host")
        args.include = [(host.spec, host.release)]
        args.notes = "One release for both applications."
        notice = self.root / "NOTICE.txt"
        notice.write_text("Test notice")
        args.attachment = [notice]
        together, artifacts = publish.prepare(args)
        self.assertEqual(set(together["updates"]), {"windows-x64", "android-arm64-v8a"})
        paired = InMemorySites(self, together)
        paired.run(artifacts)
        for publication in together["updates"].values():
            feed = publication["feed"]
            self.assertEqual(paired.feeds[feed], [artifacts[feed].read_bytes()] * 2)
        for index, release in enumerate(paired.releases):
            self.assertEqual(release["body"], args.notes)
            self.assertEqual(release["name"], "1.2.0")
            self.assertEqual(paired.assets[index]["NOTICE.txt"], notice.read_bytes())
        self.assertEqual(paired.events.count(("create", 0)), 1)
        self.assertEqual(paired.events.count(("create", 1)), 1)
        notice.write_text("Changed")
        with self.assertRaisesRegex(ValueError, "asset changed"):
            paired.run(artifacts)
        path = args.component_spec
        spec = json.loads(path.read_text())
        spec["components"][0]["version"] = "2"
        path.write_text(json.dumps(spec))
        args.components = self.root / "another"
        publish.release_catalog.build(args.components, publish.release_catalog.load_spec(path), self.key,
                                      self.payload, False)
        with self.assertRaisesRegex(ValueError, "conflict"):
            publish.prepare(args)


class TicketChecks(Offline):
    def test_ticket_rejects_untrusted_origins_and_sensitive_or_ambiguous_headers(self):
        path = self.root / "asset.zip"
        path.write_bytes(b"test")
        good = "https://" + BUCKET + "/upload"
        with mock.patch.object(platforms, "request") as send:
            for bad in ("http://" + BUCKET, "https://example.org/path", good + "#fragment",
                        "https://name@" + BUCKET, "https://" + BUCKET + ":9443/upload",
                        "https://" + BUCKET + ".untrusted.example.org/"):
                with self.subTest(bad=bad), self.assertRaises(ValueError):
                    platforms.ticket_upload({"url": bad, "headers": {"Content-Type": "test"}}, path)
            for header in ("Authorization", "cookie", "Proxy-Authorization", "PRIVATE-TOKEN",
                           "Host", "Content-Length", "Transfer-Encoding"):
                with self.subTest(header=header), self.assertRaises(ValueError):
                    platforms.ticket_upload({"url": good, "headers": {header: "blocked"}}, path)
            for headers in ({"A": "a", "a": "b"}, {"Test": "invalid\r\nCookie: test"}):
                with self.assertRaises(ValueError):
                    platforms.ticket_upload({"url": good, "headers": headers}, path)
            send.assert_not_called()

    def test_api_redirect_does_not_forward_authorization_or_log_response(self):
        with mock.patch("http.client.HTTPSConnection") as dial:
            response = dial.return_value.getresponse.return_value.__enter__.return_value
            response.status = 302
            response.getheader.return_value = "https://unexpected.example.org/"
            with self.assertRaises(ValueError) as caught:
                platforms.request("api.github.com", "GET", "/repos/demo/lunet", {"Authorization": "fixture"})
            self.assertNotIn("fixture", str(caught.exception))
            self.assertNotIn("unexpected.example.org", str(caught.exception))
            dial.assert_called_once()
            dial.return_value.request.assert_called_once()
            response.read.assert_not_called()


if __name__ == "__main__":
    unittest.main()

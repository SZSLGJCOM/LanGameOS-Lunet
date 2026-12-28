"""Rehearse publication and exercise real TLS over paired sockets without a network."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from datetime import datetime, timedelta, timezone
import hashlib
import http.client
import importlib.util
import io
import json
from pathlib import Path
import shutil
import socket
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
import zipfile

import check_release as check
from test_release_catalog import ReleaseFixture


LIBRARY = "https://library.example.org/collections"
REPORT = {"format": "lunet-compat-1", "source": "steam", "game": "570", "soc": "MT6983",
          "version": "unit", "sdk": 34, "result": "可玩", "settings": {"fpsLimit": 40}}
CERT = "ab" * 32
SIGNING = ("Verifies\nNumber of signers: 1\nSigner #1 certificate DN: CN=Lunet\n"
           f"Signer #1 certificate SHA-256 digest: {CERT}\n")
BADGING = "package: name='com.langame.lunet' versionCode='10'\napplication: label='Lunet' icon='res/icon.png'\n"


def library(base):
    compat_db = check.load_compat_db()
    path = base / "report.json"
    path.write_text(json.dumps(REPORT), encoding="utf-8")
    site = base / "library"
    with closing(sqlite3.connect(":memory:")) as db:
        compat_db.ingest(db, [path])
        compat_db.build_site(db, site)
    return site


class CommunityChecks(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.site = library(Path(temp.name))
        self.file = self.site / "v1/steam/570.json"

    def test_offline_cli_independently_checks_the_library_and_binds_approval(self):
        command = [sys.executable, "-B", check.__file__, "--compat-site", self.site, "--compat-base", LIBRARY]
        data = json.loads(subprocess.check_output(command))
        self.assertEqual((data["mode"], data["verifiedGets"]), ("offline", 0))
        self.assertEqual(data["checks"], [{"type": "community", "url": LIBRARY + "/v1/steam/570.json",
                                           "size": self.file.stat().st_size,
                                           "sha256": hashlib.sha256(self.file.read_bytes()).hexdigest()}])
        with mock.patch.object(sys, "argv", [str(arg) for arg in command[2:]] + ["--on"]), \
                mock.patch.object(check, "run") as run, mock.patch.object(sys, "stderr", io.StringIO()):
            with self.assertRaises(SystemExit):
                check.main()
            run.assert_not_called()
        self.file.write_bytes(self.file.read_bytes() + b"\n")
        result = subprocess.run(command + ["--expect-plan", data["planSha256"]], capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"differs from the reviewed plan", result.stderr)
        self.assertFalse(result.stdout)

    def test_refuses_bad_site_and_unsafe_paths(self):
        for base in ("http://library.example.org", LIBRARY + "?x", LIBRARY + "//test", LIBRARY + "/../test"):
            with self.subTest(base=base), self.assertRaises(ValueError):
                check.community_plan(self.site, base)
        for records in ([], [REPORT] * 33, [{**REPORT, "game": "571"}], [{**REPORT, "source": "local"}],
                        [{**REPORT, "settings": {"password": True}}]):
            self.file.write_text(json.dumps({"format": "lunet-compat-library-1", "records": records}))
            with self.subTest(records=len(records)), self.assertRaises(ValueError):
                check.community_plan(self.site, LIBRARY)
        self.file.write_bytes(b"x" * (check.COMMUNITY_LIMIT + 1))
        with self.assertRaisesRegex(ValueError, "oversized"):
            check.community_plan(self.site, LIBRARY)
        self.file.unlink()
        self.file.symlink_to(self.site.parent / "report.json")
        with self.assertRaisesRegex(ValueError, "regular"):
            check.community_plan(self.site, LIBRARY)


class ResponseChecks(unittest.TestCase):
    def verify(self, status=200, extra=b"", body=b"abc", mime=b"application/json", deadline=None):
        data = (f"HTTP/1.1 {status} test\r\n".encode() + b"Content-Type: " + mime
                + b"\r\n" + extra + b"\r\n" + body)
        socket_stub = mock.Mock()
        socket_stub.makefile.return_value = io.BytesIO(data)
        item = {"type": "community", "size": 3, "sha256": hashlib.sha256(b"abc").hexdigest()}
        with http.client.HTTPResponse(socket_stub) as response:
            response.begin()
            check.check_response(response, item, deadline)

    def test_rejects_redirect_errors_ambiguous_lengths_and_content_drift(self):
        for case in ({"status": 302, "extra": b"Location: https://unexpected.example.org\r\n"},
                     {"status": 404}, {"status": 206}, {"extra": b"Content-Encoding: gzip\r\n"},
                     {"extra": b"Content-Length: 6\r\n"}, {"extra": b"Content-Length: -1\r\n"},
                     {"extra": b"Transfer-Encoding: chunked\r\nContent-Length: 3\r\n"},
                     {"mime": b"text/html"}, {"body": b"ab"}, {"body": b"abcd"}, {"body": b"abd"},
                     {"deadline": 0}):
            with self.subTest(case=case), self.assertRaises(ValueError):
                self.verify(**case)

    def test_chunked_json_and_bounded_payload_reads(self):
        self.verify(extra=b"Transfer-Encoding: chunked\r\n", mime=b"application/json; charset=UTF-8",
                    body=b"2\r\nab\r\n1\r\nc\r\n0\r\n\r\n")
        data = b"a" * (2 * check.READ_SIZE + 1)
        stream = mock.Mock(wraps=io.BytesIO(data))
        check.check_bytes(stream, {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()})
        self.assertGreaterEqual(stream.read1.call_count, 3)
        self.assertTrue(all(0 < call.args[0] <= check.READ_SIZE for call in stream.read1.call_args_list))

    def test_trusted_redirect_keeps_cdn_query_without_forwarding_headers(self):
        item = {"url": "https://updates.example.org/pkg.zip", "type": "payload", "size": 3,
                "sha256": hashlib.sha256(b"abc").hexdigest()}
        hosts = ["updates.example.org", "cdn.example.org"]
        responses = []
        for raw in (b"HTTP/1.1 302 Found\r\nLocation: https://cdn.example.org/files/item?exp=1&k=2\r\n"
                    b"Set-Cookie: test=ignore\r\n\r\n",
                    b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc"):
            sock = mock.Mock()
            sock.makefile.return_value = io.BytesIO(raw)
            response = http.client.HTTPResponse(sock)
            response.begin()
            responses.append(response)
        with mock.patch.object(http.client, "HTTPSConnection") as connection:
            connection.return_value.getresponse.side_effect = responses
            check.get_and_check(item, None, hosts)
            self.assertEqual([call.args[0] for call in connection.call_args_list], hosts)
            request = connection.return_value.request.call_args
            self.assertEqual(request.args, ("GET", "/files/item?exp=1&k=2"))
            self.assertNotIn("Cookie", request.kwargs["headers"])
            self.assertNotIn("Authorization", request.kwargs["headers"])
        for url in ("http://cdn.example.org/a", "https://cdn.example.org:8443/p", "https://cdn.example.org/#a",
                    "https://user@cdn.example.org/", "//untrusted.example.org/", "https://cdn.example.org\\@a",
                    "https://cdn.example.org.evil.org/item", "https://cdn.example.org/a\nmore"):
            with self.subTest(url=url), self.assertRaises(ValueError):
                check.redirect_target(item["url"], url, hosts)
        with mock.patch.object(http.client, "HTTPSConnection") as connection:
            redirect = connection.return_value.getresponse.return_value.__enter__.return_value
            redirect.status = 302
            redirect.headers.get_all.return_value = ["/loop"]
            with self.assertRaisesRegex(ValueError, "too many redirects"):
                check.get_and_check(item, None, hosts)
            self.assertEqual(connection.call_count, 6)


def tls_pair(base):
    """Ephemeral certificate trusted by this client only."""
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec

    key = ec.generate_private_key(ec.SECP256R1())
    name = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, "test")])
    hosts = ["updates.example.org", "mirror.example.org", "library.example.org"]
    now = datetime.now(timezone.utc)
    cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name)
            .public_key(key.public_key()).serial_number(x509.random_serial_number())
            .not_valid_before(now - timedelta(minutes=1)).not_valid_after(now + timedelta(hours=1))
            .add_extension(x509.SubjectAlternativeName([x509.DNSName(h) for h in hosts]), False)
            .sign(key, hashes.SHA256())).public_bytes(serialization.Encoding.PEM)
    pem = base / "test.pem"
    pem.write_bytes(cert + key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                             serialization.NoEncryption()))
    server = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    server.load_cert_chain(pem)
    pem.unlink()
    return server, ssl.create_default_context(cadata=cert.decode())


@unittest.skipUnless(shutil.which("zstd") and importlib.util.find_spec("cryptography"),
                     "requires zstd and cryptography")
class CombinedRelease(ReleaseFixture, unittest.TestCase):
    def setUp(self):
        super().setUp()
        check.release.build(self.out, check.release.load_spec(self.spec), self.key, self.payload, False)
        self.key.unlink()
        self.apk = self.base / "app.apk"
        with zipfile.ZipFile(self.apk, "x", zipfile.ZIP_DEFLATED) as apk:
            apk.writestr("classes.dex", b"placeholder")
            for path in (self.out / "assets/lunet-setup").iterdir():
                apk.write(path, path.relative_to(self.out))
        self.args = argparse.Namespace(release=self.out, spec=self.spec, public_key=self.public, bundled=False,
                                       apk=self.apk, compat_site=library(self.base), compat_base=LIBRARY,
                                       expect_plan=None, online=False)

    def production_args(self, **changes):
        return argparse.Namespace(**{**vars(self.args), "production": True, "apk_cert_sha256": CERT,
                                     "sdk_build_tools": self.base / "SDK Tools", "compat_site": None,
                                     "compat_base": None, **changes})

    def test_production_cli_checks_the_signed_apk_and_binds_all_bytes_before_network(self):
        tools = self.base / "SDK Tools"
        command = [check.__file__, "--production", "--release", str(self.out), "--spec", str(self.spec),
                   "--public-key", self.public, "--apk", str(self.apk), "--apk-cert-sha256", CERT.upper(),
                   "--sdk-build-tools", str(tools)]
        results = [subprocess.CompletedProcess([], 0, text.encode()) for text in (SIGNING, BADGING)]
        with mock.patch.object(check, "get_and_check") as get, \
                mock.patch.object(subprocess, "run", side_effect=results * 2) as sdk:
            with mock.patch.object(sys, "argv", command), mock.patch.object(sys, "stdout", io.StringIO()) as out:
                check.main()
            report = json.loads(out.getvalue())
            self.assertCountEqual([c["url"] for c in report["checks"] if c["type"] == "metadata"],
                                  [base + "/" + name for name in check.release.META
                                   for base in [self.receipt["base_url"], *self.receipt["mirrors"]]])
            self.assertEqual(report["productionApk"], {
                "package": "com.langame.lunet", "debuggable": False, "certSha256": CERT,
                "sha256": hashlib.sha256(self.apk.read_bytes()).hexdigest(), "size": self.apk.stat().st_size})
            self.assertEqual(report["verifiedGets"], 0)
            self.assertEqual([[Path(call.args[0][0]).parent, Path(call.args[0][0]).stem, *call.args[0][1:]]
                              for call in sdk.call_args_list], [
                [tools, "apksigner", "verify", "--verbose", "--print-certs", str(self.apk)],
                [tools, "aapt", "dump", "badging", str(self.apk)]])
            with zipfile.ZipFile(self.apk, "a") as apk:
                apk.writestr("classes2.dex", b"changed")
            with self.assertRaisesRegex(ValueError, "differs from the reviewed plan"):
                check.run(self.production_args(online=True, expect_plan=report["planSha256"]))
            get.assert_not_called()

    def test_production_requires_independent_inputs_and_two_different_https_hosts(self):
        with mock.patch.object(check, "sdk_output") as sdk, mock.patch.object(check, "get_and_check") as get:
            for changes, error in (({"apk": None}, "--apk"), ({"apk": self.base}, "regular APK"),
                                   ({"apk_cert_sha256": None}, "--apk-cert-sha256"),
                                   ({"apk_cert_sha256": "x" * 64}, "--apk-cert-sha256"),
                                   ({"spec": None}, "--spec"), ({"public_key": None}, "--public-key"),
                                   ({"public_key": "0" * 64}, "trusted public key")):
                with self.subTest(changes=changes), self.assertRaisesRegex(ValueError, error):
                    check.run(self.production_args(online=True, **changes))
            for mirrors in ([], ["https://UPDATES.example.org:8443/other"], ["http://other.example.org"]):
                self.spec.write_text(json.dumps({**self.receipt, "mirrors": mirrors}))
                with self.subTest(mirrors=mirrors), self.assertRaisesRegex(ValueError, "HTTPS"):
                    check.run(self.production_args(online=True))
            sdk.assert_not_called()
            get.assert_not_called()

    def test_same_apk_verifies_with_independent_component_update_and_apk_signers(self):
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
        import update_release as update
        from test_update_release import spec_for

        update_key = Ed25519PrivateKey.generate()
        self.key.write_bytes(update_key.private_bytes_raw())
        update_public = update_key.public_key().public_bytes_raw().hex()
        data = spec_for("android-arm64-v8a")
        data["componentPublicKey"] = self.public
        data["components"] = {"file": "setup.json", "urls": [
            base + "/setup.json" for base in [self.receipt["base_url"], *self.receipt["mirrors"]]]}
        update_path = self.base / "update.json"
        update_path.write_text(json.dumps(data))
        spec = update.load_spec(update_path)
        config = update.config_files(spec, update_public)["config.json"]
        with zipfile.ZipFile(self.apk, "a") as apk:
            apk.writestr("assets/lunet-update/config.json", config)
        shutil.copyfile(self.apk, self.payload / data["app"]["file"])
        shutil.copyfile(self.out / "site/setup.json", self.payload / "setup.json")
        destination = self.base / "updates"
        update.build(destination, spec, self.key, self.payload)
        self.key.unlink()
        badge = BADGING.replace("versionCode='10'", "versionCode='10' versionName='1.2.0'") + "native-code: 'arm64-v8a'"
        with mock.patch.object(check, "sdk_output", side_effect=[SIGNING.splitlines(), badge.splitlines()] * 2):
            component = check.run(self.production_args())
            app = update.verify(destination, spec, update_public, cert=CERT)
        self.assertEqual(component["productionApk"], app["productionApk"])
        self.assertEqual([c for c in component["checks"] if c["url"].endswith("/setup.json")],
                         [c for c in app["checks"] if c["url"].endswith("/setup.json")])
        self.assertEqual(app["componentPublicKey"], self.public)
        self.assertNotEqual(app["publicKey"], self.public)

    def test_production_rejects_test_payload_even_with_matching_setup(self):
        with zipfile.ZipFile(self.apk, "a") as apk:
            apk.writestr("assets/lunet-offline/bundle.tar.zst", b"test")
        with mock.patch.object(check, "sdk_output") as sdk:
            self.assertNotIn("productionApk", check.run(self.args))
            with self.assertRaisesRegex(ValueError, "lunet-offline"):
                check.run(self.production_args())
            sdk.assert_not_called()

    def test_sdk_37_and_legacy_certificate_labels_require_one_pinned_signer(self):
        for label in ("Signer #1", "V2 Signer:", "V3.0 Signer:", "V3.1 Signer:"):
            signing = SIGNING.replace("Signer #1", label)
            self.assertEqual(CERT, check.verified_signer(signing.splitlines(), CERT))
            with self.assertRaisesRegex(ValueError, "debug certificate"):
                check.verified_signer(signing.replace("CN=Lunet", "CN=Android Debug").splitlines(), CERT)
            with self.assertRaisesRegex(ValueError, "does not match"):
                check.verified_signer((signing + SIGNING.splitlines()[-1]).splitlines(), CERT)

    def test_production_rejects_sdk_failure_untrusted_signer_or_debug_build(self):
        cases = [
            (1, SIGNING, BADGING, "apksigner verify failed"),
            (0, SIGNING.replace("signers: 1", "signers: 2"), BADGING, "one verified signer"),
            (0, SIGNING.replace(CERT, "cd" * 32), BADGING, "--apk-cert-sha256"),
            (0, SIGNING.replace("CN=Lunet", "CN=Android Debug, O=Android, C=US"), BADGING, "debug certificate"),
            (0, SIGNING, BADGING.replace("lunet'", "lunet.debug'"), "package"),
            (0, SIGNING, BADGING.splitlines()[0], "no APK application"),
            (0, SIGNING, BADGING + "application-debuggable\n", "debuggable"),
        ]
        with mock.patch.object(check, "get_and_check") as get:
            for code, signing, badging, error in cases:
                outputs = [subprocess.CompletedProcess([], code, signing.encode()),
                           subprocess.CompletedProcess([], 0, badging.encode())]
                with self.subTest(error=error), mock.patch.object(subprocess, "run", side_effect=outputs), \
                        self.assertRaisesRegex(ValueError, error):
                    check.run(self.production_args(online=True))
            with self.assertRaisesRegex(ValueError, "cannot run Android SDK apksigner"):
                check.run(self.production_args(online=True))
            get.assert_not_called()

    def test_signed_release_through_https_and_mirrors_without_external_connections(self):
        with mock.patch.object(http.client, "HTTPSConnection") as dial:
            offline = check.run(self.args)
            dial.assert_not_called()
        self.assertTrue(offline["apkAssetsChecked"])
        self.assertEqual(offline["verifiedGets"], 0)
        self.args.expect_plan = offline["planSha256"]
        self.args.online = True
        expected = {self.receipt["base_url"] + "/" + p.name: p.read_bytes() for p in (self.out / "site").iterdir()}
        expected.update({self.receipt["mirrors"][0] + "/" + p.name: p.read_bytes() for p in self.payload.iterdir()})
        expected[LIBRARY + "/v1/steam/570.json"] = (self.args.compat_site / "v1/steam/570.json").read_bytes()
        server, client = tls_pair(self.base)
        requests = []

        def respond(peer):
            with server.wrap_socket(peer, server_side=True) as sock, sock.makefile("rb") as stream:
                method, path, _ = stream.readline().decode().split()
                self.assertEqual(method, "GET")
                headers = http.client.parse_headers(stream)
                self.assertEqual(headers["Accept-Encoding"], "identity")
                self.assertIsNone(headers.get("Authorization"))
                self.assertIsNone(headers.get("Cookie"))
                url = "https://" + headers["Host"] + path
                self.assertIn(url, expected)
                body = expected[url]
                sock.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
                             + f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
                return url

        def connect(connection):
            connection.sock, peer = socket.socketpair()
            connection.sock.settimeout(4)
            peer.settimeout(4)
            requests.append(pool.submit(respond, peer))

        with ThreadPoolExecutor(max_workers=2) as pool, mock.patch.object(
                http.client.HTTPConnection, "connect", connect), mock.patch.object(
                ssl, "create_default_context", return_value=client):
            online = check.run(self.args)
        self.assertCountEqual([future.result() for future in requests], expected.keys())
        self.assertEqual(online["mode"], "https-verified")
        self.assertEqual(online["verifiedGets"], 9)
        self.assertEqual(online["plannedBytes"], sum(map(len, expected.values())))
        self.assertEqual(online["planSha256"], self.args.expect_plan)

    def test_changed_plan_apk_or_untrusted_signatures_fail_before_network(self):
        self.args.expect_plan = check.run(self.args)["planSha256"]
        self.args.online = True
        with mock.patch.object(check, "get_and_check") as get:
            for changes in ({"apk": None}, {"public_key": "0" * 64}, {"compat_base": LIBRARY + "/changed"}):
                with self.subTest(changes=changes), mock.patch.multiple(self.args, **changes), self.assertRaises(ValueError):
                    check.run(self.args)
            with zipfile.ZipFile(self.apk, "a") as apk:
                apk.writestr("assets/lunet-setup/default-setup.json", b"{}")
            with self.assertRaisesRegex(ValueError, "APK setup assets"):
                check.run(self.args)
            get.assert_not_called()

    def test_rejects_apk_with_changed_asset_of_same_length(self):
        wrong = self.base / "other.apk"
        with zipfile.ZipFile(wrong, "x") as apk:
            for path in (self.out / "assets/lunet-setup").iterdir():
                body = path.read_bytes()
                if path.name == "trusted_keys.json":
                    body = b'["' + b"0" * 64 + b'"]'
                apk.writestr(path.relative_to(self.out).as_posix(), body)
        self.args.apk = wrong
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            check.run(self.args)

    def test_rejects_redirect_without_following_location(self):
        self.args.online = True
        with mock.patch.object(http.client, "HTTPSConnection") as connection:
            response = connection.return_value.getresponse.return_value.__enter__.return_value
            response.status = 307
            with self.assertRaisesRegex(ValueError, "setup.json.*307"):
                check.run(self.args)
            connection.assert_called_once()
            connection.return_value.request.assert_called_once()


if __name__ == "__main__":
    unittest.main()

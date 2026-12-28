#!/usr/bin/env python3
"""Exercise Lunet's actual JVM download clients against two isolated HTTP mirrors."""

import argparse
from contextlib import contextmanager
from hashlib import sha256, shake_256
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
import time


HERE = Path(__file__).resolve().parent
APP = HERE.parents[1] / "apps/lunet"
KOTLIN = APP / "app/src/main/java/com/langame/lunet"
SOURCES = [KOTLIN / f"{name}.kt" for name in (
    "UpdateTransfer", "ComponentDownload", "ComponentVolume", "UpdateManifest",
    "DefaultCatalogPolicy", "SteamTrailers",  # Contains the shared MiniJson reader.
)] + [HERE / "WeakNetworkProbe.kt"]
BODY = shake_256(b"lunet-loopback-v1").digest(512 * 1024)
CUT = len(BODY) // 4
CHUNK = 8192
GAP_MS = 5
CASES = (
    "clean", "paced", "busy", "resume", "redirect_resume", "restart",
    "bad_range", "cancel_resume", "corrupt_primary", "corrupt_resume", "bad_digest",
    "volume_resume", "volume_restart",
)
CUTS = {"resume", "redirect_resume", "restart", "bad_range", "corrupt_resume", "volume_resume", "volume_restart"}


class Endpoint(BaseHTTPRequestHandler):
    """Each server binds only to IPv4 loopback and serves this one synthetic object."""

    timeout = 5

    def log_message(self, *args):
        pass

    def do_GET(self):
        match = re.fullmatch(r"/([0-9]+)/([a-z_]+)(/hop)?", self.path)
        if not match or match[2] not in CASES:
            self.send_error(404)
            return
        name = match[2]
        first = self.server.role == "primary"
        data = BODY[len(BODY) // 2:] if name.startswith("volume_") else BODY
        header = self.headers.get("Range")
        partial = re.fullmatch(r"bytes=([0-9]+)-", header or "")
        offset = int(partial[1]) if partial else 0
        status = 200
        response = {}
        if first and name == "busy":
            status, data = 503, b""
        elif not first and name == "redirect_resume" and not match[3]:
            status, data = 307, b""
            response["Location"] = self.path + "/hop"
        elif partial and name not in {"restart", "volume_restart"}:
            status = 206
            start = offset + (1 if name == "bad_range" else 0)
            response["Content-Range"] = f"bytes {start}-{len(data)-1}/{len(data)}"
            data = data[offset:]
        if name == "bad_digest" or first and name in {"corrupt_primary", "corrupt_resume"}:
            data = bytes([data[0] ^ 1]) + data[1:]
        declared = len(data)
        if first and name in CUTS:
            data = data[:CUT]  # Close TCP early, leaving the original Content-Length.
        event = dict(mirror=self.server.role, status=status, range=header,
                     content_range=response.get("Content-Range"), declared=declared,
                     wire_body=0, encoding=self.headers.get("Accept-Encoding"))
        self.server.requests.setdefault((int(match[1]), name), []).append(event)
        self.send_response(status)
        self.send_header("Content-Length", str(declared))
        self.send_header("Connection", "close")
        for key, value in response.items():
            self.send_header(key, value)
        self.end_headers()
        paced = name == "paced" or first and (name in CUTS or name == "cancel_resume")
        try:
            for pos in range(0, len(data), CHUNK):
                if paced and pos:
                    time.sleep(GAP_MS / 1000)
                chunk = data[pos:pos + CHUNK]
                self.wfile.write(chunk)
                event["wire_body"] += len(chunk)
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            # These clients deliberately close before the server finishes the body.
            if name not in {"cancel_resume", "bad_range"}:
                raise


@contextmanager
def endpoint(role, requests, errors):
    with HTTPServer(("127.0.0.1", 0), Endpoint) as server:
        server.role = role
        server.requests = requests
        server.handle_error = lambda *_: errors.append(str(sys.exc_info()[1]))
        thread = threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True)
        thread.start()
        try:
            yield str(server.server_port)
        finally:
            server.shutdown()
            thread.join()


def check_case(name, events, outcome, saved, path):
    bad = name in {"bad_range", "bad_digest"}
    expected = "rejected" if bad else "verified"
    if outcome != expected:
        raise ValueError(f"{name}: got {outcome}, expected {expected}")
    prefix = BODY[:CUT] if name == "bad_range" else BODY
    valid = not path.exists() if name == "bad_digest" else path.read_bytes() == prefix
    if not valid:
        raise ValueError(f"{name}: wrong final bytes")
    wanted = [("primary", 503 if name == "busy" else 200, None)]
    if name == "cancel_resume" and not 0 < saved < len(BODY):
        raise ValueError("cancel_resume: missing partial file")
    if name in CUTS or name == "cancel_resume":
        offset = saved if name == "cancel_resume" else CUT
        header = f"bytes={offset}-"
        if name == "redirect_resume":
            wanted.append(("mirror", 307, header))
        wanted.append(("mirror", 200 if name in {"restart", "volume_restart"} else 206, header))
        if name == "corrupt_resume":
            wanted.append(("mirror", 200, None))
    elif name not in {"clean", "paced"}:
        wanted.append(("mirror", 200, None))
    observed = [(e["mirror"], e["status"], e["range"]) for e in events]
    if observed != wanted or any(e["encoding"] != "identity" for e in events):
        raise ValueError(f"{name}: unexpected request sequence {events}")
    if name in CUTS and (events[0]["wire_body"] != CUT or events[0]["declared"] <= CUT):
        raise ValueError(f"{name}: connection was not truncated")
    if name.startswith("volume_") and saved != CUT:
        raise ValueError(f"{name}: lost earlier volume")
    total = sum(e["wire_body"] for e in events)
    if name in CUTS and not bad:
        size = len(BODY) // 2 if name.startswith("volume_") else len(BODY)
        extra = size if name == "corrupt_resume" else CUT if name.endswith("restart") else 0
        if total != size + extra:
            raise ValueError(f"{name}: unexpected body byte count {total}")
    return total


def kotlin_lib(home):
    if home:
        return home.resolve() / "lib"
    wrapper = (APP / "gradle/wrapper/gradle-wrapper.properties").read_text(encoding="utf-8")
    distribution = re.search(r"/(gradle-[\d.]+)-bin\.zip", wrapper)[1]
    cache = Path(os.environ.get("GRADLE_USER_HOME", Path.home() / ".gradle"))
    matches = list((cache / "wrapper/dists" / f"{distribution}-bin").glob(f"*/{distribution}/lib"))
    if len(matches) != 1:
        raise ValueError("Pass --gradle-home with the project's already installed Gradle distribution")
    return matches[0]


def run(rounds, work, lib):
    stdlib, = lib.glob("kotlin-stdlib-[0-9]*.jar")
    compiler, = lib.glob("kotlin-compiler-embeddable-*.jar")
    classes = work / "classes"
    (work / "origin.bin").write_bytes(BODY)
    jvm = ["java", "-Xmx384m", "-XX:ActiveProcessorCount=2", f"-Djava.io.tmpdir={work}"]
    java = subprocess.check_output([*jvm, "-version"], stderr=subprocess.STDOUT, text=True, timeout=15)
    version = re.search(r'(?m)^(?:java|openjdk) version "([0-9][0-9a-zA-Z._+-]*)"', java)
    digests = {src.name: sha256(src.read_bytes()).hexdigest() for src in SOURCES + [Path(__file__)]}
    subprocess.run([*jvm, "-cp", str(lib / "*"), "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
                    "-no-stdlib", "-no-reflect", "-jvm-target", "17", "-classpath", str(stdlib),
                    "-d", classes, *SOURCES], check=True, timeout=120)
    requests, errors, rows = {}, [], []
    with endpoint("primary", requests, errors) as a, endpoint("mirror", requests, errors) as b:
        probe = subprocess.run([*jvm, "-cp", os.pathsep.join(map(str, (classes, stdlib))),
                                "com.langame.lunet.WeakNetworkProbeKt", work, a, b, str(rounds), *CASES],
                               stdout=subprocess.PIPE, text=True, check=True, timeout=30 + rounds * 12)
    if errors:
        raise RuntimeError(errors)
    for line in probe.stdout.splitlines():
        number, name, outcome, ns, saved, length = line.split("\t")
        events = requests.pop((int(number), name))
        path = work / f"{number}-{name}.part"
        body_bytes = check_case(name, events, outcome, int(saved), path)
        actual = path.stat().st_size if path.exists() else 0
        if actual != int(length) or int(ns) <= 0:
            raise ValueError(f"{name}: inconsistent measurement")
        if number == "0" and name == "clean":
            continue  # One unmeasured request warms up the JVM and HTTP stack.
        rows.append(dict(round=int(number), case=name, outcome=outcome, elapsed_ns=int(ns),
                         final_bytes=actual, body_bytes=body_bytes, requests=events))
    if requests or [(r["round"], r["case"]) for r in rows] != [
            (n, case) for n in range(1, rounds + 1) for case in CASES]:
        raise ValueError("Incomplete or unexpected scenario list")
    summary = {}
    for case in CASES:
        group = [s for s in rows if s["case"] == case]
        summary[case] = dict(outcome=group[0]["outcome"], requests_per_run=len(group[0]["requests"]),
                             median_ms=round(statistics.median(s["elapsed_ns"] for s in group) / 1e6, 3),
                             median_body_bytes=statistics.median(s["body_bytes"] for s in group))
    return dict(format="lunet-loopback-weak-network-v1", rounds=rounds, roles=["primary", "mirror"],
                object_bytes=len(BODY), object_sha256=sha256(BODY).hexdigest(),
                cutoff_bytes=CUT, chunk_bytes=CHUNK, paced_gap_ms=GAP_MS, compiler=compiler.name,
                java_version=version[1] if version else None, warmup_requests=1,
                source_sha256=digests, summary=summary, samples=rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gradle-home", type=Path, help="preinstalled Gradle directory, no network")
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--output", required=True, type=Path, help="new JSON file, parent must exist")
    args = parser.parse_args()
    if not 1 <= args.rounds <= 50 or args.output.exists():
        parser.error("use 1..50 rounds and a new output path")
    with TemporaryDirectory(prefix="lunet-loopback-", dir=args.output.parent.resolve()) as tmp:
        report = run(args.rounds, Path(tmp), kotlin_lib(args.gradle_home))
    with args.output.open("x", encoding="utf-8") as out:
        json.dump(report, out, indent=2)
        out.write("\n")
    print(f"PASS: {len(report['samples'])} cases in {args.rounds} rounds, including expected rejections")
    print(json.dumps(report["summary"], indent=2))


if __name__ == "__main__":
    main()

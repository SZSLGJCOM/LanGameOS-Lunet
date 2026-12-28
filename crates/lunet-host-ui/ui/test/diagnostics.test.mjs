import assert from "node:assert/strict";
import test from "node:test";
import { diagnosticLog } from "../src/lib/diagnostics.ts";

const uri = "lunet://pair?v=1&a=127.0.0.1:47990&n=test";

test("pairing logs identify automatic approval only when the host reports it", () => {
  const request = 'lunet-host: pairing request from "Phone" (sha256:' + "f".repeat(64) + '); confirmation code <已隐藏核验码>';
  const log = diagnosticLog([
    request + " - compare the full code on the receiver, then type approve CODE (or reject CODE)",
    request + " (auto-approved)",
  ].join("\n"));
  assert.deepEqual(log.lines, ["配对请求 · Phone", "配对请求 · Phone · 自动批准"]);
});

test("a partial terminal QR is filtered without hiding pairing and control errors", () => {
  const log = diagnosticLog([
    "███▀  ▄█", "  ▀▀▀▄  ", "███████",
    "lunet-host: pairing string: " + uri,
    "lunet-host: control clients page: ok, 62 bytes, 1 ms",
    "lunet-host: to pair, paste the pairing string in Lunet's Stream > Add device screen",
    "lunet-host: control clients page: error, 12 bytes, 5 ms: timeout",
    "lunet-host: no pairing string: no adapter",
    "lunet-host: pairing QR code: input too long",
    "lunet-host: encoder probe failed: timeout",
    "warning: █ unexpected character",
  ].join("\r\n"));
  assert.deepEqual(log.lines, [
    "control clients page: error, 12 bytes, 5 ms: timeout",
    "no pairing string: no adapter",
    "pairing QR code: input too long",
    "encoder probe failed: timeout",
    "warning: █ unexpected character",
  ]);
});

test("ready summaries retain warnings and redact the pairing URI even for a partial write", () => {
  const ready = JSON.stringify({
    pairingUri: uri, address: "0.0.0.0:47990",
    mode: { width: 1920, height: 1080, fps: 60 },
    warnings: [{ code: "encoder-fallback", message: "software encoder" }],
  });
  const log = diagnosticLog([ready, ready.slice(0, -4), "startup failed " +
    JSON.stringify({ error: { code: "state-locked", message: "busy" } })].join("\n"));
  assert.match(log.lines[0], /1920×1080.*60 fps/);
  assert.match(log.lines[0], /画面上限 1920×1080/);
  assert.match(log.lines[0], /encoder-fallback.*software encoder/);
  assert.match(log.lines[2], /state-locked.*busy/);
  assert.doesNotMatch(log.lines.join("\n"), /lunet:\/\/pair/);
});

test("filter before limiting events, keep the source and metadata intact", () => {
  const source = {
    lines: ["old failure", ...Array(250).fill("████"), "session ended: disconnected"],
    fileBytes: 9000, windowBytes: 8000, truncated: true, redactedLines: 1,
  };
  const log = diagnosticLog(source);
  assert.deepEqual(log, { ...source, lines: ["old failure", "串流结束 · disconnected"] });
  assert.equal(source.lines.length, 252);
  assert.deepEqual(diagnosticLog("▀█▄\n████\n").lines, []);
  const events = diagnosticLog(Array.from({ length: 201 }, (_, i) => "event " + i).join("\n"));
  assert.equal(events.lines.length, 200);
  assert.equal(events.lines[0], "event 1");
  assert.equal(events.lines.at(-1), "event 200");
  assert.equal(events.truncated, true);
});

test("only adjacent matching events collapse and control failures remain visible", () => {
  const repeated = "lunet-host: encoder probe failed: timeout";
  const failure = "control quit: error, 16 bytes, 4 ms: busy";
  const log = diagnosticLog([
    repeated,
    "lunet-host: other LAN addresses: 127.0.0.1:47990; pick one with --advertise IP",
    "lunet-host: control quit: ok, 3 bytes, 2 ms",
    repeated, "lunet-host: " + failure, repeated,
  ].join("\n"));
  assert.deepEqual(log.lines, ["encoder probe failed: timeout（2 次）", failure, "encoder probe failed: timeout"]);
});

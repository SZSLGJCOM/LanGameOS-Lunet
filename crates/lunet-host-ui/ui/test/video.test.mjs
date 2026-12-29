import assert from "node:assert/strict";
import test from "node:test";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { autostartSet, settingsGet, settingsMigrate, settingsSet, steamGameAllow, steamGamesList } from "../src/host.ts";
import {
  bitrateDraft, bitrateMbps, displayChoices, editableValue, editSettings, errorsAfterEdit, fpsSelection,
  matchingPreset, refreshForm, settingErrorText, settingsForm, settingsValues, videoPolicy, VIDEO_PRESETS,
} from "../src/lib/settings.ts";
import { updateRouteLabel, videoDetails } from "../src/lib/format.ts";

test("update choices keep the configured order without showing download hosts", () => {
  const feeds = ["api.gitcode.com", "raw.githubusercontent.com", "mirror.example.org"];
  assert.deepEqual(feeds.map(updateRouteLabel), ["国内线路优先", "海外线路优先", "优先使用线路 3"]);
  assert.deepEqual(["github.com", "gitcode.com"].map(updateRouteLabel), ["海外线路优先", "国内线路优先"]);
});

function fields(overrides = {}) {
  const defaults = { maxWidth: 3840, maxHeight: 2160, fps: 240, bitrateBps: 150_000_000, codec: "auto" };
  return Object.fromEntries(Object.entries(defaults).map(([key, value]) => [key, {
    stored: overrides[key] ?? null, effective: overrides[key] ?? value,
    source: key in overrides ? "file" : "default", pending: false,
  }]));
}

test("the configured display can be restored without discarding other edits", () => {
  const stored = "\\\\.\\DISPLAY2";
  const current = { display: { stored, effective: "primary", source: "cli" } };
  const { options, name } = displayChoices(current.display);
  assert.equal(name, "显示器 2");
  assert.equal(options[2][0], stored);
  const changed = editSettings(current, { audio: false }, { display: "primary" });
  assert.deepEqual(changed, { audio: false, display: "primary" });
  assert.deepEqual(editSettings(current, changed, { display: options[2][0] }), { audio: false });
  assert.equal(displayChoices({ stored: null, effective: "primary" }).options.length, 2);
  assert.deepEqual(displayChoices({ stored: "Virtual" }).options[1], ["Virtual", "优先虚拟屏"]);
});

test("a settings refresh preserves unsaved edits and never rebases them over a newer revision", () => {
  const initial = { revision: 3, autostartDetails: { enabled: false } };
  const edited = {
    ...settingsForm(initial),
    draft: { maxWidth: 2560, bind: "bad" },
    errors: [{ key: "bind", code: "invalid-value" }],
  };
  const refreshed = refreshForm(edited, { ...initial, autostartDetails: { enabled: true } });
  assert.equal(refreshed.view.autostartDetails.enabled, true);
  assert.deepEqual(refreshed.draft, edited.draft);
  assert.deepEqual(refreshed.errors, edited.errors);
  const latest = { ...initial, revision: 4 };
  const conflict = refreshForm(refreshed, latest);
  assert.equal(conflict.view.revision, 3);
  assert.deepEqual(conflict.draft, edited.draft);
  assert.equal(conflict.errors[0].code, "revision-conflict");
  assert.deepEqual(refreshForm(settingsForm(conflict.view), latest), { view: latest, draft: {}, errors: [] });
});

test("setting errors report host limits in the input units and preserve unknown messages", () => {
  const range = { key: "bitrateBps", code: "out-of-range", min: 750_000, max: 24_000_000, message: "bitrateBps" };
  assert.match(settingErrorText(range), /0\.75 到 24 Mbps/);
  assert.match(settingErrorText({ key: "bind", code: "invalid-value", message: "bind" }), /IP 地址和端口/);
  assert.equal(settingErrorText({ ...range, key: "futureOption", message: "host message" }), "host message");
});

test("a stored low frame rate stays visible until explicitly corrected", () => {
  const current = fields({ fps: 10 });
  current.fps.effective = 15;
  const message = "已保存的 10 FPS 低于串流下限。请在设置中选择 15 到 240 FPS。";
  const warnings = [{ key: "fps", code: "out-of-range", message }];
  const draft = editSettings(current, {}, { codec: "h265" });
  assert.deepEqual(fpsSelection(current.fps, draft, warnings), { value: 10, hint: message });
  assert.deepEqual(draft, { codec: "h265" });
  const corrected = editSettings(current, draft, { fps: 15 });
  assert.deepEqual(corrected, { codec: "h265", fps: 15 });
  assert.deepEqual(fpsSelection(current.fps, corrected, warnings), { value: 15, hint: undefined });
});

test("CLI overrides do not hide stored preferences or prevent editing them", () => {
  const current = fields({ fps: 60, codec: "h265", audio: false });
  current.fps = { ...current.fps, source: "cli", effective: 90 };
  current.codec = { ...current.codec, source: "cli", effective: "h264" };
  current.audio = { key: "audio", stored: false, source: "cli", effective: true };
  assert.equal(fpsSelection(current.fps, {}, []).value, 60);
  assert.equal(editableValue(current.codec), "h265");
  assert.equal(editableValue(current.audio), false);
  const changes = { fps: 90, codec: "h264", audio: true };
  const edited = editSettings(current, {}, changes);
  assert.deepEqual(edited, changes);
  assert.deepEqual(editSettings(current, edited, { fps: 60, codec: "h265", audio: false }), {});
});

test("typing fractional Mbps preserves trailing zeros and only an explicit reset sends null", () => {
  for (const text of ["12.", "12.0", "12.05", "12.050"]) {
    assert.equal(bitrateMbps(bitrateDraft(text)), text);
  }
  const sent = (bitrateBps) => JSON.parse(JSON.stringify(settingsValues({ bitrateBps }))).bitrateBps;
  assert.equal(sent(bitrateDraft("12.0")), 12_000_000);
  assert.equal(sent(bitrateDraft("12.05")), 12_050_000);
  for (const value of ["", "1e306", "Infinity", "bad", null]) assert.equal(sent(value), value);
});

test("correcting one input preserves other field errors and save conflicts", () => {
  const width = { code: "out-of-range", key: "maxWidth" };
  const bind = { code: "invalid-value", key: "bind" };
  const conflict = { code: "revision-conflict", key: null };
  const unknown = { code: "unknown-key", key: null };
  const errors = [width, bind, conflict, unknown];
  assert.deepEqual(errorsAfterEdit(errors, { maxWidth: 1920 }), [bind, conflict, unknown]);
  assert.deepEqual(errorsAfterEdit(errors, { maxWidth: 1920, bind: "0.0.0.0:47990" }), [conflict, unknown]);
});

test("Steam permissions send only the ID and action, and refresh after a failed write", async (t) => {
  globalThis.window = {};
  t.after(() => { clearMocks(); delete globalThis.window; });
  const requests = [];
  const allowed = Promise.withResolvers();
  const library = { games: [{ appId: 570, name: "中文标题", allowed: true }], warning: null };
  mockIPC((command, args) => {
    requests.push([command, args]);
    if (command === "steam_game_allow") return allowed.promise;
    if (command === "steam_games_list") return library;
    throw new Error("unexpected command");
  });
  const write = steamGameAllow(570, false);
  const read = steamGamesList();
  await Promise.resolve();
  assert.deepEqual(requests, [["steam_game_allow", { appId: 570, allowed: false }]]);
  allowed.reject(new Error("permission denied"));
  await assert.rejects(write, /permission denied/);
  assert.deepEqual(await read, library);
  assert.equal(requests[1][0], "steam_games_list");
});

test("offline settings commands wait for each other and a failed read does not block a save", async (t) => {
  globalThis.window = {};
  t.after(() => { clearMocks(); delete globalThis.window; });
  const calls = [];
  const read = Promise.withResolvers();
  const error = { code: "invalid-value", key: "bind", message: "监听地址无效" };
  const failure = { ok: false, value: { errors: [error] } };
  mockIPC((command, args) => {
    calls.push([command, args]);
    if (command === "settings_get") return read.promise;
    if (command === "settings_set") return failure;
    return { ok: true };
  });
  const loading = settingsGet();
  const draft = editSettings(fields(), {}, { bind: "bad", codec: "h265" });
  const saving = settingsSet(7, draft);
  const migrating = settingsMigrate("preview");
  const toggling = autostartSet(true);
  await Promise.resolve();
  assert.deepEqual(calls.map(([command]) => command), ["settings_get"]);
  read.reject(new Error("host busy"));
  await assert.rejects(loading, /host busy/);
  assert.deepEqual(await saving, failure);
  await Promise.all([migrating, toggling]);
  assert.deepEqual(calls.map(([command]) => command), ["settings_get", "settings_set", "settings_migrate", "autostart_set"]);
  assert.deepEqual(calls[1][1], { revision: 7, values: { bind: "bad", codec: "h265" } });
  assert.deepEqual(editSettings(fields(), draft, { bind: "0.0.0.0:47990" }), { bind: "0.0.0.0:47990", codec: "h265" });
});

test("only a capable host with no explicit ceilings follows by default", () => {
  const current = fields();
  assert.equal(videoPolicy(true, current, {}).follow, true);
  assert.equal(videoPolicy(false, current, {}).follow, false);
  assert.equal(videoPolicy(false, current, {}).toggle, null);
  assert.equal(videoPolicy(true, fields({ fps: 240 }), {}).follow, false);
  delete current.fps;
  assert.equal(videoPolicy(true, current, {}).toggle, null);
});

test("manual mode pins explicit ceilings even if they equal the defaults", () => {
  const current = fields();
  const changes = editSettings(current, {}, videoPolicy(true, current, {}).toggle);
  assert.deepEqual(changes, { maxWidth: 3840, maxHeight: 2160, fps: 240, bitrateBps: 150_000_000 });
  const manual = videoPolicy(true, current, changes);
  assert.equal(manual.follow, false);
  assert.deepEqual(editSettings(current, changes, manual.toggle), {});
});

test("restoring follow only clears stored video limits and keeps unrelated drafts", () => {
  const current = fields({ maxWidth: 2560, maxHeight: 1440, fps: 120, bitrateBps: 100_000_000, codec: "av1" });
  const edits = { codec: "h265" };
  const changes = editSettings(current, edits, videoPolicy(true, current, edits).toggle);
  assert.deepEqual(changes, { ...edits, maxWidth: null, maxHeight: null, fps: null, bitrateBps: null });
  const follow = videoPolicy(true, current, changes);
  assert.equal(follow.follow, true);
  assert.equal(follow.resetting, true);
  assert.deepEqual(editSettings(current, changes, follow.toggle), edits);
  const saved = fields({ codec: "h265" });
  saved.maxHeight.pending = true;
  const waiting = videoPolicy(true, saved, {});
  assert.equal(waiting.follow, true);
  assert.equal(waiting.resetting, false);
  assert.equal(waiting.pending, true);
  assert.equal(videoPolicy(true, fields({ codec: "h265" }), {}).pending, false);
});

test("partial overrides remain partial after cancelling a reset, and CLI-only limits block follow", () => {
  const current = fields({ fps: 60 });
  const reset = editSettings(current, {}, videoPolicy(true, current, {}).toggle);
  assert.deepEqual(reset, { fps: null });
  assert.deepEqual(editSettings(current, reset, videoPolicy(true, current, reset).toggle), {});
  const cli = fields();
  cli.fps = { ...cli.fps, source: "cli", effective: 90, overriddenByCli: false };
  const policy = videoPolicy(true, cli, {});
  assert.equal(policy.cli, true);
  assert.equal(policy.follow, false);
  assert.equal(policy.toggle, null);
});

test("host presets use Android's resolution, cadence and aggregate budget", () => {
  for (const [label, maxWidth, maxHeight, fps, mbps] of [
    ["流畅", 1280, 720, 60, 12],
    ["均衡", 1920, 1080, 60, 24],
    ["清晰", 2560, 1440, 60, 40],
    ["高刷", 1920, 1080, 120, 40],
    ["超清", 3840, 2160, 60, 80],
  ]) {
    const limits = { maxWidth, maxHeight, fps, bitrateBps: mbps * 1_000_000 };
    assert.deepEqual(VIDEO_PRESETS.find((p) => p.label === label)?.limits, limits);
    assert.equal(matchingPreset((key) => limits[key])?.label, label);
    limits.bitrateBps -= 1_000_000;
    assert.equal(matchingPreset((key) => limits[key]), undefined);
  }
});

test("diagnostics distinguish video ceiling, target, applied and measured rates", () => {
  const session = {
    peerFingerprint: "do-not-copy", remoteAddress: "private-address", deviceName: "private-name",
    videoCodec: "h265", videoWidth: 2560, videoHeight: 1440, videoFps: 60,
    bitrateTargetBps: 24_000_000, bitrateCeilingBps: 32_557_333, bitrateAppliedBps: 23_500_000,
    measuredBitrateKbps: 20_700, measuredEncodeFps: 59.8, bitrateReductionReason: "decode-queue",
  };
  const facts = Object.fromEntries(videoDetails(session));
  assert.equal(facts["编码画面"], "2560 × 1440");
  assert.equal(facts["视频格式"], "HEVC");
  assert.equal(facts["视频码率上限"], "32.6 Mbps");
  assert.equal(facts["目标码率"], "24 Mbps");
  assert.equal(facts["编码器已接受"], "23.5 Mbps");
  assert.equal(facts["实测视频码率"], "20.7 Mbps");
  assert.match(facts["最近降码率原因"], /解码队列/);
  assert.doesNotMatch(JSON.stringify(facts), /do-not-copy|private-/);
  session.bitrateReductionReason = "fec-frame-size";
  assert.match(Object.fromEntries(videoDetails(session))["最近降码率原因"], /纠错传输上限/);
  session.bitrateReductionReason = "encoder-rejected";
  assert.match(Object.fromEntries(videoDetails(session))["码率调整失败"], /编码器/);
});

test("no bitrate event differs from an old host without the field", () => {
  const legacy = { bitrateTargetBps: 800_000 };
  const details = Object.fromEntries(videoDetails(legacy));
  assert.equal(details["实测视频码率"], "—");
  assert.equal(details["目标码率"], "800 kbps");
  assert.equal(details["最近降码率原因"], "未上报");
  const current = { ...legacy, bitrateReductionReason: null };
  assert.equal(Object.fromEntries(videoDetails(current))["最近降码率原因"], "暂无");
});

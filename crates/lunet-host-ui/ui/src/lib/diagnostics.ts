import type { HostIssue, LogTail, ReadyInfo } from "../types/lunet-host-schema";

const DISPLAY_LIMIT = 200;

// A ready line includes the full pairing URI. Keep only diagnostic fields and warnings.
function startupSummary(line: string): string | null {
  const json = line.replace(/^startup failed /, "");
  if (!json.startsWith("{")) return null;
  let ready: Partial<ReadyInfo> & { error?: HostIssue };
  try {
    ready = JSON.parse(json);
  } catch {
    // The log can end in the middle of a write. Keep the text, with any URI removed below.
    return null;
  }
  if (json !== line && typeof ready.error?.message === "string") {
    return ["启动失败", ready.error.code, ready.error.message].filter(Boolean).join(" · ");
  }
  const mode = ready.mode;
  if (!("pairingUri" in ready) || !mode || ![mode.width, mode.height, mode.fps].every(Number.isFinite)) return null;
  const parts = ["主机就绪", ready.address, "画面上限 " + mode.width + "×" + mode.height, mode.fps + " fps"];
  const warnings = Array.isArray(ready.warnings) ? ready.warnings.map((w) =>
    typeof w?.message === "string" ? [w.code, w.message].filter(Boolean).join(" · ") : JSON.stringify(w)
  ) : [];
  return [parts.filter(Boolean).join(" · "), ...warnings].join("\n");
}

function diagnosticLine(raw: string): string {
  const line = raw.trim().replace(/^lunet-host: /, "");
  // The byte or line window can start inside a terminal QR, without its introduction.
  if (!line || /^[▀▄█\s]+$/u.test(line)) return "";
  if (/^(?:to pair, paste the pairing string|pairing string: lunet:\/\/pair\b|lunet:\/\/pair\?)/i.test(line)) return "";
  if (/^control (?:clients(?: page)?|stats|settings|quit|disconnect): ok,/.test(line)) return "";
  if (line.startsWith("other LAN addresses: ") && line.endsWith("; pick one with --advertise IP")) return "";

  return (startupSummary(line) ?? line)
    .replace(/lunet:\/\/pair\?[^\s"']*/gi, "[已隐藏配对串]")
    .replace(/^control approve-request: ok, .+$/, "已批准配对请求")
    .replace(/^control reject-request: ok, .+$/, "已拒绝配对请求")
    .replace(/^pairing request from "(.*)" \(sha256:[\da-f]{64}\); confirmation code .*$/i,
      (_, name: string) => "配对请求 · " + name + (line.endsWith("(auto-approved)") ? " · 自动批准" : ""))
    .replace(/^session from (.+) \(sha256:[\da-f]{64}\)$/i, "设备连接 · $1")
    .replace(/^session ended: /, "串流结束 · ")
    .replace(/^串流结束 · locally closed;/, "串流结束 · 本机断开;")
    .replace(/; video sent (\d+), audio sent (\d+), input actions (\d+)$/, " · 视频 $1 · 音频 $2 · 输入 $3")
    .replace(/^cannot publish the host window snapshot: (?:.*[\\/]ui-snapshot\.json: )?/, "主机状态更新失败 · ")
    .replace(/^encoder (.+\)), capture CaptureInfo \{.*\}$/, "编码器 · $1");
}

// Both the window and the copied report consume this same bounded list, oldest first.
export function diagnosticLog(source: LogTail | string): LogTail {
  let tail: LogTail;
  if (typeof source === "string") {
    const bytes = new TextEncoder().encode(source).length;
    tail = { lines: source.split(/\r?\n/), truncated: false, redactedLines: 0, fileBytes: bytes, windowBytes: bytes };
  } else {
    tail = source;
  }
  const entries: { message: string; count: number }[] = [];
  for (const raw of tail.lines) {
    const message = diagnosticLine(raw);
    if (!message) continue;
    const last = entries.at(-1);
    if (last?.message === message) last.count++;
    else entries.push({ message, count: 1 });
  }
  return {
    ...tail,
    lines: entries.slice(-DISPLAY_LIMIT).map(({ message, count }) =>
      count > 1 ? `${message}（${count} 次）` : message
    ),
    truncated: tail.truncated || entries.length > DISPLAY_LIMIT,
  };
}

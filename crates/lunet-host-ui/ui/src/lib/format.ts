import type { SessionLiveStats } from "../types/lunet-host-schema";

export function formatBps(bps: number): string {
  if (bps >= 1_000_000) return `${Math.round(bps / 100_000) / 10} Mbps`;
  if (bps >= 1000) return `${Math.round(bps / 1000)} kbps`;
  return `${bps} bps`;
}

export function formatKbps(kbps: number): string {
  return formatBps(kbps * 1000);
}

export function updateRouteLabel(host: string, index: number): string {
  switch (host) {
    case "raw.githubusercontent.com":
    case "github.com": return "海外线路优先";
    case "api.gitcode.com":
    case "gitcode.com": return "国内线路优先";
    default: return `优先使用线路 ${index + 1}`;
  }
}

const reductionReasons = new Map([
  ["network-loss", "网络丢包或拥塞"],
  ["network-delay", "网络延迟升高"],
  ["send-deadline", "主机发送超时"],
  ["fec-frame-size", "连续视频帧接近纠错传输上限"],
  ["receiver-loss", "接收端丢帧或迟到"],
  ["decode-fault", "接收端解码异常"],
  ["decode-queue", "接收端解码队列积压"],
  ["presentation-drop", "接收端显示丢帧"],
  ["encoder-rejected", "编码器拒绝调整码率"],
]);

export function videoCodecLabel(codec: string | null): string {
  switch (codec) {
    case "av1": return "AV1";
    case "h265": return "HEVC";
    case "h264": return "H.264";
    default: return "编码未知";
  }
}

// Also used by the copied report. Only include video facts, never device identity or addresses.
export function videoDetails(s: SessionLiveStats): [string, string][] {
  const reason = s.bitrateReductionReason;
  return [
    ["编码画面", s.videoWidth && s.videoHeight ? `${s.videoWidth} × ${s.videoHeight}` : "—"],
    ["视频格式", videoCodecLabel(s.videoCodec)],
    ["目标帧率", s.videoFps ? `${s.videoFps} fps` : "—"],
    ["实测帧率", s.measuredEncodeFps == null ? "—" : `${s.measuredEncodeFps.toFixed(1)} fps`],
    ["视频码率上限", s.bitrateCeilingBps == null ? "—" : formatBps(s.bitrateCeilingBps)],
    ["目标码率", formatBps(s.bitrateTargetBps)],
    ["编码器已接受", s.bitrateAppliedBps == null ? "—" : formatBps(s.bitrateAppliedBps)],
    ["实测视频码率", s.measuredBitrateKbps == null ? "—" : formatKbps(s.measuredBitrateKbps)],
    [reason === "encoder-rejected" ? "码率调整失败" : "最近降码率原因",
      reason ? reductionReasons.get(reason) ?? "未知原因" : reason === null ? "暂无" : "未上报"],
  ];
}

export function formatRtt(us: number): string {
  if (us >= 1000) return `${(us / 1000).toFixed(us >= 10_000 ? 0 : 1)} ms`;
  return `${us} µs`;
}

export function formatDuration(ms: number): string {
  const s = Math.floor(ms / 1000);
  const m = Math.floor(s / 60);
  const h = Math.floor(m / 60);
  if (h > 0) return `${h} 小时 ${m % 60} 分`;
  if (m > 0) return `${m} 分 ${s % 60} 秒`;
  return `${s} 秒`;
}

export function formatRelative(unixMs: number | null, now = Date.now()): string {
  if (unixMs == null) return "从未连接";
  const d = Math.max(0, now - unixMs);
  const min = Math.round(d / 60_000);
  if (min < 1) return "刚刚";
  if (min < 60) return `${min} 分钟前`;
  const hr = Math.round(min / 60);
  if (hr < 24) return `${hr} 小时前`;
  const day = Math.round(hr / 24);
  return `${day} 天前`;
}

export function shortFp(fp: string): string {
  const hex = fp.replace(/^sha256:/, "");
  return `sha256:${hex.slice(0, 8)}…${hex.slice(-6)}`;
}

export function groupCode(code: string): string[] {
  const raw = code.replace(/\s+/g, "").toUpperCase();
  const groups: string[] = [];
  for (let i = 0; i < raw.length; i += 4) groups.push(raw.slice(i, i + 4));
  return groups;
}

function pairingField(pairingUri: string | null, key: "a" | "n"): string | null {
  if (!pairingUri) return null;
  try {
    return new URL(pairingUri).searchParams.get(key);
  } catch {
    return null;
  }
}

export function advertiseHost(pairingUri: string | null): string {
  return pairingField(pairingUri, "a") || "—";
}

export function computerName(pairingUri: string | null): string {
  return pairingField(pairingUri, "n") || "这台电脑";
}

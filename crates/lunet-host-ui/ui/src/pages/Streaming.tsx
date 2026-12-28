import { useState } from "react";
import { ChevronDown, Pause, Play, Unplug } from "lucide-react";
import { formatBps, formatDuration, formatKbps, formatRtt, videoDetails } from "../lib/format";
import type { EncoderStatus, SessionLiveStats } from "../types/lunet-host-schema";

export function Streaming({ live, encoder, onDisconnect, busy }: {
  live: SessionLiveStats;
  encoder?: EncoderStatus | null;
  onDisconnect: () => void;
  busy: boolean;
}) {
  const [paused, setPaused] = useState<SessionLiveStats | null>(null);
  const s = paused ?? live;
  const recovery = s.receiverFecFramesRecoveredTotal;
  const fec = recovery != null ? `${recovery} 帧`
    : !s.fecParityPercent ? "未开启" : s.receiverFecReportNegotiated ? "等待报告" : "未协商报告";
  return (
    <section className="metrics">
      <div className="metric-grid">
        <div><span>帧率</span><b>{s.measuredEncodeFps?.toFixed(1) ?? "—"} fps</b></div>
        <div><span>视频码率</span><b>{s.measuredBitrateKbps == null ? "—" : formatKbps(s.measuredBitrateKbps)}</b></div>
        <div><span>网络往返</span><b>{formatRtt(s.rttUs)}</b></div>
      </div>
      <div className="stream-actions">
        <details>
          <summary>{paused ? "指标已暂停" : "串流详情"}<ChevronDown className="chevron" aria-hidden="true" /></summary>
          <div className="kv">
            {videoDetails(s).map(([label, value]) => <div key={label}><span>{label}</span><b>{value}</b></div>)}
            <div><span>总发送速率</span><b>{formatBps(s.transportSentBps)}</b></div>
            <div><span>串流时长</span><b>{formatDuration(s.sessionElapsedMs)}</b></div>
            <div><span>设备地址</span><b>{s.remoteAddress}</b></div>
            <div><span>最低往返</span><b>{formatRtt(s.minRttUs)}</b></div>
            <div><span>丢包率 / 累计丢包</span><b>{(s.lossPermille / 10).toFixed(1)}% / {s.lostPacketsTotal}</b></div>
            <div><span>累计丢帧 / 跳帧</span><b>{s.measuredDroppedFramesTotal ?? "—"} / {s.measuredSkippedFramesTotal ?? "—"}</b></div>
            <div><span>前向纠错</span><b>{s.fecParityPercent ? `${s.fecParityPercent}%` : "关闭"}</b></div>
            <div><span>手机恢复画面</span><b>{fec}</b></div>
            <div><span>协议版本</span><b>v{s.protocolVersion}</b></div>
            <div><span>主机编码器</span><b>{encoder ? `${encoder.hardware ? "硬件" : "软件"} · ${encoder.name.replace(/( Encoder)? MFT$/, "")}` : "—"}</b></div>
          </div>
          <p>{s.measuredWindowMs ? `帧率和码率为近 ${(s.measuredWindowMs / 1000).toFixed(1)} 秒的平均值。` : "暂无主机编码统计。"}往返时间仅包含传输耗时。</p>
          <button type="button" className="btn sm" onClick={() => setPaused(paused ? null : live)}>
            {paused ? <Play className="icon" /> : <Pause className="icon" />}{paused ? "继续更新" : "暂停更新"}
          </button>
        </details>
        <button type="button" disabled={busy} className="btn sm danger disconnect" onClick={onDisconnect}>
          <Unplug className="icon" />断开连接
        </button>
      </div>
    </section>
  );
}

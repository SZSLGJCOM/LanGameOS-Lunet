import { Copy } from "lucide-react";
import type { HostView } from "../host";
import type { LogTail } from "../types/lunet-host-schema";
import { formatBps, videoDetails } from "../lib/format";

export function Diagnostics({
  view,
  log,
  onCopy,
}: {
  view: HostView;
  log: LogTail | null;
  onCopy: () => void;
}) {
  const snap = view.host === "running" ? view.snapshot : null;
  const ready = snap?.ready;
  const status = snap?.status;
  const phase = view.host === "running" ? status?.phase ?? "starting" : view.host;
  return (
    <>
      <div className="head">
        <div>
          <h1>诊断与日志</h1>
          {log && log.lines.length > 0 && (
            <p title={`host.log ${formatBytes(log.fileBytes)}`}>
              最新在前{log.redactedLines ? ` · 已遮蔽 ${log.redactedLines} 行` : ""}
            </p>
          )}
        </div>
        <button className="btn sm" type="button" onClick={onCopy}><Copy className="icon" />复制诊断信息</button>
      </div>
      {status?.sessions.map((session) => (
        <details className="diag-details" key={session.peerFingerprint}>
          <summary>当前串流 · <bdi>{session.deviceName || "未命名设备"}</bdi></summary>
          <div className="kv">
            {videoDetails(session).map(([label, value]) => <div key={label}><span>{label}</span><b>{value}</b></div>)}
            <div><span>总发送速率</span><b>{formatBps(session.transportSentBps)}</b></div>
          </div>
          <p>视频码率上限已扣除声音和纠错预算。实测值随画面内容变化。</p>
        </details>
      ))}
      <details className="diag-details">
        <summary>主机信息与串流配置</summary>
        <div className="kv">
          <div><span>阶段</span><b>{phaseLabel(phase)}</b></div>
          <div><span>状态版本</span><b>{status?.version ?? "—"}</b></div>
          <div><span>监听</span><b>{ready?.address ?? "—"}</b></div>
          <div><span>发现端口</span><b>{ready?.discoveryPort ?? "不可用"}</b></div>
          <div><span>已信任设备</span><b>{snap?.trustedClients ?? (snap ? "无法读取" : "—")}</b></div>
          <div><span>编码器</span><b>{status?.encoder ? `${status.encoder.hardware ? "硬件" : "软件"}` : "无会话"}</b></div>
          <div><span>画面上限</span><b>{ready ? `${ready.mode.width}×${ready.mode.height} · ${ready.mode.fps} fps` : "—"}</b></div>
          {ready && <>
            <div><span>总码率上限</span><b>{formatBps(ready.mode.bitrateBps)}</b></div>
            <div><span>前向纠错</span><b>{ready.fecParityPercent ? `${ready.fecParityPercent}%` : "关闭"}</b></div>
            <div><span>串流声音</span><b>{ready.audioEnabled ? "开启" : "关闭"}</b></div>
            <div><span>虚拟手柄</span><b>{ready.gamepadAvailable ? "可用" : ready.gamepadUnavailableReason === "disabled-by-flag" ? "关闭" : "不可用"}</b></div>
          </>}
          <div><span>状态目录</span><b title={view.stateDir}>{dirName(view.stateDir)}</b></div>
        </div>
      </details>
      <section className="panel log" style={{ flex: 1 }}>
        {!log?.lines.length && <div className="faint">{log ? "暂无诊断记录" : "尚未读到日志"}</div>}
        {log?.lines.slice().reverse().map((line, i) => <div key={i}>{line}</div>)}
        {log?.truncated && <div className="faint">更早的日志已省略</div>}
      </section>
    </>
  );
}

function formatBytes(n: number): string {
  if (n >= 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  if (n >= 1024) return `${Math.round(n / 1024)} KB`;
  return `${n} B`;
}

function phaseLabel(phase: string): string {
  return ({ serving: "运行中", failed: "启动失败", stopped: "已停止", starting: "启动中", unresponsive: "无响应" } as Record<string, string>)[phase] ?? phase;
}

function dirName(path: string): string {
  return path.replace(/\\/g, "/").split("/").filter(Boolean).pop() ?? path;
}

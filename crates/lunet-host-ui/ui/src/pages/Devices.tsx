import { ChevronDown, Smartphone, Unlink } from "lucide-react";
import type { ClientView, HostStatusSnapshot, SessionLiveStats } from "../types/lunet-host-schema";
import { formatRelative, videoCodecLabel } from "../lib/format";
import { Streaming } from "./Streaming";

export type DeviceProps = {
  clients: ClientView[] | null;
  clientError: boolean;
  busy: boolean;
  onDisconnect: (fingerprint: string) => void;
  onRevoke: (fingerprint: string, name: string) => void;
};

export function Devices({ clients, clientError, status, busy, onRevoke, onDisconnect }:
  DeviceProps & { status?: HostStatusSnapshot }) {
  const serving = status?.phase === "serving";
  const sessions = serving ? status.sessions : [];
  const live = new Set(sessions.map((s) => s.peerFingerprint));

  function device(fingerprint: string, name: string, meta: string, session?: SessionLiveStats) {
    return (
      <div className="device" key={fingerprint}>
        <details>
          <summary>
            <span className={session ? "dev-ico active" : "dev-ico"}><Smartphone aria-hidden="true" /></span>
            <span className="sp">
              <bdi title={name}>{name || "未命名设备"}</bdi>
              <span className="meta">{meta}</span>
            </span>
            <ChevronDown className="chevron" aria-hidden="true" />
          </summary>
          <div className="device-info">
            <code>{fingerprint}</code>
            {serving && (
              <button className="btn sm danger" type="button" disabled={busy} onClick={() => onRevoke(fingerprint, name)}>
                <Unlink className="icon-sm" />取消配对
              </button>
            )}
          </div>
        </details>
        {session && <Streaming key={fingerprint} live={session} encoder={status?.encoder}
          busy={busy} onDisconnect={() => onDisconnect(fingerprint)} />}
      </div>
    );
  }

  return (
    <section className="device-list" aria-label="已配对设备">
      {sessions.length > 0 && status?.warnings.filter((issue) => issue.code === "encoder-fallback").map((issue) => (
        <div className="banner" key={issue.code}><div><b>当前使用软件编码</b><p>{issue.message}</p></div></div>
      ))}
      {sessions.map((s) => device(s.peerFingerprint, s.deviceName || "",
        `正在串流 · ${s.videoWidth && s.videoHeight ? s.videoWidth + " × " + s.videoHeight : "分辨率未知"} · ${videoCodecLabel(s.videoCodec)}`, s))}
      {clientError ? <p role="status">无法读取设备列表。{status ? "正在重试。" : "请查看诊断与日志。"}</p>
        : !clients ? !sessions.length && <p role="status">正在读取设备…</p>
        : !clients.length && !sessions.length ? <div className="empty">
          <Smartphone aria-hidden="true" />
          <p>{status ? "暂未配对设备" : "启动主机后可配对手机"}</p>
        </div>
        : clients.filter((c) => !live.has(c.fingerprint)).map((c) => device(c.fingerprint, c.name,
          c.deviceId == null ? "请在手机移除这台主机后重新配对"
          : c.lastConnectedUnixMs ? `上次连接 · ${formatRelative(c.lastConnectedUnixMs)}` : "尚未连接"))}
    </section>
  );
}

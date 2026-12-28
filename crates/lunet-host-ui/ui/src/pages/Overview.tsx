import { useEffect, useState } from "react";
import { ArrowLeft, Copy, Power, QrCode as Scan, Smartphone } from "lucide-react";
import type { HostView, PendingPairing } from "../host";
import type { HostIssue } from "../types/lunet-host-schema";
import { advertiseHost, computerName } from "../lib/format";
import { QrCode } from "../lib/qr";
import { Devices, type DeviceProps } from "./Devices";

const ERROR_HINT: Partial<Record<HostIssue["code"], string>> = {
  "port-in-use": "端口已被占用。请关闭占用它的应用，或在设置中更换端口。",
  "port-unavailable": "Windows 无法使用这个端口。请检查监听地址，或在设置中换一个端口。",
  "state-locked": "主机已在运行，请先退出再重试。",
  "capture-unavailable": "无法捕获画面。请解锁电脑，在本地桌面上重试。",
  "identity-unreadable": "无法读取主机身份。请使用创建这台主机的 Windows 账户登录后重试。",
  "trust-state-unreadable": "无法读取已配对设备。请检查主机文件夹的访问权限和信任文件。",
};

function PairingNotice({ requests, onReview }: {
  requests: PendingPairing[];
  onReview: (id: string) => void;
}) {
  return requests.map((request) => (
    <div className="banner request" key={request.requestId}>
      <Smartphone aria-hidden="true" />
      <div className="sp" role="status">
        <bdi>{request.clientName || "未命名设备"}</bdi>
        <span>{request.approved ? "已批准，等待手机确认" : "请求配对"}</span>
      </div>
      {!request.approved && (
        <button type="button" className="btn primary" onClick={() => onReview(request.requestId)}>核对请求</button>
      )}
    </div>
  ));
}

type OverviewProps = DeviceProps & {
  view: HostView;
  onStart: () => void;
  onStop: () => void;
  onCopy: () => void;
  onReview: (id: string) => void;
  onOpenSettings: () => void;
  onRetry: () => void;
  onCopyDiag: () => void;
  onDiagnostics: () => void;
};

export function Overview(props: OverviewProps) {
  const { view, onStart, onStop, busy } = props;
  const snap = view.host === "running" ? view.snapshot : null;
  const phase = snap?.status.phase;
  const stopped = view.host === "stopped";
  const online = phase === "serving";
  const uri = online ? snap?.pairingUri : null;
  const name = uri ? computerName(uri) : view.computerName || "这台电脑";
  const action = stopped ? "启动主机" : "停止主机";
  const state = stopped ? (busy ? "正在启动" : "主机已停止") : view.host === "unresponsive" ? "主机无响应"
    : online ? "主机运行中" : phase === "failed" ? "启动失败" : "正在启动";
  const tone = online ? "ok" : stopped ? "" : phase === "failed" ? "bad" : "warn";

  return (
    <>
      <div className="host-info">
        <button className={`power ${tone}`} type="button" title={action} aria-label={action}
          disabled={busy || phase === "starting"} onClick={stopped ? onStart : onStop}>
          <Power aria-hidden="true" />
        </button>
        <div className="identity">
          <h1 title={name}><bdi>{name}</bdi></h1>
          <div className="status" role="status" aria-label={state}>
            <span className={`dot ${tone}`} />
            {uri ? <bdi className="mono">{advertiseHost(uri)}</bdi> : state}
          </div>
        </div>
      </div>
      {view.host === "unresponsive" || (!stopped && !snap) ? (
        <div className="standby">
          <p>暂时读不到主机状态，恢复后会自动更新。</p>
          <button type="button" className="btn" onClick={props.onDiagnostics}>查看诊断与日志</button>
        </div>
      ) : (stopped || online || phase === "failed") && (
        <Connections {...props} />
      )}
    </>
  );
}

function Connections(props: OverviewProps) {
  const { view, clients, busy, onCopy, onReview, onOpenSettings, onRetry, onCopyDiag } = props;
  const snap = view.host === "running" ? view.snapshot : null;
  const status = snap?.status;
  const serving = snap?.status.phase === "serving";
  const pending = snap?.pendingPairings ?? [];
  const sessions = status?.sessions ?? [];
  const issue = status?.failure;
  const uri = snap?.pairingUri;
  const count = serving ? snap.trustedClients ?? clients?.length : clients?.length;
  const waiting = serving && !sessions.length && !!snap?.activeReceivers.length;
  const canPair = serving && !waiting && !pending.length && !sessions.length;
  const [pairing, setPairing] = useState(false);
  const showQr = canPair && uri && (pairing || count === 0);
  const showDevices = count !== 0 || sessions.length > 0 || !status || props.clientError;
  useEffect(() => {
    if (!canPair) setPairing(false);
  }, [canPair]);

  return (
    <>
      {status?.phase === "failed" && (
        <section className="failure" role="alert">
          <p>{issue && ERROR_HINT[issue.code] || "请检查主机设置后重试。"}</p>
          {issue && <details><summary>错误详情</summary><div className="os-msg">{issue.code}<br />{issue.message}</div></details>}
          <div className="actions">
            <button className="btn primary" type="button" onClick={onOpenSettings}>打开设置</button>
            <button className="btn" type="button" disabled={busy} onClick={onRetry}>重试启动</button>
            <button className="btn ghost sm" type="button" onClick={onCopyDiag}>复制诊断信息</button>
          </div>
        </section>
      )}
      {serving && <PairingNotice requests={pending} onReview={onReview} />}
      {waiting && <p role="status">{snap.activeReceivers.join("、")} 正在连接…</p>}
      {canPair && !uri && (
        <div className="banner">
          <div className="sp">找不到可用地址。请检查电脑的网络连接。</div>
          <button type="button" className="btn sm" onClick={onOpenSettings}>打开设置</button>
        </div>
      )}
      {showQr ? (
        <section className="pair-panel">
          {count !== 0 && (
            <button type="button" className="btn ghost sm pair-back" aria-label="返回设备" title="返回设备"
              onClick={() => setPairing(false)}>
              <ArrowLeft className="icon" />
            </button>
          )}
          {view.pairingQr && <QrCode qr={view.pairingQr} title={`${computerName(uri)} 的配对二维码`} />}
          <h2>{view.pairingQr ? "用手机 Lunet 扫码配对" : "在手机上粘贴配对信息"}</h2>
          <div className="pair-actions">
            <button type="button" className="btn sm" disabled={busy} onClick={onCopy}>
              <Copy className="icon" />复制配对信息
            </button>
            <details className="pair-details">
              <summary>手动配对</summary>
              <div className="os-msg">{uri}</div>
            </details>
          </div>
        </section>
      ) : showDevices && (
        <>
          <div className="section-title">
            <h2>已配对设备{count != null && <small>{count}</small>}</h2>
            {canPair && uri && (
              <button type="button" className="btn sm" onClick={() => setPairing(true)}>
                <Scan className="icon" />扫码配对
              </button>
            )}
          </div>
          <Devices {...props} status={status} />
        </>
      )}
    </>
  );
}

import { useEffect } from "react";
import { ShieldCheck, Smartphone } from "lucide-react";
import type { PendingPairing } from "../host";
import { groupCode, shortFp } from "../lib/format";

export function PairingApproval({
  request, busy, message, onApprove, onReject, onLater,
}: {
  request: PendingPairing | null;
  busy: boolean;
  message?: string;
  onApprove: () => void;
  onReject: () => void;
  onLater: () => void;
}) {
  useEffect(() => {
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy) onLater();
    };
    window.addEventListener("keydown", escape);
    return () => window.removeEventListener("keydown", escape);
  }, [busy, onLater]);

  if (!request) {
    return (
      <main className="standby">
        <h1>当前没有可核对的请求</h1>
        <p>请求可能已处理或过期。若手机仍未配对，请在手机上重新添加设备。</p>
        {message && <p className="err" role="alert">{message}</p>}
        <button className="btn primary" type="button" onClick={onLater}>关闭</button>
      </main>
    );
  }
  const valid = /^[0-9a-f]{32}$/i.test(request.code);
  return (
    <main className="approve" aria-busy={busy}>
      <div className="who">
        <div className="dev-ico"><Smartphone /></div>
        <div>
          <h1><bdi>{request.clientName || "未命名设备"}</bdi> 请求配对</h1>
          {request.clientFingerprint && <p>设备指纹 <bdi className="mono">{shortFp(request.clientFingerprint)}</bdi></p>}
        </div>
      </div>
      <div>
        <h2><ShieldCheck />核对手机上的 8 组核验码</h2>
        {valid ? (
          <div className="code-grid" dir="ltr">
            {groupCode(request.code).map((group, i) => <span key={i}>{group}</span>)}
          </div>
        ) : <p role="alert" className="err">核验码不完整。请拒绝请求，在手机上重新配对。</p>}
        <p>全部一致才可批准。配对后，这台手机可以连接并控制电脑。若非本人操作，请拒绝。</p>
      </div>
      {message && <p role="alert" className="err">{message}</p>}
      <div className="actions">
        <button className="btn danger" type="button" disabled={busy} onClick={onReject}>拒绝</button>
        <span className="sp" />
        <button className="btn" type="button" disabled={busy} onClick={onLater}>稍后处理</button>
        <button className="btn primary" type="button" disabled={busy || !valid} onClick={onApprove}>一致，批准配对</button>
      </div>
    </main>
  );
}

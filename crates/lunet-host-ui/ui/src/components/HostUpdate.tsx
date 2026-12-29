import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ArrowDownToLine } from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { updateRouteLabel } from "../lib/format";
import { Dialog } from "./Dialog";

interface Info {
  version: string;
  stable: string[];
  beta: string[];
  offlineDir: string;
  notice: string | null;
}

interface Check {
  id: string;
  version: string;
  size: number;
  notes: string;
  newer: boolean;
}

type Channel = "stable" | "beta";
type Preferences = { channel: Channel; source: string; automatic: boolean };
const key = "lunet.host.updates.v1";
const initial: Preferences = { channel: "stable", source: "auto", automatic: true };

function preferences(info: Info): Preferences {
  try {
    const saved = JSON.parse(localStorage.getItem(key) ?? "null");
    const channel = saved?.channel === "beta" && info.beta.length ? "beta" : "stable";
    const source = saved?.source;
    if (typeof source === "string" && (["auto", "offline"].includes(source)
      || source.startsWith("https://") || info[channel].some((_, i) => String(i) === source))) {
      return { channel, source, automatic: saved?.automatic !== false };
    }
  } catch {
    // Use the default when browser storage is unavailable or damaged.
  }
  return initial;
}

export function HostUpdate({ blocked }: { blocked: () => string | null }) {
  const [info, setInfo] = useState<Info>();
  const [prefs, setPrefs] = useState(initial);
  const [open, setOpen] = useState(false);
  const [check, setCheck] = useState<Check>();
  const [error, setError] = useState<string>();
  const [notice, setNotice] = useState<string>();
  const [bytes, setBytes] = useState(0);
  const [cancelling, setCancelling] = useState(false);
  const [address, setAddress] = useState("");
  const [phase, setPhase] = useState<"idle" | "checking" | "installing">("idle");
  const busy = useRef(false);
  const current = useRef(initial);
  const active = useRef(false);
  const installing = phase === "installing";
  const disabled = phase !== "idle";
  const custom = prefs.source === "custom" || prefs.source.startsWith("https://");
  const offline = prefs.source === "offline";

  const run = useCallback(async (selection: Preferences) => {
    if (busy.current) return;
    busy.current = true;
    setPhase("checking");
    setError(undefined);
    setCheck(undefined);
    try {
      const result = await invoke<Check>("update_check", {
        selection: { channel: selection.channel, source: selection.source },
      });
      setCheck(result);
    } catch (reason) {
      setError(String(reason));
    } finally {
      busy.current = false;
      setPhase("idle");
    }
  }, []);

  useEffect(() => {
    let stopped = false;
    const auto = () => {
      const p = current.current;
      if (!active.current && p.automatic && p.source !== "offline" && p.source !== "custom") void run(p);
    };
    let timer: number | undefined;
    void invoke<Info>("update_info").then((result) => {
      if (stopped) return;
      setInfo(result);
      if (result.notice) {
        setNotice(result.notice);
        setOpen(true);
        active.current = true;
      }
      current.current = preferences(result);
      setPrefs(current.current);
      if (current.current.source.startsWith("https://")) setAddress(current.current.source);
      if (result.stable.length) {
        auto();
        timer = window.setInterval(auto, 4 * 60 * 60 * 1000);
      }
    }).catch((e) => { if (!stopped) setError(String(e)); });
    const progress = listen<number>("update-progress", (e) => setBytes(e.payload));
    return () => {
      stopped = true;
      window.clearInterval(timer);
      void progress.then((off) => off(), () => {});
    };
  }, [run]);

  const change = (next: Preferences) => {
    if (next.channel !== prefs.channel || next.source !== prefs.source) setCheck(undefined);
    setError(undefined);
    current.current = next;
    setPrefs(next);
    try {
      localStorage.setItem(key, JSON.stringify(next));
    } catch {
      setError("无法保存更新偏好，本次选择仍然有效。");
    }
  };

  const checkNow = () => {
    if (!custom) return void run(prefs);
    const source = address.trim();
    try {
      const url = new URL(source);
      if (!source.startsWith("https://") || url.username || url.password || url.search || url.hash) {
        throw new Error();
      }
    } catch {
      setError("请使用 HTTPS 地址，去掉账号、密码以及 ? 或 # 开头的部分。");
      return;
    }
    const next = { ...prefs, source };
    change(next);
    void run(next);
  };

  const install = async () => {
    if (!check?.newer || busy.current) return;
    const reason = blocked();
    if (reason) {
      setError(reason);
      return;
    }
    setError(undefined);
    setBytes(0);
    setCancelling(false);
    busy.current = true;
    setPhase("installing");
    try {
      await invoke("update_install", { id: check.id });
    } catch (reason) {
      setError(String(reason));
      busy.current = false;
      setPhase("idle");
    }
  };

  const label = check?.newer ? "有新版 " + check.version : "检查更新";
  return <>
    <button className={check?.newer ? "update-trigger available" : "update-trigger"} type="button"
      aria-label={label} title={label} aria-haspopup="dialog"
      onClick={() => { active.current = true; setOpen(true); }}>
      <ArrowDownToLine aria-hidden="true" />
    </button>
    {open && createPortal(
      <Dialog title="电脑端更新" locked={installing}
        onCancel={() => { active.current = false; setOpen(false); setNotice(undefined); }}>
        {notice && <p role="alert" className="err">{notice}</p>}
        {info && <p>当前版本 {info.version}</p>}
        {info && !info.stable.length && <p>此版本不支持在线更新，请从原下载渠道获取新版。</p>}
        {info && info.stable.length > 0 && <>
          <div className="actions update-options">
            {info.beta.length > 0 && <select aria-label="更新通道" disabled={disabled} value={prefs.channel}
              onChange={(e) => change({ ...prefs, channel: e.target.value as Channel, source: "auto" })}>
              <option value="stable">稳定版</option>
              <option value="beta">测试版</option>
            </select>}
            <select aria-label="更新方式" disabled={disabled} value={custom ? "custom" : prefs.source}
              onChange={(e) => change({ ...prefs, source: e.target.value })}>
              <option value="auto">自动选择线路</option>
              {info[prefs.channel].map((host, i) => <option value={i} key={i}>{updateRouteLabel(host, i)}</option>)}
              <option value="custom">自定义地址</option>
              <option value="offline">本地离线包</option>
            </select>
          </div>
          {custom && <input className="field-input update-address" type="url" aria-label="更新清单地址"
            placeholder="更新清单的 HTTPS 地址" disabled={disabled}
            value={address}
            onChange={(e) => { setAddress(e.target.value); change({ ...prefs, source: "custom" }); }} />}
          {offline ? <p>请把更新清单和对应的 ZIP 安装包放到 {info.offlineDir}，保留原文件名。</p> :
            <label className="actions">
              <input type="checkbox" disabled={disabled} checked={prefs.automatic}
                onChange={(e) => change({ ...prefs, automatic: e.target.checked })} />
              启动时自动检查，此后每 4 小时检查一次
            </label>}
          {check && <div className="panel update-details" role="status">
            <strong>{check.newer ? `可更新至 ${check.version} · ${(check.size / 1048576).toFixed(1)} MiB` : "当前版本已是最新"}</strong>
            {check.newer && check.notes && <p>{check.notes}</p>}
          </div>}
          {check?.newer && <p>请先保存设置并结束串流。安装后电脑端会重启，已开启的主机会自动恢复。</p>}
          {installing && check && <div role="status">
            {!offline && <progress className="update-progress" aria-label="下载进度" max={check.size} value={bytes} />}
            <p>{cancelling ? "正在取消…" : offline || bytes >= check.size ? "正在校验安装包…" : "正在下载 " + Math.floor(bytes / check.size * 100) + "%"}</p>
          </div>}
        </>}
        {error && <p className="err" role="alert">{error}</p>}
        {info && info.stable.length > 0 && <div className="actions">
          {installing && !offline && check && bytes < check.size ? <button type="button" className="btn" disabled={cancelling}
            onClick={() => {
              setCancelling(true);
              void invoke("update_cancel").catch((e) => { setError(String(e)); setCancelling(false); });
            }}>取消下载</button> : <button type="button" className="btn" disabled={disabled || (custom && !address.trim())} onClick={checkNow}>
            {phase === "checking" ? "正在检查…" : offline ? "检查离线包" : "检查更新"}
          </button>}
          {check?.newer && <button className="btn primary" type="button" disabled={disabled}
            onClick={() => void install()}>{offline ? "安装并重启" : "下载并安装"}</button>}
        </div>}
      </Dialog>, document.body)}
  </>;
}

import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Dialog } from "./components/Dialog";
import { WindowBar } from "./components/WindowBar";
import { AppShell, type NavId } from "./components/AppShell";
import { Overview } from "./pages/Overview";
import { Settings } from "./pages/Settings";
import { Diagnostics } from "./pages/Diagnostics";
import { PairingApproval } from "./pages/PairingApproval";
import * as host from "./host";
import type { HostView } from "./host";
import type { ClientView, LogTail } from "./types/lunet-host-schema";
import type { AutostartMigration } from "./types/settings-edit-api";
import { resultMessage } from "./host";
import { diagnosticLog } from "./lib/diagnostics";
import { videoDetails } from "./lib/format";
import { errorsAfterEdit, refreshForm, settingsForm, settingsValues } from "./lib/settings";

type Confirmation = {
  title: string;
  detail: string;
  action: string;
  confirm: () => void;
};

// The tray and CLI can still request "devices". Its list now lives on the main page.
function pageId(page: string | null): NavId | null {
  if (page === "devices") return "overview";
  return page === "overview" || page === "settings" || page === "diagnostics" ? page : null;
}

function pageFromQuery(): NavId {
  return pageId(new URLSearchParams(location.search).get("page")) ?? "overview";
}

function approvalIdFromQuery(): string | null {
  return new URLSearchParams(location.search).get("request");
}

export function App({ surface }: { surface: "main" | "approval" }) {
  const [view, setView] = useState<HostView | null>(null);
  const [nav, setNav] = useState<NavId>(pageFromQuery);
  const [clients, setClients] = useState<ClientView[] | null>(null);
  const [clientError, setClientError] = useState(false);
  const [form, setForm] = useState(() => settingsForm(null));
  const [settingsIssue, setSettingsIssue] = useState(false);
  const settingsRead = useRef(0);
  const [migration, setMigration] = useState<AutostartMigration | null>(null);
  const [log, setLog] = useState<LogTail | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const [toast, setToast] = useState<{ text: string; error: boolean } | null>(null);

  const notify = useCallback((text: string, error = true) => {
    setToast({ text, error });
  }, []);

  useEffect(() => {
    if (!toast || toast.error) return;
    const timer = window.setTimeout(() => setToast(null), 2200);
    return () => window.clearTimeout(timer);
  }, [toast]);

  useEffect(() => {
    setToast((current) => current?.error ? current : null);
  }, [nav]);

  const refreshSettings = useCallback(async () => {
    const request = ++settingsRead.current;
    setSettingsIssue(false);
    try {
      const result = await host.settingsGet();
      if (request !== settingsRead.current) return;
      if (result.ok && Array.isArray(result.value?.fields)) {
        setForm((current) => refreshForm(current, result.value));
      } else {
        setSettingsIssue(true);
      }
    } catch {
      if (request === settingsRead.current) setSettingsIssue(true);
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    const apply = (next: HostView) => {
      if (!cancelled) setView(next);
    };
    const unlisten = host.onSnapshot(apply);
    // The first event can arrive before the initial IPC read returns.
    unlisten.then(() => host.snapshotGet()).then((initial) => {
      if (!cancelled) setView((current) => current ?? initial);
    }).catch((error) => {
      if (!cancelled) notify(String(error));
    });
    const navListen = host.onNavigate((page) => {
      const id = pageId(page);
      if (id) setNav(id);
    });
    return () => {
      cancelled = true;
      void unlisten.then((stop) => stop(), () => {});
      void navListen.then((stop) => stop(), () => {});
    };
  }, [notify]);

  const snapshot = view?.host === "running" ? view.snapshot : null;
  const phase = view?.host === "running" ? snapshot?.status.phase ?? "starting" : view?.host;
  const pending = snapshot?.pendingPairings ?? [];
  const sessions = snapshot?.status.sessions ?? [];
  const page = surface === "main" && view ? nav : null;

  useEffect(() => {
    const offline = view?.host === "stopped";
    if (page !== "overview" || (!offline && phase !== "serving" && phase !== "failed")) {
      setClients(null);
      setClientError(false);
      return;
    }
    if (phase === "serving" && snapshot?.trustedClients === 0) {
      setClients([]);
      setClientError(false);
      return;
    }
    let cancelled = false;
    let timer: number;
    async function refresh() {
      try {
        const result = await host.clientsList();
        if (cancelled) return;
        setClients(result.clients);
        setClientError(false);
      } catch {
        if (cancelled) return;
        setClientError(true);
      }
      if (!offline) timer = window.setTimeout(refresh, 3000);
    }
    void refresh();
    return () => { cancelled = true; window.clearTimeout(timer); };
  }, [page, phase, view?.host, snapshot?.trustedClients, sessions.length]);

  useEffect(() => {
    if (page !== "settings" || view?.host === "unresponsive") return;
    void refreshSettings();
    return () => { settingsRead.current++; };
  }, [page, phase, view?.host, refreshSettings]);

  useEffect(() => {
    if (page !== "diagnostics") return;
    // Media statistics update more often than the log. Only keep one log read in flight.
    let cancelled = false;
    let timer: number;
    async function readLog() {
      try {
        const result = await host.diagTailLog(2000);
        const value = result.value;
        if (!cancelled) {
          setLog(typeof value === "string" || (result.ok && value && Array.isArray(value.lines)) ? diagnosticLog(value) : null);
        }
      } catch {
        if (!cancelled) setLog(null);
      }
      if (!cancelled) timer = window.setTimeout(readLog, 3000);
    }
    void readLog();
    return () => { cancelled = true; window.clearTimeout(timer); };
  }, [page]);

  const run = useCallback(async <T extends host.CommandResult | void>(
    action: () => Promise<T>,
    okText?: string,
    onFailure?: (result: T) => void,
  ) => {
    setBusy(true);
    try {
      const result = await action();
      if (result && !result.ok) {
        if (onFailure) onFailure(result);
        else notify(resultMessage(result));
        return result;
      }
      if (okText) notify(okText, false);
      return result;
    } catch (error) {
      notify(String(error));
      return null;
    } finally {
      setBusy(false);
    }
  }, [notify]);

  const review = (id: string) => void host.windowOpenApproval(id).catch((error) => notify(String(error)));
  const disconnect = (fingerprint: string) => setConfirmation({
    title: "断开当前串流？",
    detail: "这台设备会保留配对，稍后可以重新连接。",
    action: "断开连接",
    confirm: () => void run(() => host.sessionDisconnect(fingerprint), "已请求断开连接"),
  });

  const copyDiag = useCallback(async () => {
    const text = [
      `host=${view?.host ?? ""}`,
      `phase=${phase}`,
      snapshot?.status.failure ? `failure=${snapshot.status.failure.code}` : "",
      ...(snapshot?.status.sessions.map((session, index) =>
        `串流 ${index + 1} · ${videoDetails(session).map(([label, value]) => `${label}=${value}`).join(" · ")}`
      ) ?? []),
      ...(log?.lines ?? []),
    ].filter(Boolean).join("\n");
    try {
      await navigator.clipboard.writeText(text);
      notify("已复制诊断信息", false);
    } catch {
      notify("无法写入剪贴板，请从诊断页手动复制日志");
    }
  }, [view?.host, phase, snapshot, log, notify]);

  if (!view) {
    return (
      <div className="aux-window">
        <WindowBar approval={surface === "approval"} />
        <div className="standby" role="status">{toast ? <>
          <p>无法读取主机状态。{toast.text}</p>
          <button className="btn" onClick={() => location.reload()}>重新加载</button>
        </> : "正在连接主机…"}</div>
      </div>
    );
  }
  if (surface === "approval") {
    return <ApprovalApp view={view} requestId={approvalIdFromQuery()} />;
  }

  return (
    <>
      <AppShell
        nav={nav}
        badge={pending.filter((item) => !item.approved).length}
        onNavigate={setNav}
        busy={busy}
        updateBlocked={() => {
          if (busy) return "请等待当前操作结束。";
          if (Object.keys(form.draft).length) return "请先在「设置」中保存或放弃修改。";
          if (view.host === "unresponsive") return "无法确认主机状态，请稍后重试。";
          if (pending.length || sessions.length || snapshot?.activeReceivers.length) return "请先结束串流和配对。";
          return null;
        }}
      >
        {nav === "overview" && (
          <Overview
            view={view}
            busy={busy}
            clients={clients}
            clientError={clientError}
            onReview={review}
            onStart={() => void run(host.hostStart)}
            onStop={() => setConfirmation({
              title: sessions.length ? "停止主机并断开所有串流？" : "停止主机？",
              detail: "已配对的设备可以在主机重启后重新连接。",
              action: "停止主机",
              confirm: () => void run(host.hostStop),
            })}
            onDiagnostics={() => setNav("diagnostics")}
            onCopy={() => void run(host.pairingCopy, "已复制配对信息")}
            onOpenSettings={() => setNav("settings")}
            onRetry={() => void run(host.hostRestart)}
            onCopyDiag={() => void copyDiag()}
            onDisconnect={disconnect}
            onRevoke={(fingerprint, name) => setConfirmation({
              title: `取消与「${name || "未命名设备"}」的配对？`,
              detail: "当前连接会断开。再次配对前，请在手机的主机详情中移除这台电脑。",
              action: "取消配对",
              confirm: () => void run(() => host.deviceRevoke(fingerprint), "已取消配对"),
            })}
          />
        )}
        {nav === "settings" && (
          <Settings
            form={form}
            unavailable={view.host === "unresponsive"}
            loadFailed={settingsIssue}
            onRetry={refreshSettings}
            onDiagnostics={() => setNav("diagnostics")}
            sessions={sessions}
            busy={busy}
            onChangeAutostart={(enabled) => void run(() => host.autostartSet(enabled), enabled ? "已打开登录自启动" : "已关闭登录自启动").then(() => refreshSettings())}
            onOpenFolder={() => void host.folderOpen().catch(() => notify("无法打开主机文件夹。"))}
            onEdit={(changes, draft) => setForm((current) => ({
              ...current, draft, errors: errorsAfterEdit(current.errors, changes),
            }))}
            onSave={() => {
              const { view, draft } = form;
              if (!view) return;
              settingsRead.current++;
              void run(async () => {
                const command = await host.settingsSet(view.revision, settingsValues(draft));
                if (!command.ok) return command;
                const body = command.value;
                setForm(settingsForm(body.view));
                notify(body.overriddenByCli?.length ? "已保存，部分设置仍受启动参数限制。"
                  : body.restartRequired?.length ? "已保存。重启主机后生效。"
                  : body.nextSession?.length ? "已保存。下次连接生效。" : "已保存", false);
                return command;
              }, undefined, (command) => {
                if (command.ok || typeof command.value === "string") {
                  notify(resultMessage(command));
                  return;
                }
                const { errors } = command.value;
                setForm((current) => ({ ...current, errors }));
              });
            }}
            onDiscard={() => {
              setForm(settingsForm(form.view));
              setToast(null);
              void refreshSettings();
            }}
            onPreviewMigrate={() => {
              void run(() => host.settingsMigrate("preview")).then((result) => {
                if (result?.ok) {
                  setMigration(result.value as AutostartMigration);
                }
              });
            }}
            onApplyMigrate={() => {
              if (!migration) return;
              void run(() => host.settingsMigrate("apply", migration.revision, migration.runValueSha256), "迁移完成").then((result) => {
                if (result?.ok) {
                  setMigration(null);
                  void refreshSettings();
                }
              });
            }}
            onCancelMigrate={() => setMigration(null)}
            migration={migration}
          />
        )}
        {nav === "diagnostics" && (
          <Diagnostics view={view} log={log} onCopy={() => void copyDiag()} />
        )}
      </AppShell>
      {confirmation && (
        <Dialog title={confirmation.title} onCancel={() => setConfirmation(null)}>
          <p>{confirmation.detail}</p>
          <div className="actions">
            <button className="btn" type="button" onClick={() => setConfirmation(null)}>取消</button>
            <button className="btn danger" type="button" disabled={busy} onClick={() => {
              setConfirmation(null);
              confirmation.confirm();
            }}>{confirmation.action}</button>
          </div>
        </Dialog>
      )}
      <div role="status">
        {toast && <div className="toast">{toast.text}
          {toast.error && <button className="btn sm" type="button" onClick={() => setToast(null)}>关闭</button>}
        </div>}
      </div>
    </>
  );
}

function ApprovalApp({ view, requestId }: { view: HostView; requestId: string | null }) {
  const [message, setMessage] = useState<string | undefined>();
  const [busy, setBusy] = useState(false);
  const request = view.host === "running" && view.snapshot?.status.phase === "serving"
    ? view.snapshot.pendingPairings.find((item) => item.requestId === requestId && !item.approved) ?? null
    : null;
  const close = () => void getCurrentWindow().close().catch((error) => setMessage(String(error)));

  const decide = async (ok: boolean) => {
    if (!request || !requestId || busy) return;
    setBusy(true);
    try {
      const result = ok ? await host.pairingApprove(requestId) : await host.pairingReject(requestId);
      if (!result.ok) {
        setMessage(resultMessage(result));
        return;
      }
      close();
    } catch (error) {
      setMessage(String(error));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="aux-window">
      <WindowBar approval busy={busy} />
      <PairingApproval
        request={request}
        busy={busy}
        message={message}
        onApprove={() => void decide(true)}
        onReject={() => void decide(false)}
        onLater={close}
      />
    </div>
  );
}

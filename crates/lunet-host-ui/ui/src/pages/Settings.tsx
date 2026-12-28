import { useMemo, useState, type ReactNode } from "react";
import {
  Power, Link2, Radar, FolderOpen, Shield, Monitor, Gauge, Cpu, AudioLines, Gamepad2, VolumeX, Smartphone,
} from "lucide-react";
import { Dialog } from "../components/Dialog";
import { SteamGames } from "../components/SteamGames";
import {
  bitrateDraft, bitrateMbps, displayChoices, editableValue, editSettings, fpsSelection,
  matchingPreset, settingErrorText, settingSection, videoPolicy,
  SETTING_LABELS, VIDEO_PRESETS, type SettingsForm,
} from "../lib/settings";
import type { SessionLiveStats } from "../types/lunet-host-schema";
import type { AutostartMigration, EditableSettings, SettingField, SettingKey, SettingsError } from "../types/settings-edit-api";

type ToggleKey = { [K in SettingKey]: EditableSettings[K] extends boolean ? K : never }[SettingKey];

const SECTIONS = [
  { id: "video", icon: Monitor, label: "画面与编码" },
  { id: "controls", icon: Gamepad2, label: "声音与控制" },
  { id: "network", icon: Radar, label: "启动与网络" },
] as const;

const FPS_PRESETS = [15, 30, 60, 90, 120, 144, 240];
const OPTIONS = {
  encoder: [["auto", "自动"], ["hardware", "硬件"], ["software", "软件"]],
  encoderQuality: [["latency", "低延迟"], ["balanced", "均衡"], ["quality", "高画质"]],
  codec: [["auto", "自动"], ["h264", "H.264"], ["h265", "HEVC"], ["av1", "AV1"]],
  display: displayChoices().options,
} as const;

export function Settings({
  form,
  unavailable,
  loadFailed,
  onRetry,
  onDiagnostics,
  sessions,
  busy,
  onChangeAutostart,
  onOpenFolder,
  onEdit,
  onSave,
  onDiscard,
  onPreviewMigrate,
  onApplyMigrate,
  onCancelMigrate,
  migration,
}: {
  form: SettingsForm;
  unavailable: boolean;
  loadFailed: boolean;
  onRetry: () => void;
  onDiagnostics: () => void;
  sessions: SessionLiveStats[];
  busy?: boolean;
  onChangeAutostart: (enabled: boolean) => void;
  onOpenFolder: () => void;
  onEdit: (changes: SettingsForm["draft"], draft: SettingsForm["draft"]) => void;
  onSave: () => void;
  onDiscard: () => void;
  onPreviewMigrate: () => void;
  onApplyMigrate: () => void;
  onCancelMigrate: () => void;
  migration: AutostartMigration | null;
}) {
  const [section, setSection] = useState<(typeof SECTIONS)[number]["id"]>("video");
  const [steamOpen, setSteamOpen] = useState(false);
  const { view, draft, errors } = form;

  const byKey = useMemo(() => Object.fromEntries((view?.fields ?? []).map((f) => [f.key, f])), [view]);
  const errOf = (key: string) => errors.find((e) => e.key === key);
  const valueOf = (key: string) => (key in draft ? draft[key] : editableValue(byKey[key]));
  const preset = matchingPreset(valueOf);
  const dirty = Object.keys(draft).length > 0;
  const readOnly = view?.mode === "read-only";

  const setFields = (changes: SettingsForm["draft"]) => onEdit(changes, editSettings(byKey, draft, changes));
  const setField = (key: SettingKey, value: unknown) => setFields({ [key]: value });

  function toggle(key: ToggleKey, icon: ReactNode, hint: string) {
    const checked = Boolean(valueOf(key));
    return (
      <SetRow icon={icon} title={SETTING_LABELS[key]} field={byKey[key]} error={errOf(key)} hint={hint}>
        <button type="button" name={key} role="switch" aria-label={SETTING_LABELS[key]} aria-checked={checked}
          className="toggle" aria-invalid={!!errOf(key)} disabled={busy || readOnly}
          onClick={() => setField(key, !checked)} />
      </SetRow>
    );
  }

  function choices(key: keyof typeof OPTIONS, icon: ReactNode) {
    const selected = valueOf(key);
    const display = key === "display" ? displayChoices(byKey.display) : null;
    return (
      <SetRow icon={icon} title={SETTING_LABELS[key]} field={byKey[key]} error={errOf(key)}
        hint={display?.name && `指定屏幕为${display.name}`}>
        <span className="seg" role="group" aria-label={SETTING_LABELS[key]}>
          {(display?.options ?? OPTIONS[key]).map(([value, label]) => (
            <button type="button" key={value} name={key} disabled={busy || readOnly} aria-pressed={selected === value}
              aria-invalid={!!errOf(key)} onClick={() => setField(key, value)}>{label}</button>
          ))}
        </span>
      </SetRow>
    );
  }

  const restartCount = (view?.fields ?? []).filter((f) => f.pending && f.effect === "restart").length;
  const nextSession = (view?.fields ?? []).filter((f) => f.pending && f.effect === "next-session").length;
  const cliCount = (view?.fields ?? []).filter((f) => f.source === "cli").length;
  const conflict = errors.some((error) => error.code === "revision-conflict");
  const writeFailed = errors.some((error) => error.code === "write-failed");
  const invalid = errors.some((error) => error.code !== "write-failed" && error.code !== "state-in-use");
  const canSave = !readOnly && dirty && !invalid && !busy;
  const firstKey = errors[0]?.key;

  function showError(key: SettingKey) {
    setSection(settingSection(key));
    requestAnimationFrame(() => {
      const field = document.querySelector<HTMLElement>(`.set-list [name="${key}"]`);
      field?.focus();
      field?.scrollIntoView({ block: "center" });
    });
  }

  if (unavailable || loadFailed) {
    return (
      <section className="standby">
        <p role="alert">{unavailable ? "主机没有响应，连接恢复后会重新读取设置。" : "无法读取主机设置。"}</p>
        <button type="button" className="btn" onClick={unavailable ? onDiagnostics : onRetry}>
          {unavailable ? "查看诊断" : "重试"}
        </button>
      </section>
    );
  }
  if (!view) return <p role="status" className="muted">正在读取设置…</p>;

  const video = videoPolicy(view.supportsReceiverQuality === true, byKey, draft);
  const { value: fps, hint: fpsHint } = fpsSelection(byKey.fps, draft, view.warnings);
  const videoHint = !view.supportsReceiverQuality ? "此版本主机使用固定上限。更新主机后可跟随手机。"
    : video.cli ? "启动参数限制了画质。移除相关参数并重启主机后可跟随手机。"
    : video.resetting ? "保存后将清除手动上限，重启主机后跟随手机。"
    : video.follow ? "在手机上调节分辨率、帧率和码率。"
    : "开启后将移除以下画质上限。";

  return (
    <>
      <div className="head settings-head">
        <h1>设置</h1>
        {!invalid && restartCount + nextSession > 0 && (
          <span className="chip warn">
            {restartCount ? `${restartCount} 项需重启` : ""}
            {restartCount && nextSession ? " · " : ""}
            {nextSession ? `${nextSession} 项下次连接生效` : ""}
          </span>
        )}
      </div>

      {readOnly && (
        <div className="banner bad">
          <span className="dot bad" />
          <div>
            <b>设置当前为只读</b>
            <p>{view.warnings.map((w) => w.message).join(" ") || "请先处理 settings.json 的问题后再改。"}</p>
          </div>
        </div>
      )}

      {cliCount > 0 && (
        <div className="banner">
          <span className="dot warn" />
          <div>
            <b>有 {cliCount} 项被启动参数覆盖</b>
            <p>仍可编辑并保存这些设置。移除对应的启动参数并重启主机后生效。</p>
          </div>
          <span className="sp" />
          {view.autostartMigration?.needed && <button className="btn sm" type="button" disabled={busy || dirty || readOnly}
            title={dirty ? "请先保存或放弃修改" : undefined} onClick={onPreviewMigrate}>预览迁移…</button>}
        </div>
      )}

      <div className="settings-body">
        <div className="settings-nav" role="group" aria-label="设置分类">
          {SECTIONS.map(({ id, icon: Icon, label }) => (
            <button key={id} id={`group-${id}`} type="button" aria-pressed={section === id} onClick={() => setSection(id)}>
              <Icon aria-hidden="true" />{label}
            </button>
          ))}
        </div>
        <section className="set-list" key={section} aria-labelledby={`group-${section}`}>
          {section === "video" && <>
            <SetRow icon={<Smartphone />} title="画质跟随手机" hint={videoHint}
              mark={video.pending ? <span className="chip warn">重启主机后生效</span> : undefined}>
              <button type="button" role="switch" aria-label="画质跟随手机" aria-checked={video.follow}
                className="toggle" disabled={busy || readOnly || !video.toggle}
                onClick={() => video.toggle && setFields(video.toggle)} />
            </SetRow>
            {sessions.map((s) => s.videoWidth && s.videoHeight ? (
              <p key={s.peerFingerprint} className="stream-mode">
                正在编码 {s.videoWidth} × {s.videoHeight}{s.videoFps ? ` · 目标 ${s.videoFps} fps` : ""}
              </p>
            ) : null)}
            {!video.follow && <>
              <div className="video-presets">
                <div className="seg" role="group" aria-label="主机画质预设">
                  {VIDEO_PRESETS.map(({ label, limits }) => (
                    <button type="button" key={label} disabled={busy || readOnly}
                      title={`${limits.maxHeight}p · ${limits.fps} fps · ${limits.bitrateBps / 1_000_000} Mbps`}
                      aria-pressed={preset?.label === label}
                      onClick={() => setFields(limits)}>{label}</button>
                  ))}
                </div>
                <p>{preset ? "主机上限" : "自定义上限"} · 保存并重启主机后生效</p>
              </div>
              <SetRow icon={<Monitor />} field={byKey.maxHeight?.source === "cli" || byKey.maxHeight?.pending ? byKey.maxHeight : byKey.maxWidth}
                error={errOf("maxWidth") ?? errOf("maxHeight")} title="最大分辨率">
                <span className="input">
                  <input name="maxWidth" aria-label={SETTING_LABELS.maxWidth} aria-invalid={!!errOf("maxWidth")} disabled={busy || readOnly}
                    className="field-input" value={String(valueOf("maxWidth") ?? "")}
                    onChange={(e) => setField("maxWidth", numberOrRaw(e.target.value))} />
                  ×
                  <input name="maxHeight" aria-label={SETTING_LABELS.maxHeight} aria-invalid={!!errOf("maxHeight")} disabled={busy || readOnly}
                    className="field-input" value={String(valueOf("maxHeight") ?? "")}
                    onChange={(e) => setField("maxHeight", numberOrRaw(e.target.value))} />
                </span>
              </SetRow>
              <SetRow icon={<Gauge />} field={byKey.fps} error={errOf("fps")} title={SETTING_LABELS.fps} hint={fpsHint}>
                <select name="fps" aria-label={SETTING_LABELS.fps} aria-invalid={!!errOf("fps")} className="field-input" disabled={busy || readOnly}
                  value={fps} onChange={(e) => setField("fps", Number(e.target.value))}>
                  {!FPS_PRESETS.includes(fps) && <option value={fps} disabled={fps < 15 || fps > 240}>{fps} fps</option>}
                  {FPS_PRESETS.map((n) => <option key={n} value={n}>{n} fps</option>)}
                </select>
              </SetRow>
              <SetRow icon={<Gauge />} field={byKey.bitrateBps} error={errOf("bitrateBps")} title={SETTING_LABELS.bitrateBps} hint="含声音和纠错">
                <span className="input">
                  <input name="bitrateBps" aria-label="总码率上限（Mbps）" aria-invalid={!!errOf("bitrateBps")} disabled={busy || readOnly}
                    className="field-input" value={bitrateMbps(valueOf("bitrateBps"))}
                    onChange={(e) => setField("bitrateBps", bitrateDraft(e.target.value))} />
                  Mbps
                </span>
              </SetRow>
            </>}
            {byKey.encoderQuality && choices("encoderQuality", <Cpu />)}
            {choices("encoder", <Cpu />)}
            {choices("codec", <Cpu />)}
            {toggle("hdr", <Monitor />, "需要 HEVC 或 AV1 编码和 HDR 屏幕")}
            {choices("display", <Monitor />)}
            {toggle("matchClientMode", <Monitor />, "串流结束时还原电脑的显示设置")}
          </>}
          {section === "controls" && <>
            {toggle("audio", <AudioLines />, "将电脑播放的声音传到手机")}
            {toggle("renderSilence", <VolumeX />, valueOf("audio") ? "电脑没有声音时仍持续采集音频" : "开启串流声音后生效")}
            {toggle("gamepad", <Gamepad2 />, "需在电脑上安装 ViGEmBus")}
            {toggle("clipboard", <Shield />, "下次连接时允许已配对设备读写电脑剪贴板中的文本")}
            <SetRow icon={<Gamepad2 />} title="Steam 游戏启动" hint="选择已配对设备可请求启动的游戏">
              <button type="button" className="btn sm" disabled={busy || readOnly}
                onClick={() => setSteamOpen(true)}>管理游戏</button>
            </SetRow>
          </>}
          {section === "network" && <>
            <SetRow icon={<Power />} title="登录时自动启动" hint="登录 Windows 时在后台启动主机"
              mark={<span className="chip ok">即时生效</span>}>
              <button type="button" role="switch" aria-checked={view.autostartDetails.enabled} disabled={busy}
                className="toggle" aria-label="登录时自动启动" onClick={() => onChangeAutostart(!view.autostartDetails.enabled)} />
            </SetRow>
            <SetRow icon={<Link2 />} field={byKey.bind} error={errOf("bind")} title={SETTING_LABELS.bind}>
              <input name="bind" aria-label={SETTING_LABELS.bind} aria-invalid={!!errOf("bind")} disabled={busy || readOnly}
                className="field-input" value={String(valueOf("bind") ?? "")} onChange={(e) => setField("bind", e.target.value)} />
            </SetRow>
            {toggle("discovery", <Radar />, "同一网络里的手机可自动找到这台电脑")}
            <SetRow icon={<Link2 />} field={byKey.advertise} error={errOf("advertise")} title={SETTING_LABELS.advertise}
              hint="手机用来连接这台电脑的地址">
              <input name="advertise" aria-label={SETTING_LABELS.advertise} aria-invalid={!!errOf("advertise")} disabled={busy || readOnly}
                className="field-input" value={String(valueOf("advertise") ?? "")} placeholder="自动"
                onChange={(e) => setField("advertise", e.target.value.trim() === "" ? null : e.target.value)} />
            </SetRow>
            <SetRow icon={<Shield />} field={byKey.fecParityPercent} error={errOf("fecParityPercent")}
              title={SETTING_LABELS.fecParityPercent} hint="帮助恢复丢包时的画面。设为 0 关闭。">
              <span className="input">
                <input name="fecParityPercent" aria-label="前向纠错百分比" aria-invalid={!!errOf("fecParityPercent")} disabled={busy || readOnly}
                  className="field-input" value={String(valueOf("fecParityPercent") ?? "")}
                  onChange={(e) => setField("fecParityPercent", numberOrRaw(e.target.value))} />
                %
              </span>
            </SetRow>
            <SetRow icon={<FolderOpen />} title="主机文件夹" hint="主机身份、配对记录和日志">
              <button className="btn sm" type="button" onClick={onOpenFolder}>打开文件夹</button>
            </SetRow>
          </>}
        </section>
      </div>

      {(dirty || invalid) && <div className="foot-bar">
        <span role="status" className="faint" style={{ flex: 1 }}>
          {conflict ? "设置已更改，请重新加载。"
            : writeFailed ? "无法写入设置，请重试。"
            : firstKey && Object.hasOwn(SETTING_LABELS, firstKey) ?
              <button className="btn sm" type="button" onClick={() => showError(firstKey)}
                title={settingErrorText(errors[0])}>检查{SETTING_LABELS[firstKey]}</button>
            : errors[0] ? settingErrorText(errors[0]) : "有未保存的修改"}
        </span>
        <button className="btn ghost" type="button" disabled={busy} onClick={onDiscard}>{conflict ? "放弃并重新加载" : "放弃修改"}</button>
        <button className={`btn ${canSave ? "primary" : ""}`} type="button" disabled={!canSave} onClick={onSave}>保存</button>
      </div>}

      {steamOpen && <SteamGames onClose={() => setSteamOpen(false)} />}
      {migration && (
        <MigrationDialog plan={migration} disabled={busy || dirty || readOnly} onCancel={onCancelMigrate} onConfirm={onApplyMigrate} />
      )}
    </>
  );
}

function numberOrRaw(text: string): number | string {
  if (text.trim() === "") return text;
  const n = Number(text);
  return Number.isFinite(n) ? n : text;
}

function SetRow({ icon, title, hint, field, error, mark, children }: {
  icon: ReactNode; title: string; hint?: string; field?: SettingField; error?: SettingsError; mark?: ReactNode; children: ReactNode;
}) {
  return (
    <div className="set-row">
      <span className="faint">{icon}</span>
      <div>
        <h4>{title}{mark ?? (field ? effectChip(field) : null)}</h4>
        {hint && <p>{hint}</p>}
        {error && <div className="err">{settingErrorText(error)}</div>}
      </div>
      <div className="set-ctrl">{children}</div>
    </div>
  );
}

function effectChip(field: SettingField) {
  if (field.source === "cli") {
    return <span className="chip warn" title={`启动参数值为 ${formatValue(field.key, field.effective)}`}>启动参数优先</span>;
  }
  if (field.pending && field.effect === "restart") return <span className="chip warn">需重启</span>;
  if (field.pending && field.effect === "next-session") return <span className="chip info">下次连接</span>;
  return null;
}

function MigrationDialog({ plan, disabled, onCancel, onConfirm }: { plan: AutostartMigration; disabled: boolean; onCancel: () => void; onConfirm: () => void }) {
  const keys = Object.keys(plan.patch.values) as SettingKey[];
  return (
    <Dialog title="把启动参数迁到设置文件？" onCancel={onCancel}>
        <p className="muted">
          下列启动参数将写入主机设置，覆盖同名选项。其他参数会保留在启动项中。
        </p>
        <table className="mig-table">
          <thead>
            <tr><th>设置项</th><th>将写入</th><th>生效</th></tr>
          </thead>
          <tbody>
            {keys.map((key) => {
              const conflict = plan.conflicts.find((item) => item.key === key);
              return (
                <tr key={key}>
                  <td>{SETTING_LABELS[key] ?? key}{conflict ? <span className="chip warn" style={{ marginLeft: 6 }}>冲突</span> : null}</td>
                  <td>{formatValue(key, plan.patch.values[key])}</td>
                  <td>{plan.effects[key] === "next-session" ? "下次连接" : "需重启"}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
        <details>
          <summary>查看启动命令</summary>
          <div className="os-msg">当前命令<br />{plan.runValue}</div>
          <div className="os-msg">迁移后<br />{plan.newCommandLine}</div>
        </details>
        <div className="foot-bar" style={{ marginTop: 4 }}>
          <span className="sp" />
          <button className="btn ghost" type="button" onClick={onCancel}>取消</button>
          <button className="btn primary" type="button" disabled={disabled} onClick={onConfirm}>确认迁移</button>
        </div>
    </Dialog>
  );
}

function formatValue(key: SettingKey, value: unknown): string {
  if (value == null) return "默认";
  if (typeof value === "boolean") return value ? "开" : "关";
  if (key === "bitrateBps") return `${bitrateMbps(value)} Mbps`;
  if (key === "fps") return `${value} FPS`;
  if (key === "fecParityPercent") return `${value}%`;
  if (Object.hasOwn(OPTIONS, key)) {
    return OPTIONS[key as keyof typeof OPTIONS].find(([id]) => id === value)?.[1] ?? String(value);
  }
  return String(value);
}

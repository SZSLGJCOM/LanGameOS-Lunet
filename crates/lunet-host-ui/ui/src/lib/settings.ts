import type { EditableSettings, SettingField, SettingKey, SettingsError, SettingsView } from "../types/settings-edit-api";

const VIDEO_KEYS = ["maxWidth", "maxHeight", "fps", "bitrateBps"] as const;
type VideoLimits = Pick<EditableSettings, typeof VIDEO_KEYS[number]>;
type Fields = Record<string, SettingField>;
type Draft = Record<string, unknown>;

export type SettingsForm = {
  view: SettingsView | null;
  draft: Draft;
  errors: SettingsError[];
};

export function settingsForm(view: SettingsView | null): SettingsForm {
  return { view, draft: {}, errors: [] };
}

// Keep the original revision with unsaved values, even when another window writes the file.
export function refreshForm(form: SettingsForm, view: SettingsView): SettingsForm {
  if (form.view?.revision === view.revision) return { ...form, view };
  if (!Object.keys(form.draft).length) return settingsForm(view);
  return {
    ...form,
    errors: [{ code: "revision-conflict", key: null, message: "设置已更改，请重新加载。" }],
  };
}

const controlLabels = {
  audio: "串流声音", renderSilence: "静音时保持音频连接", gamepad: "虚拟手柄", clipboard: "双向剪贴板",
};
const networkLabels = {
  bind: "监听地址", discovery: "局域网发现", advertise: "通告地址", fecParityPercent: "前向纠错",
};
export const SETTING_LABELS: Record<SettingKey, string> = {
  maxWidth: "最大宽度", maxHeight: "最大高度", fps: "帧率上限", bitrateBps: "总码率上限",
  encoderQuality: "编码偏好", encoder: "编码器", codec: "编码格式", hdr: "HDR10 串流",
  display: "串流屏幕", matchClientMode: "匹配串流分辨率和刷新率",
  ...controlLabels,
  ...networkLabels,
};

export function settingSection(key: SettingKey) {
  if (Object.hasOwn(networkLabels, key)) return "network";
  if (Object.hasOwn(controlLabels, key)) return "controls";
  return "video";
}

export function settingErrorText(error: SettingsError) {
  const { key, code, min, max, message } = error;
  if (!key || !Object.hasOwn(SETTING_LABELS, key)) return message;
  if (code === "out-of-range" && min != null && max != null) {
    if (key === "bitrateBps") return `总码率上限需在 ${min / 1_000_000} 到 ${max / 1_000_000} Mbps 之间。`;
    const label = key === "bind" ? "监听端口" : SETTING_LABELS[key];
    return `${label}需在 ${min} 到 ${max} 之间。`;
  }
  if (code === "invalid-value") {
    if (key === "bind") return "请输入 IP 地址和端口。";
    if (key === "advertise") return "请输入电脑的 IP 地址，可附端口。";
    if (key === "bitrateBps") return "请输入有效的码率，单位为 Mbps。";
    if (key === "maxWidth" || key === "maxHeight" || key === "fps" || key === "fecParityPercent") {
      return `${SETTING_LABELS[key]}需填整数。`;
    }
  }
  return message;
}

// CLI overrides affect streaming, but the editor writes the file.
export function editableValue(field: SettingField | undefined) {
  return field?.stored ?? field?.effective;
}

// Preserve the exact host value so selecting it again cancels only this edit.
export function displayChoices(field?: SettingField) {
  const options: [string, string][] = [["primary", "主显示器"], ["virtual-preferred", "优先虚拟屏"]];
  const value = editableValue(field);
  if (typeof value !== "string" || !value) return { options };
  const mode = value.toLowerCase();
  if (mode === "primary") options[0][0] = value;
  else if (mode === "virtual-preferred" || mode === "virtual") options[1][0] = value;
  else {
    options.push([value, "指定屏幕"]);
    return { options, name: value.replace(/^\\\\\.\\DISPLAY(\d+)$/i, "显示器 $1") };
  }
  return { options };
}

export function bitrateMbps(value: unknown): string {
  return typeof value === "number" ? String(value / 1_000_000) : String(value ?? "");
}

function mbpsToBps(text: string) {
  const bps = Math.round(Number(text) * 1_000_000);
  // Non-finite numbers become null in JSON, which would remove the cap.
  return text.trim() && Number.isSafeInteger(bps) ? bps : text;
}

export function bitrateDraft(text: string) {
  const bps = mbpsToBps(text);
  // Preserve intermediate input such as "12.0" while typing "12.05".
  return bitrateMbps(bps) === text ? bps : text;
}

export function settingsValues(draft: Draft): Draft {
  return typeof draft.bitrateBps === "string"
    ? { ...draft, bitrateBps: mbpsToBps(draft.bitrateBps) }
    : draft;
}

// Clearing a stored cap and pinning the same numeric default are different edits.
export function editSettings(fields: Fields, draft: Draft, changes: Draft) {
  const next = { ...draft, ...changes };
  for (const key of Object.keys(changes)) {
    const field = fields[key];
    const original = VIDEO_KEYS.some((k) => k === key) ? field?.stored : editableValue(field);
    if (original === next[key]) delete next[key];
  }
  return next;
}

export function errorsAfterEdit(errors: SettingsError[], changes: Draft) {
  return errors.filter(({ key, code }) => {
    if (code === "invalid-value" || code === "out-of-range") return !key || !Object.hasOwn(changes, key);
    return code !== "write-failed" && code !== "state-in-use" && code !== "invalid-request";
  });
}

// Keep an out-of-range stored cap selectable for correction even if the host
// already uses the minimum for streaming. Other edits must leave the file value alone.
export function fpsSelection(field: SettingField | undefined, draft: Draft, warnings: SettingsError[]) {
  const warning = !("fps" in draft) && field?.stored != null
    ? warnings.find((w) => w.key === "fps" && w.code === "out-of-range")
    : undefined;
  return {
    value: Number("fps" in draft ? draft.fps : editableValue(field)),
    hint: warning?.message,
  };
}

export function videoPolicy(supported: boolean, fields: Fields, draft: Draft) {
  const cli = VIDEO_KEYS.some((key) => fields[key]?.source === "cli");
  const pending = VIDEO_KEYS.some((key) => fields[key]?.pending);
  const canFollow = supported && !cli && VIDEO_KEYS.every((key) => fields[key]);
  const follow = canFollow && VIDEO_KEYS.every((key) =>
    (key in draft ? draft[key] : fields[key].stored) === null
  );
  // Undoing a reset before saving restores partial file overrides as they were.
  const hasLimits = VIDEO_KEYS.some((key) => fields[key]?.stored != null);
  const toggle = canFollow ? Object.fromEntries(VIDEO_KEYS.map((key) => [
    key, !follow ? null : hasLimits ? fields[key].stored : fields[key].effective,
  ])) : null;
  return { follow, cli, pending, toggle, resetting: follow && hasLimits };
}

// The host only sets ceilings. The receiver may request a lower mode or download budget.
export const VIDEO_PRESETS: { label: string; limits: VideoLimits }[] = [
  { label: "流畅", limits: { maxWidth: 1280, maxHeight: 720, fps: 60, bitrateBps: 12_000_000 } },
  { label: "均衡", limits: { maxWidth: 1920, maxHeight: 1080, fps: 60, bitrateBps: 24_000_000 } },
  { label: "清晰", limits: { maxWidth: 2560, maxHeight: 1440, fps: 60, bitrateBps: 40_000_000 } },
  { label: "高刷", limits: { maxWidth: 1920, maxHeight: 1080, fps: 120, bitrateBps: 40_000_000 } },
  { label: "超清", limits: { maxWidth: 3840, maxHeight: 2160, fps: 60, bitrateBps: 80_000_000 } },
];

export function matchingPreset(valueOf: (key: string) => unknown) {
  return VIDEO_PRESETS.find(({ limits }) =>
    Object.entries(limits).every(([key, value]) => valueOf(key) === value)
  );
}

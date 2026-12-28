// UI fields read from host replies. Rust owns the file version, ranges and validation.
export interface EditableSettings {
  /** --bind，IP:PORT；默认 "0.0.0.0:47990"。重启生效。 */
  bind: string;
  /** --advertise，IP 或 IP:PORT；null = 自动选择。重启生效。 */
  advertise: string | null;
  /** --fps，15..=240。未指定时按接收端请求协商。重启生效。 */
  fps: number;
  /** --max-width / --max-height，2..=7680 / 2..=4320，偶数化由 fit_even 完成。重启生效。 */
  maxWidth: number;
  maxHeight: number;
  /** --bitrate，bit/s，500_000..=150_000_000。总预算包含音频和纠错，重启生效。 */
  bitrateBps: number;
  /** --fec-parity，0 = 关闭，1..=100；默认 20。重启生效。 */
  fecParityPercent: number;
  /** --encoder 默认 'auto'，下次连接生效。 */
  encoder: 'auto' | 'hardware' | 'software';
  /** --encoder-quality，默认 balanced。下次会话生效，具体支持取决于编码器。 */
  encoderQuality: 'latency' | 'balanced' | 'quality';
  /** !--no-audio；默认 true。重启生效（配对邀约里的 audioEnabled 来自启动时）。 */
  audio: boolean;
  /** --render-silence 默认 false，下次连接生效。 */
  renderSilence: boolean;
  /** !--no-gamepad；默认 true。重启生效（ViGEmBus 只在启动时探测）。 */
  gamepad: boolean;
  /** 局域网发现默认启用，重启主机后生效。 */
  discovery: boolean;
  /** --codec；默认 'auto'（自动按接收端与硬件能力择优 AV1 > HEVC > H.264）。下次会话生效。 */
  codec: 'auto' | 'h264' | 'h265' | 'av1';
  /** --hdr；默认 false（启用 P010 10-bit BT.2020 PQ HDR10 串流）。下次会话生效。 */
  hdr: boolean;
  /** --allow-clipboard；默认 false（允许受信任接收端双向同步剪贴板）。下次会话生效。 */
  clipboard: boolean;
  /** --display；默认 'primary'（'primary' | 'virtual-preferred' | 具体显示设备名）。重启生效。 */
  display: string;
  /** --match-client-mode；默认 false（按接收端分辨率/刷新率临时调整主机显示模式并在结束时还原）。下次会话生效。 */
  matchClientMode: boolean;
}

export type SettingKey = keyof EditableSettings;

/** 生效时机。 */
export type SettingEffect = 'next-session' | 'restart';

/** 本次运行中这个值的来源（优先级从高到低）。 */
export type SettingSource = 'cli' | 'file' | 'default';

export interface SettingField<K extends SettingKey = SettingKey> {
  key: K;
  /** 文件里存的值；没存为 null（用默认值）。 */
  stored: EditableSettings[K] | null;
  /** 下次启动会用的值（CLI > 文件 > 默认）。 */
  effective: EditableSettings[K];
  source: SettingSource;
  effect: SettingEffect;
  /** 主机正在运行，且 running 与 effective 不同。 */
  pending: boolean;
}

/** `settings get` 的回复。 */
export interface SettingsView {
  /** 支持清除四项主机上限后由接收端选择画质。旧主机缺少该标记。 */
  supportsReceiverQuality?: boolean;
  /** 'editable'，或用户选了只读方案 / 文件损坏时 'read-only'。 */
  mode: 'editable' | 'read-only';
  /** 文件不存在为 0。 */
  revision: number;
  fields: SettingField[];
  /** 已登记的自启动（同 status.autostartDetails）；自启动开关走 autostart enable/disable。 */
  autostartDetails: { enabled: boolean };
  /** 读文件时的问题（例如 'settings-unreadable'），不阻止主机启动。 */
  warnings: SettingsError[];
  /** 登录自启动命令行里若还带着可迁移的串流参数，settings get 会带上这份计划。 */
  autostartMigration?: AutostartMigration | null;
}

export interface AutostartMigrationConflict {
  key: SettingKey;
  stored: unknown;
  commandLine: unknown;
}

export interface AutostartMigrationKept {
  option: string;
  value?: unknown;
  warning?: string;
}

/** `settings get` / `settings migrate-autostart preview` 的迁移计划。 */
export interface AutostartMigration {
  needed: boolean;
  revision: number;
  runValueSha256: string;
  runValue: string;
  patch: SettingsPatch;
  conflicts: AutostartMigrationConflict[];
  kept: AutostartMigrationKept[];
  newCommandLine: string;
  effects: Partial<Record<SettingKey, SettingEffect>>;
}

/** `settings set <revision> <json>` / `settings validate <json>` 的请求体（一行 JSON，整条命令 ≤ 4 KiB）。 */
export interface SettingsPatch {
  /** 要改的项；值为 null 表示删掉该项、回到默认值。 */
  values: { [K in SettingKey]?: EditableSettings[K] | null };
}

/** `settings set` 成功的回复。 */
export interface SettingsSetResult {
  revision: number;
  /** 下次会话生效。 */
  nextSession: SettingKey[];
  /** 需要重启主机（`lunet-host stop` 后 `start`，或界面上的「重启主机」）。 */
  restartRequired: SettingKey[];
  /** 已写入，但被命令行参数盖住、不会生效的项。 */
  overriddenByCli: SettingKey[];
  view: SettingsView;
}

export type SettingsErrorCode =
  | 'invalid-request'      // 命令格式错、JSON 不是对象、超过 4 KiB
  | 'unsupported-version'  // 文件 settingsVersion 比主机新
  | 'unknown-key'          // set/validate 里有不认识的键（读文件时只告警）
  | 'invalid-value'        // 类型不对或格式不对（例如 bind 不是 IP:PORT）
  | 'out-of-range'         // 超出 min/max
  | 'revision-conflict'    // revision 不是当前值：别人先写了，重新 get 再改
  | 'read-only'            // 只读模式，或 settings.json 损坏且未 reset
  | 'state-in-use'         // 主机没在跑但状态目录被别的进程锁着
  | 'write-failed'
  | 'settings-unreadable'
  | 'autostart-changed'
  | 'nothing-to-migrate'
  | 'migration-rolled-back'
  | 'migration-rollback-failed'
  | 'migration-incomplete';

export interface SettingsError {
  code: SettingsErrorCode;
  key: SettingKey | null;
  message: string;
  /** out-of-range 时给出范围；revision-conflict 时给出当前 revision。 */
  min?: number;
  max?: number;
  currentRevision?: number;
}

/** 失败回复（控制命令 ok=false 时的正文；CLI 退出码 1 时的 stdout）。 */
export interface SettingsFailure {
  errors: SettingsError[];
}

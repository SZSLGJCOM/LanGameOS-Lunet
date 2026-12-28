// Rust serializes these views in camelCase. Bps denotes bits/s and UnixMs denotes epoch milliseconds.
export type HostErrorCode =
  | 'port-in-use' // 监听 UDP 端口被占用（WSAEADDRINUSE 10048）
  | 'port-unavailable' // 端口不可绑定（10013/10049，例如 Windows 保留端口段）
  | 'state-locked' // 另一个主机已占用该 state 目录
  | 'state-directory-unavailable'
  | 'identity-unreadable' // DPAPI 主机身份无法读取/解密
  | 'trust-state-unreadable' // trusted-clients.json 无法读取；主机不会带着未知信任列表启动
  | 'capture-unavailable' // Desktop Duplication 打不开（无会话、锁屏、RDP…）
  | 'input-log-unavailable'
  | 'encoder-fallback' // 警告：--encoder auto 回退到软件编码
  | 'gamepad-driver-missing' // 警告：没有安装 ViGEmBus（bus not found），手柄输入关闭
  | 'startup-failed'
  | 'gamepad-unavailable'; // 警告：ViGEmBus 已安装但不可用（访问/版本错误、探测崩溃），手柄输入关闭

export interface HostIssue {
  code: HostErrorCode;
  /** 底层消息：路径与 OS 错误，不含机密；可能是英文或系统语言。 */
  message: string;
}

export type HostPhase = 'starting' | 'serving' | 'failed' | 'stopped';
/** 一次会话打开的视频编码器。 */
export interface EncoderStatus {
  /** Media Foundation 编码器名，例如 `NVIDIA H.264 Encoder MFT`、`H264 Encoder MFT`（软件）。 */
  name: string;
  /** true = 硬件 MFT；false = 软件 H.264。 */
  hardware: boolean;
}

/** gamepadAvailable 为 false 的原因。 */
export type GamepadUnavailableReason =
  | 'driver-missing' // 没装 ViGEmBus
  | 'disabled-by-flag' // 以 --no-gamepad 启动，没有探测驱动
  | 'other'; // 驱动在但不可用，或探测本身失败

/** 一个接收端会话，每秒采样一次。Total = 会话累计；其余速率/均值覆盖最近一个采样区间。 */
export interface SessionLiveStats {
  /** `sha256:<64 位小写十六进制>`，与 ClientView.fingerprint 同格式，可直接关联设备名。 */
  peerFingerprint: string;
  /** `ip:port`。 */
  remoteAddress: string;
  sessionElapsedMs: number;
  sampleIntervalMs: number;
  /** 码率控制器根据 QUIC 丢包/RTT 给出的目标。 */
  bitrateTargetBps: number;
  /** 编码器最近接受的码率。 */
  bitrateAppliedBps: number;
  /** 协商后留给视频的码率上限，已扣除音频和 FEC 冗余份额。 */
  bitrateCeilingBps: number;
  /** 区间内编码出的视频负载。 */
  videoEncodedBps: number;
  /** 区间内 QUIC 发出的全部 UDP 字节：视频、音频、FEC 冗余、重传、开销。 */
  transportSentBps: number;
  rttUs: number;
  minRttUs: number;
  sentPacketsTotal: number;
  lostPacketsTotal: number;
  congestionEventsTotal: number;
  /** 区间内判定丢失的 QUIC 包 / 发送包，‰。 */
  lossPermille: number;
  /** 区间内平均编码耗时；区间内没有编码时为 0（不是 null）。 */
  encodeUsAvg: number;
  encodedFramesTotal: number;
  /** 完整交给 QUIC 的视频帧。 */
  videoFramesSentTotal: number;
  /** 超过发送期限被放弃的视频帧。 */
  videoFramesAbandonedTotal: number;
  /** 发送队列满而丢弃的已编码帧。 */
  videoFramesQueueDroppedTotal: number;
  /** 接收端或操作者（`keyframe`）请求的关键帧次数。 */
  keyFrameRequestsTotal: number;
  /** 主机 FEC 冗余百分比；null = 主机以 `--fec-parity 0` 启动，媒体走可靠流（与协商无关）。 */
  fecParityPercent: number | null;
  /** 主机以 FEC 数据报发出的帧。 */
  fecFramesTotal: number;
  /** 本该走 FEC 但因太大等原因改走可靠流的帧。 */
  fecFallbacksTotal: number;
  /** direct-QUIC 会话协议：1 = 旧接收端（或主机强制 v1），2 = 已协商。 */
  protocolVersion: 1 | 2;
  /** 双方都声明了 FEC_RECEIVE_REPORT（只可能在 protocolVersion 2 时为 true）。 */
  receiverFecReportNegotiated: boolean;
  /**
   * 以下 6 个字段来自接收端约每秒一次的累计报告（约 1 s 滞后）。
   * null：v1 会话（旧 APK）；v2 但对方未声明该能力；或已协商但还没收到第一份报告。
   */
  /** 不需冗余即完整的 FEC 帧。 */
  receiverFecFramesIntactTotal: number | null;
  /** 靠冗余补齐的 FEC 帧。 */
  receiverFecFramesRecoveredTotal: number | null;
  /** 由冗余重建的数据分片。 */
  receiverFecRecoveredShardsTotal: number | null;
  /** 接收端放弃的不完整 FEC 帧。 */
  receiverFecFramesUnrecoverableTotal: number | null;
  /** 这些帧在冗余之外仍缺的数据分片。 */
  receiverFecUnrecoverableShardsTotal: number | null;
  /** 已完整但因更新的帧已显示而被丢弃的帧。 */
  receiverFecLateFramesTotal: number | null;
  /** 该接收端信任记录里的名称；null = 信任记录里没有这个指纹（例如会话中被撤销）。 */
  deviceName: string | null;
  /** 协商的编码尺寸和目标帧率。旧主机可能没有这些值。 */
  videoWidth: number | null;
  videoHeight: number | null;
  videoFps: number | null;
  videoCodec: string | null;
  /** 实测帧率与视频码率使用同一滑动窗口。 */
  measuredWindowMs: number | null;
  measuredEncodeFps: number | null;
  measuredBitrateKbps: number | null;
  /** 编码完成后未交给传输层的帧。 */
  measuredDroppedFramesTotal: number | null;
  /** 未提交编码的帧时钟周期。重复提交上一帧仍算编码。 */
  measuredSkippedFramesTotal: number | null;
  /** 最近一次降码率或编码器拒绝调整的原因。 */
  bitrateReductionReason?: string | null;
}

export interface HostStatusSnapshot {
  version: number;
  phase: HostPhase;
  /** 只有 phase = failed 时非 null。 */
  failure: HostIssue | null;
  /** 去重后的实时警告（启动时的 gamepad-*，首个会话后的 encoder-fallback…）。 */
  warnings: HostIssue[];
  /** 正在串流的会话，按指纹排序；没有会话时是空数组。 */
  sessions: SessionLiveStats[];
  /**
   * 本次主机运行中最近一次会话打开的编码器。null = 本次运行还没有会话打开过编码器
   * （第一次会话之前），或 phase 为 stopped / failed。会话结束后保留，不清空。
   */
  encoder: EncoderStatus | null;
}

/** 主采集屏幕（Desktop Duplication）。 */
export interface DesktopInfo {
  adapter: string;
  output: string;
  width: number;
  height: number;
}

/** 主机开始监听时写出的 ready JSON（stdout 一行、state 目录 ready.json、status.ready）。启动时固定，改动需重启。 */
export interface ReadyInfo {
  /** 实际监听地址 `ip:port`（--bind 为 0.0.0.0 时就是 0.0.0.0:port）。 */
  address: string;
  hostFingerprint: string;
  /** 配对串 `lunet://pair?...`；null = 没有可公布的局域网地址（例如绑定地址不可用且没有 --advertise）。 */
  pairingUri: string | null;
  /** 局域网发现 UDP 端口；null = 发现不可用（端口被占等），配对仍可扫码/粘贴。 */
  discoveryPort: number | null;
  desktop: DesktopInfo;
  /** 编码尺寸（已按 --max-width/--max-height 缩放、取偶）、帧率与起始码率。 */
  mode: { width: number; height: number; fps: number; bitrateBps: number };
  /** null = FEC 关闭（--fec-parity 0）。 */
  fecParityPercent: number | null;
  /**
   * 受信设备数。serve 打印的 ready 行和 ready.json 里是启动时的数；`lunet-host status` 里
   * 换成实时数（与 HostStatusReport.trustedClients 相同，批准/撤销后立即变化）。
   */
  trustedClients: number;
  gamepadAvailable: boolean;
  /** 启动日志里的警告。当前警告见 HostStatusSnapshot.warnings。 */
  warnings: HostIssue[];
  /** 音频开关；false = 以 --no-audio 启动。为 true 时单次会话仍可能因采集失败没有声音（见会话报告）。 */
  audioEnabled: boolean;
  /** gamepadAvailable 为 false 的原因；gamepadAvailable 为 true 时为 null。 */
  gamepadUnavailableReason: GamepadUnavailableReason | null;
}

/** `lunet-host clients` 数组中的一项（主机运行时由 CLI 逐页拼接，输出形状不变）。 */
export interface ClientView {
  fingerprint: string;
  /** 手机配对时上报的名称（未经长度限制）。 */
  name: string;
  /** 配对时绑定的接收端 ID；null = 早期主机版本配对的条目，可见可撤销，但必须重新配对才能串流。 */
  deviceId: string | null;
  /** 最近一次建立会话的时间（device-activity.json）；null = 从未连接过，或活动文件不可读。 */
  lastConnectedUnixMs: number | null;
}

/** `lunet-host log [--lines N ≤ 5000] [--bytes B ≤ 1 MiB]`。 */
export interface LogTail {
  /** 已遮蔽：32 位核验码 → `<已隐藏核验码>`；含 token/password/secret/private key/authorization 的整行 → `<已隐藏：该行可能含有凭据>`。 */
  lines: string[];
  /** 读取窗口之前还有内容。 */
  truncated: boolean;
  redactedLines: number;
  /** 整个 host.log 的字节数（读取时）；文件不存在时为 0。 */
  fileBytes: number;
  /** 实际从文件末尾读取的字节数（≤ --bytes、≤ 1 MiB），丢弃半行之前。 */
  windowBytes: number;
}

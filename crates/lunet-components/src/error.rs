use std::fmt;
use std::io;

/// Every failure the component pipeline reports. Messages are user-facing (Simplified Chinese).
#[derive(Debug)]
pub enum ComponentError {
    Io(io::Error),
    InvalidManifest(String),
    UnsupportedSchema(u32),
    AbiMismatch { expected: String, found: String },
    UnknownComponent(String),
    SourceNotConfigured(String),
    SizeMismatch { expected: u64, found: u64 },
    /// The stream ended early; the part is kept and the next attempt resumes from `have`.
    Incomplete { have: u64, total: u64 },
    DigestMismatch,
    RangeMismatch(String),
    HttpStatus(u16),
    NotInstalled(String),
    IncompatibleTier(String),
    JournalBusy,
    /// Slots the Linux guest cannot start without (see [`crate::session::GuestProfile::required_slots`]).
    MissingComponents(Vec<crate::manifest::Slot>),
    /// The GPU cannot run a local guest session.
    GuestUnsupported,
    /// A component payload is not a well-formed archive, or unpacking it failed.
    Archive(String),
    /// A per-game configuration is malformed or contradicts itself.
    InvalidGameConfig(String),
    /// The user cancelled the operation; nothing partial was kept.
    Cancelled,
    /// The component is held at another build (see [`crate::store::Store::hold`]).
    Held(String),
    /// A guest session holds a lease; the operation must wait until it ends.
    SessionActive,
    /// A per-game Wine prefix reset finished only in part; the message lists what was
    /// cleared and what failed.
    PrefixReset(String),
    /// The catalog signature is missing, malformed or does not verify against a trusted key.
    Signature(String),
    /// A library, input profile or tool request is malformed.
    InvalidInput(String),
    /// Not enough free storage for a desktop rootfs step ([`crate::desktop::space_needed`]).
    /// The message starts with the app code `space_insufficient`.
    SpaceInsufficient { needed: u64, free: u64 },
    /// Fault injected by tests to model a process kill: nothing is cleaned up.
    Crashed,
}

impl fmt::Display for ComponentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "文件操作失败：{e}"),
            Self::InvalidManifest(m) => write!(f, "组件清单无效：{m}"),
            Self::UnsupportedSchema(v) => write!(f, "不支持的清单版本 {v}"),
            Self::AbiMismatch { expected, found } => write!(f, "ABI 不匹配：设备 {expected}，组件 {found}"),
            Self::UnknownComponent(id) => write!(f, "清单中没有组件 {id}"),
            Self::SourceNotConfigured(key) => write!(f, "未配置下载源：{key}"),
            Self::SizeMismatch { expected, found } => write!(f, "大小不符：应为 {expected} 字节，实为 {found}"),
            Self::Incomplete { have, total } => write!(f, "下载中断：已收到 {have}/{total} 字节，可继续"),
            Self::DigestMismatch => write!(f, "SHA-256 校验失败，已丢弃下载"),
            Self::RangeMismatch(m) => write!(f, "断点续传响应不一致：{m}"),
            Self::HttpStatus(s) => write!(f, "下载失败：HTTP {s}"),
            Self::NotInstalled(id) => write!(f, "组件 {id} 未安装"),
            Self::IncompatibleTier(id) => write!(f, "组件 {id} 不适用于此 GPU"),
            Self::MissingComponents(slots) => {
                let names: Vec<&str> = slots.iter().map(|s| s.name()).collect();
                write!(f, "缺少必需组件：{}，请先在「组件管理」中安装", names.join("、"))
            }
            Self::GuestUnsupported => write!(f, "这台设备暂时无法在本机运行游戏，可改用电脑串流。"),
            Self::Archive(m) => write!(f, "组件解包失败：{m}"),
            Self::JournalBusy => write!(f, "另一项安装事务尚未完成"),
            Self::InvalidGameConfig(m) => write!(f, "游戏配置无效：{m}"),
            Self::Cancelled => write!(f, "已取消"),
            Self::Held(id) => write!(f, "组件 {id} 已固定版本，先解除固定再安装其他版本"),
            Self::SessionActive => write!(f, "Linux 会话正在运行，请先结束会话"),
            Self::PrefixReset(m) => write!(f, "{m}"),
            Self::Signature(m) => write!(f, "组件清单签名校验失败：{m}"),
            Self::InvalidInput(m) => write!(f, "参数无效：{m}"),
            Self::SpaceInsufficient { needed, free } => write!(
                f,
                "space_insufficient 存储空间不足：需要 {} MB，可用 {} MB",
                needed.div_ceil(1 << 20),
                free >> 20
            ),
            Self::Crashed => write!(f, "事务被中断"),
        }
    }
}

impl std::error::Error for ComponentError {}

impl From<io::Error> for ComponentError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<serde_json::Error> for ComponentError {
    fn from(e: serde_json::Error) -> Self {
        Self::InvalidManifest(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, ComponentError>;

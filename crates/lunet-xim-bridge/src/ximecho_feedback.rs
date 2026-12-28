//! Visible ximecho status lines derived only from real XIM client callbacks.
//!
//! Authorized engineering strings may be shown as Unicode codepoints. Other
//! input increments counters only and is never copied into the painted text.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastDisplay {
    None,
    AuthorizedCodepoints(Vec<u32>),
    Opaque { utf8_len: usize, scalars: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackStats {
    pub commits: u64,
    pub utf8_bytes: u64,
    pub last: LastDisplay,
}

impl FeedbackStats {
    pub fn new() -> Self {
        Self {
            commits: 0,
            utf8_bytes: 0,
            last: LastDisplay::None,
        }
    }

    /// Record one `handle_commit` callback. The painted last-line never includes
    /// unauthorized payload text.
    pub fn on_commit(&mut self, text: &str) {
        self.commits = self.commits.saturating_add(1);
        self.utf8_bytes = self.utf8_bytes.saturating_add(text.len() as u64);
        self.last = summarize_last(text);
    }
}

impl Default for FeedbackStats {
    fn default() -> Self {
        Self::new()
    }
}

// Matches the Android IME fixture, including repeated characters and a non-BMP scalar.
pub(crate) const UNICODE_FIXTURE: &str = "甲乙丙丁戊己庚辛壬癸子丑寅卯辰巳午😀中中中";
const AUTHORIZED: &[&str] = &[
    "中文测试",
    "中文",
    "中",
    "甲",
    "ok",
    "一二三四五六七八九",
    "龙",
    "甲乙丙丁戊己庚辛壬癸子丑寅卯辰巳午",
    UNICODE_FIXTURE,
];

fn is_emoji_scalar(ch: char) -> bool {
    let cp = ch as u32;
    matches!(cp,
        0x1F300..=0x1FAFF
        | 0x1F1E6..=0x1F1FF
        | 0x2600..=0x26FF
        | 0x2700..=0x27BF
        | 0x2300..=0x23FF
        | 0x1F000..=0x1F0FF
        | 0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139
        | 0x3030 | 0x303D | 0x2B50
    )
}

fn is_authorized(text: &str) -> bool {
    AUTHORIZED.contains(&text)
        || (!text.is_empty()
            && text
                .chars()
                .all(|ch| is_emoji_scalar(ch) || matches!(ch as u32, 0xFE0F | 0x200D | 0x20E3)))
}

pub fn summarize_last(text: &str) -> LastDisplay {
    if is_authorized(text) {
        LastDisplay::AuthorizedCodepoints(text.chars().map(|ch| ch as u32).collect())
    } else {
        LastDisplay::Opaque {
            utf8_len: text.len(),
            scalars: text.chars().count(),
        }
    }
}

pub fn format_lines(stats: &FeedbackStats) -> Vec<String> {
    let last = match &stats.last {
        LastDisplay::None => "last (none)".to_owned(),
        LastDisplay::AuthorizedCodepoints(points) => {
            let body = points
                .iter()
                .map(|cp| format!("U+{cp:04X}"))
                .collect::<Vec<_>>()
                .join(" ");
            format!("last {body}")
        }
        LastDisplay::Opaque { utf8_len, scalars } => {
            format!("last utf8_len={utf8_len} scalars={scalars}")
        }
    };
    vec![
        "lunet ximecho ready".to_owned(),
        format!("commits={} utf8_bytes={}", stats.commits, stats.utf8_bytes),
        last,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_lines_before_any_callback() {
        let lines = format_lines(&FeedbackStats::new());
        assert_eq!(lines[0], "lunet ximecho ready");
        assert_eq!(lines[1], "commits=0 utf8_bytes=0");
        assert_eq!(lines[2], "last (none)");
    }

    #[test]
    fn authorized_chinese_is_codepoints() {
        let mut stats = FeedbackStats::new();
        stats.on_commit("\u{4e2d}\u{6587}\u{6d4b}\u{8bd5}");
        assert_eq!(stats.commits, 1);
        assert_eq!(stats.utf8_bytes, 12);
        let lines = format_lines(&stats);
        assert_eq!(lines[1], "commits=1 utf8_bytes=12");
        assert_eq!(lines[2], "last U+4E2D U+6587 U+6D4B U+8BD5");
    }

    #[test]
    fn authorized_emoji_is_codepoint() {
        let mut stats = FeedbackStats::new();
        stats.on_commit("\u{1f601}");
        assert_eq!(format_lines(&stats)[2], "last U+1F601");
        assert_eq!(stats.utf8_bytes, 4);
    }

    #[test]
    fn a_fixture_prefix_does_not_authorize_arbitrary_text() {
        assert!(matches!(
            summarize_last(UNICODE_FIXTURE),
            LastDisplay::AuthorizedCodepoints(_)
        ));
        assert!(matches!(
            summarize_last("甲乙丙丁私人内容"),
            LastDisplay::Opaque { .. }
        ));
    }

    #[test]
    fn unauthorized_text_is_opaque_counts_only() {
        let mut stats = FeedbackStats::new();
        stats.on_commit("secret-payload");
        let lines = format_lines(&stats);
        assert_eq!(lines[1], "commits=1 utf8_bytes=14");
        assert_eq!(lines[2], "last utf8_len=14 scalars=14");
        assert!(!lines.iter().any(|l| l.contains("secret")));
    }

    #[test]
    fn counters_only_move_on_callback() {
        let mut stats = FeedbackStats::new();
        stats.on_commit("ok");
        stats.on_commit("ok");
        assert_eq!(format_lines(&stats)[1], "commits=2 utf8_bytes=4");
    }
}

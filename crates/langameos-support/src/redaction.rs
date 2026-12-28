use std::{path::Path, sync::LazyLock};

use regex::{Captures, Regex};

const REDACTED: &str = "[REDACTED]";
const PATH_REDACTED: &str = "[PATH]";

static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bbearer\s+[a-z0-9._~+/=-]+").expect("static bearer regex"));
static JWT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\beyJ[a-zA-Z0-9_-]{8,}\.[a-zA-Z0-9_-]{8,}\.[a-zA-Z0-9_-]{8,}\b")
        .expect("static JWT regex")
});
static URI_CREDENTIALS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(\b[a-z][a-z0-9+.-]*://)[^\s/"'<>]+@"#).expect("static URI credentials regex")
});
static CREDENTIAL_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)((?:^|[\s;])(?:authorization|proxy-authorization|cookie|set-cookie)\s*[:=]\s*)[^\r\n]+")
        .expect("static credential header regex")
});
static SENSITIVE_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(["']?(?:authorization|access_?token|refresh_?token|token|secret|password|private_?key|api_?key|account_?id|steam_?id(?:64)?)["']?\s*[:=]\s*["']?)[^\s,"'};]+"#,
    )
    .expect("static sensitive assignment regex")
});
static WINDOWS_PATH: LazyLock<Regex> = LazyLock::new(|| {
    // Spaces belong to a path. Only an unquoted ": " separates the path from
    // its diagnostic cause; quoted paths include alternate stream names too.
    Regex::new(r#"(?i)("(?:[a-z]:\\|\\\\)[^\r\n"]+"|'(?:[a-z]:\\|\\\\)[^\r\n']+'|(?:[a-z]:\\|\\\\)(?:[^:\r\n"']|:[^\s"'])+)"#)
        .expect("static Windows path regex")
});
static QUOTED_SENSITIVE_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(["']?(?:authorization|cookie|access_?token|refresh_?token|token|secret|password|private_?key|api_?key|account_?id|steam_?id(?:64)?)["']?\s*[:=]\s*)(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')"#)
        .expect("static quoted sensitive assignment regex")
});
static UNIX_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?:/[a-zA-Z0-9._~ -]+){2,}"#).expect("static Unix path regex"));
static STEAM_ID64: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b7656119\d{10}\b").expect("static SteamID64 regex"));
static STEAM_ID2: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bSTEAM_[0-5]:[01]:\d+\b").expect("static SteamID2 regex")
});

pub(crate) struct Redactor {
    usernames: Vec<Regex>,
}

impl Redactor {
    pub(crate) fn sanitize_value(&self, value: &mut serde_json::Value, maximum_bytes: usize) {
        match value {
            serde_json::Value::String(text) => *text = self.sanitize(text, maximum_bytes),
            serde_json::Value::Array(values) => values
                .iter_mut()
                .for_each(|value| self.sanitize_value(value, maximum_bytes)),
            serde_json::Value::Object(values) => {
                let original = std::mem::take(values);
                for (key, mut value) in original {
                    let normalized: String = key
                        .chars()
                        .filter(|character| character.is_ascii_alphanumeric())
                        .flat_map(char::to_lowercase)
                        .collect();
                    if [
                        "authorization",
                        "cookie",
                        "token",
                        "secret",
                        "password",
                        "privatekey",
                        "apikey",
                        "credential",
                        "accountid",
                        "steamid",
                        "steamid64",
                    ]
                    .iter()
                    .any(|word| normalized.contains(word))
                    {
                        value = serde_json::Value::String(REDACTED.into());
                    } else {
                        self.sanitize_value(&mut value, maximum_bytes);
                    }
                    values.insert(self.sanitize(&key, maximum_bytes), value);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn from_app_data_root(root: &Path) -> Self {
        let components = root
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .collect::<Vec<_>>();
        let username = components.windows(2).find_map(|pair| {
            matches!(pair[0].to_ascii_lowercase().as_str(), "users" | "home").then_some(pair[1])
        });
        let usernames = username
            .filter(|value| value.len() >= 2)
            .map(|value| {
                Regex::new(&format!(r"(?i)\b{}\b", regex::escape(value)))
                    .expect("escaped username regex")
            })
            .into_iter()
            .collect();
        Self { usernames }
    }

    pub(crate) fn sanitize(&self, text: &str, maximum_bytes: usize) -> String {
        // Unquoted header values can contain spaces and multiple cookie assignments; redact
        // the complete line before applying the narrower token/JSON assignment patterns.
        let mut sanitized = CREDENTIAL_HEADER
            .replace_all(text, |captures: &Captures<'_>| {
                format!("{}{}", &captures[1], REDACTED)
            })
            .into_owned();
        sanitized = BEARER
            .replace_all(&sanitized, "Bearer [REDACTED]")
            .into_owned();
        sanitized = JWT.replace_all(&sanitized, REDACTED).into_owned();
        sanitized = URI_CREDENTIALS
            .replace_all(&sanitized, |captures: &Captures<'_>| {
                format!("{}{}@", &captures[1], REDACTED)
            })
            .into_owned();
        sanitized = QUOTED_SENSITIVE_ASSIGNMENT
            .replace_all(&sanitized, |captures: &Captures<'_>| {
                format!("{}\"{}\"", &captures[1], REDACTED)
            })
            .into_owned();
        sanitized = SENSITIVE_ASSIGNMENT
            .replace_all(&sanitized, |captures: &Captures<'_>| {
                format!("{}{}", &captures[1], REDACTED)
            })
            .into_owned();
        sanitized = WINDOWS_PATH
            .replace_all(&sanitized, |captures: &Captures<'_>| {
                let path = &captures[0];
                match path.as_bytes()[0] {
                    b'"' => format!("\"{PATH_REDACTED}\""),
                    b'\'' => format!("'{PATH_REDACTED}'"),
                    _ => PATH_REDACTED.to_owned(),
                }
            })
            .into_owned();
        sanitized = UNIX_PATH
            .replace_all(&sanitized, PATH_REDACTED)
            .into_owned();
        for username in &self.usernames {
            sanitized = username.replace_all(&sanitized, REDACTED).into_owned();
        }
        sanitized = STEAM_ID64.replace_all(&sanitized, REDACTED).into_owned();
        sanitized = STEAM_ID2.replace_all(&sanitized, REDACTED).into_owned();
        truncate_utf8(sanitized, maximum_bytes)
    }
}

fn truncate_utf8(mut value: String, maximum_bytes: usize) -> String {
    if value.len() <= maximum_bytes {
        return value;
    }
    let mut boundary = maximum_bytes;
    while boundary > 0 && !value.is_char_boundary(boundary) {
        boundary -= 1;
    }
    value.truncate(boundary);
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_authorization_and_cookie_headers_are_redacted() {
        let redactor = Redactor::from_app_data_root(Path::new("/"));
        for header in [
            "Authorization: Basic dXNlcjpwYXNz",
            "Proxy-Authorization: Negotiate private-ticket",
            "Cookie: session=private-session; csrf=private-csrf",
            "Set-Cookie: session=private-session; HttpOnly; Secure",
            "cookie=session=private-session; csrf=private-csrf",
        ] {
            let output = redactor.sanitize(
                &format!("request failed\n{header}\nconnection closed"),
                4096,
            );
            for secret in [
                "dXNlcjpwYXNz",
                "private-ticket",
                "private-session",
                "private-csrf",
            ] {
                assert!(!output.contains(secret), "credential leaked: {output}");
            }
            assert!(output.contains("request failed"));
            assert!(output.contains("connection closed"));
            assert_eq!(redactor.sanitize(&output, 4096), output);
        }
    }

    #[test]
    fn uri_credentials_are_removed_without_losing_the_failure_context() {
        let redactor = Redactor::from_app_data_root(Path::new("/"));
        for uri in [
            "postgresql://manager:db-password@database:5432/langame",
            "https://api-user:p%40ssword@auth.internal/session",
            "redis://cache-password@cache.internal:6379",
        ] {
            let input = format!("load account: connection refused at {uri}");
            let output = redactor.sanitize(&input, 4096);
            assert!(output.contains("load account: connection refused"));
            for secret in ["db-password", "api-user", "p%40ssword", "cache-password"] {
                assert!(!output.contains(secret), "credential leaked: {output}");
            }
            assert_eq!(redactor.sanitize(&output, 4096), output);
        }
    }

    #[test]
    fn windows_paths_preserve_the_following_diagnostic_cause() {
        let redactor = Redactor::from_app_data_root(Path::new("/"));
        for path in [
            r"C:\Games\title.nds",
            r"D:\Games Library\My Game\title.nds",
            r"\\game-server\Private Library\title.nds",
            r"C:\Games\title.nds:metadata:$DATA",
        ] {
            let input = format!("Failed to read {path}: Access denied (os error 5)");
            let output = redactor.sanitize(&input, 4096);
            assert_eq!(output, "Failed to read [PATH]: Access denied (os error 5)");
            assert_eq!(redactor.sanitize(&output, 4096), output);
        }
        assert_eq!(
            redactor.sanitize(
                r"C:\Games\first.nds: copy to D:\Games Library\second.nds: disk full",
                4096,
            ),
            "[PATH]: copy to [PATH]: disk full",
        );
    }

    #[test]
    fn quoted_windows_paths_redact_spaces_and_alternate_streams_as_a_whole() {
        let redactor = Redactor::from_app_data_root(Path::new("/"));
        for path in [
            r"C:\Private Games\title.nds:private stream:$DATA",
            r"\\game-server\Private Library\title.nds:private stream:$DATA",
            r"C:\Private Games\title.nds: private stream:$DATA",
        ] {
            for quote in ['\'', '"'] {
                let input = format!("Failed to read {quote}{path}{quote}: Access denied");
                let output = redactor.sanitize(&input, 4096);
                assert_eq!(
                    output,
                    format!("Failed to read {quote}[PATH]{quote}: Access denied")
                );
                assert_eq!(redactor.sanitize(&output, 4096), output);
            }
        }
    }

    #[test]
    fn quoted_secret_phrases_are_removed_as_a_whole_and_redaction_is_idempotent() {
        let redactor = Redactor::from_app_data_root(Path::new("/"));
        let input = r#"{ "password": "private phrase with spaces", "cookie": "first=secret; second=another" }"#;
        let output = redactor.sanitize(input, 4096);
        for secret in ["private phrase", "first=secret", "second=another"] {
            assert!(!output.contains(secret));
        }
        assert_eq!(redactor.sanitize(&output, 4096), output);
        assert!(serde_json::from_str::<serde_json::Value>(&output).is_ok());
    }

    #[test]
    fn redacts_credentials_paths_jwts_and_app_data_username() {
        let redactor = Redactor::from_app_data_root(Path::new(
            r"C:\Users\secret-user\AppData\Roaming\LanGame OS",
        ));
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1c2VyLTEyMyJ9.abcdefghijklmnop";
        let input = format!(
            r#"Bearer abc.def password=hunter2 private_key:'pem' token=abc {jwt} C:\Users\secret-user\Games\room.log /home/secret-user/log.txt secret-user"#
        );
        let output = redactor.sanitize(&input, 4096);
        for forbidden in [
            "abc.def",
            "hunter2",
            "pem",
            jwt,
            "C:\\Users",
            "/home/",
            "secret-user",
        ] {
            assert!(!output.contains(forbidden), "leaked {forbidden}: {output}");
        }
    }

    #[test]
    fn account_ids_and_steam_ids_are_redacted() {
        let redactor = Redactor::from_app_data_root(Path::new("/"));
        let steam64 = "76561198000000000";
        let input = format!(
            "login account_id=acc-9f3c steamid64={steam64} SteamID=STEAM_0:1:12345 accountId: 'user-42' load account: connection refused"
        );
        let output = redactor.sanitize(&input, 4096);
        for forbidden in ["acc-9f3c", steam64, "STEAM_0:1:12345", "user-42"] {
            assert!(!output.contains(forbidden), "leaked {forbidden}: {output}");
        }
        assert!(output.contains("load account: connection refused"));
        let mut value = serde_json::json!({
            "accountId": "acc-9f3c",
            "steamId64": 76561198000000000_u64,
            "detail": format!("stderr steamid={steam64}")
        });
        redactor.sanitize_value(&mut value, 4096);
        assert_eq!(value["accountId"], "[REDACTED]");
        assert_eq!(value["steamId64"], "[REDACTED]");
        assert!(!value["detail"].as_str().unwrap().contains(steam64));
        assert_eq!(redactor.sanitize(&output, 4096), output);
    }
}

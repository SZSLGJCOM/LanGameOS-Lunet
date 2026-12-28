//! `lunet-host-ui [--state-dir DIR] [--page overview|devices|settings|diagnostics] [--approve ID]`

use std::{
    ffi::OsString,
    hash::{Hash, Hasher},
    path::PathBuf,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Page {
    Overview,
    Devices,
    Settings,
    Diagnostics,
}

impl Page {
    fn parse(text: &str) -> Result<Self, String> {
        match text {
            "overview" => Ok(Self::Overview),
            "devices" => Ok(Self::Devices),
            "settings" => Ok(Self::Settings),
            "diagnostics" => Ok(Self::Diagnostics),
            other => Err(format!("未知页面：{other}")),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Devices => "devices",
            Self::Settings => "settings",
            Self::Diagnostics => "diagnostics",
        }
    }
}

/// What a launch asks for; a second launch forwards it to the running window.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub page: Option<Page>,
    /// Open the pairing approval window for this request id (only the id is passed).
    pub approve: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub state_dir: PathBuf,
    pub request: Request,
}

/// lunet-host's default (`%LOCALAPPDATA%\LanGame\LunetHost`).
pub fn default_state_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|root| root.join("LanGame").join("LunetHost"))
        .unwrap_or_else(|| PathBuf::from("lunet-host-state"))
}

pub const USAGE: &str = "用法：lunet-host-ui [--state-dir 目录] [--page overview|devices|settings|diagnostics] [--approve 请求编号]";

impl Args {
    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut state_dir = None;
        let mut request = Request {
            page: None,
            approve: None,
        };
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            let name = argument.to_str().ok_or(USAGE)?.to_owned();
            let mut value = || arguments.next().ok_or_else(|| format!("{name} 需要一个值；{USAGE}"));
            match name.as_str() {
                "--state-dir" => state_dir = Some(PathBuf::from(value()?)),
                "--page" => {
                    request.page = Some(Page::parse(value()?.to_str().ok_or(USAGE)?)?)
                }
                "--approve" => {
                    let id = value()?;
                    let id = id.to_str().ok_or(USAGE)?;
                    request.approve = Some(crate::bridge::request_id(id)?);
                }
                _ => return Err(format!("未知参数 {name}；{USAGE}")),
            }
        }
        let state_dir = match state_dir {
            Some(path) if path.is_absolute() => path,
            Some(path) => std::env::current_dir()
                .map_err(|error| error.to_string())?
                .join(path),
            None => default_state_dir(),
        };
        Ok(Self { state_dir, request })
    }

    /// Stable per state directory, for the single-instance mutex and its activation file.
    pub fn instance_key(&self) -> String {
        let text = self.state_dir.to_string_lossy().to_lowercase();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }

    pub fn uses_default_state_dir(&self) -> bool {
        self.state_dir == default_state_dir()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Result<Args, String> {
        Args::parse(words.iter().map(OsString::from))
    }

    #[test]
    fn defaults_to_the_host_state_directory_and_overview() {
        let args = parse(&[]).unwrap();
        assert_eq!(args.state_dir, default_state_dir());
        assert_eq!(args.request.page, None);
        assert!(args.uses_default_state_dir());
    }

    #[test]
    fn page_state_dir_and_approval_are_read() {
        let dir = std::env::temp_dir().join("lunet-ui-args");
        let args = parse(&[
            "--state-dir",
            dir.to_str().unwrap(),
            "--page",
            "settings",
            "--approve",
            "9F1C2D3E-0000-4000-8000-000000000001",
        ])
        .unwrap();
        assert_eq!(args.state_dir, dir);
        assert_eq!(args.request.page, Some(Page::Settings));
        assert_eq!(
            args.request.approve.as_deref(),
            Some("9f1c2d3e-0000-4000-8000-000000000001")
        );
        assert_eq!(args.instance_key(), args.clone().instance_key());
        assert_ne!(args.instance_key(), parse(&[]).unwrap().instance_key());
    }

    #[test]
    fn bad_arguments_are_refused() {
        assert!(parse(&["--page", "admin"]).is_err());
        // A bare 32-hex confirmation code is not a request id.
        assert!(parse(&["--approve", "0123456789abcdef0123456789abcdef"]).is_err());
        assert!(parse(&["--approve", "not-an-id"]).is_err());
        assert!(parse(&["--state-dir"]).is_err());
        assert!(parse(&["--devtools"]).is_err());
    }
}

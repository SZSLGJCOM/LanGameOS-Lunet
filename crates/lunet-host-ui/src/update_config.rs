//! The release builder and runtime enforce the same trust boundary.
use ed25519_dalek::VerifyingKey;
use serde::Deserialize;
use url::Url;

pub const MAX_DOCUMENT: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    schema: u8,
    public_key: String,
    pub feeds: Feeds,
    trusted_hosts: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feeds {
    pub stable: Vec<String>,
    pub beta: Option<Vec<String>>,
}

pub fn decode<const N: usize>(input: &str) -> Result<[u8; N], String> {
    if input.len() != N * 2 || input.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err("十六进制长度或大小写错误".into());
    }
    let mut bytes = [0; N];
    hex::decode_to_slice(input, &mut bytes).map_err(|_| "十六进制格式错误")?;
    Ok(bytes)
}

impl Config {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_DOCUMENT as usize {
            return Err("更新配置超过 64 KiB".into());
        }
        let config: Self = serde_json::from_slice(bytes).map_err(|_| "更新配置格式错误")?;
        if config.schema != 1 || !(1..=32).contains(&config.trusted_hosts.len()) {
            return Err("不支持的更新配置版本或域名数量".into());
        }
        config.key()?;
        for (i, host) in config.trusted_hosts.iter().enumerate() {
            let parsed = url::Host::parse(host).map_err(|_| "更新域名格式错误")?;
            if !matches!(parsed, url::Host::Domain(ref name) if name == host)
                || config.trusted_hosts[..i].contains(host)
                || host.ends_with(".local")
                || host.ends_with(".localhost")
                || host.starts_with("127.")
                || !host.contains('.')
                || host.len() > 253
                || host.split('.').any(|label| {
                    !(1..=63).contains(&label.len())
                        || label.starts_with('-')
                        || label.ends_with('-')
                        || !label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            {
                return Err("更新配置必须指定完整小写域名".into());
            }
        }
        config.sources(&config.feeds.stable)?;
        if let Some(beta) = &config.feeds.beta {
            config.sources(beta)?;
            if beta.iter().any(|url| config.feeds.stable.contains(url)) {
                return Err("稳定版和测试版需要各自的更新清单".into());
            }
        }
        Ok(config)
    }

    pub fn key(&self) -> Result<VerifyingKey, String> {
        let key =
            VerifyingKey::from_bytes(&decode(&self.public_key)?).map_err(|_| "更新公钥格式错误")?;
        if key.is_weak() {
            return Err("更新公钥无效".into());
        }
        Ok(key)
    }

    pub fn sources(&self, values: &[String]) -> Result<Vec<String>, String> {
        if !(2..=8).contains(&values.len()) {
            return Err("每组更新地址需要 2 至 8 个来源".into());
        }
        let mut origins = Vec::new();
        for (i, value) in values.iter().enumerate() {
            if value.len() > 4096 || !value.is_ascii() || value.contains(['?', '@', '#']) {
                return Err("清单中的更新地址无效".into());
            }
            let url = self.url(value)?;
            // Aliases only align provider order. Each hostname still needs explicit trust.
            let host = match url.domain().ok_or("更新地址缺少域名")? {
                "raw.githubusercontent.com" => "github.com",
                "api.gitcode.com" => "gitcode.com",
                domain => domain,
            };
            origins.push(host.to_owned());
            if values[..i].contains(value) {
                return Err("更新地址重复".into());
            }
        }
        if origins.iter().all(|host| host == &origins[0]) {
            return Err("需要两个独立的更新来源".into());
        }
        Ok(origins)
    }

    pub fn url(&self, value: &str) -> Result<Url, String> {
        let parsed = Url::parse(value).map_err(|_| "更新地址格式错误")?;
        if !value.starts_with("https://")
            || value.len() > 8192
            || value.contains('\\')
            || value.bytes().any(|b| b <= b' ' || b == 127)
            || parsed.port_or_known_default() != Some(443)
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.fragment().is_some()
            || !self
                .trusted_hosts
                .iter()
                .any(|host| Some(host.as_str()) == parsed.domain())
        {
            return Err("更新地址不在受信 HTTPS 来源内".into());
        }
        Ok(parsed)
    }
}

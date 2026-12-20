//! Per-profile proxy configuration.
//!
//! When a profile has a proxy set, every network byte of that worker process
//! must leave only through that proxy. Other profiles are unaffected.
use serde::{Deserialize, Serialize};

/// Supported proxy protocols (shown in the profile UI dropdown).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyProtocol {
    Http,
    Https,
    Socks5,
    Socks4,
}

impl ProxyProtocol {
    pub fn AsStr(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks5 => "socks5",
            Self::Socks4 => "socks4",
        }
    }

    pub fn FromStr(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "http" => Some(Self::Http),
            "https" => Some(Self::Https),
            "socks5" | "socks" => Some(Self::Socks5),
            "socks4" => Some(Self::Socks4),
            _ => None,
        }
    }
}

impl Default for ProxyProtocol {
    fn default() -> Self {
        Self::Http
    }
}

/// Full optional proxy settings attached to one account/profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProxyConfig {
    /// When false the profile uses a direct connection (no proxy).
    #[serde(default)]
    pub Enabled: bool,
    #[serde(default)]
    pub Protocol: ProxyProtocol,
    /// Host or IP of the proxy server (required when Enabled).
    #[serde(default)]
    pub Host: String,
    /// Port 1..=65535.
    #[serde(default)]
    pub Port: u16,
    /// Optional username for proxy authentication.
    #[serde(default)]
    pub Username: String,
    /// Optional password for proxy authentication.
    #[serde(default)]
    pub Password: String,
    /// Optional non-standard path or extra query (rare HTTP proxies).
    #[serde(default)]
    pub Path: String,
    /// Force remote DNS resolution through the proxy (SOCKS5 only).
    #[serde(default)]
    pub RemoteDns: bool,
    /// Optional list of hosts that must still go direct (empty by default —
    /// when proxy is enabled, Roblox traffic never bypasses it).
    #[serde(default)]
    pub Bypass: Vec<String>,
}

impl ProxyConfig {
    /// Validate and normalise. Empty host or zero port while Enabled is an error.
    pub fn Validate(&self) -> Result<(), String> {
        if !self.Enabled {
            return Ok(());
        }
        let Host = self.Host.trim();
        if Host.is_empty() {
            return Err("Proxy host is required when the proxy is enabled".into());
        }
        if Host.len() > 253 || Host.contains([' ', '\r', '\n', '\t']) {
            return Err("Proxy host is invalid".into());
        }
        if self.Port == 0 {
            return Err("Proxy port must be between 1 and 65535".into());
        }
        if self.Username.len() > 256 || self.Password.len() > 256 {
            return Err("Proxy credentials are too long".into());
        }
        if self.Path.len() > 512 {
            return Err("Proxy path is too long".into());
        }
        Ok(())
    }

    /// Build a URL suitable for ureq / reqwest / ALL_PROXY.
    /// Example: `socks5://user:pass@1.2.3.4:1080` or `http://1.2.3.4:8080`.
    pub fn ToUrl(&self) -> Result<String, String> {
        self.Validate()?;
        if !self.Enabled {
            return Err("Proxy is not enabled".into());
        }
        let Scheme = self.Protocol.AsStr();
        let Host = self.Host.trim();
        let Auth = if self.Username.is_empty() {
            String::new()
        } else {
            let User = PercentEncode(&self.Username);
            let Pass = PercentEncode(&self.Password);
            format!("{User}:{Pass}@")
        };
        let Path = if self.Path.is_empty() {
            String::new()
        } else if self.Path.starts_with('/') {
            self.Path.clone()
        } else {
            format!("/{}", self.Path)
        };
        Ok(format!("{Scheme}://{Auth}{Host}:{}{Path}", self.Port))
    }

    /// Serialise for a private handoff file (one worker, 0600).
    pub fn ToHandoffJson(&self) -> Result<String, String> {
        self.Validate()?;
        serde_json::to_string(self).map_err(|E| format!("Could not encode proxy config: {E}"))
    }

    pub fn FromHandoffJson(Raw: &str) -> Result<Self, String> {
        let Config: Self =
            serde_json::from_str(Raw.trim()).map_err(|E| format!("Invalid proxy handoff: {E}"))?;
        Config.Validate()?;
        Ok(Config)
    }

    /// Public view: never expose the password to the UI list.
    pub fn PublicView(&self) -> ProxyConfigView {
        ProxyConfigView {
            Enabled: self.Enabled,
            Protocol: self.Protocol,
            Host: self.Host.clone(),
            Port: self.Port,
            Username: self.Username.clone(),
            HasPassword: !self.Password.is_empty(),
            Path: self.Path.clone(),
            RemoteDns: self.RemoteDns,
            Bypass: self.Bypass.clone(),
        }
    }
}

fn PercentEncode(Input: &str) -> String {
    let mut Out = String::with_capacity(Input.len());
    for Byte in Input.bytes() {
        match Byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                Out.push(Byte as char);
            }
            _ => Out.push_str(&format!("%{Byte:02X}")),
        }
    }
    Out
}

/// Safe-for-UI projection of [`ProxyConfig`] (password is never sent).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyConfigView {
    pub Enabled: bool,
    pub Protocol: ProxyProtocol,
    pub Host: String,
    pub Port: u16,
    pub Username: String,
    pub HasPassword: bool,
    pub Path: String,
    pub RemoteDns: bool,
    pub Bypass: Vec<String>,
}

#[cfg(test)]
mod Tests {
    use super::*;

    #[test]
    fn UrlWithAuth() {
        let Config = ProxyConfig {
            Enabled: true,
            Protocol: ProxyProtocol::Socks5,
            Host: "10.0.0.1".into(),
            Port: 1080,
            Username: "user".into(),
            Password: "p@ss".into(),
            ..Default::default()
        };
        let Url = Config.ToUrl().unwrap();
        assert!(Url.starts_with("socks5://user:"));
        assert!(Url.contains("10.0.0.1:1080"));
    }

    #[test]
    fn DisabledIsOk() {
        let Config = ProxyConfig::default();
        assert!(Config.Validate().is_ok());
        assert!(Config.ToUrl().is_err());
    }

    #[test]
    fn EnabledRequiresHostAndPort() {
        let mut Config = ProxyConfig {
            Enabled: true,
            Port: 8080,
            ..Default::default()
        };
        assert!(Config.Validate().is_err());
        Config.Host = "proxy.example".into();
        assert!(Config.Validate().is_ok());
    }
}

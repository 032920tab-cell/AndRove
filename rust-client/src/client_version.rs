//! Live Roblox client version and per-profile User-Agent identity.
//!
//! The claimed platform (WindowsPlayer / MacPlayer / AndroidApp / iPhoneApp)
//! comes from the profile via `ROVE_CLIENT_PLATFORM` (set by the launcher).

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use serde_json::Value;

const ENDPOINT_HOST: &str = "clientsettings.roblox.com";
pub const FALLBACK_VERSION: &str = "0.751.0.7511587";
const TTL: Duration = Duration::from_secs(6 * 60 * 60);
const FAILURE_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientPlatform { Windows, Macos, Android, Ios }

impl ClientPlatform {
    pub fn FromEnvOrDefault() -> Self {
        match std::env::var("ROVE_CLIENT_PLATFORM").unwrap_or_default().to_ascii_lowercase().as_str() {
            "windows" | "windowsplayer" | "win" => Self::Windows,
            "android" | "androidapp" => Self::Android,
            "ios" | "iphone" | "iphoneapp" | "ipad" => Self::Ios,
            "macos" | "mac" | "macplayer" | "darwin" => Self::Macos,
            _ => Self::Macos,
        }
    }
    pub fn PlayerName(self) -> &'static str {
        match self {
            Self::Windows => "WindowsPlayer",
            Self::Macos => "MacPlayer",
            Self::Android => "AndroidApp",
            Self::Ios => "iPhoneApp",
        }
    }
    pub fn AgentPrefix(self) -> &'static str {
        match self {
            Self::Windows => "Roblox/WinInet",
            Self::Macos => "Roblox/Darwin",
            Self::Android => "Roblox/AndroidApp",
            Self::Ios => "Roblox/iPhoneApp",
        }
    }
}

struct Cached { version: String, fetched: Instant, ok: bool, platform: String }

fn cache() -> &'static Mutex<Option<Cached>> {
    static CACHE: OnceLock<Mutex<Option<Cached>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

pub fn valid_version(text: &str) -> bool {
    !text.is_empty() && text.len() <= 32 && text.split('.').count() == 4
        && text.split('.').all(|part| !part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Legacy static-looking agent used by network.rs RobloxHeaders path.
pub fn agent_prefix() -> String {
    ClientPlatform::FromEnvOrDefault().AgentPrefix().to_string()
}

/// Kept for call sites that historically used a const; now platform-aware.
#[allow(non_upper_case_globals)]
pub fn AGENT_PREFIX() -> String { agent_prefix() }

pub fn user_agent() -> String {
    let Platform = ClientPlatform::FromEnvOrDefault();
    format!("{} RobloxApp/{} ({})", Platform.AgentPrefix(), current_version(), Platform.PlayerName())
}

pub fn current_version() -> String {
    let Platform = ClientPlatform::FromEnvOrDefault();
    let PlatformName = Platform.PlayerName().to_owned();
    let fresh = {
        let guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().filter(|entry| entry.platform == PlatformName
            && entry.fetched.elapsed() < if entry.ok { TTL } else { FAILURE_TTL })
            .map(|entry| entry.version.clone())
    };
    if let Some(version) = fresh { return version; }
    let fetched = fetch(Platform.PlayerName());
    let version = fetched.clone().unwrap_or_else(|| FALLBACK_VERSION.to_owned());
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(Cached { version: version.clone(), fetched: Instant::now(), ok: fetched.is_some(), platform: PlatformName });
    version
}

pub fn known_version() -> String {
    cache().lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|e| e.version.clone()).unwrap_or_else(|| FALLBACK_VERSION.to_owned())
}

pub fn invalidate() { *cache().lock().unwrap_or_else(|e| e.into_inner()) = None; }

pub fn seed(version: &str) {
    if !valid_version(version) { return; }
    let Platform = ClientPlatform::FromEnvOrDefault();
    *cache().lock().unwrap_or_else(|e| e.into_inner()) = Some(Cached {
        version: version.to_owned(), fetched: Instant::now(), ok: true, platform: Platform.PlayerName().to_owned(),
    });
}

fn fetch(PlayerName: &str) -> Option<String> {
    let url = format!("https://{ENDPOINT_HOST}/v2/client-version/{PlayerName}");
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(6)).build();
    let response = agent.get(url.as_str()).call().ok()?;
    let body: Value = serde_json::from_reader(response.into_reader()).ok()?;
    let version = body.get("version").and_then(Value::as_str)?.to_owned();
    valid_version(&version).then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn platform_names() {
        assert_eq!(ClientPlatform::Windows.PlayerName(), "WindowsPlayer");
        assert_eq!(ClientPlatform::Macos.PlayerName(), "MacPlayer");
    }
}

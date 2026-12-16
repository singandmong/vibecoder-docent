//! 서버 설정과 환경변수(계획 §3.6). `DOCENT_HOME`, `DOCENT_PORT`, `DOCENT_HOST`, `DOCENT_PEERS`, `HOME`. 비밀값(`TYPESAFE_API_KEY` 등)은 `secret.rs` 가 읽는다.
//! 값은 환경변수가 `config.json` 보다 앞서고, 둘 다 없으면 기본값이다(`app/server.mjs:59-71`).
use std::path::{Path, PathBuf};

use docent_core::i18n::{Lang, configured_language, initial_language, os_language, t};
use docent_core::js::{JsObject, JsValue, trim};

use crate::jev::JevConfig;

/// 환경변수 읽기. 시험에서 가짜로 바꿀 수 있게 함수로 받는다.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

pub fn process_env(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

/// 운영체제의 홈 폴더(Windows 는 `USERPROFILE`). `~/.docent` 의 기본 자리다.
// ponytail: passwd 항목으로 물러나는 길은 없다. HOME 이 없는 환경이 보고되면 libc getpwuid_r 를 붙인다.
pub fn os_home(env: Env) -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env(var).map(PathBuf::from)
}

/// 상태 폴더. `DOCENT_HOME`, 없으면 OS 홈의 `.docent`. 세션 폴더의 홈(`HOME`)과는 따로다.
pub fn docent_home(env: Env) -> Result<PathBuf, String> {
    match env("DOCENT_HOME") {
        Some(home) => Ok(PathBuf::from(home)),
        None => os_home(env).map(|home| home.join(".docent")).ok_or_else(|| t(home_language(None), "server.settings.no_home").to_string()),
    }
}

/// 이 상태 폴더의 화면 언어(ADR 0095 1절, config 에 쓰지 않는다): config 언어, 없으면 처음 정하기 결과. 폴더를 모르면 OS 언어.
/// CLI 출력과 서버 시작 전 오류가 쓴다. config 에 언어가 있으면 OS 언어를 읽지 않는다.
pub fn home_language(home: Option<&Path>) -> Lang {
    match home {
        Some(home) => configured_language(home).unwrap_or_else(|| initial_language(home, os_language().as_deref())),
        None => os_language().map_or(Lang::En, |tag| Lang::from_os(&tag)),
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub docent_home: PathBuf,
    /// 세션 폴더(`.claude`, `.omp` …)를 찾는 홈. `HOME`, 없으면 OS 홈. 모든 OS 에서 `HOME` 이 먼저다.
    pub sessions_home: Option<PathBuf>,
    pub port: u16,
    /// `DOCENT_HOST` 나 config.json 의 host 그대로(`tailscale` 포함).
    pub host_input: String,
    /// 늘 여는 주소. `tailscale` 은 loopback 이다.
    pub host: String,
    /// config.json 의 host. Host 헤더를 알아보는 데 쓴다.
    pub config_host: Option<String>,
    pub config: JsValue,
    /// 환경변수 `DOCENT_PEERS`. config.json 의 같은 이름보다 앞선다.
    pub env_peers: JsObject,
    /// `DOCENT_HOST` 가 정해졌는가. 옛 config host=tailscale 을 옮길지 볼 때 쓴다.
    pub env_host: bool,
    /// `TYPESAFE_URL`, `TYPESAFE_MODEL`.
    pub jev_config: JevConfig,
    pub open_on_listen: bool,
    /// 모바일 릴레이 서버의 WebSocket 주소(`ws://` 나 `wss://`). `DOCENT_RELAY_URL`, 없으면 config.json `relayUrl`, 그것도 없으면 `DEFAULT_RELAY_URL`.
    pub relay_url: String,
    /// 페어링 QR 이 여는 PWA 주소. `DOCENT_RELAY_APP_URL`, 없으면 config.json `relayAppUrl`, 그것도 없으면 `DEFAULT_RELAY_APP_URL`.
    pub relay_app_url: String,
}

/// JS 의 `Number(text)` 중 포트에 쓰이는 꼴: 십진(부호, 소수, 지수)과 접두어 `0x`/`0o`/`0b`(부호 없음). 빈 글은 0, 읽지 못하면 NaN.
fn js_number(text: &str) -> f64 {
    let text = trim(text);
    if text.is_empty() {
        return 0.0;
    }
    let radix = match text.get(..2).map(str::to_ascii_lowercase).as_deref() {
        Some("0x") => 16,
        Some("0o") => 8,
        Some("0b") => 2,
        _ => 0,
    };
    if radix != 0 {
        let digits = &text[2..];
        if digits.is_empty() {
            return f64::NAN;
        }
        return digits.chars().try_fold(0.0, |n, c| c.to_digit(radix).map(|d| n * f64::from(radix) + f64::from(d))).unwrap_or(f64::NAN);
    }
    let plain = text.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'));
    if plain { text.parse().unwrap_or(f64::NAN) } else { f64::NAN }
}

fn port_of(value: f64) -> Option<u16> {
    (value.fract() == 0.0 && (0.0..=65535.0).contains(&value)).then_some(value as u16)
}

/// 환경변수 `DOCENT_PEERS` 의 "이름=URL,이름=URL"(`parsePeers(env, {})`).
fn env_peers(text: Option<&str>) -> JsObject {
    let mut peers = JsObject::new();
    for part in text.unwrap_or("").split(',') {
        let Some((name, url)) = part.split_once('=') else { continue };
        let name = trim(name);
        if !name.is_empty() {
            peers.set(name, JsValue::str(trim(url)));
        }
    }
    peers
}

/// 따로 정하지 않았을 때 쓰는 릴레이 서버와 휴대폰 화면 주소(ADR 0118, 화면 주소는 ADR 0120, 릴레이 주소는 ADR 0122).
pub const DEFAULT_RELAY_URL: &str = "wss://docent-relay.seongq.workers.dev";
pub const DEFAULT_RELAY_APP_URL: &str = "https://vibecoder-docent.pages.dev";

impl Settings {
    pub fn resolve(env: Env, docent_home: PathBuf, config: JsValue) -> Result<Self, String> {
        let port = match env("DOCENT_PORT") {
            Some(text) => js_number(&text),
            None => match config.get("port") {
                JsValue::Number(n) => *n,
                JsValue::String(s) => js_number(&s.to_utf8_lossy()),
                JsValue::Undefined | JsValue::Null => 4747.0,
                _ => f64::NAN,
            },
        };
        let config_host = config.get("host").as_str().map(|h| h.to_utf8_lossy());
        let host_input = env("DOCENT_HOST").or_else(|| config_host.clone()).unwrap_or_else(|| "127.0.0.1".to_string());
        // host=tailscale 은 loopback 에 더해 테일스케일 주소에도 여는 뜻이다. 테일스케일 주소는 늦게 생길 수 있어 따로 연다.
        let host = if host_input == "tailscale" { "127.0.0.1".to_string() } else { host_input.clone() };
        // 빈 글은 정하지 않은 것과 같다. 끝의 `/` 는 떼어 `<주소>/v1/ws` 로 붙인다.
        let url = |var: &str, key: &str, default: &str| {
            let set = |text: String| Some(trim(&text).trim_end_matches('/').to_string()).filter(|v| !v.is_empty());
            env(var).and_then(&set).or_else(|| config.get(key).as_str().map(|v| v.to_utf8_lossy()).and_then(&set)).unwrap_or_else(|| default.to_string())
        };
        Ok(Self {
            relay_url: url("DOCENT_RELAY_URL", "relayUrl", DEFAULT_RELAY_URL),
            relay_app_url: url("DOCENT_RELAY_APP_URL", "relayAppUrl", DEFAULT_RELAY_APP_URL),
            sessions_home: env("HOME").map(PathBuf::from).or_else(|| os_home(env)),
            port: port_of(port).ok_or_else(|| t(home_language(Some(&docent_home)), "server.settings.bad_port").to_string())?,
            env_peers: env_peers(env("DOCENT_PEERS").as_deref()),
            env_host: env("DOCENT_HOST").is_some(),
            jev_config: JevConfig::from_env(env),
            open_on_listen: env("DOCENT_ON_LISTEN").as_deref() == Some("open"),
            docent_home,
            host_input,
            host,
            config_host,
            config,
        })
    }

    /// 늘 여는 주소들. loopback 은 항상 들어간다.
    pub fn listen_hosts(&self) -> Vec<String> {
        if self.host == "127.0.0.1" { vec![self.host.clone()] } else { vec![self.host.clone(), "127.0.0.1".to_string()] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use docent_core::js::parse;
    use std::collections::HashMap;

    fn resolve(env: &[(&str, &str)], config: &str) -> Result<Settings, String> {
        let mut map: HashMap<String, String> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        // OS 홈은 Windows 에서 USERPROFILE 이다(`os_home`). 시험은 HOME 만 적어도 되게 같은 값을 준다.
        if let Some(home) = map.get("HOME").cloned() {
            map.entry("USERPROFILE".to_string()).or_insert(home);
        }
        let get = |name: &str| map.get(name).cloned();
        Settings::resolve(&get, docent_home(&get)?, parse(config).unwrap())
    }

    #[test]
    fn env_beats_config_beats_default() {
        let d = resolve(&[("HOME", "/h")], "{}").unwrap();
        assert_eq!((d.port, d.host.as_str(), d.docent_home.as_path()), (4747, "127.0.0.1", std::path::Path::new("/h/.docent")));
        let c = resolve(&[("HOME", "/h")], r#"{"port":5000,"host":"0.0.0.0"}"#).unwrap();
        assert_eq!((c.port, c.host.as_str(), c.listen_hosts()), (5000, "0.0.0.0", vec!["0.0.0.0".to_string(), "127.0.0.1".to_string()]));
        let e = resolve(&[("DOCENT_PORT", "6000"), ("DOCENT_HOST", "tailscale"), ("DOCENT_HOME", "/s"), ("HOME", "/h")], r#"{"port":5000}"#).unwrap();
        assert_eq!((e.port, e.host.as_str(), e.host_input.as_str()), (6000, "127.0.0.1", "tailscale"));
        assert_eq!(e.docent_home, PathBuf::from("/s"));
        assert_eq!(e.sessions_home, Some(PathBuf::from("/h")));
    }

    #[test]
    fn relay_urls_follow_env_then_config_then_hosted_default() {
        let d = resolve(&[("HOME", "/h"), ("DOCENT_RELAY_URL", " ")], "{}").unwrap();
        assert_eq!((d.relay_url.as_str(), d.relay_app_url.as_str()), (DEFAULT_RELAY_URL, DEFAULT_RELAY_APP_URL));
        let c = resolve(&[("HOME", "/h"), ("DOCENT_RELAY_APP_URL", "https://app.example/")], r#"{"relayUrl":"ws://127.0.0.1:8787/","relayAppUrl":"https://ignored.example"}"#).unwrap();
        assert_eq!((c.relay_url.as_str(), c.relay_app_url.as_str()), ("ws://127.0.0.1:8787", "https://app.example"));
        // 빈 환경변수는 config.json 의 주소를 가리지 않는다.
        let e = resolve(&[("HOME", "/h"), ("DOCENT_RELAY_URL", "")], r#"{"relayUrl":"wss://mine.example"}"#).unwrap();
        assert_eq!(e.relay_url, "wss://mine.example");
    }

    #[test]
    fn port_follows_javascript_number() {
        assert_eq!(resolve(&[("HOME", "/h"), ("DOCENT_PORT", "")], "{}").unwrap().port, 0);
        assert!(resolve(&[("HOME", "/h"), ("DOCENT_PORT", "abc")], "{}").is_err());
        assert!(resolve(&[("HOME", "/h"), ("DOCENT_PORT", "70000")], "{}").is_err());
        // 0x, 0o, 0b 접두어는 `Number()` 처럼 받는다(부호는 안 된다).
        let port = |text: &str| resolve(&[("HOME", "/h"), ("DOCENT_PORT", text)], "{}").map(|s| s.port);
        assert_eq!(port("0x10"), Ok(16));
        assert_eq!(port("0X1F90"), Ok(8080));
        assert_eq!(port("0o17"), Ok(15));
        assert_eq!(port("0b101"), Ok(5));
        assert_eq!(port(" 8080 "), Ok(8080));
        for bad in ["0x", "0xg", "-0x10", "0o8", "0b2", "1e5"] {
            assert!(port(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn env_peers_keep_first_equals_and_skip_junk() {
        let s = resolve(&[("HOME", "/h"), ("DOCENT_PEERS", "b=http://x, c = http://y=z,junk,=u")], "{}").unwrap();
        assert_eq!(docent_core::js::stringify(&JsValue::Object(s.env_peers)).unwrap(), r#"{"b":"http://x","c":"http://y=z"}"#);
    }
}

//! 서버 설정과 환경변수(계획 §3.6). `DOCENT_HOME`, `DOCENT_PORT`, `DOCENT_HOST`, `DOCENT_PEERS`, `TYPESAFE_API_KEY`, `HOME`.
//! 값은 환경변수가 `config.json` 보다 앞서고, 둘 다 없으면 기본값이다(`app/server.mjs:59-71`).
use std::path::PathBuf;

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
        None => os_home(env).map(|home| home.join(".docent")).ok_or_else(|| "홈 폴더를 찾지 못했어요. DOCENT_HOME 을 정해 주세요.".to_string()),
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
    /// 환경변수 `DOCENT_PEERS` 가 config.json 의 같은 이름보다 앞선다. 준비 줄에 이름만 쓴다.
    pub peer_names: Vec<String>,
    pub jev: bool,
    /// `TYPESAFE_API_KEY`, `TYPESAFE_URL`, `TYPESAFE_MODEL`.
    pub jev_config: JevConfig,
    pub open_on_listen: bool,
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

fn port_of(value: f64) -> Result<u16, String> {
    if value.fract() == 0.0 && (0.0..=65535.0).contains(&value) {
        Ok(value as u16)
    } else {
        Err("포트는 0~65535 사이의 정수여야 해요.".to_string())
    }
}

/// `{...config.peers, ...DOCENT_PEERS}` 의 이름 차례. 환경변수는 "이름=URL,이름=URL" 꼴이다(`parsePeers`).
fn peer_names(env_peers: Option<&str>, from_config: &JsValue) -> Vec<String> {
    let mut peers = JsObject::new();
    if let Some(o) = from_config.as_object() {
        peers.spread(&JsValue::Object(o.clone()));
    }
    for part in env_peers.unwrap_or("").split(',') {
        let Some((name, url)) = part.split_once('=') else { continue };
        let name = trim(name);
        if !name.is_empty() {
            peers.set(name, JsValue::str(trim(url)));
        }
    }
    peers.iter().map(|(k, _)| k.to_utf8_lossy()).collect()
}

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
        Ok(Self {
            sessions_home: env("HOME").map(PathBuf::from).or_else(|| os_home(env)),
            port: port_of(port)?,
            peer_names: peer_names(env("DOCENT_PEERS").as_deref(), config.get("peers")),
            jev: env("TYPESAFE_API_KEY").is_some_and(|k| !k.is_empty()),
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
        let map: HashMap<String, String> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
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
    fn peer_names_put_config_first_and_env_overrides_in_place() {
        let s = resolve(&[("HOME", "/h"), ("DOCENT_PEERS", "b=http://x, c = http://y=z,junk")], r#"{"peers":{"a":"u","b":"v"}}"#).unwrap();
        assert_eq!(s.peer_names, ["a", "b", "c"]);
    }
}

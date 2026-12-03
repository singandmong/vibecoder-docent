//! 짝짓기 코드(`telegram-pair.json`). `docent telegram pair` 가 쓰고 서버가 읽는다. 10분 동안만 쓸 수 있고, 짝짓기가 끝나면 지운다.
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use docent_core::js::{JsValue, parse, stringify_indent};

use crate::jv::{object, s};
use crate::store::write_atomic;

pub const FILE: &str = "telegram-pair.json";
const TTL_MS: f64 = 10.0 * 60_000.0;
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub struct Pair {
    pub code: String,
    /// epoch 밀리초.
    pub expires_at: f64,
}

pub fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64)
}

/// 패딩 없는 base64url. 텔레그램 `start` 인자(`A-Za-z0-9_-`, 64자까지)에 그대로 들어간다.
fn base64url(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

/// 새 코드를 홈의 `telegram-pair.json`(0600)에 쓴다. 이미 있던 코드는 대체한다.
pub async fn create(home: &Path) -> io::Result<Pair> {
    // 무작위 128비트(uuid v4 는 OS 난수로 만든다)에서 22자.
    let code = base64url(uuid::Uuid::new_v4().as_bytes());
    let pair = Pair { code, expires_at: now_ms() + TTL_MS };
    let value = object([("code", s(&pair.code)), ("expiresAt", JsValue::Number(pair.expires_at))]);
    let mut text = stringify_indent(&value, "  ").unwrap_or_default();
    text.push('\n');
    write_atomic(&home.join(FILE), text.as_bytes()).await?;
    Ok(pair)
}

/// 없거나 망가진 파일은 코드가 없는 것이다.
pub async fn read(home: &Path) -> Option<Pair> {
    let text = tokio::fs::read(home.join(FILE)).await.ok()?;
    let raw = parse(&String::from_utf8_lossy(&text)).ok()?;
    let code = raw.get("code").as_str().map(|c| c.to_utf8_lossy()).filter(|c| !c.is_empty())?;
    let JsValue::Number(expires_at) = raw.get("expiresAt") else { return None };
    Some(Pair { code, expires_at: *expires_at })
}

pub async fn remove(home: &Path) -> io::Result<()> {
    match tokio::fs::remove_file(home.join(FILE)).await {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

impl Pair {
    /// 코드가 같고 아직 만료되지 않았는가. 코드는 길이와 무관한 시간으로 견준다.
    pub fn accepts(&self, code: &str, now_ms: f64) -> bool {
        let same = self.code.len() == code.len() && self.code.bytes().zip(code.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0;
        same && now_ms < self.expires_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_matches_the_standard_alphabet() {
        assert_eq!(base64url(b"Man"), "TWFu");
        assert_eq!(base64url(b"Ma"), "TWE");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
    }

    #[tokio::test]
    async fn created_code_is_accepted_only_before_it_expires_and_only_when_equal() {
        let dir = tempfile::tempdir().unwrap();
        let pair = create(dir.path()).await.unwrap();
        assert_eq!(pair.code.len(), 22);
        assert!(pair.code.bytes().all(|b| ALPHABET.contains(&b)));
        let stored = read(dir.path()).await.unwrap();
        assert_eq!((stored.code.as_str(), stored.expires_at), (pair.code.as_str(), pair.expires_at));
        assert!(stored.accepts(&pair.code, now_ms()));
        assert!(!stored.accepts(&pair.code, pair.expires_at));
        assert!(!stored.accepts("x", now_ms()) && !stored.accepts(&format!("{}x", pair.code), now_ms()));
        remove(dir.path()).await.unwrap();
        remove(dir.path()).await.unwrap();
        assert!(read(dir.path()).await.is_none());
    }
}

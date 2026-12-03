//! `telegram.json`(`app/telegram-bot.mjs` 의 `loadState`/`save`). 필드 이름과 배열 모양은 0.x 와 같다.
//! 값은 `JsValue` 그대로 들고 있어 모르는 필드를 잃지 않는다. 읽을 때 모양이 틀린 알려진 필드만 기본값으로 되돌린다.
//! 이 슬라이스(D1)가 다루는 필드: `offset`, `following`, 짝지은 주인이 바뀔 때 비우는 `messages`, `focuses`, `buttons`. 나머지(`style`,
//! `lastCardAt`, `notifiedVersion`, `update`, `version`)의 해석은 D2 가 `get`/`set` 으로 한다.
use std::path::Path;

use docent_core::js::{JsObject, JsValue, parse, stringify_indent};

use crate::jv::{object, s};
use crate::store::write_atomic;

/// 안전한 정수(`Number.isSafeInteger`). 텔레그램의 `update_id` 와 사용자 번호가 이 범위다.
pub(crate) fn safe_int(v: &JsValue) -> Option<i64> {
    match v {
        JsValue::Number(n) if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0 => Some(*n as i64),
        _ => None,
    }
}

pub struct State {
    value: JsValue,
}

fn is_plain_object(v: &JsValue) -> bool {
    matches!(v, JsValue::Object(_))
}

/// 없거나 모양이 틀린 알려진 필드를 0.x 의 `emptyState` 기본값으로 채운다.
fn normalize(obj: &mut JsObject) {
    let following = obj.get("following").filter(|f| f.get("sessionId").as_str().is_some()).map(|f| JsValue::object([("sessionId", f.get("sessionId").clone()), ("explicit", JsValue::Bool(*f.get("explicit") == JsValue::Bool(true)))]));
    obj.set("following", following.unwrap_or(JsValue::Null));
    if !obj.get("offset").is_some_and(|v| safe_int(v).is_some()) {
        obj.set("offset", JsValue::Number(0.0));
    }
    if !obj.get("next").is_some_and(|v| safe_int(v).is_some_and(|n| n > 0)) {
        obj.set("next", JsValue::Number(1.0));
    }
    for key in ["lastCardAt", "focuses", "buttons"] {
        if !obj.get(key).is_some_and(is_plain_object) {
            obj.set(key, object([]));
        }
    }
    match obj.get_mut("messages") {
        Some(JsValue::Array(list)) => list.retain(|m| m.as_array().is_some_and(|pair| pair.get(1).is_some_and(|r| r.get("sessionId").as_str().is_some()))),
        _ => obj.set("messages", JsValue::Array(Vec::new())),
    }
    for key in ["style", "notifiedVersion", "update"] {
        if obj.get(key).is_none() {
            obj.set(key, JsValue::Null);
        }
    }
}

impl State {
    pub fn empty() -> Self {
        let mut obj = JsObject::new();
        normalize(&mut obj);
        Self { value: JsValue::Object(obj) }
    }

    /// 파일을 읽는다. 없으면 빈 상태, 읽지 못하거나 깨졌으면 빈 상태와 로그에 쓸 이유(`config.json` 과 같이 물러난다).
    pub async fn load(path: &Path) -> (Self, Option<String>) {
        let text = match tokio::fs::read(path).await {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::empty(), None),
            Err(e) => return (Self::empty(), Some(format!("상태 파일을 읽지 못해 빈 상태로 시작해요: {e}"))),
        };
        match parse(&text) {
            Ok(mut value) if value.as_object().is_some() => {
                if let Some(obj) = value.as_object_mut() {
                    normalize(obj);
                }
                (Self { value }, None)
            }
            Ok(_) => (Self::empty(), Some("상태 파일이 망가져 빈 상태로 시작해요: 객체가 아니에요".to_string())),
            Err(e) => (Self::empty(), Some(format!("상태 파일이 망가져 빈 상태로 시작해요: {e}"))),
        }
    }

    pub fn get(&self, key: &str) -> &JsValue {
        self.value.get(key)
    }

    pub fn set(&mut self, key: &str, value: JsValue) {
        if let Some(obj) = self.value.as_object_mut() {
            obj.set(key, value);
        }
    }

    /// 다음 `getUpdates` 의 `offset`.
    pub fn offset(&self) -> i64 {
        safe_int(self.get("offset")).unwrap_or(0)
    }

    pub fn advance_offset(&mut self, update_id: i64) {
        let next = self.offset().max(update_id.saturating_add(1));
        self.set("offset", JsValue::Number(next as f64));
    }

    /// 따라가는 세션: `(sessionId, explicit)`.
    pub fn following(&self) -> Option<(String, bool)> {
        let f = self.get("following");
        Some((f.get("sessionId").as_str()?.to_utf8_lossy(), *f.get("explicit") == JsValue::Bool(true)))
    }

    pub fn set_following(&mut self, following: Option<(&str, bool)>) {
        self.set("following", following.map_or(JsValue::Null, |(id, explicit)| JsValue::object([("sessionId", s(id)), ("explicit", JsValue::Bool(explicit))])));
    }

    /// 주인이 바뀌면 이전 주인에게 보낸 메시지와 버튼은 새 주인과 무관하다.
    pub fn reset_for_new_owner(&mut self) {
        self.set("messages", JsValue::Array(Vec::new()));
        self.set("buttons", object([]));
        self.set("focuses", object([]));
    }

    /// 2칸 들여쓰기 + LF 로 원자적으로 교체한다(0600).
    pub async fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut text = stringify_indent(&self.value, "  ").unwrap_or_default();
        text.push('\n');
        write_atomic(path, text.as_bytes()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unknown_fields_survive_a_round_trip_and_bad_shapes_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("telegram.json");
        let raw = r#"{"future":{"a":[1,2]},"offset":"x","following":{"sessionId":"omp:a","explicit":1},"buttons":[],"messages":[[1,{"sessionId":"s"}],[2,{}],"junk"],"next":0}"#;
        tokio::fs::write(&path, raw).await.unwrap();
        let (mut state, problem) = State::load(&path).await;
        assert_eq!(problem, None);
        assert_eq!((state.offset(), state.following()), (0, Some(("omp:a".to_string(), false))));
        state.advance_offset(41);
        state.save(&path).await.unwrap();
        let saved = parse(&tokio::fs::read_to_string(&path).await.unwrap()).unwrap();
        assert_eq!(saved.get("future"), parse(r#"{"a":[1,2]}"#).as_ref().unwrap());
        assert_eq!((saved.get("offset"), saved.get("next"), saved.get("buttons")), (&JsValue::Number(42.0), &JsValue::Number(1.0), &object([])));
        assert_eq!(saved.get("messages").as_array().map(Vec::len), Some(1));
    }

    #[tokio::test]
    async fn missing_file_is_empty_and_broken_file_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("telegram.json");
        assert_eq!(State::load(&path).await.1, None);
        tokio::fs::write(&path, "{ nope").await.unwrap();
        let (state, problem) = State::load(&path).await;
        assert!(problem.is_some_and(|p| p.contains("망가져")));
        assert_eq!((state.offset(), state.following()), (0, None));
    }
}

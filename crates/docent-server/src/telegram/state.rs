//! `telegram.json`(`app/telegram-bot.mjs` 의 `loadState`/`save`). 필드 이름과 배열 모양은 0.x 와 같다.
//! 값은 `JsValue` 그대로 들고 있어 모르는 필드를 잃지 않는다. 읽을 때 모양이 틀린 알려진 필드만 기본값으로 되돌린다.
//! 알려진 필드: `offset`, `following`, `style`, `notify`, `show`, `lastCardAt`, `messages`, `focuses`, `buttons`, `next`, `version`, `notifiedVersion`, `update`.
//! `notify`(알림 범위)와 `show`(카드 머리 항목)는 없으면 기본값으로 읽고, 기본값을 파일에 써 넣지 않는다.
use std::path::Path;

use docent_core::conversations::explain_style;
use docent_core::telegram_format::CardHead;
use docent_core::js::{JsObject, JsValue, parse, stringify_indent};

use crate::jv::{object, s};
use crate::store::write_atomic;

const MESSAGES_MAX: usize = 300;
const FOCUSES_MAX: usize = 50;
const BUTTONS_MAX: usize = 300;
/// 안전한 정수(`Number.isSafeInteger`). 텔레그램의 `update_id` 와 사용자 번호가 이 범위다.
pub(crate) fn safe_int(v: &JsValue) -> Option<i64> {
    match v {
        JsValue::Number(n) if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0 => Some(*n as i64),
        _ => None,
    }
}

pub struct State {
    value: JsValue,
    /// 파일이 있는데 읽지 못했다. 빈 상태를 실제 파일 위에 저장하지 않도록 `save` 를 막는다.
    read_failed: bool,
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
    // 설명 방식은 `explain_style` 이 아는 이름만, 버전과 설치 표식은 모양이 맞을 때만 둔다. `version` 은 없으면 키를 두지 않는다.
    let style_ok = obj.get("style").and_then(JsValue::as_str).is_some_and(|id| explain_style(&id.to_utf8_lossy()).is_some());
    if !style_ok {
        obj.set("style", JsValue::Null);
    }
    // 알림 범위와 카드 머리는 없으면 기본값이라 키를 두지 않는다. 모양이 틀리면 지운다.
    if obj.get("notify").is_some_and(|v| !matches!(v.as_str().map(|n| n.to_utf8_lossy()).as_deref(), Some("all" | "questions"))) {
        obj.remove("notify");
    }
    if obj.get("show").is_some_and(|v| !is_plain_object(v)) {
        obj.remove("show");
    }
    if !obj.get("notifiedVersion").is_some_and(is_version) {
        obj.set("notifiedVersion", JsValue::Null);
    }
    let update_ok = obj.get("update").is_some_and(|u| is_version(u.get("from")) && is_version(u.get("to")) && matches!(u.get("at"), JsValue::Number(n) if n.is_finite()));
    if update_ok {
        let u = obj.get("update").map(|u| JsValue::object([("from", u.get("from").clone()), ("to", u.get("to").clone()), ("at", u.get("at").clone())]));
        obj.set("update", u.unwrap_or(JsValue::Null));
    } else {
        obj.set("update", JsValue::Null);
    }
    if !obj.get("version").is_some_and(is_version) {
        obj.remove("version");
    }
}

/// `^\d+\.\d+\.\d+$`.
fn is_version(v: &JsValue) -> bool {
    v.as_str().is_some_and(|s| {
        let text = s.to_utf8_lossy();
        let parts: Vec<&str> = text.split('.').collect();
        parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    })
}


fn text_of(v: &JsValue) -> Option<String> {
    v.as_str().map(|s| s.to_utf8_lossy())
}

impl State {
    pub fn empty() -> Self {
        let mut obj = JsObject::new();
        normalize(&mut obj);
        Self { value: JsValue::Object(obj), read_failed: false }
    }

    /// 파일을 읽는다. 없으면 빈 상태, 읽지 못하거나 깨졌으면 빈 상태와 로그에 쓸 이유(`config.json` 과 같이 물러난다).
    pub async fn load(path: &Path) -> (Self, Option<String>) {
        let text = match tokio::fs::read(path).await {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::empty(), None),
            Err(e) => {
                // 읽지 못한 파일은 비어 있다고 보면 안 된다. 저장을 막아 실제 파일을 덮어쓰지 않는다.
                let mut state = Self::empty();
                state.read_failed = true;
                return (state, Some(format!("상태 파일을 읽지 못해 저장하지 않고 빈 상태로 시작해요: {e}")));
            }
        };
        match parse(&text) {
            Ok(mut value) if value.as_object().is_some() => {
                if let Some(obj) = value.as_object_mut() {
                    normalize(obj);
                }
                (Self { value, read_failed: false }, None)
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

    /// 보낸 메시지가 어느 세션과 스레드의 것인지 기억한다(답장으로 이어 묻기). 최근 300개.
    pub fn remember(&mut self, message_id: i64, session_id: &str, thread: &str) {
        let entry = JsValue::Array(vec![JsValue::Number(message_id as f64), object([("sessionId", s(session_id)), ("thread", s(thread))])]);
        if let Some(JsValue::Array(list)) = self.value.as_object_mut().and_then(|o| o.get_mut("messages")) {
            list.retain(|m| m.as_array().and_then(|p| p.first()).and_then(safe_int) != Some(message_id));
            list.push(entry);
            if list.len() > MESSAGES_MAX {
                list.drain(..list.len() - MESSAGES_MAX);
            }
        }
    }

    /// `(sessionId, thread)`.
    pub fn message_ref(&self, message_id: i64) -> Option<(String, String)> {
        let found = self.get("messages").as_array()?.iter().find(|m| m.as_array().and_then(|p| p.first()).and_then(safe_int) == Some(message_id))?;
        let r = found.as_array()?.get(1)?;
        Some((text_of(r.get("sessionId"))?, text_of(r.get("thread")).unwrap_or_default()))
    }

    /// 카드의 질문 대상 `{label, text}` 를 스레드별로 기억한다. 최근 50개.
    pub fn set_focus(&mut self, thread: &str, focus: &JsValue) {
        let record = object([("label", focus.get("label").clone()), ("text", focus.get("text").clone())]);
        if let Some(JsValue::Object(focuses)) = self.value.as_object_mut().and_then(|o| o.get_mut("focuses")) {
            focuses.remove(thread);
            focuses.set(thread, record);
            let all: Vec<String> = focuses.iter().map(|(k, _)| k.to_utf8_lossy()).collect();
            for key in all.iter().take(all.len().saturating_sub(FOCUSES_MAX)) {
                focuses.remove(key);
            }
        }
    }

    pub fn focus(&self, thread: &str) -> Option<JsValue> {
        self.get("focuses").as_object()?.get(thread).cloned()
    }

    /// 다음에 쓸 번호를 돌려주고 올린다. 버튼과 메뉴가 같은 번호표를 쓴다.
    pub fn take_next(&mut self) -> u64 {
        let n = safe_int(self.get("next")).filter(|n| *n > 0).unwrap_or(1);
        self.set("next", JsValue::Number((n + 1) as f64));
        n as u64
    }

    /// 버튼 하나를 기록하고 번호를 돌려준다. 최근 300개만 남긴다.
    pub fn add_button(&mut self, record: JsValue) -> u64 {
        let n = self.take_next();
        if let Some(JsValue::Object(buttons)) = self.value.as_object_mut().and_then(|o| o.get_mut("buttons")) {
            buttons.set(&n.to_string(), record);
            let mut all: Vec<u64> = buttons.iter().filter_map(|(k, _)| k.to_utf8_lossy().parse().ok()).collect();
            all.sort_unstable();
            for key in all.iter().take(all.len().saturating_sub(BUTTONS_MAX)) {
                buttons.remove(&key.to_string());
            }
        }
        n
    }

    pub fn button(&self, n: &str) -> Option<JsValue> {
        self.get("buttons").as_object()?.get(n).cloned()
    }

    /// 세션별로 마지막으로 알린 카드의 시각(ms).
    pub fn last_card_at(&self, session_id: &str) -> Option<f64> {
        super::bot::valid_ms(self.get("lastCardAt").as_object()?.get(session_id)?)
    }

    pub fn set_last_card_at(&mut self, session_id: &str, iso: &str) {
        if let Some(JsValue::Object(map)) = self.value.as_object_mut().and_then(|o| o.get_mut("lastCardAt")) {
            map.set(session_id, s(iso));
        }
    }

    /// 고른 설명 방식 이름(`simple`, `quick`, `context`).
    pub fn style(&self) -> Option<String> {
        text_of(self.get("style"))
    }

    pub fn set_style(&mut self, id: Option<&str>) {
        self.set("style", id.map_or(JsValue::Null, s));
    }

    /// 알림 범위가 질문만(`notify: "questions"`)인가. 없거나 모르는 값이면 전체 대화.
    pub fn questions_only(&self) -> bool {
        text_of(self.get("notify")).as_deref() == Some("questions")
    }

    pub fn set_questions_only(&mut self, on: bool) {
        self.set("notify", s(if on { "questions" } else { "all" }));
    }

    /// 카드 머리에 보일 항목. `show` 의 참/거짓만 기본값을 덮는다.
    pub fn card_head(&self) -> CardHead {
        let mut head = CardHead::default();
        for name in CardHead::FIELDS {
            if let (JsValue::Bool(on), Some(slot)) = (self.get("show").get(name), head.field_mut(name)) {
                *slot = *on;
            }
        }
        head
    }

    /// 항목 하나를 켜고 끈다. 모르는 이름이면 바꾸지 않고 거짓.
    pub fn toggle_head(&mut self, name: &str) -> bool {
        let mut head = self.card_head();
        let Some(slot) = head.field_mut(name) else { return false };
        let on = !*slot;
        let mut show = self.get("show").as_object().cloned().unwrap_or_default();
        show.set(name, JsValue::Bool(on));
        self.set("show", JsValue::Object(show));
        true
    }

    pub fn version(&self) -> Option<String> {
        text_of(self.get("version"))
    }

    pub fn set_version(&mut self, version: &str) {
        self.set("version", s(version));
    }

    pub fn notified_version(&self) -> Option<String> {
        text_of(self.get("notifiedVersion"))
    }

    pub fn set_notified_version(&mut self, version: &str) {
        self.set("notifiedVersion", s(version));
    }

    /// 설치 표식 `(from, to, at)`.
    pub fn update(&self) -> Option<(String, String, f64)> {
        let u = self.get("update");
        let JsValue::Number(at) = u.get("at") else { return None };
        Some((text_of(u.get("from"))?, text_of(u.get("to"))?, *at))
    }

    pub fn set_update(&mut self, update: Option<(&str, &str, f64)>) {
        self.set("update", update.map_or(JsValue::Null, |(from, to, at)| object([("from", s(from)), ("to", s(to)), ("at", JsValue::Number(at))])));
    }

    /// 주인이 바뀌면 이전 주인에게 보낸 메시지와 버튼은 새 주인과 무관하다.
    pub fn reset_for_new_owner(&mut self) {
        self.set("messages", JsValue::Array(Vec::new()));
        self.set("buttons", object([]));
        self.set("focuses", object([]));
    }

    /// 파일이 있었는데 읽지 못했다. 이때 `save` 는 늘 실패한다.
    pub fn read_failed(&self) -> bool {
        self.read_failed
    }

    /// 2칸 들여쓰기 + LF 로 원자적으로 교체한다(0600).
    pub async fn save(&self, path: &Path) -> std::io::Result<()> {
        if self.read_failed {
            return Err(std::io::Error::other("상태 파일을 읽지 못한 채라 저장하지 않아요"));
        }
        let mut text = stringify_indent(&self.value, "  ").unwrap_or_default();
        text.push('\n');
        write_atomic(path, text.as_bytes()).await
    }
}

#[cfg(all(test, unix))]
mod unreadable_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn unreadable_file_is_never_overwritten() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("telegram.json");
        std::fs::write(&path, r#"{"style":"x"}"#).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let (state, problem) = State::load(&path).await;
        assert!(problem.is_some());
        assert!(state.save(&path).await.is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"style":"x"}"#);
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

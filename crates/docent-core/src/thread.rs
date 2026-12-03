//! 스레드 식별자(`app/thread.mjs`, ADR 0022·0028·0053). 한 질문 대상(없으면 세션 전체)을 두고 이어 가는 대화의 식별자.
//! 서버만 계산한다. 문답 행은 디스크 그대로의 느슨한 JSON 이라 `JsValue` 로 받는다.
use std::collections::HashMap;

use sha2::{Digest, Sha256};

use crate::conversations::answer_focus;
use crate::js::{JsObject, JsValue, collapse_whitespace, to_js_string};

/// `String(text ?? "").replace(/\s+/g, " ").trim()`. 질문 대상 내용의 비교 형태. 빈 글은 세션 전체 대화.
pub fn thread_text(text: &JsValue) -> String {
    if text.is_nullish() {
        return String::new();
    }
    collapse_whitespace(&to_js_string(text).to_utf8_lossy())
}

/// 스레드 식별자. "" 는 세션 전체 대화.
pub fn thread_key(text: &JsValue) -> String {
    key_of(&thread_text(text))
}

fn key_of(normalized: &str) -> String {
    if normalized.is_empty() {
        return String::new();
    }
    let digest = Sha256::digest(normalized.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn answer_key(session_id: &JsValue, text: &str) -> String {
    let id = if session_id.is_nullish() { String::new() } else { to_js_string(session_id).to_utf8_lossy() };
    format!("{id}\n{text}")
}

/// 질문 대상이 같은 세션의 앞선 답이면(설명 방식 메뉴로 다시 설명) 그 답이 있던 스레드에 남는다.
/// 세션 전체 대화에서 다시 설명한 답은 세션 전체 대화에 남는다 (ADR 0022).
#[derive(Default)]
struct Resolver {
    answers: HashMap<String, String>,
}

impl Resolver {
    fn of(&self, session_id: &JsValue, focus: &JsValue) -> String {
        let text = focus.get("text");
        let normalized = thread_text(text);
        if normalized.is_empty() {
            return String::new();
        }
        self.answers.get(&answer_key(session_id, &normalized)).cloned().unwrap_or_else(|| key_of(&normalized))
    }

    /// 스레드가 붙은 문답의 답을 기억한다. 같은 내용의 답이 여러 스레드에 있으면 가장 먼저 나온 답의 스레드다.
    fn add(&mut self, row: &JsValue) {
        let answer = row.get("answer");
        if !answer.truthy() {
            return;
        }
        let key = answer_key(row.get("sessionId"), &thread_text(&JsValue::str(&answer_focus(answer).1)));
        let thread = to_js_string(row.get("thread")).to_utf8_lossy();
        self.answers.entry(key).or_insert(thread);
    }
}

/// 시간순 문답마다 스레드(`thread`)를 붙인다.
pub fn with_threads(rows: Vec<JsValue>) -> Vec<JsValue> {
    let mut resolver = Resolver::default();
    rows.into_iter()
        .map(|row| {
            let mut tagged = JsObject::new();
            tagged.spread(&row);
            let thread = resolver.of(row.get("sessionId"), row.get("focus"));
            tagged.set("thread", JsValue::str(&thread));
            let tagged = JsValue::Object(tagged);
            resolver.add(&tagged);
            tagged
        })
        .collect()
}

/// 새 질문의 스레드. `rows` 는 `with_threads` 가 붙인 그 세션의 문답(시간순)이다.
pub fn thread_of(session_id: &JsValue, focus: &JsValue, rows: &[JsValue]) -> String {
    let mut resolver = Resolver::default();
    for row in rows {
        resolver.add(row);
    }
    resolver.of(session_id, focus)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js::parse;

    #[test]
    fn key_matches_node_and_whitespace_collapses() {
        // 기대값은 node 의 `threadKey` 출력이다.
        assert_eq!(thread_key(&JsValue::str("  a \n\t b ")), "c8687a08aa5d6ed2");
        assert_eq!(thread_key(&JsValue::str("카드 본문")), "347c3ebed243bb9f");
        assert_eq!(thread_key(&JsValue::Undefined), "");
        assert_eq!(thread_key(&JsValue::str(" \u{a0}\n")), "");
    }

    #[test]
    fn rescoped_answer_stays_in_original_thread() {
        let rows = parse(r#"[
          {"sessionId":"s","ts":"1","focus":{"label":"l","text":"카드 본문"},"answer":{"headline":"결론","explain":"풀이"}},
          {"sessionId":"s","ts":"2","answer":{"headline":"전체"}}
        ]"#).unwrap();
        let tagged = with_threads(rows.as_array().unwrap().clone());
        assert_eq!(tagged[0].get("thread").as_str().unwrap().to_utf8_lossy(), "347c3ebed243bb9f");
        assert_eq!(tagged[1].get("thread").as_str().unwrap().to_utf8_lossy(), "");
        // 첫 답의 내용을 대상으로 다시 설명하면 첫 답이 있던 스레드에 남는다.
        let (_, text) = answer_focus(tagged[0].get("answer"));
        let focus = JsValue::object([("text", JsValue::str(&text))]);
        assert_eq!(thread_of(&JsValue::str("s"), &focus, &tagged), "347c3ebed243bb9f");
    }
}

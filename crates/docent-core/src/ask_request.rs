//! 설명 요청의 정규화와 서명(`app/ask.mjs` 의 `open`, `app/dialogue.mjs` 의 `parseFocus`, `app/store.mjs` 의 `requestKey`/`requestSignature`).
//! 같은 requestId 로 저장된 요청을 다시 보내도 같은 서명이 나와야 하므로 필드 순서와 다듬기 규칙을 그대로 지킨다.
use sha2::{Digest, Sha256};

use crate::errors::HttpError;
use crate::js::{JsObject, JsStr, JsValue, stringify};

const DIFFICULTIES: [&str; 3] = ["EASY", "NORMAL", "HARD"];
// 설명 방식 이름. 값의 원본은 conversations 의 EXPLAIN_ACTIONS 이고, 그 모듈을 옮길 때 거기서 가져온다.
const EXPLAIN_STYLES: [&str; 3] = ["simple", "quick", "context"];

/// `sha256(text)` 16진.
pub fn fingerprint(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `requestSignature(payload) = fingerprint(JSON.stringify(payload))`.
pub fn request_signature(payload: &JsValue) -> String {
    fingerprint(&stringify(payload).unwrap_or_default())
}

/// `${profileId}:${requestId}`. requestId 는 비어 있지 않은 200자(UTF-16) 이내.
pub fn request_key(profile_id: &str, request_id: &JsValue) -> Result<String, HttpError> {
    match request_id {
        JsValue::String(id) if !id.trim().is_empty() && id.len() <= 200 => {
            Ok(format!("{profile_id}:{}", id.to_utf8_lossy()))
        }
        _ => Err(HttpError::new(
            400,
            "requestId 는 비어 있지 않은 200자 이내의 문자열이어야 해요.",
        )),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Focus {
    pub label: JsStr,
    pub text: JsStr,
}

/// 질문 대상(선택). 없으면 세션 전체에 대한 질문.
pub fn parse_focus(value: &JsValue) -> Result<Option<Focus>, HttpError> {
    if value.is_nullish() {
        return Ok(None);
    }
    let trimmed = |key: &str| value.get(key).as_str().map(JsStr::trim).unwrap_or_default();
    let (label, text) = (trimmed("label"), trimmed("text"));
    if label.is_empty() || label.len() > 200 || text.is_empty() || text.len() > 8000 {
        return Err(HttpError::new(
            400,
            "질문 대상은 200자 이내 제목과 8000자 이내 내용이 필요해요.",
        ));
    }
    Ok(Some(Focus { label, text }))
}

/// 검증과 다듬기를 마친 설명 요청.
#[derive(Debug, Clone, PartialEq)]
pub struct AskRequest {
    pub id: JsStr,
    pub question: JsStr,
    pub focus: Option<Focus>,
    pub auto: bool,
    pub difficulty: Option<String>,
    pub style: Option<String>,
}

/// `ask.open` 이 서명을 만들기 전까지 하는 일: 입력 검사와 다듬기. (프로필 조회, 카드 목록은 다루지 않는다.)
pub fn parse_ask(input: &JsValue) -> Result<AskRequest, HttpError> {
    let (id, question) = (input.get("id"), input.get("question"));
    let bad_target = || HttpError::new(400, "유효한 세션 id 와 8000자 이내의 질문이 필요해요.");
    let (JsValue::String(id), JsValue::String(question)) = (id, question) else {
        return Err(bad_target());
    };
    if id.is_empty() || id.len() > 2048 || question.trim().is_empty() || question.len() > 8000 {
        return Err(bad_target());
    }
    let auto = match input.get("auto") {
        JsValue::Undefined => false,
        JsValue::Bool(b) => *b,
        _ => return Err(HttpError::new(400, "auto 는 참/거짓이어야 해요.")),
    };
    let focus = parse_focus(input.get("focus"))?;
    let difficulty = match input.get("difficulty") {
        JsValue::Undefined => None,
        JsValue::String(d) if DIFFICULTIES.iter().any(|x| d.eq_str(x)) => Some(d.to_utf8_lossy()),
        _ => {
            return Err(HttpError::new(
                400,
                "설명 모드는 EASY, NORMAL, HARD 중 하나예요.",
            ));
        }
    };
    let style = match input.get("style") {
        JsValue::Undefined | JsValue::Null => None,
        JsValue::String(s) if EXPLAIN_STYLES.iter().any(|x| s.eq_str(x)) => Some(s.to_utf8_lossy()),
        _ => {
            return Err(HttpError::new(
                400,
                "설명 방식은 simple, quick, context 중 하나예요.",
            ));
        }
    };
    Ok(AskRequest {
        id: id.clone(),
        question: question.trim(),
        focus,
        auto,
        difficulty,
        style,
    })
}

impl AskRequest {
    /// 서명에 들어가는 값. 필드 순서가 서명의 일부다. 설명 방식이 없는 요청의 서명은 예전과 같다.
    pub fn payload(&self) -> JsValue {
        let mut o = JsObject::new();
        o.set("id", JsValue::String(self.id.clone()));
        o.set("question", JsValue::String(self.question.clone()));
        if let Some(f) = &self.focus {
            o.set(
                "focus",
                JsValue::object([
                    ("label", JsValue::String(f.label.clone())),
                    ("text", JsValue::String(f.text.clone())),
                ]),
            );
        }
        o.set("auto", JsValue::Bool(self.auto));
        o.set(
            "difficulty",
            self.difficulty
                .as_deref()
                .map_or(JsValue::Null, JsValue::str),
        );
        if let Some(style) = &self.style {
            o.set("style", JsValue::str(style));
        }
        JsValue::Object(o)
    }

    pub fn signature(&self) -> String {
        request_signature(&self.payload())
    }
}

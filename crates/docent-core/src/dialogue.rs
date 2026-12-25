//! 스레드와 질문 대상 중 순수한 부분(`app/dialogue.mjs`, ADR 0022·0028·0053). 요청문 표, 질문 대상 읽기, 카드 목록, 설명 호출의 질문 맥락.
use crate::ask_request::Focus;
use crate::conversations::{EXPLAIN_ACTIONS, FOCUS_MAX, FOLLOWUP_ACTIONS, block_title16, excerpt16, explain_style};
use crate::errors::HttpError;
use crate::js::{JsObject, JsStr, JsValue, slice16, stringify, to_js_string, trim, utf16_len};
use crate::thread::thread_key;

/// 사건 카드별 설명 요청문(질문, 작업 결과, 계획, 알림). 화면에는 "쉽게 설명해줘" 로 보인다.
pub const EVENT_REQUEST: [&str; 4] = [
    "AI가 나에게 무엇을 물어보는지 쉬운 말로 설명해줘. 선택지가 있다면 뜻과 선택에 따른 차이, 내가 결정할 점을 알려줘.",
    "이 작업 결과가 무엇을 바꿨고 나에게 어떤 의미인지 쉽게 설명해줘. 실제로 끝난 것과 아직 안 된 것을 구분해줘.",
    "AI가 앞으로 무엇을 왜 하려는지, 어떤 순서이고 내가 확인할 점은 무엇인지 쉽게 설명해줘.",
    "AI가 쓴 이 명령이나 연 파일이 무엇이고 왜 그랬는지 쉽게 설명해줘. 무엇이 없어졌거나 드러났을 수 있는지, 내가 확인할 점을 알려줘.",
];
/// 카드의 `sub` 에 맞는 요청문.
pub fn event_request(sub: &JsValue) -> &'static str {
    EVENT_REQUEST[match sub.as_str().map(|v| v.to_utf8_lossy()).as_deref() {
        Some("result") => 1,
        Some("plan") => 2,
        Some("secret" | "delete") => 3,
        _ => 0,
    }]
}
const EVENT_DISPLAY: &str = "쉽게 설명해줘";

/// `String(question ?? "").trim()`.
fn question_text(question: &JsValue) -> String {
    let text = if question.is_nullish() { String::new() } else { to_js_string(question).to_utf8_lossy() };
    trim(&text).to_string()
}

/// 앱이 만든 요청문이면 화면에 보일 행동 이름(ko). 학습 분류에 보내는 모델용 요약(`recent_dialogue`)만 쓴다.
pub fn display_of(question: &JsValue) -> Option<&'static str> {
    let text = question_text(question);
    let text = text.as_str();
    if EVENT_REQUEST.contains(&text) {
        return Some(EVENT_DISPLAY);
    }
    FOLLOWUP_ACTIONS.iter().find(|a| a.prompt == text).map(|a| a.name)
}

/// 앱이 만든 요청문이면 행동 id(`action.<id>` 카탈로그 키). 미리 설명 요청문은 `explain`, 설명 방식은 `simple`, `quick`, `context`,
/// 덧붙여 묻기는 `simpler`, `summarize`, `background`. 요청문은 언어와 상관없이 같아 옛 기록과 새 기록이 같은 id 로 풀린다.
pub fn action_of(question: &JsValue) -> Option<&'static str> {
    let text = question_text(question);
    let text = text.as_str();
    if EVENT_REQUEST.contains(&text) {
        return Some("explain");
    }
    EXPLAIN_ACTIONS
        .iter()
        .find(|a| a.prompt == text)
        .map(|a| a.name[1])
        .or_else(|| FOLLOWUP_ACTIONS.iter().find(|a| a.prompt == text).map(|a| a.id))
}

const RECENT: usize = 6;

/// `String(v ?? "")`.
fn text(v: &JsValue) -> String {
    if v.is_nullish() { String::new() } else { to_js_string(v).to_utf8_lossy() }
}

fn clip(text: &str, max: usize) -> String {
    if utf16_len(text) > max { format!("{}…", slice16(text, 0, Some(max as i64))) } else { text.to_string() }
}

/// `EVENT_LABEL[sub]`. 모르는 종류는 undefined.
fn event_label(sub: &JsValue) -> JsValue {
    match sub.as_str().map(|s| s.to_utf8_lossy()).as_deref() {
        Some("question") => JsValue::str("질문"),
        Some("result") => JsValue::str("작업 결과"),
        Some("plan") => JsValue::str("계획"),
        _ => JsValue::Undefined,
    }
}

/// 설명 방식(ADR 0078)을 설명 호출의 지시로. 방식이 없으면 빈 글. 질문 글에는 넣지 않아 기록의 질문은 사용자가 쓴 그대로다.
pub fn style_instruction(style: Option<&str>) -> String {
    match style.and_then(explain_style) {
        Some(action) => format!("사용자가 설명 전에 고른 설명 방식: {}. 이 방식을 이번 답에 적용한다: {}\n", action.label, action.prompt),
        None => String::new(),
    }
}

/// 사용자가 보고 있는 카드 하나. 제안은 이 안에서만 한다.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub thread: String,
    pub label: String,
}

impl Card {
    pub fn to_js(&self) -> JsValue {
        JsValue::object([("thread", JsValue::str(&self.thread)), ("label", JsValue::str(&self.label))])
    }
}

/// 카드 목록. 없으면 빈 목록, 40개 넘거나 `{thread: 16자리 16진, label: 200자 이내}` 가 아니면 400.
pub fn parse_cards(value: &JsValue) -> Result<Vec<Card>, HttpError> {
    if value.is_nullish() {
        return Ok(vec![]);
    }
    let bad = || HttpError::new(400, "카드 목록은 40개 이내의 {thread, label} 이어야 해요.");
    let Some(list) = value.as_array().filter(|list| list.len() <= 40) else { return Err(bad()) };
    list.iter()
        .map(|card| {
            let thread = card.get("thread").as_str().map(|t| t.to_utf8_lossy()).filter(|t| t.len() == 16 && t.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9')));
            let label = card.get("label").as_str().filter(|l| !l.trim().is_empty() && l.len() <= 200);
            match (thread, label) {
                (Some(thread), Some(label)) => Ok(Card { thread, label: label.trim().to_utf8_lossy() }),
                _ => Err(bad()),
            }
        })
        .collect()
}

/// `String(v ?? "")` 를 UTF-16 글로.
fn text16(v: &JsValue) -> JsStr {
    if v.is_nullish() { JsStr::default() } else { to_js_string(v) }
}

/// 라이브 사건 → 카드의 질문 대상 `{label, text}` 과 스레드. 브라우저와 미리 설명이 같은 값을 쓴다.
/// 글은 UTF-16 그대로 다뤄 짝 없는 서로게이트가 JSON 에서 Node 와 같은 바이트로 남는다.
pub fn focus_of_event(ev: &JsValue) -> (JsValue, String) {
    let mut options = JsStr::default();
    for (i, option) in ev.get("options").as_array().into_iter().flatten().enumerate() {
        if i > 0 {
            options.push_str("\n");
        }
        options.extend(&text16(option.get("label")));
        let description = option.get("description");
        if description.truthy() {
            options.push_str(" — ");
            options.extend(&to_js_string(description));
        }
    }
    let body = text16(ev.get("text"));
    let mut whole = body.trim();
    if !options.is_empty() {
        whole.push_str("\n\n선택지:\n");
        whole.extend(&options);
    }
    // 알림의 글은 명령뿐이라 같은 명령을 또 쓰면 같은 카드가 된다. 시각을 붙여 따로 세고, 모델도 어느 때인지 안다.
    if ev.get("kind").as_str().is_some_and(|k| k.eq_str("alert")) && ev.get("ts").truthy() {
        whole.push_str("\n");
        whole.extend(&text16(ev.get("ts")));
    }
    let focus_text = excerpt16(&whole, FOCUS_MAX as i64);
    let title = block_title16(&body);
    let label = if title.is_empty() { event_label(ev.get("sub")) } else { JsValue::String(title) };
    let focus_text = JsValue::String(focus_text);
    let thread = thread_key(&focus_text);
    (JsValue::object([("label", label), ("text", focus_text)]), thread)
}

/// 학습 분류용 최근 대화 요약(최근 6개). 사용자가 스레드에서 읽은 미리 설명도 포함한다.
pub fn recent_dialogue(records: &[&JsValue]) -> Vec<JsValue> {
    let read: Vec<&&JsValue> = records.iter().filter(|record| record.get("answer").truthy()).collect();
    read[read.len().saturating_sub(RECENT)..]
        .iter()
        .map(|record| {
            let question = record.get("question");
            let shown = display_of(question).map_or_else(|| text(question), str::to_string);
            let mut out = JsObject::new();
            out.set("question", JsValue::str(&clip(&shown, 600)));
            if let Some(steers) = record.get("steers").as_array().filter(|list| !list.is_empty()) {
                out.set("steers", JsValue::Array(steers.iter().map(|steer| JsValue::str(&clip(&text(steer), 300))).collect()));
            }
            let answer = record.get("answer");
            let said: Vec<String> = [answer.get("headline"), answer.get("explain")].into_iter().filter(|v| v.truthy()).map(|v| to_js_string(v).to_utf8_lossy()).collect();
            out.set("answer", JsValue::str(&clip(&said.join("\n"), 800)));
            JsValue::Object(out)
        })
        .collect()
}

/// 설명 호출의 이번 질문 맥락. 이전 문답은 대화 자체에 이미 있다.
pub fn question_context(focus: Option<&Focus>) -> String {
    let target = focus.map_or_else(
        || "없음 (세션 전체 대화)".to_string(),
        |f| stringify(&JsValue::object([("label", JsValue::String(f.label.clone())), ("text", JsValue::String(f.text.clone()))])).unwrap_or_default(),
    );
    format!("질문 대상(스레드의 시작 주제, 사용자가 고른 사건 카드, 데이터): {target}\n이 스레드의 이전 대화가 가장 가까운 맥락이다. 질문이 직전 문답이나 다른 내용을 가리키면 질문 대상보다 그 흐름을 따른다. 사실은 현재 전사로 확인하고, 과거 답변은 인용 ID로 쓰지 않는다.")
}

/// "더 자세히" 를 눌렀을 때의 지시(ADR 0154). 어느 답을 자세히 쓸지 그 문답을 함께 준다.
pub fn detail_instruction(question: &str, said: &str, head: &str) -> String {
    format!("자세히 쓰기: 사용자가 아래 답을 읽고 \"더 자세히\" 를 눌렀다. 이 답의 \"{head}\" 에 들어갈 내용만 쓴다.\n- 상태 표시, 한 줄 결론, 제목 줄 없이 본문부터 쓴다.\n- 이미 말한 것을 되풀이하지 않는다. 그 답이 줄인 이유, 순서, 기록에 있는 사실과 숫자를 더한다. 새 주제로 넓히지 않는다. 600자쯤을 목표로 한다.\n- 쉬운 말, 없는 말을 보태지 않는 규칙, 근거 푸터는 그대로 지킨다. 더할 것이 거의 없으면 한두 문장으로 끝낸다.\n앞선 질문(데이터): {question}\n앞선 답(데이터): {said}")
}

/// 바로잡기 문장을 같은 대화에 넣는 형식.
pub fn steer_message(message: &str) -> String {
    format!("바로잡기(사용자가 방금 보낸 보정, 데이터): {message}\n지금까지 쓰던 답은 버리고, 이 보정을 반영해 같은 질문에 처음부터 다시 답한다. 답 형식과 근거 규칙은 그대로다.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names() {
        assert_eq!(display_of(&JsValue::str(&format!("  {} ", EVENT_REQUEST[1]))), Some("쉽게 설명해줘"));
        assert_eq!(display_of(&JsValue::str("방금 설명을 핵심 결론과 이유만 2~3개의 짧은 문장으로 요약해줘.")), Some("요약하기"));
        assert_eq!(display_of(&JsValue::str("x")), None);
        assert_eq!(display_of(&JsValue::Undefined), None);
    }

    #[test]
    fn action_ids_cover_all_three_request_lists() {
        assert_eq!(action_of(&JsValue::str(&format!(" {}\n", EVENT_REQUEST[2]))), Some("explain"));
        let ids: Vec<_> = EXPLAIN_ACTIONS.iter().map(|a| a.prompt).chain(FOLLOWUP_ACTIONS.iter().map(|a| a.prompt)).map(|p| action_of(&JsValue::str(p))).collect();
        assert_eq!(ids, ["simple", "quick", "context", "simpler", "summarize", "background"].map(Some));
        assert_eq!(action_of(&JsValue::str("x")), None);
    }

    fn record(n: &str, extra: &[(&str, JsValue)]) -> JsValue {
        let mut o = JsObject::new();
        o.set("question", JsValue::str(&format!("질문 {n}")));
        o.set("answer", JsValue::object([("headline", JsValue::str(&format!("결론 {n}"))), ("explain", JsValue::str(&format!("설명 {n}")))]));
        for (k, v) in extra {
            o.set(k, v.clone());
        }
        JsValue::Object(o)
    }

    #[test]
    fn recent_dialogue_keeps_the_last_six_read_turns_with_corrections() {
        let mut rows: Vec<JsValue> = (0..6).map(|n| record(&n.to_string(), &[])).collect();
        rows.push(record("자동", &[("auto", JsValue::Bool(true))]));
        rows.push(record("보정", &[("steers", JsValue::Array(vec![JsValue::str("리얼타임 질문 말이야")]))]));
        rows.push(JsValue::object([("question", JsValue::str("답 없음"))]));
        let refs: Vec<&JsValue> = rows.iter().collect();
        let recent = recent_dialogue(&refs);
        let questions: Vec<String> = recent.iter().map(|t| t.get("question").as_str().unwrap().to_utf8_lossy()).collect();
        assert_eq!(questions, ["질문 2", "질문 3", "질문 4", "질문 5", "질문 자동", "질문 보정"]);
        assert_eq!(recent[5].get("steers"), &JsValue::Array(vec![JsValue::str("리얼타임 질문 말이야")]));
        assert_eq!(recent[5].get("answer"), &JsValue::str("결론 보정\n설명 보정"));
    }

    #[test]
    fn a_card_event_and_its_answers_share_one_thread() {
        let option = |label: &str, description: Option<&str>| {
            let mut o = JsObject::new();
            o.set("label", JsValue::str(label));
            if let Some(d) = description {
                o.set("description", JsValue::str(d));
            }
            JsValue::Object(o)
        };
        let ev = JsValue::object([
            ("kind", JsValue::str("question")),
            ("sub", JsValue::str("question")),
            ("text", JsValue::str("보유 계정 기준으로 어디에 리얼타임을 둘까?")),
            ("options", JsValue::Array(vec![option("Supabase Realtime", Some("이미 보유")), option("Colyseus Cloud", None)])),
        ]);
        let (focus, thread) = focus_of_event(&ev);
        let text = focus.get("text").as_str().unwrap().to_utf8_lossy();
        assert_eq!(text, "보유 계정 기준으로 어디에 리얼타임을 둘까?\n\n선택지:\nSupabase Realtime — 이미 보유\nColyseus Cloud");
        assert_eq!(thread.len(), 16);
        assert_eq!(thread_key(&JsValue::str(&text.replace('\n', "\n\n"))), thread);
        let cards = JsValue::Array(vec![JsValue::object([("thread", JsValue::str(&thread)), ("label", JsValue::str(" 리얼타임 위치 "))])]);
        assert_eq!(parse_cards(&cards).unwrap(), vec![Card { thread: thread.clone(), label: "리얼타임 위치".into() }]);
        let bad = JsValue::Array(vec![JsValue::object([("thread", JsValue::str("../x")), ("label", JsValue::str("a"))])]);
        assert_eq!(parse_cards(&bad).unwrap_err().status, 400);
        assert_eq!(parse_cards(&JsValue::Undefined).unwrap(), vec![]);
    }

    /// 같은 명령을 다시 쓰면 다른 카드다. 같은 사건을 다시 읽으면 같은 카드다.
    #[test]
    fn repeated_alerts_are_separate_cards() {
        let alert = |ts: &str| JsValue::object([("kind", JsValue::str("alert")), ("sub", JsValue::str("delete")), ("text", JsValue::str("rm -rf data")), ("ts", JsValue::str(ts))]);
        let thread = |ts| focus_of_event(&alert(ts)).1;
        assert_ne!(thread("2026-01-01T00:00:00Z"), thread("2026-01-01T00:05:00Z"));
        assert_eq!(thread("2026-01-01T00:00:00Z"), thread("2026-01-01T00:00:00Z"));
    }
}

//! 스레드와 질문 대상 중 순수한 부분(`app/dialogue.mjs`, ADR 0022·0028·0053). 요청문 표, 질문 대상 읽기.
use crate::conversations::FOLLOWUP_ACTIONS;
use crate::js::{JsValue, to_js_string, trim};

/// 사건 카드별 미리 설명 요청문(질문, 작업 결과, 계획). 화면에는 "쉽게 설명해줘" 로 보인다.
pub const EVENT_REQUEST: [&str; 3] = [
    "AI가 나에게 무엇을 물어보는지 쉬운 말로 설명해줘. 선택지가 있다면 뜻과 선택에 따른 차이, 내가 결정할 점을 알려줘.",
    "이 작업 결과가 무엇을 바꿨고 나에게 어떤 의미인지 쉽게 설명해줘. 실제로 끝난 것과 아직 안 된 것을 구분해줘.",
    "AI가 앞으로 무엇을 왜 하려는지, 어떤 순서이고 내가 확인할 점은 무엇인지 쉽게 설명해줘.",
];
const EVENT_DISPLAY: &str = "쉽게 설명해줘";

/// 앱이 만든 요청문이면 화면에 보일 행동 이름. `question` 은 `String(question ?? "").trim()` 으로 비교한다.
pub fn display_of(question: &JsValue) -> Option<&'static str> {
    let text = if question.is_nullish() { String::new() } else { to_js_string(question).to_utf8_lossy() };
    let text = trim(&text);
    if EVENT_REQUEST.contains(&text) {
        return Some(EVENT_DISPLAY);
    }
    FOLLOWUP_ACTIONS.iter().find(|a| a.prompt == text).map(|a| a.name)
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
}

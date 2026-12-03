//! `scripts/event-text.mjs` 중 어댑터 입력(호스트 도구 이름과 인자)을 읽는 것: `readQuestions`, `askQuestionLines`.
//! 글만 다루는 `errorSummary`, `questionEvent` 는 `docent_core::event_text`.
use docent_core::js::JsValue;
use docent_core::questions::{ask_question_lines, is_question_tool, questions_of, Question};

use crate::val::as_string;

/// 질문 도구 이름인가(이름이 글이 아니면 아니다: JS `includes` 는 엄격 비교).
pub fn is_question(host: &str, name: &JsValue) -> bool {
    as_string(name).is_some_and(|n| is_question_tool(host, &n))
}

/// `readQuestions`(경고 로그는 stderr 일이라 뺀다).
pub fn read_questions(host: &str, name: &JsValue, args: &JsValue) -> Vec<Question> {
    match as_string(name) {
        Some(n) => questions_of(host, &n, args).questions,
        None => vec![],
    }
}

pub fn ask_lines(host: &str, name: &JsValue, args: &JsValue) -> Vec<String> {
    ask_question_lines(&read_questions(host, name, args))
}

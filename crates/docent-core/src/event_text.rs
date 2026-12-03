//! `scripts/event-text.mjs` 중 글만 다루는 것: `errorSummary`, `questionEvent`(계획 §2).
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::js::{JsValue, ci, prefix16, trim, trim_end};
use crate::questions::Question;

const ERROR_WORDS: &[&str] = &[
    "error", "fail", "fatal", "exception", "rejected", "denied", "not found", "no such", "cannot",
    "can't", "unable", "timed? ?out", "command not found", "traceback", "panic",
];
const WORD_END: &str = "(?![A-Za-z0-9_])";
const WORD_START: &str = "(?<![A-Za-z0-9_])";
const MAX_LINES: usize = 4;

static ERROR_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&ci(&ERROR_WORDS.join("|"))).expect("regex"));
static FALSE_ALARM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        "{WORD_START}0 {}{WORD_END}|{}{WORD_END}",
        ci("(failed|errors?)"),
        ci("no errors?")
    ))
    .expect("regex")
});
static GENERIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!("^{}", ci("(command exited with code [0-9]+|wall time:)"))).expect("regex")
});

fn hit(re: &Regex, s: &str) -> bool {
    re.is_match(s).unwrap_or(false)
}

/// 도구 실패 본문에서 실제 문제를 말하는 줄을 앞에 세운다.
pub fn error_summary(text: &str, max: usize) -> String {
    let lines: Vec<&str> = text
        .split('\n')
        .map(trim_end)
        .filter(|l| !trim(l).is_empty())
        .collect();
    let mut picked: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| hit(&ERROR_LINE, l) && !hit(&FALSE_ALARM, l) && !hit(&GENERIC, l))
        .collect();
    if picked.len() > MAX_LINES {
        picked = picked[picked.len() - MAX_LINES..].to_vec();
    }
    if picked.is_empty() {
        let kept: Vec<&str> = lines.iter().copied().filter(|l| !hit(&GENERIC, l)).collect();
        picked = kept[kept.len().saturating_sub(MAX_LINES)..].to_vec();
    }
    let rest = lines.iter().copied().filter(|l| !picked.contains(l));
    let joined = picked.iter().copied().chain(rest).collect::<Vec<_>>().join("\n");
    prefix16(&joined, max)
}

/// 읽은 질문 하나 → 사건 카드(`ts` 는 뒤에 붙는다).
pub fn question_event(q: &Question, ts: &JsValue) -> JsValue {
    let options = q
        .options
        .iter()
        .map(|o| {
            JsValue::object([
                ("label", JsValue::String(o.label.clone())),
                ("description", JsValue::String(o.description.clone())),
            ])
        })
        .collect();
    JsValue::object([
        ("kind", JsValue::str("question")),
        ("text", JsValue::String(q.question.clone())),
        ("options", JsValue::Array(options)),
        ("ts", ts.clone()),
    ])
}

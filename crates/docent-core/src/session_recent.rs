//! 세션 목록의 "최근 작업" 한 줄(`app/session-recent.mjs`). 모델을 부르지 않고 전사 꼬리에서 고른다.
//! 에이전트의 마지막 답은 보통 결론부터 쓰므로 그 첫 문장을 쓰고, 답 글이 없으면 마지막 사용자 요청을 쓴다.
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::js::{JS_WS_CLASS, JsValue, collapse_whitespace, prefix16, trim, utf16_len};
use crate::session_view::text_of;

const MAX: usize = 160;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

static RULE: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^(?:[-*_=][{JS_WS_CLASS}]*){{3,}}$")));
static MARKS: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^(?:#{{1,6}}[{ws}]+|>[{ws}]*|[-*+][{ws}]+|[0-9]+[.)][{ws}]+)+",
        ws = JS_WS_CLASS
    ))
});
static LINK: LazyLock<Regex> = LazyLock::new(|| regex(r"\[([^\]]*)\]\([^)]*\)"));
static EMPHASIS: LazyLock<Regex> = LazyLock::new(|| regex(r"\*\*|__|`"));
static SENTENCE_END: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"[.!?。](?=[{JS_WS_CLASS}]|$)")));

/// Markdown 답에서 화면 한 줄에 쓸 첫 문장. 코드 블록, 표, 구분선은 건너뛴다.
pub fn first_sentence(text: &str) -> String {
    let mut fenced = false;
    for raw in text.split('\n') {
        let line = trim(raw);
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced
            || line.is_empty()
            || line.starts_with('|')
            || line.starts_with('<')
            || RULE.is_match(line).unwrap_or(false)
        {
            continue;
        }
        let stripped = MARKS.replace(line, "");
        let linked = LINK.replace_all(&stripped, "$1");
        let plain = collapse_whitespace(&EMPHASIS.replace_all(&linked, ""));
        if plain.is_empty() {
            continue;
        }
        let sentence = match SENTENCE_END.find(&plain).ok().flatten() {
            Some(m) => &plain[..m.end()],
            None => &plain,
        };
        return if utf16_len(sentence) > MAX {
            format!("{}…", prefix16(sentence, MAX - 1))
        } else {
            sentence.to_string()
        };
    }
    String::new()
}

/// 정규화된 이벤트(`{kind, text}`) 목록에서 최근 작업 한 줄. 없으면 "".
pub fn recent_line(events: &[JsValue]) -> String {
    for kind in ["assistant", "user"] {
        for ev in events.iter().rev() {
            if !ev.get("kind").as_str().is_some_and(|k| k.eq_str(kind)) {
                continue;
            }
            let line = first_sentence(&text_of(ev.get("text")));
            if !line.is_empty() {
                return line;
            }
        }
    }
    String::new()
}

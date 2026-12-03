//! `scripts/transcript-jsonl.mjs`: jsonl 줄 읽기, 제목 뽑기, 전사 머리말.
use docent_core::js::{JsValue, collapse_whitespace, parse, prefix16, trim, utf16_len};

use crate::val::ts;

const UNKNOWN: &str = "?";
const TASK_MARK: &str = "=== TASK ===";

/// jsonl 글을 줄마다 JSON 객체(배열 포함)로. 못 읽는 줄과 객체가 아닌 줄은 건너뛴다. `map` 은 호스트 엔트리를 다른 모양으로 바꾼다.
pub fn json_lines<'a>(
    text: &'a str,
    map: impl Fn(JsValue) -> JsValue + 'a,
) -> impl Iterator<Item = JsValue> + 'a {
    text.split('\n').filter_map(move |line| {
        if line.is_empty() {
            return None;
        }
        match parse(line) {
            Ok(v @ (JsValue::Object(_) | JsValue::Array(_))) => Some(map(v)),
            _ => None,
        }
    })
}

fn is_ws(c: char) -> bool {
    u16::try_from(c as u32).is_ok_and(docent_core::js::is_js_space)
}

fn is_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// `/^[─━═=\-_*~`]{3,}/`.
fn rule_line(line: &str) -> bool {
    line.chars().take_while(|c| "─━═=-_*~`".contains(*c)).count() >= 3
}

/// `/^<\/?[A-Za-z][^<>]*>$/`.
fn tag_only(line: &str) -> bool {
    let Some(inner) = line.strip_prefix('<').and_then(|l| l.strip_suffix('>')) else {
        return false;
    };
    let inner = inner.strip_prefix('/').unwrap_or(inner);
    inner.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && !inner.contains(['<', '>'])
}

/// `/^\[(Orca|Payload|Reply|For your information)[\s:]/`.
fn harness_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('[') else { return false };
    ["Orca", "Payload", "Reply", "For your information"].iter().any(|w| {
        rest.strip_prefix(w)
            .and_then(|r| r.chars().next())
            .is_some_and(|c| c == ':' || is_ws(c))
    })
}

/// 글머리 뒤 공백을 걷고 남은 글(줄 끝 문자가 없어야 `.` 이 닿는다).
fn after_ws(rest: &str) -> Option<&str> {
    let body = rest.trim_start_matches(is_ws);
    (!body.chars().any(is_terminator)).then_some(body)
}

/// `/^Subject:\s*(.+)$/` 의 1번 묶음.
fn subject(line: &str) -> Option<&str> {
    let body = after_ws(line.strip_prefix("Subject:")?)?;
    (!body.is_empty()).then_some(body)
}

enum Heading<'a> {
    No,
    Bare,
    Text(&'a str),
}

/// `/^#{1,6}(?:\s+(.*))?$/`.
fn heading(line: &str) -> Heading<'_> {
    let hashes = line.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return Heading::No;
    }
    let rest = &line[hashes..];
    if rest.is_empty() {
        return Heading::Bare;
    }
    if !rest.starts_with(is_ws) {
        return Heading::No;
    }
    after_ws(rest).map_or(Heading::No, Heading::Text)
}

/// 첫 사용자 발화에서 목록 제목을 뽑는다. 쓸 줄이 없으면 None.
pub fn title_of(text: Option<&str>, max: usize) -> Option<String> {
    let text = text?;
    let lines: Vec<&str> = text.split('\n').map(trim).collect();
    let task = lines.iter().position(|l| *l == TASK_MARK);
    let mut head: Option<&str> = None;
    let mut quoted = false;
    let mut found: Option<&str> = None;
    for line in &lines[task.map_or(0, |i| i + 1)..] {
        let line = *line;
        if quoted {
            if line == ">>>" {
                quoted = false;
            }
            continue;
        }
        if line == "<<<" {
            quoted = true;
            continue;
        }
        if line.is_empty()
            || (line.starts_with('[') && line.ends_with(']') && harness_line(line))
            || rule_line(line)
            || tag_only(line)
        {
            continue;
        }
        let subj = subject(line);
        match heading(line) {
            Heading::No => {}
            h => {
                if head.is_none() {
                    head = match h {
                        Heading::Text(t) => Some(trim(t)).filter(|t| !t.is_empty()),
                        _ => None,
                    };
                }
                continue;
            }
        }
        found = Some(subj.unwrap_or(line));
        break;
    }
    let flat = collapse_whitespace(found.or(head)?);
    if flat.is_empty() {
        return None;
    }
    Some(if utf16_len(&flat) > max {
        format!("{}…", prefix16(&flat, max))
    } else {
        flat
    })
}

/// 전사 맨 앞 머리말 줄들. 모르는 값(nullish)은 `?`.
pub fn transcript_header(title: &JsValue, source: &str, cwd: &JsValue, started: &JsValue) -> Vec<String> {
    let or_unknown = |v: &JsValue| if v.is_nullish() { UNKNOWN.to_string() } else { ts(v) };
    vec![
        format!("# {}", ts(title)),
        String::new(),
        format!("- 원본: {source}"),
        format!("- 작업 폴더: {}", or_unknown(cwd)),
        format!("- 시작: {}", or_unknown(started)),
        String::new(),
    ]
}

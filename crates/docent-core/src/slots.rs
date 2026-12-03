//! 답 읽기(`app/slots.mjs`). 보이는 답은 결론, 자유 설명, 접힌 자세히다. 기계용 메타데이터는 보이지 않는다.
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::js::{JS_WS_CLASS, JsValue, trim};

const DETAIL_HEAD: &str = "더 자세히";

fn status_of(c: &str) -> Option<&'static str> {
    match c {
        "✅" => Some("done"),
        "⏳" => Some("running"),
        "⛔" => Some("blocked"),
        _ => None,
    }
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

static FENCE_EDGE: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"^(?:[ \t]*>[ \t]?)*[ \t]*(`{3,}|~{3,})([^\n\r\u{2028}\u{2029}]*)$")
});
static METADATA: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(r"^[{JS_WS_CLASS}]*<!--[{JS_WS_CLASS}]*/?docent-(?:learning|source)(?![A-Za-z0-9_])"))
});
static EVIDENCE: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^[{JS_WS_CLASS}]*근거[{JS_WS_CLASS}]*:[{JS_WS_CLASS}]*(?:\[ref:|없음[{JS_WS_CLASS}]*$)"
    ))
});
static DETAIL: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!("^{DETAIL_HEAD}[{JS_WS_CLASS}]*:[{JS_WS_CLASS}]*$")));
static CODE_SPAN: LazyLock<Regex> = LazyLock::new(|| regex(r"`+[^`]*`+"));
static REF: LazyLock<Regex> = LazyLock::new(|| regex(r"\[ref:[^\]\r\n]+\]"));

fn test(re: &Regex, s: &str) -> bool {
    re.is_match(s).unwrap_or(false)
}

/// 울타리 줄이면 (울타리 글자, 닫는 줄인가).
pub(crate) struct Edge<'a> {
    pub marker: &'a str,
    pub closing: bool,
}

pub(crate) fn fence_edge(line: &str) -> Option<Edge<'_>> {
    let caps = FENCE_EDGE.captures(line).ok().flatten()?;
    Some(Edge {
        marker: caps.get(1)?.as_str(),
        closing: trim(caps.get(2)?.as_str()).is_empty(),
    })
}

fn closes(edge: &Edge, fence: &str) -> bool {
    edge.closing && edge.marker.as_bytes()[0] == fence.as_bytes()[0] && edge.marker.len() >= fence.len()
}

/// 코드 조각(인라인 코드)이 아닌 곳에서만 `[ref:...]` 를 뺀다.
fn strip_refs(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    for m in CODE_SPAN.find_iter(line).flatten() {
        out.push_str(&REF.replace_all(&line[last..m.start()], ""));
        out.push_str(m.as_str());
        last = m.end();
    }
    out.push_str(&REF.replace_all(&line[last..], ""));
    out
}

fn visible_lines(raw: &str) -> Vec<String> {
    let mut fence: Option<&str> = None;
    let mut metadata = false;
    let mut out = Vec::new();
    for line in raw.split('\n') {
        let edge = fence_edge(line);
        if let Some(open) = fence {
            out.push(line.to_string());
            if edge.as_ref().is_some_and(|e| closes(e, open)) {
                fence = None;
            }
            continue;
        }
        if metadata {
            if line.contains("-->") {
                metadata = false;
            }
            continue;
        }
        if test(&METADATA, line) {
            metadata = !line.contains("-->");
            continue;
        }
        if let Some(e) = edge {
            fence = Some(e.marker);
            out.push(line.to_string());
            continue;
        }
        if test(&EVIDENCE, line) {
            continue;
        }
        out.push(strip_refs(line));
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub status: Option<&'static str>,
    pub headline: String,
    pub explain: String,
    pub details: Vec<String>,
}

impl Answer {
    pub fn to_js(&self) -> JsValue {
        JsValue::object([
            ("status", self.status.map_or(JsValue::Null, JsValue::str)),
            ("headline", JsValue::str(&self.headline)),
            ("explain", JsValue::str(&self.explain)),
            ("details", JsValue::Array(self.details.iter().map(|d| JsValue::str(d)).collect())),
        ])
    }
}

pub fn parse_answer(raw: &str) -> Answer {
    let lines = visible_lines(raw);
    let mut i = 0;
    while i < lines.len() && trim(&lines[i]).is_empty() {
        i += 1;
    }
    let mut headline = trim(lines.get(i).map_or("", String::as_str)).to_string();
    let mut status = None;
    if let Some(first) = headline.chars().next()
        && let Some(s) = status_of(&headline[..first.len_utf8()])
    {
        status = Some(s);
        headline = trim(&headline[first.len_utf8()..]).to_string();
    }
    i += 1;

    let mut explain: Vec<&str> = Vec::new();
    let mut details: Vec<Vec<&str>> = Vec::new();
    let mut in_details = false;
    let mut fence: Option<&str> = None;
    for line in lines.iter().skip(i) {
        let edge = fence_edge(line);
        if fence.is_none() && test(&DETAIL, line) {
            in_details = true;
            details.push(Vec::new());
            continue;
        }
        match details.last_mut() {
            Some(section) if in_details => section.push(line),
            _ => explain.push(line),
        }
        if let Some(e) = edge {
            match fence {
                None => fence = Some(e.marker),
                Some(open) if closes(&e, open) => fence = None,
                _ => {}
            }
        }
    }
    Answer {
        status,
        headline,
        explain: trim(&explain.join("\n")).to_string(),
        details: details
            .iter()
            .map(|s| s.join("\n").trim_matches('\n').to_string())
            .filter(|s| !trim(s).is_empty())
            .collect(),
    }
}

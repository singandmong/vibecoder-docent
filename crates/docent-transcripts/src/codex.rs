//! `scripts/transcript-codex.mjs`: Codex CLI 세션 → 전사, 목록 메타, 사건.
use std::sync::LazyLock;

use docent_core::evidence::{MarkOpts, SourceWriter};
use docent_core::work_map::WorkFacts;
use docent_core::js::{JS_WS_CLASS, JsStr, JsValue, collapse_whitespace, parse, prefix16, trim, utf16_len};
use fancy_regex::{Regex, RegexBuilder};

use docent_core::event_text::{error_summary, question_event};
use docent_core::js::ci;

use crate::event_text::{ask_lines, is_question, read_questions};
use crate::jsonl::{json_lines, title_of, transcript_header};
use crate::source::{mark, mark_keyed};
use crate::val::{
    Doc, KeyMap, R, UNDEF, array_or_empty, as_string, clip, ellipsize, elem_js, elem_str, empty_object,
    find_string_value, is_s, iter_or_empty, join_js, p, squash, throw, trim_of, ts,
};
use crate::work_facts::{Call, Collector};

const ERROR_LINES: usize = 8;
const USER_MAX: usize = 4000;
const TITLE_MAX: usize = 60;
const FIRST_MAX: usize = 140;
const EVENT_HEAD: usize = 600;

fn re(pattern: &str) -> Regex {
    RegexBuilder::new(pattern).backtrack_limit(usize::MAX).build().expect("regex")
}

static WRAPPER_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(r"^(?:<([a-z]+(?:_[a-z]+)+)>[\s\S]*?</\1>[{JS_WS_CLASS}]*)+"))
});
static EXEC_CMD: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(r#"cmd[{JS_WS_CLASS}]*:[{JS_WS_CLASS}]*"((?:[^"\\]|\\[^\n\r\x{{2028}}\x{{2029}}])*)""#))
});
static QUOTED: LazyLock<Regex> =
    LazyLock::new(|| re(r#""((?:[^"\\]|\\[^\n\r\x{2028}\x{2029}])*)""#));
static SHELLISH: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"[{JS_WS_CLASS}|&;`$]")));
static SCRIPT_FAILED: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?:^|(?<=[\n\r\x{2028}\x{2029}]))Script (?:failed|error)(?![A-Za-z0-9_])")
});
static EXIT_CODE_JSON: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r#""exit_code"[{JS_WS_CLASS}]*:[{JS_WS_CLASS}]*(-?[0-9]+)"#)));
static EXIT_CODE_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!("{}[{JS_WS_CLASS}]+(-?[0-9]+)", ci("exit(?:ed)? (?:with )?code")))
});

fn is_inj(t: &str) -> bool {
    const PREFIXES: [&str; 6] = [
        "<environment_context>",
        "<recommended_plugins>",
        "<user_instructions>",
        "<skill>",
        "# AGENTS.md instructions",
        "</image>",
    ];
    PREFIXES.iter().any(|p| t.starts_with(p))
        || t.strip_prefix("<image")
            .and_then(|r| r.chars().next())
            .is_some_and(|c| c == '>' || trim(&c.to_string()).is_empty())
}

fn rx<T>(r: Result<T, fancy_regex::Error>) -> R<T> {
    r.or_else(|e| throw(format!("regex: {e}")))
}

/// 사용자 메시지 payload 에서 실제 발화만 모은다. 없으면 None.
fn user_text(payload: &JsValue) -> R<Option<String>> {
    let mut parts = Vec::new();
    for b in iter_or_empty(payload.get("content"))? {
        let ty = b.get("type");
        if !is_s(ty, "input_text") && !is_s(ty, "text") {
            continue;
        }
        let raw = b.get("text");
        let raw = if raw.is_nullish() { String::new() } else { trim_of(raw)? };
        let mut t = match rx(WRAPPER_PREFIX.find(&raw))? {
            Some(m) => raw[m.end()..].to_string(),
            None => raw,
        };
        if t.is_empty() || is_inj(&t) {
            continue;
        }
        if t.starts_with("# Files mentioned by the user:") {
            const MARK: &str = "## My request:";
            t = t.find(MARK).map_or(String::new(), |i| trim(&t[i + MARK.len()..]).to_string());
        }
        if !t.is_empty() {
            parts.push(t);
        }
    }
    Ok((!parts.is_empty()).then(|| parts.join("\n")))
}

fn block_text(content: &JsValue) -> R<String> {
    Ok(block_text16(content)?.to_utf8_lossy())
}

/// `block_text` 를 UTF-16 글 그대로(라이브 사건 글).
fn block_text16(content: &JsValue) -> R<JsStr> {
    if let Some(s) = content.as_str() {
        return Ok(s.clone());
    }
    let mut parts = Vec::new();
    for b in array_or_empty(content)? {
        if b.truthy() {
            let ty = b.get("type");
            if is_s(ty, "input_text") || is_s(ty, "output_text") || is_s(ty, "text") {
                parts.push(elem_js(b.get("text")));
            }
        }
    }
    Ok(join_js(parts, "\n"))
}

fn parse_args(raw: &JsValue) -> JsValue {
    match raw {
        r if !r.truthy() => JsValue::Null,
        JsValue::Object(_) | JsValue::Array(_) => raw.clone(),
        other => parse(&ts(other)).unwrap_or(JsValue::Null),
    }
}

/// exec 커스텀 호출의 input 은 JS 스니펫. 안의 cmd 문자열들을 한 줄로.
fn exec_cmd(input: &JsValue) -> R<Option<String>> {
    let src = if input.is_nullish() { String::new() } else { ts(input) };
    let unescape = |m: &str| match parse(&format!("\"{m}\"")) {
        Ok(v) => v.as_str().map_or_else(|| m.to_string(), JsStr::to_utf8_lossy),
        Err(_) => m.to_string(),
    };
    let mut cmds = Vec::new();
    for c in EXEC_CMD.captures_iter(&src) {
        cmds.push(unescape(rx(c)?.get(1).map_or("", |m| m.as_str())));
    }
    if !cmds.is_empty() {
        return Ok(Some(cmds.join("; ")));
    }
    for c in QUOTED.captures_iter(&src) {
        let s = unescape(rx(c)?.get(1).map_or("", |m| m.as_str()));
        if utf16_len(&s) > 3 && rx(SHELLISH.is_match(&s))? {
            return Ok(Some(s));
        }
    }
    Ok(None)
}

fn summarize_call(call: &JsValue) -> R<String> {
    let args = parse_args(call.get("arguments"));
    if is_s(call.get("name"), "exec") {
        let input = call.get("input").or(call.get("arguments"));
        if let Some(cmd) = exec_cmd(input)?.filter(|c| !c.is_empty()) {
            return Ok(clip(&squash(&cmd), 100));
        }
    }
    if args.truthy() {
        let preferred = ["cmd", "command", "task_name", "target", "title", "description"]
            .iter()
            .map(|k| args.get(k))
            .find(|v| !v.is_nullish())
            .unwrap_or(&UNDEF);
        if let Some(s) = preferred.as_str() {
            return Ok(clip(&squash(&s.to_utf8_lossy()), 100));
        }
        let accept = |s: &JsStr| !s.is_empty() && !s.to_utf8_lossy().starts_with("gAAAAA");
        if let Some(first) = find_string_value(&args, None, accept) {
            return Ok(clip(&squash(&first.to_utf8_lossy()), 100));
        }
    }
    Ok(String::new())
}

fn output_text(output: &JsValue) -> R<String> {
    if let Some(s) = output.as_str() {
        return Ok(s.to_utf8_lossy());
    }
    let mut parts = Vec::new();
    for b in array_or_empty(output)? {
        if b.truthy() && b.get("text").as_str().is_some() {
            parts.push(elem_str(b.get("text")));
        }
    }
    Ok(parts.join("\n"))
}

/// 도구 출력이 실패인지. exec 래퍼는 "Script failed/error", 셸 결과는 0 아닌 exit_code.
fn is_error_output(output: &JsValue) -> R<bool> {
    let t = output_text(output)?;
    if rx(SCRIPT_FAILED.is_match(&t))? {
        return Ok(true);
    }
    let caps = match rx(EXIT_CODE_JSON.captures(&t))? {
        Some(c) => Some(c),
        None => rx(EXIT_CODE_TEXT.captures(&t))?,
    };
    Ok(caps.is_some_and(|c| c.get(1).and_then(|m| m.as_str().parse::<f64>().ok()).is_some_and(|n| n != 0.0)))
}

fn is_ask(call: &JsValue) -> bool {
    is_question("codex", call.get("name"))
}

fn call_id(call: &JsValue) -> &JsValue {
    call.get("call_id").or(call.get("id"))
}

fn tool_lines(
    w: &mut SourceWriter,
    results: &KeyMap<&JsValue>,
    entry: &JsValue,
    call: &JsValue,
    part: &str,
    c: &mut Collector,
) -> R<Vec<String>> {
    let name = call.get("name");
    let mut head = vec![format!("→ {}({})", ts(name), summarize_call(call)?)];
    head.extend(ask_lines("codex", name, call.get("arguments")));
    let opts = MarkOpts { role: Some("assistant"), part: Some(part), ..MarkOpts::default() };
    let (block, key) = mark_keyed(w, entry, &head.join("\n"), opts);
    let mut out = vec![block];
    let found = results.get(call_id(call));
    let mut result_key = None;
    match found {
        None => out.push("  (결과 없음)".into()),
        Some(result) => {
            let output = p(result, "payload")?.get("output");
            let body = output_text(output)?;
            let n = if body.is_empty() { 0 } else { body.split('\n').count() };
            let summary = if is_error_output(output)? {
                format!("⇒ {} 에러\n  {}", ts(name), body.split('\n').take(ERROR_LINES).collect::<Vec<_>>().join("\n  "))
            } else if is_ask(call) {
                format!("⇒ {} 사용자 답:\n  {}", ts(name), clip(&body, USER_MAX).split('\n').collect::<Vec<_>>().join("\n  "))
            } else {
                format!("⇒ {} ok, {n}줄", ts(name))
            };
            let part = format!("result:{}", ts(call_id(call)));
            let (block, k) =
                mark_keyed(w, result, &summary, MarkOpts { role: Some("tool"), part: Some(&part), ..MarkOpts::default() });
            out.push(block);
            result_key = k;
        }
    }
    if c.is_on() {
        let input = call.get("input").or(call.get("arguments"));
        let raw = as_string(input).unwrap_or_default();
        let args = parse_args(call.get("arguments"));
        let name = elem_str(name);
        let fact = Call {
            key,
            result_key,
            ts: as_string(entry.get("timestamp")),
            name: &name,
            args: &args,
            result: found.map(|r| r.get("payload")),
        };
        c.codex(&fact, &raw, || exec_cmd(input).ok().flatten());
    }
    Ok(out)
}

fn first_user_text(entries: &[JsValue]) -> R<Option<String>> {
    for e in entries {
        let pl = e.get("payload");
        if !is_s(e.get("type"), "response_item") || !is_s(pl.get("type"), "message") || !is_s(pl.get("role"), "user") {
            continue;
        }
        if let Some(t) = user_text(pl)? {
            return Ok(Some(t));
        }
    }
    Ok(None)
}

fn session_meta_payload(entries: &[JsValue]) -> &JsValue {
    entries.iter().find(|e| is_s(e.get("type"), "session_meta")).map_or(&UNDEF, |e| e.get("payload"))
}

fn transcript_of(entries: &[JsValue], source: &str, c: &mut Collector) -> R<String> {
    let empty = empty_object();
    let meta = Some(session_meta_payload(entries)).filter(|m| !m.is_nullish()).unwrap_or(&empty);
    let sid = meta.get("session_id").or(meta.get("id"));
    let mut w = SourceWriter::new(&format!("codex:{}", if sid.is_nullish() { String::new() } else { ts(sid) }), None);
    let mut results: KeyMap<&JsValue> = KeyMap::new();
    for e in entries {
        let pl = e.get("payload");
        if is_s(e.get("type"), "response_item")
            && (is_s(pl.get("type"), "custom_tool_call_output") || is_s(pl.get("type"), "function_call_output"))
            && pl.get("call_id").truthy()
        {
            results.set(pl.get("call_id"), e);
        }
    }

    let first = first_user_text(entries)?;
    let title = first
        .as_deref()
        .and_then(|f| title_of(Some(f), TITLE_MAX))
        .unwrap_or_else(|| "(제목 없음)".into());
    let started = {
        let t = meta.get("timestamp");
        if t.is_nullish() { entries.first().map_or(&UNDEF, |e| e.get("timestamp")) } else { t }
    };
    let mut doc = Doc::new(transcript_header(&JsValue::str(&title), source, meta.get("cwd"), started));

    let mut last_model = JsValue::Null;
    for e in entries {
        let pl = e.get("payload");
        let (ty, pty) = (e.get("type"), pl.get("type"));
        if is_s(ty, "turn_context") {
            if pl.get("model").truthy() && !crate::val::strict_eq(pl.get("model"), &last_model) {
                last_model = pl.get("model").clone();
                c.boundary();
                doc.section("system");
                let id = e.get("ordinal").or(pl.get("turn_id"));
                let part = format!("model:{}", if id.is_nullish() { String::new() } else { ts(id) });
                doc.out.push(mark(&mut w, e, &format!("(모델: {})", ts(pl.get("model"))), "system", Some(&part)));
            }
        } else if is_s(ty, "response_item") && is_s(pty, "message") {
            let role = pl.get("role");
            if is_s(role, "user") {
                let Some(t) = user_text(pl)? else { continue };
                c.boundary();
                doc.section("user");
                doc.out.push(mark(&mut w, e, &clip(&t, USER_MAX), "user", None));
            } else if is_s(role, "assistant") {
                let t = trim(&block_text(pl.get("content"))?).to_string();
                if t.is_empty() {
                    continue;
                }
                doc.section("assistant");
                let (block, key) = mark_keyed(&mut w, e, &t, MarkOpts { role: Some("assistant"), ..MarkOpts::default() });
                doc.out.push(block);
                c.text(key, &t);
            }
        } else if is_s(ty, "response_item") && (is_s(pty, "custom_tool_call") || is_s(pty, "function_call")) {
            doc.section("assistant");
            let part = format!("tool:{}", ts(call_id(pl)));
            doc.out.extend(tool_lines(&mut w, &results, e, pl, &part, c)?);
        } else if is_s(ty, "compacted") {
            c.boundary();
            doc.section("system");
            let o = e.get("ordinal");
            let part = format!("compacted:{}", if o.is_nullish() { String::new() } else { ts(o) });
            doc.out.push(mark(&mut w, e, "(여기서 이전 대화가 요약되고 압축됨)", "system", Some(&part)));
        } else if is_s(ty, "event_msg") && is_s(pty, "turn_aborted") {
            c.boundary();
            doc.section("system");
            let reason = pl.get("reason");
            let body = format!("(사용자가 실행을 중단함{})", if reason.truthy() { format!(": {}", ts(reason)) } else { String::new() });
            let id = pl.get("turn_id").or(e.get("ordinal"));
            let part = format!("aborted:{}", if id.is_nullish() { String::new() } else { ts(id) });
            doc.out.push(mark(&mut w, e, &body, "system", Some(&part)));
        }
    }
    Ok(doc.finish())
}

fn session_meta(entries: &[JsValue]) -> R<JsValue> {
    let meta = session_meta_payload(entries);
    let Some(first) = first_user_text(entries)? else { return Ok(JsValue::Null) };
    let flat = collapse_whitespace(&first);
    let title = title_of(Some(&first), TITLE_MAX).unwrap_or_else(|| ellipsize(&flat, TITLE_MAX));
    let nul = |v: &JsValue| if v.is_nullish() { JsValue::Null } else { v.clone() };
    let started = {
        let t = meta.get("timestamp");
        if t.is_nullish() { entries.first().map_or(&UNDEF, |e| e.get("timestamp")) } else { t }
    };
    Ok(JsValue::object([
        ("title", JsValue::str(&title)),
        ("cwd", nul(meta.get("cwd"))),
        ("started", nul(started)),
        ("first", JsValue::str(&ellipsize(&flat, FIRST_MAX))),
    ]))
}

fn ev(kind: &str, text: &str) -> JsValue {
    JsValue::object([("kind", JsValue::str(kind)), ("text", JsValue::str(text))])
}

fn events_of(entries: impl Iterator<Item = JsValue>) -> R<Vec<JsValue>> {
    let mut out = Vec::new();
    for e in entries {
        let pl = e.get("payload");
        let (ty, pty) = (e.get("type"), pl.get("type"));
        let ts_val = if e.get("timestamp").is_nullish() { JsValue::Null } else { e.get("timestamp").clone() };
        if is_s(ty, "response_item") && is_s(pty, "message") {
            if is_s(pl.get("role"), "user") {
                if let Some(t) = user_text(pl)? {
                    out.push(ev("user", &prefix16(&t, EVENT_HEAD)));
                }
            } else if is_s(pl.get("role"), "assistant") {
                let t = block_text16(pl.get("content"))?.trim();
                if !t.is_empty() {
                    out.push(JsValue::object([("kind", JsValue::str("assistant")), ("text", JsValue::String(t)), ("ts", ts_val)]));
                }
            }
        } else if is_s(ty, "response_item") && (is_s(pty, "custom_tool_call") || is_s(pty, "function_call")) && is_ask(pl) {
            for q in read_questions("codex", pl.get("name"), pl.get("arguments")) {
                out.push(question_event(&q, &ts_val));
            }
        } else if is_s(ty, "response_item")
            && (is_s(pty, "custom_tool_call_output") || is_s(pty, "function_call_output"))
            && is_error_output(pl.get("output"))?
        {
            out.push(ev("error", &error_summary(&output_text(pl.get("output"))?, EVENT_HEAD)));
        } else if is_s(ty, "event_msg") && is_s(pty, "task_complete") {
            out.push(ev("done", "작업이 끝났어요"));
        } else if is_s(ty, "event_msg") && is_s(pty, "turn_aborted") {
            let r = pl.get("reason");
            let text = format!("사용자가 실행을 중단했어요{}", if r.truthy() { format!(" ({})", ts(r)) } else { String::new() });
            out.push(ev("error", &text));
        }
    }
    Ok(out)
}

pub fn transcript(text: &str, path: &str) -> R<String> {
    let entries: Vec<JsValue> = json_lines(text, |e| e).collect();
    transcript_of(&entries, path, &mut Collector::off())
}

/// 전사와 어댑터 층 사실. 패치의 상대 경로는 호출의 `workdir`, 없으면 세션 `cwd` 로 푼다.
pub fn transcript_and_facts(text: &str, path: &str) -> R<(String, WorkFacts)> {
    let entries: Vec<JsValue> = json_lines(text, |e| e).collect();
    let mut c = Collector::new(as_string(session_meta_payload(&entries).get("cwd")), None);
    let md = transcript_of(&entries, path, &mut c)?;
    Ok((md, c.finish()))
}

pub fn meta(head: &str) -> R<JsValue> {
    let entries: Vec<JsValue> = json_lines(head, |e| e).collect();
    session_meta(&entries)
}

pub fn events(chunk: &str) -> R<Vec<JsValue>> {
    events_of(json_lines(chunk, |e| e))
}

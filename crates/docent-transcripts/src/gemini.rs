//! `scripts/transcript-gemini.mjs`: Gemini CLI 세션(.project_root 포함) → 전사, 목록 메타, 사건.
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

use docent_core::evidence::SourceWriter;
use docent_core::js::{JsObject, JsStr, JsValue, collapse_whitespace, prefix16, trim, trim_start};

use docent_core::event_text::{error_summary, question_event};

use crate::event_text::{ask_lines, is_question, read_questions};
use crate::jsonl::{json_lines, transcript_header};
use crate::paths::dirname;
use crate::source::mark;
use crate::val::{
    Doc, R, UNDEF, clip, ellipsize, elem_js, find_string_value, is_s, join_js, p, rest_without, squash,
    throw, ts,
};

const ERROR_LINES: usize = 8;
const USER_MAX: usize = 4000;
const SYSTEM_MAX: usize = 1500;
const FIRST_MAX: usize = 140;
const EVENT_HEAD: usize = 600;

/// PartListUnion → part 배열. 글 하나, part 하나, part 배열 모두 온다.
fn parts(content: &JsValue) -> Cow<'_, [JsValue]> {
    match content {
        JsValue::String(s) if s.is_empty() => Cow::Borrowed(&[]),
        JsValue::String(_) => Cow::Owned(vec![JsValue::object([("text", content.clone())])]),
        JsValue::Array(a) => Cow::Borrowed(a),
        JsValue::Object(_) => Cow::Owned(vec![content.clone()]),
        _ => Cow::Borrowed(&[]),
    }
}

/// 글 part 만 이어 붙인다(thought 는 뺀다).
fn part_text(content: &JsValue) -> String {
    part_text16(content).to_utf8_lossy()
}

/// `part_text` 를 UTF-16 글 그대로(라이브 사건 글).
fn part_text16(content: &JsValue) -> JsStr {
    join_js(parts(content).iter().filter(|p| p.get("text").as_str().is_some() && !p.get("thought").truthy()).map(|p| elem_js(p.get("text"))), "\n")
}

fn is_injected(t: &str) -> bool {
    let s = trim_start(t);
    s.starts_with("<session_context>") || s.starts_with("<hook_context>")
}

/// gemini-cli 의 isIgnoredUserContent.
fn is_ignored_user(t: &str) -> bool {
    let s = trim(t);
    s.is_empty() || s.starts_with('/') || s.starts_with('?') || is_injected(s)
}

fn summarize_args(args: &JsValue) -> String {
    if !args.truthy() || !matches!(args, JsValue::Object(_) | JsValue::Array(_)) {
        return String::new();
    }
    match find_string_value(args, None, |_| true) {
        Some(first) if !first.is_empty() => clip(&squash(&first.to_utf8_lossy()), 100),
        _ => String::new(),
    }
}

/// `d.fileDiff ?? d.fileContent ?? ""` (글이 아닌 값은 뒤에서 `.split` 이 던진다).
fn display_text(d: &JsValue) -> R<String> {
    match d {
        JsValue::String(s) => Ok(s.to_utf8_lossy()),
        JsValue::Object(_) => match d.get("fileDiff").or(d.get("fileContent")) {
            JsValue::String(s) => Ok(s.to_utf8_lossy()),
            v if !v.truthy() => Ok(String::new()),
            _ => throw("resultDisplay 값이 글이 아니에요"),
        },
        _ => Ok(String::new()),
    }
}

fn result_text(call: &JsValue) -> R<String> {
    let t = part_text(call.get("result"));
    if t.is_empty() { display_text(call.get("resultDisplay")) } else { Ok(t) }
}

/// 도구 호출 목록. 최신 기록은 msg.toolCalls, 일부는 content 의 functionCall part 로만 남는다.
fn tool_calls_of(m: &JsValue) -> R<Vec<JsValue>> {
    let tc = m.get("toolCalls");
    let has_length = match tc {
        JsValue::Array(a) => !a.is_empty(),
        JsValue::String(s) => !s.is_empty(),
        JsValue::Object(_) => tc.get("length").truthy(),
        _ => false,
    };
    if has_length {
        return match tc {
            JsValue::Array(a) => Ok(a.clone()),
            _ => throw("calls.entries is not a function"),
        };
    }
    let content = m.get("content");
    Ok(parts(content)
        .iter()
        .filter(|p| p.get("functionCall").truthy())
        .enumerate()
        .map(|(i, p)| {
            let f = p.get("functionCall");
            let id = if f.get("id").is_nullish() {
                JsValue::str(&format!("{}:{i}", ts(f.get("name"))))
            } else {
                f.get("id").clone()
            };
            JsValue::object([
                ("id", id),
                ("name", f.get("name").clone()),
                ("args", f.get("args").clone()),
                ("status", JsValue::str("executing")),
            ])
        })
        .collect())
}

struct Folded {
    meta: JsObject,
    messages: Vec<JsValue>,
}

/// 같은 id 는 처음 자리에 최신 값(Map.set), 지울 때는 그 자리부터 끝까지.
#[derive(Default)]
struct Messages {
    order: Vec<(String, JsValue)>,
    index: HashMap<String, usize>,
}

impl Messages {
    fn set(&mut self, id: String, m: JsValue) {
        match self.index.get(&id) {
            Some(&i) => self.order[i].1 = m,
            None => {
                self.index.insert(id.clone(), self.order.len());
                self.order.push((id, m));
            }
        }
    }
    fn truncate(&mut self, at: usize) {
        for (id, _) in self.order.drain(at..) {
            self.index.remove(&id);
        }
    }
}

fn id_of(m: &JsValue) -> Option<String> {
    m.get("id").as_str().map(JsStr::to_utf8_lossy)
}

fn assign(meta: &mut JsObject, rest: JsObject) {
    for (k, v) in rest.entries() {
        meta.insert(k.clone(), v.clone());
    }
}

/// 레코드 열을 접어 최종 대화로. `$set.messages` 는 전체를 갈아끼우고 `$rewindTo` 는 그 메시지부터 끝까지 지운다.
fn fold(entries: impl Iterator<Item = JsValue>) -> Folded {
    let mut meta = JsObject::new();
    let mut messages = Messages::default();
    let put_all = |messages: &mut Messages, list: &[JsValue]| {
        for m in list {
            if let Some(id) = id_of(m) {
                messages.set(id, m.clone());
            }
        }
    };
    for e in entries {
        if let Some(target) = e.get("$rewindTo").as_str().map(JsStr::to_utf8_lossy) {
            match messages.index.get(&target).copied() {
                Some(at) => messages.truncate(at),
                None => messages.truncate(0),
            }
        } else if e.get("$set").truthy() && matches!(e.get("$set"), JsValue::Object(_) | JsValue::Array(_)) {
            let set = e.get("$set");
            assign(&mut meta, rest_without(set, "messages"));
            if let JsValue::Array(ms) = set.get("messages") {
                messages.truncate(0);
                put_all(&mut messages, ms);
            }
        } else if id_of(&e).is_some() && e.get("type").as_str().is_some() {
            messages.set(id_of(&e).expect("id"), e);
        } else if e.get("sessionId").as_str().is_some() {
            assign(&mut meta, rest_without(&e, "messages"));
            if let JsValue::Array(ms) = e.get("messages") {
                put_all(&mut messages, ms);
            }
        }
    }
    Folded { meta, messages: messages.order.into_iter().map(|(_, m)| m).collect() }
}

/// `meta.directories?.[0]`.
fn first_directory(meta: &JsObject) -> JsValue {
    match meta.get("directories") {
        Some(JsValue::Array(a)) => a.first().cloned().unwrap_or_default(),
        Some(JsValue::String(s)) if !s.is_empty() => JsValue::String(s.slice(0, Some(1))),
        Some(JsValue::Object(o)) => o.get("0").cloned().unwrap_or_default(),
        _ => JsValue::Undefined,
    }
}

fn meta_get<'a>(meta: &'a JsObject, key: &str) -> &'a JsValue {
    meta.get(key).unwrap_or(&UNDEF)
}

fn tool_lines(w: &mut SourceWriter, msg: &JsValue, call: &JsValue, part: &str) -> R<Vec<String>> {
    let name = p(call, "name")?;
    let args = call.get("args");
    let mut head = vec![format!("→ {}({})", ts(name), summarize_args(args))];
    head.extend(ask_lines("gemini", name, args));
    let mut out = vec![mark(w, msg, &head.join("\n"), "assistant", Some(part))];
    let id = call.get("id");
    let result_part = format!("{}:result", if id.is_nullish() { part.to_string() } else { ts(id) });
    let status = call.get("status");
    if is_s(status, "error") || is_s(status, "cancelled") {
        let mut body = result_text(call)?;
        if body.is_empty() {
            body = "(취소됨)".into();
        }
        let text = format!("⇒ {} 에러\n  {}", ts(name), body.split('\n').take(ERROR_LINES).collect::<Vec<_>>().join("\n  "));
        out.push(mark(w, msg, &text, "tool", Some(&result_part)));
    } else if is_s(status, "success") {
        let body = result_text(call)?;
        let summary = if is_question("gemini", name) {
            format!("⇒ {} 사용자 답:\n  {}", ts(name), clip(&body, USER_MAX).split('\n').collect::<Vec<_>>().join("\n  "))
        } else {
            format!("⇒ {} ok, {}줄", ts(name), if body.is_empty() { 0 } else { body.split('\n').count() })
        };
        out.push(mark(w, msg, &summary, "tool", Some(&result_part)));
    } else {
        out.push("  (결과 없음)".into());
    }
    Ok(out)
}

fn transcript_of(entries: impl Iterator<Item = JsValue>, source: &str, project_root: Option<String>) -> R<String> {
    let Folded { meta, messages } = fold(entries);
    let sid = meta_get(&meta, "sessionId");
    let mut w = SourceWriter::new(&format!("gemini:{}", if sid.is_nullish() { String::new() } else { ts(sid) }), None);
    let summary = meta_get(&meta, "summary");
    let title = if summary.is_nullish() { JsValue::str("(제목 없음)") } else { summary.clone() };
    let dir0 = first_directory(&meta);
    let root = project_root.map_or(JsValue::Null, |r| JsValue::str(&r));
    let cwd = if dir0.is_nullish() { root } else { dir0 };
    let mut doc = Doc::new(transcript_header(&title, source, &cwd, meta_get(&meta, "startTime")));

    for m in &messages {
        let ty = m.get("type");
        if is_s(ty, "user") {
            let t = part_text(m.get("content"));
            if trim(&t).is_empty() || is_injected(&t) {
                continue;
            }
            doc.section("user");
            doc.out.push(mark(&mut w, m, &clip(&t, USER_MAX), "user", None));
        } else if is_s(ty, "gemini") {
            let t = trim(&part_text(m.get("content"))).to_string();
            let calls = tool_calls_of(m)?;
            if t.is_empty() && calls.is_empty() {
                continue;
            }
            doc.section("assistant");
            if !t.is_empty() {
                doc.out.push(mark(&mut w, m, &t, "assistant", Some("text")));
            }
            for (i, call) in calls.iter().enumerate() {
                let id = p(call, "id")?;
                let part = format!("tool:{}", if id.is_nullish() { i.to_string() } else { ts(id) });
                doc.out.extend(tool_lines(&mut w, m, call, &part)?);
            }
        } else if is_s(ty, "info") || is_s(ty, "warning") || is_s(ty, "error") {
            let t = trim(&part_text(m.get("content"))).to_string();
            if t.is_empty() {
                continue;
            }
            doc.section("system");
            doc.out.push(mark(&mut w, m, &clip(&t, SYSTEM_MAX), "system", None));
        }
    }
    Ok(doc.finish())
}

fn session_meta(entries: impl Iterator<Item = JsValue>) -> JsValue {
    let Folded { meta, messages } = fold(entries);
    let mut first = None;
    for m in &messages {
        if !is_s(m.get("type"), "user") {
            continue;
        }
        let t = collapse_whitespace(&part_text(m.get("content")));
        if is_ignored_user(&t) {
            continue;
        }
        first = Some(ellipsize(&t, FIRST_MAX));
        break;
    }
    let Some(first) = first else { return JsValue::Null };
    let summary = meta_get(&meta, "summary");
    let start = meta_get(&meta, "startTime");
    let dir0 = first_directory(&meta);
    let nul = |v: &JsValue| if v.is_nullish() { JsValue::Null } else { v.clone() };
    JsValue::object([
        ("title", if summary.is_nullish() { JsValue::str("(제목 없음)") } else { summary.clone() }),
        ("cwd", nul(&dir0)),
        ("started", nul(start)),
        ("first", JsValue::str(&first)),
    ])
}

/// 세션 파일 위쪽 폴더의 `.project_root` 표시 파일. chats/<file> 은 한 단계, chats/<parent>/<file> 은 두 단계 위에 있다.
fn project_root_of(session_path: &str) -> Option<String> {
    if session_path.is_empty() {
        return None;
    }
    let mut dir = dirname(session_path);
    for _ in 0..3 {
        dir = dirname(&dir);
        if let Ok(b) = fs::read(Path::new(&dir).join(".project_root")) {
            let root = trim(&String::from_utf8_lossy(&b)).to_string();
            if !root.is_empty() {
                return Some(root);
            }
        }
    }
    None
}

fn events_of(entries: impl Iterator<Item = JsValue>) -> R<Vec<JsValue>> {
    let mut out = Vec::new();
    let emit = |m: &JsValue, out: &mut Vec<JsValue>| -> R<()> {
        let ts_val = {
            let t = p(m, "timestamp")?;
            if t.is_nullish() { JsValue::Null } else { t.clone() }
        };
        let ty = m.get("type");
        if is_s(ty, "user") {
            let t = trim(&part_text(m.get("content"))).to_string();
            if !t.is_empty() && !is_injected(&t) {
                out.push(JsValue::object([("kind", JsValue::str("user")), ("text", JsValue::str(&prefix16(&t, EVENT_HEAD)))]));
            }
        } else if is_s(ty, "gemini") {
            let t = part_text16(m.get("content")).trim();
            if !t.is_empty() {
                out.push(JsValue::object([("kind", JsValue::str("assistant")), ("text", JsValue::String(t)), ("ts", ts_val.clone())]));
            }
            for call in tool_calls_of(m)? {
                let name = p(&call, "name")?;
                for q in read_questions("gemini", name, call.get("args")) {
                    out.push(question_event(&q, &ts_val));
                }
                if is_s(call.get("status"), "error") {
                    let s = error_summary(&result_text(&call)?, EVENT_HEAD);
                    out.push(JsValue::object([
                        ("kind", JsValue::str("error")),
                        ("tool", name.clone()),
                        ("text", JsValue::str(&s)),
                    ]));
                }
            }
        } else if is_s(ty, "error") {
            let t = trim(&part_text(m.get("content"))).to_string();
            if !t.is_empty() {
                let s = error_summary(&t, EVENT_HEAD);
                out.push(JsValue::object([("kind", JsValue::str("error")), ("text", JsValue::str(&s))]));
            }
        }
        Ok(())
    };
    for e in entries {
        if let JsValue::Array(ms) = e.get("$set").get("messages") {
            for m in ms {
                emit(m, &mut out)?;
            }
        } else if id_of(&e).is_some() && e.get("type").as_str().is_some() {
            emit(&e, &mut out)?;
        }
    }
    Ok(out)
}

pub fn transcript(text: &str, path: &str) -> R<String> {
    transcript_of(json_lines(text, |e| e), path, project_root_of(path))
}

pub fn meta(head: &str, path: &str) -> JsValue {
    let mut m = session_meta(json_lines(head, |e| e));
    if let JsValue::Object(o) = &mut m
        && o.get("cwd").is_none_or(JsValue::is_nullish)
    {
        o.set("cwd", project_root_of(path).map_or(JsValue::Null, |r| JsValue::str(&r)));
    }
    m
}

pub fn events(chunk: &str) -> R<Vec<JsValue>> {
    events_of(json_lines(chunk, |e| e))
}

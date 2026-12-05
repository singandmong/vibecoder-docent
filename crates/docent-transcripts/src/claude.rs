//! `scripts/transcript-claude.mjs`: Claude Code 세션(서브에이전트 sidecar 포함) → 전사, 목록 메타, 사건.
use std::fs;
use std::path::{Path, PathBuf};

use docent_core::evidence::{MarkOpts, SourceWriter};
use docent_core::js::{JsValue, collapse_whitespace, parse, prefix16, trim};
use docent_core::work_map::WorkFacts;

use docent_core::event_text::{error_summary, question_event};

use crate::event_text::{ask_lines, is_question, read_questions};
use crate::jsonl::{json_lines, title_of, transcript_header};
use crate::paths::{basename, dirname};
use crate::source::{bound_source_blocks, mark, mark_keyed};
use crate::val::{
    Doc, KeyMap, R, UNDEF, array_or_empty, as_string, clip, ellipsize, elem_str, find_string_value, is_s,
    iter_or_empty, js_le, js_lt, p, squash, stable_sort_by, strict_eq, throw, trim_js, trim_of, ts,
};
use crate::work_facts::{Call, Collector};

const ERROR_LINES: usize = 8;
const USER_MAX: usize = 4000;
const TITLE_MAX: usize = 60;
const SUB_PREFIX: &str = "  │ ";
const SUB_PROMPT_MAX: usize = 300;
const SUB_TEXT_MAX: usize = 400;
const SUB_MAX: usize = 8000;
const SUB_HEAD: usize = 3000;
const SUB_TAIL: usize = 4000;
const FIRST_MAX: usize = 140;
const EVENT_HEAD: usize = 600;

fn block_text(content: &JsValue) -> R<String> {
    if let Some(s) = content.as_str() {
        return Ok(s.to_utf8_lossy());
    }
    let mut parts = Vec::new();
    for b in array_or_empty(content)? {
        if is_s(p(b, "type")?, "text") {
            parts.push(elem_str(b.get("text")));
        }
    }
    Ok(parts.join("\n"))
}

fn summarize_input(input: &JsValue) -> String {
    if !input.truthy() {
        return String::new();
    }
    if let Some(d) = input.get("description").as_str() {
        return d.to_utf8_lossy();
    }
    match find_string_value(input, None, |_| true) {
        Some(first) if !first.is_empty() => clip(&squash(&first.to_utf8_lossy()), 100),
        _ => String::new(),
    }
}

/// 첫 사용자 발화(메타·도구결과 제외).
fn first_user_text(entries: &[JsValue]) -> R<Option<String>> {
    for e in entries {
        if !is_s(e.get("type"), "user") || e.get("isMeta").truthy() || e.get("isSidechain").truthy() {
            continue;
        }
        let t = trim(&block_text(e.get("message").get("content"))?).to_string();
        if !t.is_empty() {
            return Ok(Some(t));
        }
    }
    Ok(None)
}

/// 사용자 발화의 `<command-name>X</command-name>…` 맨 앞 표시를 X 로(정규식 `^<command-name>(.*?)</command-name>.*` 의 `s` 판).
fn command_name(s: &str) -> &str {
    const OPEN: &str = "<command-name>";
    const CLOSE: &str = "</command-name>";
    s.strip_prefix(OPEN)
        .and_then(|rest| rest.find(CLOSE).map(|i| &rest[..i]))
        .unwrap_or(s)
}

/// `<[^>]+>` 를 공백으로.
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        let after = &rest[i + 1..];
        match after.find('>') {
            Some(j) if j > 0 => {
                out.push_str(&rest[..i]);
                out.push(' ');
                rest = &after[j + 1..];
            }
            Some(_) => {
                // `<>`: `[^>]+` 가 한 글자도 못 먹는다. 이 `<` 는 그대로 두고 다음 위치부터.
                out.push_str(&rest[..=i]);
                rest = after;
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

fn session_meta(entries: &[JsValue]) -> R<JsValue> {
    let with_cwd = entries.iter().find(|e| e.get("cwd").truthy());
    let first = first_user_text(entries)?;
    let title = first
        .as_deref()
        .and_then(|f| title_of(Some(command_name(f)), TITLE_MAX))
        .unwrap_or_else(|| "(제목 없음)".to_string());
    let flat = first.as_deref().map_or(String::new(), |f| collapse_whitespace(&strip_tags(f)));
    let started = with_cwd
        .map(|e| e.get("timestamp"))
        .filter(|v| !v.is_nullish())
        .or_else(|| entries.first().map(|e| e.get("timestamp")))
        .filter(|v| !v.is_nullish());
    Ok(JsValue::object([
        ("title", JsValue::str(&title)),
        ("cwd", with_cwd.map(|e| e.get("cwd")).filter(|v| !v.is_nullish()).cloned().unwrap_or(JsValue::Null)),
        ("started", started.cloned().unwrap_or(JsValue::Null)),
        ("first", if flat.is_empty() { JsValue::Null } else { JsValue::str(&ellipsize(&flat, FIRST_MAX)) }),
    ]))
}

pub struct Subagent {
    id: String,
    source_id: String,
    jsonl: String,
    meta: JsValue,
}

fn walk(dir: &Path, rel: &str, out: &mut Vec<Subagent>) -> R<()> {
    let Ok(rd) = fs::read_dir(dir) else { return Ok(()) };
    let mut ents: Vec<(String, bool)> = rd
        .filter_map(Result::ok)
        .map(|d| (d.file_name().to_string_lossy().into_owned(), d.file_type().is_ok_and(|t| t.is_dir())))
        .collect();
    ents.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    for (name, is_dir) in ents {
        let path = dir.join(&name);
        let sub_rel = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if is_dir {
            walk(&path, &sub_rel, out)?;
        } else if name.len() >= 12 && name.starts_with("agent-") && name.ends_with(".jsonl") {
            let id = name[6..name.len() - 6].to_string();
            let meta = fs::read(dir.join(format!("agent-{id}.meta.json")))
                .ok()
                .and_then(|b| parse(&String::from_utf8_lossy(&b)).ok())
                .unwrap_or_else(crate::val::empty_object);
            let jsonl = match fs::read(&path) {
                Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                Err(e) => return throw(format!("{}: {e}", path.display())),
            };
            out.push(Subagent { id, source_id: sub_rel, jsonl, meta });
        }
    }
    Ok(())
}

/// `<dir>/<sessionId>/subagents/**/agent-<id>.jsonl` + `.meta.json`. 폴더가 없으면 빈 배열.
pub fn read_subagents(session_path: &str) -> R<Vec<Subagent>> {
    let root: PathBuf = Path::new(&dirname(session_path))
        .join(basename(session_path, ".jsonl"))
        .join("subagents");
    let mut out = Vec::new();
    walk(&root, "", &mut out)?;
    Ok(out)
}

type Results<'a> = KeyMap<(&'a JsValue, &'a JsValue)>;

fn tool_results<'a>(entries: &[&'a JsValue]) -> R<Results<'a>> {
    let mut results = KeyMap::new();
    for &entry in entries {
        if !is_s(entry.get("type"), "user") {
            continue;
        }
        let Some(content) = entry.get("message").get("content").as_array() else { continue };
        for result in content {
            if is_s(p(result, "type")?, "tool_result") {
                results.set(result.get("tool_use_id"), (entry, result));
            }
        }
    }
    Ok(results)
}

fn prefixed(prefix: &str, text: &str) -> String {
    text.split('\n').map(|l| format!("{prefix}{l}")).collect::<Vec<_>>().join("\n")
}

/// 호출과 결과 틀을 쓰고, 사실 수집기가 켜져 있으면 그 key 로 사실을 적는다.
fn tool_blocks(
    w: &mut SourceWriter,
    results: &Results<'_>,
    entry: &JsValue,
    call: &JsValue,
    prefix: &str,
    c: &mut Collector,
) -> R<Vec<String>> {
    let name = call.get("name");
    let mut lines = vec![format!("{prefix}→ {}({})", ts(name), summarize_input(call.get("input")))];
    lines.extend(ask_lines("claude", name, call.get("input")).into_iter().map(|l| format!("{prefix}{l}")));
    let id = ts(call.get("id"));
    let part = format!("tool:{id}");
    let opts = MarkOpts { role: Some("assistant"), part: Some(&part), ..MarkOpts::default() };
    let (block, key) = mark_keyed(w, entry, &lines.join("\n"), opts);
    let mut out = vec![block];
    let found = results.get(call.get("id"));
    let mut result_key = None;
    match found {
        None => out.push(format!("{prefix}  (결과 없음)")),
        Some(&(found_entry, r)) => {
            let body = block_text(r.get("content"))?;
            let n = if body.is_empty() { 0 } else { body.split('\n').count() };
            let summary = if r.get("is_error").truthy() {
                format!("⇒ {} 에러\n  {}", ts(name), body.split('\n').take(ERROR_LINES).collect::<Vec<_>>().join("\n  "))
            } else if is_question("claude", name) {
                format!("⇒ {} 사용자 답:\n  {}", ts(name), clip(&body, USER_MAX).split('\n').collect::<Vec<_>>().join("\n  "))
            } else {
                format!("⇒ {} ok, {n}줄", ts(name))
            };
            let part = format!("result:{id}");
            let opts = MarkOpts { role: Some("tool"), part: Some(&part), original: Some(r), ..MarkOpts::default() };
            let (block, k) = mark_keyed(w, found_entry, &prefixed(prefix, &summary), opts);
            out.push(block);
            result_key = k;
        }
    }
    if c.is_on() {
        let name = elem_str(name);
        c.claude(&Call {
            key,
            result_key,
            ts: as_string(entry.get("timestamp")),
            name: &name,
            args: call.get("input"),
            result: found.map(|&(_, r)| r),
        });
    }
    Ok(out)
}

fn subagent_block(sub: &Subagent, namespace: &str, parent: &mut Collector) -> R<Vec<String>> {
    let entries: Vec<JsValue> = json_lines(&sub.jsonl, |e| e).collect();
    let refs: Vec<&JsValue> = entries.iter().collect();
    let results = tool_results(&refs)?;
    let meta = &sub.meta;
    if meta.is_nullish() {
        return throw("Cannot destructure property 'agentType' of 'sub.meta'");
    }
    let (agent_type, description, model) = (meta.get("agentType"), meta.get("description"), meta.get("model"));
    let kind = if agent_type.is_nullish() { "서브에이전트".to_string() } else { ts(agent_type) };
    let who = format!("{kind}{}", if model.truthy() { format!("({})", ts(model)) } else { String::new() });
    let agent = format!("{kind} ({})", sub.id);
    let mut w = SourceWriter::new(&format!("{namespace}:agent:{}", sub.source_id), Some(&agent));
    let mut c = if parent.is_on() {
        let cwd = entries.iter().find_map(|e| as_string(e.get("cwd")));
        Collector::new(cwd, Some(agent.clone()))
    } else {
        Collector::off()
    };
    let mut blocks = Vec::new();
    let mut first = true;
    for e in &entries {
        let ty = e.get("type");
        if is_s(ty, "user") {
            if e.get("isMeta").truthy() {
                continue;
            }
            let t = trim(&block_text(e.get("message").get("content"))?).to_string();
            if t.is_empty() {
                continue;
            }
            c.boundary();
            let body = if first {
                format!("(지시) {}", clip(&squash(&t), SUB_PROMPT_MAX))
            } else {
                format!("(사용자) {}", clip(&t, SUB_TEXT_MAX))
            };
            blocks.push(mark(&mut w, e, &prefixed(SUB_PREFIX, &body), "user", None));
            first = false;
        } else if is_s(ty, "assistant") {
            for (index, b) in array_or_empty(e.get("message").get("content"))?.iter().enumerate() {
                let bt = p(b, "type")?;
                if is_s(bt, "text") {
                    let t = trim_of(p(b, "text")?)?;
                    if !t.is_empty() {
                        let body = prefixed(SUB_PREFIX, &clip(&t, SUB_TEXT_MAX));
                        let part = format!("text:{index}");
                        let opts = MarkOpts { role: Some("assistant"), part: Some(&part), ..MarkOpts::default() };
                        let (block, key) = mark_keyed(&mut w, e, &body, opts);
                        blocks.push(block);
                        c.text(key, &t);
                        continue;
                    }
                }
                if is_s(bt, "tool_use") {
                    blocks.extend(tool_blocks(&mut w, &results, e, b, SUB_PREFIX, &mut c)?);
                }
            }
        }
    }
    let desc = if description.truthy() { format!(" 「{}」", ts(description)) } else { String::new() };
    let mut out = vec![format!("{SUB_PREFIX}서브에이전트 {who}{desc} 이 한 일:")];
    out.extend(bound_source_blocks(blocks, SUB_MAX, SUB_HEAD, SUB_TAIL));
    if c.is_on() {
        parent.absorb(c.finish());
    }
    Ok(out)
}

/// 첫 줄의 `timestamp ?? ""`. 읽지 못하면 "".
fn first_timestamp(jsonl: &str) -> JsValue {
    let line = jsonl.split('\n').next().unwrap_or("");
    match parse(line) {
        Ok(v) if !v.is_nullish() && !v.get("timestamp").is_nullish() => v.get("timestamp").clone(),
        _ => JsValue::str(""),
    }
}

fn transcript_of(jsonl: &str, source: &str, subagents: &[Subagent], c: &mut Collector) -> R<String> {
    let all: Vec<JsValue> = json_lines(jsonl, |e| e).collect();
    let owned: Vec<&JsValue> = all.iter().filter(|e| !e.get("isSidechain").truthy()).collect();
    let results = tool_results(&owned)?;
    let sid = owned.iter().find(|e| e.get("sessionId").truthy()).map_or(&UNDEF, |e| e.get("sessionId"));
    let namespace = format!("claude:{}", if sid.is_nullish() { String::new() } else { ts(sid) });
    let mut w = SourceWriter::new(&namespace, None);

    let mut tool_ids: KeyMap<()> = KeyMap::new();
    for &e in &owned {
        if is_s(e.get("type"), "assistant") {
            for b in iter_or_empty(e.get("message").get("content"))? {
                if is_s(p(b, "type")?, "tool_use") {
                    tool_ids.set(b.get("id"), ());
                }
            }
        }
    }
    let mut linked: KeyMap<&Subagent> = KeyMap::new();
    let mut timed: Vec<(JsValue, &Subagent)> = Vec::new();
    for s in subagents {
        let tu = p(&s.meta, "toolUseId")?;
        if tu.truthy() && tool_ids.get(tu).is_some() {
            linked.set(tu, s);
        } else {
            timed.push((first_timestamp(&s.jsonl), s));
        }
    }
    stable_sort_by(&mut timed, |a, b| js_lt(&a.0, &b.0) == Some(true));
    let mut timed: std::collections::VecDeque<_> = timed.into();

    let meta = session_meta(&all)?;
    let mut doc = Doc::new(transcript_header(meta.get("title"), source, meta.get("cwd"), meta.get("started")));
    let flush_timed = |doc: &mut Doc,
                       timed: &mut std::collections::VecDeque<(JsValue, &Subagent)>,
                       before: Option<&JsValue>,
                       c: &mut Collector|
     -> R<()> {
        while let Some((at, _)) = timed.front() {
            if before.is_some_and(|b| !js_le(at, b)) {
                break;
            }
            let (_, sub) = timed.pop_front().expect("front");
            doc.section("assistant");
            doc.out.extend(subagent_block(sub, &namespace, c)?);
        }
        Ok(())
    };

    let mut last_model = JsValue::Null;
    for &e in &owned {
        if e.get("timestamp").truthy() {
            flush_timed(&mut doc, &mut timed, Some(e.get("timestamp")), c)?;
        }
        let ty = e.get("type");
        if is_s(ty, "user") {
            if e.get("isMeta").truthy() {
                continue;
            }
            let t = trim(&block_text(e.get("message").get("content"))?).to_string();
            if t.is_empty() {
                continue;
            }
            c.boundary();
            doc.section("user");
            doc.out.push(mark(&mut w, e, &clip(&t, USER_MAX), "user", None));
        } else if is_s(ty, "assistant") {
            let m = e.get("message");
            if m.get("model").truthy() && !strict_eq(m.get("model"), &last_model) {
                last_model = m.get("model").clone();
                c.boundary();
                doc.section("system");
                let original = JsValue::object([("model", m.get("model").clone())]);
                doc.out.push(w.mark(
                    e,
                    &format!("(모델: {})", ts(m.get("model"))),
                    MarkOpts { role: Some("system"), part: Some("model"), original: Some(&original), ..MarkOpts::default() },
                ));
            }
            if e.get("isApiErrorMessage").truthy() {
                c.boundary();
                doc.section("system");
                let status = e.get("apiErrorStatus");
                let body = format!("(API 오류{})", if status.truthy() { format!(" {}", ts(status)) } else { String::new() });
                doc.out.push(mark(&mut w, e, &body, "system", Some("api-error")));
                continue;
            }
            doc.section("assistant");
            for (index, b) in array_or_empty(m.get("content"))?.iter().enumerate() {
                let bt = p(b, "type")?;
                if is_s(bt, "text") {
                    let t = trim_of(p(b, "text")?)?;
                    if !t.is_empty() {
                        let part = format!("text:{index}");
                        let opts = MarkOpts { role: Some("assistant"), part: Some(&part), ..MarkOpts::default() };
                        let (block, key) = mark_keyed(&mut w, e, &t, opts);
                        doc.out.push(block);
                        c.text(key, &t);
                        continue;
                    }
                }
                if is_s(bt, "tool_use") {
                    doc.out.extend(tool_blocks(&mut w, &results, e, b, "", c)?);
                    if let Some(sub) = linked.get(b.get("id")) {
                        doc.out.extend(subagent_block(sub, &namespace, c)?);
                    }
                }
            }
        }
    }
    flush_timed(&mut doc, &mut timed, None, c)?;
    Ok(doc.finish())
}

fn events_of(entries: impl Iterator<Item = JsValue>) -> R<Vec<JsValue>> {
    let mut out = Vec::new();
    let ts_of = |e: &JsValue| {
        let t = e.get("timestamp");
        if t.is_nullish() { JsValue::Null } else { t.clone() }
    };
    for e in entries {
        if e.get("isSidechain").truthy() {
            continue;
        }
        let ty = e.get("type");
        if is_s(ty, "user") {
            if e.get("isMeta").truthy() {
                continue;
            }
            let c = e.get("message").get("content");
            if let Some(list) = c.as_array() {
                for b in list {
                    if is_s(p(b, "type")?, "tool_result") && b.get("is_error").truthy() {
                        let s = error_summary(&block_text(b.get("content"))?, EVENT_HEAD);
                        out.push(JsValue::object([("kind", JsValue::str("error")), ("text", JsValue::str(&s))]));
                    }
                }
            }
            let t = trim(&block_text(c)?).to_string();
            if !t.is_empty() {
                out.push(JsValue::object([("kind", JsValue::str("user")), ("text", JsValue::str(&prefix16(&t, EVENT_HEAD)))]));
            }
        } else if is_s(ty, "assistant") {
            let tsv = ts_of(&e);
            for b in iter_or_empty(e.get("message").get("content"))? {
                let bt = p(b, "type")?;
                if is_s(bt, "text") {
                    let t = trim_js(p(b, "text")?)?;
                    if !t.is_empty() {
                        out.push(JsValue::object([
                            ("kind", JsValue::str("assistant")),
                            ("text", JsValue::String(t)),
                            ("ts", tsv.clone()),
                        ]));
                        continue;
                    }
                }
                if is_s(bt, "tool_use") && is_question("claude", b.get("name")) {
                    for q in read_questions("claude", b.get("name"), b.get("input")) {
                        out.push(question_event(&q, &tsv));
                    }
                }
            }
        }
    }
    Ok(out)
}

pub fn transcript(text: &str, path: &str) -> R<String> {
    let subs = if path.is_empty() { vec![] } else { read_subagents(path)? };
    transcript_of(text, path, &subs, &mut Collector::off())
}

/// 전사와 어댑터 층 사실. 서브에이전트 사실은 `agent` 이름을 붙여 합친다.
pub fn transcript_and_facts(text: &str, path: &str) -> R<(String, WorkFacts)> {
    let subs = if path.is_empty() { vec![] } else { read_subagents(path)? };
    let cwd = json_lines(text, |e| e).find_map(|e| as_string(e.get("cwd")));
    let mut c = Collector::new(cwd, None);
    let md = transcript_of(text, path, &subs, &mut c)?;
    Ok((md, c.finish()))
}

pub fn meta(head: &str) -> R<JsValue> {
    let entries: Vec<JsValue> = json_lines(head, |e| e).collect();
    if first_user_text(&entries)?.is_some() { session_meta(&entries) } else { Ok(JsValue::Null) }
}

pub fn events(chunk: &str) -> R<Vec<JsValue>> {
    events_of(json_lines(chunk, |e| e))
}

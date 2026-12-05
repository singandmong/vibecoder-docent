//! `scripts/transcript-omp.mjs` + `transcript-pi.mjs`: omp 모양 엔트리(omp, pi) → 전사, 목록 메타, 사건.
use docent_core::evidence::{MarkOpts, SourceWriter};
use docent_core::work_map::WorkFacts;
use docent_core::js::{JsStr, JsValue, collapse_whitespace, prefix16, trim};

use docent_core::event_text::{error_summary, question_event};

use crate::event_text::{ask_lines, is_question, read_questions};
use crate::jsonl::{json_lines, title_of, transcript_header};
use crate::source::{mark, mark_keyed};
use crate::val::{
    Doc, KeyMap, R, UNDEF, array_or_empty, as_string, clip, elem_str, ellipsize, find_string_value, is_s,
    iter_or_empty, p, squash, trim_js, trim_of, ts,
};
use crate::work_facts::{Call, Collector};

const ERROR_LINES: usize = 8;
const USER_MAX: usize = 4000;
const SYSTEM_MAX: usize = 1500;
const FIRST_MAX: usize = 140;
const EVENT_HEAD: usize = 600;

/// 호스트마다 다른 점: 줄 하나를 omp 엔트리 모양으로 바꾸는 함수와 사용자 발화 필수 여부.
#[derive(Clone, Copy)]
pub struct Shape {
    pub id: &'static str,
    pub adapt: fn(JsValue) -> JsValue,
    pub require_user: bool,
}

pub const OMP: Shape = Shape { id: "omp", adapt: |e| e, require_user: false };
pub const PI: Shape = Shape { id: "pi", adapt: adapt_pi, require_user: true };

/// pi 엔트리를 omp 엔트리 모양으로.
fn adapt_pi(mut e: JsValue) -> JsValue {
    let (is_info, is_model) = (is_s(e.get("type"), "session_info"), is_s(e.get("type"), "model_change"));
    if is_info {
        let name = e.get("name").clone();
        if let JsValue::Object(o) = &mut e {
            o.set("type", JsValue::str("title"));
            o.set("title", name);
        }
    } else if is_model && matches!(e.get("model"), JsValue::Undefined) {
        let model = [e.get("provider"), e.get("modelId")]
            .into_iter()
            .filter(|v| v.truthy())
            .map(elem_str)
            .collect::<Vec<_>>()
            .join("/");
        let model = if model.is_empty() { "?".to_string() } else { model };
        if let JsValue::Object(o) = &mut e {
            o.set("model", JsValue::str(&model));
        }
    }
    e
}

/// 메시지 content(문자열이거나 블록 배열)에서 text 블록만 줄바꿈으로 잇는다.
pub fn text(content: &JsValue) -> R<String> {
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

fn summarize_args(args: &JsValue) -> String {
    if !args.truthy() {
        return String::new();
    }
    let i = args.get("i");
    if i.truthy() {
        return ts(i);
    }
    match find_string_value(args, Some("i"), |_| true) {
        Some(first) if !first.is_empty() => clip(&squash(&first.to_utf8_lossy()), 100),
        _ => String::new(),
    }
}

fn first_user(entries: &[JsValue]) -> R<Option<&JsValue>> {
    for e in entries {
        if is_s(e.get("type"), "message") {
            let m = e.get("message");
            if is_s(m.get("role"), "user") && !trim(&text(m.get("content"))?).is_empty() {
                return Ok(Some(e));
            }
        }
    }
    Ok(None)
}

/// 호출 틀과 결과 틀을 쓰고 (블록들, 호출 key, 결과 key).
type Marked = (Vec<String>, Option<String>, Option<String>);

fn tool_lines(
    w: &mut SourceWriter,
    results: &KeyMap<&JsValue>,
    host: &str,
    entry: &JsValue,
    call: &JsValue,
    part: &str,
) -> R<Marked> {
    let name = call.get("name");
    let mut head = vec![format!("→ {}({})", ts(name), summarize_args(call.get("arguments")))];
    head.extend(ask_lines(host, name, call.get("arguments")));
    let opts = MarkOpts { role: Some("assistant"), part: Some(part), ..MarkOpts::default() };
    let (block, call_key) = mark_keyed(w, entry, &head.join("\n"), opts);
    let mut out = vec![block];
    let Some(result) = results.get(call.get("id")) else {
        out.push("  (결과 없음)".into());
        return Ok((out, call_key, None));
    };
    let r = result.get("message");
    let body = text(r.get("content"))?;
    let n = if body.is_empty() { 0 } else { body.split('\n').count() };
    let summary = if r.get("isError").truthy() {
        format!("⇒ {} 에러\n  {}", ts(name), body.split('\n').take(ERROR_LINES).collect::<Vec<_>>().join("\n  "))
    } else if is_question(host, name) {
        format!("⇒ {} 사용자 답:\n  {}", ts(name), clip(&body, USER_MAX).split('\n').collect::<Vec<_>>().join("\n  "))
    } else {
        format!("⇒ {} ok, {n}줄", ts(name))
    };
    let id = call.get("id");
    let part = if id.is_nullish() { "result".to_string() } else { ts(id) };
    let (block, result_key) =
        mark_keyed(w, result, &summary, MarkOpts { role: Some("tool"), part: Some(&part), ..MarkOpts::default() });
    out.push(block);
    Ok((out, call_key, result_key))
}

fn after_user_marker(body: &str) -> &str {
    body.find("\nUser: ").map_or(body, |i| &body[i + 7..])
}

fn transcript_of(entries: &[JsValue], source: &str, host: &str, c: &mut Collector) -> R<String> {
    let header = entries.iter().find(|e| is_s(e.get("type"), "session"));
    let h = |k: &str| header.map_or(&UNDEF, |h| h.get(k));
    let id = h("id").or(h("sessionId"));
    let agent = h("agentId");
    let mut w = SourceWriter::new(
        &format!("omp:{}", if id.is_nullish() { String::new() } else { ts(id) }),
        (!agent.is_nullish()).then(|| ts(agent)).as_deref(),
    );
    let mut results: KeyMap<&JsValue> = KeyMap::new();
    for e in entries {
        if is_s(e.get("type"), "message") && is_s(e.get("message").get("role"), "toolResult") {
            results.set(e.get("message").get("toolCallId"), e);
        }
    }

    let first = first_user(entries)?;
    let mut title = entries
        .iter()
        .find(|e| is_s(e.get("type"), "title"))
        .map_or(JsValue::Undefined, |e| e.get("title").clone());
    if !title.truthy() {
        title = h("title").clone();
    }
    if !title.truthy() {
        let t = match first {
            Some(f) => Some(text(f.get("message").get("content"))?),
            None => None,
        };
        title = title_of(t.as_deref(), 60).map_or(JsValue::Null, |t| JsValue::str(&t));
    }
    if !title.truthy() {
        title = JsValue::str("(제목 없음)");
    }
    let mut doc = Doc::new(transcript_header(&title, source, h("cwd"), h("timestamp")));

    for e in entries {
        let ty = e.get("type");
        let is_assistant = is_s(ty, "message") && is_s(e.get("message").get("role"), "assistant");
        let is_result = is_s(ty, "message") && is_s(e.get("message").get("role"), "toolResult");
        if !is_assistant && !is_result {
            c.boundary();
        }
        if is_s(ty, "message") {
            let m = p(e, "message")?;
            let role = p(m, "role")?;
            if is_s(role, "user") {
                doc.section("user");
                let body = clip(&text(m.get("content"))?, USER_MAX);
                doc.out.push(mark(&mut w, e, &body, "user", None));
            } else if is_s(role, "assistant") {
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
                    if is_s(bt, "toolCall") {
                        let bid = b.get("id");
                        let part = format!("tool:{}", if bid.is_nullish() { index.to_string() } else { ts(bid) });
                        let (out, key, result_key) = tool_lines(&mut w, &results, host, e, b, &part)?;
                        doc.out.extend(out);
                        if c.is_on() {
                            let name = elem_str(b.get("name"));
                            c.omp(&Call {
                                key,
                                result_key,
                                ts: as_string(e.get("timestamp")),
                                name: &name,
                                args: b.get("arguments"),
                                result: results.get(bid).map(|r| r.get("message")),
                            });
                        }
                    }
                }
            }
        } else if is_s(ty, "custom_message") && !matches!(e.get("display"), JsValue::Bool(false)) {
            let content = e.get("content");
            let body = if content.is_nullish() { String::new() } else { ts(content) };
            if is_s(e.get("customType"), "skill-prompt") {
                doc.section("user");
                let b = clip(after_user_marker(&body), USER_MAX);
                doc.out.push(mark(&mut w, e, &b, "user", None));
            } else {
                doc.section(&format!("system ({})", ts(e.get("customType"))));
                doc.out.push(mark(&mut w, e, &clip(&body, SYSTEM_MAX), "system", None));
            }
        } else if is_s(ty, "compaction") {
            doc.section("system");
            doc.out.push(mark(&mut w, e, "(여기서 이전 대화가 요약되고 압축됨)", "system", None));
        } else if is_s(ty, "model_change") {
            doc.section("system");
            doc.out.push(mark(&mut w, e, &format!("(모델: {})", ts(e.get("model"))), "system", None));
        }
    }
    Ok(doc.finish())
}

/// 세션 파일 머리에서 목록 메타. 두 번째는 대화 엔트리가 하나라도 있었는지.
fn session_meta(entries: impl Iterator<Item = JsValue>) -> R<(JsValue, bool)> {
    let (mut title, mut header, mut raw, mut first, mut conversation) =
        (JsValue::Undefined, None::<JsValue>, None::<String>, None::<String>, false);
    for e in entries {
        let ty = e.get("type");
        if is_s(ty, "title") {
            title = e.get("title").clone();
        } else if is_s(ty, "session") {
            header = Some(e.clone());
        } else if is_s(ty, "custom_message") {
            conversation = true;
        } else if is_s(ty, "message") {
            conversation = true;
            let m = e.get("message");
            if is_s(m.get("role"), "user") && first.is_none() {
                let r = text(m.get("content"))?;
                let t = collapse_whitespace(&r);
                if !t.is_empty() {
                    first = Some(ellipsize(&t, FIRST_MAX));
                    raw = Some(r);
                }
            }
        }
        if title.truthy() && header.is_some() && first.is_some() {
            break;
        }
    }
    let h = |k: &str| header.as_ref().map_or(&UNDEF, |h| h.get(k)).clone();
    let mut t = title;
    if !t.truthy() {
        t = h("title");
    }
    if !t.truthy() {
        t = title_of(raw.as_deref(), 60).map_or(JsValue::Null, |t| JsValue::str(&t));
    }
    if !t.truthy() {
        t = JsValue::str("(제목 없음)");
    }
    let nul = |v: JsValue| if v.is_nullish() { JsValue::Null } else { v };
    let meta = JsValue::object([
        ("title", t),
        ("cwd", nul(h("cwd"))),
        ("started", nul(h("timestamp"))),
        ("first", first.map_or(JsValue::Null, |f| JsValue::str(&f))),
    ]);
    Ok((meta, conversation))
}

fn ev(kind: &str, text: &str) -> JsValue {
    JsValue::object([("kind", JsValue::str(kind)), ("text", JsValue::str(text))])
}

fn ev_ts(kind: &str, text: JsStr, ts: &JsValue) -> JsValue {
    JsValue::object([("kind", JsValue::str(kind)), ("text", JsValue::String(text)), ("ts", ts.clone())])
}

fn events_of(entries: impl Iterator<Item = JsValue>, host: &str) -> R<Vec<JsValue>> {
    let mut out = Vec::new();
    for e in entries {
        let ts_val = e.get("timestamp").or(e.get("ts")).clone();
        let ts_val = if ts_val.is_nullish() { JsValue::Null } else { ts_val };
        let ty = e.get("type");
        if is_s(ty, "message") {
            let m = p(&e, "message")?;
            let role = p(m, "role")?;
            if is_s(role, "user") {
                let t = trim(&text(m.get("content"))?).to_string();
                if !t.is_empty() {
                    out.push(ev("user", &prefix16(&t, EVENT_HEAD)));
                }
            } else if is_s(role, "assistant") {
                for b in iter_or_empty(m.get("content"))? {
                    let bt = p(b, "type")?;
                    if is_s(bt, "text") {
                        let t = trim_js(p(b, "text")?)?;
                        if !t.is_empty() {
                            out.push(ev_ts("assistant", t, &ts_val));
                            continue;
                        }
                    }
                    if is_s(bt, "toolCall") && is_question(host, b.get("name")) {
                        for q in read_questions(host, b.get("name"), b.get("arguments")) {
                            out.push(question_event(&q, &ts_val));
                        }
                    }
                }
            } else if is_s(role, "toolResult") && m.get("isError").truthy() {
                let summary = error_summary(&text(m.get("content"))?, EVENT_HEAD);
                out.push(JsValue::object([
                    ("kind", JsValue::str("error")),
                    ("tool", m.get("toolName").clone()),
                    ("text", JsValue::str(&summary)),
                ]));
            }
        } else if is_s(ty, "custom_message")
            && is_s(e.get("customType"), "skill-prompt")
            && !matches!(e.get("display"), JsValue::Bool(false))
        {
            let content = e.get("content");
            let body = if content.is_nullish() { String::new() } else { ts(content) };
            out.push(ev("user", &prefix16(trim(after_user_marker(&body)), EVENT_HEAD)));
        } else if is_s(ty, "custom") && is_s(e.get("customType"), "session_exit") {
            out.push(ev("done", "세션이 끝났어요"));
        }
    }
    Ok(out)
}

pub fn transcript(shape: Shape, text: &str, path: &str) -> R<String> {
    let entries: Vec<JsValue> = json_lines(text, shape.adapt).collect();
    transcript_of(&entries, path, shape.id, &mut Collector::off())
}

/// 전사와 어댑터 층 사실. 상대 경로는 세션 머리의 `cwd` 로 푼다.
pub fn transcript_and_facts(shape: Shape, text: &str, path: &str) -> R<(String, WorkFacts)> {
    let entries: Vec<JsValue> = json_lines(text, shape.adapt).collect();
    let header = entries.iter().find(|e| is_s(e.get("type"), "session"));
    let field = |k: &str| header.and_then(|h| as_string(h.get(k)));
    let mut c = Collector::new(field("cwd"), field("agentId"));
    let md = transcript_of(&entries, path, shape.id, &mut c)?;
    Ok((md, c.finish()))
}

/// 목록 메타 {title, cwd, started, first}. 숨길 세션이면 Null.
pub fn meta(shape: Shape, head: &str, head_full: bool) -> R<JsValue> {
    let (meta, conversation) = session_meta(json_lines(head, shape.adapt))?;
    let hidden = (!head_full && !conversation) || (shape.require_user && !meta.get("first").truthy());
    Ok(if hidden { JsValue::Null } else { meta })
}

pub fn events(shape: Shape, chunk: &str) -> R<Vec<JsValue>> {
    events_of(json_lines(chunk, shape.adapt), shape.id)
}

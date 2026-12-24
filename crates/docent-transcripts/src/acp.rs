//! ACP 에이전트(ADR 0155)가 `session/load` 로 다시 보내 준 `session/update` 들 → 전사 markdown, 사건 카드 후보.
//! 도구 이름을 모르는 채로 읽는다. 규격에 있는 필드만 쓰고, 없으면 비운다.
use std::collections::HashMap;

use docent_core::event_text::question_event;
use docent_core::evidence::{MarkOpts, SourceWriter};
use docent_core::js::{JsObject, JsValue, trim};
use docent_core::questions::{Question, ask_question_lines, questions_of};

use crate::jsonl::{title_of, transcript_header};
use crate::val::{Doc, as_string, clip, ellipsize, find_string_value, flat, is_s};

const USER_MAX: usize = 4000;
const TOOL_ARG_MAX: usize = 160;
const ERROR_LINES: usize = 8;
const TITLE_MAX: usize = 80;
/// 질문 도구 읽기에 쓰는 이름. ACP 는 도구 이름을 정해 주지 않아 모양(`questions` 배열)으로 알아본다.
const QUESTION_HOST: &str = "acp";

enum Item {
    Text { user: bool, id: Option<String>, text: String },
    Tool(JsObject),
}

fn text_field(v: &JsValue, key: &str) -> String {
    as_string(v.get(key)).unwrap_or_default()
}

/// ContentBlock 하나의 글.
fn block_text(block: &JsValue) -> String {
    let named = |kind: &str| format!("[{kind}: {}]", text_field(if block.get("resource").is_nullish() { block } else { block.get("resource") }, "uri"));
    match text_field(block, "type").as_str() {
        "text" => text_field(block, "text"),
        "resource_link" | "resource" => named("첨부"),
        "image" => "[이미지]".into(),
        "audio" => "[소리]".into(),
        _ => String::new(),
    }
}

/// 전사에 쓰는 갱신인가.
pub fn reads(update: &JsValue) -> bool {
    ["user_message_chunk", "agent_message_chunk", "tool_call", "tool_call_update"].iter().any(|k| is_s(update.get("sessionUpdate"), k))
}

/// 조각을 이어 메시지로, 도구 갱신을 호출 하나로 접는다. 메시지 사이에 도구가 끼면 같은 messageId 라도 새 메시지다(순서를 지킨다).
fn fold(updates: &[JsValue]) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    let mut tools: HashMap<String, usize> = HashMap::new();
    for u in updates {
        let kind = text_field(u, "sessionUpdate");
        match kind.as_str() {
            "user_message_chunk" | "agent_message_chunk" => {
                let user = kind == "user_message_chunk";
                let piece = block_text(u.get("content"));
                let id = as_string(u.get("messageId"));
                match items.last_mut() {
                    Some(Item::Text { user: same, id: last, text }) if *same == user && (*last == id || last.is_none() || id.is_none()) => text.push_str(&piece),
                    _ => items.push(Item::Text { user, id, text: piece }),
                }
            }
            "tool_call" | "tool_call_update" => {
                let Some(fields) = u.as_object() else { continue };
                let id = text_field(u, "toolCallId");
                let at = *tools.entry(id).or_insert_with(|| {
                    items.push(Item::Tool(JsObject::new()));
                    items.len() - 1
                });
                if let Item::Tool(call) = &mut items[at] {
                    for (k, v) in fields.iter().filter(|(_, v)| !v.is_nullish()) {
                        call.insert(k.clone(), v.clone());
                    }
                }
            }
            _ => {}
        }
    }
    items.retain(|item| !matches!(item, Item::Text { text, .. } if trim(text).is_empty()));
    items
}

fn questions(call: &JsValue) -> Vec<Question> {
    let input = call.get("rawInput");
    if input.get("questions").as_array().is_none() { vec![] } else { questions_of(QUESTION_HOST, "ask", input).questions }
}

fn tool_name(call: &JsValue) -> String {
    ["name", "kind"].iter().map(|k| flat(&text_field(call, k))).find(|n| !n.is_empty() && n != "other").unwrap_or_else(|| "tool".into())
}

/// 호출 줄의 괄호 안: 제목, 그리고 제목에 없는 첫 인자.
fn tool_args(call: &JsValue) -> String {
    let title = flat(&text_field(call, "title"));
    let first = find_string_value(call.get("rawInput"), None, |_| true).map(|v| flat(&v.to_utf8_lossy())).unwrap_or_default();
    let text = match (title.is_empty() || title == tool_name(call), first.is_empty() || title.contains(&first)) {
        (false, true) => title,
        (false, false) => format!("{title}: {first}"),
        (true, _) => first,
    };
    ellipsize(&text, TOOL_ARG_MAX)
}

/// 도구가 낸 글과 바꾼 파일들.
fn tool_output(call: &JsValue) -> (String, Vec<String>) {
    let (mut texts, mut files) = (Vec::new(), Vec::new());
    for c in call.get("content").as_array().into_iter().flatten() {
        match text_field(c, "type").as_str() {
            "content" => texts.push(block_text(c.get("content"))),
            "diff" => files.push(text_field(c, "path")),
            _ => {}
        }
    }
    if texts.iter().all(|t| t.is_empty()) {
        let raw = call.get("rawOutput");
        texts = vec![as_string(raw).or_else(|| find_string_value(raw, None, |_| true).map(|v| v.to_utf8_lossy())).unwrap_or_default()];
    }
    files.dedup();
    (texts.join("\n"), files)
}

fn result_text(call: &JsValue, asked: bool) -> Option<String> {
    let name = tool_name(call);
    let (body, files) = tool_output(call);
    let status = call.get("status");
    if is_s(status, "failed") {
        return Some(format!("⇒ {name} 에러\n  {}", clip(&body, USER_MAX).split('\n').take(ERROR_LINES).collect::<Vec<_>>().join("\n  ")));
    }
    if !is_s(status, "completed") {
        return None;
    }
    if asked {
        return Some(format!("⇒ {name} 사용자 답:\n  {}", clip(&body, USER_MAX).split('\n').collect::<Vec<_>>().join("\n  ")));
    }
    let changed = if files.is_empty() { String::new() } else { format!(", 바꾼 파일: {}", files.join(", ")) };
    Some(format!("⇒ {name} ok, {}줄{changed}", if body.is_empty() { 0 } else { body.split('\n').count() }))
}

/// 전사 markdown. `sid` 는 도슨트 세션 id, `agent` 는 등록한 이름.
pub fn transcript(sid: &str, agent: &str, title: &str, cwd: &str, updates: &[JsValue]) -> String {
    let items = fold(updates);
    let first = items.iter().find_map(|item| match item {
        Item::Text { user: true, text, .. } => title_of(Some(text), TITLE_MAX),
        _ => None,
    });
    let title = if title.is_empty() { first.unwrap_or_else(|| "(제목 없음)".into()) } else { title.to_string() };
    let cwd = if cwd.is_empty() { JsValue::Null } else { JsValue::str(cwd) };
    let mut w = SourceWriter::new(sid, None);
    let mut doc = Doc::new(transcript_header(&JsValue::str(&title), agent, &cwd, &JsValue::Null));
    for (n, item) in items.iter().enumerate() {
        // 근거 표식은 에이전트의 id 가 아니라 자리에 묶는다. 다시 받을 때마다 id 를 새로 짓는 에이전트가 있을 수 있다.
        let entry = JsValue::object([("id", JsValue::str(&format!("item-{n}")))]);
        let mut mark = |body: &str, role: &str, part: &str, original: &JsValue| {
            w.mark(&entry, body, MarkOpts { role: Some(role), part: Some(part), original: Some(original), timestamp: None })
        };
        match item {
            Item::Text { user, text, .. } => {
                let role = if *user { "user" } else { "assistant" };
                doc.section(role);
                let body = if *user { clip(trim(text), USER_MAX) } else { trim(text).to_string() };
                let original = JsValue::object([("text", JsValue::str(text))]);
                doc.out.push(mark(&body, role, "text", &original));
            }
            Item::Tool(call) => {
                let call = JsValue::Object(call.clone());
                let asked = questions(&call);
                doc.section("assistant");
                let mut head = vec![format!("→ {}({})", tool_name(&call), tool_args(&call))];
                head.extend(ask_question_lines(&asked));
                let head = head.join("\n");
                doc.out.push(mark(&head, "assistant", "call", &JsValue::object([("text", JsValue::str(&head))])));
                match result_text(&call, !asked.is_empty()) {
                    Some(result) => doc.out.push(mark(&result, "tool", "result", &JsValue::object([("text", JsValue::str(&result))]))),
                    None => doc.out.push("  (결과 없음)".into()),
                }
            }
        }
    }
    doc.finish()
}

/// 사건 카드 후보. 다른 어댑터의 `events` 와 같은 모양이고 시각은 없다(ACP 가 주지 않는다).
pub fn events(updates: &[JsValue]) -> Vec<JsValue> {
    let mut out = Vec::new();
    for item in fold(updates) {
        match item {
            Item::Text { user, text, .. } => out.push(JsValue::object([("kind", JsValue::str(if user { "user" } else { "assistant" })), ("text", JsValue::str(trim(&text)))])),
            Item::Tool(call) => out.extend(questions(&JsValue::Object(call)).iter().map(|q| question_event(q, &JsValue::Undefined))),
        }
    }
    out
}

/// `docent agent test` 가 보여 줄 개수: 내 말, AI 답, 도구 사용.
pub fn counts(updates: &[JsValue]) -> [usize; 3] {
    let mut out = [0; 3];
    for item in fold(updates) {
        out[match item {
            Item::Text { user: true, .. } => 0,
            Item::Text { .. } => 1,
            Item::Tool(_) => 2,
        }] += 1;
    }
    out
}

/// 목록에 보일 제목. 줄바꿈과 하네스 머리말을 걷는다. 쓸 글이 없으면 빈 글.
pub fn list_title(raw: &str) -> String {
    title_of(Some(raw), TITLE_MAX).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use docent_core::js::parse;

    fn updates(lines: &[&str]) -> Vec<JsValue> {
        lines.iter().map(|l| parse(l).unwrap()).collect()
    }

    fn sample() -> Vec<JsValue> {
        updates(&[
            r#"{"sessionUpdate":"available_commands_update","availableCommands":[]}"#,
            r#"{"sessionUpdate":"user_message_chunk","messageId":"u1","content":{"type":"text","text":"로그인 "}}"#,
            r#"{"sessionUpdate":"user_message_chunk","messageId":"u1","content":{"type":"text","text":"고쳐줘"}}"#,
            r#"{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"비밀 생각"}}"#,
            r#"{"sessionUpdate":"agent_message_chunk","messageId":"a1","content":{"type":"text","text":"먼저 볼게요."}}"#,
            r#"{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Edit login","kind":"edit","status":"pending","rawInput":{"path":"src/login.rs"}}"#,
            r#"{"sessionUpdate":"tool_call_update","toolCallId":"t1","title":null,"status":"completed","content":[{"type":"diff","path":"src/login.rs","oldText":"a","newText":"b"}]}"#,
            r#"{"sessionUpdate":"agent_message_chunk","messageId":"a1","content":{"type":"text","text":"고쳤어요."}}"#,
            r#"{"sessionUpdate":"tool_call","toolCallId":"t2","title":"test","status":"failed","content":[{"type":"content","content":{"type":"text","text":"1 failed"}}]}"#,
            r#"{"sessionUpdate":"tool_call","toolCallId":"t3","title":"question","status":"completed","rawInput":{"questions":[{"question":"배포할까요?","options":[{"label":"네"},{"label":"아니요"}]}]},"rawOutput":{"output":"네"}}"#,
        ])
    }

    #[test]
    fn chunks_tools_and_questions_read_like_other_hosts() {
        let md = transcript("foo:s1", "foo", "", "/work/demo", &sample());
        for line in ["# 로그인 고쳐줘", "- 원본: foo", "- 작업 폴더: /work/demo", "## user", "먼저 볼게요.", "→ edit(Edit login: src/login.rs)", "⇒ edit ok, 0줄, 바꾼 파일: src/login.rs", "고쳤어요.", "→ tool(test)", "⇒ tool 에러\n  1 failed", "배포할까요?", "사용자 답:\n  네"] {
            assert!(md.contains(line), "{line}\n---\n{md}");
        }
        assert!(!md.contains("비밀 생각") && !md.contains("먼저 볼게요.고쳤어요."), "{md}");
        assert_eq!(counts(&sample()), [1, 2, 3]);
        let kinds: Vec<String> = events(&sample()).iter().map(|e| text_field(e, "kind")).collect();
        assert_eq!(kinds, ["user", "assistant", "assistant", "question"]);
    }

    #[test]
    fn marks_stay_the_same_when_the_session_grows() {
        let mut all = sample();
        let before = transcript("foo:s1", "foo", "t", "", &all);
        all.extend(updates(&[r#"{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"다음"}}"#]));
        let after = transcript("foo:s1", "foo", "t", "", &all);
        assert!(after.starts_with(before.trim_end_matches('\n')), "이어 붙은 기록만 새로 나온다");
    }

    #[test]
    fn odd_updates_are_skipped() {
        let odd = updates(&[r#"{}"#, r#"[]"#, r#"{"sessionUpdate":"user_message_chunk"}"#, r#"{"sessionUpdate":"tool_call"}"#, r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"image","data":"x"}}"#]);
        let md = transcript("foo:s1", "foo", "t", "", &odd);
        assert!(md.contains("→ tool()") && md.contains("[이미지]") && md.contains("- 작업 폴더: ?"), "{md}");
    }
}

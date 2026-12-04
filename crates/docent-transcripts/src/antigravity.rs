//! `app/antigravity.mjs`: Antigravity(IDE, CLI) 대화 DB → 전사 markdown, 사건 카드 후보, 목록 항목의 순수한 부분.
//! 요약은 `conversation_summaries.db`, 본문은 `conversations/<uuid>.db` 의 `steps` 표(`step_payload` 는 protobuf).
//! 목록의 `auto`(session-place 규칙), `herdr`, `describe` 의 `recent`(firstSentence)·`repo`·`head` 는 S4/P2 몫이라 여기엔 없다.
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use docent_core::errors::HttpError;
use docent_core::evidence::{MarkOpts, SourceWriter};
use docent_core::event_text::question_event;
use docent_core::js::{
    JsValue, iso_or_epoch, number_to_string, parse, prefix16, to_iso_string, trim, utf16_len,
};
use docent_core::questions::{Question, ask_question_lines};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OpenFlags};

use crate::event_text::read_questions;
use crate::jsonl::transcript_header;
use crate::val::{Doc, clip, find_string_value, flat};

/// `(출처, home 아래 폴더)`. 순서는 `Object.keys(SOURCES)`.
pub const SOURCES: [(&str, &str); 2] = [("ide", ".gemini/antigravity"), ("cli", ".gemini/antigravity-cli")];

const TITLE_MAX: usize = 80;
const FIRST_MAX: usize = 140;
const USER_MAX: usize = 4000;
const TOOL_ARG_MAX: usize = 100;
const TOOL_RESULT_MAX: usize = 300;
const MAX_SESSION_BYTES: u64 = 80 * 1024 * 1024;
const NO_BODY: &str = "이 Antigravity 대화는 본문 파일이 없어 읽을 수 없어요.";
const STEP_COLUMNS: &str = "SELECT idx, step_type, step_payload FROM steps";

// ───────── protobuf (스키마 없는 wire 형식) ─────────

/// 틀린 바이트(0.x 에서 던지던 것).
#[derive(Debug)]
struct Bad;

#[derive(Clone, Copy)]
enum Val<'a> {
    Num(f64),
    Bytes(&'a [u8]),
}

type Fields<'a> = Vec<(f64, Val<'a>)>;

/// 0.x 와 같이 f64 로 쌓는다(2^53 넘는 값은 같은 방식으로 어긋난다).
fn varint(buf: &[u8], pos: &mut usize) -> Result<f64, Bad> {
    let (mut value, mut scale) = (0f64, 1f64);
    for _ in 0..10 {
        let byte = *buf.get(*pos).ok_or(Bad)?;
        *pos += 1;
        value += f64::from(byte & 0x7f) * scale;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        scale *= 128.0;
    }
    Err(Bad)
}

fn take<'a>(buf: &'a [u8], pos: &mut usize, size: f64) -> Result<&'a [u8], Bad> {
    if *pos as f64 + size > buf.len() as f64 {
        return Err(Bad);
    }
    let size = size as usize;
    let out = &buf[*pos..*pos + size];
    *pos += size;
    Ok(out)
}

fn fields_of(buf: &[u8]) -> Result<Fields<'_>, Bad> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < buf.len() {
        let tag = varint(buf, &mut pos)?;
        let (field, wire) = ((tag / 8.0).floor(), tag % 8.0);
        let value = match wire as u8 {
            0 => Val::Num(varint(buf, &mut pos)?),
            1 => Val::Bytes(take(buf, &mut pos, 8.0)?),
            5 => Val::Bytes(take(buf, &mut pos, 4.0)?),
            2 => {
                let size = varint(buf, &mut pos)?;
                Val::Bytes(take(buf, &mut pos, size)?)
            }
            _ => return Err(Bad),
        };
        if field == 0.0 {
            return Err(Bad);
        }
        out.push((field, value));
    }
    Ok(out)
}

/// 경로(필드 번호들)의 마지막 값들. 중간은 길이 필드를 메시지로 읽는다.
fn walk<'a>(fields: &Fields<'a>, path: &[u32], out: &mut Vec<Val<'a>>) -> Result<(), Bad> {
    for (field, v) in fields {
        if *field != f64::from(path[0]) {
            continue;
        }
        if path.len() == 1 {
            out.push(*v);
        } else if let Val::Bytes(b) = v {
            walk(&fields_of(b)?, &path[1..], out)?;
        }
    }
    Ok(())
}

fn first<'a>(fields: &Fields<'a>, path: &[u32]) -> Result<Option<Val<'a>>, Bad> {
    let mut out = Vec::new();
    walk(fields, path, &mut out)?;
    Ok(out.first().copied())
}

fn text(fields: &Fields<'_>, path: &[u32]) -> Result<String, Bad> {
    Ok(match first(fields, path)? {
        Some(Val::Bytes(b)) => String::from_utf8_lossy(b).into_owned(),
        _ => String::new(),
    })
}

fn number(fields: &Fields<'_>, path: &[u32]) -> Result<Option<f64>, Bad> {
    Ok(match first(fields, path)? {
        Some(Val::Num(n)) => Some(n),
        _ => None,
    })
}

// ───────── 단계 ─────────

pub enum Item {
    User(String),
    Assistant(String),
    Call { id: String, name: String, args: String, questions: Vec<Question> },
    Result(String),
}

pub struct Step {
    pub idx: f64,
    pub ts: Option<String>,
    pub items: Vec<Item>,
}

/// 단계 하나. 해석하지 못하는 단계는 None(그 단계만 건너뛴다).
fn decode_step(idx: f64, ty: f64, payload: &[u8]) -> Option<Step> {
    decode(idx, ty, payload).ok().flatten()
}

fn decode(idx: f64, ty: f64, payload: &[u8]) -> Result<Option<Step>, Bad> {
    if ty != 14.0 && ty != 15.0 && ty != 132.0 {
        return Ok(None);
    }
    let top = fields_of(payload)?;
    let secs = number(&top, &[5, 1, 1])?.filter(|s| *s != 0.0);
    let nanos = number(&top, &[5, 1, 2])?.unwrap_or(0.0);
    let ts = match secs {
        Some(s) => Some(to_iso_string(s * 1000.0 + (nanos / 1e6).floor()).ok_or(Bad)?),
        None => None,
    };
    let mut items = Vec::new();
    if ty == 14.0 {
        let t = text(&top, &[19, 2])?;
        if !trim(&t).is_empty() {
            items.push(Item::User(t));
        }
    } else if ty == 15.0 {
        let mut t = text(&top, &[20, 8])?;
        if t.is_empty() {
            t = text(&top, &[20, 1])?;
        }
        if !trim(&t).is_empty() {
            items.push(Item::Assistant(t));
        }
        let mut calls = Vec::new();
        walk(&top, &[20, 7], &mut calls)?;
        for call in calls {
            let Val::Bytes(call) = call else { continue };
            let f = fields_of(call)?;
            let (name, args) = (text(&f, &[2])?, text(&f, &[3])?);
            let mut id = text(&f, &[1])?;
            if id.is_empty() {
                id = items.len().to_string();
            }
            let questions = read_questions("antigravity", &JsValue::str(&name), &JsValue::str(&args));
            items.push(Item::Call { id, name, args, questions });
        }
    } else {
        let mut args = Vec::new();
        walk(&top, &[140, 1], &mut args)?;
        for a in args {
            if let Val::Bytes(b) = a {
                fields_of(b)?; // 틀린 인자 바이트면 단계째 건너뛴다
            }
        }
        items.push(Item::Result(text(&top, &[140, 2, 1])?));
    }
    Ok(Some(Step { idx, ts, items }))
}

/// 단계들 → 사건 카드 후보(다른 adapter 의 events 와 같은 모양).
pub fn events_of(steps: &[Option<Step>]) -> Vec<JsValue> {
    let mut out = Vec::new();
    for step in steps.iter().flatten() {
        let ts = step.ts.as_deref().map_or(JsValue::Undefined, JsValue::str);
        let card = |kind: &str, text: &str| {
            let mut pairs = vec![("kind", JsValue::str(kind)), ("text", JsValue::str(text))];
            if step.ts.is_some() {
                pairs.push(("ts", ts.clone()));
            }
            JsValue::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
        };
        for item in &step.items {
            match item {
                Item::User(t) => out.push(card("user", t)),
                Item::Assistant(t) => out.push(card("assistant", t)),
                Item::Call { questions, .. } => out.extend(questions.iter().map(|q| question_event(q, &ts))),
                Item::Result(_) => {}
            }
        }
    }
    out
}

// ───────── 전사 ─────────

fn num_json(n: f64) -> JsValue {
    JsValue::Number(n)
}

/// 단계들 → 전사 markdown. 다른 adapter 와 같은 머리말, `## role` 구역, source 표식.
pub fn transcript_of(steps: &[Step], sid: &str, title: &str, cwd: Option<&str>) -> String {
    let mut w = SourceWriter::new(sid, None);
    let started = steps.iter().find_map(|s| s.ts.as_deref()).map_or(JsValue::Null, JsValue::str);
    let cwd = cwd.map_or(JsValue::Null, JsValue::str);
    let mut doc = Doc::new(transcript_header(&JsValue::str(title), "Antigravity", &cwd, &started));
    for step in steps {
        let mut entry = vec![("id".to_string(), JsValue::str(&format!("step-{}", number_to_string(step.idx))))];
        if let Some(ts) = &step.ts {
            entry.push(("timestamp".to_string(), JsValue::str(ts)));
        }
        let e = JsValue::Object(entry.into_iter().collect());
        for (n, item) in step.items.iter().enumerate() {
            let original = |extra: Vec<(&str, JsValue)>| {
                let mut pairs = vec![("idx", num_json(step.idx)), ("n", num_json(n as f64))];
                pairs.extend(extra);
                JsValue::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
            };
            let mut mark = |body: &str, role: &str, part: &str, original: &JsValue| {
                w.mark(&e, body, MarkOpts { role: Some(role), part: Some(part), original: Some(original), timestamp: None })
            };
            match item {
                Item::User(t) => {
                    doc.section("user");
                    let o = original(vec![("text", JsValue::str(t))]);
                    doc.out.push(mark(&clip(trim(t), USER_MAX), "user", &format!("text:{n}"), &o));
                }
                Item::Assistant(t) => {
                    doc.section("assistant");
                    let o = original(vec![("text", JsValue::str(t))]);
                    doc.out.push(mark(trim(t), "assistant", &format!("text:{n}"), &o));
                }
                Item::Call { id, name, args, questions } => {
                    doc.section("assistant");
                    // `Object.values(JSON.parse(args) ?? {}).find(typeof string)`; JSON 이 아니면 비운다.
                    let first = parse(args)
                        .ok()
                        .and_then(|v| find_string_value(&v, None, |_| true))
                        .map(|s| s.to_utf8_lossy())
                        .unwrap_or_default();
                    let mut lines = vec![format!("→ {name}({})", clip(&flat(&first), TOOL_ARG_MAX))];
                    lines.extend(ask_question_lines(questions));
                    let o = original(vec![("name", JsValue::str(name)), ("args", JsValue::str(args))]);
                    doc.out.push(mark(&lines.join("\n"), "assistant", &format!("tool:{id}"), &o));
                }
                Item::Result(t) => {
                    let kept: Vec<&str> = t.split('\n').filter(|l| !l.starts_with("Created At:")).collect();
                    let body = trim(&kept.join("\n")).to_string();
                    if body.is_empty() {
                        continue;
                    }
                    doc.section("tool");
                    let o = original(vec![("text", JsValue::str(t))]);
                    let shown = clip(&body, TOOL_RESULT_MAX).split('\n').collect::<Vec<_>>().join("\n  ");
                    doc.out.push(mark(&format!("⇒ {shown}"), "tool", &format!("result:{n}"), &o));
                }
            }
        }
    }
    doc.finish()
}

// ───────── SQLite ─────────

/// 읽기 전용. immutable 로 열면 WAL 의 최근 쓰기를 놓친다.
fn open(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(Duration::from_secs(5))?;
    Ok(db)
}

/// `Number(value)`.
fn num_of(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Integer(i) => *i as f64,
        Value::Real(r) => *r,
        Value::Text(s) => match trim(s) {
            "" => 0.0,
            t if t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E')) => t.parse().unwrap_or(f64::NAN),
            _ => f64::NAN,
        },
        Value::Blob(_) => f64::NAN,
    }
}

/// `String(value ?? "")`. ponytail: Blob 은 비운다(실제 요약 DB 에 없다).
fn cell_string(v: &Value) -> String {
    match v {
        Value::Null | Value::Blob(_) => String::new(),
        Value::Integer(i) => i.to_string(),
        Value::Real(r) => number_to_string(*r),
        Value::Text(s) => s.clone(),
    }
}

/// node:sqlite 처럼 틀린 UTF-8 은 U+FFFD 로 읽는다(rusqlite 의 `Value` 변환은 Err 가 된다).
fn cell(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Integer(i),
        ValueRef::Real(r) => Value::Real(r),
        ValueRef::Text(t) => Value::Text(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Value::Blob(b.to_vec()),
    }
}

/// `sql` 의 단계들을 행마다 해석한다. 읽지 못하면 Err.
fn read_steps(path: &Path, sql: &str, params: &[i64]) -> rusqlite::Result<Vec<Option<Step>>> {
    let db = open(path)?;
    let mut stmt = db.prepare(sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(params))?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let (idx, ty) = (num_of(&cell(row.get_ref(0)?)), num_of(&cell(row.get_ref(1)?)));
        let step = match row.get_ref(2)? {
            ValueRef::Blob(b) => decode_step(idx, ty, b),
            ValueRef::Text(t) => decode_step(idx, ty, String::from_utf8_lossy(t).as_bytes()),
            _ => None, // Buffer.from(null) 은 던진다
        };
        out.push(step);
    }
    Ok(out)
}

/// 라이브 감시가 처음 재생할 최근 단계 수.
const REPLAY_STEPS: usize = 400;

fn max_idx(steps: &[Option<Step>]) -> f64 {
    steps.iter().flatten().fold(-1.0, |max, s| max.max(s.idx))
}

/// 라이브 감시 시작(0.x `watch` 의 `start`): 최근 단계의 사건 후보와 마지막 idx. 해석한 단계가 없으면 표의 MAX(idx).
pub fn watch_replay(db: &Path) -> rusqlite::Result<(Vec<JsValue>, f64)> {
    let mut steps = read_steps(db, &format!("{STEP_COLUMNS} ORDER BY idx DESC LIMIT {REPLAY_STEPS}"), &[])?;
    steps.reverse();
    let mut last = max_idx(&steps);
    if last < 0.0 {
        last = open(db)?.query_row("SELECT COALESCE(MAX(idx), -1) AS idx FROM steps", [], |row| Ok(num_of(&cell(row.get_ref(0)?))))?;
    }
    Ok((events_of(&steps), last))
}

/// 라이브 감시 이어 읽기(0.x `watch` 의 `next`): `last` 뒤 단계의 사건 후보와 새 마지막 idx.
pub fn watch_since(db: &Path, last: f64) -> rusqlite::Result<(Vec<JsValue>, f64)> {
    let steps = read_steps(db, &format!("{STEP_COLUMNS} WHERE idx > ? ORDER BY idx"), &[last as i64])?;
    Ok((events_of(&steps), last.max(max_idx(&steps))))
}

/// 요약 DB 의 행 하나(열 이름 → 값).
pub struct SummaryRow(HashMap<String, Value>);

impl SummaryRow {
    fn get(&self, name: &str) -> &Value {
        self.0.get(name).unwrap_or(&Value::Null)
    }
}

/// 한 출처의 요약 행들. 파일이 없거나 읽지 못하면 빈 목록.
pub fn summary_rows(path: &Path) -> Vec<SummaryRow> {
    if !fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return vec![];
    }
    let read = || -> rusqlite::Result<Vec<SummaryRow>> {
        let db = open(path)?;
        let mut stmt = db.prepare("SELECT * FROM conversation_summaries")?;
        let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let mut map = HashMap::new();
            for (i, name) in names.iter().enumerate() {
                map.insert(name.clone(), cell(row.get_ref(i)?));
            }
            out.push(SummaryRow(map));
        }
        Ok(out)
    };
    read().unwrap_or_default()
}

// ───────── 날짜 ─────────

/// `new Date(String(v ?? "").replace(" ", "T")).toISOString()`, 읽지 못하면 epoch.
fn iso_of(v: &Value) -> String {
    iso_or_epoch(&cell_string(v).replacen(' ', "T", 1))
}

// ───────── 요약 행 → 제목, 작업 폴더 ─────────

pub fn title_of(row: &SummaryRow) -> String {
    let line = |v: &Value| cell_string(v).split('\n').map(flat).find(|l| !l.is_empty()).unwrap_or_default();
    let mut title = line(row.get("title"));
    if title.is_empty() {
        title = line(row.get("preview"));
    }
    if title.is_empty() {
        title = "Antigravity 대화".into();
    }
    if utf16_len(&title) > TITLE_MAX { format!("{}…", prefix16(&title, TITLE_MAX - 1)) } else { title }
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// `fileURLToPath(uri)`. 호스트가 있거나 `%2f`, 틀린 퍼센트 부호면 던지므로 None. Windows 는 드라이브 글자 경로로 바꾼다.
/// ponytail: WHATWG URL 의 나머지 정규화(IDNA 호스트, UNC 호스트)는 따라 하지 않는다.
fn file_url_to_path(uri: &str) -> Option<String> {
    let rest: String = uri.strip_prefix("file://")?.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let rest = rest.replace('\\', "/");
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        return None;
    }
    let mut segs: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path[1..].split('/').collect();
    for (i, seg) in segments.iter().enumerate() {
        let dot = seg.to_ascii_lowercase().replace("%2e", ".");
        let last = i == segments.len() - 1;
        match dot.as_str() {
            "." => {
                if last {
                    segs.push("");
                }
            }
            ".." => {
                segs.pop();
                if last {
                    segs.push("");
                }
            }
            _ => segs.push(seg),
        }
    }
    let joined = format!("/{}", segs.join("/"));
    let b = joined.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let v = hex(*b.get(i + 1)?)? * 16 + hex(*b.get(i + 2)?)?;
            if v == b'/' {
                return None;
            }
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    let path = String::from_utf8(out).ok()?;
    if cfg!(windows) {
        // Node win32 `fileURLToPath`: `/C:/x` 는 `C:\x`, 드라이브 글자가 없으면 던진다.
        let drive = path.strip_prefix('/')?;
        let b = drive.as_bytes();
        if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
            return None;
        }
        return Some(drive.replace('/', "\\"));
    }
    Some(path)
}

/// `workspace_uris`(JSON 배열)의 첫 `file://` 주소의 경로.
pub fn cwd_of(row: &SummaryRow) -> Option<String> {
    let v = parse(&cell_string_or_null(row.get("workspace_uris"))).ok()?;
    let uri = v.as_array()?.iter().find_map(|u| u.as_str().map(|s| s.to_utf8_lossy()).filter(|s| s.starts_with("file://")))?;
    file_url_to_path(&uri)
}

/// `JSON.parse(value)` 의 인자: null 은 글자 "null" 이 된다.
fn cell_string_or_null(v: &Value) -> String {
    if matches!(v, Value::Null) { "null".into() } else { cell_string(v) }
}

// ───────── 대화 ─────────

fn valid_uuid(s: &str) -> bool {
    (8..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `<home>/.gemini/antigravity[-cli]/conversations/<uuid>.db` 경로의 구성.
pub struct Target {
    pub source: &'static str,
    pub uuid: String,
    /// `<home>/.gemini/antigravity[-cli]`
    pub root: String,
}

impl Target {
    pub fn sid(&self) -> String {
        format!("antigravity:{}/{}", self.source, self.uuid)
    }

    /// parity-diff 의 `detectAntigravity` 와 같은 판별. 맞지 않으면 None.
    pub fn detect(path: &str) -> Option<Target> {
        // Node 는 먼저 `toPosix`(구분자를 `/` 로)를 한다. Windows 경로(C:\Users\...)도 같은 표지로 찾는다.
        let posix;
        let path = if cfg!(windows) {
            posix = path.replace('\\', "/");
            posix.as_str()
        } else {
            path
        };
        for (source, dir) in SOURCES {
            let marker = format!("/{dir}/conversations/");
            if let Some(idx) = path.rfind(&marker) {
                let rest = &path[idx + marker.len()..];
                let uuid = rest.strip_suffix(".db").filter(|u| !rest.contains('/') && valid_uuid(u))?;
                return Some(Target { source, uuid: uuid.into(), root: format!("{}/{dir}", &path[..idx]) });
            }
        }
        None
    }
}

/// `provider.transcript(sid)`. 본문 DB 가 없거나 못 읽으면 422, 너무 크면 413.
pub fn transcript(target: &Target) -> Result<String, HttpError> {
    let db = Path::new(&target.root).join("conversations").join(format!("{}.db", target.uuid));
    let size = fs::metadata(&db).ok().filter(|m| m.is_file()).map(|m| m.len()).ok_or_else(|| HttpError::new(422, NO_BODY))?;
    if size > MAX_SESSION_BYTES {
        return Err(HttpError::new(413, "session too large"));
    }
    let steps = read_steps(&db, &format!("{STEP_COLUMNS} ORDER BY idx"), &[]).map_err(|_| HttpError::new(422, NO_BODY))?;
    let rows = summary_rows(&Path::new(&target.root).join("conversation_summaries.db"));
    let row = rows.iter().find(|r| matches!(r.get("conversation_id"), Value::Text(s) if *s == target.uuid));
    let title = row.map_or_else(|| "Antigravity 대화".to_string(), title_of);
    let cwd = row.and_then(cwd_of);
    let steps: Vec<Step> = steps.into_iter().flatten().collect();
    Ok(transcript_of(&steps, &target.sid(), &title, cwd.as_deref()))
}

/// 세션 id 검사(`provider.check`): 맞지 않으면 400.
pub fn parse_sid(sid: &str) -> Result<(&'static str, &str), HttpError> {
    let bad = || HttpError::new(400, "bad session id");
    let rest = sid.strip_prefix("antigravity:").ok_or_else(bad)?;
    let (src, uuid) = rest.split_once('/').ok_or_else(bad)?;
    let source = SOURCES.iter().find(|(s, _)| *s == src).map(|(s, _)| *s).ok_or_else(bad)?;
    if valid_uuid(uuid) { Ok((source, uuid)) } else { Err(bad()) }
}

// ───────── 목록(순수한 부분) ─────────

/// 목록 항목. `auto`(규칙), `herdr` 는 부르는 쪽이 붙인다: `worker` 가 참이면 `auto: "worker"` 후보.
pub struct Listed {
    pub id: String,
    pub title: String,
    pub project: String,
    pub cwd: Option<String>,
    pub updated: String,
    pub bytes: Option<u64>,
    pub open: Option<bool>,
    pub worker: bool,
}

/// `list()` 의 항목들(출처 순서, 요약 행 순서). `placed(uuid)` 는 herdr 가 연 자리를 가진 대화.
pub fn list(home: &Path, placed: impl Fn(&str) -> bool) -> Vec<Listed> {
    let mut out = Vec::new();
    for (source, dir) in SOURCES {
        let root = home.join(dir);
        for row in summary_rows(&root.join("conversation_summaries.db")) {
            let uuid = cell_string(row.get("conversation_id"));
            if !valid_uuid(&uuid) {
                continue;
            }
            let cwd = cwd_of(&row);
            let bytes = fs::metadata(root.join("conversations").join(format!("{uuid}.db"))).ok().filter(|m| m.is_file()).map(|m| m.len());
            let open = if placed(&uuid) || num_of(row.get("not_fully_idle")) == 1.0 {
                Some(true)
            } else if num_of(row.get("killed")) == 1.0 {
                Some(false)
            } else {
                None
            };
            let project = match &cwd {
                // Node `basename`: Windows 는 `\` 도 구분자다.
                Some(c) => {
                    let sep = |ch: char| ch == '/' || (cfg!(windows) && ch == '\\');
                    c.trim_end_matches(sep).rsplit(sep).next().unwrap_or("").to_string()
                }
                None => "antigravity".into(),
            };
            out.push(Listed {
                id: format!("antigravity:{source}/{uuid}"),
                title: title_of(&row),
                project,
                cwd,
                updated: iso_of(row.get("last_modified_time")),
                bytes,
                open,
                worker: num_of(row.get("nesting_depth")) > 0.0,
            });
        }
    }
    out
}

/// `describe()` 의 `started`, `first`(대화 DB 에서). 못 읽은 부분은 None.
pub fn digest(db: &Path) -> (Option<String>, Option<String>) {
    let mut started = None;
    let Ok(head) = read_steps(db, &format!("{STEP_COLUMNS} WHERE step_type IN (14, 15, 132) ORDER BY idx LIMIT 1"), &[]) else {
        return (None, None);
    };
    if let Some(Some(step)) = head.into_iter().next() {
        started = step.ts;
    }
    let Ok(user) = read_steps(db, &format!("{STEP_COLUMNS} WHERE step_type = 14 ORDER BY idx LIMIT 1"), &[]) else {
        return (started, None);
    };
    let line = user
        .into_iter()
        .next()
        .flatten()
        .and_then(|s| s.items.into_iter().find_map(|i| if let Item::User(t) = i { Some(t) } else { None }))
        .map(|t| flat(&t))
        .unwrap_or_default();
    let first = (!line.is_empty()).then(|| if utf16_len(&line) > FIRST_MAX { format!("{}…", prefix16(&line, FIRST_MAX)) } else { line });
    (started, first)
}

/// `describe()` 의 최근 작업 한 줄: 마지막 답 단계들(최근 40개)에서 처음 나오는 첫 문장. 못 읽으면 빈 글.
pub fn recent(db: &Path) -> String {
    let Ok(tail) = read_steps(db, &format!("{STEP_COLUMNS} WHERE step_type = 15 ORDER BY idx DESC LIMIT 40"), &[]) else {
        return String::new();
    };
    tail.into_iter()
        .flatten()
        .filter_map(|step| step.items.into_iter().find_map(|i| if let Item::Assistant(t) = i { Some(t) } else { None }))
        .map(|text| docent_core::session_recent::first_sentence(&text))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

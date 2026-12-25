//! 근거 키(§3.4)와 `app/evidence.mjs`: sourceHash, version, key, refId, 전사 틀(frame) 읽기, 인용 뽑기, 원문 찾기.
//! 문자열은 `&str`(UTF-8)로 다루고 JS 가 UTF-16 으로 세는 자리(`meta.length`, 틀 위치)만 단위를 맞춘다.
use std::collections::HashMap;
use std::sync::LazyLock;

use fancy_regex::Regex;
use sha2::{Digest, Sha256};

use crate::errors::HttpError;
use crate::i18n::{Lang, t, t_with};
use crate::js::{
    JS_WS_CLASS, JsObject, JsStr, JsValue, object_prototype_member, parse, stringify, to_js_string,
    trim, trim_start, utf16_len,
};
use crate::slots::is_evidence_line;

const CLOSE: &str = "\n<!-- /docent-source -->";
const OPEN_PREFIX: &str = "<!-- docent-source {";
const EXCERPT_MAX: usize = 800;
const SELECTED_MAX: usize = 8000;
const NEIGHBOR_MAX: usize = 1600;
const CITATION_MAX: usize = 12;

/// `sha256(UTF-8 본문)` 소문자 16진.
pub fn source_hash(value: &str) -> String {
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn hash_json(v: &JsValue) -> String {
    source_hash(&stringify(v).unwrap_or_default())
}

/// `version = sha256(JSON.stringify(original))`.
pub fn source_version(original: &JsValue) -> String {
    hash_json(original)
}

/// `identity = JSON.stringify([namespace, agent, messageId ?? version, part])`.
pub fn source_identity(namespace: &str, agent: Option<&str>, id: &JsValue, part: &str) -> String {
    let agent = agent.map_or(JsValue::Null, JsValue::str);
    stringify(&JsValue::Array(vec![
        JsValue::str(namespace),
        agent,
        id.clone(),
        JsValue::str(part),
    ]))
    .unwrap_or_default()
}

/// `key = sha256(JSON.stringify([identity, version, occurrence]))`.
pub fn source_key(identity: &str, version: &str, occurrence: u32) -> String {
    hash_json(&JsValue::Array(vec![
        JsValue::str(identity),
        JsValue::str(version),
        JsValue::Number(f64::from(occurrence)),
    ]))
}

fn ref_id(session_id: &str, meta: &JsValue) -> String {
    let payload = JsValue::Array(vec![
        JsValue::str(session_id),
        meta.get("key").clone(),
        meta.get("hash").clone(),
    ]);
    format!("s_{}", &hash_json(&payload)[..40])
}

fn is_hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `/^s_[a-f0-9]{40}$/`.
pub fn is_ref_id(id: &str) -> bool {
    id.strip_prefix("s_").is_some_and(|h| is_hex(h, 40))
}

/// 모델에게 보이는 표식의 자릿수. 40자리를 그대로 주면 답마다 수백 자를 표식 쓰는 데 쓴다(ADR 0153).
const SHORT: usize = 8;

/// `[ref:s_<40자>]` 를 모델에게 줄 짧은 `[ref:<8자>]` 로.
pub fn shorten_refs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("[ref:s_") {
        let hash = at + "[ref:s_".len();
        out.push_str(&rest[..at]);
        if rest.get(hash..hash + 40).is_some_and(|h| is_hex(h, 40)) && rest[hash + 40..].starts_with(']') {
            out.push_str("[ref:");
            out.push_str(&rest[hash..hash + SHORT]);
            rest = &rest[hash + 40..];
        } else {
            out.push_str(&rest[at..hash]);
            rest = &rest[hash..];
        }
    }
    out + rest
}

/// 답의 짧은 표식을 `ids` 의 원래 id 로 되돌린다. 맞는 것이 없거나 둘 이상이면 그대로 두어 근거로 받지 않는다.
pub fn expand_refs<'a>(raw: &str, ids: impl Iterator<Item = &'a str> + Clone) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find("[ref:") {
        let start = at + "[ref:".len();
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(short) = rest.get(..SHORT).filter(|h| is_hex(h, SHORT) && rest[SHORT..].starts_with(']')) else { continue };
        let mut found = ids.clone().filter(|id| id.strip_prefix("s_").is_some_and(|hash| hash.starts_with(short)));
        if let Some(id) = found.next().filter(|id| found.all(|other| other == *id)) {
            out.push_str(id);
            rest = &rest[SHORT..];
        }
    }
    out + rest
}

/// `transcript-source.mjs` 의 `sourceWriter` 한 개: 전사/에이전트 하나당 하나.
pub struct SourceWriter {
    namespace: String,
    agent: Option<String>,
    occurrences: HashMap<String, u32>,
}

/// `mark(entry, body, {role, part, original, timestamp})` 의 선택 인자. None 은 `undefined`(기본값 적용).
#[derive(Default, Clone, Copy)]
pub struct MarkOpts<'a> {
    pub role: Option<&'a str>,
    pub part: Option<&'a str>,
    pub original: Option<&'a JsValue>,
    pub timestamp: Option<&'a JsValue>,
}

/// `mark` 가 만든 근거 블록과 중간값.
pub struct SourceBlock {
    pub block: String,
    pub version: String,
    pub identity: String,
    pub occurrence: u32,
    pub meta: JsValue,
}

impl SourceWriter {
    pub fn new(namespace: &str, agent: Option<&str>) -> Self {
        Self {
            namespace: namespace.into(),
            agent: agent.map(Into::into),
            occurrences: HashMap::new(),
        }
    }

    /// 본문이 공백뿐이면 None(JS 는 빈 글).
    pub fn mark_parts(
        &mut self,
        entry: &JsValue,
        body: &str,
        opts: MarkOpts<'_>,
    ) -> Option<SourceBlock> {
        if trim(body).is_empty() {
            return None;
        }
        let message = entry.get("message");
        let message_id = entry.get("uuid").or(entry.get("id")).or(message.get("id"));
        let original = opts.original.unwrap_or_else(|| message.or(entry));
        let version = source_version(original);
        let identity_id = if message_id.is_nullish() {
            JsValue::str(&version)
        } else {
            message_id.clone()
        };
        let identity = source_identity(
            &self.namespace,
            self.agent.as_deref(),
            &identity_id,
            opts.part.unwrap_or("message"),
        );
        // 한 메시지 UUID 아래 조각이 여러 개일 수 있다. 각각 따로 둔다.
        let seen = self
            .occurrences
            .entry(format!("{identity}:{version}"))
            .or_insert(0);
        let occurrence = *seen;
        *seen += 1;
        let role = opts.role.map(JsValue::str);
        let role = role
            .as_ref()
            .unwrap_or_else(|| message.get("role").or(entry.get("type")));
        let timestamp = opts.timestamp.unwrap_or_else(|| entry.get("timestamp"));
        let mut meta = JsObject::new();
        meta.set("v", JsValue::Number(1.0));
        meta.set(
            "key",
            JsValue::str(&source_key(&identity, &version, occurrence)),
        );
        meta.set("length", JsValue::Number(utf16_len(body) as f64));
        meta.set("hash", JsValue::str(&source_hash(body)));
        meta.set(
            "role",
            if role.is_nullish() {
                JsValue::str("unknown")
            } else {
                role.clone()
            },
        );
        if !timestamp.is_nullish() {
            meta.set("timestamp", JsValue::String(to_js_string(timestamp)));
        }
        if let Some(agent) = self.agent.as_deref().filter(|a| !a.is_empty()) {
            meta.set("agent", JsValue::str(agent));
        }
        if !message_id.truthy() {
            meta.set("legacy", JsValue::Bool(true));
        }
        let meta = JsValue::Object(meta);
        let block = block_of(&meta, body);
        Some(SourceBlock {
            block,
            version,
            identity,
            occurrence,
            meta,
        })
    }

    /// 근거 블록 문자열. 본문이 공백뿐이면 빈 글.
    pub fn mark(&mut self, entry: &JsValue, body: &str, opts: MarkOpts<'_>) -> String {
        self.mark_parts(entry, body, opts)
            .map(|b| b.block)
            .unwrap_or_default()
    }
}

// ───────── 전사 틀 읽기 ─────────

/// 유효한 근거 틀 하나. 위치는 `md` 안의 바이트 오프셋.
pub struct Frame<'a> {
    pub meta: JsValue,
    pub text: &'a str,
    pub start: usize,
    pub end: usize,
    pub open: &'a str,
    pub reference: Option<&'a str>,
}

/// JS 줄 끝 문자(`/m` 의 `^`, `$` 가 보는 것).
fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// `/^<!-- docent-source (\{[^\n]*\}) -->\r?$/gm` 을 `from` 부터 찾는다. (시작, 중괄호 시작, 중괄호 끝+1, 일치 끝).
fn find_header(md: &str, from: usize) -> Option<(usize, usize, usize, usize)> {
    let at_end = |p: usize| p == md.len() || md[p..].chars().next().is_some_and(is_line_terminator);
    let mut search = from;
    while let Some(rel) = md[search..].find(OPEN_PREFIX) {
        let start = search + rel;
        search = start + 1;
        if !md[..start]
            .chars()
            .next_back()
            .is_none_or(is_line_terminator)
        {
            continue;
        }
        let open = start + OPEN_PREFIX.len() - 1;
        let line_end = md[open + 1..].find('\n').map_or(md.len(), |i| open + 1 + i);
        // `[^\n]*` 은 욕심쟁이라 줄 안의 뒤쪽 `}` 부터 맞춰 본다. `\r?` 도 욕심쟁이.
        for (rel, _) in md[open + 1..line_end].rmatch_indices('}') {
            let close = open + 1 + rel;
            if !md[close + 1..].starts_with(" -->") {
                continue;
            }
            let p = close + 5;
            if md[p..].starts_with('\r') && at_end(p + 1) {
                return Some((start, open, close + 1, p + 1));
            }
            if at_end(p) {
                return Some((start, open, close + 1, p));
            }
        }
    }
    None
}

/// `from` 에서 UTF-16 단위로 `units` 만큼 간 바이트 위치. 서로게이트 쌍 가운데나 끝을 넘으면 None.
fn advance_units(s: &str, from: usize, units: usize) -> Option<usize> {
    let mut n = 0;
    for (i, c) in s[from..].char_indices() {
        if n == units {
            return Some(from + i);
        }
        n += c.len_utf16();
        if n > units {
            return None;
        }
    }
    (n == units).then_some(s.len())
}

fn is_safe_integer(n: f64) -> bool {
    n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0
}

fn valid_meta(meta: &JsValue, md_units: usize) -> bool {
    let hex64 = |v: &JsValue| is_hex(&to_js_string(v).to_utf8_lossy(), 64);
    let length_ok = matches!(meta.get("length"), JsValue::Number(n) if is_safe_integer(*n) && *n >= 1.0 && *n <= md_units as f64);
    let role_ok = matches!(meta.get("role"), JsValue::String(r) if r.len() <= 100);
    matches!(meta.get("v"), JsValue::Number(v) if *v == 1.0)
        && hex64(meta.get("key"))
        && hex64(meta.get("hash"))
        && length_ok
        && role_ok
}

/// `[ref:s_<40자>]\n` 로 시작하면 그 id.
fn leading_reference(s: &str) -> Option<&str> {
    let id = s.strip_prefix("[ref:")?.get(..42)?;
    (is_ref_id(id) && s[47..].starts_with("]\n")).then_some(id)
}

/// 전사 안의 유효한 근거 틀을 차례로. 유효한 틀은 안쪽의 헤더처럼 보이는 글까지 자기 본문으로 가진다.
pub fn frames(md: &str) -> Vec<Frame<'_>> {
    let md_units = utf16_len(md);
    let mut out = Vec::new();
    let mut last = 0;
    while let Some((start, json_start, json_end, end)) = find_header(md, last) {
        last = end; // 정규식 lastIndex
        let Ok(meta) = parse(&md[json_start..json_end]) else {
            continue;
        };
        if !valid_meta(&meta, md_units) {
            continue;
        }
        let Some(next) = md[end..].chars().next() else {
            continue;
        };
        let mut body_start = end + next.len_utf8();
        let reference = leading_reference(&md[body_start..]);
        if reference.is_some() {
            body_start += 49;
        }
        let JsValue::Number(length) = meta.get("length") else {
            continue;
        };
        let Some(body_end) = advance_units(md, body_start, *length as usize) else {
            continue;
        };
        if !md[body_end..].starts_with(CLOSE) {
            continue;
        }
        let text = &md[body_start..body_end];
        let frame_end = body_end + CLOSE.len();
        last = frame_end;
        if !matches!(meta.get("hash"), JsValue::String(h) if h.eq_str(&source_hash(text))) {
            continue;
        }
        out.push(Frame {
            meta,
            text,
            start,
            end: frame_end,
            open: &md[start..end],
            reference,
        });
    }
    out
}

fn block_of(meta: &JsValue, body: &str) -> String {
    let json = stringify(meta).expect("object").replace('<', "\\u003c").replace('>', "\\u003e");
    format!("<!-- docent-source {json} -->\n{body}{CLOSE}")
}

/// 틀 본문과 틀 밖의 글을 `f` 로 바꾼다. 본문이 바뀐 틀은 길이와 해시를 새로 쓰고, `key` 는 그대로 둔다.
pub fn rewrite_frames(md: &str, f: impl for<'t> Fn(&'t str) -> std::borrow::Cow<'t, str>) -> String {
    let mut out = String::with_capacity(md.len());
    let mut cursor = 0;
    for frame in frames(md) {
        out.push_str(&f(&md[cursor..frame.start]));
        cursor = frame.end;
        let body = f(frame.text);
        let mut meta = frame.meta;
        if body == frame.text {
            out.push_str(&md[frame.start..frame.end]);
        } else if let JsValue::Object(o) = &mut meta {
            o.set("length", JsValue::Number(utf16_len(&body) as f64));
            o.set("hash", JsValue::str(&source_hash(&body)));
            out.push_str(&block_of(&meta, &body));
        }
    }
    out.push_str(&f(&md[cursor..]));
    out
}

// ───────── 이전 전사에 틀 입히기 ─────────

/// ``/^\s*(`{3,}|~{3,})/`` 의 울타리 글자들.
fn fence_edge(line: &str) -> Option<&str> {
    let t = trim_start(line);
    let c = t.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = t.chars().take_while(|&x| x == c).count();
    (n >= 3).then(|| &t[..n])
}

/// `/^## (user|assistant|system(?:\s+\([^\n]*\))?)\s*$/` 의 역할.
fn legacy_heading(line: &str) -> Option<&'static str> {
    let rest = line.strip_prefix("## ")?;
    let tail = |name: &str| rest.strip_prefix(name).map(crate::js::trim_end);
    if tail("user").is_some_and(str::is_empty) {
        return Some("user");
    }
    if tail("assistant").is_some_and(str::is_empty) {
        return Some("assistant");
    }
    let t = tail("system")?;
    if t.is_empty() {
        return Some("system");
    }
    let custom = trim_start(t);
    (custom.len() < t.len()
        && custom.len() >= 2
        && custom.starts_with('(')
        && custom.ends_with(')'))
    .then_some("system")
}

/// 메시지 UUID 가 없는 옛 전사: 내용과 등장 순서로 틀을 만든다. UUID 를 지어내지 않는다.
fn mark_legacy(md: &str) -> String {
    let mut mark = SourceWriter::new("legacy-transcript", None);
    let mut out: Vec<String> = Vec::new();
    let mut role: Option<&str> = None;
    let mut chunk: Vec<&str> = Vec::new();
    let mut fence: Option<&str> = None;
    let flush = |out: &mut Vec<String>,
                 chunk: &mut Vec<&str>,
                 role: Option<&str>,
                 mark: &mut SourceWriter| {
        if chunk.is_empty() {
            return;
        }
        let text = chunk.join("\n");
        match role.filter(|_| !trim(&text).is_empty()) {
            Some(role) => {
                let entry = JsValue::object([("type", JsValue::str(role))]);
                let original =
                    JsValue::object([("role", JsValue::str(role)), ("text", JsValue::str(&text))]);
                out.push(mark.mark(
                    &entry,
                    &text,
                    MarkOpts {
                        role: Some(role),
                        original: Some(&original),
                        ..Default::default()
                    },
                ));
            }
            None => out.push(text),
        }
        chunk.clear();
    };
    for line in md.split('\n') {
        let edge = fence_edge(line);
        if let Some(open) = fence {
            chunk.push(line);
            if edge.is_some_and(|e| {
                e.as_bytes()[0] == open.as_bytes()[0] && e.len() >= open.len() && trim(line) == e
            }) {
                fence = None;
            }
            continue;
        }
        if let Some(e) = edge {
            fence = Some(e);
            chunk.push(line);
            continue;
        }
        if let Some(heading) = legacy_heading(line) {
            flush(&mut out, &mut chunk, role, &mut mark);
            role = Some(heading);
            out.push(line.to_string());
        } else if trim(line).is_empty() {
            flush(&mut out, &mut chunk, role, &mut mark);
            out.push(line.to_string());
        } else {
            chunk.push(line);
        }
    }
    flush(&mut out, &mut chunk, role, &mut mark);
    out.join("\n")
}

// ───────── 근거 목록 ─────────

/// 모델에게 준 전사 안의 근거 하나.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub id: String,
    pub session_id: String,
    pub label: String,
    pub text: String,
    pub excerpt: JsStr,
    pub role: String,
    pub timestamp: Option<String>,
    pub agent: Option<String>,
    pub legacy: bool,
    pub block: String,
}

impl Source {
    fn optional(o: &mut JsObject, timestamp: &Option<String>, agent: &Option<String>) {
        if let Some(t) = timestamp {
            o.set("timestamp", JsValue::str(t));
        }
        if let Some(a) = agent {
            o.set("agent", JsValue::str(a));
        }
    }

    /// 골든과 같은 필드 순서의 JSON 값.
    pub fn to_js(&self) -> JsValue {
        let mut o = JsObject::new();
        for (k, v) in [
            ("id", &self.id),
            ("sessionId", &self.session_id),
            ("label", &self.label),
            ("text", &self.text),
        ] {
            o.set(k, JsValue::str(v));
        }
        o.set("excerpt", JsValue::String(self.excerpt.clone()));
        o.set("role", JsValue::str(&self.role));
        Self::optional(&mut o, &self.timestamp, &self.agent);
        if self.legacy {
            o.set("legacy", JsValue::Bool(true));
        }
        o.set("block", JsValue::str(&self.block));
        JsValue::Object(o)
    }

    /// 답에 붙는 인용 한 건.
    pub fn citation_js(&self) -> JsValue {
        let mut o = JsObject::new();
        for (k, v) in [
            ("id", &self.id),
            ("sessionId", &self.session_id),
            ("label", &self.label),
        ] {
            o.set(k, JsValue::str(v));
        }
        o.set("excerpt", JsValue::String(self.excerpt.clone()));
        o.set("role", JsValue::str(&self.role));
        Self::optional(&mut o, &self.timestamp, &self.agent);
        JsValue::Object(o)
    }

    fn context_js(&self, max: usize) -> JsValue {
        let mut o = JsObject::new();
        o.set("id", JsValue::str(&self.id));
        // 자르기가 서로게이트 쌍 가운데에 떨어지면 JS 는 짝 없는 서로게이트를 JSON 에 `\ud83d` 로 보낸다.
        let text = JsStr::from(self.text.as_str()).slice(0, Some(max as i64));
        o.set("text", JsValue::String(text));
        o.set("role", JsValue::str(&self.role));
        Self::optional(&mut o, &self.timestamp, &self.agent);
        if utf16_len(&self.text) > max {
            o.set("truncated", JsValue::Bool(true));
        }
        JsValue::Object(o)
    }
}

/// 근거 id 가 붙은 전사와 근거 목록(등장 순서).
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub transcript: String,
    pub sources: Vec<Source>,
    index: HashMap<String, usize>,
}

impl Prepared {
    /// 대화가 지금까지 받은 전사와 근거(설명 스레드가 모은 것).
    pub fn new(transcript: String, sources: Vec<Source>) -> Self {
        let index = sources
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id.clone(), i))
            .collect();
        Self {
            transcript,
            sources,
            index,
        }
    }
    pub fn get(&self, id: &str) -> Option<&Source> {
        self.index.get(id).map(|&i| &self.sources[i])
    }
}

fn safe_meta(value: &JsValue, max: usize) -> Option<String> {
    value
        .as_str()
        .map(|s| s.slice(0, Some(max as i64)).to_utf8_lossy())
}

fn source_for(frame: &Frame<'_>, session_id: &str, id: &str, block: String) -> Source {
    let meta = &frame.meta;
    let agent = safe_meta(meta.get("agent"), 256);
    let timestamp = safe_meta(meta.get("timestamp"), 100);
    let role = meta
        .get("role")
        .as_str()
        .expect("validated string role")
        .to_utf8_lossy();
    let role_label = match role.as_str() {
        "user" => "사용자".to_string(),
        "assistant" => "에이전트".to_string(),
        "tool" => "도구 결과".to_string(),
        "system" => "시스템".to_string(),
        other => object_prototype_member(other).unwrap_or_else(|| other.to_string()),
    };
    let label = [
        agent.as_deref().unwrap_or(""),
        &role_label,
        timestamp.as_deref().unwrap_or(""),
    ]
    .iter()
    .filter(|s| !s.is_empty())
    .copied()
    .collect::<Vec<_>>()
    .join(", ");
    Source {
        id: id.into(),
        session_id: session_id.into(),
        label,
        text: frame.text.into(),
        excerpt: JsStr::from(frame.text).slice(0, Some(EXCERPT_MAX as i64)),
        role,
        timestamp: timestamp.filter(|t| !t.is_empty()),
        agent: agent.filter(|a| !a.is_empty()),
        legacy: meta.get("legacy").truthy(),
        block,
    }
}

/// 자르기 전에 한 번만 정규화한다. id 는 근거의 정체성과 내용 버전을 함께 묶는다.
pub fn prepare_evidence(md: &str, session_id: &str) -> Result<Prepared, HttpError> {
    if session_id.is_empty() {
        return Err(HttpError::new(500, "transcript and sessionId are required"));
    }
    let legacy;
    let input = if md.contains("<!-- docent-source ") {
        md
    } else {
        legacy = mark_legacy(md);
        &legacy
    };
    let mut slots: Vec<Option<Source>> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = String::with_capacity(input.len() + 64);
    let mut cursor = 0;
    for frame in frames(input) {
        let id = ref_id(session_id, &frame.meta);
        let block = format!("{}\n[ref:{id}]\n{}{CLOSE}", frame.open, frame.text);
        out.push_str(&input[cursor..frame.start]);
        out.push_str(&block);
        cursor = frame.end;
        // 같은 id 가 되풀이되면(바깥 생산자가 틀을 반복한 경우) 어느 쪽인지 알 수 없다.
        match seen.get(&id) {
            Some(&i) => slots[i] = None,
            None => {
                seen.insert(id.clone(), slots.len());
                slots.push(Some(source_for(&frame, session_id, &id, block)));
            }
        }
    }
    out.push_str(&input[cursor..]);
    Ok(Prepared::new(out, slots.into_iter().flatten().collect()))
}

/// 모델에게 준 전사에 온전히, 바이트까지 같게 들어 있는 틀만 남긴다.
pub fn retain_evidence(prepared: &Prepared, transcript: &str) -> Prepared {
    let mut order: Vec<&str> = Vec::new();
    for frame in frames(transcript) {
        let Some(source) = frame.reference.and_then(|r| prepared.get(r)) else {
            continue;
        };
        if source.block == transcript[frame.start..frame.end]
            && !order.contains(&source.id.as_str())
        {
            order.push(&source.id);
        }
    }
    Prepared::new(
        transcript.into(),
        order
            .into_iter()
            .filter_map(|id| prepared.get(id).cloned())
            .collect(),
    )
}

static CITED_REF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"\[ref:([^\]{JS_WS_CLASS}]+)\]")).expect("valid regex"));

/// 답 끝의 근거 푸터(`근거: [ref:…]`, `Evidence: …`, `依据：…`) 한 줄을 인용으로 떼어 낸다. 코드 울타리 안과 중간 줄은 건드리지 않는다.
pub struct Citations<'a> {
    pub raw: String,
    pub citations: Vec<&'a Source>,
}

/// 답 끝의 근거 푸터 줄(코드 울타리 밖, 마지막 비지 않은 줄)을 찾는다. (그 줄을 뺀 본문, 줄에 적힌 근거 id 들).
/// 인용 뽑기 두 가지가 함께 쓴다. 표식 글을 바꿀 때는 여기와 `slots::is_evidence_line` 만 고친다.
/// ko 의 `근거:` 는 0.x 처럼 뒤가 무엇이든 받고(반각 콜론만), en, zh-CN 표식은 반각, 전각 콜론 뒤에 `[ref:` 나 없음 표식이 올 때만 받는다.
fn citation_footer(raw: &str) -> (String, Vec<&str>) {
    let mut lines: Vec<&str> = raw.split('\n').collect();
    let mut fence: Option<&str> = None;
    let eligible: Vec<bool> = lines
        .iter()
        .map(|line| {
            let edge = fence_edge(line);
            if let Some(open) = fence {
                if edge.is_some_and(|e| {
                    e.as_bytes()[0] == open.as_bytes()[0]
                        && e.len() >= open.len()
                        && trim(line) == e
                }) {
                    fence = None;
                }
                return false;
            }
            if let Some(e) = edge {
                fence = Some(e);
                return false;
            }
            true
        })
        .collect();
    let end = lines.iter().rposition(|l| !trim(l).is_empty());
    let mut ids = Vec::new();
    if let Some(end) = end.filter(|&e| {
        eligible[e]
            && (trim_start(lines[e])
                .strip_prefix("근거")
                .is_some_and(|r| trim_start(r).starts_with(':'))
                || is_evidence_line(lines[e]))
    }) {
        ids = CITED_REF
            .captures_iter(lines[end])
            .filter_map(Result::ok)
            .filter_map(|m| m.get(1).map(|g| g.as_str()))
            .filter(|id| is_ref_id(id))
            .collect();
        lines.truncate(end);
    }
    (trim(&lines.join("\n")).to_string(), ids)
}

/// 푸터의 id 를 `find` 로 고른다. 같은 id 는 한 번, 최대 `CITATION_MAX`.
fn pick_citations<'a>(
    raw: &str,
    find: impl Fn(&str) -> Option<&'a Source>,
) -> Citations<'a> {
    let (raw, ids) = citation_footer(raw);
    let mut citations: Vec<&Source> = Vec::new();
    for id in ids {
        let Some(source) = find(id) else { continue };
        if citations.iter().any(|c| c.id == id) {
            continue;
        }
        citations.push(source);
        if citations.len() >= CITATION_MAX {
            break;
        }
    }
    Citations { raw, citations }
}

fn sent_source<'a>(prepared: &'a Prepared, id: &str) -> Option<&'a Source> {
    prepared
        .get(id)
        .filter(|s| prepared.transcript.contains(&s.block))
}

pub fn extract_citations<'a>(raw: &str, prepared: &'a Prepared) -> Citations<'a> {
    pick_citations(raw, |id| sent_source(prepared, id))
}

/// `extract_citations` 와 같고, 작업 지도 줄이 가리킨 `indexed` 의 id 는 본문 포함 검사 없이 받는다 (ADR 0094 3절).
pub fn extract_citations_indexed<'a>(
    raw: &str,
    prepared: &'a Prepared,
    indexed: &'a [Source],
) -> Citations<'a> {
    pick_citations(raw, |id| {
        indexed
            .iter()
            .find(|s| s.id == id)
            .or_else(|| sent_source(prepared, id))
    })
}

/// 호출자가 준 세션 안에서만 찾는다. 경로나 URL 은 열지 않는다.
pub fn resolve_evidence(md: &str, session_id: &str, reference: &str) -> Result<JsValue, HttpError> {
    resolve_evidence_in(md, session_id, reference, Lang::Ko)
}

/// `resolve_evidence` 의 안내 글(`message`)을 `lang` 으로.
pub fn resolve_evidence_in(md: &str, session_id: &str, reference: &str, lang: Lang) -> Result<JsValue, HttpError> {
    let mut missing = JsObject::new();
    missing.set("available", JsValue::Bool(false));
    missing.set("selected", JsValue::Null);
    missing.set("before", JsValue::Array(vec![]));
    missing.set("after", JsValue::Array(vec![]));
    missing.set("message", JsValue::str(t(lang, "evidence.missing")));
    let missing = JsValue::Object(missing);
    if !is_ref_id(reference) {
        return Ok(missing);
    }
    let prepared = prepare_evidence(md, session_id)?;
    let Some(&index) = prepared.index.get(reference) else {
        return Ok(missing);
    };
    let source = &prepared.sources[index];
    let around = |range: std::ops::Range<usize>| {
        JsValue::Array(
            prepared.sources[range]
                .iter()
                .map(|s| s.context_js(NEIGHBOR_MAX))
                .collect(),
        )
    };
    let mut result = JsObject::new();
    result.set("available", JsValue::Bool(true));
    result.set("selected", source.context_js(SELECTED_MAX));
    result.set("before", around(index.saturating_sub(2)..index));
    result.set(
        "after",
        around(index + 1..(index + 3).min(prepared.sources.len())),
    );
    let mut message = None;
    if source.legacy {
        message = Some(t(lang, "evidence.legacy").to_string());
    }
    if utf16_len(&source.text) > SELECTED_MAX {
        let long = t_with(lang, "evidence.long", &[("max", &SELECTED_MAX.to_string())]);
        message = Some(match message {
            Some(m) => t_with(lang, "evidence.notes", &[("first", &m), ("second", &long)]),
            None => long,
        });
    }
    if let Some(m) = message {
        result.set("message", JsValue::str(&m));
    }
    Ok(JsValue::Object(result))
}

/// UTF-16 단위 위치(골든이 `start`, `end` 를 이 단위로 가진다).
pub fn utf16_offset(md: &str, byte: usize) -> usize {
    utf16_len(&md[..byte])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_refs_go_out_and_come_back() {
        let (a, b, c) = (format!("s_{}", "a1".repeat(20)), format!("s_b2b2b2b2{}", "c".repeat(32)), format!("s_b2b2b2b2{}", "d".repeat(32)));
        assert_eq!(shorten_refs(&format!("가 [ref:{a}]\n[ref:{b}] [ref:s_짧음]")), "가 [ref:a1a1a1a1]\n[ref:b2b2b2b2] [ref:s_짧음]");
        let ids = [a.as_str(), &a, &b, &c];
        let back = expand_refs("근거: [ref:a1a1a1a1] [ref:b2b2b2b2] [ref:00000000] [ref:가", ids.into_iter());
        assert_eq!(back, format!("근거: [ref:{a}] [ref:b2b2b2b2] [ref:00000000] [ref:가"), "겹치거나 없는 표식은 그대로");
        assert_eq!(expand_refs(&format!("근거: [ref:{b}]"), ids.into_iter()), format!("근거: [ref:{b}]"), "긴 표식은 그대로");
    }
}

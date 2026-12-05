//! 대화 목록과 스레드 소속(`app/conversations.mjs`, ADR 0022·0038·0053). 서버, 웹, 터미널이 같은 규칙을 쓴다.
//! 스레드 식별자는 계산하지 않고 서버가 붙인 `thread` 만 본다. 행과 카드는 서버가 보낸 느슨한 JSON 이라 `JsValue` 로 받는다.
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::i18n::{Lang, short_time, t, t_with};
use crate::js::{
    JS_WS_CLASS, JsStr, JsValue, date_parse, js_round, locale_compare_root, number_to_string,
    slice16, to_js_string, trim, utf16_len,
};
use crate::session_view::{lookup_t, text_of};

/// 질문 대상 내용의 상한. 서버 입력 상한(8000자) 안쪽이다.
pub const FOCUS_MAX: usize = 7800;
const LABEL_MAX: i64 = 200;
const CARDS_MAX: usize = 40;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

/// `^\s*(?:[#>*+-]+\s*|\d+[.)]\s+)*` (줄머리의 제목, 인용, 목록 표시).
static LEAD: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(r"^[{ws}]*(?:[#>*+-]+[{ws}]*|[0-9]+[.)][{ws}]+)*", ws = JS_WS_CLASS))
});
static STATUS_LEAD: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!("^[{ws}]*[✅⏳⛔][{ws}]*", ws = JS_WS_CLASS)));
static MARKUP: LazyLock<Regex> = LazyLock::new(|| regex(r"[*_`]"));
static LINK: LazyLock<Regex> = LazyLock::new(|| regex(r"\[([^\]]*)\]\([^)]*\)"));
static STRONG: LazyLock<Regex> = LazyLock::new(|| regex(r"\*\*|__|`"));
static FENCED: LazyLock<Regex> = LazyLock::new(|| regex(r"```[\s\S]*?```"));
static TABLE_ROW: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^[{JS_WS_CLASS}]*\|")));
static SENTENCE_GAP: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?<=[.!?。])[{JS_WS_CLASS}]+")));

/// `/^\s*(?:[#>*+-]+\s*|\d+[.)]\s+)*/` 를 뗀 글.
pub(crate) fn strip_lead(line: &str) -> String {
    LEAD.replace(line, "").into_owned()
}

/// `text.split(/(?<=[.!?。])\s+/)`.
pub(crate) fn split_sentences(line: &str, gap: &Regex) -> Vec<String> {
    let mut out = Vec::new();
    let mut last = 0;
    for m in gap.find_iter(line).flatten() {
        out.push(line[last..m.start()].to_string());
        last = m.end();
    }
    out.push(line[last..].to_string());
    out
}

fn clean_line(line: &str) -> String {
    let line = MARKUP.replace_all(&strip_lead(line), "").into_owned();
    trim(&STATUS_LEAD.replace(&line, "")).to_string()
}

/// 글의 첫 의미 있는 줄. 카드와 답의 제목으로 쓴다.
pub fn block_title(text: &str) -> String {
    let lines: Vec<String> = text.split('\n').map(clean_line).filter(|l| !l.is_empty()).collect();
    let line = lines
        .iter()
        .find(|l| utf16_len(l) > 8)
        .or(lines.first())
        .map_or("", String::as_str);
    if utf16_len(line) > 100 { format!("{}…", slice16(line, 0, Some(100))) } else { line.to_string() }
}

/// `block_title` 을 UTF-16 글 그대로. 짝 없는 서로게이트와 100 단위 자르기의 반쪽이 JSON 에서 Node 와 같은 바이트로 남는다.
pub fn block_title16(text: &JsStr) -> JsStr {
    let Some(marked) = text.to_utf8_marked() else {
        return JsStr::from(block_title(&text.to_utf8_lossy()).as_str());
    };
    let lines: Vec<JsStr> = marked.split('\n').map(|l| JsStr::from_utf8_marked(&clean_line(l))).filter(|l| !l.is_empty()).collect();
    let line = lines.iter().find(|l| l.len() > 8).or(lines.first()).cloned().unwrap_or_default();
    if line.len() > 100 {
        let mut out = line.slice(0, Some(100));
        out.push_str("…");
        out
    } else {
        line
    }
}

/// 카드에는 설명의 앞부분만 평문 `max` 문장 이내로 둔다. 전문은 대화에서 본다(ADR 0018).
pub fn summary_sentences(text: &str, max: usize) -> String {
    let no_code = FENCED.replace_all(text, "");
    let lines = no_code
        .split('\n')
        .filter(|l| !TABLE_ROW.is_match(l).unwrap_or(false))
        .map(|l| {
            let plain = LINK.replace_all(&strip_lead(l), "$1").into_owned();
            trim(&STRONG.replace_all(&plain, "")).to_string()
        })
        .filter(|l| !l.is_empty());
    lines
        .flat_map(|l| split_sentences(&l, &SENTENCE_GAP))
        .filter(|s| !s.is_empty())
        .take(max)
        .collect::<Vec<_>>()
        .join(" ")
}

/// 카드 한 장에 보이는 제목과 요약.
#[derive(Debug, PartialEq)]
pub struct CardDisplay {
    pub title: String,
    pub summary: String,
}

impl CardDisplay {
    pub fn to_js(&self) -> JsValue {
        JsValue::object([("title", JsValue::str(&self.title)), ("summary", JsValue::str(&self.summary))])
    }
}

/// 답이 있으면 답에서 만들고, 없으면 질문 대상 제목만 있다.
/// `answer` 는 `{title?, headline?, explain?, details?}` 또는 null/undefined, `label` 은 사건의 질문 대상 제목.
pub fn card_display(answer: &JsValue, label: &str) -> CardDisplay {
    if !answer.truthy() {
        return CardDisplay { title: label.to_string(), summary: String::new() };
    }
    let own_title = answer.get("title");
    let head = block_title(&text_of(answer.get("headline")));
    let title = if own_title.truthy() {
        to_js_string(own_title).to_utf8_lossy()
    } else if !head.is_empty() {
        head.clone()
    } else {
        label.to_string()
    };
    let conclusion = if own_title.truthy() { head } else { String::new() };
    let explain = answer.get("explain");
    let body = if explain.truthy() { explain } else { answer.get("details").as_array().and_then(|d| d.first()).unwrap_or(explain) };
    let joined = [conclusion, if body.truthy() { to_js_string(body).to_utf8_lossy() } else { String::new() }]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    CardDisplay { title, summary: summary_sentences(&joined, 3) }
}

/// 긴 내용은 앞뒤를 남기고 가운데를 줄인다. 카드의 질문 대상이 이 모양이라 표시를 바꾸면 스레드가 달라진다.
pub fn excerpt(text: &str, max: i64) -> String {
    excerpt16(&JsStr::from(text), max).to_utf8_lossy()
}

/// `excerpt` 를 UTF-16 글 그대로(자른 자리의 서로게이트 반쪽을 남긴다).
pub fn excerpt16(text: &JsStr, max: i64) -> JsStr {
    if text.len() as i64 <= max {
        return text.clone();
    }
    let half = ((max - 48) as f64 / 2.0).floor() as i64;
    let mut out = text.slice(0, Some(half));
    out.push_str("\n\n[중간 생략 — 전체 내용은 세션 전사에서 확인]\n\n");
    out.extend(&text.slice(-half, None));
    out
}

/// 답 하나를 질문 대상으로 삼을 때(설명 방식 메뉴로 다시 설명)의 모양. 서버는 이 내용으로 원래 답이 있던 스레드를 찾는다.
pub fn answer_focus(answer: &JsValue) -> (String, String) {
    answer_focus_in(answer, Lang::Ko)
}

/// `answer_focus` 의 빈 제목 대신 글을 `lang` 으로.
pub fn answer_focus_in(answer: &JsValue, lang: Lang) -> (String, String) {
    let label = block_title(&text_of(answer.get("headline")));
    let parts = [answer.get("headline"), answer.get("explain")]
        .into_iter()
        .chain(answer.get("details").as_array().into_iter().flatten())
        .filter(|v| v.truthy())
        .map(|v| to_js_string(v).to_utf8_lossy())
        .collect::<Vec<_>>();
    let label = if label.is_empty() { t(lang, "conv.recent").to_string() } else { label };
    (label, excerpt(&parts.join("\n\n"), FOCUS_MAX as i64))
}

fn thread_of(v: &JsValue) -> JsValue {
    if v.truthy() { v.clone() } else { JsValue::str("") }
}

/// 문답이 이 스레드에 속하는지. "" 는 세션 전체 대화.
pub fn in_thread(row: &JsValue, thread: &JsValue) -> bool {
    thread_of(row.get("thread")) == thread_of(thread)
}

/// 한 스레드에 보이는 문답. 순서는 받은 그대로(시간순).
pub fn thread_rows<'a>(rows: &'a [JsValue], thread: &JsValue) -> Vec<&'a JsValue> {
    rows.iter().filter(|r| in_thread(r, thread)).collect()
}

fn thread_key(v: &JsValue) -> String {
    to_js_string(&thread_of(v)).to_utf8_lossy()
}

/// 세션의 대화 목록. 세션 전체 대화, 사건 카드(받은 순서, 같은 스레드는 처음 카드 하나),
/// 카드가 목록에 없는 저장 스레드(마지막 문답이 최근인 순)다. `answer` 는 그 스레드의 마지막 문답의 답이다.
pub fn conversation_list(rows: &[JsValue], cards: &[JsValue]) -> Vec<JsValue> {
    conversation_list_in(rows, cards, Lang::Ko)
}

/// `conversation_list` 의 화면 글을 `lang` 으로.
pub fn conversation_list_in(rows: &[JsValue], cards: &[JsValue], lang: Lang) -> Vec<JsValue> {
    // ponytail: 스레드 찾기는 선형이다. 한 세션의 스레드가 수백을 넘으면 해시 색인.
    let mut by_thread: Vec<(String, Vec<&JsValue>)> = Vec::new();
    for row in rows {
        let key = thread_key(row.get("thread"));
        match by_thread.iter_mut().find(|(k, _)| *k == key) {
            Some((_, own)) => own.push(row),
            None => by_thread.push((key, vec![row])),
        }
    }
    let activity = |thread: &str| -> [(&'static str, JsValue); 3] {
        let last = by_thread.iter().find(|(k, _)| k == thread).and_then(|(_, own)| own.last().copied());
        let or_null = |v: Option<&JsValue>| v.filter(|v| !v.is_nullish()).cloned().unwrap_or(JsValue::Null);
        [
            ("count", JsValue::Number(by_thread.iter().find(|(k, _)| k == thread).map_or(0, |(_, o)| o.len()) as f64)),
            ("lastTs", or_null(last.map(|r| r.get("ts")))),
            ("answer", or_null(last.map(|r| r.get("answer")))),
        ]
    };
    let entry = |head: Vec<(&'static str, JsValue)>, thread: &str| {
        let mut o = crate::js::JsObject::new();
        for (k, v) in head.into_iter().chain(activity(thread)) {
            o.set(k, v);
        }
        JsValue::Object(o)
    };
    let mut list = vec![entry(
        vec![
            ("kind", JsValue::str("all")),
            ("thread", JsValue::str("")),
            ("focus", JsValue::Null),
            ("card", JsValue::Null),
            ("label", JsValue::str(t(lang, "conv.all"))),
        ],
        "",
    )];
    let mut seen: Vec<String> = vec![String::new()];
    for card in cards {
        let focus = card.get("focus");
        if !card.get("thread").truthy() || !focus.get("text").truthy() || seen.contains(&thread_key(card.get("thread"))) {
            continue;
        }
        seen.push(thread_key(card.get("thread")));
        list.push(entry(
            vec![
                ("kind", JsValue::str("card")),
                ("thread", card.get("thread").clone()),
                ("focus", JsValue::object([("label", focus.get("label").clone()), ("text", focus.get("text").clone())])),
                ("card", card.clone()),
                ("label", focus.get("label").clone()),
            ],
            &thread_key(card.get("thread")),
        ));
    }
    let mut saved: Vec<(String, JsValue, String)> = by_thread
        .iter()
        .filter(|(thread, _)| !seen.contains(thread))
        .map(|(thread, own)| {
            let last = own.last().expect("non-empty group");
            let focus = last.get("focus");
            let focus_label = focus.get("label");
            let focus_js = if focus.get("text").truthy() {
                let label = if focus_label.truthy() { focus_label.clone() } else { JsValue::str(t(lang, "conv.focus")) };
                JsValue::object([("label", label), ("text", focus.get("text").clone())])
            } else {
                JsValue::Null
            };
            let label = if focus_label.truthy() { focus_label.clone() } else { JsValue::str(t(lang, "conv.untitled")) };
            let item = entry(
                vec![
                    ("kind", JsValue::str("saved")),
                    ("thread", JsValue::str(thread)),
                    ("focus", focus_js),
                    ("card", JsValue::Null),
                    ("label", label),
                ],
                thread,
            );
            let last_ts = text_of(item.get("lastTs"));
            (thread.clone(), item, last_ts)
        })
        .collect();
    saved.sort_by(|a, b| locale_compare_root(&b.2, &a.2).then_with(|| locale_compare_root(&a.0, &b.0)));
    list.extend(saved.into_iter().map(|(_, item, _)| item));
    list
}

/// 설명 요청에 같이 보내는 카드 목록. 서버가 준 스레드만, 같은 스레드는 한 번, 제목은 200자, 최근 40개.
pub fn cards_payload(cards: &[JsValue]) -> Vec<JsValue> {
    let mut out: Vec<(String, JsValue)> = Vec::new();
    for card in cards {
        let Some(thread) = card.get("thread").as_str().map(|t| t.to_utf8_lossy()) else { continue };
        let label = text_of(card.get("label"));
        let label = trim(&slice16(trim(&label), 0, Some(LABEL_MAX))).to_string();
        let valid = thread.len() == 16 && thread.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !valid || label.is_empty() || out.iter().any(|(t, _)| *t == thread) {
            continue;
        }
        let item = JsValue::object([("thread", JsValue::str(&thread)), ("label", JsValue::str(&label))]);
        out.push((thread, item));
    }
    let skip = out.len().saturating_sub(CARDS_MAX);
    out.into_iter().skip(skip).map(|(_, item)| item).collect()
}

/// 분야별 설명 깊이의 분야 이름(서버 depth.mjs 의 DOMAINS 와 같은 키).
pub const DOMAINS: [(&str, &str); 7] = [
    ("frontend", "프론트엔드"),
    ("backend", "백엔드"),
    ("server", "서버"),
    ("database", "데이터베이스"),
    ("design", "디자인"),
    ("service", "서비스"),
    ("other", "기타"),
];

/// 바로 질문: 요청문을 입력창에 채우기만 하고 사람이 보내야 설명을 요청한다. `name` 은 터미널 명령 이름(한글, 영문).
pub struct ExplainAction {
    pub label: &'static str,
    pub name: [&'static str; 2],
    pub prompt: &'static str,
    pub difficulty: &'static str,
}

pub const EXPLAIN_ACTIONS: [ExplainAction; 3] = [
    ExplainAction { label: "초등학생도 이해할 수 있는 설명", name: ["쉽게", "simple"], prompt: "초등학생도 이해할 수 있게 쉬운 단어와 친숙한 예시로 설명해줘. 사용자를 어린이로 취급하지 말고 정확한 의미와 중요한 조건은 유지해줘.", difficulty: "EASY" },
    ExplainAction { label: "10초 안에 이해가능하게 설명", name: ["10초", "quick"], prompt: "10초 안에 읽고 핵심을 이해할 수 있도록 중요한 결론과 이유를 2~3개의 짧은 문장으로 설명해줘. 생성 시간을 약속하는 뜻은 아니고, 읽는 분량을 짧게 해줘.", difficulty: "EASY" },
    ExplainAction { label: "앞뒤 맥락이랑 같이 설명", name: ["맥락", "context"], prompt: "이 내용 앞에 무슨 일이 있었고 왜 지금 이 이야기가 나왔는지, 다음 단계와 어떻게 이어지는지 쉬운 말로 설명해줘. 현재 전사로 확인한 사실과 추측을 구분해줘.", difficulty: "EASY" },
];

/// 설명 방식(ADR 0078): 설명이 나오기 전에 고르는 설정. 값은 `EXPLAIN_ACTIONS` 의 영문 이름(simple, quick, context)이다.
pub fn explain_style(id: &str) -> Option<&'static ExplainAction> {
    EXPLAIN_ACTIONS.iter().find(|a| a.name[1] == id)
}

/// 답을 읽은 뒤 덧붙여 묻기(ADR 0078). 방금 답을 바탕으로 같은 스레드에서 묻는다. 설명 방식 설정은 붙이지 않는다.
pub struct FollowupAction {
    /// 행동 id(`action.<id>` 카탈로그 키, `dialogue::action_of`).
    pub id: &'static str,
    pub name: &'static str,
    pub prompt: &'static str,
    pub difficulty: &'static str,
}

pub const FOLLOWUP_ACTIONS: [FollowupAction; 3] = [
    FollowupAction { id: "simpler", name: "더 쉽게", prompt: "방금 설명이 아직 어려워요. 방금 답을 더 쉬운 단어와 친숙한 비유로 다시 설명해줘. 정확한 의미와 중요한 조건은 유지해줘.", difficulty: "EASY" },
    FollowupAction { id: "summarize", name: "요약하기", prompt: "방금 설명을 핵심 결론과 이유만 2~3개의 짧은 문장으로 요약해줘.", difficulty: "EASY" },
    FollowupAction { id: "background", name: "앞뒤 맥락도", prompt: "방금 설명한 내용 앞에 무슨 일이 있었고 왜 이 이야기가 나왔는지, 다음 단계와 어떻게 이어지는지 덧붙여 설명해줘. 현재 전사로 확인한 사실과 추측을 구분해줘.", difficulty: "EASY" },
];

const SOURCE_ROLE: [(&str, &str); 4] = [
    ("user", "source.role.user"),
    ("assistant", "source.role.assistant"),
    ("tool", "source.role.tool"),
    ("system", "source.role.system"),
];

/// `new Date(value)` 의 ms. 글은 ISO 꼴, 숫자는 그대로. 읽지 못하면 None.
pub(crate) fn date_ms(value: &JsValue) -> Option<f64> {
    match value {
        JsValue::Number(n) => Some(n.trunc()).filter(|n| n.abs() <= 8.64e15),
        JsValue::String(s) => date_parse(&s.to_utf8_lossy()),
        _ => None,
    }
}

/// 원문 출처를 사람이 읽는 말로. 예: "에이전트가 쓴 메시지 (9월 26일 오전 11:30)". 서브에이전트면 이름을 앞에 붙인다.
pub fn source_label(entry: &JsValue) -> String {
    source_label_in(entry, Lang::Ko)
}

/// `source_label` 을 `lang` 으로. 저장 인용의 `role`, `agent`, `timestamp` 로 지금 언어 라벨을 다시 그릴 때도 쓴다.
pub fn source_label_in(entry: &JsValue, lang: Lang) -> String {
    let agent = entry.get("agent");
    let role = lookup_t(&SOURCE_ROLE, entry.get("role"), lang).unwrap_or_else(|| t(lang, "source.role.record").to_string());
    let who = if agent.truthy() {
        t_with(lang, "source.subagent", &[("agent", &to_js_string(agent).to_utf8_lossy()), ("role", &role)])
    } else {
        role
    };
    let stamp = entry.get("timestamp");
    match stamp.truthy().then(|| date_ms(stamp)).flatten().and_then(|ms| short_time(lang, ms)) {
        Some(time) => t_with(lang, "source.with_time", &[("who", &who), ("time", &time)]),
        None => who,
    }
}

/// 답 아래 메타 줄: 설명 모드(어디서 정했는지), 요청 모델(어디서 왔는지), 걸린 시간(ADR 0069).
pub fn answer_meta(r: &JsValue) -> String {
    answer_meta_in(r, Lang::Ko)
}

/// `answer_meta` 를 `lang` 으로.
pub fn answer_meta_in(r: &JsValue, lang: Lang) -> String {
    let depth_source = lookup_t(
        &[("question", "meta.depth.question"), ("domain", "meta.depth.domain"), ("profile", "meta.depth.profile")],
        r.get("difficultySource"),
        lang,
    );
    let model = match r.get("model") {
        JsValue::String(m) if r.get("modelSource").as_str().is_some_and(|s| s.eq_str("session")) => {
            t_with(lang, "meta.model.session", &[("model", &m.to_utf8_lossy())])
        }
        JsValue::String(m) => m.to_utf8_lossy(),
        JsValue::Null if r.get("modelSource").as_str().is_some_and(|s| s.eq_str("default")) => {
            t(lang, "meta.model.default_unknown").to_string()
        }
        JsValue::Null => t(lang, "meta.model.default").to_string(),
        _ => String::new(),
    };
    let difficulty = r.get("difficulty");
    let mode = if difficulty.truthy() {
        let d = to_js_string(difficulty).to_utf8_lossy();
        match depth_source.filter(|s| !s.is_empty()) {
            Some(src) => t_with(lang, "meta.mode_source", &[("difficulty", &d), ("source", &src)]),
            None => t_with(lang, "meta.mode", &[("difficulty", &d)]),
        }
    } else {
        String::new()
    };
    let took = match r.get("ms") {
        JsValue::Number(ms) if ms.is_finite() => t_with(lang, "meta.took", &[("seconds", &number_to_string(js_round(ms / 1000.0)))]),
        _ => String::new(),
    };
    let model = if model.is_empty() { model } else { t_with(lang, "meta.model", &[("model", &model)]) };
    [mode, model, took]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(t(lang, "punct.list_sep"))
}

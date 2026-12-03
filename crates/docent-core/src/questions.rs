//! 질문 도구 읽기(계획 §4, `scripts/event-text.mjs` 의 `questionsOf`, `askQuestionLines`).
//! 호스트 모양이 어떻든 `{questions, unrecognized}` 하나로 돌려준다. 로그는 부른 쪽이 한 번만 쓴다.
//!
//! TODO(P2): `Question` 의 글은 UTF-8 `String` 이라 짝 없는 서로게이트가 U+FFFD 로 바뀐다. 전사 바이트는 Node 와 같지만,
//! 라이브 이벤트를 JSON 으로 보낼 때 Node 는 `\ud83d` 를 보낸다. 그 경로가 생기면 이 글들을 `JsStr` 로 바꾼다.
//! 글은 UTF-8 `String` 이다. 짝 없는 서로게이트는 U+FFFD 한 글자로 바뀐다(길이는 같고 UTF-8 출력 바이트도 같다).
use std::sync::LazyLock;

use fancy_regex::{Captures, Regex};

use crate::js::{
    JS_WS_CLASS, JsValue, collapse_whitespace, object_prototype_member, parse, prefix16, stringify,
    to_js_string, trim,
};

type Caps<'t> = Captures<'t, str>;

const QUESTION_MAX: usize = 1500;
const OPTION_DESC_MAX: usize = 400;

#[derive(Debug, Clone, PartialEq)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
}

/// 질문 카드 하나. `recommended` 는 추천 선택지 번호(없으면 -1).
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub header: String,
    pub question: String,
    pub options: Vec<QuestionOption>,
    pub multi: bool,
    pub recommended: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuestionsResult {
    pub questions: Vec<Question>,
    pub unrecognized: bool,
}

/// 호출 줄 아래 같은 source 안에 붙는 들여쓴 질문과 선택지 줄.
pub fn ask_question_lines(questions: &[Question]) -> Vec<String> {
    let mut out = Vec::new();
    for q in questions {
        let head = if q.header.is_empty() {
            String::new()
        } else {
            format!("[{}] ", q.header)
        };
        let multi = if q.multi { " (여러 개 선택)" } else { "" };
        out.push(format!(
            "  질문: {head}{}{multi}",
            prefix16(&q.question, QUESTION_MAX)
        ));
        for (index, o) in q.options.iter().enumerate() {
            let desc = if o.description.is_empty() {
                String::new()
            } else {
                format!(": {}", prefix16(&o.description, OPTION_DESC_MAX))
            };
            let recommended = if i64::try_from(index).is_ok_and(|i| i == q.recommended) {
                " (추천)"
            } else {
                ""
            };
            out.push(format!("    - {}{desc}{recommended}", o.label));
        }
    }
    out
}

// ───────── omp ask 의 HTML 폼 ─────────
// 화면에 그리는 브라우저가 아니므로 정해진 꼴(fieldset/legend, label 안의 input, select, booldeck/card)만 읽는다.
// JS 정규식의 `\s`, `\b`, `/i` 는 각각 JS 공백 부류, ASCII 낱말 경계, ASCII 대소문자 무시로 맞춘다.

/// ASCII 글자마다 `[xX]`. 정규식의 `/i`(JS 비유니코드 모드는 ASCII 밖 글자를 ASCII 와 같게 보지 않는다).
fn ci(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphabetic() {
                format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase())
            } else {
                c.to_string()
            }
        })
        .collect()
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

/// 여는 태그 이름 뒤의 `\b`. 이름의 끝 글자가 낱말 글자라서 다음 글자가 낱말 글자가 아니라는 뜻과 같다.
const BOUNDARY: &str = "(?![A-Za-z0-9_])";

fn ws() -> String {
    format!("[{JS_WS_CLASS}]")
}

/// `<name\b[^>]*>(body)</name\s*>`. `attrs` 면 여는 태그 속 `[^>]*` 도 묶는다.
fn element(name: &str, attrs: bool) -> String {
    let (n, w) = (ci(name), ws());
    let open = if attrs { "([^>]*)" } else { "[^>]*" };
    format!(r"<{n}{BOUNDARY}{open}>([\s\S]*?)<\/{n}{w}*>")
}

/// 뒤돌아보기(`\1`) 없이 같은 이름으로 닫히는 `name` 들 가운데 하나.
fn any_element(names: &[&str]) -> String {
    names
        .iter()
        .map(|n| element(n, false))
        .collect::<Vec<_>>()
        .join("|")
}

const HEADS: [&str; 8] = ["p", "legend", "h1", "h2", "h3", "h4", "h5", "h6"];

static STRIP: LazyLock<Regex> = LazyLock::new(|| {
    let w = ws();
    let alts = ["script", "style", "svg", "pre", "select", "textarea"]
        .iter()
        .map(|n| format!(r"<{0}{BOUNDARY}[\s\S]*?<\/{0}{w}*>", ci(n)))
        .collect::<Vec<_>>();
    regex(&alts.join("|"))
});
static ANGLE: LazyLock<Regex> = LazyLock::new(|| regex("<[^>]*>"));
static ENTITY: LazyLock<Regex> = LazyLock::new(|| regex("&(#[xX][0-9a-fA-F]+|#[0-9]+|[a-zA-Z]+);"));
static HEAD: LazyLock<Regex> = LazyLock::new(|| regex(&any_element(&HEADS)));
static CARD_HEAD: LazyLock<Regex> =
    LazyLock::new(|| regex(&any_element(&["p", "h1", "h2", "h3", "h4", "h5", "h6"])));
static LABEL: LazyLock<Regex> = LazyLock::new(|| regex(&element("label", false)));
static SELECT: LazyLock<Regex> = LazyLock::new(|| regex(&element("select", true)));
static OPTION: LazyLock<Regex> = LazyLock::new(|| regex(&element("option", true)));
static INPUT: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!("<{}{BOUNDARY}[^>]*>", ci("input"))));
static TEXTAREA: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!("<{}{BOUNDARY}", ci("textarea"))));
static BOOLDECK: LazyLock<Regex> = LazyLock::new(|| regex(&element("booldeck", true)));
static CARD: LazyLock<Regex> = LazyLock::new(|| regex(&element("card", false)));
static FIELDSET: LazyLock<Regex> = LazyLock::new(|| regex(&element("fieldset", false)));
static LEGEND: LazyLock<Regex> = LazyLock::new(|| regex(&element("legend", false)));

/// 속성 읽기용 정규식 쌍(값 있는 속성, 깃발 속성). 읽는 속성 이름은 정해져 있다.
static ATTRS: LazyLock<Vec<(&'static str, Regex, Regex)>> = LazyLock::new(|| {
    let w = ws();
    [
        "type", "name", "value", "yes", "no", "checked", "selected", "multiple",
    ]
    .into_iter()
    .map(|name| {
        let n = ci(name);
        let value = regex(&format!(
            r#"{w}{n}{w}*={w}*(?:"([^"]*)"|'([^']*)'|([^{JS_WS_CLASS}>]+))"#
        ));
        let flag = regex(&format!("{w}{n}(?=[{JS_WS_CLASS}>=/]|$)"));
        (name, value, flag)
    })
    .collect()
});

fn attr_re(name: &str) -> &'static (&'static str, Regex, Regex) {
    ATTRS
        .iter()
        .find(|(n, ..)| *n == name)
        .expect("known attribute name")
}

const ENTITY_NAMES: [(&str, &str); 6] = [
    ("amp", "&"),
    ("lt", "<"),
    ("gt", ">"),
    ("quot", "\""),
    ("apos", "'"),
    ("nbsp", " "),
];

/// 엔티티를 푼 글. 숫자 엔티티의 서로게이트 반쪽은 JS 처럼 이어 붙고, 짝이 없을 때만 U+FFFD 가 된다.
fn decode(s: &str) -> String {
    let mut units: Vec<u16> = Vec::with_capacity(s.len());
    let mut cursor = 0;
    for c in ENTITY.captures_iter(s).filter_map(Result::ok) {
        let whole = c.get(0).expect("whole match");
        units.extend(s[cursor..whole.start()].encode_utf16());
        cursor = whole.end();
        let e = &c[1];
        if !e.starts_with('#') {
            let lower = e.to_ascii_lowercase();
            // `ENTITIES[lower] ?? m`: 이름 표는 JS 객체라 상속 멤버(`constructor`)도 걸린다.
            let named = ENTITY_NAMES
                .iter()
                .find(|(k, _)| *k == lower)
                .map(|(_, v)| (*v).to_string())
                .or_else(|| object_prototype_member(&lower));
            units.extend(named.as_deref().unwrap_or(whole.as_str()).encode_utf16());
            continue;
        }
        let code = match e.as_bytes()[1] {
            b'x' | b'X' => u32::from_str_radix(&e[2..], 16).ok(),
            _ => e[1..].parse::<u32>().ok(),
        };
        match code {
            Some(code @ 1..=0xFFFF) => units.push(code as u16),
            Some(code @ 0x1_0000..=0x10_FFFF) => {
                let ch = char::from_u32(code).expect("supplementary plane scalar");
                units.extend(ch.encode_utf16(&mut [0; 2]).iter());
            }
            _ => units.extend(whole.as_str().encode_utf16()),
        }
    }
    units.extend(s[cursor..].encode_utf16());
    String::from_utf16_lossy(&units)
}

/// 태그를 걷어 낸 한 줄 글. 그림과 코드 블록은 질문 글이 아니라 뺀다.
fn plain(html: &str) -> String {
    let stripped = STRIP.replace_all(html, " ");
    let text = ANGLE.replace_all(&stripped, " ");
    collapse_whitespace(&decode(&text))
}

fn attr_of(tag: &str, name: &str) -> Option<String> {
    let c = attr_re(name).1.captures(tag).ok().flatten()?;
    c.iter()
        .skip(1)
        .flatten()
        .next()
        .map(|m| decode(m.as_str()))
}

fn has_flag(tag: &str, name: &str) -> bool {
    attr_re(name).2.is_match(tag).unwrap_or(false)
}

fn first_group<'a>(c: &Caps<'a>) -> &'a str {
    c.iter().skip(1).flatten().next().map_or("", |m| m.as_str())
}

/// pos 앞에서 가장 가까운 문단·제목 글. 선택지 묶음의 물음으로 쓴다.
fn text_before(html: &str, pos: usize) -> Option<String> {
    let mut last = None;
    for c in HEAD.captures_iter(html).filter_map(Result::ok) {
        if c.get(0).expect("whole match").end() > pos {
            break;
        }
        let t = plain(first_group(&c));
        if !t.is_empty() {
            last = Some(t);
        }
    }
    last
}

struct Found {
    pos: usize,
    q: Question,
}

fn card(question: String, options: Vec<QuestionOption>, multi: bool, recommended: i64) -> Question {
    Question {
        header: String::new(),
        question,
        options,
        multi,
        recommended,
    }
}

fn plain_option(label: String) -> QuestionOption {
    QuestionOption {
        label,
        description: String::new(),
    }
}

/// 조각 안의 label 들을 질문으로. `legend` 가 있으면(fieldset 안) 고르는 입력을 legend 하나의 질문으로 묶는다.
fn questions_in(html: &str, base: usize, legend: Option<&str>) -> Vec<Found> {
    struct Group {
        key: String,
        pos: usize,
        q: Question,
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut out = Vec::new();
    for m in LABEL.captures_iter(html).filter_map(Result::ok) {
        let index = m.get(0).expect("whole match").start();
        let inner = &m[1];
        let pos = base + index;
        if let Some(select) = SELECT.captures(inner).ok().flatten() {
            let options: Vec<(String, bool)> = OPTION
                .captures_iter(&select[2])
                .filter_map(Result::ok)
                .map(|o| {
                    let label = Some(plain(&o[2]))
                        .filter(|l| !l.is_empty())
                        .or_else(|| attr_of(&o[0], "value"))
                        .unwrap_or_default();
                    (label, has_flag(&o[1], "selected"))
                })
                .collect();
            let question = Some(plain(inner))
                .filter(|q| !q.is_empty())
                .or_else(|| legend.filter(|l| !l.is_empty()).map(String::from))
                .or_else(|| text_before(html, index))
                .unwrap_or_default();
            let recommended = options
                .iter()
                .position(|(_, selected)| *selected)
                .map_or(-1, |i| i as i64);
            out.push(Found {
                pos,
                q: card(
                    question,
                    options.into_iter().map(|(l, _)| plain_option(l)).collect(),
                    has_flag(&select[1], "multiple"),
                    recommended,
                ),
            });
            continue;
        }
        let input = INPUT.find(inner).ok().flatten().map(|m| m.as_str());
        let kind = input
            .and_then(|i| attr_of(i, "type"))
            .map(|t| t.to_lowercase())
            .unwrap_or_else(|| {
                if TEXTAREA.is_match(inner).unwrap_or(false) {
                    "textarea".into()
                } else {
                    "text".into()
                }
            });
        let label = plain(inner);
        if kind == "radio" || kind == "checkbox" {
            let input = input.expect("radio/checkbox come from an input tag");
            let key = if legend.is_some() {
                String::new()
            } else {
                attr_of(input, "name").unwrap_or_default()
            };
            let at = match groups.iter().position(|g| g.key == key) {
                Some(at) => at,
                None => {
                    let question = legend
                        .filter(|l| !l.is_empty())
                        .map(String::from)
                        .or_else(|| text_before(html, index))
                        .or_else(|| attr_of(input, "name").filter(|n| !n.is_empty()))
                        .unwrap_or_default();
                    groups.push(Group {
                        key,
                        pos,
                        q: card(question, vec![], false, -1),
                    });
                    groups.len() - 1
                }
            };
            let g = &mut groups[at].q;
            if kind == "checkbox" {
                g.multi = true;
            }
            if has_flag(input, "checked") && g.recommended < 0 {
                g.recommended = g.options.len() as i64;
            }
            g.options.push(plain_option(label));
        } else if !label.is_empty() {
            out.push(Found {
                pos,
                q: card(label, vec![], false, -1),
            });
        }
    }
    out.extend(groups.into_iter().map(|g| Found { pos: g.pos, q: g.q }));
    out
}

/// 일치한 자리를 같은 바이트 길이의 공백으로 지운 글. 위치가 어긋나지 않는다.
fn blank_matches(text: &str, re: &Regex, mut each: impl FnMut(&Caps<'_>)) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for c in re.captures_iter(text).filter_map(Result::ok) {
        let whole = c.get(0).expect("whole match");
        each(&c);
        out.push_str(&text[cursor..whole.start()]);
        out.push_str(&" ".repeat(whole.range().len()));
        cursor = whole.end();
    }
    out.push_str(&text[cursor..]);
    out
}

/// omp ask 의 HTML 폼에서 질문들을 뽑는다. 읽을 꼴이 하나도 없으면 폼 글 전체를 선택지 없는 질문 하나로 돌려 무엇을 물었는지는 남긴다.
fn form_questions(html: &str) -> Vec<Question> {
    if trim(html).is_empty() {
        return vec![];
    }
    let mut found: Vec<Found> = Vec::new();
    let rest = blank_matches(html, &BOOLDECK, |c| {
        let offset = c.get(0).expect("whole match").start();
        let yes = attr_of(&c[1], "yes")
            .filter(|y| !y.is_empty())
            .unwrap_or_else(|| "예".into());
        let no = attr_of(&c[1], "no")
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "아니오".into());
        for deck_card in CARD.captures_iter(&c[2]).filter_map(Result::ok) {
            let head = CARD_HEAD.captures(&deck_card[1]).ok().flatten();
            let question = plain(head.as_ref().map_or(&deck_card[1], first_group));
            if !question.is_empty() {
                let pos = offset + deck_card.get(0).expect("whole match").start();
                found.push(Found {
                    pos,
                    q: card(
                        question,
                        vec![plain_option(yes.clone()), plain_option(no.clone())],
                        false,
                        -1,
                    ),
                });
            }
        }
    });
    let rest = blank_matches(&rest, &FIELDSET, |c| {
        let offset = c.get(0).expect("whole match").start();
        let legend = match LEGEND.captures(&c[1]).ok().flatten() {
            Some(l) => plain(&l[1]),
            None => text_before(html, offset).unwrap_or_default(),
        };
        found.extend(questions_in(&c[1], offset, Some(&legend)));
    });
    found.extend(questions_in(&rest, 0, None));
    found.sort_by_key(|f| f.pos);
    let questions: Vec<Question> = found
        .into_iter()
        .map(|Found { mut q, .. }| {
            q.question = prefix16(&q.question, QUESTION_MAX);
            q
        })
        .filter(|q| !q.question.is_empty() || !q.options.is_empty())
        .collect();
    if !questions.is_empty() {
        return questions;
    }
    let whole = prefix16(&plain(html), QUESTION_MAX);
    if whole.is_empty() {
        vec![]
    } else {
        vec![card(whole, vec![], false, -1)]
    }
}

// ───────── 질문 도구 읽기 (호스트 공통) ─────────

/// 호스트별 질문 도구 이름. pi 는 omp 와 같은 어댑터를 쓴다.
fn question_tools(host: &str) -> &'static [&'static str] {
    match host {
        "omp" | "pi" => &["ask"],
        "claude" => &["AskUserQuestion"],
        "codex" => &["request_user_input", "request_user_input_async"],
        "gemini" => &["ask_user"],
        "antigravity" => &["ask_question"],
        _ => &[],
    }
}

/// host 의 질문 도구 이름인가.
pub fn is_question_tool(host: &str, tool: &str) -> bool {
    question_tools(host).contains(&tool)
}

/// 질문 글을 담는 키, 앞이 먼저. Codex 는 title 이 물음이다.
fn text_keys(host: &str) -> &'static [&'static str] {
    match host {
        "codex" => &["title", "question"],
        "antigravity" => &["question", "Question", "text"],
        _ => &["question"],
    }
}

fn option_of(raw: &JsValue) -> Option<QuestionOption> {
    match raw {
        JsValue::String(s) => Some(plain_option(s.to_utf8_lossy())),
        JsValue::Object(_) => {
            let label = raw.get("label").or(raw.get("title")).or(raw.get("text"));
            let label = if label.is_nullish() {
                String::new()
            } else {
                to_js_string(label).to_utf8_lossy()
            };
            let description = raw
                .get("description")
                .as_str()
                .map(|d| d.to_utf8_lossy())
                .unwrap_or_default();
            Some(QuestionOption { label, description })
        }
        _ => None,
    }
}

/// 질문 하나를 카드로. 질문이 아니면 None.
fn normalize_question(host: &str, q: &JsValue) -> Option<Question> {
    let bare;
    let q = match q {
        JsValue::String(_) => {
            bare = JsValue::object([("question", q.clone())]);
            &bare
        }
        JsValue::Object(_) => q,
        _ => return None,
    };
    let raw_options = q.get("options").as_array().map_or(&[][..], Vec::as_slice);
    let mut options = Vec::new();
    let mut slot: Vec<Option<usize>> = Vec::with_capacity(raw_options.len()); // 원래 선택지 번호 → 읽은 뒤 번호
    for raw in raw_options {
        match option_of(raw).filter(|o| host != "antigravity" || !o.label.is_empty()) {
            Some(o) => {
                slot.push(Some(options.len()));
                options.push(o);
            }
            None => slot.push(None),
        }
    }
    let mut question = text_keys(host)
        .iter()
        .find_map(|k| q.get(k).as_str().filter(|s| !s.trim().is_empty()))
        .map(|s| s.to_utf8_lossy());
    if question.is_none() && host == "antigravity" {
        question = Some(
            if options.is_empty() {
                "질문"
            } else {
                "선택해 주세요"
            }
            .into(),
        );
    }
    let question = question.unwrap_or_default();
    if question.is_empty() && options.is_empty() {
        return None;
    }
    let multi = ["multi", "multiSelect", "is_multi_select"]
        .iter()
        .any(|k| matches!(q.get(k), JsValue::Bool(true)));
    let recommended = match q.get("recommended") {
        JsValue::Number(n)
            if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0 && *n >= 0.0 =>
        {
            slot.get(*n as usize)
                .copied()
                .flatten()
                .map_or(-1, |i| i as i64)
        }
        _ => -1,
    };
    Some(Question {
        header: q
            .get("header")
            .as_str()
            .map(|h| h.to_utf8_lossy())
            .unwrap_or_default(),
        question,
        options,
        multi,
        recommended,
    })
}

/// 인자 전체를 한 줄 글로. 문자열은 그대로, 객체는 JSON. 빈 객체와 빈 값은 빈 글.
fn arg_text(args: &JsValue) -> String {
    match args {
        JsValue::String(s) => collapse_whitespace(&s.to_utf8_lossy()),
        JsValue::Undefined | JsValue::Null => String::new(),
        JsValue::Object(o) if o.is_empty() => String::new(),
        other => stringify(other).unwrap_or_default(),
    }
}

/// 질문 도구 호출 하나에서 질문 카드들을 읽는다. 순수 함수.
/// `args` 는 객체이거나 JSON 문자열이다. 읽는 순서: questions 배열, omp/pi 의 html 폼, 둘 다 아니면 인자 글 전체를 선택지 없는 질문 하나로.
/// `unrecognized` 는 질문 도구 이름인데 정해진 모양을 못 읽었거나(대체 카드 생성 포함) 질문이 비었다는 뜻이다.
/// 질문 도구가 아닌 이름이면 `{questions: [], unrecognized: false}`.
pub fn questions_of(host: &str, tool: &str, args: &JsValue) -> QuestionsResult {
    if !is_question_tool(host, tool) {
        return QuestionsResult {
            questions: vec![],
            unrecognized: false,
        };
    }
    let parsed = args
        .as_str()
        .map(|s| parse(&s.to_utf8_lossy()).unwrap_or(JsValue::Null));
    let value = parsed.as_ref().unwrap_or(args);
    let obj = matches!(value, JsValue::Object(_)).then_some(value);
    let mut questions = Vec::new();
    let mut asked = false; // 읽을 수 있는 모양을 만났다(내용이 비었어도)
    if let Some(list) = obj.and_then(|o| o.get("questions").as_array()) {
        asked = list.is_empty();
        questions = list
            .iter()
            .filter_map(|q| normalize_question(host, q))
            .collect();
    } else if let (true, Some(html)) = (
        host == "omp" || host == "pi",
        obj.and_then(|o| o.get("html").as_str()),
    ) {
        questions = form_questions(&html.to_utf8_lossy());
    }
    let mut fallback = false;
    if questions.is_empty() && !asked {
        fallback = true;
        let whole = prefix16(&arg_text(obj.unwrap_or(args)), QUESTION_MAX);
        if !whole.is_empty() {
            questions = vec![card(whole, vec![], false, -1)];
        }
    }
    let unrecognized = fallback || questions.is_empty();
    QuestionsResult {
        questions,
        unrecognized,
    }
}

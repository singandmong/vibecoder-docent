//! 답과 카드를 텔레그램 HTML 메시지로 바꾸는 순수 변환(`app/telegram-format.mjs`, ADR 0076).
//! 텔레그램 HTML 은 이스케이프가 & < > 세 글자뿐이고, 한 메시지는 4096자(UTF-16) 이하다. 길이는 모두 UTF-16 단위로 센다.
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::conversations::{block_title, date_ms, split_sentences, summary_sentences};
use crate::i18n::{Lang, t, t_with, tn};
use crate::js::{JS_WS_CLASS, JsValue, collapse_whitespace, local_fields, trim, trim_end, utf16_len};
use crate::session_view::{agent_label, host_label_in, lookup_t, session_place_in, split_title, text_of};
use crate::slots::{Answer, parse_answer};

const KIND: [(&str, &str); 5] =
    [("question", "tg.kind.question"), ("result", "tg.kind.result"), ("plan", "tg.kind.plan"), ("secret", "tg.kind.secret"), ("delete", "tg.kind.delete")];
pub const MAX_DEFAULT: usize = 3800;
/// 카드 알림의 요약 한 줄 길이. 넘으면 "…" 로 줄인다.
const LINE_MAX: usize = 90;
/// 질문 카드의 선택지 최대 개수.
const OPTIONS_MAX: usize = 3;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

/// JS `.`(줄 끝 문자 밖의 아무 글자).
const DOT: &str = r"[^\n\r\u{2028}\u{2029}]";

fn status_emoji(status: Option<&str>) -> &'static str {
    match status {
        Some("done") => "✅",
        Some("running") => "⏳",
        Some("blocked") => "⛔",
        _ => "",
    }
}

pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

// ---- 글줄 안쪽 변환 ----

static INLINE: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"\[([^\]\n]+)\]\(([^){JS_WS_CLASS}]+)\)|\*\*({DOT}+?)\*\*|__({DOT}+?)__"
    ))
});
static CODE_SPLIT: LazyLock<Regex> = LazyLock::new(|| regex(r"`+[^`\n]*?`+"));
static CODE_WHOLE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(`+)([^`\n]*?)\1$"));

fn link_html(label: &str, url: &str) -> String {
    let https = url.len() > 8 && url.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"));
    if !https {
        return escape_html(label);
    }
    format!("<a href=\"{}\">{}</a>", escape_html(url).replace('"', "&quot;"), escape_html(label))
}

fn plain_inline(text: &str, bold: bool) -> String {
    let mut out = String::new();
    let mut last = 0;
    for caps in INLINE.captures_iter(text).flatten() {
        let whole = caps.get(0).expect("match");
        out.push_str(&escape_html(&text[last..whole.start()]));
        last = whole.end();
        if let (Some(label), Some(url)) = (caps.get(1), caps.get(2)) {
            out.push_str(&link_html(label.as_str(), url.as_str()));
        } else {
            let inner = plain_inline(caps.get(3).or(caps.get(4)).map_or("", |m| m.as_str()), false);
            if bold {
                out.push_str(&format!("<b>{inner}</b>"));
            } else {
                out.push_str(&inner);
            }
        }
    }
    out.push_str(&escape_html(&text[last..]));
    out
}

/// 인라인 코드, 링크, 굵게를 바꾸고 나머지는 이스케이프한다. bold=false 면 굵게 표시를 글자만 남긴다.
fn inline(text: &str, bold: bool) -> String {
    let mut out = String::new();
    let mut last = 0;
    for m in CODE_SPLIT.find_iter(text).flatten() {
        out.push_str(&plain_inline(&text[last..m.start()], bold));
        match CODE_WHOLE.captures(m.as_str()).ok().flatten() {
            Some(code) => out.push_str(&format!("<code>{}</code>", escape_html(&code[2]))),
            None => out.push_str(&escape_html(m.as_str())),
        }
        last = m.end();
    }
    out.push_str(&plain_inline(&text[last..], bold));
    out
}

// ---- 줄 묶음(블록) 나누기 ----

static FENCE_OPEN: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^[ \t]*(`{3,}|~{3,})[ \t]*([A-Za-z0-9_+#.-]*)[^\n]*$"));
static FENCE_CLOSE: LazyLock<Regex> = LazyLock::new(|| regex(r"^[ \t]*(`{3,}|~{3,})[ \t]*$"));
static TABLE_LINE: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^[{JS_WS_CLASS}]*\|")));
static QUOTE_LINE: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^[{JS_WS_CLASS}]*>")));
static QUOTE_LEAD: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^(?:[{ws}]*>[ \t]?)+", ws = JS_WS_CLASS)));
static HEADING: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^[{ws}]{{0,3}}#{{1,6}}[{ws}]+({DOT}*?)[{ws}]*#*[{ws}]*$",
        ws = JS_WS_CLASS
    ))
});

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Code,
    Table,
    Heading,
    Quote,
    Head,
    Source,
    Para,
}

#[derive(Clone, Debug)]
struct Block {
    kind: Kind,
    lines: Vec<String>,
    /// 앞 블록과의 사이 구분(빈 줄이 있었으면 문단 경계).
    sep: &'static str,
    lang: String,
    emoji: &'static str,
}

impl Block {
    fn new(kind: Kind, lines: Vec<String>) -> Self {
        Block { kind, lines, sep: "\n\n", lang: String::new(), emoji: "" }
    }
}

/// 마크다운을 블록으로 나눈다.
fn parse_blocks(text: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut gap = "\n\n"; // 첫 블록 앞은 쓰이지 않는다.
    let mut current: Option<usize> = None;
    let lines: Vec<&str> = text.split('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if trim(line).is_empty() {
            gap = "\n\n";
            current = None;
            continue;
        }
        let mut push = |mut block: Block, blocks: &mut Vec<Block>| {
            block.sep = gap;
            blocks.push(block);
            gap = "\n";
            blocks.len() - 1
        };
        if let Some(open) = FENCE_OPEN.captures(line).ok().flatten() {
            let (marker, size) = (open[1].as_bytes()[0], open[1].len());
            let mut body = Vec::new();
            while i < lines.len() {
                let close = FENCE_CLOSE.captures(lines[i]).ok().flatten();
                if close.is_some_and(|c| c[1].as_bytes()[0] == marker && c[1].len() >= size) {
                    break;
                }
                body.push(lines[i].to_string());
                i += 1;
            }
            i += 1; // for 문의 `i++`: 닫는 줄(또는 끝 너머)로 넘어간다.
            let mut block = Block::new(Kind::Code, body);
            block.lang = open[2].to_string();
            push(block, &mut blocks);
            current = None;
            continue;
        }
        if TABLE_LINE.is_match(line).unwrap_or(false) {
            match current.filter(|&c| blocks[c].kind == Kind::Table) {
                Some(c) => blocks[c].lines.push(line.to_string()),
                None => current = Some(push(Block::new(Kind::Table, vec![line.to_string()]), &mut blocks)),
            }
            continue;
        }
        if QUOTE_LINE.is_match(line).unwrap_or(false) {
            let stripped = QUOTE_LEAD.replace(line, "").into_owned();
            match current.filter(|&c| blocks[c].kind == Kind::Quote) {
                Some(c) => blocks[c].lines.push(stripped),
                None => current = Some(push(Block::new(Kind::Quote, vec![stripped]), &mut blocks)),
            }
            continue;
        }
        if let Some(h) = HEADING.captures(line).ok().flatten() {
            push(Block::new(Kind::Heading, vec![h[1].to_string()]), &mut blocks);
            current = None;
            continue;
        }
        match current.filter(|&c| blocks[c].kind == Kind::Para) {
            Some(c) => blocks[c].lines.push(line.to_string()),
            None => current = Some(push(Block::new(Kind::Para, vec![line.to_string()]), &mut blocks)),
        }
    }
    blocks
}

/// 블록 하나를 HTML 로. 항상 여닫는 태그가 맞는다. `plain_quote` 는 접힌 인용 안이라 인용을 평문 "> " 로 둔다.
fn render_block(block: &Block, plain_quote: bool) -> String {
    let lines = &block.lines;
    match block.kind {
        Kind::Code => {
            let body = escape_html(&lines.join("\n"));
            if block.lang.is_empty() {
                format!("<pre>{body}</pre>")
            } else {
                format!("<pre><code class=\"language-{}\">{body}</code></pre>", block.lang)
            }
        }
        Kind::Table => format!("<pre>{}</pre>", escape_html(&lines.join("\n"))),
        Kind::Heading => lines.iter().map(|l| format!("<b>{}</b>", inline(l, false))).collect::<Vec<_>>().join("\n"),
        Kind::Quote if plain_quote => {
            lines.iter().map(|l| format!("&gt; {}", inline(l, true))).collect::<Vec<_>>().join("\n")
        }
        Kind::Quote => format!(
            "<blockquote>{}</blockquote>",
            lines.iter().map(|l| inline(l, true)).collect::<Vec<_>>().join("\n")
        ),
        Kind::Head => {
            let joined = lines.join(" ");
            let title = trim(&joined);
            if title.is_empty() {
                return block.emoji.to_string();
            }
            let lead = if block.emoji.is_empty() { String::new() } else { format!("{} ", block.emoji) };
            format!("{lead}<b>{}</b>", inline(title, false))
        }
        Kind::Source => format!("<blockquote expandable>{}</blockquote>", escape_html(&lines.join("\n"))),
        Kind::Para => lines.iter().map(|l| inline(l, true)).collect::<Vec<_>>().join("\n"),
    }
}

/// 블록을 budget 이하 조각들로. 줄 수가 많으면 반으로, 한 줄이면 글자 수로 나눈다. 조각마다 태그가 닫힌다.
fn pieces(block: &Block, budget: usize, plain_quote: bool) -> Vec<String> {
    let html = render_block(block, plain_quote);
    if utf16_len(&html) <= budget {
        return vec![html];
    }
    let halves: [Vec<String>; 2] = if block.lines.len() > 1 {
        let mid = block.lines.len().div_ceil(2);
        [block.lines[..mid].to_vec(), block.lines[mid..].to_vec()]
    } else {
        let chars: Vec<char> = block.lines.first().map_or("", String::as_str).chars().collect();
        if chars.len() < 2 {
            return vec![html];
        }
        let mid = chars.len().div_ceil(2);
        [vec![chars[..mid].iter().collect()], vec![chars[mid..].iter().collect()]]
    };
    halves
        .into_iter()
        .flat_map(|lines| pieces(&Block { lines, ..block.clone() }, budget, plain_quote))
        .collect()
}

/// 블록들을 budget 이하 조각으로 펼친다. 이어진 조각은 같은 블록에서 나왔으면 줄바꿈 한 번으로 잇는다.
fn units(blocks: &[Block], budget: usize, plain_quote: bool) -> Vec<(String, &'static str)> {
    blocks
        .iter()
        .flat_map(|b| {
            pieces(b, budget, plain_quote)
                .into_iter()
                .enumerate()
                .map(|(i, html)| (html, if i > 0 { "\n" } else { b.sep }))
        })
        .collect()
}

/// 단위들을 budget 이하 문자열로 묶는다. 단위가 이미 budget 이하이므로 문단 경계에서만 나뉜다.
fn pack(list: Vec<(String, &'static str)>, budget: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0;
    for (html, sep) in list {
        let len = utf16_len(&html);
        if cur.is_empty() {
            cur = html;
            cur_len = len;
        } else if cur_len + sep.len() + len <= budget {
            cur.push_str(sep);
            cur.push_str(&html);
            cur_len += sep.len() + len;
        } else {
            out.push(std::mem::replace(&mut cur, html));
            cur_len = len;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn wrap_expandable(body: &str, title: &str) -> String {
    let title = if title.is_empty() { String::new() } else { format!("{title}\n") };
    format!("<blockquote expandable>{title}{body}</blockquote>")
}

// ---- 내보내기 ----

/// 모델 답 원문을 텔레그램 HTML 메시지 배열로 바꾼다. 조각마다 <b>, <pre>, <blockquote> 가 닫혀 있고 길이는 max 이하다.
pub fn answer_messages(raw: &str, max: usize) -> Vec<String> {
    answer_messages_in(raw, max, Lang::Ko)
}

/// `answer_messages` 의 자세히 제목을 `lang` 으로. 답의 표식은 언어와 상관없이 읽는다.
pub fn answer_messages_in(raw: &str, max: usize, lang: Lang) -> Vec<String> {
    let detail_title = t(lang, "tg.detail");
    let answer = parse_answer(raw);
    let mut main_blocks = Vec::new();
    if !answer.headline.is_empty() || answer.status.is_some() {
        let mut head = Block::new(Kind::Head, vec![answer.headline.clone()]);
        head.emoji = status_emoji(answer.status);
        main_blocks.push(head);
    }
    let mut explain = parse_blocks(&answer.explain);
    if let Some(first) = explain.first_mut() {
        first.sep = "\n\n";
    }
    main_blocks.extend(explain);
    let mut messages = pack(units(&main_blocks, max, false), max);

    let detail_blocks: Vec<Block> = answer
        .details
        .iter()
        .flat_map(|section| {
            let mut blocks = parse_blocks(section);
            if let Some(first) = blocks.first_mut() {
                first.sep = "\n\n";
            }
            blocks
        })
        .collect();
    if !detail_blocks.is_empty() {
        let overhead = utf16_len(&wrap_expandable("", detail_title));
        let budget = max.saturating_sub(overhead).max(1);
        let mut chunks: Vec<String> = pack(units(&detail_blocks, budget, true), budget)
            .iter()
            .enumerate()
            .map(|(i, body)| wrap_expandable(body, if i > 0 { "" } else { detail_title }))
            .collect();
        if let Some(last) = messages.last_mut()
            && utf16_len(last) + 2 + utf16_len(&chunks[0]) <= max
        {
            let first = chunks.remove(0);
            *last = format!("{last}\n\n{first}");
        }
        messages.extend(chunks);
    }
    messages
}

fn clip_line(text: &str) -> String {
    let chars: Vec<char> = collapse_whitespace(text).chars().collect();
    if chars.len() > LINE_MAX {
        let head: String = chars[..LINE_MAX - 1].iter().collect();
        format!("{}…", trim_end(&head))
    } else {
        chars.into_iter().collect()
    }
}

static PLAIN_STATUS: LazyLock<Regex> = LazyLock::new(|| regex(&format!("^[✅⏳⛔][{JS_WS_CLASS}]*")));
static PLAIN_LINK: LazyLock<Regex> = LazyLock::new(|| regex(r"\[([^\]]*)\]\([^)]*\)"));
static PLAIN_STRONG: LazyLock<Regex> = LazyLock::new(|| regex(r"\*\*|__|`"));

/// 카드 원문 한 줄을 평문으로. 제목 표시, 인용, 목록, 굵게, 인라인 코드, 링크 표시를 벗긴다.
fn plain_line(line: &str) -> String {
    let lead = crate::conversations::strip_lead(line);
    let status = PLAIN_STATUS.replace(&lead, "");
    let linked = PLAIN_LINK.replace_all(&status, "$1");
    trim(&PLAIN_STRONG.replace_all(&linked, "")).to_string()
}

static FENCE_LINE: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^[{JS_WS_CLASS}]*(?:`{{3,}}|~{{3,}})")));
static OPTIONS_TITLE: LazyLock<Regex> = LazyLock::new(|| regex(&format!("^선택지[{JS_WS_CLASS}]*[:：]?$")));

/// text 에서 요약에 쓸 수 있는 줄(평문). 빈 줄, 코드 울타리와 그 안쪽, 표 줄, "선택지:" 제목은 건너뛴다.
fn meaningful_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fence = false;
    for raw in text.split('\n') {
        if FENCE_LINE.is_match(raw).unwrap_or(false) {
            fence = !fence;
            continue;
        }
        if fence || TABLE_LINE.is_match(raw).unwrap_or(false) {
            continue;
        }
        let line = plain_line(raw);
        if !line.is_empty() && !OPTIONS_TITLE.is_match(&line).unwrap_or(false) {
            out.push(line);
        }
    }
    out
}

/// 질문 대상 본문과 선택지의 경계(app/dialogue.mjs 의 focusOfEvent 가 만든다).
static OPTIONS_MARK: LazyLock<Regex> = LazyLock::new(|| regex("(?:^|\n)선택지:\n"));
static OPTION_DASH: LazyLock<Regex> = LazyLock::new(|| regex(&format!("[{JS_WS_CLASS}]*—[{JS_WS_CLASS}]*")));
static OPTION_COLON: LazyLock<Regex> = LazyLock::new(|| regex(&format!("^:[{JS_WS_CLASS}]*")));
static BULLET: LazyLock<Regex> = LazyLock::new(|| regex(&format!("^[-*+•][{JS_WS_CLASS}]+")));
static QUESTION_GAP: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?<=[.!?。？])[{JS_WS_CLASS}]+")));

/// 선택지 한 글. 마크다운 표시를 벗기고, 빈 레이블 뒤에 남는 줄표와 모든 엠 대시를 정리한다.
fn option_text(text: &str) -> String {
    let dashed = OPTION_DASH.replace_all(&plain_line(text), ": ").into_owned();
    let unlead = OPTION_COLON.replace(&dashed, "").into_owned();
    collapse_whitespace(&unlead)
}

/// 선택지 한 줄(최대 LINE_MAX). 설명 앞의 엠 대시는 쌍점으로 보인다. 원문과 스레드 키는 바꾸지 않는다.
fn option_line(line: &str, suffix: &str) -> String {
    let chars: Vec<char> = format!("- {}", option_text(line)).chars().collect();
    let room = LINE_MAX as i64 - suffix.chars().count() as i64;
    let body = if chars.len() as i64 > room {
        let head: String = chars[..(room - 1).max(0) as usize].iter().collect();
        format!("{}…", trim_end(&head))
    } else {
        chars.into_iter().collect()
    };
    format!("{body}{suffix}")
}

/// 선택지 블록을 선택지별 글로 나눈다. 줄머리 "- " 같은 목록 표시가 있으면 그 줄만 새 선택지이고,
/// 설명이 줄바꿈된 줄은 앞 선택지에 이어 붙인다. 목록 표시가 없으면 줄마다 선택지다.
fn option_groups(block: &str) -> Vec<String> {
    let lines: Vec<&str> = block.split('\n').map(trim).filter(|l| !l.is_empty()).collect();
    let is_bullet = |l: &str| BULLET.is_match(l).unwrap_or(false);
    if !lines.iter().any(|l| is_bullet(l)) {
        return lines.into_iter().map(str::to_string).collect();
    }
    let mut groups: Vec<String> = Vec::new();
    for line in lines {
        match groups.last_mut() {
            Some(last) if !is_bullet(line) => {
                last.push(' ');
                last.push_str(line);
            }
            _ => groups.push(line.to_string()),
        }
    }
    groups
}

/// 모델 호출 없이 카드 focus 에서 뽑는 요약.
/// 질문(`sub` 가 question)이고 선택지가 있으면 물음 문장 한 줄과 선택지 최대 3개("외 N개"), 최대 4줄이다.
/// 그 밖에는 제목(label)과 text 에서 label 과 다른 첫 의미 있는 줄의 첫 문장이다.
pub fn focus_summary(focus: &JsValue, sub: &JsValue) -> Vec<String> {
    focus_summary_in(focus, sub, Lang::Ko)
}

/// `focus_summary` 의 "외 N개" 를 `lang` 으로.
pub fn focus_summary_in(focus: &JsValue, sub: &JsValue, lang: Lang) -> Vec<String> {
    let label = clip_line(&plain_line(&text_of(focus.get("label"))));
    let text = text_of(focus.get("text"));
    let mark = if sub.as_str().is_some_and(|s| s.eq_str("question")) {
        OPTIONS_MARK.find_iter(&text).flatten().last().map(|m| (m.start(), m.end()))
    } else {
        None
    };
    if let Some((start, end)) = mark {
        let options: Vec<String> =
            option_groups(&text[end..]).iter().map(|o| option_text(o)).filter(|o| !o.is_empty()).collect();
        if !options.is_empty() {
            let sentences: Vec<String> = meaningful_lines(&text[..start])
                .iter()
                .flat_map(|l| split_sentences(l, &QUESTION_GAP))
                .collect();
            let question = clip_line(
                sentences.iter().find(|s| s.ends_with(['?', '？'])).map_or(label.as_str(), String::as_str),
            );
            let rest = options.len().saturating_sub(OPTIONS_MAX);
            let shown = options.iter().take(OPTIONS_MAX).enumerate().map(|(i, line)| {
                let suffix = if rest > 0 && i == OPTIONS_MAX - 1 { format!(" {}", tn(lang, "tg.options_more", rest as u64, &[])) } else { String::new() };
                option_line(line, &suffix)
            });
            return std::iter::once(question).chain(shown).filter(|l| !l.is_empty()).collect();
        }
    }
    // 알림의 둘째 줄은 카드를 가르는 시각이다.
    if sub.as_str().is_some_and(|s| s.eq_str("secret") || s.eq_str("delete")) {
        return vec![label];
    }
    let bare = label.strip_suffix('…').unwrap_or(&label);
    let next = meaningful_lines(&text)
        .into_iter()
        .find(|line| *line != label && !(!bare.is_empty() && bare != label && line.starts_with(bare)));
    let sentence = match next {
        Some(next) => {
            let first = summary_sentences(&next, 1);
            if first.is_empty() { next } else { first }
        }
        None => String::new(),
    };
    let tail = if sentence == label { String::new() } else { clip_line(&sentence) };
    [label.clone(), tail].into_iter().filter(|l| !l.is_empty()).collect()
}

/// 답 하나에서 카드에 쓰는 두 줄. 결론(headline 의 제목)과 설명의 첫 문장이다.
/// headline 과 explain 이 없으면 `raw` 를 읽어 나눈다. `answer` 는 `{headline?, explain?, raw?}`.
pub fn answer_summary(answer: &JsValue) -> Vec<String> {
    let (headline, explain) = if answer.get("headline").truthy() || answer.get("explain").truthy() {
        (text_of(answer.get("headline")), text_of(answer.get("explain")))
    } else {
        let Answer { headline, explain, .. } = parse_answer(&text_of(answer.get("raw")));
        (headline, explain)
    };
    let conclusion = match block_title(&headline) {
        t if t.is_empty() => block_title(&explain),
        t => t,
    };
    let sentence = summary_sentences(&explain, 1);
    let second = if !sentence.is_empty() && sentence != conclusion { clip_line(&sentence) } else { String::new() };
    [clip_line(&conclusion), second].into_iter().filter(|l| !l.is_empty()).collect()
}

/// 카드 시각(이 컴퓨터 시간의 HH:MM). 읽을 수 없으면 빈 글.
fn clock_of(value: &JsValue) -> String {
    match date_ms(value).and_then(local_fields) {
        Some((_, _, _, h, m)) => format!("{h:02}:{m:02}"),
        None => String::new(),
    }
}

/// 카드 알림 본문(ADR 0085). 1줄 세션명(굵게), 2줄 기기 / 구동환경 / 프로젝트 / 브랜치, 3줄 종류와 시각, 이어 요약 최대 4줄.
/// 세션 정보가 없으면 있는 줄만 그린다. `lines` 가 있으면(답이 도착한 뒤) 요약 자리에 그 두 줄을 쓰고 1~3줄은 같다.
/// `card` 는 `{sub?, focus?, ts?, at?}`, `session` 은 `{title?, host?, provider?, repo?, branch?}`.
/// `show_host` 는 다른 컴퓨터가 있을 때만 참이다. 0.x 골든과 같은 모양이고, 봇은 `card_text_with` 를 쓴다.
pub fn card_text(card: &JsValue, lines: Option<&[String]>, session: &JsValue, show_host: bool) -> String {
    let lang = Lang::Ko;
    let has_place = session.get("provider").truthy()
        || session.get("repo").truthy()
        || session.get("branch").truthy()
        || (show_host && *session.get("host") != JsValue::Undefined);
    let place = if has_place { session_place_in(session, show_host, lang).join(" / ") } else { String::new() };
    let title = clip_line(&text_of(session.get("title")));
    compose_card(card, lines, if title.is_empty() { String::new() } else { format!("<b>{}</b>", escape_html(&title)) }, &place, lang, false)
}

/// 카드 머리에 보일 항목(ADR 0099). 텔레그램 `/설정` 의 카드 설정에서 켜고 끈다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardHead {
    /// 세션 이름(굵은 첫 줄).
    pub title: bool,
    /// 세션 이름 앞의 코드(`GW`, `T19R2`). 켜면 이름 뒤 작은 표식(`<code>`)으로 보인다.
    pub code: bool,
    /// 채널: 기기, 구동환경, Herdr 작업 공간.
    pub channel: bool,
    /// 프로젝트: 레포(없으면 폴더 이름)와 작업 폴더.
    pub project: bool,
    pub branch: bool,
}

impl Default for CardHead {
    fn default() -> Self {
        Self { title: true, code: true, channel: true, project: true, branch: true }
    }
}

impl CardHead {
    /// 저장 이름과 설정 화면 순서.
    pub const FIELDS: [&'static str; 5] = ["title", "code", "channel", "project", "branch"];

    pub fn field_mut(&mut self, name: &str) -> Option<&mut bool> {
        match name {
            "title" => Some(&mut self.title),
            "code" => Some(&mut self.code),
            "channel" => Some(&mut self.channel),
            "project" => Some(&mut self.project),
            "branch" => Some(&mut self.branch),
            _ => None,
        }
    }
}

/// 이름표 달린 세션 정보 줄 조각. `host` 가 없는 세션(서버를 켠 컴퓨터)의 기기는 `host_label_in`(정해 둔 컴퓨터 이름)이다.
/// `session` 은 `{host?, provider?, herdr?: {label?}, repo?, project?, worktree?, branch?}`.
pub fn card_place(session: &JsValue, head: CardHead, lang: Lang) -> Vec<String> {
    // 느슨한 JSON 이라 글이 아닌 값(객체 등)은 빈 글로 본다.
    let field = |v: &JsValue| v.as_str().map(|s| s.to_utf8_lossy()).unwrap_or_default();
    let mut parts = Vec::new();
    let provider = field(session.get("provider"));
    let herdr = field(session.get("herdr").get("label"));
    // 세션 정보가 없는 카드(재시작 전에 만든 옛 버튼)에는 채널을 지어내지 않는다.
    if head.channel && (!provider.is_empty() || !herdr.is_empty() || session.get("host").as_str().is_some()) {
        let host = host_label_in(&field(session.get("host")), lang);
        let agent = if provider.is_empty() { String::new() } else { agent_label(&JsValue::str(&provider)) };
        let channel = [host, agent, herdr].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
        parts.push(t_with(lang, "tg.head.channel", &[("value", &channel)]));
    }
    if head.project {
        let repo = field(session.get("repo"));
        let name = if repo.is_empty() { field(session.get("project")) } else { repo };
        let worktree = field(session.get("worktree"));
        let value = if !worktree.is_empty() && worktree != name && !name.is_empty() { format!("{name} ({worktree})") } else { name };
        if !value.is_empty() {
            parts.push(t_with(lang, "tg.head.project", &[("value", &value)]));
        }
    }
    let branch = field(session.get("branch"));
    if head.branch && !branch.is_empty() {
        parts.push(t_with(lang, "tg.head.branch", &[("value", &branch)]));
    }
    parts
}

/// 봇의 카드 알림 본문(ADR 0101). 첫 줄은 굵은 세션 이름과 그 뒤 작은 코드 표식, 이어 이름표 달린 세션 정보 줄과 종류, 시각.
/// 요약(설명)은 콜아웃(`<blockquote>`)에 담아 머리와 나눠 보인다. 머리는 `head` 가 고른 항목만 그린다.
pub fn card_text_with(card: &JsValue, lines: Option<&[String]>, session: &JsValue, head: CardHead, lang: Lang) -> String {
    let split = split_title(&text_of(session.get("title")));
    let name = clip_line(&split.title);
    let mut title = if head.title && !name.is_empty() { format!("<b>{}</b>", escape_html(&name)) } else { String::new() };
    if let Some(code) = split.code.filter(|_| head.code) {
        title = [title, format!("<code>{}</code>", escape_html(&code))].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
    }
    compose_card(card, lines, title, &card_place(session, head, lang).join(" / "), lang, true)
}

/// `title` 은 이미 HTML 로 만든 첫 줄이다. `quote` 면 요약을 콜아웃(`<blockquote>`)에 담는다.
fn compose_card(card: &JsValue, lines: Option<&[String]>, title: String, place: &str, lang: Lang, quote: bool) -> String {
    let summary: Vec<String> = match lines {
        Some(lines) => lines.iter().take(2).cloned().collect(),
        None => focus_summary_in(card.get("focus"), card.get("sub"), lang).into_iter().take(4).collect(),
    };
    let place = clip_line(place);
    let sub = card.get("sub");
    let kind_word = if sub.is_nullish() { None } else { lookup_t(&KIND, sub, lang) };
    let stamp = card.get("ts").or(card.get("at"));
    let kind = [kind_word.unwrap_or_else(|| t(lang, "tg.kind.new").to_string()), clock_of(stamp)]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let summary = summary.iter().map(|l| escape_html(&clip_line(l))).collect::<Vec<_>>().join("\n");
    let summary = if quote && !summary.is_empty() { format!("<blockquote>{summary}</blockquote>") } else { summary };
    [title, escape_html(&place), kind, summary].into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

/// 원문 보기용. 원문을 접힌 인용에 그대로 담고 max 이하 조각으로 나눈다.
pub fn source_text(text: &str, max: usize) -> Vec<String> {
    if trim(text).is_empty() {
        return vec![];
    }
    let overhead = utf16_len(&wrap_expandable("", ""));
    let budget = max.saturating_sub(overhead).max(1) + overhead;
    let block = Block::new(Kind::Source, text.split('\n').map(str::to_string).collect());
    pieces(&block, budget, false)
}

#[cfg(test)]
mod card_place_tests {
    use super::*;

    fn session(json: &str) -> JsValue {
        crate::js::parse(json).unwrap()
    }

    #[test]
    fn card_place_labels_parts_and_follows_the_head_settings() {
        // 서버가 정한 컴퓨터 이름이 host 없는 세션의 기기 이름이다.
        crate::session_view::set_local_host("my-mini");
        let worker = session(r#"{"host":null,"provider":"omp","repo":"KISSMARK","worktree":"win-c19r2","branch":"main"}"#);
        let head = CardHead::default();
        assert_eq!(card_place(&worker, head, Lang::Ko), ["채널 my-mini OMP", "프로젝트 KISSMARK (win-c19r2)", "브랜치 main"]);
        // 레포가 없으면 폴더 이름, 다른 컴퓨터는 그 이름, 작업 폴더가 레포와 같으면 한 번만.
        let peer = session(r#"{"host":"book","provider":"claude","project":"tmp","worktree":"tmp"}"#);
        assert_eq!(card_place(&peer, head, Lang::Ko), ["채널 book Claude Code", "프로젝트 tmp"]);
        let off = CardHead { channel: false, branch: false, ..head };
        assert_eq!(card_place(&worker, off, Lang::Ko), ["프로젝트 KISSMARK (win-c19r2)"]);
        // 세션 정보가 없는 옛 카드에는 채널을 붙이지 않는다.
        assert!(card_place(&session("{}"), head, Lang::Ko).is_empty());
    }
}

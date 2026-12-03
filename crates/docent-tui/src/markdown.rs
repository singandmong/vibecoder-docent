//! 터미널 Markdown (0.x `app/terminal-markdown.mjs`: pi-tui `Markdown` + `cjkFriendlyEmphasis`). comrak 으로 파싱해(`cjk_friendly_emphasis`)
//! 문서 트리를 직접 걸으며 줄을 만든다. 모양은 pi-tui 와 같은 구조(제목, 목록, 인용 막대, 코드 울타리, 표 테두리)를 따르되 계약은 두 가지다:
//! 강조 구간(굵게, 기울임, 취소선)에 드는 글자는 웹 파이프라인과 같고, 줄은 SGR 말고 제어 문자를 담지 않는다.
//! 0.x 와 달라진 점: 줄 접기는 ANSI 상태를 따라가지 않고 글 조각(`Seg`)을 직접 접는다(줄마다 스스로 SGR 을 닫는다),
//! 링크 주소 색은 `muted`(0.x 는 `#0082b3`, `theme.rs` 에 그 역할이 없다), 수식(`$..$`)과 OSC 8 링크는 다루지 않는다.
use std::cell::RefCell;
use std::collections::VecDeque;

use comrak::nodes::{AstNode, ListType, NodeValue};
use comrak::{Arena, Options, parse_document};

use crate::text::{is_ws, terminal_safe_text};
use crate::theme::Theme;
use crate::width::{grapheme_width, graphemes, visible_width};

const DEFAULT_CACHE_SIZE: usize = 8;
const PADDING_X: usize = 1;
/// 표 칸에서 한 낱말이 차지할 수 있는 최소 폭의 상한(pi-tui `maxUnbrokenWordWidth`).
const MAX_UNBROKEN_WORD: usize = 30;

#[derive(Clone, Default, PartialEq)]
struct Style {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    /// `Theme::span` 의 색 역할.
    role: Option<&'static str>,
}

#[derive(Clone)]
struct Seg {
    text: String,
    style: Style,
}

type Line = Vec<Seg>;

fn seg(text: impl Into<String>, style: &Style) -> Seg {
    Seg { text: text.into(), style: style.clone() }
}

fn plain(text: impl Into<String>) -> Seg {
    seg(text, &Style::default())
}

fn colored(text: impl Into<String>, role: &'static str) -> Seg {
    seg(text, &Style { role: Some(role), ..Style::default() })
}

fn line_width(line: &Line) -> usize {
    line.iter().map(|s| visible_width(&s.text)).sum()
}

/// 글 조각들을 `width` 칸으로 접는다. 낱말(공백으로 나뉨)은 통째로 옮기고 한 줄보다 긴 낱말만 글자 단위로 자른다.
/// 접히는 자리의 공백은 버리고, 줄 머리 공백과 `\n`(소프트·하드 줄바꿈)은 그대로 둔다.
fn wrap_segs(segs: &[Seg], width: usize) -> Vec<Line> {
    let width = width.max(1);
    let mut logical: Vec<Vec<(usize, &str)>> = vec![Vec::new()];
    for (i, s) in segs.iter().enumerate() {
        for (k, piece) in s.text.split('\n').enumerate() {
            if k > 0 {
                logical.push(Vec::new());
            }
            logical.last_mut().expect("줄이 하나는 있다").extend(graphemes(piece).into_iter().map(|g| (i, g)));
        }
    }
    let is_space = |g: &str| g.chars().all(is_ws);
    let widths = |cells: &[(usize, &str)]| cells.iter().map(|(_, g)| grapheme_width(g)).sum::<usize>();
    let mut out = Vec::new();
    for cells in &logical {
        let mut lines: Vec<Vec<(usize, &str)>> = vec![Vec::new()];
        let mut used = 0;
        let mut i = 0;
        while i < cells.len() && is_space(cells[i].1) && used + grapheme_width(cells[i].1) <= width {
            used += grapheme_width(cells[i].1);
            lines[0].push(cells[i]);
            i += 1;
        }
        while i < cells.len() {
            let spaces_from = i;
            while i < cells.len() && is_space(cells[i].1) {
                i += 1;
            }
            let word_from = i;
            while i < cells.len() && !is_space(cells[i].1) {
                i += 1;
            }
            let (spaces, word) = (&cells[spaces_from..word_from], &cells[word_from..i]);
            if word.is_empty() {
                break; // 줄 끝 공백은 버린다
            }
            if used > 0 && used + widths(spaces) + widths(word) <= width {
                let line = lines.last_mut().expect("줄이 하나는 있다");
                line.extend_from_slice(spaces);
                line.extend_from_slice(word);
                used += widths(spaces) + widths(word);
                continue;
            }
            if used > 0 {
                lines.push(Vec::new());
                used = 0;
            }
            for cell in word {
                let w = grapheme_width(cell.1);
                if used + w > width && used > 0 {
                    lines.push(Vec::new());
                    used = 0;
                }
                lines.last_mut().expect("줄이 하나는 있다").push(*cell);
                used += w;
            }
        }
        for cells in lines {
            let mut line: Line = Vec::new();
            let mut last = usize::MAX;
            for (i, g) in cells {
                match line.last_mut() {
                    Some(tail) if last == i => tail.text.push_str(g),
                    _ => line.push(Seg { text: g.to_string(), style: segs[i].style.clone() }),
                }
                last = i;
            }
            out.push(line);
        }
    }
    out
}

fn plain_text<'a>(node: &'a AstNode<'a>) -> String {
    let mut out = String::new();
    for d in node.descendants() {
        match &d.data.borrow().value {
            NodeValue::Text(t) => out.push_str(t),
            NodeValue::Code(c) => out.push_str(&c.literal),
            NodeValue::SoftBreak | NodeValue::LineBreak => out.push('\n'),
            _ => {}
        }
    }
    out
}

fn source_gap<'a>(cur: &'a AstNode<'a>, next: &'a AstNode<'a>) -> bool {
    cur.data.borrow().sourcepos.end.line + 1 < next.data.borrow().sourcepos.start.line
}

/// 블록 사이에 빈 줄을 둘지. 목록 뒤, 문단 바로 뒤의 목록은 원문에 빈 줄이 있었을 때만(pi-tui 의 space 토큰).
fn blank_after<'a>(cur: &'a AstNode<'a>, next: &'a AstNode<'a>) -> bool {
    let is_list = |n: &'a AstNode<'a>| matches!(n.data.borrow().value, NodeValue::List(_));
    match cur.data.borrow().value {
        NodeValue::List(_) => source_gap(cur, next),
        NodeValue::Paragraph if is_list(next) => source_gap(cur, next),
        _ => true,
    }
}

/// 문서 트리를 글 조각 줄로 바꾼다(색은 `emit` 이 입힌다).
struct Renderer;

impl Renderer {
    fn heading_style(&self, level: u8) -> Style {
        Style { bold: true, underline: level == 1, role: Some("title"), ..Style::default() }
    }

    /// 인라인 노드들을 글 조각으로 모은다. `style` 은 바깥 스타일이다.
    fn inline<'a>(&self, node: &'a AstNode<'a>, style: &Style, out: &mut Vec<Seg>) {
        for child in node.children() {
            let value = child.data.borrow().value.clone();
            match value {
                NodeValue::Text(t) => out.push(seg(t.to_string(), style)),
                NodeValue::Code(c) => out.push(seg(c.literal, &Style { role: Some("success"), ..style.clone() })),
                NodeValue::Emph(_) => self.inline(child, &Style { italic: true, ..style.clone() }, out),
                NodeValue::Strong(_) => self.inline(child, &Style { bold: true, ..style.clone() }, out),
                NodeValue::Strikethrough(_) => self.inline(child, &Style { strike: true, ..style.clone() }, out),
                NodeValue::Link(link) => {
                    self.inline(child, &Style { underline: true, role: Some("title"), ..style.clone() }, out);
                    let text = plain_text(child);
                    let url = link.url.as_str();
                    if text != url && text != url.strip_prefix("mailto:").unwrap_or(url) {
                        out.push(seg(format!(" ({url})"), &Style { role: Some("muted"), ..style.clone() }));
                    }
                }
                NodeValue::SoftBreak | NodeValue::LineBreak => out.push(seg("\n", style)),
                NodeValue::HtmlInline(h) => out.push(seg(h, style)),
                _ => self.inline(child, style, out),
            }
        }
    }

    fn inline_lines<'a>(&self, node: &'a AstNode<'a>, style: &Style, width: usize) -> Vec<Line> {
        let mut segs = Vec::new();
        self.inline(node, style, &mut segs);
        wrap_segs(&segs, width)
    }

    fn blocks<'a>(&self, parent: &'a AstNode<'a>, width: usize, spaced: bool) -> Vec<Line> {
        let kids: Vec<&'a AstNode<'a>> = parent.children().collect();
        let mut out = Vec::new();
        for (i, kid) in kids.iter().enumerate() {
            out.extend(self.block(kid, width));
            if spaced && i + 1 < kids.len() && blank_after(kid, kids[i + 1]) {
                out.push(Vec::new());
            }
        }
        out
    }

    fn block<'a>(&self, node: &'a AstNode<'a>, width: usize) -> Vec<Line> {
        let value = node.data.borrow().value.clone();
        match value {
            NodeValue::Paragraph => self.inline_lines(node, &Style::default(), width),
            NodeValue::Heading(h) => {
                let style = self.heading_style(h.level);
                let mut segs = Vec::new();
                if h.level >= 3 {
                    segs.push(seg(format!("{} ", "#".repeat(usize::from(h.level))), &style));
                }
                self.inline(node, &style, &mut segs);
                wrap_segs(&segs, width)
            }
            NodeValue::CodeBlock(code) => {
                let mut lines = vec![vec![colored(format!("```{}", code.info.split_whitespace().next().unwrap_or("")), "border")]];
                let body = code.literal.strip_suffix('\n').unwrap_or(&code.literal);
                if !code.literal.is_empty() {
                    for text in body.split('\n') {
                        lines.extend(wrap_segs(&[plain("  "), colored(text, "muted")], width));
                    }
                }
                lines.push(vec![colored("```", "border")]);
                lines
            }
            NodeValue::BlockQuote => {
                let mut inner = self.blocks(node, width.saturating_sub(2).max(1), true);
                while inner.last().is_some_and(Vec::is_empty) {
                    inner.pop();
                }
                inner
                    .into_iter()
                    .map(|line| {
                        let mut out = vec![colored("│ ", "border")];
                        out.extend(line.into_iter().map(|mut s| {
                            s.style.italic = true;
                            s.style.role = s.style.role.or(Some("muted"));
                            s
                        }));
                        out
                    })
                    .collect()
            }
            NodeValue::List(_) => self.list(node, 0, width),
            NodeValue::Table(_) => self.table(node, width),
            NodeValue::ThematicBreak(_) => vec![vec![colored("─".repeat(width.min(80)), "border")]],
            NodeValue::HtmlBlock(h) => wrap_segs(&[plain(h.literal.trim())], width),
            _ => wrap_segs(&[plain(plain_text(node))], width),
        }
    }

    fn list<'a>(&self, node: &'a AstNode<'a>, depth: usize, width: usize) -> Vec<Line> {
        let NodeValue::List(list) = node.data.borrow().value.clone() else { return Vec::new() };
        let indent = " ".repeat(4 * depth);
        let items: Vec<&'a AstNode<'a>> = node.children().collect();
        let mut out = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let task = match &item.data.borrow().value {
                NodeValue::TaskItem(t) => Some(t.symbol.is_some()),
                _ => None,
            };
            let bullet = if list.list_type == ListType::Ordered { format!("{}. ", list.start + i) } else { "- ".to_string() };
            let marker = format!("{bullet}{}", task.map_or(String::new(), |done| format!("[{}] ", if done { "x" } else { " " })));
            let continuation = " ".repeat(indent.len() + visible_width(&marker));
            let item_width = width.saturating_sub(indent.len() + visible_width(&marker)).max(1);
            let mut first = true;
            for child in item.children() {
                if matches!(child.data.borrow().value, NodeValue::List(_)) {
                    out.extend(self.list(child, depth + 1, width));
                    first = false;
                    continue;
                }
                for line in self.block(child, item_width) {
                    let prefix = if first { vec![plain(indent.clone()), colored(marker.clone(), "title")] } else { vec![plain(continuation.clone())] };
                    out.push(prefix.into_iter().chain(line).collect());
                    first = false;
                }
            }
            if first {
                out.push(vec![plain(indent.clone()), colored(marker, "title")]);
            }
            if !list.tight && i + 1 < items.len() {
                out.push(Vec::new());
            }
        }
        out
    }

    fn table<'a>(&self, node: &'a AstNode<'a>, width: usize) -> Vec<Line> {
        let mut rows: Vec<(bool, Vec<Vec<Seg>>)> = Vec::new();
        for row in node.children() {
            let header = matches!(&row.data.borrow().value, NodeValue::TableRow(r) if r.header);
            let cells = row
                .children()
                .map(|cell| {
                    let mut segs = Vec::new();
                    self.inline(cell, &Style { bold: header, ..Style::default() }, &mut segs);
                    segs
                })
                .collect();
            rows.push((header, cells));
        }
        let cols = rows.first().map_or(0, |(_, cells)| cells.len());
        if cols == 0 {
            return Vec::new();
        }
        let text_of = |cell: &Vec<Seg>| cell.iter().map(|s| s.text.replace('\n', " ")).collect::<String>();
        let overhead = 3 * cols + 1;
        let available = width.saturating_sub(overhead);
        // 너무 좁아 안정된 표를 못 그리면 칸 글을 ` | ` 로 이은 줄로 돌린다.
        let fallback = |rows: &[(bool, Vec<Vec<Seg>>)]| {
            let joined: Vec<Seg> = rows.iter().enumerate().flat_map(|(i, (_, cells))| [plain(if i > 0 { "\n" } else { "" }), plain(cells.iter().map(&text_of).collect::<Vec<_>>().join(" | "))]).collect();
            wrap_segs(&joined, width)
        };
        if available < cols {
            return fallback(&rows);
        }
        let mut natural = vec![0; cols];
        let mut floor = vec![1; cols]; // 가장 넓은 글자 하나는 칸에 들어가야 한다
        let mut min_word = vec![1; cols];
        for (_, cells) in &rows {
            for (i, cell) in cells.iter().enumerate().take(cols) {
                let text = text_of(cell);
                natural[i] = natural[i].max(visible_width(&text));
                floor[i] = floor[i].max(graphemes(&text).into_iter().map(grapheme_width).max().unwrap_or(1));
                let longest = text.split(is_ws).filter(|w| !w.is_empty()).map(visible_width).max().unwrap_or(0).min(MAX_UNBROKEN_WORD);
                min_word[i] = min_word[i].max(longest.max(1));
            }
        }
        if available < floor.iter().sum() {
            return fallback(&rows);
        }
        for (m, f) in min_word.iter_mut().zip(&floor) {
            *m = (*m).max(*f);
        }
        let mut min_cols = min_word.clone();
        if min_cols.iter().sum::<usize>() > available {
            min_cols = floor.clone();
            let remaining = available - floor.iter().sum::<usize>();
            let total_weight: usize = min_word.iter().zip(&floor).map(|(w, f)| w - f).sum();
            let growth: Vec<usize> = min_word.iter().zip(&floor).map(|(w, f)| if total_weight > 0 { (w - f) * remaining / total_weight } else { 0 }).collect();
            for (m, g) in min_cols.iter_mut().zip(&growth) {
                *m += g;
            }
            let mut leftover = remaining - growth.iter().sum::<usize>();
            for m in min_cols.iter_mut() {
                if leftover == 0 {
                    break;
                }
                *m += 1;
                leftover -= 1;
            }
        }
        let min_total: usize = min_cols.iter().sum();
        let columns: Vec<usize> = if natural.iter().sum::<usize>() + overhead <= width {
            natural.iter().zip(&min_cols).map(|(n, m)| *n.max(m)).collect()
        } else {
            let potential: usize = natural.iter().zip(&min_cols).map(|(n, m)| n.saturating_sub(*m)).sum();
            let extra = available.saturating_sub(min_total);
            let mut columns: Vec<usize> = natural.iter().zip(&min_cols).map(|(n, m)| m + if potential > 0 { n.saturating_sub(*m) * extra / potential } else { 0 }).collect();
            let mut remaining = available.saturating_sub(columns.iter().sum());
            while remaining > 0 {
                let mut grew = false;
                for (c, n) in columns.iter_mut().zip(&natural) {
                    if remaining > 0 && *c < *n {
                        *c += 1;
                        remaining -= 1;
                        grew = true;
                    }
                }
                if !grew {
                    break;
                }
            }
            columns
        };
        let border = |left: &str, mid: &str, right: &str| vec![plain(format!("{left}─{}─{right}", columns.iter().map(|w| "─".repeat(*w)).collect::<Vec<_>>().join(&format!("─{mid}─"))))];
        let separator = border("├", "┼", "┤");
        let mut out = vec![border("┌", "┬", "┐")];
        for (r, (_, cells)) in rows.iter().enumerate() {
            let wrapped: Vec<Vec<Line>> = (0..cols).map(|i| wrap_segs(cells.get(i).map_or(&[][..], |c| c.as_slice()), columns[i])).collect();
            for k in 0..wrapped.iter().map(Vec::len).max().unwrap_or(1) {
                let mut line: Line = vec![plain("│ ")];
                for (i, cell_lines) in wrapped.iter().enumerate() {
                    let cell = cell_lines.get(k).cloned().unwrap_or_default();
                    let pad = columns[i].saturating_sub(line_width(&cell));
                    line.extend(cell);
                    line.push(plain(" ".repeat(pad)));
                    line.push(plain(if i + 1 < cols { " │ " } else { " │" }));
                }
                out.push(line);
            }
            if r == 0 || r + 1 < rows.len() {
                out.push(separator.clone());
            }
        }
        out.push(border("└", "┴", "┘"));
        out
    }
}

/// 한 조각의 터미널 글자열: 굵게·기울임·밑줄·취소선 SGR 을 열고, 색 역할을 입히고, 거꾸로 닫는다. 색을 못 쓰면 글자만.
fn emit(theme: &Theme, seg: &Seg) -> String {
    let body = match seg.style.role {
        Some(role) => theme.span(role, &seg.text),
        None => seg.text.clone(),
    };
    if !theme.enabled() {
        return body;
    }
    let (mut on, mut off) = (String::new(), String::new());
    for (set, open, close) in [(seg.style.bold, "1", "22"), (seg.style.italic, "3", "23"), (seg.style.underline, "4", "24"), (seg.style.strike, "9", "29")] {
        if set {
            on.push_str(&format!("\x1b[{open}m"));
            off.insert_str(0, &format!("\x1b[{close}m"));
        }
    }
    format!("{on}{body}{off}")
}

/// 렌더러가 만든 SGR(`ESC [ ... m`)만 남기고 OSC, 다른 CSI, 남은 제어 문자와 U+FEFF 를 지운다(0.x `sanitizeRenderedLine`).
fn sanitize_rendered_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < line.len() {
        if bytes[i] == 0x1b {
            let sgr = line[i..].strip_prefix("\x1b[").and_then(|rest| {
                let end = rest.find(|c: char| !matches!(c, '0'..='9' | ';'))?;
                (rest.as_bytes()[end] == b'm').then_some(end + 3)
            });
            if let Some(len) = sgr {
                out.push_str(&line[i..i + len]);
                i += len;
            } else {
                i += 1;
            }
            continue;
        }
        let c = line[i..].chars().next().expect("글자 경계");
        i += c.len_utf8();
        if !matches!(c, '\u{0}'..='\u{1a}' | '\u{1c}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{feff}') {
            out.push(c);
        }
    }
    out
}

fn options() -> Options<'static> {
    let mut options = Options::default();
    options.extension.strikethrough = true;
    options.extension.table = true;
    options.extension.autolink = true;
    options.extension.tasklist = true;
    options.extension.cjk_friendly_emphasis = true;
    options
}

/// ((정리한 글, 폭), 그린 줄).
type CacheEntry = ((String, usize), Vec<String>);

/// 신뢰하는 ANSI Markdown 줄. 좌우 여백 1, 줄은 `width` 칸으로 채운다. 빈 입력은 줄이 없다.
/// 글은 `terminal_safe_text` 로 정리한 뒤 파싱하고, 출력은 SGR 만 남긴다. 같은 (글, 폭)은 다시 그리지 않는다(기본 8개, 먼저 들어온 것부터 버림).
pub struct Markdown {
    theme: Theme,
    cache_size: usize,
    cache: RefCell<VecDeque<CacheEntry>>,
}

impl Markdown {
    pub fn new(theme: Theme) -> Self {
        Self::with_cache_size(theme, DEFAULT_CACHE_SIZE)
    }

    pub fn with_cache_size(theme: Theme, cache_size: usize) -> Self {
        Self { theme, cache_size: cache_size.max(1), cache: RefCell::new(VecDeque::new()) }
    }

    pub fn render(&self, text: &str, width: usize) -> Vec<String> {
        let columns = width.max(1);
        let source = terminal_safe_text(text);
        if source.trim_matches(is_ws).is_empty() {
            return Vec::new();
        }
        let key = (source, columns);
        if let Some((_, rows)) = self.cache.borrow().iter().find(|(k, _)| *k == key) {
            return rows.clone();
        }
        let rows = self.render_uncached(&key.0, columns);
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= self.cache_size {
            cache.pop_front();
        }
        cache.push_back((key, rows.clone()));
        rows
    }

    fn render_uncached(&self, source: &str, width: usize) -> Vec<String> {
        let arena = Arena::new();
        let root = parse_document(&arena, &source.replace('\t', "   "), &options());
        let content_width = width.saturating_sub(2 * PADDING_X).max(1);
        Renderer
            .blocks(root, content_width, true)
            .iter()
            .map(|line| {
                let body: String = line.iter().map(|s| emit(&self.theme, s)).collect();
                let margins = format!("{}{body}{}", " ".repeat(PADDING_X), " ".repeat(PADDING_X));
                let pad = width.saturating_sub(visible_width(&margins));
                sanitize_rendered_line(&format!("{margins}{}", " ".repeat(pad)))
            })
            .collect()
    }
}

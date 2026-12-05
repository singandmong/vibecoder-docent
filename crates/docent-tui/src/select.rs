//! 터미널 선택창 (0.x `app/terminal-select.mjs`, ADR 0068). OMP 의 /resume, 모델 선택창처럼 위에 검색창, 가운데 목록, 아래에 도움말을 둔다.
//! 상태 없는 함수만 둔다: 거르기, 스크롤 시작점, 한 화면 그리기. 항목의 뜻과 실행은 화면 본체가 안다.
use std::collections::HashMap;

use crate::text::{is_ws, terminal_safe_text};
use crate::theme::Theme;
use crate::width::{graphemes, truncate_to_width, visible_width};

/// 항목을 그릴 때 알려 주는 값: 목록 폭과 이름 칸 폭.
#[derive(Debug, Clone, Copy)]
pub struct RowContext {
    pub width: usize,
    pub column: usize,
}

pub type RowsFn = Box<dyn Fn(bool, &RowContext) -> Vec<String>>;
pub type PreviewFn = Box<dyn Fn(usize, usize) -> Vec<String>>;

#[derive(Default)]
pub struct SelectItem {
    /// 이름. 검색에서 가장 먼저 본다.
    pub label: String,
    /// 검색에만 쓰는 글(폴더, 브랜치 같은 것).
    pub search: Option<String>,
    /// 이름 옆 흐린 설명. 검색에도 쓴다.
    pub description: Option<String>,
    /// 이름 앞 흐린 분류.
    pub tag: Option<String>,
    /// 지금 쓰는 항목이면 체크 표시.
    pub current: bool,
    /// 직접 그리는 항목(여러 줄).
    pub rows: Option<RowsFn>,
    /// 검색해도 늘 맨 위에 남는 항목(저장 같은 동작).
    pub pinned: bool,
    /// 미리 보기에 쓸 줄 수. 없으면 목록 영역의 절반. 고르는 항목이 바뀌어도 목록이 들썩이지 않게 항목 종류마다 같게 둔다.
    pub preview_height: Option<usize>,
    /// 고른 항목의 미리 보기 줄 `(폭, 줄 수)`.
    pub preview: Option<PreviewFn>,
}

/// 공백으로 나눈 낱말이 모두 들어간 항목만 남긴다. 이름에 든 낱말, 이름 앞에서 시작하는 낱말이 있는 항목을 먼저 두고
/// 같은 점수는 받은 순서를 지킨다. 고정 항목은 늘 맨 앞이다.
pub fn filter_items<'a>(items: &'a [SelectItem], query: &str) -> Vec<&'a SelectItem> {
    let lowered = query.to_lowercase();
    let terms: Vec<&str> = lowered.split(is_ws).filter(|term| !term.is_empty()).collect();
    if terms.is_empty() {
        return items.iter().collect();
    }
    let mut ranked: Vec<(i64, usize, &SelectItem)> = Vec::new();
    'items: for (order, item) in items.iter().enumerate() {
        if item.pinned {
            ranked.push((-1_000_000_000, order, item));
            continue;
        }
        let label = item.label.to_lowercase();
        let haystack = format!("{label} {} {} {}", item.search.as_deref().unwrap_or(""), item.description.as_deref().unwrap_or(""), item.tag.as_deref().unwrap_or("")).to_lowercase();
        let mut score = 0;
        for term in &terms {
            match label.find(term) {
                Some(0) => {}
                Some(_) => score += 1,
                None if haystack.contains(term) => score += 3,
                None => continue 'items,
            }
        }
        ranked.push((score, order, item));
    }
    ranked.sort_by_key(|&(score, order, _)| (score, order));
    ranked.into_iter().map(|(_, _, item)| item).collect()
}

/// 항목마다 줄 수가 다른 목록에서 고른 항목이 보이는 첫 항목 순번을 정한다. 이미 보이면 그대로 두어 스크롤이 튀지 않는다.
pub fn scroll_start(mut height_of: impl FnMut(usize) -> usize, count: usize, index: usize, start: usize, lines: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let target = index.min(count - 1);
    let mut first = start.min(target);
    let mut used: usize = (first..=target).map(&mut height_of).sum();
    while first < target && used > lines {
        used -= height_of(first);
        first += 1;
    }
    let mut tail = 0;
    let mut i = first;
    while i < count && tail <= lines {
        tail += height_of(i);
        i += 1;
    }
    while first > 0 && tail + height_of(first - 1) <= lines {
        first -= 1;
        tail += height_of(first);
    }
    first
}

/// 입력 글에 커서 칸을 그린다. 색을 쓸 수 있으면 반전 칸, 아니면 막대 글자. `parts` 는 글자 배열이고 이미 안전한 글이어야 한다.
pub fn with_caret<S: AsRef<str>>(theme: &Theme, parts: &[S], index: usize) -> String {
    let join = |slice: &[S]| slice.iter().map(AsRef::as_ref).collect::<String>();
    let before = join(&parts[..index.min(parts.len())]);
    let at = parts.get(index).map(AsRef::as_ref);
    let after = join(parts.get(index + 1..).unwrap_or(&[]));
    if !theme.enabled() {
        return format!("{before}▏{}{after}", at.unwrap_or(""));
    }
    format!("{before}\x1b[7m{}\x1b[27m{after}", at.unwrap_or(" "))
}

fn squeeze_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if is_ws(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

fn tag_width(item: &SelectItem) -> usize {
    item.tag.as_deref().map_or(0, |tag| visible_width(tag) + 1)
}

/// 이름 · 설명 한 줄짜리 기본 항목 모양. `→` 가 고른 항목이고 설명은 맞춘 칸에서 시작한다.
pub fn default_rows(theme: &Theme, item: &SelectItem, selected: bool, ctx: &RowContext) -> Vec<String> {
    let (width, column) = (ctx.width as i64, ctx.column as i64);
    let mark = if item.current { theme.span("success", " ✓") } else { "  ".to_string() };
    let tag = item.tag.as_deref().map_or_else(String::new, |tag| theme.span("dim", &format!("{tag} ")));
    let tag_width = tag_width(item) as i64;
    let label_room = column.min(width - 8).max(4) as usize;
    let label = truncate_to_width(&squeeze_spaces(&terminal_safe_text(&item.label)), label_room, "…", false);
    let pad = " ".repeat((column - visible_width(&label) as i64 - tag_width).max(0) as usize);
    let room = width - 3 - tag_width - column - 3;
    let description = match item.description.as_deref() {
        Some(text) if !text.is_empty() && room > 8 => theme.span("muted", &truncate_to_width(&squeeze_spaces(&terminal_safe_text(text)), room as usize, "…", false)),
        _ => String::new(),
    };
    let arrow = if selected { theme.span("title", " → ") } else { "   ".to_string() };
    let name = theme.span(if selected { "title" } else { "text" }, &label);
    vec![format!("{arrow}{tag}{name}{pad}{mark} {description}")]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    pub role: &'static str,
    /// 이미 색이 입혀진 줄이면 참(`theme.line` 으로 다시 칠하지 않는다).
    pub rich: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub index: usize,
    pub top: usize,
    pub height: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Query {
    pub text: String,
    pub cursor: usize,
}

pub struct SelectorView<'a> {
    pub theme: &'a Theme,
    pub width: usize,
    /// 쓸 수 있는 줄 수. 정확히 이만큼 줄을 돌려준다.
    pub lines: usize,
    pub title: &'a str,
    pub detail: &'a str,
    pub query: &'a Query,
    pub placeholder: &'a str,
    /// 이미 거른 항목.
    pub items: &'a [&'a SelectItem],
    /// 거르기 전 항목 수.
    pub total: usize,
    pub index: usize,
    /// 목록의 첫 항목(직전 값).
    pub start: usize,
    pub hint: &'a str,
    pub empty: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    pub rows: Vec<Row>,
    pub start: usize,
    /// 목록에 통째로 보인 항목 수.
    pub visible: usize,
    /// 보이는 항목마다 `rows` 기준 시작 줄과 높이(마우스 누름 판정).
    pub hits: Vec<Hit>,
    /// 검색창 안 커서 위치(줄은 `rows` 기준, 칸은 0부터).
    pub caret_row: usize,
    pub caret_col: usize,
}

/// 항목이 그린 줄을 한 번만 만든다(스크롤 계산과 그리기가 같은 줄을 본다).
struct RowCache<'a> {
    theme: &'a Theme,
    items: &'a [&'a SelectItem],
    index: usize,
    ctx: RowContext,
    memo: HashMap<usize, Vec<String>>,
}

impl RowCache<'_> {
    fn rows(&mut self, i: usize) -> &[String] {
        let Self { theme, items, index, ctx, memo } = self;
        memo.entry(i).or_insert_with(|| match &items[i].rows {
            Some(rows) => rows(i == *index, ctx),
            None => default_rows(theme, items[i], i == *index, ctx),
        })
    }
}

/// 한 화면의 선택창 줄을 만든다. 위에서부터 가로선, 제목, 검색창, (빈 줄), 목록, (미리 보기), 도움말, 가로선.
pub fn render_selector(view: &SelectorView) -> Selector {
    let SelectorView { theme, width, lines, items, total, index, hint, .. } = *view;
    let rule = Row { text: "─".repeat(width), role: "borderAccent", rich: false };
    let rich = |text: String| Row { text, role: "text", rich: true };
    let gap = lines >= 10;
    let fixed = 5 + usize::from(gap); // 가로선, 제목, 검색창, 도움말, 가로선, (빈 줄)
    let available = lines.saturating_sub(fixed).max(1);
    let parts = graphemes(&view.query.text);

    let search_label = crate::tr("tui.picker.search");
    let search_text = if view.query.text.is_empty() {
        format!("{}{}", with_caret::<&str>(theme, &[], 0), theme.span("dim", &terminal_safe_text(view.placeholder)))
    } else {
        let safe: Vec<String> = parts.iter().map(|part| terminal_safe_text(part)).collect();
        with_caret(theme, &safe, view.query.cursor)
    };
    let caret_col = visible_width(search_label) + visible_width(&terminal_safe_text(&parts[..view.query.cursor.min(parts.len())].concat()));

    let selected_item = items.get(index).copied();
    let want_preview = selected_item.is_some_and(|item| item.preview.is_some()) && available >= 12;
    let column = ((width as f64 * 0.42).floor() as usize).min(items.iter().take(200).map(|item| visible_width(&terminal_safe_text(&item.label)) + tag_width(item)).fold(8, usize::max));
    let mut cache = RowCache { theme, items, index, ctx: RowContext { width, column }, memo: HashMap::new() };
    let (list_lines, preview_lines);
    match selected_item {
        Some(item) if want_preview && item.preview_height.is_some_and(|h| h > 0) => {
            preview_lines = item.preview_height.unwrap_or(0).min(available - 5);
            list_lines = available - preview_lines - 1;
        }
        _ if want_preview => {
            // 항목이 적으면 목록은 필요한 만큼만 쓰고 남는 줄은 미리 보기에 준다. 많으면 목록이 대부분을 쓴다.
            let max_list = available - 7;
            let mut need = 0;
            let mut i = 0;
            while i < items.len() && need < max_list {
                need += cache.rows(i).len();
                i += 1;
            }
            list_lines = 4.max(max_list.min(need));
            preview_lines = available - list_lines - 1;
        }
        _ => {
            list_lines = available;
            preview_lines = 0;
        }
    }
    let start = scroll_start(|i| cache.rows(i).len(), items.len(), index, view.start, list_lines);

    let title_row = rich(format!("{}{}", theme.span("title", &format!(" {}", terminal_safe_text(view.title))), if view.detail.is_empty() { String::new() } else { theme.span("muted", &format!("  {}", terminal_safe_text(view.detail))) }));
    let mut rows = vec![rule.clone(), title_row];
    let search_row = rows.len();
    rows.push(rich(format!("{}{search_text}", theme.span("dim", search_label))));
    if gap {
        rows.push(rich(String::new()));
    }

    let mut list: Vec<Row> = Vec::new();
    let mut hits = Vec::new();
    let mut visible = 0;
    if items.is_empty() {
        list.push(rich(theme.span("muted", &format!(" {}", terminal_safe_text(view.empty)))));
    }
    let mut i = start;
    while i < items.len() && list.len() < list_lines {
        let built = cache.rows(i);
        let before = list.len();
        for text in built {
            if list.len() < list_lines {
                list.push(rich(text.clone()));
            }
        }
        hits.push(Hit { index: i, top: rows.len() + before, height: list.len() - before });
        if list.len() <= list_lines && !built.is_empty() {
            visible += 1;
        }
        i += 1;
    }
    while list.len() < list_lines {
        list.push(rich(String::new()));
    }
    rows.extend(list);

    if want_preview {
        rows.push(Row { text: "─".repeat(width), role: "border", rich: false });
        if let Some(preview) = selected_item.and_then(|item| item.preview.as_ref()) {
            rows.extend(preview(width, preview_lines).into_iter().take(preview_lines).map(rich));
        }
    }
    while rows.len() + 2 < lines {
        rows.push(rich(String::new())); // 도움말과 아래 가로선은 늘 맨 아래에 둔다
    }

    let count = if items.is_empty() { format!("0/{total}") } else { format!("{}/{}{}", index + 1, items.len(), if items.len() != total { crate::trf("tui.picker.total", &[("total", &total.to_string())]) } else { String::new() }) };
    let left = format!(" {hint}");
    let gap_width = width as i64 - visible_width(&left) as i64 - visible_width(&count) as i64 - 1;
    rows.push(rich(if gap_width >= 2 {
        format!("{}{}{}", theme.span("dim", &left), " ".repeat(gap_width as usize), theme.span("muted", &count))
    } else {
        theme.span("dim", &truncate_to_width(&format!("{left}  {count}"), width, "…", false))
    }));
    rows.push(rule);
    rows.truncate(lines);
    Selector { rows, start, visible: visible.max(1), hits, caret_row: search_row, caret_col }
}

//! 터미널 마우스 글자 선택 (0.x `app/terminal-mouse.mjs`, ADR 0070). 화면 칸 기준이라 상태 없는 함수로만 둔다.
use docent_core::js::trim_end;

use crate::width::{graphemes, visible_width};

/// 줄 안의 글자 하나와 그 칸 범위. 칸은 0부터이고 끝은 포함하지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell<'a> {
    pub text: &'a str,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub row: usize,
    pub col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Point,
    pub focus: Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub start: usize,
    pub end: usize,
}

/// 한 줄(평문)을 글자와 칸 범위 목록으로.
pub fn cells_of(plain: &str) -> Vec<Cell<'_>> {
    let mut column = 0;
    graphemes(plain)
        .into_iter()
        .map(|text| {
            let width = visible_width(text);
            let cell = Cell { text, start: column, end: column + width };
            column += width;
            cell
        })
        .collect()
}

/// 앞선 쪽이 먼저 오게 anchor 와 focus 를 정렬한다.
pub fn ordered_selection(selection: &Selection) -> (Point, Point) {
    let Selection { anchor, focus } = *selection;
    if anchor.row < focus.row || (anchor.row == focus.row && anchor.col <= focus.col) { (anchor, focus) } else { (focus, anchor) }
}

/// 그 줄에서 고른 칸 범위(끝은 미포함). 고르지 않은 줄은 `None`. 가운데 줄은 줄 전체, 끝 칸은 포함한다.
pub fn row_range(selection: &Selection, row: usize, columns: usize) -> Option<Range> {
    let (first, last) = ordered_selection(selection);
    if row < first.row || row > last.row {
        return None;
    }
    Some(Range { start: if row == first.row { first.col } else { 0 }, end: if row == last.row { last.col + 1 } else { columns } })
}

/// 고른 칸의 글을 줄바꿈으로 이은 글. 줄 끝 공백은 뺀다. 칸 끝에 걸친 넓은 글자는 통째로 넣는다.
pub fn selected_text<S: AsRef<str>>(plain_rows: &[S], selection: &Selection) -> String {
    let (first, last) = ordered_selection(selection);
    let lines: Vec<String> = (first.row..=last.row)
        .map(|row| {
            let plain = plain_rows.get(row).map_or("", AsRef::as_ref);
            let range = row_range(selection, row, visible_width(plain).max(1)).expect("행은 첫 줄과 끝 줄 사이");
            let joined: String = cells_of(plain).iter().filter(|cell| cell.end > range.start && cell.start < range.end).map(|cell| cell.text).collect();
            trim_end(&joined).to_string()
        })
        .collect();
    trim_end(&lines.join("\n")).to_string()
}

/// 평문 줄에서 고른 범위를 반전해 돌려준다. 넓은 글자가 걸치면 통째로 반전한다.
pub fn highlight_row(plain: &str, range: Range) -> String {
    let (mut before, mut middle, mut after) = (String::new(), String::new(), String::new());
    for cell in cells_of(plain) {
        if cell.end <= range.start {
            before.push_str(cell.text);
        } else if cell.start >= range.end {
            after.push_str(cell.text);
        } else {
            middle.push_str(cell.text);
        }
    }
    if middle.is_empty() { plain.to_string() } else { format!("{before}\x1b[7m{middle}\x1b[27m{after}") }
}

fn is_word(text: &str) -> bool {
    text.chars().any(|c| crate::width::letter(c) || crate::width::number(c) || matches!(c, '_' | '/' | '.' | '-' | '~' | '@'))
}

/// 누른 칸의 낱말 칸 범위(끝 포함). 글자, 숫자와 경로에 쓰는 `_ / . - ~ @` 가 이어진 만큼. 낱말이 아니면 그 칸 하나.
pub fn word_range(plain: &str, column: usize) -> Option<Range> {
    let cells = cells_of(plain);
    let at = cells.iter().position(|cell| column >= cell.start && column < cell.end)?;
    if !is_word(cells[at].text) {
        return Some(Range { start: cells[at].start, end: cells[at].end - 1 });
    }
    let (mut from, mut to) = (at, at);
    while from > 0 && is_word(cells[from - 1].text) {
        from -= 1;
    }
    while to + 1 < cells.len() && is_word(cells[to + 1].text) {
        to += 1;
    }
    Some(Range { start: cells[from].start, end: cells[to].end - 1 })
}

/// 칸 위치를 글자 목록(줄 안의 글자 배열)의 글자 순번으로. 줄 끝을 넘으면 마지막 글자 뒤.
pub fn index_at_column<S: AsRef<str>>(parts: &[S], column: usize) -> usize {
    let mut used = 0;
    for (i, part) in parts.iter().enumerate() {
        let width = visible_width(part.as_ref());
        if column < used + width {
            return i;
        }
        used += width;
    }
    parts.len()
}

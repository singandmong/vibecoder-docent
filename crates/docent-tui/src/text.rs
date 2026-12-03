//! 터미널에 쓰는 글 다루기 (0.x `terminal-input.mjs` 의 `terminalSafeText`, `wrapTerminalText`, `layoutDraft`, `editLine`).
//! 폭은 `width` 모듈 하나를 쓴다(0.x 는 여기서 자체 표를 썼다. 달라진 글자는 `tests/golden/README.md` 터미널 절).
use docent_core::js::is_js_space;

use crate::input::{Event, Key};
use crate::width::{grapheme_width, graphemes};

/// JS `\s` 한 글자.
pub(crate) fn is_ws(c: char) -> bool {
    u16::try_from(c as u32).is_ok_and(is_js_space)
}

/// 터미널 출력은 평문만 허용한다. 커서를 옮기거나 모드를 바꾸거나 글을 속이는 제어 문자를 지운다.
pub fn terminal_safe_text(value: &str) -> String {
    value
        .chars()
        .filter_map(|c| match c {
            '\u{2028}' | '\u{2029}' => Some('\n'),
            '\u{0}'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => None,
            c => Some(c),
        })
        .collect()
}

/// 글을 `width` 칸으로 접는다. 글자를 쪼개지 않고 탭은 네 칸 공백이며 빈 글도 한 줄이다.
pub fn wrap_terminal_text(value: &str, width: usize) -> Vec<String> {
    let columns = width.max(1);
    let mut lines = Vec::new();
    for source in terminal_safe_text(value).replace('\t', "    ").split('\n') {
        let (mut line, mut used) = (String::new(), 0);
        for part in graphemes(source) {
            let size = grapheme_width(part);
            if used > 0 && used + size > columns {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            line.push_str(part);
            used += size;
        }
        lines.push(line);
    }
    lines
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caret {
    pub line: usize,
    pub index: usize,
    pub col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// 줄마다 글자 배열(탭은 공백 네 칸으로 바뀌어 있다).
    pub lines: Vec<Vec<String>>,
    /// 줄마다 첫 글자의 원문 글자 순번.
    pub starts: Vec<usize>,
    pub caret: Caret,
}

/// 입력창 글을 `columns` 칸으로 접고(글자는 쪼개지 않음) 커서(글자 단위 위치)가 놓인 줄, 글자 순번, 칸을 돌려준다.
/// 커서는 글자 위이거나 글 끝의 빈 칸이다. 줄 끝에 놓인 커서 칸은 `columns` 칸 바로 다음(여유 한 칸)까지 갈 수 있다.
/// 탭은 네 칸 공백으로 보인다. 줄바꿈 글자는 줄 사이로만 쓰이고 줄 안에는 남지 않는다.
pub fn layout_draft(text: &str, cursor: usize, columns: usize) -> Layout {
    let limit = columns.max(1);
    let parts = graphemes(text);
    let at = cursor.min(parts.len());
    let mut lines: Vec<Vec<String>> = vec![Vec::new()];
    let mut starts = vec![0];
    let mut used = 0;
    let mut caret = None;
    for i in 0..=parts.len() {
        let part = parts.get(i).copied();
        if part == Some("\n") {
            if i == at {
                caret = Some(Caret { line: lines.len() - 1, index: lines.last().map_or(0, Vec::len), col: used });
            }
            lines.push(Vec::new());
            starts.push(i + 1);
            used = 0;
            continue;
        }
        let size = match part {
            None => 0,
            Some("\t") => 4,
            Some(part) => grapheme_width(part),
        };
        if part.is_some() && used > 0 && used + size > limit {
            lines.push(Vec::new());
            starts.push(i);
            used = 0;
        }
        if i == at {
            caret = Some(Caret { line: lines.len() - 1, index: lines.last().map_or(0, Vec::len), col: used });
        }
        let Some(part) = part else { break };
        lines.last_mut().expect("줄이 하나는 있다").push(if part == "\t" { "    ".to_string() } else { part.to_string() });
        used += size;
    }
    Layout { lines, starts, caret: caret.expect("커서는 0..=글자 수 안에서 한 번 놓인다") }
}

/// 한 줄 입력(선택 목록의 검색창). `cursor` 는 글자 단위.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub cursor: usize,
}

/// 붙여넣은 글에서 줄바꿈을 낀 공백 덩어리를 공백 하나로 바꾼다(JS `/\s*\n\s*/g` → `" "`).
fn join_pasted_lines(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut run = String::new();
    let flush = |out: &mut String, run: &mut String| {
        out.push_str(if run.contains('\n') { " " } else { run.as_str() });
        run.clear();
    };
    for c in value.chars() {
        if is_ws(c) {
            run.push(c);
        } else {
            flush(&mut out, &mut run);
            out.push(c);
        }
    }
    flush(&mut out, &mut run);
    out
}

/// 키 입력으로 한 줄을 고친다. 처리했으면 참. 붙여넣은 줄바꿈은 공백이 되고 `limit` 글자를 넘는 입력은 버린다.
pub fn edit_line(line: &mut Line, event: &Event, limit: usize) -> bool {
    enum Edit {
        Replace(String, usize),
        Cursor(usize),
        Keep,
        Unhandled,
    }
    let parts = graphemes(&line.text);
    let at = line.cursor.min(parts.len());
    let without = |from: usize, to: usize| parts[..from].iter().chain(&parts[to..]).copied().collect::<String>();
    let edit = match event {
        Event::Text(value) | Event::Paste { text: value, .. } => {
            let joined;
            let value = if matches!(event, Event::Paste { .. }) {
                joined = join_pasted_lines(value);
                joined.as_str()
            } else {
                value.as_str()
            };
            let added = graphemes(value);
            if added.is_empty() || parts.len() + added.len() > limit {
                Edit::Keep
            } else {
                Edit::Replace(parts[..at].iter().chain(&added).chain(&parts[at..]).copied().collect(), at + added.len())
            }
        }
        Event::Key(Key::Left) => Edit::Cursor(at.saturating_sub(1)),
        Event::Key(Key::Right) => Edit::Cursor((at + 1).min(parts.len())),
        Event::Key(Key::Home) => Edit::Cursor(0),
        Event::Key(Key::End) => Edit::Cursor(parts.len()),
        Event::Key(Key::Backspace) if at > 0 => Edit::Replace(without(at - 1, at), at - 1),
        Event::Key(Key::Delete) if at < parts.len() => Edit::Replace(without(at, at + 1), at),
        Event::Key(Key::Backspace | Key::Delete) => Edit::Keep,
        Event::Key(Key::Clear) => Edit::Replace(String::new(), 0),
        Event::Key(Key::DeleteWord) => {
            let blank = |part: &str| part.chars().all(is_ws);
            let mut start = at;
            while start > 0 && blank(parts[start - 1]) {
                start -= 1;
            }
            while start > 0 && !blank(parts[start - 1]) {
                start -= 1;
            }
            Edit::Replace(without(start, at), start)
        }
        Event::Key(_) | Event::Mouse(_) => Edit::Unhandled,
    };
    match edit {
        Edit::Replace(text, cursor) => {
            line.text = text;
            line.cursor = cursor;
        }
        Edit::Cursor(cursor) => line.cursor = cursor,
        Edit::Keep => {}
        Edit::Unhandled => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_lines_join_only_runs_with_a_newline() {
        assert_eq!(join_pasted_lines("a \n \n b\n\nc\t\nd"), "a b c d");
        assert_eq!(join_pasted_lines("a   b\tc"), "a   b\tc");
    }
}

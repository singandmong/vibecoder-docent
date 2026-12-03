//! `tests/golden/terminal-markdown/*.json` 전부를 돈다(생성기 `scripts/golden/terminal-markdown.mjs`).
//! 모양은 0.x 와 달라도 되므로 렌더 바이트가 아니라 강조 구간의 글자, 줄 폭, 제어 문자, 구조 표식만 견준다.
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use docent_core::js::{JsObject, JsValue, parse, stringify};
use docent_tui::env::Env;
use docent_tui::markdown::Markdown;
use docent_tui::theme::Theme;
use docent_tui::width::visible_width;

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/terminal-markdown")
}

fn text(v: &JsValue) -> String {
    v.as_str().unwrap_or_else(|| panic!("문자열이어야 해요: {v:?}")).to_utf8_lossy()
}
fn size(v: &JsValue) -> usize {
    match v {
        JsValue::Number(n) => *n as usize,
        other => panic!("숫자여야 해요: {other:?}"),
    }
}
fn list(v: &JsValue) -> &[JsValue] {
    v.as_array().unwrap_or_else(|| panic!("배열이어야 해요: {v:?}")).as_slice()
}
fn obj(pairs: Vec<(&str, JsValue)>) -> JsValue {
    let mut o = JsObject::new();
    for (k, v) in pairs {
        o.set(k, v);
    }
    JsValue::Object(o)
}

fn color_env() -> Env {
    Env::from_pairs([("COLORTERM", "truecolor"), ("TERM", "xterm-256color")])
}

fn render(source: &str, width: usize, env: &Env) -> Vec<String> {
    Markdown::new(Theme::new(env)).render(source, width)
}

fn is_ws(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

fn squeeze(value: &str) -> String {
    value.chars().filter(|c| !is_ws(*c)).collect()
}

/// `ESC [ 숫자와 ; m` 한 개의 길이.
fn sgr_len(s: &str) -> Option<usize> {
    let rest = s.strip_prefix("\x1b[")?;
    let end = rest.find(|c: char| !matches!(c, '0'..='9' | ';'))?;
    (rest.as_bytes()[end] == b'm').then_some(end + 3)
}

/// SGR 을 나눠 (SGR 이면 `Some(코드 글)`, 글자면 `None`, 조각) 으로 돌려준다.
fn parts(row: &str) -> Vec<(Option<&str>, &str)> {
    let mut out = Vec::new();
    let (mut from, mut i) = (0, 0);
    while i < row.len() {
        match (row.as_bytes()[i] == 0x1b).then(|| sgr_len(&row[i..])).flatten() {
            Some(len) => {
                if from < i {
                    out.push((None, &row[from..i]));
                }
                out.push((Some(&row[i + 2..i + len - 1]), &row[i..i + len]));
                i += len;
                from = i;
            }
            None => i += row[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    if from < row.len() {
        out.push((None, &row[from..]));
    }
    out
}

fn strip(rows: &[String]) -> String {
    rows.iter().map(|row| parts(row).into_iter().filter(|(sgr, _)| sgr.is_none()).map(|(_, t)| t).collect::<String>()).collect::<Vec<_>>().join("\n")
}

/// 0.x 시험의 `terminalEmphasis`: SGR 굵게(1/22), 기울임(3/23), 취소선(9/29) 상태를 따라 글자를 모은다.
fn terminal_emphasis(source: &str) -> JsValue {
    let rows = render(source, 400, &color_env());
    let (mut state, mut found) = ([false; 3], [String::new(), String::new(), String::new()]);
    for row in &rows {
        for (sgr, piece) in parts(row) {
            match sgr {
                Some(codes) => {
                    for code in codes.split(';') {
                        match code {
                            "1" => state[0] = true,
                            "22" => state[0] = false,
                            "3" => state[1] = true,
                            "23" => state[1] = false,
                            "9" => state[2] = true,
                            "29" => state[2] = false,
                            _ => {}
                        }
                    }
                }
                None => {
                    for (on, out) in state.iter().zip(found.iter_mut()) {
                        if *on {
                            out.push_str(piece);
                        }
                    }
                }
            }
        }
    }
    obj(vec![("bold", JsValue::str(&squeeze(&found[0]))), ("italic", JsValue::str(&squeeze(&found[1]))), ("strike", JsValue::str(&squeeze(&found[2])))])
}

/// SGR 말고 제어 문자도 U+FEFF 도 없다.
fn clean(rows: &[String]) -> bool {
    let bare: String = rows.iter().flat_map(|row| parts(row).into_iter().filter(|(sgr, _)| sgr.is_none()).map(|(_, t)| t)).collect();
    !bare.chars().any(|c| matches!(c, '\u{0}'..='\u{1a}' | '\u{1c}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{feff}'))
}

fn properties(c: &JsValue) -> JsValue {
    let (source, width) = (text(c.get("source")), size(c.get("width")));
    let rows = render(&source, width, &color_env());
    let mut pairs = vec![("empty", JsValue::Bool(rows.is_empty())), ("fit", JsValue::Bool(rows.iter().all(|r| visible_width(r) <= width))), ("clean", JsValue::Bool(clean(&rows)))];
    if c.get("text").truthy() {
        pairs.push(("text", JsValue::str(&squeeze(&strip(&rows)))));
    }
    obj(pairs)
}

fn contains(c: &JsValue) -> JsValue {
    let joined = strip(&render(&text(c.get("source")), size(c.get("width")), &color_env()));
    JsValue::Array(list(c.get("needles")).iter().map(|n| JsValue::Bool(joined.contains(&text(n)))).collect())
}

fn plain_parity(c: &JsValue) -> JsValue {
    let (source, width) = (text(c.get("source")), size(c.get("width")));
    let colored: Vec<String> = render(&source, width, &color_env()).iter().map(|row| strip(std::slice::from_ref(row))).collect();
    let envs = [Env::from_pairs([("NO_COLOR", ""), ("TERM", "xterm-256color")]), Env::from_pairs([("TERM", "dumb")])];
    JsValue::Array(envs.iter().map(|env| JsValue::Bool({ let rows = render(&source, width, env); rows.iter().all(|r| !r.contains('\x1b')) && rows == colored })).collect())
}

type Eval = fn(&JsValue) -> JsValue;

#[test]
fn golden_terminal_markdown() {
    let evals: [(&str, Eval); 4] = [("emphasis", |c| terminal_emphasis(&text(c.get("source")))), ("properties", properties), ("contains", contains), ("plain-parity", plain_parity)];
    let mut files: Vec<PathBuf> = fs::read_dir(golden_dir()).expect("골든 폴더").map(|e| e.expect("항목").path()).collect();
    files.sort();
    let (mut seen, mut cases) = (BTreeSet::new(), 0);
    for path in &files {
        assert!(path.extension().is_some_and(|x| x == "json"), "골든 폴더에 알 수 없는 파일: {}", path.display());
        let doc = parse(&fs::read_to_string(path).expect("읽기")).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
        let operation = text(doc.get("operation"));
        let eval = evals.iter().find(|(k, _)| *k == operation).unwrap_or_else(|| panic!("모르는 종류 `{operation}`: {}", path.display())).1;
        let (input, expected) = (list(doc.get("input").get("cases")), list(doc.get("expected").get("cases")));
        assert_eq!(input.len(), expected.len(), "{}: 사례 수", path.display());
        for (case, want) in input.iter().zip(expected) {
            let (got, want_json) = (stringify(&eval(case)).unwrap_or_default(), stringify(want.get("result")).unwrap_or_default());
            assert!(got == want_json, "{} / {}\n  실제: {got}\n  기대: {want_json}", path.display(), text(case.get("id")));
        }
        cases += input.len();
        seen.insert(operation);
    }
    assert_eq!(seen, evals.iter().map(|(k, _)| (*k).to_string()).collect::<BTreeSet<_>>(), "시험하지 않은 종류");
    eprintln!("golden terminal-markdown: {} files, {cases} cases", files.len());
}

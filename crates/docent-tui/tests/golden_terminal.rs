//! `tests/golden/terminal/*.json` 전부를 돈다(Node 생성기 `scripts/golden/terminal.mjs` 가 0.x 와 pi-tui 로 만든 기대값).
//! 골든은 명세다: 모르는 종류는 건너뛰지 않고 실패하고, 파일마다 종류 하나가 모두 시험된다.
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use docent_core::js::{JsObject, JsValue, parse, slice16, stringify, utf16_len};
use docent_tui::env::Env;
use docent_tui::herdr::resume_command;
use docent_tui::input::{Event, Key, TerminalInput};
use docent_tui::mouse::{Point, Range, Selection, highlight_row, index_at_column, ordered_selection, row_range, selected_text, word_range};
use docent_tui::select::{Query, SelectItem, SelectorView, default_rows, filter_items, render_selector, scroll_start, with_caret, RowContext};
use docent_tui::status::{Ask, HistoryRow, Metrics, SessionInfo, StatusView, format_duration, render_status_row, status_metrics, status_segments, status_symbols, Symbols};
use docent_tui::text::{Line, edit_line, layout_draft, terminal_safe_text, wrap_terminal_text};
use docent_tui::theme::Theme;
use docent_tui::width::{truncate_to_width, visible_width};

type Eval = fn(&JsValue) -> JsValue;

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/terminal")
}

// ---- JSON 읽기 도우미 ----
fn text(v: &JsValue) -> String {
    v.as_str().unwrap_or_else(|| panic!("문자열이어야 해요: {v:?}")).to_utf8_lossy()
}
fn opt_text(v: &JsValue) -> Option<String> {
    (!v.is_nullish()).then(|| text(v))
}
fn num(v: &JsValue) -> f64 {
    match v {
        JsValue::Number(n) => *n,
        other => panic!("숫자여야 해요: {other:?}"),
    }
}
/// 음수는 0 으로, 소수는 내림.
fn size(v: &JsValue) -> usize {
    let n = num(v).floor();
    if n.is_nan() || n < 0.0 { 0 } else { n as usize }
}
fn list(v: &JsValue) -> &[JsValue] {
    v.as_array().unwrap_or_else(|| panic!("배열이어야 해요: {v:?}")).as_slice()
}
fn flag(v: &JsValue) -> bool {
    v.truthy()
}
fn n(x: usize) -> JsValue {
    JsValue::Number(x as f64)
}
fn s(x: &str) -> JsValue {
    JsValue::str(x)
}
fn strings<S: AsRef<str>>(items: impl IntoIterator<Item = S>) -> JsValue {
    JsValue::Array(items.into_iter().map(|x| s(x.as_ref())).collect())
}
fn obj(pairs: Vec<(&str, JsValue)>) -> JsValue {
    let mut o = JsObject::new();
    for (k, v) in pairs {
        o.set(k, v);
    }
    JsValue::Object(o)
}
fn env_of(v: &JsValue) -> Env {
    match v.as_object() {
        Some(o) => Env::from_pairs(o.iter().map(|(k, v)| (k.to_utf8_lossy(), text(v)))),
        None => Env::default(),
    }
}
fn theme_of(case: &JsValue) -> Theme {
    Theme::new(&env_of(case.get("env")))
}

fn cases_of(input: &JsValue, f: impl Fn(&JsValue) -> JsValue) -> JsValue {
    let cases = list(input.get("cases")).iter().map(|c| obj(vec![("id", c.get("id").clone()), ("result", f(c))])).collect();
    obj(vec![("cases", JsValue::Array(cases))])
}

// ---- 폭 ----
fn width_runs(suffix: &str) -> JsValue {
    let mut runs = Vec::new();
    for (from, to) in [(0u32, 0xd7ffu32), (0xe000, 0x10ffff)] {
        let (mut start, mut width) = (from, usize::MAX);
        for cp in from..=to {
            let w = visible_width(&format!("{}{suffix}", char::from_u32(cp).expect("서로게이트는 뺐다")));
            if w != width {
                if width != usize::MAX {
                    runs.push(format!("{start:x}-{:x}:{width}", cp - 1));
                }
                start = cp;
                width = w;
            }
        }
        runs.push(format!("{start:x}-{to:x}:{width}"));
    }
    strings(runs)
}

fn truncate(c: &JsValue) -> JsValue {
    let ellipsis = opt_text(c.get("ellipsis")).unwrap_or_else(|| "...".to_string());
    s(&truncate_to_width(&text(c.get("text")), size(c.get("width")), &ellipsis, flag(c.get("pad"))))
}

// ---- 입력 해석기 ----
/// 큰 붙여넣기 글은 길이만 남긴다(생성기의 `brief` 와 같다).
fn brief(value: &str) -> String {
    let units = utf16_len(value);
    if units > 200 { format!("{}…[{units}]", slice16(value, 0, Some(10))) } else { value.to_string() }
}

fn event_json(event: &Event) -> JsValue {
    match event {
        Event::Text(value) => obj(vec![("type", s("text")), ("text", s(&brief(value)))]),
        Event::Paste { text, too_large } => obj(vec![("type", s("paste")), ("text", s(&brief(text))), ("tooLarge", JsValue::Bool(*too_large))]),
        Event::Key(key) => obj(vec![("type", s("key")), ("key", s(key.name()))]),
        Event::Mouse(m) => obj(vec![
            ("type", s("mouse")),
            ("x", n(m.x)),
            ("y", n(m.y)),
            ("shift", JsValue::Bool(m.shift)),
            ("alt", JsValue::Bool(m.alt)),
            ("ctrl", JsValue::Bool(m.ctrl)),
            ("action", s(m.action.name())),
            ("button", m.button.map_or(JsValue::Null, |b| s(b.name()))),
            ("delta", JsValue::Number(f64::from(m.delta))),
        ]),
    }
}

fn input(c: &JsValue) -> JsValue {
    let mut input = TerminalInput::new();
    let steps = list(c.get("chunks"))
        .iter()
        .map(|chunk| {
            let events = if chunk.as_str().is_some() {
                input.feed(&text(chunk))
            } else if flag(chunk.get("timeout")) {
                input.flush_timeout()
            } else {
                input.feed(&text(chunk.get("repeat")).repeat(size(chunk.get("count"))))
            };
            JsValue::Array(events.iter().map(event_json).collect())
        })
        .collect();
    input.close();
    JsValue::Array(steps)
}

fn event_of(v: &JsValue) -> Event {
    match text(v.get("type")).as_str() {
        "text" => Event::Text(text(v.get("text"))),
        "paste" => Event::Paste { text: text(v.get("text")), too_large: false },
        "key" => Event::Key(Key::from_name(&text(v.get("key"))).unwrap_or_else(|| panic!("모르는 키: {v:?}"))),
        "mouse" => Event::Mouse(docent_tui::input::decode_mouse(0, 1, 1, 'M').expect("마우스 누름")),
        other => panic!("모르는 이벤트 {other}"),
    }
}

fn edit(c: &JsValue) -> JsValue {
    let source = c.get("line");
    let mut line = Line { text: text(source.get("text")), cursor: size(source.get("cursor")) };
    let limit = if c.get("limit").is_nullish() { 200 } else { size(c.get("limit")) };
    let handled = list(c.get("events")).iter().map(|event| JsValue::Bool(edit_line(&mut line, &event_of(event), limit))).collect();
    obj(vec![("handled", JsValue::Array(handled)), ("line", obj(vec![("text", s(&line.text)), ("cursor", n(line.cursor))]))])
}

fn layout(c: &JsValue) -> JsValue {
    let l = layout_draft(&text(c.get("text")), size(c.get("cursor")), size(c.get("columns")));
    obj(vec![
        ("lines", JsValue::Array(l.lines.iter().map(strings).collect())),
        ("starts", JsValue::Array(l.starts.iter().map(|x| n(*x)).collect())),
        ("caret", obj(vec![("line", n(l.caret.line)), ("index", n(l.caret.index)), ("col", n(l.caret.col))])),
    ])
}

// ---- 마우스 ----
fn point(v: &JsValue) -> Point {
    Point { row: size(v.get("row")), col: size(v.get("col")) }
}
fn point_json(p: Point) -> JsValue {
    obj(vec![("row", n(p.row)), ("col", n(p.col))])
}
fn selection(v: &JsValue) -> Selection {
    Selection { anchor: point(v.get("anchor")), focus: point(v.get("focus")) }
}
fn range_json(r: Option<Range>) -> JsValue {
    r.map_or(JsValue::Null, |r| obj(vec![("start", n(r.start)), ("end", n(r.end))]))
}
fn range(v: &JsValue) -> Range {
    Range { start: size(v.get("start")), end: size(v.get("end")) }
}

// ---- 선택창 ----
fn item_of(v: &JsValue) -> SelectItem {
    let lines = |key: &str| (!v.get(key).is_nullish()).then(|| list(v.get(key)).iter().map(text).collect::<Vec<_>>());
    SelectItem {
        label: text(v.get("label")),
        search: opt_text(v.get("search")),
        description: opt_text(v.get("description")),
        tag: opt_text(v.get("tag")),
        current: flag(v.get("current")),
        pinned: flag(v.get("pinned")),
        preview_height: (!v.get("previewHeight").is_nullish()).then(|| size(v.get("previewHeight"))),
        rows: lines("rows").map(|rows| Box::new(move |_: bool, _: &RowContext| rows.clone()) as _),
        preview: lines("preview").map(|rows| Box::new(move |_: usize, _: usize| rows.clone()) as _),
    }
}
fn items_of(v: &JsValue) -> Vec<SelectItem> {
    list(v).iter().map(item_of).collect()
}

fn render(c: &JsValue) -> JsValue {
    let view = c.get("view");
    let theme = theme_of(c);
    let items = items_of(view.get("items"));
    let refs: Vec<&SelectItem> = items.iter().collect();
    let query = Query { text: text(view.get("query").get("text")), cursor: size(view.get("query").get("cursor")) };
    let (title, detail, placeholder, hint, empty) = (text(view.get("title")), opt_text(view.get("detail")).unwrap_or_default(), text(view.get("placeholder")), text(view.get("hint")), text(view.get("empty")));
    let out = render_selector(&SelectorView {
        theme: &theme,
        width: size(view.get("width")),
        lines: size(view.get("lines")),
        title: &title,
        detail: &detail,
        query: &query,
        placeholder: &placeholder,
        items: &refs,
        total: size(view.get("total")),
        index: size(view.get("index")),
        start: if view.get("start").is_nullish() { 0 } else { size(view.get("start")) },
        hint: &hint,
        empty: &empty,
    });
    let rows = out.rows.iter().map(|r| obj(vec![("text", s(&r.text)), ("role", s(r.role)), ("rich", JsValue::Bool(r.rich))])).collect();
    let hits = out.hits.iter().map(|h| obj(vec![("index", n(h.index)), ("top", n(h.top)), ("height", n(h.height))])).collect();
    obj(vec![
        ("rows", JsValue::Array(rows)),
        ("start", n(out.start)),
        ("visible", n(out.visible)),
        ("hits", JsValue::Array(hits)),
        ("caret", obj(vec![("row", n(out.caret_row)), ("col", n(out.caret_col))])),
    ])
}

// ---- 상태줄 ----
fn symbols_of(c: &JsValue) -> Symbols {
    opt_text(c.get("symbols")).map_or(Symbols::Unicode, |name| Symbols::from_name(&name))
}

/// JS `Number(value)`: 숫자는 그대로, 글은 앞뒤 공백을 떼고 읽고, 그 밖은 0 또는 NaN.
fn js_number(v: &JsValue) -> Option<f64> {
    match v {
        JsValue::Number(n) => Some(*n),
        JsValue::String(text) => {
            let t = text.to_utf8_lossy();
            let t = t.trim();
            if t.is_empty() { Some(0.0) } else { t.parse().ok() }
        }
        JsValue::Null | JsValue::Bool(false) => Some(0.0),
        JsValue::Bool(true) => Some(1.0),
        _ => None,
    }
}

fn metrics_json(m: &Metrics) -> JsValue {
    obj(vec![("current", n(m.current)), ("total", n(m.total)), ("saved", n(m.saved)), ("learningMs", JsValue::Number(m.learning_ms)), ("favorites", m.favorites.map_or(JsValue::Null, n))])
}

fn view_of(v: &JsValue) -> StatusView {
    let ask = v.get("ask");
    let session = v.get("session");
    let metrics = v.get("metrics");
    StatusView {
        ask: (!ask.is_nullish()).then(|| Ask { disconnected: flag(ask.get("disconnected")), cancelling: flag(ask.get("cancelling")), started_at: (!ask.get("startedAt").is_nullish()).then(|| num(ask.get("startedAt"))) }),
        spinner_frame: size(v.get("spinnerFrame")),
        session: (!session.is_nullish()).then(|| SessionInfo {
            title: opt_text(session.get("title")).unwrap_or_default(),
            id: opt_text(session.get("id")).unwrap_or_default(),
            project: opt_text(session.get("project")).unwrap_or_default(),
            provider: opt_text(session.get("provider")).unwrap_or_default(),
        }),
        conversation: text(v.get("conversation")),
        scroll: opt_text(v.get("scroll")).unwrap_or_default(),
        model_name: text(v.get("modelName")),
        depth: opt_text(v.get("depth")).unwrap_or_default(),
        profile_name: text(v.get("profileName")),
        metrics: Metrics {
            current: size(metrics.get("current")),
            total: size(metrics.get("total")),
            saved: size(metrics.get("saved")),
            learning_ms: num(metrics.get("learningMs")),
            favorites: (!metrics.get("favorites").is_nullish()).then(|| size(metrics.get("favorites"))),
        },
    }
}

fn metrics(c: &JsValue) -> JsValue {
    let history: Vec<HistoryRow> = c
        .get("history")
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| HistoryRow { thread: opt_text(row.get("thread")).unwrap_or_default(), auto: flag(row.get("auto")), ms: js_number(row.get("answer").get("ms")) })
                .collect()
        })
        .unwrap_or_default();
    let favorites: Option<Vec<String>> = c.get("favorites").as_array().map(|rows| rows.iter().map(|row| opt_text(row.get("thread")).unwrap_or_default()).collect());
    metrics_json(&status_metrics(&history, &text(c.get("thread")), favorites.as_deref()))
}

fn segments(c: &JsValue) -> Vec<docent_tui::status::Segment> {
    status_segments(&view_of(c.get("view")), symbols_of(c), num(c.get("now")))
}

// ---- 테마 ----
fn theme_cases(c: &JsValue) -> JsValue {
    let theme = Theme::new(&env_of(c.get("env")));
    let (sample, ansi) = (text(c.get("text")), text(c.get("ansi")));
    let per = |f: &dyn Fn(&str, &str) -> String, input: &str| JsValue::Object(list(c.get("roles")).iter().map(|role| (text(role), s(&f(&text(role), input)))).collect());
    obj(vec![
        ("enabled", JsValue::Bool(theme.enabled())),
        ("paint", per(&|role, t| theme.paint(role, t), &sample)),
        ("span", per(&|role, t| theme.span(role, t), &sample)),
        ("line", per(&|role, t| theme.line(role, t), &ansi)),
    ])
}

fn evaluators() -> Vec<(&'static str, Eval)> {
    // 함수 포인터로 모으려고 사례마다 `cases_of` 를 거는 클로저를 만든다(아무것도 붙잡지 않는다).
    macro_rules! ops {
        ($($name:literal => $f:expr),* $(,)?) => {
            vec![$(($name, (|input: &JsValue| cases_of(input, $f)) as Eval)),*]
        };
    }
    let mut all: Vec<(&'static str, Eval)> = ops! {
        "width" => |c| n(visible_width(&text(c.get("text")))),
        "width-sweep" => |c| width_runs(&text(c.get("suffix"))),
        "truncate" => truncate,
        "input" => input,
        "safe-text" => |c| s(&terminal_safe_text(&text(c.get("text")))),
        "edit-line" => edit,
        "layout-draft" => layout,
        "wrap-text" => |c| strings(wrap_terminal_text(&text(c.get("text")), size(c.get("width")))),
        "mouse-ordered" => |c| {
            let (a, f) = ordered_selection(&selection(c.get("selection")));
            JsValue::Array(vec![point_json(a), point_json(f)])
        },
        "mouse-row-range" => |c| range_json(row_range(&selection(c.get("selection")), size(c.get("row")), size(c.get("columns")))),
        "mouse-selected-text" => |c| s(&selected_text(&list(c.get("rows")).iter().map(text).collect::<Vec<_>>(), &selection(c.get("selection")))),
        "mouse-word-range" => |c| range_json(word_range(&text(c.get("plain")), size(c.get("column")))),
        "mouse-highlight" => |c| s(&highlight_row(&text(c.get("plain")), range(c.get("range")))),
        "mouse-index-at-column" => |c| n(index_at_column(&list(c.get("parts")).iter().map(text).collect::<Vec<_>>(), size(c.get("column")))),
        "select-filter" => |c| {
            let items = items_of(c.get("items"));
            strings(filter_items(&items, &opt_text(c.get("query")).unwrap_or_default()).iter().map(|item| item.label.clone()))
        },
        "select-scroll-start" => |c| {
            let heights: Vec<usize> = list(c.get("heights")).iter().map(size).collect();
            n(scroll_start(|i| heights[i], heights.len(), size(c.get("index")), size(c.get("start")), size(c.get("lines"))))
        },
        "select-with-caret" => |c| s(&with_caret(&theme_of(c), &list(c.get("parts")).iter().map(text).collect::<Vec<_>>(), size(c.get("index")))),
        "select-default-rows" => |c| strings(default_rows(&theme_of(c), &item_of(c.get("item")), flag(c.get("selected")), &RowContext { width: size(c.get("width")), column: size(c.get("column")) })),
        "select-render" => render,
        "status-symbols" => |c| s(status_symbols(&env_of(c.get("env"))).name()),
        "status-duration" => |c| s(&format_duration(js_number(c.get("ms")).unwrap_or(f64::NAN))),
        "status-metrics" => metrics,
        "status-segments" => |c| JsValue::Array(
            segments(c).iter().map(|g| obj(vec![("id", s(g.id)), ("row", n(usize::from(g.row))), ("priority", n(usize::from(g.priority))), ("role", s(g.role)), ("text", s(&g.text))])).collect(),
        ),
        "status-row" => |c| {
            let row = size(c.get("row"));
            let kept: Vec<_> = segments(c).into_iter().filter(|g| row == 0 || usize::from(g.row) == row).collect();
            s(&render_status_row(&kept, size(c.get("width")), &theme_of(c)))
        },
        "theme" => theme_cases,
        "herdr-resume" => |c| strings(resume_command(opt_text(c.get("baseUrl")).as_deref())),
    };
    all.sort_by_key(|(name, _)| *name);
    all
}

#[test]
fn golden_terminal() {
    let evals = evaluators();
    let mut seen = BTreeSet::new();
    let mut files = fs::read_dir(golden_dir()).expect("골든 폴더").map(|e| e.expect("항목").path()).collect::<Vec<_>>();
    files.sort();
    let mut cases = 0;
    for path in &files {
        assert!(path.extension().is_some_and(|x| x == "json"), "골든 폴더에 알 수 없는 파일: {}", path.display());
        let doc = parse(&fs::read_to_string(path).expect("읽기")).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
        let operation = text(doc.get("operation"));
        let input = doc.get("input");
        let expected = doc.get("expected");
        let what = path.file_name().expect("이름").to_string_lossy().into_owned();
        if operation == "width-list" {
            // 목록 하나의 폭을 한 글자씩 이은 글(자리마다 폭).
            let widths: String = list(input.get("texts")).iter().map(|t| visible_width(&text(t)).to_string()).collect();
            let want = text(expected.get("widths"));
            let texts = list(input.get("texts"));
            assert_eq!(widths.len(), want.len(), "{what}: 개수");
            let bad: Vec<String> = widths.chars().zip(want.chars()).enumerate().filter(|(_, (a, b))| a != b).take(20).map(|(i, (a, b))| format!("{:?} (u+{}) 실제 {a} 기대 {b}", text(&texts[i]), text(&texts[i]).chars().map(|c| format!("{:x}", c as u32)).collect::<Vec<_>>().join(" "))).collect();
            assert!(bad.is_empty(), "{what}: 폭이 다른 글 {}건 이상\n{}", bad.len(), bad.join("\n"));
            cases += texts.len();
        } else {
            let eval = evals.iter().find(|(k, _)| *k == operation).unwrap_or_else(|| panic!("모르는 종류 `{operation}`: {what}")).1;
            let actual = eval(input);
            let (a, e) = (list(actual.get("cases")), list(expected.get("cases")));
            assert_eq!(a.len(), e.len(), "{what}: 사례 수");
            for (got, want) in a.iter().zip(e) {
                let (g, w) = (stringify(got).unwrap_or_default(), stringify(want).unwrap_or_default());
                assert!(g == w, "{what} / {}\n  실제: {g}\n  기대: {w}", text(got.get("id")));
            }
            cases += a.len();
        }
        seen.insert(operation);
    }
    let mut all: BTreeSet<String> = evals.iter().map(|(k, _)| (*k).to_string()).collect();
    all.insert("width-list".to_string());
    assert_eq!(seen, all, "시험하지 않은 종류");
    eprintln!("golden terminal: {} files, {cases} cases", files.len());
}

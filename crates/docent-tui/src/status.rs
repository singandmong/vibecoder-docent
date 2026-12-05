//! 터미널 상태줄 (0.x `app/terminal-status.mjs`, ADR 0040). 항목, 아이콘, 색 역할, 우선순위는 `docs/terminal-status-line.md` 표를 그대로 옮겼다.
use std::collections::BTreeSet;

use docent_core::depth::thinking;

use crate::env::Env;
use crate::text::is_ws;
use crate::theme::Theme;
use crate::width::{truncate_to_width, visible_width};
use crate::{tr, trf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symbols {
    Unicode,
    Ascii,
}

impl Symbols {
    /// 골든의 `"unicode"`·`"ascii"` 이름. 모르는 이름은 0.x 처럼 unicode.
    pub fn from_name(name: &str) -> Symbols {
        if name == "ascii" { Symbols::Ascii } else { Symbols::Unicode }
    }

    pub fn name(self) -> &'static str {
        match self {
            Symbols::Unicode => "unicode",
            Symbols::Ascii => "ascii",
        }
    }
}

struct Icons {
    disconnected: &'static str,
    cancelling: &'static str,
    /// `None` 이면 스피너를 쓴다.
    working: Option<&'static str>,
    folder: &'static str,
    session: &'static str,
    conversation: &'static str,
    scroll: &'static str,
    model: &'static str,
    depth: &'static str,
    answers: &'static str,
    learning: &'static str,
    saved: &'static str,
    favorites: &'static str,
    profile: &'static str,
    /// low, medium, high
    thinking: [&'static str; 3],
}

/// OMP unicode 기호 세트 기준. "도슨트 추가"는 OMP 에 같은 뜻의 아이콘이 없는 항목이다.
const UNICODE: Icons = Icons {
    working: None,
    disconnected: "⚠",
    cancelling: "⏹",
    folder: "📁",
    session: "🆔",
    conversation: "📄",
    scroll: "↕",
    model: "⬢",
    depth: "🎯",
    answers: "💬",
    learning: "⏱",
    saved: "💾",
    favorites: "📌",
    profile: "👤",
    thinking: ["◔ low", "◑ med", "◒ high"],
};
const ASCII: Icons = Icons {
    working: Some("*"),
    disconnected: "!",
    cancelling: "[]",
    folder: "[D]",
    session: "id",
    conversation: "[C]",
    scroll: "^v",
    model: "[M]",
    depth: "d:",
    answers: "qa:",
    learning: "t:",
    saved: "sv:",
    favorites: "fav:",
    profile: "@",
    thinking: ["low", "med", "high"],
};

/// 항목, 줄(1 위치, 2 설명과 학습), 우선순위(클수록 좁은 화면에서 먼저 뺀다), 색 역할.
const RULES: [(&str, u8, u8, &str); 12] = [
    ("activity", 1, 1, "title"),
    ("folder", 1, 2, "path"),
    ("session", 1, 4, "muted"),
    ("conversation", 1, 3, "text"),
    ("scroll", 1, 5, "dim"),
    ("model", 2, 1, "model"),
    ("depth", 2, 2, "label"),
    ("answers", 2, 3, "text"),
    ("learning", 2, 4, "muted"),
    ("saved", 2, 6, "muted"),
    ("favorites", 2, 5, "label"),
    ("profile", 2, 7, "muted"),
];

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const SEPARATOR: &str = " • ";

/// `DOCENT_SYMBOLS=ascii|unicode` 가 먼저, 없으면 `TERM=dumb` 이면 ascii, 아니면 unicode.
pub fn status_symbols(env: &Env) -> Symbols {
    match env.get("DOCENT_SYMBOLS").unwrap_or("").to_lowercase().as_str() {
        "ascii" => Symbols::Ascii,
        "unicode" => Symbols::Unicode,
        _ if env.get("TERM").unwrap_or("").to_lowercase() == "dumb" => Symbols::Ascii,
        _ => Symbols::Unicode,
    }
}

/// 60초 미만 "N초", 1시간 미만 "N분", 그 이상 "N시간 M분"(언어별 단위). 음수와 숫자가 아닌 값은 0초.
pub fn format_duration(ms: f64) -> String {
    let floored = (ms / 1000.0).floor();
    let seconds = if floored.is_finite() && floored > 0.0 { floored as u64 } else { 0 };
    let unit = |key: &'static str, n: u64| trf(key, &[("n", &n.to_string())]);
    if seconds < 60 {
        return unit("tui.duration.seconds", seconds);
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return unit("tui.duration.minutes", minutes);
    }
    let rest = minutes % 60;
    format!("{}{}", unit("tui.duration.hours", minutes / 60), if rest > 0 { format!(" {}", unit("tui.duration.minutes", rest)) } else { String::new() })
}

/// 한 세션의 문답 기록 한 줄에서 상태줄이 보는 값.
#[derive(Debug, Clone, Default)]
pub struct HistoryRow {
    /// 카드 스레드 id. 본 대화는 빈 글.
    pub thread: String,
    pub auto: bool,
    /// `answer.ms`. 없으면 `None`.
    pub ms: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub current: usize,
    pub total: usize,
    pub saved: usize,
    pub learning_ms: f64,
    /// 즐겨찾기를 아직 모르면 `None`(0 으로 보이면 안 된다).
    pub favorites: Option<usize>,
}

/// 한 세션의 문답 기록(같은 프로필)에서 상태줄 수치를 계산한다. `favorites` 는 즐겨찾기 항목의 스레드 id.
pub fn status_metrics(history: &[HistoryRow], thread: &str, favorites: Option<&[String]>) -> Metrics {
    let mut threads = BTreeSet::new();
    let (mut learning_ms, mut current) = (0.0, 0);
    for row in history {
        threads.insert(row.thread.as_str());
        if row.thread == thread {
            current += 1;
        }
        if let Some(ms) = row.ms.filter(|ms| !row.auto && ms.is_finite() && *ms > 0.0) {
            learning_ms += ms;
        }
    }
    Metrics {
        current,
        total: history.len(),
        saved: threads.len(),
        learning_ms,
        favorites: favorites.map(|list| list.iter().collect::<BTreeSet<_>>().len()),
    }
}

#[derive(Debug, Clone, Default)]
pub struct Ask {
    pub disconnected: bool,
    pub cancelling: bool,
    pub started_at: Option<f64>,
}

/// 세션 정보. 없는 값은 빈 글(0.x 의 `||` 순서가 같다).
#[derive(Debug, Clone, Default)]
pub struct SessionInfo {
    pub title: String,
    pub id: String,
    pub project: String,
    pub provider: String,
}

#[derive(Debug, Clone)]
pub struct StatusView {
    pub ask: Option<Ask>,
    pub spinner_frame: usize,
    pub session: Option<SessionInfo>,
    pub conversation: String,
    pub scroll: String,
    pub model_name: String,
    /// 비면 NORMAL.
    pub depth: String,
    pub profile_name: String,
    pub metrics: Metrics,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub id: &'static str,
    pub row: u8,
    pub priority: u8,
    pub role: &'static str,
    pub text: String,
}

/// 공백 덩어리를 공백 하나로(JS `replace(/\s+/g, " ")`, 앞뒤는 그대로).
fn squeeze(text: &str) -> String {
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

fn first_text<'a>(a: &'a str, b: &'a str, fallback: &'a str) -> &'a str {
    [a, b].into_iter().find(|s| !s.is_empty()).unwrap_or(fallback)
}

/// 규칙 순서대로 보이는 항목만. `now_ms` 는 설명 중 경과 시간의 기준(0.x 의 `Date.now()`).
pub fn status_segments(view: &StatusView, symbols: Symbols, now_ms: f64) -> Vec<Segment> {
    let icons = if symbols == Symbols::Ascii { &ASCII } else { &UNICODE };
    let depth = if view.depth.is_empty() { "NORMAL" } else { view.depth.as_str() };
    let thinking_text = match thinking(depth) {
        Some("medium") => icons.thinking[1],
        Some(_) => icons.thinking[0],
        None => "",
    };
    let session = view.session.as_ref();
    let metrics = &view.metrics;
    let value = |id: &str| -> Option<(Option<&'static str>, String)> {
        let plain = |text: String| Some((None, text));
        match id {
            "activity" => view.ask.as_ref().map(|ask| {
                if ask.disconnected {
                    (Some("warning"), format!("{} {}", icons.disconnected, tr("tui.status.disconnected")))
                } else if ask.cancelling {
                    (Some("warning"), format!("{} {}", icons.cancelling, tr("tui.status.stopping")))
                } else {
                    let icon = icons.working.unwrap_or(SPINNER[view.spinner_frame % SPINNER.len()]);
                    (None, format!("{icon} {}", format_duration(now_ms - ask.started_at.unwrap_or(now_ms))))
                }
            }),
            "folder" => plain(match session {
                Some(s) => format!("{} {}", icons.folder, first_text(&s.project, &s.provider, tr("tui.session.no_folder"))),
                None => format!("{} {}", icons.folder, tr("tui.status.pick_session")),
            }),
            "session" => session.and_then(|s| plain(format!("{} {}", icons.session, first_text(&s.title, &s.id, "")))),
            "conversation" => session.and_then(|_| plain(format!("{} {}", icons.conversation, view.conversation))),
            "scroll" => (!view.scroll.is_empty()).then(|| (None, format!("{} {}", icons.scroll, view.scroll))),
            "model" => plain(format!("{} {} {}", icons.model, view.model_name, thinking_text).trim_end_matches(is_ws).to_string()),
            "depth" => plain(format!("{} {depth}", icons.depth)),
            "answers" => plain(format!("{} {}", icons.answers, trf("tui.status.answers", &[("current", &metrics.current.to_string()), ("total", &metrics.total.to_string())]))),
            "learning" => plain(format!("{} {}", icons.learning, trf("tui.status.learning", &[("time", &format_duration(metrics.learning_ms))]))),
            "saved" => plain(format!("{} {}", icons.saved, trf("tui.status.saved", &[("n", &metrics.saved.to_string())]))),
            "favorites" => metrics.favorites.and_then(|n| plain(format!("{} {}", icons.favorites, trf("tui.status.favorites", &[("n", &n.to_string())])))),
            "profile" => plain(format!("{} {}", icons.profile, view.profile_name)),
            other => unreachable!("모르는 상태 항목 {other}"),
        }
    };
    RULES
        .iter()
        .filter_map(|&(id, row, priority, role)| value(id).map(|(role_override, text)| Segment { id, row, priority, role: role_override.unwrap_or(role), text: squeeze(&text) }))
        .collect()
}

/// 한 줄을 폭에 맞춘다. 넘치면 우선순위 숫자가 큰 항목부터 통째로 빼고, 마지막에만 줄임표로 자른다. 폭은 `width - 1`.
pub fn render_status_row(segments: &[Segment], width: usize, theme: &Theme) -> String {
    let columns = width.saturating_sub(1).max(1);
    let mut kept: Vec<&Segment> = segments.iter().collect();
    let plain_width = |list: &[&Segment]| visible_width(&format!(" {}", list.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(SEPARATOR)));
    while kept.len() > 1 && plain_width(&kept) > columns {
        let drop = kept.iter().enumerate().fold(0, |worst, (i, s)| if s.priority >= kept[worst].priority { i } else { worst });
        kept.remove(drop);
    }
    let separator = theme.span("border", SEPARATOR);
    let line = format!(" {}", kept.iter().map(|s| theme.span(s.role, &s.text)).collect::<Vec<_>>().join(&separator));
    truncate_to_width(&line, columns, "…", false)
}

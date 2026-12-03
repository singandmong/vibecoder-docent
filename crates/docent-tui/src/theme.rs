//! 터미널 색 테마 (0.x `app/terminal-theme.mjs`, OMP titanium-prompt-focus 팔레트). 환경은 `Env` 로 한 번 받는다.
//! 마크다운 색(`theme.markdown`)은 마크다운 슬라이스가 붙인다.
use std::collections::HashMap;

use crate::env::Env;
use crate::text::terminal_safe_text;

fn color(name: &str) -> &'static str {
    match name {
        "statusBackground" => "#0f1216",
        "userBackground" => "#243b53",
        "userText" => "#ffffff",
        "customBackground" => "#2a3038",
        "accent" => "#00b4ff",
        "selectedBackground" => "#0082b3",
        "foreground" => "#e8ecf4",
        "muted" => "#9ca3b0",
        "dim" => "#6b7280",
        "gold" => "#d4c090",
        "amber" => "#ffb347",
        "green" => "#00ff88",
        "red" => "#ff4757",
        "border" => "#2a3038",
        other => unreachable!("모르는 색 {other}"),
    }
}

/// (역할, 전경, 배경). 빈 글은 터미널 기본색을 쓴다. 배경이 있는 역할은 user, status, custom, selected 뿐이다.
const ROLES: [(&str, &str, &str); 17] = [
    ("text", "", ""),
    ("title", "accent", ""),
    ("muted", "muted", ""),
    ("dim", "dim", ""),
    ("border", "border", ""),
    ("borderAccent", "accent", ""),
    ("selected", "foreground", "selectedBackground"),
    ("user", "userText", "userBackground"),
    ("composer", "", ""),
    ("status", "muted", "statusBackground"),
    ("error", "red", ""),
    ("success", "green", ""),
    ("warning", "amber", ""),
    ("custom", "", "customBackground"),
    ("label", "gold", ""),
    ("model", "accent", ""),
    ("path", "foreground", ""),
];

const ANSI_PALETTE: [[i32; 3]; 16] = [
    [0, 0, 0],
    [205, 0, 0],
    [0, 205, 0],
    [205, 205, 0],
    [0, 0, 238],
    [205, 0, 205],
    [0, 205, 205],
    [229, 229, 229],
    [127, 127, 127],
    [255, 0, 0],
    [0, 255, 0],
    [255, 255, 0],
    [92, 92, 255],
    [255, 0, 255],
    [0, 255, 255],
    [255, 255, 255],
];
const CUBE_LEVELS: [i32; 6] = [0, 95, 135, 175, 215, 255];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    TrueColor,
    Color256,
    Ansi,
}

fn rgb(hex: &str) -> [i32; 3] {
    let part = |at: usize| i32::from_str_radix(&hex[at..at + 2], 16).expect("색은 #rrggbb");
    [part(1), part(3), part(5)]
}

fn xterm_palette() -> Vec<[i32; 3]> {
    let mut palette = ANSI_PALETTE.to_vec();
    for r in CUBE_LEVELS {
        for g in CUBE_LEVELS {
            for b in CUBE_LEVELS {
                palette.push([r, g, b]);
            }
        }
    }
    palette.extend((0..24).map(|i| [8 + i * 10; 3]));
    palette
}

/// 가장 가까운 색의 번호(같은 거리면 앞 번호).
fn nearest_index(rgb: [i32; 3], palette: &[[i32; 3]]) -> usize {
    let mut best = (0, i32::MAX);
    for (index, p) in palette.iter().enumerate() {
        let distance = (0..3).map(|k| (rgb[k] - p[k]).pow(2)).sum::<i32>();
        if distance < best.1 {
            best = (index, distance);
        }
    }
    best.0
}

fn sgr_color(hex: &str, background: bool, mode: Mode) -> String {
    let [r, g, b] = rgb(hex);
    match mode {
        Mode::TrueColor => format!("\x1b[{};2;{r};{g};{b}m", if background { 48 } else { 38 }),
        Mode::Color256 => format!("\x1b[{};5;{}m", if background { 48 } else { 38 }, nearest_index([r, g, b], &xterm_palette())),
        Mode::Ansi => {
            let index = nearest_index([r, g, b], &ANSI_PALETTE);
            if index < 8 { format!("\x1b[{}m", if background { 40 } else { 30 } + index) } else { format!("\x1b[{}m", if background { 100 } else { 90 } + index - 8) }
        }
    }
}

/// `(?:^|[-_])name(?:$|[-_])` 가 `term` 안에 한 번이라도 있으면 참.
fn has_token(term: &str, names: &[&str]) -> bool {
    names.iter().any(|name| {
        term.match_indices(name).any(|(at, _)| {
            let before = term[..at].chars().next_back();
            let after = term[at + name.len()..].chars().next();
            before.is_none_or(|c| c == '-' || c == '_') && after.is_none_or(|c| c == '-' || c == '_')
        })
    })
}

fn has_true_color(term: &str, color_term: &str) -> bool {
    const TERMINALS: [&str; 6] = ["ghostty", "kaku", "kitty", "wezterm", "alacritty", "foot"];
    color_term == "truecolor"
        || color_term == "24bit"
        || has_token(term, &["direct", "truecolor", "24bit"])
        || [term, term.strip_prefix("xterm-").unwrap_or(term)].iter().any(|candidate| {
            TERMINALS.iter().any(|name| candidate.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '.'])))
        })
}

#[derive(Debug, Clone)]
pub struct Theme {
    enabled: bool,
    /// 역할 → (전경 SGR, 배경 SGR). 색을 못 쓰면 비어 있다.
    styles: HashMap<&'static str, (String, String)>,
}

impl Theme {
    pub fn new(env: &Env) -> Self {
        let term = env.get("TERM").unwrap_or("").to_lowercase();
        let color_term = env.get("COLORTERM").unwrap_or("").to_lowercase();
        let enabled = !env.has("NO_COLOR") && term != "dumb";
        let mode = if has_true_color(&term, &color_term) {
            Mode::TrueColor
        } else if has_token(&term, &["256", "256color"]) {
            Mode::Color256
        } else {
            Mode::Ansi
        };
        let mut styles = HashMap::new();
        if enabled {
            for (role, foreground, background) in ROLES {
                let paint = |name: &str, bg: bool| if name.is_empty() { String::new() } else { sgr_color(color(name), bg, mode) };
                styles.insert(role, (paint(foreground, false), paint(background, true)));
            }
        }
        Self { enabled, styles }
    }

    /// 색을 쓸 수 있는지(`NO_COLOR` 와 `TERM=dumb` 이 아닌지).
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    fn style(&self, role: &str) -> (&str, &str) {
        let (foreground, background) = self.styles.get(role).or_else(|| self.styles.get("text")).map_or(("", ""), |(f, b)| (f.as_str(), b.as_str()));
        (foreground, background)
    }

    /// 믿을 수 없는 글로 줄 전체를 칠한다: 정리하고, 줄 끝까지 지우고, 모두 초기화한다.
    pub fn paint(&self, role: &str, text: &str) -> String {
        let safe = terminal_safe_text(text);
        let (foreground, background) = self.style(role);
        let prefix = format!("{foreground}{background}");
        if !self.enabled || prefix.is_empty() {
            return safe;
        }
        format!("{prefix}{safe}\x1b[K\x1b[0m")
    }

    /// 믿을 수 없는 글의 안쪽 조각을 칠한다: 줄 끝을 지우지 않고 자기가 바꾼 전경과 배경만 되돌려 바깥 배경이 남는다.
    pub fn span(&self, role: &str, text: &str) -> String {
        let safe = terminal_safe_text(text);
        if !self.enabled {
            return safe;
        }
        let (foreground, background) = self.style(role);
        let resets: Vec<&str> = [if foreground.is_empty() { "" } else { "39" }, if background.is_empty() { "" } else { "49" }].into_iter().filter(|s| !s.is_empty()).collect();
        let reset = if resets.is_empty() { String::new() } else { format!("\x1b[{}m", resets.join(";")) };
        format!("{foreground}{background}{safe}{reset}")
    }

    /// 이미 그려진 ANSI 글(믿는 글)의 줄 전체. 렌더러가 초기화한 뒤에도 역할의 색이 줄 끝까지 이어지게 다시 씌운다.
    pub fn line(&self, role: &str, text: &str) -> String {
        if !self.enabled {
            return text.to_string();
        }
        let (foreground, background) = self.style(role);
        let prefix = format!("{foreground}{background}");
        let body = if prefix.is_empty() { text.to_string() } else { text.replace("\x1b[0m", &format!("\x1b[0m{prefix}")) };
        format!("{prefix}{body}\x1b[K{}", if prefix.is_empty() { "" } else { "\x1b[0m" })
    }
}

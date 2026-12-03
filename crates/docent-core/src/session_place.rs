//! 세션이 사람 세션인지 자동 실행(봇, 워커, 오케스트레이션, 짧은 시험)인지 경로와 크기만으로 판정한다(`app/session-place.mjs`, ADR 0085).
//! 파일을 읽거나 git 을 조회하지 않는 순수 함수다. 세션과 규칙은 설정 파일에서 온 느슨한 JSON 이라 `JsValue` 로 받는다.
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::js::{JsValue, ci, date_parse, to_js_string};
use crate::session_view::{AUTO_KINDS, text_of};

/// 짧은 시험으로 보는 크기(미만)와 조용한 시간(초과). Codex 는 세션 머리(지시문, 도구 정의)만 170KB 안팎이라 따로 둔다.
pub const PROBE_MAX_BYTES_DEFAULT: f64 = 32.0 * 1024.0;
pub const PROBE_MAX_BYTES_CODEX: f64 = 256.0 * 1024.0;
pub const PROBE_IDLE_MS: f64 = 10.0 * 60.0 * 1000.0;

/// 위에서부터 먼저 맞는 것. probe 는 경로가 맞아도 크기와 조용한 시간 조건을 모두 채워야 한다.
const DEFAULT_RULES: [(&str, &str); 11] = [
    ("~/.orca/bots/**", "bot"),
    ("~/orca/workspaces/**", "bot"),
    ("~/Library/Application Support/orca/bots/**", "bot"),
    ("~/.hermes/**", "bot"),
    ("~/.grokbot/**", "bot"),
    ("/var/folders/**", "worker"),
    ("/tmp/**", "probe"),
    ("~/tmp/**", "probe"),
    ("~", "probe"),
    ("~/Documents/CODEX/*/**", "probe"),
    ("~/Library/Application Support/Claude/scratch-workspaces/**", "probe"),
];

static VALID_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:~(?:$|[\\/])|[\\/]|\*\*|[A-Za-z]:[\\/])").expect("regex"));
static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!("^/{}(?=/({}|{})(/|$))", ci("private"), ci("var"), ci("tmp"))).expect("regex")
});

fn valid_rule(rule: &JsValue) -> bool {
    let path_ok = rule
        .get("path")
        .as_str()
        .is_some_and(|p| VALID_PATH.is_match(&p.to_utf8_lossy()).unwrap_or(false));
    let auto = rule.get("auto");
    rule.truthy()
        && path_ok
        && (*auto == JsValue::Null || auto.as_str().is_some_and(|a| AUTO_KINDS.iter().any(|k| a.eq_str(k))))
}

/// config.json 의 `sessionRules` 에서 쓸 수 있는 항목만 남긴다. 버린 것이 있으면 `log` 로 한 줄.
pub fn clean_session_rules(value: &JsValue, mut log: impl FnMut(&str)) -> Vec<JsValue> {
    if value.is_nullish() {
        return vec![];
    }
    let Some(items) = value.as_array() else {
        log("docent: config.json 의 sessionRules 는 배열이어야 해요. 무시하고 계속해요.");
        return vec![];
    };
    let rules: Vec<JsValue> = items.iter().filter(|r| valid_rule(r)).cloned().collect();
    if rules.len() < items.len() {
        log(&format!(
            "docent: config.json 의 sessionRules 중 형식이 틀린 {}개를 버렸어요. 항목은 {{ \"path\": \"~/폴더/**\", \"auto\": \"bot\" 또는 null }} 모양이에요.",
            items.len() - rules.len()
        ));
    }
    rules
}

/// 비교용 경로 조각: `~` 는 HOME, 구분자는 `/`, 끝 `/` 없음, macOS 의 /private/var 와 /private/tmp 는 /var, /tmp 와 같다.
fn segments(path: &str, home: &str, fold: bool) -> Vec<String> {
    let mut text = path.replace('\\', "/");
    if text == "~" || text.starts_with("~/") {
        text = format!("{}{}", home.replace('\\', "/"), &text[1..]);
    }
    let mut squeezed = String::with_capacity(text.len());
    for c in text.chars() {
        if !(c == '/' && squeezed.ends_with('/')) {
            squeezed.push(c);
        }
    }
    if squeezed.len() > 1 && squeezed.ends_with('/') {
        squeezed.pop();
    }
    if let Ok(Some(m)) = PRIVATE.find(&squeezed) {
        squeezed.replace_range(..m.end(), "");
    }
    if fold {
        squeezed = squeezed.to_lowercase();
    }
    squeezed.split('/').map(str::to_string).collect()
}

/// 조각 단위 비교. `*` 는 조각 하나, `**` 는 조각 0개 이상.
fn matches(pattern: &[String], parts: &[String], i: usize, j: usize) -> bool {
    if i == pattern.len() {
        return j == parts.len();
    }
    if pattern[i] == "**" {
        return matches(pattern, parts, i + 1, j) || (j < parts.len() && matches(pattern, parts, i, j + 1));
    }
    j < parts.len() && (pattern[i] == "*" || pattern[i] == parts[j]) && matches(pattern, parts, i + 1, j + 1)
}

/// 자동 실행 종류. 사람 세션이면 None.
/// 제공자가 이미 붙인 `auto` 가 먼저, 그다음 Herdr 창에 열린 세션은 사람, 그다음 사용자 규칙(`auto: null` 은 사람), 마지막이 기본 규칙이다.
/// `rules` 는 `clean_session_rules` 결과, `platform` 은 `process.platform` 글자다.
pub fn auto_kind_of(session: &JsValue, home: &str, rules: &[JsValue], now: f64, platform: &str) -> Option<String> {
    if let Some(a) = session.get("auto").as_str()
        && AUTO_KINDS.iter().any(|k| a.eq_str(k))
    {
        return Some(a.to_utf8_lossy());
    }
    if session.get("herdr").truthy() || !session.get("cwd").truthy() {
        return None;
    }
    let fold = platform == "darwin" || platform == "win32";
    let parts = segments(&to_js_string(session.get("cwd")).to_utf8_lossy(), home, fold);
    let hit = |path: &str| matches(&segments(path, home, fold), &parts, 0, 0);
    // 사용자 규칙의 probe 도 기본 규칙과 같은 크기·조용함 조건을 거친다. auto: null 은 바로 사람 세션이다.
    let own = rules.iter().find(|r| hit(&to_js_string(r.get("path")).to_utf8_lossy()));
    let kind = match own {
        Some(rule) => rule.get("auto").as_str().map(|a| a.to_utf8_lossy()),
        None => DEFAULT_RULES.iter().find(|(p, _)| hit(p)).map(|(_, k)| (*k).to_string()),
    };
    if kind.as_deref() != Some("probe") {
        return kind;
    }
    let idle = now - date_parse(&text_of(session.get("updated"))).unwrap_or(f64::NAN);
    let limit = if session.get("provider").as_str().is_some_and(|p| p.eq_str("codex")) {
        PROBE_MAX_BYTES_CODEX
    } else {
        PROBE_MAX_BYTES_DEFAULT
    };
    let small = matches!(session.get("bytes"), JsValue::Number(b) if *b < limit);
    (small && idle > PROBE_IDLE_MS).then(|| "probe".to_string())
}

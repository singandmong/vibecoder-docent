//! 세션 목록을 보는 규칙(`app/session-view.mjs`, ADR 0085). 웹, 텔레그램 봇, 터미널, 서버가 함께 쓴다.
//! 세션은 서버가 보낸 느슨한 JSON 이라 `JsValue` 로 받는다. 단계 열쇠(host, provider, repo)는 글이라고 본다(글이 아니면 JS 문자열로 바꾼다).
use crate::i18n::{Lang, locale_compare, t};
use crate::js::{JsValue, date_parse, object_prototype_member, to_js_string};

static NULL: JsValue = JsValue::Null;

/// 서버를 켠 컴퓨터 이름(ADR 0101, 0103). 정하면 `host` 없는 세션의 기기 이름이 "이 컴퓨터" 대신 이 이름이다.
/// ponytail: 프로세스 하나에 컴퓨터 하나라 전역 하나. 설정에서 바꿀 수 있어 다시 쓸 수 있다. 시험처럼 정하지 않으면 "이 컴퓨터" 그대로다.
static LOCAL_HOST: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// 서버가 이름을 정하거나 바꿀 때 부른다. 빈 이름은 무시한다.
pub fn set_local_host(name: &str) {
    if !name.is_empty() {
        *LOCAL_HOST.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(name.to_string());
    }
}

/// 정해 둔 이 컴퓨터 이름.
pub fn local_host() -> Option<String> {
    LOCAL_HOST.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// 세션 목록 단계. 이 순서로 골라 들어간다.
pub const LEVELS: [&str; 3] = ["host", "agent", "project"];
pub const LEVEL_LABEL: [(&str, &str); 3] = [("host", "기기"), ("agent", "구동환경"), ("project", "프로젝트")];
/// 자동 실행 종류와 화면 이름.
pub const AUTO_LABEL: [(&str, &str); 4] =
    [("bot", "봇"), ("worker", "워커"), ("orchestration", "오케스트레이션"), ("probe", "짧은 시험")];
pub const AUTO_KINDS: [&str; 4] = ["bot", "worker", "orchestration", "probe"];
/// 구동환경 순서. 많이 쓰는 코딩 에이전트가 먼저, 나머지는 이름순.
pub const AGENT_ORDER: [&str; 6] = ["omp", "claude", "codex", "antigravity", "gemini", "pi"];
const AGENT_LABEL: [(&str, &str); 20] = [
    ("omp", "OMP"),
    ("claude", "Claude Code"),
    ("codex", "Codex"),
    ("antigravity", "Antigravity"),
    ("gemini", "Gemini"),
    ("pi", "pi"),
    ("opencode", "OpenCode"),
    ("goose", "Goose"),
    ("qwen", "Qwen Code"),
    ("kimi", "Kimi"),
    ("copilot", "GitHub Copilot"),
    ("cursor", "Cursor"),
    ("cline", "Cline"),
    ("kiro", "Kiro"),
    ("vibe", "Mistral Vibe"),
    ("auggie", "Auggie"),
    ("kilo", "Kilo Code"),
    ("amp", "Amp"),
    ("junie", "Junie"),
    ("devin", "Devin"),
];
pub const LOCAL_HOST_LABEL: &str = "이 컴퓨터";
pub const NO_PROJECT_LABEL: &str = "프로젝트 없음";
/// 열림을 알 수 없는 세션을 "작업 중"으로 보는 시간. 마지막 출력이 이 안이어야 한다.
pub const WORKING_MS: f64 = 2.0 * 60.0 * 1000.0;

/// `{표}[key]`: 표에 없는 이름은 Object.prototype 멤버가 글이 된다(0.x 가 객체로 둔 표의 특이 동작).
pub(crate) fn lookup(table: &[(&str, &str)], key: &JsValue) -> Option<String> {
    let name = to_js_string(key).to_utf8_lossy();
    match table.iter().find(|(k, _)| *k == name) {
        Some((_, v)) => Some((*v).to_string()),
        None => object_prototype_member(&name),
    }
}

/// `lookup` 의 값 자리가 카탈로그 키인 표. 표에 없는 이름은 `lookup` 과 같이 Object.prototype 멤버.
pub(crate) fn lookup_t(table: &[(&str, &str)], key: &JsValue, lang: Lang) -> Option<String> {
    let name = to_js_string(key).to_utf8_lossy();
    match table.iter().find(|(k, _)| *k == name) {
        Some((_, k)) => Some(t(lang, k).to_string()),
        None => object_prototype_member(&name),
    }
}

/// 단계 이름(`LEVEL_LABEL`)을 `lang` 으로.
pub fn level_label(level: Level, lang: Lang) -> &'static str {
    t(lang, ["session.level.host", "session.level.agent", "session.level.project"][level as usize])
}

/// 자동 실행 종류 이름(`AUTO_LABEL`)을 `lang` 으로. 모르는 종류는 None.
pub fn auto_label(kind: &str, lang: Lang) -> Option<&'static str> {
    const KEYS: [&str; 4] = ["session.auto.bot", "session.auto.worker", "session.auto.orchestration", "session.auto.probe"];
    AUTO_KINDS.iter().position(|k| *k == kind).map(|at| t(lang, KEYS[at]))
}

/// `String(v ?? "")`.
pub(crate) fn text_of(v: &JsValue) -> String {
    if v.is_nullish() { String::new() } else { to_js_string(v).to_utf8_lossy() }
}

pub fn agent_label(id: &JsValue) -> String {
    lookup(&AGENT_LABEL, id).unwrap_or_else(|| text_of(id))
}

pub fn is_auto(s: &JsValue) -> bool {
    s.get("auto").truthy()
}

fn time(value: &JsValue) -> f64 {
    date_parse(&text_of(value)).filter(|t| t.is_finite()).unwrap_or(0.0)
}

/// 작업 중인가. 자동 실행은 아니다. 끝났거나(closed) 열려 있지 않다고 알려진(open === false) 세션도 아니다.
/// 에이전트가 세션을 열어 둔 것으로 알려지면(open === true) 조용히 기다리는 중이어도 작업 중이다(ADR 0100).
/// 열림을 알 수 없는 세션은 마지막 출력이 2분 안이면 작업 중으로 본다.
pub fn is_working(s: &JsValue, now: f64) -> bool {
    if !s.truthy() || is_auto(s) || *s.get("closed") == JsValue::Bool(true) || *s.get("open") == JsValue::Bool(false) {
        return false;
    }
    *s.get("open") == JsValue::Bool(true) || now - time(s.get("updated")) <= WORKING_MS
}

fn key_of(v: &JsValue) -> String {
    text_of(v)
}
pub fn host_key(s: &JsValue) -> String {
    key_of(s.get("host"))
}
pub fn host_label(key: &str) -> String {
    host_label_in(key, Lang::Ko)
}
pub fn host_label_in(key: &str, lang: Lang) -> String {
    match (key, local_host()) {
        ("", Some(name)) => name,
        ("", None) => t(lang, "session.local_host").into(),
        _ => key.into(),
    }
}
pub fn agent_key(s: &JsValue) -> String {
    key_of(s.get("provider"))
}
pub fn project_key(s: &JsValue) -> String {
    key_of(s.get("repo"))
}
pub fn project_label(key: &str) -> String {
    project_label_in(key, Lang::Ko)
}
pub fn project_label_in(key: &str, lang: Lang) -> String {
    if key.is_empty() { t(lang, "session.no_project").into() } else { key.into() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Host,
    Agent,
    Project,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Host, Level::Agent, Level::Project];
    pub fn name(self) -> &'static str {
        LEVELS[self as usize]
    }
    pub fn parse(name: &str) -> Option<Level> {
        Self::ALL.into_iter().find(|l| l.name() == name)
    }
}

/// 단계 값으로 세션 하나의 열쇠.
pub fn level_key(level: Level, s: &JsValue) -> String {
    match level {
        Level::Host => host_key(s),
        Level::Agent => agent_key(s),
        Level::Project => project_key(s),
    }
}

pub fn level_value_label(level: Level, key: &str) -> String {
    level_value_label_in(level, key, Lang::Ko)
}

pub fn level_value_label_in(level: Level, key: &str, lang: Lang) -> String {
    match level {
        Level::Host => host_label_in(key, lang),
        Level::Agent => agent_label(&JsValue::str(key)),
        Level::Project => project_label_in(key, lang),
    }
}

/// 경로를 `~` 로 줄인다. 서버가 붙인 `home`(그 세션을 가진 컴퓨터의 HOME)을 쓴다. Windows 구분자도 `/` 로 본다.
pub fn short_path(s: &JsValue) -> String {
    let cwd = text_of(s.get("cwd")).replace('\\', "/");
    let home = text_of(s.get("home")).replace('\\', "/");
    let home = home.trim_end_matches('/');
    if cwd.is_empty() || home.is_empty() {
        return cwd;
    }
    if cwd == home {
        return "~".into();
    }
    match cwd.strip_prefix(home).filter(|rest| rest.starts_with('/')) {
        Some(rest) => format!("~{rest}"),
        None => cwd,
    }
}

/// 다른 컴퓨터 세션이 하나라도 있는가. 없으면 기기 단계와 기기 표시를 뺀다.
pub fn has_other_hosts(sessions: &[&JsValue]) -> bool {
    sessions.iter().any(|s| s.get("host").truthy())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub key: String,
    pub label: String,
    pub count: usize,
    pub working: usize,
    pub latest: f64,
}

impl Choice {
    pub fn to_js(&self) -> JsValue {
        JsValue::object([
            ("key", JsValue::str(&self.key)),
            ("label", JsValue::str(&self.label)),
            ("count", JsValue::Number(self.count as f64)),
            ("working", JsValue::Number(self.working as f64)),
            ("latest", JsValue::Number(self.latest)),
        ])
    }
}

fn order(level: Level, a: &Choice, b: &Choice, lang: Lang) -> std::cmp::Ordering {
    let by_label = || locale_compare(lang, &a.label, &b.label);
    match level {
        Level::Host => (!a.key.is_empty()).cmp(&!b.key.is_empty()).then_with(by_label),
        Level::Agent => {
            let rank = |key: &str| AGENT_ORDER.iter().position(|k| *k == key).unwrap_or(AGENT_ORDER.len());
            rank(&a.key).cmp(&rank(&b.key)).then_with(by_label)
        }
        // 프로젝트: 작업 중이 있는 것, 최근 활동 순. "프로젝트 없음"은 맨 뒤.
        Level::Project => a
            .key
            .is_empty()
            .cmp(&b.key.is_empty())
            .then((b.working > 0).cmp(&(a.working > 0)))
            .then(b.latest.total_cmp(&a.latest))
            .then_with(by_label),
    }
}

/// 한 단계의 선택지: 열쇠, 이름, 세션 수, 작업 중 수, 최근 활동 시각(ms).
pub fn choices_at(level: Level, sessions: &[&JsValue], now: f64) -> Vec<Choice> {
    choices_at_in(level, sessions, now, Lang::Ko)
}

/// `choices_at` 의 이름과 이름 정렬을 `lang` 으로.
pub fn choices_at_in(level: Level, sessions: &[&JsValue], now: f64, lang: Lang) -> Vec<Choice> {
    // ponytail: 열쇠 찾기는 선형이다. 한 단계의 선택지가 수백을 넘으면 해시 색인.
    let mut list: Vec<Choice> = Vec::new();
    for s in sessions {
        let key = level_key(level, s);
        let at = match list.iter().position(|c| c.key == key) {
            Some(at) => at,
            None => {
                list.push(Choice { label: level_value_label_in(level, &key, lang), key, count: 0, working: 0, latest: 0.0 });
                list.len() - 1
            }
        };
        let entry = &mut list[at];
        entry.count += 1;
        if is_working(s, now) {
            entry.working += 1;
        }
        entry.latest = entry.latest.max(time(s.get("updated")));
    }
    list.sort_by(|a, b| order(level, a, b, lang));
    list
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub level: Level,
    pub key: String,
    pub label: String,
    pub skipped: bool,
}

#[derive(Debug)]
pub struct Drill<'a> {
    pub steps: Vec<Step>,
    /// None 이면 모든 단계를 지났고 `sessions` 가 보여 줄 세션이다.
    pub level: Option<Level>,
    pub choices: Vec<Choice>,
    pub sessions: Vec<&'a JsValue>,
    pub scope: [Option<String>; 3],
}

impl Drill<'_> {
    pub fn to_js(&self) -> JsValue {
        let steps = self.steps.iter().map(|s| {
            JsValue::object([
                ("level", JsValue::str(s.level.name())),
                ("key", JsValue::str(&s.key)),
                ("label", JsValue::str(&s.label)),
                ("skipped", JsValue::Bool(s.skipped)),
            ])
        });
        let pick = |i: usize| self.scope[i].as_deref().map_or(JsValue::Null, JsValue::str);
        JsValue::object([
            ("steps", JsValue::Array(steps.collect())),
            ("level", self.level.map_or(JsValue::Null, |l| JsValue::str(l.name()))),
            ("choices", JsValue::Array(self.choices.iter().map(Choice::to_js).collect())),
            ("sessions", JsValue::Array(self.sessions.iter().map(|s| (*s).clone()).collect())),
            ("scope", JsValue::object([("host", pick(0)), ("agent", pick(1)), ("project", pick(2))])),
        ])
    }
}

/// 드릴다운 한 번 계산. `scope` 는 고른 값(없으면 null), `enabled` 는 켠 단계(`false` 인 단계는 건너뛴다).
/// 단계마다: 고른 값이 있고 목록에 있으면 거르고 다음 단계로, 목록에서 사라졌으면 그 단계부터 고른 값을 지운다.
/// 고르지 않았고 선택지가 하나뿐이면 저절로 들어간다(skipped). 둘 이상이면 그 단계가 지금 고를 단계다.
/// 다른 컴퓨터 세션이 없으면 기기 단계는 늘 건너뛴다.
pub fn drill<'a>(sessions: &'a [JsValue], scope: &JsValue, enabled: &JsValue, now: f64) -> Drill<'a> {
    drill_in(sessions, scope, enabled, now, Lang::Ko)
}

/// `drill` 의 이름을 `lang` 으로.
pub fn drill_in<'a>(sessions: &'a [JsValue], scope: &JsValue, enabled: &JsValue, now: f64, lang: Lang) -> Drill<'a> {
    let mut next: [Option<String>; 3] = [None, None, None];
    let mut steps = Vec::new();
    let mut rest: Vec<&JsValue> = sessions.iter().collect();
    let mut cleared = false;
    let other_hosts = has_other_hosts(&rest);
    for level in Level::ALL {
        if *enabled.get(level.name()) == JsValue::Bool(false) || (level == Level::Host && !other_hosts) {
            continue;
        }
        let choices = choices_at_in(level, &rest, now, lang);
        let picked = if cleared { &NULL } else { scope.get(level.name()).or(&NULL) };
        let found = if *picked == NULL {
            None
        } else {
            choices.iter().find(|c| picked.as_str().is_some_and(|p| p.eq_str(&c.key)))
        };
        if *picked != JsValue::Null && found.is_none() {
            cleared = true;
        }
        let (chosen, skipped) = match (found, choices.as_slice()) {
            (Some(c), _) => (c, false),
            (None, [only]) => (only, true),
            _ => return Drill { steps, level: Some(level), choices, sessions: rest, scope: next },
        };
        if !skipped {
            next[level as usize] = Some(chosen.key.clone());
        }
        steps.push(Step { level, key: chosen.key.clone(), label: chosen.label.clone(), skipped });
        rest.retain(|s| level_key(level, s) == chosen.key);
    }
    Drill { steps, level: None, choices: vec![], sessions: rest, scope: next }
}

/// 세션 정보 한 줄 조각: 기기(다른 컴퓨터가 있을 때만), 구동환경, 프로젝트, 브랜치. 빈 칸은 뺀다.
pub fn session_place(s: &JsValue, show_host: bool) -> Vec<String> {
    session_place_in(s, show_host, Lang::Ko)
}

pub fn session_place_in(s: &JsValue, show_host: bool, lang: Lang) -> Vec<String> {
    [
        if show_host { host_label_in(&host_key(s), lang) } else { String::new() },
        agent_label(&JsValue::str(&agent_key(s))),
        text_of(s.get("repo")),
        text_of(s.get("branch")),
    ]
    .into_iter()
    .filter(|p| !p.is_empty())
    .collect()
}

/// 화면에 보일 세션 제목을 세션 코드와 제목으로 나눈 것(ADR 0101). `app/session-view.mjs` 의 `splitTitle` 과 같다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitTitle {
    /// 맨 앞의 세션 코드(`GW`, `T19R2`). 없으면 None.
    pub code: Option<String>,
    pub title: String,
}

/// 폰에서 네모로 보이는 사설 영역 글자(nerd font 아이콘)를 빼고 공백을 하나로 줄인 뒤, 맨 앞의 `CODE: ` 를 코드로 뗀다.
/// CODE 는 대문자로 시작하는 2~12자 대문자, 숫자, 하이픈이다. omp 가 붙인 제목(아이콘 글자로 시작)이거나 CODE 에 숫자가 있을 때만 코드로 본다.
/// 그래서 사람이 쓴 `API: 정리` 는 제목 그대로다. 떼고 나서 비면 코드로 보지 않는다.
pub fn split_title(title: &str) -> SplitTitle {
    let private = |c: char| matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{10FFFF}');
    let had_icon = title.chars().any(private);
    let plain = title.chars().filter(|c| !private(*c)).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((code, rest)) = plain.split_once(": ") {
        let is_code = (2..=12).contains(&code.len())
            && code.starts_with(|c: char| c.is_ascii_uppercase())
            && code.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
            && (had_icon || code.bytes().any(|b| b.is_ascii_digit()));
        if is_code && !rest.is_empty() {
            return SplitTitle { code: Some(code.to_string()), title: rest.to_string() };
        }
    }
    SplitTitle { code: None, title: plain }
}

#[cfg(test)]
mod tests {
    use super::{SplitTitle, split_title};

    fn split(code: Option<&str>, title: &str) -> SplitTitle {
        SplitTitle { code: code.map(str::to_string), title: title.to_string() }
    }

    #[test]
    fn split_title_takes_omp_codes_and_codes_with_a_digit() {
        assert_eq!(split_title("\u{F0B7B} GW: 카카오 게이트웨이"), split(Some("GW"), "카카오 게이트웨이"));
        assert_eq!(split_title("\u{F017F} T19R2: Windows 검토"), split(Some("T19R2"), "Windows 검토"));
        assert_eq!(split_title("CCC-204: 서비스 워커"), split(Some("CCC-204"), "서비스 워커"));
        // 아이콘 없이 숫자 없는 말머리와 이모지 머리는 제목 그대로다.
        assert_eq!(split_title("API: 정리"), split(None, "API: 정리"));
        assert_eq!(split_title("💽 DISK: 디스크 경고"), split(None, "💽 DISK: 디스크 경고"));
        // 코드만 있으면 비우지 않는다.
        assert_eq!(split_title("\u{F0B7B} GW:"), split(None, "GW:"));
        assert_eq!(split_title("\u{E0A0}  두  칸 "), split(None, "두 칸"));
    }
}

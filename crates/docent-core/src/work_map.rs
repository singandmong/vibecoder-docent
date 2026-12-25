//! 작업 지도(ADR 0094 1절)의 사실 구조와 이음.
//! 어댑터 층(`docent-transcripts`)이 사실마다 그 사실이 나온 틀의 `key` 를 싣고,
//! 코어가 `[ref:ID]` 가 붙은 정규화 전사(`Prepared::transcript`)의 틀에서 같은 `key` 를 찾아 ref 와 턴을 붙인다.
//! 지도 렌더, 결정 고르기, 넘침 처리는 이 모듈의 S1 몫이다.
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use crate::evidence::frames;
use crate::js::{date_parse, prefix16, to_iso_string, trim, utf16_len};
use crate::trim::split_turns;

/// 편집마다 캐시하는 닻 후보 줄 수(2절).
pub const ANCHOR_LINES: usize = 3;
/// 닻 후보 줄의 최소 길이(공백을 뺀 글자 수).
pub const ANCHOR_MIN_CHARS: usize = 12;
/// 닻이 없을 때 쓰는 대체 조각의 최대 바이트(UTF-8).
pub const SNIPPET_MAX_BYTES: usize = 1024;

/// 어댑터 층과 전사 층이 모은 사실. 렌더 전 구조이고 `join` 으로 ref 와 턴이 붙는다.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkFacts {
    /// 고친 파일의 편집 한 번씩(등장 순서).
    pub edits: Vec<EditFact>,
    /// 읽기만 한 파일 경로(중복 없이). 지도에는 고친 파일을 뺀 개수만 쓴다.
    pub reads: Vec<String>,
    /// 읽기 호출 하나씩의 경로와 시각. 알림 카드가 본다.
    pub opened: Vec<(String, Option<String>)>,
    /// 명령 실행(등장 순서). 같은 명령의 마지막 결과만 남기는 일은 S1 이 한다.
    pub runs: Vec<RunFact>,
    /// 할 일, 계획 도구의 상태 하나씩(등장 순서). `open` 은 마지막 상태를 본다.
    pub todos: Vec<TodoFact>,
    /// 결정 후보. 어댑터는 규칙 3, 5, 전사 층(S1)은 규칙 1, 2, 4 를 넣는다.
    pub decisions: Vec<DecisionFact>,
}

/// 파일 편집 한 번.
#[derive(Debug, Clone, PartialEq)]
pub struct EditFact {
    /// 편집 호출 틀의 `key`.
    pub key: String,
    /// 원본 기록의 시각 글(가공 전).
    pub ts: Option<String>,
    /// 서브에이전트 이름. 본 에이전트면 None.
    pub agent: Option<String>,
    /// 도구가 쓴 경로. 어댑터가 도구의 작업 폴더를 알면 절대 경로로 풀어 둔다. 작업 폴더 기준 상대화와 표시(flag)는 S1 이 한다.
    pub path: String,
    pub change: Change,
    /// 새 글에서 공백을 뺀 길이가 `ANCHOR_MIN_CHARS` 이상인 줄, 앞에서부터 최대 `ANCHOR_LINES` 개.
    pub anchors: Vec<String>,
    /// 새 글의 앞쪽 `SNIPPET_MAX_BYTES` 이하(글자 경계에서 자름). 편집 전문은 두지 않는다.
    pub snippet: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Create,
    Modify,
    Delete,
}

/// 명령 실행 한 번. 결과(ok, 에러, 없음)는 전사 층이 `result_key` 틀의 글에서 읽는다.
#[derive(Debug, Clone, PartialEq)]
pub struct RunFact {
    /// 호출 틀(`→`)의 `key`.
    pub call_key: String,
    /// 결과 틀(`⇒`)의 `key`. 결과가 없으면 None.
    pub result_key: Option<String>,
    pub ts: Option<String>,
    pub agent: Option<String>,
    /// 가린 명령 글(가리기는 어댑터, 100자 자르기는 렌더). 어댑터 층이 없으면 도구 이름.
    pub cmd: String,
}

impl RunFact {
    /// 지도 줄 ref 로 먼저 볼 key: 결과가 있으면 `result_key`, 없으면 `call_key`.
    pub fn ref_key(&self) -> &str {
        self.result_key.as_deref().unwrap_or(&self.call_key)
    }
}

/// 할 일 목록이나 계획 한 번(그 시점의 전체 상태).
#[derive(Debug, Clone, PartialEq)]
pub struct TodoFact {
    pub key: String,
    pub ts: Option<String>,
    pub agent: Option<String>,
    pub items: Vec<TodoItem>,
    /// 항목 없이 글로 낸 계획(예: 계획 확정 도구의 본문).
    pub plan: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TodoItem {
    pub text: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoStatus {
    Pending,
    InProgress,
    Done,
}

/// 결정 후보 하나. 턴, 시각, ref 는 `key` 틀에서 붙는다.
#[derive(Debug, Clone, PartialEq)]
pub struct DecisionFact {
    /// 결정 글이 든 틀의 `key`(규칙 1, 2 는 사용자 답 틀).
    pub key: String,
    pub rule: Rule,
    pub by: By,
    pub agent: Option<String>,
    /// 160자 자르기와 한 줄 누르기는 렌더가 한다.
    pub what: String,
    /// 에이전트 결정은 이유. 사용자 결정(규칙 1, 2)은 고른 답.
    pub why: Option<String>,
}

/// ADR 0094 "결정 고르기" 규칙 번호. 한 턴에 하나만 남길 때 이 순서로 고른다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    /// 1. 질문 도구와 그 답.
    Ask = 1,
    /// 2. 짧은 사용자 승인.
    Approval = 2,
    /// 3. 바꾸는 도구 바로 앞의 에이전트 글.
    BeforeChange = 3,
    /// 4. 이유 표지가 있는 에이전트 글.
    Reason = 4,
    /// 5. 계획, 할 일 목록.
    Plan = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    User,
    Agent,
}

/// 전사 틀 하나의 자리. 글과 ref 는 색인을 만든 전사를 빌린다.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed<'a> {
    pub reference: &'a str,
    /// `split_turns` 의 턴 번호. 1부터 세고, 첫 `## user` 앞 머리의 틀은 0. 전사 알림 "앞 N턴"은 1..=N 이다.
    pub turn: usize,
    pub text: &'a str,
    pub role: String,
    pub agent: Option<String>,
    pub ts: Option<String>,
}

/// `key` 로 틀을 찾는 색인. 입력은 `[ref:ID]` 가 붙은 `Prepared::transcript` 다.
pub struct FrameIndex<'a> {
    /// 문서 순서의 틀(ref 없는 틀은 뺀다). 전사 층 수집이 이것을 차례로 읽는다.
    pub frames: Vec<Placed<'a>>,
    /// key → `frames` 자리. 같은 key 가 두 번 나오면 어느 쪽인지 몰라 None.
    by_key: HashMap<String, Option<usize>>,
    /// `frames` 와 같은 자리의 key.
    keys: Vec<String>,
    /// `## user` 로 시작하는 턴 수.
    pub turns: usize,
}

impl<'a> FrameIndex<'a> {
    pub fn new(md: &'a str) -> Self {
        let turns = split_turns(md).turns;
        // 각 턴 첫 줄의 바이트 위치(턴 줄은 `md` 를 빌린 조각이다).
        let starts: Vec<usize> = turns
            .iter()
            .map(|t| t[0].as_ptr() as usize - md.as_ptr() as usize)
            .collect();
        let mut frames_out = Vec::new();
        let mut keys = Vec::new();
        let mut by_key: HashMap<String, Option<usize>> = HashMap::new();
        for frame in frames(md) {
            let Some(reference) = frame.reference else { continue };
            let text = |k: &str| frame.meta.get(k).as_str().map(|s| s.to_utf8_lossy());
            let Some(key) = text("key") else { continue };
            let i = frames_out.len();
            by_key
                .entry(key.clone())
                .and_modify(|slot| *slot = None)
                .or_insert(Some(i));
            keys.push(key);
            frames_out.push(Placed {
                reference,
                turn: starts.partition_point(|&s| s <= frame.start),
                text: frame.text,
                role: text("role").unwrap_or_default(),
                agent: text("agent").filter(|a| !a.is_empty()),
                ts: text("timestamp").filter(|t| !t.is_empty()),
            });
        }
        Self { frames: frames_out, by_key, keys, turns: turns.len() }
    }

    /// 전사에 하나뿐인 틀이면 그 자리. 빠졌거나(정규화가 잘라 냄) 겹치면 None.
    pub fn place(&self, key: &str) -> Option<&Placed<'a>> {
        self.pos(key).map(|i| &self.frames[i])
    }

    fn pos(&self, key: &str) -> Option<usize> {
        self.by_key.get(key).copied().flatten()
    }

    /// 이 색인의 `frames` 를 빌린 틀의 문서 순서.
    fn ordinal(&self, p: &Placed<'_>) -> usize {
        (p as *const Placed<'_> as usize - self.frames.as_ptr() as usize) / std::mem::size_of::<Placed<'_>>()
    }
}

/// ref 와 턴이 붙은 사실.
#[derive(Debug, Default)]
pub struct Joined<'a> {
    /// 틀이 없어도 그대로 남는다.
    pub edits: Vec<EditFact>,
    pub reads: Vec<String>,
    pub runs: Vec<JoinedRun<'a>>,
    pub todos: Vec<(TodoFact, Option<&'a Placed<'a>>)>,
    /// 틀을 찾은 결정만 남는다(근거로 열 수 없는 결정은 싣지 않는다).
    pub decisions: Vec<(DecisionFact, &'a Placed<'a>)>,
}

#[derive(Debug)]
pub struct JoinedRun<'a> {
    pub fact: RunFact,
    /// 지도 줄의 ref 와 턴: `result_key` 틀, 없으면 `call_key` 틀. 둘 다 없으면 None(ref 없이 남김).
    pub at: Option<&'a Placed<'a>>,
    /// 결과 틀. ok, 에러, 결과 없음은 이 글로 정한다.
    pub result: Option<&'a Placed<'a>>,
}

/// 사실에 ref 와 턴을 붙인다. `frames()` 에 없는 key 는 files 는 그대로, runs 는 ref 없이, decisions 는 뺀다.
pub fn join<'a>(facts: WorkFacts, index: &'a FrameIndex<'a>) -> Joined<'a> {
    let runs = facts
        .runs
        .into_iter()
        .map(|fact| {
            let result = fact.result_key.as_deref().and_then(|k| index.place(k));
            let at = result.or_else(|| index.place(&fact.call_key));
            JoinedRun { fact, at, result }
        })
        .collect();
    Joined {
        edits: facts.edits,
        reads: facts.reads,
        runs,
        todos: facts
            .todos
            .into_iter()
            .map(|t| {
                let at = index.place(&t.key);
                (t, at)
            })
            .collect(),
        decisions: facts
            .decisions
            .into_iter()
            .filter_map(|d| index.place(&d.key).map(|at| (d, at)))
            .collect(),
    }
}

// ───────── 지도 만들기 ─────────

/// 첫 메시지의 지도 구간 머리.
pub const MAP_HEADING: &str = "## 작업 지도 (세션 앞쪽 색인과 바꾼 파일, 데이터)";
/// 후속 질문의 갱신 구간 머리. 본문은 `WorkMap::tail` 이고 구간 상한 합이 3,200자라 4,000자 안이다.
pub const UPDATE_HEADING: &str = "## 작업 지도 갱신 (바꾼 파일, 실행, 남은 것, 데이터)";
const GUIDE: &str = "앱이 기록에서 뽑은 색인이에요. 줄의 글은 기록에서 옮긴 것이에요.";
const REQUESTS_HEAD: &str = "요청";
const DECISIONS_HEAD: &str = "결정";
const FILES_HEAD: &str = "바꾼 파일";
const RUNS_HEAD: &str = "실행과 검증";
const OPEN_HEAD: &str = "남은 것";

/// 구간 상한(UTF-16). 구간 사이 줄바꿈 5개를 더해 지도 전체가 12,000자다.
const HEAD_MAX: usize = 1_300;
const REQUESTS_MAX: usize = 2_000;
const DECISIONS_MAX: usize = 5_495;
const FILES_MAX: usize = 1_200;
const RUNS_MAX: usize = 1_200;
const OPEN_MAX: usize = 800;

const PER_TURN: usize = 3;
const REQUEST_TEXT: usize = 80;
const DECISION_TEXT: usize = 160;
const CMD_TEXT: usize = 100;
const APPROVAL_MAX: usize = 40;
/// 이유와 결론 표지(규칙 3 의 `why`, 규칙 4). 세션 언어와 화면 언어가 다를 수 있어 세 언어를 늘 함께 본다.
/// 인과 어미는 오탐이 적은 `므로` 만 둔다(`~서`, `~니까`, `since` 는 잡담과 시간 표현에도 흔하다).
pub const REASON_MARKERS: [&str; 27] = [
    "때문에", "대신", "하기로", "로 정했", "이유는", "결론은", "기각", "잘못이었", "미뤘", "므로", "because", "instead",
    "decided", "rather than", "so that", "therefore", "concluded", "so we ", "因为", "改为", "决定", "而不是", "所以",
    "由于", "结论", "否决", "推迟",
];
const COMPACTED: &str = "(여기서 이전 대화가 요약되고 압축됨)";

const SECRET_NAMES: [&str; 13] = [
    ".env", ".envrc", ".npmrc", ".netrc", ".pypirc", ".pgpass", ".htpasswd", "auth.json", "hosts.yml", "kubeconfig", ".zshrc",
    ".bashrc", ".profile",
];
const SECRET_PREFIXES: [&str; 5] = [".env.", "id_rsa", "id_ed25519", "id_ecdsa", "credentials"];
const SECRET_SUFFIXES: [&str; 8] = [".pem", ".key", ".p8", ".p12", ".pfx", ".jks", ".keystore", ".tfvars"];
/// 이름을 낙타 표기와 `.`, `_`, `-` 로 나눈 조각이 이 낱말이거나, 이 낱말로 시작하거나 끝나면 잡는다(`apitoken`, `clientSecret`).
const SECRET_WORDS: [&str; 9] =
    ["secret", "secrets", "credential", "credentials", "token", "tokens", "password", "passwords", "tfstate"];
/// 소스 확장자 예외에서 비밀 낱말 옆에 있어도 다른 조각으로 치지 않는 낱말(`secret_key.rb`).
const KEY_WORDS: [&str; 2] = ["key", "keys"];
const SECRET_DIRS: [&str; 6] = [".git", ".ssh", ".aws", ".gnupg", ".kube", ".docker"];
/// 이 확장자의 소스 코드는 비밀 낱말과 다른 조각이 섞인 이름(`token_stream.rs`, `tokenizer.rs`)이면 낱말 규칙에서 뺀다.
/// 확장자를 뺀 이름이 비밀 낱말뿐이면(`secrets.ts`, `password.ts`) 뺄 수 없다.
const CODE_EXTS: [&str; 22] = [
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "java", "kt", "swift", "rb", "c", "h", "cpp", "hpp", "cc", "cs",
    "php", "sh", "scala",
];

/// 이름을 `.`, `_`, `-` 와 낙타 표기(`clientSecret`, `APIToken`)로 나누고 소문자로 바꾼 조각.
fn name_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    for piece in name.split(['.', '_', '-']) {
        let chars: Vec<char> = piece.chars().collect();
        let mut start = 0;
        for i in 1..chars.len() {
            let (p, c) = (chars[i - 1], chars[i]);
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            if c.is_uppercase() && (p.is_lowercase() || p.is_ascii_digit() || (p.is_uppercase() && next_lower)) {
                words.push(chars[start..i].iter().collect::<String>().to_lowercase());
                start = i;
            }
        }
        if start < chars.len() {
            words.push(chars[start..].iter().collect::<String>().to_lowercase());
        }
    }
    words
}

/// 이름이나 위치로 본 비밀값 파일(ADR 0094 2절, 소문자 비교). 내용 검사(`PRIVATE KEY`)는 파일을 읽는 쪽이 한다.
pub fn is_secret_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    let Some((&name, dirs)) = parts.split_last() else { return false };
    let lower = name.to_lowercase();
    if dirs.iter().any(|d| SECRET_DIRS.contains(&d.to_lowercase().as_str()))
        || SECRET_NAMES.contains(&lower.as_str())
        || SECRET_PREFIXES.iter().any(|p| lower.starts_with(p))
        || SECRET_SUFFIXES.iter().any(|s| lower.ends_with(s))
    {
        return true;
    }
    let is_word = |w: &str| SECRET_WORDS.contains(&w);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && CODE_EXTS.contains(&ext.to_lowercase().as_str()) => {
            let words = name_words(stem);
            words.iter().any(|w| is_word(w)) && words.iter().all(|w| is_word(w) || KEY_WORDS.contains(&w.as_str()))
        }
        _ => name_words(name)
            .iter()
            .any(|w| SECRET_WORDS.iter().any(|s| w.starts_with(s) || w.ends_with(s))),
    }
}

/// 지도를 만들 때 세션 밖에서 정해지는 값.
pub struct MapContext<'a> {
    /// 전사의 `- 작업 폴더:` 값.
    pub cwd: Option<&'a str>,
    /// 시각에 더할 이 컴퓨터의 UTC 오프셋(분). 머리에도 적는다.
    pub offset_min: i64,
    /// 어댑터 층 사실이 있는 세션(이 컴퓨터의 omp, pi, Claude, Codex). 아니면 실행 줄을 도구 이름으로 쓴다.
    pub adapter: bool,
    /// 다른 컴퓨터 세션.
    pub remote: bool,
}

/// 렌더한 지도. 구간마다 소제목을 포함하고, 비면 빈 글이다.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkMap {
    pub head: String,
    pub requests: String,
    pub decisions: String,
    pub files: String,
    pub runs: String,
    pub open: String,
}

impl WorkMap {
    /// 첫 메시지의 `## 작업 지도` 구간. 담을 줄이 없으면 머리째 빈 글.
    pub fn render(&self) -> String {
        let body = [&self.requests, &self.decisions, &self.files, &self.runs, &self.open];
        if body.iter().all(|s| s.is_empty()) {
            return String::new();
        }
        let mut out = format!("{MAP_HEADING}\n{}", self.head);
        for s in body.into_iter().filter(|s| !s.is_empty()) {
            out.push('\n');
            out.push_str(s);
        }
        out
    }

    /// 후속 질문 갱신 본문(바꾼 파일, 실행, 남은 것). 머리는 `UPDATE_HEADING`.
    pub fn tail(&self) -> String {
        let parts: Vec<&str> = [&self.files, &self.runs, &self.open]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .collect();
        parts.join("\n")
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Ok,
    Error,
    Missing,
    Unknown,
}

struct RunLine<'a> {
    cmd: String,
    outcome: Outcome,
    at: Option<&'a Placed<'a>>,
    ts: Option<String>,
}

/// 전사 층에서 읽은 것.
struct Scan<'a> {
    decisions: Vec<DecisionFact>,
    runs: Vec<RunLine<'a>>,
    pending: Vec<(String, &'a Placed<'a>)>,
    compacted: Vec<usize>,
}

/// 줄마다 앞 공백과 서브에이전트 표시(`│`)를 뺀 글.
fn clean(text: &str) -> String {
    text.lines()
        .map(|l| {
            let l = l.trim_start();
            l.strip_prefix('│').map_or(l, str::trim_start)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn outcome(result: &str) -> Outcome {
    let head = clean(result);
    let head = head.lines().next().unwrap_or("");
    let words: Vec<&str> = head.split_whitespace().collect();
    // 어댑터 틀은 `⇒ <이름> ok, N줄` 과 `⇒ <이름> 에러`. 원문을 싣는 틀(Antigravity)의 `not ok` 는 에러다.
    if head.ends_with(" 에러") || words.windows(2).any(|w| w == ["not", "ok"]) {
        Outcome::Error
    } else if words.get(2).is_some_and(|w| w.trim_end_matches(',') == "ok") {
        Outcome::Ok
    } else {
        Outcome::Unknown
    }
}

/// 문장 끝(`.`, `!`, `?` 다음 공백이나 끝, 전각 부호, 줄바꿈)으로 나눈다.
fn sentences(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let end = match c {
            '\n' => Some((i, i + 1)),
            '。' | '！' | '？' => Some((i + c.len_utf8(), i + c.len_utf8())),
            '.' | '!' | '?' if it.peek().is_none_or(|&(_, n)| n.is_whitespace()) => Some((i + 1, i + 1)),
            _ => None,
        };
        if let Some((e, next)) = end {
            let t = s[start..e].trim();
            if !t.is_empty() {
                out.push(t);
            }
            start = next;
        }
    }
    let t = s[start..].trim();
    if !t.is_empty() {
        out.push(t);
    }
    out
}

fn has_reason(s: &str) -> bool {
    let lower = s.to_lowercase();
    REASON_MARKERS.iter().any(|m| lower.contains(m))
}

/// 한 줄로 누르고 `<!--` 를 풀고 `max`(UTF-16)에서 자른다.
fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ").replace("<!--", "< !--");
    if utf16_len(&flat) > max {
        format!("{}…", prefix16(&flat, max - 1))
    } else {
        flat
    }
}

fn fmt_ts(ts: Option<&str>, offset_min: i64) -> Option<String> {
    let iso = to_iso_string(date_parse(ts?)? + offset_min as f64 * 60_000.0)?;
    Some(format!("{} {}", iso.get(5..10)?, iso.get(11..16)?))
}

/// `턴 N (MM-DD HH:MM)` 에서 있는 것만.
fn when(turn: Option<usize>, ts: Option<&str>, offset_min: i64) -> String {
    let turn = turn.filter(|&t| t > 0).map(|t| format!("턴 {t}"));
    let ts = fmt_ts(ts, offset_min).map(|t| format!("({t})"));
    [turn, ts].into_iter().flatten().collect::<Vec<_>>().join(" ")
}

fn cite(at: Option<&Placed<'_>>) -> String {
    at.map(|p| format!(" [ref:{}]", p.reference)).unwrap_or_default()
}

fn section(head: &str, lines: &[String]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    format!("{head}\n{}", lines.join("\n"))
}

fn fits(head: &str, lines: &[String], max: usize) -> bool {
    utf16_len(&section(head, lines)) <= max
}

/// 넘치면 앞쪽을 빼고 "(앞 N개 생략)"을 남긴다.
fn keep_recent(head: &str, lines: Vec<String>, max: usize) -> String {
    let lens: Vec<usize> = lines.iter().map(|l| utf16_len(l) + 1).collect();
    let mut rest: usize = utf16_len(head) + lens.iter().sum::<usize>();
    for n in 0..=lines.len() {
        let marker = (n > 0).then(|| format!("(앞 {n}개 생략)"));
        if rest + marker.as_deref().map_or(0, |m| utf16_len(m) + 1) <= max || n == lines.len() {
            let kept: Vec<String> = marker.into_iter().chain(lines.into_iter().skip(n)).collect();
            return section(head, &kept);
        }
        rest -= lens.get(n).copied().unwrap_or(0);
    }
    String::new()
}

/// 뺀 줄이 있으면 끝에 "(N개 생략)"을 붙인다. `total` 은 빼기 전 줄 수.
fn mark_omitted(mut lines: Vec<String>, total: usize) -> Vec<String> {
    if total > lines.len() {
        lines.push(format!("({}개 생략)", total - lines.len()));
    }
    lines
}

/// 넘치면 k 번째마다 하나만 남기고 "(N개 생략)"을 적는다. 앞뒤 어느 쪽도 우대하지 않는다.
/// `total` 은 앞 단계에서 빼기 전 줄 수(빼지 않았으면 `lines.len()`).
fn thin(head: &str, lines: Vec<String>, max: usize, total: usize) -> String {
    for k in 1..=lines.len().max(2) {
        let kept = mark_omitted(lines.iter().step_by(k).cloned().collect(), total);
        if fits(head, &kept, max) || (k > 1 && kept.len() <= 2) {
            return section(head, &kept);
        }
    }
    section(head, &mark_omitted(lines, total))
}

fn scan<'a>(index: &'a FrameIndex<'a>) -> Scan<'a> {
    let frames = &index.frames;
    let mut s = Scan { decisions: vec![], runs: vec![], pending: vec![], compacted: vec![] };
    let decision = |i: usize, rule: Rule, by: By, what: &str, why: Option<String>| DecisionFact {
        key: index.keys[i].clone(),
        rule,
        by,
        agent: None,
        what: what.into(),
        why,
    };
    for (i, p) in frames.iter().enumerate() {
        let next = frames.get(i + 1);
        match p.role.as_str() {
            "system" if p.text.contains(COMPACTED) => s.compacted.push(p.turn),
            "assistant" => {
                let text = clean(p.text);
                // 도구 호출 틀은 `→ 이름(인자)` 다. 이름에 공백이 없을 때만 호출로 읽는다(`→ 다음 단계: ...` 같은 글은 글이다).
                let call = text
                    .strip_prefix("→ ")
                    .and_then(|c| c.split_once('('))
                    .filter(|(n, _)| !n.is_empty() && !n.contains(char::is_whitespace));
                if let Some((name, _)) = call {
                    let question = text.lines().find_map(|l| l.strip_prefix("질문: "));
                    let result = next.filter(|n| n.role == "tool" && clean(n.text).starts_with("⇒ "));
                    let answer = result
                        .map(|r| clean(r.text))
                        .filter(|r| r.lines().next().is_some_and(|h| h.ends_with(" 사용자 답:")));
                    match (question, answer) {
                        (Some(q), Some(a)) => {
                            let a = a.lines().skip(1).collect::<Vec<_>>().join(" ");
                            s.decisions.push(decision(i + 1, Rule::Ask, By::User, q, Some(a)));
                        }
                        (Some(q), None) if result.is_none() => s.pending.push((q.into(), p)),
                        _ => s.runs.push(RunLine {
                            cmd: name.into(),
                            outcome: result.map_or(Outcome::Missing, |r| outcome(r.text)),
                            at: Some(result.unwrap_or(p)),
                            ts: p.ts.clone(),
                        }),
                    }
                    continue;
                }
                let parts = sentences(&text);
                let approval = next.filter(|n| {
                    n.role == "user" && utf16_len(trim(n.text)) <= APPROVAL_MAX && text.trim_end().ends_with(['?', '？'])
                });
                if let Some(n) = approval {
                    let q = parts.last().copied().unwrap_or("");
                    s.decisions.push(decision(i + 1, Rule::Approval, By::User, q, Some(trim(n.text).into())));
                } else if parts.iter().any(|t| has_reason(t)) {
                    // 첫 문장이 `what`, 그 뒤 표지가 든 첫 문장이 `why`(규칙 3 과 같다). 첫 문장만 표지가 있으면 `why` 는 없다.
                    let why = parts[1..].iter().find(|t| has_reason(t)).map(|w| w.to_string());
                    s.decisions.push(decision(i, Rule::Reason, By::Agent, parts[0], why));
                }
            }
            _ => {}
        }
    }
    s
}

/// 턴 안에서 고르는 차례: 사용자 결정(규칙 1, 2), 표지가 든 줄(규칙 4, 이유가 붙은 규칙 3), 나머지(이유 없는 규칙 3, 규칙 5).
/// 같은 차례면 마지막 것이 먼저다. 이유 없는 편집 앞 예고가 턴 끝 정리 글을 밀어내지 않게 한다.
fn rank(d: &DecisionFact) -> u8 {
    match d.rule {
        Rule::Ask | Rule::Approval => 0,
        Rule::Reason => 1,
        Rule::BeforeChange if d.why.is_some() => 1,
        Rule::BeforeChange | Rule::Plan => 2,
    }
}

struct Picked<'a> {
    fact: DecisionFact,
    at: &'a Placed<'a>,
    ord: usize,
}

fn decision_line(d: &Picked<'_>, offset_min: i64) -> String {
    let agent = d.fact.agent.as_deref().or(d.at.agent.as_deref());
    let who = match d.fact.by {
        By::User => "사용자",
        By::Agent => "에이전트",
    };
    let who = agent.map_or_else(|| who.to_string(), |a| format!("{who}({})", one_line(a, 40)));
    let what = one_line(&d.fact.what, DECISION_TEXT);
    let why = d.fact.why.as_deref().map(|w| one_line(w, DECISION_TEXT));
    let body = match (d.fact.by, why) {
        (By::User, Some(a)) => format!("\"{what}\" → \"{a}\""),
        (By::User, None) => format!("\"{what}\""),
        (By::Agent, Some(w)) => format!("{}. 이유: {w}", what.trim_end_matches(['.', '。'])),
        (By::Agent, None) => what,
    };
    format!("- {}, {who}: {body}{}", when(Some(d.at.turn), d.at.ts.as_deref(), offset_min), cite(Some(d.at)))
}

fn decisions_section(index: &FrameIndex<'_>, all: Vec<(DecisionFact, &Placed<'_>)>, cut: usize, offset_min: i64) -> String {
    let mut all: Vec<Picked<'_>> = all
        .into_iter()
        .map(|(fact, at)| Picked { ord: index.ordinal(at), fact, at })
        // 승인은 질문 틀(답 바로 앞 틀)의 턴으로 거른다. 사용자 답은 늘 새 턴을 열기 때문이다.
        .filter(|d| {
            let turn = if d.fact.rule == Rule::Approval { index.frames[d.ord.saturating_sub(1)].turn } else { d.at.turn };
            (1..=cut).contains(&turn)
        })
        .collect();
    // 한 블록은 한 번만, 앞 규칙이 이긴다.
    all.sort_by_key(|d| (d.ord, d.fact.rule));
    all.dedup_by(|a, b| a.ord == b.ord);
    let mut turns: Vec<Vec<Picked<'_>>> = Vec::new();
    for d in all {
        match turns.last_mut() {
            Some(t) if t[0].at.turn == d.at.turn => t.push(d),
            _ => turns.push(vec![d]),
        }
    }
    let render = |turns: &[Vec<Picked<'_>>]| -> Vec<String> {
        turns.iter().flatten().map(|d| decision_line(d, offset_min)).collect()
    };
    // 턴당 3개. 넘치면 1단계로 턴당 둘, 그다음 하나로 낮춘다. 고르는 차례는 `rank`, 같은 차례면 마지막 것부터, 문서 순서로 되돌린다.
    let mut total = 0;
    for keep in [PER_TURN, 2, 1] {
        for t in &mut turns {
            t.sort_by_key(|d| (rank(&d.fact), Reverse(d.ord)));
            t.truncate(keep);
            t.sort_by_key(|d| d.ord);
        }
        let lines = render(&turns);
        if keep == PER_TURN {
            total = lines.len();
        }
        let lines = mark_omitted(lines, total);
        if fits(DECISIONS_HEAD, &lines, DECISIONS_MAX) {
            return section(DECISIONS_HEAD, &lines);
        }
    }
    // 2단계: 규칙 4 로만 걸린 줄을 뺀다. 그러면 남는 줄이 없을 때는 건너뛴다. 3단계: 고르게 솎는다.
    if turns.iter().any(|t| t[0].fact.rule != Rule::Reason) {
        turns.retain(|t| t[0].fact.rule != Rule::Reason);
    }
    thin(DECISIONS_HEAD, render(&turns), DECISIONS_MAX, total)
}

/// 작업 폴더 기준 상대 경로와 "작업 폴더 밖" 여부.
fn display_path(path: &str, cwd: Option<&str>) -> (String, bool) {
    let Some(cwd) = cwd.map(|c| c.trim_end_matches(['/', '\\'])) else { return (path.into(), false) };
    if let Some(rel) = path.strip_prefix(cwd).and_then(|r| r.strip_prefix(['/', '\\'])) {
        return (rel.into(), false);
    }
    let absolute = path.starts_with(['/', '\\', '~']) || path.get(1..2) == Some(":");
    (path.into(), absolute || path == ".." || path.starts_with("../") || path.starts_with("..\\"))
}

struct FileRow<'a> {
    path: &'a str,
    first: Change,
    last: Change,
    edits: usize,
    last_ts: Option<&'a str>,
}

fn files_section(edits: &[EditFact], reads: &[String], ctx: &MapContext<'_>) -> String {
    let mut rows: Vec<FileRow<'_>> = Vec::new();
    // ponytail: 편집마다 선형 탐색, 파일이 수천 개면 HashMap 으로.
    for e in edits {
        let ts = e.ts.as_deref();
        match rows.iter().position(|r| r.path == e.path) {
            Some(i) => {
                let mut r = rows.remove(i);
                r.last = e.change;
                r.edits += 1;
                r.last_ts = ts.or(r.last_ts);
                rows.push(r);
            }
            None => rows.push(FileRow { path: &e.path, first: e.change, last: e.change, edits: 1, last_ts: ts }),
        }
    }
    let mut lines: Vec<String> = rows
        .iter()
        .map(|r| {
            let (shown, outside) = display_path(r.path, ctx.cwd);
            let change = match (r.first, r.last) {
                (_, Change::Delete) => "삭제",
                (Change::Create, _) => "생성",
                _ => "수정",
            };
            let last = fmt_ts(r.last_ts, ctx.offset_min).map(|t| format!(", 마지막 {t}")).unwrap_or_default();
            let mut line = format!("- {} {change} {}번{last}", one_line(&shown, 300), r.edits);
            if outside {
                line.push_str(" (작업 폴더 밖)");
            }
            if is_secret_path(r.path) {
                line.push_str(" (비밀값 파일, 내용 생략)");
            }
            line
        })
        .collect();
    let edited: HashSet<&str> = rows.iter().map(|r| r.path).collect();
    let read_only = reads.iter().filter(|p| !edited.contains(p.as_str())).collect::<HashSet<_>>().len();
    if read_only > 0 {
        lines.push(format!("- 읽기만 한 파일 {read_only}개"));
    }
    let head = ctx.cwd.map_or_else(|| FILES_HEAD.to_string(), |c| format!("{FILES_HEAD} (작업 폴더 {} 기준)", one_line(c, 300)));
    keep_recent(&head, lines, FILES_MAX)
}

/// 전사 층과 어댑터 층 사실로 지도를 만든다. `md` 는 `[ref:ID]` 가 붙은 `Prepared::transcript`, `cut` 은 `trim_plan` 의 값이다.
/// 요청과 결정은 줄인 앞 턴(1..=cut)에서만 뽑고, 바꾼 파일, 실행, 남은 것은 세션 전체에서 뽑는다.
pub fn build_map(md: &str, mut facts: WorkFacts, cut: usize, ctx: &MapContext<'_>) -> WorkMap {
    let index = FrameIndex::new(md);
    let scanned = scan(&index);
    facts.decisions.extend(scanned.decisions);
    let joined = join(facts, &index);
    let off = ctx.offset_min;

    // 머리와 notes.
    let tz = format!("UTC{}{:02}:{:02}", if off < 0 { '-' } else { '+' }, off.abs() / 60, off.abs() % 60);
    let mut head = vec![format!("{GUIDE} 시각은 이 컴퓨터 시간({tz})이에요.")];
    if cut > 0 {
        head.push(format!("앞 {cut}턴은 전사에서 줄였어요. 아래 요청과 결정은 그 {cut}턴에서 뽑았어요."));
    }
    let mut compacted = scanned.compacted;
    compacted.dedup();
    for t in compacted {
        let at = if t > 0 { format!("턴 {t}") } else { "세션 앞".into() };
        head.push(format!("{at}에서 앞 대화가 요약되어 압축됐어요. 그 앞은 요약 안의 내용만 남아요."));
    }
    if ctx.remote {
        head.push("파일은 다른 컴퓨터에 있어요. 이 컴퓨터에서 읽지 않아요.".into());
    } else if !ctx.adapter {
        head.push("이 세션 종류에서는 바꾼 파일을 알 수 없어요.".into());
    }
    let head = one_line_block(&head.join("\n"), HEAD_MAX - utf16_len(MAP_HEADING) - 1);

    // 요청: 줄인 턴마다 첫 사용자 틀.
    let mut requests = Vec::new();
    let mut last_turn = 0;
    for p in index.frames.iter().filter(|p| p.role == "user" && (1..=cut).contains(&p.turn)) {
        if p.turn != last_turn {
            last_turn = p.turn;
            let w = when(Some(p.turn), p.ts.as_deref(), off);
            requests.push(format!("- {w}: {}{}", one_line(p.text, REQUEST_TEXT), cite(Some(p))));
        }
    }

    // 실행: 어댑터가 있으면 명령, 없으면 도구 이름. 같은 명령은 마지막 것만.
    let runs: Vec<RunLine<'_>> = if ctx.adapter {
        joined
            .runs
            .into_iter()
            .map(|r| RunLine {
                outcome: match (&r.fact.result_key, r.result) {
                    (None, _) => Outcome::Missing,
                    (Some(_), Some(p)) => outcome(p.text),
                    (Some(_), None) => Outcome::Unknown,
                },
                ts: r.fact.ts.or_else(|| r.at.and_then(|p| p.ts.clone())),
                cmd: r.fact.cmd,
                at: r.at,
            })
            .collect()
    } else {
        scanned.runs
    };
    let mut seen = HashSet::new();
    let mut runs: Vec<RunLine<'_>> = runs.into_iter().rev().filter(|r| seen.insert(r.cmd.clone())).collect();
    runs.reverse();
    let run_when = |r: &RunLine<'_>| when(r.at.map(|p| p.turn), r.ts.as_deref(), off);
    let run_lines = runs
        .iter()
        .map(|r| {
            let result = match r.outcome {
                Outcome::Ok => " → ok",
                Outcome::Error => " → 에러",
                Outcome::Missing => " → 결과 없음",
                Outcome::Unknown => "",
            };
            let w = run_when(r);
            let w = if w.is_empty() { String::new() } else { format!("{w}: ") };
            format!("- {w}{}{result}{}", one_line(&r.cmd, CMD_TEXT), cite(r.at))
        })
        .collect();

    // 남은 것: 결과 없는 호출, 답을 기다리는 질문, 마지막 편집 뒤 실패, 할 일 마지막 상태.
    // 넘치면 앞부터 빼므로 오래된 결과 없는 호출이 먼저 빠지고 할 일이 끝까지 남는다.
    let mut missing = Vec::new();
    let mut failed = Vec::new();
    let last_edit = joined.edits.iter().filter_map(|e| index.pos(&e.key)).max();
    for r in &runs {
        let after = match (r.at, last_edit) {
            (_, None) => true,
            (Some(p), Some(e)) => index.ordinal(p) > e,
            (None, Some(_)) => false,
        };
        let (label, out) = match r.outcome {
            Outcome::Error if after => ("실패한 실행", &mut failed),
            Outcome::Missing => ("결과 없는 호출", &mut missing),
            _ => continue,
        };
        let w = run_when(r);
        let w = if w.is_empty() { String::new() } else { format!(" {w}") };
        out.push(format!("- {label}{w}: {}{}", one_line(&r.cmd, CMD_TEXT), cite(r.at)));
    }
    let mut open = missing;
    for (q, p) in &scanned.pending {
        open.push(format!("- 답을 기다리는 질문: {}{}", one_line(q, DECISION_TEXT), cite(Some(p))));
    }
    open.append(&mut failed);
    // 할 일: 에이전트마다(본 에이전트 None, 서브에이전트 이름) 항목이 있는 마지막 목록. 계획만 낸 호출은 건너뛴다.
    let mut agents: Vec<Option<&str>> = Vec::new();
    for (t, _) in &joined.todos {
        if !agents.contains(&t.agent.as_deref()) {
            agents.push(t.agent.as_deref());
        }
    }
    for a in agents {
        let Some((todo, _)) = joined.todos.iter().rev().find(|(t, _)| t.agent.as_deref() == a && !t.items.is_empty()) else {
            continue;
        };
        let who = a.map_or_else(String::new, |a| format!("({})", one_line(a, 40)));
        for item in todo.items.iter().filter(|i| i.status != TodoStatus::Done) {
            let state = if item.status == TodoStatus::InProgress { "진행 중" } else { "대기" };
            open.push(format!("- 할 일{who}: {} ({state})", one_line(&item.text, DECISION_TEXT)));
        }
    }

    let request_count = requests.len();
    WorkMap {
        head,
        requests: thin(REQUESTS_HEAD, requests, REQUESTS_MAX, request_count),
        decisions: decisions_section(&index, joined.decisions, cut, off),
        files: files_section(&joined.edits, &joined.reads, ctx),
        runs: keep_recent(RUNS_HEAD, run_lines, RUNS_MAX),
        open: keep_recent(OPEN_HEAD, open, OPEN_MAX),
    }
}

/// 줄마다 한 줄로 누르고 전체를 `max` 에서 자른다.
fn one_line_block(text: &str, max: usize) -> String {
    let lines: Vec<String> = text.lines().map(|l| one_line(l, max)).collect();
    let joined = lines.join("\n");
    if utf16_len(&joined) > max { format!("{}…", prefix16(&joined, max - 1)) } else { joined }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{MarkOpts, SourceWriter, prepare_evidence};
    use crate::js::parse;

    /// 틀 하나를 만들고 (블록, key).
    fn block(w: &mut SourceWriter, id: &str, role: &str, body: &str) -> (String, String) {
        let entry = parse(&format!(r#"{{"uuid":"{id}","timestamp":"2026-03-01T00:00:{id}Z"}}"#)).unwrap();
        let b = w
            .mark_parts(&entry, body, MarkOpts { role: Some(role), ..Default::default() })
            .unwrap();
        let key = b.meta.get("key").as_str().unwrap().to_utf8_lossy();
        (b.block, key)
    }

    fn run(call: &str, result: Option<&str>) -> RunFact {
        RunFact {
            call_key: call.into(),
            result_key: result.map(Into::into),
            ts: None,
            agent: None,
            cmd: "npm test".into(),
        }
    }

    fn decision(key: &str) -> DecisionFact {
        DecisionFact {
            key: key.into(),
            rule: Rule::BeforeChange,
            by: By::Agent,
            agent: None,
            what: "쿠키로 바꾼다".into(),
            why: None,
        }
    }

    /// 머리 틀 하나, 턴 둘. 두 번째 턴에 호출과 결과, 같은 글이 두 번(등장 횟수로 key 가 다름).
    fn fixture() -> (String, [String; 6]) {
        let mut w = SourceWriter::new("t", None);
        let (h, kh) = block(&mut w, "00", "system", "세션 정보");
        let (u1, k1) = block(&mut w, "01", "user", "로그인 바꿔 줘");
        let (a1, ka) = block(&mut w, "02", "assistant", "→ bash");
        let (u2, k2) = block(&mut w, "03", "user", "## user\n테스트 돌려 줘");
        let (r1, kr) = block(&mut w, "04", "tool", "⇒ bash ok, 3줄");
        let (r2, kr2) = block(&mut w, "04", "tool", "⇒ bash ok, 3줄");
        let md = format!(
            "# 세션\n\n{h}\n\n## user\n\n{u1}\n\n## assistant\n\n{a1}\n\n## user\n\n{u2}\n\n## assistant\n\n{r1}\n\n{r2}\n"
        );
        let prepared = prepare_evidence(&md, "sess").unwrap();
        (prepared.transcript, [kh, k1, ka, k2, kr, kr2])
    }

    #[test]
    fn work_map_places_keys_on_turns() {
        let (md, [kh, k1, ka, k2, kr, kr2]) = fixture();
        let index = FrameIndex::new(&md);
        // 틀 안의 `## user` 줄은 턴을 나누지 않는다.
        assert_eq!(index.turns, 2);
        let turn = |k: &str| index.place(k).unwrap().turn;
        assert_eq!(
            [turn(&kh), turn(&k1), turn(&ka), turn(&k2), turn(&kr), turn(&kr2)],
            [0, 1, 1, 2, 2, 2]
        );
        let p = index.place(&k1).unwrap();
        assert_eq!(p.text, "로그인 바꿔 줘");
        assert_eq!(p.role, "user");
        assert_eq!(p.ts.as_deref(), Some("2026-03-01T00:00:01Z"));
        assert!(crate::evidence::is_ref_id(p.reference));
        assert_ne!(index.place(&kr).unwrap().reference, index.place(&kr2).unwrap().reference);
    }

    #[test]
    fn work_map_join_uses_result_key_then_call_key() {
        let (md, [_, _, ka, _, kr, _]) = fixture();
        let index = FrameIndex::new(&md);
        let facts = WorkFacts {
            runs: vec![run(&ka, Some(&kr)), run(&ka, None), run(&ka, Some("gone")), run("gone", Some("gone"))],
            ..Default::default()
        };
        let j = join(facts, &index);
        let at: Vec<_> = j.runs.iter().map(|r| r.at.map(|p| p.reference)).collect();
        let call = index.place(&ka).unwrap().reference;
        let result = index.place(&kr).unwrap().reference;
        assert_eq!(at, [Some(result), Some(call), Some(call), None]);
        assert_eq!(j.runs[0].result.unwrap().text, "⇒ bash ok, 3줄");
        assert!(j.runs[2].result.is_none());
        assert_eq!(j.runs[3].fact.cmd, "npm test");
        assert_eq!(j.runs[0].fact.ref_key(), kr);
        assert_eq!(j.runs[1].fact.ref_key(), ka);
    }

    #[test]
    fn work_map_join_missing_keys_keep_files_drop_decisions() {
        let (md, [_, k1, ..]) = fixture();
        let index = FrameIndex::new(&md);
        let edit = EditFact {
            key: "gone".into(),
            ts: None,
            agent: Some("sub".into()),
            path: "/w/src/a.rs".into(),
            change: Change::Modify,
            anchors: vec![],
            snippet: String::new(),
        };
        let todo = TodoFact { key: "gone".into(), ts: None, agent: None, items: vec![], plan: Some("계획".into()) };
        let facts = WorkFacts {
            edits: vec![edit.clone()],
            reads: vec!["/w/b.rs".into()],
            todos: vec![todo],
            decisions: vec![decision(&k1), decision("gone")],
            ..Default::default()
        };
        let j = join(facts, &index);
        assert_eq!(j.edits, [edit]);
        assert_eq!(j.reads, ["/w/b.rs"]);
        assert!(j.todos[0].1.is_none());
        assert_eq!(j.decisions.len(), 1);
        assert_eq!(j.decisions[0].0.key, k1);
        assert_eq!(j.decisions[0].1.turn, 1);
    }

    #[test]
    fn work_map_duplicate_key_is_unplaced() {
        let (md, [_, k1, ..]) = fixture();
        // 바깥 생산자가 틀을 되풀이하면 같은 key 가 둘이라 어느 쪽인지 모른다.
        let close = "<!-- /docent-source -->";
        let user1 = md
            .match_indices("<!-- docent-source {")
            .map(|(i, _)| &md[i..])
            .find(|s| s[..s.find('\n').unwrap()].contains(k1.as_str()))
            .map(|s| &s[..s.find(close).unwrap() + close.len()])
            .unwrap();
        let index = FrameIndex::new(&md);
        let doubled = format!("{md}\n{user1}\n");
        assert!(index.place(&k1).is_some());
        assert!(FrameIndex::new(&doubled).place(&k1).is_none());
    }

    #[test]
    fn work_map_untrimmed_header_only_transcript() {
        // `## user` 가 없으면 모든 틀이 머리(턴 0)다.
        let mut w = SourceWriter::new("t", None);
        let (b, k) = block(&mut w, "09", "assistant", "혼자 말");
        let md = prepare_evidence(&format!("# 세션\n\n{b}\n"), "sess").unwrap().transcript;
        let index = FrameIndex::new(&md);
        assert_eq!(index.turns, 0);
        assert_eq!(index.place(&k).unwrap().turn, 0);
    }

    /// 틀을 차례로 쌓는 전사. 모든 틀 시각은 01:00Z(오프셋 540 이면 03-01 10:00).
    struct Doc {
        w: SourceWriter,
        md: String,
        n: usize,
    }

    impl Doc {
        fn new() -> Self {
            Self { w: SourceWriter::new("t", None), md: "# 세션\n\n- 작업 폴더: /w\n".into(), n: 0 }
        }
        fn head(&mut self, h: &str) -> &mut Self {
            self.md.push_str(&format!("\n## {h}\n\n"));
            self
        }
        fn frame(&mut self, role: &str, body: &str) -> String {
            self.n += 1;
            let entry = parse(&format!(r#"{{"uuid":"u{}","timestamp":"2026-03-01T01:00:00.000Z"}}"#, self.n)).unwrap();
            let b = self.w.mark_parts(&entry, body, MarkOpts { role: Some(role), ..Default::default() }).unwrap();
            self.md.push_str(&b.block);
            self.md.push('\n');
            b.meta.get("key").as_str().unwrap().to_utf8_lossy()
        }
        fn prepared(&self) -> String {
            prepare_evidence(&self.md, "sess").unwrap().transcript
        }
    }

    fn ctx(adapter: bool) -> MapContext<'static> {
        MapContext { cwd: Some("/w"), offset_min: 540, adapter, remote: false }
    }

    #[test]
    fn work_map_trim_plan_matches_notice() {
        let md: String = (0..20).map(|i| format!("## user\n\n질문 {i}\n\n## assistant\n\n{}\n", "가".repeat(200))).collect();
        let (cut, recent) = crate::trim::trim_plan(&md, 2000);
        let trimmed = crate::trim::trim_transcript(&md, 2000);
        assert!(cut > 0);
        assert_eq!(cut + recent, 20);
        assert!(trimmed.contains(&format!("앞 {cut}턴은 사용자가 한 말만 남기고 줄였어요. 마지막 {recent}턴은 그대로예요.")));
        assert_eq!(crate::trim::trim_plan("## user\n\nhi\n", 100), (0, 1));
    }

    #[test]
    fn work_map_transcript_layer_runs_and_notes() {
        let golden = parse(include_str!("../../../tests/golden/transcripts/omp/basic.json")).unwrap();
        let md = golden.get("expected").get("markdown").as_str().unwrap().to_utf8_lossy();
        let md = prepare_evidence(&md, "sess").unwrap().transcript;
        let map = build_map(&md, WorkFacts::default(), 0, &ctx(false));
        assert!(map.requests.is_empty() && map.decisions.is_empty());
        assert!(map.head.contains("UTC+09:00"));
        assert!(map.head.contains("턴 2에서 앞 대화가 요약되어 압축됐어요."));
        assert!(map.head.contains("이 세션 종류에서는 바꾼 파일을 알 수 없어요."));
        let runs: Vec<&str> = map.runs.lines().map(|l| l.split(" [ref:").next().unwrap()).collect();
        assert_eq!(
            runs,
            [
                "실행과 검증",
                "- 턴 1 (03-01 09:00): read → ok",
                "- 턴 1 (03-01 09:00): bash → 에러",
                "- 턴 1 (03-01 09:00): glob → 결과 없음"
            ]
        );
        assert!(map.open.contains("- 실패한 실행 턴 1 (03-01 09:00): bash [ref:s_"));
        assert!(map.open.contains("- 결과 없는 호출 턴 1 (03-01 09:00): glob [ref:s_"));
        assert!(map.render().starts_with(MAP_HEADING));
        // 줄인 앞 턴이 있으면 그 턴의 요청을 색인한다.
        let cut = build_map(&md, WorkFacts::default(), 2, &ctx(false));
        assert!(cut.requests.contains("- 턴 1 (03-01 09:00): 파일 구조를 확인해 줘 [ref:s_"));
        assert!(cut.requests.contains("- 턴 2 (03-01 09:00): 스킬 지시 본문 [ref:s_"));
        assert!(cut.head.contains("앞 2턴은 전사에서 줄였어요."));
    }

    #[test]
    fn work_map_decision_overflow_keeps_last_user_decision() {
        // 잘린 턴 40개, 턴마다 이유 표지 글 셋. 39턴의 질문에 40턴 첫 발화가 답한다.
        let mut d = Doc::new();
        for t in 1..=41 {
            d.head("user");
            d.frame("user", if t == 40 { "응, 둘 다" } else { "다음 거 해 줘" });
            d.head("assistant");
            for k in 0..3 {
                d.frame("assistant", &format!("{}{t}-{k} 방식으로 바꿨다. 기존 경로가 느렸기 때문에 바꿨다.", "가".repeat(120)));
            }
            if t == 39 {
                d.frame("assistant", "이메일도 남길까요?");
            }
        }
        let md = d.prepared();
        let map = build_map(&md, WorkFacts::default(), 40, &ctx(false));
        assert!(utf16_len(&map.decisions) <= DECISIONS_MAX);
        assert!(
            map.decisions.contains("- 턴 40 (03-01 10:00), 사용자: \"이메일도 남길까요?\" → \"응, 둘 다\" [ref:s_"),
            "{}",
            map.decisions
        );
        assert!(utf16_len(&map.render()) <= 12_000);
        // 질문이 줄인 마지막 턴(39)이면 답이 턴 40 이어도 승인이 남는다.
        let edge = build_map(&md, WorkFacts::default(), 39, &ctx(false));
        assert!(edge.decisions.contains("사용자: \"이메일도 남길까요?\" → \"응, 둘 다\""), "{}", edge.decisions);
        // 넘치지 않으면 턴당 마지막 셋과 이유가 남는다.
        let small = build_map(&md, WorkFacts::default(), 1, &ctx(false));
        assert_eq!(small.decisions.lines().count(), 4);
        assert!(small.decisions.contains("1-0 방식으로 바꿨다. 이유: 기존 경로가 느렸기 때문에 바꿨다."));
    }

    #[test]
    fn work_map_decision_overflow_reason_only_thins() {
        // 잘린 턴 40개, 턴마다 이유 글 하나. 규칙 4 뿐이어도 구간이 남고 생략 줄이 붙는다.
        let mut d = Doc::new();
        for t in 1..=40 {
            d.head("user");
            d.frame("user", "다음 거 해 줘");
            d.head("assistant");
            d.frame("assistant", &format!("{}{t} 방식으로 바꿨다. 기존 경로가 느렸기 때문에 바꿨다.", "가".repeat(120)));
        }
        let map = build_map(&d.prepared(), WorkFacts::default(), 40, &ctx(false));
        assert!(utf16_len(&map.decisions) <= DECISIONS_MAX);
        assert!(map.decisions.starts_with(DECISIONS_HEAD), "{}", map.decisions);
        let last = map.decisions.lines().last().unwrap();
        assert!(last.starts_with('(') && last.ends_with("개 생략)"), "{last}");
    }

    #[test]
    fn work_map_reason_markers_catch_conclusions() {
        // 결론, 잘못과 기각, 미룸, 인과 어미 `므로`, 영어와 중국어 표지. 표지 없는 글은 빠진다.
        let texts = [
            "자료를 다 읽었다. 결론은 사본만 옮기는 것이다.",
            "앞서 고른 방식은 잘못이었다. 그 방식은 이미 기각했다.",
            "남은 단계는 다음 배포 뒤로 미뤘다.",
            "시험이 통과했다. 크레딧이 모자라므로 다른 모델로 잇는다.",
            "The probe finished. Therefore the cache stays on disk.",
            "检查完毕。所以保留旧接口。",
            "파일을 열어 보았다. 다음 단계로 넘어간다.",
        ];
        let mut d = Doc::new();
        for t in texts {
            d.head("user");
            d.frame("user", "다음");
            d.head("assistant");
            d.frame("assistant", t);
        }
        let map = build_map(&d.prepared(), WorkFacts::default(), texts.len(), &ctx(false));
        for want in [
            "에이전트: 자료를 다 읽었다. 이유: 결론은 사본만 옮기는 것이다.",
            "에이전트: 앞서 고른 방식은 잘못이었다. 이유: 그 방식은 이미 기각했다.",
            "에이전트: 남은 단계는 다음 배포 뒤로 미뤘다. [ref:",
            "에이전트: 시험이 통과했다. 이유: 크레딧이 모자라므로 다른 모델로 잇는다.",
            "에이전트: The probe finished. 이유: Therefore the cache stays on disk.",
            "에이전트: 检查完毕. 이유: 所以保留旧接口。",
        ] {
            assert!(map.decisions.contains(want), "{want}\n{}", map.decisions);
        }
        assert!(!map.decisions.contains("파일을 열어"), "{}", map.decisions);
    }

    #[test]
    fn work_map_turn_prefers_marked_lines_then_last() {
        // 한 턴에 이유 없는 편집 앞 예고 넷, 이유 붙은 예고 하나, 턴 끝 정리 글(규칙 4) 하나.
        // 셋을 고를 때 표지가 든 둘이 먼저 들고, 남은 한 자리는 이유 없는 것 중 마지막이 갖는다.
        let mut d = Doc::new();
        d.head("user");
        d.frame("user", "고쳐 줘");
        d.head("assistant");
        let plain: Vec<String> = (0..4).map(|k| d.frame("assistant", &format!("예고 {k}"))).collect();
        let why = d.frame("assistant", "예고 이유");
        d.frame("assistant", "다 고쳤다. 결론은 설정 파일만 바꾸는 것이다.");
        let md = d.prepared();
        let mut decisions: Vec<DecisionFact> =
            plain.iter().enumerate().map(|(k, key)| DecisionFact { what: format!("예고 {k}"), ..decision(key) }).collect();
        decisions.push(DecisionFact { what: "캐시를 끈다".into(), why: Some("느려지므로 끈다".into()), ..decision(&why) });
        let map = build_map(&md, WorkFacts { decisions, ..Default::default() }, 1, &ctx(true));
        let lines: Vec<&str> = map.decisions.lines().skip(1).map(|l| l.split(", 에이전트: ").nth(1).unwrap()).collect();
        let lines: Vec<&str> = lines.iter().map(|l| l.split(" [ref:").next().unwrap()).collect();
        assert_eq!(
            lines,
            ["예고 3", "캐시를 끈다. 이유: 느려지므로 끈다", "다 고쳤다. 이유: 결론은 설정 파일만 바꾸는 것이다."],
            "{}",
            map.decisions
        );
    }

    #[test]
    fn work_map_decision_overflow_tries_two_per_turn() {
        // 턴마다 이유 글 셋이면 넘치고 둘이면 맞는 크기. 턴당 둘(마지막 둘)이 남고 생략 줄이 붙는다.
        let mut d = Doc::new();
        for t in 1..=10 {
            d.head("user");
            d.frame("user", "다음 거 해 줘");
            d.head("assistant");
            for k in 0..3 {
                d.frame("assistant", &format!("{}{t}-{k} 방식으로 바꿨다. 기존 경로가 느렸기 때문에 바꿨다.", "가".repeat(100)));
            }
        }
        let map = build_map(&d.prepared(), WorkFacts::default(), 10, &ctx(false));
        assert!(utf16_len(&map.decisions) <= DECISIONS_MAX);
        assert_eq!(map.decisions.lines().count(), 1 + 20 + 1, "{}", map.decisions);
        assert!(map.decisions.ends_with("(10개 생략)"), "{}", map.decisions);
        assert!(map.decisions.contains("1-1 방식") && map.decisions.contains("1-2 방식") && !map.decisions.contains("1-0 방식"));
    }

    #[test]
    fn work_map_call_shape_and_outcome() {
        // `→ ` 로 시작해도 `→ 이름(` 꼴이 아니면 도구 호출이 아니다.
        let mut d = Doc::new();
        d.head("user");
        d.frame("user", "정리해 줘");
        d.head("assistant");
        d.frame("assistant", "→ 다음 단계: 경로 정리(느린 쪽)");
        let map = build_map(&d.prepared(), WorkFacts::default(), 0, &ctx(false));
        assert!(map.runs.is_empty() && map.open.is_empty(), "{map:?}");
        assert!(outcome("⇒ bash ok, 3줄") == Outcome::Ok);
        assert!(outcome("⇒ not ok 1 - login test") == Outcome::Error);
        assert!(outcome("⇒ bash 에러\n  fail") == Outcome::Error);
        assert!(outcome("⇒ all good, okay") == Outcome::Unknown);
        assert!(outcome("⇒ build looks ok") == Outcome::Unknown);
    }

    #[test]
    fn work_map_adapter_files_runs_open() {
        let mut d = Doc::new();
        d.head("user");
        d.frame("user", "고쳐 줘");
        d.head("assistant");
        let (kc1, kr1) = (d.frame("assistant", "→ bash(테스트)"), d.frame("tool", "⇒ bash 에러\n  fail"));
        let ke = d.frame("assistant", "→ edit(고침)");
        let (kc2, kr2) = (d.frame("assistant", "→ bash(테스트)"), d.frame("tool", "⇒ bash ok, 1줄"));
        let kc3 = d.frame("assistant", "→ bash(빌드)");
        let md = d.prepared();
        let edit = |key: &str, path: &str, change| EditFact {
            key: key.into(),
            ts: Some("2026-03-01T01:00:00.000Z".into()),
            agent: None,
            path: path.into(),
            change,
            anchors: vec![],
            snippet: String::new(),
        };
        let run = |c: &str, r: Option<&str>, cmd: &str| RunFact { cmd: cmd.into(), ..run(c, r) };
        let todo = |items: Vec<(&str, TodoStatus)>| TodoFact {
            key: "gone".into(),
            ts: None,
            agent: None,
            items: items.into_iter().map(|(t, status)| TodoItem { text: t.into(), status }).collect(),
            plan: None,
        };
        let facts = WorkFacts {
            opened: vec![],
            edits: vec![
                edit(&ke, "/w/src/a.rs", Change::Modify),
                edit("x", "/w/.env", Change::Create),
                edit("y", "/etc/hosts", Change::Modify),
                edit("gone", "/w/src/a.rs", Change::Modify),
            ],
            reads: vec!["/w/src/a.rs".into(), "/w/b.rs".into()],
            runs: vec![run(&kc1, Some(&kr1), "npm test"), run(&kc2, Some(&kr2), "npm test"), run(&kc3, None, "npm run build")],
            todos: vec![
                todo(vec![("a", TodoStatus::Pending)]),
                TodoFact { agent: Some("sub".into()), ..todo(vec![("x", TodoStatus::Pending)]) },
                todo(vec![("a", TodoStatus::Done), ("b", TodoStatus::InProgress), ("c", TodoStatus::Pending)]),
                // 마지막 호출이 계획만 있어도 앞선 목록이 남은 것이다.
                TodoFact { plan: Some("계획".into()), ..todo(vec![]) },
            ],
            decisions: vec![],
        };
        let map = build_map(&md, facts, 0, &ctx(true));
        assert_eq!(
            map.files,
            "바꾼 파일 (작업 폴더 /w 기준)\n\
             - .env 생성 1번, 마지막 03-01 10:00 (비밀값 파일, 내용 생략)\n\
             - /etc/hosts 수정 1번, 마지막 03-01 10:00 (작업 폴더 밖)\n\
             - src/a.rs 수정 2번, 마지막 03-01 10:00\n\
             - 읽기만 한 파일 1개"
        );
        let runs: Vec<&str> = map.runs.lines().map(|l| l.split(" [ref:").next().unwrap()).collect();
        assert_eq!(
            runs,
            ["실행과 검증", "- 턴 1 (03-01 10:00): npm test → ok", "- 턴 1 (03-01 10:00): npm run build → 결과 없음"]
        );
        let open: Vec<&str> = map.open.lines().map(|l| l.split(" [ref:").next().unwrap()).collect();
        assert_eq!(
            open,
            [
                "남은 것",
                "- 결과 없는 호출 턴 1 (03-01 10:00): npm run build",
                "- 할 일: b (진행 중)",
                "- 할 일: c (대기)",
                "- 할 일(sub): x (대기)"
            ]
        );
        assert!(!map.head.contains("알 수 없어요"));
        assert_eq!(map.tail(), [map.files.as_str(), &map.runs, &map.open].join("\n"));
    }

    #[test]
    fn work_map_overflow_keeps_recent_and_sanitizes() {
        assert_eq!(build_map("", WorkFacts::default(), 0, &ctx(true)).render(), "");
        let edits = (0..100)
            .map(|i| EditFact {
                key: "k".into(),
                ts: None,
                agent: None,
                path: format!("/w/src/file-{i}<!--x\ny.rs"),
                change: Change::Modify,
                anchors: vec![],
                snippet: String::new(),
            })
            .collect();
        let map = build_map("", WorkFacts { edits, ..Default::default() }, 0, &ctx(true));
        assert!(utf16_len(&map.files) <= FILES_MAX);
        let lines: Vec<&str> = map.files.lines().collect();
        assert!(lines[1].starts_with("(앞 ") && lines[1].ends_with("개 생략)"));
        assert_eq!(*lines.last().unwrap(), "- src/file-99< !--x y.rs 수정 1번");
    }

    #[test]
    fn work_map_secret_paths() {
        for p in [".ENV", "a/.env.local", "x/id_rsa.pub", "k/server.PEM", "/h/.ssh/config", "my_secret.txt", "prod.tfstate.backup", "Credentials.json", "c:\\u\\.aws\\config", "token.json", "gh_token", "api-tokens.txt", ".npmrc", "db-password"] {
            assert!(is_secret_path(p), "{p}");
        }
        // 검토 재현 사례와 이름 전체가 비밀 낱말인 소스 파일, 붙여 쓴 꼴(`secretary` 는 `secret` 으로 시작한다).
        for p in ["config/credentials.py", "src/secrets.ts", "config/secret_key.rb", "clientSecret.json", "apitoken.txt", "credentialsbackup.json", "src/auth/password.ts", "APIToken.txt", "secretary.md"] {
            assert!(is_secret_path(p), "{p}");
        }
        for p in ["src/env.rs", "README.md", "src/keyboard.rs", "environment.ts", ".github/ci.yml", "src/tokenizer.rs", "token_stream.rs", "password_reset.ts", "passwordless.ts", "clientSecret.ts", "key.rs"] {
            assert!(!is_secret_path(p), "{p}");
        }
    }
}

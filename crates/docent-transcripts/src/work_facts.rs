//! 어댑터 층 사실 수집(ADR 0094 1절, S2). 전사 순회가 틀을 쓸 때 그 틀의 `key` 로 사실을 적는다.
//! 도구 이름 표는 이 파일에만 둔다. 지도 렌더, 상대 경로, 표시(flag)는 코어(S1)가 한다.
use std::collections::HashSet;
use std::path::{Component, Path};
use std::sync::LazyLock;

use docent_core::js::JsValue;
use docent_core::work_map::{
    ANCHOR_LINES, ANCHOR_MIN_CHARS, By, Change, DecisionFact, EditFact, REASON_MARKERS, Rule, RunFact,
    SNIPPET_MAX_BYTES, TodoFact, TodoItem, TodoStatus, WorkFacts, is_secret_path,
};
use fancy_regex::{Captures, Regex};

use crate::val::{as_string, elem_str, is_s};

/// 도구 호출 하나와 그 틀의 key. 결과가 없으면 `result`, `result_key` 가 None.
pub struct Call<'a> {
    pub key: Option<String>,
    pub result_key: Option<String>,
    pub ts: Option<String>,
    pub name: &'a str,
    pub args: &'a JsValue,
    /// 결과 메시지(omp: `message`, Claude: `tool_result` 블록, Codex: `payload`).
    pub result: Option<&'a JsValue>,
}

/// 전사 순회 하나(본 에이전트 또는 서브에이전트 하나)의 사실 수집기.
pub struct Collector {
    /// 거짓이면 아무것도 모으지 않는다(전사만 찍는 길).
    on: bool,
    facts: WorkFacts,
    cwd: Option<String>,
    agent: Option<String>,
    /// 규칙 3 후보: 같은 assistant 구간에서 바로 앞에 쓴 텍스트 틀 (key, 글).
    pending: Option<(String, String)>,
    /// 이 세션에서 읽거나 고친 경로. 쓰기 도구가 새 파일인지 가를 때 쓴다.
    touched: HashSet<String>,
}

impl Collector {
    pub fn new(cwd: Option<String>, agent: Option<String>) -> Self {
        Self { on: true, facts: WorkFacts::default(), cwd, agent, pending: None, touched: HashSet::new() }
    }

    /// 모으지 않는 수집기.
    pub fn off() -> Self {
        Self { on: false, ..Self::new(None, None) }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// 사용자, 시스템 구간이 시작되면 규칙 3 후보를 버린다.
    pub fn boundary(&mut self) {
        self.pending = None;
    }

    /// assistant 텍스트 틀.
    pub fn text(&mut self, key: Option<String>, text: &str) {
        if self.on {
            self.pending = key.map(|k| (k, text.to_string()));
        }
    }

    /// 다른 수집기(서브에이전트)의 사실을 합친다.
    pub fn absorb(&mut self, sub: WorkFacts) {
        let f = &mut self.facts;
        f.edits.extend(sub.edits);
        for r in sub.reads {
            if !f.reads.contains(&r) {
                f.reads.push(r);
            }
        }
        f.runs.extend(sub.runs);
        f.todos.extend(sub.todos);
        f.decisions.extend(sub.decisions);
    }

    /// 규칙 5(계획의 첫 등장과 마지막 상태)를 붙여 사실을 돌려준다. 이 수집기의 에이전트 할 일만 본다
    /// (서브에이전트 것은 그 수집기가 이미 냈다). 마지막 상태는 항목이 있는 마지막 할 일이다.
    pub fn finish(mut self) -> WorkFacts {
        let own: Vec<&TodoFact> = self.facts.todos.iter().filter(|t| t.agent == self.agent).collect();
        let first = own.first().copied();
        let last = own.iter().rev().find(|t| !t.items.is_empty()).or(own.last()).copied();
        let mut picks = vec![];
        picks.extend(first);
        picks.extend(last.filter(|l| !first.is_some_and(|f| std::ptr::eq(f, *l))));
        let mut plans = Vec::new();
        for t in picks {
            let what = t.plan.clone().unwrap_or_else(|| {
                t.items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>().join(", ")
            });
            if what.trim().is_empty() {
                continue;
            }
            plans.push(DecisionFact {
                key: t.key.clone(),
                rule: Rule::Plan,
                by: By::Agent,
                agent: self.agent.clone(),
                what,
                why: None,
            });
        }
        self.facts.decisions.extend(plans);
        self.facts
    }

    /// 경로를 도구의 작업 폴더 기준 절대 경로로 풀고 `.`, `..` 를 글자 수준으로 접는다. 작업 폴더를 모르면 접기만 한다.
    fn abs(&self, path: &str, cwd: Option<&str>) -> String {
        let path = path.trim();
        match cwd.or(self.cwd.as_deref()) {
            Some(cwd) if !Path::new(path).is_absolute() && !path.starts_with('~') => fold(&Path::new(cwd).join(path)),
            _ => fold(Path::new(path)),
        }
    }

    /// 바꾸는 도구: 바로 앞 텍스트 틀을 규칙 3 결정으로.
    fn before_change(&mut self) {
        if let Some((key, text)) = self.pending.take()
            && let Some((what, why)) = what_why(&text)
        {
            self.facts.decisions.push(DecisionFact {
                key,
                rule: Rule::BeforeChange,
                by: By::Agent,
                agent: self.agent.clone(),
                what,
                why,
            });
        }
    }

    fn edit(&mut self, call: &Call<'_>, path: &str, cwd: Option<&str>, change: Option<Change>, new: &str) {
        let Some(key) = call.key.clone() else { return };
        if path.trim().is_empty() || is_uri(path) {
            return;
        }
        let path = self.abs(path, cwd);
        // 쓰기 도구는 새 파일인지 알려 주지 않는다. 이 세션에서 읽거나 고친 적 없으면 생성으로 본다.
        let change = change.unwrap_or(if self.touched.contains(&path) { Change::Modify } else { Change::Create });
        self.touched.insert(path.clone());
        // 비밀값 파일은 내용을 두지 않는다. 조각은 가린 뒤 자른다(닫는 따옴표가 잘려 나가지 않게).
        let (anchors, snippet) =
            if is_secret_path(&path) { (vec![], String::new()) } else { (anchors(new), snippet(&redact_common(new)).to_string()) };
        self.facts.edits.push(EditFact { key, ts: call.ts.clone(), agent: self.agent.clone(), path, change, anchors, snippet });
    }

    fn read(&mut self, path: &str) {
        if path.trim().is_empty() || is_uri(path) {
            return;
        }
        let path = self.abs(&READ_SELECTOR.replace(path.trim(), ""), None);
        self.touched.insert(path.clone());
        if !self.facts.reads.contains(&path) {
            self.facts.reads.push(path);
        }
    }

    fn run(&mut self, call: &Call<'_>, cmd: &str) {
        let Some(call_key) = call.key.clone() else { return };
        if cmd.trim().is_empty() {
            return;
        }
        self.facts.runs.push(RunFact {
            call_key,
            result_key: call.result_key.clone(),
            ts: call.ts.clone(),
            agent: self.agent.clone(),
            cmd: redact_command(cmd),
        });
    }

    fn todo(&mut self, call: &Call<'_>, mut items: Vec<TodoItem>, plan: Option<String>) {
        let Some(key) = call.key.clone() else { return };
        if items.is_empty() && plan.as_deref().is_none_or(|p| p.trim().is_empty()) {
            return;
        }
        for i in &mut items {
            i.text = redact_common(&i.text);
        }
        let plan = plan.map(|p| redact_common(&p));
        self.facts.todos.push(TodoFact { key, ts: call.ts.clone(), agent: self.agent.clone(), items, plan });
    }

    /// 바꾸는 도구면 바로 앞 글을 규칙 3 으로 쓰고, 아니면 후보를 버린다(그 뒤 글은 "바로 앞"이 아니다).
    fn after_tool(&mut self, changes: bool) {
        if changes {
            self.before_change();
        } else {
            self.pending = None;
        }
    }

    /// omp, pi 도구 호출.
    pub fn omp(&mut self, call: &Call<'_>) {
        let a = call.args;
        let changes = match call.name {
            "edit" => {
                if let Some(input) = as_string(a.get("input")) {
                    for (path, change, new) in hashline_files(&input) {
                        self.edit(call, &path, None, Some(change), &new);
                    }
                } else {
                    // pi: `path` 와 `edits[{oldText,newText}]`, 옛 omp: `newText`.
                    let new = match a.get("edits").as_array() {
                        Some(edits) => edits.iter().map(|e| elem_str(e.get("newText"))).collect::<Vec<_>>().join("\n"),
                        None => elem_str(a.get("newText")),
                    };
                    self.edit(call, &elem_str(a.get("path")), None, Some(Change::Modify), &new);
                }
                true
            }
            "write" => {
                self.edit(call, &elem_str(a.get("path")), None, None, &elem_str(a.get("content")));
                true
            }
            "ast_edit" => {
                let new = a.get("ops").as_array().map_or(String::new(), |ops| {
                    ops.iter().map(|o| elem_str(o.get("out"))).collect::<Vec<_>>().join("\n")
                });
                self.edit(call, &elem_str(a.get("path")), None, Some(Change::Modify), &new);
                true
            }
            "read" => {
                self.read(&elem_str(a.get("path")));
                false
            }
            "bash" => {
                self.run(call, &elem_str(a.get("command")));
                true
            }
            "todo" | "todo_write" => {
                // 결과의 `details.phases` 가 호출 뒤 전체 상태다. 없으면 옛 모양 `todos` 인자.
                let phases = call.result.map(|r| r.get("details").get("phases"));
                let items = match phases.and_then(JsValue::as_array) {
                    Some(ph) => ph.iter().flat_map(|p| todo_items(p.get("tasks"), "content")).collect(),
                    None => todo_items(a.get("todos"), "content"),
                };
                self.todo(call, items, None);
                false
            }
            _ => false,
        };
        self.after_tool(changes);
    }

    /// Claude Code 도구 호출.
    pub fn claude(&mut self, call: &Call<'_>) {
        let a = call.args;
        let path = || elem_str(a.get("file_path"));
        let changes = match call.name {
            "Edit" => {
                self.edit(call, &path(), None, Some(Change::Modify), &elem_str(a.get("new_string")));
                true
            }
            "MultiEdit" => {
                let new = a.get("edits").as_array().map_or(String::new(), |e| {
                    e.iter().map(|e| elem_str(e.get("new_string"))).collect::<Vec<_>>().join("\n")
                });
                self.edit(call, &path(), None, Some(Change::Modify), &new);
                true
            }
            "Write" => {
                self.edit(call, &path(), None, None, &elem_str(a.get("content")));
                true
            }
            "NotebookEdit" => {
                let new = elem_str(a.get("new_source"));
                self.edit(call, &elem_str(a.get("notebook_path")), None, Some(Change::Modify), &new);
                true
            }
            "Read" => {
                self.read(&path());
                false
            }
            "Bash" => {
                self.run(call, &elem_str(a.get("command")));
                true
            }
            "TodoWrite" => {
                self.todo(call, todo_items(a.get("todos"), "content"), None);
                false
            }
            "ExitPlanMode" => {
                self.todo(call, vec![], as_string(a.get("plan")));
                false
            }
            _ => false,
        };
        self.after_tool(changes);
    }

    /// Codex 도구 호출. `raw` 는 `custom_tool_call` 의 `input`, 없으면 `arguments` 글. `args` 는 해석한 인자.
    pub fn codex(&mut self, call: &Call<'_>, raw: &str, exec_cmd: impl FnOnce() -> Option<String>) {
        let a = call.args;
        // 파일 머리가 하나도 없으면(`rg "*** Begin Patch"` 같은 명령) 명령으로 센다.
        if let Some(files) = patch_text(raw).map(|p| patch_files(&p)).filter(|f| !f.is_empty()) {
            let workdir = as_string(a.get("workdir"));
            for (path, change, new) in files {
                self.edit(call, &path, workdir.as_deref(), Some(change), &new);
            }
            return self.after_tool(true);
        }
        let cmd = match call.name {
            "exec" => exec_cmd(),
            "exec_command" => as_string(a.get("cmd")),
            "shell" | "shell_command" | "local_shell" => match a.get("command") {
                JsValue::Array(parts) => {
                    let parts: Vec<String> = parts.iter().map(elem_str).collect();
                    // `["bash", "-lc", "글"]` 은 글만.
                    match parts.as_slice() {
                        [sh, flag, body] if flag.starts_with('-') && flag.ends_with('c') && !sh.is_empty() => {
                            Some(body.clone())
                        }
                        _ => Some(parts.join(" ")),
                    }
                }
                v => as_string(v),
            },
            "update_plan" => {
                self.todo(call, todo_items(a.get("plan"), "step"), None);
                None
            }
            _ => None,
        };
        let cmd = cmd.filter(|c| !c.trim().is_empty());
        if let Some(cmd) = &cmd {
            self.run(call, cmd);
        }
        self.after_tool(cmd.is_some());
    }
}

/// `[{<text_key>, status}]` → 항목. 끝내지 않고 버린 항목(`abandoned` 등)은 뺀다.
fn todo_items(list: &JsValue, text_key: &str) -> Vec<TodoItem> {
    let Some(list) = list.as_array() else { return vec![] };
    list.iter()
        .filter_map(|t| {
            let text = as_string(t.get(text_key))?;
            let s = t.get("status");
            let status = if is_s(s, "completed") || is_s(s, "done") {
                TodoStatus::Done
            } else if is_s(s, "in_progress") {
                TodoStatus::InProgress
            } else if s.is_nullish() || is_s(s, "pending") {
                TodoStatus::Pending
            } else {
                return None;
            };
            Some(TodoItem { text, status })
        })
        .collect()
}

/// omp `read` 경로 끝의 줄 선택자(`:50-100`, `:raw` 등).
static READ_SELECTOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?::(?:raw|-?[0-9][0-9,+\-]*))+$").expect("regex"));

/// `agent://`, `local://`, `https://` 처럼 `scheme://` 로 시작하는 내부 URL 이나 웹 주소. 파일 사실로 세지 않는다.
fn is_uri(path: &str) -> bool {
    path.trim().split_once("://").is_some_and(|(s, _)| {
        s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    })
}

/// `.` 과 `..` 를 글자 수준으로 접는다(디스크 접근 없음). 루트 위의 `..` 는 버리고, 상대 경로 앞의 `..` 는 남긴다.
/// 전사 속 경로는 기록된 글이라 OS 구분자로 바꾸지 않는다. Windows 에서 `\` 로 먼저 나뉜 경로만 `\` 로 잇는다.
fn fold(path: &Path) -> String {
    let mut out: Vec<Component<'_>> = Vec::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.last() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(c),
            },
            _ => out.push(c),
        }
    }
    if out.is_empty() {
        return ".".into();
    }
    let raw = path.to_string_lossy();
    let sep = if cfg!(windows) && raw.find(['/', '\\']).is_some_and(|i| raw[i..].starts_with('\\')) { '\\' } else { '/' };
    let mut s = String::new();
    for (i, c) in out.iter().enumerate() {
        if i > 0 && !matches!(out[i - 1], Component::Prefix(_) | Component::RootDir) {
            s.push(sep);
        }
        match c {
            Component::RootDir => s.push(sep),
            _ => s.push_str(&c.as_os_str().to_string_lossy()),
        }
    }
    s
}

/// 이동 줄을 만나면 지금 파일을 삭제로 바꾸고, 그 글을 새 경로의 생성으로 옮긴다.
fn move_to(out: &mut Vec<(String, Change, String)>, dest: &str) {
    let dest = dest.trim();
    let dest = ['"', '\''].iter().find_map(|&q| dest.strip_prefix(q).and_then(|d| d.strip_suffix(q))).unwrap_or(dest);
    if dest.is_empty() {
        return;
    }
    let Some((_, change, new)) = out.last_mut() else { return };
    *change = Change::Delete;
    let new = std::mem::take(new);
    out.push((dest.to_string(), Change::Create, new));
}

/// omp hashline 편집 글 → (경로, 바뀜, `+` 줄을 이은 새 글). `[PATH#TAG]` 머리마다 파일 하나. `MV DEST` 는 옛 경로 삭제와 새 경로 생성.
fn hashline_files(input: &str) -> Vec<(String, Change, String)> {
    let mut out: Vec<(String, Change, String)> = Vec::new();
    for line in input.lines() {
        if let Some(head) = line.strip_prefix('[').and_then(|l| l.trim_end().strip_suffix(']'))
            && let Some((path, _tag)) = head.rsplit_once('#')
        {
            out.push((path.to_string(), Change::Modify, String::new()));
            continue;
        }
        if let Some(dest) = line.trim().strip_prefix("MV ") {
            move_to(&mut out, dest);
            continue;
        }
        let Some((_, change, new)) = out.last_mut() else { continue };
        if let Some(body) = line.strip_prefix('+') {
            new.push_str(body);
            new.push('\n');
        } else if line.trim() == "REM" {
            *change = Change::Delete;
        }
    }
    out
}

/// 글 안의 `*** Begin Patch` … `*** End Patch`. exec 의 JS 글 안이면 줄바꿈이 `\n` 으로 이스케이프돼 있다.
fn patch_text(raw: &str) -> Option<String> {
    const BEGIN: &str = "*** Begin Patch";
    const END: &str = "*** End Patch";
    let start = raw.find(BEGIN)?;
    let rest = &raw[start..];
    let body = rest.find(END).map_or(rest, |i| &rest[..i + END.len()]);
    if body.contains('\n') {
        return Some(body.to_string());
    }
    // ponytail: JS 글자 이스케이프 몇 개만 푼다. \u 이스케이프는 그대로 남는다.
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => {}
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    Some(out)
}

/// apply_patch 본문 → (경로, 바뀜, `+` 줄을 이은 새 글). `*** Move to:` 는 옛 경로 삭제와 새 경로 생성.
fn patch_files(patch: &str) -> Vec<(String, Change, String)> {
    let mut out: Vec<(String, Change, String)> = Vec::new();
    for line in patch.lines() {
        let head = [("*** Add File: ", Change::Create), ("*** Update File: ", Change::Modify), ("*** Delete File: ", Change::Delete)]
            .into_iter()
            .find_map(|(p, c)| line.strip_prefix(p).map(|path| (path.trim().to_string(), c)));
        if let Some((path, change)) = head {
            out.push((path, change, String::new()));
        } else if let Some(dest) = line.strip_prefix("*** Move to: ") {
            move_to(&mut out, dest);
        } else if let (Some(body), Some((_, _, new))) = (line.strip_prefix('+'), out.last_mut()) {
            new.push_str(body);
            new.push('\n');
        }
    }
    out
}

/// 닻 후보에서 건너뛰는 줄 길이(공백 뺀 글자 수). 압축된 한 줄 파일이 캐시에 통째로 남지 않게.
const ANCHOR_MAX_CHARS: usize = 300;

/// 새 글에서 공백을 뺀 길이가 `ANCHOR_MIN_CHARS` 이상 `ANCHOR_MAX_CHARS` 이하인 줄, 앞에서 `ANCHOR_LINES` 개.
fn anchors(new: &str) -> Vec<String> {
    new.lines()
        .filter(|l| (ANCHOR_MIN_CHARS..=ANCHOR_MAX_CHARS).contains(&l.chars().filter(|c| !c.is_whitespace()).count()))
        .take(ANCHOR_LINES)
        .map(str::to_string)
        .collect()
}

/// 새 글 앞쪽 `SNIPPET_MAX_BYTES` 이하. 줄 가운데서 잘리면 그 줄은 버린다
/// (닫는 따옴표가 없는 줄은 코드 줄 가림을 피하므로).
fn snippet(new: &str) -> &str {
    if new.len() <= SNIPPET_MAX_BYTES {
        return new;
    }
    let mut end = SNIPPET_MAX_BYTES;
    while !new.is_char_boundary(end) {
        end -= 1;
    }
    if new.as_bytes()[end] != b'\n' {
        end = new[..end].rfind('\n').map_or(0, |i| i + 1);
    }
    &new[..end]
}

/// 규칙 3 글: 첫 문장을 `what`, 그 뒤 이유 표지가 있는 첫 문장을 `why`.
fn what_why(text: &str) -> Option<(String, Option<String>)> {
    let mut it = sentences(text).into_iter();
    let what = it.next()?.to_string();
    let why = it
        .find(|s| {
            let l = s.to_lowercase();
            REASON_MARKERS.iter().any(|m| l.contains(m))
        })
        .map(str::to_string);
    Some((what, why))
}

/// 문장 나누기: 줄바꿈, `。！？` 뒤, 그리고 공백이 따르는 `.!?` 뒤.
fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let end = i + c.len_utf8();
        let cut = match c {
            '\n' | '。' | '！' | '？' => true,
            '.' | '!' | '?' => chars.peek().is_none_or(|&(_, n)| n.is_whitespace()),
            _ => false,
        };
        if cut {
            out.push(text[start..end].trim());
            start = end;
        }
    }
    out.push(text[start..].trim());
    out.retain(|s| !s.is_empty());
    out
}

// ───────── 명령 가림(ADR 0094 2절 "가림") ─────────

const MASK: &str = "***";
/// 환경변수 이름을 `_` 로 나눈 조각 하나가 통째로 이것이면 값을 가린다.
const SECRET_PIECES: [&str; 8] = ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "PAT", "APIKEY", "CREDENTIALS"];
/// 값: 따옴표 조각(이스케이프 `\"` 를 넘어 닫는 따옴표까지, 없으면 끝까지)과 맨 글자 조각이 이어진 것. 공백이나 `;&|` 에서 멈춘다.
const VALUE: &str = r#"(?:"(?:[^"\\]|\\.)*"?|'[^']*'?|[^\s;&|"']+)+"#;

fn re(p: &str) -> Regex {
    Regex::new(p).expect("regex")
}

/// 이름이 비밀 같은 환경변수. `PGPASSWORD`, `MYSQL_PWD` 처럼 끝이 붙은 꼴도 잡는다(`PWD`, `OLDPWD` 는 작업 폴더).
fn secret_env(name: &str) -> bool {
    name.split('_').any(|p| SECRET_PIECES.contains(&p))
        || name.ends_with("PASSWORD")
        || name.ends_with("PASSWD")
        || (name.ends_with("PWD") && name != "PWD" && name != "OLDPWD")
}

static ENV_ASSIGN: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"\b((?:export\s+)?([A-Z][A-Z0-9_]*)=){VALUE}")));
static SECRET_FLAG: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(r"(--(?:password|token|secret|auth-token|client-secret|api-key)(?:=|\s+)){VALUE}"))
});
static MYSQL_P: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(\bmysql(?:dump|admin)?\b[^;&|\n]*?\s-p){VALUE}")));
static CURL_USER: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(\bcurl\b[^;&|\n]*?\s(?:-u\s*|--user(?:=|\s+))["']?[^\s:"']+:)[^\s"']+"#));
/// 사용자 이름은 비어도 되고(`redis://:pw@host`), 비밀번호는 마지막 `@` 까지.
static URL_CRED: LazyLock<Regex> = LazyLock::new(|| re(r#"(://[^\s/@:"']*:)[^\s"']*@"#));
static AUTH_HEADER: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?i)(["']?authorization["']?[ \t]*[:=][ \t]*["']?)[^"'\n]+"#));
static BEARER: LazyLock<Regex> = LazyLock::new(|| re(r#"(?i)(\bBearer\s+)[^\s"']+"#));
static PEM: LazyLock<Regex> = LazyLock::new(|| re(r"-----BEGIN [A-Z0-9 ]*-----(?s:.*?)(?:-----END [A-Z0-9 ]*-----|$)"));
static KEY_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\b(?:sk-[A-Za-z0-9_\-]{16,}|gh[opsur]_[A-Za-z0-9]{16,}|github_pat_[A-Za-z0-9_]{16,}|glpat-[A-Za-z0-9_\-]{16,}|AIza[0-9A-Za-z_\-]{16,}|xox[abp]-[A-Za-z0-9\-]{8,}|AKIA[0-9A-Z]{16})")
});

/// 명령 글 가림: 비밀 같은 환경변수 대입, 비밀 플래그 값, mysql 의 `-p값`, curl 의 `-u 사용자:비밀`, 그리고 고신뢰 모양.
pub fn redact_command(cmd: &str) -> String {
    let s = ENV_ASSIGN.replace_all(cmd, |c: &Captures<'_, str>| {
        if secret_env(&c[2]) { format!("{}{MASK}", &c[1]) } else { c[0].to_string() }
    });
    let mask1 = format!("${{1}}{MASK}");
    let s = SECRET_FLAG.replace_all(&s, mask1.as_str()).into_owned();
    let s = MYSQL_P.replace_all(&s, mask1.as_str()).into_owned();
    let s = CURL_USER.replace_all(&s, mask1.as_str()).into_owned();
    redact_common(&s)
}

/// 명령 글과 코드 줄이 같이 쓰는 고신뢰 모양 가림.
pub fn redact_common(text: &str) -> String {
    let mask1 = format!("${{1}}{MASK}");
    let s = URL_CRED.replace_all(text, format!("${{1}}{MASK}@").as_str()).into_owned();
    let s = AUTH_HEADER.replace_all(&s, mask1.as_str()).into_owned();
    let s = BEARER.replace_all(&s, mask1.as_str()).into_owned();
    let s = PEM.replace_all(&s, MASK).into_owned();
    KEY_PREFIX.replace_all(&s, MASK).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Host;
    use docent_core::evidence::prepare_evidence;
    use docent_core::work_map::FrameIndex;

    /// 픽스처 하나로 (전사, 사실). 전사가 `transcript` 와 같은지, 사실의 key 가 모두 전사 틀에 놓이는지 본다.
    fn facts_of(host: Host, rel: &str) -> (String, WorkFacts) {
        let path = format!("{}/tests/data/{rel}", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(&path).unwrap();
        let (md, facts) = host.transcript_and_facts(&text, &path).unwrap();
        assert_eq!(md, host.transcript(&text, &path).unwrap(), "{rel}: 전사 출력 불변");
        let facts = facts.unwrap();
        let prepared = prepare_evidence(&md, "fx").unwrap();
        let index = FrameIndex::new(&prepared.transcript);
        let keys = facts.edits.iter().map(|e| &e.key)
            .chain(facts.runs.iter().flat_map(|r| std::iter::once(&r.call_key).chain(r.result_key.as_ref())))
            .chain(facts.todos.iter().map(|t| &t.key))
            .chain(facts.decisions.iter().map(|d| &d.key));
        for k in keys {
            assert!(index.place(k).is_some(), "{rel}: key {k} 가 전사에 없음");
        }
        // 실패 뒤 성공: 첫 실행의 결과 틀은 에러, 둘째는 ok.
        let result = |i: usize| index.place(facts.runs[i].result_key.as_deref().unwrap()).unwrap().text;
        assert!(result(0).contains("에러") && result(1).contains("ok"), "{rel}");
        assert!(md.contains("사용자 답"), "{rel}: 질문 답");
        (md, facts)
    }

    fn edits(f: &WorkFacts) -> Vec<(&str, Change, Option<&str>)> {
        f.edits.iter().map(|e| (e.path.as_str(), e.change, e.agent.as_deref())).collect()
    }
    fn cmds(f: &WorkFacts) -> Vec<&str> {
        f.runs.iter().map(|r| r.cmd.as_str()).collect()
    }
    fn rule3(f: &WorkFacts) -> Vec<(&str, Option<&str>, Option<&str>)> {
        f.decisions
            .iter()
            .filter(|d| d.rule == Rule::BeforeChange)
            .map(|d| (d.what.as_str(), d.why.as_deref(), d.agent.as_deref()))
            .collect()
    }
    fn statuses(t: &TodoFact) -> Vec<TodoStatus> {
        t.items.iter().map(|i| i.status).collect()
    }
    fn plans(f: &WorkFacts) -> usize {
        f.decisions.iter().filter(|d| d.rule == Rule::Plan).count()
    }

    #[test]
    fn omp_fixture_facts() {
        use Change::*;
        use TodoStatus::*;
        let (_, f) = facts_of(Host::Omp, "omp/session.jsonl");
        assert_eq!(edits(&f), [("/work/demo/src/greet.ts", Modify, None), ("/work/demo/notes/plan.md", Create, None)]);
        assert_eq!(f.edits[0].anchors, ["  return `Hello, ${name}!`;"]);
        assert_eq!(cmds(&f), ["API_TOKEN=*** npm test", "npm test"]);
        assert_eq!(f.reads, ["/work/demo/src/util.ts"]);
        assert_eq!(f.todos.len(), 2);
        assert_eq!(statuses(&f.todos[0]), [Done, InProgress]);
        assert_eq!(statuses(&f.todos[1]), [Done, Done]);
        assert_eq!(rule3(&f), [("greet 함수의 인사말을 바꾼다.", Some("영어 사용자가 많기 때문에 영어로 쓴다."), None)]);
        assert_eq!(plans(&f), 2);
    }

    #[test]
    fn claude_fixture_facts_with_subagent() {
        use Change::*;
        let (_, f) = facts_of(Host::Claude, "claude/fx-claude-1.jsonl");
        let agent = Some("general-purpose (a1)");
        assert_eq!(edits(&f), [("/work/app/src/auth.ts", Modify, None), ("/work/app/docs/guide.md", Create, agent)]);
        assert_eq!(cmds(&f), ["mysql -u root -p*** app < fix.sql", "npm test"]);
        assert_eq!(statuses(&f.todos[0]), [TodoStatus::Done, TodoStatus::Pending]);
        assert_eq!(
            rule3(&f),
            [
                ("세션 만료 검사를 고친다.", Some("토큰을 두 번 읽던 대신 한 번만 읽도록 했다."), None),
                ("안내서를 새로 쓴다.", None, agent),
            ]
        );
        assert_eq!(plans(&f), 1);
    }

    #[test]
    fn codex_fixture_facts() {
        use Change::*;
        let (_, f) = facts_of(Host::Codex, "codex/session.jsonl");
        assert_eq!(
            edits(&f),
            [
                ("/work/svc/src/config.rs", Modify, None),
                ("/work/svc/docs/cache.md", Create, None),
                ("/work/svc/old.txt", Delete, None),
            ]
        );
        assert_eq!(f.edits[0].anchors, ["pub const CACHE_MODE: &str = \"memory\";"]);
        assert_eq!(cmds(&f), ["cargo test --token=***", "cargo test"]);
        assert_eq!(statuses(&f.todos[0]), [TodoStatus::Done, TodoStatus::InProgress]);
        assert_eq!(rule3(&f), [("캐시 기본값을 메모리로 바꾼다.", Some("느린 디스크 대신 메모리를 쓰기로 했다."), None)]);
        assert_eq!(plans(&f), 1);
    }

    #[test]
    fn redact_command_masks_secrets() {
        let cases = [
            ("AWS_SECRET_ACCESS_KEY=abc123xyz aws s3 ls", "AWS_SECRET_ACCESS_KEY=*** aws s3 ls"),
            ("export GH_PAT=foo123 && gh repo list", "export GH_PAT=*** && gh repo list"),
            (r#"PASSWORD="a b c" ./run.sh"#, "PASSWORD=*** ./run.sh"),
            ("login --password hunter2 --user me", "login --password *** --user me"),
            ("cli --token=abc.def deploy", "cli --token=*** deploy"),
            ("git clone https://user:pass@host/repo.git", "git clone https://user:***@host/repo.git"),
            ("mysql -u root -phunter2 db", "mysql -u root -p*** db"),
            ("curl -H 'Authorization: Bearer abc.def' x", "curl -H 'Authorization: ***' x"),
            ("echo ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "echo ***"),
            ("AKIAABCDEFGHIJKLMNOP is the id", "*** is the id"),
            // M1: Authorization 따옴표 값, 사용자 없는 URL, 소문자 bearer.
            (r#"curl -H "Authorization":"Basic dXNlcjpwYXNz" x"#, r#"curl -H "Authorization":"***" x"#),
            (r#"node -e 'fetch(u,{headers:{Authorization: "Basic abc"}})'"#, r#"node -e 'fetch(u,{headers:{Authorization: "***"}})'"#),
            (r#"curl -H 'Authorization: "Basic abc"' x"#, r#"curl -H 'Authorization: "***"' x"#),
            ("redis-cli -u redis://:s3cretpw@localhost:6379", "redis-cli -u redis://:***@localhost:6379"),
            ("curl -H 'X-Auth: bearer zzz' x", "curl -H 'X-Auth: bearer ***' x"),
            // L1: 따옴표 값 통째로, URL 비밀번호는 마지막 @ 까지.
            (r#"PASSWORD="a\"b c" ./run.sh"#, "PASSWORD=*** ./run.sh"),
            (r#"DB_PASSWORD=abc"d e f" ./run.sh"#, "DB_PASSWORD=*** ./run.sh"),
            ("mysql -uroot -p'pass word' db", "mysql -uroot -p*** db"),
            (r#"mysql -uroot -p"pass word" db"#, "mysql -uroot -p*** db"),
            ("psql postgres://app:p@ss/w0rd@db/app", "psql postgres://app:***@db/app"),
            // L11: 끝이 붙은 비밀번호 변수, curl -u, 비밀 플래그, 키 접두.
            ("PGPASSWORD=pw1 psql", "PGPASSWORD=*** psql"),
            ("MYSQL_PWD=pw2 mysql", "MYSQL_PWD=*** mysql"),
            ("curl -u admin:pw3 https://x", "curl -u admin:*** https://x"),
            ("curl --user admin:pw3 https://x", "curl --user admin:*** https://x"),
            ("cli --auth-token t1 --client-secret=s1 --api-key k1", "cli --auth-token *** --client-secret=*** --api-key ***"),
            ("echo ghs_ABCDEFGHIJKLMNOPQRST ghu_ABCDEFGHIJKLMNOPQRST ghr_ABCDEFGHIJKLMNOPQRST", "echo *** *** ***"),
            ("echo glpat-ABCDEFGHIJKLMNOPQRST", "echo ***"),
        ];
        for (input, want) in cases {
            assert_eq!(redact_command(input), want, "{input}");
        }
    }

    #[test]
    fn redact_command_keeps_plain_text() {
        for keep in [
            "PATH=/usr/bin npm test",
            "path = x",
            "pattern: /a/",
            r#""key": "id""#,
            "const token = lexer.next()",
            "mysql -u root -p db",
            "MONKEY=banana make",
            "git push origin rust",
            "PWD=/tmp ls",
            "OLDPWD=/tmp ls",
        ] {
            assert_eq!(redact_command(keep), keep);
        }
    }

    #[test]
    fn hashline_and_patch_files() {
        let files = hashline_files("[src/a.rs#1A2B]\nPUT 3.=4:\n+fn alpha_beta_gamma() {}\n+\n[b.md#3C4D]\nREM\n");
        assert_eq!(files.len(), 2);
        assert_eq!(files[0], ("src/a.rs".into(), Change::Modify, "fn alpha_beta_gamma() {}\n\n".into()));
        assert_eq!(files[1].1, Change::Delete);

        let escaped = r#"text(await tools.apply_patch("*** Begin Patch\n*** Add File: n.txt\n+hello\n*** Delete File: old.txt\n*** End Patch"))"#;
        let files = patch_files(&patch_text(escaped).unwrap());
        assert_eq!(files[0], ("n.txt".into(), Change::Create, "hello\n".into()));
        assert_eq!(files[1].1, Change::Delete);
    }

    #[test]
    fn rule3_what_and_why() {
        let (what, why) = what_why("세션 저장을 쿠키로 바꾼다. 모바일 앱이 같은 서버를 쓰기 때문에 이게 맞다.\n다음은 시험.").unwrap();
        assert_eq!(what, "세션 저장을 쿠키로 바꾼다.");
        assert_eq!(why.as_deref(), Some("모바일 앱이 같은 서버를 쓰기 때문에 이게 맞다."));
        assert_eq!(what_why("Run v1.2 tests now").unwrap(), ("Run v1.2 tests now".into(), None));
    }

    #[test]
    fn anchors_and_snippet_bounds() {
        let new = "}\nimport x;\nlet value_one = compute();\nlet value_two = compute();\nlet value_three = compute();\nlet value_four = compute();\n";
        assert_eq!(anchors(new), ["let value_one = compute();", "let value_two = compute();", "let value_three = compute();"]);
        // 한 줄이 상한을 넘으면 통째로 버린다. 여러 줄이면 상한 안의 온전한 줄까지.
        assert_eq!(snippet(&"가".repeat(400)), "");
        let two = format!("{}\n{}\nconst dbPassword = \"correct horse battery\";\n", "가".repeat(300), "x".repeat(100));
        assert_eq!(snippet(&two), format!("{}\n{}\n", "가".repeat(300), "x".repeat(100)));
    }

    fn call<'a>(key: &str, name: &'a str, args: &'a JsValue) -> Call<'a> {
        Call { key: Some(key.into()), result_key: None, ts: None, name, args, result: None }
    }
    fn js(text: &str) -> JsValue {
        docent_core::js::parse(text).unwrap()
    }

    #[test]
    fn internal_urls_are_not_files() {
        let mut c = Collector::new(Some("/work/demo".into()), None);
        let edit = js(r##"{"input":"[agent://DesignReviser#AB12]\nPUT 1.=1:\n+x\n"}"##);
        c.omp(&call("k1", "edit", &edit));
        for (i, p) in ["local://plan.md", "out://x", "skill://s", "https://example.com/a"].iter().enumerate() {
            let w = js(&format!(r#"{{"path":"{p}","content":"x"}}"#));
            c.omp(&call(&format!("w{i}"), "write", &w));
            c.omp(&call(&format!("r{i}"), "read", &w));
        }
        let f = c.finish();
        assert!(f.edits.is_empty() && f.reads.is_empty(), "{:?} {:?}", edits(&f), f.reads);
    }

    #[test]
    fn paths_fold_dot_segments() {
        let mut c = Collector::new(Some("/work/demo".into()), None);
        let edit = js(r##"{"input":"[../other/lib.ts#AB12]\n+x\n[./src/./a.rs#CD34]\n+y\n"}"##);
        c.omp(&call("k1", "edit", &edit));
        let f = c.finish();
        assert_eq!(Path::new(&f.edits[0].path), Path::new("/work/other/lib.ts"));
        assert_eq!(Path::new(&f.edits[1].path), Path::new("/work/demo/src/a.rs"));
        assert_eq!(fold(Path::new("../x/./y/..")), "../x");
    }

    #[test]
    fn moves_become_delete_and_create() {
        let files = hashline_files("[src/old_name.ts#AB12]\nPUT 1.=1:\n+export const renamed_value = 1;\nMV src/new_name.ts\n");
        assert_eq!(
            files,
            [
                ("src/old_name.ts".into(), Change::Delete, String::new()),
                ("src/new_name.ts".into(), Change::Create, "export const renamed_value = 1;\n".into()),
            ]
        );
        let files = patch_files("*** Begin Patch\n*** Update File: a.rs\n*** Move to: b.rs\n@@\n+fn moved() {}\n*** End Patch");
        assert_eq!(files, [("a.rs".into(), Change::Delete, String::new()), ("b.rs".into(), Change::Create, "fn moved() {}\n".into())]);
    }

    #[test]
    fn begin_patch_text_without_files_is_a_run() {
        let raw = r#"{"command":"rg \"*** Begin Patch\" src/"}"#;
        let args = js(raw);
        let mut c = Collector::new(Some("/w".into()), None);
        c.codex(&call("k1", "shell_command", &args), raw, || None);
        let f = c.finish();
        assert!(f.edits.is_empty());
        assert_eq!(cmds(&f), [r#"rg "*** Begin Patch" src/"#]);
    }

    #[test]
    fn snippet_is_redacted_and_secret_files_keep_nothing() {
        let mut c = Collector::new(Some("/w".into()), None);
        let pad = "x".repeat(990);
        let w = js(&format!(r#"{{"path":"src/app.ts","content":"{pad}\nconst u = 'postgres://app:hunter2@db';\n"}}"#));
        c.omp(&call("k1", "write", &w));
        let env = js(r#"{"path":".env","content":"API_TOKEN=abcdefgh12345678\n"}"#);
        c.omp(&call("k2", "write", &env));
        let todo = js(r#"{"todos":[{"content":"curl -H 'Authorization: Basic abc'","status":"pending"}]}"#);
        c.omp(&call("k3", "todo_write", &todo));
        let f = c.finish();
        assert!(f.edits[0].snippet.len() <= SNIPPET_MAX_BYTES && !f.edits[0].snippet.contains("hunter2"));
        assert!(f.edits[1].anchors.is_empty() && f.edits[1].snippet.is_empty());
        assert_eq!(f.todos[0].items[0].text, "curl -H 'Authorization: ***'");
    }

    #[test]
    fn anchors_skip_long_lines() {
        let long = "a".repeat(301);
        assert_eq!(anchors(&format!("{long}\nlet short_enough = 1;\n")), ["let short_enough = 1;"]);
        assert_eq!(anchors(&"b".repeat(300)).len(), 1);
    }

    #[test]
    fn plans_per_agent_use_last_list_with_items() {
        let mut c = Collector::new(None, None);
        let t1 = js(r#"{"todos":[{"content":"A","status":"in_progress"}]}"#);
        let t2 = js(r#"{"todos":[{"content":"A","status":"completed"},{"content":"B","status":"pending"}]}"#);
        let plan = js(r#"{"plan":"계획만"}"#);
        c.claude(&call("k1", "TodoWrite", &t1));
        c.claude(&call("k2", "TodoWrite", &t2));
        c.claude(&call("k3", "ExitPlanMode", &plan));
        let mut sub = Collector::new(None, Some("sub (a1)".into()));
        sub.claude(&call("s1", "TodoWrite", &t1));
        c.absorb(sub.finish());
        let f = c.finish();
        let got: Vec<(&str, Option<&str>)> =
            f.decisions.iter().filter(|d| d.rule == Rule::Plan).map(|d| (d.key.as_str(), d.agent.as_deref())).collect();
        assert_eq!(got, [("s1", Some("sub (a1)")), ("k1", None), ("k2", None)]);
    }

    #[test]
    fn rule3_why_uses_widened_markers() {
        // 인과 어미 `므로` 와 중국어 `所以` 도 규칙 3 의 `why` 가 된다. 표지 없는 글은 `why` 가 없다.
        let got = what_why;
        assert_eq!(
            got("시험이 통과했다. 크레딧이 모자라므로 다른 모델로 잇는다."),
            Some(("시험이 통과했다.".into(), Some("크레딧이 모자라므로 다른 모델로 잇는다.".into())))
        );
        assert_eq!(got("检查完毕。所以保留旧接口。"), Some(("检查完毕。".into(), Some("所以保留旧接口。".into()))));
        assert_eq!(got("파일을 고친다. 다음 단계로 넘어간다."), Some(("파일을 고친다.".into(), None)));
    }
}

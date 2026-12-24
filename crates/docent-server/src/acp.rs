//! 등록한 에이전트의 세션을 ACP(Agent Client Protocol)로 읽는다(ADR 0155). 도구 이름별 코드는 없다.
//! 읽기만 한다: `initialize`, `session/list`, `session/load` 셋만 보내고, 에이전트가 물어 오는 것(권한, 파일, 터미널)은 모두 거절한다.
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::{Duration, Instant, SystemTime};

use docent_core::i18n::{Lang, t, t_with};
use docent_core::js::{JsValue, date_parse, parse, stringify, to_iso_string};
use docent_transcripts::acp as reader;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::error::{Error, Result};
use crate::jv::{arr, is_str, object, s, string_or_empty};
use crate::store::LangOf;
use crate::tools;

/// 답을 기다리는 시간. 처음 켜지는 데 오래 걸리는 도구(npx, 내려받기)가 있어 넉넉히 준다.
const START_WAIT: Duration = Duration::from_secs(20);
const LOAD_WAIT: Duration = Duration::from_secs(60);
/// 답 하나(대화 전체 포함)의 크기 상한.
const MAX_BYTES: u64 = 80 * 1024 * 1024;
/// 에이전트마다 읽는 세션 수.
const LIST_MAX: usize = 200;
/// 폴더마다 목록을 따로 주는 에이전트에게 물어볼 폴더 수.
pub const FOLDERS_MAX: usize = 20;
/// 목록을 다시 받기까지. 실패했으면 더 오래 쉰다.
const LIST_TTL: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(60);
/// 한 번도 받지 못한 목록을 기다리는 시간. 넘으면 이번 목록에서는 빠지고 다음 목록에 나온다.
const FIRST_WAIT: Duration = Duration::from_secs(3);
/// 목록용 프로세스를 이어 쓰는 시간.
const CONN_LIFE: Duration = Duration::from_secs(5 * 60);
const TEXTS: usize = 8;
/// `updatedAt` 을 주지 않는 에이전트의 대화를 다시 받기까지.
const UNDATED_TTL: Duration = Duration::from_secs(30);

/// 이미 직접 읽는 도구와 안에서 쓰는 이름.
const RESERVED: [&str; 8] = ["omp", "claude", "codex", "gemini", "antigravity", "pi", "acp", "unknown"];

/// `docent setup` 이 찾아 주는 도구(<https://agentclientprotocol.com/get-started/registry>). 표에 없는 도구도 `docent agent add` 로 똑같이 붙는다.
/// (이름, 실행 파일, 인자)
pub const KNOWN: [(&str, &str, &[&str]); 14] = [
    ("opencode", "opencode", &["acp"]),
    ("goose", "goose", &["acp"]),
    ("qwen", "qwen", &["--acp"]),
    ("kimi", "kimi", &["acp"]),
    ("copilot", "copilot", &["--acp"]),
    ("cursor", "cursor-agent", &["acp"]),
    ("cline", "cline", &["--acp"]),
    ("kiro", "kiro-cli", &["acp"]),
    ("vibe", "vibe-acp", &[]),
    ("auggie", "auggie", &["--acp"]),
    ("kilo", "kilo", &["acp"]),
    ("amp", "amp-acp", &[]),
    ("junie", "junie", &["--acp=true"]),
    ("devin", "devin", &["acp"]),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    /// 실행 파일과 인자.
    pub command: Vec<String>,
}

pub fn valid_id(id: &str) -> bool {
    (1..=32).contains(&id.len()) && !id.starts_with('-') && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && !RESERVED.contains(&id)
}

/// `config.json` 의 `agents`. 모양이 틀린 항목은 건너뛴다.
pub fn agents_of(config: &JsValue) -> Vec<Agent> {
    let Some(entries) = config.get("agents").as_object() else { return vec![] };
    entries
        .iter()
        .filter_map(|(id, command)| {
            let command = command.as_array()?.iter().map(|a| a.as_str().map(|a| a.to_utf8_lossy())).collect::<Option<Vec<_>>>()?;
            Some(Agent { id: id.to_utf8_lossy(), command })
        })
        .filter(|a| valid_id(&a.id) && a.command.first().is_some_and(|c| !c.is_empty()))
        .collect()
}

/// `config.json` 의 `agentFolders`: 폴더마다 목록을 따로 주는 에이전트에게 물어볼 작업 폴더.
pub fn folders_of(config: &JsValue) -> Vec<String> {
    config.get("agentFolders").as_array().into_iter().flatten().filter_map(|f| f.as_str()).map(|f| f.to_utf8_lossy()).filter(|f| !f.is_empty()).collect()
}

/// 이 컴퓨터에 있는 알려진 도구 중 아직 등록하지 않은 것. `DOCENT_FIND_AGENTS`(쉼표로 나눈 이름)가 있으면 그 이름만 찾는다. 빈 값은 찾지 않는다는 뜻.
pub fn suggestions(have: &[Agent]) -> Vec<Agent> {
    let only = std::env::var("DOCENT_FIND_AGENTS").ok();
    KNOWN
        .iter()
        .filter(|(id, ..)| only.as_ref().is_none_or(|names| names.split(',').any(|name| name == *id)))
        .filter(|(id, ..)| !have.iter().any(|a| a.id == *id))
        .filter_map(|(id, bin, args)| {
            let bin = tools::locate(bin)?.to_string_lossy().into_owned();
            Some(Agent { id: (*id).to_string(), command: std::iter::once(bin).chain(args.iter().map(|a| (*a).to_string())).collect() })
        })
        .collect()
}

/// 읽지 못한 이유.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fail {
    Start(String),
    /// 켜졌지만 ACP 로 답하지 않는다(끝났거나 시간 안에 답이 없다).
    Silent,
    NoList,
    NoLoad,
    SignIn,
    Refused(String),
}

impl Fail {
    pub fn text(&self, lang: Lang, agent: &str) -> String {
        let (key, detail) = match self {
            Fail::Start(e) => ("server.acp.start", e.as_str()),
            Fail::Silent => ("server.acp.silent", ""),
            Fail::NoList => ("server.acp.no_list", ""),
            Fail::NoLoad => ("server.acp.no_load", ""),
            Fail::SignIn => ("server.acp.sign_in", ""),
            Fail::Refused(e) => ("server.acp.refused", e.as_str()),
        };
        t_with(lang, key, &[("agent", agent), ("detail", detail)])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// 에이전트의 세션 id(그대로).
    pub id: String,
    pub cwd: String,
    pub title: String,
    /// ISO 시각. 에이전트가 주지 않으면 None.
    pub updated: Option<String>,
}

fn session_of(v: &JsValue) -> Option<Session> {
    let text = |key: &str| v.get(key).as_str().map(|t| t.to_utf8_lossy()).unwrap_or_default();
    let updated = date_parse(&text("updatedAt")).and_then(to_iso_string);
    Some(Session { id: text("sessionId"), cwd: text("cwd"), title: reader::list_title(&text("title")), updated }).filter(|s| !s.id.is_empty())
}

// ───────── 연결 ─────────

struct Conn {
    child: tokio::process::Child,
    stdin: Option<tokio::process::ChildStdin>,
    out: BufReader<tokio::io::Take<tokio::process::ChildStdout>>,
    next: u64,
    caps: JsValue,
    /// `agentInfo` 의 이름과 버전.
    info: String,
}

impl Conn {
    async fn open(agent: &Agent) -> std::result::Result<Conn, Fail> {
        let mut cmd = tokio::process::Command::new(&agent.command[0]);
        cmd.args(&agent.command[1..]).env("PATH", tools::path_with(Path::new(&agent.command[0])));
        // 도슨트의 비밀값은 넘기지 않는다. 작업 폴더가 홈이면 폴더 권한을 묻는 도구가 있어 임시 폴더에서 띄운다.
        cmd.env_remove("DOCENT_TELEGRAM_TOKEN").env_remove("TYPESAFE_API_KEY").env("NO_COLOR", "1").current_dir(std::env::temp_dir());
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        // npx 같은 껍데기가 띄운 자식까지 한 묶음으로 끝낸다.
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.spawn().map_err(|e| Fail::Start(e.to_string()))?;
        let (stdin, out) = (child.stdin.take(), child.stdout.take().expect("piped stdout"));
        let mut conn = Conn { child, stdin, out: BufReader::new(out.take(MAX_BYTES)), next: 0, caps: JsValue::Null, info: String::new() };
        let hello = object([
            ("protocolVersion", JsValue::Number(1.0)),
            ("clientCapabilities", object([("fs", object([("readTextFile", JsValue::Bool(false)), ("writeTextFile", JsValue::Bool(false))])), ("terminal", JsValue::Bool(false))])),
            ("clientInfo", object([("name", s("vibecoder-docent")), ("version", s(docent_core::VERSION))])),
        ]);
        let reply = conn.call("initialize", hello, START_WAIT, None).await?;
        conn.caps = reply.get("agentCapabilities").clone();
        let info = reply.get("agentInfo");
        conn.info = [info.get("name"), info.get("version")].iter().map(|v| string_or_empty(v)).filter(|v| !v.is_empty()).collect::<Vec<_>>().join(" ");
        Ok(conn)
    }

    async fn send(&mut self, frame: &JsValue) -> std::result::Result<(), Fail> {
        let mut line = stringify(frame).unwrap_or_default();
        line.push('\n');
        let stdin = self.stdin.as_mut().ok_or(Fail::Silent)?;
        stdin.write_all(line.as_bytes()).await.map_err(|_| Fail::Silent)?;
        stdin.flush().await.map_err(|_| Fail::Silent)
    }

    /// 요청 하나. 답이 올 때까지 온 `session/update` 는 `updates` 의 세션 것만 모은다.
    async fn call(&mut self, method: &str, params: JsValue, limit: Duration, updates: Option<(&str, &mut Vec<JsValue>)>) -> std::result::Result<JsValue, Fail> {
        tokio::time::timeout(limit, self.exchange(method, params, updates)).await.unwrap_or(Err(Fail::Silent))
    }

    async fn exchange(&mut self, method: &str, params: JsValue, mut updates: Option<(&str, &mut Vec<JsValue>)>) -> std::result::Result<JsValue, Fail> {
        self.next += 1;
        let id = JsValue::Number(self.next as f64);
        self.out.get_mut().set_limit(MAX_BYTES);
        self.send(&object([("jsonrpc", s("2.0")), ("id", id.clone()), ("method", s(method)), ("params", params)])).await?;
        let mut line = Vec::new();
        loop {
            line.clear();
            if self.out.read_until(b'\n', &mut line).await.map_err(|_| Fail::Silent)? == 0 {
                return Err(Fail::Silent);
            }
            // 안내 글을 표준 출력에 섞는 도구가 있다. JSON 이 아닌 줄은 건너뛴다.
            let Ok(frame) = parse(&String::from_utf8_lossy(&line)) else { continue };
            let asked = frame.get("method");
            if asked.truthy() {
                if frame.get("id").is_nullish() {
                    if let Some((session, out)) = updates.as_mut()
                        && is_str(asked, "session/update")
                        && is_str(frame.get("params").get("sessionId"), session)
                        // 읽지 않는 것(생각, 사용량 등)은 쥐고 있지 않는다.
                        && reader::reads(frame.get("params").get("update"))
                    {
                        out.push(frame.get("params").get("update").clone());
                    }
                    continue;
                }
                let answer = if is_str(asked, "session/request_permission") {
                    ("result", object([("outcome", object([("outcome", s("cancelled"))]))]))
                } else {
                    ("error", object([("code", JsValue::Number(-32601.0)), ("message", s("Docent only reads sessions"))]))
                };
                self.send(&object([("jsonrpc", s("2.0")), ("id", frame.get("id").clone()), answer])).await?;
                continue;
            }
            if frame.get("id") != &id {
                continue;
            }
            let error = frame.get("error");
            if !error.truthy() {
                return Ok(frame.get("result").clone());
            }
            return Err(match error.get("code") {
                JsValue::Number(code) if *code == -32000.0 => Fail::SignIn,
                _ => Fail::Refused(string_or_empty(error.get("message")).chars().take(200).collect()),
            });
        }
    }

    /// 세션들과, 폴더마다 물어서 얻었는지. 규격에서 `cwd` 는 거르는 값이지만, 없으면 빈 목록을 주는 에이전트가 있다(Qwen Code, Kimi CLI).
    async fn list(&mut self, folders: &[String]) -> std::result::Result<(Vec<Session>, bool), Fail> {
        if self.caps.get("sessionCapabilities").get("list").is_nullish() {
            return Err(Fail::NoList);
        }
        let mut out = Vec::new();
        self.pages(None, &mut out).await?;
        if !out.is_empty() {
            return Ok((out, false));
        }
        for folder in folders.iter().take(FOLDERS_MAX) {
            match self.pages(Some(folder), &mut out).await {
                // 그 폴더를 모르거나 폴더가 지워졌다.
                Ok(()) | Err(Fail::Refused(_)) => {}
                Err(fail) => return Err(fail),
            }
        }
        Ok((out, true))
    }

    async fn pages(&mut self, cwd: Option<&str>, out: &mut Vec<Session>) -> std::result::Result<(), Fail> {
        let mut cursor = JsValue::Null;
        loop {
            let params = object([("cwd", cwd.map_or(JsValue::Undefined, s)), ("cursor", if cursor.is_nullish() { JsValue::Undefined } else { cursor })]);
            let page = self.call("session/list", params, START_WAIT, None).await?;
            let before = out.len();
            for session in page.get("sessions").as_array().into_iter().flatten().filter_map(session_of) {
                if out.len() >= LIST_MAX {
                    break;
                }
                if !out.iter().any(|known| known.id == session.id) {
                    out.push(session);
                }
            }
            let next = page.get("nextCursor").clone();
            // 같은 쪽을 되풀이하는 에이전트에서도 끝난다.
            if next.is_nullish() || out.len() >= LIST_MAX || out.len() == before {
                return Ok(());
            }
            cursor = next;
        }
    }

    async fn load(&mut self, session: &Session) -> std::result::Result<Vec<JsValue>, Fail> {
        if !self.caps.get("loadSession").truthy() {
            return Err(Fail::NoLoad);
        }
        let mut updates = Vec::new();
        let params = object([("sessionId", s(&session.id)), ("cwd", s(&session.cwd)), ("mcpServers", arr(vec![]))]);
        self.call("session/load", params, LOAD_WAIT, Some((&session.id, &mut updates))).await?;
        Ok(updates)
    }

    /// 표준 입력을 닫아 스스로 끝나게 하고, 남아 있으면 끝낸다.
    async fn close(mut self) {
        self.stdin = None;
        if tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await.is_ok() {
            return;
        }
        #[cfg(unix)]
        {
            self.signal(libc::SIGTERM);
            let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
        }
    }

    #[cfg(unix)]
    fn signal(&self, sig: libc::c_int) {
        if let Some(pid) = self.child.id() {
            // SAFETY: 아직 거두지 않은 자식이고 그 자식이 묶음의 우두머리다(`process_group(0)`).
            unsafe { libc::killpg(pid as libc::pid_t, sig) };
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        #[cfg(unix)]
        self.signal(libc::SIGKILL);
        // `.cmd` 껍데기만 끝나면 안의 node 가 남는다.
        #[cfg(windows)]
        if let Some(pid) = self.child.id() {
            let _ = std::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
}

/// `docent agent add`, `test`, `doctor` 의 확인 결과.
#[derive(Debug, PartialEq, Eq)]
pub struct Check {
    /// 에이전트가 알려 준 이름과 버전. 없으면 빈 글.
    pub info: String,
    pub sessions: usize,
    /// 폴더를 알려 줘야 목록을 준다(또는 아직 세션이 없다).
    pub by_folder: bool,
    /// 가장 최근 대화에서 읽은 내 말, AI 답, 도구 사용의 수. 세션이 없으면 None.
    pub read: Option<[usize; 3]>,
}

/// 실제로 띄워 목록과 가장 최근 대화 하나를 읽어 본다.
pub async fn check(agent: &Agent, folders: &[String]) -> std::result::Result<Check, Fail> {
    let mut conn = Conn::open(agent).await?;
    let result = async {
        let (sessions, by_folder) = conn.list(folders).await?;
        if !conn.caps.get("loadSession").truthy() {
            return Err(Fail::NoLoad);
        }
        let read = match sessions.iter().max_by(|a, b| a.updated.cmp(&b.updated)) {
            Some(latest) => Some(reader::counts(&conn.load(latest).await?)),
            None => None,
        };
        Ok(Check { info: conn.info.clone(), sessions: sessions.len(), by_folder, read })
    }
    .await;
    conn.close().await;
    result
}

// ───────── 서버가 쥐는 상태 ─────────

struct Listed {
    sessions: Vec<Session>,
    error: Option<Fail>,
    /// 이때까지는 다시 받지 않는다. 한 번도 받지 않았으면 None.
    until: Option<Instant>,
}

struct Loaded {
    id: String,
    updated: Option<String>,
    at: Instant,
    updates: Arc<Vec<JsValue>>,
}

/// 폴더마다 목록을 따로 주는 에이전트에게 물어볼 작업 폴더.
#[derive(Default)]
struct Folders {
    /// `config.json` 의 `agentFolders`.
    saved: Vec<String>,
    /// 다른 도구의 세션에서 본 폴더, 최근 것부터.
    seen: Vec<String>,
}

struct Live {
    agent: Agent,
    folders: Arc<Mutex<Folders>>,
    conn: tokio::sync::Mutex<Option<(Conn, Instant)>>,
    listed: Mutex<Listed>,
    loading: tokio::sync::Mutex<()>,
    /// 최근에 쓴 것이 뒤.
    texts: Mutex<Vec<Loaded>>,
}

impl Live {
    fn new(agent: Agent, folders: Arc<Mutex<Folders>>) -> Arc<Live> {
        Arc::new(Live { agent, folders, conn: tokio::sync::Mutex::new(None), listed: Mutex::new(Listed { sessions: vec![], error: None, until: None }), loading: tokio::sync::Mutex::new(()), texts: Mutex::default() })
    }

    fn fresh(&self) -> bool {
        self.listed.lock().is_ok_and(|l| l.until.is_some_and(|until| Instant::now() < until))
    }

    /// 목록을 다시 받는다. 이미 새것이면 아무 일도 하지 않는다. 한 번에 하나만 돈다(`conn` 잠금).
    async fn refresh(self: Arc<Self>) {
        let mut slot = self.conn.lock().await;
        if self.fresh() {
            return;
        }
        let kept = match slot.take() {
            Some((conn, opened)) if opened.elapsed() < CONN_LIFE => Some((conn, opened)),
            Some((old, _)) => {
                tokio::spawn(old.close());
                None
            }
            None => None,
        };
        let reused = kept.is_some();
        let mut result = self.list_with(kept, &mut slot).await;
        if reused && result == Err(Fail::Silent) {
            // 이어 쓰던 프로세스가 그사이 끝났다.
            result = self.list_with(None, &mut slot).await;
        }
        let Ok(mut listed) = self.listed.lock() else { return };
        listed.until = Some(Instant::now() + if result.is_ok() { LIST_TTL } else { RETRY });
        match result {
            Ok(sessions) => {
                listed.sessions = sessions;
                listed.error = None;
            }
            Err(fail) => {
                if listed.error.as_ref() != Some(&fail) {
                    eprintln!("docent: agent {}: {}", self.agent.id, fail.text(Lang::En, &self.agent.id));
                }
                listed.error = Some(fail);
            }
        }
    }

    async fn list_with(self: &Arc<Self>, kept: Option<(Conn, Instant)>, slot: &mut Option<(Conn, Instant)>) -> std::result::Result<Vec<Session>, Fail> {
        let (mut conn, opened) = match kept {
            Some(kept) => kept,
            None => {
                let opened = Instant::now();
                let conn = Conn::open(&self.agent).await?;
                tokio::spawn(retire(Arc::downgrade(self), opened));
                (conn, opened)
            }
        };
        let folders = self.folders.lock().map(|f| f.saved.iter().chain(f.seen.iter().filter(|s| !f.saved.contains(s))).cloned().collect::<Vec<_>>()).unwrap_or_default();
        let (sessions, _) = conn.list(&folders).await?;
        *slot = Some((conn, opened));
        Ok(sessions)
    }

    /// 지금 아는 목록. 오래됐으면 뒤에서 다시 받는다. 처음이면 잠깐 기다린다.
    async fn sessions(self: &Arc<Self>) -> Vec<Session> {
        if !self.fresh() {
            let first = self.listed.lock().is_ok_and(|l| l.until.is_none());
            let task = tokio::spawn(self.clone().refresh());
            if first {
                let _ = tokio::time::timeout(FIRST_WAIT, task).await;
            }
        }
        self.listed.lock().map(|l| l.sessions.clone()).unwrap_or_default()
    }

    fn known(&self, id: &str) -> Option<Session> {
        self.listed.lock().ok()?.sessions.iter().find(|s| s.id == id).cloned()
    }

    /// 목록에 있는 세션. 서버를 막 켰으면 목록부터 받는다.
    async fn session(self: &Arc<Self>, id: &str, lang: Lang) -> Result<Session> {
        if self.known(id).is_none() {
            self.clone().refresh().await;
        }
        self.known(id).ok_or_else(|| {
            let error = self.listed.lock().ok().and_then(|l| l.error.clone());
            error.map_or_else(|| Error::new(404, t(lang, "server.catalog.not_listed")), |fail| Error::new(502, fail.text(lang, &self.agent.id)))
        })
    }

    /// 대화 하나. 바뀌지 않았으면 받아 둔 것을 준다. `again` 이면 다시 받는다.
    async fn load(self: &Arc<Self>, session: &Session, again: bool, lang: Lang) -> Result<Arc<Vec<JsValue>>> {
        let asked = Instant::now();
        let _turn = self.loading.lock().await;
        let hit = self.texts.lock().ok().and_then(|texts| {
            let kept = texts.iter().find(|l| l.id == session.id && l.updated == session.updated)?;
            // 차례를 기다리는 사이 남이 받아 온 것은 다시 받지 않는다.
            (kept.at >= asked || (!again && (session.updated.is_some() || kept.at.elapsed() < UNDATED_TTL))).then(|| kept.updates.clone())
        });
        if let Some(updates) = hit {
            return Ok(updates);
        }
        let fail = |fail: Fail| Error::new(502, fail.text(lang, &self.agent.id));
        let mut conn = Conn::open(&self.agent).await.map_err(fail)?;
        let result = conn.load(session).await;
        tokio::spawn(conn.close());
        let updates = Arc::new(result.map_err(fail)?);
        if let Ok(mut texts) = self.texts.lock() {
            texts.retain(|l| l.id != session.id);
            texts.push(Loaded { id: session.id.clone(), updated: session.updated.clone(), at: Instant::now(), updates: updates.clone() });
            if texts.len() > TEXTS {
                texts.remove(0);
            }
        }
        Ok(updates)
    }
}

/// 목록을 아무도 보지 않아도 목록용 프로세스가 남지 않게 한다.
async fn retire(live: Weak<Live>, opened: Instant) {
    tokio::time::sleep(CONN_LIFE).await;
    let Some(live) = live.upgrade() else { return };
    let mut slot = live.conn.lock().await;
    if let Some((conn, _)) = slot.take_if(|(_, at)| *at == opened) {
        drop(slot);
        conn.close().await;
    }
}

/// 파일 이름과 주소에 그대로 쓸 수 있는 글자만 남긴다.
fn encode(id: &str) -> String {
    id.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub struct Acp {
    config: PathBuf,
    lang: LangOf,
    /// 마지막으로 읽은 `config.json` 의 수정 시각과 크기.
    stamp: Mutex<Option<(SystemTime, u64)>>,
    agents: RwLock<Vec<Arc<Live>>>,
    folders: Arc<Mutex<Folders>>,
}

impl Acp {
    pub fn new(docent_home: &Path, lang: LangOf) -> Arc<Acp> {
        let acp = Acp { config: docent_home.join("config.json"), lang, stamp: Mutex::new(None), agents: RwLock::default(), folders: Arc::default() };
        acp.reload();
        Arc::new(acp)
    }

    /// `docent agent add` 가 켜져 있는 서버에도 바로 닿게, 설정 파일이 바뀌었으면 다시 읽는다. 읽지 못하면 그대로 둔다.
    fn reload(&self) {
        let now = std::fs::metadata(&self.config).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        let Ok(mut stamp) = self.stamp.lock() else { return };
        if now.is_none() || *stamp == now {
            return;
        }
        let Some(config) = std::fs::read(&self.config).ok().and_then(|b| parse(&String::from_utf8_lossy(&b)).ok()) else { return };
        *stamp = now;
        if let Ok(mut folders) = self.folders.lock() {
            folders.saved = folders_of(&config);
        }
        let Ok(mut agents) = self.agents.write() else { return };
        let old = std::mem::take(&mut *agents);
        *agents = agents_of(&config).into_iter().map(|a| old.iter().find(|l| l.agent == a).cloned().unwrap_or_else(|| Live::new(a, self.folders.clone()))).collect();
    }

    /// 다른 도구의 세션에서 본 작업 폴더. 다음 목록부터 쓴다.
    pub fn saw(&self, seen: Vec<String>) {
        if let Ok(mut folders) = self.folders.lock() {
            folders.seen = seen;
        }
    }

    fn agents(&self) -> Vec<Arc<Live>> {
        self.agents.read().map(|a| a.clone()).unwrap_or_default()
    }

    fn of(&self, sid: &str) -> Option<(Arc<Live>, String)> {
        let (agent, rest) = sid.split_once(':')?;
        let live = self.agents().into_iter().find(|l| l.agent.id == agent)?;
        let id = crate::http::decode_uri_component(rest).ok().filter(|id| encode(id) == rest && !id.is_empty())?;
        Some((live, id))
    }

    /// 이어 쓰던 프로세스를 끝낸다. 서버는 `exit` 로 끝나 `Drop` 이 돌지 않는다.
    pub async fn close(&self) {
        let mut closing = tokio::task::JoinSet::new();
        for live in self.agents() {
            closing.spawn(async move {
                // 목록을 받는 중이면 잠금이 늦게 풀린다. 그 프로세스는 표준 입력이 닫혀 끝난다.
                if let Ok(mut slot) = tokio::time::timeout(Duration::from_secs(1), live.conn.lock()).await
                    && let Some((conn, _)) = slot.take()
                {
                    conn.close().await;
                }
            });
        }
        while closing.join_next().await.is_some() {}
    }

    pub fn owns(&self, sid: &str) -> bool {
        self.of(sid).is_some()
    }

    /// 등록한 모든 에이전트의 세션: (이름, 도슨트 세션 id, 세션).
    pub async fn list(&self) -> Vec<(String, String, Session)> {
        self.reload();
        let mut waiting = Vec::new();
        for live in self.agents() {
            waiting.push(tokio::spawn(async move { (live.agent.id.clone(), live.sessions().await) }));
        }
        let mut out = Vec::new();
        for task in waiting {
            let Ok((agent, sessions)) = task.await else { continue };
            out.extend(sessions.into_iter().map(|s| (agent.clone(), format!("{agent}:{}", encode(&s.id)), s)));
        }
        out
    }

    fn find(&self, sid: &str) -> Result<(Arc<Live>, String)> {
        self.of(sid).ok_or_else(|| Error::new(400, "bad session id"))
    }

    pub async fn transcript(&self, sid: &str) -> Result<String> {
        let ((live, id), lang) = (self.find(sid)?, (self.lang)());
        live.clone().refresh().await;
        let session = live.session(&id, lang).await?;
        let updates = live.load(&session, false, lang).await?;
        Ok(reader::transcript(sid, &live.agent.id, &session.title, &session.cwd, &updates))
    }

    /// 라이브 감시: 지금 목록의 `updatedAt`. 목록이 오래됐으면 받아 온다.
    pub async fn updated(&self, sid: &str) -> Result<Option<String>> {
        let (live, id) = self.find(sid)?;
        live.clone().refresh().await;
        Ok(live.known(&id).and_then(|s| s.updated))
    }

    /// 라이브 감시: 사건 후보. `again` 이면 바뀌지 않았어도 대화를 다시 받는다.
    pub async fn events(&self, sid: &str, again: bool) -> Result<Vec<JsValue>> {
        let ((live, id), lang) = (self.find(sid)?, (self.lang)());
        let session = live.session(&id, lang).await?;
        Ok(reader::events(&live.load(&session, again, lang).await?))
    }
}

/// 등록할 명령을 어디서 띄워도 같게 만든다: 실행 파일은 절대 경로로, 지금 폴더에 있는 파일을 가리키는 인자도 절대 경로로.
pub fn absolute_command(command: &[String]) -> Option<Vec<String>> {
    let (bin, args) = command.split_first()?;
    let bin = if bin.contains(['/', '\\']) { Some(crate::catalog::resolve(Path::new(bin))).filter(|p| p.is_file()) } else { tools::locate(bin) }?;
    let args = args.iter().map(|arg| {
        let path = Path::new(arg);
        if path.extension().is_some() && path.is_relative() && path.is_file() { crate::catalog::resolve(path).to_string_lossy().into_owned() } else { arg.clone() }
    });
    Some(std::iter::once(bin.to_string_lossy().into_owned()).chain(args).collect())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_entries_and_ids() {
        let config = parse(r#"{"agents":{"foo":["/bin/foo","acp"],"claude":["x"],"Bad":["x"],"no-args":[],"odd":["x",1],"b-2":["y"]}}"#).unwrap();
        let ids: Vec<String> = agents_of(&config).into_iter().map(|a| a.id).collect();
        assert_eq!(ids, ["foo", "b-2"]);
        assert!(agents_of(&JsValue::Null).is_empty());
        assert!(KNOWN.iter().all(|(id, ..)| valid_id(id)));
        assert_eq!(encode("a/b c:가"), "a%2Fb%20c%3A%EA%B0%80");
    }

    #[test]
    fn session_ids_belong_only_to_registered_agents() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("config.json"), r#"{"agents":{"foo":["/bin/foo"]}}"#).unwrap();
        let acp = Acp::new(home.path(), Arc::new(|| Lang::Ko));
        assert!(acp.owns("foo:a%2Fb") && !acp.owns("bar:a") && !acp.owns("foo:") && !acp.owns("foo:a/b") && !acp.owns("foo"));
        // 켜져 있는 동안 등록한 에이전트.
        std::fs::write(home.path().join("config.json"), r#"{"agents":{"foo":["/bin/foo"],"bar":["/bin/bar"]}}"#).unwrap();
        let foo = acp.of("foo:a").unwrap().0;
        acp.reload();
        assert!(acp.owns("bar:a") && Arc::ptr_eq(&foo, &acp.of("foo:a").unwrap().0), "바뀌지 않은 에이전트의 상태는 이어진다");
    }
}

//! 텔레그램 봇 통합 시험의 공용 도구: 가짜 Bot API 서버, 가짜 업데이트 포트, 세션 파일을 가진 임시 서버(`App`).
//! 실제 Telegram 은 부르지 않는다. 봇은 `Bot::spawn` 으로 시험이 직접 띄우고 가짜 서버 주소를 준다.
#![allow(dead_code)]
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use docent_core::js::{JsValue, parse, stringify};
use docent_server::jv::{object, s};
use docent_server::secret::SecretStore;
use docent_server::settings::Settings;
use docent_server::store::Store;
use docent_server::telegram::update::{BoxFuture, Installed, UpdateInfo, UpdatePort};
use docent_server::telegram::{Bot, Timing};
use docent_server::{App, open};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

pub const OWNER: i64 = 42;
pub const TOKEN: &str = "123456:SECRET-token_abc";
pub const SESSION_A: &str = "claude:a/s.jsonl";
pub const SESSION_B: &str = "claude:b/s.jsonl";

pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 가짜 서버가 일부러 내는 실패.
#[derive(Clone)]
pub struct Failure {
    pub status: u16,
    pub description: String,
    pub retry_after: Option<u32>,
}

impl Failure {
    pub fn new(status: u16, description: &str) -> Self {
        Self { status, description: description.to_string(), retry_after: None }
    }
}

#[derive(Default)]
struct FakeState {
    calls: Vec<(String, JsValue)>,
    queue: Vec<JsValue>,
    fail: HashMap<String, VecDeque<Failure>>,
    max_offset: i64,
    /// `sendMessage` 마다 `(돌려준 message_id, 보낸 값)`.
    sent: Vec<(i64, JsValue)>,
    /// 화면에 마지막으로 나온 것: `sendMessage` 와 `editMessageText` 마다 `(message_id, 보낸 값)`.
    shown: Vec<(i64, JsValue)>,
}

/// 가짜 Bot API. 모든 호출을 기록한다. `getUpdates` 는 큐가 비면 잠깐 뒤 빈 배열로 답한다.
#[derive(Clone)]
pub struct Fake {
    pub url: String,
    state: Arc<Mutex<FakeState>>,
    ids: Arc<AtomicI64>,
    /// 마지막으로 큐에 넣은 글의 `message_id`.
    last_message: Arc<AtomicI64>,
}

pub async fn fake_telegram() -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fake = Fake { url: format!("http://{}", listener.local_addr().unwrap()), state: Arc::default(), ids: Arc::new(AtomicI64::new(1000)), last_message: Arc::default() };
    let me = fake.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(me.clone().serve(socket));
        }
    });
    fake
}

impl Fake {
    async fn serve(self, mut socket: tokio::net::TcpStream) {
        let mut raw = Vec::new();
        let mut chunk = [0u8; 8192];
        let head_end = loop {
            match socket.read(&mut chunk).await {
                Ok(n) if n > 0 => raw.extend_from_slice(&chunk[..n]),
                _ => return,
            }
            if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
        };
        let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
        let length: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|v| v.trim().parse().ok())).unwrap_or(0);
        while raw.len() < head_end + length {
            match socket.read(&mut chunk).await {
                Ok(n) if n > 0 => raw.extend_from_slice(&chunk[..n]),
                _ => break,
            }
        }
        let params = parse(&String::from_utf8_lossy(&raw[head_end..])).unwrap_or(JsValue::Null);
        let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
        let method = path.rsplit('/').next().unwrap_or("").to_string();
        let (failure, queued) = {
            let mut st = lock(&self.state);
            st.calls.push((method.clone(), params.clone()));
            let failure = st.fail.get_mut(&method).and_then(VecDeque::pop_front);
            let mut queued = Vec::new();
            if method == "getUpdates" && failure.is_none() {
                if let JsValue::Number(offset) = params.get("offset") {
                    st.max_offset = st.max_offset.max(*offset as i64);
                }
                queued = std::mem::take(&mut st.queue);
            }
            (failure, queued)
        };
        let (status, body) = match failure {
            Some(f) => {
                let retry = f.retry_after.map(|r| format!(r#","parameters":{{"retry_after":{r}}}"#)).unwrap_or_default();
                (f.status, format!(r#"{{"ok":false,"error_code":{},"description":{}{retry}}}"#, f.status, stringify(&s(&f.description)).unwrap_or_default()))
            }
            None => {
                let result = match method.as_str() {
                    "getMe" => r#"{"username":"docent_bot"}"#.to_string(),
                    "getUpdates" if queued.is_empty() => {
                        tokio::time::sleep(Duration::from_millis(15)).await;
                        "[]".to_string()
                    }
                    "getUpdates" => stringify(&JsValue::Array(queued)).unwrap_or_default(),
                    "sendMessage" => {
                        let id = self.ids.fetch_add(1, Ordering::SeqCst);
                        {
                            let mut st = lock(&self.state);
                            st.sent.push((id, params.clone()));
                            st.shown.push((id, params.clone()));
                        }
                        format!(r#"{{"message_id":{id}}}"#)
                    }
                    "editMessageText" => {
                        let id = number(params.get("message_id"));
                        lock(&self.state).shown.push((id, params.clone()));
                        "true".to_string()
                    }
                    _ => "true".to_string(),
                };
                (200, format!(r#"{{"ok":true,"result":{result}}}"#))
            }
        };
        let reply = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
        let _ = socket.write_all(reply.as_bytes()).await;
    }

    pub fn fail(&self, method: &str, failure: Failure) {
        lock(&self.state).fail.entry(method.to_string()).or_default().push_back(failure);
    }

    pub fn calls(&self, method: &str) -> Vec<JsValue> {
        lock(&self.state).calls.iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
    }

    pub fn count(&self, method: &str) -> usize {
        self.calls(method).len()
    }

    /// 보낸 `sendMessage` 의 글.
    pub fn texts(&self) -> Vec<String> {
        self.calls("sendMessage").iter().map(|p| text_of(p.get("text"))).collect()
    }

    /// 이 id 까지의 업데이트가 처리돼 다음 `getUpdates` 가 나갔는가.
    pub fn processed(&self, update_id: i64) -> bool {
        lock(&self.state).max_offset > update_id
    }

    pub fn push(&self, update: JsValue) -> i64 {
        let id = self.ids.fetch_add(1, Ordering::SeqCst);
        let mut with_id = docent_server::jv::spread(&update);
        with_id.set("update_id", JsValue::Number(id as f64));
        lock(&self.state).queue.push(JsValue::Object(with_id));
        id
    }

    /// 개인 채팅 글 한 건.
    pub fn say(&self, from: i64, text: &str) -> i64 {
        self.say_with(from, text, JsValue::Undefined)
    }

    /// `extra`(예: `reply_to_message`)를 더한 글 한 건.
    pub fn say_with(&self, from: i64, text: &str, extra: JsValue) -> i64 {
        let mut message = docent_server::jv::spread(&extra);
        let message_id = self.ids.fetch_add(1, Ordering::SeqCst);
        self.last_message.store(message_id, Ordering::SeqCst);
        message.set("message_id", JsValue::Number(message_id as f64));
        message.set("from", object([("id", JsValue::Number(from as f64))]));
        message.set("chat", object([("id", JsValue::Number(from as f64)), ("type", s("private"))]));
        message.set("text", s(text));
        self.push(object([("message", JsValue::Object(message))]))
    }

    pub fn last_message_id(&self) -> i64 {
        self.last_message.load(Ordering::SeqCst)
    }

    /// 개인 채팅이 아닌 곳(그룹)의 글 한 건.
    pub fn say_in_group(&self, from: i64, text: &str) -> i64 {
        let message = object([("message_id", JsValue::Number(1.0)), ("from", object([("id", JsValue::Number(from as f64))])), ("chat", object([("id", JsValue::Number(-100.0)), ("type", s("group"))])), ("text", s(text))]);
        self.push(object([("message", message)]))
    }

    /// 버튼 누르기 한 건. `message_id` 는 버튼이 달린 메시지 번호.
    pub fn press(&self, from: i64, data: &str, message_id: i64) -> i64 {
        let query = object([
            ("id", s(&format!("cb{}", self.ids.load(Ordering::SeqCst)))),
            ("from", object([("id", JsValue::Number(from as f64))])),
            ("data", s(data)),
            ("message", object([("message_id", JsValue::Number(message_id as f64)), ("chat", object([("id", JsValue::Number(from as f64)), ("type", s("private"))]))])),
        ]);
        self.push(object([("callback_query", query)]))
    }

    /// 사용자가 초안의 멈춤 버튼을 눌렀다는 업데이트 한 건.
    pub fn stopped(&self, from: i64, draft_id: i64) -> i64 {
        let info = object([("chat", object([("id", JsValue::Number(from as f64)), ("type", s("private"))])), ("draft_id", JsValue::Number(draft_id as f64))]);
        self.push(object([("stopped_message_generation", info)]))
    }

    /// 마지막으로 보낸 메시지에 달린 버튼들(평평하게).
    pub fn last_buttons(&self) -> Vec<(String, String)> {
        let calls = self.calls("sendMessage");
        buttons_of(calls.last().map_or(&JsValue::Undefined, |p| p.get("reply_markup")))
    }

    /// 글에 `fragment` 가 든 마지막 메시지의 `(message_id, 보낸 값)`.
    pub fn find_sent(&self, fragment: &str) -> Option<(i64, JsValue)> {
        lock(&self.state).sent.iter().rev().find(|(_, p)| text_of(p.get("text")).contains(fragment)).cloned()
    }

    pub fn last_sent(&self) -> Option<(i64, JsValue)> {
        lock(&self.state).sent.last().cloned()
    }

    /// 화면에 마지막으로 나온 메시지(보냈거나 고친 것)의 `(message_id, 값)`.
    pub fn shown(&self) -> Option<(i64, JsValue)> {
        lock(&self.state).shown.last().cloned()
    }
}

pub fn number(v: &JsValue) -> i64 {
    match v {
        JsValue::Number(n) => *n as i64,
        _ => 0,
    }
}

pub fn text_of(v: &JsValue) -> String {
    v.as_str().map(|t| t.to_utf8_lossy()).unwrap_or_default()
}

pub fn buttons_of(markup: &JsValue) -> Vec<(String, String)> {
    markup.get("inline_keyboard").as_array().map(|rows| rows.iter().flat_map(|row| row.as_array().cloned().unwrap_or_default()).map(|b| (text_of(b.get("text")), text_of(b.get("callback_data")))).collect()).unwrap_or_default()
}

/// 폴링이 그 시각까지 반복해서 조건을 본다.
pub async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(8);
    while !check() {
        assert!(Instant::now() < end, "시간 안에 되지 않았어요: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub async fn pause(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// 시험이 빠르게 돌도록 줄인 시간 값.
pub fn quick() -> Timing {
    Timing {
        backoff: vec![Duration::from_millis(10)],
        conflict: Duration::from_millis(60),
        retry_unit: Duration::from_millis(10),
        poll_timeout: 1,
        request_timeout: Duration::from_secs(5),
        follow: Duration::from_millis(300),
        chunk_gap: Duration::from_millis(5),
        draft: Duration::from_millis(10),
        update_first: Duration::from_secs(3600),
        update: Duration::from_secs(3600),
    }
}

/// 가짜 업데이트 포트. 부른 기록을 남기고, 결과는 시험이 바꾼다.
pub struct FakeUpdates {
    pub version: String,
    pub info: Mutex<UpdateInfo>,
    pub check_error: Mutex<Option<String>>,
    pub install_result: Mutex<Result<Installed, String>>,
    pub checks: Mutex<Vec<bool>>,
    pub installs: Mutex<Vec<String>>,
    /// 설치 호출이 이 문(gate)이 열릴 때까지 기다린다.
    pub gate: Mutex<Option<Arc<tokio::sync::Notify>>>,
}

impl FakeUpdates {
    pub fn new(version: &str) -> Arc<Self> {
        let info = UpdateInfo { current: version.to_string(), latest: version.to_string(), available: false, installable: true, reason: None };
        Arc::new(Self {
            version: version.to_string(),
            info: Mutex::new(info),
            check_error: Mutex::default(),
            install_result: Mutex::new(Ok(Installed { updated: true, current: None, latest: None })),
            checks: Mutex::default(),
            installs: Mutex::default(),
            gate: Mutex::default(),
        })
    }

    pub fn available(&self, latest: &str, installable: bool) {
        let mut info = lock(&self.info);
        info.latest = latest.to_string();
        info.available = true;
        info.installable = installable;
        info.reason = (!installable).then(|| "설치 명령으로 설치한 것만 올릴 수 있어요".to_string());
    }
}

impl UpdatePort for FakeUpdates {
    fn version(&self) -> String {
        self.version.clone()
    }

    fn check(&self, fresh: bool) -> BoxFuture<'_, Result<UpdateInfo, String>> {
        Box::pin(async move {
            lock(&self.checks).push(fresh);
            match lock(&self.check_error).clone() {
                Some(error) => Err(error),
                None => Ok(lock(&self.info).clone()),
            }
        })
    }

    fn install(&self, expect: &str) -> BoxFuture<'_, Result<Installed, String>> {
        let expect = expect.to_string();
        Box::pin(async move {
            lock(&self.installs).push(expect);
            let gate = lock(&self.gate).clone();
            if let Some(gate) = gate {
                gate.notified().await;
            }
            lock(&self.install_result).clone()
        })
    }
}

struct NoStore;

impl SecretStore for NoStore {
    fn read(&self, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
}

/// 세션 파일 하나. `rel` 은 `.claude/projects/` 아래 경로(`a/s.jsonl`), `age_min` 분 전에 마지막으로 고쳐진 것으로 한다.
pub struct Sess {
    pub rel: String,
    /// 작업 폴더. `{home}` 은 임시 홈으로 바뀐다.
    pub cwd: String,
    pub age_min: u64,
    /// 사용자 줄 뒤에 더할 줄들.
    pub extra: Vec<String>,
    /// 첫 사용자 줄의 글(세션 제목이 된다).
    pub first: &'static str,
    /// 작업 폴더에 `.git` 을 만들어 저장소로 보이게 한다(프로젝트 단계가 생긴다).
    pub git: bool,
}

impl Sess {
    pub fn new(rel: &str, cwd: &str, age_min: u64) -> Self {
        Self { rel: rel.to_string(), cwd: cwd.to_string(), age_min, extra: vec![], first: "검색 상태를 설명해줘", git: false }
    }

    pub fn git(self) -> Self {
        Self { git: true, ..self }
    }
}

pub struct Opts {
    pub owner: Option<i64>,
    pub sessions: Vec<Sess>,
    /// 처음부터 둘 `telegram.json` 글.
    pub state: Option<String>,
    /// 처음부터 둘 `telegram-pair.json` 글.
    pub pair: Option<String>,
    pub auto_explain: bool,
    /// `DOCENT_PEERS` 글.
    pub peers: Option<String>,
    pub timing: Timing,
    pub version: &'static str,
    /// 봇을 띄우기 전에 가짜 서버에 걸어 둘 실패.
    pub fail: Vec<(&'static str, Failure)>,
    /// `learning.json` 의 `records` 배열 글.
    pub records: String,
    /// 주인이 있으면 가장 최근 사람 세션을 직접 고른 것으로 시작한다(`telegram.json` 의 `following` 이 없을 때만).
    /// 봇은 고른 세션만 따라가므로(ADR 0099) 카드를 보는 시험의 출발점이다.
    pub pin: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self { owner: Some(OWNER), sessions: vec![Sess::new("a/s.jsonl", "/proj-a", 5)], state: None, pair: None, auto_explain: false, peers: None, timing: quick(), version: "0.33.0", fail: vec![], records: "[]".to_string(), pin: true }
    }
}

/// `pin` 이 고를 세션: 자동 실행 구역(`/scratch-zone`) 밖에서 가장 최근에 고쳐진 세션.
fn pinned_state(opts: &Opts) -> Option<String> {
    if !opts.pin || opts.owner.is_none() {
        return opts.state.clone();
    }
    let Some(sess) = opts.sessions.iter().filter(|s| !s.cwd.starts_with("/scratch-zone")).min_by_key(|s| s.age_min) else { return opts.state.clone() };
    let following = docent_server::jv::object([("sessionId", s(&format!("claude:{}", sess.rel))), ("explicit", JsValue::Bool(true))]);
    let mut state = match &opts.state {
        None => JsValue::Object(docent_core::js::JsObject::new()),
        Some(text) => match parse(text) {
            Ok(value @ JsValue::Object(_)) => value,
            _ => return opts.state.clone(),
        },
    };
    let obj = state.as_object_mut()?;
    if obj.get("following").is_none() {
        obj.set("following", following);
    }
    stringify(&state)
}

/// 사용자 줄 하나.
pub fn user_line(text: &str) -> String {
    format!(r#"{{"type":"user","uuid":"u-{}","cwd":"/p","timestamp":"2026-01-01T00:00:00Z","message":{{"role":"user","content":{}}}}}"#, text.len(), stringify(&s(text)).unwrap())
}

/// 질문 도구(`AskUserQuestion`) 줄 하나. 카드가 된다.
pub fn question_line(uuid: &str, timestamp: &str, question: &str) -> String {
    let input = format!(r#"{{"questions":[{{"question":{},"options":[{{"label":"Supabase Realtime","description":"이미 보유"}}]}}]}}"#, stringify(&s(question)).unwrap());
    format!(r#"{{"type":"assistant","uuid":"{uuid}","timestamp":"{timestamp}","message":{{"role":"assistant","content":[{{"type":"tool_use","id":"tool-{uuid}","name":"AskUserQuestion","input":{input}}}]}}}}"#)
}

pub struct Rig {
    pub app: Arc<App>,
    pub bot: Arc<Bot>,
    pub fake: Fake,
    pub updates: Arc<FakeUpdates>,
    pub dir: tempfile::TempDir,
    pub log: Arc<Mutex<Vec<String>>>,
    pub timing: Timing,
}

impl Rig {
    pub fn home(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    pub fn state_dir(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    /// `telegram.json` 의 글.
    pub fn saved(&self) -> JsValue {
        parse(&std::fs::read_to_string(self.state_dir().join("telegram.json")).unwrap_or_default()).unwrap_or(JsValue::Null)
    }

    pub fn config(&self) -> JsValue {
        parse(&std::fs::read_to_string(self.state_dir().join("config.json")).unwrap_or_default()).unwrap_or(JsValue::Null)
    }

    pub fn status(&self) -> JsValue {
        self.bot.status()
    }

    pub fn is_following(&self) -> bool {
        self.status().get("following").truthy()
    }

    pub fn logs(&self) -> Vec<String> {
        lock(&self.log).clone()
    }

    pub async fn following(&self) {
        let end = Instant::now() + Duration::from_secs(8);
        while !self.is_following() {
            assert!(Instant::now() < end, "따라가지 못했어요. 서버 줄: {:?}", self.logs());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// 업데이트 하나를 보내고 처리가 끝날 때까지 기다린다.
    pub async fn send(&self, id: i64) {
        until("업데이트 처리", || self.fake.processed(id)).await;
    }

    pub fn session_path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(".claude/projects").join(rel)
    }

    pub fn append(&self, rel: &str, line: &str) {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(self.session_path(rel)).unwrap();
        writeln!(file, "{line}").unwrap();
    }

    /// 봇을 멈추고 같은 서버에 새 봇을 띄운다(재시작).
    pub async fn restart(&mut self) {
        self.bot.stop().await;
        self.bot = Bot::spawn(TOKEN.to_string(), Some(self.fake.url.clone()), &self.app, self.updates.clone(), self.timing.clone());
    }

    /// 세션 파일 하나를 더 만든다.
    pub fn add_session(&self, sess: &Sess) {
        write_session(self.dir.path(), sess);
    }

    /// 화면에 마지막으로 나온 메시지의 버튼 중 글에 `label` 이 든 것을 누른다. 누른 업데이트 번호를 돌려준다.
    pub fn tap(&self, label: &str) -> i64 {
        let (message_id, shown) = self.fake.shown().expect("눌러 볼 메시지가 있어야 해요");
        let data = buttons_of(shown.get("reply_markup")).into_iter().find(|(text, _)| text.contains(label)).unwrap_or_else(|| panic!("버튼 {label} 이 없어요: {:?}", buttons_of(shown.get("reply_markup")))).1;
        self.fake.press(OWNER, &data, message_id)
    }
}

fn write_session(home: &Path, sess: &Sess) {
    let path = home.join(".claude/projects").join(&sess.rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let cwd = sess.cwd.replace("{home}", &home.to_string_lossy());
    if sess.git {
        std::fs::create_dir_all(Path::new(&cwd).join(".git")).unwrap();
        std::fs::write(Path::new(&cwd).join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    }
    let mut text = format!(
        "{}\n",
        format!(r#"{{"type":"user","uuid":"u1","cwd":{},"timestamp":"2026-01-01T00:00:00Z","message":{{"role":"user","content":{}}}}}"#, stringify(&s(&cwd)).unwrap(), stringify(&s(sess.first)).unwrap())
    );
    for line in &sess.extra {
        text.push_str(line);
        text.push('\n');
    }
    std::fs::write(&path, text).unwrap();
    let modified = std::time::SystemTime::now() - Duration::from_secs(sess.age_min * 60);
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
}

/// 서버(`App`)와 봇을 띄운다. 서버는 가짜 세션만 보고, 모델은 부르지 않는다(미리 설명은 `auto_explain` 일 때만).
pub async fn rig(opts: Opts) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let state = home.join("state");
    std::fs::create_dir_all(&state).unwrap();
    for sess in &opts.sessions {
        write_session(&home, sess);
    }
    // 미리 설명은 켜져 있는 것이 기본이다. 모델을 부르지 않는 시험은 끄고 시작한다.
    let profile = format!(r#"{{"id":"default","name":"기본","defaultDifficulty":"NORMAL","domainDifficulties":{{}},"autoExplain":{}}}"#, opts.auto_explain);
    std::fs::write(state.join("learning.json"), format!(r#"{{"version":1,"profiles":[{profile}],"items":[],"records":{},"requests":{{}}}}"#, opts.records)).unwrap();
    // 임시 폴더 아래 작업 폴더는 기본 규칙이 자동 실행(worker)으로 보므로, 임시 홈 아래는 사람 세션이라고 먼저 정해 둔다.
    // 컴퓨터 이름을 정해 둔다. 정하지 않으면 시험 기계의 호스트 이름(CI 의 macOS 는 70자 가까이)이 카드 채널에 들어가 줄이 잘린다.
    let mut config = format!(r#"{{"machineName":"test-pc","sessionRules":[{{"path":"/scratch-zone/**","auto":"bot"}},{{"path":{},"auto":null}}]"#, stringify(&s(&format!("{}/**", home.to_string_lossy()))).unwrap());
    if let Some(owner) = opts.owner {
        config.push_str(&format!(r#","telegram":{{"owner":{owner}}}"#));
    }
    config.push('}');
    std::fs::write(state.join("config.json"), config).unwrap();
    if let Some(text) = pinned_state(&opts) {
        std::fs::write(state.join("telegram.json"), text).unwrap();
    }
    if let Some(text) = &opts.pair {
        std::fs::write(state.join("telegram-pair.json"), text).unwrap();
    }
    // 포트 0: 서버가 열 때 OS 가 빈 포트를 고른다. 미리 빈 포트를 구해 닫고 다시 열면, 그 사이 병렬 시험의 다른 소켓이 가져가 "Address already in use" 가 난다.
    let mut vars: HashMap<String, String> = [("HOME", home.to_string_lossy().into_owned()), ("DOCENT_HOME", state.to_string_lossy().into_owned()), ("DOCENT_PORT", "0".to_string()), ("DOCENT_PEERS", opts.peers.clone().unwrap_or_default())]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    vars.insert("DOCENT_NO_KEYRING".to_string(), "1".to_string());
    let get = move |name: &str| vars.get(name).cloned();
    let settings = Settings::resolve(&get, state.clone(), parse(&std::fs::read_to_string(state.join("config.json")).unwrap()).unwrap()).unwrap();
    let mut app = App::new(settings, Store::new(state.clone()), "0.33.0", &home).unwrap();
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let lines = log.clone();
    app.log = Arc::new(move |line| lines.lock().unwrap().push(line.to_string()));
    let app = Arc::new(app);
    open(&app, &get, Arc::new(NoStore), Duration::from_secs(5)).await.unwrap();
    let fake = fake_telegram().await;
    for (method, failure) in &opts.fail {
        fake.fail(method, failure.clone());
    }
    let updates = FakeUpdates::new(opts.version);
    let bot = Bot::spawn(TOKEN.to_string(), Some(fake.url.clone()), &app, updates.clone(), opts.timing.clone());
    Rig { app, bot, fake, updates, dir, log, timing: opts.timing }
}

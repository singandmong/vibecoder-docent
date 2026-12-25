//! omp 실행 정책(`app/runner.mjs`, ADR 0028). 호출자는 시스템 프롬프트·입력·모델·중단 신호만 넘긴다.
//! 사용자 전역 설정(기억 recall/retain, 확장·스킬·규칙 탐색, auto thinking)은 docent 호출에 적용하지 않는다.
//! `Explainer` 는 설명 생성기의 경계다(계획 §10). omp 프로세스를 먼저 쓰고, 없거나 켜지지 않으면 `tools` 의 도구로 간다(ADR 0153).
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use docent_core::i18n::{Lang, t, t_with};
use docent_core::js::{JsObject, JsValue, parse, stringify, trim};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, watch};

use crate::error::{Error, Result};
use crate::jv::{is_str, s, string_of, string_or_empty};
use crate::models::omp_command;
use crate::tools::{self, Chat, Tool};

const ISOLATION: &str = "memory:\n  backend: off\nautolearn:\n  enabled: false\n";
/// `--no-tools` 는 내장 도구와 함께 사용자가 연결한 MCP 도구도 막는다. 기록 속 악성 지시가 도구를 부르지 못하게 하고, 도구 설명이 쓰는 토큰도 없앤다(ADR 0160).
const ISOLATION_FLAGS: [&str; 7] = ["--no-session", "--no-title", "--no-extensions", "--no-skills", "--no-rules", "--no-lsp", "--no-tools"];
/// 사용자의 작업 지침 파일(AGENTS.md 등)을 싣지 않는다. 이 옵션을 모르는 옛 omp 는 켜지지 않으므로 있는지 보고 붙인다.
const NO_CONTEXT: &str = "--no-context-files";
const KILL_AFTER: Duration = Duration::from_secs(2);
const ABORT_GRACE: Duration = Duration::from_secs(3);
/// 대신할 도구가 있을 때 omp 가 켜지기를 기다리는 시간. 보통 1초 남짓이다.
const OMP_READY: Duration = Duration::from_secs(8);

// 설명 생성기 실패 글은 답 자리에 그대로 나오므로 그 질문의 언어로 만든다(원시 실행 로그는 저장하지 않는다는 안내가 붙는다).
fn failed(detail: &str, lang: Lang) -> Error {
    Error::new(502, t_with(lang, "server.runner.failed", &[("detail", detail)]))
}

fn empty_answer(lang: Lang) -> Error {
    Error::new(502, t(lang, "server.runner.empty"))
}

/// 띄우지 못했다. 실행 파일이 없으면 무엇을 깔면 되는지 말한다.
fn spawn_error(e: &std::io::Error, lang: Lang) -> Error {
    if e.kind() == std::io::ErrorKind::NotFound {
        return Error::new(502, t(lang, "server.runner.no_tool"));
    }
    failed(spawn_code(e, lang), lang)
}

/// `child.on("error")` 의 `error.code`.
fn spawn_code(e: &std::io::Error, lang: Lang) -> &'static str {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => "EACCES",
        _ => t(lang, "server.runner.spawn_error"),
    }
}

// ───────── 중단 신호 (AbortController) ─────────

/// 중단을 거는 쪽.
pub struct Abort(watch::Sender<bool>);

/// 중단을 듣는 쪽(`AbortSignal`).
#[derive(Clone)]
pub struct Signal(watch::Receiver<bool>);

impl Abort {
    pub fn new() -> (Abort, Signal) {
        let (tx, rx) = watch::channel(false);
        (Abort(tx), Signal(rx))
    }
    /// 처음 걸었으면 참.
    pub fn abort(&self) -> bool {
        !self.0.send_replace(true)
    }
}

impl Signal {
    /// 결코 중단되지 않는 신호.
    pub fn never() -> Signal {
        Abort::new().1
    }
    pub fn aborted(&self) -> bool {
        *self.0.borrow()
    }
    /// 중단될 때 끝난다.
    pub async fn wait(&self) {
        let mut rx = self.0.clone();
        if rx.wait_for(|aborted| *aborted).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
    /// `fut` 를 기다리되 중단되면 `CancelledError`.
    pub async fn or_cancel<T>(&self, fut: impl Future<Output = Result<T>>) -> Result<T> {
        if self.aborted() {
            return Err(Error::cancelled());
        }
        tokio::select! {
            out = fut => out,
            () = self.wait() => Err(Error::cancelled()),
        }
    }
}

// ───────── 경계 ─────────

/// 한 번 묻고 끝나는 호출(학습 분류·분야 판정·용어 추출). 도구 없음.
/// `input` 은 stdin 으로 사용자 메시지 앞에 붙고, `task` 가 그 뒤에 온다. `system` 은 프롬프트 파일 경로다.
pub struct Once<'a> {
    pub system: &'a str,
    pub task: &'a str,
    pub input: &'a str,
    pub model: &'a JsValue,
    pub thinking: &'a str,
    pub signal: Option<&'a Signal>,
    /// 실패 글의 언어. `new` 는 ko 이고 부르는 쪽(설명, 분류, 용어 뽑기, `docent doctor --probe`)이 지금 언어로 정한다.
    pub lang: Lang,
}

impl<'a> Once<'a> {
    pub fn new(system: &'a str, task: &'a str, model: &'a JsValue) -> Self {
        Self { system, task, input: "", model, thinking: "off", signal: None, lang: Lang::Ko }
    }
}

/// 답 하나에 쓴 토큰. `input` 은 캐시를 쓰지 않은 입력, `cache_write` 는 새로 저장한 입력, `cache_read` 는 싸게 다시 읽은 입력이다.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Usage {
    pub input: f64,
    pub cache_write: f64,
    pub cache_read: f64,
    pub output: f64,
}

impl Usage {
    /// 도구마다 다른 이름을 차례대로 받아 읽는다.
    pub(crate) fn read(usage: &JsValue, [input, cache_write, cache_read, output]: [&str; 4]) -> Usage {
        let n = |key: &str| if let JsValue::Number(n) = usage.get(key) { *n } else { 0.0 };
        Usage { input: n(input), cache_write: n(cache_write), cache_read: n(cache_read), output: n(output) }
    }
    pub(crate) fn plus(self, other: Usage) -> Usage {
        Usage { input: self.input + other.input, cache_write: self.cache_write + other.cache_write, cache_read: self.cache_read + other.cache_read, output: self.output + other.output }
    }
    pub fn to_js(self) -> JsValue {
        crate::jv::object([("input", JsValue::Number(self.input)), ("cacheWrite", JsValue::Number(self.cache_write)), ("cacheRead", JsValue::Number(self.cache_read)), ("output", JsValue::Number(self.output))])
    }
}

/// 설명 한 턴이 화면에 흘려보내는 것.
pub struct TurnHooks {
    pub on_delta: Box<dyn Fn(&str) + Send + Sync>,
    pub on_restart: Box<dyn Fn() + Send + Sync>,
    pub on_usage: Box<dyn Fn(Usage) + Send + Sync>,
}

/// 설명 생성기(계획 §10 `Explainer`). 2.0 에서 세션 맡기가 이 경계 뒤의 구현을 바꾼다.
pub trait Explainer: Send + Sync + 'static {
    type Dialog: Dialog;
    fn once(&self, call: Once<'_>) -> impl Future<Output = Result<String>> + Send;
    /// 살아 있는 대화 하나. 같은 대화의 질문은 이어지는 턴이 된다. 생성기가 닫혔으면 `CancelledError`. 실패 글은 `lang`.
    fn conversation(&self, system: &str, model: &JsValue, lang: Lang) -> Result<Self::Dialog>;
}

/// 살아 있는 대화. 한 번에 한 질문만 처리한다. 호출자가 순서를 보장한다.
pub trait Dialog: Send + Sync + 'static {
    fn alive(&self) -> bool;
    /// 질문 하나. 답 전문을 돌려준다. `signal` 로 중단하면 `CancelledError`.
    fn ask(&self, message: String, thinking: &'static str, hooks: TurnHooks, signal: &Signal) -> impl Future<Output = Result<String>> + Send;
    /// 진행 중인 답을 끊고 같은 대화 맥락에 보정을 더해 다시 답하게 한다.
    fn steer(&self, message: String) -> bool;
    fn close(&self);
}

// ───────── omp 프로세스 ─────────

#[derive(Clone, Copy)]
enum Sig {
    Term,
    Kill,
}

/// 띄운 프로세스 하나. 기다리는 일꾼이 `Child` 를 쥐고, 신호와 종료 코드는 채널로 오간다.
pub(crate) struct Proc {
    pub(crate) stdin: tokio::process::ChildStdin,
    pub(crate) stdout: tokio::process::ChildStdout,
    pub(crate) kill: Kill,
    /// 끝나면 `Some(code)`. 신호로 끝났으면 code 는 None.
    exit: watch::Receiver<Option<Option<i32>>>,
}

#[derive(Clone)]
pub(crate) struct Kill(mpsc::UnboundedSender<Sig>);

impl Kill {
    fn send(&self, sig: Sig) {
        let _ = self.0.send(sig);
    }
    /// 끝내 달라고 하고, 듣지 않으면 2초 뒤 강제로 끝낸다. 이미 끝난 프로세스에는 아무 일도 하지 않는다.
    pub(crate) fn stop(&self) {
        self.send(Sig::Term);
        let kill = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(KILL_AFTER).await;
            kill.send(Sig::Kill);
        });
    }
}

async fn exit_code(mut exit: watch::Receiver<Option<Option<i32>>>) -> Option<i32> {
    match exit.wait_for(Option::is_some).await {
        Ok(code) => code.flatten(),
        Err(_) => None,
    }
}

fn model_flags(model: &JsValue) -> Vec<String> {
    if model.truthy() { vec!["--provider".into(), string_of(model.get("provider")), "--model".into(), string_of(model.get("selector"))] } else { vec![] }
}

struct Inner {
    base: Vec<String>,
    /// omp 를 돌릴 폴더. 서버를 켠 폴더의 `.omp` 설정을 읽지 않게 한다.
    cwd: PathBuf,
    no_context: Arc<OnceLock<bool>>,
    timeout: Duration,
    children: Mutex<HashMap<u64, (Kill, watch::Receiver<Option<Option<i32>>>)>>,
    next: AtomicU64,
    closed: AtomicBool,
}

/// omp 를 띄우는 설명 생성기. `OMP_BIN` 이 `.mjs` 등 JS 진입점이면 node 로 실행한다.
#[derive(Clone)]
pub struct Runner(Arc<Inner>);

impl Runner {
    /// 격리 설정(`omp-isolation.yml`)을 `tmp_root` 에 쓴다.
    pub fn new(tmp_root: &Path, timeout: Duration) -> std::io::Result<Self> {
        let isolation = tmp_root.join("omp-isolation.yml");
        std::fs::write(&isolation, ISOLATION)?;
        let mut base = vec!["--config".to_string(), isolation.to_string_lossy().into_owned()];
        base.extend(ISOLATION_FLAGS.iter().map(|f| f.to_string()));
        // 뒤에서 한 번 본다. 그 전에 부르면 옵션 없이 부른다(토큰만 더 쓴다).
        let no_context = Arc::new(OnceLock::new());
        let known = no_context.clone();
        if tools::omp_found() {
            std::thread::spawn(move || {
                let help = omp_command(&["--help"]).as_std_mut().stdin(Stdio::null()).stderr(Stdio::null()).output();
                let _ = known.set(help.is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains(NO_CONTEXT)));
            });
        }
        Ok(Self(Arc::new(Inner { base, cwd: tmp_root.to_path_buf(), no_context, timeout, children: Mutex::default(), next: AtomicU64::new(0), closed: AtomicBool::new(false) })))
    }

    pub(crate) fn timeout(&self) -> Duration {
        self.0.timeout
    }

    pub(crate) fn timed_out(&self, lang: Lang) -> Error {
        failed(t(lang, "server.runner.timeout"), lang)
    }

    fn launch(&self, args: &[String], lang: Lang) -> Result<Proc> {
        let mut cmd = omp_command(args);
        cmd.current_dir(&self.0.cwd);
        self.spawn(cmd, lang)
    }

    /// 모든 호출에 붙는 인자.
    fn base(&self) -> impl Iterator<Item = String> {
        self.0.base.iter().cloned().chain(self.0.no_context.get().is_some_and(|known| *known).then(|| NO_CONTEXT.to_string()))
    }

    pub(crate) fn spawn(&self, mut cmd: tokio::process::Command, lang: Lang) -> Result<Proc> {
        // 닫기 확인, 띄우기, 등록을 자식 목록 잠금 안에서 한다. 닫는 쪽이 목록을 본 뒤에 새 자식이 끼어들지 않는다.
        let mut children = self.0.children.lock().expect("children");
        if self.0.closed.load(Ordering::SeqCst) {
            return Err(Error::cancelled());
        }
        // 도슨트의 비밀값은 자식에게 넘기지 않는다.
        cmd.env("TERM", "dumb").env_remove("DOCENT_TELEGRAM_TOKEN").env_remove("TYPESAFE_API_KEY").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| spawn_error(&e, lang))?;
        let (stdin, stdout) = (child.stdin.take().expect("piped stdin"), child.stdout.take().expect("piped stdout"));
        let (kill, mut kill_rx) = mpsc::unbounded_channel();
        let kill = Kill(kill);
        let (exit_tx, exit) = watch::channel(None);
        let id = self.0.next.fetch_add(1, Ordering::SeqCst);
        children.insert(id, (kill.clone(), exit.clone()));
        drop(children);
        let inner = self.0.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    status = child.wait() => {
                        exit_tx.send_replace(Some(status.ok().and_then(|s| s.code())));
                        break;
                    }
                    Some(sig) = kill_rx.recv() => send_signal(&mut child, sig),
                }
            }
            inner.children.lock().expect("children").remove(&id);
        });
        Ok(Proc { stdin, stdout, kill, exit })
    }

    /// 모든 자식에게 SIGTERM, 2초 안에 안 끝나면 SIGKILL. 이후 새 실행은 `CancelledError`.
    pub async fn close(&self) {
        let children: Vec<_> = {
            let children = self.0.children.lock().expect("children");
            self.0.closed.store(true, Ordering::SeqCst);
            children.values().cloned().collect()
        };
        // 모두에게 한꺼번에(0.x 의 Promise.all). SIGTERM 을 무시하는 자식이 여럿이어도 모두 2초 뒤 SIGKILL 이다.
        let stops: Vec<_> = children
            .into_iter()
            .map(|(kill, exit)| {
                tokio::spawn(async move {
                    kill.stop();
                    if tokio::time::timeout(KILL_AFTER, exit_code(exit.clone())).await.is_err() {
                        kill.send(Sig::Kill);
                        exit_code(exit).await;
                    }
                })
            })
            .collect();
        for stop in stops {
            let _ = stop.await;
        }
    }
}

fn send_signal(child: &mut tokio::process::Child, sig: Sig) {
    #[cfg(unix)]
    if let (Sig::Term, Some(pid)) = (sig, child.id()) {
        // SAFETY: 아직 거두지 않은 자식의 pid 다(이 일꾼이 `Child` 를 쥐고 있다).
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        return;
    }
    // Windows 의 npm 도구는 `.cmd` 아래에서 돈다. 껍데기만 끝내면 모델 호출이 남으므로 자식까지 끝낸다.
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        let _ = std::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    let _ = sig;
    let _ = child.start_kill();
}

/// 한 번 부른 답. JSON 출력의 마지막 `agent_end` 에서 답과 사용량을 읽는다.
/// 그 줄 없이 끝난 JSON 출력은 답이 없는 것이다. JSON 출력이 아니면 앞에 붙은 진행 표시줄(`Working...`, 빈 줄)을 떼고 다듬는다.
fn print_output(stdout: &[u8]) -> String {
    let text = String::from_utf8_lossy(stdout);
    if let Some(end) = text.lines().rev().filter_map(|line| parse(line).ok()).find(|frame| is_str(frame.get("type"), "agent_end")) {
        crate::usage::record(used_by(end.get("messages")));
        return last_assistant_text(end.get("messages"));
    }
    if text.lines().any(|line| parse(line).is_ok_and(|frame| is_str(frame.get("type"), "agent_start"))) {
        return String::new();
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    let skip = lines.iter().take_while(|line| **line == "Working..." || trim(line).is_empty()).count();
    lines.drain(..skip);
    trim(&lines.join("\n")).to_string()
}

impl Runner {
    async fn once_omp(&self, call: &Once<'_>) -> Result<String> {
        let never = Signal::never();
        let signal = call.signal.unwrap_or(&never);
        if signal.aborted() {
            return Err(Error::cancelled());
        }
        let mut args: Vec<String> = ["-p", "--mode", "json"].map(String::from).into();
        args.extend(self.base());
        args.extend(["--thinking", call.thinking, "--system-prompt", call.system].map(String::from));
        args.extend(model_flags(call.model));
        args.push(call.task.to_string());
        let Proc { mut stdin, mut stdout, kill, exit } = self.launch(&args, call.lang)?;
        let input = call.input.as_bytes().to_vec();
        tokio::spawn(async move {
            let _ = stdin.write_all(&input).await;
        });
        let read = async {
            let mut out = Vec::new();
            let _ = stdout.read_to_end(&mut out).await;
            (out, exit_code(exit).await)
        };
        tokio::select! {
            (out, code) = read => match code {
                Some(0) => {
                    let output = print_output(&out);
                    if output.is_empty() { Err(empty_answer(call.lang)) } else { Ok(output) }
                }
                Some(code) => Err(failed(&code.to_string(), call.lang)),
                None => Err(failed(t(call.lang, "server.runner.aborted"), call.lang)),
            },
            () = tokio::time::sleep(self.0.timeout) => {
                kill.stop();
                Err(self.timed_out(call.lang))
            }
            () = signal.wait() => {
                kill.stop();
                Err(Error::cancelled())
            }
        }
    }

    fn omp_conversation(&self, system: &str, model: &JsValue, lang: Lang) -> Result<Conversation> {
        let mut args: Vec<String> = vec!["--mode".into(), "rpc".into()];
        args.extend(self.base());
        args.extend(["--system-prompt", system].map(String::from));
        args.extend(model_flags(model));
        match self.launch(&args, lang) {
            Ok(proc) => Ok(Conversation::start(proc, self.0.timeout, lang)),
            Err(e) if e.cancelled => Err(e),
            Err(e) => Ok(Conversation::dead(e, self.0.timeout, lang)),
        }
    }
}

impl Explainer for Runner {
    type Dialog = Talk;

    async fn once(&self, call: Once<'_>) -> Result<String> {
        let out = self.answer(call).await;
        if out.is_ok() {
            tools::set_answered(Ok(()));
        }
        out
    }

    fn conversation(&self, system: &str, model: &JsValue, lang: Lang) -> Result<Talk> {
        let via = match tools::first(model) {
            Some(tool) => Via::Tool(Chat::new(self.clone(), tool, system, model, lang)),
            None => Via::Omp(self.omp_conversation(system, model, lang)?),
        };
        Ok(Talk { runner: self.clone(), system: system.to_string(), model: model.clone(), lang, via: Mutex::new(via), steers: Mutex::default(), spent: AtomicBool::new(false) })
    }
}

impl Runner {
    async fn answer(&self, call: Once<'_>) -> Result<String> {
        let started = Instant::now();
        // 대신할 도구가 없으면 omp 의 결과를 그대로 돌려준다.
        let Some(tool) = tools::pick(call.model) else { return self.once_omp(&call).await };
        if tools::first(call.model).is_none() {
            match self.once_omp(&call).await {
                // 시간을 다 쓴 실패는 다른 도구로 또 기다리게 하지 않는다.
                Err(e) if !e.cancelled && started.elapsed() < self.0.timeout => {
                    // 켜지지 못한 omp 는 한참 기다린 뒤 끝난다. 다음 호출이 또 기다리지 않게 한다.
                    if started.elapsed() >= OMP_READY {
                        tools::omp_down();
                    }
                }
                out => return out,
            }
        }
        let never = Signal::never();
        let run = tools::Call { tool, system: call.system, model: call.model, thinking: call.thinking, lang: call.lang, signal: call.signal.unwrap_or(&never) };
        tools::run(self, &run, format!("{}\n\n{}", call.input, call.task), None, &mut mpsc::unbounded_channel().1).await
    }
}

// ───────── 살아 있는 대화 ─────────

#[derive(Clone)]
enum Via {
    Omp(Conversation),
    Tool(Arc<Chat>),
}

/// 스레드 하나의 대화. omp 로 시작했다가 첫 답을 내지 못하면 같은 모델을 부를 수 있는 도구로 갈아탄다.
pub struct Talk {
    runner: Runner,
    system: String,
    model: JsValue,
    lang: Lang,
    via: Mutex<Via>,
    /// omp 에 보낸 바로잡기. 도구로 갈아탈 때 질문에 붙인다.
    steers: Mutex<Vec<String>>,
    /// 여러 카드가 나눠 쓰다가 Codex 로 갈아탔다. Codex 는 앞 문답을 매번 다시 보내므로 이 답까지만 쓰고 닫는다.
    spent: AtomicBool,
}

impl Talk {
    fn via(&self) -> Via {
        self.via.lock().expect("talk").clone()
    }

    /// 도구로 갈아타 같은 질문을 다시 묻는다.
    async fn switch(&self, tool: Tool, mut message: String, thinking: &str, hooks: &TurnHooks, signal: &Signal) -> Result<String> {
        let chat = Chat::new(self.runner.clone(), tool, &self.system, &self.model, self.lang);
        self.spent.store(tool == Tool::Codex, Ordering::SeqCst);
        *self.via.lock().expect("talk") = Via::Tool(chat.clone());
        for steer in self.steers.lock().expect("steers").drain(..) {
            message.push_str("\n\n");
            message.push_str(&steer);
        }
        chat.ask(message, thinking, hooks, signal).await
    }
}

impl Dialog for Talk {
    fn alive(&self) -> bool {
        match self.via() {
            Via::Omp(conversation) => conversation.alive(),
            Via::Tool(_) => !self.spent.load(Ordering::SeqCst),
        }
    }

    async fn ask(&self, message: String, thinking: &'static str, hooks: TurnHooks, signal: &Signal) -> Result<String> {
        let out = self.turn(message, thinking, hooks, signal).await;
        if out.is_ok() {
            tools::set_answered(Ok(()));
        }
        out
    }

    fn steer(&self, message: String) -> bool {
        match self.via() {
            Via::Omp(omp) => {
                self.steers.lock().expect("steers").push(message.clone());
                omp.steer(message)
            }
            Via::Tool(chat) => chat.steer(message),
        }
    }

    fn close(&self) {
        match self.via() {
            Via::Omp(omp) => omp.close(),
            Via::Tool(chat) => chat.close(),
        }
    }
}

impl Talk {
    async fn turn(&self, message: String, thinking: &'static str, hooks: TurnHooks, signal: &Signal) -> Result<String> {
        let omp = match self.via() {
            Via::Tool(chat) => return chat.ask(message, thinking, &hooks, signal).await,
            Via::Omp(omp) => omp,
        };
        // 이미 오간 대화가 있으면 도구가 그 맥락을 모르므로 갈아타지 않는다. 풀이 이 대화를 닫고 다음 질문에서 새로 연다.
        let Some(tool) = tools::pick(&self.model).filter(|_| omp.first()) else { return omp.ask(message, thinking, hooks, signal).await };
        let ready = signal.or_cancel(async { Ok(tokio::time::timeout(OMP_READY, omp.ready()).await) }).await?;
        if !matches!(ready, Ok(Ok(()))) {
            omp.close();
            tools::omp_down();
            return self.switch(tool, message, thinking, &hooks, signal).await;
        }
        let started = Instant::now();
        let (hooks, spoke) = (Arc::new(hooks), Arc::new(AtomicBool::new(false)));
        let (delta, restart, usage, said) = (hooks.clone(), hooks.clone(), hooks.clone(), spoke.clone());
        let relay = TurnHooks {
            on_delta: Box::new(move |text| {
                said.store(true, Ordering::SeqCst);
                (delta.on_delta)(text);
            }),
            on_restart: Box::new(move || (restart.on_restart)()),
            on_usage: Box::new(move |used| (usage.on_usage)(used)),
        };
        match omp.ask(message.clone(), thinking, relay, signal).await {
            Err(e) if !e.cancelled && !spoke.load(Ordering::SeqCst) && started.elapsed() < self.runner.timeout() => {
                omp.close();
                self.switch(tool, message, thinking, &hooks, signal).await
            }
            out => out,
        }
    }
}

// ───────── RPC 대화 ─────────

struct Turn {
    seq: u64,
    tx: oneshot::Sender<Result<String>>,
    hooks: TurnHooks,
    text: String,
    restarting: bool,
    saw_start: bool,
    pending_steer: Option<String>,
    aborting: bool,
    timer: Option<tokio::task::AbortHandle>,
}

struct ConvState {
    exited: bool,
    stdin: Option<mpsc::UnboundedSender<String>>,
    responses: HashMap<String, oneshot::Sender<Result<JsValue>>>,
    next_id: u64,
    turn: Option<Turn>,
    turns: u64,
}

struct Conv {
    st: Mutex<ConvState>,
    ready: watch::Sender<Option<Result<()>>>,
    kill: Option<Kill>,
    timeout: Duration,
    /// 이 대화의 언어(풀 키에 언어가 들어 있어 대화마다 하나다). 실패 글을 이 언어로 만든다.
    lang: Lang,
}

/// 살아 있는 `omp --mode rpc` 대화 하나.
#[derive(Clone)]
pub struct Conversation(Arc<Conv>);

fn exited_error(lang: Lang) -> Error {
    Error::new(502, t(lang, "server.runner.exited"))
}

fn rejected(lang: Lang) -> Error {
    Error::new(502, t(lang, "server.runner.rejected"))
}

/// 한 턴의 메시지들에 적힌 사용량의 합.
fn used_by(messages: &JsValue) -> Usage {
    let answers = messages.as_array().into_iter().flatten().filter(|m| is_str(m.get("role"), "assistant"));
    answers.map(|m| Usage::read(m.get("usage"), ["input", "cacheWrite", "cacheRead", "output"])).fold(Usage::default(), Usage::plus)
}

/// 마지막 assistant 메시지의 text 조각을 이어 붙여 다듬은 것.
fn last_assistant_text(messages: &JsValue) -> String {
    let Some(message) = messages.as_array().and_then(|list| list.iter().rev().find(|m| is_str(m.get("role"), "assistant"))) else {
        return String::new();
    };
    let joined: String = message
        .get("content")
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| is_str(block.get("type"), "text"))
        .map(|block| string_or_empty(block.get("text")))
        .collect();
    trim(&joined).to_string()
}

impl ConvState {
    fn end_turn(&mut self, result: Result<String>) {
        if let Some(turn) = self.turn.take() {
            if let Some(timer) = turn.timer {
                timer.abort();
            }
            let _ = turn.tx.send(result);
        }
    }

    fn send(&mut self, command: &[(&str, JsValue)], lang: Lang) -> oneshot::Receiver<Result<JsValue>> {
        let (tx, rx) = oneshot::channel();
        if self.exited {
            let _ = tx.send(Err(exited_error(lang)));
            return rx;
        }
        self.next_id += 1;
        let id = format!("c{}", self.next_id);
        let mut frame = JsObject::new();
        frame.set("id", s(&id));
        for (key, value) in command {
            frame.set(key, value.clone());
        }
        self.responses.insert(id, tx);
        if let Some(stdin) = &self.stdin {
            let _ = stdin.send(format!("{}\n", stringify(&JsValue::Object(frame)).unwrap_or_default()));
        }
        rx
    }
}

async fn response(rx: oneshot::Receiver<Result<JsValue>>, lang: Lang) -> Result<JsValue> {
    rx.await.unwrap_or_else(|_| Err(exited_error(lang)))
}

impl Conv {
    /// 보내고 답은 기다리지 않는다. 거절되면 `end_on_error` 일 때 턴을 실패로 끝낸다.
    fn send_detached(self: &Arc<Self>, st: &mut ConvState, command: &[(&str, JsValue)], end_on_error: bool) {
        let rx = st.send(command, self.lang);
        let conv = self.clone();
        tokio::spawn(async move {
            if let Err(e) = response(rx, conv.lang).await
                && end_on_error
            {
                conv.st.lock().expect("conversation").end_turn(Err(e));
            }
        });
    }

    fn fail(&self, st: &mut ConvState, error: Error) {
        self.ready.send_if_modified(|ready| ready.is_none() && ready.replace(Err(error.clone())).is_none());
        for (_, pending) in st.responses.drain() {
            let _ = pending.send(Err(error.clone()));
        }
        st.end_turn(Err(error));
    }

    fn on_frame(self: &Arc<Self>, frame: &JsValue) {
        let kind = frame.get("type");
        if is_str(kind, "ready") {
            self.ready.send_if_modified(|ready| ready.is_none() && ready.replace(Ok(())).is_none());
            return;
        }
        let mut guard = self.st.lock().expect("conversation");
        let st = &mut *guard;
        if is_str(kind, "response") {
            let failed = matches!(frame.get("success"), JsValue::Bool(false));
            let pending = frame.get("id").as_str().and_then(|id| st.responses.remove(&id.to_utf8_lossy()));
            if let Some(pending) = pending {
                let _ = pending.send(if failed { Err(rejected(self.lang)) } else { Ok(frame.get("data").clone()) });
            } else if failed && st.turn.is_some() && (is_str(frame.get("command"), "prompt") || is_str(frame.get("command"), "abort_and_prompt")) {
                st.end_turn(Err(rejected(self.lang)));
            }
            return;
        }
        let Some(turn) = st.turn.as_mut() else { return };
        if is_str(kind, "agent_start") {
            if turn.restarting {
                turn.restarting = false;
                turn.text.clear();
                (turn.hooks.on_restart)();
            } else if let Some(message) = turn.pending_steer.take() {
                // 첫 턴이 시작되기 전에 온 바로잡기는 시작을 확인한 뒤 보낸다
                turn.restarting = true;
                turn.saw_start = true;
                self.send_detached(st, &[("type", s("abort_and_prompt")), ("message", s(&message))], true);
                return;
            }
            turn.saw_start = true;
            return;
        }
        if is_str(kind, "message_update") {
            let event = frame.get("assistantMessageEvent");
            if let (true, Some(delta), false) = (is_str(event.get("type"), "text_delta"), event.get("delta").as_str(), turn.restarting) {
                let delta = delta.to_utf8_lossy();
                turn.text.push_str(&delta);
                (turn.hooks.on_delta)(&delta);
            }
            return;
        }
        if is_str(kind, "agent_end") && !matches!(frame.get("isTerminal"), JsValue::Bool(false)) {
            // 바로잡기로 끊긴 턴의 종료는 건너뛰고, 다시 시작한 턴의 종료를 기다린다.
            if turn.restarting {
                return;
            }
            if turn.aborting {
                return st.end_turn(Err(Error::cancelled()));
            }
            let used = used_by(frame.get("messages"));
            crate::usage::record(used);
            (turn.hooks.on_usage)(used);
            let mut text = last_assistant_text(frame.get("messages"));
            if text.is_empty() {
                text = trim(&turn.text).to_string();
            }
            st.end_turn(if text.is_empty() { Err(empty_answer(self.lang)) } else { Ok(text) });
        }
    }

    fn on_abort(self: &Arc<Self>) {
        let mut st = self.st.lock().expect("conversation");
        let Some(turn) = st.turn.as_mut() else { return };
        turn.aborting = true;
        self.send_detached(&mut st, &[("type", s("abort"))], false);
        // 중단 응답이 오지 않아도 호출자를 붙잡지 않는다
        let conv = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ABORT_GRACE).await;
            conv.st.lock().expect("conversation").end_turn(Err(Error::cancelled()));
        });
    }
}

impl Conversation {
    fn new(st: ConvState, ready: Option<Result<()>>, kill: Option<Kill>, timeout: Duration, lang: Lang) -> Arc<Conv> {
        Arc::new(Conv { st: Mutex::new(st), ready: watch::channel(ready).0, kill, timeout, lang })
    }

    /// 띄우지 못한 대화. 묻는 즉시 실행 오류다.
    fn dead(error: Error, timeout: Duration, lang: Lang) -> Self {
        let st = ConvState { exited: true, stdin: None, responses: HashMap::new(), next_id: 0, turn: None, turns: 0 };
        Self(Self::new(st, Some(Err(error)), None, timeout, lang))
    }

    fn start(proc: Proc, timeout: Duration, lang: Lang) -> Self {
        let Proc { mut stdin, stdout, kill, exit } = proc;
        let (writer, mut lines) = mpsc::unbounded_channel::<String>();
        let st = ConvState { exited: false, stdin: Some(writer), responses: HashMap::new(), next_id: 0, turn: None, turns: 0 };
        let conv = Self::new(st, None, Some(kill), timeout, lang);
        // 닫으면(보내는 쪽이 모두 사라지면) stdin 을 닫는다.
        tokio::spawn(async move {
            while let Some(line) = lines.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let reader = conv.clone();
        tokio::spawn(async move {
            // 줄 단위로 읽어 여러 바이트 글자가 청크 경계에서 깨지지 않게 한다.
            let mut stdout = BufReader::new(stdout);
            let mut line = Vec::new();
            loop {
                line.clear();
                match stdout.read_until(b'\n', &mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                // 끝 줄바꿈 없는 꼬리는 0.x 처럼 버퍼에 남은 채 버린다.
                let Some(body) = line.strip_suffix(b"\n") else { break };
                let text = String::from_utf8_lossy(body);
                if trim(&text).is_empty() {
                    continue;
                }
                // 프로토콜 밖의 줄은 무시한다
                if let Ok(frame) = parse(&text) {
                    reader.on_frame(&frame);
                }
            }
            let code = exit_code(exit).await;
            let mut st = reader.st.lock().expect("conversation");
            st.exited = true;
            let detail = code.map_or_else(|| t(reader.lang, "server.runner.stopped").to_string(), |c| c.to_string());
            reader.fail(&mut st, Error::new(502, t_with(reader.lang, "server.runner.exited_code", &[("detail", &detail)])));
        });
        Self(conv)
    }
}

impl Conversation {
    /// 아직 묻지 않은 대화인지.
    fn first(&self) -> bool {
        self.0.st.lock().expect("conversation").turns == 0
    }

    /// omp 가 켜질 때까지. 켜지지 못하고 끝나면 그 오류다.
    async fn ready(&self) -> Result<()> {
        let mut ready = self.0.ready.subscribe();
        ready.wait_for(Option::is_some).await.map_or(Err(exited_error(self.0.lang)), |r| r.clone().expect("checked"))
    }
}

impl Dialog for Conversation {
    fn alive(&self) -> bool {
        !self.0.st.lock().expect("conversation").exited
    }

    async fn ask(&self, message: String, thinking: &'static str, hooks: TurnHooks, signal: &Signal) -> Result<String> {
        let conv = &self.0;
        if conv.st.lock().expect("conversation").turn.is_some() {
            return Err(Error::internal("conversation is busy"));
        }
        if signal.aborted() {
            return Err(Error::cancelled());
        }
        self.ready().await?;
        let thinking_rx = conv.st.lock().expect("conversation").send(&[("type", s("set_thinking_level")), ("level", s(thinking))], conv.lang);
        response(thinking_rx, conv.lang).await?;
        if signal.aborted() {
            return Err(Error::cancelled());
        }
        let (tx, result) = oneshot::channel();
        let seq = {
            let mut st = conv.st.lock().expect("conversation");
            st.turns += 1;
            let seq = st.turns;
            let timer = conv.clone();
            let timer = tokio::spawn(async move {
                tokio::time::sleep(timer.timeout).await;
                let mut st = timer.st.lock().expect("conversation");
                if st.turn.as_ref().is_some_and(|t| t.seq == seq) {
                    timer.send_detached(&mut st, &[("type", s("abort"))], false);
                    st.end_turn(Err(failed(t(timer.lang, "server.runner.timeout"), timer.lang)));
                }
            })
            .abort_handle();
            st.turn = Some(Turn { seq, tx, hooks, text: String::new(), restarting: false, saw_start: false, pending_steer: None, aborting: false, timer: Some(timer) });
            seq
        };
        let _ = seq;
        let work = async {
            let prompt = conv.st.lock().expect("conversation").send(&[("type", s("prompt")), ("message", s(&message))], conv.lang);
            response(prompt, conv.lang).await?;
            result.await.unwrap_or_else(|_| Err(exited_error(conv.lang)))
        };
        tokio::pin!(work);
        let mut abort_sent = false;
        let out = loop {
            tokio::select! {
                out = &mut work => break out,
                () = signal.wait(), if !abort_sent => {
                    abort_sent = true;
                    conv.on_abort();
                }
            }
        };
        if let Err(e) = &out {
            conv.st.lock().expect("conversation").end_turn(Err(e.clone()));
        }
        out
    }

    fn steer(&self, message: String) -> bool {
        let conv = &self.0;
        let mut st = conv.st.lock().expect("conversation");
        let Some(turn) = st.turn.as_mut().filter(|t| !t.aborting) else { return false };
        if !turn.saw_start {
            turn.pending_steer = Some(message);
            return true;
        }
        turn.restarting = true;
        conv.send_detached(&mut st, &[("type", s("abort_and_prompt")), ("message", s(&message))], true);
        true
    }

    fn close(&self) {
        let conv = self.0.clone();
        let mut st = conv.st.lock().expect("conversation");
        if st.exited {
            return;
        }
        st.stdin = None;
        drop(st);
        tokio::spawn(async move {
            tokio::time::sleep(KILL_AFTER).await;
            if !conv.st.lock().expect("conversation").exited
                && let Some(kill) = &conv.kill
            {
                kill.stop();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn print_mode_progress_lines_are_dropped() {
        assert_eq!(print_output(b"Working...\n\n  \n{\"a\":1}\nWorking...\n"), "{\"a\":1}\nWorking...");
        assert_eq!(print_output("\u{c124}".as_bytes()), "설");
        assert_eq!(print_output(b"Working...\n"), "");
    }
}

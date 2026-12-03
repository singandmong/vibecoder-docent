//! Herdr agents 창에 도슨트 터미널을 알린다 (0.x `app/terminal-herdr.mjs`, ADR 0043). Herdr 밖에서는 아무것도 하지 않는다.
//! 공식 연동 방식: https://herdr.dev 의 "Add Herdr support to your agent" (report-agent / release-agent).
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Notify;

use crate::env::Env;

pub const HERDR_SOURCE: &str = "vibecoder-docent";
pub const HERDR_AGENT: &str = "docent";
const DEFAULT_URL: &str = "http://127.0.0.1:4747";
/// 명령 한 번에 주는 시간.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);

pub type RunFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Herdr CLI 를 실행하는 쪽. 시험은 가짜를 넣는다. 실패는 알리지 않고 삼킨다(보고는 있으면 좋은 것이다).
pub trait HerdrRun: Send + Sync + 'static {
    fn run(&self, bin: &str, args: Vec<String>) -> RunFuture;
}

/// 실제 프로세스를 실행한다. `timeout` 을 넘기면 죽인다. 입력은 닫고 출력은 버린다.
pub struct ProcessRun {
    pub timeout: Duration,
}

impl Default for ProcessRun {
    fn default() -> Self {
        Self { timeout: COMMAND_TIMEOUT }
    }
}

impl HerdrRun for ProcessRun {
    fn run(&self, bin: &str, args: Vec<String>) -> RunFuture {
        let (bin, timeout) = (bin.to_string(), self.timeout);
        Box::pin(async move {
            let child = tokio::process::Command::new(bin).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).spawn();
            if let Ok(mut child) = child {
                let _ = tokio::time::timeout(timeout, child.wait()).await;
            }
        })
    }
}

/// Herdr 재시작 뒤 같은 창에서 다시 띄울 명령. 첫 단어는 PATH 의 명령 이름이고, 작은따옴표와 제어 문자가 든 주소는 `--url` 을 뺀다.
pub fn resume_command(base_url: Option<&str>) -> Vec<String> {
    let mut command = vec!["docent-tui".to_string()];
    if let Some(url) = base_url.filter(|url| !url.is_empty() && *url != DEFAULT_URL && !url.chars().any(|c| matches!(c, '\'' | '\0'..='\u{1f}' | '\u{7f}'))) {
        command.extend(["--url".to_string(), url.to_string()]);
    }
    command
}

struct State {
    seq: u64,
    last: String,
    pending: Option<(String, String)>,
    in_flight: bool,
    released: bool,
}

struct Inner {
    pane: String,
    bin: String,
    resume: Vec<String>,
    runner: Arc<dyn HerdrRun>,
    now: Box<dyn Fn() -> u64 + Send + Sync>,
    state: Mutex<State>,
    idle: Notify,
}

impl Inner {
    /// seq 는 늘 커진다: `max(seq + 1, now)`.
    fn next_seq(&self, state: &mut State) -> u64 {
        state.seq = (state.seq + 1).max((self.now)());
        state.seq
    }

    /// 보내는 중이 아니고 쌓인 것이 있으면 하나만 보낸다. 끝나면 다시 이어서 본다.
    fn pump(self: &Arc<Self>) {
        let args = {
            let mut state = self.state.lock().expect("Herdr 상태 잠금");
            if state.in_flight || state.released {
                return;
            }
            let Some((agent_state, message)) = state.pending.take() else { return };
            state.in_flight = true;
            let seq = self.next_seq(&mut state);
            let mut args: Vec<String> = ["pane", "report-agent", &self.pane, "--source", HERDR_SOURCE, "--agent", HERDR_AGENT, "--state", &agent_state, "--seq", &seq.to_string()].map(String::from).to_vec();
            if !message.is_empty() {
                args.extend(["--message".to_string(), message]);
            }
            args.push("--".to_string());
            args.extend(self.resume.iter().cloned());
            args
        };
        let inner = Arc::clone(self);
        // 실행은 지금 시작하고(0.x 와 같다) 끝나기를 기다리는 일만 작업으로 돌린다.
        let running = inner.runner.run(&inner.bin, args);
        tokio::spawn(async move {
            running.await;
            inner.state.lock().expect("Herdr 상태 잠금").in_flight = false;
            inner.idle.notify_waiters();
            inner.pump();
        });
    }
}

/// `update(state, message)`: idle | working | blocked. 같은 값은 다시 보내지 않고, 보내는 중에 쌓인 변화는 마지막 것만 보낸다.
/// `release()`: 사용자가 종료할 때 창의 에이전트 표시를 지운다. `update` 는 tokio 런타임 안에서 부른다.
pub struct HerdrReporter {
    inner: Option<Arc<Inner>>,
}

impl HerdrReporter {
    /// Herdr 안(`HERDR_ENV=1` 이고 `HERDR_PANE_ID`, `HERDR_BIN_PATH` 가 있음)이 아니면 아무것도 하지 않는 보고기가 된다.
    pub fn new(env: &Env, base_url: Option<&str>, runner: Arc<dyn HerdrRun>, now: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        let (pane, bin) = (env.get("HERDR_PANE_ID").filter(|v| !v.is_empty()), env.get("HERDR_BIN_PATH").filter(|v| !v.is_empty()));
        let inner = match (env.get("HERDR_ENV"), pane, bin) {
            (Some("1"), Some(pane), Some(bin)) => Some(Arc::new(Inner {
                pane: pane.to_string(),
                bin: bin.to_string(),
                resume: resume_command(base_url),
                runner,
                now: Box::new(now),
                state: Mutex::new(State { seq: 0, last: String::new(), pending: None, in_flight: false, released: false }),
                idle: Notify::new(),
            })),
            _ => None,
        };
        Self { inner }
    }

    pub fn enabled(&self) -> bool {
        self.inner.is_some()
    }

    pub fn update(&self, agent_state: &str, message: &str) {
        let Some(inner) = &self.inner else { return };
        {
            let mut state = inner.state.lock().expect("Herdr 상태 잠금");
            let key = format!("{agent_state}\n{message}");
            if state.released || key == state.last {
                return;
            }
            state.last = key;
            state.pending = Some((agent_state.to_string(), message.to_string()));
        }
        inner.pump();
    }

    /// 보내는 중인 보고가 끝난 뒤 `release-agent` 를 보낸다. 그 뒤의 `update` 는 무시한다.
    pub async fn release(&self) {
        let Some(inner) = &self.inner else { return };
        {
            let mut state = inner.state.lock().expect("Herdr 상태 잠금");
            if state.released {
                return;
            }
            state.released = true;
            state.pending = None;
        }
        loop {
            let notified = inner.idle.notified();
            if !inner.state.lock().expect("Herdr 상태 잠금").in_flight {
                break;
            }
            notified.await;
        }
        let seq = {
            let mut state = inner.state.lock().expect("Herdr 상태 잠금");
            inner.next_seq(&mut state)
        };
        let args = ["pane", "release-agent", &inner.pane, "--source", HERDR_SOURCE, "--agent", HERDR_AGENT, "--seq", &seq.to_string()].map(String::from).to_vec();
        inner.runner.run(&inner.bin, args).await;
    }
}

/// 지금 시각(ms). 보고기의 기본 시계.
pub fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

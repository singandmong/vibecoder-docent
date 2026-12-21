//! 화면 본체 시험 공용 도구: 가상 터미널(출력 프레임을 0.x `tests/terminal.test.mjs:14-78` 처럼 읽는다), 가짜 omp 를 쓰는 Rust 서버(임시 HOME),
//! 가짜 서버(목록 모양만 필요한 시험), 연결을 끊는 중계. 실제 `~/.docent`, 4747, 모델, herdr, 클립보드는 쓰지 않는다.
//! `OMP_BIN` 은 프로세스 전체 값이라 서버를 쓰는 시험은 `Fixture::new` 의 잠금으로 하나씩 돈다.
#![allow(dead_code)]
use std::future::Future;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use docent_core::js::{JsValue, parse, stringify};
use docent_server::settings::Settings;
use docent_server::store::Store;
use docent_server::{App, accept_loop, router};
use docent_tui::env::Env;
use docent_tui::herdr::{HerdrRun, RunFuture};
use docent_tui::transport::HttpTransport;
use docent_tui::{Options, Outcome, Signal, run_terminal};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 조건이 될 때까지 기다린다(30초 한도: 느린 CI 러너에서 15초를 넘긴 적이 있다. 통과하는 시험은 그만큼 기다리지 않는다).
pub async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !check() {
        assert!(Instant::now() < end, "시간 안에 되지 않았어요: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub async fn until_async<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let end = Instant::now() + Duration::from_secs(30);
    while !check().await {
        assert!(Instant::now() < end, "시간 안에 되지 않았어요: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub fn j(text: &str) -> JsValue {
    parse(text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

pub fn text(value: &JsValue) -> String {
    value.as_str().map(|s| s.to_utf8_lossy()).unwrap_or_default()
}

// --- 가상 터미널 ---

/// Node 의 `stripVTControlCharacters`: CSI 와 OSC 를 지운다.
pub fn strip_vt(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(next) = chars.next() {
                    if next == '\x07' || (next == '\x1b' && chars.next() == Some('\\')) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[derive(Default)]
pub struct Frames {
    grid: Vec<String>,
    pub screen: String,
    /// 진짜 커서의 마지막 위치 `(줄, 칸, 보임)`, 1부터.
    pub cursor: Option<(usize, usize, bool)>,
    /// 마지막 프레임이 고친 줄 수. 전체를 다시 그렸으면 None.
    pub patched_rows: Option<usize>,
    pub frames: usize,
    /// 프레임이 아닌 출력(마우스 보고, 제목, 시작과 끝 시퀀스).
    pub other: String,
}

/// `\e[<줄>;<칸>H\e[?25(l|h)\e[?2026l` 로 끝나면 그 값.
fn parse_cursor(text: &str) -> Option<(usize, usize, bool)> {
    let body = text.strip_suffix("\x1b[?2026l")?;
    let visible = match &body[body.len().checked_sub(6)?..] {
        "\x1b[?25h" => true,
        "\x1b[?25l" => false,
        _ => return None,
    };
    let body = &body[..body.len() - 6];
    let at = body.rfind("\x1b[")?;
    let (row, col) = body[at + 2..].strip_suffix('H')?.split_once(';')?;
    Some((row.parse().ok()?, col.parse().ok()?, visible))
}

/// 줄 조각 머리 `\e[<줄>;1H\e[0m\e[2K` 의 `(줄, 길이)`.
fn patch_head(text: &str) -> Option<(usize, usize)> {
    const TAIL: &str = ";1H\x1b[0m\x1b[2K";
    let rest = text.strip_prefix("\x1b[")?;
    let end = rest.find(TAIL)?;
    let row: usize = rest[..end].parse().ok()?;
    Some((row, 2 + end + TAIL.len()))
}

impl Frames {
    fn push(&mut self, text: &str) {
        if !text.contains("\x1b[?2026h") {
            self.other.push_str(text);
            return;
        }
        if let Some(place) = parse_cursor(text) {
            self.cursor = Some(place);
        }
        let mut body = text.replace("\x1b[?2026h", "").replace("\x1b[?2026l", "").replace("\x1b[?25h", "").replace("\x1b[?25l", "");
        if let Some(at) = body.rfind("\x1b[").filter(|&at| body[at + 2..].ends_with('H') && body[at + 2..body.len() - 1].split(';').all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))) {
            body.truncate(at);
        }
        if let Some(full) = body.strip_prefix("\x1b[2J\x1b[H") {
            self.grid = full.split("\r\n").map(String::from).collect();
            self.patched_rows = None;
        } else {
            // `\e[<n>;1H\e[0m\e[2K` 로 시작하는 조각마다 그 줄을 바꾼다(줄 안의 SGR 은 조각 머리가 아니다).
            let heads: Vec<(usize, usize, usize)> = body.match_indices("\x1b[").filter_map(|(at, _)| patch_head(&body[at..]).map(|(row, len)| (at, row, len))).collect();
            for (k, &(at, row, len)) in heads.iter().enumerate() {
                let end = heads.get(k + 1).map_or(body.len(), |next| next.0);
                while self.grid.len() < row {
                    self.grid.push(String::new());
                }
                self.grid[row - 1] = body[at + len..end].to_string();
            }
            self.patched_rows = Some(heads.len());
        }
        self.screen = strip_vt(&self.grid.join("\r\n"));
        self.frames += 1;
    }
}

struct Sink(Arc<Mutex<Frames>>);

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        lock(&self.0).push(&String::from_utf8_lossy(buf));
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// 실제 Herdr 대신 부른 명령을 모으는 실행기.
#[derive(Default)]
pub struct RecordingRun(pub Mutex<Vec<(String, Vec<String>)>>);

impl HerdrRun for RecordingRun {
    fn run(&self, bin: &str, args: Vec<String>) -> RunFuture {
        lock(&self.0).push((bin.to_string(), args));
        Box::pin(async {})
    }
}

pub struct Term {
    input: UnboundedSender<Vec<u8>>,
    sent_inputs: AtomicU64,
    painted_inputs: Arc<AtomicU64>,
    signals: UnboundedSender<Signal>,
    size: Arc<Mutex<(usize, usize)>>,
    frames: Arc<Mutex<Frames>>,
    pub copied: Arc<Mutex<Vec<String>>>,
    pub herdr: Arc<RecordingRun>,
    thread: Option<JoinHandle<Result<Outcome, String>>>,
}

pub struct TermOptions {
    pub env: Vec<(&'static str, String)>,
    pub session: Option<String>,
    pub columns: usize,
    pub rows: usize,
    pub cwd: String,
    /// 참이면 시험용 복사 함수를 넣지 않고 기본 복사(OSC 52, macOS 의 pbcopy)를 쓴다. 이때는 `SSH_CONNECTION` 을 켜서 pbcopy 를 막는다.
    pub system_copy: bool,
}

impl Default for TermOptions {
    fn default() -> Self {
        Self { env: Vec::new(), session: None, columns: 84, rows: 31, cwd: "/nowhere".to_string(), system_copy: false }
    }
}

impl Term {
    /// 서버 주소에 붙은 화면을 따로 도는 스레드에서 시작한다. 세션 선택창이 뜰 때까지 기다리지 않는다.
    pub fn start(url: &str, options: TermOptions) -> Self {
        let (input, input_rx) = unbounded_channel();
        let (signals, signals_rx) = unbounded_channel();
        let frames: Arc<Mutex<Frames>> = Arc::default();
        let painted_inputs = Arc::new(AtomicU64::new(0));
        let size = Arc::new(Mutex::new((options.columns, options.rows)));
        let copied: Arc<Mutex<Vec<String>>> = Arc::default();
        let herdr = Arc::new(RecordingRun::default());
        let mut run = Options::new(url, input_rx, Box::new(Sink(frames.clone())), Box::new({
            let size = size.clone();
            move || *lock(&size)
        }), signals_rx);
        run.env = Env::from_pairs(options.env);
        run.initial_session = options.session;
        run.herdr = herdr.clone();
        run.cwd = options.cwd;
        run.input_painted = Some(painted_inputs.clone());
        if !options.system_copy {
            run.copy = Some(Box::new({
                let copied = copied.clone();
                move |text| lock(&copied).push(text.to_string())
            }));
        }
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("런타임");
            runtime.block_on(run_terminal(run))
        });
        Self { input, sent_inputs: AtomicU64::new(0), painted_inputs, signals, size, frames, copied, herdr, thread: Some(thread) }
    }

    pub fn screen(&self) -> String {
        lock(&self.frames).screen.clone()
    }

    /// 화면 줄(`\r\n` 으로 나눔).
    pub fn rows(&self) -> Vec<String> {
        self.screen().split("\r\n").map(String::from).collect()
    }

    pub fn cursor(&self) -> Option<(usize, usize, bool)> {
        lock(&self.frames).cursor
    }

    pub fn patched_rows(&self) -> Option<usize> {
        lock(&self.frames).patched_rows
    }

    pub fn other(&self) -> String {
        lock(&self.frames).other.clone()
    }

    pub fn frames(&self) -> usize {
        lock(&self.frames).frames
    }

    fn send_seq(&self, keys: &str) -> u64 {
        let seq = self.sent_inputs.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.input.send(keys.as_bytes().to_vec());
        seq
    }

    pub fn send(&self, keys: &str) {
        let _ = self.send_seq(keys);
    }

    /// 입력을 닫는다(표준 입력의 끝).
    pub fn hang_up(&mut self) {
        let (dead, _) = unbounded_channel();
        drop(std::mem::replace(&mut self.input, dead));
    }

    /// 종료 신호(SIGTERM, SIGHUP)를 보낸다.
    pub fn terminate(&self) {
        let _ = self.signals.send(Signal::Terminate);
    }

    /// SGR 마우스 입력. 좌표는 화면의 0부터. action: press, release, drag, wheel-up, wheel-down, right-press, right-release.
    pub fn mouse(&self, action: &str, x: usize, y: usize) {
        let code = match action {
            "press" | "release" => 0,
            "drag" => 32,
            "wheel-up" => 64,
            "wheel-down" => 65,
            "right-press" | "right-release" => 2,
            other => panic!("모르는 마우스 동작 {other}"),
        };
        let last = if action.ends_with("release") { 'm' } else { 'M' };
        self.send(&format!("\u{1b}[<{code};{};{}{last}", x + 1, y + 1));
    }

    /// 입력을 보내고 화면 작업이 그 입력을 처리해 그린 뒤 돌려준다.
    /// 배경 프레임(기록 불러오기, 스피너 등)에 속아 일찍 끝나거나, 화면 변화가 없는 키에서 무한 대기하지 않는다.
    pub async fn key(&self, keys: &str) {
        let target = self.send_seq(keys);
        until(&format!("키 {keys:?} 뒤의 화면 반영"), || self.painted_inputs.load(Ordering::Acquire) >= target).await;
    }

    pub async fn resize(&self, columns: usize, rows: usize) {
        let before = self.frames();
        *lock(&self.size) = (columns, rows);
        let _ = self.signals.send(Signal::Resize);
        until("크기를 바꾼 뒤의 새 프레임", || self.frames() > before).await;
    }

    /// 화면이 멈출 때까지(프레임 수가 100ms 동안 그대로) 기다린다. 시작 직후의 기록 불러오기가 끝난 뒤에 줄 수를 재려고 쓴다.
    pub async fn settle(&self) {
        let (mut last, mut still) = (usize::MAX, 0);
        while still < 5 {
            tokio::time::sleep(Duration::from_millis(30)).await;
            let now = self.frames();
            still = if now == last { still + 1 } else { 0 };
            last = now;
        }
    }

    /// Ctrl+D 로 끝내고 결과를 받는다.
    pub async fn close(&mut self) -> Outcome {
        self.send("\u{4}");
        self.finished().await
    }

    pub async fn finished(&mut self) -> Outcome {
        let thread = self.thread.take().expect("이미 끝났어요");
        let end = Instant::now() + Duration::from_secs(10);
        while !thread.is_finished() {
            assert!(Instant::now() < end, "화면이 끝나지 않았어요:\n{}", self.screen());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        thread.join().expect("화면 스레드").expect("run_terminal")
    }

    pub async fn failed(&mut self) -> String {
        let thread = self.thread.take().expect("이미 끝났어요");
        let end = Instant::now() + Duration::from_secs(10);
        while !thread.is_finished() {
            assert!(Instant::now() < end, "화면이 끝나지 않았어요");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        thread.join().expect("화면 스레드").expect_err("실패해야 해요")
    }

    pub fn row_of(&self, needle: &str) -> Option<usize> {
        self.rows().iter().position(|row| row.contains(needle))
    }

    pub fn selected_row(&self) -> String {
        self.rows().into_iter().find(|row| row.contains('→')).unwrap_or_default()
    }

    /// 세션과 대화를 고르고 대화 화면까지 가는 0.x 하네스(`terminal()`).
    pub async fn open(url: &str, stage: Stage) -> Self {
        let term = Self::start(url, TermOptions::default());
        until("세션 선택창", || term.screen().contains("세션 선택")).await;
        if stage == Stage::Sessions {
            return term;
        }
        term.key("\r").await;
        until("대화 선택창", || term.screen().contains("대화 선택")).await;
        if stage == Stage::Conversations {
            return term;
        }
        term.key("\r").await;
        // 대화를 열면 기록 불러오기, 버전 확인 프레임이 뒤따른다. 화면이 멈춘 뒤 돌려준다.
        // 그러지 않으면 시험의 다음 `key` 가 자기 키가 아닌 늦은 프레임을 보고 끝나, 키 처리 전 화면을 잰다.
        until("기록 불러오기", || !term.screen().contains("불러오는 중")).await;
        term.settle().await;
        term
    }

    /// 선택 목록에서 `label` 항목을 찾아 Enter 로 고른다(0.x `choose`).
    pub async fn choose(&self, shortcut: &str, label: &str) {
        self.key(shortcut).await;
        for _ in 0..20 {
            if self.selected_row().contains(label) {
                self.key("\r").await;
                return;
            }
            self.key("\x1b[B").await;
        }
        panic!("선택 목록에서 {label} 항목을 찾지 못했어요.\n{}", self.screen());
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        // 시험이 먼저 끝나도 화면 스레드를 남기지 않는다.
        let _ = self.input.send(vec![4]);
        if let Some(thread) = self.thread.take() {
            let end = Instant::now() + Duration::from_secs(3);
            while !thread.is_finished() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// 세션 선택창에서 멈춘다.
    Sessions,
    /// 세션을 고르고 대화 선택창에서 멈춘다.
    Conversations,
    /// 대화 화면까지 간다.
    Thread,
}

// --- Rust 서버와 가짜 omp ---

/// 가짜 omp(sh). 설명 요청이 오면 조각으로 나눠 답하고 끝낸다. `slow` 파일이 있으면 조각 사이에 그 초만큼 쉰다.
/// 새 요청이나 중단이 오면 진행 중이던 답은 멈춘다(`current` 파일의 번호가 바뀐다). 설명마다 `calls.log` 에 한 줄 남긴다.
const OMP: &str = r##"#!/bin/sh
dir=$(dirname "$0")
mode=""; prev=""
for a in "$@"; do
  [ "$prev" = "--mode" ] && mode="$a"
  prev="$a"
done
if [ "$1" = "--version" ]; then echo "omp-fake 0.0.0"; exit 0; fi
if [ "$1" = "models" ]; then cat "$dir/catalog.json"; exit 0; fi
if [ "$mode" != "rpc" ]; then
  case "$*" in *learning-planner.txt*) echo '{"kind":"why","domains":[],"concepts":[]}';; *) echo '[]';; esac
  exit 0
fi
run() {
  mine="$1"; steered="$2"
  echo "explain" >> "$dir/calls.log"
  printf '{"type":"agent_start"}\n'
  pause() { [ -f "$dir/slow" ] && sleep "$(cat "$dir/slow")"; [ "$(cat "$dir/current")" = "$mine" ]; }
  pause || exit 0
  printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"# default\\n\\n"}}\n'
  pause || exit 0
  printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"설명 깊이와 출력을 줄이지 않은 답변"}}\n'
  pause || exit 0
  printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"입니다."}}\n'
  text='# default\\n\\n설명 깊이와 출력을 줄이지 않은 답변입니다.'
  if [ -n "$steered" ]; then
    pause || exit 0
    printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"\\n\\n보정을 반영했어요."}}\n'
    text="$text"'\\n\\n보정을 반영했어요.'
  fi
  [ "$(cat "$dir/current")" = "$mine" ] || exit 0
  : > "$dir/current"
  printf '{"type":"agent_end","messages":[{"role":"user","content":[{"type":"text","text":"q"}]},{"role":"assistant","content":[{"type":"text","text":"%s"}]}]}\n' "$text"
}
printf '{"type":"ready","protocolVersion":1}\n'
turn=0
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\("[^"]*"\).*/\1/p')
  command=$(printf '%s' "$line" | sed -n 's/^{"id":"[^"]*","type":"\([a-z_]*\)".*/\1/p')
  case "$command" in
    prompt|abort_and_prompt)
      turn=$((turn + 1))
      echo "$turn" > "$dir/current"
      [ "$command" = abort_and_prompt ] && printf '{"type":"agent_end","messages":[]}\n'
      printf '{"id":%s,"type":"response","command":"%s","success":true}\n' "$id" "$command"
      steered=""
      case "$line" in *바로잡기*) steered=1;; esac
      run "$turn" "$steered" &
      ;;
    abort)
      : > "$dir/current"
      printf '{"id":%s,"type":"response","command":"abort","success":true}\n' "$id"
      printf '{"type":"agent_end","messages":[]}\n'
      ;;
    *)
      printf '{"id":%s,"type":"response","command":"%s","success":true}\n' "$id" "$command"
      ;;
  esac
done
wait
"##;

const CATALOG: &str = r#"{"models":[{"kind":"chat","provider":"fixture","id":"vendor/cheap","selector":"fixture/vendor/cheap","name":"Cheap","cost":{"input":0.15,"output":0.6,"cacheRead":0.003}},{"kind":"chat","provider":"fixture","id":"other","selector":"fixture/other","name":"Other","cost":{"input":0,"output":0}},{"kind":"embedding","provider":"fixture","id":"embed","selector":"fixture/embed","name":"Embedding","cost":{"input":1,"output":1}}]}"#;

static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub const SESSION: &str = "claude:project/session.jsonl";
pub const FIRST_MODEL: &str = "fixture/vendor/cheap";
pub const SECOND_MODEL: &str = "fixture/other";

pub struct Fixture {
    _turn: tokio::sync::MutexGuard<'static, ()>,
    pub dir: tempfile::TempDir,
    pub url: String,
    pub transport: Arc<HttpTransport>,
}

fn age(path: &std::path::Path, seconds: u64) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - Duration::from_secs(seconds)).unwrap();
}

impl Fixture {
    pub async fn new() -> Self {
        Self::with_config("").await
    }

    /// `rules` 는 config.json 의 `sessionRules` 에 더할 규칙(JSON 조각, 앞에 쉼표 없이).
    pub async fn with_config(rules: &str) -> Self {
        let turn = ONE_AT_A_TIME.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let state = home.join("state");
        std::fs::create_dir_all(&state).unwrap();
        let script = home.join("omp.sh");
        std::fs::write(&script, OMP).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(home.join("catalog.json"), CATALOG).unwrap();
        std::fs::write(home.join("calls.log"), "").unwrap();
        // SAFETY: 서버를 쓰는 시험은 `ONE_AT_A_TIME` 으로 하나씩 돌고, 서버를 만들기 전에 정한다.
        unsafe { std::env::set_var("OMP_BIN", &script) };
        let session = home.join(".claude/projects/project/session.jsonl");
        std::fs::create_dir_all(session.parent().unwrap()).unwrap();
        std::fs::write(&session, r#"{"type":"user","uuid":"u1","cwd":"/project","timestamp":"2026-01-01T00:00:00Z","message":{"role":"user","content":"검색 상태를 설명해줘"}}"#.to_string() + "\n").unwrap();
        age(&session, 300);
        std::fs::write(state.join("learning.json"), r#"{"version":1,"profiles":[{"id":"default","name":"기본","defaultDifficulty":"NORMAL","domainDifficulties":{},"autoExplain":false}],"items":[],"records":[],"requests":{}}"#).unwrap();
        let extra = if rules.is_empty() { String::new() } else { format!(",{rules}") };
        let config = format!(r#"{{"sessionRules":[{{"path":"/scratch-zone/**","auto":"bot"}},{{"path":"/worker-zone/**","auto":"worker"}}{extra},{{"path":"{}/**","auto":null}}]}}"#, home.to_string_lossy());
        std::fs::write(state.join("config.json"), &config).unwrap();
        let vars = [("HOME", home.to_string_lossy().into_owned()), ("DOCENT_HOME", state.to_string_lossy().into_owned()), ("DOCENT_NO_KEYRING", "1".to_string())];
        let get = move |name: &str| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone());
        let settings = Settings::resolve(&get, state.clone(), parse(&config).unwrap()).unwrap();
        let app = Arc::new(App::new(settings, Store::new(state.clone()), docent_core::VERSION, &home).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(accept_loop(listener, router(app)));
        let transport = Arc::new(HttpTransport::new(&url).unwrap());
        Self { _turn: turn, dir, url, transport }
    }

    pub fn home(&self) -> std::path::PathBuf {
        self.dir.path().to_path_buf()
    }

    /// 설명이 조각 사이에 쉬는 초. None 이면 쉬지 않는다.
    pub fn slow(&self, seconds: Option<&str>) {
        let path = self.home().join("slow");
        match seconds {
            Some(seconds) => std::fs::write(path, seconds).unwrap(),
            None => {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// 지금까지 omp 가 설명한 횟수.
    pub fn explanations(&self) -> usize {
        std::fs::read_to_string(self.home().join("calls.log")).unwrap_or_default().lines().filter(|l| *l == "explain").count()
    }

    pub fn append_session(&self, entry: &str) {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new().append(true).open(self.home().join(".claude/projects/project/session.jsonl")).unwrap();
        writeln!(file, "{entry}").unwrap();
    }

    /// 다른 프로젝트 세션 파일. `title` 이 첫 질문이라 목록의 제목이 된다.
    pub fn add_session(&self, name: &str, cwd: &str, title: &str, age_seconds: u64) {
        let path = self.home().join(format!(".claude/projects/{name}/session.jsonl"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!(r#"{{"type":"user","uuid":"u1","cwd":"{cwd}","timestamp":"2026-01-01T00:00:00Z","message":{{"role":"user","content":"{title}"}}}}"#) + "\n").unwrap();
        age(&path, age_seconds);
    }

    pub async fn history(&self) -> Vec<JsValue> {
        self.history_of("default").await
    }

    pub async fn history_of(&self, profile: &str) -> Vec<JsValue> {
        self.transport.history(SESSION, profile).await.unwrap().as_array().cloned().unwrap_or_default()
    }

    pub async fn questions(&self) -> Vec<String> {
        self.history().await.iter().map(|row| text(row.get("question"))).collect()
    }

    pub async fn jobs(&self) -> usize {
        self.transport.jobs(SESSION, "default").await.unwrap().as_array().map_or(0, Vec::len)
    }

    /// 서버에 저장된 즐겨찾기의 스레드들.
    pub async fn favorites(&self) -> Vec<String> {
        self.transport.favorites(SESSION, "default").await.unwrap().as_array().map(|list| list.iter().map(|entry| text(entry.get("thread"))).collect()).unwrap_or_default()
    }

    /// 질문을 NDJSON 으로 끝까지 보내고 결과를 돌려준다(0.x `f.ask`).
    pub async fn ask(&self, request_id: &str, question: &str, focus: Option<(&str, &str)>) -> JsValue {
        let mut body = vec![("id", JsValue::str(SESSION)), ("question", JsValue::str(question)), ("requestId", JsValue::str(request_id)), ("profileId", JsValue::str("default"))];
        if let Some((label, text)) = focus {
            body.push(("focus", JsValue::object([("label", JsValue::str(label)), ("text", JsValue::str(text))])));
        }
        self.transport.ask(&JsValue::object_from(body), |_| {}).await.unwrap()
    }

    pub async fn profiles(&self) -> Vec<JsValue> {
        self.transport.profiles().await.unwrap().as_array().cloned().unwrap()
    }

    pub async fn default_profile(&self) -> JsValue {
        self.profiles().await.into_iter().find(|p| text(p.get("id")) == "default").unwrap()
    }

    /// 새 프로필을 만들고 그 id 를 돌려준다.
    pub async fn create_profile(&self, name: &str) -> String {
        let body = format!(r#"{{"name":"{name}"}}"#);
        let (status, reply) = post_json(&self.url, "/api/profiles", &body).await;
        assert!((200..300).contains(&status), "프로필 만들기 실패: {status} {}", stringify(&reply).unwrap_or_default());
        text(reply.get("id"))
    }
}

/// `JsValue::object` 는 상수 길이 배열만 받아서 목록으로 만드는 도우미.
pub trait ObjectFrom {
    fn object_from(pairs: Vec<(&str, JsValue)>) -> JsValue;
}

impl ObjectFrom for JsValue {
    fn object_from(pairs: Vec<(&str, JsValue)>) -> JsValue {
        let mut object = docent_core::js::JsObject::new();
        for (key, value) in pairs {
            object.set(key, value);
        }
        JsValue::Object(object)
    }
}

/// 가장 단순한 HTTP/1.0 POST(JSON). 상태와 JSON 응답을 돌려준다.
pub async fn post_json(url: &str, path: &str, body: &str) -> (u16, JsValue) {
    let host = url.trim_start_matches("http://");
    let mut stream = TcpStream::connect(host).await.unwrap();
    let request = format!("POST {path} HTTP/1.0\r\nHost: {host}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let (head, payload) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, parse(payload).unwrap_or(JsValue::Null))
}

// --- 가짜 서버 ---

/// 정해 둔 JSON 으로 답하는 서버. 목록 모양만 필요한 시험에서 쓴다. `/api/live` 는 열어 둔 채 기다린다.
pub struct Stub {
    pub url: String,
}

impl Stub {
    /// `routes`: (경로, JSON 본문). 경로는 질의 앞부분이 같으면 맞는다. 모르는 경로는 404.
    pub async fn start(routes: Vec<(&'static str, String)>) -> Self {
        Self::start_with(routes, None).await
    }

    async fn start_with(routes: Vec<(&'static str, String)>, delay: Option<(&'static str, Duration)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let routes = Arc::new(routes);
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let routes = routes.clone();
                tokio::spawn(async move {
                    let mut buffer = vec![0u8; 8192];
                    let n = stream.read(&mut buffer).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buffer[..n]).into_owned();
                    let path = head.split(' ').nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_string();
                    if path == "/api/live" {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\n\r\n: ok\n\n").await;
                        tokio::time::sleep(Duration::from_secs(3600)).await;
                        return;
                    }
                    if let Some((_, wait)) = delay.filter(|(slow, _)| *slow == path) {
                        tokio::time::sleep(wait).await;
                    }
                    let keyed = format!("{} {path}", head.split(' ').next().unwrap_or(""));
                    let (status, body) = match routes.iter().find(|(route, _)| *route == keyed).or_else(|| routes.iter().find(|(route, _)| *route == path)) {
                        Some((_, body)) => ("200 OK", body.clone()),
                        None => ("404 Not Found", r#"{"error":"없는 경로예요"}"#.to_string()),
                    };
                    let reply = format!("HTTP/1.1 {status}\r\ncontent-type: application/json; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                    let _ = stream.write_all(reply.as_bytes()).await;
                });
            }
        });
        Self { url }
    }

    /// 화면이 시작하는 데 필요한 응답과 세션 목록을 갖춘 서버.
    pub async fn with_sessions(sessions: &JsValue) -> Self {
        Self::with_routes(sessions, "[]", Vec::new()).await
    }

    /// `with_sessions` 인데 `/api/sessions` 만 `delay` 뒤에 답한다(화면의 첫 조회가 오래 걸리는 서버). 아주 길게 주면 답하지 않는 서버다.
    pub async fn delayed(sessions: &JsValue, delay: Duration) -> Self {
        Self::start_with(Self::routes(sessions, "[]", Vec::new()), Some(("/api/sessions", delay))).await
    }

    /// `with_sessions` 에 문답 기록(`history` JSON)과 덮어쓸 경로를 더한다. `extra` 가 먼저 맞는다(`"POST /api/update"` 꼴 경로도 된다).
    pub async fn with_routes(sessions: &JsValue, history: &str, extra: Vec<(&'static str, String)>) -> Self {
        Self::start(Self::routes(sessions, history, extra)).await
    }

    fn routes(sessions: &JsValue, history: &str, extra: Vec<(&'static str, String)>) -> Vec<(&'static str, String)> {
        let mut routes = extra;
        routes.extend([
            ("/api/profiles", r#"[{"id":"default","name":"기본","defaultDifficulty":"NORMAL"}]"#.to_string()),
            ("/api/sessions", stringify(sessions).unwrap()),
            ("/api/history", history.to_string()),
            ("/api/favorites", "[]".to_string()),
            ("/api/jobs", "[]".to_string()),
            ("/api/models", r#"{"models":[]}"#.to_string()),
            ("/api/session-model", r#"{"raw":null,"model":null}"#.to_string()),
            ("/api/health", format!(r#"{{"app":"vibecoder-docent","version":"{}"}}"#, docent_core::VERSION)),
        ]);
        routes
    }
}

/// 서버 앞에 서서 첫 `/api/ask` 응답을 첫 조각만 주고 끊는 중계. 받은 `/api/ask` 본문을 모은다.
pub struct CutProxy {
    pub url: String,
    pub asks: Arc<Mutex<Vec<JsValue>>>,
}

impl CutProxy {
    pub async fn start(upstream: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let upstream = upstream.trim_start_matches("http://").to_string();
        let asks: Arc<Mutex<Vec<JsValue>>> = Arc::default();
        let seen = asks.clone();
        tokio::spawn(async move {
            loop {
                let Ok((client, _)) = listener.accept().await else { return };
                let (upstream, seen) = (upstream.clone(), seen.clone());
                tokio::spawn(async move {
                    let _ = relay(client, &upstream, &seen).await;
                });
            }
        });
        Self { url, asks }
    }
}

async fn relay(mut client: TcpStream, upstream: &str, asks: &Arc<Mutex<Vec<JsValue>>>) -> std::io::Result<()> {
    // 요청 머리와 본문(content-length)을 다 읽는다.
    let mut request = Vec::new();
    let mut chunk = [0u8; 8192];
    let (head_end, length) = loop {
        let n = client.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        request.extend_from_slice(&chunk[..n]);
        if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&request[..at]).to_lowercase();
            let length = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
            break (at + 4, length);
        }
    };
    while request.len() < head_end + length {
        let n = client.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        request.extend_from_slice(&chunk[..n]);
    }
    let first_line = String::from_utf8_lossy(&request[..request.iter().position(|b| *b == b'\r').unwrap_or(0)]).into_owned();
    let is_ask = first_line.starts_with("POST /api/ask ");
    let first_ask = is_ask && {
        let mut asks = lock(asks);
        asks.push(parse(&String::from_utf8_lossy(&request[head_end..])).unwrap_or(JsValue::Null));
        asks.len() == 1
    };
    let mut server = TcpStream::connect(upstream).await?;
    server.write_all(&request).await?;
    if first_ask {
        // 응답 머리와 첫 본문 조각만 전하고 끊는다(설명은 서버에서 계속된다).
        let mut sent: Vec<u8> = Vec::new();
        loop {
            let n = server.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            client.write_all(&chunk[..n]).await?;
            sent.extend_from_slice(&chunk[..n]);
            if sent.windows(4).position(|w| w == b"\r\n\r\n").is_some_and(|at| sent.len() > at + 4) {
                break;
            }
        }
        client.shutdown().await?;
        return Ok(());
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
    Ok(())
}

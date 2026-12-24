//! 터미널 화면 본체 (0.x `app/terminal-ui.mjs` 의 `runTerminal`, 계획 §6 터미널, P4-D).
//! 줄 렌더러(계약 1)를 직접 쓴다: 줄 문자열 배열을 만들어 크기나 줄 수가 바뀌면 `\e[2J\e[H` 전체, 아니면 바뀐 줄만
//! `\e[i;1H\e[0m\e[2K` 로 다시 쓰고 프레임마다 `?2026h`…`?2026l` 로 묶는다. 프레임 끝에 CUP 으로 진짜 커서를 입력 자리에 둔다(한글 IME).
//!
//! 입출력은 모두 주입한다(`Options`): 입력은 바이트 조각 채널, 출력은 `Write`, 크기는 함수, 크기 변경과 종료 신호는 채널, 환경은 `Env`,
//! 클립보드와 Herdr 실행기와 시계도 넣는다. 실제 터미널(원시 모드, 크기, stdin)은 `tty` 모듈과 `docent tui` 가 만들어 넣는다.
//!
//! 화면 상태는 `run_terminal` 하나의 작업이 혼자 쥔다(락 없음). 서버 호출은 작업을 띄워 결과를 `Msg` 로 돌려받고,
//! 세션 클라이언트는 `Change` 채널로 알려 준다. 화면 초안 저장소만 클라이언트와 함께 쓰므로 따로 락을 둔다
//! (그 락을 쥔 채 클라이언트를 부르지 않는다). `Job::state` 는 전체 복사라 `Change` 를 받을 때만 불러 화면 쪽 복사본(`active`)을 갱신한다.
mod flows;
mod items;
mod keys;
mod util;
mod view;

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use docent_core::i18n::Lang;
use docent_core::js::JsValue;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep_until};

use crate::env::Env;
use crate::herdr::{HerdrReporter, HerdrRun, ProcessRun, unix_ms};
use crate::input::{Event, TerminalInput};
use crate::markdown::Markdown;
use crate::mouse::Selection;
use crate::select::Query;
use crate::session_client::{Change, Config, DraftPlace, Drafts, Focus, JobRef, JobState, SessionClient};
use crate::status::{Symbols, status_symbols};
use crate::theme::Theme;
use crate::transport::HttpTransport;
pub use util::ago_label;
use util::{reason, text_of};

use crate::{tr, trf};

/// 이 터미널 클라이언트의 버전. 서버가 이보다 새 버전이면 `/재시작` 을 권한다(ADR 0072).
pub const CLIENT_VERSION: &str = docent_core::VERSION;
const FRAME: Duration = Duration::from_millis(16);
const SPINNER_TICK: Duration = Duration::from_millis(100);
const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1006h";
const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1002l\x1b[?1000l";

/// 밖에서 오는 신호.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// 터미널 크기가 바뀜(SIGWINCH). 크기는 `Options::size` 로 다시 읽는다.
    Resize,
    /// 종료 요청(SIGTERM, SIGHUP).
    Terminate,
}

/// 글을 클립보드로 보내는 함수.
pub type CopyFn = Box<dyn Fn(&str) + Send>;

/// 터미널 화면의 입출력과 환경 주입.
pub struct Options {
    pub base_url: String,
    pub initial_session: Option<String>,
    /// 읽은 바이트 조각. 채널이 닫히면(입력 끝) 종료한다.
    pub input: UnboundedReceiver<Vec<u8>>,
    pub output: Box<dyn Write + Send>,
    /// `(열, 행)`. 모를 때는 0.
    pub size: Box<dyn Fn() -> (usize, usize) + Send>,
    pub signals: UnboundedReceiver<Signal>,
    pub env: Env,
    /// 글을 클립보드로 보낸다. 없으면 OSC 52(70000자 이하), macOS 이고 `SSH_CONNECTION` 이 없으면 `pbcopy` 도.
    pub copy: Option<CopyFn>,
    pub herdr: Arc<dyn HerdrRun>,
    /// 밀리초 시계.
    pub now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// 지금 폴더. 세션 선택창이 이 폴더의 세션을 먼저 고른다.
    pub cwd: String,
    /// 터미널을 되돌리는 값(`Tty`). 화면을 지운 직후, Herdr 에 끝을 알리기 전에 버린다. 오류와 패닉에서도 버려진다.
    pub terminal_guard: Option<Box<dyn Send>>,
    /// 처리하고 화면에 반영한 입력 조각 순번(`input` 채널에서 받은 개수). 시험이 배경 프레임과 입력 반영을 구분할 때 쓴다.
    pub input_painted: Option<Arc<AtomicU64>>,
}

impl Options {
    /// 환경은 프로세스에서, 클립보드는 기본, Herdr 는 실제 CLI, 시계는 시스템 시계를 쓴다.
    pub fn new(base_url: &str, input: UnboundedReceiver<Vec<u8>>, output: Box<dyn Write + Send>, size: Box<dyn Fn() -> (usize, usize) + Send>, signals: UnboundedReceiver<Signal>) -> Self {
        Self {
            base_url: base_url.to_string(),
            initial_session: None,
            input,
            output,
            size,
            signals,
            env: Env::from_process(),
            copy: None,
            herdr: Arc::new(ProcessRun::default()),
            now_ms: Arc::new(unix_ms),
            cwd: std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            terminal_guard: None,
            input_painted: None,
        }
    }
}

/// 끝난 뒤 알리는 값. `restart` 면 같은 실행 파일을 `session` 으로 다시 띄운다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub restart: bool,
    pub session: Option<String>,
}

/// 입력창 초안 한 칸. 대화와 프로필과 목적(질문, 바로잡기)마다 따로다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Draft {
    pub text: String,
    /// 글자(grapheme) 단위 위치.
    pub cursor: usize,
    /// 위아래로 움직일 때 기억한 열.
    pub preferred: Option<usize>,
}

type DraftMap = Arc<Mutex<HashMap<String, Draft>>>;

fn place_key(place: &DraftPlace, purpose: Purpose) -> String {
    format!("{}|{}|{}|{}", place.profile_id, place.session_id, place.thread, purpose.name())
}

/// 세션 클라이언트가 보낸 질문을 돌려놓는 입력창(초안 저장소와 같은 것).
struct DraftStore(DraftMap);

impl Drafts for DraftStore {
    fn read(&self, place: &DraftPlace) -> Option<String> {
        Some(self.0.lock().unwrap_or_else(PoisonError::into_inner).get(&place_key(place, Purpose::Ask)).map(|d| d.text.clone()).unwrap_or_default())
    }

    fn write(&self, place: &DraftPlace, text: &str) {
        let cursor = crate::width::graphemes(text).len();
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(place_key(place, Purpose::Ask), Draft { text: text.to_string(), cursor, preferred: None });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Ask,
    Steer,
}

impl Purpose {
    fn name(self) -> &'static str {
        match self {
            Purpose::Ask => "ask",
            Purpose::Steer => "steer",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PickerKind {
    Sessions,
    Conversations,
    Answers,
    Evidence,
    Review,
    Profiles,
    Settings,
    ModelScope,
}

/// 열려 있는 선택창.
#[derive(Debug, Clone)]
pub(crate) struct Picker {
    pub kind: PickerKind,
    pub query: Query,
    pub index: usize,
    pub start: usize,
    /// 한 쪽에 보이는 항목 수(PageUp, PageDown 이동량).
    pub page: usize,
    /// 사용자가 직접 움직였나. 아니면 열 때의 기본 항목을 따라간다.
    pub touched: bool,
    /// 세션을 고른 직후 자동으로 열린 창.
    pub auto: bool,
    /// 열 때의 기본 대상 또는 마지막으로 실제 그린 대화 스레드(`touched=false` 일 때 Ctrl+F 대상으로 보존).
    pub shown_thread: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoticeKind {
    Info,
    Error,
    Success,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Completion {
    pub key: String,
    pub index: usize,
    pub dismissed: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Models {
    pub loading: bool,
    pub list: Vec<JsValue>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Wiki {
    pub loading: bool,
    pub entries: Vec<JsValue>,
    pub pending: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Evidence {
    pub loading: bool,
    pub citation: JsValue,
    pub result: Option<JsValue>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum Panel {
    Term(JsValue),
}

/// 설명 작업과 그 상태의 복사본(그릴 때 쓴다).
#[derive(Clone)]
pub(crate) struct AskView {
    pub job: JobRef,
    pub st: JobState,
}

/// 마우스 상태(D2 가 처리를 채운다). `copied` 는 제목 줄 오른쪽에 잠깐 보이는 알림.
#[derive(Default)]
pub(crate) struct MouseState {
    pub enabled: bool,
    pub selection: Option<Selection>,
    /// 누르고 있는 중인 버튼의 시작 칸(`handled` 는 두 번 누르기로 이미 처리했다는 뜻).
    pub down: Option<MouseDown>,
    pub dragged: bool,
    pub last: Option<MouseLast>,
    pub copied: String,
    /// `copied` 를 지울 시각.
    pub copied_at: Option<Instant>,
}

#[derive(Clone, Copy)]
pub(crate) struct MouseDown {
    pub row: usize,
    pub col: usize,
    pub handled: bool,
}

/// 직전 누름(두 번 누르기 판정).
#[derive(Clone, Copy)]
pub(crate) struct MouseLast {
    pub time: u64,
    pub row: usize,
    pub col: usize,
    pub count: u32,
}

/// 입력창의 눌림 판정 영역(마지막 화면 기준).
#[derive(Clone)]
pub(crate) struct ComposerLayout {
    pub text_top: usize,
    pub lines: Vec<Vec<String>>,
    pub starts: Vec<usize>,
    pub start: usize,
    pub shown: usize,
    pub empty: bool,
}

/// 눌림 판정 영역(마지막 화면 기준): 선택창 항목, 입력창 줄.
#[derive(Default, Clone)]
pub(crate) struct MouseLayout {
    pub picker: Vec<crate::select::Hit>,
    pub composer: Option<ComposerLayout>,
}

/// 서버 호출 결과. 호출은 작업으로 띄우고 결과를 화면 작업이 받아 처리한다.
pub(crate) enum Msg {
    Models(Result<JsValue, String>),
    SessionModel { generation: u64, info: JsValue },
    History { generation: u64, rows: Result<JsValue, String>, favorites: Option<JsValue>, settle: Option<String> },
    SessionLoaded { session_generation: u64, history_generation: u64, rows: Result<JsValue, String>, favorites: Option<JsValue> },
    Rejoin { generation: u64, before: Option<JobRef>, result: Result<(), String> },
    Sessions(Result<JsValue, String>),
    Favorite { session_id: String, before: Vec<JsValue>, on: bool, result: Result<Option<JsValue>, String> },
    ProfilePatched { result: Result<JsValue, String>, message: String },
    Wiki(Result<JsValue, String>),
    WikiExtracted(Result<JsValue, String>),
    Evidence { citation: JsValue, result: Result<JsValue, String> },
    /// 자세히 쓴 결과. 앞은 `answer_key`, 뒤는 스트림의 끝 줄.
    Detail { key: String, result: Result<JsValue, String> },
    Steer { key: String, message: String, result: Result<bool, String> },
    Stop(Result<Option<bool>, String>),
    /// `/api/health` 결과. 참이면 버전이 다를 때 알린다(시작과 다시 연결), 거짓이면 언어만 맞춘다(질문 보낼 때).
    Health(Result<JsValue, String>, bool),
    /// `$` 설정의 언어 바꾸기 결과.
    Language(Result<Lang, String>),
    /// 업데이트 작업이 알리는 문구.
    Notice(String, NoticeKind),
    /// 새 버전으로 이 터미널을 다시 연다(`/업데이트` 가 서버가 다시 켜진 것을 확인했을 때).
    Restart,
}

/// 화면 하나의 모든 상태와 동작.
pub(crate) struct Ui {
    // 주입한 것
    env: Env,
    theme: Rc<Theme>,
    md: Rc<view::Md>,
    symbols: Symbols,
    out: Box<dyn Write + Send>,
    size: Box<dyn Fn() -> (usize, usize) + Send>,
    now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    copy: Option<CopyFn>,
    cwd: String,
    api: Arc<HttpTransport>,
    client: SessionClient,
    herdr: HerdrReporter,
    tx: UnboundedSender<Msg>,
    hardware_cursor: bool,
    title_supported: bool,
    /// 카드 제목 모음(세션 클라이언트가 새 질문과 함께 보낸다). 카드나 기록이 바뀔 때 갱신한다.
    card_titles: Arc<Mutex<Vec<JsValue>>>,

    // 상태
    running: bool,
    profiles: Vec<JsValue>,
    sessions: Vec<JsValue>,
    profile: JsValue,
    session: Option<JsValue>,
    cards: Vec<JsValue>,
    card_keys: HashSet<String>,
    history: Rc<Vec<JsValue>>,
    focus: Option<Focus>,
    thread: String,
    purpose: Purpose,
    drafts: DraftMap,
    picker: Option<Picker>,
    selected_answer: Option<(String, String)>,
    expanded_answers: HashSet<String>,
    settling: Option<AskView>,
    active: Option<AskView>,
    /// 미리 설명 작업의 `(단계, 끝났나)`. 대화 선택창이 프레임마다 작업 상태를 복사하지 않게 `Change` 로 갱신한다.
    auto_states: HashMap<String, (Option<String>, bool)>,
    body_scroll: i64,
    follow_selection: bool,
    follow_bottom: bool,
    notice: String,
    notice_kind: NoticeKind,
    live_notice: String,
    live_connection: bool,
    completion: Completion,
    models: Option<Models>,
    favorites: Option<Vec<JsValue>>,
    wiki: Option<Wiki>,
    evidence: Option<Evidence>,
    panel: Option<Panel>,
    session_model: Option<JsValue>,
    scope_draft: Vec<String>,
    ended_view: bool,
    spinner_frame: usize,
    mouse: MouseState,
    mouse_layout: MouseLayout,
    screen_text: Vec<String>,
    last_max_scroll: usize,
    history_generation: u64,
    session_generation: u64,
    restart_requested: bool,
    server_version: Option<String>,
    painted_size: (usize, usize),
    /// 그리기 시작에 읽어 둔 터미널 크기. 한 번 그리는 동안(그리고 그 사이 입력)은 이 값만 쓴다.
    dims: (usize, usize),
    painted_rows: Vec<String>,
    painted_cursor: String,
    terminal_restored: bool,

    // 시간 맞추기
    input: TerminalInput,
    input_seq: u64,
    input_painted: Option<Arc<AtomicU64>>,
    render_at: Option<Instant>,
    last_render: Option<Instant>,
    escape_at: Option<Instant>,
    spinner_at: Option<Instant>,
}

impl Ui {
    fn width(&self) -> usize {
        self.dims.0.max(20)
    }

    fn height(&self) -> usize {
        self.dims.1.max(8)
    }

    fn write(&mut self, text: &str) {
        let _ = self.out.write_all(text.as_bytes());
        let _ = self.out.flush();
    }

    // --- 알림 줄 ---
    fn set_notice(&mut self, message: &str, kind: NoticeKind) {
        self.notice = crate::text::terminal_safe_text(message);
        self.notice_kind = kind;
        self.schedule_render();
    }

    fn fail_notice(&mut self, message: &str) {
        self.set_notice(message, NoticeKind::Error);
    }

    fn inform(&mut self, message: &str) {
        self.set_notice(message, NoticeKind::Info);
    }

    fn succeed(&mut self, message: &str) {
        self.set_notice(message, NoticeKind::Success);
    }

    // --- 그리기 시각 ---
    /// 입력 직후 바로 그리고, 설명 스트림이나 스피너처럼 잦은 갱신은 한 프레임(16ms)에 한 번으로 묶는다.
    fn schedule_render(&mut self) {
        if self.render_at.is_some() || !self.running {
            return;
        }
        let now = Instant::now();
        self.render_at = Some(self.last_render.map_or(now, |last| (last + FRAME).max(now)));
    }

    // --- 초안 ---
    fn selected_profile_id(&self) -> String {
        util::truthy_text(self.profile.get("id")).unwrap_or_else(|| "default".to_string())
    }

    fn session_id(&self) -> String {
        self.session.as_ref().map(|s| text_of(s.get("id"))).unwrap_or_default()
    }

    fn draft_key(&self, purpose: Purpose) -> String {
        place_key(&DraftPlace { profile_id: self.selected_profile_id(), session_id: self.session_id(), thread: self.thread.clone() }, purpose)
    }

    fn with_draft<R>(&self, f: impl FnOnce(&mut Draft) -> R) -> R {
        let key = self.draft_key(self.purpose);
        let mut drafts = self.drafts.lock().unwrap_or_else(PoisonError::into_inner);
        f(drafts.entry(key).or_default())
    }

    fn draft(&self) -> Draft {
        self.with_draft(|d| d.clone())
    }

    fn set_draft(&self, key: &str, draft: Draft) {
        self.drafts.lock().unwrap_or_else(PoisonError::into_inner).insert(key.to_string(), draft);
    }

    fn clear_draft(&self, key: &str) {
        self.set_draft(key, Draft::default());
    }

    fn draft_limit(&self) -> usize {
        if self.purpose == Purpose::Steer { 2000 } else { 8000 }
    }

    /// 지금 열린 세션의 문답과 카드에서 클라이언트가 새 질문과 함께 보낼 카드 제목 모음을 만든다.
    fn refresh_card_titles(&self) {
        let titles = self
            .cards
            .iter()
            .map(|card| JsValue::object([("thread", card.get("thread").clone()), ("label", JsValue::str(&self.card_title_of(card)))]))
            .collect();
        *self.card_titles.lock().unwrap_or_else(PoisonError::into_inner) = titles;
    }

    /// 카드 제목은 웹처럼 답이 있으면 답에서, 없으면 질문 대상 제목이다.
    fn card_title_of(&self, card: &JsValue) -> String {
        let thread = card.get("thread");
        let rows = docent_core::conversations::thread_rows(&self.history, thread);
        let null = JsValue::Null;
        let answer = rows.last().map_or(&null, |row| row.get("answer"));
        docent_core::conversations::card_display(answer, &text_of(card.get("focus").get("label"))).title
    }

    // --- 클라이언트 복사본 ---
    /// 진행 중인 설명의 화면 쪽 복사본을 클라이언트와 맞춘다. `force` 면 같은 작업이어도 상태를 다시 복사한다.
    fn sync_active(&mut self, force: bool) {
        match (self.client.active(), &mut self.active) {
            (None, active) => *active = None,
            (Some(job), Some(view)) if Arc::ptr_eq(&job, &view.job) => {
                if force {
                    view.st = job.state();
                }
            }
            (Some(job), active) => *active = Some(AskView { st: job.state(), job }),
        }
    }

    /// 미리 설명 작업의 단계와 끝남. 모르는 작업은 클라이언트에서 한 번 복사한다.
    fn auto_state(&self, request_id: &str) -> Option<(Option<String>, bool)> {
        self.auto_states.get(request_id).cloned().or_else(|| {
            self.client.auto_job(request_id).map(|job| {
                let st = job.state();
                (st.stage, st.outcome.is_some())
            })
        })
    }

    // --- 에이전트 상태 ---
    /// Herdr agents 창: 직접 물은 설명만 작업 중으로 알린다. 미리 설명은 서버 쪽 일이라 알리지 않는다(ADR 0043).
    fn sync_herdr(&self) {
        match &self.active {
            None => self.herdr.update("idle", ""),
            Some(ask) if ask.st.disconnected => self.herdr.update("blocked", tr("tui.herdr.disconnected")),
            Some(ask) => self.herdr.update("working", if ask.st.cancelling { tr("tui.herdr.stopping") } else { util::stage_text(ask.st.stage.as_deref()) }),
        }
    }

    pub(super) fn mark_input_painted(&self) {
        if let Some(counter) = &self.input_painted
            && !self.input.waiting()
            && self.render_at.is_none()
        {
            counter.store(self.input_seq, Ordering::Release);
        }
    }

    // --- 끝내기 ---
    fn exit(&mut self) {
        if !self.running {
            return;
        }
        self.running = false;
        self.render_at = None;
        self.spinner_at = None;
        self.client.close();
        self.input.close();
        self.restore_terminal();
        self.mark_input_painted();
    }

    fn restore_terminal(&mut self) {
        if self.terminal_restored {
            return;
        }
        self.terminal_restored = true;
        let mouse = if self.mouse.enabled { MOUSE_OFF } else { "" };
        let title = if self.title_supported { "\x1b[23;0t" } else { "" };
        let text = format!("\x1b[0m\x1b[?2004l{mouse}\x1b[?25h\x1b[?1049l{title}");
        self.write(&text);
    }

    fn start_terminal(&mut self) {
        let title = if self.title_supported { format!("\x1b[22;0t\x1b]2;{}\x07", tr("app.name")) } else { String::new() };
        let mouse = if self.mouse.enabled { MOUSE_ON } else { "" };
        self.write(&format!("{title}\x1b[?1049h\x1b[?25l\x1b[?2004h{mouse}"));
    }

    /// 글을 클립보드로 보낸다. 터미널이 받아 주는 OSC 52 로 보내고(SSH 너머에서도 동작), 이 컴퓨터의 macOS 에서는 `pbcopy` 로도 넣는다.
    /// 너무 큰 글은 OSC 52 한도 때문에 `pbcopy` 만 쓴다.
    pub(crate) fn copy_out(&mut self, text: &str) {
        if let Some(copy) = &self.copy {
            copy(text);
            return;
        }
        if let Some(sequence) = osc52(text) {
            self.write(&sequence);
        }
        if wants_pbcopy(cfg!(target_os = "macos"), &self.env) {
            use std::io::Write as _;
            use std::process::{Command, Stdio};
            if let Ok(mut child) = Command::new("pbcopy").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
        }
    }

    // --- 입력 ---
    fn on_input(&mut self, bytes: &[u8]) {
        self.input_seq += 1;
        // 새 글이 오면 기다리던 ESC 타이머는 끝난 것이다. 아직 기다릴 일이 남았으면 dispatch 가 다시 건다.
        self.escape_at = None;
        let events = self.input.feed_bytes(bytes);
        self.dispatch(events);
        self.mark_input_painted();
    }

    fn dispatch(&mut self, events: Vec<Event>) {
        for event in events {
            if !self.running {
                break;
            }
            self.key(&event);
        }
        // 혼자 있는 ESC 는 80ms 안에 이어지는 글이 없어야 키가 된다. 타이머는 이미 켜져 있으면 다시 켜지 않는다.
        if self.input.waiting() {
            self.escape_at.get_or_insert_with(|| Instant::now() + crate::input::ESCAPE_WAIT);
        } else {
            self.escape_at = None;
        }
    }

    fn on_escape_timeout(&mut self) {
        self.escape_at = None;
        let events = self.input.flush_timeout();
        self.dispatch(events);
        self.mark_input_painted();
    }

    fn on_signal(&mut self, signal: Signal) {
        match signal {
            Signal::Resize => {
                self.mouse.selection = None;
                self.mouse.down = None;
                self.schedule_render();
            }
            Signal::Terminate => self.exit(),
        }
    }

    // --- 서버 호출 ---
    /// 서버 호출 하나를 작업으로 띄우고 결과를 `Msg` 로 돌려받는다.
    fn spawn<F, Fut>(&self, call: F)
    where
        F: FnOnce(Arc<HttpTransport>) -> Fut,
        Fut: Future<Output = Msg> + Send + 'static,
    {
        let (tx, future) = (self.tx.clone(), call(self.api.clone()));
        tokio::spawn(async move {
            let _ = tx.send(future.await);
        });
    }
}

/// 패닉으로 풀려 나가도 터미널은 되돌린다(0.x 의 `finally`).
impl Drop for Ui {
    fn drop(&mut self) {
        self.restore_terminal();
    }
}

/// 화면 전체를 돌린다. 서버 연결을 확인한 뒤 입력이 끝나거나 종료할 때까지 돈다.
/// 이 future 는 `Send` 가 아니므로 `block_on` 이나 `LocalSet` 에서 돌린다.
pub async fn run_terminal(options: Options) -> Result<Outcome, String> {
    let Options { base_url, initial_session, input, output, size, signals, env, copy, herdr, now_ms, cwd, terminal_guard, input_painted } = options;
    let theme = Rc::new(Theme::new(&env));
    let symbols = status_symbols(&env);
    let api = Arc::new(HttpTransport::new(&base_url).map_err(|e| e.message)?);
    // 첫 조회를 기다리는 동안에도 Ctrl+C, Ctrl+D, 종료 신호, 입력 끝으로 나갈 수 있다. 그 사이 눌린 다른 글은 모아 둔다.
    let (mut input, mut signals, mut pending, mut signals_open) = (input, signals, Vec::new(), true);
    // 서버 언어도 같이 물어 첫 화면부터 그 언어로 그린다(ADR 0095 1절). 실패하면 지금 언어 그대로다.
    let (profiles, sessions, health) = {
        let fetch = async { tokio::join!(api.profiles(), api.sessions(), api.health()) };
        tokio::pin!(fetch);
        loop {
            tokio::select! {
                fetched = &mut fetch => break fetched,
                signal = signals.recv(), if signals_open => match signal {
                    Some(Signal::Terminate) => return Ok(Outcome { restart: false, session: None }),
                    Some(Signal::Resize) => {}
                    None => signals_open = false,
                },
                bytes = input.recv() => match bytes {
                    Some(bytes) if !(bytes.contains(&0x03) || bytes.contains(&0x04)) => pending.push(bytes),
                    _ => return Ok(Outcome { restart: false, session: None }),
                },
            }
        }
    };
    if let Some(lang) = health.ok().and_then(|health| util::language_of(&health)) {
        crate::set_language(lang);
    }
    let (profiles, sessions) = match (profiles, sessions) {
        (Ok(profiles), Ok(sessions)) => (profiles, sessions),
        (Err(error), _) | (_, Err(error)) => {
            let detail = crate::text::terminal_safe_text(&reason(&error));
            return Err(trf("tui.start.unreachable", &[("url", &base_url), ("detail", &detail)]));
        }
    };
    let profiles = profiles.as_array().filter(|list| !list.is_empty()).cloned().ok_or_else(|| tr("tui.start.no_profiles").to_string())?;
    let sessions = sessions.as_array().cloned().ok_or_else(|| tr("tui.start.no_sessions").to_string())?;
    let profile = profiles.iter().find(|entry| text_of(entry.get("id")) == "default").unwrap_or(&profiles[0]).clone();

    let drafts: DraftMap = Arc::default();
    let card_titles: Arc<Mutex<Vec<JsValue>>> = Arc::default();
    let mut config = Config::new(api.clone(), Arc::new(DraftStore(drafts.clone())));
    config.cards = {
        let titles = card_titles.clone();
        Arc::new(move || titles.lock().unwrap_or_else(PoisonError::into_inner).clone())
    };
    config.now_ms = now_ms.clone();
    let (client, changes) = SessionClient::new(config);
    let (tx, msgs) = unbounded_channel();
    let term = env.get("TERM").unwrap_or("");
    let dims = size();
    let mut ui = Ui {
        theme: theme.clone(),
        md: Rc::new(view::Md::new(Markdown::new((*theme).clone()))),
        symbols,
        out: output,
        size,
        dims,
        now_ms,
        copy,
        cwd,
        api,
        client,
        herdr: HerdrReporter::new(&env, Some(&base_url), herdr, unix_ms),
        tx,
        hardware_cursor: !["0", "false", "off"].contains(&env.get("DOCENT_HARDWARE_CURSOR").unwrap_or("").to_lowercase().as_str()),
        title_supported: !term.is_empty() && term != "dumb",
        card_titles,
        running: true,
        profiles,
        sessions,
        profile,
        session: None,
        cards: Vec::new(),
        card_keys: HashSet::new(),
        history: Rc::new(Vec::new()),
        focus: None,
        thread: String::new(),
        purpose: Purpose::Ask,
        drafts,
        picker: None,
        selected_answer: None,
        expanded_answers: HashSet::new(),
        settling: None,
        active: None,
        auto_states: HashMap::new(),
        body_scroll: 0,
        follow_selection: true,
        follow_bottom: false,
        notice: String::new(),
        notice_kind: NoticeKind::Info,
        live_notice: String::new(),
        live_connection: false,
        completion: Completion::default(),
        models: None,
        favorites: None,
        wiki: None,
        evidence: None,
        panel: None,
        session_model: None,
        scope_draft: Vec::new(),
        ended_view: false,
        spinner_frame: 0,
        mouse: MouseState { enabled: !["0", "false", "off"].contains(&env.get("DOCENT_MOUSE").unwrap_or("").to_lowercase().as_str()), ..MouseState::default() },
        mouse_layout: MouseLayout::default(),
        screen_text: Vec::new(),
        last_max_scroll: 0,
        history_generation: 0,
        session_generation: 0,
        restart_requested: false,
        server_version: None,
        painted_size: (0, 0),
        painted_rows: Vec::new(),
        painted_cursor: String::new(),
        terminal_restored: false,
        input: TerminalInput::new(),
        input_seq: 0,
        input_painted,
        render_at: None,
        last_render: None,
        escape_at: None,
        spinner_at: None,
        env,
    };
    let outcome = ui.run(initial_session, pending, input, signals, changes, msgs).await;
    ui.input.close();
    // 터미널 복구가 먼저다. 원시 모드가 켜진 채로 Herdr 에 알리는 동안 기다리지 않는다.
    ui.restore_terminal();
    drop(terminal_guard);
    ui.herdr.release().await;
    Ok(outcome)
}

impl Ui {
    async fn run(&mut self, initial_session: Option<String>, pending: Vec<Vec<u8>>, mut input: UnboundedReceiver<Vec<u8>>, mut signals: UnboundedReceiver<Signal>, mut changes: UnboundedReceiver<Change>, mut msgs: UnboundedReceiver<Msg>) -> Outcome {
        self.start_terminal();
        self.load_models();
        match initial_session {
            // docent herdr / OMP /docent: 지정한 세션을 바로 연다. 최근 200개 밖이어도 id 로 열 수 있다.
            Some(id) => {
                let listed = self.sessions.iter().find(|entry| text_of(entry.get("id")) == id).cloned();
                let session = listed.unwrap_or_else(|| JsValue::object([("id", JsValue::str(&id)), ("provider", JsValue::str(id.split(':').next().unwrap_or(""))), ("title", JsValue::str(tr("tui.start.named_session")))]));
                self.switch_session(session, true);
            }
            None => self.open_picker(PickerKind::Sessions, false),
        }
        self.render();
        // 서버 조회를 기다리는 동안 먼저 눌린 글은 화면이 뜬 뒤에 넣는다.
        for bytes in pending {
            self.on_input(&bytes);
        }
        self.refresh_server_version();
        let mut signals_open = true;
        while self.running {
            let far = Instant::now() + Duration::from_secs(86_400);
            let (escape_at, render_at, spinner_at, copied_at) = (self.escape_at, self.render_at, self.spinner_at, self.mouse.copied_at);
            tokio::select! {
                bytes = input.recv() => match bytes {
                    Some(bytes) => self.on_input(&bytes),
                    None => self.exit(),
                },
                Some(change) = changes.recv() => self.on_change(change),
                Some(msg) = msgs.recv() => self.on_msg(msg),
                signal = signals.recv(), if signals_open => match signal {
                    Some(signal) => self.on_signal(signal),
                    None => signals_open = false,
                },
                () = sleep_until(escape_at.unwrap_or(far)), if escape_at.is_some() => self.on_escape_timeout(),
                () = sleep_until(render_at.unwrap_or(far)), if render_at.is_some() => {
                    self.render_at = None;
                    self.last_render = Some(Instant::now());
                    self.render();
                }
                () = sleep_until(spinner_at.unwrap_or(far)), if spinner_at.is_some() => {
                    self.spinner_frame = (self.spinner_frame + 1) % 10;
                    self.spinner_at = Some(Instant::now() + SPINNER_TICK);
                    self.schedule_render();
                }
                () = sleep_until(copied_at.unwrap_or(far)), if copied_at.is_some() => {
                    self.mouse.copied.clear();
                    self.mouse.copied_at = None;
                    self.schedule_render();
                }
            }
        }
        Outcome { restart: self.restart_requested, session: self.session.as_ref().map(|s| text_of(s.get("id"))) }
    }
}

/// 표준 base64(OSC 52 용). 표준 라이브러리에 없어 작게 직접 만든다.
fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { TABLE[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// OSC 52 로 보낼 수 있는 글의 한도(UTF-16 단위, 0.x `text.length`).
const OSC52_LIMIT: usize = 70_000;

/// 터미널에 클립보드를 맡기는 OSC 52 시퀀스. 너무 큰 글은 보내지 않는다.
fn osc52(text: &str) -> Option<String> {
    (text.encode_utf16().count() <= OSC52_LIMIT).then(|| format!("\x1b]52;c;{}\x07", base64(text.as_bytes())))
}

/// 이 컴퓨터의 `pbcopy` 도 쓸까: macOS 이고 SSH 너머가 아닐 때(`SSH_CONNECTION` 이 비었으면 SSH 가 아니다).
fn wants_pbcopy(macos: bool, env: &Env) -> bool {
    macos && env.get("SSH_CONNECTION").is_none_or(|value| value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{OSC52_LIMIT, base64, osc52, wants_pbcopy};
    use crate::env::Env;

    #[test]
    fn base64_matches_the_standard_alphabet_and_padding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64("복사".as_bytes()), "67O17IKs");
    }

    #[test]
    fn osc52_is_sent_up_to_seventy_thousand_utf16_units_and_not_beyond() {
        assert_eq!(osc52("복사").as_deref(), Some("\x1b]52;c;67O17IKs\x07"));
        assert!(osc52(&"a".repeat(OSC52_LIMIT)).is_some());
        assert!(osc52(&"a".repeat(OSC52_LIMIT + 1)).is_none());
        // 이모지는 UTF-16 으로 두 단위다.
        assert!(osc52(&"😀".repeat(OSC52_LIMIT / 2)).is_some());
        assert!(osc52(&"😀".repeat(OSC52_LIMIT / 2 + 1)).is_none());
    }

    #[test]
    fn pbcopy_is_used_only_on_macos_outside_ssh_and_an_empty_ssh_variable_is_not_ssh() {
        let none = Env::from_pairs(Vec::<(&str, &str)>::new());
        let empty = Env::from_pairs([("SSH_CONNECTION", "")]);
        let ssh = Env::from_pairs([("SSH_CONNECTION", "10.0.0.1 22 10.0.0.2 22")]);
        assert!(wants_pbcopy(true, &none));
        assert!(wants_pbcopy(true, &empty));
        assert!(!wants_pbcopy(true, &ssh));
        assert!(!wants_pbcopy(false, &none));
    }

    fn test_ui() -> super::Ui {
        use std::collections::{HashMap, HashSet};
        use std::rc::Rc;
        use std::sync::{Arc, Mutex};
        use docent_core::js::JsValue;
        use tokio::sync::mpsc::unbounded_channel;
        use crate::herdr::{HerdrReporter, ProcessRun, unix_ms};
        use crate::input::TerminalInput;
        use crate::markdown::Markdown;
        use crate::session_client::{Config, SessionClient};
        use crate::status::status_symbols;
        use crate::theme::Theme;
        use crate::transport::HttpTransport;

        let env = Env::from_pairs([("NO_COLOR", "1"), ("DOCENT_MOUSE", "0")]);
        let theme = Rc::new(Theme::new(&env));
        let api = Arc::new(HttpTransport::new("http://127.0.0.1:1").unwrap());
        let drafts: super::DraftMap = Arc::default();
        let card_titles: Arc<Mutex<Vec<JsValue>>> = Arc::default();
        let config = Config::new(api.clone(), Arc::new(super::DraftStore(drafts.clone())));
        let (client, _changes) = SessionClient::new(config);
        let (tx, _msgs) = unbounded_channel();
        let profile = JsValue::object([("id", JsValue::str("default")), ("name", JsValue::str("기본")), ("defaultDifficulty", JsValue::str("NORMAL"))]);
        let session = JsValue::object([("id", JsValue::str("claude:project/session.jsonl")), ("provider", JsValue::str("claude")), ("title", JsValue::str("세션"))]);
        super::Ui {
            theme: theme.clone(),
            md: Rc::new(super::view::Md::new(Markdown::new((*theme).clone()))),
            symbols: status_symbols(&env),
            out: Box::new(Vec::<u8>::new()),
            size: Box::new(|| (84, 31)),
            dims: (84, 31),
            now_ms: Arc::new(unix_ms),
            copy: None,
            cwd: "/nowhere".to_string(),
            api,
            client,
            herdr: HerdrReporter::new(&env, None, Arc::new(ProcessRun::default()), unix_ms),
            tx,
            hardware_cursor: false,
            title_supported: false,
            card_titles,
            running: true,
            profiles: vec![profile.clone()],
            sessions: vec![session.clone()],
            profile,
            session: Some(session),
            cards: Vec::new(),
            card_keys: HashSet::new(),
            history: Rc::new(Vec::new()),
            focus: None,
            thread: String::new(),
            purpose: super::Purpose::Ask,
            drafts,
            picker: None,
            selected_answer: None,
            expanded_answers: HashSet::new(),
            settling: None,
            active: None,
            auto_states: HashMap::new(),
            body_scroll: 0,
            follow_selection: true,
            follow_bottom: false,
            notice: String::new(),
            notice_kind: super::NoticeKind::Info,
            live_notice: String::new(),
            live_connection: false,
            completion: super::Completion::default(),
            models: None,
            favorites: Some(Vec::new()),
            wiki: None,
            evidence: None,
            panel: None,
            session_model: None,
            scope_draft: Vec::new(),
            ended_view: false,
            spinner_frame: 0,
            mouse: super::MouseState::default(),
            mouse_layout: super::MouseLayout::default(),
            screen_text: Vec::new(),
            last_max_scroll: 0,
            history_generation: 0,
            session_generation: 0,
            restart_requested: false,
            server_version: None,
            painted_size: (0, 0),
            painted_rows: Vec::new(),
            painted_cursor: String::new(),
            terminal_restored: true,
            input: TerminalInput::new(),
            input_seq: 0,
            input_painted: None,
            render_at: None,
            last_render: None,
            escape_at: None,
            spinner_at: None,
            env,
        }
    }

    fn favorite_threads(ui: &super::Ui) -> Vec<String> {
        ui.favorites.as_ref().expect("favorites").iter().map(|entry| super::text_of(entry.get("thread"))).collect()
    }

    fn first_card_event(thread: &str) -> docent_core::js::JsValue {
        use docent_core::js::JsValue;
        JsValue::object([
            ("kind", JsValue::str("question")),
            ("sub", JsValue::str("question")),
            ("text", JsValue::str("첫 질문 내용")),
            ("thread", JsValue::str(thread)),
            ("focus", JsValue::object([("label", JsValue::str("첫 카드")), ("text", JsValue::str("첫 질문 내용"))])),
        ])
    }

    #[tokio::test]
    async fn ctrl_f_between_first_card_arrival_and_redraw_keeps_the_displayed_whole_session_target() {
        use crate::input::{Event, Key};
        use crate::session_client::Change;

        // 1) 화면에 전체 대화가 그려진 뒤 첫 카드가 도착했지만 다시 그리기 전에 Ctrl+F 를 누르면 전체 대화가 즐겨찾기된다.
        let mut ui = test_ui();
        ui.open_picker(super::PickerKind::Conversations, true);
        ui.render();
        ui.on_change(Change::Live { event: first_card_event("card-thread-1") });
        ui.key(&Event::Key(Key::CtrlF));
        assert_eq!(favorite_threads(&ui), vec![""], "아직 안 그려진 첫 카드가 아니라 화면에 보이던 전체 대화가 대상이어야 해요");

        // 다시 그려 새 카드가 선택 표시된 뒤에는 Ctrl+F 가 새 카드를 즐겨찾기한다.
        ui.render();
        ui.key(&Event::Key(Key::CtrlF));
        assert_eq!(favorite_threads(&ui), vec!["", "card-thread-1"]);

        // 2) 선택창을 연 직후 첫 그리기 전에 첫 카드가 도착하고 Ctrl+F 를 눌러도 열 때의 기본 대상(전체 대화)을 유지한다.
        let mut before_first_paint = test_ui();
        before_first_paint.open_picker(super::PickerKind::Conversations, true);
        before_first_paint.on_change(Change::Live { event: first_card_event("card-thread-1") });
        before_first_paint.key(&Event::Key(Key::CtrlF));
        assert_eq!(favorite_threads(&before_first_paint), vec![""]);

        // 3) 사용자가 방향키로 직접 옮긴 뒤(touched=true)에는 다시 그리기 전이어도 옮긴 항목을 즐겨찾기하고,
        //    그 상태에서 새 카드가 위에 삽입돼 순서가 바뀌어도 가리키던 스레드를 유지한다.
        let mut moved = test_ui();
        moved.open_picker(super::PickerKind::Conversations, true);
        moved.render();
        moved.on_change(Change::Live { event: first_card_event("card-thread-1") });
        moved.render();
        moved.key(&Event::Key(Key::Down)); // 카드(1) -> 전체 대화(0), touched=true
        moved.key(&Event::Key(Key::Down)); // 전체 대화(0) -> 카드(1), touched=true
        moved.on_change(Change::Live { event: first_card_event("card-thread-2") }); // 새 카드가 인덱스 1로 삽입, card-thread-1 은 인덱스 2로 이동
        moved.key(&Event::Key(Key::CtrlF));
        assert_eq!(favorite_threads(&moved), vec!["card-thread-1"], "touched 선택은 새 카드 삽입 뒤에도 가리키던 스레드를 유지해야 해요");

        // 4) 검색으로 직접 고른 뒤(touched=true)에는 다시 그리기 전이어도 검색 결과 항목을 즐겨찾기한다.
        let mut searched = test_ui();
        searched.open_picker(super::PickerKind::Conversations, true);
        searched.render();
        searched.on_change(Change::Live { event: first_card_event("card-thread-1") });
        searched.key(&Event::Text("첫 카드".to_string()));
        searched.key(&Event::Key(Key::CtrlF));
        assert_eq!(favorite_threads(&searched), vec!["card-thread-1"], "검색으로 고른 항목은 다시 그리기 전에도 대상이어야 해요");
    }
}

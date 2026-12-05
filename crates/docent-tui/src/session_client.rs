//! 한 세션의 설명 요청 상태 (0.x `app/session-client.mjs`, ADR 0029·0055). 터미널 화면은 이 위에서 그리기만 한다.
//! 진행 중인 설명, 대기 질문, 중단과 바로잡기, 같은 requestId 로 다시 붙기, 미리 설명 작업, 실시간 사건 연결을 맡는다.
//! 스레드는 서버가 준 값만 쓴다. 화면은 `SessionClient::new` 가 돌려주는 채널로 `Change` 를 받는다.
//! 서버 값은 `docent_core::js::JsValue`, 질문 대상과 받은 글은 짝 없는 서로게이트를 지키는 `JsStr` 다(`transport` 머리말).
//!
//! 동시성: 상태는 하나의 뮤텍스 안에서만 바뀌고 `Change` 도 그 안에서 보내므로 순서가 JS 와 같다.
//! 입력창(`Drafts`)과 카드 목록(`cards`)은 그 락 안에서 불리니 안에서 클라이언트를 다시 부르면 안 된다.
//! `Job::state` 는 복사본을 돌려주므로 화면이 쥐고 있어도 클라이언트는 막히지 않는다.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use docent_core::conversations::{FOCUS_MAX, cards_payload, excerpt16};
use docent_core::js::{JsObject, JsStr, JsValue, to_js_string, trim};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::AbortHandle;

use crate::transport::{HttpTransport, TransportError};
use crate::tr;

const LIVE_RETRY_FIRST: Duration = Duration::from_millis(500);
const LIVE_RETRY_MAX: Duration = Duration::from_millis(8000);
const LABEL_MAX: i64 = 200;

/// 질문 대상(카드나 답의 한 부분). 서버가 서로게이트 반쪽을 싣기도 해서 `JsStr` 다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Focus {
    pub label: JsStr,
    pub text: JsStr,
}

impl Focus {
    pub fn new(label: &str, text: &str) -> Self {
        Self { label: JsStr::from(label), text: JsStr::from(text) }
    }
}

/// 질문이 돌아갈 입력창 자리.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftPlace {
    pub profile_id: String,
    pub session_id: String,
    pub thread: String,
}

/// 입력창. `read` 가 None 이면 그 자리에 되돌리지 않는다.
pub trait Drafts: Send + Sync + 'static {
    fn read(&self, place: &DraftPlace) -> Option<String>;
    fn write(&self, place: &DraftPlace, text: &str);
}

/// 지금 열린 세션.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub profile_id: String,
    pub session_id: String,
}

/// 실시간 연결의 상태 알림.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveStatus {
    Open,
    Closed,
    Failed,
}

/// 화면이 받는 변화(0.x `onChange` 의 `{type: ...}`).
#[derive(Debug, Clone)]
pub enum Change {
    /// 작업 상태가 바뀜. `event` 는 방금 받은 줄, `error` 는 연결이 끊긴 이유.
    Job { job: JobRef, event: Option<JsValue>, error: Option<String> },
    /// 작업이 끝남. 중단된 사용자 질문이면 `outcome` 에 `restored`(입력창으로 돌아갔나)가 더해져 있다.
    End { job: JobRef, outcome: JsValue },
    /// 대기 질문이 바뀜. 세션을 떠나며 보내지 못한 질문은 `dropped`, 그중 입력창에 돌아간 것은 `restored`.
    Queue { dropped: Vec<JobRef>, restored: Vec<JobRef> },
    /// 실시간 사건 한 건.
    Live { event: JsValue },
    LiveStatus { status: LiveStatus, error: Option<String> },
}

/// 설명 작업의 바뀌는 부분(복사본). 화면은 읽기만 한다. 화면 전용 자리(0.x 의 `job.view`)는 화면이 `request_id` 로 따로 둔다.
#[derive(Debug, Clone)]
pub struct JobState {
    /// None(보내는 중), "queued", "planning", "explaining".
    pub stage: Option<String>,
    /// 지금까지 받은 설명. 조각이 서로게이트 쌍 가운데서 갈려 와도 이어 붙으므로 `JsStr` 다(`to_utf8_lossy` 로 내린다).
    pub text: JsStr,
    /// 바로잡기 문장.
    pub steers: Vec<String>,
    /// 중단을 요청하는 중.
    pub cancelling: bool,
    pub steering: bool,
    /// 연결이 끊김. 서버의 작업은 계속될 수 있어 `resume` 으로 다시 붙는다.
    pub disconnected: bool,
    /// 다른 화면이 보낸 질문. 지켜보기만 하고 중단, 바로잡기, 입력창 복원을 하지 않는다.
    pub detached: bool,
    /// 끝난 결과(`answer`, `error`, `cancelled`, `abandoned`).
    pub outcome: Option<JsValue>,
    /// 보낸 시각(밀리초, 시계는 `Config::now_ms`).
    pub started_at: u64,
    body: Option<JsValue>,
    attach: Option<(u64, AbortHandle)>,
}

/// 설명 작업 하나.
#[derive(Debug)]
pub struct Job {
    pub request_id: String,
    /// 미리 설명이면 참.
    pub auto: bool,
    pub question: String,
    /// 화면에 보일 짧은 질문.
    pub display: Option<String>,
    pub focus: Option<Focus>,
    /// 서버가 정한 스레드. "" 는 세션 전체 대화.
    pub thread: String,
    pub difficulty: Option<String>,
    pub style: Option<String>,
    pub profile_id: String,
    pub session_id: String,
    generation: u64,
    state: Mutex<JobState>,
}

pub type JobRef = Arc<Job>;

impl Job {
    /// 지금 상태의 복사본.
    pub fn state(&self) -> JobState {
        self.st().clone()
    }

    fn st(&self) -> MutexGuard<'_, JobState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn attached(&self, seq: u64) -> bool {
        self.st().attach.as_ref().is_some_and(|(current, _)| *current == seq)
    }
}

/// 새 질문.
#[derive(Debug, Clone, Default)]
pub struct AskInput {
    pub question: String,
    pub focus: Option<Focus>,
    /// None 이면 세션 전체 대화(0.x 와 달리 `focus.thread` 로 대신하지 않는다. 화면이 정해 넘긴다).
    pub thread: Option<String>,
    pub display: Option<String>,
    pub difficulty: Option<String>,
}

/// 서버가 미리 설명을 붙인 카드의 작업.
#[derive(Debug, Clone, Default)]
pub struct AutoInput {
    pub request_id: String,
    pub question: String,
    pub display: Option<String>,
    pub difficulty: Option<String>,
    pub focus: Option<Focus>,
    pub thread: String,
}

/// 다시 붙는 지연. 처음 0.5초, 2배씩, 최대 8초. 시험이 줄여 쓴다.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub retry_first: Duration,
    pub retry_max: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self { retry_first: LIVE_RETRY_FIRST, retry_max: LIVE_RETRY_MAX }
    }
}

pub struct Config {
    pub transport: Arc<HttpTransport>,
    pub drafts: Arc<dyn Drafts>,
    /// 새 질문과 함께 보낼 지금 카드 목록(`{thread, label}` 객체들. `docent_core::conversations::cards_payload` 가 거른다).
    pub cards: Arc<dyn Fn() -> Vec<JsValue> + Send + Sync>,
    pub new_request_id: Arc<dyn Fn() -> String + Send + Sync>,
    /// 밀리초 시계(작업의 `started_at`).
    pub now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    pub timing: Timing,
}

impl Config {
    pub fn new(transport: Arc<HttpTransport>, drafts: Arc<dyn Drafts>) -> Self {
        Self {
            transport,
            drafts,
            cards: Arc::new(Vec::new),
            new_request_id: Arc::new(random_request_id),
            now_ms: Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)),
            timing: Timing::default(),
        }
    }
}

/// UUID v4 모양의 새 요청 번호. 서버는 모양을 보지 않고 같은 번호로 같은 작업을 찾는다. 표준 라이브러리의 무작위 시드만 쓴다.
pub fn random_request_id() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let mut bytes = [0u8; 16];
    for (i, half) in bytes.chunks_mut(8).enumerate() {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(nanos.wrapping_add(i as u64));
        half.copy_from_slice(&hasher.finish().to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

/// 다음 다시 붙기 지연(2배, 상한 `max`).
pub fn next_delay(delay: Duration, max: Duration) -> Duration {
    (delay * 2).min(max)
}

/// 비어 있지 않은 글(JS 의 `x || null`).
fn some_text(value: &JsValue) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(JsStr::to_utf8_lossy)
}

/// JS `String(value ?? "")`.
fn text_or_empty(value: &JsValue) -> JsStr {
    match value {
        JsValue::Undefined | JsValue::Null => JsStr::default(),
        JsValue::String(s) => s.clone(),
        other => to_js_string(other),
    }
}

fn focus_of(value: &JsValue) -> Option<Focus> {
    let text = value.get("text").as_str().filter(|s| !s.is_empty())?.clone();
    Some(Focus { label: text_or_empty(value.get("label")), text })
}

fn error_outcome(message: &str, status: Option<u16>) -> JsValue {
    let mut out = JsObject::new();
    out.set("type", JsValue::str("error"));
    out.set("error", JsValue::str(message));
    if let Some(status) = status {
        out.set("status", JsValue::Number(f64::from(status)));
    }
    JsValue::Object(out)
}

fn typed(kind: &str) -> JsValue {
    JsValue::object([("type", JsValue::str(kind))])
}

/// 만든 쪽이 `disarm` 하지 않고 버려지면(await 중에 future 가 버려진 경우) 되돌린다.
struct Undo<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Undo<F> {
    fn new(undo: F) -> Self {
        Self(Some(undo))
    }

    fn disarm(mut self) {
        self.0 = None;
    }
}

impl<F: FnOnce()> Drop for Undo<F> {
    fn drop(&mut self) {
        if let Some(undo) = self.0.take() {
            undo();
        }
    }
}

#[derive(Clone)]
struct Ctx {
    profile_id: String,
    session_id: String,
    generation: u64,
}

#[derive(Default)]
struct Inner {
    context: Option<Ctx>,
    generation: u64,
    active: Option<JobRef>,
    manual: Vec<JobRef>,
    auto: HashMap<String, JobRef>,
    queue: VecDeque<JobRef>,
    live: Option<(u64, AbortHandle)>,
    seq: u64,
}

impl Inner {
    fn is_current(&self, job: &Job) -> bool {
        self.context.as_ref().is_some_and(|c| c.generation == job.generation)
    }

    /// 이 연결(`seq`)이 아직 살아 있고 같은 세션을 보고 있는가.
    fn following(&self, seq: u64, generation: u64) -> bool {
        self.live.as_ref().is_some_and(|(current, _)| *current == seq) && self.context.as_ref().is_some_and(|c| c.generation == generation)
    }
}

struct Fields {
    request_id: Option<String>,
    auto: bool,
    question: String,
    display: Option<String>,
    focus: Option<Focus>,
    thread: String,
    difficulty: Option<String>,
    style: Option<String>,
    stage: Option<String>,
    detached: bool,
}

struct Shared {
    transport: Arc<HttpTransport>,
    drafts: Arc<dyn Drafts>,
    cards: Arc<dyn Fn() -> Vec<JsValue> + Send + Sync>,
    new_request_id: Arc<dyn Fn() -> String + Send + Sync>,
    now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    timing: Timing,
    tx: UnboundedSender<Change>,
    inner: Mutex<Inner>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn emit(&self, change: Change) {
        // 받는 쪽(화면)이 사라졌으면 알릴 곳이 없다.
        let _ = self.tx.send(change);
    }

    fn emit_job(&self, job: &JobRef) {
        self.emit(Change::Job { job: job.clone(), event: None, error: None });
    }

    /// 열린 세션이 있을 때만 부른다(모든 호출처가 먼저 확인한다).
    fn make_job(&self, inner: &Inner, fields: Fields) -> JobRef {
        let ctx = inner.context.as_ref().expect("열린 세션이 있어야 해요");
        Arc::new(Job {
            request_id: fields.request_id.unwrap_or_else(|| (self.new_request_id)()),
            auto: fields.auto,
            question: fields.question,
            display: fields.display,
            focus: fields.focus,
            thread: fields.thread,
            difficulty: fields.difficulty,
            style: fields.style,
            profile_id: ctx.profile_id.clone(),
            session_id: ctx.session_id.clone(),
            generation: ctx.generation,
            state: Mutex::new(JobState {
                stage: fields.stage,
                text: JsStr::default(),
                steers: Vec::new(),
                cancelling: false,
                steering: false,
                disconnected: false,
                detached: fields.detached,
                outcome: None,
                started_at: (self.now_ms)(),
                body: None,
                attach: None,
            }),
        })
    }

    fn body_of(&self, job: &Job, with_cards: bool) -> JsValue {
        let mut body = JsObject::new();
        body.set("id", JsValue::str(&job.session_id));
        body.set("profileId", JsValue::str(&job.profile_id));
        body.set("question", JsValue::str(&job.question));
        body.set("requestId", JsValue::str(&job.request_id));
        if job.auto {
            body.set("auto", JsValue::Bool(true));
        }
        if let Some(focus) = &job.focus {
            let label = JsValue::String(focus.label.slice(0, Some(LABEL_MAX)));
            let text = JsValue::String(excerpt16(&focus.text, FOCUS_MAX as i64));
            body.set("focus", JsValue::object([("label", label), ("text", text)]));
        }
        if let Some(difficulty) = &job.difficulty {
            body.set("difficulty", JsValue::str(difficulty));
        }
        if let Some(style) = &job.style {
            // 다른 화면(텔레그램)이 연 설명에 다시 붙을 때 같은 요청이어야 한다.
            body.set("style", JsValue::str(style));
        }
        if with_cards {
            body.set("cards", JsValue::Array(cards_payload(&(self.cards)())));
        }
        JsValue::Object(body)
    }

    /// 보낸 질문은 그 자리의 입력창이 비어 있을 때만 돌아간다. 새로 쓴 초안은 덮어쓰지 않는다(ADR 0029 §2, 0038 §8).
    fn restore(&self, job: &Job) -> bool {
        let place = DraftPlace { profile_id: job.profile_id.clone(), session_id: job.session_id.clone(), thread: job.thread.clone() };
        match self.drafts.read(&place) {
            Some(draft) if trim(&draft).is_empty() => {
                self.drafts.write(&place, &job.question);
                true
            }
            _ => false,
        }
    }

    fn progress(&self, job: &JobRef, event: &JsValue) {
        {
            let mut state = job.st();
            match event.get("type").as_str().map(JsStr::to_utf8_lossy).as_deref() {
                Some("queued") => state.stage = Some("queued".into()),
                Some("stage") => state.stage = event.get("stage").as_str().map(JsStr::to_utf8_lossy),
                Some("delta") => state.text.extend(&text_or_empty(event.get("text"))),
                Some("reset") => state.text = JsStr::default(),
                Some("steer") => {
                    let Some(message) = event.get("message").as_str().map(JsStr::to_utf8_lossy) else { return };
                    if state.steers.contains(&message) {
                        return;
                    }
                    state.steers.push(message);
                }
                _ => return,
            }
        }
        self.emit(Change::Job { job: job.clone(), event: Some(event.clone()), error: None });
    }

    /// 같은 requestId 로 스트림에 붙는다. 서버는 쌓인 글을 delta 하나로 다시 보내므로 받은 글은 비우고 시작한다.
    fn begin_attach(self: &Arc<Self>, inner: &mut Inner, job: &JobRef, body: JsValue) {
        inner.seq += 1;
        let seq = inner.seq;
        {
            let mut state = job.st();
            if let Some((_, previous)) = state.attach.take() {
                previous.abort();
            }
            state.body = Some(body.clone());
            state.text = JsStr::default();
            state.disconnected = false;
        }
        self.emit_job(job);
        let task = tokio::spawn(run_attach(self.clone(), job.clone(), body, seq));
        job.st().attach = Some((seq, task.abort_handle()));
    }

    fn end(self: &Arc<Self>, inner: &mut Inner, job: &JobRef, outcome: JsValue) {
        {
            let mut state = job.st();
            if state.outcome.is_some() {
                return;
            }
            state.outcome = Some(outcome.clone());
            if let Some((_, handle)) = state.attach.take() {
                handle.abort();
            }
            state.cancelling = false;
            state.disconnected = false;
        }
        if !inner.is_current(job) {
            return;
        }
        if job.auto {
            inner.auto.remove(&job.request_id);
        } else if let Some(at) = inner.manual.iter().position(|j| Arc::ptr_eq(j, job)) {
            inner.manual.remove(at);
        }
        if inner.active.as_ref().is_some_and(|a| Arc::ptr_eq(a, job)) {
            inner.active = None;
        }
        let cancelled_by_user = outcome.get("type").as_str().is_some_and(|t| t.eq_str("cancelled")) && !job.auto && !job.st().detached;
        let mut result = outcome;
        if cancelled_by_user && let Some(object) = result.as_object_mut() {
            object.set("restored", JsValue::Bool(self.restore(job)));
        }
        self.emit(Change::End { job: job.clone(), outcome: result });
        self.drain(inner);
    }

    fn start(self: &Arc<Self>, inner: &mut Inner, job: &JobRef) {
        job.st().started_at = (self.now_ms)();
        inner.manual.push(job.clone());
        inner.active = Some(job.clone());
        let body = self.body_of(job, true);
        self.begin_attach(inner, job, body);
    }

    /// 진행 중인 설명이 없으면 대기 질문을 들어온 순서대로 하나 보낸다. 다른 세션, 프로필에서 쌓인 질문은 보내지 않는다.
    fn drain(self: &Arc<Self>, inner: &mut Inner) {
        let mut changed = false;
        while inner.active.is_none() {
            let Some(job) = inner.queue.pop_front() else { break };
            changed = true;
            if inner.is_current(&job) {
                self.start(inner, &job);
            }
        }
        if changed {
            self.emit(Change::Queue { dropped: Vec::new(), restored: Vec::new() });
        }
    }

    fn close(&self, inner: &mut Inner) {
        if let Some((_, live)) = inner.live.take() {
            live.abort();
        }
        let dropped: Vec<JobRef> = std::mem::take(&mut inner.queue).into();
        for job in inner.manual.drain(..).chain(inner.auto.drain().map(|(_, job)| job)) {
            if let Some((_, handle)) = job.st().attach.take() {
                handle.abort();
            }
        }
        inner.active = None;
        // 보내지 못한 대기 질문은 그 자리의 빈 입력창으로 돌아간다.
        let restored: Vec<JobRef> = dropped.iter().filter(|job| self.restore(job)).cloned().collect();
        inner.context = None;
        if !dropped.is_empty() {
            self.emit(Change::Queue { dropped, restored });
        }
    }
}

async fn run_attach(shared: Arc<Shared>, job: JobRef, body: JsValue, seq: u64) {
    let result = shared
        .transport
        .ask(&body, |event| {
            let inner = shared.lock();
            if job.attached(seq) && inner.is_current(&job) {
                shared.progress(&job, &event);
            }
        })
        .await;
    let mut inner = shared.lock();
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            if !job.attached(seq) {
                return;
            }
            if error.status != 0 {
                error_outcome(&error.message, Some(error.status))
            } else if job.auto {
                error_outcome(if error.message.is_empty() { tr("tui.net.cut") } else { &error.message }, None)
            } else {
                // 연결이 끊긴 것만으로는 중단하지 않는다. 설명은 서버에서 계속될 수 있다(ADR 0029 §2).
                {
                    let mut state = job.st();
                    state.attach = None;
                    state.disconnected = true;
                }
                let message = if error.message.is_empty() { tr("tui.net.cut").to_string() } else { error.message };
                shared.emit(Change::Job { job: job.clone(), event: None, error: Some(message) });
                return;
            }
        }
    };
    if !job.attached(seq) {
        return;
    }
    job.st().attach = None;
    shared.end(&mut inner, &job, outcome);
}

/// 세션의 실시간 사건을 받는다. 연결이 닫히거나 실패하면 알리고 0.5초부터 8초까지 늘려 다시 붙는다.
/// 화면(알림 받는 쪽)이 없어지면 끝난다.
async fn follow_loop(shared: Arc<Shared>, ctx: Ctx, seq: u64) {
    let Timing { retry_first, retry_max } = shared.timing;
    let mut delay = retry_first;
    loop {
        if shared.tx.is_closed() || !shared.lock().following(seq, ctx.generation) {
            return;
        }
        let result = shared
            .transport
            .events(
                &ctx.session_id,
                &ctx.profile_id,
                |event| {
                    if shared.lock().following(seq, ctx.generation) {
                        shared.emit(Change::Live { event });
                    }
                },
                || {
                    if shared.lock().following(seq, ctx.generation) {
                        shared.emit(Change::LiveStatus { status: LiveStatus::Open, error: None });
                        delay = retry_first;
                    }
                },
            )
            .await;
        {
            let inner = shared.lock();
            if !inner.following(seq, ctx.generation) {
                return;
            }
            match result {
                Ok(()) => {
                    shared.emit(Change::LiveStatus { status: LiveStatus::Closed, error: None });
                    delay = retry_first;
                }
                Err(error) => {
                    let message = if error.message.is_empty() { tr("tui.net.live_failed_short").to_string() } else { error.message };
                    shared.emit(Change::LiveStatus { status: LiveStatus::Failed, error: Some(message) });
                }
            }
        }
        tokio::time::sleep(delay).await;
        delay = next_delay(delay, retry_max);
    }
}

/// 한 세션의 설명 요청 상태. 복제해도 같은 상태를 본다. 메서드 대부분은 tokio 런타임 안에서 부른다(스트림 작업을 띄운다).
#[derive(Clone)]
pub struct SessionClient {
    shared: Arc<Shared>,
}

impl SessionClient {
    /// 화면은 돌려받은 채널로 `Change` 를 받는다. 채널을 버리면 실시간 연결은 다음 고비에 멈춘다(`close` 를 부르는 편이 확실하다).
    pub fn new(config: Config) -> (Self, UnboundedReceiver<Change>) {
        let (tx, rx) = unbounded_channel();
        let shared = Shared {
            transport: config.transport,
            drafts: config.drafts,
            cards: config.cards,
            new_request_id: config.new_request_id,
            now_ms: config.now_ms,
            timing: config.timing,
            tx,
            inner: Mutex::new(Inner::default()),
        };
        (Self { shared: Arc::new(shared) }, rx)
    }

    pub fn context(&self) -> Option<Context> {
        self.shared.lock().context.as_ref().map(|c| Context { profile_id: c.profile_id.clone(), session_id: c.session_id.clone() })
    }

    /// 이 화면에서 보낸 설명 중 지금 진행 중인 것. 연결이 끊겨도 서버에서 끝날 때까지 남는다.
    pub fn active(&self) -> Option<JobRef> {
        self.shared.lock().active.clone()
    }

    /// 대기 질문(보낼 순서).
    pub fn queue(&self) -> Vec<JobRef> {
        self.shared.lock().queue.iter().cloned().collect()
    }

    /// 이 세션에서 따라가는 사용자 질문 작업(진행 중인 것과 다른 화면이 보낸 것).
    pub fn manual(&self) -> Vec<JobRef> {
        self.shared.lock().manual.clone()
    }

    pub fn auto_job(&self, request_id: &str) -> Option<JobRef> {
        self.shared.lock().auto.get(request_id).cloned()
    }

    /// 세션과 프로필을 연다. 이전 세션의 스트림은 끊고(서버 작업은 계속) 대기 질문은 그 입력창으로 돌려보낸다.
    pub fn open(&self, profile_id: &str, session_id: &str) {
        let mut inner = self.shared.lock();
        self.shared.close(&mut inner);
        inner.generation += 1;
        let generation = inner.generation;
        inner.context = Some(Ctx { profile_id: profile_id.to_string(), session_id: session_id.to_string(), generation });
    }

    pub fn close(&self) {
        let mut inner = self.shared.lock();
        self.shared.close(&mut inner);
    }

    /// 질문을 보낸다. 설명이 진행 중이면 대기 질문이 된다(ADR 0029 §4). 접수한 작업을 돌려준다. 세션이 없거나 질문이 비면 None.
    pub fn ask(&self, input: AskInput) -> Option<JobRef> {
        let mut inner = self.shared.lock();
        let text = trim(&input.question).to_string();
        if inner.context.is_none() || text.is_empty() {
            return None;
        }
        let job = self.shared.make_job(
            &inner,
            Fields {
                request_id: None,
                auto: false,
                question: text,
                display: input.display.filter(|d| !d.is_empty()),
                focus: input.focus.filter(|f| !f.text.is_empty()),
                thread: input.thread.unwrap_or_default(),
                difficulty: input.difficulty.filter(|d| !d.is_empty()),
                style: None,
                stage: None,
                detached: false,
            },
        );
        if inner.active.is_some() {
            inner.queue.push_back(job.clone());
            self.shared.emit(Change::Queue { dropped: Vec::new(), restored: Vec::new() });
        } else {
            self.shared.start(&mut inner, &job);
        }
        Some(job)
    }

    /// 대기 질문을 차례 전에 뺀다(고치기, 지우기).
    pub fn unqueue(&self, job: &JobRef) -> bool {
        let mut inner = self.shared.lock();
        let Some(at) = inner.queue.iter().position(|j| Arc::ptr_eq(j, job)) else { return false };
        inner.queue.remove(at);
        self.shared.emit(Change::Queue { dropped: Vec::new(), restored: Vec::new() });
        true
    }

    /// 진행 중인 설명을 멈춘다. 서버가 멈췄으면 보낸 질문은 빈 입력창으로 돌아간다.
    /// 멈출 것이 없거나 이미 멈추는 중이면 None, 아니면 서버가 멈췄는지. 기다리는 중에 future 를 버리면 "멈추는 중" 표시는 되돌아간다.
    pub async fn stop(&self) -> Result<Option<bool>, TransportError> {
        let job = {
            let inner = self.shared.lock();
            let Some(job) = inner.active.clone() else { return Ok(None) };
            {
                let mut state = job.st();
                if state.cancelling {
                    return Ok(None);
                }
                state.cancelling = true;
            }
            self.shared.emit_job(&job);
            job
        };
        let undo = {
            let (shared, job) = (self.shared.clone(), job.clone());
            Undo::new(move || {
                job.st().cancelling = false;
                shared.emit_job(&job);
            })
        };
        let result = self.shared.transport.cancel(&job.profile_id, &job.request_id).await;
        undo.disarm();
        let mut inner = self.shared.lock();
        match result {
            Err(error) => {
                job.st().cancelling = false;
                self.shared.emit_job(&job);
                Err(error)
            }
            Ok(value) if value.get("cancelled").truthy() => {
                self.shared.end(&mut inner, &job, typed("cancelled"));
                Ok(Some(true))
            }
            Ok(_) => {
                job.st().cancelling = false;
                self.shared.emit_job(&job);
                Ok(Some(false))
            }
        }
    }

    /// 진행 중인 설명을 바로잡는다(ADR 0029 §3). 보냈으면 참. 기다리는 중에 future 를 버리면 "보내는 중" 표시는 되돌아간다.
    pub async fn steer(&self, message: &str) -> Result<bool, TransportError> {
        let text = trim(message).to_string();
        let job = {
            let inner = self.shared.lock();
            let Some(job) = inner.active.clone() else { return Ok(false) };
            let mut state = job.st();
            if text.is_empty() || state.steering {
                return Ok(false);
            }
            state.steering = true;
            drop(state);
            job
        };
        let undo = {
            let job = job.clone();
            Undo::new(move || job.st().steering = false)
        };
        let result = self.shared.transport.steer(&job.profile_id, &job.request_id, &text).await;
        undo.disarm();
        let _inner = self.shared.lock();
        job.st().steering = false;
        result?;
        let added = {
            let mut state = job.st();
            let added = !state.steers.contains(&text);
            if added {
                state.steers.push(text);
            }
            added
        };
        if added {
            self.shared.emit_job(&job);
        }
        Ok(true)
    }

    /// 서버에 남은 이 세션의 작업에 같은 requestId 로 다시 붙는다(새로고침, 다시 열기). 사용자 질문 첫 작업이 진행 중인 설명이 된다.
    pub async fn rejoin(&self) -> Result<(), TransportError> {
        let Some(ctx) = self.shared.lock().context.clone() else { return Ok(()) };
        let list = self.shared.transport.jobs(&ctx.session_id, &ctx.profile_id).await?;
        let mut inner = self.shared.lock();
        let Some(entries) = list.as_array() else { return Ok(()) };
        if inner.context.as_ref().is_none_or(|c| c.generation != ctx.generation) {
            return Ok(());
        }
        for entry in entries {
            let (Some(request_id), Some(question)) = (entry.get("requestId").as_str().map(JsStr::to_utf8_lossy), entry.get("question").as_str().map(JsStr::to_utf8_lossy)) else { continue };
            if inner.auto.contains_key(&request_id) || inner.manual.iter().any(|job| job.request_id == request_id) {
                continue;
            }
            let auto = entry.get("auto") == &JsValue::Bool(true);
            let job = self.shared.make_job(
                &inner,
                Fields {
                    request_id: Some(request_id),
                    auto,
                    question,
                    display: some_text(entry.get("display")),
                    focus: focus_of(entry.get("focus")),
                    thread: entry.get("thread").as_str().map(JsStr::to_utf8_lossy).unwrap_or_default(),
                    difficulty: some_text(entry.get("difficulty")),
                    style: some_text(entry.get("style")),
                    stage: match entry.get("stage") {
                        JsValue::Undefined | JsValue::Null => Some("queued".into()),
                        stage => stage.as_str().map(JsStr::to_utf8_lossy),
                    },
                    detached: !auto && inner.active.is_some(),
                },
            );
            if auto {
                inner.auto.insert(job.request_id.clone(), job.clone());
            } else {
                inner.manual.push(job.clone());
                if !job.st().detached {
                    inner.active = Some(job.clone());
                }
            }
            let body = self.shared.body_of(&job, false);
            self.shared.begin_attach(&mut inner, &job, body);
        }
        Ok(())
    }

    /// 서버가 미리 설명을 붙인 카드의 작업에 붙는다. 이미 따라가는 작업이면 그것을 돌려준다. 세션이 없으면 None.
    pub fn attach_auto(&self, input: AutoInput) -> Option<JobRef> {
        let mut inner = self.shared.lock();
        inner.context.as_ref()?;
        if let Some(existing) = inner.auto.get(&input.request_id) {
            return Some(existing.clone());
        }
        let job = self.shared.make_job(
            &inner,
            Fields {
                request_id: Some(input.request_id),
                auto: true,
                question: input.question,
                display: input.display.filter(|d| !d.is_empty()),
                focus: input.focus.filter(|f| !f.text.is_empty()),
                thread: input.thread,
                difficulty: input.difficulty.filter(|d| !d.is_empty()),
                style: None,
                stage: None,
                detached: false,
            },
        );
        inner.auto.insert(job.request_id.clone(), job.clone());
        let body = self.shared.body_of(&job, false);
        self.shared.begin_attach(&mut inner, &job, body);
        Some(job)
    }

    /// 같은 requestId 로 결과를 다시 받는다. 끊긴 설명에 다시 붙거나, 실패로 끝난 요청의 저장된 결과를 확인한다.
    /// 이미 연결되어 있거나, 다른 설명이 진행 중이면 거짓.
    pub fn resume(&self, job: &JobRef) -> bool {
        let mut inner = self.shared.lock();
        if !inner.is_current(job) || job.st().attach.is_some() {
            return false;
        }
        let (finished, disconnected) = {
            let state = job.st();
            (state.outcome.is_some(), state.disconnected)
        };
        if finished {
            if !job.auto && inner.active.is_some() {
                return false;
            }
            {
                let mut state = job.st();
                state.outcome = None;
                if !job.auto {
                    state.detached = false;
                }
            }
            if job.auto {
                inner.auto.insert(job.request_id.clone(), job.clone());
            } else {
                inner.manual.push(job.clone());
                inner.active = Some(job.clone());
            }
        } else if !disconnected {
            return false;
        }
        let saved = job.st().body.clone();
        let body = saved.unwrap_or_else(|| self.shared.body_of(job, false));
        self.shared.begin_attach(&mut inner, job, body);
        true
    }

    /// 끊긴 사용자 질문을 더 따라가지 않는다(서버 작업은 계속). 다음 대기 질문이 이어진다.
    pub fn abandon(&self, job: &JobRef) -> bool {
        let mut inner = self.shared.lock();
        if job.auto {
            return false;
        }
        let Some(at) = inner.manual.iter().position(|j| Arc::ptr_eq(j, job)) else { return false };
        {
            let mut state = job.st();
            if let Some((_, handle)) = state.attach.take() {
                handle.abort();
            }
            state.outcome = Some(typed("abandoned"));
        }
        inner.manual.remove(at);
        if inner.active.as_ref().is_some_and(|a| Arc::ptr_eq(a, job)) {
            inner.active = None;
        }
        self.shared.drain(&mut inner);
        true
    }

    /// 세션의 실시간 사건을 받기 시작한다(`Change::Live`, `Change::LiveStatus`). 세션을 닫거나 바꾸면 멈춘다.
    pub fn follow(&self) {
        let mut inner = self.shared.lock();
        let Some(ctx) = inner.context.clone() else { return };
        if let Some((_, previous)) = inner.live.take() {
            previous.abort();
        }
        inner.seq += 1;
        let seq = inner.seq;
        let task = tokio::spawn(follow_loop(self.shared.clone(), ctx, seq));
        inner.live = Some((seq, task.abort_handle()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_delay_doubles_from_half_a_second_up_to_eight() {
        let mut delay = LIVE_RETRY_FIRST;
        let mut seen = Vec::new();
        for _ in 0..7 {
            seen.push(delay.as_millis());
            delay = next_delay(delay, LIVE_RETRY_MAX);
        }
        assert_eq!(seen, [500, 1000, 2000, 4000, 8000, 8000, 8000]);
    }

    #[test]
    fn request_ids_look_like_v4_uuids_and_differ() {
        let (a, b) = (random_request_id(), random_request_id());
        assert_ne!(a, b);
        let parts: Vec<&str> = a.split('-').collect();
        assert_eq!(parts.iter().map(|p| p.len()).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
        assert!(parts[2].starts_with('4') && matches!(parts[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'));
    }
}

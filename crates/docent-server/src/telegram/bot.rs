//! 도슨트 봇 본체(`app/telegram-bot.mjs`, ADR 0076). 이 파일: 수명(시작, 긴 폴링, 종료), 받은 업데이트 가르기, 짝짓기, 명령과 버튼 분기.
//! 질문과 설명은 `ask.rs`, 따라가기와 카드는 `follow.rs`, 세션 메뉴는 `menu.rs`, 설정 화면은 `settings.rs`, 업데이트는 `update.rs`.
//! 모델은 부르지 않는다. 설명은 서버의 `Ask` 로만 만들고, 카드와 스레드는 서버가 준 값만 쓴다.
//! 토큰은 로그, 상태, 오류 어디에도 쓰지 않는다(`redact_token`). 주인이 아닌 사람의 메시지와 버튼은 무시한다.
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use docent_core::conversations::{FOLLOWUP_ACTIONS, explain_style};
use docent_core::i18n::{Lang, t, t_with};
use docent_core::dialogue::EVENT_REQUEST;
use docent_core::js::{JsObject, JsValue, date_parse, trim};
use docent_core::session_view::is_auto;
use docent_core::telegram_format::{MAX_DEFAULT, source_text};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinSet;

use super::api::{CALL_TIMEOUT, Stop, TelegramApi, redact_token};
use super::ask::{Active, Item};
use super::follow::Followed;
use super::menu::Menu;
use super::pair;
use super::state::{State, safe_int};
use super::update::UpdatePort;
use crate::jv::{arr, is_str, object, s, spread, string_or_empty};
use crate::{App, Log};

const ALLOWED_UPDATES: [&str; 3] = ["message", "callback_query", "stopped_message_generation"];
/// 종료할 때 진행 중인 일을 기다리는 상한. 어떤 이유로든 정리가 멈추지 않게 한다.
const STOP_WAIT: Duration = Duration::from_secs(3);
/// `retry_after` 가 터무니없이 커도 이 이상은 기다리지 않는다.
const LONGEST_WAIT: Duration = Duration::from_secs(3600);
/// 별칭 → 명령. 한글 별칭도 영문 명령과 같다(`ALIASES`).
const ALIASES: [(&str, &str); 12] = [
    ("시작", "start"),
    ("세션", "session"),
    ("카드", "cards"),
    ("방식", "style"),
    ("중단", "stop"),
    ("바로잡기", "steer"),
    ("상태", "status"),
    ("지금", "status"),
    ("도움말", "help"),
    ("업데이트", "update"),
    ("설정", "settings"),
    ("컴퓨터", "settings"),
];
/// 명령과 설명 키(`setMyCommands`). 설명은 지금 언어로 등록하고, 언어를 바꾸면 다시 등록한다(`refresh_commands`).
const COMMANDS: [(&str, &str); 10] = [
    ("start", "tg.cmd.start"),
    ("session", "tg.cmd.session"),
    ("cards", "tg.cmd.cards"),
    ("style", "tg.cmd.style"),
    ("stop", "tg.cmd.stop"),
    ("steer", "tg.cmd.steer"),
    ("status", "tg.cmd.status"),
    ("settings", "tg.cmd.settings"),
    ("help", "tg.cmd.help"),
    ("update", "tg.cmd.update"),
];
const BUTTON_KINDS: [char; 18] = ['s', 'e', 'x', 'v', 'f', 'o', 'r', 'u', 'c', 'y', 't', 'p', 'g', 'a', 'd', 'w', 'i', 'l'];

/// 시험이 줄일 수 있는 시간 값. 기본값이 운영 값이다.
#[derive(Clone)]
pub struct Timing {
    /// 일반 오류 뒤 대기. 연속 실패 횟수가 늘수록 뒤 칸을 쓴다.
    pub backoff: Vec<Duration>,
    /// 409(다른 소비자나 웹훅) 뒤 대기.
    pub conflict: Duration,
    /// 429 의 `retry_after` 한 단위(초)가 얼마인가.
    pub retry_unit: Duration,
    /// `getUpdates` 긴 대기(초).
    pub poll_timeout: u32,
    /// `getUpdates` 요청 시간 제한.
    pub request_timeout: Duration,
    /// 따라가는 세션을 다시 보는 간격.
    pub follow: Duration,
    /// 긴 답을 나눠 보낼 때 조각 사이 간격.
    pub chunk_gap: Duration,
    /// 초안 갱신 최소 간격.
    pub draft: Duration,
    /// 시작하고 첫 업데이트 확인까지, 그 뒤 확인 간격.
    pub update_first: Duration,
    pub update: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            backoff: [1, 2, 5, 10, 30].map(Duration::from_secs).to_vec(),
            conflict: Duration::from_secs(60),
            retry_unit: Duration::from_secs(1),
            poll_timeout: 50,
            request_timeout: Duration::from_secs(65),
            follow: Duration::from_secs(60),
            chunk_gap: Duration::from_millis(1100),
            draft: Duration::from_millis(1500),
            update_first: Duration::from_secs(60),
            update: Duration::from_secs(86_400),
        }
    }
}

/// `/api/bot` 이 보여 주는 값과 주인.
pub(super) struct Shown {
    pub username: Option<String>,
    pub last_error: Option<String>,
    pub owner: Option<i64>,
    pub following: bool,
    pub profile_id: String,
}

/// 질문과 설명의 진행(`active`, `queue`, `epoch`). 주인이 바뀌면 `epoch` 를 올려 이전 주인의 출력을 버린다.
#[derive(Default)]
pub(super) struct Run {
    pub epoch: u64,
    pub draft_seq: u64,
    pub active: Option<Arc<Active>>,
    pub queue: VecDeque<Item>,
    pub installing: bool,
}

/// 카드와 메뉴 기록.
#[derive(Default)]
pub(super) struct Cards {
    /// 이미 알린 스레드.
    pub seen: HashSet<String>,
    /// 이번 실행에서 받은 카드(최근 100).
    pub received: Vec<JsValue>,
    /// 열린 세션 고르기 메뉴(오래된 것부터, 최대 10).
    pub menus: Vec<Menu>,
    pub failed_auto: HashSet<String>,
    /// 마지막 세션 목록에 다른 컴퓨터가 있었는가.
    pub multi_host: bool,
    pub started_at: f64,
    pub last_check_at: f64,
}

pub(super) struct Command {
    pub name: String,
    pub arg: String,
}

pub struct Bot {
    pub(super) api: TelegramApi,
    pub(super) token: String,
    pub(super) app: Weak<App>,
    pub(super) log: Log,
    pub(super) home: PathBuf,
    pub(super) timing: Timing,
    pub(super) stop: Stop,
    pub(super) updates: Arc<dyn UpdatePort>,
    pub(super) shown: Mutex<Shown>,
    pub(super) state: AsyncMutex<State>,
    /// 따라가기를 바꾸는 일은 한 번에 하나(`followLock`). 구독은 여기에 산다.
    pub(super) follow: AsyncMutex<Option<Followed>>,
    /// 지금 따라가는 세션의 읽기용 모습.
    pub(super) current: Mutex<Option<Arc<super::follow::SubShared>>>,
    pub(super) run: Mutex<Run>,
    pub(super) cards: Mutex<Cards>,
    tasks: Mutex<JoinSet<()>>,
    /// 상태 파일을 읽은 뒤에만 종료할 때 저장한다(읽기 전에 멈추면 빈 상태로 덮어쓰지 않는다).
    loaded: AtomicBool,
}

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn now() -> f64 {
    pair::now_ms()
}

/// 글자 수로 자르고 넘치면 `…` 를 붙인다.
pub(super) fn clip(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() > max { format!("{}…", chars[..max].iter().collect::<String>()) } else { text.to_string() }
}

/// 숫자(ms)나 날짜 글의 ms. 읽지 못하면 None.
pub(super) fn valid_ms(v: &JsValue) -> Option<f64> {
    match v {
        JsValue::Number(n) if n.is_finite() => Some(*n),
        JsValue::String(t) => date_parse(&t.to_utf8_lossy()).filter(|n| n.is_finite()),
        _ => None,
    }
}

pub(super) fn button(text: &str, data: &str) -> JsValue {
    object([("text", s(text)), ("callback_data", s(data))])
}

/// `{reply_markup: {inline_keyboard: rows}}`. `send_text` 의 덧붙이는 값으로 쓴다.
pub(super) fn keyboard(rows: Vec<Vec<JsValue>>) -> JsValue {
    object([("reply_markup", object([("inline_keyboard", arr(rows.into_iter().map(arr).collect()))]))])
}

fn number(n: i64) -> JsValue {
    JsValue::Number(n as f64)
}

/// `/이름@봇 인자` 를 가른다(`parseCommand`). 한글 별칭은 영문 명령으로 바꾼다.
fn parse_command(text: &JsValue) -> Option<Command> {
    let owned = text.as_str()?.to_utf8_lossy();
    let text = trim(&owned);
    let rest = text.strip_prefix('/')?;
    let name_end = rest.find(|c: char| c.is_whitespace() || c == '@').unwrap_or(rest.len());
    let (name, mut rest) = rest.split_at(name_end);
    if name.is_empty() {
        return None;
    }
    if let Some(at) = rest.strip_prefix('@') {
        let bot_end = at.find(char::is_whitespace).unwrap_or(at.len());
        if bot_end == 0 {
            return None;
        }
        rest = &at[bot_end..];
    }
    let name = ALIASES.iter().find(|(alias, _)| *alias == name).map_or_else(|| name.to_lowercase(), |(_, command)| (*command).to_string());
    Some(Command { name, arg: trim(rest).to_string() })
}

/// `x:123` 꼴의 버튼 데이터. 소문자 한 글자, 콜론, 숫자.
fn parse_button(data: &str) -> Option<(char, &str)> {
    let (kind, n) = data.split_once(':')?;
    let mut chars = kind.chars();
    let kind = chars.next().filter(|c| c.is_ascii_lowercase() && chars.next().is_none())?;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some((kind, n))
}

impl Bot {
    /// 봇을 만들고 시작한다. 시작은 기다리지 않는다(`getMe` 가 실패해도 서버는 계속 돈다). tokio 런타임 안에서 부른다.
    pub fn spawn(token: String, base: Option<String>, app: &Arc<App>, updates: Arc<dyn UpdatePort>, timing: Timing) -> Arc<Self> {
        let bot = Arc::new(Self {
            api: TelegramApi::new(token.clone(), base),
            token,
            app: Arc::downgrade(app),
            home: app.store.home().to_path_buf(),
            log: app.log.clone(),
            timing,
            stop: Stop::new(),
            updates,
            shown: Mutex::new(Shown { username: None, last_error: None, owner: None, following: false, profile_id: "default".to_string() }),
            state: AsyncMutex::new(State::empty()),
            follow: AsyncMutex::default(),
            current: Mutex::default(),
            run: Mutex::default(),
            cards: Mutex::default(),
            tasks: Mutex::default(),
            loaded: AtomicBool::new(false),
        });
        lock(&bot.tasks).spawn(bot.clone().run());
        bot
    }

    /// `/api/bot` 의 본문(`status()`).
    pub fn status(&self) -> JsValue {
        let shown = lock(&self.shown);
        let text = |v: &Option<String>| v.as_deref().map_or(JsValue::Null, s);
        object([
            ("enabled", JsValue::Bool(true)),
            ("username", text(&shown.username)),
            ("paired", JsValue::Bool(shown.owner.is_some())),
            ("following", JsValue::Bool(shown.following)),
            ("lastError", text(&shown.last_error)),
        ])
    }

    pub(super) fn app(&self) -> Option<Arc<App>> {
        self.app.upgrade()
    }

    /// 지금 언어(서버 config 의 `language`). 서버가 내려가는 중이면 ko.
    pub(super) fn lang(&self) -> Lang {
        self.app().map_or(Lang::Ko, |app| app.store.lang())
    }

    /// 명령 목록을 지금 언어의 설명으로 등록한다. 실패는 로그만 남긴다.
    async fn register_commands(&self) {
        let lang = self.lang();
        let commands = COMMANDS.map(|(command, key)| object([("command", s(command)), ("description", s(t(lang, key)))])).to_vec();
        if let Err(error) = self.api.call("setMyCommands", &object([("commands", arr(commands))]), Some(&self.stop), CALL_TIMEOUT).await {
            self.log_error("명령 등록 실패", &error.message);
        }
    }

    /// 언어를 바꾼 뒤(`POST /api/language`, 텔레그램 언어 버튼) 명령 설명을 새 언어로 다시 등록한다. 기다리지 않는다.
    pub fn refresh_commands(self: &Arc<Self>) {
        let me = self.clone();
        self.detach(async move { me.register_commands().await });
    }

    pub(super) fn stopped(&self) -> bool {
        self.stop.is_set()
    }

    pub(super) fn owner(&self) -> Option<i64> {
        lock(&self.shown).owner
    }

    pub(super) fn profile_id(&self) -> String {
        lock(&self.shown).profile_id.clone()
    }

    pub(super) fn log_line(&self, text: &str) {
        (self.log)(&redact_token(text, &self.token));
    }

    pub(super) fn log_error(&self, what: &str, message: &str) {
        self.log_line(&format!("docent: 텔레그램 {what}: {message}"));
    }

    fn set_last_error(&self, error: Option<String>) {
        lock(&self.shown).last_error = error;
    }

    /// 따로 도는 일은 모두 여기를 거친다. 끝난 것은 때마다 치우고, 종료할 때 한꺼번에 기다린다.
    pub(super) fn detach(&self, work: impl Future<Output = ()> + Send + 'static) {
        let mut tasks = lock(&self.tasks);
        while tasks.try_join_next().is_some() {}
        if !self.stopped() {
            tasks.spawn(work);
        }
    }

    /// 종료 신호가 오면 바로 깨어나는 잠.
    pub(super) async fn sleep(&self, wait: Duration) {
        tokio::select! { () = tokio::time::sleep(wait) => {}, () = self.stop.wait() => {} }
    }

    fn backoff(&self, failures: usize) -> Duration {
        self.timing.backoff.get(failures).or(self.timing.backoff.last()).copied().unwrap_or(Duration::from_secs(1))
    }

    /// 429 의 `retry_after`(없으면 1) 만큼.
    pub(super) fn retry_wait(&self, retry_after: Option<f64>) -> Duration {
        Duration::try_from_secs_f64(retry_after.unwrap_or(1.0) * self.timing.retry_unit.as_secs_f64()).unwrap_or(LONGEST_WAIT).min(LONGEST_WAIT)
    }

    /// 실패는 로그만 남긴다. 상태 파일을 읽지 못한 채면(시작할 때 이미 한 번 알림) 조용히 넘어간다.
    pub(super) async fn save(&self) {
        let state = self.state.lock().await;
        if state.read_failed() {
            return;
        }
        if let Err(e) = state.save(&self.home.join("telegram.json")).await {
            self.log_error("상태 파일을 저장하지 못했어요", &e.to_string());
        }
    }

    /// 쓰지 못하면 오류를 돌려준다(설치 표식처럼 실패를 알아야 하는 곳).
    pub(super) async fn save_checked(&self) -> std::io::Result<()> {
        self.state.lock().await.save(&self.home.join("telegram.json")).await
    }

    // 수명 ------------------------------------------------------------------
    async fn run(self: Arc<Self>) {
        let app = self.app();
        let config = match &app {
            Some(app) => app.store.config().await,
            None => JsValue::Undefined,
        };
        let telegram = config.get("telegram");
        {
            let mut shown = lock(&self.shown);
            shown.owner = safe_int(telegram.get("owner"));
            if let Some(id) = telegram.get("profileId").as_str() {
                shown.profile_id = id.to_utf8_lossy();
            }
        }
        {
            let mut cards = lock(&self.cards);
            cards.started_at = now();
            cards.last_check_at = cards.started_at;
        }
        let (state, problem) = State::load(&self.home.join("telegram.json")).await;
        *self.state.lock().await = state;
        self.loaded.store(true, Ordering::SeqCst);
        if let Some(problem) = problem {
            self.log_line(&format!("docent: 텔레그램 {problem}"));
        }
        let mut failures = 0;
        loop {
            if self.stopped() {
                return;
            }
            match self.api.call("getMe", &object([]), Some(&self.stop), CALL_TIMEOUT).await {
                Ok(me) => {
                    let mut shown = lock(&self.shown);
                    shown.username = me.get("username").as_str().map(|u| u.to_utf8_lossy());
                    shown.last_error = None;
                    break;
                }
                Err(error) => {
                    if self.stopped() {
                        return;
                    }
                    if error.status == 401 {
                        self.set_last_error(Some(t(self.lang(), "tg.error.bad_token").to_string()));
                        self.log_line("docent: 텔레그램 토큰이 올바르지 않아요");
                        return;
                    }
                    self.set_last_error(Some(redact_token(&error.message, &self.token)));
                    self.log_error("getMe 실패", &error.message);
                    self.sleep(self.backoff(failures)).await;
                    failures += 1;
                }
            }
        }
        if self.stopped() {
            return;
        }
        self.register_commands().await;
        self.report_version().await;
        self.detach(self.clone().poll_loop());
        self.detach(self.clone().follow_loop());
        self.detach(self.clone().update_loop());
        if self.owner().is_some() {
            self.resume_follow().await;
        }
    }

    /// 종료 신호를 켜고 진행 중인 요청과 반복을 끝낸다(3초 상한). 한 번만 한다. 종료가 시작된 봇은 다시 켜지 않는다.
    pub async fn stop(&self) {
        if self.stop.is_set() {
            return;
        }
        self.stop.trigger();
        // 구독부터 놓아야 사건을 기다리는 작업이 끝난다. 다른 일이 잠금을 쥐고 있으면 상한까지만 기다린다.
        let deadline = tokio::time::Instant::now() + STOP_WAIT;
        let _ = tokio::time::timeout_at(deadline, async { *self.follow.lock().await = None }).await;
        *lock(&self.current) = None;
        lock(&self.shown).following = false;
        let mut tasks = std::mem::take(&mut *lock(&self.tasks));
        let _ = tokio::time::timeout_at(deadline, async { while tasks.join_next().await.is_some() {} }).await;
        tasks.abort_all();
        if self.loaded.load(Ordering::SeqCst) {
            self.save().await;
        }
    }

    // 받기 ------------------------------------------------------------------
    async fn poll_loop(self: Arc<Self>) {
        let mut failures = 0;
        while !self.stopped() {
            let offset = self.state.lock().await.offset();
            let params = object([
                ("offset", number(offset)),
                ("timeout", JsValue::Number(f64::from(self.timing.poll_timeout))),
                ("allowed_updates", arr(ALLOWED_UPDATES.map(s).to_vec())),
            ]);
            let updates = match self.api.call("getUpdates", &params, Some(&self.stop), self.timing.request_timeout).await {
                Ok(updates) => {
                    failures = 0;
                    self.set_last_error(None);
                    updates
                }
                Err(error) => {
                    if self.stopped() {
                        break;
                    }
                    self.set_last_error(Some(redact_token(&error.message, &self.token)));
                    if error.status == 401 {
                        self.set_last_error(Some(t(self.lang(), "tg.error.bad_token").to_string()));
                        self.log_line("docent: 텔레그램 토큰이 올바르지 않아요");
                        return;
                    }
                    let wait = match error.status {
                        429 => self.retry_wait(error.retry_after),
                        409 => {
                            self.log_line("docent: 텔레그램 다른 곳에서도 업데이트를 받고 있어요 (409). 60초 뒤 다시 해요");
                            self.timing.conflict
                        }
                        _ => self.backoff(failures),
                    };
                    failures += 1;
                    self.log_error("업데이트를 받지 못했어요", &error.message);
                    self.sleep(wait).await;
                    continue;
                }
            };
            let Some(list) = updates.as_array() else {
                self.sleep(self.backoff(0)).await;
                continue;
            };
            for update in list {
                if self.stopped() {
                    break;
                }
                self.handle_update(update).await;
                if let Some(id) = safe_int(update.get("update_id")) {
                    self.state.lock().await.advance_offset(id);
                }
            }
            if !list.is_empty() {
                self.save().await;
            }
        }
    }

    async fn handle_update(self: &Arc<Self>, update: &JsValue) {
        let (callback, stopped, message) = (update.get("callback_query"), update.get("stopped_message_generation"), update.get("message"));
        if callback.truthy() {
            self.handle_callback(callback).await;
        } else if stopped.truthy() {
            self.handle_stopped(stopped).await;
        } else if message.truthy() {
            self.handle_message(message).await;
        }
    }

    /// 사용자가 초안의 멈춤 버튼을 눌렀다. 지금 설명의 초안일 때만 멈춘다.
    async fn handle_stopped(self: &Arc<Self>, info: &JsValue) {
        let owner = self.owner();
        if owner.is_none() || !is_str(info.get("chat").get("type"), "private") || safe_int(info.get("chat").get("id")) != owner {
            return;
        }
        let active = lock(&self.run).active.clone();
        if active.is_some_and(|a| safe_int(info.get("draft_id")) == Some(a.draft_id as i64)) {
            self.stop_current().await;
        }
    }

    async fn handle_message(self: &Arc<Self>, message: &JsValue) {
        let from = message.get("from");
        if !from.truthy() || !is_str(message.get("chat").get("type"), "private") {
            return;
        }
        let command = parse_command(message.get("text"));
        if let Some(command) = command.as_ref().filter(|c| c.name == "start" && !c.arg.is_empty()) {
            self.try_pair(message, &command.arg).await;
            return;
        }
        // 주인이 아닌 사람의 메시지는 무시한다. 답도 하지 않는다.
        let owner = self.owner();
        if owner.is_none() || safe_int(from.get("id")) != owner {
            return;
        }
        if let Some(command) = &command {
            return self.command(command).await;
        }
        let text = message.get("text").as_str().map(|t| t.to_utf8_lossy()).filter(|t| !trim(t).is_empty());
        let Some(text) = text else {
            self.send_text(t(self.lang(), "tg.ask_in_text"), JsValue::Undefined).await;
            return;
        };
        let question = trim(&text).to_string();
        let reply_to = safe_int(message.get("message_id"));
        let replied = safe_int(message.get("reply_to_message").get("message_id"));
        let reference = match replied {
            Some(id) => self.state.lock().await.message_ref(id),
            None => None,
        };
        let (style, difficulty) = self.styled().await;
        if let Some((session_id, thread)) = reference {
            return self.ask_about(&session_id, &thread, &question, difficulty, style, reply_to).await;
        }
        let current = lock(&self.current).clone();
        let Some(current) = current else {
            self.send_text(t(self.lang(), "tg.no_follow"), JsValue::Undefined).await;
            return;
        };
        self.ask(Item { session_id: current.session_id.clone(), question, focus: None, difficulty, style, reply_to }).await;
    }

    async fn command(self: &Arc<Self>, command: &Command) {
        match command.name.as_str() {
            "session" => self.show_sessions().await,
            "cards" => self.show_cards().await,
            "style" => self.show_styles().await,
            "stop" => {
                if !self.stop_current().await {
                    self.send_text(t(self.lang(), "tg.no_active"), JsValue::Undefined).await;
                }
            }
            "steer" => self.steer_current(&command.arg).await,
            "update" => self.update_command().await,
            "status" => self.show_status().await,
            "settings" => self.show_settings(None).await,
            _ => {
                self.send_text(t(self.lang(), "tg.help"), JsValue::Undefined).await;
            }
        }
    }

    async fn handle_callback(self: &Arc<Self>, query: &JsValue) {
        let (from, chat) = (query.get("from"), query.get("message").get("chat"));
        let owner = self.owner();
        if owner.is_none() || !from.truthy() || safe_int(from.get("id")) != owner || !is_str(chat.get("type"), "private") {
            return;
        }
        let data = string_or_empty(query.get("data"));
        if data.starts_with("m:") {
            return self.handle_menu(query, &data).await;
        }
        let found = match parse_button(&data) {
            Some((kind, n)) => self.state.lock().await.button(n).filter(|b| is_str(b.get("kind"), &kind.to_string()) && BUTTON_KINDS.contains(&kind)).map(|b| (kind, b)),
            None => None,
        };
        let Some((kind, button)) = found else {
            self.send("answerCallbackQuery", object([("callback_query_id", query.get("id").clone()), ("text", s(t(self.lang(), "tg.stale_button")))])).await;
            return;
        };
        self.send("answerCallbackQuery", object([("callback_query_id", query.get("id").clone())])).await;
        let reply_to = safe_int(query.get("message").get("message_id"));
        let session_id = string_or_empty(button.get("sessionId"));
        let thread = string_or_empty(button.get("thread"));
        let event_request = || EVENT_REQUEST[match button.get("sub").as_str().map(|v| v.to_utf8_lossy()).as_deref() {
            Some("result") => 1,
            Some("plan") => 2,
            _ => 0,
        }];
        match kind {
            's' => self.pick(&button).await,
            'e' => self.explain_easy(&button, reply_to).await,
            'x' => self.ask_about(&session_id, &thread, event_request(), Some("EASY".to_string()), Some("context".to_string()), reply_to).await,
            'v' => self.show_sessions().await,
            'f' => {
                let action = safe_int(button.get("action")).and_then(|i| usize::try_from(i).ok()).and_then(|i| FOLLOWUP_ACTIONS.get(i));
                if let Some(action) = action {
                    self.ask_about(&session_id, &thread, action.prompt, Some(action.difficulty.to_string()), None, reply_to).await;
                }
            }
            'y' => {
                let style = button.get("style").as_str().map(|v| v.to_utf8_lossy()).filter(|id| explain_style(id).is_some());
                self.state.lock().await.set_style(style.as_deref());
                self.save().await;
                let name = self.style_name().await;
                self.send_text(&t_with(self.lang(), "tg.style.chosen", &[("name", &name)]), JsValue::Undefined).await;
            }
            'w' => self.show_styles().await,
            'i' => self.show_languages().await,
            'l' => self.choose_language(&button).await,
            'p' => self.show_peers(None).await,
            'g' => self.show_found().await,
            't' => self.toggle_tailscale().await,
            'a' | 'd' => self.change_peer(&button, kind == 'a').await,
            'o' => {
                if let Some(Some(focus)) = self.focus_for(&session_id, &thread).await {
                    let parts = source_text(&string_or_empty(focus.get("text")), MAX_DEFAULT);
                    self.send_parts(parts, super::ask::Parts { reply_to, buttons: None, session_id: Some(&session_id), thread: &thread, epoch: None }).await;
                }
            }
            'r' => self.show_source(&session_id, &string_or_empty(button.get("ref")), reply_to).await,
            'u' => {
                let version = string_or_empty(button.get("version"));
                let me = self.clone();
                self.detach(async move { me.install_from_button(&version).await });
            }
            'c' => self.show_again(&button).await,
            _ => {}
        }
    }

    // 짝짓기 ----------------------------------------------------------------
    /// `config.json` 의 `telegram.owner`. 같은 `telegram` 객체의 다른 필드는 그대로 둔다. 읽기와 쓰기가 한 잠금 안이라 동시에 저장한 다른 항목을 지우지 않는다.
    async fn save_owner(&self, id: i64) -> Result<(), String> {
        let app = self.app().ok_or("서버가 이미 내려가는 중이에요")?;
        app.store
            .update_config(|config| {
                let mut telegram = spread(config.get("telegram").unwrap_or(&JsValue::Undefined));
                telegram.set("owner", number(id));
                config.set("telegram", JsValue::Object(telegram));
            })
            .await
            .map_err(|e| e.message)?;
        Ok(())
    }

    /// `/start <코드>`. 맞으면 보낸 사람을 주인으로 저장한다. 틀리거나 만료됐으면 아무 답도 하지 않는다.
    async fn try_pair(self: &Arc<Self>, message: &JsValue, code: &str) {
        let Some(pair) = pair::read(&self.home).await else { return };
        if !pair.accepts(code, pair::now_ms()) {
            return;
        }
        let Some(id) = safe_int(message.get("from").get("id")) else { return };
        if let Err(reason) = self.save_owner(id).await {
            self.log_error("주인을 저장하지 못했어요", &reason);
            return;
        }
        if let Err(e) = pair::remove(&self.home).await {
            self.log_error("짝짓기 파일을 지우지 못했어요", &e.to_string());
        }
        let changed = self.owner() != Some(id);
        if changed {
            // 이전 주인의 작업은 멈추고, 그 출력은 epoch 가 달라 새 주인에게 가지 않는다.
            let old = {
                let mut run = lock(&self.run);
                run.epoch += 1;
                run.queue.clear();
                run.active.take()
            };
            {
                let mut cards = lock(&self.cards);
                cards.received.clear();
                cards.menus.clear();
            }
            self.state.lock().await.reset_for_new_owner();
            if let Some(old) = old {
                old.cancel_requested.store(true, Ordering::SeqCst);
                if old.opened.load(Ordering::SeqCst) {
                    self.cancel_job(&old.request_id).await;
                }
            }
        }
        lock(&self.shown).owner = Some(id);
        self.state.lock().await.set_following(None);
        let list = self.read_sessions().await;
        let top = list.as_ref().and_then(|list| list.iter().find(|session| !is_auto(session)));
        let lang = self.lang();
        let text = match top {
            Some(top) => {
                let title = string_or_empty(top.get("title"));
                let name = if title.is_empty() { string_or_empty(top.get("id")) } else { title };
                t_with(lang, "tg.paired", &[("name", &name)])
            }
            None => t(lang, "tg.paired_none").to_string(),
        };
        self.send_to(message.get("chat").get("id"), &text, JsValue::Undefined).await;
        {
            let mut slot = self.follow.lock().await;
            self.auto_follow(&mut slot, true, false, list).await;
        }
        self.save().await;
    }

    // 보내기 ----------------------------------------------------------------
    /// 429 면 `retry_after` 만큼 기다려 같은 호출을 한 번 더 한다. 실패는 로그만 하고 None.
    pub(super) async fn send(&self, method: &str, params: JsValue) -> Option<JsValue> {
        for attempt in 0..2 {
            if self.stopped() {
                return None;
            }
            match self.api.call(method, &params, Some(&self.stop), CALL_TIMEOUT).await {
                Ok(result) => return Some(result),
                Err(error) => {
                    if error.status == 429 && attempt == 0 && !self.stopped() {
                        self.sleep(self.retry_wait(error.retry_after)).await;
                        continue;
                    }
                    if !self.stopped() {
                        self.log_error(&format!("{method} 실패"), &error.message);
                    }
                    return None;
                }
            }
        }
        None
    }

    /// 주인에게 보낸다. `extra` 의 필드(`parse_mode`, `reply_markup` 등)를 덧붙인다.
    pub(super) async fn send_text(&self, text: &str, extra: JsValue) -> Option<JsValue> {
        let owner = self.owner()?;
        self.send_to(&number(owner), text, extra).await
    }

    pub(super) async fn send_to(&self, chat: &JsValue, text: &str, extra: JsValue) -> Option<JsValue> {
        let mut params = JsObject::new();
        params.set("chat_id", chat.clone());
        params.set("text", s(text));
        params.spread(&extra);
        self.send("sendMessage", JsValue::Object(params)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_parse_like_the_old_bot() {
        let parse = |text: &str| parse_command(&s(text)).map(|c| (c.name, c.arg));
        assert_eq!(parse("/start abc_DEF-1"), Some(("start".to_string(), "abc_DEF-1".to_string())));
        assert_eq!(parse("  /Start@docent_bot  code  "), Some(("start".to_string(), "code".to_string())));
        assert_eq!(parse("/설정"), Some(("settings".to_string(), String::new())));
        assert_eq!(parse("/steer 문장 둘\n줄"), Some(("steer".to_string(), "문장 둘\n줄".to_string())));
        for plain in ["hello", "/", "/@bot", "/x@ y", ""] {
            assert_eq!(parse(plain), None, "{plain:?}");
        }
        assert_eq!(parse_command(&JsValue::Null).map(|c| c.name), None);
    }

    #[test]
    fn button_data_is_one_lowercase_letter_and_digits() {
        assert_eq!(parse_button("e:12"), Some(('e', "12")));
        for bad in ["e:", "E:1", "ee:1", ":1", "e:1x", "m:1:a:2", "e"] {
            assert_eq!(parse_button(bad), None, "{bad}");
        }
    }

    #[test]
    fn clip_counts_characters() {
        assert_eq!(clip("가나다라", 3), "가나다…");
        assert_eq!(clip("가나다", 3), "가나다");
    }
}

//! 봇 수명(`app/telegram-bot.mjs` 의 `start`/`stop`/`pollLoop`/`handleMessage`/`tryPair`). 슬라이스 D1.
//! 하는 일: `getMe`, 명령 등록, `getUpdates` 긴 폴링, `/start <코드>` 짝짓기, 주인 확인, 처음 시작과 짝지은 직후의 세션 따라가기(구독만).
//! 주인이 아닌 사람의 메시지는 무시한다. 토큰은 로그, 상태, 오류 어디에도 쓰지 않는다(`redact_token`).
//! D2 가 채우는 자리: `on_owner_message`(설명 답, 명령, 메뉴, `/update`, `/설정`), `follow_subscription`(구독 사건 → 카드),
//! `handle_update` 의 `callback_query`·`stopped_message_generation`, 따라가기 반복과 업데이트 알림 반복, 시작 때 버전 알림.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use docent_core::js::{JsValue, trim};
use docent_core::session_view::is_auto;
use docent_core::watch::Sender;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinSet;

use super::api::{CALL_TIMEOUT, Stop, TelegramApi, redact_token};
use super::pair;
use super::state::{State, safe_int};
use crate::Log;
use crate::catalog::Catalog;
use crate::jv::{arr, object, s, spread, string_or_empty};
use crate::prefetch::{Hub, HubSubscription};
use crate::store::Store;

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
const COMMANDS: [(&str, &str); 10] = [
    ("start", "시작하기"),
    ("session", "따라갈 세션 고르기"),
    ("cards", "받은 카드 다시 보기"),
    ("style", "설명 방식 고르기"),
    ("stop", "지금 설명 멈추기"),
    ("steer", "지금 설명 바로잡기"),
    ("status", "지금 상태 보기"),
    ("settings", "설정, 다른 기기에서 열기, 컴퓨터 연결"),
    ("help", "쓰는 방법 보기"),
    ("update", "새 버전 확인하고 올리기"),
];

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
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            backoff: [1, 2, 5, 10, 30].map(Duration::from_secs).to_vec(),
            conflict: Duration::from_secs(60),
            retry_unit: Duration::from_secs(1),
            poll_timeout: 50,
            request_timeout: Duration::from_secs(65),
        }
    }
}

/// `/api/bot` 이 보여 주는 값과 주인.
struct Shown {
    username: Option<String>,
    last_error: Option<String>,
    owner: Option<i64>,
    following: bool,
    profile_id: String,
}

/// 지금 따라가는 세션. 버리면 구독이 끝난다.
struct Followed {
    session_id: String,
    _subscription: HubSubscription,
}

struct Command {
    name: String,
    arg: String,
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

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Bot {
    api: TelegramApi,
    token: String,
    store: Arc<Store>,
    catalog: Arc<Catalog>,
    hub: Arc<Hub>,
    log: Log,
    home: PathBuf,
    timing: Timing,
    stop: Stop,
    shown: Mutex<Shown>,
    state: AsyncMutex<State>,
    /// 따라가기를 바꾸는 일은 한 번에 하나(`followLock`).
    follow: AsyncMutex<Option<Followed>>,
    tasks: AsyncMutex<JoinSet<()>>,
    /// 상태 파일을 읽은 뒤에만 종료할 때 저장한다(읽기 전에 멈추면 빈 상태로 덮어쓰지 않는다).
    loaded: AtomicBool,
}

impl Bot {
    /// 봇을 만들고 시작한다. 시작은 기다리지 않는다(`getMe` 가 실패해도 서버는 계속 돈다). tokio 런타임 안에서 부른다.
    pub fn spawn(token: String, base: Option<String>, store: Arc<Store>, catalog: Arc<Catalog>, hub: Arc<Hub>, log: Log, timing: Timing) -> Arc<Self> {
        let bot = Arc::new(Self {
            api: TelegramApi::new(token.clone(), base),
            token,
            home: store.home().to_path_buf(),
            store,
            catalog,
            hub,
            log,
            timing,
            stop: Stop::new(),
            shown: Mutex::new(Shown { username: None, last_error: None, owner: None, following: false, profile_id: "default".to_string() }),
            state: AsyncMutex::new(State::empty()),
            follow: AsyncMutex::default(),
            tasks: AsyncMutex::default(),
            loaded: AtomicBool::new(false),
        });
        bot.tasks.try_lock().expect("new task set").spawn(bot.clone().run());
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

    fn stopped(&self) -> bool {
        self.stop.is_set()
    }

    fn log_line(&self, text: &str) {
        (self.log)(&redact_token(text, &self.token));
    }

    fn log_error(&self, what: &str, message: &str) {
        self.log_line(&format!("docent: 텔레그램 {what}: {message}"));
    }

    fn set_last_error(&self, error: Option<String>) {
        lock(&self.shown).last_error = error;
    }

    /// 종료 신호가 오면 바로 깨어나는 잠.
    async fn sleep(&self, wait: Duration) {
        tokio::select! { () = tokio::time::sleep(wait) => {}, () = self.stop.wait() => {} }
    }

    fn backoff(&self, failures: usize) -> Duration {
        self.timing.backoff.get(failures).or(self.timing.backoff.last()).copied().unwrap_or(Duration::from_secs(1))
    }

    /// 429 의 `retry_after`(없으면 1) 만큼.
    fn retry_wait(&self, retry_after: Option<f64>) -> Duration {
        Duration::try_from_secs_f64(retry_after.unwrap_or(1.0) * self.timing.retry_unit.as_secs_f64()).unwrap_or(LONGEST_WAIT).min(LONGEST_WAIT)
    }

    async fn save(&self) {
        let result = self.state.lock().await.save(&self.home.join("telegram.json")).await;
        if let Err(e) = result {
            self.log_error("상태 파일을 저장하지 못했어요", &e.to_string());
        }
    }

    // 수명 ------------------------------------------------------------------
    async fn run(self: Arc<Self>) {
        let config = self.store.config().await;
        let telegram = config.get("telegram");
        {
            let mut shown = lock(&self.shown);
            shown.owner = safe_int(telegram.get("owner"));
            if let Some(id) = telegram.get("profileId").as_str() {
                shown.profile_id = id.to_utf8_lossy();
            }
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
                        self.set_last_error(Some("토큰이 올바르지 않아요".to_string()));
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
        let commands = COMMANDS.map(|(command, description)| object([("command", s(command)), ("description", s(description))])).to_vec();
        if let Err(error) = self.api.call("setMyCommands", &object([("commands", arr(commands))]), Some(&self.stop), CALL_TIMEOUT).await {
            self.log_error("명령 등록 실패", &error.message);
        }
        self.tasks.lock().await.spawn(self.clone().poll_loop());
        self.resume_follow().await;
    }

    /// 종료 신호를 켜고 진행 중인 요청과 반복을 끝낸다(3초 상한). 한 번만 한다. 종료가 시작된 봇은 다시 켜지 않는다.
    pub async fn stop(&self) {
        if self.stop.is_set() {
            return;
        }
        self.stop.trigger();
        let mut tasks = std::mem::take(&mut *self.tasks.lock().await);
        let _ = tokio::time::timeout(STOP_WAIT, async { while tasks.join_next().await.is_some() {} }).await;
        tasks.abort_all();
        *self.follow.lock().await = None;
        lock(&self.shown).following = false;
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
                ("offset", JsValue::Number(offset as f64)),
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
                        self.set_last_error(Some("토큰이 올바르지 않아요".to_string()));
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

    async fn handle_update(&self, update: &JsValue) {
        // D2: `callback_query`(버튼), `stopped_message_generation`(초안 멈춤)도 여기서 가른다.
        let message = update.get("message");
        if message.truthy() {
            self.handle_message(message).await;
        }
    }

    async fn handle_message(&self, message: &JsValue) {
        let from = message.get("from");
        if !from.truthy() || !crate::jv::is_str(message.get("chat").get("type"), "private") {
            return;
        }
        let command = parse_command(message.get("text"));
        if let Some(command) = command.as_ref().filter(|c| c.name == "start" && !c.arg.is_empty()) {
            self.try_pair(message, &command.arg).await;
            return;
        }
        // 주인이 아닌 사람의 메시지는 무시한다. 답도 하지 않는다.
        let owner = lock(&self.shown).owner;
        if owner.is_none() || safe_int(from.get("id")) != owner {
            return;
        }
        self.on_owner_message(message, command.as_ref()).await;
    }

    /// 주인이 보낸 개인 채팅 글 한 건. D2 가 채운다: 설명 답, 명령(`/session`, `/cards`, `/style`, `/stop`, `/steer`, `/status`, `/settings`, `/help`, `/update`),
    /// 카드 답장, 따라가는 세션이 없을 때의 안내.
    async fn on_owner_message(&self, _message: &JsValue, _command: Option<&Command>) {}

    /// 따라가는 세션의 구독 사건을 받는 자리. D2 가 카드 알림으로 바꾼다. D1 은 구독만 유지하고 사건은 버린다.
    fn follow_subscription(&self) -> Sender {
        Arc::new(|_event| {})
    }

    // 짝짓기 ----------------------------------------------------------------
    /// `config.json` 의 `telegram.owner`. 같은 `telegram` 객체의 다른 필드는 그대로 둔다.
    async fn save_owner(&self, id: i64) -> Result<(), String> {
        let config = self.store.config().await;
        let mut telegram = spread(config.get("telegram"));
        telegram.set("owner", JsValue::Number(id as f64));
        self.store.save_config(&object([("telegram", JsValue::Object(telegram))])).await.map_err(|e| e.message)?;
        Ok(())
    }

    /// `/start <코드>`. 맞으면 보낸 사람을 주인으로 저장한다. 틀리거나 만료됐으면 아무 답도 하지 않는다.
    async fn try_pair(&self, message: &JsValue, code: &str) {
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
        let changed = lock(&self.shown).owner != Some(id);
        {
            let mut state = self.state.lock().await;
            if changed {
                // D2: 이전 주인의 진행 중 설명은 멈추고 그 출력은 새 주인에게 가지 않게 한다(`epoch`), 큐와 받은 카드, 메뉴도 비운다.
                state.reset_for_new_owner();
            }
            state.set_following(None);
        }
        lock(&self.shown).owner = Some(id);
        let list = self.sessions().await;
        let top = list.as_ref().and_then(|list| list.iter().find(|session| !is_auto(session)));
        let text = match top {
            Some(top) => {
                let title = string_or_empty(top.get("title"));
                let name = if title.is_empty() { string_or_empty(top.get("id")) } else { title };
                format!("연결했어요. 지금 {name} 세션을 따라가요. /session 으로 바꿀 수 있어요.")
            }
            None => "연결했어요. 아직 따라갈 세션이 없어요. 세션이 생기면 자동으로 따라가요. /session 으로 바꿀 수 있어요.".to_string(),
        };
        self.send("sendMessage", object([("chat_id", message.get("chat").get("id").clone()), ("text", s(&text))])).await;
        {
            let mut slot = self.follow.lock().await;
            self.auto_follow(&mut slot, list).await;
        }
        self.save().await;
    }

    // 따라가기 --------------------------------------------------------------
    /// 세션 목록. 읽지 못하면 로그만 남기고 None.
    async fn sessions(&self) -> Option<Vec<JsValue>> {
        match self.catalog.list(false).await {
            Ok(list) => Some(list),
            Err(e) => {
                self.log_error("세션 목록을 읽지 못했어요", &e.message);
                None
            }
        }
    }

    /// 새 세션을 구독하고 이전 구독을 끝낸다. 구독하지 못하면 이전 세션을 그대로 둔다.
    async fn switch_to(&self, slot: &mut Option<Followed>, session: &JsValue, explicit: bool) -> bool {
        let id = string_or_empty(session.get("id"));
        let profile_id = lock(&self.shown).profile_id.clone();
        let subscription = match self.hub.subscribe(&id, &profile_id, self.follow_subscription()) {
            Ok(subscription) => subscription,
            Err(e) => {
                // D2: 처음 한 번은 "이 세션을 지금 따라갈 수 없어요. 잠시 뒤 다시 골라 주세요." 를 주인에게 보낸다(`failedAuto`).
                self.log_error("세션을 구독하지 못했어요", &e.message);
                return false;
            }
        };
        if self.stopped() {
            return false;
        }
        *slot = Some(Followed { session_id: id.clone(), _subscription: subscription });
        lock(&self.shown).following = true;
        self.state.lock().await.set_following(Some((&id, explicit)));
        self.save().await;
        true
    }

    /// 사람이 연 첫 세션(자동 실행 제외)을 따라간다. 이미 그 세션이면 저장된 표시만 맞춘다.
    async fn auto_follow(&self, slot: &mut Option<Followed>, given: Option<Vec<JsValue>>) {
        let Some(list) = (match given {
            Some(list) => Some(list),
            None => self.sessions().await,
        }) else {
            return;
        };
        if self.stopped() {
            return;
        }
        let Some(top) = list.iter().find(|session| !is_auto(session)) else { return };
        let id = string_or_empty(top.get("id"));
        if slot.as_ref().is_some_and(|f| f.session_id == id) {
            let missing = self.state.lock().await.following().is_none();
            if missing {
                self.state.lock().await.set_following(Some((&id, false)));
                self.save().await;
            }
            return;
        }
        self.switch_to(slot, top, false).await;
    }

    /// 시작할 때. 직접 고른(`explicit`) 세션이 저장돼 있으면 그것을 되살리고, 없으면 자동으로 따라간다.
    async fn resume_follow(&self) {
        let owner = lock(&self.shown).owner;
        let Some(owner) = owner.filter(|_| !self.stopped()) else { return };
        let mut slot = self.follow.lock().await;
        let saved = self.state.lock().await.following();
        if let Some((saved_id, true)) = saved {
            let list = self.sessions().await.unwrap_or_default();
            if let Some(session) = list.iter().find(|session| string_or_empty(session.get("id")) == saved_id)
                && self.switch_to(&mut slot, session, true).await
            {
                return;
            }
            self.state.lock().await.set_following(None);
            self.send("sendMessage", object([("chat_id", JsValue::Number(owner as f64)), ("text", s("이 세션을 찾지 못했어요. /session 으로 다시 골라 주세요."))])).await;
            self.auto_follow(&mut slot, Some(list)).await;
            return;
        }
        self.auto_follow(&mut slot, None).await;
    }

    // 보내기 ----------------------------------------------------------------
    /// 429 면 `retry_after` 만큼 기다려 같은 호출을 한 번 더 한다. 실패는 로그만 하고 None.
    async fn send(&self, method: &str, params: JsValue) -> Option<JsValue> {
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
}

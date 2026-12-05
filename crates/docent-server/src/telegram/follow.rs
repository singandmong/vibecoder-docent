//! 따라가는 세션과 카드 알림(`app/telegram-bot.mjs` 의 카드 알림, 따라가는 세션). 봇은 세션을 `Hub::subscribe` 로 구독한다(계획 §10).
//! 구독이 주는 사건은 세션마다 하나의 작업(`event_loop`)이 순서대로 처리한다. 지난 카드(`past`)는 모아서 기준 시각 뒤의 것만 알린다.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use docent_core::i18n::{t, t_with, tn};
use docent_core::js::{JsValue, to_iso_string};
use docent_core::session_view::{has_other_hosts, is_auto, session_place_in};
use docent_core::telegram_format::card_text_in;
use docent_core::watch::Sender;
use tokio::sync::mpsc;

use super::ask::{AutoCtx, Ctx};
use super::bot::{Bot, button, keyboard, lock, now, valid_ms};
use super::state::safe_int;
use crate::jv::{is_str, object, s, spread, string_or_empty};
use crate::prefetch::HubSubscription;

/// 3개를 넘게 몰린 지난 카드는 마지막 셋만 알린다.
const PAST_MAX: usize = 3;
const RECEIVED_MAX: usize = 100;
/// 따라갈 수 없을 때의 안내 키.
pub(super) const UNFOLLOWABLE: &str = "tg.unfollowable";

/// 지금 따라가는 세션의 읽는 쪽 모습. 카드와 상태 화면이 여기서 읽는다.
pub(super) struct SubShared {
    pub session_id: String,
    /// `infoOf` 의 값: `{sessionId, title, host, provider, repo, branch}`. 세션 목록을 읽을 때마다 새로 고친다.
    pub info: Mutex<JsValue>,
    /// 지난 카드의 기준 시각(ms).
    pub baseline_ms: f64,
    pub alive: AtomicBool,
}

impl SubShared {
    pub fn title(&self) -> String {
        string_or_empty(lock(&self.info).get("title"))
    }
}

/// 구독을 쥔 쪽. 버리면 구독이 끝나고 사건을 더 처리하지 않는다.
pub(super) struct Followed {
    shared: Arc<SubShared>,
    _subscription: HubSubscription,
}

impl Drop for Followed {
    fn drop(&mut self) {
        self.shared.alive.store(false, Ordering::SeqCst);
    }
}

/// 세션 정보 스냅샷. 카드의 1~3줄을 같은 값으로 그리려고 구독, 카드 기록, 미리 설명에 함께 둔다.
pub(super) fn info_of(value: &JsValue) -> JsValue {
    let id = if value.get("sessionId").is_nullish() { value.get("id") } else { value.get("sessionId") };
    let title = if value.get("title").truthy() { value.get("title") } else { value.get("id") };
    object([
        ("sessionId", id.clone()),
        ("title", title.clone()),
        ("host", value.get("host").clone()),
        ("provider", value.get("provider").clone()),
        ("repo", value.get("repo").clone()),
        ("branch", value.get("branch").clone()),
    ])
}

impl Bot {
    /// 세션 목록. 읽지 못하면 None. 다른 컴퓨터가 있는지와 따라가는 세션의 정보를 함께 새로 담는다.
    pub(super) async fn read_sessions(&self) -> Option<Vec<JsValue>> {
        let app = self.app()?;
        let list = match app.catalog.list(false).await {
            Ok(list) => list,
            Err(e) => {
                self.log_error("세션 목록을 읽지 못했어요", &e.message);
                return None;
            }
        };
        lock(&self.cards).multi_host = has_other_hosts(&list.iter().collect::<Vec<_>>());
        let current = lock(&self.current).clone();
        if let Some(current) = current
            && let Some(entry) = list.iter().find(|entry| is_str(entry.get("id"), &current.session_id))
        {
            *lock(&current.info) = info_of(entry);
        }
        Some(list)
    }

    /// 따라가는 세션의 기기, 구동환경, 프로젝트, 브랜치 줄. 없으면 빈 배열.
    pub(super) fn place_line(&self) -> Vec<String> {
        let current = lock(&self.current).clone();
        let show_host = lock(&self.cards).multi_host;
        let lang = self.lang();
        let parts = current.map(|c| session_place_in(&lock(&c.info), show_host, lang)).unwrap_or_default();
        if parts.is_empty() { vec![] } else { vec![t_with(lang, "tg.place", &[("place", &parts.join(" / "))])] }
    }

    /// 따라가는 세션의 제목. 없으면 None.
    pub(super) fn current_title(&self) -> Option<String> {
        lock(&self.current).as_ref().map(|c| c.title())
    }

    fn attach(self: &Arc<Self>, info: &JsValue, baseline_ms: f64) -> Result<Followed, String> {
        let session_id = string_or_empty(info.get("sessionId"));
        let app = self.app().ok_or("서버가 내려가는 중이에요")?;
        let (tx, rx) = mpsc::unbounded_channel::<JsValue>();
        // 구독은 허브의 잠금 안에서 부른다. 막히면 안 되므로 제한 없는 채널에 넣기만 한다.
        let send: Sender = Arc::new(move |event| {
            let _ = tx.send(event.clone());
        });
        let subscription = app.hub.subscribe(&session_id, &self.profile_id(), send).map_err(|e| e.message)?;
        let shared = Arc::new(SubShared { session_id, info: Mutex::new(info.clone()), baseline_ms, alive: AtomicBool::new(true) });
        let me = self.clone();
        let task = shared.clone();
        self.detach(async move { me.event_loop(task, rx).await });
        Ok(Followed { shared, _subscription: subscription })
    }

    /// 새 세션을 구독하고 이전 구독을 끝낸다. 구독하지 못하면 이전 세션을 그대로 둔다.
    pub(super) async fn switch_to(self: &Arc<Self>, slot: &mut Option<Followed>, session: &JsValue, explicit: bool, baseline_ms: f64) -> bool {
        let info = info_of(session);
        let followed = match self.attach(&info, baseline_ms) {
            Ok(followed) => followed,
            Err(e) => {
                self.log_error("세션을 구독하지 못했어요", &e);
                return false;
            }
        };
        if self.stopped() {
            return false;
        }
        let id = followed.shared.session_id.clone();
        *lock(&self.current) = Some(followed.shared.clone());
        *slot = Some(followed);
        self.state.lock().await.set_following(Some((&id, explicit)));
        self.save().await;
        // 저장까지 끝난 뒤에 따라가는 중이라고 알린다. 상태 화면의 `following` 은 재시작해도 이어질 때만 참이다.
        lock(&self.shown).following = true;
        true
    }

    fn release(&self, slot: &mut Option<Followed>) {
        *slot = None;
        *lock(&self.current) = None;
        lock(&self.shown).following = false;
    }

    /// 사람이 연 첫 세션(자동 실행 제외)을 따라간다. `initial` 이면 봇 시작 시각이, 아니면 직전 확인 시각이 지난 카드의 기준이다.
    pub(super) async fn auto_follow(self: &Arc<Self>, slot: &mut Option<Followed>, initial: bool, announce: bool, given: Option<Vec<JsValue>>) {
        let list = match given {
            Some(list) => list,
            None => match self.read_sessions().await {
                Some(list) => list,
                None => return,
            },
        };
        let checked_at = now();
        let baseline = {
            let mut cards = lock(&self.cards);
            let baseline = if initial { cards.started_at } else { cards.last_check_at };
            cards.last_check_at = checked_at;
            baseline
        };
        if self.stopped() {
            return;
        }
        let top = list.iter().find(|session| !is_auto(session));
        let current = lock(&self.current).clone();
        let Some(top) = top else {
            // 직접 골랐던 자동 실행 세션은 자동 모드에서 계속 붙들지 않는다.
            if current.is_some_and(|c| list.iter().any(|session| is_str(session.get("id"), &c.session_id) && is_auto(session))) {
                self.release(slot);
                self.state.lock().await.set_following(None);
                self.save().await;
            }
            return;
        };
        let id = string_or_empty(top.get("id"));
        if current.is_some_and(|c| c.alive.load(Ordering::SeqCst) && c.session_id == id) {
            let missing = self.state.lock().await.following().is_none();
            if missing {
                self.state.lock().await.set_following(Some((&id, false)));
                self.save().await;
            }
            return;
        }
        if self.switch_to(slot, top, false, baseline).await {
            lock(&self.cards).failed_auto.remove(&id);
            if announce && !initial && self.owner().is_some() {
                let title = self.current_title().unwrap_or_default();
                self.send_text(&t_with(self.lang(), "tg.follow.moved", &[("title", &title)]), JsValue::Undefined).await;
            }
        } else if lock(&self.cards).failed_auto.insert(id) && self.owner().is_some() {
            self.send_text(t(self.lang(), UNFOLLOWABLE), JsValue::Undefined).await;
        }
    }

    /// 시작할 때. 직접 고른(`explicit`) 세션이 저장돼 있으면 그것을 되살리고, 없으면 자동으로 따라간다.
    pub(super) async fn resume_follow(self: &Arc<Self>) {
        let owner = self.owner();
        let Some(owner) = owner.filter(|_| !self.stopped()) else { return };
        let mut slot = self.follow.lock().await;
        let saved = self.state.lock().await.following();
        if let Some((saved_id, true)) = saved {
            let list = self.read_sessions().await.unwrap_or_default();
            let started = lock(&self.cards).started_at;
            if let Some(session) = list.iter().find(|session| string_or_empty(session.get("id")) == saved_id)
                && self.switch_to(&mut slot, session, true, started).await
            {
                return;
            }
            self.state.lock().await.set_following(None);
            self.send_to(&JsValue::Number(owner as f64), t(self.lang(), "tg.follow.missing"), JsValue::Undefined).await;
            self.auto_follow(&mut slot, true, false, Some(list)).await;
            return;
        }
        self.auto_follow(&mut slot, true, false, None).await;
    }

    /// 직접 고르지 않은 동안 정해진 간격으로 첫 사람 세션을 다시 본다.
    pub(super) async fn follow_loop(self: Arc<Self>) {
        while !self.stopped() {
            self.sleep(self.timing.follow).await;
            if self.stopped() {
                break;
            }
            let explicit = self.state.lock().await.following().is_some_and(|(_, explicit)| explicit);
            if self.owner().is_none() || explicit {
                continue;
            }
            let mut slot = self.follow.lock().await;
            self.auto_follow(&mut slot, false, true, None).await;
        }
    }

    /// 자동 따라가기로 돌아가고 안내할 문구를 돌려준다.
    pub(super) async fn follow_automatically(self: &Arc<Self>) -> String {
        {
            let mut state = self.state.lock().await;
            let following = state.following().map(|(id, _)| id);
            state.set_following(following.as_deref().map(|id| (id, false)));
        }
        {
            let mut slot = self.follow.lock().await;
            self.auto_follow(&mut slot, false, false, None).await;
        }
        self.save().await;
        match self.current_title() {
            Some(title) => t_with(self.lang(), "tg.follow.auto_now", &[("title", &title)]),
            None => t(self.lang(), "tg.follow.auto_none").to_string(),
        }
    }

    /// 이미 보낸 옛 `s:` 버튼.
    pub(super) async fn pick(self: &Arc<Self>, button: &JsValue) {
        if is_str(button.get("action"), "auto") {
            let text = self.follow_automatically().await;
            self.send_text(&text, JsValue::Undefined).await;
            return;
        }
        let list = self.read_sessions().await.unwrap_or_default();
        let wanted = string_or_empty(button.get("sessionId"));
        let Some(session) = list.iter().find(|entry| string_or_empty(entry.get("id")) == wanted) else {
            self.send_text(t(self.lang(), "tg.follow.missing"), JsValue::Undefined).await;
            return;
        };
        let ok = {
            let mut slot = self.follow.lock().await;
            self.switch_to(&mut slot, session, true, now()).await
        };
        let text = if ok { t_with(self.lang(), "tg.follow.following", &[("title", &self.current_title().unwrap_or_default())]) } else { t(self.lang(), UNFOLLOWABLE).to_string() };
        self.send_text(&text, JsValue::Undefined).await;
    }

    // 사건 ------------------------------------------------------------------
    /// 한 세션의 구독 사건을 순서대로 처리한다. 한꺼번에 도착한 지난 카드는 모아서 한 번에 거른다.
    async fn event_loop(self: Arc<Self>, shared: Arc<SubShared>, mut events: mpsc::UnboundedReceiver<JsValue>) {
        let mut pending: Vec<JsValue> = Vec::new();
        loop {
            let first = tokio::select! { event = events.recv() => event, () = self.stop.wait() => None };
            let Some(first) = first else { break };
            let mut next = Some(first);
            while let Some(event) = next.take() {
                self.on_event(&shared, &mut pending, event).await;
                next = events.try_recv().ok();
            }
            self.flush_past(&shared, &mut pending).await;
        }
    }

    async fn on_event(self: &Arc<Self>, shared: &Arc<SubShared>, pending: &mut Vec<JsValue>, event: JsValue) {
        if !shared.alive.load(Ordering::SeqCst) || self.stopped() {
            return;
        }
        let is_card = is_str(event.get("kind"), "question") || is_str(event.get("kind"), "assistant");
        let thread = event.get("thread").as_str().map(|t| t.to_utf8_lossy()).filter(|t| !t.is_empty());
        let has_text = event.get("focus").get("text").as_str().is_some_and(|t| !t.trim().is_empty());
        let (true, true, true, Some(thread)) = (is_card, event.get("sub").truthy(), has_text, thread) else { return };
        if lock(&self.cards).seen.contains(&thread) {
            return;
        }
        if event.get("past").truthy() {
            pending.push(event);
            return;
        }
        self.flush_past(shared, pending).await;
        lock(&self.cards).seen.insert(thread);
        self.register(shared, &event);
        let session = lock(&shared.info).clone();
        self.notify_card(&session, &event, true).await;
    }

    fn register(&self, shared: &SubShared, card: &JsValue) {
        let session = lock(&shared.info).clone();
        let mut cards = lock(&self.cards);
        cards.received.push(object([
            ("sessionId", s(&shared.session_id)),
            ("sub", card.get("sub").clone()),
            ("thread", card.get("thread").clone()),
            ("focus", card.get("focus").clone()),
            ("ts", card.get("ts").clone()),
            ("at", card.get("at").clone()),
            ("session", session),
        ]));
        if cards.received.len() > RECEIVED_MAX {
            cards.received.remove(0);
        }
    }

    /// 지난 카드: 기준 시각(마지막으로 알린 카드, 없으면 따라가기를 시작한 때) 뒤의 `ts` 만 알린다. 많으면 마지막 셋만, 나머지는 개수만 알린다.
    async fn flush_past(self: &Arc<Self>, shared: &Arc<SubShared>, pending: &mut Vec<JsValue>) {
        let batch: Vec<JsValue> = std::mem::take(pending).into_iter().filter(|ev| !lock(&self.cards).seen.contains(&string_or_empty(ev.get("thread")))).collect();
        if batch.is_empty() || !shared.alive.load(Ordering::SeqCst) {
            return;
        }
        let baseline = self.state.lock().await.last_card_at(&shared.session_id).unwrap_or(shared.baseline_ms);
        let mut fresh = Vec::new();
        for event in batch {
            let thread = string_or_empty(event.get("thread"));
            if !lock(&self.cards).seen.insert(thread.clone()) {
                continue;
            }
            self.register(shared, &event);
            self.state.lock().await.set_focus(&thread, event.get("focus"));
            if valid_ms(event.get("ts")).is_some_and(|ts| ts > baseline) {
                fresh.push(event);
            }
        }
        let skip = fresh.len().saturating_sub(PAST_MAX);
        let session = lock(&shared.info).clone();
        for event in &fresh[skip..] {
            if !shared.alive.load(Ordering::SeqCst) || self.stopped() {
                return;
            }
            self.notify_card(&session, event, true).await;
        }
        if skip > 0 {
            self.send_text(&tn(self.lang(), "tg.follow.skipped", skip as u64, &[]), JsValue::Undefined).await;
        }
        self.save().await;
    }

    /// 카드 알림 하나. 세션명과 종류, 요약 줄과 버튼 셋. `fresh` 면 마지막으로 알린 카드 시각을 올리고 미리 설명이 붙은 카드는 그 답으로 고친다.
    pub(super) async fn notify_card(self: &Arc<Self>, session: &JsValue, card: &JsValue, fresh: bool) {
        let session_id = string_or_empty(session.get("sessionId"));
        let thread = string_or_empty(card.get("thread"));
        self.state.lock().await.set_focus(&thread, card.get("focus"));
        let mut data = Vec::new();
        for kind in ["e", "x", "v"] {
            let record = object([("kind", s(kind)), ("sessionId", s(&session_id)), ("thread", s(&thread)), ("sub", card.get("sub").clone())]);
            let n = self.state.lock().await.add_button(record);
            data.push(format!("{kind}:{n}"));
        }
        let lang = self.lang();
        let markup = keyboard(vec![vec![button(t(lang, "tg.card.easy"), &data[0]), button(t(lang, "tg.card.context"), &data[1])], vec![button(t(lang, "tg.card.change_session"), &data[2])]]);
        let show_host = lock(&self.cards).multi_host;
        let mut extra = spread(&object([("parse_mode", s("HTML"))]));
        extra.spread(&markup);
        let sent = self.send_text(&card_text_in(card, None, session, show_host, lang), JsValue::Object(extra)).await;
        let message_id = sent.as_ref().and_then(|sent| safe_int(sent.get("message_id")));
        if let Some(message_id) = message_id {
            self.state.lock().await.remember(message_id, &session_id, &thread);
        }
        if fresh {
            let ts = valid_ms(card.get("ts")).unwrap_or_else(now);
            if let Some(stamp) = to_iso_string(ts) {
                let mut state = self.state.lock().await;
                if state.last_card_at(&session_id).is_none_or(|previous| ts > previous) {
                    state.set_last_card_at(&session_id, &stamp);
                }
            }
        }
        self.save().await;
        let ask = card.get("ask");
        if fresh && ask.get("requestId").truthy() && ask.get("question").truthy() {
            let (me, card, ask, session) = (self.clone(), card.clone(), ask.clone(), session.clone());
            let markup = markup.get("reply_markup").clone();
            self.detach(async move { me.run_auto(card, ask, message_id, markup, session, show_host).await });
        }
    }

    /// 서버가 이 카드를 미리 설명하고 있다. 같은 요청에 붙어 답이 오면 카드 메시지를 고친다.
    async fn run_auto(self: &Arc<Self>, card: JsValue, ask: JsValue, card_message_id: Option<i64>, markup: JsValue, session: JsValue, show_host: bool) {
        let bound = self.epoch();
        let session_id = string_or_empty(session.get("sessionId"));
        let input = object([
            ("id", s(&session_id)),
            ("profileId", s(&self.profile_id())),
            ("question", ask.get("question").clone()),
            ("focus", card.get("focus").clone()),
            ("auto", JsValue::Bool(true)),
            ("difficulty", ask.get("difficulty").clone()),
            ("requestId", ask.get("requestId").clone()),
        ]);
        let Some(app) = self.app() else { return };
        let opened = match app.ask.open(&input).await {
            Ok(opened) => opened,
            Err(e) => {
                self.log_error("미리 설명에 붙지 못했어요", &e.message);
                return;
            }
        };
        let focus = Some(card.get("focus").clone());
        let ctx = Ctx { session_id, focus, reply_to: None, draft: false, draft_id: 0, epoch: bound, auto: Some(AutoCtx { card, card_message_id, markup, session, show_host }) };
        self.run_result(opened, ctx).await;
    }

    /// `c` 버튼: 받은 카드를 다시 보여 준다.
    pub(super) async fn show_again(self: &Arc<Self>, record: &JsValue) {
        let thread = string_or_empty(record.get("thread"));
        let Some(focus) = self.state.lock().await.focus(&thread) else {
            self.send_text(t(self.lang(), "tg.card.stale"), JsValue::Undefined).await;
            return;
        };
        // 재시작 전에 만든 버튼에 세션 정보가 없으면 있는 줄만 그린다.
        let mut session = spread(record.get("session"));
        session.set("sessionId", record.get("sessionId").clone());
        let card = object([("sub", record.get("sub").clone()), ("thread", s(&thread)), ("focus", focus), ("ts", record.get("ts").clone()), ("at", record.get("at").clone())]);
        self.notify_card(&JsValue::Object(session), &card, false).await;
    }
}

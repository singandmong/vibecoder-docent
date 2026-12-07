//! 따라가는 세션과 카드 알림(`app/telegram-bot.mjs` 의 카드 알림, 따라가는 세션). 봇은 세션을 `Hub::subscribe` 로 구독한다(계획 §10).
//! 주인이 고른 세션 하나만 따라간다(ADR 0099). 자동으로 다른 세션으로 옮기지 않는다.
//! 구독이 주는 사건은 세션마다 하나의 작업(`event_loop`)이 순서대로 처리한다. 지난 카드(`past`)는 모아서 기준 시각 뒤의 것만 알린다.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use docent_core::i18n::{t, t_with, tn};
use docent_core::js::{JsValue, to_iso_string};
use docent_core::session_view::display_title;
use docent_core::telegram_format::{card_place, card_text_with};
use docent_core::watch::Sender;
use tokio::sync::mpsc;

use super::ask::{AutoCtx, Ctx};
use super::bot::{Bot, button, clip, keyboard, lock, now, valid_ms};
use super::state::safe_int;
use crate::jv::{is_str, object, s, spread, string_or_empty};
use crate::prefetch::HubSubscription;

/// 3개를 넘게 몰린 지난 카드는 마지막 셋만 알린다.
const PAST_MAX: usize = 3;
const RECEIVED_MAX: usize = 100;
/// 따라갈 수 없을 때의 안내 키.
pub(super) const UNFOLLOWABLE: &str = "tg.unfollowable";

/// 고른 세션 다시 붙이기의 결과. `Missing` 일 때만 "아직 찾지 못했어요" 를 알린다.
#[derive(PartialEq, Eq)]
enum Reattach {
    Attached,
    /// 목록은 읽었는데 고른 세션이 없다.
    Missing,
    /// 목록을 읽지 못했거나, 그사이 주인이 바꿨거나, 구독하지 못했다.
    Unknown,
}

/// 지금 따라가는 세션의 읽는 쪽 모습. 카드와 상태 화면이 여기서 읽는다.
pub(super) struct SubShared {
    pub session_id: String,
    /// `infoOf` 의 값: `{sessionId, title, host, provider, repo, project, worktree, branch, herdr}`. 세션 목록을 읽을 때마다 새로 고친다.
    pub info: Mutex<JsValue>,
    /// 지난 카드의 기준 시각(ms).
    pub baseline_ms: f64,
    pub alive: AtomicBool,
}

impl SubShared {
    /// 화면에 보일 제목. 아이콘 글자는 빼고 세션 코드는 남긴다(워커 세션끼리 구분된다).
    pub fn title(&self) -> String {
        display_title(&string_or_empty(lock(&self.info).get("title")), true)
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
        ("project", value.get("project").clone()),
        ("worktree", value.get("worktree").clone()),
        ("branch", value.get("branch").clone()),
        ("herdr", value.get("herdr").clone()),
    ])
}

impl Bot {
    /// 세션 목록. 읽지 못하면 None. 따라가는 세션의 정보를 함께 새로 담는다.
    pub(super) async fn read_sessions(&self) -> Option<Vec<JsValue>> {
        let app = self.app()?;
        let list = match app.catalog.list(false).await {
            Ok(list) => list,
            Err(e) => {
                self.log_error("세션 목록을 읽지 못했어요", &e.message);
                return None;
            }
        };
        let current = lock(&self.current).clone();
        if let Some(current) = current
            && let Some(entry) = list.iter().find(|entry| is_str(entry.get("id"), &current.session_id))
        {
            *lock(&current.info) = info_of(entry);
        }
        Some(list)
    }

    /// 따라가는 세션의 채널, 프로젝트, 브랜치 줄(카드 설정을 따른다). 없으면 빈 배열.
    pub(super) async fn place_line(&self) -> Vec<String> {
        let current = lock(&self.current).clone();
        let head = self.state.lock().await.card_head();
        let lang = self.lang();
        let parts = current.map(|c| card_place(&lock(&c.info), head, &self.machine, lang)).unwrap_or_default();
        if parts.is_empty() { vec![] } else { vec![t_with(lang, "tg.place", &[("place", &parts.join(" / "))])] }
    }

    /// 카드 알림 본문. 카드 설정(보일 항목)을 그때그때 읽어, 미리 설명으로 고친 카드도 처음과 같은 머리를 쓴다.
    pub(super) async fn card_text(&self, card: &JsValue, lines: Option<&[String]>, session: &JsValue) -> String {
        let head = self.state.lock().await.card_head();
        card_text_with(card, lines, session, head, &self.machine, self.lang())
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

    /// 새 세션을 구독하고 이전 구독을 끝낸다. 구독하지 못하면 이전 세션을 그대로 둔다. 고른 값은 늘 `explicit` 으로 저장한다.
    pub(super) async fn switch_to(self: &Arc<Self>, slot: &mut Option<Followed>, session: &JsValue, baseline_ms: f64) -> bool {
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
        self.state.lock().await.set_following(Some((&id, true)));
        self.save().await;
        // 저장까지 끝난 뒤에 따라가는 중이라고 알린다. 상태 화면의 `following` 은 재시작해도 이어질 때만 참이다.
        lock(&self.shown).following = true;
        true
    }

    pub(super) fn release(&self, slot: &mut Option<Followed>) {
        *slot = None;
        *lock(&self.current) = None;
        lock(&self.shown).following = false;
    }

    /// 시작할 때. 주인이 고른(`explicit`) 세션만 되살린다.
    /// 옛 버전이 자동으로 따라가던 값(`explicit` 거짓)은 지우고, 이제 고른 세션만 알린다고 한 번 안내한다.
    pub(super) async fn resume_follow(self: &Arc<Self>) {
        let owner = self.owner();
        let Some(owner) = owner.filter(|_| !self.stopped()) else { return };
        let owner = JsValue::Number(owner as f64);
        let saved = self.state.lock().await.following();
        match saved {
            Some((_, false)) => {
                // 그사이 주인이 고른 값을 지우지 않도록 따라가기 잠금 안에서 다시 확인하고 지운다.
                let cleared = {
                    let _slot = self.follow.lock().await;
                    let mut state = self.state.lock().await;
                    let old = state.following().is_some_and(|(_, explicit)| !explicit);
                    if old {
                        state.set_following(None);
                    }
                    old
                };
                if cleared {
                    self.save().await;
                    self.send_to(&owner, t(self.lang(), "tg.follow.requested_only"), JsValue::Undefined).await;
                }
            }
            Some((saved_id, true)) => {
                // 목록을 읽지 못했거나 다른 컴퓨터가 잠시 응답하지 않아도 고른 값은 지우지 않는다. `follow_loop` 가 다시 붙인다.
                if self.reattach(&saved_id).await == Reattach::Missing {
                    self.send_to(&owner, t(self.lang(), "tg.follow.waiting"), JsValue::Undefined).await;
                }
            }
            None => {}
        }
    }

    /// 고른 세션이 목록에 있으면 다시 구독한다. 느린 목록 읽기(다른 컴퓨터)는 따라가기 잠금 밖에서 하고, 잠근 뒤 고른 값을 다시 확인한다.
    async fn reattach(self: &Arc<Self>, saved_id: &str) -> Reattach {
        let chosen = || async { self.state.lock().await.following() == Some((saved_id.to_string(), true)) };
        let attached = || lock(&self.current).clone().is_some_and(|c| c.alive.load(Ordering::SeqCst) && c.session_id == saved_id);
        if attached() {
            return Reattach::Attached;
        }
        let Some(list) = self.read_sessions().await else { return Reattach::Unknown };
        let mut slot = self.follow.lock().await;
        // 기다리는 사이 주인이 멈췄거나 다른 세션을 골랐으면 붙이지 않는다.
        if !chosen().await {
            return Reattach::Unknown;
        }
        if attached() {
            return Reattach::Attached;
        }
        let Some(session) = list.iter().find(|session| is_str(session.get("id"), saved_id)) else { return Reattach::Missing };
        let started = lock(&self.cards).started_at;
        if self.switch_to(&mut slot, session, started).await { Reattach::Attached } else { Reattach::Unknown }
    }

    /// 고른 세션이 아직 붙지 않았으면(시작할 때 목록에 없었음, 다른 컴퓨터가 늦게 응답함) 정해진 간격으로 다시 붙여 본다.
    pub(super) async fn follow_loop(self: Arc<Self>) {
        while !self.stopped() {
            self.sleep(self.timing.follow).await;
            if self.stopped() {
                break;
            }
            let saved = self.state.lock().await.following();
            if let (Some(_), Some((id, true))) = (self.owner(), saved) {
                self.reattach(&id).await;
            }
        }
    }

    /// 고른 세션이 있는가(붙어 있거나, 목록에 다시 보이기를 기다리는 중).
    pub(super) async fn has_choice(&self) -> bool {
        lock(&self.current).is_some() || self.state.lock().await.following().is_some()
    }

    /// `/status`, `/설정` 의 따라가는 세션 글. 기다리는 중이면 그렇게 말한다.
    pub(super) async fn following_label(&self) -> String {
        let lang = self.lang();
        match self.current_title() {
            Some(title) => clip(&title, 60),
            None if self.state.lock().await.following().is_some() => t(lang, "tg.settings.waiting").to_string(),
            None => t(lang, "tg.settings.none").to_string(),
        }
    }

    /// 따라가기를 멈추고 안내할 문구를 돌려준다. 멈춘 뒤에는 카드가 오지 않는다. 기다리던 선택도 지운다.
    pub(super) async fn unfollow(self: &Arc<Self>) -> String {
        let title = self.current_title();
        let had = {
            let mut slot = self.follow.lock().await;
            self.release(&mut slot);
            let mut state = self.state.lock().await;
            let had = state.following().is_some();
            state.set_following(None);
            had
        };
        self.save().await;
        match title {
            Some(title) => t_with(self.lang(), "tg.follow.stopped", &[("title", &title)]),
            None if had => t(self.lang(), "tg.follow.stopped_waiting").to_string(),
            None => t(self.lang(), "tg.no_follow").to_string(),
        }
    }

    /// 이미 보낸 옛 `s:` 버튼. 옛 "자동으로 따라가기"(`action: auto`)는 따라가기 멈추기로 본다.
    pub(super) async fn pick(self: &Arc<Self>, button: &JsValue) {
        if is_str(button.get("action"), "auto") {
            let text = self.unfollow().await;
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
            self.switch_to(&mut slot, session, now()).await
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
        // 질문만 알리는 설정이면 다른 카드는 본 것으로만 두고 알리지 않는다. 마지막 알림 시각도 올려,
        // 설정을 바꾸거나 다시 켜도 건너뛴 카드가 지난 카드로 몰려오지 않는다.
        if !self.wanted(&event).await {
            self.bump_last_card(&shared.session_id, valid_ms(event.get("ts")).unwrap_or_else(now)).await;
            self.save().await;
            return;
        }
        self.register(shared, &event);
        let session = lock(&shared.info).clone();
        self.notify_card(&session, &event, true).await;
    }

    /// 알림 범위 설정(`notify`)으로 이 카드를 알릴지. 질문만이면 AI 가 묻는 카드(`sub` 가 question)만.
    async fn wanted(&self, card: &JsValue) -> bool {
        !self.state.lock().await.questions_only() || is_str(card.get("sub"), "question")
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
            if !self.wanted(&event).await {
                if let Some(ts) = valid_ms(event.get("ts")) {
                    self.bump_last_card(&shared.session_id, ts).await;
                }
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
        let mut extra = spread(&object([("parse_mode", s("HTML"))]));
        extra.spread(&markup);
        let sent = self.send_text(&self.card_text(card, None, session).await, JsValue::Object(extra)).await;
        let message_id = sent.as_ref().and_then(|sent| safe_int(sent.get("message_id")));
        if let Some(message_id) = message_id {
            self.state.lock().await.remember(message_id, &session_id, &thread);
        }
        if fresh {
            self.bump_last_card(&session_id, valid_ms(card.get("ts")).unwrap_or_else(now)).await;
        }
        self.save().await;
        let ask = card.get("ask");
        if fresh && ask.get("requestId").truthy() && ask.get("question").truthy() {
            let (me, card, ask, session) = (self.clone(), card.clone(), ask.clone(), session.clone());
            let markup = markup.get("reply_markup").clone();
            self.detach(async move { me.run_auto(card, ask, message_id, markup, session).await });
        }
    }

    /// 세션의 마지막 알림 시각(`lastCardAt`)을 `ts` 로 올린다. 더 이른 시각이면 그대로 둔다.
    async fn bump_last_card(&self, session_id: &str, ts: f64) {
        let Some(stamp) = to_iso_string(ts) else { return };
        let mut state = self.state.lock().await;
        if state.last_card_at(session_id).is_none_or(|previous| ts > previous) {
            state.set_last_card_at(session_id, &stamp);
        }
    }

    /// 서버가 이 카드를 미리 설명하고 있다. 같은 요청에 붙어 답이 오면 카드 메시지를 고친다.
    async fn run_auto(self: &Arc<Self>, card: JsValue, ask: JsValue, card_message_id: Option<i64>, markup: JsValue, session: JsValue) {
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
        let ctx = Ctx { session_id, focus, reply_to: None, draft: false, draft_id: 0, epoch: bound, auto: Some(AutoCtx { card, card_message_id, markup, session }) };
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

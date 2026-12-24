//! 주인의 질문과 설명(`app/telegram-bot.mjs` 의 질문, 설명 스트림, 답 보내기). 설명은 `App::ask` 가 만들고, 여기서는 그 작업의 줄을 받아
//! 초안(수동 질문만)과 최종 메시지로 보낸다. 진행 중이면 대기열(최대 5), 주인이 바뀌면 `epoch` 가 달라져 이전 주인의 출력은 버린다.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use docent_core::conversations::{EXPLAIN_ACTIONS, FOLLOWUP_ACTIONS, explain_style};
use docent_core::dialogue::EVENT_REQUEST;
use docent_core::i18n::{Lang, t, t_with};
use docent_core::js::{JsObject, JsValue};
use docent_core::telegram_format::{MAX_DEFAULT, answer_messages_in, answer_summary, source_text};
use tokio::sync::mpsc;

use super::bot::{Bot, button, keyboard, lock};
use super::state::safe_int;
use crate::ask::Opened;
use crate::jobs::Job;
use crate::jv::{is_str, object, s, spread, string_or_empty};
use crate::store::has_details;

const QUEUE_MAX: usize = 5;
/// 초안(`sendMessageDraft`)에 담는 글 길이 상한.
const DRAFT_MAX: usize = 4000;

/// 지금 처리 중인 질문 하나.
pub(super) struct Active {
    pub request_id: String,
    pub draft_id: u64,
    pub epoch: u64,
    pub cancel_requested: AtomicBool,
    /// 설명 작업을 열었는가(열기 전에는 멈출 작업이 없다).
    pub opened: AtomicBool,
}

/// 기다리는 질문.
pub(super) struct Item {
    pub session_id: String,
    pub question: String,
    /// 카드의 질문 대상 `{label, text}`.
    pub focus: Option<JsValue>,
    pub difficulty: Option<String>,
    pub style: Option<String>,
    pub reply_to: Option<i64>,
}

/// 카드에 미리 설명을 붙이는 경우(답은 새 메시지가 아니라 카드를 고친다).
pub(super) struct AutoCtx {
    pub card: JsValue,
    pub card_message_id: Option<i64>,
    /// `{inline_keyboard: [...]}`.
    pub markup: JsValue,
    pub session: JsValue,
}

/// 답을 어디로 어떻게 보내는지.
pub(super) struct Ctx {
    pub session_id: String,
    pub focus: Option<JsValue>,
    pub reply_to: Option<i64>,
    pub draft: bool,
    pub draft_id: u64,
    pub epoch: u64,
    pub auto: Option<AutoCtx>,
}

/// `send_parts` 의 선택 사항.
pub(super) struct Parts<'a> {
    pub reply_to: Option<i64>,
    /// 마지막 조각에만 붙는다.
    pub buttons: Option<Vec<Vec<JsValue>>>,
    pub session_id: Option<&'a str>,
    pub thread: &'a str,
    /// 있으면 이 값이 지금의 `epoch` 와 다를 때(주인이 바뀜) 더 보내지 않는다.
    pub epoch: Option<u64>,
}

impl Bot {
    pub(super) fn epoch(&self) -> u64 {
        lock(&self.run).epoch
    }

    /// 고른 설명 방식을 질문에 붙인다. 방식은 설명이 나오기 전에 정해 둔 설정이다(ADR 0078). `(style, difficulty)`.
    pub(super) async fn styled(&self) -> (Option<String>, Option<String>) {
        match self.state.lock().await.style().as_deref().and_then(explain_style) {
            Some(action) => (Some(action.name[1].to_string()), Some(action.difficulty.to_string())),
            None => (None, None),
        }
    }

    /// 설명 방식의 이름. 고르지 않았으면 기본이다.
    pub(super) async fn style_name(&self) -> String {
        let style = self.state.lock().await.style().as_deref().and_then(explain_style).map(|a| a.name[1]);
        style_label(style, self.lang()).to_string()
    }

    // 질문 ------------------------------------------------------------------
    fn begin(run: &mut super::bot::Run) -> Arc<Active> {
        run.draft_seq += 1;
        let active = Arc::new(Active { request_id: uuid::Uuid::new_v4().to_string(), draft_id: run.draft_seq, epoch: run.epoch, cancel_requested: AtomicBool::new(false), opened: AtomicBool::new(false) });
        run.active = Some(active.clone());
        active
    }

    /// 진행 중이면 대기 질문으로, 아니면 바로 시작한다.
    pub(super) async fn ask(self: &Arc<Self>, item: Item) {
        enum Next {
            Start(Arc<Active>, Item),
            Queued(usize),
            Full,
        }
        let next = {
            let mut run = lock(&self.run);
            if run.active.is_none() {
                Next::Start(Self::begin(&mut run), item)
            } else if run.queue.len() >= QUEUE_MAX {
                Next::Full
            } else {
                run.queue.push_back(item);
                Next::Queued(run.queue.len())
            }
        };
        match next {
            Next::Start(active, item) => self.launch(item, active),
            Next::Full => {
                self.send_text(t(self.lang(), "tg.queue.full"), JsValue::Undefined).await;
            }
            Next::Queued(n) => {
                self.send_text(&t_with(self.lang(), "tg.queue.queued", &[("n", &n.to_string())]), JsValue::Undefined).await;
            }
        }
    }

    /// 질문 하나를 따로 돌린다. 끝나면 대기열의 다음 질문을 이어서 돌린다(그래서 재귀하는 퓨처는 상자에 담는다).
    fn launch(self: &Arc<Self>, item: Item, active: Arc<Active>) {
        let me = self.clone();
        let work: std::pin::Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async move { me.run_item(item, active).await });
        self.detach(work);
    }

    async fn run_item(self: &Arc<Self>, item: Item, run: Arc<Active>) {
        let mut input = JsObject::new();
        input.set("id", s(&item.session_id));
        input.set("profileId", s(&self.profile_id()));
        input.set("question", s(&item.question));
        input.set("requestId", s(&run.request_id));
        if let Some(focus) = &item.focus {
            input.set("focus", focus.clone());
        }
        if let Some(difficulty) = &item.difficulty {
            input.set("difficulty", s(difficulty));
        }
        if let Some(style) = &item.style {
            input.set("style", s(style));
        }
        let ctx = Ctx { session_id: item.session_id.clone(), focus: item.focus.clone(), reply_to: item.reply_to, draft: true, draft_id: run.draft_id, epoch: run.epoch, auto: None };
        let lang = self.lang();
        let opened = match self.app() {
            Some(app) => app.ask.open(&JsValue::Object(input)).await.map_err(|e| e.message_in(lang).to_string()),
            None => Err(t(lang, "tg.server_stopping").to_string()),
        };
        match opened {
            Err(message) => {
                if run.epoch == self.epoch() {
                    self.send_text(&t_with(lang, "tg.explain_failed", &[("error", &message)]), JsValue::Undefined).await;
                }
            }
            Ok(opened) => {
                run.opened.store(true, Ordering::SeqCst);
                if run.cancel_requested.load(Ordering::SeqCst) {
                    self.cancel_job(&run.request_id).await;
                }
                self.run_result(opened, ctx).await;
            }
        }
        self.finish(&run);
    }

    /// 질문 하나가 끝났다. 이 질문이 지금 것이면 비우고, 기다리는 질문이 있으면 이어서 시작한다.
    fn finish(self: &Arc<Self>, run: &Arc<Active>) {
        let next = {
            let mut guard = lock(&self.run);
            if guard.active.as_ref().is_some_and(|a| Arc::ptr_eq(a, run)) {
                guard.active = None;
            }
            if !self.stopped() && guard.active.is_none() { guard.queue.pop_front().map(|item| (item, Self::begin(&mut guard))) } else { None }
        };
        if let Some((item, active)) = next {
            self.launch(item, active);
        }
    }

    /// 카드나 답장으로 이어 묻기. 질문 대상을 찾지 못하면 안내하고 끝낸다.
    pub(super) async fn ask_about(self: &Arc<Self>, session_id: &str, thread: &str, question: &str, difficulty: Option<String>, style: Option<String>, reply_to: Option<i64>) {
        let Some(focus) = self.focus_for(session_id, thread).await else { return };
        self.ask(Item { session_id: session_id.to_string(), question: question.to_string(), focus, difficulty, style, reply_to }).await;
    }

    /// 스레드의 질문 대상. 바깥 `None` 이면 못 찾았고(안내를 보냈다), 안쪽 `None` 은 스레드 없는 질문이다.
    pub(super) async fn focus_for(&self, session_id: &str, thread: &str) -> Option<Option<JsValue>> {
        if thread.is_empty() {
            return Some(None);
        }
        if let Some(known) = self.state.lock().await.focus(thread) {
            return Some(Some(known));
        }
        if let Some(app) = self.app() {
            match app.store.history(Some(session_id), &s(&self.profile_id())).await {
                Ok(rows) => {
                    let row = rows.iter().rev().find(|row| is_str(row.get("thread"), thread) && row.get("focus").get("text").truthy());
                    if let Some(row) = row {
                        let mut state = self.state.lock().await;
                        state.set_focus(thread, row.get("focus"));
                        return Some(state.focus(thread));
                    }
                }
                Err(e) => self.log_error("기록에서 질문 대상을 찾지 못했어요", &e.message),
            }
        }
        self.send_text(t(self.lang(), "tg.card_too_old"), JsValue::Undefined).await;
        None
    }

    /// "쉽게 정리하기". 서버가 이 카드를 미리 설명해 둔 답이 있으면 모델을 부르지 않고 그대로 보여 주고, 없으면 쉬운 설명을 묻는다.
    pub(super) async fn explain_easy(self: &Arc<Self>, button: &JsValue, reply_to: Option<i64>) {
        let (session_id, thread) = (string_or_empty(button.get("sessionId")), string_or_empty(button.get("thread")));
        let mut stored = None;
        if let Some(app) = self.app() {
            match app.store.history(Some(&session_id), &s(&self.profile_id())).await {
                Ok(rows) => stored = rows.into_iter().rev().find(|row| is_str(row.get("thread"), &thread) && row.get("auto").truthy() && row.get("answer").get("raw").truthy()),
                Err(e) => self.log_error("기록에서 미리 설명을 찾지 못했어요", &e.message),
            }
        }
        if let Some(stored) = stored {
            let mut answer = spread(stored.get("answer"));
            answer.set("thread", s(&thread));
            let focus = self.state.lock().await.focus(&thread);
            let ctx = Ctx { session_id, focus, reply_to, draft: false, draft_id: 0, epoch: self.epoch(), auto: None };
            return self.send_answer(&JsValue::Object(answer), &ctx).await;
        }
        let question = EVENT_REQUEST[match button.get("sub").as_str().map(|v| v.to_utf8_lossy()).as_deref() {
            Some("result") => 1,
            Some("plan") => 2,
            _ => 0,
        }];
        self.ask_about(&session_id, &thread, question, Some("EASY".to_string()), None, reply_to).await;
    }

    // 결과 ------------------------------------------------------------------
    pub(super) async fn run_result(self: &Arc<Self>, opened: Opened, ctx: Ctx) {
        // 주인이 바뀐 뒤 늦게 온 결과는 보내지 않는다.
        if ctx.epoch != self.epoch() {
            return;
        }
        match opened {
            Opened::Job(job) => self.follow_job(&job, ctx).await,
            Opened::Answer(answer) => self.send_answer(&answer, &ctx).await,
            Opened::Error(e) if e.cancelled => {
                self.send_text(t(self.lang(), "tg.stopped"), JsValue::Undefined).await;
            }
            Opened::Error(e) if ctx.auto.is_some() => self.log_error("미리 설명이 실패했어요", &e.message),
            Opened::Error(e) => {
                let lang = self.lang();
                self.send_text(&t_with(lang, "tg.explain_failed", &[("error", e.message_in(lang))]), JsValue::Undefined).await;
            }
        }
    }

    /// 작업의 줄을 받아 초안(수동 질문만)과 최종 메시지로 보낸다. 끝나거나 봇이 멈추면 풀린다.
    async fn follow_job(self: &Arc<Self>, job: &Arc<Job>, mut ctx: Ctx) {
        let mut lines: mpsc::UnboundedReceiver<JsValue> = job.subscribe();
        let mut text = String::new();
        let mut dirty = false;
        let mut last_draft: Option<tokio::time::Instant> = None;
        loop {
            // 초안은 바뀐 글이 있고 마지막 초안에서 `draft` 간격이 지났을 때 보낸다.
            let due = (dirty && ctx.draft).then(|| last_draft.map_or(tokio::time::Instant::now(), |at| at + self.timing.draft));
            tokio::select! {
                line = lines.recv() => {
                    let Some(line) = line else { return };
                    match string_or_empty(line.get("type")).as_str() {
                        "delta" => {
                            if let Some(piece) = line.get("text").as_str() {
                                text.push_str(&piece.to_utf8_lossy());
                                dirty = !text.is_empty();
                            }
                        }
                        "reset" => {
                            text.clear();
                            dirty = false;
                        }
                        "answer" | "error" | "cancelled" => {
                            self.settle(&line, &ctx).await;
                            return;
                        }
                        _ => {}
                    }
                }
                () = async { tokio::time::sleep_until(due.expect("checked")).await }, if due.is_some() => {
                    dirty = false;
                    last_draft = Some(tokio::time::Instant::now());
                    if ctx.epoch != self.epoch() {
                        continue;
                    }
                    let Some(owner) = self.owner() else { continue };
                    let draft: String = text.chars().take(DRAFT_MAX).collect();
                    let params = object([("chat_id", JsValue::Number(owner as f64)), ("draft_id", JsValue::Number(ctx.draft_id as f64)), ("text", s(&draft)), ("can_stop", JsValue::Bool(true))]);
                    if self.send("sendMessageDraft", params).await.is_none() {
                        ctx.draft = false;
                    }
                }
                () = self.stop.wait() => return,
            }
        }
    }

    /// 작업의 끝 줄(답, 오류, 멈춤)을 메시지로 보낸다.
    async fn settle(&self, line: &JsValue, ctx: &Ctx) {
        if ctx.epoch != self.epoch() {
            return;
        }
        match string_or_empty(line.get("type")).as_str() {
            "answer" => self.send_answer(line.get("answer"), ctx).await,
            "error" if ctx.auto.is_some() => self.log_error("미리 설명이 실패했어요", &string_or_empty(line.get("error"))),
            "error" => {
                self.send_text(&t_with(self.lang(), "tg.explain_failed", &[("error", &string_or_empty(line.get("error")))]), JsValue::Undefined).await;
            }
            _ => {
                self.send_text(t(self.lang(), "tg.stopped"), JsValue::Undefined).await;
            }
        }
    }

    /// 미리 설명한 답은 새 메시지로 보내지 않고 카드 메시지를 그 자리에서 고친다. 고치지 못해도 로그만 한다.
    async fn edit_card(&self, answer: &JsValue, auto: &AutoCtx) {
        let Some(message_id) = auto.card_message_id else { return };
        let lines = answer_summary(answer);
        if lines.is_empty() {
            return;
        }
        let Some(owner) = self.owner() else { return };
        let text = self.card_text(&auto.card, Some(&lines), &auto.session).await;
        let params = object([
            ("chat_id", JsValue::Number(owner as f64)),
            ("message_id", JsValue::Number(message_id as f64)),
            ("text", s(&text)),
            ("parse_mode", s("HTML")),
            ("reply_markup", auto.markup.clone()),
        ]);
        self.send("editMessageText", params).await;
    }

    pub(super) async fn send_answer(&self, answer: &JsValue, ctx: &Ctx) {
        if ctx.epoch != self.epoch() {
            return;
        }
        if let Some(auto) = &ctx.auto {
            return self.edit_card(answer, auto).await;
        }
        let lang = self.lang();
        let thread = answer.get("thread").as_str().map(|t| t.to_utf8_lossy()).unwrap_or_default();
        if !thread.is_empty()
            && let Some(focus) = &ctx.focus
        {
            self.state.lock().await.set_focus(&thread, focus);
        }
        // 답을 읽은 뒤 덧붙여 묻기. 설명 방식은 설명 전에 /style 로 고른다(ADR 0078).
        let mut followups = Vec::new();
        for (index, action) in FOLLOWUP_ACTIONS.iter().enumerate() {
            let record = object([("kind", s("f")), ("sessionId", s(&ctx.session_id)), ("thread", s(&thread)), ("action", JsValue::Number(index as f64))]);
            let n = self.state.lock().await.add_button(record);
            followups.push(button(t(lang, &format!("action.{}", action.id)), &format!("f:{n}")));
        }
        let mut rows = vec![followups];
        let record_id = string_or_empty(answer.get("recordId"));
        if !record_id.is_empty() && !has_details(answer) {
            let record = object([("kind", s("q")), ("sessionId", s(&ctx.session_id)), ("thread", s(&thread)), ("recordId", s(&record_id))]);
            let n = self.state.lock().await.add_button(record);
            rows.push(vec![button(t(lang, "tg.detail"), &format!("q:{n}"))]);
        }
        let reference = answer.get("citations").as_array().and_then(|list| list.iter().find_map(|c| c.get("id").as_str().map(|id| id.to_utf8_lossy())));
        if let Some(reference) = reference {
            let record = object([("kind", s("r")), ("sessionId", s(&ctx.session_id)), ("thread", s(&thread)), ("ref", s(&reference))]);
            let n = self.state.lock().await.add_button(record);
            rows.push(vec![button(t(lang, "tg.source_button"), &format!("r:{n}"))]);
        }
        let raw = match answer.get("raw").as_str() {
            Some(raw) => raw.to_utf8_lossy(),
            None => [answer.get("headline"), answer.get("explain")].into_iter().filter(|v| v.truthy()).map(string_or_empty).collect::<Vec<_>>().join("\n\n"),
        };
        let parts = Parts { reply_to: ctx.reply_to, buttons: Some(rows), session_id: Some(&ctx.session_id), thread: &thread, epoch: Some(ctx.epoch) };
        self.send_parts(answer_messages_in(&raw, MAX_DEFAULT, lang), parts).await;
        self.save().await;
    }

    /// `q` 버튼. 답의 "더 자세히" 를 쓰게 하고 그 부분만 새 메시지로 보낸다(ADR 0154).
    pub(super) async fn send_details(&self, session_id: &str, thread: &str, record_id: &str, reply_to: Option<i64>) {
        let (epoch, lang) = (self.epoch(), self.lang());
        let (Some(app), Some(owner)) = (self.app(), self.owner()) else { return };
        self.send("sendChatAction", object([("chat_id", JsValue::Number(owner as f64)), ("action", s("typing"))])).await;
        let input = object([("profileId", s(&self.profile_id())), ("recordId", s(record_id))]);
        let done = match app.ask.open_detail(&input).await {
            Ok(Opened::Job(job)) => tokio::select! {
                done = job.done() => done,
                () = self.stop.wait() => return,
            },
            Ok(Opened::Answer(answer)) => Ok(answer),
            Ok(Opened::Error(e)) | Err(e) => Err(e),
        };
        if epoch != self.epoch() {
            return;
        }
        match done {
            Ok(answer) => {
                let details: Vec<String> = answer.get("details").as_array().into_iter().flatten().map(string_or_empty).collect();
                let raw = format!("{}\n\n{}", t(lang, "tg.detail"), details.join("\n\n"));
                self.send_parts(answer_messages_in(&raw, MAX_DEFAULT, lang), Parts { reply_to, buttons: None, session_id: Some(session_id), thread, epoch: Some(epoch) }).await;
                self.save().await;
            }
            Err(e) => {
                self.send_text(&t_with(lang, "tg.explain_failed", &[("error", e.message_in(lang))]), JsValue::Undefined).await;
            }
        }
    }

    /// 조각마다 한 메시지. 사이에 간격을 둔다. 마지막 조각에만 버튼을 붙인다.
    pub(super) async fn send_parts(&self, parts: Vec<String>, options: Parts<'_>) {
        let total = parts.len();
        for (i, part) in parts.into_iter().enumerate() {
            if i > 0 {
                self.sleep(self.timing.chunk_gap).await;
            }
            if self.stopped() || options.epoch.is_some_and(|bound| bound != self.epoch()) {
                return;
            }
            let Some(owner) = self.owner() else { return };
            let mut params = JsObject::new();
            params.set("chat_id", JsValue::Number(owner as f64));
            params.set("text", s(&part));
            params.set("parse_mode", s("HTML"));
            params.set("link_preview_options", object([("is_disabled", JsValue::Bool(true))]));
            if let Some(reply_to) = options.reply_to {
                params.set("reply_parameters", object([("message_id", JsValue::Number(reply_to as f64)), ("allow_sending_without_reply", JsValue::Bool(true))]));
            }
            if let Some(rows) = options.buttons.as_ref().filter(|_| i + 1 == total) {
                params.spread(&keyboard(rows.clone()));
            }
            let sent = self.send("sendMessage", JsValue::Object(params)).await;
            if let (Some(sent), Some(session_id)) = (sent, options.session_id)
                && let Some(message_id) = safe_int(sent.get("message_id"))
            {
                self.state.lock().await.remember(message_id, session_id, options.thread);
            }
        }
    }

    // 멈추기와 바로잡기 -----------------------------------------------------
    pub(super) async fn cancel_job(&self, request_id: &str) {
        let Some(app) = self.app() else { return };
        let input = object([("profileId", s(&self.profile_id())), ("requestId", s(request_id))]);
        if let Err(e) = app.ask.cancel(&input).await {
            self.log_error("중단하지 못했어요", &e.message);
        }
    }

    /// 지금 설명을 멈춘다. 멈출 설명이 없으면 거짓.
    pub(super) async fn stop_current(&self) -> bool {
        let active = lock(&self.run).active.clone();
        let Some(active) = active else { return false };
        active.cancel_requested.store(true, Ordering::SeqCst);
        if active.opened.load(Ordering::SeqCst) {
            self.cancel_job(&active.request_id).await;
        }
        true
    }

    pub(super) async fn steer_current(&self, message: &str) {
        let active = lock(&self.run).active.clone();
        let Some(active) = active else {
            self.send_text(t(self.lang(), "tg.no_active"), JsValue::Undefined).await;
            return;
        };
        if message.is_empty() {
            self.send_text(t(self.lang(), "tg.steer_empty"), JsValue::Undefined).await;
            return;
        }
        let Some(app) = self.app() else { return };
        let input = object([("profileId", s(&self.profile_id())), ("requestId", s(&active.request_id)), ("message", s(message))]);
        let lang = self.lang();
        match app.ask.steer(&input).await {
            Ok(()) => self.send_text(t(lang, "tg.steer_sent"), JsValue::Undefined).await,
            Err(e) => self.send_text(&t_with(lang, "tg.steer_failed", &[("error", e.message_in(lang))]), JsValue::Undefined).await,
        };
    }

    // 원문 ------------------------------------------------------------------
    /// `r` 버튼. 답이 인용한 근거의 원문을 불러 보낸다.
    pub(super) async fn show_source(&self, session_id: &str, reference: &str, reply_to: Option<i64>) {
        let Some(app) = self.app() else { return };
        let result = crate::routes::evidence(&app, session_id, reference, &s(&self.profile_id())).await;
        let result = match result {
            Ok(result) => result,
            Err(e) => {
                let lang = self.lang();
                self.send_text(&t_with(lang, "tg.source_failed", &[("error", e.message_in(lang))]), JsValue::Undefined).await;
                return;
            }
        };
        let text = string_or_empty(result.get("selected").get("text"));
        if text.trim().is_empty() {
            self.send_text(t(self.lang(), "tg.source_missing"), JsValue::Undefined).await;
            return;
        }
        self.send_parts(source_text(&text, MAX_DEFAULT), Parts { reply_to, buttons: None, session_id: None, thread: "", epoch: None }).await;
    }

    /// 설명 방식 고르기. 고른 방식은 이후 모든 질문에 쓰고, 지금 고른 것에 표시를 붙인다.
    pub(super) async fn show_styles(&self) {
        let lang = self.lang();
        let current = self.state.lock().await.style();
        let mut choices: Vec<Option<&'static str>> = vec![None];
        choices.extend(EXPLAIN_ACTIONS.iter().map(|a| Some(a.name[1])));
        let mut row = Vec::new();
        for id in choices {
            let record = object([("kind", s("y")), ("style", id.map_or(JsValue::Null, s))]);
            let n = self.state.lock().await.add_button(record);
            let label = style_label(id, lang);
            let text = if current.as_deref() == id { format!("✓ {label}") } else { label.to_string() };
            row.push(button(&text, &format!("y:{n}")));
        }
        let mut lines = vec![t(lang, "tg.style.pick").to_string()];
        lines.extend(EXPLAIN_ACTIONS.iter().map(|a| format!("{}: {}", style_label(Some(a.name[1]), lang), t(lang, &format!("action.{}", a.name[1])))));
        lines.push(t(lang, "tg.style.default_note").to_string());
        lines.push(t_with(lang, "tg.style.now", &[("name", &self.style_name().await)]));
        self.send_text(&lines.join("\n"), keyboard(vec![row])).await;
        self.save().await;
    }
}

/// 설명 방식의 짧은 이름(`EXPLAIN_ACTIONS` 의 영문 이름, 없으면 기본).
fn style_label(id: Option<&str>, lang: Lang) -> &'static str {
    t(
        lang,
        match id {
            Some("simple") => "tg.style.simple",
            Some("quick") => "tg.style.quick",
            Some("context") => "tg.style.context",
            _ => "tg.style.default",
        },
    )
}

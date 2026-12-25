//! 서버 데이터 흐름과 세션 클라이언트 변화 처리 (0.x `app/terminal-ui.mjs` 550~637, 1007~1047, 1257~1468, 1608~1645행).
//! 서버 호출은 작업으로 띄우고 결과를 `Msg` 로 받는다. 세대 번호(`history_generation`, `session_generation`)로 늦게 온 결과를 버린다.
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use docent_core::conversations::{FOCUS_MAX, excerpt16};
use docent_core::i18n::{Lang, tn};
use docent_core::js::{JsStr, JsValue, to_js_string};

use super::util::{clip_line, language_of, number_of, reason, text_of, truthy_text};
use super::view::{answer_key, category, profile_name};
use super::{AskView, Draft, Evidence, Models, Msg, Panel, PickerKind, Purpose, Ui, Wiki};
use crate::session_client::{AutoInput, Change, Focus, JobRef, JobState, LiveStatus};
use crate::text::terminal_safe_text;
use crate::width::graphemes;
use crate::{language, tr, trf};

fn js_str(value: &JsValue) -> JsStr {
    match value {
        JsValue::Undefined | JsValue::Null => JsStr::default(),
        JsValue::String(s) => s.clone(),
        other => to_js_string(other),
    }
}

/// `{label, text}` 값을 질문 대상으로. 없는 값이면 None.
pub(super) fn focus_from(value: &JsValue) -> Option<Focus> {
    value.truthy().then(|| Focus { label: js_str(value.get("label")), text: js_str(value.get("text")) })
}

fn array_or_empty(value: &JsValue) -> Vec<JsValue> {
    value.as_array().cloned().unwrap_or_default()
}

fn wiki_of(data: &JsValue) -> Wiki {
    Wiki { loading: false, entries: array_or_empty(data.get("entries")), pending: number_of(data.get("pending")).map_or(0, |n| n.max(0.0) as usize), error: None }
}

impl Ui {
    // --- 서버 값 불러오기 ---
    pub(super) fn load_models(&mut self) {
        if self.models.is_some() {
            return;
        }
        self.models = Some(Models { loading: true, ..Models::default() });
        self.spawn(|api| async move { Msg::Models(api.models().await.map_err(|e| reason(&e))) });
    }

    pub(super) fn refresh_server_version(&self) {
        self.spawn(|api| async move { Msg::Health(api.health().await.map_err(|e| reason(&e)), true) });
    }

    /// 서버 언어만 다시 본다(질문을 보낼 때). 다르면 `apply_language` 가 화면 글과 기록 목록을 맞춘다.
    pub(super) fn check_language(&self) {
        self.spawn(|api| async move { Msg::Health(api.health().await.map_err(|e| reason(&e)), false) });
    }

    /// `$` 설정의 언어 항목. 서버에 저장하면(웹, 텔레그램, 설명이 함께 바뀐다) 이 화면도 바로 바꾼다.
    pub(super) fn set_language(&mut self, lang: Lang) {
        if lang == language() {
            return;
        }
        self.spawn(move |api| async move { Msg::Language(api.set_language(lang.tag()).await.map(|_| lang).map_err(|e| reason(&e))) });
    }

    /// 화면 언어를 서버 언어로 맞춘다. 바뀌었으면 들고 있는 기록을 다시 받아 옛 언어의 화면 이름(`display`)을 남기지 않는다.
    fn apply_language(&mut self, lang: Lang) {
        if crate::set_language(lang) {
            self.reload_history(None);
            self.refresh_card_titles();
            self.schedule_render();
        }
    }

    /// 열린 세션의 문답과 즐겨찾기를 다시 불러온다. `settle` 은 끝난 설명의 요청 번호(받은 설명을 보여 주다가 저장본으로 바꾼다).
    pub(super) fn reload_history(&mut self, settle: Option<String>) {
        if self.session.is_none() {
            return;
        }
        self.history_generation += 1;
        let (generation, id, profile) = (self.history_generation, self.session_id(), self.selected_profile_id());
        self.spawn(move |api| async move {
            let (rows, favorites) = tokio::join!(api.history(&id, &profile), api.favorites(&id, &profile));
            Msg::History { generation, rows: rows.map_err(|e| reason(&e)), favorites: favorites.ok(), settle }
        });
    }

    pub(super) fn refresh_sessions(&self) {
        self.spawn(|api| async move { Msg::Sessions(api.sessions().await.map_err(|e| reason(&e))) });
    }

    // --- 대화, 세션, 프로필 고르기 ---
    pub(super) fn switch_thread(&mut self, option: &JsValue) {
        self.focus = focus_from(option.get("focus"));
        self.thread = truthy_text(option.get("thread")).unwrap_or_default();
        self.selected_answer = None;
        self.picker = None;
        self.body_scroll = 0;
        self.follow_selection = false;
        self.follow_bottom = true;
        self.schedule_render();
    }

    /// 저장된 답은 읽기 보기다: 그 대화 안에서 원래 기록을 고른다. 요청은 보내지 않는다.
    pub(super) fn open_selected_answer(&mut self, row: &JsValue) {
        self.selected_answer = Some((text_of(row.get("ts")), text_of(row.get("question"))));
        self.picker = None;
        self.body_scroll = 0;
        self.follow_selection = true;
        self.follow_bottom = false;
        self.schedule_render();
    }

    /// 세션을 연다. 고른 직후에는 대화 선택창이 이어서 열린다(`pick`). 프로필만 바꿀 때는 같은 세션 전체 대화에 머문다.
    pub(super) fn switch_session(&mut self, session: JsValue, pick: bool) {
        self.session = Some(session);
        self.cards.clear();
        self.card_keys.clear();
        self.history = Rc::new(Vec::new());
        self.favorites = None;
        self.focus = None;
        self.thread.clear();
        self.selected_answer = None;
        self.panel = None;
        self.evidence = None;
        self.settling = None;
        self.purpose = Purpose::Ask;
        self.live_notice.clear();
        self.notice = tr("tui.notice.loading_history").to_string();
        self.notice_kind = super::NoticeKind::Info;
        self.history_generation += 1;
        self.session_generation += 1;
        let (session_generation, history_generation) = (self.session_generation, self.history_generation);
        let (id, profile) = (self.session_id(), self.selected_profile_id());
        // 이전 세션의 설명 스트림은 놓는다(서버 작업은 계속). 돌아오면 `rejoin` 으로 다시 붙는다.
        self.client.open(&profile, &id);
        self.sync_active(false);
        self.refresh_card_titles();
        self.session_model = None;
        {
            let id = id.clone();
            self.spawn(move |api| async move {
                let info = api.session_model(&id).await.unwrap_or(JsValue::Undefined);
                Msg::SessionModel { generation: session_generation, info }
            });
        }
        if pick {
            self.open_picker(PickerKind::Conversations, true);
        } else {
            self.picker = None;
        }
        self.body_scroll = 0;
        self.follow_selection = false;
        self.follow_bottom = true;
        self.spawn(move |api| async move {
            let (rows, favorites) = tokio::join!(api.history(&id, &profile), api.favorites(&id, &profile));
            Msg::SessionLoaded { session_generation, history_generation, rows: rows.map_err(|e| reason(&e)), favorites: favorites.ok() }
        });
        self.schedule_render();
    }

    pub(super) fn choose_profile(&mut self, profile: JsValue) {
        self.profile = profile.clone();
        self.focus = None;
        self.thread.clear();
        self.history = Rc::new(Vec::new());
        self.favorites = None;
        self.cards.clear();
        self.card_keys.clear();
        self.selected_answer = None;
        self.panel = None;
        self.evidence = None;
        self.wiki = None;
        self.inform(&trf("tui.notice.profile_changed", &[("name", &profile_name(&profile))]));
        match self.session.clone() {
            Some(session) => self.switch_session(session, false),
            None => {
                self.client.close();
                self.sync_active(false);
                self.open_picker(PickerKind::Sessions, false);
            }
        }
    }

    /// 즐겨찾기 켜고 끄기(웹과 같은 `/api/favorites`). 먼저 화면에 반영하고 저장이 실패하면 되돌린다.
    pub(super) fn toggle_favorite(&mut self, thread: String, focus: Option<Focus>) {
        if self.session.is_none() {
            self.inform(tr("tui.notice.pick_session"));
            return;
        }
        let (session_id, profile) = (self.session_id(), self.selected_profile_id());
        let Some(before) = self.favorites.clone() else {
            self.fail_notice(tr("tui.notice.favorites_not_loaded"));
            return;
        };
        let on = !before.iter().any(|entry| text_of(entry.get("thread")) == thread);
        self.favorites = Some(if on { before.iter().cloned().chain([JsValue::object([("thread", JsValue::str(&thread))])]).collect() } else { before.iter().filter(|entry| text_of(entry.get("thread")) != thread).cloned().collect() });
        self.schedule_render();
        let payload = focus.map(|focus| JsValue::object([("label", JsValue::String(focus.label.slice(0, Some(200)))), ("text", JsValue::String(excerpt16(&focus.text, FOCUS_MAX as i64)))]));
        self.spawn(move |api| async move {
            let result = match api.set_favorite(&session_id, &profile, on, payload.as_ref()).await {
                Ok(_) => Ok(api.favorites(&session_id, &profile).await.ok()),
                Err(error) => Err(reason(&error)),
            };
            Msg::Favorite { session_id, before, on, result }
        });
    }

    pub(super) fn patch_profile(&mut self, patch: JsValue, message: String) {
        let id = self.selected_profile_id();
        self.spawn(move |api| async move { Msg::ProfilePatched { result: api.update_profile(&id, &patch).await.map_err(|e| reason(&e)), message } });
    }

    // --- 복습, 근거, 자세히 ---
    pub(super) fn open_review(&mut self) {
        self.panel = None;
        self.wiki = Some(Wiki { loading: true, ..Wiki::default() });
        self.open_picker(PickerKind::Review, false);
        let profile = self.selected_profile_id();
        self.spawn(move |api| async move { Msg::Wiki(api.wiki(&profile).await.map_err(|e| reason(&e))) });
    }

    pub(super) fn extract_wiki(&mut self) {
        self.wiki = Some(Wiki { loading: true, ..self.wiki.clone().unwrap_or_default() });
        self.schedule_render();
        let profile = self.selected_profile_id();
        self.spawn(move |api| async move {
            let result = match api.wiki_extract(&profile).await {
                Ok(_) => api.wiki(&profile).await,
                Err(error) => Err(error),
            };
            Msg::WikiExtracted(result.map_err(|e| reason(&e)))
        });
    }

    pub(super) fn show_glossary_entry(&mut self, entry: JsValue) {
        self.panel = Some(Panel::Term(entry));
        self.picker = None;
        self.body_scroll = 0;
        self.follow_selection = true;
        self.schedule_render();
    }

    pub(super) fn open_evidence_picker(&mut self) {
        if !self.need_session() {
            return;
        }
        if self.pick_items(PickerKind::Evidence).select.is_empty() {
            self.inform(tr("tui.picker.evidence.empty"));
            return;
        }
        self.panel = None;
        self.evidence = None;
        self.open_picker(PickerKind::Evidence, false);
    }

    pub(super) fn load_evidence(&mut self, citation: JsValue) {
        self.picker = None;
        self.evidence = Some(Evidence { loading: true, citation: citation.clone(), result: None, error: None });
        self.body_scroll = 0;
        self.schedule_render();
        let profile = self.selected_profile_id();
        self.spawn(move |api| async move {
            let result = api.evidence(&text_of(citation.get("sessionId")), &text_of(citation.get("id")), &profile).await.map_err(|e| reason(&e));
            Msg::Evidence { citation, result }
        });
    }

    pub(super) fn toggle_details(&mut self) {
        let Some(row) = self.current_answer_row().cloned() else {
            self.inform(tr("tui.notice.no_details"));
            return;
        };
        let key = answer_key(&row);
        if row.get("answer").get("details").as_array().is_none_or(Vec::is_empty) {
            let Some(record_id) = truthy_text(row.get("answer").get("recordId")) else {
                self.inform(tr("tui.notice.no_details"));
                return;
            };
            self.inform(tr("tui.notice.writing_details"));
            let profile = self.selected_profile_id();
            self.spawn(move |api| async move { Msg::Detail { key, result: api.ask_detail(&profile, &record_id).await.map_err(|e| reason(&e)) } });
            return;
        }
        if !self.expanded_answers.remove(&key) {
            self.expanded_answers.insert(key);
        }
        self.selected_answer = Some((text_of(row.get("ts")), text_of(row.get("question"))));
        self.follow_selection = true;
        self.schedule_render();
    }

    // --- 업데이트 ---
    /// `/업데이트`: 서버가 새 버전을 받아 설치하고 다시 켜지면, 이 터미널도 새 버전으로 다시 연다.
    pub(super) fn run_update(&mut self) {
        self.inform(tr("tui.update.checking"));
        let server_version = self.server_version.clone();
        let say = |tx: &tokio::sync::mpsc::UnboundedSender<Msg>, text: String, kind: super::NoticeKind| tx.send(Msg::Notice(text, kind)).is_ok();
        let tx = self.tx.clone();
        let api = self.api.clone();
        tokio::spawn(async move {
            use super::NoticeKind::{Error, Info, Success};
            let info = match api.update_info(true).await {
                Ok(info) => info,
                Err(error) => {
                    say(&tx, trf("tui.update.check_failed", &[("error", &reason(&error))]), Error);
                    return;
                }
            };
            if !info.get("available").truthy() {
                match server_version.filter(|version| version != super::CLIENT_VERSION) {
                    Some(version) => {
                        say(&tx, trf("tui.update.server_newer", &[("version", &version)]), Info);
                        let _ = tx.send(Msg::Restart);
                    }
                    None => {
                        say(&tx, trf("tui.update.latest", &[("version", &text_of(info.get("current")))]), Success);
                    }
                }
                return;
            }
            if !info.get("canInstall").truthy() {
                let why = truthy_text(info.get("reason")).unwrap_or_else(|| tr("tui.update.unknown_reason").to_string());
                say(&tx, trf("tui.update.cannot_install", &[("version", &text_of(info.get("latest"))), ("reason", &why)]), Error);
                return;
            }
            if !say(&tx, trf("tui.update.installing", &[("version", &text_of(info.get("latest")))]), Info) {
                return;
            }
            let result = match api.update_apply().await {
                Ok(result) => result,
                Err(error) => {
                    say(&tx, trf("tui.update.failed", &[("error", &reason(&error))]), Error);
                    return;
                }
            };
            if !result.get("updated").truthy() {
                say(&tx, trf("tui.update.latest", &[("version", &text_of(result.get("current")))]), Success);
                return;
            }
            let target = text_of(result.get("to"));
            if !say(&tx, trf("tui.update.installed", &[("version", &target)]), Info) {
                return;
            }
            for _ in 0..300 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if tx.is_closed() {
                    return;
                }
                if api.health().await.is_ok_and(|health| text_of(health.get("version")) == target) {
                    let _ = tx.send(Msg::Restart);
                    return;
                }
            }
            let text = tr(if text_of(result.get("restart")) == "supervisor" { "tui.update.supervisor" } else { "tui.update.not_back" });
            say(&tx, text.to_string(), Error);
        });
    }

    // --- 실시간 사건과 세션 클라이언트 변화 ---
    /// 서버가 질문 대상과 스레드를 붙인 사건 카드만 받는다. 클라이언트는 스레드를 계산하지 않는다.
    fn add_card(&mut self, event: &JsValue) -> Option<JsValue> {
        let kind = text_of(event.get("kind"));
        let sub = text_of(event.get("sub"));
        let usable = |value: &JsValue| value.as_str().is_some_and(|s| !docent_core::js::trim(&s.to_utf8_lossy()).is_empty());
        if !["question", "assistant", "alert"].contains(&kind.as_str()) || category(&sub).is_none() || !usable(event.get("text")) {
            return None;
        }
        let (thread, focus) = (event.get("thread"), event.get("focus"));
        if !usable(thread) || !usable(focus.get("text")) {
            return None;
        }
        let key = text_of(thread);
        if !self.card_keys.insert(key.clone()) {
            return None;
        }
        let mut card = docent_core::js::JsObject::new();
        card.spread(event);
        let label = truthy_text(focus.get("label")).unwrap_or_else(|| category(&sub).unwrap_or_default().to_string());
        card.set("focus", JsValue::object([("label", JsValue::str(&label)), ("text", focus.get("text").clone())]));
        card.set("thread", thread.clone());
        card.set("key", JsValue::str(&key));
        let card = JsValue::Object(card);
        let kept = self.selected_conversation_thread();
        self.cards.push(card.clone());
        if self.cards.len() > 200 {
            let removed = self.cards.remove(0);
            self.card_keys.remove(&text_of(removed.get("key")));
        }
        self.restore_conversation_selection(kept);
        self.refresh_card_titles();
        Some(card)
    }

    fn handle_event(&mut self, event: &JsValue) {
        if !self.running || !matches!(event, JsValue::Object(_)) {
            return;
        }
        match text_of(event.get("kind")).as_str() {
            "warn" => {
                self.live_notice = terminal_safe_text(&truthy_text(event.get("text")).unwrap_or_else(|| tr("tui.live.unchecked").to_string()));
                self.schedule_render();
                return;
            }
            "record" => {
                self.reload_history(None);
                return;
            }
            _ => {}
        }
        let Some(card) = self.add_card(event) else { return };
        // 서버가 미리 설명을 붙인 새 카드는 같은 requestId 로 작업에 붙어 진행 상태와 끝을 안다(웹과 같다).
        let ask = card.get("ask");
        if ask.truthy() && !self.history.iter().any(|row| text_of(row.get("thread")) == text_of(card.get("thread"))) {
            let input = AutoInput {
                request_id: text_of(ask.get("requestId")),
                question: text_of(ask.get("question")),
                display: truthy_text(ask.get("display")),
                difficulty: Some(truthy_text(ask.get("difficulty")).unwrap_or_else(|| "EASY".to_string())),
                focus: focus_from(card.get("focus")),
                thread: text_of(card.get("thread")),
            };
            self.client.attach_auto(input);
        }
        self.schedule_render();
    }

    /// 세션 클라이언트의 변화를 화면에 옮긴다. 미리 설명과 다른 화면이 보낸 질문은 그리지 않는다(답은 record 사건으로 다시 불러온다).
    pub(super) fn on_change(&mut self, change: Change) {
        if !self.running {
            return;
        }
        match change {
            Change::Live { event } => self.handle_event(&event),
            Change::LiveStatus { status: LiveStatus::Open, .. } => {
                if self.live_connection {
                    self.live_notice.clear();
                    self.live_connection = false;
                    self.schedule_render();
                }
                self.refresh_server_version();
            }
            Change::LiveStatus { status, error } => {
                self.live_connection = true;
                self.live_notice = if status == LiveStatus::Closed { tr("tui.live.closed").to_string() } else { trf("tui.live.failed", &[("error", &terminal_safe_text(&error.unwrap_or_default()))]) };
                self.schedule_render();
            }
            Change::End { job, outcome } => {
                self.sync_active(false);
                // 세션이나 프로필을 바꾼 뒤 늦게 닿은 끝 소식은 지금 대화와 무관하다. 그리지도 상태에 넣지도 않는다.
                if job.session_id != self.session_id() || job.profile_id != self.selected_profile_id() {
                    self.schedule_render();
                    return;
                }
                let state = job.state();
                if job.auto {
                    self.auto_states.insert(job.request_id.clone(), (state.stage.clone(), true));
                }
                self.finish_ask(job, state, &outcome);
            }
            Change::Queue { dropped, restored } => {
                self.sync_active(false);
                self.refresh_card_titles();
                if dropped.is_empty() {
                    self.schedule_render();
                    return;
                }
                // 세션과 프로필을 바꾸면 대기 질문은 보내지 않고 원래 대화의 빈 입력창으로만 돌아간다. 돌려놓지 못한 질문은 알린다.
                let lost: Vec<&JobRef> = dropped.iter().filter(|job| !restored.iter().any(|r| Arc::ptr_eq(r, job))).collect();
                let back = if restored.is_empty() { String::new() } else { format!("{} ", tn(language(), "tui.queue.restored", restored.len() as u64, &[])) };
                if lost.is_empty() {
                    self.inform(back.trim());
                } else {
                    let list = lost.iter().map(|job| clip_line(&job.question, 40)).collect::<Vec<_>>().join(", ");
                    self.fail_notice(&format!("{back}{}", tn(language(), "tui.queue.lost", lost.len() as u64, &[("list", &list)])));
                }
            }
            Change::Job { job, event, error } => {
                let is_active = self.active.as_ref().is_some_and(|ask| Arc::ptr_eq(&ask.job, &job));
                self.sync_active(is_active);
                if job.auto {
                    let state = job.state();
                    self.auto_states.insert(job.request_id.clone(), (state.stage, state.outcome.is_some()));
                    if self.picker.as_ref().is_some_and(|p| p.kind == PickerKind::Conversations) {
                        self.schedule_render();
                    }
                    return;
                }
                let detached = if is_active { self.active.as_ref().is_some_and(|ask| ask.st.detached) } else { job.state().detached };
                if detached {
                    return;
                }
                if let Some(message) = error {
                    self.fail_notice(&trf("tui.notice.ask_failed", &[("message", &message)]));
                }
                if event.is_none() {
                    self.follow_selection = false;
                    self.follow_bottom = true;
                }
                self.schedule_render();
            }
        }
    }

    fn finish_ask(&mut self, job: JobRef, state: JobState, outcome: &JsValue) {
        let kind = text_of(outcome.get("type"));
        if job.auto {
            if kind == "answer" {
                self.reload_history(None);
            }
            self.schedule_render();
            return;
        }
        if !state.detached {
            if kind == "answer" {
                // 저장된 대화를 다시 불러올 때까지 받은 설명을 그대로 보여 준다. 그 사이 다음 대기 질문이 시작될 수 있다.
                let request_id = job.request_id.clone();
                self.settling = Some(AskView { job, st: state });
                self.inform(tr("tui.notice.answer_done_loading"));
                self.reload_history(Some(request_id));
                return;
            } else if kind == "cancelled" {
                self.restore_cancelled_question(&job, outcome.get("restored").truthy());
            } else {
                let why = truthy_text(outcome.get("error")).unwrap_or_else(|| tr("tui.notice.server_error").to_string());
                self.fail_notice(&trf("tui.notice.answer_failed", &[("reason", &why)]));
            }
        }
        self.after_ask();
    }

    /// 진행 중인 설명이 없으면 바로잡기 모드를 푼다.
    fn after_ask(&mut self) {
        if self.active.is_none() && self.purpose == Purpose::Steer {
            self.purpose = Purpose::Ask;
        }
        self.schedule_render();
    }

    // --- 서버 호출 결과 ---
    pub(super) fn on_msg(&mut self, msg: Msg) {
        if !self.running {
            return;
        }
        match msg {
            Msg::Models(result) => {
                self.models = Some(match result {
                    Ok(catalog) => Models { loading: false, list: array_or_empty(catalog.get("models")), error: None },
                    Err(error) => Models { loading: false, list: Vec::new(), error: Some(terminal_safe_text(&error)) },
                });
                self.schedule_render();
            }
            Msg::SessionModel { generation, info } => {
                if generation == self.session_generation && !matches!(info, JsValue::Undefined) {
                    self.session_model = Some(info);
                    self.schedule_render();
                }
            }
            Msg::History { generation, rows, favorites, settle } => {
                if generation == self.history_generation {
                    self.favorites = favorites.as_ref().and_then(JsValue::as_array).cloned();
                    match rows {
                        Ok(rows) => {
                            let kept = self.selected_conversation_thread();
                            self.history = Rc::new(array_or_empty(&rows));
                            self.restore_conversation_selection(kept);
                            self.after_history_loaded();
                        }
                        Err(error) => self.fail_notice(&trf("tui.notice.history_failed", &[("error", &error)])),
                    }
                }
                if let Some(request_id) = settle {
                    if self.settling.as_ref().is_some_and(|ask| ask.job.request_id == request_id) {
                        self.settling = None;
                    }
                    self.succeed(tr("tui.notice.answer_done"));
                    self.after_ask();
                }
            }
            Msg::SessionLoaded { session_generation, history_generation, rows, favorites } => {
                if history_generation == self.history_generation {
                    self.favorites = favorites.as_ref().and_then(JsValue::as_array).cloned();
                }
                if session_generation != self.session_generation {
                    return;
                }
                match rows {
                    Ok(rows) => {
                        let kept = self.selected_conversation_thread();
                        self.history = Rc::new(array_or_empty(&rows));
                        self.restore_conversation_selection(kept);
                        if self.notice == tr("tui.notice.loading_history") {
                            self.notice.clear();
                        }
                        self.refresh_card_titles();
                        self.schedule_render();
                    }
                    Err(error) => self.fail_notice(&trf("tui.notice.history_failed", &[("error", &error)])),
                }
                self.client.follow();
                let before = self.client.active();
                let client = self.client.clone();
                self.spawn(move |_| async move {
                    let result = client.rejoin().await.map_err(|e| reason(&e));
                    Msg::Rejoin { generation: session_generation, before, result }
                });
            }
            Msg::Rejoin { generation, before, result } => {
                self.sync_active(true);
                match result {
                    Err(error) => {
                        if generation == self.session_generation {
                            self.fail_notice(&trf("tui.notice.rejoin_failed", &[("error", &error)]));
                        }
                    }
                    Ok(()) => {
                        let job = self.client.active();
                        let changed = match (&job, &before) {
                            (Some(job), Some(before)) => !Arc::ptr_eq(job, before),
                            (Some(_), None) => true,
                            _ => false,
                        };
                        if generation != self.session_generation || !changed {
                            return;
                        }
                        let job = job.expect("바뀐 작업이 있다");
                        self.thread = job.thread.clone();
                        self.focus = job.focus.clone();
                        self.selected_answer = None;
                        self.inform(tr("tui.notice.rejoined"));
                    }
                }
            }
            Msg::Sessions(result) => match result {
                Ok(list) => {
                    if let Some(list) = list.as_array() {
                        self.sessions = list.clone();
                        let count = self.listed_sessions().len();
                        self.inform(&tn(language(), "tui.notice.sessions_reloaded", count as u64, &[]));
                    }
                }
                Err(error) => self.fail_notice(&trf("tui.notice.sessions_failed", &[("error", &error)])),
            },
            Msg::Favorite { session_id, before, on, result } => {
                let same = self.session.is_some() && self.session_id() == session_id;
                match result {
                    Ok(list) => {
                        if same {
                            self.favorites = list.as_ref().and_then(JsValue::as_array).cloned();
                        }
                        self.succeed(tr(if on { "tui.notice.favorite_added" } else { "tui.notice.favorite_removed" }));
                    }
                    Err(error) => {
                        if same {
                            self.favorites = Some(before);
                        }
                        self.fail_notice(&trf("tui.notice.favorite_failed", &[("error", &error)]));
                    }
                }
            }
            Msg::ProfilePatched { result, message } => match result {
                Ok(updated) => {
                    let id = text_of(updated.get("id"));
                    for entry in &mut self.profiles {
                        if text_of(entry.get("id")) == id {
                            *entry = updated.clone();
                        }
                    }
                    if self.selected_profile_id() == id {
                        self.profile = updated;
                    }
                    self.succeed(&message);
                    // 자기 설정을 바꾼 뒤에도 서버 언어를 본다(ADR 0095 1절).
                    self.check_language();
                }
                Err(error) => self.fail_notice(&trf("tui.notice.settings_failed", &[("error", &error)])),
            },
            Msg::Wiki(result) => match result {
                Ok(data) => {
                    self.wiki = Some(if matches!(data, JsValue::Object(_)) { wiki_of(&data) } else { Wiki::default() });
                    self.schedule_render();
                }
                Err(error) => {
                    self.wiki = Some(Wiki { error: Some(error.clone()), ..Wiki::default() });
                    self.fail_notice(&trf("tui.notice.wiki_failed", &[("error", &error)]));
                }
            },
            Msg::WikiExtracted(result) => {
                match result {
                    Ok(data) => {
                        self.wiki = Some(wiki_of(&data));
                        self.succeed(tr("tui.notice.wiki_updated"));
                    }
                    Err(error) => {
                        self.wiki = Some(Wiki { loading: false, error: Some(error.clone()), ..self.wiki.clone().unwrap_or_default() });
                        self.fail_notice(&trf("tui.notice.wiki_extract_failed", &[("error", &error)]));
                    }
                }
                self.schedule_render();
            }
            Msg::Evidence { citation, result } => {
                self.evidence = Some(match result {
                    Ok(result) => Evidence { loading: false, citation, result: Some(result), error: None },
                    Err(error) => Evidence { loading: false, citation, result: None, error: Some(error) },
                });
                self.schedule_render();
            }
            Msg::Detail { key, result } => {
                let result = result.and_then(|line| if line.get("answer").truthy() { Ok(line.get("answer").clone()) } else { Err(text_of(line.get("error"))) });
                match result {
                    Ok(answer) => {
                        if let Some(row) = std::rc::Rc::make_mut(&mut self.history).iter_mut().find(|row| answer_key(row) == key) {
                            if let Some(row) = row.as_object_mut() {
                                row.set("answer", answer);
                            }
                            self.expanded_answers.insert(key);
                        }
                        if self.notice == tr("tui.notice.writing_details") {
                            self.notice.clear();
                        }
                        self.follow_selection = true;
                        self.schedule_render();
                    }
                    Err(error) => self.fail_notice(&trf("tui.notice.details_failed", &[("error", &error)])),
                }
            }
            Msg::Steer { key, message, result } => match result {
                Ok(_) => self.inform(tr("tui.notice.steer_sent")),
                Err(error) => {
                    let cursor = graphemes(&message).len();
                    self.set_draft(&key, Draft { text: message, cursor, preferred: None });
                    self.fail_notice(&trf("tui.notice.steer_failed", &[("error", &error)]));
                }
            },
            Msg::Stop(result) => match result {
                Ok(Some(false)) => self.fail_notice(tr("tui.notice.stop_not_found")),
                Ok(_) => {}
                Err(error) => self.fail_notice(&trf("tui.notice.stop_failed", &[("error", &error)])),
            },
            Msg::Health(result, announce) => {
                let Ok(health) = result else { return self.sync_active(false) };
                if let Some(lang) = language_of(&health) {
                    self.apply_language(lang);
                }
                if let Some(version) = health.get("version").as_str().map(JsStr::to_utf8_lossy) {
                    self.server_version = Some(version.clone());
                    if announce && version != super::CLIENT_VERSION {
                        self.inform(&trf("tui.notice.version_differs", &[("server", &version), ("client", super::CLIENT_VERSION)]));
                    }
                }
            }
            Msg::Language(result) => match result {
                Ok(lang) => {
                    self.apply_language(lang);
                    self.succeed(tr("tui.notice.language_changed"));
                }
                Err(error) => self.fail_notice(&trf("tui.notice.settings_failed", &[("error", &error)])),
            },
            Msg::Notice(text, kind) => self.set_notice(&text, kind),
            Msg::Restart => self.request_restart(),
        }
        self.sync_active(false);
    }

    fn after_history_loaded(&mut self) {
        if self.selected_answer.is_some() && !self.history.iter().any(|row| self.is_answer_selected(row)) {
            self.selected_answer = None;
        }
        if let Some(picker) = self.picker.as_mut().filter(|p| p.kind == PickerKind::Answers) {
            picker.start = 0;
        }
        self.refresh_card_titles();
        self.schedule_render();
    }
}

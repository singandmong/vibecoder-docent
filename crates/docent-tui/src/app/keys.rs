//! 키 처리와 입력창 편집, 선택창 조작, 명령 실행 (0.x `app/terminal-ui.mjs` 939~1005, 1470~1606, 1785~1886행).
use docent_core::js::{JsValue, utf16_len};

use super::items::{Action, Cmd, ItemMeta};
use super::util::{move_vertical, text_of};
use super::{Completion, Draft, MouseDown, MouseLast, Picker, PickerKind, Purpose, Ui};
use crate::input::{Event, Key, Mouse, MouseAction, MouseButton};
use crate::mouse::{Point, Selection, index_at_column, selected_text, word_range};
use crate::select::Query;
use crate::session_client::AskInput;
use crate::text::{Line, edit_line};
use crate::width::graphemes;
use crate::{tr, trf};

const WHEEL_LINES: i64 = 3;
const DOUBLE_CLICK_MS: u64 = 400;
const COPIED_NOTE: std::time::Duration = std::time::Duration::from_secs(2);

/// 입력창 첫 글자로 치면 선택창이 열리는 기호(ADR 0068).
fn trigger(text: &str) -> Option<PickerKind> {
    match text {
        "@" => Some(PickerKind::Sessions),
        "#" => Some(PickerKind::Conversations),
        "$" => Some(PickerKind::Settings),
        _ => None,
    }
}

impl Ui {
    // --- 선택창 ---
    pub(super) fn open_picker(&mut self, kind: PickerKind, auto: bool) {
        let mut kind = kind;
        if matches!(kind, PickerKind::Conversations | PickerKind::Answers) && self.session.is_none() {
            self.inform(tr("tui.notice.pick_session"));
            kind = PickerKind::Sessions;
        }
        if matches!(kind, PickerKind::Settings | PickerKind::ModelScope) {
            self.load_models();
        }
        if kind == PickerKind::ModelScope {
            self.scope_draft = self.profile.get("modelScope").as_array().map(|list| list.iter().map(text_of).collect()).unwrap_or_default();
        }
        self.picker = Some(Picker { kind, query: Query::default(), index: 0, start: 0, page: 5, touched: false, auto, shown_thread: None });
        self.sync_picker_default_thread();
        self.schedule_render();
    }

    pub(super) fn toggle_picker(&mut self, kind: PickerKind) {
        if self.picker.as_ref().is_some_and(|p| p.kind == kind) { self.close_picker() } else { self.open_picker(kind, false) }
    }

    fn close_picker(&mut self) {
        self.picker = None;
        self.body_scroll = 0;
        self.schedule_render();
    }

    fn move_picker(&mut self, delta: i64) {
        let Some(picker) = self.picker.clone() else { return };
        let list = self.pick_items(picker.kind);
        let shown = list.visible(&picker.query.text);
        let count = shown.len() as i64;
        if count == 0 {
            return;
        }
        let next = self.resolved_picker_index(&picker, &list, &shown) as i64 + delta;
        if let Some(open) = self.picker.as_mut() {
            open.touched = true;
            // 한 칸씩은 끝에서 반대편으로, 쪽 단위는 끝에서 멈춘다.
            open.index = if delta.abs() == 1 { (next + count).rem_euclid(count) } else { next.clamp(0, count - 1) } as usize;
        }
        self.schedule_render();
    }

    pub(super) fn choose_picker(&mut self) {
        let Some(picker) = self.picker.clone() else { return };
        let list = self.pick_items(picker.kind);
        let shown = list.visible(&picker.query.text);
        let index = self.resolved_picker_index(&picker, &list, &shown);
        let Some(&at) = shown.get(index) else {
            self.fail_notice(tr("tui.notice.nothing_to_choose"));
            return;
        };
        let ItemMeta { keep_open, action, .. } = list.meta.into_iter().nth(at).expect("거른 순번은 목록 안");
        if !keep_open {
            self.picker = None;
        }
        self.run_action(action);
        self.schedule_render();
    }

    fn run_action(&mut self, action: Action) {
        match action {
            Action::Noop => {}
            Action::OpenSession(session) => self.switch_session(session, true),
            Action::ToggleEnded => {
                self.ended_view = !self.ended_view;
                if let Some(picker) = self.picker.as_mut() {
                    picker.index = 0;
                    picker.start = 0;
                    picker.touched = false;
                }
            }
            Action::OpenThread(option) => self.switch_thread(&option),
            Action::OpenAnswer(row) => self.open_selected_answer(&row),
            Action::ChooseProfile(profile) => self.choose_profile(profile),
            Action::LoadEvidence(citation) => self.load_evidence(citation),
            Action::ExtractWiki => self.extract_wiki(),
            Action::ShowGlossary(entry) => self.show_glossary_entry(entry),
            Action::Patch(patch, message) => self.patch_profile(patch, message),
            Action::OpenPicker(kind) => self.open_picker(kind, false),
            Action::ToggleScope(selector) => {
                match self.scope_draft.iter().position(|s| *s == selector) {
                    Some(at) => {
                        self.scope_draft.remove(at);
                    }
                    None => self.scope_draft.push(selector),
                }
            }
            Action::SaveScope => {
                let draft = self.scope_draft.clone();
                let message = if draft.is_empty() { tr("tui.settings.scope_cleared").to_string() } else { docent_core::i18n::tn(crate::language(), "tui.scope.saved", draft.len() as u64, &[]) };
                self.patch_profile(JsValue::object([("modelScope", JsValue::Array(draft.iter().map(|s| JsValue::str(s)).collect()))]), message);
            }
            Action::SetLanguage(lang) => self.set_language(lang),
        }
    }

    /// 선택창이 열려 있을 때의 키. 처리했으면 true. 글자와 붙여넣기는 검색창으로, 나머지는 이동과 선택이다.
    fn picker_key(&mut self, event: &Event) -> bool {
        let Some(picker) = self.picker.as_ref() else { return false };
        if let Event::Key(key) = event {
            match key {
                Key::Up => self.move_picker(-1),
                Key::Down => self.move_picker(1),
                Key::PageUp => self.move_picker(-(picker.page.saturating_sub(1).max(1) as i64)),
                Key::PageDown => self.move_picker(picker.page.saturating_sub(1).max(1) as i64),
                Key::Enter | Key::Tab => self.choose_picker(),
                Key::Escape => {
                    if picker.query.text.is_empty() {
                        self.close_picker();
                    } else {
                        if let Some(picker) = self.picker.as_mut() {
                            picker.query = Query::default();
                            picker.touched = false;
                            picker.start = 0;
                        }
                        self.sync_picker_default_thread();
                        self.schedule_render();
                    }
                }
                Key::CtrlF => {
                    if let Some(option) = self.picker_favorite_option(picker) {
                        self.toggle_favorite(text_of(option.get("thread")), super::flows::focus_from(option.get("focus")));
                    }
                }
                _ => return self.edit_search(event),
            }
            return true;
        }
        self.edit_search(event)
    }

    /// 검색창 편집. 글이 바뀌면 처음 항목으로 돌아간다.
    fn edit_search(&mut self, event: &Event) -> bool {
        let mut cleared = false;
        {
            let Some(picker) = self.picker.as_mut() else { return false };
            let mut line = Line { text: picker.query.text.clone(), cursor: picker.query.cursor };
            if !edit_line(&mut line, event, 200) {
                return false;
            }
            let changed = line.text != picker.query.text;
            picker.query = Query { text: line.text, cursor: line.cursor };
            if changed {
                picker.index = 0;
                picker.start = 0;
                picker.touched = !picker.query.text.is_empty();
                cleared = !picker.touched;
            }
        }
        if cleared {
            self.sync_picker_default_thread();
        }
        self.schedule_render();
        true
    }

    // --- 입력창 편집 ---
    pub(super) fn set_draft_text(&mut self, text: &str) {
        self.with_draft(|draft| *draft = Draft { text: text.to_string(), cursor: graphemes(text).len(), preferred: None });
        self.completion.dismissed = None;
        self.schedule_render();
    }

    fn insert_text(&mut self, text: &str, is_paste: bool) {
        if text.is_empty() {
            return;
        }
        let limit = self.draft_limit();
        if utf16_len(&self.draft().text) + utf16_len(text) > limit {
            let key = if self.purpose == Purpose::Steer { "tui.notice.steer_too_long" } else { "tui.notice.question_too_long" };
            self.fail_notice(tr(key));
            return;
        }
        self.with_draft(|draft| {
            let parts = graphemes(&draft.text);
            let at = draft.cursor.min(parts.len());
            let before: String = parts[..at].concat();
            let after: String = parts[at..].concat();
            draft.cursor = graphemes(&format!("{before}{text}")).len();
            draft.text = format!("{before}{text}{after}");
            draft.preferred = None;
        });
        self.inform(if is_paste { tr("tui.notice.pasted_as_text") } else { "" });
    }

    fn edit_draft(&mut self, edit: impl FnOnce(&mut Draft)) {
        self.with_draft(edit);
        self.schedule_render();
    }

    fn erase_word(&mut self) {
        self.edit_draft(|draft| {
            let mut parts: Vec<String> = graphemes(&draft.text).into_iter().map(String::from).collect();
            let blank = |part: &str| part.chars().all(crate::text::is_ws);
            let mut start = draft.cursor.min(parts.len());
            let end = start;
            while start > 0 && blank(&parts[start - 1]) {
                start -= 1;
            }
            while start > 0 && !blank(&parts[start - 1]) {
                start -= 1;
            }
            parts.drain(start..end);
            draft.text = parts.concat();
            draft.cursor = start;
            draft.preferred = None;
        });
    }

    fn move_to_line_edge(&mut self, home: bool) {
        self.edit_draft(|draft| {
            let parts = graphemes(&draft.text);
            let (mut start, mut end) = (draft.cursor.min(parts.len()), draft.cursor.min(parts.len()));
            while start > 0 && parts[start - 1] != "\n" {
                start -= 1;
            }
            while end < parts.len() && parts[end] != "\n" {
                end += 1;
            }
            draft.cursor = if home { start } else { end };
            draft.preferred = None;
        });
    }

    pub(super) fn toggle_steer(&mut self) {
        if self.purpose == Purpose::Steer {
            self.purpose = Purpose::Ask;
            self.schedule_render();
            return;
        }
        if self.active.is_none() {
            self.inform(tr("tui.notice.no_steer_target_hint"));
            return;
        }
        self.purpose = Purpose::Steer;
        self.schedule_render();
    }

    fn submit_composer(&mut self) {
        let text = docent_core::js::trim(&self.draft().text).to_string();
        if text.is_empty() {
            self.fail_notice(tr("tui.notice.empty_send"));
            return;
        }
        if self.purpose == Purpose::Steer {
            if self.active.is_none() {
                self.fail_notice(tr("tui.notice.no_steer_target"));
                return;
            }
            let key = self.draft_key(Purpose::Steer);
            self.clear_draft(&key);
            self.purpose = Purpose::Ask;
            self.inform("");
            let client = self.client.clone();
            self.spawn(move |_| async move {
                let result = match client.steer(&text).await {
                    Ok(true) => Ok(true),
                    Ok(false) => Err(tr("tui.notice.no_steer_target").to_string()),
                    Err(error) => Err(super::util::reason(&error)),
                };
                super::Msg::Steer { key, message: text, result }
            });
            return;
        }
        if self.session.is_none() {
            self.inform(tr("tui.notice.pick_session_hint"));
            return;
        }
        // 설명이 진행 중이면(연결이 끊겼어도) 대기 질문이 되어 지금 설명이 끝난 뒤 차례대로 나간다(ADR 0029 §4).
        self.refresh_card_titles();
        let job = self.client.ask(AskInput { question: text, focus: self.focus.clone(), thread: Some(self.thread.clone()), ..AskInput::default() });
        let key = self.draft_key(Purpose::Ask);
        self.clear_draft(&key);
        self.picker = None;
        self.body_scroll = 0;
        self.follow_selection = false;
        self.follow_bottom = true;
        self.sync_active(true);
        // 질문을 보낼 때 서버 언어도 같이 본다(ADR 0095 1절). 새 폴링은 두지 않는다.
        self.check_language();
        match job {
            Some(job) if self.client.queue().iter().any(|queued| std::sync::Arc::ptr_eq(queued, &job)) => self.inform(tr("tui.notice.queued")),
            _ => self.inform(""),
        }
    }

    /// 중단한 질문은 서버가 알려 준 그 질문의 스레드로 돌아간다. 입력창 복원은 세션 클라이언트가 빈 입력창에만 한다.
    pub(super) fn restore_cancelled_question(&mut self, job: &crate::session_client::JobRef, restored: bool) {
        if self.purpose == Purpose::Steer {
            self.purpose = Purpose::Ask;
        }
        self.focus = job.focus.clone();
        self.thread = job.thread.clone();
        self.picker = None;
        self.selected_answer = None;
        self.body_scroll = 0;
        self.follow_selection = false;
        self.follow_bottom = true;
        if restored {
            self.inform(tr("tui.notice.cancelled_restored"));
        } else {
            let room = self.width().saturating_sub(40).max(16);
            self.inform(&trf("tui.notice.cancelled_kept", &[("question", &super::util::clip_line(&job.question, room))]));
        }
    }

    /// /대기: 마지막 대기 질문을 그 스레드의 입력창으로 돌려놓는다. 고쳐서 다시 보내거나 지운다.
    fn unqueue_last(&mut self) {
        let Some(job) = self.client.queue().last().cloned().filter(|job| self.client.unqueue(job)) else {
            self.inform(tr("tui.notice.no_queue"));
            return;
        };
        self.focus = job.focus.clone();
        self.thread = job.thread.clone();
        self.selected_answer = None;
        let current = self.draft().text;
        let text = if docent_core::js::trim(&current).is_empty() { job.question.clone() } else { format!("{current}\n{}", job.question) };
        self.set_draft_text(&text);
        self.inform(tr("tui.notice.unqueued"));
    }

    pub(super) fn cancel_active_ask(&mut self) {
        let Some(ask) = &self.active else {
            self.inform(tr("tui.notice.no_active"));
            return;
        };
        if ask.st.cancelling {
            return;
        }
        self.inform(tr("tui.notice.stopping"));
        let client = self.client.clone();
        self.spawn(move |_| async move { super::Msg::Stop(client.stop().await.map_err(|error| super::util::reason(&error))) });
    }

    pub(super) fn rejoin_or_refresh(&mut self) {
        if let Some(ask) = &self.active {
            if !ask.st.disconnected {
                self.inform(tr("tui.notice.already_connected"));
                return;
            }
            let job = ask.job.clone();
            self.client.resume(&job);
            self.sync_active(true);
            self.inform("");
            return;
        }
        if self.picker.as_ref().is_some_and(|p| p.kind == PickerKind::Sessions) || self.session.is_none() {
            self.refresh_sessions();
            return;
        }
        self.reload_history(None);
        self.inform(tr("tui.notice.reloading_history"));
    }

    pub(super) fn request_restart(&mut self) {
        self.restart_requested = true;
        self.exit();
    }

    pub(super) fn set_mouse(&mut self, enabled: bool) {
        self.mouse.enabled = enabled;
        self.mouse.selection = None;
        self.mouse.down = None;
        self.write(if enabled { super::MOUSE_ON } else { super::MOUSE_OFF });
        self.inform(tr(if enabled { "tui.notice.mouse_on" } else { "tui.notice.mouse_off" }));
    }

    pub(super) fn need_session(&mut self) -> bool {
        if self.session.is_some() {
            return true;
        }
        self.inform(tr("tui.notice.pick_session"));
        self.open_picker(PickerKind::Sessions, false);
        false
    }

    fn run_command(&mut self, command: Cmd) {
        match command {
            Cmd::Picker(kind) => self.open_picker(kind, false),
            Cmd::SessionPicker(kind) => {
                if self.need_session() {
                    self.open_picker(kind, false);
                }
            }
            Cmd::Details => {
                if self.need_session() {
                    self.toggle_details();
                }
            }
            Cmd::Evidence => {
                if self.need_session() {
                    self.open_evidence_picker();
                }
            }
            Cmd::Review => self.open_review(),
            Cmd::Favorite => {
                if self.need_session() {
                    self.toggle_favorite(self.thread.clone(), self.focus.clone());
                }
            }
            Cmd::Refresh => self.rejoin_or_refresh(),
            Cmd::Update => self.run_update(),
            Cmd::Restart => self.request_restart(),
            Cmd::Mouse => self.set_mouse(!self.mouse.enabled),
            Cmd::Steer => self.toggle_steer(),
            Cmd::Stop => self.cancel_active_ask(),
            Cmd::Queue => self.unqueue_last(),
            Cmd::Exit => self.exit(),
        }
    }

    fn move_completion(&mut self, count: usize, delta: i64) {
        if count > 0 {
            self.completion.index = (self.completion.index as i64 + delta).rem_euclid(count as i64) as usize;
            self.schedule_render();
        }
    }

    fn accept_completion(&mut self, items: Vec<super::items::Command>, empty: &str) {
        let Some(item) = items.get(self.completion.index) else {
            self.fail_notice(empty);
            return;
        };
        let run = item.run;
        let key = self.draft_key(self.purpose);
        self.clear_draft(&key);
        self.completion = Completion::default();
        self.inform("");
        self.run_command(run);
        self.schedule_render();
    }

    // --- 키 ---
    pub(super) fn key(&mut self, event: &Event) {
        if !self.running {
            return;
        }
        if let Event::Mouse(mouse) = event {
            self.handle_mouse(mouse);
            return;
        }
        // 마우스로 고른 글자는 키를 누르면 풀린다. 고른 글자가 있을 때 Ctrl+C 는 복사하고 설명을 멈추지 않는다.
        if self.mouse.selection.is_some() {
            let copy_only = *event == Event::Key(Key::Interrupt);
            if copy_only {
                self.copy_selection();
            }
            self.mouse.selection = None;
            self.schedule_render();
            if copy_only {
                return;
            }
        }
        // 선택창이 열려 있으면 글자와 붙여넣기는 검색창으로 간다.
        if self.picker.is_some() && matches!(event, Event::Text(_) | Event::Paste { .. }) {
            self.picker_key(event);
            return;
        }
        match event {
            Event::Paste { text, too_large } => {
                if *too_large {
                    let limit = self.draft_limit();
                    self.fail_notice(&trf("tui.notice.paste_too_large", &[("limit", &limit.to_string())]));
                    return;
                }
                self.insert_text(text, true);
                return;
            }
            Event::Text(text) => {
                // @ # $ 를 입력창 첫 글자로 치면 세션, 대화, 설정 선택창이 열린다. 질문이 이 기호로 시작하면 앞에 공백을 하나 두세요.
                if let Some(kind) = trigger(text)
                    && self.purpose != Purpose::Steer
                    && self.draft().text.is_empty()
                {
                    self.open_picker(kind, false);
                    return;
                }
                self.insert_text(text, false);
                return;
            }
            Event::Key(_) | Event::Mouse(_) => {}
        }
        let Event::Key(key) = event else { return };
        match key {
            Key::CtrlP => return self.toggle_picker(PickerKind::Sessions),
            Key::CtrlT => return self.toggle_picker(PickerKind::Conversations),
            Key::CtrlO => return self.toggle_picker(PickerKind::Answers),
            Key::CtrlG => return self.toggle_picker(PickerKind::Profiles),
            Key::CtrlR => return self.rejoin_or_refresh(),
            Key::CtrlS => return self.toggle_steer(),
            Key::Interrupt => return self.cancel_active_ask(),
            Key::Eof => return self.exit(),
            Key::CtrlF => {
                if self.picker.is_some() {
                    self.picker_key(event);
                } else if self.session.is_some() {
                    self.toggle_favorite(self.thread.clone(), self.focus.clone());
                } else {
                    self.inform(tr("tui.notice.pick_session"));
                }
                return;
            }
            Key::Escape => return self.escape(event),
            _ => {}
        }
        if self.picker.is_some() {
            self.picker_key(event);
            return;
        }
        if let Some(completion) = self.active_completion() {
            match key {
                Key::Up => return self.move_completion(completion.items.len(), -1),
                Key::Down => return self.move_completion(completion.items.len(), 1),
                Key::Enter | Key::Tab => return self.accept_completion(completion.items, completion.empty),
                _ => {}
            }
        }
        match key {
            Key::Enter => self.submit_composer(),
            Key::Newline => self.insert_text("\n", false),
            Key::Tab => self.insert_text("\t", false),
            Key::Left => self.edit_draft(|d| {
                d.cursor = d.cursor.saturating_sub(1);
                d.preferred = None;
            }),
            Key::Right => self.edit_draft(|d| {
                d.cursor = (d.cursor + 1).min(graphemes(&d.text).len());
                d.preferred = None;
            }),
            Key::Home | Key::End => self.move_to_line_edge(*key == Key::Home),
            Key::Up | Key::Down => self.edit_draft(|d| {
                let (cursor, preferred) = move_vertical(&d.text, d.cursor, if *key == Key::Up { -1 } else { 1 }, d.preferred);
                d.cursor = cursor;
                d.preferred = preferred;
            }),
            Key::Backspace => self.edit_draft(|d| {
                let mut parts: Vec<String> = graphemes(&d.text).into_iter().map(String::from).collect();
                if d.cursor > 0 && d.cursor <= parts.len() {
                    parts.remove(d.cursor - 1);
                    d.cursor -= 1;
                    d.text = parts.concat();
                    d.preferred = None;
                }
            }),
            Key::Delete => self.edit_draft(|d| {
                let mut parts: Vec<String> = graphemes(&d.text).into_iter().map(String::from).collect();
                if d.cursor < parts.len() {
                    parts.remove(d.cursor);
                    d.text = parts.concat();
                    d.preferred = None;
                }
            }),
            Key::Clear => self.edit_draft(|d| *d = Draft::default()),
            Key::DeleteWord => self.erase_word(),
            Key::PageUp => self.scroll(-(self.height().saturating_sub(8).max(1) as i64), false),
            Key::PageDown => self.scroll(self.height().saturating_sub(8).max(1) as i64, true),
            _ => {}
        }
    }

    fn escape(&mut self, event: &Event) {
        if self.picker.is_some() {
            self.picker_key(event);
            return;
        }
        if matches!(self.panel, Some(super::Panel::Term(_))) {
            self.panel = None;
            self.open_picker(PickerKind::Review, false);
            return;
        }
        if self.evidence.is_some() {
            self.evidence = None;
            self.open_picker(PickerKind::Conversations, false);
            return;
        }
        if self.active_completion().is_some() {
            self.completion.dismissed = Some(self.draft().text);
            self.schedule_render();
        } else if self.purpose == Purpose::Steer {
            self.purpose = Purpose::Ask;
            self.schedule_render();
        } else {
            // 대화 안에서 Esc 는 대화 목록으로 돌아간다.
            self.notice.clear();
            self.open_picker(if self.session.is_some() { PickerKind::Conversations } else { PickerKind::Sessions }, false);
        }
    }

    // --- 마우스(ADR 0070): 휠은 한 칸에 3줄 스크롤(선택창에서는 항목 이동), 왼쪽 클릭은 선택창 항목 고르기와 입력창 커서 옮기기,
    // 끌면 글자를 골라 복사하고 두 번 누르면 낱말을 골라 복사한다. 오른쪽 클릭은 터미널(Herdr)에 맡긴다. ---
    fn copy_selection(&mut self) {
        let text = self.mouse.selection.as_ref().map(|selection| selected_text(&self.screen_text, selection)).unwrap_or_default();
        if text.is_empty() {
            return;
        }
        self.copy_out(&text);
        // 알림 줄을 늘리면 화면이 밀려 고른 자리가 어긋나므로 제목 줄 오른쪽에 잠깐 보인다.
        self.mouse.copied = docent_core::i18n::tn(crate::language(), "tui.notice.copied", graphemes(&text).len() as u64, &[]);
        self.mouse.copied_at = Some(tokio::time::Instant::now() + COPIED_NOTE);
        self.schedule_render();
    }

    fn step_picker(&mut self, delta: i64) {
        let Some(picker) = self.picker.clone() else { return };
        let list = self.pick_items(picker.kind);
        let shown = list.visible(&picker.query.text);
        let count = shown.len() as i64;
        if count == 0 {
            return;
        }
        let current = self.resolved_picker_index(&picker, &list, &shown) as i64;
        if let Some(open) = self.picker.as_mut() {
            open.touched = true;
            open.index = (current + delta).clamp(0, count - 1) as usize;
        }
        self.schedule_render();
    }

    fn wheel_scroll(&mut self, lines: i64) {
        let next = (self.body_scroll + lines).max(0);
        self.follow_selection = false;
        self.follow_bottom = lines > 0 && next >= self.last_max_scroll as i64; // 맨 아래에 닿으면 새 글을 따라간다
        self.body_scroll = next;
        self.schedule_render();
    }

    fn picker_hit(&self, row: usize) -> Option<crate::select::Hit> {
        self.mouse_layout.picker.iter().find(|hit| row >= hit.top && row < hit.top + hit.height).cloned()
    }

    fn click_composer(&mut self, row: usize, col: usize) {
        let Some(area) = self.mouse_layout.composer.clone().filter(|area| !area.empty) else { return };
        let Some(shown_row) = row.checked_sub(area.text_top).filter(|r| *r < area.shown) else { return };
        let line = area.start + shown_row;
        let cursor = area.starts[line] + index_at_column(&area.lines[line], col.saturating_sub(1));
        self.edit_draft(|draft| {
            draft.cursor = cursor;
            draft.preferred = None;
        });
    }

    fn handle_mouse(&mut self, mouse: &Mouse) {
        if !self.mouse.enabled {
            return;
        }
        if mouse.action == MouseAction::Wheel {
            let completion = if self.picker.is_some() { None } else { self.active_completion() };
            if self.picker.is_some() {
                self.step_picker(i64::from(mouse.delta));
            } else if let Some(completion) = completion {
                self.move_completion(completion.items.len(), i64::from(mouse.delta));
            } else {
                self.wheel_scroll(i64::from(mouse.delta) * WHEEL_LINES);
            }
            return;
        }
        if mouse.button != Some(MouseButton::Left) {
            return;
        }
        let (row, col) = (mouse.y.min(self.height() - 1), mouse.x.min(self.width() - 1));
        match mouse.action {
            MouseAction::Press => {
                let now = (self.now_ms)();
                let count = match self.mouse.last {
                    Some(last) if now.saturating_sub(last.time) < DOUBLE_CLICK_MS && last.row == row && last.col.abs_diff(col) <= 1 => last.count + 1,
                    _ => 1,
                };
                self.mouse.last = Some(MouseLast { time: now, row, col, count: if count >= 2 { 0 } else { count } });
                self.mouse.selection = None;
                self.mouse.dragged = false;
                let mut down = MouseDown { row, col, handled: false };
                let hit = if self.picker.is_some() { self.picker_hit(row) } else { None };
                if let Some(hit) = hit {
                    if let Some(picker) = self.picker.as_mut() {
                        picker.index = hit.index;
                        picker.touched = true;
                    }
                } else if count >= 2 {
                    if let Some(range) = self.screen_text.get(row).and_then(|plain| word_range(plain, col)) {
                        self.mouse.selection = Some(Selection { anchor: Point { row, col: range.start }, focus: Point { row, col: range.end } });
                        self.copy_selection();
                    }
                    down.handled = true;
                }
                self.mouse.down = Some(down);
                self.schedule_render();
            }
            MouseAction::Drag => {
                let Some(down) = self.mouse.down.filter(|down| !down.handled) else { return };
                if row != down.row || col != down.col {
                    self.mouse.dragged = true;
                }
                if self.mouse.dragged {
                    self.mouse.selection = Some(Selection { anchor: Point { row: down.row, col: down.col }, focus: Point { row, col } });
                    self.schedule_render();
                }
            }
            MouseAction::Release => {
                let Some(down) = self.mouse.down.take() else { return };
                if down.handled {
                    return;
                }
                if self.mouse.dragged {
                    self.copy_selection();
                } else if self.picker.is_some() {
                    if self.picker_hit(row).is_some() {
                        self.choose_picker();
                    }
                } else {
                    self.click_composer(row, col);
                }
            }
            MouseAction::Wheel => {}
        }
    }

    fn scroll(&mut self, delta: i64, follow_bottom: bool) {
        self.follow_selection = false;
        self.follow_bottom = follow_bottom;
        self.body_scroll += delta;
        self.schedule_render();
    }
}

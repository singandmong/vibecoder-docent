//! 세션 고르기 메뉴와 받은 카드 다시 보기(`app/telegram-bot.mjs` 의 세션 고르기, ADR 0085). 메뉴는 한 메시지를 제자리에서 고친다.
//! 메뉴 상태(범위, 쪽, 그린 선택지)는 메모리에만 두고 최근 10개만 유지한다. 오래된 메뉴의 버튼은 안내만 한다.
use docent_core::i18n::{Lang, t, t_with, tn};
use docent_core::js::JsValue;
use docent_core::session_view::{Level, auto_label, drill_in, is_auto, is_working, level_label, split_title};
use std::sync::Arc;

use super::bot::{Bot, button, clip, keyboard, lock, now, valid_ms};
use super::follow::UNFOLLOWABLE;
use super::state::safe_int;
use crate::jv::{is_str, object, s, string_or_empty};

/// 한 쪽에 그리는 항목 수.
const PAGE: usize = 8;
const MENUS_MAX: usize = 10;
const CARD_BUTTONS: usize = 8;

#[derive(Clone)]
pub(super) struct Menu {
    pub token: u64,
    pub message_id: Option<i64>,
    /// `{host, agent, project}` 에 고른 값(없으면 null).
    pub scope: JsValue,
    pub page: usize,
    pub show_auto: bool,
    /// 지금 고를 단계. 없으면 세션을 고른다.
    pub level: Option<Level>,
    /// "뒤로" 가 가는 단계.
    pub back: Option<Level>,
    /// 그린 선택지의 열쇠(단계) 또는 세션 id. 버튼 번호가 이 목록의 자리다.
    pub items: Vec<String>,
}

/// `scope` 를 `{host, agent, project}` 로 되돌린다.
fn scope_js(picked: &[Option<String>; 3]) -> JsValue {
    let pick = |i: usize| picked[i].as_deref().map_or(JsValue::Null, s);
    object([("host", pick(0)), ("agent", pick(1)), ("project", pick(2))])
}

impl Bot {
    fn minutes_ago(session: &JsValue) -> i64 {
        let now = now();
        ((now - valid_ms(session.get("updated")).unwrap_or(now)) / 60_000.0).round().max(0.0) as i64
    }

    /// 메뉴 상태로 지금 화면(글, 버튼)을 만든다. 그린 선택지 열쇠와 세션 id 는 `menu` 에 남긴다. 따라가는 중이면 멈추기 버튼을 단다.
    fn render_menu(menu: &mut Menu, list: &[JsValue], note: Option<&str>, following: bool, lang: Lang) -> (String, JsValue) {
        let now = now();
        let none = JsValue::Undefined;
        // 범위(고른 단계) 안의 자동 실행 수. 화면에 그릴 목록은 자동 실행 보기에 따라 거른다.
        let autos = drill_in(list, &menu.scope, &none, now, lang).sessions.iter().filter(|session| is_auto(session)).count();
        let visible: Vec<JsValue> = if menu.show_auto { list.to_vec() } else { list.iter().filter(|session| !is_auto(session)).cloned().collect() };
        let view = drill_in(&visible, &menu.scope, &none, now, lang);
        menu.scope = scope_js(&view.scope);
        menu.level = view.level;
        menu.back = view.steps.iter().rev().find(|step| !step.skipped).map(|step| step.level);
        let mut sessions = view.sessions.clone();
        sessions.sort_by_key(|session| is_auto(session));
        let total = if view.level.is_some() { view.choices.len() } else { sessions.len() };
        let pages = total.div_ceil(PAGE).max(1);
        menu.page = menu.page.min(pages - 1);
        let range = menu.page * PAGE..((menu.page + 1) * PAGE).min(total);
        let data = |action: &str, n: usize| format!("m:{}:{action}:{n}", menu.token);
        let mut rows: Vec<Vec<JsValue>> = Vec::new();
        let mut items = Vec::new();
        for (i, index) in range.clone().enumerate() {
            if view.level.is_some() {
                let choice = &view.choices[index];
                let working = if choice.working > 0 { format!(" ●{}", choice.working) } else { String::new() };
                items.push(choice.key.clone());
                rows.push(vec![button(&tn(lang, "tg.menu.choice", choice.count as u64, &[("label", &clip(&choice.label, 30)), ("working", &working)]), &data("c", i))]);
            } else {
                let session = sessions[index];
                let kind = string_or_empty(session.get("auto"));
                let auto = if is_auto(session) { auto_label(&kind, lang).unwrap_or(t(lang, "tg.menu.auto")).to_string() } else { String::new() };
                // 이름을 먼저, 세션 코드는 괄호 안 정보로 뒤에 둔다(ADR 0101). 워커 세션끼리 코드로 구분된다.
                let split = split_title(&string_or_empty(session.get("title")));
                let info = [split.code.unwrap_or_default(), auto, tn(lang, "tg.menu.minutes_ago", Self::minutes_ago(session) as u64, &[])].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(", ");
                let title = if split.title.is_empty() { string_or_empty(session.get("id")) } else { split.title };
                items.push(string_or_empty(session.get("id")));
                rows.push(vec![button(&format!("{}{} ({info})", if is_working(session, now) { "● " } else { "" }, clip(&title, 40)), &data("s", i))]);
            }
        }
        menu.items = items;
        let mut turn = Vec::new();
        if menu.page > 0 {
            turn.push(button(t(lang, "tg.menu.prev"), &data("p", menu.page - 1)));
        }
        if menu.page + 1 < pages {
            turn.push(button(t(lang, "tg.menu.next"), &data("p", menu.page + 1)));
        }
        if !turn.is_empty() {
            rows.push(turn);
        }
        if menu.back.is_some() {
            rows.push(vec![button(t(lang, "tg.menu.back"), &data("b", 0))]);
        }
        if menu.show_auto || view.steps.is_empty() || autos > 0 {
            rows.push(vec![button(&if menu.show_auto { t(lang, "tg.menu.hide_auto").to_string() } else { tn(lang, "tg.menu.show_auto", autos as u64, &[]) }, &data("a", 0))]);
        }
        if following {
            rows.push(vec![button(t(lang, "tg.menu.unfollow"), &data("f", 0))]);
        }
        let path = view.steps.iter().map(|step| step.label.as_str()).collect::<Vec<_>>().join(" / ");
        let mut lines: Vec<String> = note.map(str::to_string).into_iter().collect();
        lines.push(t(lang, "tg.menu.title").to_string());
        if !path.is_empty() {
            lines.push(path);
        }
        if total == 0 {
            lines.push(t(lang, if menu.show_auto { "tg.menu.none_open" } else { "tg.menu.none_human" }).to_string());
        } else if let Some(level) = view.level {
            lines.push(t_with(lang, "tg.menu.pick_level", &[("level", level_label(level, lang))]));
        }
        if pages > 1 {
            lines.push(t_with(lang, "tg.menu.page", &[("page", &(menu.page + 1).to_string()), ("pages", &pages.to_string())]));
        }
        (lines.join("\n"), keyboard(rows))
    }

    fn update_menu(&self, menu: &Menu) {
        if let Some(stored) = lock(&self.cards).menus.iter_mut().find(|m| m.token == menu.token) {
            *stored = menu.clone();
        }
    }

    pub(super) async fn show_sessions(&self) {
        let list = self.read_sessions().await.unwrap_or_default();
        if list.is_empty() {
            self.send_text(t(self.lang(), "tg.menu.none_open"), JsValue::Undefined).await;
            return;
        }
        // 번호표는 보내기 전에 정해야 버튼에 넣을 수 있다. 저장되는 번호라 재시작 전 메뉴와 겹치지 않는다.
        let token = self.state.lock().await.take_next();
        let mut menu = Menu { token, message_id: None, scope: object([]), page: 0, show_auto: false, level: None, back: None, items: vec![] };
        let following = self.has_choice().await;
        let (text, markup) = Self::render_menu(&mut menu, &list, None, following, self.lang());
        {
            let mut cards = lock(&self.cards);
            cards.menus.push(menu.clone());
            let extra = cards.menus.len().saturating_sub(MENUS_MAX);
            cards.menus.drain(..extra);
        }
        let sent = self.send_text(&text, markup).await;
        menu.message_id = sent.and_then(|sent| safe_int(sent.get("message_id")));
        self.update_menu(&menu);
        self.save().await;
    }

    /// 메뉴 메시지를 제자리에서 고친다. 같은 내용이면 넘기고, 고칠 수 없는 메시지(지움, 너무 오래됨)면 새로 보낸다.
    async fn edit_menu(&self, menu: &mut Menu, message_id: i64, text: &str, markup: JsValue) {
        for attempt in 0..2 {
            if self.stopped() {
                return;
            }
            let Some(owner) = self.owner() else { return };
            let mut params = docent_core::js::JsObject::new();
            params.set("chat_id", JsValue::Number(owner as f64));
            params.set("message_id", JsValue::Number(message_id as f64));
            params.set("text", s(text));
            params.spread(&markup);
            match self.api.call("editMessageText", &JsValue::Object(params), Some(&self.stop), super::api::CALL_TIMEOUT).await {
                Ok(_) => return,
                Err(error) => {
                    if error.status == 429 && attempt == 0 && !self.stopped() {
                        self.sleep(self.retry_wait(error.retry_after)).await;
                        continue;
                    }
                    if self.stopped() || format!("{} {}", error.message, error.description).to_lowercase().contains("not modified") {
                        return;
                    }
                    if error.status != 400 {
                        self.log_error("editMessageText 실패", &error.message);
                        return;
                    }
                    let sent = self.send_text(text, markup).await;
                    menu.message_id = sent.and_then(|sent| safe_int(sent.get("message_id")));
                    self.update_menu(menu);
                    return;
                }
            }
        }
    }

    /// `m:<번호표>:<동작>:<번호>`. 번호는 그 화면에 그려 둔 항목의 자리다.
    pub(super) async fn handle_menu(self: &Arc<Self>, query: &JsValue, data: &str) {
        let parts: Vec<&str> = data.split(':').collect();
        let parsed = match parts.as_slice() {
            ["m", token, action, n] if token.bytes().all(|b| b.is_ascii_digit()) && !token.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && !n.is_empty() && matches!(*action, "a" | "b" | "c" | "f" | "p" | "s") => {
                token.parse::<u64>().ok().zip(n.parse::<usize>().ok()).map(|(token, n)| (token, *action, n))
            }
            _ => None,
        };
        let message_id = safe_int(query.get("message").get("message_id"));
        let menu = parsed.and_then(|(token, _, _)| lock(&self.cards).menus.iter().find(|m| m.token == token).cloned());
        let (Some((_, action, n)), Some(mut menu)) = (parsed, menu) else {
            self.send("answerCallbackQuery", object([("callback_query_id", query.get("id").clone()), ("text", s(t(self.lang(), "tg.menu.stale")))])).await;
            return;
        };
        if menu.message_id.is_some() && menu.message_id != message_id {
            self.send("answerCallbackQuery", object([("callback_query_id", query.get("id").clone()), ("text", s(t(self.lang(), "tg.menu.stale")))])).await;
            return;
        }
        self.send("answerCallbackQuery", object([("callback_query_id", query.get("id").clone())])).await;
        let Some(message_id) = message_id else { return };
        if action == "f" {
            lock(&self.cards).menus.retain(|m| m.token != menu.token);
            let text = self.unfollow().await;
            return self.edit_menu(&mut menu, message_id, &text, JsValue::Undefined).await;
        }
        let Some(list) = self.read_sessions().await else {
            self.send_text(t(self.lang(), "tg.menu.read_failed"), JsValue::Undefined).await;
            return;
        };
        let mut note = None;
        match action {
            "s" => {
                if menu.level.is_some() || menu.items.get(n).is_none() {
                    return;
                }
                if let Some(session) = list.iter().find(|entry| is_str(entry.get("id"), &menu.items[n])) {
                    lock(&self.cards).menus.retain(|m| m.token != menu.token);
                    let ok = {
                        let mut slot = self.follow.lock().await;
                        self.switch_to(&mut slot, session, now()).await
                    };
                    let text = if ok { t_with(self.lang(), "tg.follow.following", &[("title", &self.current_title().unwrap_or_default())]) } else { t(self.lang(), UNFOLLOWABLE).to_string() };
                    return self.edit_menu(&mut menu, message_id, &text, JsValue::Undefined).await;
                }
                note = Some(t(self.lang(), "tg.menu.missing"));
            }
            "c" => {
                let (Some(level), Some(item)) = (menu.level, menu.items.get(n)) else { return };
                if let Some(scope) = menu.scope.as_object_mut() {
                    scope.set(level.name(), s(item));
                }
                menu.page = 0;
            }
            "b" => {
                if let (Some(back), Some(scope)) = (menu.back, menu.scope.as_object_mut()) {
                    scope.set(back.name(), JsValue::Null);
                }
                menu.page = 0;
            }
            "p" => menu.page = n,
            _ => {
                menu.show_auto = !menu.show_auto;
                menu.page = 0;
            }
        }
        let following = self.has_choice().await;
        let (text, markup) = Self::render_menu(&mut menu, &list, note, following, self.lang());
        self.update_menu(&menu);
        self.edit_menu(&mut menu, message_id, &text, markup).await;
    }

    /// `/cards`: 이 실행에서 받은 카드 중 따라가는 세션의 최근 8개를 버튼으로 보여 준다.
    pub(super) async fn show_cards(&self) {
        let Some(current) = lock(&self.current).clone() else {
            self.send_text(t(self.lang(), "tg.no_follow"), JsValue::Undefined).await;
            return;
        };
        let mine: Vec<JsValue> = {
            let cards = lock(&self.cards);
            let all: Vec<&JsValue> = cards.received.iter().filter(|card| is_str(card.get("sessionId"), &current.session_id)).collect();
            all[all.len().saturating_sub(CARD_BUTTONS)..].iter().rev().map(|card| (*card).clone()).collect()
        };
        if mine.is_empty() {
            self.send_text(t(self.lang(), "tg.cards.none"), JsValue::Undefined).await;
            return;
        }
        let mut rows = Vec::new();
        for card in &mine {
            let record = object([
                ("kind", s("c")),
                ("sessionId", card.get("sessionId").clone()),
                ("thread", card.get("thread").clone()),
                ("sub", card.get("sub").clone()),
                ("session", card.get("session").clone()),
                ("ts", card.get("ts").clone()),
                ("at", card.get("at").clone()),
            ]);
            let n = self.state.lock().await.add_button(record);
            rows.push(vec![button(&clip(&string_or_empty(card.get("focus").get("label")), 40), &format!("c:{n}"))]);
        }
        self.send_text(t(self.lang(), "tg.cards.title"), keyboard(rows)).await;
        self.save().await;
    }
}

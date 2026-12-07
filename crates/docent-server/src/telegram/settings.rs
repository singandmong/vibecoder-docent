//! 설정 화면과 상태(`app/telegram-bot.mjs` 의 설정, ADR 0084). 서버를 켠 컴퓨터 안에서 주인만 부르는 화면이라 붙이기와 떼기도 허용한다.
//! 서버의 같은 함수(`Share::set`, `Peers::set`, `Peers::discover`)를 직접 부른다.
use std::sync::Arc;
use std::time::Duration;

use docent_core::i18n::{Lang, t, t_with};
use docent_core::js::JsValue;
use docent_core::telegram_format::CardHead;

use super::bot::{Bot, button, clip, keyboard, lock};
use crate::jv::{is_str, object, s, string_or_empty};
use crate::learning;
use docent_core::version::is_newer;

/// 언어 버튼. 이름은 그 언어 자신의 이름이라 어느 화면 언어에서도 같다(웹 설정창과 같은 글).
const LANGUAGES: [(Lang, &str); 3] = [(Lang::Ko, "한국어"), (Lang::En, "English"), (Lang::ZhCn, "简体中文")];

const HEALTH_TIMEOUT: Duration = Duration::from_millis(3000);

impl Bot {
    /// 다른 기기에서 열기 상태 `{tailscale, url}`.
    async fn settings_info(&self) -> JsValue {
        match self.app() {
            Some(app) => app.share.status(app.settings.port),
            None => object([("tailscale", JsValue::Bool(false)), ("url", JsValue::Null)]),
        }
    }

    async fn peer_list(&self) -> Vec<JsValue> {
        let Some(app) = self.app() else { return vec![] };
        app.peers.status(&app, true).await.get("peers").as_array().cloned().unwrap_or_default()
    }

    fn peer_line(peer: &JsValue, lang: Lang) -> String {
        let name = string_or_empty(peer.get("name"));
        if !peer.get("online").truthy() {
            let error = string_or_empty(peer.get("error"));
            let detail = if error.is_empty() { String::new() } else { t_with(lang, "tg.peer.error_detail", &[("error", &clip(&error, 40))]) };
            return t_with(lang, "tg.peer.offline", &[("name", &name), ("detail", &detail)]);
        }
        let sessions = if peer.get("sessions").is_nullish() { String::new() } else { t_with(lang, "tg.peer.sessions", &[("n", &string_or_empty(peer.get("sessions")))]) };
        let env = if is_str(peer.get("source"), "env") { t(lang, "tg.peer.env") } else { "" };
        t_with(lang, "tg.peer.online", &[("name", &name), ("version", &string_or_empty(peer.get("version"))), ("sessions", &sessions), ("env", env)])
    }

    /// 설정 첫 화면. 버튼으로 다른 기기에서 열기, 컴퓨터 연결, 세션, 설명 방식, 카드 설정, 언어를 고른다.
    pub(super) async fn show_settings(&self, note: Option<&str>) {
        let lang = self.lang();
        self.read_sessions().await;
        let info = self.settings_info().await;
        let peers = self.peer_list().await;
        let on = info.get("tailscale").truthy();
        let mut lines: Vec<String> = note.map(|n| vec![n.to_string(), String::new()]).unwrap_or_default();
        lines.push(t(lang, "tg.settings.title").to_string());
        let url = info.get("url").as_str().map(|u| format!(" ({})", u.to_utf8_lossy())).unwrap_or_default();
        let share = if on { t_with(lang, "tg.settings.on_url", &[("url", &url)]) } else { t(lang, "tg.settings.off").to_string() };
        lines.push(t_with(lang, "tg.settings.share", &[("state", &share)]));
        let names = peers.iter().map(|p| string_or_empty(p.get("name"))).collect::<Vec<_>>().join(", ");
        let attached = if peers.is_empty() { t(lang, "tg.settings.none").to_string() } else { t_with(lang, "tg.settings.peer_count", &[("n", &peers.len().to_string()), ("names", &names)]) };
        lines.push(t_with(lang, "tg.settings.peers", &[("peers", &attached)]));
        let following = self.following_label().await;
        lines.push(t_with(lang, "tg.settings.following", &[("title", &following)]));
        lines.push(t_with(lang, "tg.settings.language", &[("name", language_name(lang))]));
        lines.extend(self.place_line().await);
        let mut codes = Vec::new();
        for kind in ["t", "p", "v", "w", "i"] {
            let n = self.state.lock().await.add_button(object([("kind", s(kind))]));
            codes.push(format!("{kind}:{n}"));
        }
        let rows = vec![
            vec![button(t(lang, if on { "tg.settings.share_off" } else { "tg.settings.share_on" }), &codes[0])],
            vec![button(t(lang, "tg.settings.connect"), &codes[1]), button(t(lang, "tg.settings.pick_session"), &codes[2])],
            vec![button(t(lang, "tg.settings.style"), &codes[3]), button(t(lang, "tg.settings.language_button"), &codes[4])],
            vec![button(t(lang, "tg.settings.cards"), "h:open")],
        ];
        self.send_text(&lines.join("\n"), keyboard(rows)).await;
    }

    /// 카드 설정 화면의 글과 버튼. 알림 범위(전체 대화, 질문만)와 카드 머리 항목 다섯을 누를 때마다 켜고 끈다.
    async fn card_settings_view(&self) -> (String, JsValue) {
        let lang = self.lang();
        let (questions, head) = {
            let state = self.state.lock().await;
            (state.questions_only(), state.card_head())
        };
        let mark = |on: bool, key: &str| if on { format!("✓ {}", t(lang, key)) } else { t(lang, key).to_string() };
        let mut lines = vec![
            t(lang, "tg.cards_settings.heading").to_string(),
            t_with(lang, "tg.cards_settings.notify_now", &[("name", t(lang, if questions { "tg.cards_settings.questions" } else { "tg.cards_settings.all" }))]),
            t(lang, "tg.cards_settings.notify_note").to_string(),
            String::new(),
            t(lang, "tg.cards_settings.head_note").to_string(),
        ];
        lines.extend(self.place_line().await);
        let mut head_buttons = CardHead::FIELDS.iter().map(|name| {
            let mut probe = head;
            let on = probe.field_mut(name).is_some_and(|on| *on);
            button(&mark(on, &format!("tg.cards_settings.{name}")), &format!("h:{name}"))
        });
        let mut rows = vec![vec![button(&mark(!questions, "tg.cards_settings.all"), "h:all"), button(&mark(questions, "tg.cards_settings.questions"), "h:questions")]];
        while let Some(first) = head_buttons.next() {
            rows.push([Some(first), head_buttons.next()].into_iter().flatten().collect());
        }
        (lines.join("\n"), keyboard(rows))
    }

    /// `h:<값>` 버튼. `open` 은 화면을 새로 보내고, 나머지는 값을 바꾼 뒤 누른 메시지를 제자리에서 고친다.
    /// 바뀐 것이 없으면(이미 고른 범위, 모르는 값) 저장도 고치기도 하지 않는다. 고칠 수 없는 메시지면 새로 보낸다.
    pub(super) async fn card_settings_button(&self, query: &JsValue, choice: &str) {
        self.send("answerCallbackQuery", object([("callback_query_id", query.get("id").clone())])).await;
        let changed = {
            let mut state = self.state.lock().await;
            match choice {
                "open" => false,
                "all" | "questions" if state.questions_only() == (choice == "questions") => false,
                "all" | "questions" => {
                    state.set_questions_only(choice == "questions");
                    true
                }
                name => state.toggle_head(name),
            }
        };
        let message_id = query.get("message").get("message_id");
        if choice != "open" && !changed {
            return;
        }
        if changed {
            self.save().await;
        }
        let (text, markup) = self.card_settings_view().await;
        if choice != "open"
            && message_id.truthy()
            && let Some(owner) = self.owner()
        {
            let mut params = docent_core::js::JsObject::new();
            params.set("chat_id", JsValue::Number(owner as f64));
            params.set("message_id", message_id.clone());
            params.set("text", s(&text));
            params.spread(&markup);
            if self.send("editMessageText", JsValue::Object(params)).await.is_some() {
                return;
            }
        }
        self.send_text(&text, markup).await;
    }

    /// `i` 버튼: 세 언어 버튼. 지금 언어에는 표시를 단다.
    pub(super) async fn show_languages(&self) {
        let lang = self.lang();
        let mut rows = Vec::new();
        for (choice, name) in LANGUAGES {
            let n = self.state.lock().await.add_button(object([("kind", s("l")), ("language", s(choice.tag()))]));
            let label = if choice == lang { format!("✓ {name}") } else { name.to_string() };
            rows.push(vec![button(&label, &format!("l:{n}"))]);
        }
        self.send_text(t(lang, "tg.language.pick"), keyboard(rows)).await;
    }

    /// `l` 버튼: 언어를 바꾼다(서버 config, 웹과 터미널과 설명이 함께 따라온다). 명령 설명도 새 언어로 다시 등록한다.
    pub(super) async fn choose_language(self: &Arc<Self>, record: &JsValue) {
        let Some(app) = self.app() else { return };
        let Some(lang) = record.get("language").as_str().and_then(|tag| Lang::parse(&tag.to_utf8_lossy())) else { return };
        if let Err(e) = app.store.set_language(lang).await {
            let before = self.lang();
            self.send_text(&t_with(before, "tg.settings.change_failed", &[("error", e.message_in(before))]), JsValue::Undefined).await;
            return;
        }
        self.refresh_commands();
        self.show_settings(Some(&t_with(lang, "tg.language.changed", &[("name", language_name(lang))]))).await;
    }

    /// 붙인 컴퓨터 목록. 컴퓨터마다 해제 버튼, 아래에 Tailscale에서 찾기.
    pub(super) async fn show_peers(&self, note: Option<&str>) {
        let lang = self.lang();
        let peers = self.peer_list().await;
        let mut lines: Vec<String> = note.map(|n| vec![n.to_string(), String::new()]).unwrap_or_default();
        lines.push(t(lang, "tg.settings.connect").to_string());
        if peers.is_empty() {
            lines.push(t(lang, "tg.peer.none").to_string());
        } else {
            lines.extend(peers.iter().map(|peer| Self::peer_line(peer, lang)));
        }
        let mut rows = Vec::new();
        for peer in peers.iter().filter(|p| !is_str(p.get("source"), "env")) {
            let name = string_or_empty(peer.get("name"));
            let n = self.state.lock().await.add_button(object([("kind", s("d")), ("name", s(&name))]));
            rows.push(vec![button(&t_with(lang, "tg.peer.detach", &[("name", &name)]), &format!("d:{n}"))]);
        }
        let n = self.state.lock().await.add_button(object([("kind", s("g"))]));
        rows.push(vec![button(t(lang, "tg.peer.find"), &format!("g:{n}"))]);
        self.send_text(&lines.join("\n"), keyboard(rows)).await;
    }

    /// Tailscale에서 도슨트가 켜진 컴퓨터를 찾아 연결 버튼으로 보여 준다.
    pub(super) async fn show_found(&self) {
        let Some(app) = self.app() else { return };
        let lang = self.lang();
        let found = match app.peers.discover().await {
            Ok(found) => found.as_array().cloned().unwrap_or_default(),
            Err(e) => {
                self.send_text(&t_with(lang, "tg.peer.find_failed", &[("error", e.message_in(lang))]), JsValue::Undefined).await;
                return;
            }
        };
        if found.is_empty() {
            self.send_text(t(lang, "tg.peer.found_none"), JsValue::Undefined).await;
            return;
        }
        let mut lines = vec![t(lang, "tg.peer.found_title").to_string()];
        lines.extend(found.iter().map(|p| {
            let connected = if p.get("connected").truthy() { t(lang, "tg.peer.connected_mark") } else { "" };
            format!("{}: v{}{connected}", string_or_empty(p.get("host")), string_or_empty(p.get("version")))
        }));
        let mut rows = Vec::new();
        for peer in found.iter().filter(|p| !p.get("connected").truthy()) {
            let record = object([("kind", s("a")), ("name", peer.get("name").clone()), ("url", peer.get("url").clone())]);
            let n = self.state.lock().await.add_button(record);
            rows.push(vec![button(&t_with(lang, "tg.peer.attach", &[("name", &string_or_empty(peer.get("host")))]), &format!("a:{n}"))]);
        }
        let extra = if rows.is_empty() { JsValue::Undefined } else { keyboard(rows) };
        self.send_text(&lines.join("\n"), extra).await;
    }

    /// `t` 버튼: 다른 기기에서 열기를 켜고 끈다.
    pub(super) async fn toggle_tailscale(self: &Arc<Self>) {
        let Some(app) = self.app() else { return };
        let lang = self.lang();
        let was_on = self.settings_info().await.get("tailscale").truthy();
        if let Err(e) = app.share.set(&app, !was_on).await {
            self.send_text(&t_with(lang, "tg.settings.change_failed", &[("error", e.message_in(lang))]), JsValue::Undefined).await;
            return;
        }
        self.show_settings(Some(t(lang, if was_on { "tg.settings.share_turned_off" } else { "tg.settings.share_turned_on" }))).await;
    }

    /// `a`(연결) 와 `d`(해제) 버튼.
    pub(super) async fn change_peer(self: &Arc<Self>, record: &JsValue, connect: bool) {
        let Some(app) = self.app() else { return };
        let lang = self.lang();
        let name = string_or_empty(record.get("name"));
        let url = if connect { record.get("url").clone() } else { JsValue::Null };
        if let Err(e) = app.peers.set(&app, &object([("name", s(&name)), ("url", url)])).await {
            let key = if connect { "tg.peer.attach_failed" } else { "tg.peer.detach_failed" };
            self.send_text(&t_with(lang, key, &[("error", e.message_in(lang))]), JsValue::Undefined).await;
            return;
        }
        self.show_peers(Some(&t_with(lang, if connect { "tg.peer.attached" } else { "tg.peer.detached" }, &[("name", &name)]))).await;
    }

    /// 설정된 peers 의 버전 줄. 읽기에 실패해도 빈 목록을 돌려준다. `latest` 가 있으면 더 낮은 버전에 올리라고 안내한다.
    pub(super) async fn peer_lines(&self, latest: Option<&str>) -> Vec<String> {
        let Some(app) = self.app() else { return vec![] };
        let checks: Vec<_> = app
            .peers
            .now()
            .iter()
            .map(|(name, url)| {
                let name = name.to_utf8_lossy();
                let base = url.as_str().map(|u| u.to_utf8_lossy());
                let task = tokio::spawn({
                    let name = name.clone();
                    async move {
                        match base {
                            Some(base) => crate::peers::peer_health(&name, &base, HEALTH_TIMEOUT).await,
                            None => None,
                        }
                    }
                });
                (name, task)
            })
            .collect();
        let lang = self.lang();
        let mut lines = Vec::new();
        for (name, task) in checks {
            lines.push(match task.await.ok().flatten() {
                None => t_with(lang, "tg.peer.version_unknown", &[("name", &name)]),
                Some(version) if latest.is_some_and(|latest| is_newer(latest, &version)) => t_with(lang, "tg.peer.version_old", &[("name", &name), ("version", &version)]),
                Some(version) => format!("{name}: v{version}"),
            });
        }
        lines
    }

    pub(super) async fn show_status(&self) {
        let lang = self.lang();
        let mut profile = JsValue::Undefined;
        if let Some(app) = self.app() {
            match learning::profile(&app.store, &s(&self.profile_id())).await {
                Ok(found) => profile = found,
                Err(e) => self.log_error("프로필을 읽지 못했어요", &e.message),
            }
        }
        self.read_sessions().await;
        let mut lines = vec![t_with(lang, "tg.settings.following", &[("title", &self.following_label().await)])];
        lines.extend(self.place_line().await);
        let name = if profile.get("name").truthy() { string_or_empty(profile.get("name")) } else { self.profile_id() };
        let auto = t(lang, if profile.get("autoExplain").truthy() { "tg.status.on" } else { "tg.status.off" });
        lines.push(t_with(lang, "tg.status.profile", &[("name", &name), ("auto", auto)]));
        lines.push(t_with(lang, "tg.status.style", &[("name", &self.style_name().await)]));
        let (active, queued) = {
            let run = lock(&self.run);
            (usize::from(run.active.is_some()), run.queue.len())
        };
        lines.push(t_with(lang, "tg.status.jobs", &[("active", &active.to_string()), ("queued", &queued.to_string())]));
        let mut all = vec![t_with(lang, "tg.status.version", &[("version", &self.updates.version())])];
        all.extend(lines);
        all.extend(self.peer_lines(None).await);
        self.send_text(&all.join("\n"), JsValue::Undefined).await;
    }
}

/// 언어 자신의 이름(`LANGUAGES`).
fn language_name(lang: Lang) -> &'static str {
    LANGUAGES.iter().find(|(l, _)| *l == lang).map_or("", |(_, name)| name)
}

//! 설정 화면과 상태(`app/telegram-bot.mjs` 의 설정, ADR 0084). 서버를 켠 컴퓨터 안에서 주인만 부르는 화면이라 붙이기와 떼기도 허용한다.
//! 서버의 같은 함수(`Share::set`, `Peers::set`, `Peers::discover`)를 직접 부른다.
use std::sync::Arc;
use std::time::Duration;

use docent_core::js::JsValue;

use super::bot::{Bot, button, clip, keyboard, lock};
use crate::jv::{is_str, object, s, string_or_empty};
use crate::learning;
use crate::update::is_newer;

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

    fn peer_line(peer: &JsValue) -> String {
        let name = string_or_empty(peer.get("name"));
        if !peer.get("online").truthy() {
            let error = string_or_empty(peer.get("error"));
            return format!("{name}: 응답 없음{}", if error.is_empty() { String::new() } else { format!(" ({})", clip(&error, 40)) });
        }
        let sessions = if peer.get("sessions").is_nullish() { String::new() } else { format!(", 세션 {}개", string_or_empty(peer.get("sessions"))) };
        let env = if is_str(peer.get("source"), "env") { ", 환경변수로 정함" } else { "" };
        format!("{name}: 연결됨 v{}{sessions}{env}", string_or_empty(peer.get("version")))
    }

    /// 설정 첫 화면. 버튼으로 다른 기기에서 열기, 컴퓨터 연결, 세션, 설명 방식을 고른다.
    pub(super) async fn show_settings(&self, note: Option<&str>) {
        self.read_sessions().await;
        let info = self.settings_info().await;
        let peers = self.peer_list().await;
        let on = info.get("tailscale").truthy();
        let mut lines: Vec<String> = note.map(|n| vec![n.to_string(), String::new()]).unwrap_or_default();
        lines.push("설정".to_string());
        let url = info.get("url").as_str().map(|u| format!(" ({})", u.to_utf8_lossy())).unwrap_or_default();
        lines.push(format!("다른 기기에서 열기: {}", if on { format!("켜짐{url}") } else { "꺼짐".to_string() }));
        let names = peers.iter().map(|p| string_or_empty(p.get("name"))).collect::<Vec<_>>().join(", ");
        lines.push(format!("붙인 컴퓨터: {}", if peers.is_empty() { "없어요".to_string() } else { format!("{}대 {names}", peers.len()) }));
        lines.push(format!("따라가는 세션: {}", self.current_title().map_or_else(|| "없어요".to_string(), |t| clip(&t, 60))));
        lines.extend(self.place_line());
        let mut codes = Vec::new();
        for kind in ["t", "p", "v", "w"] {
            let n = self.state.lock().await.add_button(object([("kind", s(kind))]));
            codes.push(format!("{kind}:{n}"));
        }
        let rows = vec![
            vec![button(&format!("다른 기기에서 열기 {}", if on { "끄기" } else { "켜기" }), &codes[0])],
            vec![button("다른 컴퓨터 연결", &codes[1]), button("세션 고르기", &codes[2])],
            vec![button("설명 방식", &codes[3])],
        ];
        self.send_text(&lines.join("\n"), keyboard(rows)).await;
    }

    /// 붙인 컴퓨터 목록. 컴퓨터마다 해제 버튼, 아래에 Tailscale에서 찾기.
    pub(super) async fn show_peers(&self, note: Option<&str>) {
        let peers = self.peer_list().await;
        let mut lines: Vec<String> = note.map(|n| vec![n.to_string(), String::new()]).unwrap_or_default();
        lines.push("다른 컴퓨터 연결".to_string());
        if peers.is_empty() {
            lines.push("붙인 컴퓨터가 없어요.".to_string());
        } else {
            lines.extend(peers.iter().map(Self::peer_line));
        }
        let mut rows = Vec::new();
        for peer in peers.iter().filter(|p| !is_str(p.get("source"), "env")) {
            let name = string_or_empty(peer.get("name"));
            let n = self.state.lock().await.add_button(object([("kind", s("d")), ("name", s(&name))]));
            rows.push(vec![button(&format!("{name} 해제"), &format!("d:{n}"))]);
        }
        let n = self.state.lock().await.add_button(object([("kind", s("g"))]));
        rows.push(vec![button("Tailscale에서 찾기", &format!("g:{n}"))]);
        self.send_text(&lines.join("\n"), keyboard(rows)).await;
    }

    /// Tailscale에서 도슨트가 켜진 컴퓨터를 찾아 연결 버튼으로 보여 준다.
    pub(super) async fn show_found(&self) {
        let Some(app) = self.app() else { return };
        let found = match app.peers.discover().await {
            Ok(found) => found.as_array().cloned().unwrap_or_default(),
            Err(e) => {
                self.send_text(&format!("찾지 못했어요: {}\n그 컴퓨터에서 도슨트를 켜고 설정의 '다른 기기에서 열기'를 켜 두세요.", e.message), JsValue::Undefined).await;
                return;
            }
        };
        if found.is_empty() {
            self.send_text("도슨트가 켜진 Tailscale 기기를 찾지 못했어요. 그 컴퓨터에서 '다른 기기에서 열기'를 켜 두세요.", JsValue::Undefined).await;
            return;
        }
        let mut lines = vec!["Tailscale에서 찾은 도슨트".to_string()];
        lines.extend(found.iter().map(|p| format!("{}: v{}{}", string_or_empty(p.get("host")), string_or_empty(p.get("version")), if p.get("connected").truthy() { ", 연결됨" } else { "" })));
        let mut rows = Vec::new();
        for peer in found.iter().filter(|p| !p.get("connected").truthy()) {
            let record = object([("kind", s("a")), ("name", peer.get("name").clone()), ("url", peer.get("url").clone())]);
            let n = self.state.lock().await.add_button(record);
            rows.push(vec![button(&format!("{} 연결", string_or_empty(peer.get("host"))), &format!("a:{n}"))]);
        }
        let extra = if rows.is_empty() { JsValue::Undefined } else { keyboard(rows) };
        self.send_text(&lines.join("\n"), extra).await;
    }

    /// `t` 버튼: 다른 기기에서 열기를 켜고 끈다.
    pub(super) async fn toggle_tailscale(self: &Arc<Self>) {
        let Some(app) = self.app() else { return };
        let was_on = self.settings_info().await.get("tailscale").truthy();
        if let Err(e) = app.share.set(&app, !was_on).await {
            self.send_text(&format!("바꾸지 못했어요: {}", e.message), JsValue::Undefined).await;
            return;
        }
        self.show_settings(Some(&format!("다른 기기에서 열기를 {}.", if was_on { "껐어요" } else { "켰어요" }))).await;
    }

    /// `a`(연결) 와 `d`(해제) 버튼.
    pub(super) async fn change_peer(self: &Arc<Self>, record: &JsValue, connect: bool) {
        let Some(app) = self.app() else { return };
        let name = string_or_empty(record.get("name"));
        let url = if connect { record.get("url").clone() } else { JsValue::Null };
        if let Err(e) = app.peers.set(&app, &object([("name", s(&name)), ("url", url)])).await {
            let what = if connect { "연결하지" } else { "해제하지" };
            self.send_text(&format!("{what} 못했어요: {}", e.message), JsValue::Undefined).await;
            return;
        }
        self.show_peers(Some(&if connect { format!("{name} 연결했어요.") } else { format!("{name} 연결을 해제했어요.") })).await;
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
        let mut lines = Vec::new();
        for (name, task) in checks {
            lines.push(match task.await.ok().flatten() {
                None => format!("{name}: 버전을 확인하지 못했어요"),
                Some(version) if latest.is_some_and(|latest| is_newer(latest, &version)) => format!("{name}: v{version}, {name}에서 docent update 로 올려 주세요"),
                Some(version) => format!("{name}: v{version}"),
            });
        }
        lines
    }

    pub(super) async fn show_status(&self) {
        let mut profile = JsValue::Undefined;
        if let Some(app) = self.app() {
            match learning::profile(&app.store, &s(&self.profile_id())).await {
                Ok(found) => profile = found,
                Err(e) => self.log_error("프로필을 읽지 못했어요", &e.message),
            }
        }
        self.read_sessions().await;
        let explicit = self.state.lock().await.following().is_some_and(|(_, explicit)| explicit);
        let mut lines = vec![match self.current_title() {
            Some(title) => format!("따라가는 세션: {title} ({})", if explicit { "직접 고름" } else { "자동" }),
            None => "따라가는 세션: 없어요".to_string(),
        }];
        lines.extend(self.place_line());
        let name = if profile.get("name").truthy() { string_or_empty(profile.get("name")) } else { self.profile_id() };
        lines.push(format!("프로필: {name}, 미리 설명 {}", if profile.get("autoExplain").truthy() { "켜짐" } else { "꺼짐" }));
        lines.push(format!("설명 방식: {}", self.style_name().await));
        let (active, queued) = {
            let run = lock(&self.run);
            (usize::from(run.active.is_some()), run.queue.len())
        };
        lines.push(format!("진행 중 {active}개, 대기 {queued}개"));
        let mut all = vec![format!("버전: v{}", self.updates.version())];
        all.extend(lines);
        all.extend(self.peer_lines(None).await);
        self.send_text(&all.join("\n"), JsValue::Undefined).await;
    }
}

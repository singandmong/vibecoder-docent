//! 업데이트 알림과 `/update`(`app/telegram-bot.mjs` 의 업데이트, ADR 0072). 확인과 설치는 `UpdatePort` 로 부른다. 서버는 `crate::update` 의
//! `status`(이 컴퓨터 주소로 온 요청과 같은 판정)와 `perform`(HTTP 와 같은 설치 본체)을 쓰고, 시험은 가짜 포트를 꽂는다.
//! 설치는 서버를 연 이 컴퓨터의 주인만 버튼으로 시작한다. 버튼을 누르면 설치 표식을 먼저 저장하고(못 쓰면 설치하지 않는다), 시작을 알린 뒤 설치한다.
use std::pin::Pin;
use std::sync::{Arc, Weak};

use docent_core::i18n::{t, t_with};
use docent_core::js::JsValue;

use super::api::redact_token;
use super::bot::{Bot, button, keyboard, lock, now};
use crate::App;
use crate::jv::{object, s, string_or_empty};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 새 버전 확인 결과.
#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub available: bool,
    pub installable: bool,
    /// 올릴 수 없을 때의 이유.
    pub reason: Option<String>,
}

/// 설치를 시도한 결과. `updated` 가 거짓이면 이미 최신이거나 그 사이 더 새 버전이 나왔다.
#[derive(Clone, Debug)]
pub struct Installed {
    pub updated: bool,
    pub current: Option<String>,
    pub latest: Option<String>,
}

pub trait UpdatePort: Send + Sync {
    fn version(&self) -> String;
    fn check(&self, fresh: bool) -> BoxFuture<'_, Result<UpdateInfo, String>>;
    /// `expect` 가 지금 최신일 때만 설치한다.
    fn install(&self, expect: &str) -> BoxFuture<'_, Result<Installed, String>>;
}

/// 서버의 업데이트 확인과 설치.
pub struct AppUpdates(pub Weak<App>);

impl AppUpdates {
    fn app(&self) -> Result<Arc<App>, String> {
        self.0.upgrade().ok_or_else(|| "서버가 내려가는 중이에요".to_string())
    }
}

impl UpdatePort for AppUpdates {
    fn version(&self) -> String {
        self.0.upgrade().map(|_| docent_core::RELEASE.to_string()).unwrap_or_default()
    }

    fn check(&self, fresh: bool) -> BoxFuture<'_, Result<UpdateInfo, String>> {
        Box::pin(async move {
            let app = self.app()?;
            let status = crate::update::status(&app, true, fresh).await.map_err(|e| e.message_in(app.store.lang()).to_string())?;
            Ok(UpdateInfo {
                current: string_or_empty(status.get("current")),
                latest: string_or_empty(status.get("latest")),
                available: status.get("available").truthy(),
                installable: status.get("canInstall").truthy(),
                reason: status.get("reason").as_str().map(|r| r.to_utf8_lossy()),
            })
        })
    }

    fn install(&self, expect: &str) -> BoxFuture<'_, Result<Installed, String>> {
        let expect = expect.to_string();
        Box::pin(async move {
            let app = self.app()?;
            let result = crate::update::perform(&app, Some(&expect)).await.map_err(|e| e.message_in(app.store.lang()).to_string())?;
            let text = |key: &str| result.get(key).as_str().map(|v| v.to_utf8_lossy());
            Ok(Installed { updated: result.get("updated").truthy(), current: text("current"), latest: text("latest") })
        })
    }
}

impl Bot {
    /// 시작할 때 한 번: 버전이 바뀌었는지, 설치가 끝나지 않았는지 알린다. 알릴 말이 있으면 보내기에 성공했을 때만 기록한다.
    pub(super) async fn report_version(&self) {
        let version = self.updates.version();
        let (previous, pending) = {
            let state = self.state.lock().await;
            (state.version(), state.update())
        };
        let lang = self.lang();
        let text = match (&previous, &pending) {
            (Some(prev), _) if *prev != version => Some(t_with(lang, "tg.update.changed", &[("from", prev), ("to", &version)])),
            (_, Some((from, to, _))) if *from == version => Some(t_with(lang, "tg.update.unfinished", &[("to", to), ("version", &version)])),
            _ => None,
        };
        if let Some(text) = text
            && self.owner().is_some()
            && self.send_text(&text, JsValue::Undefined).await.is_none()
        {
            return;
        }
        {
            let mut state = self.state.lock().await;
            state.set_version(&version);
            state.set_update(None);
        }
        self.save().await;
    }

    /// 새 버전 알림. 설치할 수 있으면 버튼을 달고, 못 하면 이유를 적는다. 보냈을 때만 같은 버전을 다시 알리지 않는다.
    async fn send_update_notice(&self, info: &UpdateInfo, prefix: Option<&str>) -> Option<JsValue> {
        let lang = self.lang();
        let lead = prefix.map(|p| format!("{p} ")).unwrap_or_default();
        let mut lines = vec![format!("{lead}{}", t_with(lang, "tg.update.available", &[("latest", &info.latest), ("current", &info.current)]))];
        let mut extra = JsValue::Undefined;
        if info.installable {
            lines.push(t(lang, "tg.update.button_note").to_string());
            let n = self.state.lock().await.add_button(object([("kind", s("u")), ("version", s(&info.latest))]));
            extra = keyboard(vec![vec![button(t(lang, "tg.update.button"), &format!("u:{n}"))]]);
        } else {
            lines.push(t_with(lang, "tg.update.cannot", &[("reason", &info.reason.clone().unwrap_or_default())]));
        }
        lines.extend(self.peer_lines(Some(&info.latest)).await);
        let sent = self.send_text(&lines.join("\n"), extra).await;
        if sent.is_some() {
            self.state.lock().await.set_notified_version(&info.latest);
        }
        self.save().await;
        sent
    }

    async fn check_and_notify(&self) {
        let info = match self.updates.check(false).await {
            Ok(info) => info,
            Err(e) => {
                self.log_error("업데이트 확인", &e);
                return;
            }
        };
        if !info.available || self.state.lock().await.notified_version().as_deref() == Some(info.latest.as_str()) {
            return;
        }
        self.send_update_notice(&info, None).await;
    }

    /// 하루에 한 번 새 버전을 확인해 알린다. 주인이 없으면 확인하지 않는다.
    pub(super) async fn update_loop(self: Arc<Self>) {
        self.sleep(self.timing.update_first).await;
        while !self.stopped() {
            if self.owner().is_some() {
                self.check_and_notify().await;
            }
            self.sleep(self.timing.update).await;
        }
    }

    /// `/update`: 지금 새로 확인해 알린다.
    pub(super) async fn update_command(&self) {
        let info = match self.updates.check(true).await {
            Ok(info) => info,
            Err(e) => {
                self.send_text(&t_with(self.lang(), "tg.update.check_failed", &[("error", &redact_token(&e, &self.token))]), JsValue::Undefined).await;
                return;
            }
        };
        if !info.available {
            let mut lines = vec![t_with(self.lang(), "tg.update.latest", &[("version", &info.current)])];
            lines.extend(self.peer_lines(Some(&info.current)).await);
            self.send_text(&lines.join("\n"), JsValue::Undefined).await;
            return;
        }
        self.send_update_notice(&info, None).await;
    }

    /// `u` 버튼. 설치는 한 번에 하나, 성공하면 서버가 곧 끝나므로 막은 표시를 풀지 않는다.
    pub(super) async fn install_from_button(self: &Arc<Self>, version: &str) {
        let busy = std::mem::replace(&mut lock(&self.run).installing, true);
        if busy {
            self.send_text(t(self.lang(), "tg.update.busy"), JsValue::Undefined).await;
            return;
        }
        let handed_off = self.install(version).await;
        if !handed_off {
            lock(&self.run).installing = false;
        }
    }

    /// 설치를 넘겼으면 참.
    async fn install(&self, version: &str) -> bool {
        let lang = self.lang();
        let info = match self.updates.check(true).await {
            Ok(info) => info,
            Err(e) => {
                self.send_text(&t_with(lang, "tg.update.check_failed", &[("error", &redact_token(&e, &self.token))]), JsValue::Undefined).await;
                return false;
            }
        };
        if !info.available {
            self.send_text(&t_with(lang, "tg.update.already_latest", &[("version", &info.current)]), JsValue::Undefined).await;
            return false;
        }
        if info.latest != version {
            self.send_update_notice(&info, Some(t(lang, "tg.update.newer"))).await;
            return false;
        }
        if !info.installable {
            self.send_text(&t_with(lang, "tg.update.cannot", &[("reason", &info.reason.clone().unwrap_or_default())]), JsValue::Undefined).await;
            return false;
        }
        // 표식은 실패를 삼키는 save() 가 아니라 직접 쓴다. 못 쓰면 설치하지 않는다.
        let previous = self.state.lock().await.update();
        self.state.lock().await.set_update(Some((&self.updates.version(), &info.latest, now())));
        if let Err(e) = self.save_checked().await {
            // 이전 표식(예: 시작 보고를 못 보내 남은 것)을 지우지 않는다.
            self.state.lock().await.set_update(previous.as_ref().map(|(from, to, at)| (from.as_str(), to.as_str(), *at)));
            self.log_error("설치 표식을 저장하지 못했어요", &e.to_string());
            self.send_text(t(lang, "tg.update.mark_failed"), JsValue::Undefined).await;
            return false;
        }
        self.send_text(&t_with(lang, "tg.update.starting", &[("version", &info.latest)]), JsValue::Undefined).await;
        match self.updates.install(&info.latest).await {
            Err(e) => {
                self.state.lock().await.set_update(None);
                self.save().await;
                self.send_text(&t_with(lang, "tg.update.failed", &[("error", &redact_token(&e, &self.token))]), JsValue::Undefined).await;
                false
            }
            Ok(result) if !result.updated => {
                self.state.lock().await.set_update(None);
                self.save().await;
                if result.latest.as_deref() != Some(info.latest.as_str())
                    && let Ok(again) = self.updates.check(false).await
                    && again.available
                {
                    self.send_update_notice(&again, Some(t(lang, "tg.update.newer"))).await;
                    return false;
                }
                self.send_text(&t_with(lang, "tg.update.already_latest", &[("version", &result.current.unwrap_or(info.current))]), JsValue::Undefined).await;
                false
            }
            Ok(_) => true,
        }
    }
}

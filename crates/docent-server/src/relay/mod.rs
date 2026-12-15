//! 휴대폰 중계(relay). PC 신원과 기기 장부, 종단 암호화, 중계로 들어온 요청의 허용 경로, 중계 연결 워커(`client`).
//! `RelayManager` 는 `/api/relay*` 의 상태(켜짐, 연결 상태, 짝짓기 코드, 기기)와 워커를 가진다. 락은 짧게만 잡고 await 를 넘기지 않는다.
pub mod allowlist;
mod client;
pub mod crypto;
pub mod identity;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use docent_core::i18n::{Lang, t, t_with};
use docent_core::js::{JsValue, stringify};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::App;
use crate::error::{Error, Result};
use crate::jv::{arr, object, s};
use crypto::AuthPayload;
use identity::{Device, DeviceStore, PairingCode, PcIdentity};

/// 중계 규격의 바이트 필드는 모두 패딩 없는 base64url 이다. 패딩이나 남는 비트가 있으면 받지 않는다.
pub(crate) const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[derive(Default)]
struct Inner {
    enabled: bool,
    /// `connecting`, `connected`, `error`. 꺼져 있으면 보지 않는다.
    status: &'static str,
    error: Option<String>,
    /// 워커를 새로 띄울 때마다 하나 늘린다. 멈춘 워커의 늦은 상태 보고를 버린다.
    generation: u64,
    worker: Option<JoinHandle<()>>,
    identity: Option<Arc<PcIdentity>>,
    devices: Option<DeviceStore>,
    code: Option<PairingCode>,
    /// 기기 id 마다 열린 휴대폰 연결의 끊기 신호. 보내는 쪽을 버리면 그 연결이 4401 로 닫힌다.
    sessions: HashMap<String, Vec<watch::Sender<()>>>,
}

pub struct RelayManager {
    dir: PathBuf,
    relay_url: Option<String>,
    app_url: Option<String>,
    inner: Mutex<Inner>,
}

/// 장부는 처음 쓸 때 읽는다(켜지 않은 사용자의 상태 폴더에 파일을 만들지 않는다).
fn devices<'a>(slot: &'a mut Option<DeviceStore>, dir: &Path) -> io::Result<&'a mut DeviceStore> {
    let store = match slot.take() {
        Some(store) => store,
        None => DeviceStore::load(dir)?,
    };
    Ok(slot.insert(store))
}

fn identity(slot: &mut Option<Arc<PcIdentity>>, dir: &Path) -> io::Result<Arc<PcIdentity>> {
    let id = match slot.take() {
        Some(id) => id,
        None => Arc::new(PcIdentity::load_or_create(dir)?),
    };
    Ok(slot.insert(id).clone())
}

/// 화면에 내보내는 기기. 공개키는 내보내지 않는다.
fn device_json(d: &Device) -> JsValue {
    object([("id", s(&d.id)), ("name", s(&d.name)), ("pairedAt", JsValue::Number(d.created_at as f64)), ("lastSeenAt", JsValue::Number(d.last_seen_at as f64))])
}

/// 오프라인 표시 없이 바로 그리는 QR. XML 선언은 HTML 에 넣을 수 있게 뗀다.
fn qr_svg(text: &str) -> Option<String> {
    let svg = qrcode::QrCode::new(text.as_bytes()).ok()?.render::<qrcode::render::svg::Color>().min_dimensions(240, 240).build();
    Some(svg.strip_prefix(r#"<?xml version="1.0" standalone="yes"?>"#).map(str::to_string).unwrap_or(svg))
}

impl RelayManager {
    pub fn new(dir: PathBuf, relay_url: Option<String>, app_url: Option<String>) -> Self {
        Self { dir, relay_url, app_url, inner: Mutex::default() }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `GET /api/relay`.
    pub fn status(&self, lang: Lang) -> Result<JsValue> {
        let mut inner = self.lock();
        let list = arr(devices(&mut inner.devices, &self.dir)?.list().iter().map(device_json).collect());
        let now = now_ms();
        let code = inner.code.as_ref().filter(|c| c.is_live(now));
        let null_or = |v: Option<&str>| v.map_or(JsValue::Null, s);
        // QR 주소: 켜져 있고, 살아 있는 코드와 PWA 주소가 있을 때만.
        let offer = match (inner.enabled, code, &inner.identity, &self.app_url, &self.relay_url) {
            (true, Some(code), Some(id), Some(app_url), Some(relay_url)) => {
                let name = docent_core::session_view::local_host().unwrap_or_default();
                let json = object([
                    ("v", JsValue::Number(1.0)),
                    ("sid", s(&id.server_id)),
                    ("pub", s(&B64.encode(id.pub_raw))),
                    ("relay", s(relay_url)),
                    ("code", s(&code.code)),
                    ("name", s(&name)),
                ]);
                Some(format!("{app_url}/#offer={}", B64.encode(stringify(&json).unwrap_or_default())))
            }
            _ => None,
        };
        let status = if inner.enabled { inner.status } else { "off" };
        let error = inner.error.as_deref().filter(|_| status == "error").map(|e| t_with(lang, "server.relay.failed", &[("error", e)]));
        let mut out = object([
            ("enabled", JsValue::Bool(inner.enabled)),
            ("status", s(status)),
            ("error", null_or(error.as_deref())),
            ("relayUrl", null_or(self.relay_url.as_deref())),
            ("appUrl", null_or(self.app_url.as_deref())),
            ("serverId", null_or(inner.identity.as_ref().map(|i| i.server_id.as_str()))),
            ("offerUrl", null_or(offer.as_deref())),
            ("qrSvg", JsValue::Null),
            ("code", null_or(code.map(|c| c.code.as_str()))),
            ("codeExpiresAt", code.map_or(JsValue::Null, |c| JsValue::Number(c.expires_at as f64))),
            ("devices", list),
        ]);
        // QR 그리기는 락 밖에서 한다.
        drop(inner);
        if let (Some(svg), JsValue::Object(o)) = (offer.as_deref().and_then(qr_svg), &mut out) {
            o.set("qrSvg", s(&svg));
        }
        Ok(out)
    }

    /// `POST /api/relay {enabled}`. 켜고 끈 것은 config.json `relayEnabled` 에 남겨 다음 시작에도 따른다.
    pub async fn set_enabled(self: &Arc<Self>, app: &App, on: bool) -> Result<JsValue> {
        let lang = app.store.lang();
        if on && self.relay_url.is_none() {
            return Err(Error::new(400, t(lang, "server.relay.no_url")));
        }
        app.store.save_config(&object([("relayEnabled", JsValue::Bool(on))])).await?;
        if on {
            if let Err(err) = self.start(app) {
                let _ = app.store.save_config(&object([("relayEnabled", JsValue::Bool(false))])).await;
                return Err(err);
            }
        } else {
            self.stop();
        }
        self.status(lang)
    }

    /// 워커를 띄운다. 이미 돌고 있으면 그대로 둔다. 살아 있는 코드가 없으면 새로 만든다.
    pub(crate) fn start(self: &Arc<Self>, app: &App) -> Result<()> {
        let lang = app.store.lang();
        let Some(url) = self.relay_url.clone() else { return Err(Error::new(400, t(lang, "server.relay.no_url"))) };
        let Some(me) = app.me.get().cloned() else { return Err(Error::internal(t(lang, "server.routes.failed"))) };
        let mut inner = self.lock();
        let id = identity(&mut inner.identity, &self.dir)?;
        devices(&mut inner.devices, &self.dir)?;
        if !inner.code.as_ref().is_some_and(|c| c.is_live(now_ms())) {
            inner.code = Some(PairingCode::new(now_ms()));
        }
        inner.enabled = true;
        if inner.worker.as_ref().is_none_or(JoinHandle::is_finished) {
            inner.generation += 1;
            (inner.status, inner.error) = ("connecting", None);
            inner.worker = Some(client::spawn(self.clone(), me, id, url, inner.generation));
        }
        Ok(())
    }

    /// 워커와 열린 휴대폰 연결, 그 위의 요청과 스트림을 모두 멈춘다. 종료할 때도 부른다.
    pub fn stop(&self) {
        let mut inner = self.lock();
        inner.enabled = false;
        inner.code = None;
        inner.generation += 1;
        if let Some(worker) = inner.worker.take() {
            worker.abort();
        }
    }

    /// `POST /api/relay/code`. 앞 코드는 버린다.
    pub fn new_code(&self, lang: Lang) -> Result<JsValue> {
        self.lock().code = Some(PairingCode::new(now_ms()));
        self.status(lang)
    }

    /// `DELETE /api/relay/devices/:id`. 파일에서 지운 뒤 그 기기의 연결을 바로 끊는다(열린 SSE, NDJSON 도 함께).
    pub fn revoke(&self, id: &str, lang: Lang) -> Result<JsValue> {
        {
            let mut inner = self.lock();
            if !devices(&mut inner.devices, &self.dir)?.revoke(id)? {
                return Err(Error::new(404, t(lang, "server.relay.no_device")));
            }
            inner.sessions.remove(id);
        }
        self.status(lang)
    }

    /// 워커의 연결 상태 보고. 멈춘 워커(앞 세대)의 보고는 버린다.
    fn report(&self, generation: u64, status: &'static str, error: Option<String>) {
        let mut inner = self.lock();
        if inner.generation == generation {
            (inner.status, inner.error) = (status, error);
        }
    }

    /// `auth` 를 받아 줄지 정한다. 짝지은 기기이거나 살아 있는 코드가 맞으면 끊기 신호를 준다(해지하면 닫힌다).
    /// 판단과 끊기 신호 등록을 한 락 안에서 해 해지와 엇갈려도 끊기지 않은 연결이 남지 않는다. 장부를 디스크에 쓸 수 있어 비동기 작업자 밖에서 부른다.
    fn authorize(&self, auth: &AuthPayload) -> Option<watch::Receiver<()>> {
        let mut inner = self.lock();
        if !inner.enabled {
            return None;
        }
        let inner = &mut *inner;
        let now = now_ms();
        let store = devices(&mut inner.devices, &self.dir).ok()?;
        let id = match store.find_by_pub(&auth.dev_pub).map(|d| d.id.clone()) {
            Some(id) => {
                let _ = store.touch_last_seen_throttled(&id, now);
                id
            }
            None => {
                let input = auth.pair_code.as_deref()?;
                if !inner.code.as_mut()?.try_accept(input, now) {
                    return None;
                }
                let id = store.register(&auth.dev_pub, &auth.dev_name, now).ok()?.id.clone();
                inner.code = None;
                id
            }
        };
        let (tx, rx) = watch::channel(());
        inner.sessions.values_mut().for_each(|list| list.retain(|tx| !tx.is_closed()));
        inner.sessions.retain(|_, list| !list.is_empty());
        inner.sessions.entry(id).or_default().push(tx);
        Some(rx)
    }
}

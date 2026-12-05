//! 세션 지켜보기 구독 장부(`app/catalog.mjs` 의 `watch`, ADR 0075). 세션마다 감시기 하나를 모든 구독이 나눠 쓰고,
//! 구독이 하나도 남지 않으면 멈춘다. 늦게 들어온 구독은 재생 기록 24개를 past 표시로 받고, 세션당 16 과 전체 128 한도가 있다.
//! 시계와 제공자를 밖에서 받는 순수 장부라 타이머, 파일, 네트워크가 없다(P2 가 제공자를 붙인다).
//!
//! `SessionWatch` 는 계획 §10 의 이름 붙은 경계다. 2.0 의 세션 맡기 객체가 이 위에 얹힌다. 1.0 에서는 동작을 더하지 않는다.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use crate::errors::HttpError;
use crate::i18n::{Lang, t, t_with};
use crate::js::{JsObject, JsValue};

pub const LIVE_PER_SESSION: usize = 16;
pub const LIVE_TOTAL: usize = 128;
pub const LIVE_HISTORY: usize = 24;

/// 사건을 받는 쪽. 감시기가 부르고, 구독자가 받는다.
/// 늦은 구독의 재생은 장부 잠금 안에서 부르므로(새 사건과 순서가 섞이지 않게) 막히면 안 된다. 제한 없는 채널에 넣기처럼 바로 돌아와야 한다.
pub type Sender = Arc<dyn Fn(&JsValue) + Send + Sync>;
/// 감시기를 멈춘다.
pub type Stop = Box<dyn FnOnce() + Send>;

/// 세션 제공자 중 지켜보기에 필요한 부분(`app/catalog.mjs` 제공자 interface 의 `host`, `owns`, `check`, `watch`).
pub trait WatchProvider: Send + Sync {
    /// None 이면 이 컴퓨터, 아니면 다른 컴퓨터 이름.
    fn host(&self) -> Option<&str>;
    fn owns(&self, session_id: &str) -> bool;
    /// 이 제공자가 가질 수 없는 모양의 id 면 400.
    fn check(&self, session_id: &str) -> Result<(), HttpError>;
    /// 라이브 사건을 `send` 로 흘리고 멈추는 함수를 돌려준다.
    fn watch(&self, session_id: &str, send: Sender) -> Stop;
}

/// 구독 하나. `stop` 은 몇 번 불러도 한 번만 듣는다. 버려지면(Drop) 스스로 멈춘다.
pub struct Subscription(Box<dyn Fn() + Send + Sync>);

impl Subscription {
    pub fn stop(&self) {
        (self.0)()
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 세션 지켜보기 경계(계획 §10).
pub trait SessionWatch {
    /// 스트림을 열기 전에 자리가 있는지 본다. 모르는 제공자, 가질 수 없는 id 는 400, 자리가 없으면 503.
    fn check_watch(&self, session_id: &str) -> Result<(), HttpError>;
    fn watch(&self, session_id: &str, send: Sender) -> Result<Subscription, HttpError>;
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Data {
    subscribers: Vec<(u64, Sender)>,
    history: Vec<JsValue>,
}

struct Shared {
    data: Mutex<Data>,
    provider: Arc<dyn WatchProvider>,
    stop: Mutex<Option<Stop>>,
}

fn emit(shared: &Shared, ev: &JsValue) {
    let subscribers: Vec<Sender> = {
        let mut data = lock(&shared.data);
        if is_kind(ev, "warn") && ev.get("resolved").truthy() && ev.get("code").as_str().is_some() {
            // 풀린 경고(`resolved`): 같은 code 의 앞 경고를 장부에서 지워 새 구독이 재생받지 않게 한다. 이 알림은 지금 보는 화면에만 간다.
            let code = ev.get("code");
            data.history.retain(|h| !(is_kind(h, "warn") && h.get("code") == code));
        } else {
            data.history.push(ev.clone());
            let extra = data.history.len().saturating_sub(LIVE_HISTORY);
            data.history.drain(..extra);
        }
        data.subscribers.iter().map(|(_, s)| s.clone()).collect()
    };
    for send in subscribers {
        send(ev);
    }
}

struct State {
    providers: Vec<Arc<dyn WatchProvider>>,
    // ponytail: 세션 찾기는 선형이다(전체 128 구독이 상한). 넘길 일이 없다.
    watches: Vec<(String, Arc<Shared>)>,
    live: usize,
    next_subscription: u64,
}

pub struct WatchRegistry {
    state: Arc<Mutex<State>>,
    clock: Box<dyn Fn() -> String + Send + Sync>,
    /// 지금 언어(자리 없음 503 의 글). 기본은 ko.
    lang: Box<dyn Fn() -> Lang + Send + Sync>,
}

fn is_kind(ev: &JsValue, kind: &str) -> bool {
    ev.get("kind").as_str().is_some_and(|k| k.eq_str(kind))
}

/// 장부와 감시기는 알림(hello, warn)에 글 대신 카탈로그 키(`notice`)와 값(`values`)을 둔다(ADR 0095 4절).
/// 화면에 보낼 때마다 이 함수로 지금 언어의 `text` 를 만들어 키 자리에 넣는다. 늦게 붙은 화면도 장부의 같은 사건을 받으므로
/// 언어를 바꾼 뒤에 붙으면 새 언어로 받는다. 키가 없는 사건(다른 컴퓨터가 글로 보낸 알림, 카드)은 None.
pub fn render_notice(ev: &JsValue, lang: Lang) -> Option<JsValue> {
    let key = ev.get("notice").as_str()?.to_utf8_lossy();
    let JsValue::Object(fields) = ev else { return None };
    let values: Vec<(String, String)> = ev.get("values").as_object().map_or_else(Vec::new, |o| {
        o.iter().map(|(k, v)| (k.to_utf8_lossy(), v.as_str().map(|v| v.to_utf8_lossy()).unwrap_or_default())).collect()
    });
    let vars: Vec<(&str, &str)> = values.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut out = JsObject::new();
    for (k, v) in fields.iter() {
        if k.eq_str("notice") {
            out.set("text", JsValue::str(&t_with(lang, &key, &vars)));
        } else if !k.eq_str("values") {
            out.insert(k.clone(), v.clone());
        }
    }
    Some(JsValue::Object(out))
}

impl WatchRegistry {
    /// `clock` 은 지금 시각의 ISO 글(제공자가 바뀌어 감시가 끊길 때 알림의 `at`).
    pub fn new(providers: Vec<Arc<dyn WatchProvider>>, clock: impl Fn() -> String + Send + Sync + 'static) -> Self {
        let state = State { providers, watches: Vec::new(), live: 0, next_subscription: 0 };
        WatchRegistry { state: Arc::new(Mutex::new(state)), clock: Box::new(clock), lang: Box::new(|| Lang::Ko) }
    }

    /// 오류 글을 만들 때 읽는 지금 언어.
    pub fn with_lang(self, lang: impl Fn() -> Lang + Send + Sync + 'static) -> Self {
        WatchRegistry { lang: Box::new(lang), ..self }
    }

    /// 다른 컴퓨터 제공자만 바꾼다. 이 컴퓨터 제공자는 그대로 앞에 둔다. 빠진 제공자의 감시는 멈추고 지켜보던 화면에 알린다.
    pub fn replace_peers(&self, next: Vec<Arc<dyn WatchProvider>>) {
        let mut cut: Vec<(Option<Stop>, Vec<Sender>)> = Vec::new();
        {
            let mut st = lock(&self.state);
            st.providers.retain(|p| p.host().is_none());
            st.providers.extend(next);
            let providers = st.providers.clone();
            let mut kept = Vec::new();
            for (id, shared) in std::mem::take(&mut st.watches) {
                if providers.iter().any(|p| Arc::ptr_eq(p, &shared.provider)) {
                    kept.push((id, shared));
                    continue;
                }
                let subscribers = lock(&shared.data).subscribers.iter().map(|(_, s)| s.clone()).collect();
                cut.push((lock(&shared.stop).take(), subscribers));
            }
            st.watches = kept;
        }
        for (stop, subscribers) in cut {
            if let Some(stop) = stop {
                stop();
            }
            let notice = JsValue::object([
                ("kind", JsValue::str("warn")),
                ("notice", JsValue::str("live.notice.peers_changed")),
                ("at", JsValue::str(&(self.clock)())),
            ]);
            for send in subscribers {
                send(&notice);
            }
        }
    }
}

fn provider_of(st: &State, session_id: &str) -> Result<Arc<dyn WatchProvider>, HttpError> {
    let provider = st
        .providers
        .iter()
        .find(|p| p.owns(session_id))
        .ok_or_else(|| HttpError::new(400, "unknown provider"))?;
    provider.check(session_id)?;
    Ok(provider.clone())
}

fn check(st: &State, session_id: &str, lang: Lang) -> Result<Arc<dyn WatchProvider>, HttpError> {
    let provider = provider_of(st, session_id)?;
    let own = st
        .watches
        .iter()
        .find(|(id, _)| id == session_id)
        .map_or(0, |(_, e)| lock(&e.data).subscribers.len());
    if own >= LIVE_PER_SESSION || st.live >= LIVE_TOTAL {
        return Err(HttpError::new(503, t(lang, "live.busy")));
    }
    Ok(provider)
}

impl SessionWatch for WatchRegistry {
    fn check_watch(&self, session_id: &str) -> Result<(), HttpError> {
        check(&lock(&self.state), session_id, (self.lang)()).map(drop)
    }

    fn watch(&self, session_id: &str, send: Sender) -> Result<Subscription, HttpError> {
        let mut st = lock(&self.state);
        let provider = check(&st, session_id, (self.lang)())?;
        let existing = st.watches.iter().find(|(id, _)| id == session_id).map(|(_, e)| e.clone());
        let shared = match &existing {
            Some(shared) => shared.clone(),
            None => {
                let shared = Arc::new(Shared {
                    data: Mutex::new(Data::default()),
                    provider: provider.clone(),
                    stop: Mutex::new(None),
                });
                let weak: Weak<Shared> = Arc::downgrade(&shared);
                let emitter: Sender = Arc::new(move |ev| {
                    if let Some(shared) = weak.upgrade() {
                        emit(&shared, ev);
                    }
                });
                *lock(&shared.stop) = Some(provider.watch(session_id, emitter));
                st.watches.push((session_id.to_string(), shared.clone()));
                shared
            }
        };
        let id = st.next_subscription;
        st.next_subscription += 1;
        {
            let mut data = lock(&shared.data);
            if existing.is_some() {
                // 늦게 들어온 구독에게는 지나간 사건이므로 past 로 보낸다. hello 와 경고는 그대로.
                for ev in &data.history {
                    if is_kind(ev, "hello") || is_kind(ev, "warn") {
                        send(ev);
                    } else {
                        let mut past = ev.clone();
                        if let JsValue::Object(o) = &mut past {
                            o.set("past", JsValue::Bool(true));
                        }
                        send(&past);
                    }
                }
            }
            data.subscribers.push((id, send));
        }
        st.live += 1;
        drop(st);

        let (state, session, stopped) = (self.state.clone(), session_id.to_string(), AtomicBool::new(false));
        Ok(Subscription(Box::new(move || {
            if stopped.swap(true, Ordering::SeqCst) {
                return;
            }
            let stop = {
                let mut st = lock(&state);
                st.live -= 1;
                let empty = {
                    let mut data = lock(&shared.data);
                    data.subscribers.retain(|(sub, _)| *sub != id);
                    data.subscribers.is_empty()
                };
                // 연결이 바뀌어 이미 멈춘 감시라면 같은 세션의 새 감시를 지우지 않는다.
                match st.watches.iter().position(|(s, e)| *s == session && Arc::ptr_eq(e, &shared)) {
                    Some(at) if empty => {
                        st.watches.remove(at);
                        lock(&shared.stop).take()
                    }
                    _ => None,
                }
            };
            if let Some(stop) = stop {
                stop();
            }
        })))
    }
}

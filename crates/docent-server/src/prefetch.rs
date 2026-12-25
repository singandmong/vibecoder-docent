//! 세션 지켜보기와 미리 설명(`app/prefetch.mjs`, ADR 0031). 세션마다 감시기 하나를 화면 구독자와 미리 설명이 함께 쓴다.
//! 프로필이 세션을 열면 12시간(`WATCH_MS`) 동안 탭을 닫아도 새 사건 카드를 EASY 로 미리 설명한다.
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use docent_core::dialogue::{EVENT_REQUEST, focus_of_event};
use docent_core::evidence::source_hash;
use docent_core::js::JsValue;
use docent_core::watch::{SessionWatch, Sender, Subscription, WatchRegistry};
use tokio::sync::mpsc;

use crate::ask::Ask;
use crate::error::Result;
use crate::jv::{object, s, spread};
use crate::learning;
use crate::runner::Runner;
use crate::store::Store;

const WATCH_MS: Duration = Duration::from_secs(12 * 60 * 60);
const LIMIT: usize = 5;
const WINDOW: Duration = Duration::from_secs(10 * 60);
const RECENT_MAX: usize = 5;
const EXPIRE_EVERY: Duration = Duration::from_secs(60);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `auto-` + sha256(`프로필\n세션\n스레드`) 앞 32자.
pub fn prefetch_request_id(profile_id: &str, session_id: &str, thread: &str) -> String {
    format!("auto-{}", &source_hash(&format!("{profile_id}\n{session_id}\n{thread}"))[..32])
}

struct Subscriber {
    id: u64,
    profile_id: String,
    send: Sender,
}

struct Entry {
    subscribers: Vec<Subscriber>,
    /// 프로필 → 감시 만료 시각. 넣은 차례를 지킨다(JS `Map`).
    watchers: Vec<(String, Instant)>,
    recent: VecDeque<JsValue>,
    scheduled: HashSet<String>,
    hello: Option<JsValue>,
    /// 카탈로그 감시 구독. 읽지 않고 들고만 있다. 항목이 지워지면(버려지면) 감시가 멈춘다.
    _watch: Subscription,
}

impl Entry {
    fn watch_until(&mut self, profile_id: &str, until: Instant) {
        match self.watchers.iter_mut().find(|(p, _)| p == profile_id) {
            Some(w) => w.1 = until,
            None => self.watchers.push((profile_id.to_string(), until)),
        }
    }

    fn send_to(&self, profile_id: Option<&str>, ev: &JsValue) {
        for sub in self.subscribers.iter().filter(|sub| profile_id.is_none_or(|p| sub.profile_id == p)) {
            (sub.send)(ev);
        }
    }
}

#[derive(Default)]
struct State {
    sessions: HashMap<String, Entry>,
    /// 프로필별 10분 창 안의 미리 설명 예약 시각. 예약 시점에 세야 몰려온 사건도 상한을 지킨다.
    starts: HashMap<String, VecDeque<Instant>>,
    next_id: u64,
}

impl State {
    fn used(&mut self, profile_id: &str) -> usize {
        let starts = self.starts.entry(profile_id.to_string()).or_default();
        while starts.front().is_some_and(|at| at.elapsed() >= WINDOW) {
            starts.pop_front();
        }
        starts.len()
    }
}

pub struct Hub {
    state: Mutex<State>,
    watch: Arc<WatchRegistry>,
    ask: Arc<Ask<Runner>>,
    store: Arc<Store>,
    this: Weak<Hub>,
}

/// 화면 구독 하나. 버리면 끊고 그 프로필의 감시를 12시간 더 둔다.
pub struct HubSubscription {
    hub: Weak<Hub>,
    session_id: String,
    profile_id: String,
    id: u64,
}

impl Drop for HubSubscription {
    fn drop(&mut self) {
        let Some(hub) = self.hub.upgrade() else { return };
        let mut st = lock(&hub.state);
        if let Some(entry) = st.sessions.get_mut(&self.session_id) {
            entry.subscribers.retain(|sub| sub.id != self.id);
            entry.watch_until(&self.profile_id, Instant::now() + WATCH_MS);
        }
    }
}

impl Hub {
    /// tokio 런타임 안에서 부른다(만료 타이머).
    pub fn new(watch: Arc<WatchRegistry>, ask: Arc<Ask<Runner>>, store: Arc<Store>) -> Arc<Self> {
        let hub = Arc::new_cyclic(|this| Hub { state: Mutex::default(), watch, ask, store, this: this.clone() });
        let weak = Arc::downgrade(&hub);
        tokio::spawn(async move {
            let mut timer = tokio::time::interval_at(tokio::time::Instant::now() + EXPIRE_EVERY, EXPIRE_EVERY);
            loop {
                timer.tick().await;
                let Some(hub) = weak.upgrade() else { return };
                hub.expire();
            }
        });
        hub
    }

    fn expire(&self) {
        let now = Instant::now();
        let mut st = lock(&self.state);
        st.sessions.retain(|_, entry| {
            entry.watchers.retain(|(_, until)| *until > now);
            !entry.subscribers.is_empty() || !entry.watchers.is_empty()
        });
    }

    /// 세션 항목을 만들고 카탈로그 감시를 붙인다. 사건은 한 줄로(`chain`) 처리해 순서를 지킨다.
    fn ensure<'a>(&self, st: &'a mut State, session_id: &str) -> Result<&'a mut Entry> {
        if !st.sessions.contains_key(session_id) {
            let (tx, mut rx) = mpsc::unbounded_channel::<JsValue>();
            let send: Sender = Arc::new(move |ev| {
                let _ = tx.send(ev.clone());
            });
            let watch = self.watch.watch(session_id, send)?;
            st.sessions.insert(
                session_id.to_string(),
                Entry { subscribers: Vec::new(), watchers: Vec::new(), recent: VecDeque::new(), scheduled: HashSet::new(), hello: None, _watch: watch },
            );
            let (hub, session) = (self.this.clone(), session_id.to_string());
            tokio::spawn(async move {
                while let Some(ev) = rx.recv().await {
                    let Some(hub) = hub.upgrade() else { return };
                    hub.handle(&session, ev).await;
                }
            });
        }
        Ok(st.sessions.get_mut(session_id).expect("just ensured"))
    }

    /// 화면 구독. 최근 카드를 past 로 먼저 보내고 이후 사건을 보낸다.
    pub fn subscribe(&self, session_id: &str, profile_id: &str, send: Sender) -> Result<HubSubscription> {
        let mut st = lock(&self.state);
        let fresh = !st.sessions.contains_key(session_id);
        let id = st.next_id;
        st.next_id += 1;
        let entry = self.ensure(&mut st, session_id)?;
        entry.watch_until(profile_id, Instant::now() + WATCH_MS);
        if !fresh {
            for card in &entry.recent {
                send(&with(card, [("ask", JsValue::Null), ("autoState", s("past"))]));
            }
            if let Some(hello) = &entry.hello {
                send(hello);
            }
        }
        entry.subscribers.push(Subscriber { id, profile_id: profile_id.to_string(), send });
        Ok(HubSubscription { hub: self.this.clone(), session_id: session_id.to_string(), profile_id: profile_id.to_string(), id })
    }

    /// `{used, queued, limit}`.
    pub fn status(&self, profile_id: &str) -> JsValue {
        let used = lock(&self.state).used(profile_id);
        object([("used", JsValue::Number(used as f64)), ("queued", JsValue::Number(self.ask.waiting(profile_id) as f64)), ("limit", JsValue::Number(LIMIT as f64))])
    }

    /// 이 세션을 보고 있는 같은 프로필 화면에 알린다(예: 뒤에서 끝난 학습 분류).
    pub fn notify(&self, session_id: &str, profile_id: &str, payload: &JsValue) {
        if let Some(entry) = lock(&self.state).sessions.get(session_id) {
            entry.send_to(Some(profile_id), payload);
        }
    }

    async fn handle(&self, session_id: &str, ev: JsValue) {
        let carded = (kind_is(&ev, "question") || kind_is(&ev, "assistant") || kind_is(&ev, "alert")) && ev.get("sub").truthy() && ev.get("text").as_str().is_some_and(|t| !t.trim().is_empty());
        if !carded {
            let mut st = lock(&self.state);
            let Some(entry) = st.sessions.get_mut(session_id) else { return };
            if kind_is(&ev, "hello") {
                entry.hello = Some(ev.clone());
            }
            entry.send_to(None, &ev);
            return;
        }
        let mut plain = spread(&ev);
        plain.remove("ask");
        plain.remove("autoState");
        let plain = JsValue::Object(plain);
        let (focus, thread) = focus_of_event(&plain);
        let card = with(&plain, [("focus", focus), ("thread", s(&thread))]);
        let profiles: Vec<String> = {
            let mut st = lock(&self.state);
            let Some(entry) = st.sessions.get_mut(session_id) else { return };
            entry.recent.push_back(with(&card, [("past", JsValue::Bool(true))]));
            if entry.recent.len() > RECENT_MAX {
                entry.recent.pop_front();
            }
            let mut profiles: Vec<String> = entry.watchers.iter().map(|(p, _)| p.clone()).collect();
            for sub in &entry.subscribers {
                if !profiles.contains(&sub.profile_id) {
                    profiles.push(sub.profile_id.clone());
                }
            }
            profiles
        };
        for profile_id in profiles {
            let decorated = self.decorate(&profile_id, session_id, &card, &thread).await;
            if let Some(entry) = lock(&self.state).sessions.get(session_id) {
                entry.send_to(Some(&profile_id), &decorated);
            }
        }
    }

    async fn decorate(&self, profile_id: &str, session_id: &str, card: &JsValue, thread: &str) -> JsValue {
        if card.get("past").truthy() {
            return with(card, [("ask", JsValue::Null), ("autoState", s("past"))]);
        }
        // 알림은 잦을 수 있어 누를 때만 설명한다. 토큰과 시간당 한도를 쓰지 않는다.
        if kind_is(card, "alert") {
            return with(card, [("ask", JsValue::Null)]);
        }
        let auto_explain = learning::profile(&self.store, &s(profile_id)).await.is_ok_and(|p| p.get("autoExplain").truthy());
        if !auto_explain {
            return with(card, [("ask", JsValue::Null), ("autoState", s("disabled"))]);
        }
        let request_id = prefetch_request_id(profile_id, session_id, thread);
        let question = match card.get("sub").as_str() {
            Some(sub) if sub.eq_str("question") => s(EVENT_REQUEST[0]),
            Some(sub) if sub.eq_str("result") => s(EVENT_REQUEST[1]),
            Some(sub) if sub.eq_str("plan") => s(EVENT_REQUEST[2]),
            _ => JsValue::Undefined,
        };
        let display = docent_core::i18n::t(self.store.lang(), "action.explain");
        let ask = object([("requestId", s(&request_id)), ("question", question.clone()), ("display", s(display)), ("difficulty", s("EASY"))]);
        let key = format!("{profile_id}\n{request_id}");
        {
            let mut st = lock(&self.state);
            let scheduled = st.sessions.get(session_id).is_some_and(|e| e.scheduled.contains(&key));
            if self.ask.has(profile_id, &request_id) || scheduled {
                return with(card, [("ask", ask), ("autoState", s("duplicate"))]);
            }
            if st.used(profile_id) >= LIMIT {
                return with(card, [("ask", JsValue::Null), ("autoState", s("limited"))]);
            }
            if let Some(entry) = st.sessions.get_mut(session_id) {
                entry.scheduled.insert(key);
            }
            st.starts.entry(profile_id.to_string()).or_default().push_back(Instant::now());
        }
        // 작업이 등록된 뒤에 카드를 보내야 브라우저가 같은 요청으로 붙을 수 있다.
        let input = object([
            ("id", s(session_id)),
            ("profileId", s(profile_id)),
            ("question", question),
            ("focus", card.get("focus").clone()),
            ("auto", JsValue::Bool(true)),
            ("difficulty", s("EASY")),
            ("requestId", s(&request_id)),
        ]);
        if let Err(e) = self.ask.open(&input).await {
            eprintln!("docent: 미리 설명을 예약하지 못했어요 ({})", e.message);
            return with(card, [("ask", JsValue::Null), ("autoState", s("disabled"))]);
        }
        with(card, [("ask", ask), ("autoState", s("queued"))])
    }
}

fn kind_is(ev: &JsValue, kind: &str) -> bool {
    ev.get("kind").as_str().is_some_and(|k| k.eq_str(kind))
}

fn with(ev: &JsValue, extra: impl IntoIterator<Item = (&'static str, JsValue)>) -> JsValue {
    let mut out = spread(ev);
    for (k, v) in extra {
        out.set(k, v);
    }
    JsValue::Object(out)
}

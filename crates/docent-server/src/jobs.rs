//! 설명 작업(`app/jobs.mjs`, ADR 0029). 요청 하나 = 작업 하나. 같은 requestId 로 다시 오면 진행 중인 작업에 붙는다.
//! 작업은 대기 → 분류 → 설명 → 완료·실패·중단 순서로 흐르고, 구독자에게 줄 단위 이벤트(`{type, ...}`)를 보낸다.
use std::sync::{Arc, Mutex};

use docent_core::js::JsValue;
use tokio::sync::{mpsc, watch};

use crate::error::{Error, Result};
use crate::jv::{object, s, set};
use crate::runner::{Abort, Signal};

/// 작업이 화면에 알려 주는 요청 정보.
#[derive(Clone)]
pub struct Meta {
    pub profile_id: String,
    pub session_id: String,
    pub request_id: String,
    pub question: String,
    /// `{label, text}` 또는 null.
    pub focus: JsValue,
    pub thread: String,
    pub auto: bool,
    pub difficulty: Option<String>,
    pub style: Option<String>,
}

pub type SteerHandler = Arc<dyn Fn(String) + Send + Sync>;

struct State {
    stage: &'static str,
    text: String,
    steers: Vec<String>,
    steer_handler: Option<SteerHandler>,
    terminal: Option<JsValue>,
    subscribers: Vec<mpsc::UnboundedSender<JsValue>>,
}

pub struct Job {
    pub key: String,
    pub signature: String,
    pub meta: Meta,
    pub signal: Signal,
    abort: Abort,
    st: Mutex<State>,
    done: watch::Sender<Option<Result<JsValue>>>,
}

fn line_type(line: &JsValue) -> String {
    crate::jv::string_or_empty(line.get("type"))
}

impl Job {
    pub fn emit(&self, line: JsValue) {
        let mut st = self.st.lock().expect("job");
        if st.terminal.is_some() {
            return;
        }
        match line_type(&line).as_str() {
            "delta" => st.text.push_str(&crate::jv::string_or_empty(line.get("text"))),
            "reset" => st.text.clear(),
            "stage" => st.stage = if crate::jv::is_str(line.get("stage"), "planning") { "planning" } else { "explaining" },
            "answer" | "error" | "cancelled" => st.terminal = Some(line.clone()),
            _ => {}
        }
        st.subscribers.retain(|tx| tx.send(line.clone()).is_ok());
        // 끝난 작업의 구독은 닫는다(스트림이 끝난다).
        if st.terminal.is_some() {
            st.subscribers.clear();
        }
    }

    pub fn stage(&self, stage: &'static str) {
        self.emit(object([("type", s("stage")), ("stage", s(stage))]));
    }

    /// 지금까지의 상태를 먼저 받고 이후 이벤트를 받는다. 끝난 작업이면 끝 줄 하나.
    pub fn subscribe(&self) -> mpsc::UnboundedReceiver<JsValue> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut st = self.st.lock().expect("job");
        if let Some(terminal) = &st.terminal {
            let _ = tx.send(terminal.clone());
            return rx;
        }
        let _ = tx.send(if st.stage == "queued" { object([("type", s("queued"))]) } else { object([("type", s("stage")), ("stage", s(st.stage))]) });
        if !st.text.is_empty() {
            let _ = tx.send(object([("type", s("delta")), ("text", s(&st.text))]));
        }
        st.subscribers.push(tx);
        rx
    }

    /// 진행 중이던 작업이었으면 참.
    pub fn cancel(&self) -> bool {
        if self.st.lock().expect("job").terminal.is_some() {
            return false;
        }
        self.abort.abort();
        true
    }

    /// 설명 중이면 바로 대화에 넣고, 분류 중이면 설명을 시작할 때 합친다.
    pub fn steer(&self, message: String) -> bool {
        let handler = {
            let mut st = self.st.lock().expect("job");
            if st.terminal.is_some() {
                return false;
            }
            st.steers.push(message.clone());
            st.steer_handler.clone()
        };
        if let Some(handler) = handler {
            handler(message.clone());
        }
        self.emit(object([("type", s("steer")), ("message", s(&message))]));
        true
    }

    pub fn set_steer_handler(&self, handler: Option<SteerHandler>) {
        self.st.lock().expect("job").steer_handler = handler;
    }

    pub fn steers(&self) -> Vec<String> {
        self.st.lock().expect("job").steers.clone()
    }

    pub fn stage_name(&self) -> &'static str {
        self.st.lock().expect("job").stage
    }

    pub fn text(&self) -> String {
        self.st.lock().expect("job").text.clone()
    }

    /// 작업의 끝. 중단이면 `cancelled` 오류.
    pub async fn done(&self) -> Result<JsValue> {
        let mut rx = self.done.subscribe();
        let out = rx.wait_for(Option::is_some).await.expect("job keeps its sender");
        out.clone().expect("checked")
    }
}

#[derive(Default)]
pub struct Jobs(Arc<Mutex<Vec<Arc<Job>>>>);

impl Jobs {
    pub fn start<F, Fut>(&self, key: String, signature: String, meta: Meta, run: F) -> Arc<Job>
    where
        F: FnOnce(Arc<Job>) -> Fut,
        Fut: Future<Output = Result<JsValue>> + Send + 'static,
    {
        let (abort, signal) = Abort::new();
        let job = Arc::new(Job {
            key,
            signature,
            meta,
            signal,
            abort,
            st: Mutex::new(State { stage: "queued", text: String::new(), steers: vec![], steer_handler: None, terminal: None, subscribers: vec![] }),
            done: watch::channel(None).0,
        });
        self.0.lock().expect("jobs").push(job.clone());
        let work = run(job.clone());
        let (registry, mine) = (self.0.clone(), job.clone());
        tokio::spawn(async move {
            let out = match work.await {
                Ok(answer) => {
                    mine.emit(object([("type", s("answer")), ("answer", answer.clone())]));
                    Ok(answer)
                }
                Err(e) if e.cancelled || mine.signal.aborted() => {
                    mine.emit(object([("type", s("cancelled"))]));
                    Err(Error::cancelled())
                }
                Err(e) => {
                    let mut line = object([("type", s("error"))]);
                    set(&mut line, "status", JsValue::Number(f64::from(e.status)));
                    set(&mut line, "error", s(&e.message));
                    mine.emit(line);
                    Err(e)
                }
            };
            registry.lock().expect("jobs").retain(|j| !Arc::ptr_eq(j, &mine));
            mine.done.send_replace(Some(out));
        });
        job
    }

    pub fn get(&self, key: &str) -> Option<Arc<Job>> {
        self.0.lock().expect("jobs").iter().find(|j| j.key == key).cloned()
    }

    /// 진행 중 작업(들어온 순서).
    pub fn list(&self, filter: impl Fn(&Meta) -> bool) -> Vec<Arc<Job>> {
        self.0.lock().expect("jobs").iter().filter(|j| filter(&j.meta)).cloned().collect()
    }
}

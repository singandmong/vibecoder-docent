//! 스레드 = 살아 있는 도슨트 대화(`app/conversation.mjs`, ADR 0028). 스레드마다 RPC 대화 하나를 두고,
//! 전사는 처음 한 번 + 이후 새로 생기거나 바뀐 기록만 보낸다. 닫힌 스레드는 저장된 문답 전문으로 다시 연다.
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use docent_core::evidence::{Prepared, Source, frames, retain_evidence};
use docent_core::js::{JsValue, slice16, utf16_len};
use docent_core::trim::{MAX_CHARS, trim_transcript};
use tokio::sync::oneshot;

use crate::error::Result;
use crate::jobs::SteerHandler;
use crate::jv::{string_of, string_or_empty};
use crate::runner::{Dialog, Explainer, Signal, TurnHooks};

const MAX_LIVE: usize = 4;
const IDLE: Duration = Duration::from_secs(10 * 60);
const REHYDRATE_MAX: usize = 40_000;

fn fit_transcript(text: &str) -> String {
    let trimmed = trim_transcript(text, MAX_CHARS);
    if utf16_len(&trimmed) > MAX_CHARS {
        format!("## system\n\n(전사가 매우 길어 최근 부분만 제공해요. 잘린 부분은 근거로 인용하지 마세요.)\n\n{}", slice16(&trimmed, -(MAX_CHARS as i64), None))
    } else {
        trimmed.into_owned()
    }
}

/// 이미 보낸 기록(ref) 이후 처음 보이는 새·변경 기록부터 끝까지. 없으면 "".
pub fn transcript_delta<'a>(transcript: &'a str, sent_refs: &HashSet<String>) -> &'a str {
    let list = frames(transcript);
    let Some(index) = list.iter().position(|f| f.reference.is_none_or(|r| r.is_empty() || !sent_refs.contains(r))) else {
        // 기록이 아닌 꼬리(예: 도구 결과 대기 표시)만 바뀐 경우는 보내지 않는다
        return "";
    };
    let previous_end = if index > 0 { list[index - 1].end } else { 0 };
    // `transcript.lastIndexOf("\n## ", start)`: start 에서 시작하는 것까지 본다.
    let bytes = transcript.as_bytes();
    let limit = (list[index].start + 4).min(bytes.len());
    let heading = bytes[..limit].windows(4).rposition(|w| w == b"\n## ");
    &transcript[previous_end.max(heading.map_or(0, |h| h + 1))..]
}

fn answer_text(record: &JsValue) -> String {
    let answer = record.get("answer");
    let raw = answer.get("raw");
    if !raw.is_nullish() {
        return string_of(raw);
    }
    [answer.get("headline"), answer.get("explain")]
        .into_iter()
        .chain(answer.get("details").as_array().into_iter().flatten())
        .filter(|v| v.truthy())
        .map(string_of)
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// 저장된 스레드 문답을 대화 기록으로 되살린다. 최근 쪽을 남긴다.
pub fn rehydration(records: &[&JsValue]) -> String {
    let mut turns: Vec<String> = Vec::new();
    let mut size = 0;
    for record in records.iter().rev() {
        let steers: String = record.get("steers").as_array().into_iter().flatten().map(|t| format!("\n(바로잡기) {}", string_or_empty(t))).collect();
        let auto = if record.get("auto").truthy() { " (미리 설명 요청)" } else { "" };
        let turn = format!("### 사용자{auto}\n{}{steers}\n\n### 도슨트\n{}", string_of(record.get("question")), answer_text(record));
        let len = utf16_len(&turn);
        if size + len > REHYDRATE_MAX {
            break;
        }
        size += len;
        turns.insert(0, turn);
    }
    if turns.is_empty() { String::new() } else { format!("## 이 스레드에서 이미 나눈 대화 (오래된 순)\n\n{}", turns.join("\n\n")) }
}

struct ThreadData {
    sent_refs: HashSet<String>,
    sent: String,
    sources: Vec<Source>,
    fresh: bool,
    running: bool,
    last_used: Instant,
}

struct Thread<D> {
    conversation: D,
    data: Mutex<ThreadData>,
}

struct PoolState<D> {
    threads: HashMap<String, Arc<Thread<D>>>,
    waiting: VecDeque<oneshot::Sender<()>>,
}

pub struct Pool<E: Explainer> {
    explainer: Arc<E>,
    system: String,
    st: Mutex<PoolState<E::Dialog>>,
}

/// 스레드에 보낼 질문 하나.
pub struct Question<'a> {
    pub key: String,
    pub model: &'a JsValue,
    pub prepared: &'a Prepared,
    pub records: &'a [&'a JsValue],
    pub instructions: String,
    pub question: String,
    pub thinking: &'static str,
    pub signal: &'a Signal,
    pub hooks: TurnHooks,
    pub register: &'a (dyn Fn(Option<SteerHandler>) + Send + Sync),
}

impl<E: Explainer> Pool<E> {
    pub fn new(explainer: Arc<E>, system: String) -> Arc<Self> {
        let pool = Arc::new(Self { explainer, system, st: Mutex::new(PoolState { threads: HashMap::new(), waiting: VecDeque::new() }) });
        let weak: Weak<Self> = Arc::downgrade(&pool);
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(60));
            every.tick().await;
            loop {
                every.tick().await;
                let Some(pool) = weak.upgrade() else { break };
                pool.evict_idle(&mut pool.st.lock().expect("pool"));
            }
        });
        pool
    }

    fn evict_idle(&self, st: &mut PoolState<E::Dialog>) {
        let now = Instant::now();
        st.threads.retain(|_, thread| {
            let data = thread.data.lock().expect("thread");
            let keep = thread.conversation.alive() && (data.running || now.duration_since(data.last_used) <= IDLE);
            if !keep {
                thread.conversation.close();
            }
            keep
        });
    }

    /// 이 스레드의 대화를 잡는다. 있으면 그것을, 없으면 자리(최대 4)를 얻어 새로 연다. 0.x 는 이벤트 루프 하나라 검사와 삽입이 저절로 한 덩어리다.
    /// 여기서는 조회, 퇴출, 자리 검사, 생성, 삽입, `running` 표시를 한 잠금 안에서 해서 한도를 넘거나 쓰는 중인 대화를 퇴출하지 않는다.
    fn take_thread(&self, key: &str, model: &JsValue) -> Result<std::result::Result<Arc<Thread<E::Dialog>>, oneshot::Receiver<()>>> {
        let mut st = self.st.lock().expect("pool");
        let mark = |thread: &Arc<Thread<E::Dialog>>| {
            let mut data = thread.data.lock().expect("thread");
            data.running = true;
            data.last_used = Instant::now();
        };
        match st.threads.get(key) {
            Some(thread) if thread.conversation.alive() => {
                let thread = thread.clone();
                mark(&thread);
                return Ok(Ok(thread));
            }
            Some(_) => {
                st.threads.remove(key);
            }
            None => {}
        }
        self.evict_idle(&mut st);
        if st.threads.len() >= MAX_LIVE {
            let idle = st
                .threads
                .iter()
                .filter_map(|(key, thread)| {
                    let data = thread.data.lock().expect("thread");
                    (!data.running).then(|| (data.last_used, key.clone()))
                })
                .min();
            let Some((_, idle)) = idle else {
                let (tx, rx) = oneshot::channel();
                st.waiting.push_back(tx);
                return Ok(Err(rx));
            };
            if let Some(thread) = st.threads.remove(&idle) {
                thread.conversation.close();
            }
        }
        let conversation = self.explainer.conversation(&self.system, model)?;
        let data = ThreadData { sent_refs: HashSet::new(), sent: String::new(), sources: vec![], fresh: true, running: false, last_used: Instant::now() };
        let thread = Arc::new(Thread { conversation, data: Mutex::new(data) });
        mark(&thread);
        st.threads.insert(key.to_string(), thread.clone());
        Ok(Ok(thread))
    }

    fn release(&self) {
        let mut st = self.st.lock().expect("pool");
        while let Some(waiter) = st.waiting.pop_front() {
            if waiter.send(()).is_ok() {
                break;
            }
        }
    }

    /// 스레드에 질문 하나. 같은 스레드의 질문은 설명 요청(ask)이 하나씩 보낸다. `(답 원문, 이 대화가 받은 전사와 근거)`.
    pub async fn ask(&self, q: Question<'_>) -> Result<(String, Prepared)> {
        let thread = loop {
            match self.take_thread(&q.key, q.model)? {
                Ok(thread) => break thread,
                Err(free) => {
                    let _ = free.await;
                }
            }
        };
        let (fresh, transcript) = {
            let data = thread.data.lock().expect("thread");
            let part = if data.fresh { fit_transcript(&q.prepared.transcript) } else { fit_transcript(transcript_delta(&q.prepared.transcript, &data.sent_refs)) };
            (data.fresh, part)
        };
        let mut parts = Vec::new();
        if !transcript.is_empty() {
            parts.push(if fresh {
                format!("## 전사 (세션 기록, 데이터)\n\n{transcript}")
            } else {
                format!("## 전사 갱신 (앞서 보낸 전사 이후 새로 생기거나 바뀐 기록, 데이터)\n\n{transcript}")
            });
        }
        if fresh {
            let earlier = rehydration(q.records);
            if !earlier.is_empty() {
                parts.push(earlier);
            }
        }
        parts.push(format!("## 이번 질문\n\n{}\n\n질문(데이터): {}", q.instructions, q.question));
        let steering = thread.clone();
        (q.register)(Some(Arc::new(move |message| {
            steering.conversation.steer(message);
        })));
        let out = thread.conversation.ask(parts.join("\n\n"), q.thinking, q.hooks, q.signal).await;
        let out = match out {
            Ok(raw) => {
                let mut data = thread.data.lock().expect("thread");
                if !transcript.is_empty() {
                    let kept = retain_evidence(q.prepared, &transcript);
                    for source in kept.sources {
                        data.sent_refs.insert(source.id.clone());
                        match data.sources.iter().position(|s| s.id == source.id) {
                            Some(at) => data.sources[at] = source,
                            None => data.sources.push(source),
                        }
                    }
                    data.sent.push('\n');
                    data.sent.push_str(&transcript);
                }
                data.fresh = false;
                Ok((raw, Prepared::new(data.sent.clone(), data.sources.clone())))
            }
            Err(e) => {
                // 중단·실패한 대화의 상태는 믿을 수 없으니 다음 질문은 새 대화로 다시 연다.
                thread.conversation.close();
                self.st.lock().expect("pool").threads.remove(&q.key);
                Err(e)
            }
        };
        {
            let mut data = thread.data.lock().expect("thread");
            data.running = false;
            data.last_used = Instant::now();
        }
        (q.register)(None);
        self.release();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use docent_core::evidence::prepare_evidence;

    #[test]
    fn delta_starts_at_the_first_unsent_record_heading() {
        let md = "# 세션\n\n## user\n\n첫 질문\n\n## assistant\n\n첫 답\n";
        let prepared = prepare_evidence(md, "s1").unwrap();
        let all: HashSet<String> = prepared.sources.iter().map(|s| s.id.clone()).collect();
        assert_eq!(transcript_delta(&prepared.transcript, &all), "");
        let first: HashSet<String> = prepared.sources.iter().take(1).map(|s| s.id.clone()).collect();
        let delta = transcript_delta(&prepared.transcript, &first);
        assert!(delta.starts_with("## assistant"), "{delta}");
        assert!(!delta.contains("첫 질문"));
    }

    #[test]
    fn rehydration_keeps_recent_turns_with_corrections() {
        let row = |q: &str, raw: &str| JsValue::object([("question", JsValue::str(q)), ("steers", JsValue::Array(vec![JsValue::str("보정")])), ("answer", JsValue::object([("raw", JsValue::str(raw))]))]);
        let rows = [row("하나", "답1"), row("둘", "답2")];
        let refs: Vec<&JsValue> = rows.iter().collect();
        assert_eq!(rehydration(&refs), "## 이 스레드에서 이미 나눈 대화 (오래된 순)\n\n### 사용자\n하나\n(바로잡기) 보정\n\n### 도슨트\n답1\n\n### 사용자\n둘\n(바로잡기) 보정\n\n### 도슨트\n답2");
        assert_eq!(rehydration(&[]), "");
    }
}

//! 살아 있는 도슨트 대화(ADR 0028·0160). 같은 세션의 카드(스레드)들이 대화 하나를 나눠 쓴다.
//! 전사는 처음 한 번 + 이후 새로 생기거나 바뀐 기록만 보낸다. 이 대화에 없는 스레드의 앞 문답은 저장된 것을 보내 되살린다.
use std::collections::{HashMap, HashSet, VecDeque};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use docent_core::evidence::{Prepared, Source, expand_refs, frames, is_ref_id, retain_evidence, shorten_refs};
use docent_core::i18n::{Lang, answer_language_line};
use docent_core::js::{JsValue, slice16, utf16_len};
use docent_core::related::{PAST_HEADING, RELATED_HEADING};
use docent_core::trim::{MAX_CHARS, trim_transcript};
use docent_core::work_map::{UPDATE_HEADING, WorkMap};
use tokio::sync::oneshot;

use crate::error::Result;
use crate::jobs::SteerHandler;
use crate::jv::{string_of, string_or_empty};
use crate::runner::{Dialog, Explainer, Signal, TurnHooks};

const MAX_LIVE: usize = 4;
/// 같은 세션을 다시 묻는 간격은 10분 안이 60%, 30분 안이 79% 였다(ADR 0160).
const IDLE: Duration = Duration::from_secs(30 * 60);
const REHYDRATE_MAX: usize = 40_000;
/// 주고받은 글이 이만큼 쌓인 대화는 닫고 새로 연다. 모델의 한도를 넘거나 옛 기록을 계속 다시 읽지 않게 한다.
const MAX_TALK: usize = 200_000;

pub(crate) fn fit_transcript(text: &str) -> String {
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
    /// delta 기준. 보냈거나 보낼 때 잘려 못 보낸 기록까지 모두.
    sent_refs: HashSet<String>,
    sent: String,
    /// 보낸 전사 본문에 온전히 든 틀.
    sources: Vec<Source>,
    /// 보낸 작업 지도 줄과 갱신 줄이 가리킨 기록.
    indexed: Vec<Source>,
    /// 마지막으로 보낸 지도의 바꾼 파일, 실행, 남은 것.
    map_tail: String,
    /// 코드 맥락을 한 번 시도한 스레드(남는 자리가 0이라 못 넣었어도 든다)와 마지막으로 보낸 코드 맥락.
    code_tried: HashSet<String>,
    code: String,
    /// 이미 보낸 관련 기록과 지난 작업 줄. 같은 줄은 다시 보내지 않는다.
    shared: HashSet<String>,
    /// 앞 문답이 이 대화에 들어 있는 스레드.
    threads: HashSet<String>,
    /// 바로 앞 문답의 스레드.
    last: Option<String>,
    /// 주고받은 글자 수.
    size: usize,
    fresh: bool,
    /// 이 대화를 쓰거나 차례를 기다리는 질문 수.
    users: usize,
    last_used: Instant,
}

impl ThreadData {
    fn new() -> Self {
        Self {
            sent_refs: HashSet::new(),
            sent: String::new(),
            sources: vec![],
            indexed: vec![],
            map_tail: String::new(),
            code_tried: HashSet::new(),
            code: String::new(),
            shared: HashSet::new(),
            threads: HashSet::new(),
            last: None,
            size: 0,
            fresh: true,
            users: 0,
            last_used: Instant::now(),
        }
    }
}

struct Thread<D> {
    conversation: D,
    data: Mutex<ThreadData>,
    /// 대화 하나는 한 번에 한 질문만 받는다.
    turn: Arc<tokio::sync::Mutex<()>>,
    /// 차례를 기다리는 사용자 질문 수. 미리 설명은 이들에게 차례를 넘긴다.
    manual: AtomicUsize,
}

impl<D> Thread<D> {
    async fn take_turn(&self, auto: bool) -> tokio::sync::OwnedMutexGuard<()> {
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let _waiting = (!auto).then(|| {
            self.manual.fetch_add(1, Ordering::SeqCst);
            Waiting(&self.manual)
        });
        loop {
            let guard = self.turn.clone().lock_owned().await;
            if !auto || self.manual.load(Ordering::SeqCst) == 0 {
                return guard;
            }
            drop(guard);
            tokio::task::yield_now().await;
        }
    }
}

struct PoolState<D> {
    threads: HashMap<String, Arc<Thread<D>>>,
    waiting: VecDeque<oneshot::Sender<()>>,
}

pub struct Pool<E: Explainer> {
    explainer: Arc<E>,
    /// 언어별 시스템 프롬프트 파일(`Lang as usize` 차례). 스레드는 연 때의 언어 프롬프트로 끝까지 간다.
    systems: [String; 3],
    st: Mutex<PoolState<E::Dialog>>,
}

/// 스레드 답 하나와 인용을 고를 재료.
pub struct Asked {
    pub raw: String,
    /// 이 대화가 받은 전사와 그 안에 온전히 든 근거.
    pub prepared: Prepared,
    /// 작업 지도 줄이 가리킨 근거. 본문 포함 검사 없이 인용을 받는다.
    pub indexed: Vec<Source>,
}

/// 지도 글의 줄 끝 `[ref:ID]` 들. 줄 본문에 옮겨 온 ref 글은 받지 않는다.
fn map_refs(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter_map(|line| line.trim_end().strip_suffix(']')?.rsplit_once("[ref:").map(|(_, id)| id)).filter(|id| is_ref_id(id))
}

fn record_refs(transcript: &str) -> impl Iterator<Item = String> + '_ {
    frames(transcript).into_iter().filter_map(|f| f.reference.filter(|r| !r.is_empty()).map(str::to_string))
}

/// 남는 자리(UTF-16)를 받아 `## 코드 맥락` 구간을 만든다. 파일 읽기는 이 안에서 blocking 으로 한다.
pub type CodeContext = Box<dyn FnOnce(usize) -> Pin<Box<dyn Future<Output = String> + Send>> + Send>;

/// 이번 질문에 맞춰 찾은 기록 줄(`docent_core::related`).
#[derive(Default)]
pub struct Related {
    pub past: Vec<String>,
    pub passages: Vec<String>,
}

/// 바로 앞 문답이 다른 카드의 것일 때 붙이는 안내.
const MOVED: &str = "## 카드가 바뀌었다\n\n바로 앞 문답은 다른 카드의 대화다. 사용자는 그 답을 읽지 않았을 수 있다. 이번 답은 이 답만 읽어도 알 수 있게 쓰고, \"앞서 말한\" 처럼 다른 카드의 답을 가리키지 않는다. 이 카드에서 이미 나눈 대화가 있으면 바로 위에 적혀 있다. 짧은 질문은 그 대화와 질문 대상을 가리킨다.";

/// 스레드에 보낼 질문 하나.
pub struct Question<'a> {
    /// 대화를 나눠 쓰는 단위(프로필, 세션, 모델, 언어).
    pub key: String,
    /// 이 질문의 카드. 세션 전체 대화는 "".
    pub thread: &'a str,
    pub model: &'a JsValue,
    pub prepared: &'a Prepared,
    /// 이 원문으로 렌더한 작업 지도.
    pub map: &'a WorkMap,
    /// 자동 미리 설명. 코드 맥락을 붙이지 않고, 기다리는 사용자 질문에 차례를 넘긴다.
    pub auto: bool,
    /// 코드 맥락 스위치가 켜져 있을 때만 Some.
    pub code: Option<CodeContext>,
    pub related: Related,
    pub records: &'a [&'a JsValue],
    pub instructions: String,
    pub question: String,
    pub thinking: &'static str,
    /// 답 언어. 새 스레드의 시스템 프롬프트와 질문 끝 언어 줄을 고른다. 풀 키(`key`)에도 들어 있어야 한다.
    pub lang: Lang,
    pub signal: &'a Signal,
    pub hooks: TurnHooks,
    pub register: &'a (dyn Fn(Option<SteerHandler>) + Send + Sync),
    /// 차례를 기다리는 사이 온 바로잡기. 질문 끝에 붙인다.
    pub late: &'a (dyn Fn() -> String + Send + Sync),
}

impl<E: Explainer> Pool<E> {
    pub fn new(explainer: Arc<E>, systems: [String; 3]) -> Arc<Self> {
        let pool = Arc::new(Self { explainer, systems, st: Mutex::new(PoolState { threads: HashMap::new(), waiting: VecDeque::new() }) });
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
            let keep = data.users > 0 || (thread.conversation.alive() && now.duration_since(data.last_used) <= IDLE);
            if !keep {
                thread.conversation.close();
            }
            keep
        });
    }

    /// 이 스레드의 대화를 잡는다. 있으면 그것을, 없으면 자리(최대 4)를 얻어 새로 연다. 0.x 는 이벤트 루프 하나라 검사와 삽입이 저절로 한 덩어리다.
    /// 여기서는 조회, 퇴출, 자리 검사, 생성, 삽입, `users` 표시를 한 잠금 안에서 해서 한도를 넘거나 쓰는 중인 대화를 퇴출하지 않는다.
    fn take_thread(&self, key: &str, model: &JsValue, lang: Lang) -> Result<std::result::Result<Arc<Thread<E::Dialog>>, oneshot::Receiver<()>>> {
        let mut st = self.st.lock().expect("pool");
        let mark = |thread: &Arc<Thread<E::Dialog>>| {
            let mut data = thread.data.lock().expect("thread");
            data.users += 1;
            data.last_used = Instant::now();
        };
        let full = |thread: &Thread<E::Dialog>| {
            let data = thread.data.lock().expect("thread");
            data.users == 0 && data.size > MAX_TALK
        };
        if let Some(thread) = st.threads.get(key) {
            if thread.conversation.alive() && !full(thread) {
                let thread = thread.clone();
                mark(&thread);
                return Ok(Ok(thread));
            }
            thread.conversation.close();
            st.threads.remove(key);
        }
        self.evict_idle(&mut st);
        if st.threads.len() >= MAX_LIVE {
            let idle = st
                .threads
                .iter()
                .filter_map(|(key, thread)| {
                    let data = thread.data.lock().expect("thread");
                    (data.users == 0).then(|| (data.last_used, key.clone()))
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
        let conversation = self.explainer.conversation(&self.systems[lang as usize], model, lang)?;
        let thread = Arc::new(Thread { conversation, data: Mutex::new(ThreadData::new()), turn: Arc::default(), manual: AtomicUsize::new(0) });
        mark(&thread);
        st.threads.insert(key.to_string(), thread.clone());
        Ok(Ok(thread))
    }

    /// 곧 물어볼 대화를 미리 띄운다. 질문을 준비하는 동안 생성기가 켜진다. 자리가 없으면 아무것도 하지 않는다.
    pub fn warm(&self, key: &str, model: &JsValue, lang: Lang) -> Result<()> {
        if let Ok(thread) = self.take_thread(key, model, lang)? {
            self.leave(&thread);
        }
        Ok(())
    }

    /// 다 쓴 대화를 놓고 자리를 기다리던 질문을 깨운다.
    fn leave(&self, thread: &Thread<E::Dialog>) {
        {
            let mut data = thread.data.lock().expect("thread");
            data.users -= 1;
            data.last_used = Instant::now();
        }
        self.wake();
    }

    fn wake(&self) {
        let mut st = self.st.lock().expect("pool");
        while let Some(waiter) = st.waiting.pop_front() {
            if waiter.send(()).is_ok() {
                break;
            }
        }
    }

    /// 질문 하나. 같은 대화를 쓰는 질문은 하나씩 보낸다.
    pub async fn ask(&self, mut q: Question<'_>) -> Result<Asked> {
        let (thread, _turn) = loop {
            let thread = match self.take_thread(&q.key, q.model, q.lang)? {
                Ok(thread) => thread,
                Err(free) => {
                    if let Err(e) = q.signal.or_cancel(async { Ok(free.await) }).await {
                        // 중단과 함께 자리가 났으면 다음 질문이 이어받게 한다.
                        self.wake();
                        return Err(e);
                    }
                    continue;
                }
            };
            match q.signal.or_cancel(async { Ok(thread.take_turn(q.auto).await) }).await {
                // 기다리는 사이 앞 질문이 실패해 닫힌 대화면 새로 잡는다.
                Ok(turn) if self.st.lock().expect("pool").threads.get(&q.key).is_some_and(|now| Arc::ptr_eq(now, &thread)) => break (thread, turn),
                Ok(_) => self.leave(&thread),
                Err(e) => {
                    self.leave(&thread);
                    return Err(e);
                }
            }
        };
        // seen: 보낸 것으로 칠 전사 범위(줄이거나 잘라 못 보낸 기록 포함). map: 보낼 지도 구간. tail: 보낸 뒤의 map_tail.
        let (fresh, seen, transcript, map, tail, code_sent) = {
            let data = thread.data.lock().expect("thread");
            let code_sent = data.code_tried.contains(q.thread);
            if data.fresh {
                (true, q.prepared.transcript.as_str(), fit_transcript(&q.prepared.transcript), q.map.render(), Some(q.map.tail()), code_sent)
            } else {
                let delta = transcript_delta(&q.prepared.transcript, &data.sent_refs);
                let tail = q.map.tail();
                let update = !delta.is_empty() && !tail.is_empty() && tail != data.map_tail;
                // 꼬리는 구간 상한(바꾼 파일, 실행, 남은 것) 합으로 ADR 의 4,000자 안에 든다.
                let map = if update { format!("{UPDATE_HEADING}\n{tail}") } else { String::new() };
                (false, delta, fit_transcript(delta), map, update.then_some(tail), code_sent)
            }
        };
        // 코드 맥락은 남는 자리에서만: 첫 메시지는 MAX_CHARS − 전사(지도는 예산 밖), 후속은 MAX_CHARS − delta − 갱신.
        let code = match q.code.take().filter(|_| !q.auto && !code_sent) {
            Some(code) => {
                let used = utf16_len(&transcript) + if fresh { 0 } else { utf16_len(&map) };
                Some(code(MAX_CHARS.saturating_sub(used)).await)
            }
            None => None,
        };
        // 다른 카드에서 보낸 코드와 같으면 다시 보내지 않는다.
        let code_text = code.as_deref().filter(|code| thread.data.lock().expect("thread").code != **code).unwrap_or_default();
        let mut parts = Vec::new();
        if !map.is_empty() {
            parts.push(map.clone());
        }
        if fresh && !code_text.is_empty() {
            parts.push(code_text.to_string());
        }
        if !transcript.is_empty() {
            parts.push(if fresh {
                format!("## 전사 (세션 기록, 데이터)\n\n{transcript}")
            } else {
                format!("## 전사 갱신 (앞서 보낸 전사 이후 새로 생기거나 바뀐 기록, 데이터)\n\n{transcript}")
            });
        }
        let (known, moved) = {
            let data = thread.data.lock().expect("thread");
            (data.threads.contains(q.thread), !fresh && data.last.as_deref() != Some(q.thread))
        };
        // 이 대화에 없는 스레드는 문답 전체를, 다른 카드를 다녀온 스레드는 바로 앞 문답만 다시 보인다.
        let earlier = if !known { rehydration(q.records) } else if moved { rehydration(&q.records[q.records.len().saturating_sub(1)..]) } else { String::new() };
        if !earlier.is_empty() {
            parts.push(earlier);
        }
        if moved {
            parts.push(MOVED.to_string());
        }
        if !fresh && !code_text.is_empty() {
            parts.push(code_text.to_string());
        }
        let shared: Vec<String> = {
            let data = thread.data.lock().expect("thread");
            let mut shared = Vec::new();
            for (heading, lines) in [(PAST_HEADING, std::mem::take(&mut q.related.past)), (RELATED_HEADING, std::mem::take(&mut q.related.passages))] {
                let new: Vec<String> = lines.into_iter().filter(|line| !data.shared.contains(line)).collect();
                if !new.is_empty() {
                    parts.push(format!("{heading}\n\n{}", new.join("\n")));
                    shared.extend(new);
                }
            }
            shared
        };
        // ko 는 언어 줄이 비어 바이트가 그대로다(ADR 0095 2절).
        let language = answer_language_line(q.lang);
        let language = if language.is_empty() { String::new() } else { format!("\n\n{language}") };
        // 바로잡기는 이 질문이 도는 동안만 받는다. 늦게 도착한 것이 다음 카드의 답을 끊지 않게 한다.
        let mine = Arc::new(AtomicBool::new(true));
        let (steering, open) = (thread.clone(), mine.clone());
        (q.register)(Some(Arc::new(move |message| {
            if open.load(Ordering::SeqCst) {
                steering.conversation.steer(message);
            }
        })));
        parts.push(format!("## 이번 질문\n\n{}\n\n질문(데이터): {}{}{language}", q.instructions, q.question, (q.late)()));
        let message = shorten_refs(&parts.join("\n\n"));
        let asked = utf16_len(&message);
        let out = thread.conversation.ask(message, q.thinking, q.hooks, q.signal).await;
        mine.store(false, Ordering::SeqCst);
        let out = match out {
            Ok(raw) => {
                let mut data = thread.data.lock().expect("thread");
                let data = &mut *data;
                data.sent_refs.extend(record_refs(seen));
                if !transcript.is_empty() {
                    let kept = retain_evidence(q.prepared, &transcript);
                    for source in kept.sources {
                        match data.sources.iter().position(|s| s.id == source.id) {
                            Some(at) => data.sources[at] = source,
                            None => data.sources.push(source),
                        }
                    }
                    data.sent.push('\n');
                    data.sent.push_str(&transcript);
                }
                for id in map_refs(&map).chain(shared.iter().flat_map(|line| map_refs(line))) {
                    if let Some(source) = q.prepared.get(id).filter(|_| !data.indexed.iter().any(|s| s.id == id)) {
                        data.indexed.push(source.clone());
                    }
                }
                if let Some(tail) = tail {
                    data.map_tail = tail;
                }
                data.shared.extend(shared);
                if let Some(code) = code {
                    data.code_tried.insert(q.thread.to_string());
                    if !code.is_empty() {
                        data.code = code;
                    }
                }
                data.threads.insert(q.thread.to_string());
                data.last = Some(q.thread.to_string());
                data.size += asked + utf16_len(&raw);
                data.fresh = false;
                let raw = expand_refs(&raw, q.prepared.sources.iter().chain(&data.sources).chain(&data.indexed).map(|s| s.id.as_str()));
                Ok(Asked { raw, prepared: Prepared::new(data.sent.clone(), data.sources.clone()), indexed: data.indexed.clone() })
            }
            Err(e) => {
                // 중단·실패한 대화의 상태는 믿을 수 없으니 다음 질문은 새 대화로 다시 연다.
                thread.conversation.close();
                let mut st = self.st.lock().expect("pool");
                // 그사이 다른 질문이 같은 자리에 새 대화를 열었으면 그것은 두고 간다.
                if st.threads.get(&q.key).is_some_and(|now| Arc::ptr_eq(now, &thread)) {
                    st.threads.remove(&q.key);
                }
                Err(e)
            }
        };
        (q.register)(None);
        self.leave(&thread);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use docent_core::evidence::{extract_citations, extract_citations_indexed, prepare_evidence, resolve_evidence};
    use docent_core::work_map::MAP_HEADING;

    /// 받은 메시지를 모으고 정해 둔 답을 돌려주는 생성기. 대화를 열 때 받은 시스템 프롬프트도 모은다.
    #[derive(Clone, Default)]
    struct Fake {
        sent: Arc<Mutex<Vec<String>>>,
        reply: Arc<Mutex<String>>,
        systems: Arc<Mutex<Vec<String>>>,
    }

    impl Explainer for Fake {
        type Dialog = Fake;
        fn once(&self, _: crate::runner::Once<'_>) -> impl Future<Output = Result<String>> + Send {
            std::future::ready(Ok(String::new()))
        }
        fn conversation(&self, system: &str, _: &JsValue, _: Lang) -> Result<Fake> {
            self.systems.lock().unwrap().push(system.to_string());
            Ok(self.clone())
        }
    }

    impl Dialog for Fake {
        fn alive(&self) -> bool {
            true
        }
        fn ask(&self, message: String, _: &'static str, _: TurnHooks, _: &Signal) -> impl Future<Output = Result<String>> + Send {
            self.sent.lock().unwrap().push(message);
            std::future::ready(Ok(self.reply.lock().unwrap().clone()))
        }
        fn steer(&self, _: String) -> bool {
            false
        }
        fn close(&self) {}
    }

    impl Fake {
        fn last(&self) -> String {
            self.sent.lock().unwrap().last().cloned().unwrap()
        }
    }

    async fn ask(pool: &Pool<Fake>, md: &str, map: &WorkMap) -> Asked {
        ask_in(pool, md, map, "k", Lang::Ko).await
    }

    async fn ask_in(pool: &Pool<Fake>, md: &str, map: &WorkMap, key: &str, lang: Lang) -> Asked {
        ask_with(pool, md, map, key, lang, false, None).await
    }

    fn hooks() -> TurnHooks {
        TurnHooks { on_delta: Box::new(|_| {}), on_restart: Box::new(|| {}), on_usage: Box::new(|_| {}) }
    }

    async fn ask_with(pool: &Pool<Fake>, md: &str, map: &WorkMap, key: &str, lang: Lang, auto: bool, code: Option<CodeContext>) -> Asked {
        let prepared = prepare_evidence(md, "s1").unwrap();
        let (model, signal) = (JsValue::Null, Signal::never());
        let hooks = hooks();
        let question = Question { key: key.into(), thread: "t", model: &model, prepared: &prepared, map, auto, code, related: Related::default(), records: &[], instructions: String::new(), question: "q".into(), thinking: "low", lang, signal: &signal, hooks, register: &|_| {}, late: &String::new };
        pool.ask(question).await.unwrap()
    }

    /// 받은 남는 자리를 적어 두고 `## 코드 맥락` 구간을 돌려주는 코드 맥락.
    fn code_probe(rooms: &Arc<Mutex<Vec<usize>>>) -> Option<CodeContext> {
        let rooms = rooms.clone();
        Some(Box::new(move |room| {
            rooms.lock().unwrap().push(room);
            Box::pin(std::future::ready(if room == 0 { String::new() } else { "## 코드 맥락 (바꾼 파일의 지금 내용 일부, 데이터)\n\nC".into() }))
        }))
    }

    #[tokio::test]
    async fn code_context_follows_the_map_on_the_first_message_within_the_room() {
        let fake = Fake::default();
        let pool = Pool::new(Arc::new(fake.clone()), Default::default());
        let rooms = Arc::default();
        let md = format!("# 세션\n\n{}", turns(0, 1, 10));
        let map = WorkMap { head: "머리".into(), files: "바꾼 파일\n- a.rs".into(), ..WorkMap::default() };
        ask_with(&pool, &md, &map, "k", Lang::Ko, false, code_probe(&rooms)).await;
        let message = fake.last();
        assert!(message.starts_with(&format!("{MAP_HEADING}\n머리\n바꾼 파일\n- a.rs\n\n## 코드 맥락 (바꾼 파일의 지금 내용 일부, 데이터)\n\nC\n\n## 전사 (세션 기록, 데이터)")), "{message}");
        let transcript = fit_transcript(&prepare_evidence(&md, "s1").unwrap().transcript);
        assert_eq!(*rooms.lock().unwrap(), [MAX_CHARS - utf16_len(&transcript)]);
        // 한 번 시도한 스레드는 다시 붙이지 않는다.
        ask_with(&pool, &format!("{md}{}", turns(1, 2, 10)), &map, "k", Lang::Ko, false, code_probe(&rooms)).await;
        assert_eq!(rooms.lock().unwrap().len(), 1);
        assert!(!fake.last().contains("## 코드 맥락"));
    }

    #[tokio::test]
    async fn code_context_after_auto_explain_goes_to_the_first_direct_question() {
        let fake = Fake::default();
        let pool = Pool::new(Arc::new(fake.clone()), Default::default());
        let rooms = Arc::default();
        let md = format!("# 세션\n\n{}", turns(0, 1, 10));
        ask_with(&pool, &md, &WorkMap::default(), "k", Lang::Ko, true, code_probe(&rooms)).await;
        assert!(rooms.lock().unwrap().is_empty() && !fake.last().contains("## 코드 맥락"), "{}", fake.last());
        // 같은 스레드의 첫 직접 질문: 전사 갱신 뒤, 이번 질문 앞에 붙는다.
        let md = format!("{md}{}", turns(1, 2, 10));
        let map = WorkMap { files: "바꾼 파일\n- a.rs".into(), ..WorkMap::default() };
        ask_with(&pool, &md, &map, "k", Lang::Ko, false, code_probe(&rooms)).await;
        let message = fake.last();
        assert!(message.starts_with(UPDATE_HEADING) && message.contains("A001") && message.contains("\n\n## 코드 맥락 (바꾼 파일의 지금 내용 일부, 데이터)\n\nC\n\n## 이번 질문"), "{message}");
        let update = format!("{UPDATE_HEADING}\n바꾼 파일\n- a.rs");
        let delta = message.split("\n\n## 전사 갱신 (앞서 보낸 전사 이후 새로 생기거나 바뀐 기록, 데이터)\n\n").nth(1).unwrap().split("\n\n## 코드 맥락").next().unwrap();
        let sources = prepare_evidence(&md, "s1").unwrap().sources;
        let delta = expand_refs(delta, sources.iter().map(|s| s.id.as_str()));
        assert_eq!(*rooms.lock().unwrap(), [MAX_CHARS - utf16_len(&delta) - utf16_len(&update)]);
    }

    #[tokio::test]
    async fn code_context_with_zero_room_still_counts_as_sent() {
        let fake = Fake::default();
        let pool = Pool::new(Arc::new(fake.clone()), Default::default());
        let rooms = Arc::default();
        // 마지막 턴 하나가 MAX_CHARS 를 넘어 꼬리 자르기까지 간 전사: 남는 자리 0.
        let md = format!("# 세션\n\n{}", turns(0, 1, MAX_CHARS + 10));
        ask_with(&pool, &md, &WorkMap::default(), "k", Lang::Ko, false, code_probe(&rooms)).await;
        assert_eq!(*rooms.lock().unwrap(), [0]);
        assert!(!fake.last().contains("## 코드 맥락"));
        ask_with(&pool, &format!("{md}{}", turns(13, 14, 10)), &WorkMap::default(), "k", Lang::Ko, false, code_probe(&rooms)).await;
        assert_eq!(*rooms.lock().unwrap(), [0], "다시 시도하지 않는다");
    }

    /// 카드 여러 개가 대화 하나를 나눠 쓴다. 전사는 한 번만 가고, 카드를 옮기면 그 카드의 앞 문답을 알 수 있다.
    #[tokio::test]
    async fn cards_of_one_session_share_the_transcript() {
        let fake = Fake::default();
        let pool = Pool::new(Arc::new(fake.clone()), Default::default());
        let md = format!("# 세션\n\n{}", turns(0, 2, 10));
        let prepared = prepare_evidence(&md, "s1").unwrap();
        async fn card(pool: &Pool<Fake>, prepared: &Prepared, thread: &str, records: &[&JsValue]) {
            let question = Question { key: "k".into(), thread, model: &JsValue::Null, prepared, map: &WorkMap::default(), auto: false, code: None, related: Related::default(), records, instructions: String::new(), question: "q".into(), thinking: "low", lang: Lang::Ko, signal: &Signal::never(), hooks: hooks(), register: &|_| {}, late: &|| "\n(바로잡기) 늦은 보정".into() };
            pool.ask(question).await.unwrap();
        }
        let row = |q: &str| JsValue::object([("question", JsValue::str(q)), ("answer", JsValue::object([("raw", JsValue::str("답"))]))]);
        let (first, second) = (row("가 질문 1"), row("가 질문 2"));
        let records = [&first, &second];
        card(&pool, &prepared, "가", &[]).await;
        assert!(fake.last().ends_with("질문(데이터): q\n(바로잡기) 늦은 보정"), "차례를 기다리는 사이 온 바로잡기도 간다");
        assert!(fake.last().contains("A001") && !fake.last().contains("카드가 바뀌었다"));
        card(&pool, &prepared, "나", &[]).await;
        assert!(!fake.last().contains("A001") && fake.last().contains("카드가 바뀌었다"), "{}", fake.last());
        // 돌아온 카드는 바로 앞 문답만, 이 대화에 없던 카드는 문답 전체를 받는다.
        card(&pool, &prepared, "가", &records).await;
        assert!(fake.last().contains("가 질문 2") && !fake.last().contains("가 질문 1"), "{}", fake.last());
        card(&pool, &prepared, "가", &records).await;
        assert!(!fake.last().contains("가 질문") && !fake.last().contains("카드가 바뀌었다"), "{}", fake.last());
        card(&pool, &prepared, "다", &records).await;
        assert!(fake.last().contains("가 질문 1") && fake.last().contains("가 질문 2"));
        assert_eq!(fake.systems.lock().unwrap().len(), 1, "대화는 하나다");
        // 너무 길어진 대화는 새로 연다.
        pool.st.lock().unwrap().threads["k"].data.lock().unwrap().size = MAX_TALK + 1;
        card(&pool, &prepared, "가", &records).await;
        assert!(fake.last().contains("A001") && fake.last().contains("가 질문 1"));
        assert_eq!(fake.systems.lock().unwrap().len(), 2);
    }

    /// 미리 설명은 기다리는 사용자 질문에 차례를 넘긴다.
    #[tokio::test]
    async fn a_waiting_user_question_goes_before_auto_explanations() {
        let thread = Arc::new(Thread { conversation: (), data: Mutex::new(ThreadData::new()), turn: Arc::default(), manual: AtomicUsize::new(0) });
        let order = Arc::new(Mutex::new(Vec::new()));
        let busy = thread.take_turn(true).await;
        let wait = |auto: bool| {
            let (thread, order) = (thread.clone(), order.clone());
            tokio::spawn(async move {
                let _turn = thread.take_turn(auto).await;
                order.lock().unwrap().push(auto);
            })
        };
        let auto = wait(true);
        tokio::task::yield_now().await;
        let manual = wait(false);
        tokio::task::yield_now().await;
        drop(busy);
        auto.await.unwrap();
        manual.await.unwrap();
        assert_eq!(*order.lock().unwrap(), [false, true]);
    }

    /// 같은 카드에서 언어를 바꾸면 풀 키가 달라 새 대화가 그 언어의 시스템 프롬프트로 열리고, 질문 끝에 언어 줄이 붙는다. ko 는 언어 줄이 없다.
    #[tokio::test]
    async fn switching_language_opens_a_new_thread_with_that_language_prompt() {
        let fake = Fake::default();
        let pool = Pool::new(Arc::new(fake.clone()), ["ko.md".into(), "en.md".into(), "zh.md".into()]);
        let md = format!("# 세션\n\n{}", turns(0, 1, 10));
        ask_in(&pool, &md, &WorkMap::default(), "p\ns1\nt\n\nko", Lang::Ko).await;
        assert!(fake.last().ends_with("질문(데이터): q"), "{}", fake.last());
        ask_in(&pool, &md, &WorkMap::default(), "p\ns1\nt\n\nen", Lang::En).await;
        assert!(fake.last().starts_with("## 전사 (세션 기록, 데이터)") && fake.last().ends_with("질문(데이터): q\n\nAnswer in English."), "{}", fake.last());
        ask_in(&pool, &md, &WorkMap::default(), "p\ns1\nt\n\nzh-CN", Lang::ZhCn).await;
        assert!(fake.last().ends_with("\n\n请用简体中文回答。"));
        // 같은 언어로 다시 물으면 열린 대화를 그대로 쓴다.
        ask_in(&pool, &md, &WorkMap::default(), "p\ns1\nt\n\nen", Lang::En).await;
        assert_eq!(*fake.systems.lock().unwrap(), ["ko.md", "en.md", "zh.md"]);
    }

    /// `from..to` 턴. 답은 `size` 자로 늘린다. 표식 `Q007`, `A007` 로 턴을 가려낸다.
    fn turns(from: usize, to: usize, size: usize) -> String {
        (from..to).map(|i| format!("## user\n\nQ{i:03}\n\n## assistant\n\nA{i:03} {}\n\n", "가".repeat(size))).collect()
    }

    fn id_of(md: &str, marker: &str) -> String {
        prepare_evidence(md, "s1").unwrap().sources.iter().find(|s| s.text.contains(marker)).unwrap().id.clone()
    }

    #[tokio::test]
    async fn follow_up_after_shrunk_transcript_sends_only_new_records() {
        let fake = Fake::default();
        let pool = Pool::new(Arc::new(fake.clone()), Default::default());
        let md = format!("# 세션\n\n{}", turns(0, 20, 10_000));
        ask(&pool, &md, &WorkMap::default()).await;
        assert!(fake.last().contains("줄였어요"));
        ask(&pool, &format!("{md}{}", turns(20, 21, 10)), &WorkMap::default()).await;
        let message = fake.last();
        assert!(message.starts_with("## 전사 갱신") && message.contains("Q020"), "{message}");
        assert!(!message.contains("Q000") && !message.contains("A019"), "{message}");
    }

    #[tokio::test]
    async fn delta_after_an_oversized_delta_sends_only_new_records() {
        let fake = Fake::default();
        let pool = Pool::new(Arc::new(fake.clone()), Default::default());
        let small = format!("# 세션\n\n{}", turns(0, 2, 10));
        ask(&pool, &small, &WorkMap::default()).await;
        let big = format!("{small}{}", turns(2, 22, 10_000));
        ask(&pool, &big, &WorkMap::default()).await;
        assert!(fake.last().contains("줄였어요"));
        ask(&pool, &format!("{big}{}", turns(22, 23, 10)), &WorkMap::default()).await;
        let message = fake.last();
        assert!(message.contains("Q022"), "{message}");
        assert!(!message.contains("Q002") && !message.contains("A021"), "{message}");
    }

    #[tokio::test]
    async fn map_and_update_refs_are_citable_and_resolve() {
        let fake = Fake::default();
        let pool = Pool::new(Arc::new(fake.clone()), Default::default());
        let md = format!("# 세션\n\n{}", turns(0, 20, 10_000));
        // 앞 턴은 전사에서 줄어 원문 틀이 모델에게 가지 않는다. 지도 줄로만 본다.
        let (request, run) = (id_of(&md, "Q000"), id_of(&md, "A001"));
        let map = WorkMap { head: "머리".into(), requests: format!("요청\n- 턴 1: Q000 [ref:{request}]"), ..WorkMap::default() };
        *fake.reply.lock().unwrap() = format!("설명\n근거: [ref:{request}]");
        let asked = ask(&pool, &md, &map).await;
        assert!(fake.last().starts_with(MAP_HEADING));
        assert!(extract_citations(&asked.raw, &asked.prepared).citations.is_empty());
        let cited = extract_citations_indexed(&asked.raw, &asked.prepared, &asked.indexed);
        assert_eq!((cited.raw.as_str(), cited.citations.iter().map(|c| c.id.as_str()).collect::<Vec<_>>()), ("설명", vec![request.as_str()]));

        let md = format!("{md}{}", turns(20, 21, 10));
        let map = WorkMap { files: format!("실행과 검증\n- 턴 2: A001 [ref:{run}]"), ..map };
        *fake.reply.lock().unwrap() = format!("설명\n근거: [ref:{run}] [ref:{request}]");
        let asked = ask(&pool, &md, &map).await;
        assert!(fake.last().starts_with(&format!("{UPDATE_HEADING}\n실행과 검증")), "{}", fake.last());
        let cited = extract_citations_indexed(&asked.raw, &asked.prepared, &asked.indexed);
        assert_eq!(cited.citations.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec![run.as_str(), request.as_str()]);
        for id in [&request, &run] {
            assert_eq!(resolve_evidence(&md, "s1", id).unwrap().get("available"), &JsValue::Bool(true));
        }
    }

    #[tokio::test]
    async fn related_lines_are_sent_once_and_their_refs_are_citable() {
        let fake = Fake::default();
        let pool = Pool::new(Arc::new(fake.clone()), Default::default());
        let md = format!("# 세션\n\n{}", turns(0, 20, 10_000));
        let early = id_of(&md, "A001");
        let prepared = prepare_evidence(&md, "s1").unwrap();
        let (model, signal, map) = (JsValue::Null, Signal::never(), WorkMap::default());
        let line = format!("- 12-01 09:00, AI, 이 세션: \"A001 앞부분\" [ref:{early}]");
        let ask = |passages: Vec<String>| {
            let hooks = hooks();
            let related = Related { past: vec!["- 12-01 09:00, \"옛 작업\": \"끝냈어요\"".into()], passages };
            pool.ask(Question { key: "k".into(), thread: "t", model: &model, prepared: &prepared, map: &map, auto: false, code: None, related, records: &[], instructions: String::new(), question: "q".into(), thinking: "low", lang: Lang::Ko, signal: &signal, hooks, register: &|_| {}, late: &String::new })
        };
        // 모델은 짧은 표식을 받고 짧은 표식으로 답한다. 받은 답에서는 원래 id 로 돌아온다.
        *fake.reply.lock().unwrap() = shorten_refs(&format!("설명\n근거: [ref:{early}]"));
        let asked = ask(vec![line.clone()]).await.unwrap();
        assert!(fake.last().contains(&format!("{PAST_HEADING}\n\n- 12-01 09:00, \"옛 작업\"")) && fake.last().contains(&format!("{RELATED_HEADING}\n\n{}\n\n## 이번 질문", shorten_refs(&line))), "{}", fake.last());
        assert_eq!(extract_citations_indexed(&asked.raw, &asked.prepared, &asked.indexed).citations.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), [early.as_str()]);
        ask(vec![line, "- AI, 지난 세션 \"옛 작업\": \"새 조각\"".into()]).await.unwrap();
        assert!(!fake.last().contains(PAST_HEADING) && !fake.last().contains("A001 앞부분") && fake.last().contains("새 조각"), "{}", fake.last());
    }

    #[tokio::test]
    async fn empty_sections_have_no_heading_and_updates_are_not_repeated() {
        let fake = Fake::default();
        let pool = Pool::new(Arc::new(fake.clone()), Default::default());
        let md = format!("# 세션\n\n{}", turns(0, 1, 10));
        ask(&pool, &md, &WorkMap::default()).await;
        assert!(fake.last().starts_with("## 전사 (세션 기록, 데이터)"), "{}", fake.last());
        assert!(!fake.last().contains("## 작업 지도"));

        let pool = Pool::new(Arc::new(fake.clone()), Default::default());
        let map = WorkMap { head: "머리".into(), files: "바꾼 파일\n- a.rs".into(), ..WorkMap::default() };
        ask(&pool, &md, &map).await;
        assert!(fake.last().starts_with(&format!("{MAP_HEADING}\n머리\n바꾼 파일\n- a.rs\n\n## 전사 (세션 기록, 데이터)")), "{}", fake.last());
        // 첫 메시지와 같은 갱신은 다시 보내지 않는다.
        let md = format!("{md}{}", turns(1, 2, 10));
        ask(&pool, &md, &map).await;
        assert!(fake.last().starts_with("## 전사 갱신"), "{}", fake.last());
        let changed = WorkMap { files: "바꾼 파일\n- a.rs\n- b.rs".into(), ..map };
        let md = format!("{md}{}", turns(2, 3, 10));
        ask(&pool, &md, &changed).await;
        assert!(fake.last().starts_with(&format!("{UPDATE_HEADING}\n바꾼 파일\n- a.rs\n- b.rs\n\n## 전사 갱신")), "{}", fake.last());
        ask(&pool, &format!("{md}{}", turns(3, 4, 10)), &changed).await;
        assert!(fake.last().starts_with("## 전사 갱신"), "{}", fake.last());
    }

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

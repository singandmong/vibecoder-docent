//! 설명 요청(`app/ask.mjs`, ADR 0028·0029·0031·0032·0050). 질문 하나는 설명 작업 하나다.
//! 작업은 차례(사용자 질문이 미리 설명보다 먼저, 같은 스레드는 들어온 순서) → 분야 판정 → 설명 → 근거·저장 → (뒤에서) 학습 분류로 흐른다.
//! 모델 실행은 `Explainer` 로만 한다. 용어 추출(`/api/wiki/extract`, 0.x 는 server.mjs)도 같은 생성기를 쓰므로 여기 둔다.
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use docent_core::ask_request::{AskRequest, parse_ask, request_key};
use docent_core::conversations::thread_rows;
use docent_core::depth::{parse_domains, resolve, thinking};
use docent_core::dialogue::{Card, action_of, parse_cards, question_context, recent_dialogue, detail_instruction, steer_message, style_instruction};
use docent_core::evidence::{Prepared, extract_citations_indexed, prepare_evidence, retain_evidence};
use docent_core::related;
use docent_core::session_view::{is_auto, split_title};
use docent_core::js::{JsObject, JsValue, stringify};
use docent_core::i18n::{Lang, docent_prompt, marker_slots, t};
use docent_core::review::extract_term_spans;
use docent_core::slots::parse_answer;
use docent_core::thread::thread_of;
use docent_core::trim::{MAX_CHARS, trim_plan};
use docent_core::work_map::{MapContext, WorkFacts, WorkMap, build_map};
use tokio::sync::{oneshot, watch};

use crate::about;
use crate::capacity::Capacity;
use crate::catalog::{Catalog, repo_root};
use crate::code_context;
use crate::conversation::{CodeContext, Pool, Question, Related, fit_transcript};
use crate::error::{Error, Result};
use crate::glossary;
use crate::jev::{Jev, filter_terms};
use crate::jobs::{Job, Jobs, Meta};
use crate::jv::{self, arr, is_str, object, s, string_of};
use crate::learning;
use crate::models;
use crate::review;
use crate::runner::{Explainer, Once, Signal, TurnHooks};
use crate::store::{Begun, Settled, Store, has_details};
use crate::tools::{self, Tool};
use crate::wiki;

const MANUAL_GRACE: Duration = Duration::from_millis(1500);
/// 프로필 하나에서 함께 도는 미리 설명 수(ADR 0153).
const AUTO_LANES: usize = 2;
const SOURCE_CACHE: usize = 8;
/// 함께 보는 지난 세션 수, 읽을 세션 파일 크기, 지난 세션을 찾고 읽는 데 쓰는 시간(ADR 0152). 넘으면 지난 세션 없이 답한다.
const PAST_SESSIONS: usize = 6;
const PAST_BYTES: f64 = 40.0 * 1024.0 * 1024.0;
const PAST_WAIT: Duration = Duration::from_secs(6);
/// 동시에 돌리는 설명 작업 수 상한 (ADR 0075). 몰려든 요청은 전사 읽기와 분야 판정 전에 순서를 기다린다.
const MAX_JOBS: usize = 8;

/// 뒤늦은 학습 분류가 보고 있는 화면에 알리는 곳 `(sessionId, profileId, payload)`. 라이브 허브(슬라이스 D)가 붙는다.
pub type Notify = Box<dyn Fn(&str, &str, JsValue) + Send + Sync>;

/// 프롬프트 파일 경로. 도슨트, 학습 분류, 용어 추출, 세션 이름표는 언어별로 셋(`Lang as usize` 차례), 분야 판정은 영어 열거값만 내므로 한 벌.
pub struct Prompts {
    pub docent: [String; 3],
    pub planner: [String; 3],
    pub domains: String,
    pub keywords: [String; 3],
    pub about: [String; 3],
    pub glossary: [String; 3],
}

impl Prompts {
    /// 모든 프롬프트를 `tmp_root` 에 쓴다. ko 는 예전 이름(`docent.md` 등), 다른 언어는 이름 뒤에 `-<언어>` 를 붙인다.
    pub fn write(tmp_root: &Path) -> std::io::Result<Self> {
        let file = |name: &str, text: &str| -> std::io::Result<String> {
            let path = tmp_root.join(name);
            std::fs::write(&path, text)?;
            Ok(path.to_string_lossy().into_owned())
        };
        let per_lang = |stem: &str, ext: &str, text: fn(Lang) -> String| -> std::io::Result<[String; 3]> {
            let name = |lang: Lang| if lang == Lang::Ko { format!("{stem}.{ext}") } else { format!("{stem}-{}.{ext}", lang.tag()) };
            Ok([file(&name(Lang::Ko), &text(Lang::Ko))?, file(&name(Lang::En), &text(Lang::En))?, file(&name(Lang::ZhCn), &text(Lang::ZhCn))?])
        };
        Ok(Self {
            docent: per_lang("docent", "md", docent_prompt)?,
            planner: per_lang("learning-planner", "txt", learning::planning_prompt)?,
            keywords: per_lang("keyword-extractor", "txt", wiki::keyword_prompt)?,
            about: per_lang("session-about", "txt", about::prompt)?,
            glossary: per_lang("glossary-entry", "txt", glossary::prompt)?,
            domains: file("domain-classifier.txt", docent_core::depth::DOMAINS_PROMPT)?,
        })
    }
}

// ───────── 차례 ─────────

#[derive(Default)]
struct Lane {
    manual: usize,
    last_manual: Option<Instant>,
    auto_busy: usize,
    waiters: VecDeque<(u64, oneshot::Sender<()>)>,
}

/// 사용자 질문이 미리 설명보다 먼저다. 미리 설명은 프로필마다 둘까지, 사용자 질문이 끝나고 잠깐 뒤에 시작한다.
#[derive(Clone, Default)]
struct Gate(Arc<Mutex<(HashMap<String, Lane>, u64)>>);

enum GateTurn {
    Manual(Gate, String),
    Auto(Gate, String),
}

impl Drop for GateTurn {
    fn drop(&mut self) {
        let (gate, id) = match self {
            GateTurn::Manual(gate, id) => {
                let mut st = gate.0.lock().expect("gate");
                let lane = st.0.entry(id.clone()).or_default();
                lane.manual = lane.manual.saturating_sub(1);
                lane.last_manual = Some(Instant::now());
                (gate.clone(), id.clone())
            }
            GateTurn::Auto(gate, id) => {
                let mut st = gate.0.lock().expect("gate");
                let lane = st.0.entry(id.clone()).or_default();
                lane.auto_busy = lane.auto_busy.saturating_sub(1);
                drop(st);
                (gate.clone(), id.clone())
            }
        };
        gate.pump(&id);
    }
}

impl Gate {
    fn pump(&self, id: &str) {
        let mut st = self.0.lock().expect("gate");
        let lane = st.0.entry(id.to_string()).or_default();
        loop {
            if lane.auto_busy >= AUTO_LANES || lane.manual > 0 || lane.waiters.is_empty() {
                return;
            }
            if let Some(wait) = lane.last_manual.map(|at| (at + MANUAL_GRACE).saturating_duration_since(Instant::now())).filter(|w| !w.is_zero()) {
                let (gate, id) = (self.clone(), id.to_string());
                tokio::spawn(async move {
                    tokio::time::sleep(wait).await;
                    gate.pump(&id);
                });
                return;
            }
            lane.auto_busy += 1;
            let (_, grant) = lane.waiters.pop_front().expect("checked");
            if grant.send(()).is_err() {
                lane.auto_busy -= 1;
            }
        }
    }

    /// 사용자 질문. 바로 시작하고, 돌려받은 것을 놓으면 끝을 알린다.
    fn manual(&self, id: &str) -> GateTurn {
        self.0.lock().expect("gate").0.entry(id.to_string()).or_default().manual += 1;
        GateTurn::Manual(self.clone(), id.to_string())
    }

    /// 미리 설명 차례를 기다린다.
    async fn auto(&self, id: &str, signal: &Signal) -> Result<GateTurn> {
        let (ticket, rx) = {
            let mut st = self.0.lock().expect("gate");
            st.1 += 1;
            let ticket = st.1;
            let (tx, rx) = oneshot::channel();
            st.0.entry(id.to_string()).or_default().waiters.push_back((ticket, tx));
            (ticket, rx)
        };
        self.pump(id);
        tokio::select! {
            _ = rx => Ok(GateTurn::Auto(self.clone(), id.to_string())),
            () = signal.wait() => {
                let mut st = self.0.lock().expect("gate");
                let lane = st.0.entry(id.to_string()).or_default();
                match lane.waiters.iter().position(|(t, _)| *t == ticket) {
                    Some(at) => {
                        lane.waiters.remove(at);
                        Err(Error::cancelled())
                    }
                    None => {
                        drop(st);
                        Ok(GateTurn::Auto(self.clone(), id.to_string()))
                    }
                }
            }
        }
    }

    fn waiting(&self, id: &str) -> usize {
        self.0.lock().expect("gate").0.get(id).map_or(0, |lane| lane.waiters.len())
    }
}

/// 같은 스레드의 질문은 들어온 순서대로 하나씩 (ADR 0029 §4). tokio 의 Mutex 는 들어온 순서대로 넘긴다.
/// 기다리다 중단되면 뒤 순서는 그대로 이어진다.
#[derive(Default)]
struct Turns(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

struct TurnGuard<'a> {
    turns: &'a Turns,
    key: String,
    lock: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Drop for TurnGuard<'_> {
    fn drop(&mut self) {
        drop(self.lock.take());
        let mut map = self.turns.0.lock().expect("turns");
        if map.get(&self.key).is_some_and(|lane| Arc::strong_count(lane) == 1) {
            map.remove(&self.key);
        }
    }
}

impl Turns {
    async fn take(&self, key: String, signal: &Signal) -> Result<TurnGuard<'_>> {
        let lane = self.0.lock().expect("turns").entry(key.clone()).or_default().clone();
        // 기다리던 잠금(과 그 Arc)은 중단되면 여기서 사라진다. 그다음 지킴이를 놓아야 빈 차례가 지도에서 지워진다.
        let lock = signal.or_cancel(async move { Ok(lane.lock_owned().await) }).await;
        let mut guard = TurnGuard { turns: self, key, lock: None };
        guard.lock = Some(lock?);
        Ok(guard)
    }
}

// ───────── 설명 요청 ─────────

/// 요청을 열어 받은 것. 진행 중인 작업이거나 저장된 결과.
pub enum Opened {
    Job(Arc<Job>),
    Answer(JsValue),
    Error(Error),
}

struct Source {
    original: Arc<String>,
    prepared: Arc<Prepared>,
    /// 첫 메시지의 작업 지도. 같은 원문이면 cut 도 같으므로 렌더한 그대로 둔다.
    map: Arc<WorkMap>,
    /// 코드 맥락 재료. 코드 맥락 자체는 캐시하지 않는다(ADR 0094 3절).
    facts: Option<Arc<WorkFacts>>,
    cwd: Option<String>,
    remote: bool,
}

impl Source {
    /// 지금 디스크에서 읽는 코드 맥락. 파일 읽기는 blocking 에서 한다.
    fn code_context(self: Arc<Self>) -> CodeContext {
        Box::new(move |room| {
            Box::pin(async move {
                tokio::task::spawn_blocking(move || {
                    let home = std::env::home_dir();
                    let inputs = code_context::Inputs { cwd: self.cwd.as_deref(), home: home.as_deref(), remote: self.remote, facts: self.facts.as_deref() };
                    code_context::render(&inputs, room)
                })
                .await
                .unwrap_or_default()
            })
        })
    }
}

struct Input {
    profile_id: JsValue,
    current: JsValue,
    request: AskRequest,
    cards: Vec<Card>,
    thread: String,
    request_id: JsValue,
}

type Extracting = watch::Receiver<Option<Result<JsValue>>>;

pub struct Ask<E: Explainer> {
    explainer: Arc<E>,
    store: Arc<Store>,
    catalog: Arc<Catalog>,
    prompts: Prompts,
    threads: Arc<Pool<E>>,
    jobs: Jobs,
    gate: Gate,
    turns: Turns,
    slots: Capacity,
    sources: Mutex<VecDeque<(String, Arc<Source>)>>,
    extracting: Mutex<HashMap<String, Extracting>>,
    /// `session-about.json` 쓰기를 한 줄로 세운다.
    about_file: tokio::sync::Mutex<()>,
    /// `glossary.json` 쓰기를 한 줄로 세운다.
    glossary_file: tokio::sync::Mutex<()>,
    notify: Notify,
    jev: Arc<Jev>,
}

/// `input.<key> ?? fallback`.
fn or_default(input: &JsValue, key: &str, fallback: JsValue) -> JsValue {
    let v = input.get(key);
    if v.is_nullish() { fallback } else { v.clone() }
}

fn profile_of(input: &JsValue) -> JsValue {
    or_default(input, "profileId", s("default"))
}

fn focus_js(request: &AskRequest) -> JsValue {
    request.focus.as_ref().map_or(JsValue::Null, |f| object([("label", JsValue::String(f.label.clone())), ("text", JsValue::String(f.text.clone()))]))
}

impl<E: Explainer> Ask<E> {
    pub fn new(explainer: Arc<E>, store: Arc<Store>, catalog: Arc<Catalog>, prompts: Prompts, notify: Notify, jev: Arc<Jev>) -> Arc<Self> {
        let threads = Pool::new(explainer.clone(), prompts.docent.clone());
        Arc::new(Self {
            explainer,
            store,
            catalog,
            prompts,
            threads,
            jobs: Jobs::default(),
            gate: Gate::default(),
            turns: Turns::default(),
            slots: Capacity::new(MAX_JOBS),
            sources: Mutex::default(),
            extracting: Mutex::default(),
            about_file: tokio::sync::Mutex::default(),
            glossary_file: tokio::sync::Mutex::default(),
            notify,
            jev,
        })
    }

    /// 정규화 전사, 근거 표식, 작업 지도. 같은 전사면 다시 계산하지 않는다. 계산은 잠금 밖 blocking 에서 한다.
    async fn session_source(&self, id: &str) -> Result<Arc<Source>> {
        let text = self.catalog.session_text(id).await?;
        let original = text.md;
        {
            let mut cache = self.sources.lock().expect("sources");
            if let Some(at) = cache.iter().position(|(key, s)| key == id && s.original == original) {
                let hit = cache.remove(at).expect("found");
                cache.push_back(hit.clone());
                return Ok(hit.1);
            }
        }
        let (sid, md, facts, remote) = (id.to_string(), original.clone(), text.facts, text.remote);
        let built = tokio::task::spawn_blocking(move || -> Result<Source> {
            let prepared = prepare_evidence(&md, &sid)?;
            let cut = trim_plan(&prepared.transcript, MAX_CHARS).0;
            let cwd = learning::transcript_cwd(&md);
            let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64);
            let ctx = MapContext { cwd: cwd.as_deref(), offset_min: docent_core::js::local_offset_min(now_ms), adapter: facts.is_some(), remote };
            let map = build_map(&prepared.transcript, facts.as_deref().cloned().unwrap_or_default(), cut, &ctx);
            Ok(Source { prepared: Arc::new(prepared), map: Arc::new(map), original: md, facts, cwd, remote })
        })
        .await
        .map_err(|_| Error::internal(t(self.store.lang(), "server.ask.source_failed")))??;
        let entry = Arc::new(built);
        let mut cache = self.sources.lock().expect("sources");
        cache.retain(|(key, _)| key != id);
        cache.push_back((id.to_string(), entry.clone()));
        while cache.len() > SOURCE_CACHE {
            cache.pop_front();
        }
        Ok(entry)
    }

    /// 같은 프로젝트의 지난 세션 `(제목, 전사)`. 이 컴퓨터의 사람 세션만, 최근 순. 저장소가 없고 홈 폴더에서 연 세션은 서로 상관없는 일이라 묶지 않는다.
    /// 묻는 세션보다 나중에 움직인 세션은 "지난" 일이 아니라 뺀다.
    async fn past_sessions(&self, id: &str) -> Vec<(String, Arc<String>)> {
        let Ok(list) = self.catalog.list(true).await else { return vec![] };
        let Some(own) = list.iter().find(|entry| is_str(entry.get("id"), id)) else { return vec![] };
        let place = if own.get("repo").truthy() { "repo" } else { "cwd" };
        let project = own.get(place);
        if !project.truthy() || (place == "cwd" && jv::strict_eq(project, own.get("home"))) {
            return vec![];
        }
        let small = |entry: &JsValue| !matches!(entry.get("bytes"), JsValue::Number(n) if *n > PAST_BYTES);
        let until = string_of(own.get("updated"));
        let mut past: Vec<&JsValue> = list
            .iter()
            .filter(|entry| !is_str(entry.get("id"), id) && !is_auto(entry) && small(entry) && jv::strict_eq(entry.get(place), project) && string_of(entry.get("updated")) <= until)
            .collect();
        // 등록한 에이전트의 대화는 프로세스를 띄워 받는다. 사용자가 열지 않은 세션 때문에 설명을 늦추지 않는다(ADR 0155).
        past.retain(|entry| !self.catalog.owns(crate::catalog::ACP, &string_of(entry.get("id"))));
        past.sort_by_key(|entry| std::cmp::Reverse(string_of(entry.get("updated"))));
        if place == "repo" {
            // `repo` 는 폴더 이름뿐이라 이름이 같은 다른 저장소가 섞일 수 있다. 실제 경로로 한 번 더 거른다.
            let (home, cwds) = (string_of(own.get("cwd")), past.iter().map(|entry| string_of(entry.get("cwd"))).collect::<Vec<_>>());
            let same = tokio::task::spawn_blocking(move || {
                let root = repo_root(&home);
                cwds.iter().map(|cwd| root.is_some() && repo_root(cwd) == root).collect::<Vec<bool>>()
            })
            .await
            .unwrap_or_default();
            let mut same = same.into_iter();
            past.retain(|_| same.next().unwrap_or(false));
        }
        let mut out = Vec::new();
        for entry in past.into_iter().take(PAST_SESSIONS) {
            if let Ok(md) = self.catalog.transcript(&string_of(entry.get("id"))).await {
                out.push((split_title(&jv::string_or_empty(entry.get("title"))).title.chars().take(60).collect(), md));
            }
        }
        out
    }

    /// 이번 질문에 맞는 기록 줄. 전사에서 줄어든 이 세션 앞부분과 지난 세션에서 찾는다. 못 찾거나 늦으면 빈 목록이고 설명은 그대로 진행한다.
    async fn related(&self, id: &str, source: &Arc<Source>, ask: &AskRequest) -> Related {
        let past = if source.remote { vec![] } else { tokio::time::timeout(PAST_WAIT, self.past_sessions(id)).await.unwrap_or_default() };
        // 앱이 만든 요청문("쉽게 설명해줘")의 낱말은 찾는 데 도움이 되지 않는다.
        let question = JsValue::String(ask.question.clone());
        let question = if action_of(&question).is_some() { String::new() } else { string_of(&question) };
        let focus = ask.focus.as_ref().map_or_else(String::new, |f| f.text.to_utf8_lossy());
        let source = source.clone();
        tokio::task::spawn_blocking(move || {
            let sent = retain_evidence(&source.prepared, &fit_transcript(&source.prepared.transcript));
            let skip = sent.sources.iter().map(|s| s.id.as_str()).collect();
            let mut all = related::passages(&source.prepared.transcript, None, &skip);
            let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64);
            let offset = docent_core::js::local_offset_min(now_ms);
            let mut lines = Related::default();
            for (title, md) in &past {
                all.extend(related::passages(md, Some(title), &Default::default()));
                if let Some((ts, words)) = related::last_words(md) {
                    lines.past.push(related::past_line(title, ts.as_deref(), &words, offset));
                }
            }
            lines.passages = related::pick(&question, &focus, &all).into_iter().map(|p| related::line(p, offset)).collect();
            lines
        })
        .await
        .unwrap_or_default()
    }

    /// 설명 깊이 (`depth.mjs` 의 depthDecider). 분야별 깊이를 설정한 프로필이고 질문이 깊이를 고르지 않았을 때만 모델로 분야를 짧게 판정한다.
    /// 판정이 실패하면: 고른 모델이 있으면 실패, 기본 모델이면 분야 없이 프로필 기본값. 중단은 그대로 중단.
    async fn decide_depth(&self, job: &Job, profile: &JsValue, request: &AskRequest, model: &JsValue, lang: Lang) -> Result<(JsValue, &'static str)> {
        if let Some(difficulty) = &request.difficulty {
            return Ok((s(difficulty), "question"));
        }
        if profile.get("domainDifficulties").as_object().is_none_or(JsObject::is_empty) {
            return Ok(resolve(profile, &[]));
        }
        job.stage("planning");
        let focus = request.focus.as_ref().map_or(JsValue::Null, |f| JsValue::String(f.label.clone()));
        let task = stringify(&object([("question", JsValue::String(request.question.clone())), ("focus", focus)])).unwrap_or_default();
        let call = Once { signal: Some(&job.signal), lang, ..Once::new(&self.prompts.domains, &task, model) };
        let domains = match self.explainer.once(call).await {
            Ok(raw) => parse_domains(&raw),
            Err(e) if model.truthy() || e.cancelled => return Err(e),
            Err(_) => vec![],
        };
        Ok(resolve(profile, &domains))
    }

    /// 설명 → 근거 검증 → 저장 → (뒤에서) 학습 분류. 설명은 스레드 대화에서 스트림으로 나온다.
    async fn explain(self: &Arc<Self>, job: &Arc<Job>, input: &Input) -> Result<JsValue> {
        let store = &self.store;
        let begun = store.begin_request(&input.profile_id, &input.request_id, &job.signature).await?;
        let request = match begun {
            Begun::Settled(Settled::Answer(answer)) => return Ok(answer),
            Begun::Settled(Settled::Error(e) | Settled::Cancelled(e)) => return Err(e),
            Begun::Request(request) => request,
        };
        let started = Instant::now();
        match self.explain_begun(job, input, &request, started).await {
            Ok(response) => Ok(response),
            Err(e) => {
                let e = e.for_job();
                store.settle_request(&request, &e, job.signal.aborted() || e.cancelled).await?;
                Err(e)
            }
        }
    }

    async fn explain_begun(self: &Arc<Self>, job: &Arc<Job>, input: &Input, request: &crate::store::Request, started: Instant) -> Result<JsValue> {
        let (store, ask) = (&self.store, &input.request);
        if job.signal.aborted() {
            return Err(Error::cancelled());
        }
        let session_id = ask.id.to_utf8_lossy();
        // 이 답의 언어. 진행 중에 언어가 바뀌어도 이 답과 그 학습 분류는 시작한 언어로 끝난다.
        let lang = store.lang();
        let chosen = models::selected_model(input.current.get("model"), lang).await?;
        let provider = self.catalog.provider_id(&session_id)?;
        let (source, records) = tokio::join!(self.session_source(&session_id), store.history(Some(&session_id), &input.profile_id));
        let (source, records) = (source?, records?);
        let (model, model_source) = explaining_model(chosen, &source, &provider).await;
        let selector = model.get("selector");
        let current = learning::profile(store, &input.profile_id).await?;
        let key = pool_key(&current, &session_id, &input.thread, &model, lang);
        // 준비하는 동안 생성기를 켜 둔다(1초 남짓). 못 띄우면 아래에서 물을 때 같은 오류를 만난다.
        let _ = self.threads.warm(&key, &model, lang);
        // 0.x `sourceScope(id, provider.host, …)`: 다른 컴퓨터 세션은 `project:<peer>:<cwd>`, 이 컴퓨터는 `project:local:<cwd>`.
        let scope = learning::source_scope(&session_id, provider.strip_prefix('@'), &source.original);
        let thread = s(&input.thread);
        let own = thread_rows(&records, &thread);
        let focus = focus_js(ask);
        let mut context = learning::planning_context(store, &input.profile_id, &scope, &JsValue::String(ask.question.clone()), ask.auto, &focus).await?;
        let cards = arr(input.cards.iter().map(Card::to_js).collect());
        jv::set(&mut context, "dialogue", arr(recent_dialogue(&own)));
        jv::set(&mut context, "cards", cards);
        let (difficulty, difficulty_source) = self.decide_depth(job, context.get("profile"), ask, &model, lang).await?;
        let thinking = thinking(&string_of(&difficulty)).unwrap_or("low");
        job.stage("explaining");
        // 분야 판정 중에 들어온 바로잡기는 질문에 합쳐서 설명을 시작한다.
        let steers = job.steers();
        let early: String = steers.iter().map(|m| format!("\n(바로잡기) {m}")).collect();
        let (on_delta, on_restart) = (job.clone(), job.clone());
        let used = Arc::new(Mutex::new(None));
        let on_usage = used.clone();
        let hooks = TurnHooks {
            on_delta: Box::new(move |text| on_delta.emit(object([("type", s("delta")), ("text", s(text))]))),
            on_restart: Box::new(move || on_restart.emit(object([("type", s("reset"))]))),
            on_usage: Box::new(move |usage| *on_usage.lock().expect("usage") = Some(usage)),
        };
        let related = job.signal.or_cancel(async { Ok(self.related(&session_id, &source, ask).await) }).await?;
        let asked_about = format!("{}\n{}", ask.question.to_utf8_lossy(), ask.focus.as_ref().map_or_else(String::new, |f| f.text.to_utf8_lossy()));
        let words = glossary::hints(&glossary::read(store).await, lang, &string_of(&input.profile_id), &asked_about);
        let registrar = job.clone();
        let register = move |steer: Option<crate::jobs::SteerHandler>| {
            registrar.set_steer_handler(steer.map(|steer| Arc::new(move |message: String| steer(steer_message(&message))) as crate::jobs::SteerHandler));
        };
        let asked = self
            .threads
            .ask(Question {
                key,
                thread: &input.thread,
                model: &model,
                prepared: &source.prepared,
                map: &source.map,
                auto: ask.auto,
                // 프로필 스위치(기본 켬). 자동 미리 설명과 이미 시도한 스레드는 `Pool::ask` 가 거른다.
                code: code_for(context.get("profile"), &source),
                related,
                records: &own,
                instructions: format!("{}\n{words}{}{}", learning::explanation_hints(&context, &difficulty, difficulty_source), style_instruction(ask.style.as_deref()), question_context(ask.focus.as_ref())),
                question: format!("{}{early}", ask.question.to_utf8_lossy()),
                thinking,
                lang,
                signal: &job.signal,
                hooks,
                register: &register,
                late: &|| job.steers().iter().skip(steers.len()).map(|m| format!("\n(바로잡기) {m}")).collect(),
            })
            .await?;
        let cited = extract_citations_indexed(&asked.raw, &asked.prepared, &asked.indexed);
        let raw = cited.raw;
        let (terms, terms_by) = self.terms_of(&raw, lang).await;
        let terms = arr(terms);
        let mut answer = JsObject::new();
        answer.set("raw", s(&raw));
        answer.spread(&parse_answer(&raw).to_js());
        answer.set("ms", JsValue::Number(started.elapsed().as_millis() as f64));
        answer.set("difficulty", difficulty);
        answer.set("difficultySource", s(difficulty_source));
        answer.set("terms", terms.clone());
        answer.set("citations", arr(cited.citations.iter().map(|c| c.citation_js()).collect()));
        answer.set("requestId", input.request_id.clone());
        answer.set("model", if selector.is_nullish() { JsValue::Null } else { selector.clone() });
        answer.set("modelSource", s(model_source));
        if let Some(usage) = *used.lock().expect("usage") {
            answer.set("usage", usage.to_js());
        }
        answer.set("thread", thread.clone());
        let cwd = scope.get("cwd");
        let project = if cwd.truthy() { s(Path::new(&string_of(cwd)).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().as_str()) } else { JsValue::Null };
        let mut entry = object([("provider", s(&provider)), ("project", project), ("terms", terms), ("termsBy", s(terms_by)), ("lang", s(lang.tag()))]);
        let steers = job.steers();
        if !steers.is_empty() {
            jv::set(&mut entry, "steers", arr(steers.iter().map(|m| s(m)).collect()));
        }
        let done = store.complete_answer(request, &context, &JsValue::Object(answer), &entry).await?;
        let response = done.get("response").clone();
        self.classify_later(context, response.clone(), done.get("startedAt").clone(), model, lang, session_id, input.thread.clone(), input.cards.clone());
        Ok(response)
    }

    /// 답 속의 `단어(뜻)` 들과 누가 걸렀는지. Jev 가 있으면 "앞 단어의 뜻 풀이인가" 로 거른다(`review.mjs` filterTerms). 없거나 실패하면 규칙 결과.
    async fn terms_of(&self, raw: &str, lang: Lang) -> (Vec<JsValue>, &'static str) {
        let rule_terms = extract_term_spans(raw, lang);
        let jev_terms = filter_terms(&self.jev, raw, &rule_terms).await;
        let by = if jev_terms.is_some() { "jev" } else { "rule" };
        (jev_terms.unwrap_or(rule_terms).into_iter().map(|term| object([("term", s(&term.term)), ("gloss", s(&term.gloss))])).collect(), by)
    }

    /// 저장된 답의 "더 자세히" 를 쓰는 작업(ADR 0154). 이미 썼으면 그 답을, 쓰는 중이면 그 작업을 준다.
    pub async fn open_detail(self: &Arc<Self>, input: &JsValue) -> Result<Opened> {
        let profile_id = profile_of(input);
        let current = learning::profile(&self.store, &profile_id).await?;
        let record_id = jv::string_or_empty(input.get("recordId"));
        let request_id = format!("detail:{record_id}");
        let key = request_key(&string_of(&profile_id), &s(&request_id))?;
        let record = self
            .store
            .history(None, &profile_id)
            .await?
            .into_iter()
            .find(|row| !record_id.is_empty() && is_str(row.get("recordId"), &record_id) && row.get("answer").truthy())
            .ok_or_else(|| Error::new(404, t(self.store.lang(), "server.ask.no_answer")))?;
        if let Some(running) = self.jobs.get(&key) {
            return Ok(Opened::Job(running));
        }
        if has_details(record.get("answer")) {
            return Ok(Opened::Answer(record.get("answer").clone()));
        }
        let (question, focus) = (string_of(record.get("question")), record.get("focus").clone());
        // 세션을 비워 두면 진행 중 질문 목록(`/api/jobs`)에 나오지 않는다. 답 안에서만 보이는 작업이다.
        let meta = Meta { profile_id: string_of(&profile_id), session_id: String::new(), request_id, question, focus, thread: String::new(), auto: false, difficulty: None, style: None };
        let this = self.clone();
        Ok(Opened::Job(self.jobs.start(key, String::new(), meta, async move |job| this.detail(&job, &profile_id, &current, &record).await.map_err(Error::for_job))))
    }

    async fn detail(&self, job: &Arc<Job>, profile_id: &JsValue, current: &JsValue, record: &JsValue) -> Result<JsValue> {
        let (store, lang) = (&self.store, self.store.lang());
        let session = record.get("sessionId").clone();
        let session_id = string_of(&session);
        let answer = record.get("answer");
        let mut asked = JsObject::new();
        asked.set("id", session.clone());
        asked.set("question", record.get("question").clone());
        asked.set("focus", record.get("focus").clone());
        let ask = parse_ask(&JsValue::Object(asked))?;
        let _gate = self.gate.manual(&string_of(profile_id));
        let records = store.history(Some(&session_id), profile_id).await?;
        let thread = if ask.focus.is_some() { thread_of(&session, &focus_js(&ask), &records) } else { String::new() };
        let _turn = self.turns.take(format!("{}\n{session_id}\n{thread}", string_of(profile_id)), &job.signal).await?;
        // 기다리는 사이 다른 요청이 이미 썼을 수 있다.
        let records = store.history(Some(&session_id), profile_id).await?;
        if let Some(row) = records.iter().find(|row| jv::strict_eq(row.get("recordId"), record.get("recordId")) && has_details(row.get("answer"))) {
            return Ok(row.get("answer").clone());
        }
        let _slot = self.slots.acquire(Some(&job.signal)).await?;
        job.stage("explaining");
        let chosen = models::selected_model(current.get("model"), lang).await?;
        let provider = self.catalog.provider_id(&session_id)?;
        let source = self.session_source(&session_id).await?;
        let (model, _) = explaining_model(chosen, &source, &provider).await;
        let key = pool_key(current, &session_id, &thread, &model, lang);
        let _ = self.threads.warm(&key, &model, lang);
        let related = job.signal.or_cancel(async { Ok(self.related(&session_id, &source, &ask).await) }).await?;
        let rows = thread_rows(&records, &s(&thread));
        let difficulty = string_of(answer.get("difficulty"));
        let head = marker_slots(lang)[0].1;
        let said: Vec<String> = [answer.get("headline"), answer.get("explain")].into_iter().filter(|v| v.truthy()).map(string_of).collect();
        let (on_delta, on_restart) = (job.clone(), job.clone());
        let hooks = TurnHooks {
            on_delta: Box::new(move |text| on_delta.emit(object([("type", s("delta")), ("text", s(text))]))),
            on_restart: Box::new(move || on_restart.emit(object([("type", s("reset"))]))),
            on_usage: Box::new(|_| {}),
        };
        let asked = self
            .threads
            .ask(Question {
                key,
                thread: &thread,
                model: &model,
                prepared: &source.prepared,
                map: &source.map,
                auto: false,
                code: code_for(current, &source),
                related,
                records: &rows,
                instructions: format!("이번에 쓸 설명 깊이: {difficulty}\n{}\n{}", detail_instruction(&string_of(record.get("question")), &said.join("\n"), head), question_context(ask.focus.as_ref())),
                question: "이 답을 더 자세히 써 줘.".to_string(),
                thinking: thinking(&difficulty).unwrap_or("low"),
                lang,
                signal: &job.signal,
                hooks,
                register: &|_| {},
                late: &String::new,
            })
            .await?;
        let cited = extract_citations_indexed(&asked.raw, &asked.prepared, &asked.indexed);
        // 모델이 제목 줄을 붙여도 답 표식 읽기가 걷어 낸다.
        let details = parse_answer(&format!("-\n{head}\n{}", cited.raw)).details;
        if details.is_empty() {
            return Err(Error::new(502, t(lang, "server.ask.no_details")));
        }
        let (terms, _) = self.terms_of(&details.join("\n\n"), lang).await;
        let citations = cited.citations.iter().map(|c| c.citation_js()).collect();
        let record_id = string_of(record.get("recordId"));
        let answer = store.add_details(profile_id, &record_id, head, &details, citations, terms).await?;
        let payload = object([("kind", s("record")), ("recordId", s(&record_id)), ("requestId", answer.get("requestId").clone()), ("thread", s(&thread)), ("answer", answer.clone())]);
        (self.notify)(&session_id, &string_of(profile_id), payload);
        Ok(answer)
    }

    /// 답이 나온 뒤 학습 분류를 채우고, 보고 있는 화면에 카드 제목·핵심 단어·카드 제안을 알린다. 실패해도 답은 그대로다.
    #[allow(clippy::too_many_arguments)]
    fn classify_later(self: &Arc<Self>, context: JsValue, response: JsValue, started_at: JsValue, model: JsValue, lang: Lang, session_id: String, thread: String, cards: Vec<Card>) {
        let this = self.clone();
        tokio::spawn(async move {
            let task = learning::planning_input(&context, &response);
            let plan = match this.explainer.once(Once { lang, ..Once::new(&this.prompts.planner[lang as usize], &task, &model) }).await {
                Ok(raw) => learning::parse_plan(&raw, &context, lang),
                Err(_) => {
                    // 선택한 모델이 실패해도 다른 모델로 바꾸지 않는다. 분류를 추측하지 않고 알 수 없음으로 남긴다.
                    let mut plan = learning::parse_plan("", &context, lang);
                    jv::set(&mut plan, "warning", s(t(lang, "server.ask.classify_failed")));
                    plan
                }
            };
            let card = plan.get("card");
            let mut extra = JsObject::new();
            if card.truthy() && !is_str(card, &thread)
                && let Some(suggested) = cards.iter().find(|c| is_str(card, &c.thread))
            {
                extra.set("suggest", suggested.to_js());
            }
            let record_id = string_of(response.get("recordId"));
            match learning::apply_classification(&this.store, &context, &record_id, &plan, &started_at, extra).await {
                Ok(answer) => {
                    let profile_id = string_of(context.get("profile").get("id"));
                    let payload = object([("kind", s("record")), ("recordId", s(&record_id)), ("requestId", response.get("requestId").clone()), ("thread", s(&thread)), ("answer", answer)]);
                    (this.notify)(&session_id, &profile_id, payload);
                }
                Err(e) => eprintln!("docent: 학습 분류를 저장하지 못했어요 ({})", e.message),
            }
        });
    }

    /// 차례를 받은 뒤 설명한다. 미리 설명은 사용자 질문이 없을 때, 같은 스레드는 앞 질문이 끝난 뒤, 전체 작업은 상한 안에서.
    async fn run(self: Arc<Self>, job: Arc<Job>, input: Input) -> Result<JsValue> {
        let profile_id = string_of(&input.profile_id);
        let _gate = if input.request.auto { self.gate.auto(&profile_id, &job.signal).await? } else { self.gate.manual(&profile_id) };
        let _turn = self.turns.take(format!("{profile_id}\n{}\n{}", input.request.id.to_utf8_lossy(), input.thread), &job.signal).await?;
        let _slot = self.slots.acquire(Some(&job.signal)).await?;
        self.explain(&job, &input).await.map_err(Error::for_job)
    }

    fn job_of(&self, profile_id: &JsValue, request_id: &JsValue) -> Result<Option<Arc<Job>>> {
        Ok(self.jobs.get(&request_key(&string_of(profile_id), request_id)?))
    }

    /// 요청 확인 후 진행 중인 작업에 붙거나 새 작업을 연다.
    pub async fn open(self: &Arc<Self>, input: &JsValue) -> Result<Opened> {
        let profile_id = profile_of(input);
        let request_id = or_default(input, "requestId", s(&uuid::Uuid::new_v4().to_string()));
        // 0.x 의 검사 차례: 세션·질문, auto, 질문 대상, 카드, 프로필, 깊이, 설명 방식.
        let mut early = jv::spread(input);
        early.remove("difficulty");
        early.remove("style");
        parse_ask(&JsValue::Object(early))?;
        let cards = parse_cards(input.get("cards"))?;
        let current = learning::profile(&self.store, &profile_id).await?;
        let request = parse_ask(input)?;
        let key = request_key(&string_of(&profile_id), &request_id)?;
        // 설명 방식이 없는 요청의 서명은 예전과 같다. 저장된 요청을 같은 requestId 로 다시 받을 수 있다.
        let signature = request.signature();
        let join = || -> Result<Option<Arc<Job>>> {
            match self.jobs.get(&key) {
                Some(running) if running.signature != signature => Err(Error::new(409, t(self.store.lang(), "server.ask.request_reused"))),
                other => Ok(other),
            }
        };
        if let Some(running) = join()? {
            return Ok(Opened::Job(running));
        }
        // 완료된 요청은 이후 모델 설정·카탈로그와 무관하게 저장된 답을 돌려준다.
        match self.store.stored_request(&profile_id, &request_id, &signature).await? {
            Some(Settled::Answer(answer)) => return Ok(Opened::Answer(answer)),
            Some(Settled::Error(e) | Settled::Cancelled(e)) => return Ok(Opened::Error(e)),
            None => {}
        }
        // 스레드는 저장된 문답에서 정한다. 다시 설명한 답은 원래 답의 스레드에 남는다 (ADR 0053).
        let focus = focus_js(&request);
        let session = JsValue::String(request.id.clone());
        let thread = if request.focus.is_some() { thread_of(&session, &focus, &self.store.history(Some(&request.id.to_utf8_lossy()), &profile_id).await?) } else { String::new() };
        if let Some(running) = join()? {
            return Ok(Opened::Job(running));
        }
        let meta = Meta {
            profile_id: string_of(&profile_id),
            session_id: request.id.to_utf8_lossy(),
            request_id: string_of(&request_id),
            question: request.question.to_utf8_lossy(),
            focus,
            thread: thread.clone(),
            auto: request.auto,
            difficulty: request.difficulty.clone(),
            style: request.style.clone(),
        };
        let input = Input { profile_id, current, request, cards, thread, request_id };
        let this = self.clone();
        Ok(Opened::Job(self.jobs.start(key, signature, meta, move |job| this.run(job, input))))
    }

    /// 같은 프로필의 같은 요청이 진행 중인지.
    pub fn has(&self, profile_id: &str, request_id: &str) -> bool {
        self.jobs.get(&format!("{profile_id}:{request_id}")).is_some()
    }

    /// 중단. 진행 중이던 작업이 있었으면 참.
    pub async fn cancel(&self, input: &JsValue) -> Result<bool> {
        let profile_id = profile_of(input);
        learning::profile(&self.store, &profile_id).await?;
        Ok(self.job_of(&profile_id, input.get("requestId"))?.is_some_and(|job| job.cancel()))
    }

    /// 바로잡기. 진행 중인 설명이 없으면 409.
    pub async fn steer(&self, input: &JsValue) -> Result<()> {
        let profile_id = profile_of(input);
        learning::profile(&self.store, &profile_id).await?;
        let Some(message) = input.get("message").as_str().map(|m| m.trim()).filter(|m| !m.is_empty() && input.get("message").as_str().is_some_and(|raw| raw.len() <= 2000)) else {
            return Err(Error::new(400, t(self.store.lang(), "server.ask.steer_length")));
        };
        if self.job_of(&profile_id, input.get("requestId"))?.is_some_and(|job| job.steer(message.to_utf8_lossy())) {
            return Ok(());
        }
        Err(Error::new(409, t(self.store.lang(), "server.ask.steer_idle")))
    }

    /// 세션의 진행 중 작업 (새로고침 뒤 다시 붙기용). 앱이 만든 요청문에는 지금 언어의 행동 이름(`display`)을 붙인다.
    pub async fn list(&self, profile_id: &str, session_id: &str) -> Result<Vec<JsValue>> {
        learning::profile(&self.store, &s(profile_id)).await?;
        let lang = self.store.lang();
        let jobs = self.jobs.list(|meta| meta.profile_id == profile_id && meta.session_id == session_id);
        Ok(jobs
            .iter()
            .map(|job| {
                let meta = &job.meta;
                let mut out = JsObject::new();
                out.set("requestId", s(&meta.request_id));
                out.set("question", s(&meta.question));
                if let Some(action) = action_of(&s(&meta.question)) {
                    out.set("display", s(t(lang, &format!("action.{action}"))));
                }
                out.set("focus", meta.focus.clone());
                out.set("thread", s(&meta.thread));
                out.set("auto", JsValue::Bool(meta.auto));
                out.set("difficulty", meta.difficulty.as_deref().map_or(JsValue::Null, s));
                if let Some(style) = &meta.style {
                    out.set("style", s(style));
                }
                out.set("stage", s(job.stage_name()));
                out.set("text", s(&job.text()));
                JsValue::Object(out)
            })
            .collect())
    }

    /// 차례를 기다리는 미리 설명 수.
    pub fn waiting(&self, profile_id: &str) -> usize {
        self.gate.waiting(profile_id)
    }

    /// 진행 중인 작업을 모두 중단하고 끝날 때까지 기다린다.
    pub async fn close(&self) {
        let active = self.jobs.list(|_| true);
        for job in &active {
            job.cancel();
        }
        for job in &active {
            let _ = job.done().await;
        }
    }

    /// 같은 `key` 의 작업이 이미 돌고 있으면 그 결과를 같이 받고, 아니면 `work` 를 한 번 돌린다. 끝나면 키를 비운다.
    async fn coalesce(self: &Arc<Self>, key: String, work: impl Future<Output = Result<JsValue>> + Send + 'static) -> Result<JsValue> {
        let mut rx = {
            let mut running = self.extracting.lock().expect("extracting");
            match running.get(&key) {
                Some(rx) => rx.clone(),
                None => {
                    let (tx, rx) = watch::channel(None);
                    running.insert(key.clone(), rx.clone());
                    let this = self.clone();
                    tokio::spawn(async move {
                        let out = work.await;
                        this.extracting.lock().expect("extracting").remove(&key);
                        tx.send_replace(Some(out));
                    });
                    rx
                }
            }
        };
        let out = rx.wait_for(Option::is_some).await.map_err(|_| Error::internal(t(self.store.lang(), "server.ask.extract_unfinished")))?;
        out.clone().expect("checked")
    }

    /// 아직 단어를 뽑지 않은 문답을 모델 호출 한 번으로 정리한다. 같은 프로필의 동시 요청은 하나로 합친다.
    pub async fn extract_keywords(self: &Arc<Self>, profile_id: &JsValue) -> Result<JsValue> {
        let (this, profile_id) = (self.clone(), profile_id.clone());
        self.coalesce(jv::map_key(&profile_id), async move { this.extract_now(&profile_id).await }).await
    }

    /// 세션 하나의 지금 화면 언어 이름과 짧은 설명 `{title, about}` (ADR 0104). 같은 (프로필, 언어, 세션) 의 동시 요청은 하나로 합친다.
    pub async fn session_about(self: &Arc<Self>, profile_id: &JsValue, id: &str) -> Result<JsValue> {
        let key = format!("about\n{}\n{}\n{id}", jv::map_key(profile_id), self.store.lang().tag());
        let (this, profile_id, id) = (self.clone(), profile_id.clone(), id.to_string());
        self.coalesce(key, async move { this.about_now(&profile_id, &id).await }).await
    }

    async fn about_now(&self, profile_id: &JsValue, id: &str) -> Result<JsValue> {
        let lang = self.store.lang();
        let current = learning::profile(&self.store, profile_id).await?;
        let list = self.catalog.list(false).await?;
        let Some(entry) = list.iter().find(|entry| is_str(entry.get("id"), id)) else {
            return Err(Error::new(404, t(lang, "server.about.no_session")));
        };
        let title = split_title(&jv::string_or_empty(entry.get("title"))).title;
        let first = jv::string_or_empty(entry.get("first"));
        if title.is_empty() && first.trim().is_empty() {
            return Err(Error::new(422, t(lang, "server.about.no_material")));
        }
        if let Some(saved) = about::lookup(&self.store, lang, id, &title).await {
            return Ok(saved.to_js());
        }
        let model = models::selected_model(current.get("model"), lang).await?;
        let input = about::input(&title, &jv::string_or_empty(entry.get("project")), &first);
        let task = "위 세션 정보로 이름과 설명을 만들어 형식대로 출력한다.";
        let call = Once { input: &input, lang, ..Once::new(&self.prompts.about[lang as usize], task, &model) };
        let raw = self.explainer.once(call).await?;
        let made = about::parse_about(&raw).ok_or_else(|| Error::new(502, t(lang, "server.about.unreadable")))?;
        let _file = self.about_file.lock().await;
        about::save(&self.store, lang, id, &title, &made).await?;
        Ok(made.to_js())
    }

    /// 이 프로필의 지금 언어 사전 풀이.
    pub async fn book(&self, profile_id: &JsValue) -> review::Book {
        review::Book { file: glossary::read(&self.store).await, lang: self.store.lang(), profile_id: string_of(profile_id) }
    }

    /// 단어의 쉬운 풀이 `{term, senses}`. 없으면 만들고, 있으면 그대로 준다. 새 풀이가 많이 쌓였을 때만 다른 뜻이 있는지 다시 본다.
    pub async fn define_term(self: &Arc<Self>, profile_id: &JsValue, key: &str) -> Result<JsValue> {
        let coalesce_key = format!("define\n{}\n{}\n{key}", jv::map_key(profile_id), self.store.lang().tag());
        let (this, profile_id, key) = (self.clone(), profile_id.clone(), key.to_string());
        self.coalesce(coalesce_key, async move { this.define_now(&profile_id, &key).await }).await
    }

    async fn define_now(&self, profile_id: &JsValue, key: &str) -> Result<JsValue> {
        let lang = self.store.lang();
        let current = learning::profile(&self.store, profile_id).await?;
        let material = review::material(&self.store.history(None, profile_id).await?, key, lang)?;
        let profile = string_of(profile_id);
        let file = glossary::read(&self.store).await;
        let saved = glossary::entry(&file, lang, &profile, key);
        if glossary::fresh(saved, material.glosses.len()) {
            return Ok(saved.clone());
        }
        let known = glossary::known_senses(saved);
        let model = models::selected_model(current.get("model"), lang).await?;
        let input = glossary::input(&material, &known);
        let call = Once { input: &input, lang, ..Once::new(&self.prompts.glossary[lang as usize], "위 단어를 사전 형식으로 풀이한다.", &model) };
        let made = match self.explainer.once(call).await {
            Ok(raw) => glossary::parse_senses(&raw).filter(|new| !(new.is_empty() && known.is_empty())).ok_or_else(|| Error::new(502, t(lang, "server.review.define_unreadable"))),
            Err(e) => Err(e),
        };
        match made {
            Ok(new) => {
                let _file = self.glossary_file.lock().await;
                glossary::save(&self.store, lang, &profile, key, &material, new).await
            }
            // 이미 적어 둔 뜻이 있으면 그것을 보여 준다. 다음에 열 때 다시 본다.
            Err(_) if !known.is_empty() => Ok(saved.clone()),
            Err(e) => Err(e),
        }
    }

    async fn extract_now(&self, profile_id: &JsValue) -> Result<JsValue> {
        let current = learning::profile(&self.store, profile_id).await?;
        let (ids, input) = wiki::extract_input(&self.store.history(None, profile_id).await?);
        if ids.is_empty() {
            return Ok(object([("updated", JsValue::Number(0.0))]));
        }
        let lang = self.store.lang();
        let model = models::selected_model(current.get("model"), lang).await?;
        let task = "위 문답 목록에서 용어를 뽑아 형식대로 출력한다.";
        let call = Once { input: &input, lang, ..Once::new(&self.prompts.keywords[lang as usize], task, &model) };
        let by_id = match self.explainer.once(call).await {
            Ok(raw) => wiki::parse_extract(&raw, &ids).map_err(|_| Error::new(502, t(lang, "server.ask.extract_unreadable")))?,
            Err(e) => return Err(e),
        };
        let updated = self.store.save_keywords(profile_id, &by_id).await?;
        Ok(object([("updated", JsValue::Number(updated as f64))]))
    }
}

/// 설명할 모델과 그 출처. 프로필에서 고른 모델이 없으면 설명 대상 세션의 모델을 쓴다. 카탈로그에서 못 찾으면 기본 모델로 가고 답에 그렇게 남긴다 (ADR 0069).
async fn explaining_model(chosen: JsValue, source: &Source, provider: &str) -> (JsValue, &'static str) {
    if chosen.truthy() {
        return (chosen, "profile");
    }
    let from_session = models::session_model(&source.original, provider).await.get("model").clone();
    let by = if from_session.truthy() { "session" } else { "default" };
    (from_session, by)
}

/// 살아 있는 대화의 키. 같은 세션의 카드들이 대화 하나를 나눠 써 전사를 한 번만 보낸다(ADR 0160). 언어가 바뀌면 키가 달라 새 대화가 새 언어 프롬프트로 열린다.
/// 코드 맥락 스위치를 바꾸면 새 대화를 열어, 끄기 전에 보낸 파일 내용이 다시 가지 않게 한다.
/// Codex 는 앞에 보낸 글을 캐시에서 읽지 못하고 매번 다시 보내므로 카드마다 따로 둔다.
fn pool_key(profile: &JsValue, session_id: &str, thread: &str, model: &JsValue, lang: Lang) -> String {
    let selector = model.get("selector");
    let thread = if tools::first(model) == Some(Tool::Codex) { thread } else { "" };
    let code = profile.get("codeContext").truthy();
    format!("{}\n{session_id}\n{thread}\n{}\n{}\n{code}", string_of(profile.get("id")), if selector.is_nullish() { String::new() } else { string_of(selector) }, lang.tag())
}

/// 프로필 스위치(`codeContext`, 기본 켬)가 참일 때만 코드 맥락을 만든다.
fn code_for(profile: &JsValue, source: &Arc<Source>) -> Option<CodeContext> {
    matches!(profile.get("codeContext"), JsValue::Bool(true)).then(|| source.clone().code_context())
}

#[cfg(test)]
mod tests {
    use super::*;
    use docent_core::work_map::{Change, EditFact};

    /// 조립: 스위치가 꺼지면 `code` 가 없고, 다른 컴퓨터 세션 표시는 코드 맥락까지 전달된다.
    #[tokio::test]
    async fn code_context_switch_and_remote_reach_render() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
        let edit = EditFact { key: "k".into(), ts: None, agent: None, path: "a.rs".into(), change: Change::Create, anchors: vec![], snippet: String::new() };
        let source = |remote| {
            Arc::new(Source {
                original: Arc::new(String::new()),
                prepared: Arc::new(Prepared::new(String::new(), vec![])),
                map: Arc::new(WorkMap::default()),
                facts: Some(Arc::new(WorkFacts { edits: vec![edit.clone()], ..WorkFacts::default() })),
                cwd: Some(dir.path().to_string_lossy().into_owned()),
                remote,
            })
        };
        let on = object([("codeContext", JsValue::Bool(true))]);
        assert!(code_for(&object([("codeContext", JsValue::Bool(false))]), &source(false)).is_none());
        assert!(code_for(&JsValue::Null, &source(false)).is_none());
        assert_eq!(code_for(&on, &source(true)).unwrap()(16_000).await, "", "다른 컴퓨터");
        // 임시 폴더가 홈이거나 그 위인 환경에서는 만들지 않는 것이 맞으므로 이 확인을 건너뛴다.
        let home = std::env::home_dir().and_then(|h| h.canonicalize().ok());
        if home.is_some_and(|h| !h.starts_with(dir.path().canonicalize().unwrap())) {
            assert!(code_for(&on, &source(false)).unwrap()(16_000).await.contains("fn a() {}"));
        }
    }
}

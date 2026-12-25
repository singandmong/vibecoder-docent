//! 라이브 감시(`app/live.mjs`, `app/session-file.mjs` 의 이어 읽기, `app/antigravity.mjs` 의 `watch`).
//! 세션 파일을 1초마다 보고 새로 끝난 줄만 읽어 사건 카드로 바꾼다. 처음에는 꼬리의 최근 카드를 past 로 재생하고 hello 를 보낸다.
//! 분류 모드(Jev)는 감시자를 만들 때 정한다(`app/live.mjs:100`). 키가 없으면 차례 끝의 마지막 AI 글을 결과 카드로 보낸다.
//! 키가 늦게 들어오면(`secret.rs`) 도는 감시자는 다음 틱에 분류 모드로 바뀐다(감시자를 새로 만들지 않아 구독자와 미리 설명 허브가 끊기지 않는다).
//! 감시자는 세션마다 하나이고 `docent_core::watch::WatchRegistry`(계획 §10 `SessionWatch`)가 구독을 나눈다.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use docent_core::errors::HttpError;
use docent_core::js::{JsValue, utf16_len};
use docent_core::live::{REPLAY_JUDGE_MAX, REPLAY_MAX, is_alert, is_candidate, is_kept, replay_tail, replay_without_classifier};
use docent_core::watch::{Sender, Stop, WatchProvider};
use docent_transcripts::alerts::with_alerts;
use docent_transcripts::redact::redact_event;
use docent_transcripts::{Host, antigravity};

use crate::acp::Acp;
use crate::catalog::{Catalog, WatchTarget, node_io, read_range, read_tail};
use crate::jev::{EVENT_QUESTIONS, Jev};
use crate::jv::{now_iso, spread};

const POLL: Duration = Duration::from_millis(1000);
// 구독할 때 꼬리에서 다시 보여 줄 범위. 도구 결과가 커서 좁으면 사건이 거의 안 잡히므로, 후보가 모자라면 넓혀 가며 다시 읽는다.
const REPLAY_WINDOWS: [u64; 3] = [512 * 1024, 2 * 1024 * 1024, 8 * 1024 * 1024];
const EVENT_STATE_MAX: usize = 12_000;
const OMITTED: &str = "\n\n[중간 기록 생략]\n\n";
// Jev 키가 없을 때: AI 글이 이만큼 이어지지 않으면 그 차례가 끝난 것으로 보고 마지막 답을 결과 카드로 보낸다 (ADR 0087).
const TURN_QUIET: Duration = Duration::from_millis(15_000);
const CATEGORIES: [&str; 4] = ["question", "result", "plan", "routine"];
/// 감시 출처를 잃었을 때의 표식. 화면에는 `live.notice.source_lost` 로 나간다.
const SOURCE_LOST: &str = "source-lost";

fn kind_is(ev: &JsValue, kind: &str) -> bool {
    ev.get("kind").as_str().is_some_and(|k| k.eq_str(kind))
}

/// `{...ev, ...extra}`.
fn with(ev: &JsValue, extra: impl IntoIterator<Item = (&'static str, JsValue)>) -> JsValue {
    let mut out = spread(ev);
    for (k, v) in extra {
        out.set(k, v);
    }
    JsValue::Object(out)
}

fn at() -> (&'static str, JsValue) {
    ("at", JsValue::str(&now_iso()))
}

/// 재생과 새 사건에 같은 의미 필터를 적용한다. 두 번째 값은 "분류할 수 없었다"(warnReduced).
async fn filter_event(ev: &JsValue, jev: &Jev) -> (Option<JsValue>, bool) {
    if kind_is(ev, "question") {
        return (Some(with(ev, [("sub", JsValue::str("question"))])), false);
    }
    if is_alert(ev) {
        return (Some(ev.clone()), false);
    }
    if !kind_is(ev, "assistant") {
        return (None, false);
    }
    // ponytail: 0.x 는 text 가 문자열이 아니면 TypeError 를 낸다. 어댑터는 늘 문자열을 주므로 빈 글로 본다.
    let text = ev.get("text").as_str().cloned().unwrap_or_default();
    let state = if text.len() > EVENT_STATE_MAX {
        let edge = ((EVENT_STATE_MAX - utf16_len(OMITTED)) / 2) as i64;
        let mut state = text.slice(0, Some(edge));
        state.push_str(OMITTED);
        state.extend(&text.slice(-edge, None));
        state
    } else {
        text
    };
    let answer = jev.judge(&state, &EVENT_QUESTIONS).await.unwrap_or(JsValue::Undefined);
    let probability = match answer.get("notable").get("noul") {
        JsValue::Number(p) if p.is_finite() && (0.0..=1.0).contains(p) => *p,
        _ => return (None, true),
    };
    let Some(category) = answer.get("kind").get("choice").as_str().and_then(|c| CATEGORIES.into_iter().find(|k| c.eq_str(k))) else {
        return (None, true);
    };
    if probability < 0.6 || category == "routine" {
        return (None, false);
    }
    (Some(with(ev, [("sub", JsValue::str(category)), ("by", JsValue::str("jev")), ("p", JsValue::Number(probability))])), false)
}

fn turn_result(ev: &JsValue) -> JsValue {
    with(ev, [("sub", JsValue::str("result")), ("by", JsValue::str("turn"))])
}

/// 사건 출처. `start` 는 재생용 최근 사건 후보(없는 출처면 None: 다음 폴링에 다시 시도), `next` 는 그 뒤 새 사건들.
/// 오류는 Node 의 `e.message` 글이다.
enum Source {
    File { host: Host, path: PathBuf, offset: Option<u64>, remainder: Vec<u8> },
    Antigravity { db: PathBuf, last_idx: f64, last_stamp: Option<Stamp> },
    Acp(AcpSource),
}

/// 등록한 에이전트의 세션(ADR 0155). 프로세스를 띄우는 일이라 목록의 시각이 바뀌었을 때만 대화를 다시 받는다.
struct AcpSource {
    acp: Arc<Acp>,
    sid: String,
    /// 이때까지는 보지 않는다.
    wait: Option<Instant>,
    updated: Option<String>,
    /// 보낸 사건 수와 그 마지막 사건.
    seen: usize,
    last: Option<JsValue>,
    /// 지난번에 받은 대화의 마지막 사건.
    tail: Option<JsValue>,
    /// 바뀐 뒤 한 번 더 받아도 같았다. 같은 시각 안에 이어 쓴 글을 놓치지 않는다.
    settled: bool,
}

const ACP_CHECK: Duration = Duration::from_secs(5);
/// 받지 못했거나 `updatedAt` 을 주지 않는 에이전트를 다시 보기까지.
const ACP_SLOW: Duration = Duration::from_secs(30);

impl AcpSource {
    fn new(acp: Arc<Acp>, sid: &str) -> Self {
        AcpSource { acp, sid: sid.to_string(), wait: None, updated: None, seen: 0, last: None, tail: None, settled: false }
    }

    fn waiting(&self) -> bool {
        self.wait.is_some_and(|until| Instant::now() < until)
    }

    /// 목록의 시각과 사건 후보. 바뀌지 않았으면 사건은 None. `spawn_blocking` 안에서 부른다.
    fn read(&mut self, again: bool) -> Result<(Option<String>, Option<Vec<JsValue>>), String> {
        let result = tokio::runtime::Handle::current().block_on(async {
            let updated = self.acp.updated(&self.sid).await?;
            if updated.is_some() && updated == self.updated && self.settled {
                return Ok((updated, None));
            }
            let events = self.acp.events(&self.sid, again).await?;
            Ok::<_, crate::error::Error>((updated, Some(events)))
        });
        // 기다림은 끝난 때부터 센다. 오래 걸려 실패하는 에이전트를 쉬지 않고 다시 띄우지 않는다.
        self.wait = Some(Instant::now() + if matches!(result, Ok((Some(_), _))) { ACP_CHECK } else { ACP_SLOW });
        result.map_err(|e| e.message)
    }

    fn start(&mut self) -> Result<Option<Vec<JsValue>>, String> {
        if self.waiting() {
            return Ok(None);
        }
        let (updated, events) = self.read(false)?;
        let events = events.unwrap_or_default();
        (self.updated, self.seen, self.last, self.tail) = (updated, events.len(), events.last().cloned(), events.last().cloned());
        Ok(Some(events.into_iter().filter(is_kept).collect()))
    }

    fn next(&mut self) -> Result<Vec<JsValue>, String> {
        if self.waiting() {
            return Ok(vec![]);
        }
        let (updated, Some(events)) = self.read(true)? else { return Ok(vec![]) };
        let confirmed = updated == self.updated && events.last() == self.tail.as_ref();
        (self.updated, self.tail, self.settled) = (updated, events.last().cloned(), confirmed);
        Ok(self.fresh(events, confirmed))
    }

    /// 아직 보내지 않은 사건. 보낸 마지막 글이 길어졌으면 그것부터 다시 보낸다. 확인 전의 마지막 AI 글은 쓰는 중일 수 있어 남겨 둔다.
    fn fresh(&mut self, events: Vec<JsValue>, confirmed: bool) -> Vec<JsValue> {
        let grew = self.seen > 0 && events.get(self.seen - 1) != self.last.as_ref();
        let from = if grew { self.seen - 1 } else { self.seen };
        let hold = !confirmed && events.len() > from && events.last().is_some_and(|e| kind_is(e, "assistant"));
        let to = events.len() - usize::from(hold);
        // 되감거나 줄인 세션은 거기서부터 다시 본다.
        if events.len() < self.seen {
            (self.seen, self.last) = (events.len(), events.last().cloned());
            return vec![];
        }
        if to > from {
            (self.seen, self.last) = (to, events.get(to - 1).cloned());
        }
        events.into_iter().take(to).skip(from).collect()
    }
}

type Stamp = (Option<SystemTime>, u64, Option<SystemTime>, u64);

fn events_of(host: Host, chunk: &str) -> Result<Vec<JsValue>, String> {
    host.events(chunk).map(|events| with_alerts(host, chunk, events)).map_err(|e| e.0)
}

/// 화면과 모델로 나가기 전에 비밀값을 가린다(ADR 0162).
fn redacted(events: Vec<JsValue>) -> Vec<JsValue> {
    events.into_iter().map(redact_event).collect()
}

fn io_message(e: std::io::Error, path: &Path) -> String {
    node_io(e, "open", path).message
}

/// 대화 db 와 -wal 의 수정 시각·크기. db 가 파일이 아니면 None.
fn stamp_of(db: &Path) -> Option<Stamp> {
    let main = fs::metadata(db).ok().filter(fs::Metadata::is_file)?;
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    let wal = fs::metadata(wal).ok();
    Some((main.modified().ok(), main.len(), wal.as_ref().and_then(|w| w.modified().ok()), wal.map_or(0, |w| w.len())))
}

impl Source {
    fn start(&mut self) -> Result<Option<Vec<JsValue>>, String> {
        match self {
            Source::File { host, path, offset, remainder } => {
                // 지금 파일 끝을 기준점으로 삼는다. 그 뒤에 붙은 줄은 다음 폴링에서 새 사건으로 한 번만 보낸다.
                let Ok(st) = fs::metadata(&*path) else { return Ok(None) };
                let size = st.len();
                let tail = read_tail(path, REPLAY_WINDOWS[0], size).map_err(|e| io_message(e, path))?;
                *offset = Some(size);
                remainder.clear();
                // 꼬리가 도구 출력뿐이면(긴 세션) 창을 넓혀 가며 다시 찾는다. 좁은 창이 파일 처음까지 닿았으면 멈춘다.
                let kept = |chunk: &str| events_of(*host, chunk).map(|evs| evs.into_iter().filter(is_kept).collect::<Vec<_>>());
                let mut events = kept(&tail)?;
                let mut reached_start = REPLAY_WINDOWS[0] >= size;
                for bytes in &REPLAY_WINDOWS[1..] {
                    if events.iter().filter(|e| is_candidate(e)).count() >= REPLAY_MAX || reached_start {
                        break;
                    }
                    // 넓히다 읽지 못하면 좁은 창에서 찾은 후보를 버리지 않는다.
                    let Ok(wider) = read_tail(path, *bytes, size) else { break };
                    events = kept(&wider)?;
                    reached_start = *bytes >= size;
                }
                Ok(Some(events))
            }
            Source::Antigravity { db, last_idx, last_stamp } => {
                let Some(stamp) = stamp_of(db) else { return Ok(None) };
                let (events, last) = antigravity::watch_replay(db).map_err(|e| e.to_string())?;
                *last_idx = last;
                *last_stamp = Some(stamp);
                Ok(Some(events))
            }
            Source::Acp(source) => source.start(),
        }
    }

    /// 기준점 뒤에 새로 끝난 줄들의 사건. 끝나지 않은 줄은 남겨 두었다가 다음 읽기와 합친다.
    /// 파일이 기준점보다 작아졌으면 새로 쓰인 것으로 보고 처음부터 다시 읽는다.
    fn next(&mut self) -> Result<Vec<JsValue>, String> {
        match self {
            Source::File { host, path, offset, remainder } => {
                let Ok(st) = fs::metadata(&*path) else { return Ok(vec![]) };
                let size = st.len();
                let mut from = offset.expect("start() 뒤에만 부른다");
                if size < from {
                    from = 0;
                    remainder.clear();
                }
                if size == from {
                    *offset = Some(from);
                    return Ok(vec![]);
                }
                let fresh = read_range(path, from, size).map_err(|e| io_message(e, path))?;
                *offset = Some(from + fresh.len() as u64);
                remainder.extend_from_slice(&fresh);
                // 줄바꿈 바이트(0x0a)는 여러 바이트 글자 안에 나오지 않으므로 여기서 자르면 글자가 깨지지 않는다.
                let Some(nl) = remainder.iter().rposition(|&b| b == b'\n') else { return Ok(vec![]) };
                let rest = remainder.split_off(nl + 1);
                let complete = String::from_utf8_lossy(&std::mem::replace(remainder, rest)).into_owned();
                events_of(*host, &complete)
            }
            Source::Antigravity { db, last_idx, last_stamp } => {
                let Some(stamp) = stamp_of(db).filter(|s| Some(s) != last_stamp.as_ref()) else { return Ok(vec![]) };
                let (events, last) = antigravity::watch_since(db, *last_idx).map_err(|e| e.to_string())?;
                *last_stamp = Some(stamp);
                *last_idx = last;
                Ok(events)
            }
            Source::Acp(source) => source.next(),
        }
    }
}

/// 감시자 하나의 상태(`watchSource`).
struct Watcher {
    source: Option<Source>,
    send: Sender,
    jev: Arc<Jev>,
    classify: bool,
    stopped: Arc<AtomicBool>,
    started: bool,
    reduced_reported: bool,
    // 키가 없을 때 아직 차례가 끝나지 않은 마지막 AI 글. 사용자 발화가 오거나 조용해지면 결과 카드로 보낸다.
    pending: Option<(JsValue, Instant)>,
}

impl Watcher {
    fn emit(&self, ev: JsValue) {
        (self.send)(&ev);
    }

    fn flush(&mut self) {
        if let Some((ev, _)) = self.pending.take() {
            self.emit(with(&turn_result(&ev), [at()]));
        }
    }

    /// 알림은 글 대신 카탈로그 키(`notice`)로 보낸다. 화면에 보낼 때 `routes.rs` 가 지금 언어로 바꾼다(`docent_core::watch::render_notice`).
    fn warn_reduced(&mut self) {
        if self.reduced_reported || self.stopped.load(Ordering::SeqCst) {
            return;
        }
        self.reduced_reported = true;
        let notice = if self.classify { "live.notice.skip" } else { "live.notice.turn" };
        self.emit(JsValue::object([("kind", JsValue::str("warn")), ("code", JsValue::str("classifier-unavailable")), ("notice", JsValue::str(notice)), at()]));
    }

    /// 파일과 DB 읽기는 막는 일이라 따로 돌린다.
    async fn blocking<T: Send + 'static>(&mut self, f: fn(&mut Source) -> Result<T, String>) -> Result<T, String> {
        let mut source = self.source.take().ok_or(SOURCE_LOST)?;
        let (source, result) = tokio::task::spawn_blocking(move || {
            let result = f(&mut source);
            (source, result)
        })
        .await
        .map_err(|e| e.to_string())?;
        self.source = Some(source);
        result
    }

    async fn tick(&mut self) {
        if !self.classify && self.jev.enabled() {
            // 늦은 키: 끝나지 않은 마지막 답은 이전 모드의 결과 카드로 내보내고, 이 감시자의 분류 경고도 새로 센다.
            self.flush();
            self.classify = true;
            self.reduced_reported = false;
            // 화면의 "키가 없어요" 안내를 같은 warn 사건으로 바꿔 놓는다(웹과 터미널이 warn 의 text 를 그대로 띄운다).
            // `resolved` 는 장부가 같은 code 의 앞 경고를 지우는 표시다. 새 구독은 이 알림도, 지난 경고도 받지 않는다.
            self.emit(JsValue::object([
                ("kind", JsValue::str("warn")),
                ("code", JsValue::str("classifier-unavailable")),
                ("resolved", JsValue::Bool(true)),
                ("notice", JsValue::str("live.notice.jev_on")),
                at(),
            ]));
        }
        if !self.classify {
            self.warn_reduced();
        }
        if let Err(message) = self.step().await {
            // 출처를 잃은 경우만 우리 글이고, 나머지는 파일과 DB 오류 원문이다.
            let reason = if message == SOURCE_LOST { ("notice", JsValue::str("live.notice.source_lost")) } else { ("text", JsValue::str(&message)) };
            self.emit(JsValue::object([("kind", JsValue::str("warn")), reason, at()]));
        }
    }

    async fn step(&mut self) -> Result<(), String> {
        if !self.started {
            let Some(events) = self.blocking(|source| Ok(source.start()?.map(redacted))).await? else { return Ok(()) };
            self.started = true;
            self.send_replay(&events).await;
            self.emit(JsValue::object([("kind", JsValue::str("hello")), ("notice", JsValue::str("live.notice.watching")), at()]));
            return Ok(());
        }
        for ev in self.blocking(|source| source.next().map(redacted)).await? {
            if !self.classify {
                if kind_is(&ev, "question") {
                    self.emit(with(&ev, [("sub", JsValue::str("question")), at()]));
                } else if is_alert(&ev) {
                    self.emit(with(&ev, [at()]));
                } else if kind_is(&ev, "assistant") {
                    self.pending = Some((ev, Instant::now()));
                } else if kind_is(&ev, "user") {
                    self.flush();
                }
                continue;
            }
            let (selected, reduced) = filter_event(&ev, &self.jev).await;
            if reduced {
                self.warn_reduced();
            }
            if let Some(selected) = selected {
                self.emit(with(&selected, [at()]));
            }
        }
        if self.pending.as_ref().is_some_and(|(_, since)| since.elapsed() >= TURN_QUIET) {
            self.flush();
        }
        Ok(())
    }

    /// 재생 후보 중 질문은 모두, AI 글은 최신 8개만 분류해 REPLAY_MAX 장까지 past 표시로 보낸다. 분류할 수 없으면(키 없음) 차례마다 마지막 답을 결과로.
    async fn send_replay(&mut self, events: &[JsValue]) {
        if !self.classify {
            for ev in replay_without_classifier(events, &now_iso()) {
                self.emit(ev);
            }
            return;
        }
        // 질문은 분류 비용이 없어 더 넓게 본다. AI 글만 8개로 제한하고, 원래 순서로 다시 늘어놓는다.
        let candidates: Vec<usize> = (0..events.len()).filter(|&i| is_candidate(&events[i])).collect();
        let window = &candidates[candidates.len().saturating_sub(REPLAY_JUDGE_MAX * 4)..];
        let assistants: Vec<usize> = window.iter().copied().filter(|&i| kind_is(&events[i], "assistant")).collect();
        let assistants = &assistants[assistants.len().saturating_sub(REPLAY_JUDGE_MAX)..];
        let mut judging = tokio::task::JoinSet::new();
        for &index in assistants {
            let (ev, jev) = (events[index].clone(), self.jev.clone());
            judging.spawn(async move { (index, filter_event(&ev, &jev).await) });
        }
        let mut kept: Vec<(usize, JsValue)> =
            window.iter().filter(|&&i| kind_is(&events[i], "question")).map(|&i| (i, with(&events[i], [("sub", JsValue::str("question"))]))).collect();
        // 알림은 답 카드의 몫을 쓰지 않는다. 수는 `replay_tail` 이 줄인다.
        kept.extend((0..events.len()).filter(|&i| is_alert(&events[i])).map(|i| (i, events[i].clone())));
        let mut reduced = false;
        while let Some(joined) = judging.join_next().await {
            let Ok((index, (selected, warn))) = joined else { continue };
            reduced |= warn;
            kept.extend(selected.map(|ev| (index, ev)));
        }
        if reduced {
            self.warn_reduced();
        }
        kept.sort_by_key(|(index, _)| *index);
        let at = now_iso();
        for ev in replay_tail(kept.into_iter().map(|(_, ev)| ev).collect()) {
            self.emit(with(&ev, [("past", JsValue::Bool(true)), ("at", JsValue::str(&at))]));
        }
    }
}

/// 사건 출처 하나를 `send` 로 흘린다. 1초마다 읽고, 앞 읽기가 끝나지 않았으면 그 차례는 건너뛴다.
fn watch_source(source: Source, send: Sender, jev: Arc<Jev>) -> Stop {
    let stopped = Arc::new(AtomicBool::new(false));
    let mut watcher = Watcher { source: Some(source), send, classify: jev.enabled(), jev, stopped: stopped.clone(), started: false, reduced_reported: false, pending: None };
    // 0.x 는 감시를 만들 때 첫 틱이 동기로 돌아, 키 없음 경고가 첫 구독자를 등록하기 전에 나간다(장부 기록에만 남고 첫 구독자는 받지 않는다,
    // `app/catalog.mjs:262-270`). 첫 틱은 아래 작업에서 돌므로 그 경고만 여기서 먼저 보낸다.
    if !watcher.classify {
        watcher.warn_reduced();
    }
    let task = tokio::spawn(async move {
        let mut timer = tokio::time::interval(POLL);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            watcher.tick().await;
        }
    });
    Box::new(move || {
        stopped.store(true, Ordering::SeqCst);
        task.abort();
    })
}

/// 이 컴퓨터의 세션 제공자 하나(`app/catalog.mjs` 제공자의 `owns`, `check`, `watch`).
pub struct LocalProvider {
    id: &'static str,
    catalog: Arc<Catalog>,
    jev: Arc<Jev>,
}

impl WatchProvider for LocalProvider {
    fn host(&self) -> Option<&str> {
        None
    }

    fn owns(&self, session_id: &str) -> bool {
        self.catalog.owns(self.id, session_id)
    }

    fn check(&self, session_id: &str) -> Result<(), HttpError> {
        self.catalog.watch_target(session_id).map(drop).map_err(|e| HttpError::new(e.status, e.message))
    }

    fn watch(&self, session_id: &str, send: Sender) -> Stop {
        let source = match self.catalog.watch_target(session_id) {
            Ok(WatchTarget::File { host, path }) => Source::File { host, path, offset: None, remainder: Vec::new() },
            Ok(WatchTarget::Antigravity { db }) => Source::Antigravity { db, last_idx: -1.0, last_stamp: None },
            Ok(WatchTarget::Acp(acp)) => Source::Acp(AcpSource::new(acp, session_id)),
            // 장부가 `check` 를 먼저 부른다. 여기 올 수 없다.
            Err(_) => return Box::new(|| {}),
        };
        watch_source(source, send, self.jev.clone())
    }
}

/// 이 컴퓨터 제공자들, 0.x 차례 그대로.
pub fn local_providers(catalog: &Arc<Catalog>, jev: &Arc<Jev>) -> Vec<Arc<dyn WatchProvider>> {
    catalog.provider_ids().into_iter().map(|id| Arc::new(LocalProvider { id, catalog: catalog.clone(), jev: jev.clone() }) as Arc<dyn WatchProvider>).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 쓰는 중인 마지막 AI 글은 두 번 같게 읽힌 뒤 한 번만 나가고, 줄어든 대화는 아무것도 다시 보내지 않는다.
    #[test]
    fn acp_answers_go_out_once_when_they_stop_growing() {
        let ev = |kind: &str, text: &str| JsValue::object([("kind", JsValue::str(kind)), ("text", JsValue::str(text))]);
        let home = tempfile::tempdir().unwrap();
        let mut src = AcpSource::new(Acp::new(home.path(), Arc::new(|| docent_core::i18n::Lang::Ko)), "foo:a");
        let old = vec![ev("user", "1"), ev("assistant", "a")];
        (src.seen, src.last) = (2, old.last().cloned());
        let with = |more: &[JsValue]| old.iter().chain(more).cloned().collect::<Vec<_>>();
        let (ask, half, full) = (ev("user", "2"), ev("assistant", "b"), ev("assistant", "bb"));
        assert_eq!(src.fresh(with(&[ask.clone(), half]), false), vec![ask.clone()]);
        assert_eq!(src.fresh(with(&[ask.clone(), full.clone()]), false), vec![]);
        assert_eq!(src.fresh(with(&[ask.clone(), full.clone()]), true), vec![full.clone()]);
        assert_eq!(src.fresh(with(&[ask, full]), true), vec![]);
        assert_eq!(src.fresh(old.clone(), true), vec![]);
        // 처음 볼 때 쓰는 중이던 글이 길어졌다.
        let grown = vec![old[0].clone(), ev("assistant", "aa")];
        assert_eq!(src.fresh(grown.clone(), false), vec![]);
        assert_eq!(src.fresh(grown.clone(), true), vec![grown[1].clone()]);
    }
}

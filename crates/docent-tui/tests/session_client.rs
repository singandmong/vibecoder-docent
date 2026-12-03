//! 세션 클라이언트와 전송 (0.x `tests/session-client.test.mjs` 8건). 실제 `HttpTransport` 를 가짜 HTTP 서버(같은 파일의 TcpListener)에 붙여
//! 서버의 NDJSON, SSE 줄을 손으로 흘려 본다. 대응표는 `docs/rust-terminal-test-map.md`.
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use docent_core::js::{JsValue, parse, stringify};
use docent_tui::session_client::{AskInput, Change, Config, DraftPlace, Drafts, Focus, JobRef, LiveStatus, SessionClient, Timing};
use docent_tui::transport::HttpTransport;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// JSON 글에서 값을 만든다(서버와 같은 파서라 짝 없는 서로게이트도 받는다).
fn j(text: &str) -> JsValue {
    parse(text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn units(value: &JsValue) -> Vec<u16> {
    value.as_str().expect("글이어야 해요").units().to_vec()
}

/// 조건이 될 때까지 기다린다(8초 한도).
async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(8);
    while !check() {
        assert!(Instant::now() < end, "시간 안에 되지 않았어요: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

enum Msg {
    Raw(Vec<u8>),
    Close,
    Drop,
}

/// 응답 본문(chunked)을 조금씩 밀어 넣는 손잡이. 연결이 이미 끊겼으면 보낸 줄은 버려진다(실제 서버도 닫힌 연결에는 쓰지 못한다).
#[derive(Clone)]
struct Stream(UnboundedSender<Msg>);

impl Stream {
    fn bytes(&self, bytes: &[u8]) {
        let _ = self.0.send(Msg::Raw(bytes.to_vec()));
    }

    fn raw(&self, text: &str) {
        self.bytes(text.as_bytes());
    }

    fn send(&self, lines: &[&str]) {
        for line in lines {
            self.raw(&format!("{line}\n"));
        }
    }

    /// 마지막 줄은 줄바꿈 없이 보내고 정상으로 닫는다.
    fn finish(&self, line: &str) {
        self.raw(line);
        self.close();
    }

    fn close(&self) {
        let _ = self.0.send(Msg::Close);
    }

    /// 본문 도중에 연결을 끊는다.
    fn drop_connection(&self) {
        let _ = self.0.send(Msg::Drop);
    }

    /// 정해진 크기로 잘라 보낸다. 크기를 3바이트 한글 가운데에 걸치게 고르면 글자가 두 조각에 걸친다.
    async fn feed(&self, bytes: &[u8], sizes: &[usize]) {
        let (mut at, mut i) = (0, 0);
        while at < bytes.len() {
            let end = (at + sizes[i % sizes.len()]).min(bytes.len());
            self.bytes(&bytes[at..end]);
            at = end;
            i += 1;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
}

struct Seen {
    stream: Stream,
    body: JsValue,
    accept: String,
}

#[derive(Default)]
struct State {
    /// `/api/jobs` 가 돌려줄 JSON 글.
    jobs: Option<String>,
    asks: Vec<Seen>,
    cancels: Vec<JsValue>,
    steers: Vec<JsValue>,
    refuse: Option<(u16, String)>,
    /// 취소와 바로잡기 응답을 늦춘다.
    answer_delay: Duration,
    lives: Vec<Stream>,
    live_refuse: Option<(u16, String)>,
    live_times: Vec<Instant>,
}

/// 도슨트 서버 흉내. `/api/ask`, `/api/live` 마다 손으로 흘릴 수 있는 스트림을 연다.
struct Server {
    url: String,
    state: Arc<Mutex<State>>,
}

impl Server {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state: Arc<Mutex<State>> = Arc::default();
        let shared = state.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let _ = socket.set_nodelay(true);
                tokio::spawn(serve(socket, shared.clone()));
            }
        });
        Self { url, state }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    fn set_jobs(&self, text: &str) {
        self.state().jobs = Some(text.to_string());
    }

    fn asks(&self) -> usize {
        self.state().asks.len()
    }

    fn ask(&self, i: usize) -> Stream {
        self.state().asks[i].stream.clone()
    }

    fn ask_body(&self, i: usize) -> JsValue {
        self.state().asks[i].body.clone()
    }

    fn lives(&self) -> usize {
        self.state().lives.len()
    }

    fn live(&self, i: usize) -> Stream {
        self.state().lives[i].clone()
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

async fn respond_json(socket: &mut TcpStream, status: u16, text: &str) {
    let reply = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}", text.len());
    let _ = socket.write_all(reply.as_bytes()).await;
}

fn error_text(error: &str) -> String {
    stringify(&JsValue::object([("error", JsValue::str(error))])).unwrap()
}

async fn stream_response(mut socket: TcpStream, content_type: &str, mut rx: tokio::sync::mpsc::UnboundedReceiver<Msg>) {
    let head = format!("HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n");
    if socket.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    while let Some(msg) = rx.recv().await {
        match msg {
            Msg::Raw(bytes) => {
                let mut chunk = format!("{:x}\r\n", bytes.len()).into_bytes();
                chunk.extend_from_slice(&bytes);
                chunk.extend_from_slice(b"\r\n");
                if socket.write_all(&chunk).await.is_err() {
                    return;
                }
            }
            Msg::Close => {
                let _ = socket.write_all(b"0\r\n\r\n").await;
                let _ = socket.shutdown().await;
                return;
            }
            Msg::Drop => return,
        }
    }
}

async fn serve(mut socket: TcpStream, state: Arc<Mutex<State>>) {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let head_end = loop {
        match socket.read(&mut buf).await {
            Ok(n) if n > 0 => raw.extend_from_slice(&buf[..n]),
            _ => return,
        }
        if let Some(at) = find(&raw, b"\r\n\r\n") {
            break at + 4;
        }
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut request = lines.next().unwrap_or("").split_whitespace();
    let (method, target) = (request.next().unwrap_or("").to_string(), request.next().unwrap_or("").to_string());
    let headers: HashMap<String, String> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    let length: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    while raw.len() < head_end + length {
        match socket.read(&mut buf).await {
            Ok(n) if n > 0 => raw.extend_from_slice(&buf[..n]),
            _ => return,
        }
    }
    let body = parse(&String::from_utf8_lossy(&raw[head_end..])).unwrap_or(JsValue::Null);
    let path = target.split('?').next().unwrap_or("").to_string();
    match (method.as_str(), path.as_str()) {
        ("GET", "/api/jobs") => {
            let jobs = lock(&state).jobs.clone().unwrap_or_else(|| "[]".to_string());
            respond_json(&mut socket, 200, &jobs).await;
        }
        ("POST", "/api/ask") => {
            let refuse = lock(&state).refuse.clone();
            if let Some((status, error)) = refuse {
                respond_json(&mut socket, status, &error_text(&error)).await;
                return;
            }
            let (tx, rx) = unbounded_channel();
            lock(&state).asks.push(Seen { stream: Stream(tx), body, accept: headers.get("accept").cloned().unwrap_or_default() });
            stream_response(socket, "application/x-ndjson", rx).await;
        }
        ("POST", "/api/ask/cancel") => {
            let delay = {
                let mut state = lock(&state);
                state.cancels.push(body);
                state.answer_delay
            };
            tokio::time::sleep(delay).await;
            respond_json(&mut socket, 200, r#"{"cancelled":true}"#).await;
        }
        ("POST", "/api/ask/steer") => {
            let delay = {
                let mut state = lock(&state);
                state.steers.push(body);
                state.answer_delay
            };
            tokio::time::sleep(delay).await;
            respond_json(&mut socket, 200, r#"{"steered":true}"#).await;
        }
        ("GET", "/api/live") => {
            let refuse = {
                let mut state = lock(&state);
                state.live_times.push(Instant::now());
                state.live_refuse.clone()
            };
            if let Some((status, error)) = refuse {
                respond_json(&mut socket, status, &error_text(&error)).await;
                return;
            }
            let (tx, rx) = unbounded_channel();
            lock(&state).lives.push(Stream(tx));
            stream_response(socket, "text/event-stream", rx).await;
        }
        _ => respond_json(&mut socket, 404, &error_text("not found")).await,
    }
}

/// 입력창 흉내. 읽기는 비어 있으면 빈 글이다(0.x 시험의 `drafts.get(...) ?? ""`).
#[derive(Default)]
struct MemDrafts(Mutex<HashMap<String, String>>);

impl MemDrafts {
    fn key(place: &DraftPlace) -> String {
        format!("{}|{}|{}", place.profile_id, place.session_id, place.thread)
    }

    fn get(&self, key: &str) -> Option<String> {
        lock(&self.0).get(key).cloned()
    }

    fn set(&self, key: &str, text: &str) {
        lock(&self.0).insert(key.to_string(), text.to_string());
    }
}

impl Drafts for MemDrafts {
    fn read(&self, place: &DraftPlace) -> Option<String> {
        Some(self.get(&Self::key(place)).unwrap_or_default())
    }

    fn write(&self, place: &DraftPlace, text: &str) {
        self.set(&Self::key(place), text);
    }
}

const THREAD: &str = "0123456789abcdef";

struct Rig {
    server: Server,
    client: SessionClient,
    drafts: Arc<MemDrafts>,
    changes: Arc<Mutex<Vec<Change>>>,
}

fn quick() -> Timing {
    Timing { retry_first: Duration::from_millis(20), retry_max: Duration::from_millis(80) }
}

fn config(server: &Server, drafts: Arc<MemDrafts>, timing: Timing) -> Config {
    let ids = Arc::new(AtomicUsize::new(0));
    let mut config = Config::new(Arc::new(HttpTransport::new(&server.url).unwrap()), drafts);
    config.cards = Arc::new(|| vec![j(&format!(r#"{{"thread":"{THREAD}","label":"카드"}}"#))]);
    config.new_request_id = Arc::new(move || format!("request-{}", ids.fetch_add(1, Ordering::SeqCst) + 1));
    config.timing = timing;
    config
}

impl Rig {
    async fn new() -> Self {
        Self::with(Server::start().await, quick()).await
    }

    async fn with(server: Server, timing: Timing) -> Self {
        let drafts = Arc::new(MemDrafts::default());
        let (client, mut rx) = SessionClient::new(config(&server, drafts.clone(), timing));
        let changes: Arc<Mutex<Vec<Change>>> = Arc::default();
        let sink = changes.clone();
        tokio::spawn(async move {
            while let Some(change) = rx.recv().await {
                lock(&sink).push(change);
            }
        });
        Self { server, client, drafts, changes }
    }

    /// 끝난 작업 알림들의 `(작업, 결과)`.
    fn ended(&self) -> Vec<(JobRef, JsValue)> {
        lock(&self.changes)
            .iter()
            .filter_map(|c| match c {
                Change::End { job, outcome } => Some((job.clone(), outcome.clone())),
                _ => None,
            })
            .collect()
    }

    fn live_statuses(&self, wanted: LiveStatus) -> usize {
        lock(&self.changes).iter().filter(|c| matches!(c, Change::LiveStatus { status, .. } if *status == wanted)).count()
    }

    fn live_events(&self) -> Vec<JsValue> {
        lock(&self.changes)
            .iter()
            .filter_map(|c| if let Change::Live { event } = c { Some(event.clone()) } else { None })
            .collect()
    }

    fn ask(&self, question: &str) -> JobRef {
        self.client.ask(AskInput { question: question.into(), ..AskInput::default() }).unwrap()
    }
}

const ANSWER: &str = r#"{"type":"answer","answer":{"headline":"완료"}}"#;

fn answer() -> JsValue {
    j(ANSWER)
}

fn text_of(job: &JobRef) -> String {
    job.state().text.to_utf8_lossy()
}

#[tokio::test]
async fn sse_and_ndjson_readers_handle_split_utf8_stream_chunks_and_a_final_line_without_a_newline() {
    let server = Server::start().await;
    let transport = Arc::new(HttpTransport::new(&server.url).unwrap());

    let events_task = tokio::spawn({
        let transport = transport.clone();
        async move {
            let mut events = Vec::new();
            transport.events("session:one", "default", |event| events.push(event), || {}).await.map(|()| events)
        }
    });
    until("live stream", || server.lives() == 1).await;
    let payload = "data: nope\r\n\r\n: keepalive\r\n\r\ndata: {\"kind\":\"question\",\"sub\":\"question\",\"text\":\"한국어 질문\"}\r\n\r\n";
    // 1, 2, 3 바이트씩: 3바이트 한글이 매번 다른 자리에서 갈린다.
    server.live(0).feed(payload.as_bytes(), &[1, 2, 3]).await;
    server.live(0).close();
    let events = events_task.await.unwrap().unwrap();
    assert_eq!(events, [j(r#"{"kind":"question","sub":"question","text":"한국어 질문"}"#)], "깨진 JSON 줄은 버려진다");

    let ask_task = tokio::spawn({
        let transport = transport.clone();
        async move {
            let mut streamed = Vec::new();
            let body = j(r#"{"id":"session:one","profileId":"default","question":"질문","requestId":"one"}"#);
            transport.ask(&body, |event| streamed.push(event)).await.map(|outcome| (streamed, outcome))
        }
    });
    until("ask stream", || server.asks() == 1).await;
    assert_eq!(server.state().asks[0].accept, "application/x-ndjson");
    assert_eq!(server.ask_body(0).get("requestId"), &JsValue::str("one"));
    let ndjson = [r#"{"type":"stage","stage":"explaining"}"#, r#"{"type":"delta","text":"안녕하세요"}"#, r#"{"type":"answer","answer":{"headline":"완료"}}"#].join("\n");
    server.ask(0).feed(ndjson.as_bytes(), &[1, 2, 4]).await;
    server.ask(0).close();
    let (streamed, outcome) = ask_task.await.unwrap().unwrap();
    assert_eq!(streamed[1].get("text"), &JsValue::str("안녕하세요"));
    assert_eq!(outcome.get("answer").get("headline"), &JsValue::str("완료"));
}

#[tokio::test]
async fn an_ndjson_stream_that_closes_without_a_result_line_is_a_connection_error() {
    let server = Server::start().await;
    let transport = Arc::new(HttpTransport::new(&server.url).unwrap());
    let task = tokio::spawn({
        let transport = transport.clone();
        async move { transport.ask(&j(r#"{"id":"s","question":"q"}"#), |_| {}).await }
    });
    until("ask stream", || server.asks() == 1).await;
    server.ask(0).send(&[r#"{"type":"delta","text":"앞"}"#]);
    server.ask(0).close();
    let error = task.await.unwrap().unwrap_err();
    assert_eq!((error.message.as_str(), error.status), ("설명이 끝나기 전에 연결이 닫혔어요.", 0));
}

#[tokio::test]
async fn a_refused_connection_reads_as_the_korean_fallback_not_a_library_message() {
    // 아무도 듣지 않는 포트.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let transport = HttpTransport::new(&format!("http://127.0.0.1:{port}")).unwrap();
    let error = transport.profiles().await.unwrap_err();
    assert_eq!((error.message.as_str(), error.status), ("연결할 수 없어요.", 0));
}

#[tokio::test]
async fn lone_surrogates_in_server_json_reach_the_caller() {
    let server = Server::start().await;
    // 서버(`block_title16`)는 잘린 이모지를 `\ud83d` 로 싣는다. `serde_json` 은 이를 거절해 줄이 사라졌다.
    server.set_jobs(r#"[{"requestId":"r","question":"q","focus":{"label":"\ud83d","text":"본문"}}]"#);
    let transport = HttpTransport::new(&server.url).unwrap();
    let jobs = transport.jobs("s1", "default").await.unwrap();
    assert_eq!(units(jobs.as_array().unwrap()[0].get("focus").get("label")), [0xD83D]);

    let events_task = tokio::spawn({
        let url = server.url.clone();
        async move {
            let transport = HttpTransport::new(&url).unwrap();
            let mut events = Vec::new();
            transport.events("s1", "default", |event| events.push(event), || {}).await.map(|()| events)
        }
    });
    until("live", || server.lives() == 1).await;
    server.live(0).raw("data: {\"focus\":{\"label\":\"\\ud83d\"}}\n\n");
    server.live(0).close();
    let events = events_task.await.unwrap().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(units(events[0].get("focus").get("label")), [0xD83D]);

    let ask_task = tokio::spawn({
        let url = server.url.clone();
        async move { HttpTransport::new(&url).unwrap().ask(&j(r#"{"id":"s"}"#), |_| {}).await }
    });
    until("ask", || server.asks() == 1).await;
    server.ask(0).finish(r#"{"type":"answer","answer":{"headline":"\ud83d"}}"#);
    let outcome = ask_task.await.unwrap().unwrap();
    assert_eq!(units(outcome.get("answer").get("headline")), [0xD83D]);
}

#[tokio::test]
async fn a_rejoined_focus_keeps_its_lone_surrogate_on_the_way_back_to_the_server() {
    let rig = Rig::new().await;
    rig.server.set_jobs(r#"[{"requestId":"card-ask","question":"카드 질문","focus":{"label":"\ud83d","text":"\ud83d본문"},"thread":"","auto":false,"stage":"planning"}]"#);
    rig.client.open("default", "s1");
    rig.client.rejoin().await.unwrap();
    until("ask", || rig.server.asks() == 1).await;
    let focus = rig.server.ask_body(0).get("focus").clone();
    assert_eq!(units(focus.get("label")), [0xD83D]);
    assert_eq!(units(focus.get("text")), [0xD83D, '본' as u16, '문' as u16]);
}

#[tokio::test]
async fn rejoin_after_reload_shows_the_replayed_text_once() {
    let rig = Rig::new().await;
    rig.server.set_jobs(r#"[{"requestId":"running","question":"왜 이렇게 했어?","display":"왜?","focus":null,"thread":"","auto":false,"difficulty":null,"stage":"explaining","text":"앞부분"}]"#);
    rig.client.open("default", "s1");
    rig.client.rejoin().await.unwrap();
    until("ask", || rig.server.asks() == 1).await;
    assert_eq!(rig.server.ask_body(0), j(r#"{"id":"s1","profileId":"default","question":"왜 이렇게 했어?","requestId":"running"}"#));
    // 서버(jobs.subscribe)는 쌓인 글을 delta 하나로 다시 보낸다.
    rig.server.ask(0).send(&[r#"{"type":"stage","stage":"explaining"}"#, r#"{"type":"delta","text":"앞부분"}"#, r#"{"type":"delta","text":" 뒷부분"}"#]);
    until("text", || rig.client.active().is_some_and(|job| text_of(&job).ends_with("뒷부분"))).await;
    let active = rig.client.active().unwrap();
    assert_eq!(text_of(&active), "앞부분 뒷부분");
    assert_eq!(active.display.as_deref(), Some("왜?"));
    rig.server.ask(0).finish(ANSWER);
    until("end", || rig.ended().len() == 1).await;
    assert_eq!(rig.ended()[0].1, answer());
    assert!(rig.client.active().is_none());
}

#[tokio::test]
async fn a_server_error_message_reaches_the_outcome() {
    let rig = Rig::new().await;
    rig.server.state().refuse = Some((409, "같은 requestId 를 다른 질문에 사용할 수 없어요.".into()));
    rig.client.open("default", "s1");
    rig.ask("질문");
    until("end", || rig.ended().len() == 1).await;
    assert_eq!(rig.ended()[0].1, j(r#"{"type":"error","error":"같은 requestId 를 다른 질문에 사용할 수 없어요.","status":409}"#));
    assert!(rig.client.active().is_none());
}

#[tokio::test]
async fn enter_during_an_explanation_queues_the_queue_drains_in_order_and_skips_stale_contexts() {
    let rig = Rig::new().await;
    rig.client.open("default", "s1");
    rig.ask("첫 질문");
    let second = rig.ask("둘째 질문");
    rig.ask("셋째 질문");
    until("first ask", || rig.server.asks() == 1).await;
    let queued: Vec<String> = rig.client.queue().iter().map(|job| job.question.clone()).collect();
    assert_eq!(queued, ["둘째 질문", "셋째 질문"]);
    assert_eq!(rig.server.ask_body(0).get("cards").as_array().unwrap().len(), 1, "a new question carries the current cards");
    rig.server.ask(0).finish(ANSWER);
    until("second ask", || rig.server.asks() == 2).await;
    assert!(Arc::ptr_eq(&rig.client.active().unwrap(), &second));
    rig.server.ask(1).finish(ANSWER);
    until("third ask", || rig.server.asks() == 3).await;
    rig.server.ask(2).finish(ANSWER);
    until("three ends", || rig.ended().len() == 3).await;
    let asked: Vec<JsValue> = (0..3).map(|i| rig.server.ask_body(i).get("question").clone()).collect();
    assert_eq!(asked, [JsValue::str("첫 질문"), JsValue::str("둘째 질문"), JsValue::str("셋째 질문")]);

    // 다른 세션으로 가면 그 세션의 대기 질문은 보내지 않고, 비어 있는 원래 입력창으로 돌려보낸다.
    let in_thread = |question: &str| rig.client.ask(AskInput { question: question.into(), thread: Some(THREAD.into()), ..AskInput::default() }).unwrap();
    in_thread("넷째 질문");
    in_thread("다른 세션으로 가기 전 대기 질문");
    until("fourth ask", || rig.server.asks() == 4).await;
    rig.client.open("default", "s2");
    assert!(rig.client.queue().is_empty());
    assert_eq!(rig.drafts.get(&format!("default|s1|{THREAD}")).as_deref(), Some("다른 세션으로 가기 전 대기 질문"));
    rig.server.ask(3).finish(ANSWER);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(rig.server.asks(), 4, "a stale queued question is never sent");
    assert_eq!(rig.ended().len(), 3, "the old session's stream no longer reports to this session");
}

#[tokio::test]
async fn cancel_restores_the_question_only_into_an_empty_draft() {
    let rig = Rig::new().await;
    rig.client.open("default", "s1");
    rig.ask("멈출 질문");
    until("ask", || rig.server.asks() == 1).await;
    assert_eq!(rig.client.stop().await.unwrap(), Some(true));
    until("first end", || rig.ended().len() == 1).await;
    assert_eq!(rig.server.state().cancels, [j(r#"{"profileId":"default","requestId":"request-1"}"#)]);
    assert_eq!(rig.ended()[0].1, j(r#"{"type":"cancelled","restored":true}"#));
    assert_eq!(rig.drafts.get("default|s1|").as_deref(), Some("멈출 질문"));

    rig.drafts.set("default|s1|", "");
    rig.ask("또 멈출 질문");
    until("second ask", || rig.server.asks() == 2).await;
    rig.drafts.set("default|s1|", "이미 쓰던 다음 질문");
    rig.client.stop().await.unwrap();
    until("second end", || rig.ended().len() == 2).await;
    assert_eq!(rig.ended()[1].1, j(r#"{"type":"cancelled","restored":false}"#));
    assert_eq!(rig.drafts.get("default|s1|").as_deref(), Some("이미 쓰던 다음 질문"));
}

#[tokio::test]
async fn cancel_restores_into_the_thread_the_server_reported() {
    let thread = "fedcba9876543210";
    let rig = Rig::new().await;
    rig.server.set_jobs(&format!(r#"[{{"requestId":"card-ask","question":"카드 질문","focus":{{"label":"카드","text":"카드 원문"}},"thread":"{thread}","auto":false,"difficulty":"EASY","stage":"planning","text":""}}]"#));
    rig.client.open("default", "s1");
    rig.client.rejoin().await.unwrap();
    until("ask", || rig.server.asks() == 1).await;
    assert_eq!(
        rig.server.ask_body(0),
        j(r#"{"id":"s1","profileId":"default","question":"카드 질문","requestId":"card-ask","focus":{"label":"카드","text":"카드 원문"},"difficulty":"EASY"}"#)
    );
    rig.client.stop().await.unwrap();
    until("end", || rig.ended().len() == 1).await;
    let (job, outcome) = rig.ended().remove(0);
    assert_eq!(job.thread, thread);
    assert_eq!(outcome.get("restored"), &JsValue::Bool(true));
    assert_eq!(rig.drafts.get(&format!("default|s1|{thread}")).as_deref(), Some("카드 질문"));
    assert_eq!(rig.drafts.get("default|s1|"), None);
}

#[tokio::test]
async fn a_dropped_connection_keeps_the_explanation_resuming_replays_it_once_and_then_sends_the_queued_question() {
    let rig = Rig::new().await;
    rig.client.open("default", "s1");
    let first = rig.ask("끊길 질문");
    until("ask", || rig.server.asks() == 1).await;
    rig.server.ask(0).send(&[r#"{"type":"delta","text":"설명 앞"}"#]);
    until("text", || text_of(&first) == "설명 앞").await;
    rig.server.ask(0).drop_connection();
    until("disconnected", || first.state().disconnected).await;
    assert!(Arc::ptr_eq(&rig.client.active().unwrap(), &first));
    assert!(lock(&rig.changes).iter().any(|c| matches!(c, Change::Job { error: Some(_), .. })), "the disconnect is reported");
    assert!(first.state().outcome.is_none(), "a dropped connection never cancels on its own");
    rig.ask("다음 질문");
    assert_eq!(rig.server.asks(), 1, "a question during a disconnected explanation waits its turn");
    assert!(rig.client.resume(&first));
    assert!(!rig.client.resume(&first), "an attached request is not opened twice");
    until("rejoin ask", || rig.server.asks() == 2).await;
    assert_eq!(rig.server.ask_body(1), rig.server.ask_body(0));
    rig.server.ask(1).send(&[r#"{"type":"delta","text":"설명 앞"}"#, r#"{"type":"delta","text":" 이어서"}"#]);
    until("replayed text", || text_of(&first).ends_with("이어서")).await;
    assert_eq!(text_of(&first), "설명 앞 이어서");
    rig.server.ask(1).finish(ANSWER);
    until("queued ask", || rig.server.asks() == 3).await;
    assert_eq!(rig.server.ask_body(2).get("question"), &JsValue::str("다음 질문"));
    assert!(Arc::ptr_eq(&rig.ended()[0].0, &first));
}

#[tokio::test]
async fn live_events_follow_the_session_and_reconnect_after_the_stream_closes() {
    let rig = Rig::new().await;
    rig.client.open("default", "s1");
    rig.client.follow();
    until("live", || rig.server.lives() == 1).await;
    rig.server.live(0).raw("data: {\"kind\":\"question\",\"sub\":\"question\",\"te");
    rig.server.live(0).raw("xt\":\"카드\"}\n\n");
    until("live event", || !rig.live_events().is_empty()).await;
    assert_eq!(rig.live_events()[0], j(r#"{"kind":"question","sub":"question","text":"카드"}"#));
    rig.server.live(0).finish("{}");
    until("reconnect", || rig.server.lives() == 2).await;
    until("closed", || rig.live_statuses(LiveStatus::Closed) >= 1).await;
    until("both opens", || rig.live_statuses(LiveStatus::Open) == 2).await;
    rig.client.close();
}

#[tokio::test]
async fn live_events_with_a_lone_surrogate_reach_the_screen() {
    let rig = Rig::new().await;
    rig.client.open("default", "s1");
    rig.client.follow();
    until("live", || rig.server.lives() == 1).await;
    rig.server.live(0).raw("data: {\"focus\":{\"label\":\"\\ud83d\"}}\n\n");
    until("live event", || !rig.live_events().is_empty()).await;
    assert_eq!(units(rig.live_events()[0].get("focus").get("label")), [0xD83D]);
    rig.client.close();
}

#[tokio::test]
async fn live_reconnect_waits_longer_each_time_the_server_refuses() {
    let server = Server::start().await;
    server.state().live_refuse = Some((503, "실시간 연결이 너무 많아요.".into()));
    let timing = Timing { retry_first: Duration::from_millis(30), retry_max: Duration::from_millis(120) };
    let rig = Rig::with(server, timing).await;
    rig.client.open("default", "s1");
    rig.client.follow();
    until("five tries", || rig.server.state().live_times.len() >= 5).await;
    rig.client.close();
    let times = rig.server.state().live_times.clone();
    let gaps: Vec<u128> = times.windows(2).map(|w| (w[1] - w[0]).as_millis()).collect();
    // 30, 60, 120, 120 이상(지연 뒤에 다시 보내므로 실제 간격은 이보다 짧을 수 없다).
    for (gap, floor) in gaps.iter().zip([30, 60, 120, 120]) {
        assert!(*gap >= floor, "gaps {gaps:?}");
    }
    let failed: Vec<String> = lock(&rig.changes)
        .iter()
        .filter_map(|c| match c {
            Change::LiveStatus { status: LiveStatus::Failed, error } => error.clone(),
            _ => None,
        })
        .collect();
    assert!(failed.len() >= 4 && failed.iter().all(|e| e == "실시간 연결이 너무 많아요."), "{failed:?}");
    assert_eq!(rig.live_statuses(LiveStatus::Open), 0);
}

#[tokio::test]
async fn the_live_loop_ends_when_the_screen_drops_its_receiver_without_closing() {
    let server = Server::start().await;
    let (client, rx) = SessionClient::new(config(&server, Arc::default(), quick()));
    client.open("default", "s1");
    client.follow();
    until("live", || server.lives() == 1).await;
    drop(rx);
    server.live(0).close();
    // 다시 붙는 지연(20ms)을 여러 번 넘기는 동안 새 연결이 없어야 한다.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.lives(), 1, "a client nobody listens to must not keep reconnecting");
}

#[tokio::test]
async fn a_steer_is_shown_once_and_the_focus_goes_out_as_an_excerpt() {
    let rig = Rig::new().await;
    rig.client.open("default", "s1");
    let focus = Focus::new("제목", &"가".repeat(9000));
    let job = rig.client.ask(AskInput { question: "질문".into(), focus: Some(focus), ..AskInput::default() }).unwrap();
    until("ask", || rig.server.asks() == 1).await;
    let sent = rig.server.ask_body(0).get("focus").get("text").as_str().unwrap().to_utf8_lossy();
    assert!(sent.contains("[중간 생략") && sent.chars().count() < 8000, "{}", sent.chars().count());
    assert!(!rig.client.steer("  ").await.unwrap(), "an empty steer is not sent");
    assert!(rig.client.steer("바로잡기").await.unwrap());
    // 서버가 같은 문장을 스트림으로도 돌려준다: 한 번만 보인다.
    rig.server.ask(0).send(&[r#"{"type":"steer","message":"바로잡기"}"#]);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(job.state().steers, ["바로잡기"]);
    assert_eq!(rig.server.state().steers, [j(r#"{"profileId":"default","requestId":"request-1","message":"바로잡기"}"#)]);
}

#[tokio::test]
async fn a_stop_or_steer_dropped_while_waiting_clears_its_in_progress_mark() {
    let rig = Rig::new().await;
    rig.server.state().answer_delay = Duration::from_millis(400);
    rig.client.open("default", "s1");
    let job = rig.ask("질문");
    until("ask", || rig.server.asks() == 1).await;

    let client = rig.client.clone();
    let stopping = tokio::spawn(async move { client.stop().await });
    until("cancelling", || job.state().cancelling).await;
    stopping.abort();
    let _ = stopping.await;
    assert!(!job.state().cancelling, "an abandoned stop must not leave the job stuck in cancelling");
    assert!(rig.client.active().is_some());

    let client = rig.client.clone();
    let steering = tokio::spawn(async move { client.steer("바로잡기").await });
    until("steering", || job.state().steering).await;
    steering.abort();
    let _ = steering.await;
    assert!(!job.state().steering, "an abandoned steer must not leave the job stuck in steering");
    assert!(job.state().steers.is_empty());
}

#[tokio::test]
async fn the_job_state_is_a_copy_so_holding_it_never_blocks_the_client() {
    let rig = Rig::new().await;
    rig.client.open("default", "s1");
    let job = rig.ask("질문");
    until("ask", || rig.server.asks() == 1).await;
    let held = job.state();
    // 복사본을 쥔 채 클라이언트를 부르고, 같은 작업의 상태를 다시 읽어도 막히지 않는다.
    rig.server.ask(0).send(&[r#"{"type":"delta","text":"설명"}"#]);
    until("text", || text_of(&job) == "설명").await;
    assert_eq!(held.text.to_utf8_lossy(), "", "the copy does not follow later changes");
    assert!(rig.client.active().is_some());
}

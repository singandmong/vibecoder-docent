//! 비밀값 읽기와 시작 순서(계획 §6, §8 P3): 막힌 저장소에서도 준비 줄이 바로 나오고, 늦은 답이 Jev 를 켜서
//! 그 뒤 AI 글 카드가 `by:"jev"` 가 된다(키 없음은 `by:"turn"`). 저장소는 가짜만 쓴다(실제 키체인은 읽지 않는다).
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use docent_core::i18n::{Lang, t};
use docent_core::js::JsValue;
use docent_server::secret::{self, SecretStore};
use docent_server::settings::Settings;
use docent_server::store::Store;
use docent_server::{App, open};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const KEY: &str = "sk-never-print-this-key";
const SESSION: &str = "claude%3Aproject%2Fsession.jsonl";

/// 가짜 OS 저장소: 읽은 이름을 기록한다. 키 이름(Jev)만 지연 또는 문(gate)이 있고, 봇 토큰 이름은 바로 "없음"으로 답한다.
struct Fake {
    delay: Duration,
    gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    answer: Result<Option<String>, String>,
    calls: Mutex<Vec<String>>,
}

impl Fake {
    fn new(delay_ms: u64, answer: Result<Option<&str>, &str>) -> Arc<Self> {
        let answer = answer.map(|v| v.map(str::to_string)).map_err(str::to_string);
        Arc::new(Self { delay: Duration::from_millis(delay_ms), gate: Mutex::default(), answer, calls: Mutex::default() })
    }

    /// 돌려받은 보내는 쪽으로 `send(())` 할 때까지 Jev 이름 읽기가 막힌다(시간에 기대지 않는다).
    fn gated(answer: Result<Option<&str>, &str>) -> (Arc<Self>, std::sync::mpsc::Sender<()>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let store = Self::new(0, answer);
        *store.gate.lock().unwrap() = Some(rx);
        (store, tx)
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

const TURN_NOTICE: &str = "의미 분류 키(Jev)가 없어 AI 글은 한 차례";
const JEV_ON_NOTICE: &str = "의미 분류(Jev)가 켜졌어요";

impl SecretStore for Fake {
    fn read(&self, name: &str) -> Result<Option<String>, String> {
        self.calls.lock().unwrap().push(name.to_string());
        if name != secret::JEV_KEY {
            return Ok(None);
        }
        let gate = self.gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.recv();
        }
        std::thread::sleep(self.delay);
        self.answer.clone()
    }
}

/// 어떤 요청에도 "중요한 결과" 판정을 주는 가짜 Jev 서버. 받은 Authorization 머리를 기록한다.
async fn fake_jev() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let auth: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = auth.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                // 머리 끝과 본문 길이만큼 읽는다.
                loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    let Some(end) = text.find("\r\n\r\n") else { continue };
                    let length = text[..end].to_ascii_lowercase().split("content-length:").nth(1).and_then(|r| r.lines().next()).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                    if buf.len() >= end + 4 + length {
                        let head = &text[..end];
                        if let Some(line) = head.lines().find(|l| l.to_ascii_lowercase().starts_with("authorization:")) {
                            seen.lock().unwrap().push(line.to_string());
                        }
                        break;
                    }
                }
                let body = r#"{"answers":{"notable":{"noul":0.95},"kind":{"choice":"result"}}}"#;
                let reply = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    (url, auth)
}

struct Server {
    app: Arc<App>,
    port: u16,
    log: Arc<Mutex<Vec<String>>>,
    session: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

/// 서버를 `open` 으로 연다. `open` 이 돌아오는 데 걸린 시간을 함께 돌려준다.
async fn start(env: &[(&str, &str)], store: Arc<Fake>, deadline: Duration, jev_url: &str) -> (Server, Duration) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let session = home.join(".claude/projects/project/session.jsonl");
    std::fs::create_dir_all(session.parent().unwrap()).unwrap();
    std::fs::write(&session, format!("{}\n", r#"{"type":"user","uuid":"u1","cwd":"/project","timestamp":"2026-01-01T00:00:00Z","message":{"role":"user","content":"검색 상태를 설명해줘"}}"#)).unwrap();
    // 포트 0: 서버가 열 때 OS 가 빈 포트를 고르고, 연 포트는 `share.port` 로 읽는다. 빈 포트를 미리 구해 닫고 다시 열면 그 사이 병렬 시험 소켓이 가져갈 수 있다.
    let mut vars: HashMap<String, String> = [
        ("HOME", home.to_string_lossy().into_owned()),
        ("DOCENT_HOME", home.join("state").to_string_lossy().into_owned()),
        ("DOCENT_PORT", "0".to_string()),
        ("DOCENT_PEERS", String::new()),
        ("TYPESAFE_URL", jev_url.to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    vars.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let get = move |name: &str| vars.get(name).cloned();
    let state = home.join("state");
    // 언어를 정해 둔다(없으면 OS 언어로 처음 정해져 이 컴퓨터에 따라 알림 글이 달라진다).
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("config.json"), r#"{"language":"ko"}"#).unwrap();
    let settings = Settings::resolve(&get, state.clone(), JsValue::Undefined).unwrap();
    let mut app = App::new(settings, Store::new(state), "0.0.0", &home).unwrap();
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let lines = log.clone();
    app.log = Arc::new(move |line| lines.lock().unwrap().push(line.to_string()));
    let app = Arc::new(app);
    let began = Instant::now();
    open(&app, &get, store, deadline).await.unwrap();
    let port = app.share.port("127.0.0.1").unwrap();
    (Server { app, port, log, session, _dir: dir }, began.elapsed())
}

impl Server {
    fn lines(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    async fn wait_log(&self, needle: &str, within: Duration) -> bool {
        let end = Instant::now() + within;
        while Instant::now() < end {
            if self.lines().iter().any(|l| l.contains(needle)) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    fn append(&self, entry: &str) {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(&self.session).unwrap();
        writeln!(file, "{entry}").unwrap();
    }

    async fn live(&self) -> Live {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        stream.write_all(format!("GET /api/live?id={SESSION} HTTP/1.1\r\nhost: 127.0.0.1:{}\r\n\r\n", self.port).as_bytes()).await.unwrap();
        Live { stream, seen: String::new() }
    }
}

/// `/api/live` SSE 연결. 받은 글을 모아 두고 찾는다(프레임은 한 덩이로 와서 찾는 글이 쪼개지지 않는다).
struct Live {
    stream: TcpStream,
    seen: String,
}

impl Live {
    async fn wait_for(&mut self, needle: &str, within: Duration) -> bool {
        let end = Instant::now() + within;
        while !self.seen.contains(needle) {
            let Some(left) = end.checked_duration_since(Instant::now()) else { return false };
            let mut chunk = [0u8; 8192];
            match tokio::time::timeout(left, self.stream.read(&mut chunk)).await {
                Ok(Ok(n)) if n > 0 => self.seen.push_str(&String::from_utf8_lossy(&chunk[..n])),
                _ => return false,
            }
        }
        true
    }
}

const AI_TEXT: &str = r#"{"type":"assistant","uuid":"a1","timestamp":"2026-01-01T00:01:00Z","message":{"role":"assistant","content":[{"type":"text","text":"검색 상태를 고쳤고 시험도 모두 통과했어요."}]}}"#;
const USER_TEXT: &str = r#"{"type":"user","uuid":"u2","timestamp":"2026-01-01T00:02:00Z","message":{"role":"user","content":"고마워요"}}"#;
const LONG: Duration = Duration::from_secs(10);

#[tokio::test]
async fn ready_line_does_not_wait_for_a_store_that_never_answers() {
    let store = Fake::new(60_000, Ok(Some(KEY)));
    let (server, opened) = start(&[], store.clone(), Duration::from_millis(400), "http://127.0.0.1:1/").await;
    assert!(opened < Duration::from_secs(2), "open took {opened:?}");
    let ready: Vec<String> = server.lines().into_iter().filter(|l| l.starts_with("docent: http://127.0.0.1:")).collect();
    assert_eq!(ready.len(), 1);
    assert!(ready[0].contains("jev: off, telegram: off"), "{}", ready[0]);
    // 귀는 이미 열렸다.
    let mut health = TcpStream::connect(("127.0.0.1", server.port)).await.unwrap();
    health.write_all(b"GET /api/health HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\n\r\n").await.unwrap();
    let mut reply = String::new();
    tokio::time::timeout(Duration::from_secs(2), health.read_to_string(&mut reply)).await.unwrap().unwrap();
    assert!(reply.contains("200 OK"), "{reply}");
    // 제때 답이 없으면 키 없이 계속 간다고 이름과 함께 한 줄 남기고 Jev 는 꺼져 있다. 읽기는 아직 끝나지 않았다.
    assert!(server.wait_log("제때 답하지 않아", Duration::from_secs(3)).await);
    let late: Vec<String> = server.lines().into_iter().filter(|l| l.contains("제때 답하지 않아")).collect();
    assert_eq!(late.len(), 1, "{late:?}");
    assert!(late[0].contains(secret::JEV_KEY) && !late[0].contains(secret::TELEGRAM_TOKEN), "{}", late[0]);
    // 다른 이름은 막히지 않는다: 봇 토큰도 읽었다(Jev 읽기가 60초 막혀 있는데도).
    assert!(store.calls().contains(&secret::TELEGRAM_TOKEN.to_string()), "{:?}", store.calls());
    assert!(!server.app.jev.enabled());
    let mut live = server.live().await;
    assert!(live.wait_for(": jev=false", Duration::from_secs(3)).await);
}

/// 라이브 알림은 장부에 글 대신 키로 남고, 보낼 때마다 지금 언어로 만든다(ADR 0095 4절).
/// 언어를 바꾼 뒤 새로 붙은 화면은 hello 와 재생되는 경고를 새 언어로 받는다. 옛 언어 글이나 키는 화면에 가지 않는다.
#[tokio::test]
async fn live_notices_follow_the_language_when_a_page_reattaches() {
    let store = Fake::new(0, Ok(None));
    let (server, _) = start(&[], store, secret::DEADLINE, "http://127.0.0.1:1/").await;
    let mut ko = server.live().await;
    assert!(ko.wait_for(t(Lang::Ko, "live.notice.watching"), LONG).await, "{}", ko.seen);
    server.app.store.set_language(Lang::En).await.unwrap();
    let mut en = server.live().await;
    assert!(en.wait_for(t(Lang::En, "live.notice.watching"), LONG).await, "{}", en.seen);
    assert!(en.wait_for(t(Lang::En, "live.notice.turn"), LONG).await, "{}", en.seen);
    for old in [t(Lang::Ko, "live.notice.watching"), t(Lang::Ko, "live.notice.turn"), "\"notice\""] {
        assert!(!en.seen.contains(old), "{}", en.seen);
    }
}

#[tokio::test]
async fn early_answer_turns_jev_on_with_one_log_line_and_cards_are_by_jev() {
    let (jev_url, auth) = fake_jev().await;
    let store = Fake::new(200, Ok(Some(KEY)));
    let (server, _) = start(&[], store.clone(), secret::DEADLINE, &jev_url).await;
    assert!(server.wait_log("Jev 키를 읽어 켰어요", Duration::from_secs(3)).await);
    let jev_lines = |s: &Server| s.lines().into_iter().filter(|l| l.contains("Jev")).count();
    assert_eq!(jev_lines(&server), 1);
    assert!(server.lines().iter().all(|l| !l.contains("제때 답하지 않아") && !l.contains("늦은 답")));
    assert!(server.app.jev.enabled());
    let mut live = server.live().await;
    assert!(live.wait_for(": jev=true", LONG).await);
    assert!(live.wait_for("\"kind\":\"hello\"", LONG).await);
    server.append(AI_TEXT);
    assert!(live.wait_for("\"by\":\"jev\"", LONG).await, "{}", live.seen);
    assert!(auth.lock().unwrap().iter().any(|l| l.contains(&format!("Bearer {KEY}"))));
    // 값은 어떤 출력에도 없다.
    assert!(server.lines().iter().all(|l| !l.contains(KEY)));
    assert!(!live.seen.contains(KEY));
}

#[tokio::test]
async fn late_answer_turns_jev_on_for_a_watcher_already_running_in_turn_mode() {
    let (jev_url, _) = fake_jev().await;
    let (store, release) = Fake::gated(Ok(Some(KEY)));
    let (server, _) = start(&[], store.clone(), Duration::from_millis(300), &jev_url).await;
    // 키가 오기 전에 감시를 시작한다. 이 감시자는 차례 끝 모드(키 없음)로 만들어진다.
    let mut live = server.live().await;
    assert!(live.wait_for(": jev=false", LONG).await);
    assert!(live.wait_for("\"kind\":\"hello\"", LONG).await);
    // 먼저 온 구독은 장부에 남은 차례 끝 경고를 재생받는다(0.x 처럼 첫 구독만 못 받는다).
    let mut before = server.live().await;
    assert!(before.wait_for(TURN_NOTICE, LONG).await, "{}", before.seen);
    assert!(server.wait_log("제때 답하지 않아", Duration::from_secs(3)).await);
    assert!(!server.app.jev.enabled());
    // 구독과 hello 를 확인한 뒤에야 저장소가 답한다.
    release.send(()).unwrap();
    assert!(server.wait_log("늦은 답으로 Jev 를 켰어요", LONG).await);
    assert!(server.app.jev.enabled());
    // 늦게 켜진 뒤의 AI 글은 열려 있던 구독에서도 Jev 판정(by:"jev")으로 온다.
    server.append(AI_TEXT);
    assert!(live.wait_for("\"by\":\"jev\"", LONG).await, "{}", live.seen);
    assert!(!live.seen.contains("\"by\":\"turn\""));
    // 이미 붙어 있던 화면은 같은 warn 사건으로 안내가 바뀐다(웹과 터미널이 warn 의 text 를 그대로 띄운다).
    assert!(before.wait_for(JEV_ON_NOTICE, LONG).await, "{}", before.seen);
    // 새 구독은 처음부터 jev=true 이고, 장부에서 지워진 차례 끝 경고도, 풀림 알림도 받지 않는다.
    let mut fresh = server.live().await;
    assert!(fresh.wait_for(": jev=true", LONG).await);
    assert!(fresh.wait_for("\"kind\":\"hello\"", LONG).await);
    assert!(!fresh.seen.contains(TURN_NOTICE), "{}", fresh.seen);
    assert!(!fresh.seen.contains(JEV_ON_NOTICE), "{}", fresh.seen);
    assert!(!fresh.seen.contains("classifier-unavailable"), "{}", fresh.seen);
    assert_eq!(server.lines().iter().filter(|l| l.contains("늦은 답으로 Jev 를 켰어요")).count(), 1);
    assert!(server.lines().iter().all(|l| !l.contains(KEY)));
    assert!(!live.seen.contains(KEY) && !fresh.seen.contains(KEY) && !before.seen.contains(KEY));
}

#[tokio::test]
async fn no_key_keeps_turn_end_cards() {
    let store = Fake::new(0, Ok(None));
    let (server, _) = start(&[], store.clone(), secret::DEADLINE, "http://127.0.0.1:1/").await;
    let mut live = server.live().await;
    assert!(live.wait_for(": jev=false", LONG).await);
    assert!(live.wait_for("\"kind\":\"hello\"", LONG).await);
    server.append(AI_TEXT);
    server.append(USER_TEXT);
    assert!(live.wait_for("\"by\":\"turn\"", LONG).await, "{}", live.seen);
    assert!(!live.seen.contains("\"by\":\"jev\""));
    assert!(!server.app.jev.enabled());
    // 두 이름을 모두 한 번씩만 읽었다(이름마다 스레드라 순서는 정해져 있지 않다).
    let mut calls = store.calls();
    calls.sort();
    assert_eq!(calls, vec![secret::TELEGRAM_TOKEN.to_string(), secret::JEV_KEY.to_string()]);
}

#[tokio::test]
async fn env_beats_store_and_empty_env_means_off_without_touching_the_store() {
    // 값이 있으면 곧바로 켜진다(준비 줄이 on). 그 이름은 저장소에서 읽지 않는다.
    let store = Fake::new(0, Ok(Some("other")));
    let (server, _) = start(&[(secret::JEV_KEY, KEY)], store.clone(), secret::DEADLINE, "http://127.0.0.1:1/").await;
    assert!(server.lines().iter().any(|l| l.contains("jev: on, telegram: off")));
    assert!(server.app.jev.enabled());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(store.calls(), vec![secret::TELEGRAM_TOKEN.to_string()]);
    assert!(server.lines().iter().all(|l| !l.contains(KEY)));

    // 비어 있게 정한 변수는 끔이고 저장소를 읽지 않는다.
    let store = Fake::new(0, Ok(Some(KEY)));
    let (server, _) = start(&[(secret::JEV_KEY, ""), (secret::TELEGRAM_TOKEN, "")], store.clone(), secret::DEADLINE, "http://127.0.0.1:1/").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(store.calls().is_empty(), "{:?}", store.calls());
    assert!(!server.app.jev.enabled());
    assert!(server.lines().iter().any(|l| l.contains("jev: off")));
}

#[tokio::test]
async fn no_keyring_and_non_interactive_ssh_never_read_the_store() {
    let store = Fake::new(0, Ok(Some(KEY)));
    let (server, _) = start(&[("DOCENT_NO_KEYRING", "1")], store.clone(), secret::DEADLINE, "http://127.0.0.1:1/").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(store.calls().is_empty());
    assert!(!server.app.jev.enabled());

    let ssh = |pairs: &[(&str, &str)]| {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |name: &str| map.get(name).cloned()
    };
    assert!(!secret::store_allowed(&ssh(&[("SSH_CONNECTION", "1.2.3.4 22 5.6.7.8 22")])));
    assert!(secret::store_allowed(&ssh(&[("SSH_CONNECTION", "1.2.3.4 22 5.6.7.8 22"), ("SSH_TTY", "/dev/pts/0")])));
    assert!(secret::store_allowed(&ssh(&[])));
    assert!(!secret::store_allowed(&ssh(&[("DOCENT_NO_KEYRING", "1")])));
    // 1 이 아닌 값은 끄지 않는다.
    assert!(secret::store_allowed(&ssh(&[("DOCENT_NO_KEYRING", "0")])));
}

#[tokio::test]
async fn read_failure_means_no_key_and_keeps_the_reason_without_a_value() {
    let store = Fake::new(0, Err("저장소가 잠겨 있어요"));
    let (server, _) = start(&[], store.clone(), secret::DEADLINE, "http://127.0.0.1:1/").await;
    assert!(server.wait_log("읽지 못해 키 없이 가요", Duration::from_secs(3)).await);
    assert!(!server.app.jev.enabled());
    assert_eq!(server.app.secret_failure_reason(secret::JEV_KEY).as_deref(), Some("저장소가 잠겨 있어요"));
    assert_eq!(server.app.secret_failure_reason(secret::TELEGRAM_TOKEN), None);
}

#[tokio::test]
async fn health_keeps_the_0x_keys_first_then_reports_jev_and_the_read_failure_reason_without_a_value() {
    let store = Fake::new(0, Err("저장소가 잠겨 있어요"));
    let (server, _) = start(&[], store.clone(), secret::DEADLINE, "http://127.0.0.1:1/").await;
    assert!(server.wait_log("읽지 못해 키 없이 가요", Duration::from_secs(3)).await);
    let mut health = TcpStream::connect(("127.0.0.1", server.port)).await.unwrap();
    health.write_all(format!("GET /api/health HTTP/1.1\r\nhost: 127.0.0.1:{}\r\nconnection: close\r\n\r\n", server.port).as_bytes()).await.unwrap();
    let mut reply = String::new();
    tokio::time::timeout(Duration::from_secs(2), health.read_to_string(&mut reply)).await.unwrap().unwrap();
    let body = reply.split_once("\r\n\r\n").unwrap().1;
    assert!(body.starts_with(r#"{"app":"vibecoder-docent","version":""#), "{body}");
    let (head, tail) = body.split_once(r#","pid":"#).unwrap();
    assert!(!head.contains("jev"), "0.x keys first: {body}");
    assert!(tail.contains(r#","jev":false,"secretStore":{"jev":"저장소가 잠겨 있어요","telegram":null},"machine":"#), "{tail}");
    assert!(!body.contains(KEY));
}

// 읽기 횟수 자리: 이름마다 한 번이고 다시 시도하지 않는다.
#[tokio::test]
async fn store_is_read_once_per_name() {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    struct Counting;
    impl SecretStore for Counting {
        fn read(&self, _: &str) -> Result<Option<String>, String> {
            CALLS.fetch_add(1, Ordering::SeqCst);
            Err("막힘".to_string())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let port = "0".to_string();
    let home = dir.path().to_string_lossy().into_owned();
    let get = move |name: &str| match name {
        "HOME" => Some(home.clone()),
        "DOCENT_PORT" => Some(port.clone()),
        "DOCENT_PEERS" => Some(String::new()),
        _ => None,
    };
    let settings = Settings::resolve(&get, state.clone(), JsValue::Undefined).unwrap();
    let mut app = App::new(settings, Store::new(state), "0.0.0", dir.path()).unwrap();
    app.log = Arc::new(|_| {});
    let app = Arc::new(app);
    open(&app, &get, Arc::new(Counting), secret::DEADLINE).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(CALLS.load(Ordering::SeqCst), 2);
}

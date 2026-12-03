//! 봇 수명: 늦은 저장소 답이 봇을 켜고, 종료가 시작된 뒤에는 켜지 않고, 종료하면 `getUpdates` 가 멈춘다. `/api/bot` 의 모양과 준비 줄.
//! 실제 Telegram 은 부르지 않는다(`DOCENT_TELEGRAM_API` 를 가짜 서버로). 환경변수는 프로세스 전체라서 시험은 하나로 이어 쓴다.
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use docent_core::js::{JsValue, parse, stringify};
use docent_server::secret::{self, SecretStore};
use docent_server::settings::Settings;
use docent_server::store::Store;
use docent_server::{App, open};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

type Calls = Arc<Mutex<Vec<String>>>;

/// 모든 `bot<토큰>/<메서드>` 호출을 `토큰/메서드` 로 기록한다. `getUpdates` 는 200ms 뒤 빈 배열로 답한다.
async fn fake_telegram() -> (String, Calls) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let calls: Calls = Arc::default();
    let log = calls.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut chunk = [0u8; 4096];
                while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut chunk).await {
                        Ok(n) if n > 0 => raw.extend_from_slice(&chunk[..n]),
                        _ => return,
                    }
                }
                let head = String::from_utf8_lossy(&raw).into_owned();
                let path = head.split_whitespace().nth(1).unwrap_or("").trim_start_matches("/bot").to_string();
                log.lock().unwrap().push(path.clone());
                let result = match path.rsplit('/').next() {
                    Some("getMe") => r#"{"username":"docent_test_bot"}"#,
                    Some("getUpdates") => {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        "[]"
                    }
                    _ => "true",
                };
                let body = format!(r#"{{"ok":true,"result":{result}}}"#);
                let reply = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    (base, calls)
}

fn count(calls: &Calls, token: &str, method: &str) -> usize {
    calls.lock().unwrap().iter().filter(|c| **c == format!("{token}/{method}")).count()
}

/// 봇 토큰 이름만 문(gate)이 열릴 때까지 막힌다. Jev 이름은 바로 "없음".
struct Store1 {
    gate: Mutex<Option<Receiver<()>>>,
    answer: Result<Option<String>, String>,
}

impl SecretStore for Store1 {
    fn read(&self, name: &str) -> Result<Option<String>, String> {
        if name != secret::TELEGRAM_TOKEN {
            return Ok(None);
        }
        let gate = self.gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.recv();
        }
        self.answer.clone()
    }
}

fn store(answer: Result<Option<&str>, &str>, gated: bool) -> (Arc<Store1>, Sender<()>) {
    let (tx, rx) = channel();
    let answer = answer.map(|v| v.map(str::to_string)).map_err(str::to_string);
    (Arc::new(Store1 { gate: Mutex::new(gated.then_some(rx)), answer }), tx)
}

struct Server {
    app: Arc<App>,
    log: Arc<Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
}

impl Server {
    fn ready_line(&self) -> String {
        self.log.lock().unwrap().iter().find(|l| l.starts_with("docent: http://127.0.0.1:")).cloned().unwrap_or_default()
    }
}

async fn start(env: &[(&str, &str)], store: Arc<Store1>) -> Server {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut vars: HashMap<String, String> = [("HOME", home.to_string_lossy().into_owned()), ("DOCENT_HOME", home.join("state").to_string_lossy().into_owned()), ("DOCENT_PORT", port.to_string()), ("DOCENT_PEERS", String::new())]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    vars.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let get = move |name: &str| vars.get(name).cloned();
    let state = home.join("state");
    let settings = Settings::resolve(&get, state.clone(), JsValue::Undefined).unwrap();
    let mut app = App::new(settings, Store::new(state), "0.0.0", &home).unwrap();
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let lines = log.clone();
    app.log = Arc::new(move |line| lines.lock().unwrap().push(line.to_string()));
    let app = Arc::new(app);
    open(&app, &get, store, Duration::from_secs(5)).await.unwrap();
    Server { app, log, _dir: dir }
}

async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !check() {
        assert!(Instant::now() < end, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn status_text(app: &App) -> String {
    stringify(&app.bot_status()).unwrap()
}

#[tokio::test]
async fn bot_lifecycle_follows_the_secret_start_order_and_shutdown() {
    let (base, calls) = fake_telegram().await;
    // SAFETY: 이 시험 하나뿐이고, 서버를 만들기 전에 한 번 정한다.
    unsafe { std::env::set_var("DOCENT_TELEGRAM_API", &base) };

    // 토큰이 없으면 정확히 `{enabled:false}`, 준비 줄은 off.
    let (none, _) = store(Ok(None), false);
    let server = start(&[], none).await;
    assert_eq!(status_text(&server.app), r#"{"enabled":false}"#);
    assert!(server.ready_line().contains("telegram: off"), "{}", server.ready_line());

    // 저장소 읽기가 실패하면 이유만 붙는다(값은 없다).
    let (failing, _) = store(Err("저장소가 잠겨 있어요"), false);
    let server = start(&[], failing).await;
    eventually("reason", || server.app.secret_failure_reason(secret::TELEGRAM_TOKEN).is_some()).await;
    assert_eq!(parse(&status_text(&server.app)).unwrap(), parse(r#"{"enabled":false,"reason":"저장소가 잠겨 있어요"}"#).unwrap());

    // 환경변수 토큰: 준비 줄이 on, 곧 시작하고 사용자 이름이 보인다. 토큰은 상태와 로그에 없다.
    let (unused, _) = store(Ok(None), false);
    let server = start(&[(secret::TELEGRAM_TOKEN, "env-token")], unused).await;
    assert!(server.ready_line().contains("telegram: on"), "{}", server.ready_line());
    eventually("env bot username", || status_text(&server.app).contains("docent_test_bot")).await;
    assert_eq!(parse(&status_text(&server.app)).unwrap(), parse(r#"{"enabled":true,"username":"docent_test_bot","paired":false,"following":false,"lastError":null}"#).unwrap());
    assert!(!status_text(&server.app).contains("env-token") && server.log.lock().unwrap().iter().all(|l| !l.contains("env-token")));
    eventually("polling", || count(&calls, "env-token", "getUpdates") > 0).await;
    // 종료하면 받기가 멈춘다.
    server.app.stop_bot().await;
    let polls = count(&calls, "env-token", "getUpdates");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(count(&calls, "env-token", "getUpdates"), polls);
    assert_eq!(status_text(&server.app), r#"{"enabled":false}"#);

    // 늦은 저장소 답이 봇을 켠다(준비 줄은 그 전에 나와 off 였다).
    let (late, release) = store(Ok(Some("late-token")), true);
    let server = start(&[], late).await;
    assert!(server.ready_line().contains("telegram: off"));
    assert_eq!(count(&calls, "late-token", "getMe"), 0);
    release.send(()).unwrap();
    eventually("late bot", || count(&calls, "late-token", "getMe") == 1).await;
    eventually("late bot username", || status_text(&server.app).contains("docent_test_bot")).await;
    server.app.stop_bot().await;

    // 종료가 시작된 뒤에는 늦은 답이 와도 봇이 켜지지 않는다.
    let (stuck, release) = store(Ok(Some("after-token")), true);
    let server = start(&[], stuck).await;
    server.app.stop_bot().await;
    release.send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(count(&calls, "after-token", "getMe"), 0);
    assert_eq!(status_text(&server.app), r#"{"enabled":false}"#);
}

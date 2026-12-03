//! Bot API 클라이언트(`app/telegram-api.mjs` 의 시험 8개를 옮긴 것). 가짜 서버만 쓴다. 실제 Telegram 은 부르지 않는다.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use docent_core::js::{JsValue, parse};
use docent_server::jv::object;
use docent_server::telegram::api::{Stop, TelegramApi, TelegramError, redact_token};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TOKEN: &str = "123456:SECRET-token_abc";
const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
struct Seen {
    request_line: String,
    content_type: Option<String>,
    body: String,
}

/// 모든 요청에 같은 답을 주는 가짜 서버. 받은 요청을 기록한다.
async fn fake(status: u16, headers: &str, body: &str) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let log = seen.clone();
    let reply = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}", body.len());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let (log, reply) = (log.clone(), reply.clone());
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    raw.extend_from_slice(&chunk[..n]);
                    if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break at + 4;
                    }
                };
                let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
                let header = |name: &str| head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix(&format!("{name}: ")).map(str::to_string));
                let length: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
                while raw.len() < head_end + length {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&chunk[..n]);
                }
                log.lock().unwrap().push(Seen { request_line: head.lines().next().unwrap_or("").to_string(), content_type: header("content-type"), body: String::from_utf8_lossy(&raw[head_end..]).into_owned() });
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    (base, seen)
}

async fn call(api: &TelegramApi, method: &str, params: &JsValue) -> Result<JsValue, TelegramError> {
    api.call(method, params, None, WAIT).await
}

#[tokio::test]
async fn success_returns_the_result_and_posts_json_to_the_token_path() {
    let (base, seen) = fake(200, "", r#"{"ok":true,"result":[{"update_id":1}]}"#).await;
    let api = TelegramApi::new(TOKEN.to_string(), Some(format!("{base}/")));
    let result = call(&api, "getUpdates", &object([("offset", JsValue::Number(5.0))])).await.unwrap();
    assert_eq!(result, parse(r#"[{"update_id":1}]"#).unwrap());
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].request_line, format!("POST /bot{TOKEN}/getUpdates HTTP/1.1"));
    assert_eq!(seen[0].content_type.as_deref(), Some("application/json"));
    assert_eq!(parse(&seen[0].body).unwrap(), parse(r#"{"offset":5}"#).unwrap());
}

#[tokio::test]
async fn too_many_requests_carries_retry_after() {
    let (base, _) = fake(429, "", r#"{"ok":false,"error_code":429,"description":"Too Many Requests: retry after 7","parameters":{"retry_after":7}}"#).await;
    let e = call(&TelegramApi::new(TOKEN.to_string(), Some(base)), "sendMessage", &object([])).await.unwrap_err();
    assert_eq!((e.status, e.retry_after, e.method.as_str()), (429, Some(7.0), "sendMessage"));
    assert!(e.description.contains("Too Many"), "{e:?}");
}

#[tokio::test]
async fn unauthorized_has_status_401_and_no_retry_after() {
    let (base, _) = fake(401, "", r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#).await;
    let e = call(&TelegramApi::new(TOKEN.to_string(), Some(base)), "getMe", &object([])).await.unwrap_err();
    assert_eq!((e.status, e.retry_after), (401, None));
}

#[tokio::test]
async fn a_body_that_is_not_json_still_becomes_an_error_with_the_http_status() {
    let (base, _) = fake(502, "", "<html>bad gateway</html>").await;
    let e = call(&TelegramApi::new(TOKEN.to_string(), Some(base)), "getMe", &object([])).await.unwrap_err();
    assert_eq!((e.status, e.message.as_str()), (502, "텔레그램 getMe 요청 실패 (502)"));
}

#[tokio::test]
async fn connection_failure_names_the_cause_and_never_the_token() {
    // 방금 닫은 포트: 연결이 거절된다. 오류에 URL(토큰이 든 경로)이 새면 안 된다.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
    let e = call(&TelegramApi::new(TOKEN.to_string(), Some(format!("http://{closed}"))), "getUpdates", &object([])).await.unwrap_err();
    assert_eq!((e.status, e.message.as_str()), (0, "텔레그램 getUpdates 요청 실패 (ECONNREFUSED)"));
    for text in [e.message.clone(), e.to_string(), format!("{e:?}"), e.description.clone()] {
        assert!(!text.contains(TOKEN) && !text.contains("SECRET"), "{text}");
    }
}

#[tokio::test]
async fn the_caller_can_stop_a_request_that_never_answers() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let held = Arc::new(Mutex::new(Vec::new()));
    let keep = held.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            keep.lock().unwrap().push(socket);
        }
    });
    let api = TelegramApi::new(TOKEN.to_string(), Some(base));
    let stop = Stop::new();
    let trigger = stop.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        trigger.trigger();
    });
    let e = tokio::time::timeout(WAIT, api.call("getUpdates", &object([]), Some(&stop), Duration::from_secs(60))).await.expect("stop ends the request").unwrap_err();
    assert_eq!((e.status, e.message.as_str()), (0, "텔레그램 getUpdates 요청 실패 (AbortError)"));
    // 이미 멈춘 신호는 새 요청도 곧바로 끝낸다.
    assert!(tokio::time::timeout(WAIT, api.call("getMe", &object([]), Some(&stop), Duration::from_secs(60))).await.expect("already stopped").is_err());
}

#[test]
fn redact_token_replaces_every_occurrence() {
    assert_eq!(redact_token(&format!("GET /bot{TOKEN}/x and {TOKEN}"), TOKEN), "GET /bot<token>/x and <token>");
    assert_eq!(redact_token("그대로", ""), "그대로");
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let (base, seen) = fake(302, "Location: /elsewhere\r\n", "").await;
    let e = call(&TelegramApi::new(TOKEN.to_string(), Some(base)), "getMe", &object([])).await.unwrap_err();
    assert_eq!(e.status, 302);
    assert_eq!(seen.lock().unwrap().len(), 1, "다른 주소로 따라가면 안 된다");
}

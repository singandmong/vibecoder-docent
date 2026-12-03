//! `/api/update` 의 권한, 입력, 동시성. 가짜 GitHub 만 쓰고 실제 설치 경로는 건드리지 않는다.
//! 설치까지 가는 요청은 sha256 이 어긋나는 파일을 받게 해 502 로 끝난다(이 시험 실행 파일은 바뀌지 않는다).
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use docent_core::js::{JsValue, parse};
use docent_server::secret::SecretStore;
use docent_server::settings::Settings;
use docent_server::store::Store;
use docent_server::update::{self, NOT_INSTALLABLE_REASON, binary_asset_name, target_triple};
use docent_server::{App, open};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

struct NoStore;

impl SecretStore for NoStore {
    fn read(&self, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
}

/// `/latest` 는 바로, `/gate` 는 첫 요청만 `release` 가 올 때까지 붙잡고 `reached` 로 알린다. `/asset` 은 sha256 이 맞지 않는 본문이다.
async fn fake_github(reached: Arc<Notify>, release: Arc<Notify>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let name = binary_asset_name("99.0.0", target_triple().unwrap());
    let digest: String = Sha256::digest(b"expected").iter().map(|b| format!("{b:02x}")).collect();
    let json = format!(
        r#"{{"tag_name":"v99.0.0","draft":false,"prerelease":false,"published_at":"2026-10-18T00:00:00Z","assets":[{{"name":"{name}","digest":"sha256:{digest}","browser_download_url":"{base}/asset"}}]}}"#
    );
    let held = Arc::new(AtomicBool::new(false));
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            let (json, reached, release, held) = (json.clone(), reached.clone(), release.clone(), held.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let path = String::from_utf8_lossy(&buf[..n]).split(' ').nth(1).unwrap_or("/").to_string();
                if path == "/gate" && !held.swap(true, Ordering::SeqCst) {
                    reached.notify_one();
                    release.notified().await;
                }
                let body = if path == "/asset" { "tampered".to_string() } else { json };
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
            });
        }
    });
    base
}

async fn request(port: u16, method: &str, path: &str, body: &str) -> (u16, JsValue) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let head = format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, parse(body).unwrap_or(JsValue::Null))
}

fn error_of(body: &JsValue) -> String {
    body.get("error").as_str().map(|e| e.to_utf8_lossy()).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn update_endpoint_checks_permission_then_input_then_busy() {
    if target_triple().is_none() {
        return;
    }
    let (reached, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let github = fake_github(reached.clone(), release.clone()).await;
    // SAFETY: 이 파일의 시험은 이것 하나뿐이고 다른 스레드는 아직 환경변수를 읽는 일을 시작하지 않았다.
    unsafe {
        std::env::set_var("DOCENT_UPDATE_API", format!("{github}/latest"));
        std::env::set_var("DOCENT_ALLOW_TARGET_UPDATE", "1");
    }
    let dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let vars: HashMap<String, String> = [
        ("HOME", dir.path().to_string_lossy().into_owned()),
        ("DOCENT_HOME", dir.path().join("state").to_string_lossy().into_owned()),
        ("DOCENT_PORT", port.to_string()),
        ("DOCENT_PEERS", String::new()),
        ("DOCENT_NO_KEYRING", "1".to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let get = move |name: &str| vars.get(name).cloned();
    let state = dir.path().join("state");
    let settings = Settings::resolve(&get, state.clone(), JsValue::Undefined).unwrap();
    let app = Arc::new(App::new(settings, Store::new(state), "0.0.0", dir.path()).unwrap());
    open(&app, &get, Arc::new(NoStore), Duration::from_secs(5)).await.unwrap();

    // 입력: apply 가 참이 아니면 400.
    for body in ["{}", r#"{"apply":false}"#, r#"{"apply":"true"}"#] {
        let (status, reply) = request(port, "POST", "/api/update", body).await;
        assert_eq!((status, error_of(&reply).as_str()), (400, "apply 는 참이어야 해요."), "{body}");
    }
    // 읽기: 받을 주소와 sha256 은 응답 맨 위에 없다.
    let (status, info) = request(port, "GET", "/api/update?fresh=1", "").await;
    assert_eq!(status, 200);
    assert_eq!((info.get("available"), info.get("canInstall")), (&JsValue::Bool(true), &JsValue::Bool(true)));
    assert!(info.get("sha256").is_nullish() && info.get("url").is_nullish());

    // 권한이 동시성보다 먼저다. 이 컴퓨터 밖의 요청은 403 이다.
    assert_eq!(update::apply(&app, false).await.unwrap_err().status, 403);

    // 동시성: 첫 설치가 릴리스 확인에서 붙잡혀 있는 동안 둘째는 409, 밖의 요청은 그래도 403.
    unsafe { std::env::set_var("DOCENT_UPDATE_API", format!("{github}/gate")) };
    let first = tokio::spawn(async move { request(port, "POST", "/api/update", r#"{"apply":true}"#).await });
    tokio::time::timeout(Duration::from_secs(10), reached.notified()).await.expect("the first install reached the release check");
    let (status, reply) = request(port, "POST", "/api/update", r#"{"apply":true}"#).await;
    assert_eq!((status, error_of(&reply).as_str()), (409, "이미 업데이트하고 있어요."));
    assert_eq!(update::apply(&app, false).await.unwrap_err().status, 403, "permission first, even while busy");
    release.notify_one();
    let (status, reply) = first.await.unwrap();
    assert_eq!(status, 502, "the fake file does not match its sha256: {}", error_of(&reply));
    assert!(error_of(&reply).contains("sha256"));
    // 실패한 설치는 독점권을 놓는다. 다음 요청이 다시 받아들여진다.
    let (status, _) = request(port, "POST", "/api/update", r#"{"apply":true}"#).await;
    assert_eq!(status, 502);
    assert!(!NOT_INSTALLABLE_REASON.is_empty());
}

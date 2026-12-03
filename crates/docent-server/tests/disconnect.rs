//! 연결이 끊겨도 요청 처리는 끝까지 한다(0.x 는 쓰기 사슬이 소켓과 무관하게 끝난다).
use std::sync::Arc;
use std::time::Duration;

use docent_core::js::JsValue;
use docent_server::jv::s;
use docent_server::settings::Settings;
use docent_server::store::Store;
use docent_server::{App, accept_loop, router};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

#[tokio::test]
async fn writes_finish_when_the_client_hangs_up_right_after_sending() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("state");
    let env = |name: &str| (name == "HOME").then(|| dir.path().to_string_lossy().into_owned());
    let settings = Settings::resolve(&env, home.clone(), JsValue::Undefined).unwrap();
    let app = Arc::new(App::new(settings, Store::new(home), "0.0.0", dir.path()).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(accept_loop(listener, router(app.clone())));

    let mut clients = Vec::new();
    for i in 0..20 {
        clients.push(tokio::spawn(async move {
            let body = format!(r#"{{"id":"d{i}","pinned":true}}"#);
            let request = format!("POST /api/session-prefs HTTP/1.1\r\nhost: 127.0.0.1:{}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", addr.port(), body.len());
            let mut socket = TcpStream::connect(addr).await.unwrap();
            socket.write_all(request.as_bytes()).await.unwrap();
            // 답을 기다리지 않고 바로 끊는다.
            drop(socket);
        }));
    }
    for client in clients {
        client.await.unwrap();
    }
    let mut saved = 0;
    for _ in 0..100 {
        saved = app.store.session_prefs(&s("default")).await.unwrap().len();
        if saved == 20 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(saved, 20);
}

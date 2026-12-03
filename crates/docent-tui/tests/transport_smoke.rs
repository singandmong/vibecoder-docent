//! 연기 시험: 가짜 omp 를 쓰는 Rust 서버(`docent-server`)를 임시 HOME 으로 이 프로세스 안에 띄워 `HttpTransport` 와 `SessionClient` 가
//! `profiles`, `sessions`, `events`(SSE hello), `ask`(NDJSON answer 까지)를 실제로 왕복하는지 본다. 실제 `~/.docent`, 4747, 모델은 쓰지 않는다.
//! `OMP_BIN` 은 프로세스 전체 값이라 이 파일에는 시험이 하나뿐이다.
#![cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use docent_core::js::parse;
use docent_server::settings::Settings;
use docent_server::store::Store;
use docent_server::{App, accept_loop, router};
use docent_tui::session_client::{AskInput, Change, Config, DraftPlace, Drafts, SessionClient};
use docent_tui::transport::HttpTransport;
use docent_core::js::{JsValue, stringify};
use tokio::net::TcpListener;

/// 가짜 omp(sh). 설명 요청이 오면 두 조각으로 답을 내고 끝낸다.
const SCRIPT: &str = r##"#!/bin/sh
mode=""; prev=""
for a in "$@"; do
  [ "$prev" = "--mode" ] && mode="$a"
  prev="$a"
done
if [ "$1" = "--version" ]; then echo "omp-fake 0.0.0"; exit 0; fi
if [ "$1" = "models" ]; then cat "$FAKE_OMP_CATALOG"; exit 0; fi
if [ "$mode" != "rpc" ]; then
  case "$*" in *learning-planner.txt*) echo '{"kind":"why","domains":[],"concepts":[]}';; *) echo '[]';; esac
  exit 0
fi
printf '{"type":"ready","protocolVersion":1}\n'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\("[^"]*"\).*/\1/p')
  command=$(printf '%s' "$line" | sed -n 's/^{"id":"[^"]*","type":"\([a-z_]*\)".*/\1/p')
  case "$command" in
    prompt|abort_and_prompt)
      printf '{"id":%s,"type":"response","command":"%s","success":true}\n' "$id" "$command"
      printf '{"type":"agent_start"}\n'
      printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"# 답\\n\\n쉬운 "}}\n'
      printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"설명이에요."}}\n'
      printf '{"type":"agent_end","messages":[{"role":"user","content":[{"type":"text","text":"q"}]},{"role":"assistant","content":[{"type":"text","text":"# 답\\n\\n쉬운 설명이에요."}]}]}\n'
      ;;
    abort)
      printf '{"id":%s,"type":"response","command":"abort","success":true}\n' "$id"
      printf '{"type":"agent_end","messages":[]}\n'
      ;;
    *)
      printf '{"id":%s,"type":"response","command":"%s","success":true}\n' "$id" "$command"
      ;;
  esac
done
"##;

const CATALOG: &str = r#"{"models":[{"kind":"chat","provider":"fixture","id":"vendor/cheap","selector":"fixture/vendor/cheap","name":"Cheap","cost":{"input":0.15,"output":0.6,"cacheRead":0.003}}]}"#;
const SESSION: &str = "claude:a/s.jsonl";

async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !check() {
        assert!(Instant::now() < end, "시간 안에 되지 않았어요: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

struct NoDrafts;

impl Drafts for NoDrafts {
    fn read(&self, _: &DraftPlace) -> Option<String> {
        None
    }

    fn write(&self, _: &DraftPlace, _: &str) {}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_transport_round_trips_with_a_rust_server_on_a_temporary_home() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let state = home.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let script = home.join("omp.sh");
    std::fs::write(&script, SCRIPT).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(home.join("catalog.json"), CATALOG).unwrap();
    // SAFETY: 이 파일에는 시험이 하나뿐이고, 서버를 만들기 전에 정한다.
    unsafe {
        std::env::set_var("OMP_BIN", &script);
        std::env::set_var("FAKE_OMP_CATALOG", home.join("catalog.json"));
    }
    let session = home.join(".claude/projects/a/s.jsonl");
    std::fs::create_dir_all(session.parent().unwrap()).unwrap();
    std::fs::write(&session, r#"{"type":"user","uuid":"u1","cwd":"/proj-a","timestamp":"2026-01-01T00:00:00Z","message":{"role":"user","content":"검색 상태를 설명해줘"}}"#.to_string() + "\n").unwrap();
    std::fs::File::options().write(true).open(&session).unwrap().set_modified(SystemTime::now() - Duration::from_secs(300)).unwrap();
    std::fs::write(state.join("learning.json"), r#"{"version":1,"profiles":[{"id":"default","name":"기본","defaultDifficulty":"NORMAL","domainDifficulties":{},"autoExplain":false}],"items":[],"records":[],"requests":{}}"#).unwrap();
    let config = format!(r#"{{"sessionRules":[{{"path":"/scratch-zone/**","auto":"bot"}},{{"path":"{}/**","auto":null}}]}}"#, home.to_string_lossy());
    std::fs::write(state.join("config.json"), &config).unwrap();

    let vars = [("HOME", home.to_string_lossy().into_owned()), ("DOCENT_HOME", state.to_string_lossy().into_owned()), ("DOCENT_NO_KEYRING", "1".to_string())];
    let get = move |name: &str| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone());
    let settings = Settings::resolve(&get, state.clone(), parse(&config).unwrap()).unwrap();
    let app = Arc::new(App::new(settings, Store::new(state.clone()), "0.0.0", &home).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(accept_loop(listener, router(app.clone())));

    let transport = Arc::new(HttpTransport::new(&url).unwrap());
    let profiles = transport.profiles().await.unwrap();
    assert!(profiles.as_array().unwrap().iter().any(|p| p.get("id") == &JsValue::str("default")), "{profiles:?}");
    let sessions = transport.sessions().await.unwrap();
    assert!(sessions.as_array().unwrap().iter().any(|s| s.get("id") == &JsValue::str(SESSION)), "{sessions:?}");
    assert_eq!(transport.health().await.unwrap().get("app"), &JsValue::str("vibecoder-docent"));
    let missing = transport.session_model("claude:nope/none.jsonl").await;
    assert!(missing.is_err_and(|e| e.status != 0), "서버의 오류 문구와 상태가 그대로 온다");

    // SSE: 열면 hello 가 온다.
    let events: Arc<Mutex<Vec<JsValue>>> = Arc::default();
    let opened = Arc::new(Mutex::new(false));
    let live = tokio::spawn({
        let (transport, events, opened) = (transport.clone(), events.clone(), opened.clone());
        async move { transport.events(SESSION, "default", |event| events.lock().unwrap().push(event), || *opened.lock().unwrap() = true).await }
    });
    until("hello", || events.lock().unwrap().iter().any(|e| e.get("kind") == &JsValue::str("hello"))).await;
    assert!(*opened.lock().unwrap());
    live.abort();

    // NDJSON: answer 까지.
    let mut seen = Vec::new();
    let body = JsValue::object([("id", JsValue::str(SESSION)), ("profileId", JsValue::str("default")), ("question", JsValue::str("지금 뭐 했어?")), ("requestId", JsValue::str("smoke-1"))]);
    let outcome = transport.ask(&body, |event| seen.push(event)).await.unwrap();
    assert_eq!(outcome.get("type"), &JsValue::str("answer"), "{outcome:?}");
    assert!(stringify(&outcome).unwrap().contains("쉬운 설명이에요"), "{outcome:?}");
    assert!(seen.iter().any(|e| e.get("type") == &JsValue::str("delta")), "{seen:?}");
    // 같은 requestId 로 다시 요청하면 저장된 결과가 돌아온다(재합류).
    let again = transport.ask(&body, |_| {}).await.unwrap();
    assert_eq!(again.get("type"), &JsValue::str("answer"));

    // 세션 클라이언트가 같은 서버에서 질문 하나를 끝까지 받는다.
    let (client, mut rx) = SessionClient::new(Config::new(transport.clone(), Arc::new(NoDrafts)));
    let ended: Arc<Mutex<Vec<JsValue>>> = Arc::default();
    let sink = ended.clone();
    tokio::spawn(async move {
        while let Some(change) = rx.recv().await {
            if let Change::End { outcome, .. } = change {
                sink.lock().unwrap().push(outcome);
            }
        }
    });
    client.open("default", SESSION);
    client.ask(AskInput { question: "두 번째 질문".into(), ..AskInput::default() }).unwrap();
    until("client answer", || !ended.lock().unwrap().is_empty()).await;
    assert_eq!(ended.lock().unwrap()[0].get("type"), &JsValue::str("answer"));
    assert!(client.active().is_none());
    client.close();
}

//! 근거, 복습, 자세히 패널과 `/업데이트`(0.x `terminal-ui.mjs` 498~637, 1608~1645행). 문답 기록과 사건은 정해 둔 JSON 으로 답하는 가짜 서버가 준다.
#![cfg(unix)]
mod common;

use common::*;
use docent_core::js::{JsValue, to_iso_string};

const HISTORY: &str = r##"[{"ts":"2026-01-01T00:00:00Z","question":"질문 하나","thread":"","display":"질문 하나","answer":{"headline":"# 첫 줄","explain":"설명 본문","details":["세부 하나","세부 둘"],"ms":1200,"citations":[{"id":"c1","sessionId":"claude:p/s.jsonl","role":"assistant","timestamp":"2026-01-01T00:00:00Z","excerpt":"발췌 본문"}]}}]"##;

fn ago(seconds: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as f64;
    to_iso_string(now - seconds as f64 * 1000.0).unwrap()
}

fn sessions() -> JsValue {
    j(&format!(r#"[{{"id":"claude:p/s.jsonl","title":"작업","provider":"claude","cwd":"/p","project":"p","updated":"{}"}}]"#, ago(60)))
}

async fn thread_stub(extra: Vec<(&'static str, String)>) -> Stub {
    Stub::with_routes(&sessions(), HISTORY, extra).await
}

fn entry(text: &str) -> String {
    format!(r#"{{"role":"tool","agent":null,"timestamp":"2026-01-01T00:00:00Z","text":"{text}"}}"#)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_evidence_panel_shows_the_current_source_around_the_citation_and_esc_returns_to_the_conversation() {
    let evidence = format!(r#"{{"available":true,"before":[{}],"selected":{},"after":[{}]}}"#, entry("앞 기록"), entry("고른 기록"), entry("뒤 기록"));
    let stub = thread_stub(vec![("/api/evidence", evidence)]).await;
    let ui = Term::open(&stub.url, Stage::Thread).await;
    until("기록의 답", || ui.screen().contains("첫 줄")).await;
    ui.key("/근거").await;
    ui.key("\r").await;
    until("원문 근거 선택창", || ui.screen().contains("원문 근거")).await;
    assert!(ui.screen().contains("인용 1개"), "{}", ui.screen());
    ui.key("\r").await;
    until("근거 패널", || ui.screen().contains("현재 원문에서 확인한 근거예요.")).await;
    assert!(ui.screen().contains("[근거] 답변이 인용한 원문"), "{}", ui.screen());
    assert!(ui.screen().contains("설명에 쓴 부분") && ui.screen().contains("고른 기록"), "{}", ui.screen());
    assert!(ui.screen().contains("바로 앞 기록") && ui.screen().contains("앞 기록"), "{}", ui.screen());
    assert!(ui.screen().contains("바로 뒤 기록") && ui.screen().contains("뒤 기록"), "{}", ui.screen());
    assert!(ui.screen().contains("답변 당시 저장한 발췌"));
    ui.key("\u{1b}").await;
    assert!(ui.screen().contains("대화 선택"), "Esc 는 대화로 돌아간다\n{}", ui.screen());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unavailable_source_and_a_failed_lookup_fall_back_to_the_saved_excerpt() {
    for (route, expected) in [
        (r#"{"available":false,"message":"세션이 사라졌어요","selected":null}"#.to_string(), "현재 원문을 확인할 수 없어요. 저장된 발췌를 보여 줘요."),
        (String::new(), "원문을 확인하지 못했어요: 없는 경로예요 (HTTP 404)"),
    ] {
        let stub = thread_stub(if route.is_empty() { Vec::new() } else { vec![("/api/evidence", route)] }).await;
        let ui = Term::open(&stub.url, Stage::Thread).await;
        until("기록의 답", || ui.screen().contains("첫 줄")).await;
        ui.key("/evidence").await;
        ui.key("\r").await;
        until("원문 근거 선택창", || ui.screen().contains("원문 근거")).await;
        ui.key("\r").await;
        until("패널", || ui.screen().contains(expected)).await;
        assert!(ui.screen().contains("저장해 둔 발췌") || ui.screen().contains("답변 당시 저장한 발췌"), "{}", ui.screen());
        assert!(ui.screen().contains("발췌 본문"), "{}", ui.screen());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_without_citations_says_so_instead_of_opening_an_empty_selector() {
    let stub = Stub::with_routes(&sessions(), r#"[{"ts":"2026-01-01T00:00:00Z","question":"질문 하나","thread":"","answer":{"headline":"답","explain":"본문"}}]"#, Vec::new()).await;
    let ui = Term::open(&stub.url, Stage::Thread).await;
    until("기록의 답", || ui.screen().contains("본문")).await;
    ui.key("/근거").await;
    ui.key("\r").await;
    until("안내", || ui.screen().contains("현재 답변에 저장된 원문 인용이 없어요.")).await;
    assert!(!ui.screen().contains("원문 근거"), "빈 선택창을 열지 않는다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn details_open_and_close_on_the_current_answer() {
    let stub = thread_stub(Vec::new()).await;
    let ui = Term::open(&stub.url, Stage::Thread).await;
    until("기록의 답", || ui.screen().contains("첫 줄")).await;
    assert!(ui.screen().contains("자세히 보기"), "{}", ui.screen());
    ui.key("/자세히").await;
    ui.key("\r").await;
    until("세부 펼침", || ui.screen().contains("세부 하나") && ui.screen().contains("세부 둘")).await;
    ui.key("/details").await;
    ui.key("\r").await;
    until("세부 접힘", || !ui.screen().contains("세부 하나")).await;
    let plain = Stub::with_routes(&sessions(), r#"[{"ts":"2026-01-01T00:00:00Z","question":"질문","thread":"","answer":{"headline":"답","explain":"본문","details":[]}}]"#, Vec::new()).await;
    let plain_ui = Term::open(&plain.url, Stage::Thread).await;
    until("기록의 답", || plain_ui.screen().contains("본문")).await;
    plain_ui.key("/자세히").await;
    plain_ui.key("\r").await;
    until("안내", || plain_ui.screen().contains("자세히 볼 세부 내용이 없어요.")).await;
}

/// 아직 쓰지 않은 자세한 내용은 `/자세히` 가 쓰게 하고 답 아래에 펼친다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn details_not_written_yet_are_written_when_opened() {
    let row = r#"{"ts":"2026-01-01T00:00:00Z","question":"질문","thread":"","answer":{"recordId":"r1","headline":"답","explain":"본문","details":[]}}"#;
    let line = r#"{"type":"answer","answer":{"recordId":"r1","headline":"답","explain":"본문","details":["방금 쓴 세부"]}}"#;
    let stub = Stub::with_routes(&sessions(), &format!("[{row}]"), vec![("/api/ask/detail", format!("{line}\n"))]).await;
    let ui = Term::open(&stub.url, Stage::Thread).await;
    until("기록의 답", || ui.screen().contains("자세히 보기")).await;
    assert!(!ui.screen().contains("방금 쓴 세부"));
    ui.key("/자세히").await;
    ui.key("\r").await;
    until("세부", || ui.screen().contains("방금 쓴 세부")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_review_panel_lists_terms_opens_a_term_and_can_extract_more() {
    let wiki = r##"{"entries":[{"term":"웹소켓","gloss":"양방향 연결","count":2,"contexts":[{"ts":"2026-01-01T00:00:00Z","question":"웹소켓은 뭐야?","headline":"웹소켓 설명","code":{"lang":"js"}}]}],"pending":3}"##;
    let extracted = r##"{"entries":[{"term":"웹소켓","gloss":"양방향 연결","count":3,"contexts":[]}],"pending":0}"##;
    let stub = thread_stub(vec![("/api/wiki", wiki.to_string()), ("/api/wiki/extract", extracted.to_string())]).await;
    let ui = Term::open(&stub.url, Stage::Thread).await;
    ui.key("/복습").await;
    ui.key("\r").await;
    until("복습 선택창", || ui.screen().contains("웹소켓")).await;
    assert!(ui.screen().contains("용어 1개, 정리 대기 3개"), "{}", ui.screen());
    assert!(ui.screen().contains("용어 정리 (3개)"), "{}", ui.screen());
    ui.key("\u{1b}[B").await;
    ui.key("\r").await;
    until("용어 패널", || ui.screen().contains("[용어] 웹소켓")).await;
    assert!(ui.screen().contains("양방향 연결") && ui.screen().contains("웹소켓은 뭐야?") && ui.screen().contains("코드 (js)"), "{}", ui.screen());
    ui.key("\u{1b}").await;
    until("용어 목록으로", || ui.screen().contains("용어 정리 (3개)")).await;
    ui.key("\r").await;
    until("정리 안내", || ui.screen().contains("용어 사전을 갱신했어요.")).await;
}

// --- /업데이트 ---

fn info(available: bool, extra: &str) -> String {
    format!(r#"{{"available":{available},"current":"{CURRENT}","latest":"0.39.0"{extra}}}"#)
}

const CURRENT: &str = docent_core::VERSION;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_check_that_finds_nothing_new_says_so_and_keeps_the_terminal() {
    let stub = thread_stub(vec![("/api/update", info(false, ""))]).await;
    let mut ui = Term::open(&stub.url, Stage::Thread).await;
    ui.key("/업데이트").await;
    ui.send("\r");
    until("최신 안내", || ui.screen().contains(&format!("최신 버전이에요 (v{CURRENT})."))).await;
    ui.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_that_cannot_be_installed_here_is_explained() {
    let stub = thread_stub(vec![("/api/update", info(true, r#","canInstall":false,"reason":"npm 전역 설치가 아니에요""#))]).await;
    let ui = Term::open(&stub.url, Stage::Thread).await;
    ui.key("/update").await;
    ui.key("\r").await;
    until("설치 불가 안내", || ui.screen().contains("v0.39.0가 나왔지만 여기서 설치할 수 없어요: npm 전역 설치가 아니에요")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forced_update_installs_waits_for_the_server_and_reopens_this_terminal() {
    let stub = thread_stub(vec![
        ("/api/update", info(true, r#","canInstall":true"#)),
        ("POST /api/update", r#"{"updated":true,"from":"0.38.4","to":"0.39.0","restart":"manual"}"#.to_string()),
        ("/api/health", r#"{"app":"vibecoder-docent","version":"0.39.0"}"#.to_string()),
    ])
    .await;
    let mut ui = Term::open(&stub.url, Stage::Thread).await;
    ui.key("/업데이트").await;
    ui.send("\r");
    until("설치 뒤 대기", || ui.screen().contains("서버가 다시 켜지기를 기다리는 중이에요")).await;
    let outcome = ui.finished().await;
    assert_eq!((outcome.restart, outcome.session.as_deref()), (true, Some("claude:p/s.jsonl")));
    assert!(ui.screen().contains("v0.39.0를 설치했어요. 서버가 다시 켜지기를 기다리는 중이에요."), "{}", ui.screen());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_newer_than_this_terminal_is_opened_again_even_without_a_new_release() {
    let stub = thread_stub(vec![("/api/update", info(false, "")), ("/api/health", r#"{"app":"vibecoder-docent","version":"0.39.0"}"#.to_string())]).await;
    let mut ui = Term::open(&stub.url, Stage::Thread).await;
    until("버전 안내", || ui.screen().contains("서버는 v0.39.0, 이 터미널은")).await;
    ui.key("/재시작").await;
    ui.send("\r");
    let outcome = ui.finished().await;
    assert!(outcome.restart, "서버가 새 버전이면 다시 연다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_update_check_reports_the_server_message() {
    let stub = thread_stub(Vec::new()).await;
    let ui = Term::open(&stub.url, Stage::Thread).await;
    ui.key("/업데이트").await;
    ui.send("\r");
    until("실패 안내", || ui.screen().contains("새 버전을 확인하지 못했어요: 없는 경로예요 (HTTP 404)")).await;
}

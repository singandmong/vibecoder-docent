//! 선택창 시험(0.x `tests/terminal.test.mjs` 464, 497, 519, 608행): 세션 카드, 대화 선택창과 미리 보기, 검색과 쪽 이동, 종료된 세션.
//! 목록 모양만 필요한 시험은 가짜 서버(`Stub`)로, 실시간 사건 카드가 필요한 시험은 Rust 서버로 본다.
#![cfg(unix)]
mod common;

use common::*;
use docent_core::js::{JsValue, to_iso_string};

fn iso_ago(seconds: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as f64;
    to_iso_string(now - seconds as f64 * 1000.0).unwrap()
}

fn session(id: &str, title: &str, updated: &str, extra: &str) -> String {
    format!(r#"{{"id":"{id}","title":"{title}","provider":"claude","cwd":"/x","project":"x","updated":"{updated}","started":"{updated}"{extra}}}"#)
}

fn sessions(list: &[String]) -> JsValue {
    j(&format!("[{}]", list.join(",")))
}

/// 목록 맨 아래의 `N/M` 또는 `N/M (전체 K)` 에서 `(N, M)`.
fn counter(ui: &Term) -> Option<(usize, usize)> {
    ui.rows().iter().rev().find_map(|row| {
        let mut row = row.trim_end();
        if let Some(at) = row.rfind(" (전체 ").filter(|_| row.ends_with(')')) {
            row = row[..at].trim_end();
        }
        let (n, m) = row.rsplit(' ').next()?.split_once('/')?;
        Some((n.parse().ok()?, m.parse().ok()?))
    })
}

const ASK_A1: &str = r#"{"type":"assistant","uuid":"a1","timestamp":"2026-01-01T00:02:00Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"tool-a1","name":"AskUserQuestion","input":{"questions":[{"question":"첫 번째로 물어본 질문","options":[{"label":"Supabase Realtime","description":"이미 보유"}]}]}}]}}"#;
const ASK_A2: &str = r#"{"type":"assistant","uuid":"a2","timestamp":"2026-01-01T00:03:00Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"tool-a2","name":"AskUserQuestion","input":{"questions":[{"question":"두 번째로 물어본 질문","options":[{"label":"Supabase Realtime","description":"이미 보유"}]}]}}]}}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_session_picker_shows_the_herdr_workspace_name_on_the_session_card_and_searches_it() {
    let herdr = r#","herdr":{"workspace":"w3","label":"워드프레스 리팩터링","number":3,"pane":"w3:p2"}"#;
    let stub = Stub::with_sessions(&sessions(&[session("claude:p/s.jsonl", "작업", &iso_ago(60), herdr)])).await;
    let ui = Term::open(&stub.url, Stage::Thread).await;
    ui.key("@").await;
    assert!(ui.screen().contains("워드프레스 리팩터링"), "{}", ui.screen());
    ui.key("\u{1b}").await;
    ui.key("@워드").await;
    assert!(ui.screen().contains("워드프레스 리팩터링"), "작업 공간 이름도 검색된다\n{}", ui.screen());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn picking_a_session_opens_the_conversation_selector_on_the_newest_card_previews_its_ai_output_and_enter_reads_it() {
    let f = Fixture::new().await;
    f.append_session(ASK_A1);
    f.append_session(ASK_A2);
    let ui = Term::open(&f.url, Stage::Conversations).await;
    until("두 카드", || ui.screen().contains("두 번째로 물어본 질문") && ui.screen().contains("첫 번째로 물어본 질문")).await;
    let at = |needle: &str| ui.row_of(needle).unwrap_or_else(|| panic!("{needle}\n{}", ui.screen()));
    assert!(at("세션 전체 대화") < at("두 번째로 물어본 질문") && at("두 번째로 물어본 질문") < at("첫 번째로 물어본 질문"), "세션 전체 대화가 먼저, 카드는 새것부터");
    assert!(ui.rows()[at("두 번째로 물어본 질문")].contains('→'), "가장 새 카드가 미리 골라져 있다");
    assert!(ui.screen().contains("Supabase Realtime"), "고른 카드의 AI 출력이 목록 아래에 미리 보인다");
    ui.key("\u{1b}[B").await;
    assert!(ui.selected_row().contains("첫 번째로 물어본 질문"), "{}", ui.screen());
    ui.key("\r").await;
    assert!(!ui.screen().contains("대화 선택"));
    assert!(ui.screen().contains("AI 출력") && ui.screen().contains("Supabase Realtime"), "열린 카드는 AI 출력을 첫 메시지로 보인다\n{}", ui.screen());
    assert!(ui.screen().contains("Esc 대화 목록"));
    ui.key("\u{1b}").await;
    assert!(ui.screen().contains("대화 선택"), "대화 안의 Esc 는 목록으로");
    assert!(ui.selected_row().contains("첫 번째로 물어본 질문"), "열려 있던 대화가 고른 채로 남는다\n{}", ui.screen());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selector_searches_hangul_pages_by_screen_and_keeps_the_real_cursor_in_its_search_field() {
    let f = Fixture::new().await;
    for i in 1..=29 {
        let title = if i == 12 { "한글 검색 대상 세션".to_string() } else { format!("세션 {i:02}") };
        f.add_session(&format!("p{i:02}"), "/p", &title, 400 + i * 10);
    }
    let ui = Term::open(&f.url, Stage::Sessions).await;
    assert_eq!(counter(&ui), Some((1, 31)), "{}", ui.screen());
    ui.key("\u{1b}[6~").await;
    let paged = counter(&ui).unwrap().0;
    assert!(paged > 2 && paged < 30, "PageDown 은 한 쪽씩 움직인다: {paged}");
    ui.key("\u{1b}[5~").await;
    assert_eq!(counter(&ui).unwrap().0, 1, "PageUp 으로 돌아온다");
    ui.key("\u{1b}[A").await;
    assert_eq!(counter(&ui).unwrap().0, 31, "첫 항목에서 위로 가면 마지막으로");
    ui.key("대상").await;
    assert!(ui.screen().contains("1/1 (전체 31)"), "{}", ui.screen());
    assert!(ui.screen().contains("한글 검색 대상 세션"));
    assert!(!ui.screen().contains("세션 05"));
    assert_eq!(ui.cursor().unwrap().0, 6, "세션을 열기 전에는 세 줄 상자 머리");
    assert_eq!(ui.cursor().unwrap().1, 1 + 6 + 4, "` 검색 ` 여섯 칸과 넓은 한글 두 글자 뒤(1부터)");
    ui.key("\u{7f}\u{7f}").await;
    assert_eq!(ui.cursor().unwrap().1, 7, "Backspace 는 글자 단위로 지운다");
    ui.key("\u{1b}[B").await;
    ui.key("\r").await;
    until("대화 선택창", || ui.screen().contains("대화 선택")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_idle_for_over_three_days_are_kept_out_of_the_list_shown_by_the_last_row_and_still_found_by_search() {
    let stub = Stub::with_sessions(&sessions(&[
        session("claude:p/fresh.jsonl", "방금 한 작업", &iso_ago(60), ""),
        session("claude:p/old.jsonl", "오래전에 끝난 작업", &iso_ago(10 * 86_400), ""),
        session("claude:p/bot.jsonl", "봇이 돌린 작업", &iso_ago(60), r#","auto":"bot""#),
        session("claude:p/oldbot.jsonl", "지난 워커 작업", &iso_ago(10 * 86_400), r#","auto":"worker""#),
    ]))
    .await;
    let ui = Term::open(&stub.url, Stage::Sessions).await;
    assert!(ui.screen().contains("방금 한 작업"));
    assert!(!ui.screen().contains("오래전에 끝난 작업"), "오래된 세션은 진행 중 목록에 없다");
    assert!(ui.screen().contains("종료된 세션 보기 (1개)"), "{}", ui.screen());
    assert!(ui.screen().contains("진행 중인 세션 1개"));
    assert!(ui.screen().contains("Claude Code"));
    assert!(!ui.screen().contains("봇이 돌린 작업"), "자동 실행 세션은 기본 목록에 없다");
    ui.key("돌린").await;
    assert!(ui.screen().contains("봇이 돌린 작업"), "검색은 자동 실행 세션도 찾는다");
    ui.key("\u{15}").await;
    ui.key("오래전").await;
    assert!(ui.screen().contains("오래전에 끝난 작업"), "검색은 종료된 세션도 찾는다");
    ui.key("\u{15}").await;
    ui.key("\u{1b}[A").await;
    ui.key("\r").await;
    until("종료된 세션 보기", || ui.screen().contains("오래전에 끝난 작업") && ui.screen().contains("진행 중인 세션으로 돌아가기")).await;
    assert!(!ui.screen().contains("방금 한 작업"), "종료된 보기는 종료된 세션만 보인다");
    assert!(!ui.screen().contains("지난 워커 작업"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_session_picker_starts_on_the_session_of_the_current_folder() {
    let stub = Stub::with_sessions(&sessions(&[
        session("claude:a/s.jsonl", "다른 폴더 세션", &iso_ago(30), r#","cwd":"/work/a""#),
        session("claude:b/s.jsonl", "이 폴더 세션", &iso_ago(60), r#","cwd":"/work/b""#),
    ]))
    .await;
    let ui = Term::start(&stub.url, TermOptions { cwd: "/work/b/src".to_string(), ..TermOptions::default() });
    until("세션 선택창", || ui.screen().contains("세션 선택")).await;
    // 고른 항목의 제목은 카드의 둘째 줄이라 `→` 가 있는 줄 바로 아래에 온다.
    let at = ui.rows().iter().position(|row| row.contains('→')).expect("고른 줄");
    assert!(ui.rows()[at + 1].contains("이 폴더 세션"), "{}", ui.screen());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conversation_picker_keeps_the_highlighted_thread_when_history_reorders_while_open() {
    let f = Fixture::new().await;
    f.ask("a-one", "A 첫 질문", Some(("대화 A", "A 질문 대상"))).await;
    f.ask("b-one", "B 첫 질문", Some(("대화 B", "B 질문 대상"))).await;
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("\u{14}").await;
    ui.key("\u{1b}[B").await;
    assert!(ui.selected_row().contains("대화 B"), "{}", ui.screen());

    // 선택창이 열려 있는 동안 다른 대화에 새 문답이 저장돼 목록 순서가 바뀌어도 가리키던 대화를 유지한다.
    f.ask("a-two", "A 새 질문", Some(("대화 A", "A 질문 대상"))).await;
    until("대화 A 가 대화 B 위로 올라옴", || matches!((ui.row_of("대화 A"), ui.row_of("대화 B")), (Some(a), Some(b)) if a < b)).await;
    assert!(ui.selected_row().contains("대화 B"), "목록이 재배치돼도 고른 대화가 바뀌지 않아야 해요\n{}", ui.screen());
    ui.key("\r").await;
    assert!(!ui.screen().contains("대화 선택"), "{}", ui.screen());
    assert!(ui.screen().contains("B 첫 질문") && !ui.screen().contains("A 새 질문"), "{}", ui.screen());
}

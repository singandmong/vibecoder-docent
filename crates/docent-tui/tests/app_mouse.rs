//! 마우스 시험(0.x `tests/terminal.test.mjs` 674, 686, 709, 723, 745행): 켜기와 끄기, 선택창 휠과 클릭, 입력창 클릭, 끌어서 복사와 두 번 눌러 낱말 복사,
//! 긴 대화 휠. 복사는 시험이 넣은 함수로 받는다(실제 클립보드는 부르지 않는다).
#![cfg(unix)]
mod common;

use std::time::Duration;

use common::*;

/// 세션 29개를 더 둔 서버(세션 선택창에서 전체 31 = 30 + 종료 보기 항목).
async fn many_sessions() -> Fixture {
    let f = Fixture::new().await;
    for i in 1..=29 {
        f.add_session(&format!("p{i:02}"), "/p", &format!("세션 {i:02}"), 400 + i * 10);
    }
    f
}

fn counter(ui: &Term) -> Option<usize> {
    ui.rows().iter().rev().find_map(|row| {
        let mut row = row.trim_end();
        if let Some(at) = row.rfind(" (전체 ").filter(|_| row.ends_with(')')) {
            row = row[..at].trim_end();
        }
        let (n, m) = row.rsplit(' ').next()?.split_once('/')?;
        m.parse::<usize>().ok()?;
        n.parse().ok()
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_a_selector_the_wheel_moves_one_item_per_notch_without_wrapping_and_a_click_chooses_on_release() {
    let f = many_sessions().await;
    let ui = Term::open(&f.url, Stage::Sessions).await;
    assert_eq!(counter(&ui), Some(1));
    ui.mouse("wheel-down", 10, 10);
    until("한 칸 아래", || counter(&ui) == Some(2)).await;
    ui.mouse("wheel-up", 10, 10);
    ui.mouse("wheel-up", 10, 10);
    until("처음으로", || counter(&ui) == Some(1)).await;
    ui.mouse("wheel-up", 10, 10);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(counter(&ui), Some(1), "휠은 첫 항목에서 멈춘다");
    let y = ui.row_of("세션 03").unwrap_or_else(|| panic!("{}", ui.screen()));
    ui.mouse("press", 10, y);
    until("누른 항목이 골라짐", || ui.rows().iter().position(|row| row.contains('→')).is_some_and(|at| ui.rows()[at + 1].contains("세션 03"))).await;
    assert!(!ui.screen().contains("대화 선택"), "고르는 일은 누를 때가 아니라 뗄 때");
    ui.mouse("release", 10, y);
    until("대화 선택창", || ui.screen().contains("대화 선택")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clicking_in_the_composer_puts_the_caret_on_the_clicked_syllable() {
    let f = Fixture::new().await;
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("가나다라마").await;
    let y = ui.row_of("가나다라마").expect("입력한 줄");
    assert_eq!(ui.cursor().unwrap().1, 12, "넓은 글자 다섯 개 뒤");
    ui.mouse("press", 5, y);
    ui.mouse("release", 5, y);
    until("커서 이동", || ui.cursor().is_some_and(|c| c.1 == 6)).await;
    ui.key("X").await;
    assert!(ui.screen().contains("가나X"), "눌린 자리에서 이어 쓴다\n{}", ui.screen());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dragging_selects_screen_text_and_copies_it_and_a_double_click_copies_one_word() {
    let f = Fixture::new().await;
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("복사할 문장입니다").await;
    let y = ui.row_of("복사할 문장입니다").unwrap();
    ui.mouse("press", 1, y);
    ui.mouse("drag", 3, y);
    ui.mouse("drag", 6, y);
    ui.mouse("release", 6, y);
    until("복사", || lock(&ui.copied).len() == 1).await;
    assert_eq!(*lock(&ui.copied), ["복사할"], "고른 칸의 글을 넓은 글자는 통째로");
    until("복사 알림", || ui.screen().contains("3자 복사함")).await;
    until("알림이 잠깐 뒤 사라진다", || !ui.screen().contains("3자 복사함")).await;
    ui.key("\u{15}").await;
    ui.key("alpha-beta/gamma delta").await;
    let y = ui.row_of("alpha-beta/gamma delta").unwrap();
    for action in ["press", "release", "press", "release"] {
        ui.mouse(action, 8, y);
    }
    until("낱말 복사", || lock(&ui.copied).len() == 2).await;
    assert_eq!(lock(&ui.copied)[1], "alpha-beta/gamma", "경로와 케밥 문자는 낱말에 든다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_with_selected_text_copies_it_and_does_not_stop_the_explanation() {
    let f = Fixture::new().await;
    f.slow(Some("1"));
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.send("멈추면 안 되는 질문\r");
    until("설명 시작", || f.explanations() >= 1).await;
    ui.mouse("press", 2, 0);
    ui.mouse("drag", 8, 0);
    ui.mouse("release", 8, 0);
    until("끌어서 복사", || lock(&ui.copied).len() == 1).await;
    ui.send("\u{3}");
    until("Ctrl+C 로 다시 복사", || lock(&ui.copied).len() == 2).await;
    let copied = lock(&ui.copied).clone();
    assert_eq!(copied[0], copied[1]);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.jobs().await, 1, "고른 글자가 있을 때 Ctrl+C 는 설명을 멈추지 않는다");
    assert!(!ui.screen().contains("중단했어요"));
    ui.send("\u{3}");
    until("고른 글자가 풀린 뒤의 Ctrl+C 는 중단", || ui.screen().contains("중단했어요")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_wheel_scrolls_a_long_conversation_three_lines_per_notch_and_follows_new_text_again_at_the_bottom() {
    let f = Fixture::new().await;
    for i in 1..=25 {
        f.ask(&format!("wheel-{i}"), &format!("질문 {i:02}"), None).await;
    }
    let ui = Term::open(&f.url, Stage::Thread).await;
    until("맨 아래", || ui.screen().contains("질문 25")).await;
    assert!(!ui.screen().contains("질문 01"));
    ui.mouse("wheel-up", 10, 10);
    until("한 칸 위", || ui.rows().iter().any(|row| row.contains('%') && !row.contains("100%"))).await;
    let shown = ui.screen();
    ui.mouse("wheel-down", 10, 10);
    until("다시 맨 아래", || ui.screen() != shown).await;
    for _ in 0..80 {
        ui.mouse("wheel-up", 10, 10);
    }
    until("맨 위", || ui.screen().contains("질문 01")).await;
    assert!(!ui.screen().contains("질문 25"), "맨 위까지 올라갔다");
    for _ in 0..120 {
        ui.mouse("wheel-down", 10, 10);
    }
    until("맨 아래", || ui.screen().contains("질문 25")).await;
    ui.key("새 질문\r").await;
    until("새 답까지 따라간다", || ui.screen().contains("새 질문") && ui.screen().contains("설명이 끝났어요")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_right_button_and_a_mouse_turned_off_by_env_change_nothing() {
    let f = many_sessions().await;
    let ui = Term::open(&f.url, Stage::Sessions).await;
    let y = ui.row_of("세션 03").unwrap();
    ui.mouse("right-press", 10, y);
    ui.mouse("right-release", 10, y);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(counter(&ui), Some(1), "오른쪽 버튼은 터미널(Herdr)에 맡긴다");
    assert!(ui.screen().contains("세션 선택"));
    let off = Term::start(&f.url, TermOptions { env: vec![("DOCENT_MOUSE", "0".to_string())], ..TermOptions::default() });
    until("세션 선택창", || off.screen().contains("세션 선택")).await;
    off.mouse("wheel-down", 10, 10);
    off.mouse("press", 10, y);
    off.mouse("release", 10, y);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(counter(&off), Some(1), "마우스를 끄면 휠과 클릭이 듣지 않는다");
    assert!(!off.other().contains("?1000h"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_default_copy_writes_an_osc_52_sequence_to_the_terminal_and_never_touches_pbcopy_over_ssh() {
    // 시험용 복사 함수를 빼고 기본 복사를 쓴다. SSH_CONNECTION 이 있으면 macOS 에서도 pbcopy 를 부르지 않는다(실제 클립보드 보호).
    let stub = Stub::with_sessions(&docent_core::js::JsValue::Array(Vec::new())).await;
    let mut ui = Term::start(&stub.url, TermOptions { env: vec![("SSH_CONNECTION", "10.0.0.1 22 10.0.0.2 22".to_string())], system_copy: true, ..TermOptions::default() });
    until("세션 선택창", || ui.screen().contains("세션 선택")).await;
    let y = ui.row_of("세션 선택").unwrap();
    ui.mouse("press", 1, y);
    ui.mouse("drag", 6, y);
    ui.mouse("release", 6, y);
    until("OSC 52 복사", || ui.other().contains("\u{1b}]52;c;")).await;
    let other = ui.other();
    let at = other.find("\u{1b}]52;c;").unwrap();
    assert!(other[at..].contains('\u{7}'), "OSC 52 는 BEL 로 끝난다: {other:?}");
    assert!(lock(&ui.copied).is_empty(), "시험용 복사 함수는 쓰지 않았다");
    ui.close().await;
}

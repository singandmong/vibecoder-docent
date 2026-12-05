//! 터미널 화면의 언어(ADR 0095 L4): 서버 `/api/health` 의 `language` 로 시작하고, 질문을 보낼 때 바뀐 언어를 알아차리며,
//! `$` 설정의 언어 항목으로 서버 언어를 바꾼다. 화면 언어는 프로세스 하나에 하나라 이 파일은 시험 하나만 둔다.
#![cfg(unix)]
mod common;

use common::*;
use docent_core::js::JsValue;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_terminal_follows_the_server_language_and_changes_it_from_settings() {
    let f = Fixture::new().await;
    assert_eq!(post_json(&f.url, "/api/language", r#"{"language":"en"}"#).await.0, 200);
    let mut ui = Term::start(&f.url, TermOptions::default());
    until("영어 세션 선택창", || ui.screen().contains("Choose session")).await;
    assert!(ui.screen().contains("Vibecoder Docent"), "{}", ui.screen());
    ui.key("\r").await;
    until("영어 대화 선택창", || ui.screen().contains("Choose conversation")).await;
    ui.key("\r").await;
    until("영어 입력창", || ui.screen().contains("Type your question")).await;

    // 다른 화면이 언어를 바꿨다. 질문을 보낼 때 서버 언어를 보고 화면 글을 바꾼다.
    assert_eq!(post_json(&f.url, "/api/language", r#"{"language":"zh-CN"}"#).await.0, 200);
    ui.key("what changed?\r").await;
    until("중국어로 바뀐 화면", || ui.screen().contains("解释已完成")).await;
    assert!(!ui.screen().contains("Type your question"), "{}", ui.screen());

    // `$` 설정의 언어 항목은 서버 언어를 바꾸고 이 화면도 바로 바꾼다.
    ui.choose("$", "한국어").await;
    until_async("서버 언어 저장", || async { f.transport.health().await.is_ok_and(|health| health.get("language") == &JsValue::str("ko")) }).await;
    ui.key("\x1b").await;
    until("한국어로 바뀐 화면", || ui.screen().contains("궁금한 내용을 입력하세요")).await;
    ui.close().await;
}

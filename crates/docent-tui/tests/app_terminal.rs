//! 시작과 종료 시퀀스, 환경 켜고 끄기, 입력 끝과 종료 신호, 서버 연결 실패, Herdr 보고(0.x `runTerminal` 의 시작과 `finally`, `syncHerdr`).
#![cfg(unix)]
mod common;

use common::*;
use docent_core::js::JsValue;

const START: &str = "\x1b[?1049h\x1b[?25l\x1b[?2004h";
const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1006h";
const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1002l\x1b[?1000l";

async fn stub() -> Stub {
    Stub::with_sessions(&JsValue::Array(Vec::new())).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_terminal_modes_are_switched_on_at_start_and_restored_at_the_end() {
    let stub = stub().await;
    let mut ui = Term::start(&stub.url, TermOptions { env: vec![("TERM", "xterm-256color".to_string())], ..TermOptions::default() });
    until("세션 선택창", || ui.screen().contains("세션 선택")).await;
    assert_eq!(ui.other(), format!("\x1b[22;0t\x1b]2;바이브코더 도슨트\x07{START}{MOUSE_ON}"), "제목 저장과 설정, 대체 화면, 커서 숨김, 붙여넣기, 마우스 보고");
    ui.close().await;
    assert!(ui.other().ends_with(&format!("\x1b[0m\x1b[?2004l{MOUSE_OFF}\x1b[?25h\x1b[?1049l\x1b[23;0t")), "{:?}", ui.other());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_term_or_with_mouse_off_the_title_and_mouse_sequences_are_left_out() {
    let stub = stub().await;
    let mut ui = Term::start(&stub.url, TermOptions { env: vec![("DOCENT_MOUSE", "off".to_string())], ..TermOptions::default() });
    until("세션 선택창", || ui.screen().contains("세션 선택")).await;
    assert_eq!(ui.other(), START);
    ui.close().await;
    assert_eq!(ui.other(), format!("{START}\x1b[0m\x1b[?2004l\x1b[?25h\x1b[?1049l"));
    let mut dumb = Term::start(&stub.url, TermOptions { env: vec![("TERM", "dumb".to_string())], ..TermOptions::default() });
    until("세션 선택창", || dumb.screen().contains("세션 선택")).await;
    assert!(!dumb.other().contains("\x1b[22;0t"), "dumb 터미널에는 제목을 쓰지 않는다");
    dumb.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_mouse_command_turns_reporting_off_and_on_again() {
    let stub = stub().await;
    let mut ui = Term::start(&stub.url, TermOptions::default());
    until("세션 선택창", || ui.screen().contains("세션 선택")).await;
    ui.key("\u{1b}").await;
    ui.key("/마우스").await;
    ui.key("\r").await;
    until("마우스 끔", || ui.other().ends_with(MOUSE_OFF)).await;
    ui.key("/mouse").await;
    ui.key("\r").await;
    until("마우스 켬", || ui.other().ends_with(MOUSE_ON)).await;
    ui.close().await;
    assert!(ui.other().contains(&format!("{MOUSE_OFF}\x1b[?25h")), "다시 켠 마우스는 끝에서 끈다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_end_of_input_and_a_termination_signal_both_restore_the_terminal_and_finish() {
    let stub = stub().await;
    let mut ui = Term::start(&stub.url, TermOptions::default());
    until("세션 선택창", || ui.screen().contains("세션 선택")).await;
    ui.hang_up();
    let outcome = ui.finished().await;
    assert_eq!((outcome.restart, outcome.session), (false, None));
    assert!(ui.other().contains("\x1b[?1049l"), "대체 화면을 떠난다");
    let mut killed = Term::start(&stub.url, TermOptions::default());
    until("세션 선택창", || killed.screen().contains("세션 선택")).await;
    killed.terminate();
    killed.finished().await;
    assert!(killed.other().ends_with("\x1b[?1049l"), "{:?}", killed.other());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_is_not_running_fails_before_the_screen_is_touched() {
    let mut ui = Term::start("http://127.0.0.1:1", TermOptions::default());
    let message = ui.failed().await;
    assert!(message.starts_with("도슨트 서버에 연결하지 못했어요.\n주소: http://127.0.0.1:1\n"), "{message}");
    assert!(message.ends_with("별도 터미널에서 docent --no-open 으로 서버를 시작하거나 --url 로 서버 주소를 지정하세요."), "{message}");
    assert_eq!(ui.other(), "", "연결하기 전에는 화면을 건드리지 않는다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_without_profiles_or_with_a_bad_session_list_is_refused() {
    let no_profiles = Stub::start(vec![("/api/profiles", "[]".to_string()), ("/api/sessions", "[]".to_string())]).await;
    assert_eq!(Term::start(&no_profiles.url, TermOptions::default()).failed().await, "서버에서 프로필 목록을 받지 못했어요.");
    let bad_sessions = Stub::start(vec![("/api/profiles", r#"[{"id":"default"}]"#.to_string()), ("/api/sessions", r#"{"nope":1}"#.to_string())]).await;
    assert_eq!(Term::start(&bad_sessions.url, TermOptions::default()).failed().await, "서버에서 세션 목록을 받지 못했어요.");
}

/// 가짜 Herdr 실행기가 받은 명령에서 `(종류, 상태)`.
fn reports(ui: &Term) -> Vec<(String, String)> {
    lock(&ui.herdr.0)
        .iter()
        .map(|(_, args)| {
            let state = args.iter().position(|a| a == "--state").and_then(|at| args.get(at + 1)).cloned().unwrap_or_default();
            (args[1].clone(), state)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn herdr_is_told_idle_then_working_while_explaining_then_idle_and_released_at_the_end() {
    let f = Fixture::new().await;
    f.slow(Some("0.3"));
    let herdr_env = vec![("HERDR_ENV", "1".to_string()), ("HERDR_PANE_ID", "pane-9".to_string()), ("HERDR_BIN_PATH", "/fake/herdr".to_string())];
    let mut ui = Term::start(&f.url, TermOptions { env: herdr_env, ..TermOptions::default() });
    until("세션 선택창", || ui.screen().contains("세션 선택")).await;
    ui.key("\r").await;
    until("대화 선택창", || ui.screen().contains("대화 선택")).await;
    ui.key("\r").await;
    ui.send("보고할 질문\r");
    until("작업 중 보고", || reports(&ui).iter().any(|(_, state)| state == "working")).await;
    until("설명 끝", || ui.screen().contains("설명이 끝났어요")).await;
    until("다시 idle", || reports(&ui).last().is_some_and(|(kind, state)| kind == "report-agent" && state == "idle") && reports(&ui).iter().any(|(_, state)| state == "working")).await;
    let seen = reports(&ui);
    assert_eq!(seen.first(), Some(&("report-agent".to_string(), "idle".to_string())), "{seen:?}");
    {
        let calls = lock(&ui.herdr.0);
        let (bin, args) = &calls[0];
        assert_eq!(bin, "/fake/herdr");
        assert_eq!(&args[..8], ["pane", "report-agent", "pane-9", "--source", "vibecoder-docent", "--agent", "docent", "--state"]);
        assert_eq!(args[args.len() - 4..], ["--".to_string(), "docent-tui".to_string(), "--url".to_string(), f.url.clone()], "재개 명령은 `docent-tui --url <주소>`");
    }
    ui.close().await;
    let after = reports(&ui);
    assert_eq!(after.last(), Some(&("release-agent".to_string(), String::new())), "끝에 창의 에이전트 표시를 지운다: {after:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_herdr_nothing_is_reported() {
    let f = Fixture::new().await;
    let mut ui = Term::open(&f.url, Stage::Thread).await;
    ui.send("질문\r");
    until("설명 끝", || ui.screen().contains("설명이 끝났어요")).await;
    ui.close().await;
    assert!(lock(&ui.herdr.0).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_explanation_connection_is_reported_blocked_and_the_rejoin_goes_back_to_working() {
    let f = Fixture::new().await;
    f.slow(Some("0.2"));
    let proxy = CutProxy::start(&f.url).await;
    let env = vec![("HERDR_ENV", "1".to_string()), ("HERDR_PANE_ID", "pane-1".to_string()), ("HERDR_BIN_PATH", "/fake/herdr".to_string())];
    let mut ui = Term::start(&proxy.url, TermOptions { env, ..TermOptions::default() });
    until("세션 선택창", || ui.screen().contains("세션 선택")).await;
    ui.key("\r").await;
    until("대화 선택창", || ui.screen().contains("대화 선택")).await;
    ui.key("\r").await;
    ui.send("끊길 질문\r");
    until("blocked 보고", || reports(&ui).iter().any(|(_, state)| state == "blocked")).await;
    {
        let calls = lock(&ui.herdr.0);
        let blocked = calls.iter().find(|(_, args)| args.iter().any(|a| a == "blocked")).expect("blocked 보고");
        let at = blocked.1.iter().position(|a| a == "--message").expect("끊김 문구");
        assert_eq!(blocked.1[at + 1], "설명 연결이 끊겼어요. Ctrl+R로 다시 연결하세요.");
    }
    ui.send("\u{12}\u{12}");
    until("다시 working", || {
        let seen = reports(&ui);
        match (seen.iter().rposition(|(_, state)| state == "blocked"), seen.iter().rposition(|(_, state)| state == "working")) {
            (Some(blocked), Some(working)) => working > blocked,
            _ => false,
        }
    })
    .await;
    ui.close().await;
    assert_eq!(reports(&ui).last(), Some(&("release-agent".to_string(), String::new())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn while_the_first_server_lookup_is_still_waiting_ctrl_c_ctrl_d_a_signal_and_the_end_of_input_all_leave() {
    // 첫 조회(`/api/sessions`)가 끝나지 않는 서버. 원시 모드는 이미 켜져 있으니 키와 신호가 들어야 한다.
    let stub = Stub::delayed(&JsValue::Array(Vec::new()), std::time::Duration::from_secs(3600)).await;
    for how in ["ctrl-c", "ctrl-d", "terminate", "hang-up"] {
        let mut ui = Term::start(&stub.url, TermOptions::default());
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        match how {
            "ctrl-c" => ui.send("\u{3}"),
            "ctrl-d" => ui.send("\u{4}"),
            "terminate" => ui.terminate(),
            _ => ui.hang_up(),
        }
        let outcome = ui.finished().await;
        assert_eq!((outcome.restart, outcome.session), (false, None), "{how}");
        assert_eq!(ui.other(), "", "{how}: 화면을 열기 전에 나가니 아무것도 쓰지 않는다");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_typed_while_the_first_lookup_is_waiting_is_kept_for_the_screen() {
    let stub = Stub::delayed(&JsValue::Array(Vec::new()), std::time::Duration::from_millis(500)).await;
    let mut ui = Term::start(&stub.url, TermOptions::default());
    ui.send("zq9");
    until("세션 선택창", || ui.screen().contains("세션 선택")).await;
    until("기다리는 동안 친 글", || ui.screen().contains("zq9")).await;
    ui.close().await;
}

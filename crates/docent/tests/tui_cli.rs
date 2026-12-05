//! `docent tui` 와 별칭 `docent-tui` 의 인자 검사, 종료 코드, TTY 아님 문구(0.x `bin/docent-tui.mjs`, 계약 5).
//! 화면 자체는 터미널이 있어야 해서 `docent-tui` 크레이트의 시험이 본다. 여기서는 TTY 없이 확인되는 것만 본다.
use std::process::{Command, Output};

/// 출력 언어는 ko(임시 상태 폴더의 `learning.json` 이 기존 사용자로 정한다. 진짜 홈의 config 나 OS 언어를 읽지 않게).
fn docent(args: &[&str]) -> Output {
    let state = tempfile::tempdir().unwrap();
    std::fs::write(state.path().join("learning.json"), "{}").unwrap();
    Command::new(env!("CARGO_BIN_EXE_docent")).args(args).env("DOCENT_HOME", state.path()).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn help_prints_the_usage_and_exits_zero() {
    let out = docent(&["tui", "--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).starts_with("사용법: docent-tui [--url <주소>] [--session <세션 id>]"), "{}", text(&out.stdout));
}

#[test]
fn an_unknown_argument_is_a_usage_error_with_exit_code_two() {
    let out = docent(&["tui", "--bogus"]);
    assert_eq!(out.status.code(), Some(2));
    let err = text(&out.stderr);
    assert!(err.starts_with("docent-tui: 알 수 없는 인자예요: --bogus\n\n사용법: docent-tui"), "{err}");
}

#[test]
fn control_characters_in_an_unknown_argument_are_not_echoed_to_the_terminal() {
    let out = docent(&["tui", "\u{1b}[2Jx"]);
    assert_eq!(out.status.code(), Some(2));
    let err = text(&out.stderr);
    assert!(err.contains("알 수 없는 인자예요: [2Jx") && !err.contains('\u{1b}'), "{err:?}");
}

#[test]
fn options_without_a_value_are_usage_errors() {
    for (args, message) in [(&["tui", "--url"][..], "--url 뒤에 서버 주소가 필요해요."), (&["tui", "--session"], "--session 뒤에 세션 id 가 필요해요."), (&["tui", "--url", "--session", "x"], "--url 뒤에 서버 주소가 필요해요.")] {
        let out = docent(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(text(&out.stderr).starts_with(&format!("docent-tui: {message}\n")), "{}", text(&out.stderr));
    }
}

#[test]
fn a_bad_server_address_is_a_usage_error_before_anything_else() {
    for url in ["http://127.0.0.1:4747/path", "ftp://127.0.0.1", "http://user@127.0.0.1", "http://127.0.0.1?x=1", "localhost:4747"] {
        let out = docent(&["tui", "--url", url]);
        assert_eq!(out.status.code(), Some(2), "{url}");
        assert!(text(&out.stderr).starts_with("docent-tui: 주소에는 http 또는 https 서버의 원점만 지정하세요."), "{url}: {}", text(&out.stderr));
    }
    let out = docent(&["tui", "--url", "not a url"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).starts_with("docent-tui: Invalid URL\n"), "{}", text(&out.stderr));
}

#[test]
fn without_a_terminal_it_fails_with_exit_code_one_and_never_contacts_the_server() {
    // 닫힌 포트: TTY 검사가 먼저라 연결을 시도하지 않고 TTY 문구로 끝난다.
    let out = docent(&["tui", "--url", "http://127.0.0.1:1", "--session", "claude:a/b.jsonl"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "docent-tui: 대화형 터미널에서 실행해야 해요. 일반 터미널에서 docent-tui 를 실행하세요.\n");
}

#[cfg(unix)]
#[test]
fn the_docent_tui_name_runs_the_same_command() {
    let dir = tempfile::tempdir().unwrap();
    let alias = dir.path().join("docent-tui");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_docent"), &alias).unwrap();
    // 출력 언어는 ko(`docent` 와 같이 기존 사용자 기록으로 정한다).
    std::fs::write(dir.path().join("learning.json"), "{}").unwrap();
    let out = Command::new(&alias).arg("--bogus").env("DOCENT_HOME", dir.path()).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).starts_with("docent-tui: 알 수 없는 인자예요: --bogus"), "{}", text(&out.stderr));
    let help = Command::new(&alias).arg("--help").env("DOCENT_HOME", dir.path()).output().unwrap();
    assert!(text(&help.stdout).starts_with("사용법: docent-tui"));
}

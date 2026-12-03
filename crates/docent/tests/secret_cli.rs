//! `docent secret set`. 실제 키체인은 건드리지 않는다. 디버그 빌드의 시험 도우미 `DOCENT_TEST_SECRET_FILE` 이 저장소 자리에 파일을 둔다.
//! 릴리스 빌드에서는 시험 도우미 env 가 꺼져 있어 실제 키체인을 쓰므로 이 시험은 디버그 빌드에서만 돈다.
#![cfg(debug_assertions)]
mod e_common;

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Output, Stdio};

use e_common::{Sandbox, free_port, text};

const VALUE: &str = "sk-never-print-this-value";

/// 표준 입력에 `input` 을 넣고 `docent secret ...` 를 돌린다. 저장소 파일 경로를 함께 돌려준다.
fn secret(sb: &Sandbox, args: &[&str], input: &str, keyring_off: bool) -> (Output, PathBuf) {
    let store = sb.dir.path().join("store.txt");
    let mut cmd = sb.docent("linux", free_port(), args);
    cmd.env("DOCENT_TEST_SECRET_FILE", &store).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if !keyring_off {
        cmd.env_remove("DOCENT_NO_KEYRING");
    }
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    (child.wait_with_output().unwrap(), store)
}

fn assert_silent(out: &Output) {
    assert!(!text(&out.stdout).contains(VALUE) && !text(&out.stderr).contains(VALUE), "the value was printed");
}

#[test]
fn a_value_in_argv_is_refused_and_never_echoed_or_stored() {
    let sb = Sandbox::new();
    let (out, store) = secret(&sb, &["secret", "set", "jev", VALUE], "", false);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("값을 인자로 줄 수 없어요"), "{}", text(&out.stderr));
    assert_silent(&out);
    assert!(!store.exists());
    // 이름 자리에 값을 붙여 넣은 경우도 되돌려 쓰지 않는다.
    let (out, store) = secret(&sb, &["secret", "set", VALUE], "", false);
    assert_eq!(out.status.code(), Some(2));
    assert_silent(&out);
    assert!(!store.exists());
}

#[test]
fn a_value_from_stdin_is_stored_under_the_servers_name_without_being_shown() {
    let sb = Sandbox::new();
    let (out, store) = secret(&sb, &["secret", "set", "jev"], &format!("{VALUE}\n"), false);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_silent(&out);
    assert_eq!(fs::read_to_string(&store).unwrap(), format!("TYPESAFE_API_KEY={VALUE}\n"), "newline trimmed, saved under the env name the server reads");
    assert!(text(&out.stdout).contains("저장했어요 (Jev 키)"), "{}", text(&out.stdout));

    let (out, store) = secret(&sb, &["secret", "set", "telegram"], "123:abc\r\n", false);
    assert!(out.status.success());
    assert_eq!(fs::read_to_string(&store).unwrap(), format!("TYPESAFE_API_KEY={VALUE}\nDOCENT_TELEGRAM_TOKEN=123:abc\n"), "second name added, first kept");

    let (out, store) = secret(&sb, &["secret", "set", "TYPESAFE_API_KEY"], "replacement\n", false);
    assert!(out.status.success());
    assert_eq!(fs::read_to_string(&store).unwrap(), "DOCENT_TELEGRAM_TOKEN=123:abc\nTYPESAFE_API_KEY=replacement\n", "same name replaced");
}

#[test]
fn bad_input_is_rejected_without_touching_the_store() {
    let sb = Sandbox::new();
    for (args, input) in [(&["secret", "set", "jev"][..], ""), (&["secret", "set", "jev"], "  \n"), (&["secret", "set", "jev"], "line1\nline2\n"), (&["secret", "set"], VALUE), (&["secret", "set", "nope"], VALUE), (&["secret", "get", "jev"], ""), (&["secret"], "")] {
        let (out, store) = secret(&sb, args, input, false);
        assert!(!out.status.success(), "{args:?} {input:?}");
        assert_silent(&out);
        assert!(!store.exists(), "{args:?}");
    }
}

#[test]
fn the_store_is_not_written_when_the_keyring_is_switched_off() {
    let sb = Sandbox::new();
    let (out, store) = secret(&sb, &["secret", "set", "jev"], VALUE, true);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("DOCENT_NO_KEYRING=1"), "{}", text(&out.stderr));
    assert_silent(&out);
    assert!(!store.exists());
}

#[test]
fn a_value_pasted_where_a_subcommand_goes_is_not_echoed() {
    let sb = Sandbox::new();
    let (out, store) = secret(&sb, &["secret", VALUE], "", false);
    assert_eq!(out.status.code(), Some(2));
    assert_silent(&out);
    assert!(!store.exists());
}

/// 숨김 입력 중 Ctrl+C(SIGINT)를 받아도 터미널 에코가 꺼진 채 남지 않는다. 가짜 터미널(pty)에서 본다.
#[cfg(unix)]
#[test]
fn interrupting_hidden_input_restores_terminal_echo() {
    use std::io::Read;
    use std::os::fd::{FromRawFd, OwnedFd};
    let sb = Sandbox::new();
    let (mut master, mut slave) = (0, 0);
    // SAFETY: openpty 는 두 fd 를 채운다.
    assert_eq!(unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) }, 0);
    // SAFETY: 위에서 얻은 fd 의 소유권을 한 번씩만 넘긴다.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    let echo = |fd: &OwnedFd| {
        use std::os::fd::AsRawFd;
        // SAFETY: termios 는 tcgetattr 가 채운다.
        let mut attrs: libc::termios = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::tcgetattr(fd.as_raw_fd(), &mut attrs) }, 0);
        attrs.c_lflag & libc::ECHO != 0
    };
    assert!(echo(&slave), "a fresh pty echoes");
    let store = sb.dir.path().join("store.txt");
    let mut cmd = sb.docent("linux", free_port(), &["secret", "set", "jev"]);
    cmd.env("DOCENT_TEST_SECRET_FILE", &store).env_remove("DOCENT_NO_KEYRING").stdin(Stdio::from(slave.try_clone().unwrap())).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    // 입력 안내가 나오면 에코는 이미 꺼졌고 시그널 처리기는 걸려 있다.
    let mut stderr = child.stderr.take().unwrap();
    let mut prompt = [0u8; 256];
    let n = stderr.read(&mut prompt).unwrap();
    assert!(String::from_utf8_lossy(&prompt[..n]).contains("입력"), "{}", String::from_utf8_lossy(&prompt[..n]));
    assert!(!echo(&slave), "echo is off while waiting for the value");
    // SAFETY: 자식 프로세스에 SIGINT 를 보낸다.
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    let status = child.wait().unwrap();
    assert!(!status.success());
    assert!(echo(&slave), "echo restored after Ctrl+C");
    assert!(!store.exists());
    drop(master);
}

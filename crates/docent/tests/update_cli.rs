//! `docent update` 를 가짜 GitHub(`DOCENT_UPDATE_API`)로 돌린다. 실제 GitHub 도, 실제 설치 경로도 건드리지 않는다.
//! 이 시험 실행 파일은 cargo 빌드 폴더 안이라 설치 불가이고, 그래서 `--check` 와 거절만 본다(실제 교체는 docent-server 의 update 시험이 임시 폴더에서 본다).
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Output};

use docent_server::update::{NOT_INSTALLABLE_REASON, binary_asset_name, target_triple};

const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// 어떤 요청에도 릴리스 `tag` 하나를 답하는 가짜 서버. 주소를 돌려준다.
fn fake_github(tag: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let name = binary_asset_name(tag.trim_start_matches('v'), target_triple().unwrap_or("none"));
    let body = format!(
        r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"published_at":"2026-10-18T00:00:00Z","assets":[{{"name":"{name}","digest":"sha256:{}","browser_download_url":"{base}/asset"}}]}}"#,
        "a".repeat(64)
    );
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.read(&mut [0u8; 4096]);
            let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    base
}

fn docent(args: &[&str], api: &str) -> Output {
    let home = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_docent"))
        .args(args)
        .env("DOCENT_UPDATE_API", format!("{api}/latest"))
        .env("DOCENT_HOME", home.path())
        .env("DOCENT_NO_KEYRING", "1")
        .env_remove("DOCENT_ALLOW_TARGET_UPDATE")
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn check_reports_a_newer_release_without_installing() {
    let out = docent(&["update", "--check", "--port", "1"], &fake_github("v99.0.0"));
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!("docent: 새 버전이 있어요 v{CURRENT} → v99.0.0")), "{}", text(&out.stdout));
}

#[test]
fn the_same_version_is_up_to_date() {
    let out = docent(&["update", "--port", "1"], &fake_github(&format!("v{CURRENT}")));
    assert!(out.status.success());
    assert_eq!(text(&out.stdout).trim(), format!("docent: 최신 버전이에요 (v{CURRENT})"));
}

#[test]
fn a_binary_that_cannot_replace_itself_refuses_with_the_one_reason() {
    let out = docent(&["update", "--port", "1"], &fake_github("v99.0.0"));
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains(NOT_INSTALLABLE_REASON), "{}", text(&out.stderr));
}

#[test]
fn unknown_options_and_bad_ports_exit_2() {
    let api = fake_github("v99.0.0");
    assert_eq!(docent(&["update", "--bogus"], &api).status.code(), Some(2));
    let out = docent(&["update", "--port", "70000"], &api);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("포트는 1에서 65535 사이 정수여야 해요."));
}

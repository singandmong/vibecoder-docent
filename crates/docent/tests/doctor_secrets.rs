//! `docent doctor` 가 서버의 `/api/health` 에서 Jev 상태와 비밀 저장소 읽기 실패 이유를 읽어 보여 준다(값은 없다). 가짜 서버만 쓴다.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;

mod e_common;

/// 어떤 요청에도 `health_body` 를 답하는 가짜 서버에 `docent doctor --json` 을 돌린다. 공백을 모두 뗀 stdout.
fn doctor(health_body: &'static str) -> String {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("config.json"), r#"{"language":"ko"}"#).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0u8; 2048]);
            let _ = stream.write_all(format!("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{health_body}").as_bytes());
        }
    });
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_docent"));
    cmd.args(["doctor", "--json", "--port", &port.to_string()])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("OMP_BIN", e_common::omp_stub())
        .env("CLAUDE_BIN", "")
        .env("CODEX_BIN", "")
        .env("DOCENT_NO_KEYRING", "1")
        .env("DOCENT_HOME", home.path());
    e_common::keep_system_env(&mut cmd);
    let out = cmd.output().unwrap();
    String::from_utf8_lossy(&out.stdout).split_whitespace().collect()
}

#[test]
fn doctor_reports_the_servers_jev_state_and_why_the_secret_store_could_not_be_read() {
    let json = doctor(r#"{"app":"vibecoder-docent","version":"1.0.0","pid":1,"jev":false,"secretStore":{"jev":"저장소가 잠겨 있어요","telegram":null}}"#);
    assert!(json.contains(r#""jev":{"configured":false,"server":false}"#), "{json}");
    assert!(json.contains(r#""secretStore":{"reason":"Jev키:저장소가잠겨있어요"}"#), "{json}");
    assert!(json.contains("docentsecretsetjev|telegram"), "next step: {json}");
}

#[test]
fn doctor_says_nothing_about_the_store_when_the_server_read_it_fine() {
    let json = doctor(r#"{"app":"vibecoder-docent","version":"1.0.0","pid":1,"jev":true,"secretStore":{"jev":null,"telegram":null}}"#);
    assert!(json.contains(r#""jev":{"configured":true,"server":true}"#) && json.contains(r#""secretStore":null"#), "{json}");
}

#[test]
fn a_0x_server_without_the_new_keys_leaves_the_jev_state_unknown() {
    let json = doctor(r#"{"app":"vibecoder-docent","version":"0.38.4","pid":1}"#);
    assert!(json.contains(r#""jev":{"configured":false,"server":null}"#) && json.contains(r#""secretStore":null"#), "{json}");
}

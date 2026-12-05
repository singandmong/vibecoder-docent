//! `docent mobile [--port N] [--enable]` 와 별칭 `docent-mobile` (0.x `bin/docent-mobile.mjs`, 계약 5).
//! 가짜 Tailscale 실행 파일(`TAILSCALE_BIN`)과 가짜 health 서버만 쓴다. 실제 Tailscale, 443 포트, 휴대폰, 실제 서버는 건드리지 않는다.
#![cfg(unix)]
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const DNS: &str = "mini.tail1234.ts.net";

/// 가짜 tailscale: 부른 명령을 `calls.log` 에 남기고 `status.json` 과 `serve.json` 을 그대로 낸다.
/// `serve --bg --https=443 <target>` 을 받으면 `serve.json` 을 `after.json` 으로 바꾼다(공유가 켜진 서버 상태).
const TAILSCALE: &str = r##"#!/bin/sh
dir=$(dirname "$0")
echo "$*" >> "$dir/calls.log"
case "$1" in
  status) cat "$dir/status.json" ;;
  serve)
    if [ "$2" = "--bg" ]; then
      [ -f "$dir/after.json" ] && cp "$dir/after.json" "$dir/serve.json"
      exit 0
    fi
    cat "$dir/serve.json" ;;
  *) echo "알 수 없는 명령" >&2; exit 1 ;;
esac
"##;

struct Sandbox {
    dir: tempfile::TempDir,
    port: u16,
    app: std::sync::Arc<std::sync::Mutex<String>>,
    listener: std::sync::Mutex<Option<TcpListener>>,
}

fn serve_json(proxy: Option<&str>) -> String {
    let handler = proxy.map_or_else(String::new, |proxy| format!(r#""/":{{"Proxy":"{proxy}"}}"#));
    format!(r#"{{"AllowFunnel":{{}},"TCP":{{}},"Web":{{"{DNS}:443":{{"Handlers":{{{handler}}}}}}}}}"#)
}

impl Sandbox {
    fn new() -> Self {
        Self::with_serve(&serve_json(None))
    }

    fn with_serve(serve: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("tailscale");
        std::fs::write(&script, TAILSCALE).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.path().join("status.json"), format!(r#"{{"BackendState":"Running","Self":{{"DNSName":"{DNS}."}}}}"#)).unwrap();
        std::fs::write(dir.path().join("serve.json"), serve).unwrap();
        std::fs::write(dir.path().join("calls.log"), "").unwrap();
        // 출력 언어를 ko 로 정해 둔다(기존 사용자 기록). 시험이 config.json 을 갈아 끼워도 OS 언어를 읽지 않는다.
        std::fs::create_dir_all(dir.path().join("state")).unwrap();
        std::fs::write(dir.path().join("state/learning.json"), "{}").unwrap();
        // 포트를 잡아 두어 다른 시험의 가짜 서버와 겹치지 않게 한다.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        Self { dir, port, app: std::sync::Arc::new(std::sync::Mutex::new("vibecoder-docent".to_string())), listener: std::sync::Mutex::new(Some(listener)) }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("calls.log")).unwrap_or_default().lines().map(String::from).collect()
    }

    /// 가짜 health 서버. `app` 이 다르면 다른 프로그램으로 본다. 두 번째부터는 답만 바꾼다.
    fn health(&self, app: &str) {
        *self.app.lock().unwrap() = app.to_string();
        let Some(listener) = self.listener.lock().unwrap().take() else { return };
        let app = self.app.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let body = format!(r#"{{"app":"{}"}}"#, *app.lock().unwrap());
                let reply = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = stream.write_all(reply.as_bytes());
            }
        });
    }

    fn mobile(&self, args: &[&str]) -> Output {
        self.mobile_with(args, &[])
    }

    fn mobile_with(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_docent"))
            .arg("mobile")
            .args(args)
            .env("TAILSCALE_BIN", self.dir.path().join("tailscale"))
            .env("DOCENT_HOME", self.dir.path().join("state"))
            .env("DOCENT_NO_KEYRING", "1")
            .env_remove("DOCENT_PORT")
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn port_arg(port: u16) -> String {
    port.to_string()
}

#[test]
fn help_prints_the_usage_and_exits_zero() {
    let out = Command::new(env!("CARGO_BIN_EXE_docent")).args(["mobile", "--help"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).starts_with("사용법: docent-mobile [--port 4747] [--enable]"));
}

#[test]
fn an_unknown_option_is_an_error_with_exit_code_one() {
    let sandbox = Sandbox::new();
    let out = sandbox.mobile(&["--bogus"]);
    assert_eq!(out.status.code(), Some(1));
    let err = text(&out.stderr);
    assert!(err.starts_with("docent-mobile: 알 수 없는 옵션: --bogus\n사용법: docent-mobile"), "{err}");
}

#[test]
fn a_port_outside_the_range_is_refused_with_exit_code_one() {
    let sandbox = Sandbox::new();
    for port in ["0", "65536", "abc"] {
        let out = sandbox.mobile(&["--port", port]);
        assert_eq!(out.status.code(), Some(1), "{port}");
        assert_eq!(text(&out.stderr), "docent-mobile: 포트는 1에서 65535 사이 정수여야 해요.\n", "{port}");
    }
}

#[test]
fn without_a_running_docent_it_asks_for_one_first() {
    let sandbox = Sandbox::new();
    let out = sandbox.mobile(&["--port", &port_arg(sandbox.port)]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), format!("docent-mobile: 먼저 docent --no-open --port {} 명령으로 도슨트를 켜세요.\n", sandbox.port));
    assert!(sandbox.calls().is_empty(), "서버를 확인하기 전에는 tailscale 을 부르지 않는다");
}

#[test]
fn another_program_on_the_port_is_not_taken_for_docent() {
    let sandbox = Sandbox::new();
    sandbox.health("다른 앱");
    assert_eq!(sandbox.mobile(&["--port", &port_arg(sandbox.port)]).status.code(), Some(1));
    assert!(sandbox.calls().is_empty());
}

#[test]
fn a_share_that_is_off_only_prints_how_to_turn_it_on_and_exits_zero() {
    let sandbox = Sandbox::new();
    sandbox.health("vibecoder-docent");
    let out = sandbox.mobile(&["--port", &port_arg(sandbox.port)]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(text(&out.stdout), format!("HTTPS 공유가 아직 꺼져 있어요. 켜려면 docent-mobile --port {} --enable을 실행하세요.\n", sandbox.port));
    assert!(!sandbox.calls().iter().any(|call| call.starts_with("serve --bg")), "켜지 않았으면 serve 를 부르지 않는다");
}

#[test]
fn enable_turns_the_share_on_verifies_it_and_prints_the_phone_address() {
    let sandbox = Sandbox::new();
    sandbox.health("vibecoder-docent");
    let target = format!("http://127.0.0.1:{}", sandbox.port);
    sandbox.write("after.json", &serve_json(Some(&target)));
    let out = sandbox.mobile(&["--port", &port_arg(sandbox.port), "--enable"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(sandbox.calls().contains(&format!("serve --bg --https=443 {target}")), "{:?}", sandbox.calls());
    let stdout = text(&out.stdout);
    assert!(stdout.starts_with("Tailscale 사설 HTTPS 공유를 켰어요.\n"), "{stdout}");
    assert!(stdout.contains(&format!("휴대폰에서 열 주소: https://{DNS}/")), "{stdout}");
}

#[test]
fn an_existing_share_to_this_docent_needs_no_change() {
    let sandbox = Sandbox::new();
    sandbox.health("vibecoder-docent");
    let target = format!("http://127.0.0.1:{}/", sandbox.port);
    sandbox.write("serve.json", &serve_json(Some(&target)));
    let out = sandbox.mobile(&["--port", &port_arg(sandbox.port), "--enable"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).contains(&format!("휴대폰에서 열 주소: https://{DNS}/")));
    assert!(!sandbox.calls().iter().any(|call| call.starts_with("serve --bg")));
}

#[test]
fn a_public_funnel_is_refused() {
    let sandbox = Sandbox::new();
    sandbox.health("vibecoder-docent");
    sandbox.write("serve.json", &format!(r#"{{"AllowFunnel":{{"{DNS}:443":true}},"Web":{{}}}}"#));
    let out = sandbox.mobile(&["--port", &port_arg(sandbox.port), "--enable"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "docent-mobile: 공개 Funnel이 켜져 있어요. 공개 노출을 먼저 해제해야 도슨트를 공유할 수 있어요.\n");
    assert!(!sandbox.calls().iter().any(|call| call.starts_with("serve --bg")));
}

#[test]
fn another_service_on_the_same_address_or_port_443_is_refused() {
    let sandbox = Sandbox::new();
    sandbox.health("vibecoder-docent");
    sandbox.write("serve.json", &serve_json(Some("http://127.0.0.1:9999")));
    let out = sandbox.mobile(&["--port", &port_arg(sandbox.port), "--enable"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "docent-mobile: 이 HTTPS 주소는 다른 서비스가 사용 중이에요. 기존 설정을 덮어쓰지 않았어요.\n");
    sandbox.write("serve.json", r#"{"AllowFunnel":{},"TCP":{"443":{"HTTPS":true}},"Web":{}}"#);
    let out = sandbox.mobile(&["--port", &port_arg(sandbox.port), "--enable"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "docent-mobile: 443 포트에 기존 공유 설정이 있어요. 기존 설정을 덮어쓰지 않았어요.\n");
    assert!(!sandbox.calls().iter().any(|call| call.starts_with("serve --bg")));
}

#[test]
fn tailscale_that_is_not_logged_in_or_has_no_magic_dns_is_refused() {
    let sandbox = Sandbox::new();
    sandbox.health("vibecoder-docent");
    sandbox.write("status.json", r#"{"BackendState":"Stopped","Self":{"DNSName":"mini.tail1234.ts.net."}}"#);
    let out = sandbox.mobile(&["--port", &port_arg(sandbox.port)]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "docent-mobile: Tailscale에 로그인하고 MagicDNS를 켠 뒤 다시 실행하세요.\n");
    sandbox.write("status.json", r#"{"BackendState":"Running","Self":{}}"#);
    assert_eq!(sandbox.mobile(&["--port", &port_arg(sandbox.port)]).status.code(), Some(1));
}

#[test]
fn a_missing_tailscale_binary_is_explained() {
    let sandbox = Sandbox::new();
    sandbox.health("vibecoder-docent");
    let out = Command::new(env!("CARGO_BIN_EXE_docent"))
        .args(["mobile", "--port", &port_arg(sandbox.port)])
        .env("TAILSCALE_BIN", sandbox.path().join("없는-tailscale"))
        .env("DOCENT_HOME", sandbox.path().join("state"))
        .env_remove("DOCENT_PORT")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "docent-mobile: Tailscale 명령을 찾지 못했어요. Tailscale CLI를 설치하거나 TAILSCALE_BIN을 지정하세요.\n");
}

#[cfg(unix)]
#[test]
fn the_docent_mobile_name_runs_the_same_command() {
    let dir = tempfile::tempdir().unwrap();
    let alias: PathBuf = dir.path().join("docent-mobile");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_docent"), &alias).unwrap();
    let out = Command::new(&alias).arg("--help").output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).starts_with("사용법: docent-mobile"));
}

/// 파이프 버퍼(보통 64KB)보다 큰 출력도 자식이 쓰는 동안 읽어, 20초 시간 제한까지 가지 않는다.
#[test]
fn a_tailscale_status_bigger_than_the_pipe_buffer_is_read_while_the_command_runs() {
    let sandbox = Sandbox::new();
    sandbox.health("vibecoder-docent");
    let pad = "x".repeat(125 * 1024);
    sandbox.write("status.json", &format!(r#"{{"BackendState":"Running","Self":{{"DNSName":"{DNS}."}},"Pad":"{pad}"}}"#));
    let started = std::time::Instant::now();
    let out = sandbox.mobile(&["--port", &port_arg(sandbox.port)]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
    assert!(text(&out.stdout).starts_with("HTTPS 공유가 아직 꺼져 있어요."));
}

/// `--port` 가 없으면 `DOCENT_PORT`, 그다음 config.json 의 port, 마지막에 4747 이다(0.x `Number(env ?? config.port ?? 4747)`).
#[test]
fn without_a_port_flag_the_environment_beats_config_json() {
    let sandbox = Sandbox::new();
    sandbox.health("vibecoder-docent");
    let live = port_arg(sandbox.port);
    let off = format!("HTTPS 공유가 아직 꺼져 있어요. 켜려면 docent-mobile --port {live} --enable을 실행하세요.\n");
    // config.json 의 port 만 있을 때(4747 이 아니라 이 포트를 본다)
    std::fs::create_dir_all(sandbox.path().join("state")).unwrap();
    sandbox.write("state/config.json", &format!(r#"{{"port":{live}}}"#));
    let out = sandbox.mobile_with(&[], &[]);
    assert_eq!((out.status.code(), text(&out.stdout)), (Some(0), off.clone()), "{}", text(&out.stderr));
    // 환경변수가 config.json 보다 앞선다(config 의 포트는 아무도 듣지 않는 값)
    sandbox.write("state/config.json", r#"{"port":1}"#);
    let out = sandbox.mobile_with(&[], &[("DOCENT_PORT", &live)]);
    assert_eq!((out.status.code(), text(&out.stdout)), (Some(0), off), "{}", text(&out.stderr));
    // 반대로 환경변수가 죽은 포트면 config.json 이 살아 있어도 그 포트를 본다
    sandbox.write("state/config.json", &format!(r#"{{"port":{live}}}"#));
    let out = sandbox.mobile_with(&[], &[("DOCENT_PORT", "1")]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "docent-mobile: 먼저 docent --no-open --port 1 명령으로 도슨트를 켜세요.\n");
}

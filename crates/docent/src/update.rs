//! `docent update [--check] [--port N]`(`bin/docent.mjs` 의 update 부분, ADR 0072). GitHub 릴리스의 새 버전을 확인하고 설치한다.
//! 켜 둔 서버가 있으면 그 서버가 직접 설치하고 자기 옵션 그대로 다시 켜진다(`POST /api/update`). 없으면 이 실행 파일을 직접 바꾼다.
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant};

use docent_core::js::{self, JsValue};
use docent_server::secret;
use docent_server::settings::process_env;
use docent_server::update::{self, NOT_INSTALLABLE_REASON};

use crate::cli::parse_options;
use crate::doctor::secret_state;
use crate::server_process::{get_json, port_from, server_at};

const USAGE: &str = "usage: docent update [--check] [--port N]";
const CURRENT: &str = docent_core::VERSION;
/// 서비스 관리자(launchd)가 다시 켜는 서버는 Time Machine 백업 같은 디스크 부하 중에 몇 분 걸릴 수 있다.
const RESTART_WAIT: Duration = Duration::from_secs(300);

/// 업데이트로 코드 해시가 바뀌면 macOS 키체인이 허용을 다시 묻는다. 새 서버가 비밀을 갖게 됐는지, 못 읽었다면 왜인지 알린다(읽기 마감 뒤까지 기다림).
fn report_secrets(port: u16) {
    if !secret::store_allowed(&process_env) {
        return;
    }
    let deadline = Instant::now() + secret::DEADLINE + Duration::from_secs(1);
    let mut state = secret_state(port);
    while state.0 != Some(true) && state.1.is_none() && Instant::now() < deadline {
        sleep(Duration::from_secs(1));
        state = secret_state(port);
    }
    match state {
        (_, Some(reason)) => println!("docent: 새 서버가 비밀 저장소를 읽지 못했어요 ({reason}).\n  그 키 없이 돌고 있어요. 키체인 허용 창이 떠 있으면 허용한 뒤 docent stop, docent start 로 다시 켜세요."),
        (Some(true), None) => println!("docent: 새 서버가 Jev 키를 갖고 켜졌어요."),
        (Some(false), None) => println!("docent: 새 서버에 Jev 키가 없어요. 저장소에 키가 없거나 환경변수가 없는 거예요(읽기 실패는 없어요). 저장하려면 docent secret set jev."),
        (None, None) => println!("docent: 새 서버가 비밀 저장소 상태를 알려 주지 않아요. docent doctor 로 확인하세요."),
    }
}

/// 켜 둔 서버에 설치를 맡긴다(`POST /api/update {"apply":true}`). 본문은 (상태, JSON). 연결하지 못하거나 답이 JSON 이 아니면 None.
fn post_apply(port: u16) -> Option<(u16, JsValue)> {
    let body = r#"{"apply":true}"#;
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(3)).ok()?;
    // `.app` 안의 서버(행 1)는 DMG 를 받고(최대 15분) 마운트·서명 확인까지 마친 뒤 답하므로 그보다 1분 더 기다린다.
    stream.set_read_timeout(Some(docent_server::app_update::DMG_TIMEOUT + Duration::from_secs(60))).ok()?;
    let request = format!("POST /api/update HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.lines().next()?.split(' ').nth(1)?.parse().ok()?;
    Some((status, js::parse(body).unwrap_or(JsValue::Null)))
}

fn server_version(port: u16) -> Option<String> {
    get_json(port, "/api/health", Duration::from_secs(1))?.get("version").as_str().map(|v| v.to_utf8_lossy())
}

/// 켜 둔 서버가 설치하고 다시 켜지기를 기다린다.
fn update_running_server(port: u16) -> Result<(), String> {
    let (status, result) = post_apply(port).ok_or("서버가 업데이트하지 못했어요 (응답 없음).")?;
    if !(200..300).contains(&status) {
        let error = result.get("error").as_str().map(|e| e.to_utf8_lossy());
        return Err(error.unwrap_or_else(|| format!("서버가 업데이트하지 못했어요 (HTTP {status}).")));
    }
    if !result.get("updated").truthy() {
        println!("docent: 이미 최신 버전이에요 (v{CURRENT})");
        return Ok(());
    }
    let to = result.get("to").as_str().map(|v| v.to_utf8_lossy()).unwrap_or_default();
    print!("docent: 설치했어요. 서버가 다시 켜지기를 기다려요");
    let _ = std::io::stdout().flush();
    let deadline = Instant::now() + RESTART_WAIT;
    let mut now = None;
    while Instant::now() < deadline {
        sleep(Duration::from_secs(1));
        print!(".");
        let _ = std::io::stdout().flush();
        now = server_version(port);
        if now.as_deref() == Some(to.as_str()) {
            break;
        }
    }
    println!();
    if now.as_deref() != Some(to.as_str()) {
        return Err(if result.get("restart").as_str().is_some_and(|r| r.to_utf8_lossy() == "supervisor") {
            "설치는 끝났고 서비스가 새 서버를 켜는 중이에요. 5분 넘게 걸리고 있어요. 잠시 뒤 docent doctor 로 확인하세요."
        } else {
            "설치는 끝났지만 새 서버가 5분 안에 켜지지 않았어요. docent start 로 켜세요."
        }
        .to_string());
    }
    println!("docent: v{to} 서버가 켜졌어요. 열려 있는 터미널은 /재시작, 웹은 새로고침하세요.");
    report_secrets(port);
    Ok(())
}

fn check_and_install(port: u16, check_only: bool) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("비동기 실행기를 만들지 못했어요 ({e})"))?;
    let info = runtime.block_on(update::check_latest(env!("CARGO_PKG_VERSION"), true)).map_err(|e| e.message)?;
    if !info.available {
        println!("docent: 최신 버전이에요 (v{CURRENT})");
        return Ok(());
    }
    println!("docent: 새 버전이 있어요 v{CURRENT} → v{}", info.latest);
    if check_only {
        return Ok(());
    }
    let file = info.file.as_ref().filter(|_| info.installable).ok_or_else(|| info.reason.unwrap_or("릴리스에 설치 파일이 없어요.").to_string())?;
    if server_at(port).is_some() {
        return update_running_server(port);
    }
    let exe = update::installable_exe().ok_or(NOT_INSTALLABLE_REASON)?;
    runtime.block_on(update::install_release(&file.url, &file.sha256, &exe, update::test_mode(), update::host_format())).map_err(|e| e.message)?;
    println!("docent: v{} 를 설치했어요. 켜 둔 서버가 없어 다시 켤 것은 없어요.", info.latest);
    Ok(())
}

pub fn run(args: &[String]) -> ExitCode {
    let parsed = match parse_options("update", USAGE, args, &["--port"], &["--check"]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let port = match port_from(parsed.value("--port"), true) {
        Ok(port) => port,
        Err(message) => {
            eprintln!("docent update: {message}");
            return ExitCode::from(2);
        }
    };
    match check_and_install(port, parsed.has("--check")) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("docent update: {message}");
            ExitCode::FAILURE
        }
    }
}

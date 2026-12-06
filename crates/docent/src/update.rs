//! `docent update [--check] [--port N]`(`bin/docent.mjs` 의 update 부분, ADR 0072). GitHub 릴리스의 새 버전을 확인하고 설치한다.
//! 켜 둔 서버가 있으면 그 서버가 직접 설치하고 자기 옵션 그대로 다시 켜진다(`POST /api/update`). 없으면 이 실행 파일을 직접 바꾼다.
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant};

use docent_core::i18n::{t, t_with};
use docent_core::js::{self, JsValue};
use docent_server::secret;
use docent_server::settings::process_env;
use docent_server::update;

use crate::cli::{lang, parse_options};
use crate::doctor::secret_state;
use crate::server_process::{get_json, port_from, server_at};

const CURRENT: &str = docent_core::RELEASE;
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
        (_, Some(reason)) => println!("docent: {}", t_with(lang(), "cli.update.secret_failed", &[("reason", &reason)])),
        (Some(true), None) => println!("docent: {}", t(lang(), "cli.update.jev_on")),
        (Some(false), None) => println!("docent: {}", t(lang(), "cli.update.jev_off")),
        (None, None) => println!("docent: {}", t(lang(), "cli.update.secret_unknown")),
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

/// 서버가 지금 답하는 버전. 전체 버전(`release`, 시험판 꼬리 포함)이 있으면 그것을, 없는(옛) 서버는 `version` 을 쓴다.
fn server_version(port: u16) -> Option<String> {
    let health = get_json(port, "/api/health", Duration::from_secs(1))?;
    health.get("release").as_str().or_else(|| health.get("version").as_str()).map(|v| v.to_utf8_lossy())
}

/// 켜 둔 서버가 설치하고 다시 켜지기를 기다린다.
fn update_running_server(port: u16) -> Result<(), String> {
    let (status, result) = post_apply(port).ok_or(t(lang(), "cli.update.no_answer"))?;
    if !(200..300).contains(&status) {
        let error = result.get("error").as_str().map(|e| e.to_utf8_lossy());
        return Err(error.unwrap_or_else(|| t_with(lang(), "cli.update.http_failed", &[("status", &status.to_string())])));
    }
    if !result.get("updated").truthy() {
        println!("docent: {}", t_with(lang(), "cli.update.up_to_date", &[("version", CURRENT)]));
        return Ok(());
    }
    let to = result.get("to").as_str().map(|v| v.to_utf8_lossy()).unwrap_or_default();
    print!("docent: {}", t(lang(), "cli.update.waiting"));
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
        return Err(t(lang(), if result.get("restart").as_str().is_some_and(|r| r.to_utf8_lossy() == "supervisor") { "cli.update.service_slow" } else { "cli.update.not_restarted" }).to_string());
    }
    println!("docent: {}", t_with(lang(), "cli.update.restarted", &[("version", &to)]));
    report_secrets(port);
    Ok(())
}

fn check_and_install(port: u16, check_only: bool) -> Result<(), String> {
    let lang = lang();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| t_with(lang, "cli.runtime_failed", &[("error", &e.to_string())]))?;
    let info = runtime.block_on(update::check_latest(CURRENT, true, lang)).map_err(|e| e.message)?;
    if !info.available {
        println!("docent: {}", t_with(lang, "cli.update.latest", &[("version", CURRENT)]));
        return Ok(());
    }
    println!("docent: {}", t_with(lang, "cli.update.available", &[("current", CURRENT), ("latest", &info.latest)]));
    if check_only {
        return Ok(());
    }
    let file = info.file.as_ref().filter(|_| info.installable).ok_or_else(|| t(lang, info.reason_key.unwrap_or("server.update.no_asset")).to_string())?;
    if server_at(port).is_some() {
        return update_running_server(port);
    }
    let exe = update::installable_exe().ok_or(t(lang, "server.update.not_installable"))?;
    runtime.block_on(update::install_release(&file.url, &file.sha256, &exe, update::test_mode(), update::host_format(), lang)).map_err(|e| e.message)?;
    println!("docent: {}", t_with(lang, "cli.update.installed", &[("version", &info.latest)]));
    Ok(())
}

pub fn run(args: &[String]) -> ExitCode {
    let parsed = match parse_options("update", t(lang(), "cli.update.usage"), args, &["--port"], &["--check"]) {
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

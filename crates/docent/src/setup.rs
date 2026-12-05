//! `docent setup [--yes] [--service] [--open]`(계획 §7, ADR 0089 4절). 첫 설정: omp 확인, 포트, omp 연동 설치, 서비스 등록, 키 안내, 브라우저 열기.
//! 대화형은 하나씩 묻는다(Enter 는 예). `--yes` 는 묻지 않고 omp 연동만 설치한다. 서비스 등록과 브라우저 열기는 `--service`, `--open` 을 줄 때만 한다(에이전트 설치용).
//! 비밀값은 여기서 받지 않는다. 안내만 하고 `docent secret set` 이 저장한다.
use std::io::{self, Write};
use std::process::ExitCode;
use std::time::Duration;

use docent_core::i18n::{t, t_with};
use docent_server::settings::{os_home, process_env};

use crate::cli::{lang, omp_missing, parse_options};
use crate::install_omp;
use crate::server_process::{port_from, server_at, start_server, wait_started};
use crate::service;

const USAGE: &str = "usage: docent setup [--yes] [--service] [--open]";

/// Enter 나 입력 끝은 예.
fn ask(question: &str) -> bool {
    print!("{question} [Y/n] ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    !matches!(line.trim().to_lowercase().as_str(), "n" | "no" | "아니" | "아니오" | "ㄴ")
}

pub fn run(args: &[String]) -> ExitCode {
    let parsed = match parse_options("setup", USAGE, args, &[], &["--yes", "--service", "--open"]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let yes = parsed.has("--yes");
    // 항목마다: 플래그가 있으면 한다. 플래그가 없으면 `--yes` 는 기본값(omp 연동만 예)으로, 대화형은 묻는다.
    let want = |flag: Option<&str>, default_yes: bool, question: &str| flag.is_some_and(|f| parsed.has(f)) || (if yes { default_yes } else { ask(question) });
    let port = match port_from(None, true) {
        Ok(port) => port,
        Err(message) => {
            eprintln!("docent setup: {message}");
            return ExitCode::from(2);
        }
    };
    let Some(home) = os_home(&process_env) else {
        eprintln!("docent setup: {}", t(lang(), "cli.no_home"));
        return ExitCode::FAILURE;
    };
    let mut failed = false;
    // 처음 언어 정하기(ADR 0095 1절). 다른 설치보다 먼저 config 에 써 둔다.
    if let Err(message) = install_omp::ensure_language() {
        eprintln!("docent setup: {message}");
        failed = true;
    }

    println!("{}", t(lang(), if omp_missing() { "cli.setup.omp_missing" } else { "cli.setup.omp_found" }));
    println!("{}", t_with(lang(), "cli.setup.port", &[("port", &port.to_string())]));

    if want(None, true, t(lang(), "cli.setup.ask_omp")) {
        match install_omp::install_user() {
            Ok(text) => println!("{text}"),
            Err(message) => {
                eprintln!("docent setup: {message}");
                failed = true;
            }
        }
    }

    let mut service_on = false;
    if want(Some("--service"), false, t(lang(), "cli.setup.ask_service")) {
        let registered = service::label(&process_env).and_then(|label| service::context(&home, &label, port)).and_then(|c| service::install(&*service::runner(), service::platform(), &c));
        match registered {
            Ok(lines) => {
                println!("{}", lines.join("\n"));
                service_on = true;
            }
            Err(message) => {
                eprintln!("docent setup: {}", t_with(lang(), "cli.setup.service_failed", &[("error", &message)]));
                failed = true;
            }
        }
    }

    println!("{}", t(lang(), "cli.setup.keys"));

    if want(Some("--open"), false, t(lang(), "cli.setup.ask_open")) {
        failed |= !open_ui(port, service_on);
    }
    println!("{}", t(lang(), "cli.setup.check"));
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// 서버가 떠 있게 하고 브라우저를 연다. 서비스를 막 등록했으면 서비스가 켜기를 기다린다.
fn open_ui(port: u16, service_on: bool) -> bool {
    let url = format!("http://127.0.0.1:{port}/");
    let up = server_at(port).is_some()
        || if service_on {
            wait_started(port, Duration::from_secs(15))
        } else {
            start_server(port, &[]).map_err(|message| eprintln!("docent setup: {message}")).is_ok()
        };
    if up {
        docent_server::open_browser(&url);
        println!("{}", t_with(lang(), "cli.setup.opened", &[("url", &url)]));
    } else {
        eprintln!("docent setup: {}", t_with(lang(), "cli.setup.not_up", &[("url", &url)]));
    }
    up
}

//! `docent setup [--yes] [--service] [--open]`(계획 §7, ADR 0089 4절). 첫 설정: omp 확인, 포트, omp 연동 설치, 서비스 등록, 키 안내, 브라우저 열기.
//! 대화형은 하나씩 묻는다(Enter 는 예). `--yes` 는 묻지 않고 omp 연동만 설치한다. 서비스 등록과 브라우저 열기는 `--service`, `--open` 을 줄 때만 한다(에이전트 설치용).
//! 비밀값은 여기서 받지 않는다. 안내만 하고 `docent secret set` 이 저장한다.
use std::io::{self, Write};
use std::process::ExitCode;
use std::time::Duration;

use docent_core::i18n::{t, t_with};
use docent_server::settings::{os_home, process_env};

use docent_server::tools;

use crate::cli::{lang, omp_missing, parse_options};
use crate::agent;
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

    let no_omp = omp_missing();
    let other = tools::found().iter().map(|tool| tool.name()).collect::<Vec<_>>().join(", ");
    println!("{}", if !no_omp { t(lang(), "cli.setup.omp_found").to_string() } else if other.is_empty() { t(lang(), "cli.setup.no_tool").to_string() } else { t_with(lang(), "cli.setup.tool_found", &[("tools", &other)]) });
    println!("{}", t_with(lang(), "cli.setup.port", &[("port", &port.to_string())]));

    // 이 컴퓨터 이름(ADR 0103). 다른 컴퓨터와 텔레그램이 이 이름으로 세션의 기기를 보인다. Enter 는 지금 이름 그대로.
    if !yes {
        failed |= !name_machine();
    }

    if !no_omp && want(None, true, t(lang(), "cli.setup.ask_omp")) {
        match install_omp::install_user() {
            Ok(text) => println!("{text}"),
            Err(message) => {
                eprintln!("docent setup: {message}");
                failed = true;
            }
        }
    }

    // 도슨트가 직접 읽지 않는 에이전트(ADR 0155). 띄워 봐야 알 수 있어 `--yes` 는 알려 주기만 한다.
    let found = docent_server::acp::suggestions(&agent::registered());
    if yes && !found.is_empty() {
        let names = found.iter().map(|a| a.id.as_str()).collect::<Vec<_>>().join(", ");
        println!("{}", t_with(lang(), "cli.setup.agents_found", &[("agents", &names)]));
    } else {
        for found in &found {
            if ask(&t_with(lang(), "cli.setup.ask_agent", &[("agent", &found.id)])) {
                // 읽지 못해도 첫 설정은 이어 간다. 도슨트 자체에는 필요 없는 연결이다.
                println!("{}", agent::connect(found).unwrap_or_else(|message| format!("[--] {message}")));
            }
        }
    }
    println!("{}", t(lang(), "cli.setup.agents_hint"));

    let mut service_on = false;
    if want(Some("--service"), false, t(lang(), "cli.setup.ask_service")) {
        let failure = |message: &str| eprintln!("docent setup: {}", t_with(lang(), "cli.setup.service_failed", &[("error", message)]));
        match service::label(&process_env).map(|label| service::register(&home, &label, port)) {
            Ok(Ok(lines)) => {
                println!("{}", lines.join("\n"));
                service_on = true;
            }
            Ok(Err(message)) => {
                failure(&message);
                // 자동 시작을 등록할 수 없는 컴퓨터(systemd 없는 Linux 등)에서는 이번만 켠다(ADR 0159). 다른 프로그램이 그 포트를 쓰고 있으면 켜지지 않는다.
                let taken = std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() && server_at(port).is_none();
                let started = if taken { Err(None) } else { start_server(port, &[]).map_err(Some) };
                match started {
                    Ok(_) => println!("{}", t(lang(), "cli.setup.service_once")),
                    Err(message) => {
                        if let Some(message) = message {
                            eprintln!("docent setup: {message}");
                        }
                        failed = true;
                    }
                }
            }
            // 서비스 이름이 잘못 정해져 있다. 고칠 설정이라 대신 켜지 않는다.
            Err(message) => {
                failure(&message);
                failed = true;
            }
        }
    }

    println!("{}", t(lang(), "cli.setup.keys"));
    println!("{}", t(lang(), "cli.setup.peers_hint"));

    if want(Some("--open"), false, t(lang(), "cli.setup.ask_open")) {
        failed |= !open_ui(port, service_on);
    }
    println!("{}", t(lang(), "cli.setup.check"));
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// 이 컴퓨터 이름을 묻고 config.json `machineName` 에 둔다. 자동 이름과 같거나 비우면 직접 정한 이름을 지운다.
fn name_machine() -> bool {
    let result = (|| -> Result<String, String> {
        let home = docent_server::settings::docent_home(&process_env)?;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        let store = docent_server::store::Store::new(home);
        let auto = runtime.block_on(docent_server::peers::machine_name());
        let current = docent_server::machine::custom_of(&runtime.block_on(store.config())).unwrap_or_else(|| auto.clone());
        print!("{} ", t_with(lang(), "cli.setup.ask_machine", &[("name", &current)]));
        let _ = io::stdout().flush();
        let mut line = String::new();
        let _ = io::stdin().read_line(&mut line);
        let typed = if line.trim().is_empty() { current } else { line.trim().to_string() };
        let custom = docent_server::machine::clean(&typed).map_err(|key| t(lang(), key).to_string())?.filter(|name| *name != auto);
        runtime
            .block_on(store.update_config(|config| match &custom {
                Some(name) => config.set("machineName", docent_server::jv::s(name)),
                None => {
                    config.remove("machineName");
                }
            }))
            .map_err(|e| e.message)?;
        Ok(custom.unwrap_or(auto))
    })();
    match result {
        Ok(name) => {
            println!("{}", t_with(lang(), "cli.setup.machine_set", &[("name", &name)]));
            true
        }
        Err(message) => {
            eprintln!("docent setup: {message}");
            false
        }
    }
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

mod app_update_cli;
mod cli;
mod doctor;
mod herdr;
mod install_omp;
mod mobile;
mod secret_cli;
mod server_process;
mod service;
mod setup;
mod telegram;
mod tui;
mod uninstall;
mod update;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use docent_transcripts::Host;

/// 숨은 하위 명령(`serve`, `__transcript`)만 clap 이 읽는다. 나머지는 0.x 의 옵션 검사와 문구를 지키려고 직접 해석한다.
#[derive(Parser)]
#[command(name = "docent", about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 전사 한 건을 찍는다(parity-diff 파일 방식이 쓴다).
    #[command(name = "__transcript", hide = true)]
    Transcript { host: String, file: PathBuf },
    /// 서버를 앞에서 실행한다(시험 도우미 `DOCENT_BIN` 이 쓴다).
    #[command(hide = true)]
    Serve,
}

/// `docent-tui`, `docent-mobile` 로 불리면(링크, argv0) 같은 이름의 하위 명령으로 본다.
fn alias() -> Option<&'static str> {
    let program = std::env::args_os().next()?;
    match Path::new(&program).file_stem()?.to_str()? {
        "docent-tui" => Some("tui"),
        "docent-mobile" => Some("mobile"),
        _ => None,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = alias().map(String::from).into_iter().chain(std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned())).collect();
    // 0.x 와 같은 차례: 버전, 숨은 명령, 하위 명령, 도움말, 명령 없음.
    if args.iter().any(|a| a == "-v" || a == "--version") {
        println!("{}", cli::version());
        return ExitCode::SUCCESS;
    }
    let rest = args.get(1..).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("serve" | "__transcript") => match Cli::parse().command {
            Command::Transcript { host, file } => transcript(&host, &file),
            Command::Serve => serve(),
        },
        Some("start") => server_process::start(rest),
        Some("stop") => server_process::stop(rest),
        Some("open") => server_process::open(rest),
        Some("update") => update::run(rest),
        Some("doctor") => doctor::run(rest),
        Some("telegram") => telegram::run(rest),
        Some("herdr") => herdr::run(rest),
        Some("__respawn") => server_process::respawn(rest),
        Some("__app-update") => app_update_cli::update(rest),
        Some("__app-replace") => app_update_cli::replace(rest),
        Some("install-omp") => install_omp::run(rest),
        Some("service") => service::run(rest),
        Some("setup") => setup::run(rest),
        Some("secret") => secret_cli::run(rest),
        Some("uninstall") => uninstall::run(rest),
        Some("tui") => tui::run(rest),
        Some("mobile") => mobile::run(rest),
        _ if args.iter().any(|a| a == "-h" || a == "--help") => {
            println!("{}", cli::HELP);
            ExitCode::SUCCESS
        }
        Some(first) if !first.starts_with('-') => {
            // 모르는 하위 명령은 clap 이 오류로 알린다(2).
            Cli::parse();
            ExitCode::from(2)
        }
        _ => cli::bare(&args),
    }
}

/// 서버는 신호를 받을 때까지 돈다. 스레드 수는 기본값이고 작업은 대부분 기다림이다.
fn serve() -> ExitCode {
    match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime.block_on(docent_server::serve()),
        Err(e) => {
            eprintln!("docent: 비동기 실행기를 만들지 못했어요 ({e})");
            ExitCode::FAILURE
        }
    }
}

const TRANSCRIPT_USAGE: &str = "usage: docent __transcript <omp|pi|claude|codex|gemini|antigravity> <file>";

/// 대화 DB 경로(`<home>/.gemini/antigravity[-cli]/conversations/<uuid>.db`)의 전사. 지원하지 않는 입력(경로 모양, 본문 없음, 너무 큼)은 stdout 없이 2.
fn antigravity(file: &Path) -> ExitCode {
    use docent_transcripts::antigravity::{Target, transcript};
    let md = file.to_str().and_then(Target::detect).map(|t| transcript(&t));
    let Some(Ok(md)) = md else {
        eprintln!("docent __transcript: 지원하지 않는 Antigravity 입력이에요");
        return ExitCode::from(2);
    };
    match std::io::stdout().lock().write_all(md.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("docent __transcript: {e}");
            ExitCode::from(1)
        }
    }
}

/// `node scripts/transcript-<host>.mjs <file>` 과 바이트가 같은 stdout. 읽지 못하는 파일이나 0.x 가 던지던 입력은 1.
fn transcript(host: &str, file: &Path) -> ExitCode {
    if host == "antigravity" && !file.as_os_str().is_empty() {
        return antigravity(file);
    }
    let Some(host) = Host::parse(host).filter(|_| !file.as_os_str().is_empty()) else {
        eprintln!("{TRANSCRIPT_USAGE}");
        return ExitCode::from(2);
    };
    let bytes = match fs::read(file) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("docent __transcript: {}: {e}", file.display());
            return ExitCode::from(1);
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let Some(path) = file.to_str() else {
        eprintln!("docent __transcript: 경로가 UTF-8 이 아니에요");
        return ExitCode::from(1);
    };
    match host.transcript(&text, path) {
        Ok(md) => match std::io::stdout().lock().write_all(md.as_bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("docent __transcript: {e}");
                ExitCode::from(1)
            }
        },
        Err(e) => {
            eprintln!("docent __transcript: {e}");
            ExitCode::from(1)
        }
    }
}

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand};
use docent_transcripts::Host;

#[derive(Parser)]
#[command(name = "docent", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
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

fn main() -> ExitCode {
    match Cli::parse().command {
        Some(Command::Transcript { host, file }) => transcript(&host, &file),
        Some(Command::Serve) => serve(),
        None => {
            let _ = Cli::command().print_help();
            ExitCode::SUCCESS
        }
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

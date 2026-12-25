mod agent;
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

/// 숨은 하위 명령(`serve`, `__transcript`, `__work-map`)만 clap 이 읽는다. 나머지는 0.x 의 옵션 검사와 문구를 지키려고 직접 해석한다.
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
    /// 줄이지 않은 작업 지도 전체를 찍는다(ADR 0094 확인용).
    #[command(name = "__work-map", hide = true)]
    WorkMap { host: String, file: PathBuf },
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
    // `--` 뒤는 등록할 에이전트의 인자다(`docent agent add`).
    if args.iter().take_while(|a| *a != "--").any(|a| a == "-v" || a == "--version") {
        println!("{}", cli::version());
        return ExitCode::SUCCESS;
    }
    let rest = args.get(1..).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("serve" | "__transcript" | "__work-map") => match Cli::parse().command {
            Command::Transcript { host, file } => transcript(&host, &file),
            Command::WorkMap { host, file } => work_map(&host, &file),
            Command::Serve => serve(),
        },
        Some("start") => server_process::start(rest),
        Some("stop") => server_process::stop(rest),
        Some("restart") => server_process::restart(rest),
        Some("open") => server_process::open(rest),
        Some("update") => update::run(rest),
        Some("doctor") => doctor::run(rest),
        // AI 가 읽는 안내(ADR 0159). 저장소를 못 읽는 AI 도 같은 글을 본다.
        Some("guide") => emit("guide", include_str!("../../../INSTALL-AGENT.md")),
        Some("agent") if !matches!(rest.first().map(String::as_str), Some("-h" | "--help")) => agent::run(rest),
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
            println!("{}", docent_core::i18n::t(cli::lang(), "cli.help"));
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
            eprintln!("docent: {}", docent_core::i18n::t_with(cli::lang(), "cli.runtime_failed", &[("error", &e.to_string())]));
            ExitCode::FAILURE
        }
    }
}

const TRANSCRIPT_USAGE: &str = "usage: docent __transcript <omp|pi|claude|codex|gemini|antigravity> <file>";
const WORK_MAP_USAGE: &str = "usage: docent __work-map <omp|pi|claude|codex|gemini|antigravity> <file>";

/// 대화 DB 경로(`<home>/.gemini/antigravity[-cli]/conversations/<uuid>.db`)의 전사. 지원하지 않는 입력(경로 모양, 본문 없음, 너무 큼)은 stdout 없이 2.
fn antigravity(cmd: &str, file: &Path) -> Result<String, ExitCode> {
    use docent_transcripts::antigravity::{Target, transcript};
    match file.to_str().and_then(Target::detect).map(|t| transcript(&t)) {
        Some(Ok(md)) => Ok(md),
        _ => {
            eprintln!("docent {cmd}: {}", docent_core::i18n::t(cli::lang(), "cli.antigravity_unsupported"));
            Err(ExitCode::from(2))
        }
    }
}

/// 호스트 이름, 파일 본문, UTF-8 경로. 잘못된 인자는 usage 와 2, 읽지 못하는 파일은 1.
fn session_input(cmd: &str, usage: &str, host: &str, file: &Path) -> Result<(Host, String, String), ExitCode> {
    let Some(host) = Host::parse(host).filter(|_| !file.as_os_str().is_empty()) else {
        eprintln!("{usage}");
        return Err(ExitCode::from(2));
    };
    let bytes = fs::read(file).map_err(|e| {
        eprintln!("docent {cmd}: {}: {e}", file.display());
        ExitCode::from(1)
    })?;
    let Some(path) = file.to_str() else {
        eprintln!("docent {cmd}: {}", docent_core::i18n::t(cli::lang(), "cli.path_not_utf8"));
        return Err(ExitCode::from(1));
    };
    let text = String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    Ok((host, text, path.to_string()))
}

/// stdout 에 쓴다. 읽는 쪽이 먼저 닫으면(파이프) 성공으로 본다.
fn emit(cmd: &str, out: &str) -> ExitCode {
    match std::io::stdout().lock().write_all(out.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("docent {cmd}: {e}");
            ExitCode::from(1)
        }
    }
}

/// `node scripts/transcript-<host>.mjs <file>` 과 바이트가 같은 stdout. 읽지 못하는 파일이나 0.x 가 던지던 입력은 1.
fn transcript(host: &str, file: &Path) -> ExitCode {
    const CMD: &str = "__transcript";
    if host == "antigravity" && !file.as_os_str().is_empty() {
        return antigravity(CMD, file).map_or_else(|code| code, |md| emit(CMD, &md));
    }
    let (host, text, path) = match session_input(CMD, TRANSCRIPT_USAGE, host, file) {
        Ok(input) => input,
        Err(code) => return code,
    };
    match host.transcript(&text, &path) {
        Ok(md) => emit(CMD, &md),
        Err(e) => {
            eprintln!("docent {CMD}: {e}");
            ExitCode::from(1)
        }
    }
}

/// 줄이지 않은 작업 지도 전체(ADR 0094 3절). 입력과 오류는 `__transcript` 와 같다. Gemini, Antigravity 는 전사 층만. 지도가 비면 빈 출력과 0.
fn work_map(host: &str, file: &Path) -> ExitCode {
    use docent_core::work_map::{FrameIndex, MapContext, build_map};
    const CMD: &str = "__work-map";
    let (md, facts) = if host == "antigravity" && !file.as_os_str().is_empty() {
        match antigravity(CMD, file) {
            Ok(md) => (md, None),
            Err(code) => return code,
        }
    } else {
        let (parsed, text, path) = match session_input(CMD, WORK_MAP_USAGE, host, file) {
            Ok(input) => input,
            Err(code) => return code,
        };
        match parsed.transcript_and_facts(&text, &path) {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("docent {CMD}: {e}");
                return ExitCode::from(1);
            }
        }
    };
    let name = file.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    let prepared = match docent_core::evidence::prepare_evidence(&md, &format!("{host}:{name}")) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("docent {CMD}: {e}");
            return ExitCode::from(1);
        }
    };
    // 줄이지 않은 지도: 요청과 결정을 세션 전체 턴에서 뽑도록 cut 을 전체 턴 수로 둔다.
    let cut = FrameIndex::new(&prepared.transcript).turns;
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64);
    let ctx = MapContext { cwd: transcript_cwd(&md), offset_min: docent_core::js::local_offset_min(now_ms), adapter: facts.is_some(), remote: false };
    emit(CMD, &build_map(&prepared.transcript, facts.unwrap_or_default(), cut, &ctx).render())
}

/// `/^- 작업 폴더: (.+)$/m` 의 첫 줄(다듬은 것). `?` 이거나 비었으면 None. `learning.rs` 의 같은 이름 함수와 같은 규칙.
fn transcript_cwd(md: &str) -> Option<&str> {
    let line = md.split(['\n', '\r', '\u{2028}', '\u{2029}']).find_map(|line| line.strip_prefix("- 작업 폴더: ").filter(|rest| !rest.is_empty()))?;
    Some(docent_core::js::trim(line)).filter(|cwd| !cwd.is_empty() && *cwd != "?")
}

/// 실행할 스크립트를 자식 셸이 쓰게 한다. 시험 프로세스가 직접 쓰면 그 순간 다른 시험이 띄운 자식이 쓰기 핸들을 물려받아
/// 리눅스에서 바로 실행할 때 ETXTBSY 가 날 수 있다.
#[cfg(all(test, unix))]
fn write_test_script(path: &Path, text: &str) {
    let status = std::process::Command::new("/bin/sh").args(["-c", r#"printf %s "$2" > "$1" && chmod 755 "$1""#, "sh"]).arg(path).arg(text).status().unwrap();
    assert!(status.success());
}

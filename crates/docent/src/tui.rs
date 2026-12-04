//! `docent tui [--url <주소>] [--session <세션 id>]` 와 별칭 `docent-tui` (0.x `bin/docent-tui.mjs`, 계약 5).
//! 이미 켜져 있는 서버에 붙고 서버를 켜거나 끄지 않는다. 화면 본체는 `docent_tui::run_terminal` 이다.
use std::io::IsTerminal;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Arc, Mutex, PoisonError};

use docent_tui::text::terminal_safe_text;
use docent_tui::tty::Tty;
use docent_tui::{Options, Outcome};

const DEFAULT_URL: &str = "http://127.0.0.1:4747";

const HELP: &str = "사용법: docent-tui [--url <주소>] [--session <세션 id>]
  --url <주소>          도슨트 서버 주소 (기본값: http://127.0.0.1:4747)
  --session <세션 id>   시작하자마자 이 세션을 연다 (docent herdr, OMP /docent 가 사용)
  -h, --help    도움말 보기

docent-tui 는 이미 실행 중인 서버에 연결하며 서버를 시작하거나 종료하지 않아요.
별도 터미널에서 docent --no-open 으로 서버를 시작한 다음 실행하세요.

입력창이 항상 화면 아래에 있어요. 그냥 입력하고 Enter 로 질문을 보내세요.
세션을 고르면 이어서 대화 선택창이 열려요. 카드 목록과 고른 카드의 내용을 보고 Enter 로 열어요.
입력창에 / 를 쓰면 명령 목록이, @ 는 세션, # 은 대화, $ 는 설정 선택창이 열려요.
선택창은 맨 위 검색창에 글자(한글 포함)를 쳐서 거르고, 방향키와 PgUp/PgDn 으로 움직이고, Enter 로 골라요.
Esc 는 검색어를 지우고, 비어 있으면 닫아요. 대화를 읽다가 Esc 를 누르면 대화 선택창으로 돌아가요.
@ # $ 로 시작하는 질문은 앞에 공백을 하나 두고 쓰세요.

단축키: Ctrl+P 세션 | Ctrl+T 대화 | Ctrl+O 저장된 답변 | Ctrl+G 프로필 | Ctrl+F 즐겨찾기
/자세히 답변 세부 내용 | /근거 답변 인용 원문 | /복습 배운 용어 검색
/업데이트 새 버전 받아 설치 후 이 터미널도 새 버전으로 | /재시작 같은 세션으로 다시 열기(서버가 먼저 업데이트됐을 때)
Ctrl+R 같은 요청 다시 연결, 새로고침 | Ctrl+S 바로잡기 전환 | Ctrl+J 줄바꿈
붙여넣기로 여러 줄을 입력할 수 있고 q, i, ! 같은 글자도 그대로 입력돼요.
한글 입력이 어긋나면 DOCENT_HARDWARE_CURSOR=0 으로 진짜 커서를 숨길 수 있어요.
마우스: 휠 스크롤(한 칸에 3줄), 클릭으로 선택창 항목 고르기와 입력창 커서 옮기기, 끌어서 복사, 두 번 눌러 낱말 복사.
터미널(Herdr)의 글자 선택이 필요하면 /마우스 로 끄거나 DOCENT_MOUSE=0 으로 시작하세요.";

const ORIGIN_ERROR: &str = "주소에는 http 또는 https 서버의 원점만 지정하세요. 예: http://127.0.0.1:4747";

/// 0.x 의 `new URL(주소)` 검사와 `url.origin`: http 와 https 의 원점(사용자 정보, 경로, 질의, 해시 없음)만 받고 기본 포트는 지운다.
fn origin_of(input: &str) -> Result<String, String> {
    let invalid = || "Invalid URL".to_string();
    let Some((scheme, rest)) = input.split_once("://") else {
        // `localhost:4747` 같은 글은 URL 로는 다른 프로토콜이라 원점 오류, 콜론이 없으면 URL 이 아니다.
        let looks_like_scheme = input.split_once(':').is_some_and(|(scheme, _)| scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)));
        return Err(if looks_like_scheme { ORIGIN_ERROR.to_string() } else { invalid() });
    };
    let scheme = scheme.to_ascii_lowercase();
    if !scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) || scheme.is_empty() {
        return Err(invalid());
    }
    if scheme != "http" && scheme != "https" {
        return Err(ORIGIN_ERROR.to_string());
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return Err(ORIGIN_ERROR.to_string());
    }
    // 대괄호 주소(IPv6)는 `]` 뒤의 `:` 만 포트 앞이다.
    let (host, port) = if authority.starts_with('[') {
        let close = authority.find(']').ok_or_else(invalid)?;
        let port = match &authority[close + 1..] {
            "" => None,
            rest => Some(rest.strip_prefix(':').ok_or_else(invalid)?),
        };
        (&authority[..=close], port)
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    if host.is_empty() || host.chars().any(char::is_whitespace) || (!host.starts_with('[') && host.contains(['[', ']'])) {
        return Err(invalid());
    }
    let port = match port.filter(|port| !port.is_empty()) {
        Some(port) => Some(port.parse::<u16>().map_err(|_| invalid())?),
        None => None,
    };
    if !(tail.is_empty() || tail == "/") {
        return Err(ORIGIN_ERROR.to_string());
    }
    let default = if scheme == "http" { 80 } else { 443 };
    let port = port.filter(|port| *port != default).map(|port| format!(":{port}")).unwrap_or_default();
    Ok(format!("{scheme}://{}{port}", host.to_ascii_lowercase()))
}

fn usage_error(message: &str) -> ExitCode {
    eprintln!("docent-tui: {message}\n\n{HELP}");
    ExitCode::from(2)
}

pub fn run(args: &[String]) -> ExitCode {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let (mut base_url, mut session) = (DEFAULT_URL.to_string(), None);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            flag @ ("--url" | "--session") => {
                let Some(value) = args.get(i + 1).filter(|v| !v.is_empty() && !v.starts_with("--")) else {
                    return usage_error(if flag == "--url" { "--url 뒤에 서버 주소가 필요해요." } else { "--session 뒤에 세션 id 가 필요해요." });
                };
                if flag == "--url" { base_url = value.clone() } else { session = Some(value.clone()) }
                i += 1;
            }
            other => return usage_error(&format!("알 수 없는 인자예요: {}", terminal_safe_text(other))),
        }
        i += 1;
    }
    let base_url = match origin_of(&base_url) {
        Ok(origin) => origin,
        Err(message) => return usage_error(&message),
    };
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        eprintln!("docent-tui: 대화형 터미널에서 실행해야 해요. 일반 터미널에서 docent-tui 를 실행하세요.");
        return ExitCode::FAILURE;
    }
    let exe = canonical_exe();
    match run_terminal(&base_url, session) {
        Ok(Outcome { restart: true, session }) => restart(exe, &base_url, session.as_deref()),
        Ok(_) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("docent-tui: {}", terminal_safe_text(&message));
            ExitCode::FAILURE
        }
    }
}

/// 원시 모드를 켜고 화면을 돌린다. 끝나면(오류와 패닉 포함) 터미널을 되돌린 뒤에 돌려준다.
/// 패닉 문구는 화면 위가 아니라 터미널을 되돌린 뒤 오류로 돌려줘 `stderr` 에 남는다.
fn run_terminal(base_url: &str, session: Option<String>) -> Result<Outcome, String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("비동기 실행기를 만들지 못했어요 ({e})"))?;
    let (tty, input, signals) = Tty::open().map_err(|e| format!("터미널을 원시 모드로 바꾸지 못했어요 ({e})"))?;
    let mut options = Options::new(base_url, input, Box::new(std::io::stdout()), Box::new(docent_tui::tty::size), signals);
    options.initial_session = session;
    options.terminal_guard = Some(Box::new(tty));
    let panic_text: Arc<Mutex<Option<String>>> = Arc::default();
    let previous = std::panic::take_hook();
    {
        let slot = panic_text.clone();
        std::panic::set_hook(Box::new(move |info| *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(info.to_string())));
    }
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| runtime.block_on(docent_tui::run_terminal(options))));
    std::panic::set_hook(previous);
    // 진행 중인 읽기 작업을 기다리지 않는다. 터미널은 이미 되돌렸다.
    runtime.shutdown_background();
    match result {
        Ok(outcome) => outcome,
        Err(_) => Err(format!("예상하지 못한 오류로 멈췄어요.\n{}", panic_text.lock().unwrap_or_else(PoisonError::into_inner).take().unwrap_or_default())),
    }
}

/// 이 프로세스의 실행 파일을 링크까지 풀어 한 번 잡는다. 업데이트로 파일이 바뀌면 Linux 의 `current_exe()` 는 `… (deleted)` 가 되므로 화면을 열기 전에 불러야 한다.
fn canonical_exe() -> Result<PathBuf, String> {
    std::env::current_exe().and_then(|exe| canonical_exe_of(&exe)).map_err(|e| format!("실행 파일 경로를 알 수 없어요: {e}"))
}

fn canonical_exe_of(path: &Path) -> std::io::Result<PathBuf> {
    path.canonicalize()
}

/// 같은 서버와 세션으로 이어 여는 명령. `docent-tui` 별칭(링크)으로 띄웠어도 진짜 `docent` 에 `tui` 를 붙인다.
fn restart_command(exe: &Path, base_url: &str, session: Option<&str>) -> Command {
    let mut command = Command::new(exe);
    command.args(["tui", "--url", base_url]);
    if let Some(session) = session {
        command.args(["--session", session]);
    }
    command
}

/// `/재시작`, `/업데이트`: 같은 실행 파일을 새로 띄운다. 파일이 바뀌었으면 새 버전이 뜬다. 같은 서버와 세션으로 이어 연다.
fn restart(exe: Result<PathBuf, String>, base_url: &str, session: Option<&str>) -> ExitCode {
    let exe = match exe {
        Ok(exe) => exe,
        Err(message) => {
            eprintln!("docent-tui: {message}");
            return ExitCode::FAILURE;
        }
    };
    match restart_command(&exe, base_url, session).status() {
        Ok(status) => ExitCode::from(status.code().map_or(1, |code| code as u8)),
        Err(e) => {
            eprintln!("docent-tui: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::origin_of;

    #[test]
    fn only_http_origins_are_accepted_and_default_ports_vanish() {
        for (input, expected) in [
            ("http://127.0.0.1:4747", "http://127.0.0.1:4747"),
            ("http://127.0.0.1:4747/", "http://127.0.0.1:4747"),
            ("HTTPS://Example.COM:443", "https://example.com"),
            ("http://example.com:80/", "http://example.com"),
            ("http://[::1]:8080", "http://[::1]:8080"),
        ] {
            assert_eq!(origin_of(input).as_deref(), Ok(expected), "{input}");
        }
        for input in ["ftp://x", "localhost:4747", "http://a:b@x", "http://x/path", "http://x?q=1", "http://x#h", "file:///tmp"] {
            assert!(origin_of(input).is_err_and(|e| e.starts_with("주소에는")), "{input}");
        }
        for input in ["not a url", "http://", "http://x:99999"] {
            assert_eq!(origin_of(input), Err("Invalid URL".to_string()), "{input}");
        }
    }

    /// 별칭(심볼릭 링크)으로 띄워도 다시 띄울 실행 파일은 링크가 가리키는 진짜 파일이고, 인자는 `tui --url … --session …` 이다.
    #[cfg(unix)]
    #[test]
    fn restart_runs_the_real_file_behind_an_alias_symlink_with_the_tui_subcommand() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let (real, link, record) = (dir.path().join("docent"), dir.path().join("docent-tui"), dir.path().join("args.txt"));
        std::fs::write(&real, format!("#!/bin/sh\nprintf '%s\\n' \"$0\" \"$@\" > '{}'\nexit 7\n", record.display())).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        symlink(&real, &link).unwrap();
        let canonical = super::canonical_exe_of(&link).unwrap();
        assert_eq!(canonical, real.canonicalize().unwrap());
        let status = super::restart_command(&canonical, "http://127.0.0.1:4747", Some("claude:p/s.jsonl")).status().unwrap();
        assert_eq!(status.code(), Some(7));
        let recorded = std::fs::read_to_string(&record).unwrap();
        let lines: Vec<&str> = recorded.lines().collect();
        assert_eq!(&lines[1..], ["tui", "--url", "http://127.0.0.1:4747", "--session", "claude:p/s.jsonl"]);
        assert_eq!(lines[0], canonical.to_string_lossy());
        let status = super::restart_command(&canonical, "http://x:1", None).status().unwrap();
        assert_eq!(status.code(), Some(7));
        assert_eq!(std::fs::read_to_string(&record).unwrap().lines().skip(1).collect::<Vec<_>>(), ["tui", "--url", "http://x:1"]);
    }
}

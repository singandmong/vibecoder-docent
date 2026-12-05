//! `docent herdr`(`app/herdr-launch.mjs`). 터미널(TTY)에서는 지금 그 창에서 바로 도슨트 TUI 를 연다. `--split` 이거나 TTY 가 아니면 Herdr 창 오른쪽에 띄운다(ADR 0044, 0059).
//! OMP `/docent` 는 `--split` 으로 부른다. TUI 는 `docent tui`(P4)가 맡고 이 파일은 그것을 부르는 쪽이다.
use std::io::{self, IsTerminal, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use docent_core::i18n::{t, t_with};
use docent_core::js::{self, JsValue};

use crate::cli::{lang, parse_options};
use crate::server_process::{get_json, port_from, start_server};

const HERDR_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Options {
    pub port: u16,
    pub session: Option<String>,
    pub session_file: Option<String>,
    pub cwd: String,
}

/// 실패 종류. Herdr 밖이면 2, 그 밖은 1 로 끝낸다.
#[derive(Debug, PartialEq)]
pub enum Failure {
    NotHerdr,
    Other(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl Failure {
    fn message(&self) -> &str {
        match self {
            Self::NotHerdr => t(lang(), "cli.herdr.not_herdr"),
            Self::Other(message) => message,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Launched {
    pub focused: bool,
    pub pane: String,
    pub session: Option<String>,
    pub started_server: bool,
}

/// POSIX 셸 한 단어로 감싼다. `herdr pane run` 은 명령 문자열을 그 창의 셸로 실행한다.
pub fn shell_word(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// Node `path.resolve`: 상대 경로는 지금 폴더에 붙이고 `.`, `..` 을 정리한다.
fn resolve(path: &str) -> PathBuf {
    let joined = if Path::new(path).is_absolute() { PathBuf::from(path) } else { std::env::current_dir().unwrap_or_default().join(path) };
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// JS `encodeURIComponent`.
fn encode_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn text(value: &JsValue) -> Option<String> {
    value.as_str().map(|s| s.to_utf8_lossy())
}

/// 세션 파일 경로 > 명시한 id > 이 폴더의 가장 최근 세션(사람 세션 먼저) 순으로 고른다. 못 고르면 None(목록에서 고른다).
fn pick_session(options: &Options) -> Option<String> {
    let port = options.port;
    if let Some(file) = &options.session_file {
        let path = encode_component(&resolve(file).to_string_lossy());
        if let Some(id) = get_json(port, &format!("/api/sessions/resolve?path={path}"), Duration::from_secs(3)).and_then(|found| text(found.get("id"))).filter(|id| !id.is_empty()) {
            return Some(id);
        }
    }
    if let Some(session) = &options.session {
        return Some(session.clone());
    }
    let list = get_json(port, "/api/sessions", Duration::from_secs(15))?;
    let dir = resolve(&options.cwd);
    let here: Vec<&JsValue> = list.as_array()?.iter().filter(|entry| !entry.get("host").truthy() && text(entry.get("cwd")).is_some_and(|cwd| !cwd.is_empty() && resolve(&cwd) == dir)).collect();
    let chosen = here.iter().find(|entry| !entry.get("auto").truthy()).or(here.first())?;
    text(chosen.get("id"))
}

/// docent-tui 를 부르는 인자. `docent tui` 는 P4 가 채운다.
fn tui_args(port: u16, session: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = ["tui", "--url", &format!("http://127.0.0.1:{port}")].map(String::from).into();
    if let Some(session) = session {
        args.extend(["--session".to_string(), session.to_string()]);
    }
    args
}

/// 표준 입출력이 모두 TTY 이고 `--split` 이 아니면 그 자리에서 연다.
pub fn should_open_in_place(split: bool, is_tty: bool) -> bool {
    !split && is_tty
}

/// 이 터미널에서 바로 TUI 를 실행하고 그 종료 코드를 돌려준다. Herdr 가 없어도 된다. 서버가 꺼져 있으면 켠다. `spawn` 은 인자와 작업 폴더로 TUI 를 실행해 종료 코드를 준다.
pub fn launch_in_place(options: &Options, spawn: &dyn Fn(&[String], &Path) -> io::Result<i32>) -> Result<i32, String> {
    start_server(options.port, &[])?;
    let session = pick_session(options);
    spawn(&tui_args(options.port, session.as_deref()), &resolve(&options.cwd)).map_err(|e| t_with(lang(), "cli.herdr.tui_failed", &[("error", &e.to_string())]))
}

fn spawn_tui(args: &[String], cwd: &Path) -> io::Result<i32> {
    let status = Command::new(std::env::current_exe()?).args(args).current_dir(cwd).status()?;
    Ok(status.code().unwrap_or(1))
}

/// herdr 명령 하나를 10초 안에 실행하고 stdout 을 받는다.
fn herdr(bin: &str, args: &[&str]) -> Result<String, String> {
    let fail = |reason: String| t_with(lang(), "cli.herdr.failed", &[("command", &args[..args.len().min(2)].join(" ")), ("reason", &reason)]);
    let mut child = Command::new(bin).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| fail(e.to_string()))?;
    let mut stdout = child.stdout.take().ok_or_else(|| fail(t(lang(), "cli.herdr.no_stdout").to_string()))?;
    let reader = std::thread::spawn(move || {
        let mut out = String::new();
        let _ = stdout.read_to_string(&mut out);
        out
    });
    let deadline = Instant::now() + HERDR_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(fail(t_with(lang(), "cli.herdr.timeout", &[("seconds", &HERDR_TIMEOUT.as_secs().to_string())])));
            }
            Err(e) => return Err(fail(e.to_string())),
        }
    };
    let out = reader.join().unwrap_or_default();
    if status.success() { Ok(out) } else { Err(fail(t_with(lang(), "cli.herdr.exit_code", &[("code", &status.code().map_or_else(|| t(lang(), "cli.none").to_string(), |c| c.to_string()))]))) }
}

fn herdr_json(bin: &str, args: &[&str]) -> Result<JsValue, String> {
    js::parse(&herdr(bin, args)?).map_err(|_| t_with(lang(), "cli.herdr.unreadable", &[("command", &args[..args.len().min(2)].join(" "))]))
}

/// Herdr 창 오른쪽에 도슨트를 띄우거나, 같은 작업 공간에 이미 있으면 그 창으로 간다. `env` 는 환경변수 읽기(시험이 바꿔 잡는다).
pub fn launch_in_herdr(env: &dyn Fn(&str) -> Option<String>, options: &Options) -> Result<Launched, Failure> {
    let pane = env("HERDR_PANE_ID").filter(|v| !v.is_empty());
    let bin = env("HERDR_BIN_PATH").filter(|v| !v.is_empty());
    let (true, Some(pane), Some(bin)) = (env("HERDR_ENV").as_deref() == Some("1"), pane, bin) else { return Err(Failure::NotHerdr) };
    let started_server = start_server(options.port, &[])?.started;
    let session = pick_session(options);

    // 같은 작업 공간에 이미 도슨트가 있으면 새로 만들지 않고 그 창으로 간다.
    let agents = herdr_json(&bin, &["agent", "list"])?;
    let workspace = env("HERDR_WORKSPACE_ID").filter(|v| !v.is_empty());
    let existing = agents.get("result").get("agents").as_array().and_then(|list| list.iter().find(|a| text(a.get("agent")).as_deref() == Some("docent") && workspace.as_ref().is_none_or(|w| text(a.get("workspace_id")).as_ref() == Some(w))));
    if let Some(existing) = existing {
        let id = text(existing.get("pane_id")).ok_or_else(|| t(lang(), "cli.herdr.no_pane_id").to_string())?;
        herdr(&bin, &["agent", "focus", &id])?;
        return Ok(Launched { focused: true, pane: id, session, started_server });
    }

    let cwd = resolve(&options.cwd);
    let split = herdr_json(&bin, &["pane", "split", &pane, "--direction", "right", "--cwd", &cwd.to_string_lossy()])?;
    let created = text(split.get("result").get("pane").get("pane_id")).filter(|id| !id.is_empty()).ok_or_else(|| t(lang(), "cli.herdr.split_failed").to_string())?;
    let exe = std::env::current_exe().map_err(|e| t_with(lang(), "cli.exe_unknown", &[("error", &e.to_string())]))?;
    let command = std::iter::once(exe.to_string_lossy().into_owned()).chain(tui_args(options.port, session.as_deref())).map(|w| shell_word(&w)).collect::<Vec<_>>().join(" ");
    herdr(&bin, &["pane", "run", &created, &command])?;
    Ok(Launched { focused: false, pane: created, session, started_server })
}

/// `docent herdr [--split] [--session <id> | --session-file <경로>] [--cwd <폴더>] [--port N]`
pub fn run(args: &[String]) -> ExitCode {
    let parsed = match parse_options("herdr", t(lang(), "cli.herdr.usage"), args, &["--session", "--session-file", "--cwd", "--port"], &["--split"]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let port = match port_from(parsed.value("--port"), true) {
        Ok(port) => port,
        Err(message) => {
            eprintln!("docent herdr: {message}");
            return ExitCode::from(2);
        }
    };
    let options = Options {
        port,
        session: parsed.value("--session").map(String::from),
        session_file: parsed.value("--session-file").map(String::from),
        cwd: parsed.value("--cwd").map_or_else(|| std::env::current_dir().unwrap_or_default().to_string_lossy().into_owned(), String::from),
    };
    if should_open_in_place(parsed.has("--split"), io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return match launch_in_place(&options, &spawn_tui) {
            Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
            Err(message) => {
                eprintln!("docent herdr: {message}");
                ExitCode::FAILURE
            }
        };
    }
    match launch_in_herdr(&|name| std::env::var(name).ok(), &options) {
        Ok(launched) => {
            if launched.focused {
                println!("{}", t_with(lang(), "cli.herdr.focused", &[("pane", &launched.pane)]));
            } else {
                let place = launched.session.as_ref().map_or_else(|| t(lang(), "cli.herdr.place_list").to_string(), |id| t_with(lang(), "cli.herdr.place_session", &[("id", id)]));
                let started = if launched.started_server { t(lang(), "cli.herdr.started_server") } else { "" };
                println!("{}", t_with(lang(), "cli.herdr.opened", &[("pane", &launched.pane), ("place", &place), ("started", started)]));
            }
            ExitCode::SUCCESS
        }
        Err(failure) => {
            eprintln!("docent herdr: {}", failure.message());
            ExitCode::from(if failure == Failure::NotHerdr { 2 } else { 1 })
        }
    }
}

/// `tests/herdr-launch.test.mjs` 의 단위 시험 8개. 가짜 herdr(셸 스크립트)와 가짜 서버(로컬 HTTP)로 본다.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::Write;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex, PoisonError};

    /// 스크립트를 쓰고 바로 실행하는 시험끼리 겹치면 리눅스에서 ETXTBSY 가 날 수 있어 한 번에 하나씩 돈다.
    static SERIAL: Mutex<()> = Mutex::new(());

    const SESSION: &str = "claude:project/session.jsonl";

    struct Fake {
        port: u16,
        list: Arc<Mutex<String>>,
        requests: Arc<Mutex<Vec<String>>>,
    }

    /// `/api/health`, `/api/sessions`(목록은 시험이 바꾼다), `/api/sessions/resolve`(늘 SESSION)에 답하는 서버. 시험 프로세스와 함께 끝난다.
    fn fake_server() -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let list = Arc::new(Mutex::new("[]".to_string()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (shared_list, shared_requests) = (list.clone(), requests.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("").to_string();
                shared_requests.lock().unwrap_or_else(PoisonError::into_inner).push(path.clone());
                let body = if path == "/api/health" {
                    r#"{"app":"vibecoder-docent","pid":1}"#.to_string()
                } else if path.starts_with("/api/sessions/resolve") {
                    format!(r#"{{"id":"{SESSION}"}}"#)
                } else {
                    shared_list.lock().unwrap_or_else(PoisonError::into_inner).clone()
                };
                let _ = write!(stream, "HTTP/1.0 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len());
            }
        });
        Fake { port, list, requests }
    }

    struct FakeHerdr {
        _dir: tempfile::TempDir,
        bin: String,
        log: PathBuf,
    }

    /// 받은 인자를 한 줄(인자 사이는 0x1f)씩 남기고 Herdr 0.9.3 처럼 답하는 가짜. `agents` 는 `agent list` 가 돌려줄 목록(JSON).
    fn fake_herdr(agents: &str) -> FakeHerdr {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.log");
        let bin = dir.path().join("herdr");
        std::fs::write(&log, "").unwrap();
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\037' \"$a\" >> '{log}'; done; printf '\\n' >> '{log}'\ncase \"$1 $2\" in\n  'agent list') echo '{{\"result\":{{\"agents\":{agents}}}}}';;\n  'pane split') echo '{{\"result\":{{\"pane\":{{\"pane_id\":\"w9:p2\"}}}}}}';;\n  *) echo '{{\"result\":{{\"type\":\"ok\"}}}}';;\nesac\n",
                log = log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeHerdr { bin: bin.to_string_lossy().into_owned(), log, _dir: dir }
    }

    impl FakeHerdr {
        fn env(&self) -> impl Fn(&str) -> Option<String> + '_ {
            move |name| match name {
                "HERDR_ENV" => Some("1".to_string()),
                "HERDR_PANE_ID" => Some("w9:p1".to_string()),
                "HERDR_BIN_PATH" => Some(self.bin.clone()),
                "HERDR_WORKSPACE_ID" => Some("w9".to_string()),
                _ => None,
            }
        }

        fn calls(&self) -> Vec<Vec<String>> {
            std::fs::read_to_string(&self.log).unwrap().lines().map(|line| line.split('\u{1f}').filter(|a| !a.is_empty()).map(String::from).collect()).collect()
        }
    }

    fn options(fake: &Fake, cwd: &str) -> Options {
        Options { port: fake.port, session: None, session_file: None, cwd: cwd.to_string() }
    }

    fn to_strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn outside_herdr_the_launcher_refuses_without_touching_anything() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let options = Options { port: 1, session: None, session_file: None, cwd: "/".to_string() };
        assert_eq!(launch_in_herdr(&|_| None, &options), Err(Failure::NotHerdr));
        // HERDR_ENV 가 1 이 아니거나 창 번호가 비어도 같다.
        let half = |name: &str| match name {
            "HERDR_ENV" => Some("1".to_string()),
            "HERDR_BIN_PATH" => Some("/nonexistent/herdr".to_string()),
            _ => Some(String::new()),
        };
        assert_eq!(launch_in_herdr(&half, &options), Err(Failure::NotHerdr));
    }

    #[test]
    fn the_agents_own_session_file_opens_beside_it_in_a_right_split() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let (server, herdr) = (fake_server(), fake_herdr("[]"));
        let mut options = options(&server, "/elsewhere");
        options.session_file = Some("/tmp/dir/../x y.jsonl".to_string());
        let launched = launch_in_herdr(&herdr.env(), &options).unwrap();
        assert_eq!(launched, Launched { focused: false, pane: "w9:p2".to_string(), session: Some(SESSION.to_string()), started_server: false });
        assert!(server.requests.lock().unwrap().contains(&"/api/sessions/resolve?path=%2Ftmp%2Fx%20y.jsonl".to_string()), "{:?}", server.requests.lock().unwrap());
        let calls = herdr.calls();
        assert_eq!(calls.iter().find(|a| a[1] == "split").unwrap(), &to_strings(&["pane", "split", "w9:p1", "--direction", "right", "--cwd", "/elsewhere"]));
        let run = calls.iter().find(|a| a[1] == "run").unwrap();
        assert_eq!(run[2], "w9:p2");
        assert!(run[3].ends_with(&format!("'tui' '--url' 'http://127.0.0.1:{}' '--session' {}", server.port, shell_word(SESSION))), "{}", run[3]);
    }

    #[test]
    fn without_a_session_file_the_most_recent_session_of_the_working_folder_opens() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let (server, herdr) = (fake_server(), fake_herdr("[]"));
        *server.list.lock().unwrap() = format!(r#"[{{"id":"{SESSION}","cwd":"/project"}}]"#);
        assert_eq!(launch_in_herdr(&herdr.env(), &options(&server, "/project")).unwrap().session.as_deref(), Some(SESSION));
        let other = launch_in_herdr(&herdr.env(), &options(&server, "/no-sessions-here")).unwrap();
        assert_eq!(other.session, None, "no match falls back to the session list");
        let last_run = herdr.calls().into_iter().rfind(|a| a[1] == "run").unwrap();
        assert!(!last_run[3].contains("--session"), "{}", last_run[3]);
    }

    #[test]
    fn an_existing_docent_pane_in_the_same_workspace_is_focused_instead_of_splitting_again() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let server = fake_server();
        let herdr = fake_herdr(r#"[{"agent":"docent","pane_id":"w8:p3","workspace_id":"w8"},{"agent":"docent","pane_id":"w9:p4","workspace_id":"w9"}]"#);
        let launched = launch_in_herdr(&herdr.env(), &options(&server, "/project")).unwrap();
        assert_eq!((launched.focused, launched.pane.as_str()), (true, "w9:p4"));
        let calls = herdr.calls();
        assert!(calls.iter().all(|a| a[1] != "split"));
        assert_eq!(calls.last().unwrap(), &to_strings(&["agent", "focus", "w9:p4"]));
    }

    #[test]
    fn shell_words_survive_quotes_so_session_ids_reach_docent_tui_unchanged() {
        assert_eq!(shell_word("a'b c"), r"'a'\''b c'");
    }

    #[test]
    fn in_a_tty_without_split_the_launcher_opens_in_place_otherwise_it_splits() {
        assert!(should_open_in_place(false, true));
        assert!(!should_open_in_place(true, true));
        assert!(!should_open_in_place(false, false));
    }

    #[test]
    fn in_place_spawns_docent_tui_in_the_working_folder_and_returns_its_exit_code() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let server = fake_server();
        let mut options = options(&server, "/elsewhere");
        options.session_file = Some("/tmp/x.jsonl".to_string());
        let calls = RefCell::new(Vec::new());
        let spawn = |args: &[String], cwd: &Path| {
            calls.borrow_mut().push((args.to_vec(), cwd.to_path_buf()));
            Ok(3)
        };
        let launched = launch_in_place(&options, &spawn).unwrap();
        assert_eq!(launched, 3);
        assert_eq!(*calls.borrow(), vec![(to_strings(&["tui", "--url", &format!("http://127.0.0.1:{}", server.port), "--session", SESSION]), PathBuf::from("/elsewhere"))]);
    }

    #[test]
    fn in_the_same_folder_a_persons_session_wins_over_an_automatic_one_listed_earlier() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let server = fake_server();
        let pick = || {
            let seen = RefCell::new(Vec::new());
            launch_in_place(&options(&server, "/project"), &|args, _| {
                *seen.borrow_mut() = args.to_vec();
                Ok(0)
            })
            .unwrap();
            let args = seen.into_inner();
            args.iter().position(|a| a == "--session").map(|i| args[i + 1].clone())
        };
        *server.list.lock().unwrap() = r#"[{"id":"auto","cwd":"/project","auto":"bot"},{"id":"mine","cwd":"/project"}]"#.to_string();
        assert_eq!(pick().as_deref(), Some("mine"));
        *server.list.lock().unwrap() = r#"[{"id":"auto","cwd":"/project","auto":"bot"}]"#.to_string();
        assert_eq!(pick().as_deref(), Some("auto"), "an automatic session is still used when it is the only one");
    }
}

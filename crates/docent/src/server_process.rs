//! 백그라운드 서버 켜기, 끄기, 브라우저 열기(`app/server-process.mjs`, ADR 0057). `start`, `stop`, `open`, `herdr`, `__respawn` 이 같이 쓴다.
//! 켤 때는 이 명령과 떨어진 프로세스(POSIX 는 새 세션, Windows 는 창 없는 분리 프로세스)로 띄워 터미널을 닫아도 서버가 남게 한다.
//! 끌 때는 `/api/health` 가 알려 준 프로세스 번호로 신호를 보낸다. HTTP 로 서버를 끄는 길은 두지 않는다.
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use docent_core::i18n::{t, t_with};
use docent_core::js::{self, JsValue};
use docent_server::settings::{self, Settings, process_env};

use crate::cli::{lang, parse_options};

const START_WAIT: Duration = Duration::from_secs(15);
const STOP_WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(300);

/// `127.0.0.1:port` 에서 JSON 을 가져온다. 2xx 가 아니거나 시간 안에 못 받거나 JSON 이 아니면 None.
/// HTTP/1.0 으로 물어 응답이 chunked 로 오지 않게 한다. ponytail: 이 모양(로컬 JSON GET)만 안다. 더 필요하면 HTTP 클라이언트 크레이트를 붙인다.
pub fn get_json(port: u16, path: &str, timeout: Duration) -> Option<JsValue> {
    json(port, &format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"), timeout)
}

/// 빈 객체를 보낸다.
pub fn post_json(port: u16, path: &str, timeout: Duration) -> Option<JsValue> {
    json(port, &format!("POST {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"), timeout)
}

fn json(port: u16, request: &str, timeout: Duration) -> Option<JsValue> {
    let deadline = Instant::now() + timeout;
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), timeout).ok()?;
    stream.write_all(request.as_bytes()).ok()?;
    let (mut raw, mut buf) = (Vec::new(), [0u8; 8192]);
    loop {
        let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
        stream.set_read_timeout(Some(left)).ok()?;
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(_) => return None,
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n")?;
    head.lines().next()?.split(' ').nth(1).filter(|code| code.starts_with('2'))?;
    js::parse(body).ok()
}

/// 그 포트의 도슨트 서버가 `/api/health` 로 알려 준 것.
pub struct Health {
    /// 0.23 이전 서버는 알려 주지 않는다.
    pub pid: Option<u32>,
}

pub fn health_of(port: u16) -> Option<Health> {
    let health = get_json(port, "/api/health", Duration::from_secs(1))?;
    if !health.get("app").as_str().is_some_and(|app| app.to_utf8_lossy() == "vibecoder-docent") {
        return None;
    }
    let pid = match health.get("pid") {
        // 0 과 i32 를 넘는 값은 kill(2) 에서 프로세스 묶음 전체를 뜻한다.
        JsValue::Number(n) if n.fract() == 0.0 && (2.0..=f64::from(i32::MAX)).contains(n) => Some(*n as u32),
        _ => None,
    };
    Some(Health { pid })
}

/// 서버가 떠 있으면 Some. 0.17 이전 서버는 `/api/health` 가 없어 세션 목록 응답으로 알아본다.
pub fn server_at(port: u16) -> Option<Health> {
    health_of(port).or_else(|| get_json(port, "/api/sessions", Duration::from_secs(15)).filter(|v| v.as_array().is_some()).map(|_| Health { pid: None }))
}

/// `DOCENT_HOME`(없으면 `~/.docent`)의 `server.log`.
pub fn server_log() -> Result<PathBuf, String> {
    Ok(settings::docent_home(&process_env)?.join("server.log"))
}

/// 포트: `flag`, 환경변수 `DOCENT_PORT`, (`use_config` 면) config.json 의 port, 4747 차례. 1~65535 정수만 받는다.
pub fn port_from(flag: Option<&str>, use_config: bool) -> Result<u16, String> {
    let env = |name: &str| if name == "DOCENT_PORT" && flag.is_some() { flag.map(str::to_string) } else { process_env(name) };
    let home = settings::docent_home(&process_env)?;
    let config = if use_config { fs::read_to_string(home.join("config.json")).ok().and_then(|text| js::parse(&text).ok()) } else { None };
    let port_error = || t(lang(), "cli.port_error").to_string();
    let settings = Settings::resolve(&env, home, config.unwrap_or_else(|| JsValue::object([]))).map_err(|_| port_error())?;
    if settings.port == 0 { Err(port_error()) } else { Ok(settings.port) }
}

pub struct Started {
    pub started: bool,
    pub url: String,
    pub log: PathBuf,
}

fn tail(log: &PathBuf) -> String {
    let text = fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(5)..].join("\n")
}

#[cfg(unix)]
fn detach(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: fork 뒤 exec 앞에서 setsid 만 부른다(async-signal-safe).
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

#[cfg(windows)]
fn detach(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    // DETACHED_PROCESS | CREATE_NO_WINDOW. ponytail: 0.x 의 WMI 경로(OpenSSH 작업 개체 밖에서 띄우기)는 P6 윈도 시험 때 붙인다.
    cmd.creation_flags(0x0000_0008 | 0x0800_0000);
    keep_handles();
}

/// 이 명령이 받은 손잡이(부른 쪽의 출력 통로 등)를 서버에 물려주지 않는다. 물려주면 서버가 도는 동안 통로가 닫히지 않아, 출력을 받아 읽는 AI 에이전트가 끝없이 기다린다.
/// 서버의 표준 입출력은 std 가 띄울 때 따로 복사해 물려준다.
/// ponytail: std 에는 물려줄 손잡이를 고르는 안정된 길이 없어 가능한 번호를 훑는다(4 의 배수, 없는 번호는 실패하고 만다). `raw_attribute` 가 안정되면 바꾼다.
#[cfg(windows)]
fn keep_handles() {
    use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
    for value in (4..0x1_0000usize).step_by(4) {
        // SAFETY: 표시만 바꾼다. 없는 손잡이면 0 을 돌려주고 아무 일도 하지 않는다.
        unsafe { SetHandleInformation(value as HANDLE, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// 서버를 백그라운드로 켠다. 이미 켜져 있으면 그대로 둔다. `args` 는 `--host`, `--peer` 처럼 서버에 넘길 나머지 옵션이다.
pub fn start_server(port: u16, args: &[String]) -> Result<Started, String> {
    let url = format!("http://127.0.0.1:{port}/");
    let log = server_log()?;
    if server_at(port).is_some() {
        return Ok(Started { started: false, url, log });
    }
    if let Some(dir) = log.parent() {
        fs::create_dir_all(dir).map_err(|e| t_with(lang(), "cli.server.log_dir_failed", &[("path", &dir.display().to_string()), ("error", &e.to_string())]))?;
    }
    let file = OpenOptions::new().create(true).append(true).open(&log).map_err(|e| t_with(lang(), "cli.server.log_file_failed", &[("path", &log.display().to_string()), ("error", &e.to_string())]))?;
    let exe = std::env::current_exe().map_err(|e| t_with(lang(), "cli.exe_unknown", &[("error", &e.to_string())]))?;
    let mut cmd = Command::new(exe);
    let err = file.try_clone().map_err(|e| e.to_string())?;
    cmd.args(["--no-open", "--port"]).arg(port.to_string()).args(args).stdin(Stdio::null()).stdout(file).stderr(err);
    detach(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| t_with(lang(), "cli.server.spawn_failed", &[("error", &e.to_string())]))?;
    let deadline = Instant::now() + START_WAIT;
    while child.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
        sleep(POLL);
        if health_of(port).is_some() {
            return Ok(Started { started: true, url, log });
        }
    }
    let last = tail(&log);
    Err(t_with(lang(), "cli.server.start_failed", &[("log", &log.display().to_string()), ("tail", &if last.is_empty() { String::new() } else { format!("\n{last}") })]))
}

pub enum Stopped {
    NotRunning,
    /// 0.23 이전 서버라 프로세스 번호를 알 수 없다.
    NoPid,
    Stopped,
    /// 껐지만 다른 프로세스 번호로 다시 켜졌다(launchd 같은 서비스 관리자).
    Restarted,
}

#[cfg(unix)]
fn terminate(pid: u32) -> Result<(), String> {
    // SAFETY: kill(2) 은 정수 둘만 받는다.
    if unsafe { libc::kill(pid as i32, libc::SIGTERM) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) { Ok(()) } else { Err(error.to_string()) }
}

#[cfg(windows)]
fn terminate(pid: u32) -> Result<(), String> {
    // Node 의 process.kill 처럼 바로 끝낸다. 이미 없으면 taskkill 이 실패하지만 아래 기다림이 끝을 확인한다.
    let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    Ok(())
}

#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    // SAFETY: 신호 0 은 존재 확인만 한다.
    unsafe { libc::kill(pid as i32, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().any(|w| w == pid.to_string()))
}

/// 이 프로세스가 도슨트인지. 다른 계정이 포트를 먼저 잡고 엉뚱한 프로세스 번호를 알려 줄 수 있다.
/// 0.x 는 node 로 도는 `docent.mjs` 라 명령줄 전체를 본다. Windows 는 실행 파일 이름만 본다.
fn is_docent(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    let line = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    #[cfg(all(unix, not(target_os = "linux")))]
    let line = Command::new("/bin/ps").args(["-p", &pid.to_string(), "-o", "args="]).output().map(|out| out.stdout).unwrap_or_default();
    #[cfg(windows)]
    let line = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]).output().map(|out| out.stdout).unwrap_or_default();
    let line = String::from_utf8_lossy(&line).to_lowercase();
    line.contains("docent") || (cfg!(windows) && line.contains("node.exe"))
}

/// 그 포트의 서버를 끈다. 프로세스 번호는 `/api/health` 에서 읽는다.
pub fn stop_server(port: u16) -> Result<Stopped, String> {
    let Some(health) = server_at(port) else { return Ok(Stopped::NotRunning) };
    let Some(pid) = health.pid.filter(|pid| is_docent(*pid)) else { return Ok(Stopped::NoPid) };
    terminate(pid)?;
    wait_stopped(port, pid)
}

/// 프로세스 `pid` 의 서버가 꺼지기를 기다린다. 다른 프로세스 번호로 다시 켜지면 `Restarted`.
pub fn wait_stopped(port: u16, pid: u32) -> Result<Stopped, String> {
    let deadline = Instant::now() + STOP_WAIT;
    while Instant::now() < deadline {
        sleep(POLL);
        match health_of(port) {
            None => return Ok(Stopped::Stopped),
            Some(now) if now.pid != Some(pid) => return Ok(Stopped::Restarted),
            Some(_) => {}
        }
    }
    Err(t_with(lang(), "cli.server.stop_timeout", &[("pid", &pid.to_string()), ("seconds", &STOP_WAIT.as_secs().to_string())]))
}

/// 서버가 `wait` 안에 `/api/health` 에 답하면 true.
pub fn wait_started(port: u16, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        sleep(POLL);
        if health_of(port).is_some() {
            return true;
        }
    }
    false
}

/// `--port` 값과 서버에 넘길 나머지 옵션(`--host`, `--peer`)으로 나눈다. 포트가 틀리면 메시지를 찍고 2.
fn start_args(command: &str, args: &[String], extra: &[&str]) -> Result<(u16, Vec<String>), ExitCode> {
    let usage = t(lang(), match command {
        "start" => "cli.server.start_usage",
        "open" => "cli.server.open_usage",
        _ => "cli.server.stop_usage",
    });
    let mut known = vec!["--port"];
    known.extend_from_slice(extra);
    let parsed = parse_options(command, usage, args, &known, &[])?;
    let port = port_from(parsed.value("--port"), true).map_err(|message| {
        eprintln!("docent {command}: {message}");
        ExitCode::from(2)
    })?;
    let rest = parsed.values.iter().filter(|(name, _)| name != "--port").flat_map(|(name, value)| [name.clone(), value.clone()]).collect();
    Ok((port, rest))
}

/// `docent start [--port N] [--host H] [--peer 이름=URL ...]`
pub fn start(args: &[String]) -> ExitCode {
    let (port, rest) = match start_args("start", args, &["--host", "--peer"]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    // 계획 §2: 서비스 정의가 있고 옵션이 없고 다른 DOCENT_PORT/DOCENT_HOME 이 없으면 서비스를 켠다. 그 밖에는 떼어 낸 프로세스다.
    if let Some(code) = crate::service::start_managed(port, !args.is_empty()) {
        return code;
    }
    match start_server(port, &rest) {
        Ok(result) if result.started => {
            println!("docent: {}", t_with(lang(), "cli.server.started", &[("url", &result.url), ("log", &result.log.display().to_string())]));
            ExitCode::SUCCESS
        }
        Ok(result) => {
            println!("docent: {}", t_with(lang(), "cli.already_running", &[("url", &result.url)]));
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("docent start: {message}");
            ExitCode::FAILURE
        }
    }
}

/// `docent restart [--port N]`: 서비스가 감독하는 서버는 그 서비스로 다시 켜고(등록은 그대로), 아니면 끄고 다시 켠다.
pub fn restart(args: &[String]) -> ExitCode {
    let port = match start_args("stop", args, &[]) {
        Ok((port, _)) => port,
        Err(code) => return code,
    };
    if let Some(code) = crate::service::restart_managed(port) {
        return code;
    }
    let stopped = stop(args);
    if stopped != ExitCode::SUCCESS {
        return stopped;
    }
    start(args)
}

/// `docent stop [--port N]`
pub fn stop(args: &[String]) -> ExitCode {
    let (port, _) = match start_args("stop", args, &[]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let url = format!("http://127.0.0.1:{port}/");
    if let Some(code) = crate::service::stop_managed(port) {
        return code;
    }
    match stop_server(port) {
        Ok(Stopped::NoPid) => {
            eprintln!("docent stop: {}", t_with(lang(), "cli.server.no_pid", &[("url", &url)]));
            ExitCode::FAILURE
        }
        Ok(Stopped::NotRunning) => {
            println!("docent: {}", t_with(lang(), "cli.server.not_running", &[("url", &url)]));
            ExitCode::SUCCESS
        }
        Ok(Stopped::Restarted) => {
            println!("docent: {}", t_with(lang(), "cli.server.restarted", &[("url", &url)]));
            ExitCode::SUCCESS
        }
        Ok(Stopped::Stopped) => {
            println!("docent: {}", t_with(lang(), "cli.server.stopped", &[("url", &url)]));
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("docent stop: {message}");
            ExitCode::FAILURE
        }
    }
}

/// `docent open [--port N]`: 켜 둔 서버의 화면을 브라우저로 연다.
pub fn open(args: &[String]) -> ExitCode {
    let (port, _) = match start_args("open", args, &[]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let url = format!("http://127.0.0.1:{port}/");
    if server_at(port).is_none() {
        eprintln!("docent open: {}", t_with(lang(), "cli.server.open_not_running", &[("url", &url)]));
        return ExitCode::FAILURE;
    }
    docent_server::open_browser(&url);
    println!("docent: {}", t_with(lang(), "cli.server.opened", &[("url", &url)]));
    ExitCode::SUCCESS
}

/// `docent __respawn --wait-pid N [--port N] [--host H] [--peer 이름=URL ...]`(숨김): 업데이트 교체 스크립트가 부른다.
/// 옛 서버(N)가 끝나기를 60초까지 기다린 뒤 `start` 와 같이 서버를 켠다. 부르는 쪽 약속은 슬라이스 C(업데이트)가 정한다.
pub fn respawn(args: &[String]) -> ExitCode {
    let usage = t(lang(), "cli.server.respawn_usage");
    let parsed = match parse_options("__respawn", usage, args, &["--wait-pid", "--port", "--host", "--peer"], &[]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let Some(pid) = parsed.value("--wait-pid").and_then(|v| v.parse::<u32>().ok()) else {
        eprintln!("docent __respawn: {}\n{usage}", t(lang(), "cli.server.wait_pid"));
        return ExitCode::from(2);
    };
    let port = match port_from(parsed.value("--port"), true) {
        Ok(port) => port,
        Err(message) => {
            eprintln!("docent __respawn: {message}");
            return ExitCode::from(2);
        }
    };
    let rest: Vec<String> = parsed.values.iter().filter(|(name, _)| name == "--host" || name == "--peer").flat_map(|(name, value)| [name.clone(), value.clone()]).collect();
    let deadline = Instant::now() + Duration::from_secs(60);
    while pid_alive(pid) && Instant::now() < deadline {
        sleep(POLL);
    }
    match start_server(port, &rest) {
        Ok(_) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("docent __respawn: {message}");
            ExitCode::FAILURE
        }
    }
}

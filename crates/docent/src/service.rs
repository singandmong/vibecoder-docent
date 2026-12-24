//! `docent service install|uninstall|status`와 `start`/`stop` 의 서비스 분기(계획 §2, ADR 0089 1절).
//! macOS 는 LaunchAgent, Linux 는 systemd 사용자 유닛, Windows 는 `HKCU\...\Run` 로그인 시작. 관리자 권한은 쓰지 않는다.
//! 실제 등록 명령(launchctl, systemctl, loginctl, reg)은 전부 `Runner` 뒤에 있다. 시험은 디버그 빌드에서만 듣는 환경변수로 가짜 실행기를 쓴다:
//! `DOCENT_TEST_SERVICE_FAKE=<기록 파일>`(명령을 실행하지 않고 한 줄씩 적는다), `DOCENT_TEST_SERVICE_OUT=<글>`(가짜 명령의 stdout), `DOCENT_TEST_PLATFORM=macos|linux|windows`.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use docent_core::i18n::{t, t_with};
use docent_server::settings::{Env, os_home, process_env};

use crate::cli::{lang, parse_options};
use crate::server_process::{Stopped, health_of, port_from, server_at, server_log, start_server, stop_server, wait_started, wait_stopped};

pub const DEFAULT_LABEL: &str = "com.vibecoder.docent";
const UNIT: &str = "docent.service";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "Docent";
const START_WAIT: Duration = Duration::from_secs(15);

/// 디버그 빌드에서만 시험 환경변수를 듣는다. 릴리스 빌드는 늘 None.
fn test_env(name: &str) -> Option<String> {
    if cfg!(debug_assertions) { process_env(name) } else { None }
}

pub struct Out {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// 등록 명령 실행기. 프로그램과 인자 목록만 받는다(셸 없음).
pub trait Runner {
    fn run(&self, program: &str, args: &[&str]) -> Out;
}

struct System;

impl Runner for System {
    fn run(&self, program: &str, args: &[&str]) -> Out {
        match Command::new(program).args(args).stdin(Stdio::null()).output() {
            Ok(o) => Out { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into_owned(), stderr: String::from_utf8_lossy(&o.stderr).into_owned() },
            Err(e) => Out { ok: false, stdout: String::new(), stderr: e.to_string() },
        }
    }
}

/// 명령을 실행하지 않고 기록 파일에 한 줄씩 적는다. 모든 명령이 성공하고 `out` 을 stdout 으로 돌려준다.
struct Fake {
    log: PathBuf,
    out: String,
}

impl Runner for Fake {
    fn run(&self, program: &str, args: &[&str]) -> Out {
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&self.log) {
            let _ = writeln!(file, "{program} {}", args.join(" "));
        }
        Out { ok: true, stdout: self.out.clone(), stderr: String::new() }
    }
}

fn faked() -> bool {
    test_env("DOCENT_TEST_SERVICE_FAKE").is_some()
}

pub fn runner() -> Box<dyn Runner> {
    match test_env("DOCENT_TEST_SERVICE_FAKE") {
        Some(log) => Box::new(Fake { log: PathBuf::from(log), out: test_env("DOCENT_TEST_SERVICE_OUT").unwrap_or_default() }),
        None => Box::new(System),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Platform {
    Mac,
    Linux,
    Windows,
}

pub fn platform() -> Platform {
    match test_env("DOCENT_TEST_PLATFORM").as_deref().unwrap_or(std::env::consts::OS) {
        "macos" => Platform::Mac,
        "windows" => Platform::Windows,
        _ => Platform::Linux,
    }
}

/// `DOCENT_SERVICE_LABEL`, 없으면 `com.vibecoder.docent`. 파일 이름과 서비스 이름에 쓰이므로 영문, 숫자, `.`, `_`, `-` 만 받는다(경로 이탈 방지).
pub fn label(env: Env) -> Result<String, String> {
    let label = env("DOCENT_SERVICE_LABEL").filter(|l| !l.is_empty()).unwrap_or_else(|| DEFAULT_LABEL.to_string());
    if label.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
        Ok(label)
    } else {
        Err(t(lang(), "cli.service.bad_label").to_string())
    }
}

#[cfg(unix)]
fn uid() -> u32 {
    // SAFETY: getuid 는 인자도 실패도 없다.
    unsafe { libc::getuid() }
}

#[cfg(not(unix))]
fn uid() -> u32 {
    0
}

fn domain() -> String {
    format!("gui/{}", uid())
}

/// 서비스 정의 파일. Windows 는 파일이 아니라 레지스트리 값이라 없다.
pub fn definition_path(p: Platform, home: &Path, label: &str) -> Option<PathBuf> {
    match p {
        Platform::Mac => Some(home.join("Library/LaunchAgents").join(format!("{label}.plist"))),
        Platform::Linux => Some(home.join(".config/systemd/user").join(UNIT)),
        Platform::Windows => None,
    }
}

/// 서비스 관리자에 이 정의를 부르는 이름(`service uninstall` 이 내리는 이름).
fn own_name(p: Platform, label: &str) -> String {
    if p == Platform::Linux { UNIT.to_string() } else { label.to_string() }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn unxml(s: &str) -> String {
    s.replace("&quot;", "\"").replace("&gt;", ">").replace("&lt;", "<").replace("&amp;", "&")
}

/// macOS LaunchAgent. KeepAlive 와 AbandonProcessGroup 은 늘 true 다(교체 스크립트가 서버의 프로세스 그룹 밖에서 돈다).
pub fn plist(label: &str, exe: &Path, env: &[(String, String)], log: &Path) -> String {
    let log = xml(&log.to_string_lossy());
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n");
    s += &format!("\t<key>Label</key>\n\t<string>{}</string>\n", xml(label));
    s += &format!("\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}</string>\n\t\t<string>--no-open</string>\n\t</array>\n", xml(&exe.to_string_lossy()));
    s += "\t<key>EnvironmentVariables</key>\n\t<dict>\n";
    for (key, value) in env {
        s += &format!("\t\t<key>{}</key>\n\t\t<string>{}</string>\n", xml(key), xml(value));
    }
    s += "\t</dict>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\t<true/>\n\t<key>AbandonProcessGroup</key>\n\t<true/>\n";
    s += &format!("\t<key>StandardOutPath</key>\n\t<string>{log}</string>\n\t<key>StandardErrorPath</key>\n\t<string>{log}</string>\n");
    s + "</dict>\n</plist>\n"
}

/// systemd 따옴표 안의 글: `\`, `"` 는 역슬래시로, `%` 는 `%%` 로.
fn sd_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%"))
}

fn sd_unquote(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            '%' => {
                chars.next();
                out.push('%');
            }
            c => out.push(c),
        }
    }
    out
}

/// Linux systemd 사용자 유닛(Restart=always).
pub fn unit(exe: &Path, env: &[(String, String)], log: &Path) -> String {
    let mut s = format!("[Unit]\nDescription=Vibecoder Docent\n\n[Service]\nExecStart={} --no-open\n", sd_quote(&exe.to_string_lossy()));
    for (key, value) in env {
        s += &format!("Environment={}\n", sd_quote(&format!("{key}={value}")));
    }
    let log = log.to_string_lossy();
    s + &format!("Restart=always\nRestartSec=2\nStandardOutput=append:{log}\nStandardError=append:{log}\n\n[Install]\nWantedBy=default.target\n")
}

/// Windows 로그인 때 실행할 명령(레지스트리 값).
pub fn run_value(exe: &Path, port: Option<&str>) -> String {
    format!("\"{}\" start{}", exe.display(), port.map_or(String::new(), |p| format!(" --port {p}")))
}

fn plist_env(text: &str, key: &str) -> Option<String> {
    let rest = &text[text.find(&format!("<key>{key}</key>"))?..];
    let start = rest.find("<string>")? + "<string>".len();
    let len = rest[start..].find("</string>")?;
    Some(unxml(&rest[start..start + len]))
}

/// 우리가 쓰는 모양의 plist 에서 `Label` 과 `ProgramArguments[0]` 을 읽는다. 어느 쪽이든 없으면 None.
pub fn plist_program(text: &str) -> Option<(String, String)> {
    let rest = &text[text.find("<key>ProgramArguments</key>")?..];
    let rest = &rest[rest.find("<array>")?..];
    let start = rest.find("<string>")? + "<string>".len();
    let len = rest[start..].find("</string>")?;
    Some((plist_env(text, "Label")?, unxml(&rest[start..start + len])))
}

const BUNDLE_EXE: &str = ".app/Contents/MacOS/docent";

/// 앱 번들 안에서 실행 중일 때의 등록 규칙(계획 §8 P5). 이미 알맞게 등록돼 있으면 건너뛴다는 한 줄을 돌려주고, 등록해야 하면 None.
/// 정의가 없거나, 있어도 다른 `.app` 의 docent 를 가리키면 등록한다. 같은 경로이거나 번들 밖 경로(`~/.local/bin` 등)면 그대로 둔다. 다른 라벨 파일은 읽지 않는다.
fn bundle_skip(p: Platform, home: &Path, label: &str, exe: &Path) -> Option<String> {
    let mine = exe.to_string_lossy();
    if p != Platform::Mac || !mine.ends_with(BUNDLE_EXE) {
        return None;
    }
    let (found, program) = plist_program(&fs::read_to_string(definition_path(p, home, label)?).ok()?)?;
    if found != label {
        return None;
    }
    if program == mine {
        Some(format!("docent: {}", t_with(lang(), "cli.service.same_app", &[("program", &program)])))
    } else if !program.ends_with(BUNDLE_EXE) {
        Some(format!("docent: {}", t_with(lang(), "cli.service.other_docent", &[("program", &program)])))
    } else {
        None
    }
}

fn unit_env(text: &str, key: &str) -> Option<String> {
    let prefix = format!("Environment=\"{key}=");
    text.lines().find_map(|line| line.strip_prefix(&prefix)?.strip_suffix('"').map(sd_unquote))
}

/// 설치된 서비스 정의에서 읽은 것.
pub struct Defined {
    pub label: String,
    pub path: PathBuf,
    pub port: Option<String>,
    pub docent_home: Option<String>,
}

pub fn defined(p: Platform, home: &Path, label: &str) -> Option<Defined> {
    let path = definition_path(p, home, label)?;
    let text = fs::read_to_string(&path).ok()?;
    let get = |key: &str| if p == Platform::Mac { plist_env(&text, key) } else { unit_env(&text, key) };
    Some(Defined { label: label.to_string(), port: get("DOCENT_PORT"), docent_home: get("DOCENT_HOME"), path })
}

/// 계획 §2: 서비스 정의가 있고, `--port/--host/--peer` 옵션이 없고, 정의와 다른 `DOCENT_PORT`/`DOCENT_HOME` 이 주어지지 않았을 때만 서비스를 켠다.
pub fn use_service(def: &Defined, has_options: bool, env: Env) -> bool {
    let given = |name: &str| env(name).filter(|v| !v.is_empty());
    !has_options && given("DOCENT_PORT").is_none_or(|p| def.port.as_deref() == Some(&p)) && given("DOCENT_HOME").is_none_or(|h| def.docent_home.as_deref() == Some(&h))
}

/// PATH 에서 실행 파일 하나를 찾는다.
fn find_in_path(name: &str, path: &str) -> Option<PathBuf> {
    std::env::split_paths(path).map(|dir| dir.join(name)).find(|file| is_executable(file))
}

fn is_executable(file: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        file.is_file()
    }
}

/// 서비스 환경(ADR 0089): 감독 표시, 이름, 설치 때 정한 포트와 홈, omp 절대 경로, 넓힌 PATH, UTF-8 로케일. 비밀값은 넣지 않는다.
pub fn service_env(label: &str, home: &Path, env: Env) -> (Vec<(String, String)>, Option<PathBuf>) {
    let path = env("PATH").unwrap_or_default();
    let omp = match env("OMP_BIN").filter(|b| !b.is_empty()) {
        Some(bin) if bin.contains('/') || bin.contains('\\') => Some(PathBuf::from(bin)),
        Some(bin) => find_in_path(&bin, &path),
        None => find_in_path("omp", &path),
    };
    let mut dirs: Vec<PathBuf> = ["/.local/bin", "/.bun/bin"].iter().map(|d| PathBuf::from(format!("{}{d}", home.display()))).collect();
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].map(PathBuf::from));
    dirs.extend(omp.iter().filter_map(|o| o.parent().map(Path::to_path_buf)));
    dirs.extend(["tailscale", "herdr", "node", "bun", "claude", "codex"].iter().filter_map(|n| find_in_path(n, &path)?.parent().map(Path::to_path_buf)));
    dirs.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from));
    let mut seen: Vec<PathBuf> = vec![];
    for dir in dirs {
        if !seen.contains(&dir) {
            seen.push(dir);
        }
    }
    let mut pairs = vec![("DOCENT_SUPERVISED".to_string(), "1".to_string()), ("DOCENT_SERVICE_LABEL".to_string(), label.to_string())];
    for name in ["DOCENT_PORT", "DOCENT_HOME", "CLAUDE_BIN", "CODEX_BIN"] {
        pairs.extend(env(name).filter(|v| !v.is_empty()).map(|v| (name.to_string(), v)));
    }
    pairs.extend(omp.iter().map(|o| ("OMP_BIN".to_string(), o.to_string_lossy().into_owned())));
    pairs.push(("PATH".to_string(), std::env::join_paths(&seen).map_or_else(|_| path.clone(), |p| p.to_string_lossy().into_owned())));
    pairs.push(("LANG".to_string(), "en_US.UTF-8".to_string()));
    (pairs, omp)
}

/// 등록에 쓰는 값 묶음.
pub struct Ctx {
    pub home: PathBuf,
    pub exe: PathBuf,
    pub log: PathBuf,
    pub label: String,
    pub port: u16,
    pub env: Vec<(String, String)>,
}

/// 이 프로세스 번호를 감독하는 서비스 이름(macOS `launchctl list` 의 PID 열, Linux `systemctl --user status <pid>`).
pub fn managing(r: &dyn Runner, p: Platform, pid: u32) -> Option<String> {
    match p {
        Platform::Mac => {
            let list = r.run("launchctl", &["list"]);
            let pid = pid.to_string();
            list.ok.then(|| list.stdout.lines().find_map(|line| match line.split_whitespace().collect::<Vec<_>>()[..] {
                [first, _, label] if first == pid => Some(label.to_string()),
                _ => None,
            }))?
        }
        Platform::Linux => {
            // 사용자 유닛이면 아무거나 되는 게 아니다(gnome-terminal-server, tmux 도 유닛이다). 그 유닛의 MainPID 가 이 pid 이고, docent.service 이거나 DOCENT_SUPERVISED 를 가진 것만이다.
            let status = r.run("systemctl", &["--user", "status", &pid.to_string()]);
            let first = status.stdout.lines().find(|l| !l.trim().is_empty())?;
            let unit = status.ok.then(|| first.split_whitespace().find(|word| word.ends_with(".service")).map(String::from))??;
            let main = r.run("systemctl", &["--user", "show", "-p", "MainPID", "--value", &unit]);
            if !main.ok || main.stdout.trim() != pid.to_string() {
                return None;
            }
            let environment = r.run("systemctl", &["--user", "show", "-p", "Environment", "--value", &unit]);
            let supervised = environment.ok && environment.stdout.contains("DOCENT_SUPERVISED=") && !environment.stdout.contains("DOCENT_SUPERVISED=0");
            (unit == UNIT || supervised).then_some(unit)
        }
        Platform::Windows => None,
    }
}

/// `docent restart` 의 서비스 분기. 서버를 감독하는 서비스가 있으면 그 관리자로 다시 켠다(정의와 등록은 그대로). 못 찾으면 None(끄고 켜기).
pub fn restart_managed(port: u16) -> Option<ExitCode> {
    let pid = health_of(port)?.pid?;
    let (r, p) = (runner(), platform());
    let name = managing(&*r, p, pid)?;
    let url = format!("http://127.0.0.1:{port}/");
    let out = match p {
        Platform::Mac => r.run("launchctl", &["kickstart", "-k", &format!("{}/{name}", domain())]),
        _ => r.run("systemctl", &["--user", "restart", &name]),
    };
    if !out.ok {
        eprintln!("docent restart: {}", t_with(lang(), "cli.service.start_failed", &[("error", out.stderr.trim())]));
        return Some(ExitCode::FAILURE);
    }
    if !faked() && !(wait_stopped(port, pid).is_ok() && wait_started(port, START_WAIT)) {
        let log = server_log().map_or(String::new(), |log| log.display().to_string());
        eprintln!("docent restart: {}", t_with(lang(), "cli.service.no_answer", &[("seconds", &START_WAIT.as_secs().to_string()), ("log", &log)]));
        return Some(ExitCode::FAILURE);
    }
    println!("docent: {}", t_with(lang(), "cli.service.restarted", &[("url", &url), ("name", &name)]));
    Some(ExitCode::SUCCESS)
}

/// 이번 로그인 동안 서비스를 멈춘다. 정의 파일은 그대로다.
fn stop_service(r: &dyn Runner, p: Platform, name: &str) -> Result<(), String> {
    let out = match p {
        Platform::Mac => r.run("launchctl", &["bootout", &format!("{}/{name}", domain())]),
        _ => r.run("systemctl", &["--user", "stop", name]),
    };
    if out.ok { Ok(()) } else { Err(t_with(lang(), "cli.service.stop_failed", &[("name", name), ("error", out.stderr.trim())])) }
}

/// 서비스 정의를 서비스 관리자에 올리고 켠다.
fn launch(r: &dyn Runner, p: Platform, def: &Defined) -> Result<(), String> {
    let out = match p {
        Platform::Mac => {
            let target = format!("{}/{}", domain(), def.label);
            let kicked = r.run("launchctl", &["kickstart", &target]);
            if kicked.ok { kicked } else { r.run("launchctl", &["bootstrap", &domain(), &def.path.to_string_lossy()]) }
        }
        _ => r.run("systemctl", &["--user", "start", UNIT]),
    };
    if out.ok { Ok(()) } else { Err(t_with(lang(), "cli.service.start_failed", &[("error", out.stderr.trim())])) }
}

/// `docent start` 의 서비스 분기. 조건이 안 맞으면 None(떼어 낸 프로세스로 켠다).
pub fn start_managed(port: u16, has_options: bool) -> Option<ExitCode> {
    let home = os_home(&process_env)?;
    let p = platform();
    let label = match label(&process_env) {
        Ok(label) => label,
        Err(message) => {
            eprintln!("docent start: {message}");
            return Some(ExitCode::from(2));
        }
    };
    let def = defined(p, &home, &label)?;
    if !use_service(&def, has_options, &process_env) {
        return None;
    }
    // 서비스는 정의의 DOCENT_PORT 로 듣는다. 환경변수가 없으면 지금 계산한 포트가 아니라 그 포트를 확인하고 안내한다.
    let port = def.port.as_deref().and_then(|port| port.parse().ok()).unwrap_or(port);
    let url = format!("http://127.0.0.1:{port}/");
    if server_at(port).is_some() {
        println!("docent: {}", t_with(lang(), "cli.already_running", &[("url", &url)]));
        return Some(ExitCode::SUCCESS);
    }
    let log = server_log().ok()?;
    if let Err(message) = launch(&*runner(), p, &def) {
        eprintln!("docent start: {message}");
        return Some(ExitCode::FAILURE);
    }
    if !faked() && !wait_started(port, START_WAIT) {
        eprintln!("docent start: {}", t_with(lang(), "cli.service.no_answer", &[("seconds", &START_WAIT.as_secs().to_string()), ("log", &log.display().to_string())]));
        return Some(ExitCode::FAILURE);
    }
    println!("docent: {}", t_with(lang(), "cli.service.started", &[("url", &url), ("log", &log.display().to_string())]));
    Some(ExitCode::SUCCESS)
}

/// `docent stop` 의 서비스 분기. `/api/health` 의 pid 를 감독하는 서비스를 찾으면 그 이름으로 멈춘다. 못 찾으면 None(SIGTERM 경로).
pub fn stop_managed(port: u16) -> Option<ExitCode> {
    let pid = health_of(port)?.pid?;
    let (r, p) = (runner(), platform());
    let name = managing(&*r, p, pid)?;
    let url = format!("http://127.0.0.1:{port}/");
    let stopped = stop_service(&*r, p, &name).and_then(|()| wait_stopped(port, pid).map(|_| ()));
    Some(match stopped {
        Ok(()) => {
            println!("docent: {}", t_with(lang(), "cli.service.stopped", &[("url", &url), ("name", &name)]));
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("docent stop: {message}");
            ExitCode::FAILURE
        }
    })
}

/// 등록을 거절하는 경우(ADR 0089): 마운트한 DMG 나 AppTranslocation 의 실행 파일, 도슨트가 아닌 프로그램이나 다른 서비스의 도슨트가 이미 그 포트에서 듣고 있을 때.
/// `docent start` 처럼 아무도 감독하지 않는 도슨트가 듣고 있으면 참: 끄고 서비스로 넘겨받는다(ADR 0159).
fn refuse(r: &dyn Runner, p: Platform, c: &Ctx) -> Result<bool, String> {
    let exe = c.exe.to_string_lossy();
    if exe.contains("/AppTranslocation/") {
        return Err(t_with(lang(), "cli.service.translocated", &[("exe", &exe)]));
    }
    if exe.starts_with("/Volumes/") {
        return Err(t_with(lang(), "cli.service.volume", &[("exe", &exe)]));
    }
    if TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], c.port)), Duration::from_millis(500)).is_ok() {
        let pid = health_of(c.port).and_then(|h| h.pid);
        let supervisor = pid.and_then(|pid| managing(r, p, pid));
        // Windows 의 등록은 로그인할 때만 켠다. 켜져 있는 서버는 그대로 둔다.
        if pid.is_some() && supervisor.is_none() && (p == Platform::Windows || pid.is_some_and(runs_here)) {
            return Ok(p != Platform::Windows);
        }
        if supervisor.as_deref() != Some(own_name(p, &c.label).as_str()) {
            return Err(port_busy(c.port, supervisor.as_deref()));
        }
    }
    Ok(false)
}

/// 이 번호가 이 컴퓨터의 도슨트인지. 포트가 다른 컴퓨터나 컨테이너로 이어져 있으면 그쪽 번호라, 여기서 끄면 엉뚱한 프로그램이 꺼진다.
fn runs_here(pid: u32) -> bool {
    Command::new("ps").args(["-p", &pid.to_string(), "-o", "comm="]).output().is_ok_and(|o| Path::new(String::from_utf8_lossy(&o.stdout).trim()).file_name().is_some_and(|name| name.to_string_lossy().starts_with("docent")))
}

fn port_busy(port: u16, supervisor: Option<&str>) -> String {
    let by = supervisor.map_or(String::new(), |name| t_with(lang(), "cli.service.supervised_by", &[("name", name)]));
    t_with(lang(), "cli.service.port_busy", &[("port", &port.to_string()), ("by", &by)])
}

/// 정의 파일을 쓴다. 폴더를 못 만들거나 파일을 못 쓰면(읽기 전용 볼륨, 권한) 그 사실을 이유로 알린다.
fn write_definition(path: &Path, text: &str, log: &Path) -> Result<(), String> {
    let hint = |e: &std::io::Error| match e.kind() {
        std::io::ErrorKind::ReadOnlyFilesystem => t(lang(), "cli.service.read_only"),
        std::io::ErrorKind::PermissionDenied => t(lang(), "cli.service.no_permission"),
        _ => "",
    };
    for dir in [path.parent(), log.parent()].into_iter().flatten() {
        fs::create_dir_all(dir).map_err(|e| t_with(lang(), "cli.service.dir_failed", &[("path", &dir.display().to_string()), ("error", &e.to_string()), ("hint", hint(&e))]))?;
    }
    fs::write(path, text).map_err(|e| t_with(lang(), "cli.service.write_failed", &[("path", &path.display().to_string()), ("error", &e.to_string()), ("hint", hint(&e))]))
}

fn must(out: Out, what: &str) -> Result<(), String> {
    if out.ok { Ok(()) } else { Err(format!("{what}: {}", out.stderr.trim())) }
}

/// 서비스를 등록하고 켠다. 끝난 모양을 줄 목록으로 돌려준다. 등록하지 못하면 정의를 예전대로(없었으면 없게) 되돌리고, 넘겨받으려고 끈 서버는 다시 켠다.
pub fn install(r: &dyn Runner, p: Platform, c: &Ctx) -> Result<Vec<String>, String> {
    let take_over = refuse(r, p, c)?;
    let path = definition_path(p, &c.home, &c.label);
    let before = path.as_ref().and_then(|path| fs::read(path).ok());
    let mut stopped = false;
    // 서비스 관리자가 정의를 받아들인 뒤에만 부른다. 등록할 수 없는 컴퓨터에서 잘 돌던 서버를 끄지 않는다.
    let mut make_room = || {
        if take_over {
            if !matches!(stop_server(c.port)?, Stopped::Stopped | Stopped::NotRunning) {
                return Err(port_busy(c.port, None));
            }
            stopped = true;
        }
        Ok(())
    };
    let result = define(r, p, c, take_over, &mut make_room);
    let Err(mut message) = result else { return result };
    if p == Platform::Linux {
        let _ = r.run("systemctl", &["--user", "disable", "--now", UNIT]);
    }
    match (path, before) {
        (Some(path), Some(before)) => drop(fs::write(path, before)),
        _ => drop(remove_definition(p, &c.home, &c.label)),
    }
    if p == Platform::Linux {
        let _ = r.run("systemctl", &["--user", "daemon-reload"]);
    }
    if stopped && let Err(again) = start_server(c.port, &[]) {
        message = format!("{message}\n{again}");
    }
    Err(message)
}

/// 지금 환경으로 등록한다. `docent service install` 과 `docent setup` 이 같이 쓴다. Windows 의 로그인 시작은 다음 로그인부터라 지금 것은 여기서 켠다.
pub fn register(home: &Path, label: &str, port: u16) -> Result<Vec<String>, String> {
    let (r, p, c) = (runner(), platform(), context(home, label, port)?);
    if let Some(line) = bundle_skip(p, &c.home, &c.label, &c.exe) {
        // 등록은 돼 있지만 멈춰 있으면(`docent stop`) 켠다.
        if let Some(def) = defined(p, home, label).filter(|_| !faked() && server_at(port).is_none()) {
            launch(&*r, p, &def)?;
        }
        return Ok(vec![line]);
    }
    let mut lines = install(&*r, p, &c)?;
    if p == Platform::Windows && !faked() {
        // 등록은 됐다. 켜지지 않은 이유는 따로 알린다.
        lines.extend(start_server(port, &[]).err());
    }
    Ok(lines)
}

/// `make_room` 은 켜져 있는 서버를 넘겨받는 일이다. 관리자가 응답하는 것을 본 뒤, 새로 켜기 직전에 부른다.
fn define(r: &dyn Runner, p: Platform, c: &Ctx, take_over: bool, make_room: &mut dyn FnMut() -> Result<(), String>) -> Result<Vec<String>, String> {
    let mut lines = vec![];
    match p {
        Platform::Mac => {
            let path = definition_path(p, &c.home, &c.label).ok_or(t(lang(), "cli.service.no_home"))?;
            write_definition(&path, &plist(&c.label, &c.exe, &c.env, &c.log), &c.log)?;
            if take_over {
                // 로그인 화면이 없는 접속(SSH)에서는 이 영역이 없어 등록할 수 없다.
                must(r.run("launchctl", &["print", &domain()]), t(lang(), "cli.service.bootstrap_failed"))?;
            }
            make_room()?;
            // 이미 올라와 있으면 내리고 다시 올린다(다시 등록). 없을 때의 실패는 무시한다.
            let _ = r.run("launchctl", &["bootout", &format!("{}/{}", domain(), c.label)]);
            must(r.run("launchctl", &["bootstrap", &domain(), &path.to_string_lossy()]), t(lang(), "cli.service.bootstrap_failed"))?;
            lines.push(format!("docent: {}", t_with(lang(), "cli.service.launch_agent", &[("label", &c.label), ("path", &path.display().to_string())])));
        }
        Platform::Linux => {
            let path = definition_path(p, &c.home, &c.label).ok_or(t(lang(), "cli.service.no_home"))?;
            write_definition(&path, &unit(&c.exe, &c.env, &c.log), &c.log)?;
            must(r.run("systemctl", &["--user", "daemon-reload"]), t(lang(), "cli.service.reload_failed"))?;
            make_room()?;
            must(r.run("systemctl", &["--user", "enable", "--now", UNIT]), t(lang(), "cli.service.enable_failed"))?;
            lines.push(format!("docent: {}", t_with(lang(), "cli.service.systemd", &[("unit", UNIT), ("path", &path.display().to_string())])));
            lines.extend(linger_note(r));
        }
        Platform::Windows => {
            let port = c.env.iter().find(|(k, _)| k == "DOCENT_PORT").map(|(_, v)| v.as_str());
            must(r.run("reg", &["add", RUN_KEY, "/v", RUN_NAME, "/t", "REG_SZ", "/d", &run_value(&c.exe, port), "/f"]), t(lang(), "cli.service.reg_failed"))?;
            lines.push(format!("docent: {}", t(lang(), "cli.service.windows")));
        }
    }
    Ok(lines)
}

/// Linux 로그아웃 뒤에도 돌려면 lingering 이 필요하다. 꺼져 있으면 켜는 줄을 알려 준다(우리가 켜지는 않는다).
fn linger_note(r: &dyn Runner) -> Option<String> {
    let user = process_env("USER").or_else(|| process_env("LOGNAME"))?;
    let out = r.run("loginctl", &["show-user", &user, "--property=Linger"]);
    (!out.stdout.contains("Linger=yes")).then(|| t_with(lang(), "cli.service.linger", &[("user", &user)]))
}

/// 서비스를 내리고 정의를 지운다. 이미 없으면 없다고 알린다.
pub fn uninstall(r: &dyn Runner, p: Platform, home: &Path, label: &str) -> Result<Vec<String>, String> {
    let removed = match p {
        Platform::Mac => {
            let _ = r.run("launchctl", &["bootout", &format!("{}/{label}", domain())]);
            remove_definition(p, home, label)?
        }
        Platform::Linux => {
            let _ = r.run("systemctl", &["--user", "disable", "--now", UNIT]);
            let removed = remove_definition(p, home, label)?;
            if removed {
                let _ = r.run("systemctl", &["--user", "daemon-reload"]);
            }
            removed
        }
        Platform::Windows => r.run("reg", &["delete", RUN_KEY, "/v", RUN_NAME, "/f"]).ok,
    };
    let name = own_name(p, label);
    Ok(vec![format!("docent: {}", t_with(lang(), if removed { "cli.service.removed" } else { "cli.service.none" }, &[("name", &name)]))])
}

fn remove_definition(p: Platform, home: &Path, label: &str) -> Result<bool, String> {
    let Some(path) = definition_path(p, home, label).filter(|path| path.exists()) else { return Ok(false) };
    fs::remove_file(&path).map_err(|e| t_with(lang(), "cli.service.remove_failed", &[("path", &path.display().to_string()), ("error", &e.to_string())]))?;
    Ok(true)
}

/// 정의가 있는지, 서비스 관리자가 켜 두었는지, 서버가 떠 있는지. 정의가 없으면 (줄, false).
fn status(r: &dyn Runner, p: Platform, home: &Path, label: &str, port: u16) -> (Vec<String>, bool) {
    let name = own_name(p, label);
    let (registered, detail) = match p {
        Platform::Windows => (r.run("reg", &["query", RUN_KEY, "/v", RUN_NAME]).ok, t(lang(), "cli.service.windows_detail").to_string()),
        _ => {
            let path = definition_path(p, home, label);
            (path.as_ref().is_some_and(|path| path.exists()), path.map_or_else(String::new, |path| path.display().to_string()))
        }
    };
    if !registered {
        return (vec![t_with(lang(), "cli.service.unregistered", &[("name", &name)]), t(lang(), "cli.service.register_hint").to_string()], false);
    }
    let mut lines = vec![t_with(lang(), "cli.service.registered", &[("name", &name)]), t_with(lang(), "cli.service.definition", &[("detail", &detail)])];
    let state = match p {
        Platform::Mac => {
            let list = r.run("launchctl", &["list"]);
            list.stdout.lines().find_map(|line| match line.split_whitespace().collect::<Vec<_>>()[..] {
                [pid, _, l] if l == label => Some(if pid == "-" { t(lang(), "cli.service.loaded_stopped").to_string() } else { t_with(lang(), "cli.service.running", &[("pid", pid)]) }),
                _ => None,
            })
        }
        Platform::Linux => {
            let active = r.run("systemctl", &["--user", "is-active", UNIT]);
            Some(format!("systemd: {}", active.stdout.trim()))
        }
        Platform::Windows => None,
    };
    lines.push(t_with(lang(), "cli.service.state", &[("state", &state.unwrap_or_else(|| t(lang(), "cli.service.not_loaded").to_string()))]));
    if p == Platform::Linux {
        lines.extend(linger_note(r));
    }
    let url = format!("http://127.0.0.1:{port}/");
    lines.push(match server_at(port) {
        Some(_) => t_with(lang(), "cli.service.server_on", &[("url", &url)]),
        None => t_with(lang(), "cli.service.server_off", &[("url", &url)]),
    });
    (lines, true)
}

pub fn run(args: &[String]) -> ExitCode {
    let sub = args.first().map(String::as_str);
    let usage = t(lang(), "cli.service.usage");
    if let Err(code) = parse_options("service", usage, args.get(1..).unwrap_or_default(), &[], &[]) {
        return code;
    }
    if !matches!(sub, Some("install" | "uninstall" | "status")) {
        let problem = sub.map_or_else(|| t(lang(), "cli.subcommand_needed").to_string(), |s| t_with(lang(), "cli.subcommand_unknown", &[("name", s)]));
        eprintln!("docent service: {problem}\n{usage}");
        return ExitCode::from(2);
    }
    let Some(home) = os_home(&process_env) else {
        eprintln!("docent service: {}", t(lang(), "cli.no_home"));
        return ExitCode::FAILURE;
    };
    let port = match port_from(None, true) {
        Ok(port) => port,
        Err(message) => {
            eprintln!("docent service: {message}");
            return ExitCode::from(2);
        }
    };
    let label = match label(&process_env) {
        Ok(label) => label,
        Err(message) => {
            eprintln!("docent service: {message}");
            return ExitCode::from(2);
        }
    };
    let (r, p) = (runner(), platform());
    let result = match sub {
        // 처음 언어 정하기(ADR 0095 1절)는 서비스를 등록하기 전에. DMG 앱이 이 명령만 부르는 길도 여기서 정해진다.
        Some("install") => crate::install_omp::ensure_language().and_then(|_| register(&home, &label, port)),
        Some("uninstall") => uninstall(&*r, p, &home, &label),
        _ => {
            let (lines, registered) = status(&*r, p, &home, &label, port);
            println!("{}", lines.join("\n"));
            return if registered { ExitCode::SUCCESS } else { ExitCode::FAILURE };
        }
    };
    match result {
        Ok(lines) => {
            println!("{}", lines.join("\n"));
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("docent service: {message}");
            ExitCode::FAILURE
        }
    }
}

/// 지금 환경(포트, 홈, omp, PATH)으로 등록 값을 만든다. omp 를 못 찾으면 알리고 그대로 간다.
fn context(home: &Path, label: &str, port: u16) -> Result<Ctx, String> {
    let exe = std::env::current_exe().map_err(|e| t_with(lang(), "cli.exe_unknown", &[("error", &e.to_string())]))?;
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    let (env, omp) = service_env(label, home, &process_env);
    if omp.is_none() && docent_server::tools::found().is_empty() {
        eprintln!("docent service: {}", t(lang(), "cli.no_tool"));
    }
    Ok(Ctx { home: home.to_path_buf(), exe, log: server_log()?, label: label.to_string(), port, env })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    struct Rec {
        calls: RefCell<Vec<String>>,
        out: String,
        /// 명령 줄에 이 글이 들어 있으면 `out` 대신 이 stdout 을 답한다.
        by: Vec<(&'static str, &'static str)>,
        fail: &'static str,
    }

    impl Rec {
        fn new(out: &str) -> Self {
            Rec { calls: RefCell::default(), out: out.to_string(), by: vec![], fail: "" }
        }
    }

    impl Runner for Rec {
        fn run(&self, program: &str, args: &[&str]) -> Out {
            let line = format!("{program} {}", args.join(" "));
            let ok = self.fail.is_empty() || !line.contains(self.fail);
            let stdout = self.by.iter().find(|(needle, _)| line.contains(needle)).map_or_else(|| self.out.clone(), |(_, out)| (*out).to_string());
            self.calls.borrow_mut().push(line);
            Out { ok, stdout, stderr: if ok { String::new() } else { "denied".to_string() } }
        }
    }

    #[test]
    fn label_is_limited_to_safe_characters() {
        let env = |value: &'static str| move |name: &str| (name == "DOCENT_SERVICE_LABEL").then(|| value.to_string());
        assert_eq!(label(&env("")).unwrap(), DEFAULT_LABEL);
        assert_eq!(label(&env("ai.docent_2-x")).unwrap(), "ai.docent_2-x");
        for bad in ["../x", "a/b", "a b", "a\\b", "한글", "a:b", "x\n"] {
            assert!(label(&env(bad)).is_err(), "{bad:?}");
        }
    }

    fn pairs() -> Vec<(String, String)> {
        [("DOCENT_SUPERVISED", "1"), ("DOCENT_PORT", "4801"), ("PATH", "/a:/b & c"), ("LANG", "en_US.UTF-8")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn ctx(home: &Path, port: u16) -> Ctx {
        Ctx { home: home.to_path_buf(), exe: PathBuf::from("/opt/docent/docent"), log: home.join(".docent/server.log"), label: "com.vibecoder.docent".into(), port, env: pairs() }
    }

    /// `refuse` 와 같은 연결 확인으로 고른다(bind 성공은 아무도 안 듣는다는 뜻이 아니다).
    fn free_port() -> u16 {
        for _ in 0..100 {
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            if TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(200)).is_err() {
                return port;
            }
        }
        panic!("빈 포트를 찾지 못했어요");
    }

    #[test]
    fn launch_agent_definition_is_exact() {
        let text = plist("com.vibecoder.docent", Path::new("/opt/docent/docent"), &pairs(), Path::new("/h/.docent/server.log"));
        let expected = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>com.vibecoder.docent</string>
	<key>ProgramArguments</key>
	<array>
		<string>/opt/docent/docent</string>
		<string>--no-open</string>
	</array>
	<key>EnvironmentVariables</key>
	<dict>
		<key>DOCENT_SUPERVISED</key>
		<string>1</string>
		<key>DOCENT_PORT</key>
		<string>4801</string>
		<key>PATH</key>
		<string>/a:/b &amp; c</string>
		<key>LANG</key>
		<string>en_US.UTF-8</string>
	</dict>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<true/>
	<key>AbandonProcessGroup</key>
	<true/>
	<key>StandardOutPath</key>
	<string>/h/.docent/server.log</string>
	<key>StandardErrorPath</key>
	<string>/h/.docent/server.log</string>
</dict>
</plist>
"#;
        assert_eq!(text, expected);
        assert_eq!(plist_env(&text, "PATH").as_deref(), Some("/a:/b & c"));
        assert_eq!(plist_env(&text, "DOCENT_HOME"), None);
    }

    #[test]
    fn bundle_rule_registers_or_leaves_the_definition_alone() {
        let text = plist("com.vibecoder.docent", Path::new("/Applications/A.app/Contents/MacOS/docent"), &pairs(), Path::new("/h/log"));
        assert_eq!(plist_program(&text), Some(("com.vibecoder.docent".into(), "/Applications/A.app/Contents/MacOS/docent".into())));
        assert_eq!(plist_program("<key>Label</key>\n<string>x</string>"), None);

        let home = tempfile::tempdir().unwrap();
        let label = "com.vibecoder.docent";
        let path = definition_path(Platform::Mac, home.path(), label).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let skip = |exe: &str| bundle_skip(Platform::Mac, home.path(), label, Path::new(exe));
        let (a, b) = ("/Applications/A.app/Contents/MacOS/docent", "/Users/u/B.app/Contents/MacOS/docent");
        assert_eq!(skip(a), None, "no definition");
        for (defined, exe, skipped) in [(a, a, true), (b, a, false), ("/Users/u/.local/bin/docent", a, true), (a, "/Users/u/.local/bin/docent", false)] {
            fs::write(&path, plist(label, Path::new(defined), &pairs(), Path::new("/h/log"))).unwrap();
            assert_eq!(skip(exe).is_some(), skipped, "{defined} vs {exe}");
        }
        fs::write(&path, plist("other.label", Path::new(b), &pairs(), Path::new("/h/log"))).unwrap();
        assert_eq!(skip(a), None, "a definition for another label is not ours");
        assert_eq!(bundle_skip(Platform::Linux, home.path(), label, Path::new(a)), None);
    }

    #[test]
    fn systemd_unit_is_exact_and_round_trips_quoting() {
        let env = vec![("DOCENT_SUPERVISED".to_string(), "1".to_string()), ("PATH".to_string(), "/a b:/50%\"q\"".to_string())];
        let text = unit(Path::new("/opt/my docent/docent"), &env, Path::new("/h/.docent/server.log"));
        let expected = "[Unit]\nDescription=Vibecoder Docent\n\n[Service]\nExecStart=\"/opt/my docent/docent\" --no-open\nEnvironment=\"DOCENT_SUPERVISED=1\"\nEnvironment=\"PATH=/a b:/50%%\\\"q\\\"\"\nRestart=always\nRestartSec=2\nStandardOutput=append:/h/.docent/server.log\nStandardError=append:/h/.docent/server.log\n\n[Install]\nWantedBy=default.target\n";
        assert_eq!(text, expected);
        assert_eq!(unit_env(&text, "PATH").as_deref(), Some("/a b:/50%\"q\""));
    }

    #[test]
    fn windows_login_command_carries_the_port() {
        assert_eq!(run_value(Path::new(r"C:\Docent\docent.exe"), Some("4801")), r#""C:\Docent\docent.exe" start --port 4801"#);
        assert_eq!(run_value(Path::new("docent.exe"), None), r#""docent.exe" start"#);
    }

    #[test]
    fn start_uses_the_service_only_for_a_plain_start_that_matches_the_definition() {
        let def = Defined { label: "l".into(), path: PathBuf::new(), port: Some("4801".into()), docent_home: None };
        let env = |vars: &'static [(&'static str, &'static str)]| move |name: &str| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string());
        // (옵션 있음, 환경변수) -> 서비스를 켜는가
        let table: [(bool, &'static [(&str, &str)], bool); 8] = [
            (false, &[], true),
            (true, &[], false),
            (false, &[("DOCENT_PORT", "4801")], true),
            (false, &[("DOCENT_PORT", "4747")], false),
            (false, &[("DOCENT_PORT", "")], true),
            (false, &[("DOCENT_HOME", "/tmp/other")], false),
            (false, &[("DOCENT_HOME", "")], true),
            (true, &[("DOCENT_PORT", "4801")], false),
        ];
        for (options, vars, expected) in table {
            assert_eq!(use_service(&def, options, &env(vars)), expected, "options={options} vars={vars:?}");
        }
        let with_home = Defined { docent_home: Some("/d".into()), ..def };
        assert!(use_service(&with_home, false, &env(&[("DOCENT_HOME", "/d")])));
        assert!(!use_service(&with_home, false, &env(&[("DOCENT_PORT", "1")])));
    }

    #[test]
    // launchd·systemd 정의는 유닉스 호스트 경로(`:` 구분 PATH, `/` 구분)를 쓴다. Windows 러너에서는 `C:\` 가 갈라진다.
    #[cfg(unix)]
    fn service_env_pins_supervision_omp_and_a_widened_path_without_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("tools");
        fs::create_dir_all(&bin).unwrap();
        let omp = bin.join("omp");
        fs::write(&omp, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&omp, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let vars = [("PATH", bin.to_string_lossy().into_owned()), ("DOCENT_PORT", "4801".into()), ("TYPESAFE_API_KEY", "never-print".into()), ("DOCENT_TELEGRAM_TOKEN", "never-print".into())];
        let env = |name: &str| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone());
        let (pairs, found) = service_env("ai.test", Path::new("/h"), &env);
        assert_eq!(found.as_deref(), Some(omp.as_path()));
        let get = |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("DOCENT_SUPERVISED"), Some("1"));
        assert_eq!(get("DOCENT_SERVICE_LABEL"), Some("ai.test"));
        assert_eq!(get("DOCENT_PORT"), Some("4801"));
        assert_eq!(get("DOCENT_HOME"), None);
        assert_eq!(get("OMP_BIN"), Some(omp.to_str().unwrap()));
        assert_eq!(get("LANG"), Some("en_US.UTF-8"));
        let path = get("PATH").unwrap();
        for part in ["/h/.local/bin", "/h/.bun/bin", "/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin", bin.to_str().unwrap(), "/usr/bin"] {
            assert!(path.split(':').any(|p| p == part), "{part} in {path}");
        }
        assert_eq!(path.split(':').filter(|p| *p == bin.to_str().unwrap()).count(), 1, "deduplicated");
        assert!(!pairs.iter().any(|(k, v)| k.contains("TYPESAFE") || k.contains("TELEGRAM") || v.contains("never-print")));
    }

    #[test]
    fn managing_service_is_found_by_the_servers_pid() {
        let launchctl = "PID\tStatus\tLabel\n-\t0\tcom.apple.thing\n4242\t0\tai.docent\n77\t0\tcom.other\n";
        assert_eq!(managing(&Rec::new(launchctl), Platform::Mac, 4242).as_deref(), Some("ai.docent"));
        assert_eq!(managing(&Rec::new(launchctl), Platform::Mac, 9), None);
        let systemd = "● docent.service - Vibecoder Docent\n     Loaded: loaded\n";
        let by = |main: &'static str, environment: &'static str| vec![("MainPID", main), ("Environment", environment)];
        let linux = |status: &str, main: &'static str, environment: &'static str| Rec { by: by(main, environment), ..Rec::new(status) };
        assert_eq!(managing(&linux(systemd, "55\n", ""), Platform::Linux, 55).as_deref(), Some("docent.service"), "our own unit needs no marker");
        assert_eq!(managing(&linux("● session-3.scope - Session 3\n", "55\n", ""), Platform::Linux, 55), None);
        // 사용자 유닛이라고 아무거나 멈추지 않는다: MainPID 가 이 pid 이고 docent.service 이거나 DOCENT_SUPERVISED 를 가진 것만이다.
        let terminal = "● gnome-terminal-server.service - GNOME Terminal Server\n";
        assert_eq!(managing(&linux(terminal, "55\n", "FOO=1 PATH=/usr/bin"), Platform::Linux, 55), None);
        assert_eq!(managing(&linux(terminal, "55\n", "DOCENT_SUPERVISED=1 PATH=/usr/bin"), Platform::Linux, 55).as_deref(), Some("gnome-terminal-server.service"));
        assert_eq!(managing(&linux(terminal, "55\n", "DOCENT_SUPERVISED=0"), Platform::Linux, 55), None);
        assert_eq!(managing(&linux(systemd, "99\n", "DOCENT_SUPERVISED=1"), Platform::Linux, 55), None, "the pid is a child of the unit, not its main process");
        assert_eq!(managing(&Rec::new(launchctl), Platform::Windows, 4242), None);
        let failing = Rec { fail: "launchctl", ..Rec::new(launchctl) };
        assert_eq!(managing(&failing, Platform::Mac, 4242), None);
    }

    #[test]
    #[cfg(unix)]
    fn install_registers_a_launch_agent_in_the_given_home_and_uninstall_removes_it() {
        let home = tempfile::tempdir().unwrap();
        let r = Rec::new("");
        let c = ctx(home.path(), free_port());
        let lines = install(&r, Platform::Mac, &c).unwrap();
        let path = home.path().join("Library/LaunchAgents/com.vibecoder.docent.plist");
        assert_eq!(fs::read_to_string(&path).unwrap(), plist(&c.label, &c.exe, &c.env, &c.log));
        assert!(lines[0].contains("com.vibecoder.docent"));
        let calls = r.calls.borrow().clone();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls[0].starts_with("launchctl bootout gui/") && calls[0].ends_with("/com.vibecoder.docent"));
        assert!(calls[1].starts_with("launchctl bootstrap gui/") && calls[1].ends_with(&path.to_string_lossy().into_owned()));
        let def = defined(Platform::Mac, home.path(), "com.vibecoder.docent").unwrap();
        assert_eq!((def.port.as_deref(), def.docent_home), (Some("4801"), None));

        let r = Rec::new("");
        let lines = uninstall(&r, Platform::Mac, home.path(), "com.vibecoder.docent").unwrap();
        assert!(!path.exists());
        assert!(lines[0].contains("지웠어요"));
        assert_eq!(r.calls.borrow().len(), 1);
        assert!(uninstall(&Rec::new(""), Platform::Mac, home.path(), "com.vibecoder.docent").unwrap()[0].contains("없어요"));
    }

    #[test]
    fn install_registers_a_systemd_user_unit_and_reports_lingering() {
        let home = tempfile::tempdir().unwrap();
        let r = Rec::new("Linger=no");
        let lines = install(&r, Platform::Linux, &ctx(home.path(), free_port())).unwrap();
        assert!(home.path().join(".config/systemd/user/docent.service").is_file());
        let calls = r.calls.borrow().clone();
        assert_eq!(&calls[..2], ["systemctl --user daemon-reload", "systemctl --user enable --now docent.service"]);
        if std::env::var_os("USER").or_else(|| std::env::var_os("LOGNAME")).is_some() {
            assert!(lines.iter().any(|l| l.contains("loginctl enable-linger")), "{lines:?}");
        }
        let lines = uninstall(&Rec::new(""), Platform::Linux, home.path(), "x").unwrap();
        assert!(lines[0].contains("docent.service"));
        assert!(!home.path().join(".config/systemd/user/docent.service").exists());
    }

    #[test]
    fn install_on_windows_writes_the_run_key_through_the_runner() {
        let home = tempfile::tempdir().unwrap();
        let r = Rec::new("");
        install(&r, Platform::Windows, &ctx(home.path(), free_port())).unwrap();
        let calls = r.calls.borrow().clone();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].starts_with(&format!("reg add {RUN_KEY} /v Docent /t REG_SZ /d")) && calls[0].contains("start --port 4801") && calls[0].ends_with("/f"), "{calls:?}");
    }

    #[test]
    fn install_refuses_a_mounted_dmg_a_busy_port_and_a_failing_launchctl_without_leaving_a_definition() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("Library/LaunchAgents/com.vibecoder.docent.plist");
        let mut c = ctx(home.path(), free_port());
        c.exe = PathBuf::from("/Volumes/Docent/Docent.app/Contents/MacOS/docent");
        let r = Rec::new("");
        assert!(install(&r, Platform::Mac, &c).unwrap_err().contains("응용 프로그램 폴더"));
        c.exe = PathBuf::from("/private/var/AppTranslocation/X/d/Docent.app/Contents/MacOS/docent");
        assert!(install(&r, Platform::Mac, &c).unwrap_err().contains("끌어냈다가 다시 끌어 넣은 뒤"));

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let busy = ctx(home.path(), listener.local_addr().unwrap().port());
        let message = install(&r, Platform::Mac, &busy).unwrap_err();
        assert!(message.contains("이미 다른 프로세스가 쓰고 있어서"), "{message}");
        assert!(!path.exists() && r.calls.borrow().is_empty(), "nothing written or run");

        let failing = Rec { fail: "bootstrap", ..Rec::new("") };
        assert!(install(&failing, Platform::Mac, &ctx(home.path(), free_port())).unwrap_err().contains("denied"));
        assert!(!path.exists(), "등록하지 못한 정의는 남지 않는다");
        // 다시 등록하다 실패하면 예전 정의가 그대로다.
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "old").unwrap();
        assert!(install(&failing, Platform::Mac, &ctx(home.path(), free_port())).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    }

    /// 다른 컴퓨터로 이어진 포트의 도슨트가 알려 준 번호는 여기서 끄지 않는다. 이 시험의 번호는 도슨트가 아닌 이 시험 자신이다.
    #[cfg(unix)]
    #[test]
    fn install_does_not_stop_a_process_that_is_not_a_docent_here() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let pid = child.id();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0u8; 2048]);
                let _ = stream.write_all(format!("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{{\"app\":\"vibecoder-docent\",\"pid\":{pid}}}").as_bytes());
            }
        });
        let home = tempfile::tempdir().unwrap();
        let message = install(&Rec::new(""), Platform::Mac, &ctx(home.path(), port)).unwrap_err();
        assert!(message.contains("이미 다른 프로세스가 쓰고 있어서") && child.try_wait().unwrap().is_none(), "{message}");
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn status_tells_registered_running_and_missing() {
        let home = tempfile::tempdir().unwrap();
        let port = free_port();
        let (lines, registered) = status(&Rec::new(""), Platform::Mac, home.path(), "com.vibecoder.docent", port);
        assert!(!registered && lines[0].contains("등록 안 됨"));
        install(&Rec::new(""), Platform::Mac, &ctx(home.path(), port)).unwrap();
        let (lines, registered) = status(&Rec::new("812\t0\tcom.vibecoder.docent\n"), Platform::Mac, home.path(), "com.vibecoder.docent", port);
        assert!(registered);
        assert!(lines.iter().any(|l| l.contains("실행 중 (프로세스 812)")) && lines.iter().any(|l| l.contains("서버: 꺼져 있어요")), "{lines:?}");
        let (lines, _) = status(&Rec::new("-\t0\tcom.vibecoder.docent\n"), Platform::Mac, home.path(), "com.vibecoder.docent", port);
        assert!(lines.iter().any(|l| l.contains("멈춰 있어요")));
        let (lines, _) = status(&Rec::new(""), Platform::Mac, home.path(), "com.vibecoder.docent", port);
        assert!(lines.iter().any(|l| l.contains("올라와 있지 않아요")));
    }

    #[test]
    fn stop_stops_the_service_that_supervises_the_servers_pid() {
        use std::io::{Read, Write};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        // 가짜 도슨트 서버: /api/health 에 pid 를 답한다. 가짜 launchctl 의 bootout 이 서버를 내린다.
        let up = Arc::new(AtomicBool::new(true));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let flag = up.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0u8; 2048]);
                if flag.load(Ordering::SeqCst) {
                    let body = r#"{"app":"vibecoder-docent","version":"1.0.0","pid":4242}"#;
                    let _ = stream.write_all(format!("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{body}").as_bytes());
                }
            }
        });
        struct Launchd(Arc<AtomicBool>, RefCell<Vec<String>>);
        impl Runner for Launchd {
            fn run(&self, program: &str, args: &[&str]) -> Out {
                let line = format!("{program} {}", args.join(" "));
                let stdout = if args == ["list"] { "4242\t0\tai.docent\n".to_string() } else { String::new() };
                if args.first() == Some(&"bootout") {
                    self.0.store(false, Ordering::SeqCst);
                }
                self.1.borrow_mut().push(line);
                Out { ok: true, stdout, stderr: String::new() }
            }
        }
        let r = Launchd(up.clone(), RefCell::default());
        let pid = health_of(port).unwrap().pid.unwrap();
        let name = managing(&r, Platform::Mac, pid).unwrap();
        assert_eq!(name, "ai.docent");
        stop_service(&r, Platform::Mac, &name).unwrap();
        assert!(wait_stopped(port, pid).is_ok());
        assert!(health_of(port).is_none());
        assert!(r.1.borrow().last().unwrap().ends_with("/ai.docent") && r.1.borrow().last().unwrap().starts_with("launchctl bootout gui/"));
    }
}

//! macOS 앱 DMG 교체(계획 §7 행 1·3), `.app` 의 `canInstall`, 휴지통 감시(P5 계약 5·6). 행 1 과 행 3 이 이 한 곳을 같이 쓴다.
//! 1~4 단계(받기, sha256, `hdiutil attach`, 서명·번들 id·버전 확인)는 부른 쪽(행 1 은 서버, 행 3 은 `docent __app-update`)에서 하고,
//! 지금 `docent` 실행 파일을 번들 밖 작업 폴더로 복사해 `docent __app-replace` 로 `setsid(2)` 새 세션에서 띄운다. 그 실행자가 5~11 단계를 한다.
//! 셸 스크립트는 없다. 외부 도구는 `/usr/bin`, `/bin` 고정 경로만 쓰고, 디버그 빌드에서만 `DOCENT_TEST_TOOL_DIR` 로 가짜 도구 폴더를 쓴다.
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use docent_core::i18n::{Lang, t, t_with};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::update::{self, Asset};

pub const BUNDLE_ID: &str = "com.vibecoder.docent";
/// 릴리스에 서명하는 고정 인증서(ADR 0098)의 요건. 서명이 있는지만 보면 아무나 만든 임시 서명도 통과한다(ADR 0160).
const APP_SIGNER: &str = "-R=identifier \"com.vibecoder.docent\" and certificate root = H\"63a2806b136867947d6d0a23eb29475e79c5690e\"";
#[cfg(target_os = "macos")]
const CLI_SIGNER: &str = "-R=identifier docent and certificate root = H\"63a2806b136867947d6d0a23eb29475e79c5690e\"";

/// 새 `docent` 실행 파일이 릴리스 인증서로 서명됐는지.
#[cfg(target_os = "macos")]
pub(crate) fn cli_signed(exe: &Path) -> bool {
    Command::new("/usr/bin/codesign").args(["--verify", "--strict", CLI_SIGNER]).arg(exe).stdin(Stdio::null()).output().is_ok_and(|out| out.status.success())
}
/// DMG 안의 앱 이름.
pub const BUNDLE_NAME: &str = "Vibecoder Docent.app";
const DEFAULT_LABEL: &str = "com.vibecoder.docent";
/// 앱과 서버가 끝나기를 기다리는 시간: 0.2초 × 150 = 30초(0.x `updater.cjs:19`, `:148-156`).
const QUIT_POLL: Duration = Duration::from_millis(200);
const QUIT_TRIES: u32 = 150;
/// 새 서버의 `/api/health` 를 기다리는 시간: 1초 × 300 = 300초(`docent update` 의 기다림과 같다).
const HEALTH_POLL: Duration = Duration::from_secs(1);
const HEALTH_TRIES: u32 = 300;
/// 행 1: 서버가 실행자를 띄운 뒤 곧바로 끝나는지 0.5초 보고 `POST /api/update` 의 200 을 다 보낼 시간을 준 뒤 서비스를 내린다.
const GRACE: Duration = Duration::from_secs(2);
const TRASH_EVERY: Duration = Duration::from_secs(60);
const TRASH_RECHECK: Duration = Duration::from_secs(30);

/// `<…>.app/Contents/MacOS/<실행 파일>` 이면 그 `.app`(0.x `installTarget` 의 정규식과 같은 모양).
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let shaped = macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && bundle.extension()? == "app";
    (shaped && bundle.parent().is_some_and(|p| p != Path::new(""))).then(|| bundle.to_path_buf())
}

/// 계획 §7 `canInstall` 의 `.app` 규칙 중 위치 부분: `/Volumes`(마운트한 DMG)나 AppTranslocation 아래가 아니고 부모 폴더에 쓸 수 있다.
/// 릴리스에 DMG 가 있는지는 부른 쪽이 본다. 부모 폴더에 임시 파일을 만들어 보므로 막는 작업이다.
pub fn target_ok(bundle: &Path) -> bool {
    let text = bundle.to_string_lossy();
    !text.starts_with("/Volumes/") && !text.contains("/AppTranslocation/") && bundle.parent().is_some_and(update::writable)
}

async fn target_ok_blocking(bundle: PathBuf) -> bool {
    tokio::task::spawn_blocking(move || target_ok(&bundle)).await.unwrap_or(false)
}

/// 지금 서버가 `.app` 안에서 돌고 있으면 그 `.app`(시작할 때 잡은 경로 기준).
pub fn running_bundle() -> Option<PathBuf> {
    update::capture_exe().and_then(bundle_of)
}

/// `/api/update` 의 `.app` 판정: `canInstall` 을 막는 이유의 카탈로그 키.
pub(crate) async fn block_reason(bundle: &Path) -> Option<&'static str> {
    (!target_ok_blocking(bundle.to_path_buf()).await).then_some("server.app_update.not_installable")
}

// ───────── 외부 도구 ─────────

/// 외부 도구 실행기. 릴리스 빌드는 고정 경로만 쓴다.
#[derive(Clone, Debug)]
pub struct Tools {
    dir: Option<PathBuf>,
}

impl Tools {
    /// 디버그 빌드에서만 `DOCENT_TEST_TOOL_DIR` 을 듣는다(`DOCENT_TEST_SERVICE_FAKE` 와 같은 방식). 실행자 프로세스도 이 환경을 물려받는다.
    pub fn system() -> Self {
        let dir = if cfg!(debug_assertions) { std::env::var_os("DOCENT_TEST_TOOL_DIR").filter(|d| !d.is_empty()).map(PathBuf::from) } else { None };
        Self { dir }
    }

    /// 시험: 도구를 모두 이 폴더에서 찾는다.
    pub fn in_dir(dir: &Path) -> Self {
        Self { dir: Some(dir.to_path_buf()) }
    }

    fn path(&self, name: &str) -> PathBuf {
        match &self.dir {
            Some(dir) => dir.join(name),
            None => Path::new(if matches!(name, "launchctl" | "ps") { "/bin" } else { "/usr/bin" }).join(name),
        }
    }

    /// 셸 없이 실행한다. 성공이면 stdout, 실패면 짧은 이유.
    pub fn run(&self, name: &str, args: &[&dyn AsRef<OsStr>]) -> std::result::Result<String, String> {
        let out = Command::new(self.path(name)).args(args.iter().map(|a| AsRef::<OsStr>::as_ref(*a))).stdin(Stdio::null()).output().map_err(|e| format!("{name}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!("{name}: {}", String::from_utf8_lossy(&out.stderr).trim()))
        }
    }
}

fn detach(tools: &Tools, mount: &Path) {
    if tools.run("hdiutil", &[&"detach", &mount]).is_err() {
        let _ = tools.run("hdiutil", &[&"detach", &"-force", &mount]);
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

// ───────── 1~4 단계 ─────────

/// 마운트까지 끝난 새 앱.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub work: PathBuf,
    pub mount: PathBuf,
    pub new_app: PathBuf,
}

/// 2~4 단계. sha256 이 어긋나면 아무 파일도 쓰지 않는다. 마운트 뒤 실패는 detach 하고 작업 폴더를 지운다. 오류 글은 `lang`.
pub fn prepare(dmg: &[u8], sha256: &str, version: &str, tools: &Tools, work_root: &Path, lang: Lang) -> Result<Prepared> {
    if update::hex(&Sha256::digest(dmg)) != sha256 {
        return Err(Error::new(502, t(lang, "server.app_update.sha_mismatch")));
    }
    let failed = |why: String| Error::new(500, t_with(lang, "server.app_update.prepare_failed_why", &[("why", &why)]));
    let work = tempfile::Builder::new().prefix("docent-app-update-").tempdir_in(work_root).map_err(|e| failed(e.to_string()))?.keep();
    let (image, mount) = (work.join("app.dmg"), work.join("mnt"));
    let attached = fs::write(&image, dmg).and_then(|()| fs::create_dir(&mount)).map_err(|e| e.to_string()).and_then(|()| {
        tools.run("hdiutil", &[&"attach", &"-nobrowse", &"-readonly", &"-mountpoint", &mount, &image]).map(drop)
    });
    if let Err(why) = attached {
        let _ = fs::remove_dir_all(&work);
        return Err(failed(why));
    }
    let new_app = mount.join(BUNDLE_NAME);
    if let Err(e) = verify(&new_app, version, tools, lang) {
        detach(tools, &mount);
        let _ = fs::remove_dir_all(&work);
        return Err(e);
    }
    Ok(Prepared { work, mount, new_app })
}

/// 4 단계: 서명, 번들 id, 버전.
fn verify(app: &Path, version: &str, tools: &Tools, lang: Lang) -> Result<()> {
    let refuse = |why: String| Error::new(500, t_with(lang, "server.app_update.refused", &[("why", &why)]));
    if !app.join("Contents/MacOS/docent").is_file() {
        return Err(refuse(t_with(lang, "server.app_update.no_bundle", &[("bundle", BUNDLE_NAME)])));
    }
    tools.run("codesign", &[&"--verify", &"--deep", &"--strict", &APP_SIGNER, &app]).map_err(|_| refuse(t(lang, "server.app_update.no_signature").into()))?;
    let plist = app.join("Contents/Info.plist");
    let read = |key: &str| tools.run("plutil", &[&"-extract", &key, &"raw", &"-o", &"-", &plist]).map(|v| v.trim().to_string()).map_err(|_| refuse(t_with(lang, "server.app_update.no_key", &[("key", key)])));
    let id = read("CFBundleIdentifier")?;
    if id != BUNDLE_ID {
        return Err(refuse(t_with(lang, "server.app_update.foreign_bundle", &[("id", &id)])));
    }
    let found = read("CFBundleShortVersionString")?;
    if found != version {
        return Err(refuse(t_with(lang, "server.app_update.version_mismatch", &[("found", &found), ("version", version)])));
    }
    Ok(())
}

// ───────── 실행자 ─────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// 행 1: 서버 실행 파일이 `.app` 안. 서비스를 내렸다 올리고 health 를 확인한다.
    Server,
    /// 행 3: 앱 메뉴에서 앱만 바꾼다. 서비스 단계와 버전 확인은 건너뛴다.
    AppOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service {
    pub label: String,
    pub plist: PathBuf,
}

/// 실행자가 받는 전부(`docent __app-replace` 의 인자).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub row: Row,
    pub bundle: PathBuf,
    pub new_app: PathBuf,
    pub mount: PathBuf,
    pub work: PathBuf,
    pub version: String,
    /// 열려 있던 앱 pid. 비어 있지 않으면 끝에서 다시 연다.
    pub app_pids: Vec<u32>,
    /// 행 1: 서비스가 없을 때 SIGTERM 을 보낼 서버 pid. 서비스가 있어도 끝나기를 기다린다.
    pub server_pid: Option<u32>,
    pub service: Option<Service>,
    pub port: u16,
    pub log: PathBuf,
}

impl Plan {
    pub fn to_args(&self) -> Vec<OsString> {
        let mut out: Vec<OsString> = vec!["--row".into(), if self.row == Row::Server { "1" } else { "3" }.into()];
        let mut pair = |k: &str, v: &OsStr| {
            out.push(k.into());
            out.push(v.to_os_string());
        };
        pair("--bundle", self.bundle.as_os_str());
        pair("--new", self.new_app.as_os_str());
        pair("--mount", self.mount.as_os_str());
        pair("--work", self.work.as_os_str());
        // `--version` 은 docent 가 하위 명령보다 먼저 버전 출력으로 읽으므로 쓰지 않는다.
        pair("--to", OsStr::new(&self.version));
        pair("--port", OsStr::new(&self.port.to_string()));
        pair("--log", self.log.as_os_str());
        for pid in &self.app_pids {
            pair("--app-pid", OsStr::new(&pid.to_string()));
        }
        if let Some(pid) = self.server_pid {
            pair("--server-pid", OsStr::new(&pid.to_string()));
        }
        if let Some(s) = &self.service {
            pair("--label", OsStr::new(&s.label));
            pair("--plist", s.plist.as_os_str());
        }
        out
    }

    pub fn from_args(args: &[String]) -> std::result::Result<Self, String> {
        let bad = || "usage: docent __app-replace --row 1|3 --bundle P --new P --mount P --work P --to V --port N --log P [--app-pid N]... [--server-pid N] [--label L --plist P]".to_string();
        if !args.len().is_multiple_of(2) {
            return Err(bad());
        }
        let (mut row, mut app_pids, mut server_pid, mut label, mut plist, mut port) = (None, vec![], None, None, None, None);
        let (mut bundle, mut new_app, mut mount, mut work, mut version, mut log) = (None, None, None, None, None, None);
        for pair in args.chunks(2) {
            let v = pair[1].clone();
            let pid = || v.parse::<u32>().ok().filter(|p| valid_pid(*p)).ok_or_else(bad);
            match pair[0].as_str() {
                "--row" => row = Some(match v.as_str() { "1" => Row::Server, "3" => Row::AppOnly, _ => return Err(bad()) }),
                "--bundle" => bundle = Some(PathBuf::from(&v)),
                "--new" => new_app = Some(PathBuf::from(&v)),
                "--mount" => mount = Some(PathBuf::from(&v)),
                "--work" => work = Some(PathBuf::from(&v)),
                "--to" => version = Some(v.clone()),
                "--log" => log = Some(PathBuf::from(&v)),
                "--port" => port = Some(v.parse::<u16>().map_err(|_| bad())?),
                "--app-pid" => app_pids.push(pid()?),
                "--server-pid" => server_pid = Some(pid()?),
                "--label" => label = Some(v.clone()),
                "--plist" => plist = Some(PathBuf::from(&v)),
                _ => return Err(bad()),
            }
        }
        let service = match (label, plist) {
            (Some(label), Some(plist)) => Some(Service { label, plist }),
            (None, None) => None,
            _ => return Err(bad()),
        };
        Ok(Self {
            row: row.ok_or_else(bad)?,
            bundle: bundle.ok_or_else(bad)?,
            new_app: new_app.ok_or_else(bad)?,
            mount: mount.ok_or_else(bad)?,
            work: work.ok_or_else(bad)?,
            version: version.ok_or_else(bad)?,
            app_pids,
            server_pid,
            service,
            port: port.ok_or_else(bad)?,
            log: log.ok_or_else(bad)?,
        })
    }
}

/// 실행자가 프로세스와 시간을 다루는 곳. 시험은 가짜로 바꾼다.
pub trait Os {
    fn alive(&self, pid: u32) -> bool;
    fn terminate(&self, pid: u32);
    fn sleep(&self, d: Duration);
    /// `/api/health` 의 (전체 버전, pid). 전체 버전은 `release`(시험판 꼬리 포함), 없는 옛 서버는 `version`.
    fn health(&self, port: u16) -> Option<(String, u32)>;
}

pub struct RealOs;

impl Os for RealOs {
    fn alive(&self, pid: u32) -> bool {
        #[cfg(unix)]
        {
            // SAFETY: 신호 0 은 존재만 확인한다. 권한이 없어도(EPERM) 살아 있는 것이다.
            unsafe { libc::kill(pid as libc::pid_t, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            false
        }
    }

    fn terminate(&self, pid: u32) {
        #[cfg(unix)]
        // SAFETY: pid 하나에 SIGTERM 만 보낸다.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
        #[cfg(not(unix))]
        let _ = pid;
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }

    fn health(&self, port: u16) -> Option<(String, u32)> {
        let mut stream = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(1)).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        stream.write_all(format!("GET /api/health HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes()).ok()?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).ok()?;
        let text = String::from_utf8_lossy(&raw);
        let json = docent_core::js::parse(text.split_once("\r\n\r\n")?.1).ok()?;
        let version = json.get("release").as_str().or_else(|| json.get("version").as_str())?.to_utf8_lossy();
        let pid = match json.get("pid") {
            docent_core::js::JsValue::Number(n) if n.fract() == 0.0 && (2.0..=f64::from(i32::MAX)).contains(n) => *n as u32,
            _ => 0,
        };
        Some((version, pid))
    }
}

/// 실행자의 기록(0.x `~/Library/Logs/Vibecoder Docent/update.log`).
struct Log<'a>(&'a Path);

impl Log<'_> {
    fn note(&self, line: &str) {
        if let Some(dir) = self.0.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(self.0) {
            let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let _ = writeln!(file, "{at} {line}");
        }
    }
}

fn wait_gone(pids: &[u32], os: &dyn Os) -> bool {
    for _ in 0..QUIT_TRIES {
        if !pids.iter().any(|&pid| os.alive(pid)) {
            return true;
        }
        os.sleep(QUIT_POLL);
    }
    !pids.iter().any(|&pid| os.alive(pid))
}

/// 9 단계와 되돌릴 때의 서버 켜기(같은 경로라 같은 명령이다): 서비스면 `launchctl bootstrap`, 아니면 그 번들의 `docent start`.
fn start_server(plan: &Plan, tools: &Tools) -> std::result::Result<(), String> {
    match &plan.service {
        Some(s) => tools.run("launchctl", &[&"bootstrap", &format!("gui/{}", uid()), &s.plist]).map(drop),
        None => {
            let docent = plan.bundle.join("Contents/MacOS/docent");
            let status = Command::new(&docent).args(["start", "--port", &plan.port.to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
            match status {
                Ok(s) if s.success() => Ok(()),
                Ok(s) => Err(format!("docent start: {s}")),
                Err(e) => Err(format!("docent start: {e}")),
            }
        }
    }
}

/// 되돌리기 전에 새로 켠 서버를 내린다.
fn stop_server(plan: &Plan, tools: &Tools, os: &dyn Os) {
    match &plan.service {
        Some(s) => {
            let _ = tools.run("launchctl", &[&"bootout", &format!("gui/{}/{}", uid(), s.label)]);
        }
        None => {
            if let Some((_, pid)) = os.health(plan.port).filter(|(_, pid)| *pid > 1) {
                os.terminate(pid);
                wait_gone(&[pid], os);
            }
        }
    }
}

fn reopen(plan: &Plan, tools: &Tools, log: &Log) {
    if !plan.app_pids.is_empty() && tools.run("open", &[&plan.bundle]).is_err() {
        log.note("could not open the app");
    }
}

/// 5~11 단계. 어느 단계가 실패해도 백업을 되돌리고(행 1 은 옛 서버를 다시 켜고), DMG 는 항상 detach 하고 작업 폴더를 지운다.
pub fn replace(plan: &Plan, tools: &Tools, os: &dyn Os) -> std::result::Result<(), String> {
    let log = Log(&plan.log);
    log.note(&format!("update to {} started ({:?})", plan.version, plan.row));
    let result = steps(plan, tools, os, &log);
    detach(tools, &plan.mount);
    let _ = fs::remove_dir_all(&plan.work);
    match &result {
        Ok(()) => log.note("update finished"),
        Err(why) => log.note(&format!("update stopped: {why}")),
    }
    result
}

fn steps(plan: &Plan, tools: &Tools, os: &dyn Os, log: &Log) -> std::result::Result<(), String> {
    let server = plan.row == Row::Server;
    let mut waiting = plan.app_pids.clone();
    // 5: 행 1 은 서비스를 내리고(없으면 서버 pid 에 SIGTERM) 열린 앱에도 SIGTERM. 행 3 은 앱이 스스로 끝난다.
    if server {
        os.sleep(GRACE);
        match &plan.service {
            Some(s) => {
                if let Err(why) = tools.run("launchctl", &[&"bootout", &format!("gui/{}/{}", uid(), s.label)]) {
                    log.note(&format!("bootout: {why}"));
                }
            }
            None => plan.server_pid.iter().for_each(|&pid| os.terminate(pid)),
        }
        plan.app_pids.iter().for_each(|&pid| os.terminate(pid));
        waiting.extend(plan.server_pid);
    }
    // 6: 30초 안에 안 끝나면 아무것도 바꾸지 않고 멈춘다. 행 1 은 서비스를 되살린다.
    let unchanged = |why: String| {
        if server && let Err(e) = start_server(plan, tools) {
            log.note(&format!("could not start the server again: {e}"));
        }
        reopen(plan, tools, log);
        Err(format!("{why}. nothing changed"))
    };
    if !wait_gone(&waiting, os) {
        return unchanged(format!("{waiting:?} did not quit in 30s"));
    }
    // 7: 같은 부모 폴더의 백업 이름으로 옮긴다.
    let name = plan.bundle.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let backup = plan.bundle.with_file_name(format!("{name}.old-{}", std::process::id()));
    if backup.exists() || !plan.new_app.is_dir() {
        return unchanged("could not back up the app".into());
    }
    if let Err(e) = fs::rename(&plan.bundle, &backup) {
        return unchanged(format!("could not back up the app: {e}"));
    }
    let restore = |why: String, started: bool| {
        log.note(&format!("failed: {why}. restoring the previous app"));
        if server && started {
            stop_server(plan, tools, os);
        }
        let _ = fs::remove_dir_all(&plan.bundle);
        if let Err(e) = fs::rename(&backup, &plan.bundle) {
            log.note(&format!("could not restore ({e}). the previous app is at {}", backup.display()));
            return Err(why);
        }
        if server && let Err(e) = start_server(plan, tools) {
            log.note(&format!("could not start the previous server: {e}"));
        }
        reopen(plan, tools, log);
        Err(why)
    };
    // 8: 복사, 서명 확인, 격리 속성 제거.
    let copied = tools
        .run("ditto", &[&plan.new_app, &plan.bundle])
        .and_then(|_| tools.run("codesign", &[&"--verify", &"--deep", &"--strict", &APP_SIGNER, &plan.bundle]))
        .and_then(|_| tools.run("xattr", &[&"-dr", &"com.apple.quarantine", &plan.bundle]));
    if let Err(why) = copied {
        return restore(why, false);
    }
    if server {
        // 9: 서비스(또는 새 번들의 docent start)로 켠다.
        if let Err(why) = start_server(plan, tools) {
            return restore(why, true);
        }
        // 10: 새 버전을 답할 때까지.
        let mut ready = false;
        for _ in 0..HEALTH_TRIES {
            if os.health(plan.port).is_some_and(|(v, _)| v == plan.version) {
                ready = true;
                break;
            }
            os.sleep(HEALTH_POLL);
        }
        if !ready {
            return restore(format!("/api/health did not report {} in {}s", plan.version, HEALTH_TRIES), true);
        }
    }
    // 11: 열려 있던 앱만 다시 연다.
    if !plan.app_pids.is_empty()
        && let Err(why) = tools.run("open", &[&plan.bundle])
    {
        return restore(why, server);
    }
    if let Err(e) = fs::remove_dir_all(&backup) {
        log.note(&format!("could not remove {}: {e}", backup.display()));
    }
    Ok(())
}

/// 새 세션(`setsid(2)`)에서 띄운다. 표준 입출력은 닫고 작업 폴더는 `/` 다.
pub fn spawn_detached(program: &Path, args: &[OsString]) -> std::io::Result<Child> {
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir("/").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: fork 뒤 exec 앞에서 setsid 만 부른다(async-signal-safe).
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    cmd.spawn()
}

/// 실행자가 곧바로 끝나는지 보는 시간. 인자 오류처럼 곧바로 실패하면 성공으로 답하지 않는다(행 1 실행자는 `GRACE` 동안 살아 있다).
const EARLY_EXIT: Duration = Duration::from_millis(500);

/// `exe`(지금 `docent`)를 작업 폴더로 복사해 `docent __app-replace` 로 띄운다. 복사·띄우기가 실패하거나 실행자가 곧바로 실패로 끝나면
/// detach 하고 작업 폴더를 지운 뒤 오류를 돌려준다(행 1 은 이때 독점권이 풀린다).
pub fn launch(plan: &Plan, tools: &Tools, exe: &Path, lang: Lang) -> Result<()> {
    let spawned = (|| -> std::result::Result<(), String> {
        let copy = plan.work.join("docent");
        fs::copy(exe, &copy).map_err(|e| e.to_string())?;
        // 복사본이 격리 속성을 물려받으면 실행이 막힐 수 있다. 속성이 없으면 실패하므로 결과는 보지 않는다.
        let _ = tools.run("xattr", &[&"-d", &"com.apple.quarantine", &copy]);
        let mut args: Vec<OsString> = vec!["__app-replace".into()];
        args.extend(plan.to_args());
        let mut child = spawn_detached(&copy, &args).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + EARLY_EXIT;
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => return Err(t_with(lang, "server.app_update.replacer_exited", &[("status", &status.to_string())])),
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    })();
    spawned.map_err(|why| {
        detach(tools, &plan.mount);
        let _ = fs::remove_dir_all(&plan.work);
        Error::new(500, t_with(lang, "server.app_update.replacer_failed_why", &[("why", &why)]))
    })
}

/// 프로세스 번호로 쓸 수 있는 값(`pid_t` 양수, 1(launchd) 제외).
pub fn valid_pid(pid: u32) -> bool {
    (2..=i32::MAX as u32).contains(&pid)
}

/// `DOCENT_SERVICE_LABEL`, 없으면 기본 라벨. `docent service` 와 같은 문자 검사(영문, 숫자, `.`, `_`, `-`)를 못 넘으면 None.
fn service_label() -> Option<String> {
    let label = std::env::var("DOCENT_SERVICE_LABEL").ok().filter(|l| !l.is_empty()).unwrap_or_else(|| DEFAULT_LABEL.to_string());
    label.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')).then_some(label)
}

/// 실행자로 복사할 지금 실행 파일. 번들 경로가 여기서 왔으므로 늘 있다(없으면 복사가 실패해 정리된다).
fn own_exe() -> &'static Path {
    update::capture_exe().unwrap_or(Path::new(""))
}

/// `ps -axo pid=,comm=` 에서 `bundle` 안 `Contents/MacOS/` 의 `docent` 아닌 프로세스(= 열린 앱).
pub fn app_pids(ps: &str, bundle: &Path, me: u32) -> Vec<u32> {
    let dir = bundle.join("Contents/MacOS");
    ps.lines()
        .filter_map(|line| {
            let (pid, comm) = line.trim().split_once(char::is_whitespace)?;
            let comm = Path::new(comm.trim());
            let pid: u32 = pid.parse().ok().filter(|p| valid_pid(*p))?;
            (pid != me && comm.parent() == Some(dir.as_path()) && comm.file_name().is_some_and(|n| n != "docent")).then_some(pid)
        })
        .collect()
}

fn update_log() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    home.join("Library/Logs/Vibecoder Docent/update.log")
}

/// DMG 내려받기 전체 시간 제한(0.x `updater.cjs:18` 과 같은 15분).
pub const DMG_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// 1 단계와 2~4 단계.
async fn fetch(asset: &Asset, version: &str, tools: &Tools, lang: Lang) -> Result<Prepared> {
    let bytes = update::download(&asset.url, update::test_mode(), DMG_TIMEOUT, lang).await.map_err(|why| Error::new(502, t_with(lang, "server.app_update.download_failed", &[("why", &why)])))?;
    let (sha256, version, tools) = (asset.sha256.clone(), version.to_string(), tools.clone());
    tokio::task::spawn_blocking(move || prepare(&bytes, &sha256, &version, &tools, &std::env::temp_dir(), lang)).await.map_err(|_| Error::new(500, t(lang, "server.app_update.prepare_failed")))?
}

/// 행 1(서버가 부른다): 1~4 단계 뒤 실행자를 띄운다. 돌아오면 `POST /api/update` 가 200 으로 답하고, 실행자가 2초(`GRACE`) 뒤 서비스를 내린다.
pub(crate) async fn start_server_row(bundle: PathBuf, asset: &Asset, version: &str, port: u16, lang: Lang) -> Result<()> {
    let tools = Tools::system();
    let me = std::process::id();
    let service = update::supervised()
        .then(service_label)
        .flatten()
        .zip(std::env::var_os("HOME"))
        .map(|(label, home)| Service { plist: PathBuf::from(home).join("Library/LaunchAgents").join(format!("{label}.plist")), label })
        .filter(|s| s.plist.is_file());
    let prepared = fetch(asset, version, &tools, lang).await?;
    // 내려받는 동안 앱이 열리거나 닫힐 수 있으므로 열린 앱은 내려받은 뒤에 찾는다.
    let ps = tools.run("ps", &[&"-axo", &"pid=,comm="]).unwrap_or_default();
    let app = app_pids(&ps, &bundle, me);
    let plan = Plan { row: Row::Server, bundle, new_app: prepared.new_app, mount: prepared.mount, work: prepared.work, version: version.to_string(), app_pids: app, server_pid: Some(me), service, port, log: update_log() };
    tokio::task::spawn_blocking(move || launch(&plan, &tools, own_exe(), lang)).await.map_err(|_| Error::new(500, t(lang, "server.app_update.replacer_failed")))?
}

/// 행 3(`docent __app-update`): 자기 번들을 대상으로 릴리스를 다시 확인하고 1~4 단계 뒤 실행자를 띄운다.
/// 반환: 바꾸기 시작한 새 버전, 이미 최신이면 None. 오류 글은 `lang`(`docent __app-update` 의 출력, 앱 대화상자가 마지막 줄을 보인다).
pub async fn start_app_only(current: &str, app_pid: Option<u32>, lang: Lang) -> Result<Option<String>> {
    let bundle = running_bundle().ok_or_else(|| Error::new(400, t(lang, "server.app_update.not_in_bundle")))?;
    if !target_ok_blocking(bundle.clone()).await {
        return Err(Error::new(403, t(lang, "server.app_update.not_installable")));
    }
    let latest = update::check_latest(current, true, lang).await?;
    if !latest.available {
        return Ok(None);
    }
    let asset = latest.app.as_ref().ok_or_else(|| Error::new(409, t(lang, latest.app_reason_key.unwrap_or("server.app_update.no_asset"))))?;
    let tools = Tools::system();
    let prepared = fetch(asset, &latest.latest, &tools, lang).await?;
    let plan = Plan {
        row: Row::AppOnly,
        bundle,
        new_app: prepared.new_app,
        mount: prepared.mount,
        work: prepared.work,
        version: latest.latest.clone(),
        app_pids: app_pid.into_iter().collect(),
        server_pid: None,
        service: None,
        port: 0,
        log: update_log(),
    };
    launch(&plan, &tools, own_exe(), lang)?;
    Ok(Some(latest.latest))
}

// ───────── 휴지통 감시 ─────────

/// 휴지통 감시가 바깥을 보는 곳. 시험은 가짜로 바꾼다.
pub trait Watch {
    fn exists(&self, path: &Path) -> bool;
    /// 이 프로세스 실행 파일의 지금 경로(macOS `proc_pidpath`).
    fn current(&self) -> Option<PathBuf>;
    fn sleep(&self, d: Duration);
    fn updating(&self) -> bool;
    /// 자기 에이전트를 내린다.
    fn bootout(&self);
}

/// 한 번 확인한다(계획 §7). 업데이트 중이거나 시작 때 잡은 경로가 있으면 아무것도 하지 않는다. 없으면 지금 경로가 휴지통 아래일 때 바로,
/// 아니면 30초 뒤 한 번 더 보고 그래도 없으면 에이전트를 내린다. 내렸으면 참.
pub fn trash_check(exe: &Path, w: &dyn Watch) -> bool {
    if w.updating() || w.exists(exe) {
        return false;
    }
    let trashed = w.current().is_some_and(|p| p.components().any(|c| matches!(c.as_os_str().to_str(), Some(".Trash" | ".Trashes"))));
    if !trashed {
        w.sleep(TRASH_RECHECK);
        if w.updating() || w.exists(exe) {
            return false;
        }
    }
    w.bootout();
    true
}

/// 1분마다 `trash_check`. 에이전트를 내리면 끝난다.
pub fn trash_watch(exe: &Path, w: &dyn Watch) {
    loop {
        w.sleep(TRASH_EVERY);
        if trash_check(exe, w) {
            return;
        }
    }
}

/// 자기 정의 파일(`<라벨>.plist`)을 지울지: 파일이 있고 `ProgramArguments[0]` 이 시작 때 잡은 실행 파일과 같을 때만(다른 경로를 가리키는 정의는 건드리지 않는다).
pub fn owns_definition(program: Option<&str>, exe: &Path) -> bool {
    program.is_some_and(|p| Path::new(p) == exe)
}

struct RealWatch {
    shutdown: Arc<tokio::sync::Notify>,
    /// 시작 때 잡은 실행 파일 경로.
    exe: &'static Path,
}

impl RealWatch {
    /// 같은 실행 파일을 가리키는 `$HOME/Library/LaunchAgents/<라벨>.plist` 를 지운다. 안 지우면 다음 로그인에 launchd 가 없는 파일을 띄우려 한다.
    fn remove_own_definition(&self, label: &str) {
        let Some(home) = std::env::var_os("HOME") else { return };
        let plist = PathBuf::from(home).join("Library/LaunchAgents").join(format!("{label}.plist"));
        let program = plist.exists().then(|| Tools::system().run("plutil", &[&"-extract", &"ProgramArguments.0", &"raw", &"-o", &"-", &plist]).ok()).flatten();
        if owns_definition(program.as_deref().map(str::trim), self.exe) {
            let _ = fs::remove_file(&plist);
        }
    }
}

impl Watch for RealWatch {
    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn current(&self) -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            let mut buf = vec![0u8; 4 * 1024];
            // SAFETY: 버퍼 길이를 그대로 넘긴다. 돌려준 길이만큼만 읽는다.
            let n = unsafe { libc::proc_pidpath(libc::getpid(), buf.as_mut_ptr().cast(), buf.len() as u32) };
            (n > 0).then(|| {
                buf.truncate(n as usize);
                PathBuf::from(String::from_utf8_lossy(&buf).into_owned())
            })
        }
        #[cfg(not(target_os = "macos"))]
        None
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }

    fn updating(&self) -> bool {
        update::updating()
    }

    /// 서비스면 정의 파일을 지우고 `launchctl bootout`(launchd 가 이 서버를 끝낸다), 아니면(또는 라벨이 이상하거나 실패하면) 이 서버를 끝낸다.
    fn bootout(&self) {
        let label = service_label().filter(|_| update::supervised());
        if let Some(label) = &label {
            self.remove_own_definition(label);
        }
        let booted = label.is_some_and(|label| Tools::system().run("launchctl", &[&"bootout", &format!("gui/{}/{label}", uid())]).is_ok());
        if !booted {
            self.shutdown.notify_one();
        }
    }
}

/// 서버 시작 때 부른다. 실행 파일이 `.app` 안일 때만 감시 스레드를 띄운다.
pub fn watch_trash_on_start(shutdown: Arc<tokio::sync::Notify>) {
    let Some(exe) = update::capture_exe().filter(|exe| bundle_of(exe).is_some()) else { return };
    std::thread::spawn(move || trash_watch(exe, &RealWatch { shutdown, exe }));
}

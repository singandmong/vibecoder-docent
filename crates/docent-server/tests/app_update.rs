//! macOS 앱 DMG 교체(계획 §7 행 1·3)를 0.x `tests/mac-updater.test.mjs` 대신 지킨다. 실제 hdiutil, codesign, launchctl, `/Applications` 는 쓰지 않는다.
//! 외부 도구는 임시 폴더의 가짜 셸 스크립트(`Tools::in_dir`)로, 프로세스와 시간은 가짜 `Os` 로 바꾼다. 가짜 도구는 부른 줄을 `calls` 에 적는다.
#![cfg(unix)]
use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use docent_core::i18n::Lang;
use docent_core::js::parse;
use docent_server::app_update::{self, BUNDLE_NAME, Os, Plan, Prepared, Row, Service, Tools, Watch, app_pids, bundle_of, launch, owns_definition, prepare, replace, spawn_detached, target_ok, trash_check};
use docent_server::update::{app_asset_name, parse_release};
use sha2::{Digest, Sha256};

const NEW: &str = "9.9.9";
const DMG: &[u8] = b"fake dmg";

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// 임시 폴더 하나에 가짜 도구, DMG 안의 새 앱(image), 설치된 옛 앱, 작업 폴더를 둔다.
struct Rig {
    _root: tempfile::TempDir,
    tools: PathBuf,
    bundle: PathBuf,
    work_root: PathBuf,
}

fn app(path: &Path, mark: &str, calls: &Path) {
    script(&path.join("Contents/MacOS/docent"), &format!("echo \"{mark}-docent $*\" >> \"{}\"\n", calls.display()));
    fs::write(path.join("Contents/Info.plist"), "<plist/>").unwrap();
    fs::write(path.join("Contents/v"), mark).unwrap();
}

fn rig() -> Rig {
    let root = tempfile::Builder::new().prefix("docent mac's update-").tempdir().unwrap();
    let tools = root.path().join("tools");
    let calls = tools.join("calls");
    // 이름별 동작: hdiutil attach 는 image 를 마운트 지점에 복사, ditto 는 cp -R, plutil 은 plist-<키> 파일의 값. fail-<이름> 이 있으면 실패.
    let body = r#"T="$(dirname "$0")"; name="$(basename "$0")"
printf '%s' "$name" >> "$T/calls"; for a in "$@"; do printf ' %s' "$a" >> "$T/calls"; done; echo >> "$T/calls"
[ -e "$T/fail-$name" ] && exit 1
case "$name" in
  hdiutil) [ "$1" = attach ] && cp -R "$T/image/." "$5/" ;;
  ditto) cp -R "$1" "$2" ;;
  plutil) cat "$T/plist-$2" ;;
esac
exit 0
"#;
    for name in ["hdiutil", "codesign", "ditto", "xattr", "plutil", "launchctl", "open", "ps"] {
        script(&tools.join(name), body);
    }
    fs::write(tools.join("plist-CFBundleIdentifier"), "com.vibecoder.docent\n").unwrap();
    fs::write(tools.join("plist-CFBundleShortVersionString"), format!("{NEW}\n")).unwrap();
    app(&tools.join("image").join(BUNDLE_NAME), "new", &calls);
    let bundle = root.path().join("Apps").join(BUNDLE_NAME);
    app(&bundle, "old", &calls);
    let work_root = root.path().join("work");
    fs::create_dir(&work_root).unwrap();
    Rig { tools, bundle, work_root, _root: root }
}

impl Rig {
    fn t(&self) -> Tools {
        Tools::in_dir(&self.tools)
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.tools.join("calls")).unwrap_or_default().lines().map(String::from).collect()
    }

    /// 각 호출의 도구 이름과, 경로가 아니면 첫 인자(`launchctl bootout`, `ditto` 등).
    fn steps(&self) -> Vec<String> {
        self.calls().iter().map(|c| c.split(' ').take(2).filter(|w| !w.starts_with('/')).collect::<Vec<_>>().join(" ")).collect()
    }

    fn fail(&self, tool: &str) {
        fs::write(self.tools.join(format!("fail-{tool}")), "").unwrap();
    }

    fn installed(&self) -> String {
        fs::read_to_string(self.bundle.join("Contents/v")).unwrap()
    }

    fn leftovers(&self) -> Vec<String> {
        let mut out: Vec<String> = fs::read_dir(&self.work_root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        out.extend(fs::read_dir(self.bundle.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n != BUNDLE_NAME));
        out
    }

    fn prepared(&self) -> Prepared {
        prepare(DMG, &sha(DMG), NEW, &self.t(), &self.work_root, Lang::Ko).unwrap()
    }

    fn plan(&self, row: Row, service: bool) -> Plan {
        let p = self.prepared();
        fs::remove_file(self.tools.join("calls")).unwrap();
        Plan {
            row,
            bundle: self.bundle.clone(),
            new_app: p.new_app,
            mount: p.mount,
            work: p.work,
            version: NEW.to_string(),
            app_pids: vec![777],
            server_pid: (row == Row::Server).then_some(4242),
            service: service.then(|| Service { label: "com.vibecoder.docent".into(), plist: self.bundle.with_file_name("agent.plist") }),
            port: 1,
            log: self.work_root.with_file_name("update.log"),
        }
    }

    fn log(&self) -> String {
        fs::read_to_string(self.work_root.with_file_name("update.log")).unwrap_or_default()
    }
}

/// 프로세스와 시간. `alive` 는 처음 `alive_for` 번만 참이다. 잔 시간은 더하기만 한다.
struct FakeOs {
    alive_for: Mutex<u32>,
    events: Mutex<Vec<String>>,
    slept: Mutex<Duration>,
    health: Option<&'static str>,
}

impl FakeOs {
    fn new(alive_for: u32, health: Option<&'static str>) -> Self {
        Self { alive_for: Mutex::new(alive_for), events: Mutex::default(), slept: Mutex::default(), health }
    }
    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }
    fn slept(&self) -> Duration {
        *self.slept.lock().unwrap()
    }
}

impl Os for FakeOs {
    fn alive(&self, _pid: u32) -> bool {
        let mut left = self.alive_for.lock().unwrap();
        let alive = *left > 0;
        *left = left.saturating_sub(1);
        alive
    }
    fn terminate(&self, pid: u32) {
        self.events.lock().unwrap().push(format!("TERM {pid}"));
    }
    fn sleep(&self, d: Duration) {
        *self.slept.lock().unwrap() += d;
    }
    fn health(&self, _port: u16) -> Option<(String, u32)> {
        self.health.map(|v| (v.to_string(), 5555))
    }
}

fn release(assets: &str) -> docent_core::js::JsValue {
    parse(&format!(r#"{{"tag_name":"v{NEW}","draft":false,"prerelease":false,"assets":[{assets}]}}"#)).unwrap()
}

fn asset(name: &str, url: &str, digest: Option<&str>) -> String {
    let digest = digest.map_or("null".to_string(), |d| format!("\"sha256:{d}\""));
    format!(r#"{{"name":"{name}","digest":{digest},"browser_download_url":"{url}"}}"#)
}

const DOWNLOAD: &str = "https://github.com/singandmong/vibecoder-docent/releases/download";

#[test]
fn only_this_projects_universal_dmg_with_a_sha256_is_offered() {
    let name = app_asset_name(NEW);
    assert_eq!(name, "Vibecoder-Docent-9.9.9-macos-universal.dmg");
    let sum = sha(DMG);
    let ok = parse_release(&release(&asset(&name, &format!("{DOWNLOAD}/v{NEW}/{name}"), Some(&sum))), "1.0.0", false, None).unwrap();
    assert_eq!(ok.app.as_ref().map(|a| a.sha256.as_str()), Some(sum.as_str()));
    assert_eq!(ok.app_reason, None);
    // sha256 없음, 다른 주소, 0.x 의 CPU 별 zip 은 앱 자산이 아니다.
    for (assets, why) in [
        (asset(&name, &format!("{DOWNLOAD}/v{NEW}/{name}"), None), "sha256"),
        (asset(&name, "https://evil.example/x.dmg", Some(&sum)), "프로젝트"),
        (asset("Vibecoder-Docent-9.9.9-macos-arm64.zip", &format!("{DOWNLOAD}/v{NEW}/x.zip"), Some(&sum)), "설치 파일이 없어요"),
    ] {
        let latest = parse_release(&release(&assets), "1.0.0", false, None).unwrap();
        assert!(latest.app.is_none(), "{assets}");
        assert!(latest.app_reason.unwrap().contains(why), "{assets}");
    }
}

#[test]
fn the_dmg_address_is_checked_again_after_normalizing() {
    let name = app_asset_name(NEW);
    for bad in [format!("{DOWNLOAD}/v{NEW}/../../../../other/repo/{name}"), format!("{DOWNLOAD}/v{NEW}/%2e%2e/%2e%2e/%2e%2e/%2e%2e/x/{name}"), format!("http://github.com/singandmong/vibecoder-docent/releases/download/v{NEW}/{name}")] {
        let latest = parse_release(&release(&asset(&name, &bad, Some(&sha(DMG)))), "1.0.0", false, None).unwrap();
        assert!(latest.app.is_none(), "{bad}");
    }
}

#[test]
fn a_dmg_that_does_not_match_its_sha256_is_refused_and_leaves_no_file() {
    let r = rig();
    let err = prepare(b"tampered", &sha(DMG), NEW, &r.t(), &r.work_root, Lang::Ko).unwrap_err();
    assert_eq!(err.status, 502);
    assert!(err.message.contains("sha256"));
    assert!(r.leftovers().is_empty(), "{:?}", r.leftovers());
    assert!(r.calls().is_empty(), "nothing was mounted: {:?}", r.calls());
}

#[test]
fn the_new_app_must_be_signed_be_this_bundle_id_and_be_the_release_version() {
    for (case, setup) in [("signature", "codesign"), ("bundle id", "id"), ("version", "version")] {
        let r = rig();
        match setup {
            "codesign" => r.fail("codesign"),
            "id" => fs::write(r.tools.join("plist-CFBundleIdentifier"), "com.example.other\n").unwrap(),
            _ => fs::write(r.tools.join("plist-CFBundleShortVersionString"), "9.9.8\n").unwrap(),
        }
        let err = prepare(DMG, &sha(DMG), NEW, &r.t(), &r.work_root, Lang::Ko).unwrap_err();
        assert!(err.message.contains("설치하지 않았어요"), "{case}: {}", err.message);
        assert!(r.steps().iter().any(|s| s == "hdiutil detach"), "{case}: the DMG is always detached: {:?}", r.steps());
        assert!(r.leftovers().is_empty(), "{case}: {:?}", r.leftovers());
        assert_eq!(r.installed(), "old", "{case}");
    }
}

#[test]
fn install_target_rules_for_an_app_bundle() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("X.app");
    fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
    assert_eq!(bundle_of(&bundle.join("Contents/MacOS/docent")), Some(bundle.clone()));
    assert_eq!(bundle_of(&dir.path().join("bin/docent")), None, "a standalone binary is not a bundle");
    assert_eq!(bundle_of(&bundle.join("Contents/Resources/docent")), None);
    assert!(target_ok(&bundle), "a writable parent folder");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();
    let readonly = target_ok(&bundle);
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!readonly, "the parent folder is not writable");
    assert!(!target_ok(Path::new("/Volumes/Vibecoder Docent/Vibecoder Docent.app")), "inside a mounted DMG");
    assert!(!target_ok(&dir.path().join("AppTranslocation/ABC/d/X.app")), "App Translocation");
    assert!(!app_update::NOT_INSTALLABLE_APP_REASON.is_empty());
}

#[test]
fn row_1_stops_the_service_waits_replaces_starts_checks_health_and_reopens() {
    let r = rig();
    let plan = r.plan(Row::Server, true);
    let os = FakeOs::new(3, Some(NEW));
    replace(&plan, &r.t(), &os).unwrap();
    assert_eq!(r.steps(), ["launchctl bootout", "ditto", "codesign --verify", "xattr -dr", "launchctl bootstrap", "open", "hdiutil detach"]);
    let uid = unsafe { libc::getuid() };
    assert!(r.calls()[0].ends_with(&format!("gui/{uid}/com.vibecoder.docent")), "{:?}", r.calls());
    assert!(r.calls()[4].ends_with("agent.plist"));
    assert_eq!(os.events(), ["TERM 777"], "the open app is asked to quit; launchd stops the server");
    assert_eq!(r.installed(), "new");
    assert!(r.leftovers().is_empty(), "backup and work folder are gone: {:?}", r.leftovers());
}

#[test]
fn row_1_without_a_service_terminates_the_server_and_runs_the_new_bundles_docent_start() {
    let r = rig();
    let plan = Plan { app_pids: vec![], ..r.plan(Row::Server, false) };
    let os = FakeOs::new(0, Some(NEW));
    replace(&plan, &r.t(), &os).unwrap();
    assert_eq!(os.events(), ["TERM 4242"]);
    assert_eq!(r.steps(), ["ditto", "codesign --verify", "xattr -dr", "new-docent start", "hdiutil detach"], "no launchctl, and no reopen of an app that was closed");
    assert!(r.calls()[3].ends_with("--port 1"));
}

#[test]
fn row_3_only_waits_for_the_app_and_never_touches_launchctl() {
    let r = rig();
    let plan = r.plan(Row::AppOnly, false);
    let os = FakeOs::new(2, None);
    replace(&plan, &r.t(), &os).unwrap();
    assert_eq!(r.steps(), ["ditto", "codesign --verify", "xattr -dr", "open", "hdiutil detach"]);
    assert!(os.events().is_empty(), "the app quits by itself");
    assert_eq!(os.slept(), Duration::from_millis(400));
    assert_eq!(r.installed(), "new");
}

#[test]
fn a_failed_reopen_restores_the_previous_app_with_real_files() {
    let r = rig();
    let plan = r.plan(Row::AppOnly, false);
    r.fail("open");
    let err = replace(&plan, &r.t(), &FakeOs::new(0, None)).unwrap_err();
    assert!(err.contains("open"), "{err}");
    assert_eq!(r.installed(), "old");
    assert!(r.leftovers().is_empty(), "{:?}", r.leftovers());
    assert_eq!(r.steps().last().map(String::as_str), Some("hdiutil detach"));
    assert!(r.log().contains("restoring the previous app"), "{}", r.log());
}

#[test]
fn nothing_changes_when_the_app_and_server_do_not_quit_in_30_seconds() {
    let r = rig();
    let plan = r.plan(Row::Server, true);
    let os = FakeOs::new(u32::MAX, Some(NEW));
    let err = replace(&plan, &r.t(), &os).unwrap_err();
    assert!(err.contains("30s") && err.contains("nothing changed"), "{err}");
    assert_eq!(os.slept(), Duration::from_secs(2 + 30), "2s grace, then 0.2s x 150");
    assert_eq!(r.steps(), ["launchctl bootout", "launchctl bootstrap", "open", "hdiutil detach"], "row 1 brings the service back");
    assert_eq!(r.installed(), "old");
    assert!(r.leftovers().is_empty(), "{:?}", r.leftovers());
}

#[test]
fn a_new_server_that_never_reports_the_new_version_is_rolled_back() {
    let r = rig();
    let plan = r.plan(Row::Server, true);
    let os = FakeOs::new(0, Some("1.0.0"));
    let err = replace(&plan, &r.t(), &os).unwrap_err();
    assert!(err.contains("/api/health"), "{err}");
    assert_eq!(r.steps(), ["launchctl bootout", "ditto", "codesign --verify", "xattr -dr", "launchctl bootstrap", "launchctl bootout", "launchctl bootstrap", "open", "hdiutil detach"]);
    assert_eq!(r.installed(), "old");
    assert!(r.leftovers().is_empty(), "{:?}", r.leftovers());
}

#[test]
fn a_failed_copy_check_restores_and_still_detaches() {
    let r = rig();
    let plan = r.plan(Row::Server, false);
    r.fail("xattr");
    let os = FakeOs::new(0, Some(NEW));
    replace(&plan, &r.t(), &os).unwrap_err();
    assert_eq!(r.installed(), "old");
    assert_eq!(r.steps(), ["ditto", "codesign --verify", "xattr -dr", "old-docent start", "open", "hdiutil detach"], "the previous server and app come back");
}

#[test]
fn a_failed_attach_leaves_nothing_behind() {
    let r = rig();
    r.fail("hdiutil");
    let err = prepare(DMG, &sha(DMG), NEW, &r.t(), &r.work_root, Lang::Ko).unwrap_err();
    assert!(err.message.contains("준비하지 못했어요"), "{}", err.message);
    assert_eq!(r.steps(), ["hdiutil attach"]);
    assert!(r.leftovers().is_empty(), "{:?}", r.leftovers());
}

#[test]
fn a_launch_that_cannot_copy_or_whose_executor_dies_at_once_detaches_and_cleans_up() {
    // 복사 실패(실행 파일이 없음).
    let r = rig();
    let plan = r.plan(Row::Server, true);
    let err = launch(&plan, &r.t(), Path::new("/nonexistent/docent"), Lang::Ko).unwrap_err();
    assert_eq!(err.status, 500);
    assert_eq!(r.steps(), ["hdiutil detach"]);
    assert!(r.leftovers().is_empty(), "{:?}", r.leftovers());
    // 띄운 실행자가 곧바로 실패로 끝남. 복사본의 격리 속성 제거가 먼저 기록된다.
    let r = rig();
    let plan = r.plan(Row::AppOnly, false);
    let dies = r.work_root.with_file_name("dies");
    script(&dies, "exit 2\n");
    let err = launch(&plan, &r.t(), &dies, Lang::Ko).unwrap_err();
    assert!(err.message.contains("곧바로"), "{}", err.message);
    assert_eq!(r.steps(), ["xattr -d", "hdiutil detach"]);
    assert!(r.calls()[0].contains("com.apple.quarantine"), "{:?}", r.calls());
    assert!(r.leftovers().is_empty(), "{:?}", r.leftovers());
    // 살아 있는 실행자는 성공이다(행 1 의 응답이 나간다).
    let r = rig();
    let plan = r.plan(Row::AppOnly, false);
    let lives = r.work_root.with_file_name("lives");
    script(&lives, "sleep 2\n");
    launch(&plan, &r.t(), &lives, Lang::Ko).unwrap();
    assert_eq!(r.steps(), ["xattr -d"]);
    let _ = fs::remove_dir_all(&plan.work);
}

#[test]
fn the_executor_runs_in_a_new_session() {
    let mut child = spawn_detached(Path::new("/bin/sleep"), &["5".into()]).unwrap();
    let pid = child.id() as libc::pid_t;
    let (theirs, mine) = unsafe { (libc::getsid(pid), libc::getsid(0)) };
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(theirs, pid, "the child leads its own session");
    assert_ne!(theirs, mine);
}

#[test]
fn plan_arguments_round_trip_and_bad_ones_are_refused() {
    let r = rig();
    let plan = r.plan(Row::Server, true);
    let args: Vec<String> = plan.to_args().iter().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(Plan::from_args(&args).unwrap(), plan);
    let three = Plan { row: Row::AppOnly, server_pid: None, service: None, ..plan };
    let args: Vec<String> = three.to_args().iter().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(Plan::from_args(&args).unwrap(), three);
    assert!(Plan::from_args(&["--row".into(), "2".into()]).is_err());
    assert!(Plan::from_args(&["--bogus".into()]).is_err());
    let _ = fs::remove_dir_all(&three.work);
}

#[test]
fn open_app_processes_are_found_by_path_inside_the_bundle() {
    let bundle = Path::new("/Apps/Vibecoder Docent.app");
    let ps = "  100 /Apps/Vibecoder Docent.app/Contents/MacOS/Vibecoder Docent\n  200 /Apps/Vibecoder Docent.app/Contents/MacOS/docent\n  300 /Other.app/Contents/MacOS/x\n  400 /Apps/Vibecoder Docent.app/Contents/MacOS/Vibecoder Docent\n";
    assert_eq!(app_pids(ps, bundle, 400), [100]);
}

/// 휴지통 감시. `exists` 는 차례대로 답하고 마지막 답을 되풀이한다.
struct FakeWatch {
    exists: Mutex<VecDeque<bool>>,
    current: Option<PathBuf>,
    updating: bool,
    slept: Mutex<Vec<Duration>>,
    booted: Mutex<bool>,
}

impl FakeWatch {
    fn new(exists: &[bool], current: &str, updating: bool) -> Self {
        Self { exists: Mutex::new(exists.iter().copied().collect()), current: Some(current.into()), updating, slept: Mutex::default(), booted: Mutex::default() }
    }
}

impl Watch for FakeWatch {
    fn exists(&self, _: &Path) -> bool {
        let mut q = self.exists.lock().unwrap();
        if q.len() > 1 { q.pop_front().unwrap() } else { q[0] }
    }
    fn current(&self) -> Option<PathBuf> {
        self.current.clone()
    }
    fn sleep(&self, d: Duration) {
        self.slept.lock().unwrap().push(d);
    }
    fn updating(&self) -> bool {
        self.updating
    }
    fn bootout(&self) {
        *self.booted.lock().unwrap() = true;
    }
}

#[test]
fn the_trash_watch_boots_out_only_when_the_app_is_gone() {
    let exe = Path::new("/Applications/Vibecoder Docent.app/Contents/MacOS/docent");
    let check = |w: &FakeWatch| (trash_check(exe, w), *w.booted.lock().unwrap(), w.slept.lock().unwrap().clone());
    let here = FakeWatch::new(&[true], "/Applications/Vibecoder Docent.app/Contents/MacOS/docent", false);
    assert_eq!(check(&here), (false, false, vec![]), "the file is still there");
    let trashed = FakeWatch::new(&[false], "/Users/q/.Trash/Vibecoder Docent.app/Contents/MacOS/docent", false);
    assert_eq!(check(&trashed), (true, true, vec![]), "in the Trash: boot out at once");
    let moved = FakeWatch::new(&[false], "/Users/q/Desktop/Vibecoder Docent.app/Contents/MacOS/docent", false);
    assert_eq!(check(&moved), (true, true, vec![Duration::from_secs(30)]), "moved elsewhere: look again 30s later");
    let back = FakeWatch::new(&[false, true], "/Users/q/Desktop/Vibecoder Docent.app/Contents/MacOS/docent", false);
    assert_eq!(check(&back), (false, false, vec![Duration::from_secs(30)]), "it came back within 30s");
    let updating = FakeWatch::new(&[false], "/Users/q/.Trash/x", true);
    assert_eq!(check(&updating), (false, false, vec![]), "an update moves the bundle on purpose");
}

#[test]
fn only_a_definition_pointing_at_this_executable_is_deleted() {
    let exe = Path::new("/Applications/Vibecoder Docent.app/Contents/MacOS/docent");
    assert!(owns_definition(Some("/Applications/Vibecoder Docent.app/Contents/MacOS/docent"), exe), "same path: delete");
    assert!(!owns_definition(Some("/Users/q/.local/bin/docent"), exe), "another path: keep");
    assert!(!owns_definition(None, exe), "no file or unreadable: just boot out");
}

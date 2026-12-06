//! `docent update` 를 가짜 GitHub(`DOCENT_UPDATE_API`)로 돌린다. 실제 GitHub 도, 실제 설치 경로도 건드리지 않는다.
//! 이 시험 실행 파일은 cargo 빌드 폴더 안이라 설치 불가이고, 그래서 `--check` 와 거절만 본다(실제 교체는 docent-server 의 update 시험이 임시 폴더에서 본다).
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use docent_core::i18n::{Lang, t};
use docent_core::js::{JsValue, parse};
use docent_server::update::{app_asset_name, binary_asset_name, target_triple};

const CURRENT: &str = docent_core::RELEASE;

/// 어떤 요청에도 릴리스 `tag` 하나를 답하는 가짜 서버. 주소를 돌려준다.
fn fake_github(tag: &str) -> String {
    fake_release(tag, false)
}

/// `dmg` 면 macOS 앱 DMG 자산도 담는다.
fn fake_release(tag: &str, dmg: bool) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let version = tag.trim_start_matches('v');
    let asset = |name: String| format!(r#"{{"name":"{name}","digest":"sha256:{}","browser_download_url":"{base}/asset"}}"#, "a".repeat(64));
    let mut assets = vec![asset(binary_asset_name(version, target_triple().unwrap_or("none")))];
    if dmg {
        assets.push(asset(app_asset_name(version)));
    }
    let body = format!(r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"published_at":"2026-10-18T00:00:00Z","assets":[{}]}}"#, assets.join(","));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.read(&mut [0u8; 4096]);
            let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    base
}

/// 출력 언어는 임시 `config.json` 의 `language`(OS 언어를 읽지 않게 늘 정한다).
fn docent_in(language: &str, args: &[&str], api: &str) -> Output {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("config.json"), format!(r#"{{"language":"{language}"}}"#)).unwrap();
    Command::new(env!("CARGO_BIN_EXE_docent"))
        .args(args)
        .env("DOCENT_UPDATE_API", format!("{api}/latest"))
        .env("DOCENT_HOME", home.path())
        .env("DOCENT_NO_KEYRING", "1")
        .env_remove("DOCENT_ALLOW_TARGET_UPDATE")
        .output()
        .unwrap()
}

fn docent(args: &[&str], api: &str) -> Output {
    docent_in("ko", args, api)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn check_reports_a_newer_release_without_installing() {
    let out = docent(&["update", "--check", "--port", "1"], &fake_github("v99.0.0"));
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!("docent: 새 버전이 있어요 v{CURRENT} → v99.0.0")), "{}", text(&out.stdout));
}

#[test]
fn a_prerelease_build_reads_the_list_and_offers_the_newest_candidate_but_never_a_draft() {
    // 정식 빌드는 목록이 아니라 releases/latest 를 읽으므로 이 경로가 없다(그 경로는 check_reports_a_newer_release_without_installing).
    if !CURRENT.contains('-') {
        return;
    }
    let (major, minor, patch) = (env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR"), env!("CARGO_PKG_VERSION_PATCH"));
    let base = format!("{major}.{minor}.{patch}");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    let asset = |v: &str| format!(r#"{{"name":"{}","digest":"sha256:{}","browser_download_url":"{api}/asset"}}"#, binary_asset_name(v, target_triple().unwrap_or("none")), "a".repeat(64));
    let item = |tag: &str, pre: bool, draft: bool| format!(r#"{{"tag_name":"v{tag}","draft":{draft},"prerelease":{pre},"assets":[{}]}}"#, asset(tag));
    let body = format!("[{},{},{}]", item(&format!("{base}-rc.1000"), true, true), item(&format!("{base}-rc.999"), true, false), item("0.9.0", false, false));
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0u8; 4096]);
            let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    let out = docent(&["update", "--check", "--port", "1"], &api);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!("v{CURRENT} → v{base}-rc.999")), "{}", text(&out.stdout));
}

#[test]
fn the_same_version_is_up_to_date() {
    // The binary is 1.0.0-rc.N, so a release with the same X.Y.Z is newer; an older one is "up to date".
    let out = docent(&["update", "--port", "1"], &fake_github("v0.9.0"));
    assert!(out.status.success());
    assert_eq!(text(&out.stdout).trim(), format!("docent: 최신 버전이에요 (v{CURRENT})"));
}

#[test]
fn a_binary_that_cannot_replace_itself_refuses_with_the_one_reason() {
    let out = docent(&["update", "--port", "1"], &fake_github("v99.0.0"));
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains(t(Lang::Ko, "server.update.not_installable")), "{}", text(&out.stderr));
}

#[test]
fn unknown_options_and_bad_ports_exit_2() {
    let api = fake_github("v99.0.0");
    assert_eq!(docent(&["update", "--bogus"], &api).status.code(), Some(2));
    let out = docent(&["update", "--port", "70000"], &api);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("포트는 1에서 65535 사이 정수여야 해요."));
}

/// CLI 출력은 config 의 언어를 따른다(ADR 0095 4절). 거절 이유와 포트 오류가 영어, 중국어로 나온다.
#[test]
fn the_output_follows_the_configured_language() {
    let api = fake_github("v99.0.0");
    let out = docent_in("en", &["update", "--port", "1"], &api);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains(&format!("docent: A new version is available: v{CURRENT} → v99.0.0")), "{}", text(&out.stdout));
    assert!(text(&out.stderr).contains(t(Lang::En, "server.update.not_installable")), "{}", text(&out.stderr));
    let out = docent_in("zh-CN", &["update", "--port", "70000"], &api);
    assert!(text(&out.stderr).contains(t(Lang::ZhCn, "cli.port_error")), "{}", text(&out.stderr));
}

#[test]
fn the_hidden_app_commands_refuse_outside_a_bundle_and_bad_arguments() {
    let api = fake_release("v99.0.0", true);
    let out = docent(&["__app-update"], &api);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("앱 번들 안의 docent 로만"), "{}", text(&out.stderr));
    assert_eq!(docent(&["__app-update", "--app-pid", "x"], &api).status.code(), Some(2));
    assert_eq!(docent(&["__app-replace", "--row", "2"], &api).status.code(), Some(2));
}

/// `docent serve` 의 `GET path` 본문(JSON). 켜질 때까지 10초 기다린다.
fn get(port: u16, path: &str) -> JsValue {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = stream.write_all(format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes());
            let mut raw = String::new();
            let _ = stream.read_to_string(&mut raw);
            if let Some((_, body)) = raw.split_once("\r\n\r\n") {
                return parse(body).unwrap();
            }
        }
        assert!(Instant::now() < deadline, "the server did not answer");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 실제 `docent` 를 임시 `X.app/Contents/MacOS/docent` 로 복사해 서버로 띄운다(행 1). `/api/update` 의 canInstall 과 문구를 본다.
#[cfg(target_os = "macos")]
#[test]
fn a_server_inside_an_app_bundle_answers_by_the_dmg_rules() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let apps = dir.path().join("Apps");
    let macos = apps.join("X.app/Contents/MacOS");
    std::fs::create_dir_all(&macos).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_docent"), macos.join("docent")).unwrap();
    // 화면 글(reason)은 서버 언어를 따르므로 ko 로 정해 둔다.
    std::fs::create_dir_all(dir.path().join("state")).unwrap();
    std::fs::write(dir.path().join("state/config.json"), r#"{"language":"ko"}"#).unwrap();
    let status = |dmg: bool| {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut server = Command::new(macos.join("docent"))
            .arg("serve")
            .env("HOME", dir.path())
            .env("DOCENT_HOME", dir.path().join("state"))
            .env("DOCENT_PORT", port.to_string())
            .env("DOCENT_PEERS", "")
            .env("DOCENT_NO_KEYRING", "1")
            .env("DOCENT_UPDATE_API", format!("{}/latest", fake_release("v99.0.0", dmg)))
            .env_remove("DOCENT_SUPERVISED")
            .env_remove("DOCENT_ALLOW_TARGET_UPDATE")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let info = get(port, "/api/update?fresh=1");
        let _ = server.kill();
        let _ = server.wait();
        let field = |k: &str| info.get(k).as_str().map(|v| v.to_utf8_lossy());
        (info.get("canInstall").clone(), info.get("installable").clone(), field("reason"), field("appReason"))
    };
    assert_eq!(status(true), (JsValue::Bool(true), JsValue::Bool(true), None, None), "a writable folder and a universal DMG");
    let missing = Some("릴리스에 설치 파일이 없어요.".to_string());
    assert_eq!(status(false), (JsValue::Bool(false), JsValue::Bool(false), missing.clone(), missing), "no DMG in the release");
    std::fs::set_permissions(&apps, std::fs::Permissions::from_mode(0o555)).unwrap();
    let readonly = status(true);
    std::fs::set_permissions(&apps, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(readonly, (JsValue::Bool(false), JsValue::Bool(true), Some(t(Lang::Ko, "server.app_update.not_installable").to_string()), None), "the app's folder is not writable");
}

/// 실제로 빌드한 `docent` 의 `__app-replace`(실행자)와 `__app-update`(행 3)를 가짜 도구(`DOCENT_TEST_TOOL_DIR`)로 끝에서 끝까지 돌린다.
/// 가짜 도구는 부른 줄을 `calls` 에 적는다. 실제 hdiutil, launchctl, `/Applications` 는 쓰지 않는다.
// 가짜 도구(`DOCENT_TEST_TOOL_DIR`)는 디버그 빌드에서만 들으므로 릴리스 시험에서는 돌리지 않는다(실제 launchctl 이 불린다).
#[cfg(all(unix, debug_assertions))]
mod app_replace {
    use super::*;
    use docent_server::app_update::{BUNDLE_NAME, Plan, Row, Service};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    const TOOL: &str = r#"#!/bin/sh
T="$(dirname "$0")"; name="$(basename "$0")"
printf '%s' "$name" >> "$T/calls"; for a in "$@"; do printf ' %s' "$a" >> "$T/calls"; done; echo >> "$T/calls"
case "$name" in
  hdiutil) [ "$1" = attach ] && cp -R "$T/image/." "$5/" ;;
  ditto) cp -R "$1" "$2" ;;
  plutil) cat "$T/plist-$2" ;;
esac
exit 0
"#;

    fn executable(path: &Path, body: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn app(path: &Path, mark: &str) {
        executable(&path.join("Contents/MacOS/docent"), "#!/bin/sh\nexit 0\n");
        fs::write(path.join("Contents/v"), mark).unwrap();
    }

    struct Rig {
        root: tempfile::TempDir,
    }

    impl Rig {
        fn new(version: &str) -> Self {
            let root = tempfile::Builder::new().prefix("docent app e2e-").tempdir().unwrap();
            let tools = root.path().join("tools");
            for name in ["hdiutil", "codesign", "ditto", "xattr", "plutil", "launchctl", "open", "ps"] {
                executable(&tools.join(name), TOOL);
            }
            fs::write(tools.join("plist-CFBundleIdentifier"), "com.vibecoder.docent\n").unwrap();
            fs::write(tools.join("plist-CFBundleShortVersionString"), format!("{version}\n")).unwrap();
            app(&tools.join("image").join(BUNDLE_NAME), "new");
            fs::create_dir_all(root.path().join("tmp")).unwrap();
            Self { root }
        }
        fn p(&self, rel: &str) -> PathBuf {
            self.root.path().join(rel)
        }
        fn bundle(&self) -> PathBuf {
            self.p("Apps").join(BUNDLE_NAME)
        }
        fn steps(&self) -> Vec<String> {
            let calls = fs::read_to_string(self.p("tools/calls")).unwrap_or_default();
            calls.lines().map(|c| c.split(' ').take(2).filter(|w| !w.starts_with('/')).collect::<Vec<_>>().join(" ")).collect()
        }
        fn installed(&self) -> String {
            fs::read_to_string(self.bundle().join("Contents/v")).unwrap()
        }
        fn tmp_entries(&self) -> usize {
            fs::read_dir(self.p("tmp")).unwrap().count()
        }
        fn command(&self, program: &Path) -> Command {
            // 출력 언어를 ko 로 정해 둔다(OS 언어를 읽지 않게).
            fs::create_dir_all(self.p("state")).unwrap();
            fs::write(self.p("state").join("config.json"), r#"{"language":"ko"}"#).unwrap();
            let mut cmd = Command::new(program);
            cmd.env("DOCENT_TEST_TOOL_DIR", self.p("tools"))
                .env("HOME", self.root.path())
                .env("TMPDIR", self.p("tmp"))
                .env("DOCENT_HOME", self.p("state"))
                .env("DOCENT_NO_KEYRING", "1")
                .env_remove("DOCENT_SUPERVISED")
                .env_remove("DOCENT_SERVICE_LABEL");
            cmd
        }
    }

    /// 이미 끝난 프로세스 번호.
    fn dead_pid() -> u32 {
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    /// 어떤 요청에도 `/api/health` 처럼 `version` 을 답하는 가짜 서버의 포트.
    fn fake_health(version: &str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let body = format!(r#"{{"app":"vibecoder-docent","version":"{version}","pid":5555}}"#);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0u8; 4096]);
                let _ = stream.write_all(format!("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        port
    }

    fn executor(r: &Rig, row: Row) -> Output {
        app(&r.bundle(), "old");
        let mount = r.p("work/mnt");
        app(&mount.join(BUNDLE_NAME), "new");
        let server = row == Row::Server;
        let plan = Plan {
            row,
            bundle: r.bundle(),
            new_app: mount.join(BUNDLE_NAME),
            mount,
            work: r.p("work"),
            version: "9.9.9".to_string(),
            app_pids: vec![dead_pid()],
            server_pid: server.then(dead_pid),
            service: server.then(|| Service { label: "com.vibecoder.docent".to_string(), plist: r.p("agent.plist") }),
            port: if server { fake_health("9.9.9") } else { 0 },
            log: r.p("update.log"),
        };
        r.command(Path::new(env!("CARGO_BIN_EXE_docent"))).arg("__app-replace").args(plan.to_args()).output().unwrap()
    }

    #[test]
    fn the_built_executor_replaces_the_app_for_row_1_and_row_3() {
        let r = Rig::new("9.9.9");
        let out = executor(&r, Row::Server);
        assert!(out.status.success(), "{}\n{}", text(&out.stderr), fs::read_to_string(r.p("update.log")).unwrap_or_default());
        assert_eq!(r.steps(), ["launchctl bootout", "ditto", "codesign --verify", "xattr -dr", "launchctl bootstrap", "open", "hdiutil detach"]);
        assert_eq!(r.installed(), "new");
        assert!(!r.p("work").exists(), "the work folder is removed");

        let r = Rig::new("9.9.9");
        let out = executor(&r, Row::AppOnly);
        assert!(out.status.success(), "{}\n{}", text(&out.stderr), fs::read_to_string(r.p("update.log")).unwrap_or_default());
        assert_eq!(r.steps(), ["ditto", "codesign --verify", "xattr -dr", "open", "hdiutil detach"], "row 3 never calls launchctl");
        assert_eq!(r.installed(), "new");
    }

    /// `tag` 릴리스에 DMG 자산 하나. 자산 본문은 `abc`, sha256 은 그 값이다.
    fn fake_dmg_release(tag: &str) -> String {
        const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let name = app_asset_name(tag.trim_start_matches('v'));
        let json = format!(r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"assets":[{{"name":"{name}","digest":"sha256:{ABC}","browser_download_url":"{base}/asset"}}]}}"#);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let asset = String::from_utf8_lossy(&buf[..n]).starts_with("GET /asset ");
                let body = if asset { "abc".to_string() } else { json.clone() };
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        base
    }

    #[test]
    fn app_update_inside_a_bundle_says_up_to_date_or_starts_the_executor() {
        let r = Rig::new("99.0.0");
        let docent = r.bundle().join("Contents/MacOS/docent");
        fs::create_dir_all(docent.parent().unwrap()).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_docent"), &docent).unwrap();
        fs::write(r.bundle().join("Contents/v"), "old").unwrap();

        let same = r.command(&docent).arg("__app-update").env("DOCENT_UPDATE_API", format!("{}/latest", fake_dmg_release("v0.9.0"))).output().unwrap();
        assert_eq!(same.status.code(), Some(3), "{}", text(&same.stderr));
        assert!(text(&same.stdout).contains("최신"), "{}", text(&same.stdout));
        assert!(r.steps().is_empty());

        let out = r.command(&docent).arg("__app-update").env("DOCENT_UPDATE_API", format!("{}/latest", fake_dmg_release("v99.0.0"))).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert!(text(&out.stdout).contains("v99.0.0"), "{}", text(&out.stdout));
        // 실행자는 떨어져 돈다. detach 뒤 작업 폴더까지 지워지기를 기다린다.
        let deadline = Instant::now() + Duration::from_secs(20);
        while !(r.steps().iter().any(|s| s == "hdiutil detach") && r.tmp_entries() == 0) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(
            r.steps(),
            ["hdiutil attach", "codesign --verify", "plutil -extract", "plutil -extract", "xattr -d", "ditto", "codesign --verify", "xattr -dr", "hdiutil detach"],
            "{}",
            fs::read_to_string(r.p("Library/Logs/Vibecoder Docent/update.log")).unwrap_or_default()
        );
        assert_eq!(r.installed(), "new");
        assert_eq!(r.tmp_entries(), 0, "the work folder is removed");
    }
}

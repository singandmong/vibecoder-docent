//! `docent service`, `start` 의 서비스 분기, `stop` 의 서비스 멈춤. 가짜 실행기와 임시 HOME 만 쓴다(e_common).
//! 릴리스 빌드에서는 시험 도우미 env 가 꺼져 있어 실제 launchctl 이 실행되므로 이 시험은 디버그 빌드에서만 돈다.
#![cfg(debug_assertions)]
mod e_common;

use std::fs;
use std::net::TcpListener;

use e_common::{Sandbox, fake_server, free_port, plist_path, text};

const LABEL: &str = "com.vibecoder.docent";

#[test]
fn install_writes_a_launch_agent_under_the_given_home_and_registers_it_through_the_runner() {
    let sb = Sandbox::new();
    let port = free_port();
    let out = sb.run("macos", port, &["service", "install"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let path = plist_path(&sb.home(), LABEL);
    let plist = fs::read_to_string(&path).unwrap();
    let exe = fs::canonicalize(env!("CARGO_BIN_EXE_docent")).unwrap();
    for expected in [
        format!("<key>Label</key>\n\t<string>{LABEL}</string>"),
        format!("<string>{}</string>\n\t\t<string>--no-open</string>", exe.display()),
        "<key>DOCENT_SUPERVISED</key>\n\t\t<string>1</string>".to_string(),
        format!("<key>DOCENT_PORT</key>\n\t\t<string>{port}</string>"),
        format!("<key>DOCENT_SERVICE_LABEL</key>\n\t\t<string>{LABEL}</string>"),
        "<key>KeepAlive</key>\n\t<true/>".to_string(),
        "<key>AbandonProcessGroup</key>\n\t<true/>".to_string(),
        format!("<string>{}</string>", sb.home().join(".docent").join("server.log").display()),
    ] {
        assert!(plist.contains(&expected), "{expected}\n{plist}");
    }
    let omp = plist.split("<key>OMP_BIN</key>\n\t\t<string>").nth(1).and_then(|rest| rest.split("</string>").next()).unwrap();
    if cfg!(windows) {
        assert_eq!(omp, e_common::omp_stub(), "OMP_BIN given as a path is kept");
    } else {
        assert!(omp.starts_with('/') && omp.ends_with("/true"), "omp resolved to an absolute path: {omp}");
    }
    let calls = sb.runner_calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].starts_with("launchctl bootout gui/") && calls[0].ends_with(&format!("/{LABEL}")), "{calls:?}");
    assert_eq!(calls[1].split_once(' ').unwrap().1.split(' ').nth(2).unwrap(), path.to_str().unwrap());
    assert!(calls[1].starts_with("launchctl bootstrap gui/"));
    assert!(text(&out.stdout).contains(LABEL));
}

#[test]
fn a_custom_label_names_the_definition_and_the_runner_calls() {
    let sb = Sandbox::new();
    let mut cmd = sb.docent("macos", free_port(), &["service", "install"]);
    cmd.env("DOCENT_SERVICE_LABEL", "ai.test");
    assert!(cmd.output().unwrap().status.success());
    assert!(plist_path(&sb.home(), "ai.test").is_file() && !plist_path(&sb.home(), LABEL).exists());
    assert!(sb.runner_calls().iter().all(|call| call.ends_with("/ai.test") || call.ends_with("ai.test.plist")), "{:?}", sb.runner_calls());
}

#[test]
fn install_on_linux_writes_a_systemd_user_unit() {
    let sb = Sandbox::new();
    let out = sb.run("linux", free_port(), &["service", "install"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let unit = fs::read_to_string(sb.home().join(".config/systemd/user/docent.service")).unwrap();
    assert!(unit.contains("ExecStart=\"") && unit.contains("\" --no-open\n") && unit.contains("Environment=\"DOCENT_SUPERVISED=1\"\n") && unit.contains("Restart=always\n") && unit.contains("WantedBy=default.target"), "{unit}");
    let calls = sb.runner_calls();
    assert_eq!(&calls[..2], ["systemctl --user daemon-reload", "systemctl --user enable --now docent.service"]);
    assert!(!sb.home().join("Library").exists(), "no LaunchAgent on linux");
}

#[test]
fn install_on_windows_registers_a_login_start_without_a_file() {
    let sb = Sandbox::new();
    let out = sb.run("windows", free_port(), &["service", "install"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let calls = sb.runner_calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].starts_with(r"reg add HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v Docent /t REG_SZ /d") && calls[0].contains(" start --port "), "{calls:?}");
    // 처음 언어 정하기가 `.docent/config.json` 을 쓴다(ADR 0095 1절). 그 밖에는 홈에 아무것도 쓰지 않는다.
    let written: Vec<_> = fs::read_dir(sb.home()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(written, [".docent"], "only the docent home");
    let docent: Vec<_> = fs::read_dir(sb.home().join(".docent")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(docent, ["config.json"]);
    assert!(fs::read_to_string(sb.home().join(".docent/config.json")).unwrap().contains("\"language\""));
}

#[test]
fn status_reports_missing_registered_and_running_then_uninstall_removes_it() {
    let sb = Sandbox::new();
    let port = free_port();
    let out = sb.run("macos", port, &["service", "status"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("등록 안 됨"));

    assert!(sb.run("macos", port, &["service", "install"]).status.success());
    let mut cmd = sb.docent("macos", port, &["service", "status"]);
    cmd.env("DOCENT_TEST_SERVICE_OUT", format!("812\t0\t{LABEL}\n"));
    let out = cmd.output().unwrap();
    let stdout = text(&out.stdout);
    assert!(out.status.success() && stdout.contains("등록됨") && stdout.contains("실행 중 (프로세스 812)") && stdout.contains("서버: 꺼져 있어요"), "{stdout}");

    let out = sb.run("macos", port, &["service", "uninstall"]);
    assert!(out.status.success() && text(&out.stdout).contains("지웠어요"), "{}", text(&out.stderr));
    assert!(!plist_path(&sb.home(), LABEL).exists());
    assert!(sb.runner_calls().iter().any(|call| call.starts_with("launchctl bootout gui/")));
    assert_eq!(sb.run("macos", port, &["service", "status"]).status.code(), Some(1));
    // 이미 없을 때의 해제는 오류가 아니다.
    let out = sb.run("macos", port, &["service", "uninstall"]);
    assert!(out.status.success() && text(&out.stdout).contains("없어요"));
}

#[test]
fn install_is_refused_while_another_process_listens_on_the_port() {
    let sb = Sandbox::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let out = sb.run("macos", listener.local_addr().unwrap().port(), &["service", "install"]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("이미 다른 프로세스가 쓰고 있어서"), "{}", text(&out.stderr));
    assert!(!plist_path(&sb.home(), LABEL).exists());
    assert!(sb.runner_calls().is_empty(), "no launchctl call");
}

/// `docent start` 로 켜 둔 도슨트는 끄고 서비스로 넘겨받는다. Windows 의 로그인 시작은 켜져 있는 것을 그대로 둔다(ADR 0159).
/// `run` 은 출력 통로가 닫힐 때까지 기다린다. 뒤에서 도는 서버가 통로를 물려받으면 이 시험은 끝나지 않는다(AI 에이전트가 겪는 멈춤).
#[test]
fn install_takes_over_a_docent_nobody_supervises() {
    for platform in if cfg!(windows) { &["windows"][..] } else { &["macos", "windows"] } {
        let sb = Sandbox::new();
        let port = free_port();
        assert!(sb.run("linux", port, &["start"]).status.success());
        let up = || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok();
        assert!(up());
        let out = sb.run(platform, port, &["service", "install"]);
        let left = up();
        sb.run("linux", port, &["stop"]);
        assert!(out.status.success(), "{platform}: {}", text(&out.stderr));
        assert_eq!(left, *platform == "windows", "{platform}");
        assert!(sb.runner_calls().iter().any(|call| call.starts_with("launchctl bootstrap gui/") || call.starts_with("reg add")), "{:?}", sb.runner_calls());
    }
}

/// systemd 가 없는 Linux 에서는 등록하지 못해도 돌던 서버를 건드리지 않고, `setup --service` 는 이번만 켠 것으로 끝난다.
#[cfg(target_os = "macos")]
#[test]
fn a_computer_without_a_service_manager_keeps_its_running_server() {
    let sb = Sandbox::new();
    let port = free_port();
    assert!(sb.run("linux", port, &["start"]).status.success());
    let pid = || {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        std::io::Write::write_all(&mut stream, format!("GET /api/health HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes()).unwrap();
        let mut out = String::new();
        std::io::Read::read_to_string(&mut stream, &mut out).unwrap();
        out.split("\"pid\":").nth(1).unwrap().chars().take_while(char::is_ascii_digit).collect::<String>()
    };
    let before = pid();
    // 가짜 실행기를 빼면 실제 `systemctl` 을 찾는데, macOS 에는 없다.
    let mut cmd = sb.docent("linux", port, &["setup", "--yes", "--service"]);
    let out = cmd.env_remove("DOCENT_TEST_SERVICE_FAKE").output().unwrap();
    let after = pid();
    sb.run("linux", port, &["stop"]);
    assert!(out.status.success() && text(&out.stdout).contains("지금은 켜 두었어요"), "{}{}", text(&out.stdout), text(&out.stderr));
    assert_eq!(before, after);
    assert!(!sb.home().join(".config/systemd/user/docent.service").exists());
}

#[test]
fn service_rejects_unknown_subcommands_and_options() {
    let sb = Sandbox::new();
    let out = sb.run("macos", free_port(), &["service", "bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("알 수 없는 하위 명령이에요: bogus"));
    assert_eq!(sb.run("macos", free_port(), &["service", "install", "--now"]).status.code(), Some(2));
    assert_eq!(sb.run("macos", free_port(), &["service"]).status.code(), Some(2));
    assert!(sb.runner_calls().is_empty());
}

#[test]
fn start_kicks_the_service_when_a_definition_exists_and_the_environment_matches() {
    let sb = Sandbox::new();
    let port = free_port();
    assert!(sb.run("macos", port, &["service", "install"]).status.success());
    fs::remove_file(sb.runner_log()).unwrap();
    let out = sb.run("macos", port, &["start"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("서비스로 켰어요"), "{}", text(&out.stdout));
    let calls = sb.runner_calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].starts_with("launchctl kickstart gui/") && calls[0].ends_with(&format!("/{LABEL}")));
}

#[test]
fn start_does_not_touch_the_service_when_the_server_is_already_up() {
    let sb = Sandbox::new();
    let up = fake_server(4242, None);
    // 정의의 포트와 같게 설치할 수 없으므로(그 포트는 이미 듣고 있다) 정의를 직접 만든다.
    let plist = plist_path(&sb.home(), LABEL);
    fs::create_dir_all(plist.parent().unwrap()).unwrap();
    let home = sb.home().join(".docent");
    fs::write(&plist, format!("<key>DOCENT_PORT</key>\n\t\t<string>{up}</string>\n<key>DOCENT_HOME</key>\n\t\t<string>{}</string>", home.display())).unwrap();
    let out = sb.run("macos", up, &["start"]);
    assert!(out.status.success() && text(&out.stdout).contains("이미 켜져 있어요"), "{}", text(&out.stderr));
    assert!(sb.runner_calls().is_empty(), "{:?}", sb.runner_calls());
}

#[test]
fn stop_stops_the_service_that_supervises_the_servers_pid_for_this_login() {
    let sb = Sandbox::new();
    // 가짜 launchctl 이 pid 4242 를 ai.docent 가 감독한다고 답한다. bootout 이 기록되면 가짜 서버가 내려간다.
    let port = fake_server(4242, Some((sb.runner_log(), "bootout")));
    let mut cmd = sb.docent("macos", port, &["stop"]);
    cmd.env("DOCENT_TEST_SERVICE_OUT", "4242\t0\tai.docent\n");
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("서비스 ai.docent 를 이번 로그인 동안 멈췄어요") && stdout.contains("docent service uninstall"), "{stdout}");
    let calls = sb.runner_calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0], "launchctl list");
    assert!(calls[1].starts_with("launchctl bootout gui/") && calls[1].ends_with("/ai.docent"));
}

#[test]
fn start_checks_and_reports_the_definitions_port_when_the_environment_names_none() {
    let sb = Sandbox::new();
    let port = free_port();
    assert!(sb.run("macos", port, &["service", "install"]).status.success());
    fs::remove_file(sb.runner_log()).unwrap();
    let mut cmd = sb.docent("macos", free_port(), &["start"]);
    cmd.env_remove("DOCENT_PORT");
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!("서비스로 켰어요 → http://127.0.0.1:{port}/")), "{}", text(&out.stdout));
    assert_eq!(sb.runner_calls().len(), 1);
}

#[test]
fn an_unsafe_service_label_is_refused_everywhere_before_any_file_or_command() {
    let sb = Sandbox::new();
    for args in [&["service", "install"][..], &["service", "uninstall"], &["service", "status"], &["start"], &["uninstall"], &["setup", "--yes", "--service"]] {
        let mut cmd = sb.docent("macos", free_port(), args);
        cmd.env("DOCENT_SERVICE_LABEL", "../../evil");
        let out = cmd.output().unwrap();
        assert!(!out.status.success(), "{args:?}");
        assert!(text(&out.stderr).contains("DOCENT_SERVICE_LABEL"), "{args:?}: {}", text(&out.stderr));
    }
    assert!(sb.runner_calls().is_empty(), "{:?}", sb.runner_calls());
    assert!(!sb.home().join("Library").exists() && !sb.dir.path().join("evil.plist").exists());
}

/// 우리 라벨의 정의를 `program` 을 가리키게 직접 쓴다. 쓴 글을 돌려준다.
fn define(sb: &Sandbox, label: &str, program: &std::path::Path) -> String {
    let path = plist_path(&sb.home(), label);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text = format!("<key>Label</key>\n\t<string>{label}</string>\n<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}</string>\n\t\t<string>--no-open</string>\n\t</array>\n", program.display());
    fs::write(&path, &text).unwrap();
    text
}

fn install_from(sb: &Sandbox, exe: &std::path::Path) -> std::process::Output {
    sb.docent_at(exe, "macos", free_port(), &["service", "install"]).output().unwrap()
}

#[cfg(unix)] // 앱 번들 판정은 macOS 의 `/` 경로 규칙(`.app/Contents/MacOS/docent`)이라 Windows 에서는 뜻이 없다.
#[test]
fn bundled_install_registers_when_no_definition_exists() {
    let sb = Sandbox::new();
    let app = sb.bundle_exe("A");
    let out = install_from(&sb, &app);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(fs::read_to_string(plist_path(&sb.home(), LABEL)).unwrap().contains(&format!("<string>{}</string>\n\t\t<string>--no-open", app.display())));
    let calls = sb.runner_calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].starts_with("launchctl bootout gui/") && calls[1].starts_with("launchctl bootstrap gui/"), "{calls:?}");
}

#[cfg(unix)] // 앱 번들 판정은 macOS 의 `/` 경로 규칙(`.app/Contents/MacOS/docent`)이라 Windows 에서는 뜻이 없다.
#[test]
fn bundled_install_leaves_a_definition_for_the_same_app_alone() {
    let sb = Sandbox::new();
    let app = sb.bundle_exe("A");
    let before = define(&sb, LABEL, &app);
    let out = install_from(&sb, &app);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("그대로 둬요") && text(&out.stdout).contains(&app.display().to_string()), "{}", text(&out.stdout));
    assert!(sb.runner_calls().is_empty(), "{:?}", sb.runner_calls());
    assert_eq!(fs::read_to_string(plist_path(&sb.home(), LABEL)).unwrap(), before);
}

#[cfg(unix)] // 앱 번들 판정은 macOS 의 `/` 경로 규칙(`.app/Contents/MacOS/docent`)이라 Windows 에서는 뜻이 없다.
#[test]
fn bundled_install_re_registers_when_the_definition_points_at_another_app() {
    let sb = Sandbox::new();
    let (old, new) = (sb.bundle_exe("Old"), sb.bundle_exe("New"));
    define(&sb, LABEL, &old);
    let out = install_from(&sb, &new);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let plist = fs::read_to_string(plist_path(&sb.home(), LABEL)).unwrap();
    assert!(plist.contains(&new.display().to_string()) && !plist.contains(&old.display().to_string()), "{plist}");
    let calls = sb.runner_calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].starts_with("launchctl bootout gui/") && calls[0].ends_with(&format!("/{LABEL}")) && calls[1].starts_with("launchctl bootstrap gui/"), "{calls:?}");
}

#[cfg(unix)] // 앱 번들 판정은 macOS 의 `/` 경로 규칙(`.app/Contents/MacOS/docent`)이라 Windows 에서는 뜻이 없다.
#[test]
fn bundled_install_leaves_a_definition_outside_any_app_alone() {
    let sb = Sandbox::new();
    let app = sb.bundle_exe("A");
    let before = define(&sb, LABEL, &sb.home().join(".local/bin/docent"));
    let out = install_from(&sb, &app);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("서비스가 이미 다른 docent(") && text(&out.stdout).contains("/.local/bin/docent)로 등록돼 있어 그대로 둬요."), "{}", text(&out.stdout));
    assert!(sb.runner_calls().is_empty(), "{:?}", sb.runner_calls());
    assert_eq!(fs::read_to_string(plist_path(&sb.home(), LABEL)).unwrap(), before);
}

#[cfg(unix)] // 앱 번들 판정은 macOS 의 `/` 경로 규칙(`.app/Contents/MacOS/docent`)이라 Windows 에서는 뜻이 없다.
#[test]
fn bundled_install_registers_beside_a_definition_with_another_label_without_touching_it() {
    let sb = Sandbox::new();
    let app = sb.bundle_exe("A");
    let other = define(&sb, "ai.docent", &sb.home().join(".local/bin/docent"));
    let out = install_from(&sb, &app);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(plist_path(&sb.home(), LABEL).is_file());
    assert_eq!(fs::read_to_string(plist_path(&sb.home(), "ai.docent")).unwrap(), other);
    let calls = sb.runner_calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls.iter().all(|call| !call.contains("ai.docent")), "{calls:?}");
}

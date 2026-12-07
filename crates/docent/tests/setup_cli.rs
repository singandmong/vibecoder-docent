//! `docent setup`, `install-omp`, `uninstall`. 임시 HOME 과 가짜 서비스 실행기만 쓴다(e_common).
//! 릴리스 빌드에서는 시험 도우미 env 가 꺼져 있어 실제 launchctl 이 실행되므로 이 시험은 디버그 빌드에서만 돈다.
#![cfg(debug_assertions)]
mod e_common;

use std::fs;
use std::path::Path;

use e_common::{Sandbox, free_port, plist_path, text};

const LABEL: &str = "com.vibecoder.docent";

fn repo(file: &str) -> Vec<u8> {
    fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(file)).unwrap()
}

/// ko 설치본은 프론트매터 + 언어팩 시작 때 뜬 ko 기준 자료와 바이트까지 같다(ADR 0095 3절). 언어는 config 에 명시해 이 컴퓨터의 OS 언어와 상관없게 한다.
#[test]
fn install_omp_writes_the_agent_definition_and_the_extension_under_the_home() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".docent")).unwrap();
    fs::write(sb.home().join(".docent/config.json"), r#"{"language":"ko"}"#).unwrap();
    let out = sb.run("linux", free_port(), &["install-omp"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let agent = sb.home().join(".omp/agent/agents").join("vibecoder-docent.md");
    let extension = sb.home().join(".omp/agent/extensions").join("vibecoder-docent-command.ts");
    assert_eq!(fs::read(&agent).unwrap(), [repo("adapters/omp/frontmatter.md"), repo("crates/docent-server/tests/data/docent-ko-baseline.md")].concat());
    assert_eq!(fs::read(&extension).unwrap(), repo("adapters/omp/docent-command.ts"));
    assert_eq!(text(&out.stdout), format!("installed: {}\ninstalled: {} (/docent, 새 omp 세션부터 적용)\n", agent.display(), extension.display()));
}

/// config 에 언어가 없으면 처음 정하기로 정해 config 에 써 넣고 그 언어로 설치한다. 기존 사용자(`learning.json` 있음)는 ko.
#[test]
fn install_omp_without_a_language_decides_it_once_and_installs_in_it() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".docent")).unwrap();
    fs::write(sb.home().join(".docent/learning.json"), "{}").unwrap();
    let out = sb.run("linux", free_port(), &["install-omp"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(fs::read_to_string(sb.home().join(".docent/config.json")).unwrap(), "{\n  \"language\": \"ko\"\n}\n");

    fs::write(sb.home().join(".docent/config.json"), r#"{"language":"en","port":1}"#).unwrap();
    assert!(sb.run("linux", free_port(), &["install-omp"]).status.success());
    let agent = fs::read_to_string(sb.home().join(".omp/agent/agents/vibecoder-docent.md")).unwrap();
    assert!(agent.contains("\nMore details:\n") && agent.contains("## Language and style") && !agent.contains("{{"), "{agent}");
    assert_eq!(fs::read_to_string(sb.home().join(".docent/config.json")).unwrap(), r#"{"language":"en","port":1}"#, "이미 있으면 쓰지 않는다");
}

#[test]
fn install_omp_project_writes_into_the_current_folder_only() {
    let sb = Sandbox::new();
    let out = sb.run("linux", free_port(), &["install-omp", "--project"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(sb.dir.path().join(".omp/agents/vibecoder-docent.md").is_file() && sb.dir.path().join(".omp/extensions/vibecoder-docent-command.ts").is_file());
    assert!(!sb.home().join(".omp").exists());
}

#[test]
fn install_omp_rejects_unknown_options_like_0x() {
    let sb = Sandbox::new();
    let out = sb.run("linux", free_port(), &["install-omp", "--bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("docent install-omp: 알 수 없는 옵션이에요: --bogus\nusage: docent install-omp [--project]"), "{}", text(&out.stderr));
    assert!(!sb.home().join(".omp").exists());
}

#[test]
fn setup_yes_installs_the_omp_files_and_points_at_secret_set_but_registers_nothing() {
    let sb = Sandbox::new();
    let out = sb.run("macos", free_port(), &["setup", "--yes"]);
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{}{}", stdout, text(&out.stderr));
    assert!(stdout.contains("[ok] omp") && stdout.contains("docent secret set jev") && stdout.contains("docent secret set telegram"), "{stdout}");
    assert!(sb.home().join(".omp/agent/agents/vibecoder-docent.md").is_file());
    assert!(!sb.home().join("Library").exists(), "no service without --service");
    assert!(sb.runner_calls().is_empty() && !stdout.contains("브라우저를 열었어요"));
}

#[test]
fn setup_yes_service_registers_the_launch_agent_through_the_runner() {
    let sb = Sandbox::new();
    let out = sb.run("macos", free_port(), &["setup", "--yes", "--service"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(plist_path(&sb.home(), LABEL).is_file());
    assert!(sb.runner_calls().iter().any(|call| call.starts_with("launchctl bootstrap gui/")), "{:?}", sb.runner_calls());
}

#[test]
fn setup_reports_a_refused_service_and_still_installs_the_rest() {
    let sb = Sandbox::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let out = sb.run("macos", listener.local_addr().unwrap().port(), &["setup", "--yes", "--service"]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("서비스를 등록하지 못했어요"), "{}", text(&out.stderr));
    assert!(sb.home().join(".omp/agent/agents/vibecoder-docent.md").is_file());
    assert!(!plist_path(&sb.home(), LABEL).exists());
}

#[test]
fn setup_asks_one_question_at_a_time_and_enter_means_yes() {
    let sb = Sandbox::new();
    // 컴퓨터 이름에 my-box, 질문 셋(omp 연동, 서비스, 브라우저)에 n, Enter(예), n. 이름이 저장되고 서비스만 등록된다.
    let mut cmd = sb.docent("macos", free_port(), &["setup"]);
    let mut child = cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), b"my-box\nn\n\nn\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!sb.home().join(".omp").exists() && plist_path(&sb.home(), LABEL).is_file());
    assert!(fs::read_to_string(sb.home().join(".docent/config.json")).unwrap().contains(r#""machineName": "my-box""#));
}

#[cfg(unix)]
#[test]
fn uninstall_removes_the_service_and_the_commands_but_keeps_the_history_unless_purged() {
    let sb = Sandbox::new();
    let port = free_port();
    assert!(sb.run("macos", port, &["service", "install"]).status.success());
    let bin = sb.bin_dir();
    fs::create_dir_all(&bin).unwrap();
    let app_exe = sb.dir.path().join("Docent.app-docent");
    fs::write(&app_exe, "bin").unwrap();
    fs::write(bin.join("docent"), "bin").unwrap();
    std::os::unix::fs::symlink(&app_exe, bin.join("docent-tui")).unwrap();
    std::os::unix::fs::symlink(&app_exe, bin.join("docent-mobile")).unwrap();
    fs::write(bin.join("other-tool"), "keep").unwrap();
    let history = sb.home().join(".docent");
    fs::create_dir_all(&history).unwrap();
    fs::write(history.join("learning.json"), "{}").unwrap();

    let out = sb.run("macos", port, &["uninstall"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!plist_path(&sb.home(), LABEL).exists());
    assert!(sb.runner_calls().iter().any(|call| call.starts_with("launchctl bootout gui/")));
    for name in ["docent", "docent-tui", "docent-mobile"] {
        assert!(fs::symlink_metadata(bin.join(name)).is_err(), "{name} removed");
    }
    assert!(app_exe.is_file() && bin.join("other-tool").is_file(), "a link's target and unrelated files stay");
    assert!(history.join("learning.json").is_file());
    assert!(text(&out.stdout).contains("docent uninstall --purge"));

    let out = sb.run("macos", port, &["uninstall", "--purge"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!history.exists());
    // 이미 지워진 뒤의 제거도 오류가 아니다.
    assert!(sb.run("macos", port, &["uninstall"]).status.success());
}

#[test]
fn purge_refuses_to_delete_the_home_folder_itself() {
    let sb = Sandbox::new();
    let mut cmd = sb.docent("macos", free_port(), &["uninstall", "--purge"]);
    cmd.env("DOCENT_HOME", sb.home());
    fs::write(sb.home().join("keep.txt"), "x").unwrap();
    fs::write(sb.home().join("config.json"), r#"{"language":"ko"}"#).unwrap();
    let out = cmd.output().unwrap();
    assert!(!out.status.success());
    assert!(sb.home().join("keep.txt").is_file());
}

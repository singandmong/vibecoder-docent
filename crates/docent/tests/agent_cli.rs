//! 모르는 에이전트 붙이기(ADR 0155): 예제 연결 프로그램(`adapters/acp/bridge-example.mjs`)을 `docent agent` 로 등록하고
//! 켜져 있는 서버의 목록, 전사, 라이브 카드까지 본다. Node 가 필요하다(CI 와 개발 환경에 있다).
#![cfg(debug_assertions)]
mod e_common;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Output, Stdio};
use std::time::{Duration, Instant};

use e_common::{Sandbox, free_port, text};

fn node() -> PathBuf {
    let name = if cfg!(windows) { "node.exe" } else { "node" };
    std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|d| d.join(name)).find(|p| p.is_file()).expect("node")
}

fn run(sb: &Sandbox, args: &[&str]) -> Output {
    sb.run("linux", free_port(), args)
}

/// 기록 폴더 하나와 그것을 읽는 연결 프로그램. 세션 id 에 빈칸과 한글을 넣어 id 가 그대로 오가는지도 본다.
fn bridge(sb: &Sandbox) -> (PathBuf, Vec<String>) {
    let logs = sb.home().join("my logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(
        logs.join("첫 세션.jsonl"),
        concat!(
            r#"{"role":"user","text":"로그인 고쳐줘","cwd":"/work/demo"}"#, "\n",
            r#"{"role":"tool","text":"login.rs 고치기"}"#, "\n",
            r#"{"role":"tool","text":"묻기","questions":[{"question":"배포할까요?","options":[{"label":"네"}]}]}"#, "\n",
            r#"{"role":"assistant","text":"로그인을 고쳤어요"}"#, "\n"
        ),
    )
    .unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../adapters/acp/bridge-example.mjs");
    let command = [node(), script, logs.clone()].iter().map(|p| p.to_string_lossy().into_owned()).collect();
    (logs, command)
}

fn add(sb: &Sandbox, id: &str, command: &[String]) -> Output {
    let mut args = vec!["agent", "add", id, "--"];
    args.extend(command.iter().map(String::as_str));
    run(sb, &args)
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve(sb: &Sandbox, port: u16) -> Server {
    started(&mut sb.docent("linux", port, &["--no-open", "--port", &port.to_string()]))
}

fn started(cmd: &mut std::process::Command) -> Server {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains("http://127.0.0.1") {
        line.clear();
        assert!(out.read_line(&mut line).unwrap() > 0, "서버가 켜지지 않았다");
    }
    std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
    Server(child)
}

fn open(port: u16, path: &str) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").unwrap();
    stream
}

fn get(port: u16, path: &str) -> String {
    let mut out = String::new();
    open(port, path).read_to_string(&mut out).unwrap();
    out
}

#[test]
fn an_unknown_agent_joins_a_running_server_and_its_new_answers_become_cards() {
    let sb = Sandbox::new();
    let (logs, command) = bridge(&sb);
    let port = free_port();
    fs::create_dir_all(sb.home()).unwrap();
    let _server = serve(&sb, port);
    assert!(!get(port, "/api/sessions").contains("my-agent"));

    let out = add(&sb, "my-agent", &command);
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", text(&out.stderr));
    assert!(stdout.contains("[ok] my-agent (bridge-example 1): 세션 1개") && stdout.contains("내 말 1, AI 답 1, 도구 사용 2"), "{stdout}");
    let config = fs::read_to_string(sb.home().join(".docent/config.json")).unwrap();
    assert!(config.contains(r#""language": "ko""#) && config.contains("bridge-example.mjs"), "다른 설정은 남는다: {config}");

    // 서버를 다시 켜지 않아도 나온다.
    let sid = "my-agent:%EC%B2%AB%20%EC%84%B8%EC%85%98";
    // 느린 컴퓨터에서는 첫 목록이 다음 번에 나온다.
    let sessions = (0..10).map(|n| (std::thread::sleep(Duration::from_secs(u64::from(n > 0))), get(port, "/api/sessions")).1).find(|list| list.contains("my-agent")).expect("등록한 에이전트의 세션");
    assert!(sessions.contains(&format!(r#""id":"{sid}""#)) && sessions.contains(r#""provider":"my-agent""#) && sessions.contains("로그인 고쳐줘") && sessions.contains(r#""project":"demo""#), "{sessions}");
    let query = sid.replace('%', "%25").replace(':', "%3A");
    let md = get(port, &format!("/api/transcript?id={query}"));
    assert!(md.contains("로그인을 고쳤어요") && md.contains("→ tool(login.rs 고치기)") && md.contains("배포할까요?"), "{md}");
    assert!(get(port, "/api/transcript?id=my-agent%3Anope").starts_with("HTTP/1.1 404"));

    // 지난 카드가 나오고, 새로 쓴 답이 새 카드가 된다.
    let mut live = BufReader::new(open(port, &format!("/api/live?id={query}&profileId=default")));
    live.get_ref().set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let mut wait_for = |want: &str| {
        let (started, mut line) = (Instant::now(), String::new());
        while !line.contains(want) {
            line.clear();
            assert!(live.read_line(&mut line).unwrap() > 0 && started.elapsed() < Duration::from_secs(60), "{want}");
        }
        line
    };
    assert!(wait_for("로그인을 고쳤어요").contains(r#""past":true"#));
    wait_for("hello");
    let mut log = fs::OpenOptions::new().append(true).open(logs.join("첫 세션.jsonl")).unwrap();
    writeln!(log, r#"{{"role":"user","text":"시험도 돌려줘"}}"#).unwrap();
    writeln!(log, r#"{{"role":"assistant","text":"시험이 모두 통과했어요"}}"#).unwrap();
    drop(log);
    assert!(!wait_for("시험이 모두 통과했어요").contains(r#""past":true"#));

    let doctor = text(&sb.run("linux", port, &["doctor", "--json"]).stdout);
    assert!(doctor.contains(r#""id": "my-agent""#) && doctor.contains(r#""my-agent": 1"#), "{doctor}");
    assert!(text(&run(&sb, &["agent", "test", "my-agent"]).stdout).contains("AI 답 2"));
    assert!(run(&sb, &["agent", "remove", "my-agent"]).status.success());
    assert!(!get(port, "/api/sessions").contains("my-agent") && logs.join("첫 세션.jsonl").is_file());
}

/// ACP 가 없는 도구: 기록 규칙 하나로 붙고, 새로 쓴 답이 카드가 된다(ADR 0159).
#[test]
fn a_record_rule_reads_a_tool_that_does_not_speak_acp() {
    let sb = Sandbox::new();
    let logs = sb.home().join(".my-tool/sessions/work");
    fs::create_dir_all(&logs).unwrap();
    let log = logs.join("첫 세션.jsonl");
    let say = |role: &str, text: &str| format!(r#"{{"cwd":"/work/demo","who":"{role}","body":[{{"type":"text","text":"{text}"}}],"token":"never-shown"}}"#) + "\n";
    fs::write(&log, [say("system", "숨은 지시"), say("human", "로그인 고쳐줘"), say("ai", "로그인을 고쳤어요")].concat()).unwrap();
    let rule = sb.dir.path().join("rule.json");
    let write = |root: &str, user: &str| fs::write(&rule, format!(r#"{{"root":"{root}","files":"*/*.jsonl","role":"who","user":"{user}","assistant":"ai","text":"body","cwd":"cwd"}}"#)).unwrap();
    let port = free_port();
    let _server = serve(&sb, port);
    let add = || run(&sb, &["agent", "add", "my-tool", "--files", rule.to_str().unwrap()]);

    // 넓은 폴더, 틀린 역할은 저장하지 않고 고칠 거리를 알려 준다.
    for root in ["~", "~/.config", "~/.ssh", "/"] {
        fs::create_dir_all(sb.home().join(root.trim_start_matches(['~', '/']))).unwrap();
        write(root, "human");
        let out = add();
        assert!(!out.status.success() && text(&out.stderr).contains("이 폴더는 읽지 않아요"), "{root}: {}", text(&out.stderr));
    }
    write("~/.my-tool/sessions", "user");
    let out = add();
    assert!(!out.status.success() && text(&out.stderr).contains("역할 칸에서 본 값: system, human, ai"), "{}", text(&out.stderr));
    assert!(!fs::read_to_string(sb.home().join(".docent/config.json")).unwrap().contains("my-tool"));

    write("~/.my-tool/sessions", "human");
    let out = add();
    assert!(out.status.success() && text(&out.stdout).contains("세션 1개") && text(&out.stdout).contains("내 말 1, AI 답 1"), "{}{}", text(&out.stdout), text(&out.stderr));
    let sid = "my-tool:work%2F%EC%B2%AB%20%EC%84%B8%EC%85%98.jsonl";
    let sessions = (0..10).map(|n| (std::thread::sleep(Duration::from_secs(u64::from(n > 0))), get(port, "/api/sessions")).1).find(|list| list.contains("my-tool")).expect("규칙으로 읽은 세션");
    assert!(sessions.contains(&format!(r#""id":"{sid}""#)) && sessions.contains("로그인 고쳐줘") && sessions.contains(r#""project":"demo""#), "{sessions}");
    let query = sid.replace('%', "%25").replace(':', "%3A");
    let md = get(port, &format!("/api/transcript?id={query}"));
    assert!(md.contains("로그인을 고쳤어요") && !md.contains("숨은 지시") && !md.contains("never-shown"), "적은 칸만 나온다: {md}");
    // 목록에 없는 자리는 id 를 지어 물어도 읽지 않는다.
    fs::write(sb.home().join(".my-tool/other.jsonl"), say("human", "밖의 글")).unwrap();
    assert!(!get(port, "/api/transcript?id=my-tool%3A..%252Fother.jsonl").contains("밖의 글"));

    let mut live = BufReader::new(open(port, &format!("/api/live?id={query}&profileId=default")));
    live.get_ref().set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let mut wait_for = |want: &str| {
        let (started, mut line) = (Instant::now(), String::new());
        while !line.contains(want) {
            line.clear();
            assert!(live.read_line(&mut line).unwrap() > 0 && started.elapsed() < Duration::from_secs(60), "{want}");
        }
        line
    };
    wait_for("hello");
    let mut file = fs::OpenOptions::new().append(true).open(&log).unwrap();
    file.write_all([say("human", "시험도 돌려줘"), say("ai", "시험이 모두 통과했어요")].concat().as_bytes()).unwrap();
    drop(file);
    assert!(!wait_for("시험이 모두 통과했어요").contains(r#""past":true"#));

    // 서버가 켜져 있고 기록을 읽었어도 설명할 AI 가 없으면 다 된 것이 아니다.
    let doctor = sb.run("linux", port, &["doctor", "--json"]);
    assert!(!doctor.status.success() && text(&doctor.stdout).contains(r#""my-tool": 1"#) && text(&doctor.stdout).contains(r#""ok": false"#), "{}", text(&doctor.stdout));
    assert!(run(&sb, &["agent", "remove", "my-tool"]).status.success() && log.is_file());
}

/// 링크로 폴더 밖을 가리키는 파일은 읽지 않는다.
#[cfg(unix)]
#[test]
fn a_record_rule_does_not_follow_links_out_of_its_folder() {
    let sb = Sandbox::new();
    let logs = sb.home().join(".my-tool");
    fs::create_dir_all(&logs).unwrap();
    let outside = sb.home().join("private.jsonl");
    fs::write(&outside, "{\"r\":\"u\",\"t\":\"밖의 말\"}\n{\"r\":\"a\",\"t\":\"밖의 답\"}\n").unwrap();
    std::os::unix::fs::symlink(&outside, logs.join("a.jsonl")).unwrap();
    let rule = sb.dir.path().join("rule.json");
    fs::write(&rule, r#"{"root":"~/.my-tool","files":"*.jsonl","role":"r","user":"u","assistant":"a","text":"t"}"#).unwrap();
    let out = run(&sb, &["agent", "add", "my-tool", "--files", rule.to_str().unwrap()]);
    assert!(!out.status.success() && text(&out.stderr).contains("기록 파일을 찾지 못했어요"), "{}", text(&out.stderr));
}

/// 데스크톱 앱만 깐 컴퓨터: 앱 자료 폴더의 Claude Code 로 설명한다. 버전은 글자가 아니라 수로 견준다.
#[cfg(target_os = "macos")]
#[test]
fn the_claude_inside_the_desktop_app_explains() {
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::new();
    let port = free_port();
    let app = |version: &str| sb.home().join(format!("Library/Application Support/Claude/claude-code/{version}/claude.app/Contents/MacOS/claude"));
    for (version, answer) in [("2.1.9/abc", "OLD"), ("2.1.10", "NEW")] {
        let bin = app(version);
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, format!("#!/bin/sh\ncat >/dev/null\necho {answer} >>\"{}\"\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"OK\"}}'\n", sb.dir.path().join("asked").display())).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _server = started(sb.docent("linux", port, &["--no-open", "--port", &port.to_string()]).env_remove("CLAUDE_BIN").env("OMP_BIN", ""));
    let agents = get(port, "/api/agents");
    assert!(agents.contains(r#""tools":["Claude Code"]"#) && agents.contains(r#""checked":null"#) && agents.contains("guide"), "부르기 전에는 준비됐다고 하지 않는다: {agents}");
    // doctor 의 셸에는 도구가 없어도 서버가 부른다.
    let doctor = text(&sb.docent("linux", port, &["doctor", "--json", "--probe"]).env("OMP_BIN", "").output().unwrap().stdout);
    assert!(doctor.contains(r#""Claude Code""#) && doctor.contains(r#""ok": true"#), "{doctor}");
    assert_eq!(fs::read_to_string(sb.dir.path().join("asked")).unwrap(), "NEW\n");
    assert!(get(port, "/api/agents").contains(r#""checked":{"ok":true}"#));
}

#[test]
fn guide_prints_the_agent_guide() {
    let sb = Sandbox::new();
    let out = run(&sb, &["guide"]);
    assert!(out.status.success() && out.stdout == include_bytes!("../../../INSTALL-AGENT.md"));
}

/// `~/.local/bin/opencode`: 알려진 이름으로 깔린 도구처럼 연결 프로그램을 띄운다.
#[cfg(unix)]
fn known_agent(sb: &Sandbox) {
    use std::os::unix::fs::PermissionsExt;
    let (_, command) = bridge(sb);
    let bin = sb.home().join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let quoted: Vec<String> = command.iter().map(|c| format!("'{c}'")).collect();
    fs::write(bin.join("opencode"), format!("#!/bin/sh\n[ \"$1\" = acp ] && exec {}\n", quoted.join(" "))).unwrap();
    fs::set_permissions(bin.join("opencode"), fs::Permissions::from_mode(0o755)).unwrap();
}

/// `docent setup` 이 이 컴퓨터의 알려진 도구를 찾아 묻고, 예라고 하면 연결한다. `--yes` 는 알려 주기만 한다.
#[cfg(unix)]
#[test]
fn setup_finds_a_known_agent_and_connects_it_when_asked() {
    let sb = Sandbox::new();
    known_agent(&sb);
    let config = || fs::read_to_string(sb.home().join(".docent/config.json")).unwrap();

    let out = sb.docent("macos", free_port(), &["setup", "--yes"]).env("DOCENT_FIND_AGENTS", "opencode").output().unwrap();
    assert!(text(&out.stdout).contains("에이전트: opencode") && !config().contains("agents"), "{}", text(&out.stdout));

    // 이름, omp 연동 n, opencode 예, 서비스 n, 브라우저 n.
    let mut child = sb.docent("macos", free_port(), &["setup"]).env("DOCENT_FIND_AGENTS", "opencode").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"\nn\n\nn\nn\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(text(&out.stdout).contains("[ok] opencode") && config().contains("/.local/bin/opencode"), "{}{}", text(&out.stdout), config());
}

/// 설정창의 연결 버튼(ADR 0156): 화면은 이름만 보내고, 이 컴퓨터에서 찾은 도구만 붙는다. 다른 기기에서 온 요청은 거절한다.
#[cfg(unix)]
#[test]
fn the_settings_button_connects_a_found_tool_by_name_only() {
    let sb = Sandbox::new();
    known_agent(&sb);
    let port = free_port();
    let mut child = sb.docent("macos", port, &["--no-open", "--port", &port.to_string()]);
    let _server = started(child.env("DOCENT_FIND_AGENTS", "opencode"));
    let post = |body: &str, extra: &str| {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(stream, "POST /api/agents HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        out
    };
    let config = || fs::read_to_string(sb.home().join(".docent/config.json")).unwrap();
    let found = get(port, "/api/agents");
    assert!(found.contains(r#"{"id":"opencode","connected":false,"known":true}"#) && !found.contains(".local/bin"), "명령은 화면에 보내지 않는다: {found}");

    assert!(post(r#"{"id":"opencode","connect":true}"#, "Tailscale-User-Login: a@b\r\n").starts_with("HTTP/1.1 403"));
    assert!(post(r#"{"id":"evil","connect":true,"command":["/bin/sh","-c","id"]}"#, "").starts_with("HTTP/1.1 404"));
    assert!(post(r#"{"id":"opencode","connect":true,"folder":"relative"}"#, "").starts_with("HTTP/1.1 400"));
    assert!(post(r#"{"connect":true}"#, "").starts_with("HTTP/1.1 400"));
    assert!(!config().contains("agents"));

    let on = post(r#"{"id":"opencode","connect":true,"command":["/bin/sh"]}"#, "");
    assert!(on.contains(r#""connected":true"#) && on.contains(r#""sessions":1"#) && config().contains("/.local/bin/opencode") && !config().contains("/bin/sh"), "{on}{}", config());
    assert!(get(port, "/api/sessions").contains(r#""provider":"opencode""#));
    let off = post(r#"{"id":"opencode","connect":false}"#, "");
    assert!(off.contains(r#""connected":false"#) && !config().contains("/.local/bin/opencode"), "{off}");
}

#[test]
fn what_cannot_be_read_is_not_saved_and_says_why() {
    let sb = Sandbox::new();
    let script = |name: &str, body: &str| {
        let path = sb.dir.path().join(name);
        fs::write(&path, format!("import {{ createInterface }} from 'node:readline';\nconst send = (f) => console.log(JSON.stringify({{ jsonrpc: '2.0', ...f }}));\ncreateInterface({{ input: process.stdin }}).on('line', (l) => {{ const {{ id, method, params }} = JSON.parse(l); {body} }});")).unwrap();
        vec![node().to_string_lossy().into_owned(), path.to_string_lossy().into_owned()]
    };
    let hello = |caps: &str| format!("if (method === 'initialize') return send({{ id, result: {{ protocolVersion: 1, agentCapabilities: {caps} }} }});");
    let full = hello("{ loadSession: true, sessionCapabilities: { list: {} } }");
    let docent = vec![env!("CARGO_BIN_EXE_docent").to_string(), "--version".to_string()];
    for (command, why) in [
        (docent, "ACP로 답하지 않았어요"),
        (vec![node().to_string_lossy().into_owned(), "-e".into(), "console.error('hi\\nError: install was not finished'); process.exit(1)".into()], "Error: install was not finished"),
        (script("nolist.mjs", &hello("{ loadSession: true }")), "세션 목록을 주지 않아요"),
        (script("noload.mjs", &format!("{} send({{ id, result: {{ sessions: [] }} }});", hello("{ sessionCapabilities: { list: {} } }"))), "지난 대화를 주지 않아요"),
        (script("login.mjs", &format!("{full} send({{ id, error: {{ code: -32000, message: 'auth' }} }});")), "로그인이 필요해요"),
        (script("broken.mjs", &format!("{full} send({{ id, error: {{ code: -32603, message: 'disk is gone' }} }});")), "disk is gone"),
        (vec!["/nonexistent/agent".to_string()], "실행 파일을 찾지 못했어요"),
    ] {
        let out = add(&sb, "foo", &command);
        assert!(out.status.code() == Some(1) && text(&out.stderr).contains(why), "{why}: {}{}", text(&out.stdout), text(&out.stderr));
    }
    assert!(!fs::read_to_string(sb.home().join(".docent/config.json")).unwrap().contains("agents"));
    for args in [&["agent", "add", "claude", "--", "x"][..], &["agent", "add", "Foo", "--", "x"], &["agent", "add", "foo"], &["agent", "add", "foo", "x"], &["agent"], &["agent", "bogus"]] {
        assert_eq!(run(&sb, args).status.code(), Some(2), "{args:?}");
    }
}

/// 작업 폴더를 알려 줘야 그 폴더의 세션만 주는 에이전트(Qwen Code, Kimi CLI). 등록할 때 있던 폴더와, 다른 도구의 세션에서 본 폴더로 묻는다.
#[test]
fn an_agent_that_lists_per_folder_is_asked_about_known_folders() {
    let sb = Sandbox::new();
    let folder = |name: &str| {
        let path = sb.dir.path().join(name);
        fs::create_dir_all(&path).unwrap();
        fs::canonicalize(path).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_string()
    };
    let (one, two) = (folder("one"), folder("two"));
    let script = sb.dir.path().join("folders.mjs");
    fs::write(
        &script,
        r#"import { createInterface } from "node:readline";
const send = (f) => console.log(JSON.stringify({ jsonrpc: "2.0", ...f }));
createInterface({ input: process.stdin }).on("line", (l) => {
  const { id, method, params } = JSON.parse(l);
  if (method === "initialize") return send({ id, result: { protocolVersion: 1, agentCapabilities: { loadSession: true, sessionCapabilities: { list: {} } } } });
  if (method === "session/list") return /(one|two)$/.test(params.cwd ?? "") ? send({ id, result: { sessions: [{ sessionId: params.cwd.slice(-3), cwd: params.cwd, title: "in " + params.cwd.slice(-3), updatedAt: "2026-12-24T00:00:00Z" }] } })
    : params.cwd ? send({ id, error: { code: -32602, message: "no such folder" } }) : send({ id, result: { sessions: [] } });
  send({ method: "session/update", params: { sessionId: params.sessionId, update: { sessionUpdate: "user_message_chunk", content: { type: "text", text: "hi" } } } });
  send({ id, result: {} });
});"#,
    )
    .unwrap();
    let out = sb.docent("linux", free_port(), &["agent", "add", "per-folder", "--", node().to_str().unwrap(), script.to_str().unwrap()]).current_dir(&one).output().unwrap();
    assert!(text(&out.stdout).contains("세션 1개"), "{}{}", text(&out.stdout), text(&out.stderr));
    assert!(fs::read_to_string(sb.home().join(".docent/config.json")).unwrap().contains("agentFolders"));

    // 두 번째 폴더는 Claude Code 세션에서 알게 된다.
    let claude = sb.home().join(".claude/projects/-two");
    fs::create_dir_all(&claude).unwrap();
    let line = format!(r#"{{"type":"user","uuid":"a","timestamp":"2026-12-24T00:00:00Z","cwd":{},"sessionId":"s1","message":{{"role":"user","content":[{{"type":"text","text":"안녕"}}]}}}}"#, format!("{two:?}"));
    fs::write(claude.join("s1.jsonl"), line + "\n").unwrap();
    let port = free_port();
    let _server = serve(&sb, port);
    let both = (0..20).any(|n| {
        std::thread::sleep(Duration::from_secs(u64::from(n > 0)));
        let list = get(port, "/api/sessions");
        list.contains("in one") && list.contains("in two")
    });
    assert!(both, "{}", get(port, "/api/sessions"));
}

/// 말이 많고 물어보기까지 하는 에이전트: 섞인 안내 글, 여러 쪽 목록, 권한과 파일 요청. 도슨트는 모두 거절하고 읽기만 한다.
#[test]
fn a_chatty_agent_is_refused_everything_but_reading() {
    let sb = Sandbox::new();
    let (path, seen) = (sb.dir.path().join("chatty.mjs"), sb.dir.path().join("seen"));
    fs::write(
        &path,
        format!(
            r#"import {{ createInterface }} from "node:readline";
import {{ appendFileSync }} from "node:fs";
const send = (f) => console.log(JSON.stringify({{ jsonrpc: "2.0", ...f }}));
console.log("Welcome to chatty!");
let load;
createInterface({{ input: process.stdin }}).on("line", (l) => {{
  appendFileSync({seen:?}, l + "\n" + Object.keys(process.env).filter((k) => /TELEGRAM_TOKEN|TYPESAFE/.test(k)).join() + "\n");
  const {{ id, method, params, result, error }} = JSON.parse(l);
  if (method === "initialize") send({{ id, result: {{ protocolVersion: 1, agentCapabilities: {{ loadSession: true, sessionCapabilities: {{ list: {{}} }} }} }} }});
  else if (method === "session/list") send({{ id, result: params.cursor ? {{ sessions: [{{ sessionId: "b", cwd: "/w" }}], nextCursor: "2" }} : {{ sessions: [{{ sessionId: "a", cwd: "/w", updatedAt: "2026-12-24T00:00:00Z" }}], nextCursor: "2" }} }});
  else if (method === "session/load") {{ load = id; send({{ id: "p", method: "session/request_permission", params: {{}} }}); }}
  else if (id === "p") {{ if (result.outcome.outcome !== "cancelled") process.exit(1); send({{ id: "f", method: "fs/read_text_file", params: {{}} }}); }}
  else if (id === "f" && error) {{
    for (const sessionId of ["other", "a"]) send({{ method: "session/update", params: {{ sessionId, update: {{ sessionUpdate: "agent_message_chunk", content: {{ type: "text", text: "hi" }} }} }} }});
    send({{ id: load, result: {{}} }});
  }}
}});"#
        ),
    )
    .unwrap();
    let mut cmd = sb.docent("linux", free_port(), &["agent", "add", "chatty", "--", node().to_str().unwrap(), path.to_str().unwrap()]);
    let out = cmd.env("DOCENT_TELEGRAM_TOKEN", "x").env("TYPESAFE_API_KEY", "x").output().unwrap();
    assert!(text(&out.stdout).contains("세션 2개") && text(&out.stdout).contains("내 말 0, AI 답 1, 도구 사용 0"), "{}{}", text(&out.stdout), text(&out.stderr));
    let seen = fs::read_to_string(seen).unwrap();
    assert!(!seen.contains("session/prompt") && !seen.contains("session/new") && !seen.contains("TELEGRAM") && !seen.contains("TYPESAFE"), "{seen}");
}

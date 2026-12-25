//! omp 없이 설명하기(ADR 0153): 실제 서버에 가짜 Claude Code 를 붙여 질문, 이어 묻기, 도구가 없는 경우를 본다.
#![cfg(unix)]
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// 받은 인자, 접속 환경변수, 입력을 `calls` 에 남기고 Claude Code 의 stream-json 으로 답한다. 켜 둔 대화(`--input-format`)면 한 줄마다 답한다.
const CLAUDE: &str = r#"#!/bin/sh
n=$(ls "$CALLS" | wc -l | tr -d ' ')
printf '%s\n' "$@" > "$CALLS/$n.args"
echo "$ANTHROPIC_BASE_URL $ANTHROPIC_AUTH_TOKEN $UNRELATED" > "$CALLS/$n.env"
answer() {
echo '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"도구가 낸 답"}}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"도구가 낸 답","usage":{"input_tokens":2,"cache_creation_input_tokens":30,"cache_read_input_tokens":400,"output_tokens":5}}'
}
echo '{"type":"system","subtype":"init"}'
case "$*" in
*--input-format*) while IFS= read -r line; do printf '%s\n' "$line" >> "$CALLS/$n.in"; answer; [ -e "$CALLS/../die" ] && exit 0; done ;;
*) cat > "$CALLS/$n.in"; answer ;;
esac
"#;

struct Server(Child, u16);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn start(home: &Path, omp: &str, claude: &str) -> Server {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    std::fs::create_dir_all(home.join(".docent")).unwrap();
    std::fs::create_dir_all(home.join("calls")).unwrap();
    std::fs::write(home.join(".docent/config.json"), r#"{"language":"ko"}"#).unwrap();
    let dir = home.join(".claude/projects/-work-demo");
    std::fs::create_dir_all(&dir).unwrap();
    let line = |id: &str, role: &str, text: &str| {
        format!(r#"{{"type":"{role}","uuid":"{id}","timestamp":"2026-12-20T00:00:0{}Z","cwd":"/work/demo","sessionId":"s1","message":{{"role":"{role}","model":"claude-opus-5-6","content":[{{"type":"text","text":"{text}"}}]}}}}"#, id.len())
    };
    std::fs::write(dir.join("s1.jsonl"), format!("{}\n{}\n", line("a", "user", "로그인 고쳐줘"), line("bb", "assistant", "로그인을 고쳤어요"))).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_docent"))
        .args(["--no-open", "--port", &port.to_string()])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("DOCENT_HOME", home.join(".docent"))
        .env("DOCENT_NO_KEYRING", "1")
        .env("CALLS", home.join("calls"))
        .env("OMP_BIN", omp)
        .env("CLAUDE_BIN", claude)
        .env("CODEX_BIN", "")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains("http://127.0.0.1") {
        line.clear();
        assert!(out.read_line(&mut line).unwrap() > 0, "서버가 켜지지 않았다");
    }
    std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
    Server(child, port)
}

fn post(port: u16, path: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let (method, length) = if body.is_empty() { ("GET", 0) } else { ("POST", body.len()) };
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}").unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

fn ask(port: u16, question: &str) -> String {
    let id = post(port, "/api/sessions", "").split("\"id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    post(port, "/api/ask", &format!(r#"{{"id":"{id}","question":"{question}","profileId":"default","difficulty":"EASY","requestId":"{question}"}}"#))
}

fn calls(home: &Path, kind: &str) -> Vec<String> {
    let mut files: Vec<_> = std::fs::read_dir(home.join("calls")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == kind)).collect();
    files.sort();
    files.iter().map(|f| std::fs::read_to_string(f).unwrap()).collect()
}

#[test]
fn claude_code_explains_with_the_session_model_when_omp_is_missing() {
    let home = tempfile::tempdir().unwrap();
    let claude = home.path().join("claude");
    script(&claude, CLAUDE);
    let server = start(home.path(), "/nonexistent/omp", claude.to_str().unwrap());
    let first = ask(server.1, "q-one");
    assert!(first.contains("도구가 낸 답") && first.contains("anthropic/claude-opus-5-6"), "{first}");
    assert!(calls(home.path(), "args").iter().any(|args| args.contains("--model\nclaude-opus-5-6\n") && args.contains("--no-session-persistence")));
    assert!(calls(home.path(), "in").iter().any(|input| input.contains("로그인을 고쳤어요") && input.contains("q-one")), "전사와 질문을 받는다");
    assert!(first.contains(r#""usage":{"input":2,"cacheWrite":30,"cacheRead":400,"output":5}"#), "{first}");
    // 이어 묻기는 켜 둔 프로세스에 새 질문만 보낸다.
    std::fs::write(home.path().join("die"), "").unwrap();
    ask(server.1, "q-two");
    let talk = calls(home.path(), "in").into_iter().find(|input| input.contains("이번 질문") && input.contains("q-one")).expect("대화");
    let lines: Vec<&str> = talk.lines().collect();
    assert!(lines.len() == 2 && lines[1].contains("q-two") && !lines[1].contains("로그인을 고쳤어요"), "{talk}");
    // 그사이 프로세스가 꺼졌으면 새로 띄워 앞 문답을 함께 보낸다.
    assert!(ask(server.1, "q-three").contains("도구가 낸 답"));
    let again = calls(home.path(), "in").into_iter().find(|input| input.contains("q-three") && input.contains("# 이번 질문")).expect("다시 띄운 대화");
    assert!(again.contains("q-one") && again.contains("q-two") && again.contains("로그인을 고쳤어요"));
}

/// 설정 파일에 다른 회사 모델 주소를 적어 둔 사람도 설명을 받는다(ADR 0160).
#[test]
fn claude_settings_with_another_endpoint_reach_claude_code() {
    let home = tempfile::tempdir().unwrap();
    let claude = home.path().join("claude");
    script(&claude, CLAUDE);
    std::fs::create_dir_all(home.path().join(".claude")).unwrap();
    std::fs::write(home.path().join(".claude/settings.json"), r#"{"env":{"ANTHROPIC_BASE_URL":"https://example.test/a","ANTHROPIC_AUTH_TOKEN":"tok-1","UNRELATED":"no"},"model":"glm-5","hooks":{"Stop":[]}}"#).unwrap();
    let server = start(home.path(), "/nonexistent/omp", claude.to_str().unwrap());
    assert!(ask(server.1, "q-one").contains("도구가 낸 답"));
    assert!(calls(home.path(), "env").iter().all(|env| env.trim() == "https://example.test/a tok-1"), "접속 정보만 간다");
    let args = calls(home.path(), "args").join("\n");
    assert!(args.contains("--settings\n") && !args.contains("tok-1"), "토큰은 명령줄에 없다: {args}");
}

#[test]
fn a_broken_omp_hands_over_to_claude_code() {
    let home = tempfile::tempdir().unwrap();
    let (claude, omp) = (home.path().join("claude"), home.path().join("omp"));
    script(&claude, CLAUDE);
    script(&omp, "#!/bin/sh\nexit 1\n");
    let server = start(home.path(), omp.to_str().unwrap(), claude.to_str().unwrap());
    let answer = ask(server.1, "q-one");
    assert!(answer.contains("도구가 낸 답"), "{answer}");
}

#[test]
fn without_any_tool_sessions_open_and_the_error_says_what_to_install() {
    let home = tempfile::tempdir().unwrap();
    let server = start(home.path(), "/nonexistent/omp", "");
    let answer = ask(server.1, "q-one");
    assert!(answer.contains("Claude Code, Codex, omp 중 하나를 설치"), "{answer}");
}

/// "더 자세히" 는 눌렀을 때만 쓰고(ADR 0154), 한 번 쓰면 저장해 두고 다시 모델을 부르지 않는다.
#[test]
fn details_are_written_once_when_asked_and_kept_with_the_answer() {
    let home = tempfile::tempdir().unwrap();
    let claude = home.path().join("claude");
    let detail = CLAUDE.replace(
        "\"$CALLS/$n.in\"; answer; [",
        "\"$CALLS/$n.in\"\ncase \"$line\" in *'자세히 쓰기: '*) printf '%s\\n' '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"더 자세히:\\n세부 첫 줄\\n\\n세부 둘째 줄\"}' ;; *) answer ;; esac\n[",
    );
    script(&claude, &detail);
    let server = start(home.path(), "/nonexistent/omp", claude.to_str().unwrap());
    let answer = ask(server.1, "q-one");
    assert!(answer.contains(r#""details":[]"#), "{answer}");
    let record = answer.split("\"recordId\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    let body = format!(r#"{{"profileId":"default","recordId":"{record}"}}"#);
    let written = post(server.1, "/api/ask/detail", &body);
    assert!(written.contains(r#""details":["세부 첫 줄\n\n세부 둘째 줄"]"#) && written.contains("도구가 낸 답"), "{written}");
    let details = || calls(home.path(), "in").iter().flat_map(|input| input.lines().map(str::to_string).collect::<Vec<_>>()).filter(|line| line.contains("자세히 쓰기: ")).collect::<Vec<_>>();
    let asked = details();
    assert!(asked.len() == 1 && asked[0].contains("q-one") && asked[0].contains("도구가 낸 답"), "{asked:?}");
    let again = post(server.1, "/api/ask/detail", &body);
    assert!(again.contains("세부 둘째 줄"), "{again}");
    assert_eq!(details().len(), 1, "두 번째는 저장된 것을 준다");
    let history = std::fs::read_to_string(home.path().join(".docent/learning.json")).unwrap();
    assert_eq!(history.matches(&format!("\"id\": \"{record}\"")).count().max(history.matches(&format!("\"id\":\"{record}\"")).count()), 1, "새 문답을 만들지 않는다");
    assert!(post(server.1, "/api/ask/detail", r#"{"profileId":"default","recordId":"none"}"#).starts_with("HTTP/1.1 404"));
}

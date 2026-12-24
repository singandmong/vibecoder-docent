//! `docent mcp`(ADR 0157): 두 세대의 규격, 켜져 있는 서버를 거친 설명, 취소, 꺼진 서버, 설정창의 버튼.
#![cfg(debug_assertions)]
mod e_common;

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use docent_core::js::{JsValue, parse};
use e_common::{Sandbox, free_port};

struct Mcp(Child, Option<ChildStdin>, Receiver<String>);
impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Mcp {
    fn start(sb: &Sandbox, port: u16, folder: &Path) -> Self {
        let mut child = sb.docent("linux", port, &["mcp"]).current_dir(folder).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
        let (input, out) = (child.stdin.take(), BufReader::new(child.stdout.take().unwrap()));
        let (tx, rx) = channel();
        std::thread::spawn(move || out.lines().map_while(Result::ok).try_for_each(|line| tx.send(line)));
        Mcp(child, input, rx)
    }
    fn send(&mut self, line: &str) {
        writeln!(self.1.as_mut().unwrap(), "{line}").unwrap();
    }
    fn next(&self) -> String {
        self.2.recv_timeout(Duration::from_secs(60)).expect("답")
    }
    /// 진행 알림을 건너뛴 다음 답.
    fn ask(&mut self, line: &str) -> String {
        self.send(line);
        loop {
            let got = self.next();
            if !got.contains("notifications/progress") {
                return got;
            }
        }
    }
}

const META: &str = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"claude-code","version":"1"},"io.modelcontextprotocol/clientCapabilities":{}}"#;

#[test]
fn both_protocol_generations_are_answered_and_a_stopped_docent_says_how_to_start() {
    let sb = Sandbox::new();
    let mut mcp = Mcp::start(&sb, free_port(), sb.dir.path());
    // 옛 규격: 고른 버전을 돌려주고 새 필드는 붙이지 않는다.
    let hello = mcp.ask(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"codex-mcp-client","version":"1"}}}"#);
    assert!(hello.contains(r#""id":0"#) && hello.contains(r#""protocolVersion":"2025-06-18""#) && hello.contains(r#""tools":{}"#), "{hello}");
    mcp.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    let list = mcp.ask(r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#);
    assert!(list.contains(r#""id":"a""#) && list.contains("explain_session") && list.contains("list_sessions") && !list.contains("resultType"), "{list}");
    assert!(mcp.ask(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#).contains("2025-11-25"));
    assert!(mcp.ask(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#).contains(r#""result":{}"#));
    // 새 규격.
    let found = mcp.ask(&format!(r#"{{"jsonrpc":"2.0","id":3,"method":"server/discover","params":{{{META}}}}}"#));
    assert!(found.contains(r#""supportedVersions":["2026-07-28"]"#) && found.contains(r#""resultType":"complete""#) && found.contains("ttlMs"), "{found}");
    assert!(mcp.ask(&format!(r#"{{"jsonrpc":"2.0","id":4,"method":"tools/list","params":{{{META}}}}}"#)).contains(r#""cacheScope":"public""#));
    let wrong = mcp.ask(&format!(r#"{{"jsonrpc":"2.0","id":5,"method":"tools/list","params":{{{}}}}}"#, META.replace("2026-07-28", "2099-01-01")));
    assert!(wrong.contains("-32022") && wrong.contains(r#""requested":"2099-01-01""#), "{wrong}");
    // 잘못된 요청.
    assert!(mcp.ask("not json").contains("-32700"));
    assert!(mcp.ask(r#"{"jsonrpc":"2.0","id":6,"method":"resources/list"}"#).contains("-32601"));
    assert!(mcp.ask(r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"nope"}}"#).contains("-32602"));
    assert!(mcp.ask(r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"explain_session","arguments":{}}}"#).contains(r#""isError":true"#));
    let off = mcp.ask(r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"explain_session","arguments":{"question":"뭐 했어?"}}}"#);
    assert!(off.contains(r#""isError":true"#) && off.contains("docent start"), "{off}");
    // stdin 이 닫히면 끝난다.
    mcp.1 = None;
    assert!(mcp.0.wait().unwrap().success());
}

#[cfg(unix)]
mod with_server {
    use super::*;
    use std::fs;
    use std::io::Read;
    use std::net::TcpStream;
    use std::os::unix::fs::PermissionsExt;

    /// 설명은 stream-json 으로 답하고(질문에 SLOW 가 있으면 오래 걸린다), `mcp` 명령은 인자를 남기고 등록 상태를 파일로 흉내 낸다.
    const CLAUDE: &str = r#"#!/bin/sh
here=$(dirname "$0")
if [ "$1" = mcp ]; then
  echo "$*" >> "$here/mcp.log"
  case "$2" in
    get) [ -f "$here/linked" ];;
    add) [ ! -f "$here/broken" ] || { echo "settings are locked" >&2; exit 1; }; touch "$here/linked";;
    remove) rm "$here/linked" 2>/dev/null;;
  esac
  exit $?
fi
case "$(cat)" in *SLOW*) touch "$here/slow"; exec sleep 60;; esac
printf '%s\n' '{"type":"system","subtype":"init"}' '{"type":"result","subtype":"success","is_error":false,"result":"로그인 화면을 고쳤어요.\n버튼이 이제 눌려요."}'
"#;

    fn session(sb: &Sandbox, name: &str, cwd: &Path, said: &str, minute: u32) {
        let dir = sb.home().join(format!(".claude/projects/-{name}"));
        fs::create_dir_all(&dir).unwrap();
        let line = |id: &str, role: &str, text: &str| {
            format!(r#"{{"type":"{role}","uuid":"{id}","timestamp":"2026-12-20T00:{minute:02}:0{}Z","cwd":"{}","sessionId":"{name}","message":{{"role":"{role}","model":"claude-opus-5-6","content":[{{"type":"text","text":"{text}"}}]}}}}"#, id.len(), cwd.display())
        };
        let path = dir.join(format!("{name}.jsonl"));
        fs::write(&path, format!("{}\n{}\n", line("a", "user", said), line("bb", "assistant", "고쳤어요"))).unwrap();
        // 목록의 차례는 파일 시각이다. 같은 밀리초에 쓰이지 않게 정해 준다.
        let at = std::time::SystemTime::now() - Duration::from_secs(u64::from(60 - minute) * 60);
        fs::File::options().write(true).open(&path).unwrap().set_modified(at).unwrap();
    }

    struct Server(Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn serve(sb: &Sandbox, port: u16) -> Server {
        let bin = sb.dir.path().join("claude");
        fs::write(&bin, CLAUDE).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = sb.docent("linux", port, &["--no-open", "--port", &port.to_string()]).env("OMP_BIN", "").env("CLAUDE_BIN", &bin).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        while !line.contains("http://127.0.0.1") {
            line.clear();
            assert!(out.read_line(&mut line).unwrap() > 0, "서버가 켜지지 않았다");
        }
        std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
        Server(child)
    }

    fn http(port: u16, method: &str, body: &str, extra: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(stream, "{method} /api/mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        out
    }

    fn text_of(reply: &str) -> String {
        let reply = parse(reply).unwrap();
        let JsValue::Array(content) = reply.get("result").get("content") else { panic!("{reply:?}") };
        content[0].get("text").as_str().unwrap().to_utf8_lossy()
    }

    #[test]
    fn a_tool_gets_the_explanation_of_its_own_folder_and_can_cancel() {
        let sb = Sandbox::new();
        // 임시 폴더에서 연 세션은 자동 실행으로 보고 목록에서 빠진다.
        let work = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let (app, other) = (work.path().join("app"), work.path().join("other"));
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&other).unwrap();
        session(&sb, "mine", &app, "로그인 고쳐줘", 1);
        session(&sb, "newer", &other, "결제 고쳐줘", 9);
        let port = free_port();
        let _server = serve(&sb, port);
        let mut mcp = Mcp::start(&sb, port, &app);
        let call = |id: u32, name: &str, args: &str| format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{name}","arguments":{args},"_meta":{{"progressToken":"p{id}"}}}}}}"#);

        let listed = text_of(&mcp.ask(&call(1, "list_sessions", "{}")));
        assert!(listed.contains("로그인 고쳐줘") && !listed.contains("결제"), "{listed}");
        let all = text_of(&mcp.ask(&call(2, "list_sessions", r#"{"all":true}"#)));
        assert!(all.find("결제").unwrap() < all.find("로그인").unwrap(), "최근 순: {all}");

        let told = text_of(&mcp.ask(&call(3, "explain_session", r#"{"question":"방금 뭐 한 거야?","difficulty":"EASY"}"#)));
        assert!(told.contains("로그인 화면을 고쳤어요.") && told.contains("버튼이 이제 눌려요.") && told.contains("설명한 세션: 로그인 고쳐줘"), "{told}");
        let id = parse(&all).unwrap().as_array().unwrap()[0].get("session_id").as_str().unwrap().to_utf8_lossy();
        assert!(text_of(&mcp.ask(&call(4, "explain_session", &format!(r#"{{"question":"이건 뭐야?","session_id":"{id}"}}"#)))).contains("결제 고쳐줘"));
        assert!(text_of(&mcp.ask(&call(5, "explain_session", r#"{"question":"?","session_id":"claude:nope"}"#))).contains("list_sessions"));
        // 서버가 거절한 이유가 그대로 온다.
        assert!(mcp.ask(&call(6, "explain_session", r#"{"question":"?","difficulty":"MAX"}"#)).contains(r#""isError":true"#));

        // 취소하면 답하지 않고, 서버의 설명 작업도 멈춘다. 진행 알림은 그 전까지만 온다.
        mcp.send(&call(7, "explain_session", r#"{"question":"SLOW"}"#));
        assert!(mcp.next().contains(r#""progressToken":"p7""#));
        while !sb.dir.path().join("slow").exists() {
            std::thread::sleep(Duration::from_millis(50));
        }
        mcp.send(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}"#);
        assert!(mcp.ask(r#"{"jsonrpc":"2.0","id":8,"method":"ping"}"#).contains(r#""id":8"#));
        assert_eq!(mcp.2.recv_timeout(Duration::from_secs(7)), Err(RecvTimeoutError::Timeout));
        assert!(text_of(&mcp.ask(&call(9, "explain_session", r#"{"question":"다시"}"#))).contains("로그인 화면을 고쳤어요."), "취소한 뒤에도 쓸 수 있다");
    }

    #[test]
    fn the_settings_button_registers_this_docent_through_the_tools_own_command() {
        let sb = Sandbox::new();
        let port = free_port();
        let _server = serve(&sb, port);
        let log = || fs::read_to_string(sb.dir.path().join("mcp.log")).unwrap_or_default();
        assert!(http(port, "GET", "", "").contains(r#"{"id":"claude","name":"Claude Code","connected":false}"#));
        assert!(http(port, "GET", "", "Tailscale-User-Login: a@b\r\n").starts_with("HTTP/1.1 403"));
        assert!(http(port, "POST", r#"{"id":"claude","connect":true}"#, "Tailscale-User-Login: a@b\r\n").starts_with("HTTP/1.1 403"));
        assert!(http(port, "POST", r#"{"id":"evil","connect":true}"#, "").starts_with("HTTP/1.1 404"));
        assert!(http(port, "POST", r#"{"id":"claude"}"#, "").starts_with("HTTP/1.1 400"));
        assert!(!log().contains("add"));

        let on = http(port, "POST", r#"{"id":"claude","connect":true,"command":["/bin/sh"]}"#, "");
        assert!(on.contains(r#""connected":true"#), "{on}");
        let added = log().lines().find(|line| line.starts_with("mcp add")).unwrap().to_string();
        assert!(added.starts_with("mcp add --scope user vibecoder-docent -- /") && added.ends_with(&format!("docent mcp --port {port}")), "{added}");
        assert!(http(port, "POST", r#"{"id":"claude","connect":false}"#, "").contains(r#""connected":false"#));

        assert!(http(port, "POST", r#"{"id":"claude","connect":false}"#, "").starts_with("HTTP/1.1 200"), "이미 지운 것을 해제해도 오류가 아니다");
        fs::write(sb.dir.path().join("broken"), "").unwrap();
        let failed = http(port, "POST", r#"{"id":"claude","connect":true}"#, "");
        assert!(failed.starts_with("HTTP/1.1 502") && failed.contains("settings are locked"), "{failed}");
    }
}

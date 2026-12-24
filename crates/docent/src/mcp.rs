//! `docent mcp`(ADR 0157). 다른 AI 도구가 띄우는 MCP 서버. stdin 으로 JSON-RPC 한 줄을 받고 stdout 으로 답한다.
//! 켜져 있는 도슨트 서버에 묻는 다리일 뿐이다. 서버를 켜거나 끄지 않고, 세션 기록이나 설정을 직접 읽지 않는다.
//! 규격 두 세대를 다 받는다: 요청마다 `_meta` 에 버전을 싣는 2026-07-28 과 `initialize` 로 시작하는 그 전 버전.
use std::collections::HashMap;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use docent_core::i18n::{t, t_with};
use docent_core::js::{JsValue, parse, stringify};
use docent_core::session_view::{agent_label, is_auto, split_title};
use docent_server::jv::{arr, is_str, object, s, set, string_or_empty};
use docent_tui::transport::HttpTransport;
use tokio::sync::{mpsc, oneshot};

use crate::cli::{lang, parse_options};

const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// 설명을 쓰는 동안 살아 있음을 알리는 간격. 조용하면 요청을 끊는 도구가 있다.
const TICK: Duration = Duration::from_secs(5);
const LIST_MAX: usize = 20;
/// 같은 폴더에 열려 있는 다른 세션을 알려 주는 수.
const OTHERS_MAX: usize = 3;

const INSTRUCTIONS: &str = "Vibecoder Docent explains, in plain everyday language, what an AI coding session did and why. \
Use it when the user wants something from this or another coding session explained simply. It only reads and explains. It never changes code.";
const EXPLAIN: &str = "Ask the docent to explain a coding session to a non-developer: what was just done, why, what an error means, what to ask for next. \
Call it only when the user asks for such an explanation or mentions the docent. Leave out session_id to use the newest session in the current project folder, which is normally this conversation. \
It takes about 10 seconds and uses the user's own AI plan. Show the returned text to the user as it is, in its own language.";
const LIST: &str = "List recent AI coding sessions on this computer, newest first, to find the session_id for explain_session. Covers the current project folder unless all is true.";

fn tools() -> JsValue {
    let text = |description: &str| object([("type", s("string")), ("description", s(description))]);
    let folder = || text("Absolute path of the project folder. Defaults to the folder this server was started in.");
    let level = object([("type", s("string")), ("enum", arr(["EASY", "NORMAL", "HARD"].map(s).to_vec())), ("description", s("Depth of the explanation. Leave out to use the user's own setting."))]);
    let explain = object([("question", text("What the user wants explained, in the user's own words.")), ("session_id", text("An id from list_sessions.")), ("folder", folder()), ("difficulty", level)]);
    let list = object([("folder", folder()), ("all", object([("type", s("boolean")), ("description", s("List sessions of every folder."))]))]);
    let tool = |name: &str, title: &str, description: &str, properties: JsValue, required: Vec<JsValue>, read_only: bool| {
        object([
            ("name", s(name)),
            ("title", s(title)),
            ("description", s(description)),
            ("inputSchema", object([("type", s("object")), ("properties", properties), ("required", arr(required))])),
            // 설명은 문답을 도슨트에 남기므로 읽기 전용이라고 하지 않는다.
            ("annotations", object([("readOnlyHint", JsValue::Bool(read_only)), ("destructiveHint", JsValue::Bool(false)), ("openWorldHint", JsValue::Bool(false))])),
        ])
    };
    arr(vec![
        tool("explain_session", "Explain a coding session", EXPLAIN, explain, vec![s("question")], false),
        tool("list_sessions", "List coding sessions", LIST, list, vec![], true),
    ])
}

fn capabilities() -> JsValue {
    object([("tools", object([]))])
}

fn server_info() -> JsValue {
    object([("name", s("vibecoder-docent")), ("title", s("Vibecoder Docent")), ("version", s(crate::cli::version()))])
}

/// 비교할 수 있는 폴더 경로. 링크와 대소문자(macOS)를 푼다. 없어진 폴더는 적힌 그대로.
fn real(path: &str) -> PathBuf {
    Path::new(path).canonicalize().unwrap_or_else(|_| PathBuf::from(path))
}

/// 세션이 그 폴더의 일인가: 2 같은 폴더, 1 위나 아래 폴더, 0 아님. 홈에서 연 세션은 모든 프로젝트의 위라서 같은 폴더일 때만 친다.
fn nearness(session: &JsValue, folder: &Path) -> u8 {
    let cwd = string_or_empty(session.get("cwd"));
    if cwd.is_empty() {
        return 0;
    }
    let home = cwd == string_or_empty(session.get("home"));
    let cwd = real(&cwd);
    if cwd == folder {
        2
    } else if cwd.starts_with(folder) || (!home && cwd.parent().is_some() && folder.starts_with(&cwd)) {
        1
    } else {
        0
    }
}

/// 이 폴더에서 설명할 세션과, 잘못 골랐을 수 있는 다른 열린 세션. `list` 는 최근 순이다.
/// 부른 도구(`claude-code`, `codex-mcp-client` 등)의 이름에 세션의 도구 이름이 있으면 그 도구의 세션을 먼저 본다.
fn choose<'a>(list: &'a [JsValue], folder: &Path, client: &str) -> Option<(&'a JsValue, Vec<&'a JsValue>)> {
    let ranked: Vec<(u8, &JsValue)> = list.iter().map(|session| (nearness(session, folder), session)).filter(|(rank, _)| *rank > 0).collect();
    let best = ranked.iter().map(|(rank, _)| *rank).max()?;
    let near: Vec<&JsValue> = ranked.into_iter().filter(|(rank, _)| *rank == best).map(|(_, session)| session).collect();
    let client = client.to_lowercase();
    let own = |session: &&&JsValue| client.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| !word.is_empty() && is_str(session.get("provider"), word));
    let picked = *near.iter().find(own).or(near.first())?;
    let others = near.into_iter().filter(|session| !std::ptr::eq(*session, picked) && *session.get("open") == JsValue::Bool(true)).take(OTHERS_MAX).collect();
    Some((picked, others))
}

fn title(session: &JsValue) -> String {
    let title = split_title(&string_or_empty(session.get("title"))).title;
    let title = if title.is_empty() { string_or_empty(session.get("first")) } else { title };
    title.chars().take(80).collect()
}

struct Mcp {
    net: HttpTransport,
    /// 띄운 도구의 작업 폴더. 홈이나 맨 위 폴더면 없다.
    folder: Option<String>,
    out: Mutex<std::io::Stdout>,
    /// 진행 중인 도구 호출. 답하거나 취소되면 빠진다. 먼저 뺀 쪽만 처리한다.
    running: Mutex<HashMap<String, oneshot::Sender<()>>>,
}

/// 도구 호출 하나.
struct Call {
    name: String,
    args: JsValue,
    client: String,
    progress: JsValue,
    request_id: String,
}

impl Mcp {
    fn send(&self, mut message: JsValue) {
        set(&mut message, "jsonrpc", s("2.0"));
        let mut out = self.out.lock().expect("stdout");
        // 읽는 쪽이 사라졌으면 stdin 도 곧 닫혀 끝난다.
        let _ = out.write_all(format!("{}\n", stringify(&message).unwrap_or_default()).as_bytes()).and_then(|()| out.flush());
    }

    fn fail(&self, id: &JsValue, code: i32, message: &str, data: Option<JsValue>) {
        let mut error = object([("code", JsValue::Number(f64::from(code))), ("message", s(message))]);
        if let Some(data) = data {
            set(&mut error, "data", data);
        }
        self.send(object([("id", id.clone()), ("error", error)]));
    }

    /// 이 컴퓨터에서 사람이 연 세션. 최근 순.
    async fn sessions(&self) -> Result<Vec<JsValue>, String> {
        let list = self.net.local_sessions().await.map_err(|e| if e.status == 0 { t(lang(), "cli.mcp.off").to_string() } else { e.message })?;
        let mut list: Vec<JsValue> = list.as_array().into_iter().flatten().filter(|session| !is_auto(session)).cloned().collect();
        list.sort_by_cached_key(|session| std::cmp::Reverse(string_or_empty(session.get("updated"))));
        Ok(list)
    }

    fn folder(&self, args: &JsValue) -> Option<PathBuf> {
        Some(string_or_empty(args.get("folder"))).filter(|folder| !folder.is_empty()).or_else(|| self.folder.clone()).map(|folder| real(&folder))
    }

    async fn list(&self, args: &JsValue) -> Result<String, String> {
        let list = self.sessions().await?;
        let folder = self.folder(args).filter(|_| !args.get("all").truthy());
        let rows: Vec<JsValue> = list
            .iter()
            .filter(|session| folder.as_ref().is_none_or(|folder| nearness(session, folder) > 0))
            .take(LIST_MAX)
            .map(|session| {
                object([
                    ("session_id", session.get("id").clone()),
                    ("tool", s(&agent_label(session.get("provider")))),
                    ("title", s(&title(session))),
                    ("folder", session.get("cwd").clone()),
                    ("updated", session.get("updated").clone()),
                    ("open", JsValue::Bool(*session.get("open") == JsValue::Bool(true))),
                ])
            })
            .collect();
        if rows.is_empty() { Err(t(lang(), "cli.mcp.no_session").to_string()) } else { Ok(stringify(&arr(rows)).unwrap_or_default()) }
    }

    async fn explain(&self, call: &Call) -> Result<String, String> {
        let question = string_or_empty(call.args.get("question"));
        if question.trim().is_empty() {
            return Err(t(lang(), "cli.mcp.no_question").to_string());
        }
        let list = self.sessions().await?;
        let wanted = string_or_empty(call.args.get("session_id"));
        let (session, others) = if wanted.is_empty() {
            let folder = self.folder(&call.args).ok_or_else(|| t(lang(), "cli.mcp.no_folder").to_string())?;
            choose(&list, &folder, &call.client).ok_or_else(|| t(lang(), "cli.mcp.no_session").to_string())?
        } else {
            (list.iter().find(|session| is_str(session.get("id"), &wanted)).ok_or_else(|| t(lang(), "cli.mcp.unknown_session").to_string())?, vec![])
        };
        let mut body = object([("id", session.get("id").clone()), ("question", s(&question)), ("profileId", s("default")), ("requestId", s(&call.request_id))]);
        if call.args.get("difficulty").truthy() {
            set(&mut body, "difficulty", call.args.get("difficulty").clone());
        }
        let outcome = self.net.ask(&body, |_| {}).await.map_err(|e| e.message)?;
        if !is_str(outcome.get("type"), "answer") {
            return Err(Some(string_or_empty(outcome.get("error"))).filter(|e| !e.is_empty()).unwrap_or_else(|| t(lang(), "cli.mcp.stopped").to_string()));
        }
        let mut text = string_or_empty(outcome.get("answer").get("raw")).trim().to_string();
        text.push_str("\n\n");
        text.push_str(&t_with(lang(), "cli.mcp.session", &[("title", &title(session)), ("tool", &agent_label(session.get("provider")))]));
        if !others.is_empty() {
            text.push_str(&format!("\n{}", t(lang(), "cli.mcp.others")));
            for other in others {
                text.push_str(&format!("\n- {} ({})", title(other), string_or_empty(other.get("id"))));
            }
        }
        Ok(text)
    }

    async fn run(&self, call: &Call) -> Result<String, String> {
        if call.name == "list_sessions" { self.list(&call.args).await } else { self.explain(call).await }
    }

    /// 도구를 돌리고 답한다. 취소되면 설명 작업도 멈추고 답하지 않는다.
    async fn answer(&self, id: JsValue, key: String, call: Call, modern: bool, mut cancelled: oneshot::Receiver<()>) {
        let work = self.run(&call);
        tokio::pin!(work);
        let mut tick = tokio::time::interval(TICK);
        let mut ticks = 0.0;
        let result = loop {
            tokio::select! {
                _ = &mut cancelled => {
                    // 막 보낸 질문은 서버가 아직 작업으로 올리지 않았을 수 있다. 조금 뒤 다시 멈춘다.
                    for _ in 0..3 {
                        if !self.net.cancel("default", &call.request_id).await.is_ok_and(|done| !done.get("cancelled").truthy()) {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    return;
                }
                result = &mut work => break result,
                _ = tick.tick() => {
                    if !call.progress.is_nullish() {
                        ticks += 1.0;
                        let params = object([("progressToken", call.progress.clone()), ("progress", JsValue::Number(ticks)), ("message", s(t(lang(), "cli.mcp.working")))]);
                        self.send(object([("method", s("notifications/progress")), ("params", params)]));
                    }
                }
            }
        };
        if self.running.lock().expect("running").remove(&key).is_none() {
            return;
        }
        let (text, failed) = match result {
            Ok(text) => (text, false),
            Err(text) => (text, true),
        };
        let mut result = object([("content", arr(vec![object([("type", s("text")), ("text", s(&text))])])), ("isError", JsValue::Bool(failed))]);
        if modern {
            set(&mut result, "resultType", s("complete"));
        }
        self.send(object([("id", id), ("result", result)]));
    }
}

/// 받은 줄 하나를 처리한다. `client` 는 `initialize` 로 알려 준 도구 이름이다.
fn handle(mcp: &Arc<Mcp>, line: &str, client: &mut String, count: &mut u64) {
    let Ok(message) = parse(line) else { return mcp.fail(&JsValue::Null, -32700, "Parse error", None) };
    let (id, params) = (message.get("id"), message.get("params"));
    let Some(method) = message.get("method").as_str().map(|m| m.to_utf8_lossy()) else {
        // 답(이 서버는 묻지 않는다)이면 버린다.
        if message.get("result").is_nullish() && message.get("error").is_nullish() {
            mcp.fail(&JsValue::Null, -32600, "Invalid Request", None);
        }
        return;
    };
    if id.is_nullish() {
        if method == "notifications/cancelled"
            && let Some(cancel) = mcp.running.lock().expect("running").remove(&stringify(params.get("requestId")).unwrap_or_default())
        {
            let _ = cancel.send(());
        }
        return;
    }
    let meta = params.get("_meta");
    let version = meta.get("io.modelcontextprotocol/protocolVersion");
    let modern = !version.is_nullish() || method == "server/discover";
    if !version.is_nullish() && !is_str(version, MODERN) {
        return mcp.fail(id, -32022, "Unsupported protocol version", Some(object([("supported", arr(vec![s(MODERN)])), ("requested", version.clone())])));
    }
    // 새 규격의 답에는 종류와 캐시 시간이 붙는다.
    let reply = |mut result: JsValue, cached: bool| {
        if modern {
            set(&mut result, "resultType", s("complete"));
            if cached {
                set(&mut result, "ttlMs", JsValue::Number(3_600_000.0));
                set(&mut result, "cacheScope", s("public"));
            }
        }
        mcp.send(object([("id", id.clone()), ("result", result)]));
    };
    match method.as_str() {
        "server/discover" => {
            let info = object([("io.modelcontextprotocol/serverInfo", server_info())]);
            reply(object([("supportedVersions", arr(vec![s(MODERN)])), ("capabilities", capabilities()), ("instructions", s(INSTRUCTIONS)), ("_meta", info)]), true);
        }
        "initialize" => {
            *client = string_or_empty(params.get("clientInfo").get("name"));
            let version = LEGACY.into_iter().find(|v| is_str(params.get("protocolVersion"), v)).unwrap_or(LEGACY[0]);
            reply(object([("protocolVersion", s(version)), ("capabilities", capabilities()), ("serverInfo", server_info()), ("instructions", s(INSTRUCTIONS))]), false);
        }
        "ping" => reply(object([]), false),
        "tools/list" => reply(object([("tools", tools())]), true),
        "tools/call" => {
            let name = string_or_empty(params.get("name"));
            if name != "explain_session" && name != "list_sessions" {
                return mcp.fail(id, -32602, "Unknown tool", None);
            }
            let key = stringify(id).unwrap_or_default();
            let (cancel, cancelled) = oneshot::channel();
            {
                let mut running = mcp.running.lock().expect("running");
                if running.contains_key(&key) {
                    return mcp.fail(id, -32600, "Invalid Request", None);
                }
                running.insert(key.clone(), cancel);
            }
            *count += 1;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
            let own = string_or_empty(meta.get("io.modelcontextprotocol/clientInfo").get("name"));
            let call = Call {
                name,
                args: params.get("arguments").clone(),
                client: if own.is_empty() { client.clone() } else { own },
                progress: meta.get("progressToken").clone(),
                request_id: format!("mcp-{}-{now}-{count}", std::process::id()),
            };
            let (mcp, id) = (mcp.clone(), id.clone());
            tokio::spawn(async move { mcp.answer(id, key, call, modern, cancelled).await });
        }
        _ => mcp.fail(id, -32601, "Method not found", None),
    }
}

pub fn run(args: &[String]) -> ExitCode {
    let usage = t(lang(), "cli.mcp.usage");
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{usage}");
        return ExitCode::SUCCESS;
    }
    let port = match parse_options("mcp", usage, args, &["--port"], &[]) {
        Ok(parsed) => crate::server_process::port_from(parsed.value("--port"), true),
        Err(code) => return code,
    };
    if std::io::stdin().is_terminal() {
        // 사람이 직접 친 경우. AI 도구가 띄우는 명령이라고 알려 준다.
        eprintln!("{usage}");
        return ExitCode::from(2);
    }
    docent_tui::set_language(lang());
    let ready = port.and_then(|port| {
        let net = HttpTransport::new(&format!("http://127.0.0.1:{port}")).map_err(|e| e.message)?;
        Ok((net, crate::agent::runtime()?))
    });
    let (net, runtime) = match ready {
        Ok(ready) => ready,
        Err(message) => {
            eprintln!("docent mcp: {message}");
            return ExitCode::FAILURE;
        }
    };
    let mcp = Arc::new(Mcp { net, folder: crate::agent::here(), out: Mutex::new(std::io::stdout()), running: Mutex::default() });
    let (tx, mut lines) = mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        let (mut input, mut raw) = (std::io::stdin().lock(), Vec::new());
        while input.read_until(b'\n', &mut raw).is_ok_and(|n| n > 0) {
            if tx.send(String::from_utf8_lossy(&raw).into_owned()).is_err() {
                break;
            }
            raw.clear();
        }
    });
    // stdin 이 닫히면 바로 끝낸다. 쓰던 설명은 서버에서 마저 쓰여 도슨트에 남는다.
    runtime.block_on(async {
        let (mut client, mut count) = (String::new(), 0);
        while let Some(line) = lines.recv().await {
            if !line.trim().is_empty() {
                handle(&mcp, line.trim(), &mut client, &mut count);
            }
        }
    });
    runtime.shutdown_background();
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_of_this_folder_and_this_tool_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let at = |name: &str| {
            let path = root.join(name);
            std::fs::create_dir_all(&path).unwrap();
            path.to_string_lossy().into_owned()
        };
        let home = root.to_string_lossy().into_owned();
        let session = |id: &str, provider: &str, cwd: &str, open: bool| object([("id", s(id)), ("provider", s(provider)), ("cwd", s(cwd)), ("home", s(&home)), ("open", JsValue::Bool(open))]);
        // 최근 순.
        let list = [
            session("home", "claude", &home, true),
            session("sub", "claude", &at("app/sub"), true),
            session("codex", "codex", &at("app"), true),
            session("claude", "claude", &at("app"), true),
            session("old", "claude", &at("app"), false),
        ];
        let pick = |folder: &str, client: &str| choose(&list, &real(folder), client).map(|(session, others)| (string_or_empty(session.get("id")), others.iter().map(|o| string_or_empty(o.get("id"))).collect::<Vec<_>>()));
        assert_eq!(pick(&at("app"), "claude-code"), Some(("claude".into(), vec!["codex".into()])));
        assert_eq!(pick(&at("app"), "codex-mcp-client"), Some(("codex".into(), vec!["claude".into()])));
        assert_eq!(pick(&at("app"), "").unwrap().0, "codex", "모르는 도구면 가장 최근");
        assert_eq!(pick(&at("app/other"), "claude-code").unwrap().0, "claude", "위 폴더의 세션");
        assert_eq!(pick(&at("elsewhere"), "claude-code"), None, "홈에서 연 세션은 모든 프로젝트의 것이 아니다");
        assert_eq!(pick(&home, "claude-code").unwrap().0, "home");
    }
}

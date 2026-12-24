//! `docent doctor`(`app/doctor.mjs`, ADR 0041): 설치 상태를 한 번에 점검한다. 사람과 설치 에이전트가 같은 결과를 읽는다.
//! 모델 호출은 `--probe` 를 줄 때만 한 번 한다. 비밀값은 있는지 여부만 보고 값은 읽거나 출력하지 않는다.
//! 1.0 은 Node 를 쓰지 않으므로 0.x 의 `node` 항목이 없다(계획 §5.2).
use std::process::{ExitCode, Stdio};
use std::time::{Duration, Instant};

use docent_core::i18n::{t, t_with, tn};
use docent_core::js::{JsObject, JsValue, stringify_indent};
use docent_server::acp::{self, Check, Fail};
use docent_server::models::omp_command;
use docent_server::runner::Runner;
use docent_server::tools;

use crate::agent;
use crate::cli::{lang, parse_options};
use crate::server_process::{get_json, port_from, post_json};

const USAGE: &str = "usage: docent doctor [--json] [--probe] [--port N]";
const VERSION: &str = docent_core::VERSION;

struct Server {
    running: bool,
    url: String,
    /// 0.17 이전 서버는 `/api/health` 가 없어 모른다.
    version: Option<String>,
    /// 보여 줄 전체 버전(`/api/health.release`, rc.3 이전 서버에는 없다).
    release: Option<String>,
    sessions: Vec<(String, u32)>,
    auto_sessions: u32,
}

struct Telegram {
    enabled: bool,
    paired: bool,
    username: Option<String>,
    last_error: Option<String>,
}

enum Probe {
    Ok(u128),
    Failed(String),
}

struct Report {
    omp_version: Option<String>,
    chat_models: Option<usize>,
    /// omp 가 없거나 쓸 수 없을 때 설명을 만들 도구(ADR 0153). 서버가 켜져 있으면 서버가 찾은 것이다. 서버의 환경은 이 셸과 다를 수 있다(ADR 0159).
    tools: Vec<String>,
    /// 등록한 에이전트와 읽어 본 결과(ADR 0155).
    agents: Vec<(String, Result<Check, Fail>)>,
    /// 이 컴퓨터에 있지만 아직 연결하지 않은 에이전트.
    found: Vec<String>,
    server: Server,
    telegram: Option<Telegram>,
    probe: Option<Probe>,
    jev: bool,
    jev_server: Option<bool>,
    secret_reason: Option<String>,
    ok: bool,
    next: Vec<String>,
}

fn truthy(text: &Option<String>) -> bool {
    text.as_deref().is_some_and(|t| !t.is_empty())
}

/// `omp` 를 실행해 표준 출력을 받는다. 실패, 시간 초과, 8MiB 초과는 None. 모델은 부르지 않는다.
async fn run_omp(args: &[&str], limit: Duration) -> Option<String> {
    let mut cmd = omp_command(args);
    cmd.env("TERM", "dumb").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(limit, cmd.spawn().ok()?.wait_with_output()).await.ok()?.ok()?;
    (out.status.success() && out.stdout.len() <= 8 * 1024 * 1024).then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// 모델 한 번 호출로 설명 도구의 로그인과 기본 모델 연결을 확인한다. 서버가 켜져 있으면 실제로 설명할 서버가 부른다.
async fn probe(server: Option<u16>) -> Probe {
    let started = Instant::now();
    let asked = server.and_then(|port| post_json(port, "/api/agents/check", Duration::from_secs(400)));
    let result = match asked.as_ref().map(|answer| answer.get("explain").get("checked")).filter(|checked| checked.truthy()) {
        Some(checked) if checked.get("ok").truthy() => Ok(()),
        Some(checked) => Err(checked.get("error").as_str().map(|e| e.to_utf8_lossy()).unwrap_or_default()),
        // 서버가 오래 걸리다 답하지 못했다. 이 셸에서 대신 불러 됐다고 하지 않는다.
        None if server.is_some() && started.elapsed() > Duration::from_secs(5) => Err(String::new()),
        // 서버가 꺼져 있거나 이 길을 모르는 예전 서버다.
        None => {
            async {
                let tmp = tempfile::Builder::new().prefix("docent-doctor-").tempdir().map_err(|e| e.to_string())?;
                tools::enable(tmp.path());
                let runner = Runner::new(tmp.path(), Duration::from_secs(90)).map_err(|e| e.to_string())?;
                let answer = acp::probe(&runner, lang()).await;
                runner.close().await;
                answer
            }
            .await
        }
    };
    match result {
        Ok(()) => Probe::Ok(started.elapsed().as_millis()),
        Err(error) => Probe::Failed(error),
    }
}

fn server(port: u16) -> Server {
    let url = format!("http://127.0.0.1:{port}/");
    let health = get_json(port, "/api/health", Duration::from_secs(3));
    let list = get_json(port, "/api/sessions", Duration::from_secs(15));
    let is_docent = health.as_ref().is_some_and(|h| h.get("app").as_str().is_some_and(|app| app.to_utf8_lossy() == "vibecoder-docent"));
    let sessions = list.as_ref().and_then(JsValue::as_array);
    // 0.17 이전 서버에는 /api/health 가 없다. docent 명령과 같은 기준(/api/sessions 응답)으로 켜져 있음을 판단한다.
    if !is_docent && sessions.is_none() {
        return Server { running: false, url, version: None, release: None, sessions: vec![], auto_sessions: 0 };
    }
    // 자동 실행(봇, 워커 등)은 사람 세션과 따로 센다(ADR 0085).
    let (mut counts, mut auto_sessions): (Vec<(String, u32)>, u32) = (vec![], 0);
    for session in sessions.map(Vec::as_slice).unwrap_or_default() {
        if session.get("auto").truthy() {
            auto_sessions += 1;
            continue;
        }
        let provider = session.get("provider").as_str().map(|p| p.to_utf8_lossy()).filter(|p| !p.is_empty()).unwrap_or_else(|| "unknown".to_string());
        match counts.iter_mut().find(|(name, _)| *name == provider) {
            Some((_, n)) => *n += 1,
            None => counts.push((provider, 1)),
        }
    }
    let text = |key: &str| health.as_ref().filter(|_| is_docent).and_then(|h| h.get(key).as_str().map(|v| v.to_utf8_lossy())).filter(|v| !v.is_empty());
    Server { running: true, url, version: text("version"), release: text("release"), sessions: counts, auto_sessions }
}

/// 0.17 이전처럼 /api/bot 이 없는 서버는 봇이 꺼진 것으로 본다.
fn telegram(port: u16) -> Telegram {
    let text = |bot: &JsValue, key: &str| bot.get(key).as_str().map(|v| v.to_utf8_lossy());
    match get_json(port, "/api/bot", Duration::from_secs(3)).filter(|bot| bot.get("enabled").truthy()) {
        Some(bot) => Telegram { enabled: true, paired: bot.get("paired").truthy(), username: text(&bot, "username"), last_error: text(&bot, "lastError") },
        None => Telegram { enabled: false, paired: false, username: None, last_error: None },
    }
}

/// 서버가 알려 준 비밀 저장소 상태(`/api/health` 의 `jev`, `secretStore`; 값은 없다). (Jev 켜짐 여부, 읽지 못한 비밀의 이유). 0.x 서버는 알려 주지 않는다.
/// 업데이트 뒤 서비스가 비밀값을 갖는지, 못 가졌다면 왜인지 알리는 자리다.
pub fn secret_state(port: u16) -> (Option<bool>, Option<String>) {
    let Some(health) = get_json(port, "/api/health", Duration::from_secs(3)) else { return (None, None) };
    let jev_on = match health.get("jev") {
        JsValue::Bool(on) => Some(*on),
        _ => None,
    };
    let store = health.get("secretStore");
    let failures: Vec<String> = [("jev", "cli.doctor.jev_key"), ("telegram", "cli.doctor.telegram_token")]
        .iter()
        .filter_map(|(key, name)| store.get(key).as_str().map(|reason| format!("{}: {}", t(lang(), name), reason.to_utf8_lossy())))
        .collect();
    (jev_on, (!failures.is_empty()).then(|| failures.join(", ")))
}

fn diagnose(port: u16, want_probe: bool) -> Result<Report, String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| t_with(lang(), "cli.runtime_failed", &[("error", &e.to_string())]))?;
    let omp_version = runtime.block_on(run_omp(&["--version"], Duration::from_secs(15))).filter(|v| !v.is_empty());
    let catalog = omp_version.as_ref().and_then(|_| runtime.block_on(run_omp(&["models", "--json"], Duration::from_secs(30))));
    let chat_models = catalog.and_then(|text| {
        let catalog = docent_core::js::parse(&text).ok()?;
        Some(catalog.get("models").as_array()?.iter().filter(|m| m.get("kind").as_str().is_some_and(|k| k.to_utf8_lossy() == "chat")).count())
    });
    let omp_usable = chat_models.is_some_and(|n| n > 0);
    let (agents, found) = runtime.block_on(async {
        let (agents, folders) = agent::configured().await;
        let found = acp::suggestions(&agents).into_iter().map(|a| a.id).collect::<Vec<_>>();
        let tasks: Vec<_> = agents
            .into_iter()
            .map(|a| {
                let folders = folders.clone();
                (a.id.clone(), tokio::spawn(async move { acp::check(&a, &folders).await }))
            })
            .collect();
        let mut out = vec![];
        for (id, task) in tasks {
            out.push((id, task.await.unwrap_or(Err(Fail::Silent))));
        }
        (out, found)
    });
    let server = server(port);
    let served = if server.running { get_json(port, "/api/agents", Duration::from_secs(30)) } else { None };
    let served = served.as_ref().and_then(|s| s.get("explain").get("tools").as_array()).map(|names| names.iter().filter_map(|n| n.as_str()).map(|n| n.to_utf8_lossy()).collect::<Vec<_>>());
    // 설명은 서버가 한다. 서버가 못 찾은 omp 는 이 셸에 있어도 쓸 수 없고, 서버만 찾은 omp 는 쓸 수 있다.
    let omp_served = served.as_ref().map(|names| names.iter().any(|n| n == "omp"));
    let omp_usable = match omp_served {
        Some(found) => found && (omp_usable || !tools::omp_found()),
        None => omp_usable,
    };
    let tools: Vec<String> = served.unwrap_or_else(|| tools::found().iter().map(|tool| tool.name().to_string()).collect()).into_iter().filter(|n| n != "omp").collect();
    let telegram = server.running.then(|| telegram(port));
    let (jev_server, secret_reason) = if server.running { secret_state(port) } else { (None, None) };
    let probe = (want_probe && (omp_version.is_some() || omp_usable || !tools.is_empty())).then(|| runtime.block_on(probe(server.running.then_some(port))));
    // ponytail: 폴더 권한 창 때문에 세션 목록이 멈추면 "권한 창 대기 중"으로 보고하는 자리(계획 §6). 서버가 그 상태를 알려 주는 필드는 아직 없다.
    let jev = std::env::var("TYPESAFE_API_KEY").is_ok_and(|key| !key.is_empty()) || jev_server == Some(true);
    let lang = lang();
    let mut next = vec![];
    if !tools.is_empty() || omp_usable {
        // 설명을 만들 도구가 하나라도 있으면 할 일이 없다.
    } else if omp_version.is_none() {
        next.push(t(lang, "cli.no_tool").to_string());
    } else {
        next.push(t(lang, "cli.doctor.next.models").to_string());
    }
    if matches!(probe, Some(Probe::Failed(_))) {
        next.push(t(lang, "cli.doctor.next.probe").to_string());
    }
    if !server.running {
        next.push(t_with(lang, "cli.doctor.next.server_off", &[("url", &server.url)]));
    } else {
        if server.version.as_deref() != Some(VERSION) {
            next.push(t_with(lang, "cli.doctor.next.server_version", &[("version", server.version.as_deref().unwrap_or(t(lang, "cli.doctor.before_017")))]));
        }
        if server.sessions.is_empty() && server.auto_sessions == 0 {
            next.push(t(lang, "cli.doctor.next.no_sessions").to_string());
        }
    }
    if let Some(bot) = telegram.as_ref().filter(|bot| bot.enabled) {
        if truthy(&bot.last_error) || !truthy(&bot.username) {
            // 서버가 알려 주는 lastError 는 ko 상태 글이다(텔레그램 진단 글, keep-ko).
            let key = match bot.last_error.as_deref().unwrap_or("") {
                "토큰이 올바르지 않아요" => "cli.doctor.next.bot_token",
                "" => "cli.doctor.next.bot_starting",
                _ => "cli.doctor.next.bot_disconnected",
            };
            next.push(t(lang, key).to_string());
        } else if !bot.paired {
            next.push(t(lang, "cli.doctor.next.bot_unpaired").to_string());
        }
    }
    if agents.iter().any(|(_, result)| result.is_err()) {
        next.push(t(lang, "cli.doctor.next.agents").to_string());
    }
    // 다 됐다는 말의 뜻(ADR 0159 1절): 서버가 켜져 있고, 기록을 하나라도 읽었고, 설명할 도구가 있다. 다른 도구 하나의 실패는 `next` 로만 알린다.
    let reads = !server.sessions.is_empty() || server.auto_sessions > 0;
    let ok = server.running && reads && (omp_usable || !tools.is_empty()) && probe.as_ref().is_none_or(|p| matches!(p, Probe::Ok(_)));
    if secret_reason.is_some() {
        next.push(t(lang, "cli.doctor.next.secret_store").to_string());
    }
    Ok(Report { omp_version, chat_models, tools, agents, found, server, telegram, probe, jev, jev_server, secret_reason, ok, next })
}

fn null_or(text: &Option<String>) -> JsValue {
    text.as_deref().map_or(JsValue::Null, JsValue::str)
}

impl Report {
    /// `JSON.stringify(report, null, 2)` 와 같은 키 순서.
    fn to_js(&self) -> JsValue {
        let mut server = JsObject::new();
        server.set("running", JsValue::Bool(self.server.running));
        server.set("url", JsValue::str(&self.server.url));
        if self.server.running {
            server.set("version", null_or(&self.server.version));
            let mut sessions = JsObject::new();
            for (provider, count) in &self.server.sessions {
                sessions.set(provider, JsValue::Number(f64::from(*count)));
            }
            server.set("sessions", JsValue::Object(sessions));
            server.set("autoSessions", JsValue::Number(f64::from(self.server.auto_sessions)));
        }
        let telegram = self.telegram.as_ref().map_or(JsValue::Null, |bot| {
            JsValue::object([("enabled", JsValue::Bool(bot.enabled)), ("paired", JsValue::Bool(bot.paired)), ("username", null_or(&bot.username)), ("lastError", null_or(&bot.last_error))])
        });
        let probe = match &self.probe {
            None => JsValue::Null,
            Some(Probe::Ok(ms)) => JsValue::object([("ok", JsValue::Bool(true)), ("ms", JsValue::Number(*ms as f64))]),
            Some(Probe::Failed(error)) => JsValue::object([("ok", JsValue::Bool(false)), ("error", JsValue::str(error))]),
        };
        JsValue::object([
            ("docent", JsValue::object([("version", JsValue::str(VERSION))])),
            (
                "omp",
                JsValue::object([
                    ("found", JsValue::Bool(self.omp_version.is_some())),
                    ("version", self.omp_version.as_deref().map_or(JsValue::Null, |v| JsValue::str(v.trim().split('\n').next().unwrap_or(""))),),
                    ("chatModels", self.chat_models.map_or(JsValue::Null, |n| JsValue::Number(n as f64))),
                ]),
            ),
            ("tools", JsValue::Array(self.tools.iter().map(|tool| JsValue::str(tool)).collect())),
            (
                "agents",
                JsValue::Array(
                    self.agents
                        .iter()
                        .map(|(id, result)| {
                            let mut agent = JsObject::new();
                            agent.set("id", JsValue::str(id));
                            agent.set("ok", JsValue::Bool(result.is_ok()));
                            match result {
                                Ok(check) => agent.set("sessions", JsValue::Number(check.sessions as f64)),
                                Err(fail) => agent.set("error", JsValue::str(&fail.text(lang(), id))),
                            }
                            JsValue::Object(agent)
                        })
                        .collect(),
                ),
            ),
            ("found", JsValue::Array(self.found.iter().map(|id| JsValue::str(id)).collect())),
            ("server", JsValue::Object(server)),
            ("telegram", telegram),
            ("probe", probe),
            ("jev", JsValue::object([("configured", JsValue::Bool(self.jev)), ("server", self.jev_server.map_or(JsValue::Null, JsValue::Bool))])),
            ("secretStore", self.secret_reason.as_deref().map_or(JsValue::Null, |reason| JsValue::object([("reason", JsValue::str(reason))]))),
            ("ok", JsValue::Bool(self.ok)),
            ("next", JsValue::Array(self.next.iter().map(|step| JsValue::str(step)).collect())),
        ])
    }

    fn format(&self) -> String {
        let lang = lang();
        let mark = |ok: bool| if ok { "[ok]" } else { "[!!]" };
        // 다른 도구가 있으면 omp 는 없어도 된다.
        let omp_mark = |ok: bool| if ok || self.tools.is_empty() { mark(ok) } else { "[--]" };
        let omp_version = self.omp_version.as_deref().map_or(t(lang, "cli.doctor.not_found"), |v| v.trim().split('\n').next().unwrap_or(""));
        let models = self.chat_models.filter(|n| *n > 0);
        let count = models.map_or_else(|| t(lang, "cli.doctor.unknown").to_string(), |n| tn(lang, "cli.doctor.count", n as u64, &[]));
        let mut lines = vec![
            t_with(lang, "cli.doctor.title", &[("version", docent_core::RELEASE)]),
            format!("{} omp {omp_version}", omp_mark(self.omp_version.is_some())),
            format!("{} {}", omp_mark(models.is_some()), t_with(lang, "cli.doctor.models", &[("count", &count)])),
        ];
        if !self.tools.is_empty() {
            lines.push(format!("[ok] {}", t_with(lang, "cli.doctor.tools", &[("tools", &self.tools.join(", "))])));
        }
        lines.extend(self.agents.iter().map(|(id, result)| match result {
            Ok(check) => agent::describe(id, check),
            Err(fail) => format!("[!!] {}", fail.text(lang, id)),
        }));
        if !self.found.is_empty() {
            lines.push(t_with(lang, "cli.setup.agents_found", &[("agents", &self.found.join(", "))]));
        }
        lines.push(match &self.probe {
            Some(Probe::Ok(ms)) => t_with(lang, "cli.doctor.probe_ok", &[("seconds", &((*ms as f64 / 100.0).round() / 10.0).to_string())]),
            Some(Probe::Failed(_)) => t(lang, "cli.doctor.probe_failed").to_string(),
            None => t(lang, "cli.doctor.probe_skipped").to_string(),
        });
        let server = &self.server;
        lines.push(if server.running {
            let sessions = server.sessions.iter().map(|(provider, count)| format!("{provider} {count}")).collect::<Vec<_>>().join(", ");
            let automatic = if server.auto_sessions > 0 { tn(lang, "cli.doctor.automatic", u64::from(server.auto_sessions), &[]) } else { String::new() };
            let version = server.release.as_deref().or(server.version.as_deref()).map_or(t(lang, "cli.doctor.old_version").to_string(), |v| format!("v{v}"));
            let sessions = if sessions.is_empty() { t(lang, "cli.doctor.none") } else { &sessions };
            t_with(lang, "cli.doctor.server_on", &[("url", &server.url), ("version", &version), ("sessions", sessions), ("automatic", &automatic)])
        } else {
            t_with(lang, "cli.doctor.server_off", &[("url", &server.url)])
        });
        if let Some(bot) = &self.telegram {
            lines.push(if !bot.enabled {
                t(lang, "cli.doctor.bot_off").to_string()
            } else if truthy(&bot.last_error) || !truthy(&bot.username) {
                t_with(lang, "cli.doctor.bot_problem", &[("error", bot.last_error.as_deref().filter(|e| !e.is_empty()).unwrap_or(t(lang, "cli.doctor.bot_starting")))])
            } else if bot.paired {
                t_with(lang, "cli.doctor.bot_paired", &[("username", bot.username.as_deref().unwrap_or(""))])
            } else {
                t(lang, "cli.doctor.bot_unpaired").to_string()
            });
        }
        let server_jev = self.jev_server.map_or(String::new(), |on| t_with(lang, "cli.doctor.jev_server", &[("state", t(lang, if on { "cli.doctor.on" } else { "cli.doctor.off" }))]));
        lines.push(t_with(lang, "cli.doctor.jev", &[("state", t(lang, if self.jev { "cli.doctor.present" } else { "cli.doctor.absent" })), ("server", &server_jev)]));
        if let Some(reason) = &self.secret_reason {
            lines.push(t_with(lang, "cli.doctor.secret_failed", &[("reason", reason)]));
        }
        if self.next.is_empty() {
            lines.extend([String::new(), t(lang, "cli.doctor.ready").to_string()]);
        } else {
            lines.extend([String::new(), t(lang, "cli.doctor.next").to_string()]);
            lines.extend(self.next.iter().map(|step| format!("- {step}")));
        }
        lines.join("\n")
    }
}

/// `docent doctor [--json] [--probe] [--port N]`. 준비됐으면 0, 아니면 1.
pub fn run(args: &[String]) -> ExitCode {
    let parsed = match parse_options("doctor", USAGE, args, &["--port"], &["--json", "--probe"]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let port = match port_from(parsed.value("--port"), true) {
        Ok(port) => port,
        Err(message) => {
            eprintln!("docent doctor: {message}");
            return ExitCode::from(2);
        }
    };
    let report = match diagnose(port, parsed.has("--probe")) {
        Ok(report) => report,
        Err(message) => {
            eprintln!("docent doctor: {message}");
            return ExitCode::FAILURE;
        }
    };
    println!("{}", if parsed.has("--json") { stringify_indent(&report.to_js(), "  ").unwrap_or_default() } else { report.format() });
    if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

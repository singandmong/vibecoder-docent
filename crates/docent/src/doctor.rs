//! `docent doctor`(`app/doctor.mjs`, ADR 0041): 설치 상태를 한 번에 점검한다. 사람과 설치 에이전트가 같은 결과를 읽는다.
//! 모델 호출은 `--probe` 를 줄 때만 한 번 한다. 비밀값은 있는지 여부만 보고 값은 읽거나 출력하지 않는다.
//! 1.0 은 Node 를 쓰지 않으므로 0.x 의 `node` 항목이 없다(계획 §5.2).
use std::process::{ExitCode, Stdio};
use std::time::{Duration, Instant};

use docent_core::js::{JsObject, JsValue, stringify_indent};
use docent_server::models::omp_command;
use docent_server::runner::{Explainer, Once, Runner};

use crate::cli::parse_options;
use crate::server_process::{get_json, port_from};

const USAGE: &str = "usage: docent doctor [--json] [--probe] [--port N]";
const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Server {
    running: bool,
    url: String,
    /// 0.17 이전 서버는 `/api/health` 가 없어 모른다.
    version: Option<String>,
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

/// 모델 한 번 호출로 omp 로그인과 기본 모델 연결을 확인한다. 도슨트와 같은 격리 실행 정책(`Runner`)을 쓴다.
async fn probe() -> Probe {
    let started = Instant::now();
    let result = async {
        let tmp = tempfile::Builder::new().prefix("docent-doctor-").tempdir().map_err(|e| e.to_string())?;
        let system = tmp.path().join("system.txt");
        std::fs::write(&system, "Reply with the single word OK.").map_err(|e| e.to_string())?;
        let runner = Runner::new(tmp.path(), Duration::from_secs(90)).map_err(|e| e.to_string())?;
        let answer = runner.once(Once::new(&system.to_string_lossy(), "OK", &JsValue::Null)).await.map_err(|e| e.message);
        runner.close().await;
        answer.map(|_| ())
    }
    .await;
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
        return Server { running: false, url, version: None, sessions: vec![], auto_sessions: 0 };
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
    let version = health.as_ref().filter(|_| is_docent).and_then(|h| h.get("version").as_str().map(|v| v.to_utf8_lossy())).filter(|v| !v.is_empty());
    Server { running: true, url, version, sessions: counts, auto_sessions }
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
    let failures: Vec<String> = [("jev", "Jev 키"), ("telegram", "텔레그램 토큰")]
        .iter()
        .filter_map(|(key, name)| store.get(key).as_str().map(|reason| format!("{name}: {}", reason.to_utf8_lossy())))
        .collect();
    (jev_on, (!failures.is_empty()).then(|| failures.join(", ")))
}

fn diagnose(port: u16, want_probe: bool) -> Result<Report, String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("비동기 실행기를 만들지 못했어요 ({e})"))?;
    let omp_version = runtime.block_on(run_omp(&["--version"], Duration::from_secs(15))).filter(|v| !v.is_empty());
    let catalog = omp_version.as_ref().and_then(|_| runtime.block_on(run_omp(&["models", "--json"], Duration::from_secs(30))));
    let chat_models = catalog.and_then(|text| {
        let catalog = docent_core::js::parse(&text).ok()?;
        Some(catalog.get("models").as_array()?.iter().filter(|m| m.get("kind").as_str().is_some_and(|k| k.to_utf8_lossy() == "chat")).count())
    });
    let server = server(port);
    let telegram = server.running.then(|| telegram(port));
    let (jev_server, secret_reason) = if server.running { secret_state(port) } else { (None, None) };
    let probe = (want_probe && omp_version.is_some()).then(|| runtime.block_on(probe()));
    // ponytail: 폴더 권한 창 때문에 세션 목록이 멈추면 "권한 창 대기 중"으로 보고하는 자리(계획 §6). 서버가 그 상태를 알려 주는 필드는 아직 없다.
    let jev = std::env::var("TYPESAFE_API_KEY").is_ok_and(|key| !key.is_empty()) || jev_server == Some(true);
    let mut next = vec![];
    if omp_version.is_none() {
        next.push("omp를 설치하세요 (https://omp.sh). 설치 뒤 omp를 한 번 실행해 로그인하세요.".to_string());
    } else if chat_models.is_none_or(|n| n == 0) {
        next.push("omp 모델 목록을 읽지 못했어요. omp를 실행해 로그인과 모델 공급자 설정을 마치세요.".to_string());
    }
    if matches!(probe, Some(Probe::Failed(_))) {
        next.push("omp로 모델을 부르지 못했어요. omp를 실행해 로그인했는지, 기본 모델이 쓸 수 있는지 확인하세요.".to_string());
    }
    if !server.running {
        next.push(format!("도슨트 서버가 꺼져 있어요. docent --no-open 으로 켜세요 (주소 {}).", server.url));
    } else {
        if server.version.as_deref() != Some(VERSION) {
            next.push(format!("켜져 있는 서버가 설치한 도슨트와 다른 버전({})이에요. 켜 둔 docent를 끄고 docent --no-open 으로 다시 켜세요.", server.version.as_deref().unwrap_or("0.17 이전")));
        }
        if server.sessions.is_empty() && server.auto_sessions == 0 {
            next.push("읽을 수 있는 세션이 아직 없어요. omp, Claude Code, Codex, Gemini CLI, pi 중 하나로 작업을 한 번 시작하세요.".to_string());
        }
    }
    if let Some(bot) = telegram.as_ref().filter(|bot| bot.enabled) {
        if truthy(&bot.last_error) || !truthy(&bot.username) {
            next.push(match bot.last_error.as_deref().unwrap_or("") {
                "토큰이 올바르지 않아요" => "텔레그램 봇에 문제가 있어요. DOCENT_TELEGRAM_TOKEN 이 맞는지 확인하고 서버를 다시 켜세요.",
                "" => "봇이 아직 시작 중이에요. 잠시 뒤 다시 확인하세요.",
                _ => "텔레그램 연결이 잠시 끊겼을 수 있어요. 계속되면 서버 로그(docent.log)를 보세요.",
            }
            .to_string());
        } else if !bot.paired {
            next.push("텔레그램 봇이 켜져 있지만 아직 연결 안 됐어요. docent telegram pair 로 연결 링크를 만드세요.".to_string());
        }
    }
    let ok = omp_version.is_some() && chat_models.is_some_and(|n| n > 0) && probe.as_ref().is_none_or(|p| matches!(p, Probe::Ok(_)));
    if secret_reason.is_some() {
        next.push("서버가 비밀 저장소(키체인 등)를 읽지 못했어요. 키체인 허용 창이 떠 있으면 허용하고 서버를 다시 켜세요(docent stop, docent start). 저장하지 않았다면 docent secret set jev|telegram.".to_string());
    }
    Ok(Report { omp_version, chat_models, server, telegram, probe, jev, jev_server, secret_reason, ok, next })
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
        let mark = |ok: bool| if ok { "[ok]" } else { "[!!]" };
        let omp_version = self.omp_version.as_deref().map_or("없음", |v| v.trim().split('\n').next().unwrap_or(""));
        let models = self.chat_models.filter(|n| *n > 0);
        let mut lines = vec![
            format!("도슨트 {VERSION} 점검"),
            format!("{} omp {omp_version}", mark(self.omp_version.is_some())),
            format!("{} omp 채팅 모델 {}", mark(models.is_some()), models.map_or("확인 못 함".to_string(), |n| format!("{n}개"))),
        ];
        lines.push(match &self.probe {
            Some(Probe::Ok(ms)) => format!("[ok] 모델 호출 성공 ({}초)", (*ms as f64 / 100.0).round() / 10.0),
            Some(Probe::Failed(_)) => "[!!] 모델 호출 실패".to_string(),
            None => "[--] 모델 호출은 확인하지 않았어요. docent doctor --probe 로 한 번 확인할 수 있어요.".to_string(),
        });
        let server = &self.server;
        lines.push(if server.running {
            let sessions = server.sessions.iter().map(|(provider, count)| format!("{provider} {count}")).collect::<Vec<_>>().join(", ");
            let automatic = if server.auto_sessions > 0 { format!(", 자동 실행 {}개", server.auto_sessions) } else { String::new() };
            let version = server.version.as_deref().map_or("0.17 이전 버전".to_string(), |v| format!("v{v}"));
            format!("[ok] 서버 {} ({version}), 세션 {}{automatic}", server.url, if sessions.is_empty() { "없음" } else { &sessions })
        } else {
            format!("[--] 서버 꺼짐 ({})", server.url)
        });
        if let Some(bot) = &self.telegram {
            lines.push(if !bot.enabled {
                "[--] 텔레그램 봇 꺼짐 (선택 사항)".to_string()
            } else if truthy(&bot.last_error) || !truthy(&bot.username) {
                format!("[!!] 텔레그램 봇 켜짐, 문제가 있어요: {}", bot.last_error.as_deref().filter(|e| !e.is_empty()).unwrap_or("아직 시작 중이에요"))
            } else if bot.paired {
                format!("[ok] 텔레그램 봇 @{} 연결됨", bot.username.as_deref().unwrap_or(""))
            } else {
                "[!!] 텔레그램 봇 켜짐, 아직 연결 안 됨: docent telegram pair".to_string()
            });
        }
        let server_jev = self.jev_server.map_or(String::new(), |on| format!(", 서버는 Jev {}", if on { "켜짐" } else { "꺼짐" }));
        lines.push(format!("[--] Jev 자동 선별 키 {}, 이 셸의 환경변수 기준{server_jev}", if self.jev { "있음" } else { "없음 (선택 사항)" }));
        if let Some(reason) = &self.secret_reason {
            lines.push(format!("[!!] 서버가 비밀 저장소를 읽지 못했어요 ({reason}). 그 키 없이 돌고 있어요."));
        }
        if self.next.is_empty() {
            lines.extend([String::new(), "준비됐어요. docent 를 실행하면 브라우저가 열려요.".to_string()]);
        } else {
            lines.extend([String::new(), "다음에 할 일:".to_string()]);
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

//! omp 없이 설명하는 길(ADR 0153). omp 가 없거나 켜지지 않으면 이 컴퓨터의 Claude Code 나 Codex 로 같은 프롬프트를 돌린다.
//! 어느 쪽이든 그 도구의 로그인을 그대로 쓴다. 사용자 설정에서는 모델 주소, 인증, 기본 모델만 읽고(ADR 0160), 확장, 도구, 세션 저장은 끈다.
//! Claude Code 는 대화 하나에 프로세스 하나를 켜 두고 이어 묻는다. Codex 는 질문마다 새로 띄우고 앞 대화를 다시 보낸다.
//! ponytail: Codex 도 이어 물으려면 `codex app-server` 로 바꾼다.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use docent_core::i18n::{Lang, t_with};
use docent_core::js::{JsValue, parse, trim};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::mpsc;

use crate::error::{Error, Result};
use crate::jv::{is_str, object, s, string_of, string_or_empty};
use crate::runner::{Kill, Runner, Signal, TurnHooks, Usage};

/// omp 가 켜지지 않은 것을 본 뒤 다시 시도하기까지.
const RETRY: Duration = Duration::from_secs(5 * 60);

/// 설명에 쓰지 않는 Codex 기능.
const CODEX_OFF: [&str; 16] =
    ["shell_tool", "apps", "plugins", "computer_use", "browser_use", "browser_use_external", "in_app_browser", "image_generation", "view_image", "memories", "multi_agent", "multi_agent_v2", "goals", "sleep_tool", "chronicle", "tool_suggest"];

/// 서버와 `doctor` 가 켠다. 값은 도구를 돌릴 빈 폴더다. 켜지 않은 곳(omp 만 보는 시험)은 예전 그대로 omp 만 쓴다.
static ON: OnceLock<PathBuf> = OnceLock::new();
static DOWN: Mutex<Option<Instant>> = Mutex::new(None);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Claude,
    Codex,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Claude => "Claude Code",
            Tool::Codex => "Codex",
        }
    }
    fn serves(provider: &str) -> Option<Tool> {
        match provider {
            "anthropic" => Some(Tool::Claude),
            "openai" | "openai-codex" => Some(Tool::Codex),
            _ => None,
        }
    }
    fn find(self) -> Option<PathBuf> {
        match self {
            Tool::Claude => find("CLAUDE_BIN", "claude").or_else(|| if std::env::var_os("CLAUDE_BIN").is_none() { claude_in_app() } else { None }),
            Tool::Codex => find("CODEX_BIN", "codex"),
        }
    }
}

pub fn enable(cwd: &Path) {
    let _ = ON.set(cwd.to_path_buf());
}

/// 우리만 볼 수 있는 임시 폴더(0700). 접속 설정을 두므로 umask 에 맡기지 않는다.
pub fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    builder.prefix("docent-").tempdir()
}

/// 다른 사람이 설정 파일을 미리 둘 수 없는 빈 폴더. 공용 `/tmp` 에서 도구를 띄우면 남이 둔 설정을 읽을 수 있다.
pub fn work_dir() -> PathBuf {
    static OWN: std::sync::LazyLock<Option<tempfile::TempDir>> = std::sync::LazyLock::new(|| private_dir().ok());
    ON.get().cloned().or_else(|| OWN.as_ref().map(|dir| dir.path().to_path_buf())).unwrap_or_else(std::env::temp_dir)
}

/// omp 를 대신할 도구가 있는지.
pub fn ready() -> bool {
    ON.get().is_some() && !found().is_empty()
}

fn executable(file: &Path) -> bool {
    // JS 진입점은 node 로 돌리므로 실행 권한이 없어도 된다(ADR 0062).
    if file.extension().is_some_and(|e| ["js", "mjs", "cjs"].iter().any(|js| e.eq_ignore_ascii_case(js))) {
        return file.is_file();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        file.is_file()
    }
}

/// 실행 파일 자리. 환경변수가 있으면 그것만 본다(빈 값은 쓰지 않는다는 뜻). 앱과 로그인 서비스의 PATH 는 좁아서 흔한 설치 자리도 본다.
fn find(var: &str, name: &str) -> Option<PathBuf> {
    let (named, only) = match std::env::var(var) {
        Ok(bin) if bin.is_empty() => return None,
        Ok(bin) if bin.contains(['/', '\\']) => (PathBuf::from(bin), true),
        Ok(bin) => (PathBuf::from(bin), false),
        Err(_) => (PathBuf::from(name), false),
    };
    if only {
        return executable(&named).then_some(named);
    }
    locate(&named.to_string_lossy())
}

/// Claude 데스크톱 앱이 자기 자료 폴더에 받아 두는 Claude Code: `Claude/claude-code/<버전>[/<해시>]/claude.app/...`(Windows 는 `claude.exe`). 앱만 깐 사람은 이것뿐이다(ADR 0159).
fn claude_in_app() -> Option<PathBuf> {
    let data = if cfg!(windows) { PathBuf::from(std::env::var_os("APPDATA")?) } else { std::env::home_dir()?.join("Library/Application Support") };
    let inside = if cfg!(windows) { "claude.exe" } else { "claude.app/Contents/MacOS/claude" };
    let folders = |dir: &Path| -> Vec<PathBuf> { std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect() };
    let mut versions = folders(&data.join("Claude/claude-code"));
    versions.sort_by_key(|dir| dir.file_name().map(|n| n.to_string_lossy().split('.').map(|part| part.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>()));
    versions.iter().rev().flat_map(|version| std::iter::once(version.clone()).chain(folders(version))).map(|dir| dir.join(inside)).find(|file| executable(file))
}

/// 실행 파일을 찾는 폴더들: PATH, 그다음 흔한 설치 자리.
fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    if let Some(home) = std::env::home_dir() {
        dirs.extend([".local/bin", ".bun/bin", ".claude/local", ".volta/bin", ".npm-global/bin"].map(|d| home.join(d)));
        for versions in [".local/share/mise/installs/node", ".nvm/versions/node"] {
            let mut found: Vec<PathBuf> = std::fs::read_dir(home.join(versions)).into_iter().flatten().flatten().map(|e| e.path().join("bin")).collect();
            found.sort();
            dirs.extend(found.into_iter().rev());
        }
    }
    // Windows 의 npm 전역 폴더. 앱과 로그인 시작의 PATH 에 없을 수 있다.
    if cfg!(windows) {
        dirs.extend(std::env::var_os("APPDATA").map(|data| PathBuf::from(data).join("npm")));
    }
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    // 찾은 명령을 다른 폴더에서 띄우므로 PATH 의 상대 경로는 쓰지 않는다.
    dirs.retain(|dir| dir.is_absolute());
    dirs
}

/// 이름만 아는 실행 파일의 자리.
pub fn locate(name: &str) -> Option<PathBuf> {
    let named = PathBuf::from(name);
    let names = if cfg!(windows) { vec![named.with_extension("exe"), named.with_extension("cmd")] } else { vec![named] };
    search_dirs().iter().flat_map(|dir| names.iter().map(|n| dir.join(n))).find(|file| executable(file))
}

/// 이 실행 파일을 돌릴 PATH. 자기 폴더가 먼저고, 앱과 로그인 서비스의 좁은 PATH 에 흔한 설치 자리(node 등)를 더한다.
pub fn path_with(bin: &Path) -> std::ffi::OsString {
    let dirs = bin.parent().filter(|d| d.is_absolute()).map(Path::to_path_buf).into_iter().chain(search_dirs());
    std::env::join_paths(dirs).unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

/// 이 컴퓨터에 있는 도구. 쓰는 차례대로.
pub fn found() -> Vec<Tool> {
    [Tool::Claude, Tool::Codex].into_iter().filter(|tool| tool.find().is_some()).collect()
}

/// 설명할 수 있는 도구의 이름, 쓰는 차례대로. 부를 수 있는지는 불러 봐야 안다(`answered`).
pub fn names() -> Vec<&'static str> {
    omp_found().then_some("omp").into_iter().chain(found().into_iter().map(Tool::name)).collect()
}

/// 마지막으로 불러 본 결과(ADR 0159 1절). 아직 부르지 않았으면 None, 실패면 그 이유.
static ANSWERED: Mutex<Option<std::result::Result<(), String>>> = Mutex::new(None);

pub fn answered() -> Option<std::result::Result<(), String>> {
    ANSWERED.lock().ok().and_then(|a| a.clone())
}

pub fn set_answered(result: std::result::Result<(), String>) {
    if let Ok(mut answered) = ANSWERED.lock() {
        *answered = Some(result);
    }
}

/// 이 모델을 부를 수 있는 도구. 모델이 없으면(기본 모델) 있는 도구 중 첫째. 켜지 않았거나 맞는 도구가 없으면 None.
pub fn pick(model: &JsValue) -> Option<Tool> {
    ON.get()?;
    if !model.truthy() {
        return found().into_iter().next();
    }
    Tool::serves(&string_of(model.get("provider"))).filter(|tool| tool.find().is_some())
}

/// omp 의 자리. 다른 도구와 같은 곳을 본다.
pub fn omp_bin() -> Option<PathBuf> {
    find("OMP_BIN", "omp")
}

pub fn omp_found() -> bool {
    omp_bin().is_some()
}

/// omp 목록에 없어 도구로만 부를 수 있는 모델이라는 표시.
pub fn direct(mut model: JsValue) -> JsValue {
    crate::jv::set(&mut model, "direct", JsValue::Bool(true));
    model
}

/// 이 모델을 바로 도구로 부를지.
pub fn first(model: &JsValue) -> Option<Tool> {
    pick(model).filter(|_| !omp_ok() || model.get("direct").truthy())
}

/// omp 를 먼저 쓸지. 대신할 도구가 없으면 늘 참이다.
pub fn omp_ok() -> bool {
    !ready() || (omp_found() && DOWN.lock().ok().and_then(|d| *d).is_none_or(|at| at.elapsed() >= RETRY))
}

/// omp 가 켜지지 않았다. 한동안 묻지 않고 바로 다른 도구로 간다.
pub fn omp_down() {
    if let Ok(mut down) = DOWN.lock() {
        *down = Some(Instant::now());
    }
}

/// 전사의 모델 표기나 `공급자/id` 를 도구가 부를 수 있는 모델로. 부를 수 없으면 null.
pub fn model_for(raw: &str) -> JsValue {
    let raw = raw.rfind(':').filter(|&c| c > 0).map_or(raw, |c| &raw[..c]);
    let (provider, id) = match raw.split_once('/') {
        Some((provider, id)) => (provider, id),
        None if raw.starts_with("claude-") => ("anthropic", raw),
        None if raw.starts_with("gpt-") => ("openai-codex", raw),
        None => return JsValue::Null,
    };
    let model = object([("selector", s(&format!("{provider}/{id}"))), ("provider", s(provider)), ("name", s(id)), ("cost", JsValue::Null)]);
    if id.is_empty() || pick(&model).is_none() { JsValue::Null } else { model }
}

/// 설정의 모델 목록. Claude Code 는 목록을 내주지 않아 늘 최신을 가리키는 별칭만 둔다.
pub async fn models() -> Vec<JsValue> {
    let mut out = Vec::new();
    for tool in found() {
        match tool {
            Tool::Claude => out.extend(["opus", "sonnet", "haiku"].map(|alias| model_for(&format!("anthropic/{alias}")))),
            Tool::Codex => {
                let mut cmd = command(tool);
                cmd.args(["debug", "models"]);
                let Ok((_, stdout)) = crate::catalog::run(cmd, Duration::from_secs(10), 8 * 1024 * 1024).await else { continue };
                let Ok(list) = parse(&String::from_utf8_lossy(&stdout)) else { continue };
                let slugs = list.get("models").as_array().into_iter().flatten().filter(|m| is_str(m.get("visibility"), "list")).map(|m| string_or_empty(m.get("slug")));
                out.extend(slugs.filter(|slug| !slug.is_empty() && !slug.contains('/')).map(|slug| model_for(&format!("openai-codex/{slug}"))));
            }
        }
    }
    out.retain(JsValue::truthy);
    out
}

// ───────── 사용자 설정에서 가져오는 것 ─────────

/// 모델 주소와 인증을 정하는 Claude Code 환경변수. 훅, 권한, 플러그인처럼 설명과 상관없는 설정은 가져오지 않는다.
fn is_claude_access(name: &str) -> bool {
    ["ANTHROPIC_", "AWS_", "VERTEX_", "CLAUDE_CODE_USE_", "CLAUDE_CODE_SKIP_", "CLAUDE_CODE_CLIENT_"].iter().any(|head| name.starts_with(head))
        || ["CLAUDE_CODE_OAUTH_TOKEN", "CLOUD_ML_REGION", "GOOGLE_APPLICATION_CREDENTIALS", "GOOGLE_CLOUD_PROJECT", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "NODE_EXTRA_CA_CERTS", "API_TIMEOUT_MS"].contains(&name)
}

/// 명령줄에 두면 다른 사용자가 볼 수 있어 파일로 넘기는 설정.
const CLAUDE_KEYS: [&str; 4] = ["model", "apiKeyHelper", "awsAuthRefresh", "awsCredentialExport"];

/// Claude Code 사용자 설정(`settings.json`)에서 접속에 필요한 환경변수와 나머지 설정. 저장소 안의 설정은 남이 쓴 것일 수 있어 읽지 않는다.
fn claude_access(text: &str) -> (Vec<(String, String)>, JsValue) {
    let settings = parse(text).unwrap_or(JsValue::Null);
    let env = settings.get("env").as_object().into_iter().flat_map(|env| env.iter()).map(|(name, value)| (name.to_utf8_lossy(), string_or_empty(value)));
    let mut keep = docent_core::js::JsObject::new();
    for key in CLAUDE_KEYS {
        if settings.get(key).as_str().is_some() {
            keep.set(key, settings.get(key).clone());
        }
    }
    (env.filter(|(name, _)| is_claude_access(name)).collect(), JsValue::Object(keep))
}

fn config_file(var: &str, folder: &str, file: &str) -> Option<String> {
    let dir = std::env::var_os(var).filter(|d| !d.is_empty()).map(PathBuf::from).or_else(|| Some(std::env::home_dir()?.join(folder)))?;
    std::fs::read_to_string(dir.join(file)).ok()
}

fn add_claude_access(cmd: &mut tokio::process::Command) {
    let Some((env, keep)) = config_file("CLAUDE_CONFIG_DIR", ".claude", "settings.json").map(|text| claude_access(&text)) else { return };
    cmd.envs(env);
    let Some(dir) = ON.get().filter(|_| keep.as_object().is_some_and(|k| !k.is_empty())) else { return };
    // 이 폴더는 `private_dir` 이다. 다른 호출이 읽는 중에 비워지지 않게 다 쓴 파일로 바꿔 끼운다.
    let file = dir.join("claude-settings.json");
    let text = docent_core::js::stringify(&keep).unwrap_or_default();
    let written = std::fs::read_to_string(&file).is_ok_and(|now| now == text)
        || tempfile::NamedTempFile::new_in(dir).and_then(|mut tmp| std::io::Write::write_all(&mut tmp, text.as_bytes()).map(|()| tmp)).is_ok_and(|tmp| tmp.persist(&file).is_ok());
    if written {
        cmd.arg("--settings").arg(file);
    }
}

/// 토큰을 명령줄 대신 넘기는 환경변수.
const CODEX_TOKEN: &str = "DOCENT_CODEX_TOKEN";

/// Codex 설정(`config.toml`)에서 다른 회사 모델 주소에 필요한 인자와 토큰, 기본 모델.
fn codex_access(text: &str) -> (Vec<String>, Option<String>, Option<String>) {
    let Ok(config) = text.parse::<toml::Table>() else { return Default::default() };
    let model = config.get("model").and_then(|m| m.as_str()).map(str::to_string);
    let Some(id) = config.get("model_provider").and_then(|p| p.as_str()).filter(|id| id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')) else { return (vec![], None, model) };
    let mut args = vec![format!("model_provider={}", serde_quote(id))];
    let provider = config.get("model_providers").and_then(|p| p.get(id));
    // 명령줄은 다른 계정이 볼 수 있다. 주소나 쿼리에 인증값을 넣는 공급자는 쓰지 않는다. `api-version` 은 비밀이 아니다.
    let open = |key: &str, value: &toml::Value| match key {
        "base_url" => value.as_str().is_some_and(|url| !url.contains(['@', '?'])),
        "query_params" => value.as_table().is_some_and(|q| q.keys().all(|name| name == "api-version")),
        _ => true,
    };
    for key in ["name", "base_url", "env_key", "wire_api", "query_params", "requires_openai_auth"] {
        if let Some(value) = provider.and_then(|p| p.get(key)).filter(|value| open(key, value)) {
            args.push(format!("model_providers.{id}.{key}={value}"));
        }
    }
    let token = provider.and_then(|p| p.get("experimental_bearer_token")).and_then(|t| t.as_str()).map(str::to_string);
    if token.is_some() {
        args.push(format!("model_providers.{id}.env_key=\"{CODEX_TOKEN}\""));
    }
    (args.into_iter().flat_map(|arg| ["-c".to_string(), arg]).collect(), token, model)
}

fn command(tool: Tool) -> tokio::process::Command {
    let bin = tool.find().unwrap_or_else(|| PathBuf::from("/nonexistent"));
    let mut cmd = tokio::process::Command::new(&bin);
    // npm 으로 깐 도구는 같은 폴더의 node 로 돈다.
    if let Some(dir) = bin.parent() {
        let path = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(path) = std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&path))) {
            cmd.env("PATH", path);
        }
    }
    if let Some(cwd) = ON.get() {
        cmd.current_dir(cwd);
    }
    // Claude Code 안에서 켠 서버도 새 실행으로 돌게 한다. 도슨트의 비밀값은 넘기지 않는다.
    cmd.env_remove("CLAUDECODE").env_remove("CLAUDE_CODE_ENTRYPOINT").env_remove("DOCENT_TELEGRAM_TOKEN").env_remove("TYPESAFE_API_KEY");
    cmd
}

fn effort_of(thinking: &str) -> &'static str {
    if thinking == "medium" { "medium" } else { "low" }
}

/// 한 번 실행할 명령. `system` 은 프롬프트 파일 경로다. 질문은 stdin 으로 간다.
fn turn_command(tool: Tool, system: &str, model: &JsValue, thinking: &str) -> tokio::process::Command {
    let mut cmd = command(tool);
    let effort = effort_of(thinking);
    let id = string_or_empty(model.get("selector")).split_once('/').map(|(_, id)| id.to_string());
    match tool {
        Tool::Claude => {
            cmd.args(["-p", "--system-prompt-file", system, "--tools", "", "--strict-mcp-config", "--mcp-config", "{\"mcpServers\":{}}", "--setting-sources", "", "--disable-slash-commands"]);
            cmd.args(["--no-session-persistence", "--effort", effort, "--output-format", "stream-json", "--verbose", "--include-partial-messages"]);
            if thinking == "off" {
                cmd.env("MAX_THINKING_TOKENS", "0");
            }
            add_claude_access(&mut cmd);
            cmd.args(id.iter().flat_map(|id| ["--model", id]));
        }
        Tool::Codex => {
            cmd.args(["exec", "--json", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config", "--ignore-rules", "-s", "read-only", "-c", "approval_policy=never", "-c", "web_search=\"disabled\""]);
            // `--ignore-user-config` 는 설정 파일만 건너뛴다. 계정 커넥터(메일, 드라이브 등)와 도구는 기본으로 켜져 있어 하나씩 끈다.
            cmd.args(CODEX_OFF.iter().flat_map(|name| ["-c".to_string(), format!("features.{name}=false")]));
            cmd.args(["-c", &format!("model_reasoning_effort={effort}"), "-c", &format!("model_instructions_file={}", serde_quote(system))]);
            let (args, token, own) = config_file("CODEX_HOME", ".codex", "config.toml").map(|text| codex_access(&text)).unwrap_or_default();
            cmd.args(args).envs(token.map(|token| (CODEX_TOKEN, token)));
            cmd.args(id.or(own).iter().flat_map(|id| ["-m", id]));
            cmd.arg("-");
        }
    }
    cmd
}

/// TOML 문자열.
fn serde_quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// 출력 한 줄이 뜻하는 것.
#[derive(Debug, PartialEq)]
enum Line {
    Delta(String),
    /// 답 전문. 뒤의 것이 앞의 것을 바꾼다.
    Text(String),
    Failed,
    Other,
}

fn read_line(tool: Tool, frame: &JsValue) -> Line {
    let kind = frame.get("type");
    match tool {
        Tool::Claude if is_str(kind, "stream_event") => {
            let delta = frame.get("event").get("delta");
            if is_str(delta.get("type"), "text_delta") { Line::Delta(string_or_empty(delta.get("text"))) } else { Line::Other }
        }
        Tool::Claude if is_str(kind, "result") => {
            if is_str(frame.get("subtype"), "success") && !frame.get("is_error").truthy() { Line::Text(string_or_empty(frame.get("result"))) } else { Line::Failed }
        }
        Tool::Codex if is_str(kind, "item.completed") && is_str(frame.get("item").get("type"), "agent_message") => Line::Text(string_or_empty(frame.get("item").get("text"))),
        Tool::Codex if is_str(kind, "turn.failed") => Line::Failed,
        _ => Line::Other,
    }
}

/// 이 줄에 적힌 사용량.
fn read_usage(tool: Tool, frame: &JsValue) -> Option<Usage> {
    let kind = frame.get("type");
    match tool {
        Tool::Claude if is_str(kind, "result") => Some(Usage::read(frame.get("usage"), ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens", "output_tokens"])),
        Tool::Codex if is_str(kind, "turn.completed") => {
            // Codex 의 입력 수에는 캐시에서 읽은 것이 들어 있다.
            let all = Usage::read(frame.get("usage"), ["input_tokens", "cache_write_input_tokens", "cached_input_tokens", "output_tokens"]);
            Some(Usage { input: (all.input - all.cache_read - all.cache_write).max(0.0), ..all })
        }
        _ => None,
    }
}

fn failed(tool: Tool, lang: Lang) -> Error {
    Error::new(502, t_with(lang, "server.runner.tool_failed", &[("tool", tool.name())]))
}

/// 한 번 부를 것.
pub struct Call<'a> {
    pub tool: Tool,
    pub system: &'a str,
    pub model: &'a JsValue,
    pub thinking: &'a str,
    pub lang: Lang,
    pub signal: &'a Signal,
}

type Lines = tokio::io::Split<BufReader<ChildStdout>>;

/// 한 턴을 읽은 결과.
enum End {
    Answer(String),
    /// 바로잡기가 왔다. 돌던 것은 끊었다.
    Steer(String),
    /// 아무 답 없이 끝났다. 켜 둔 프로세스가 그사이 꺼졌을 수 있다.
    Closed,
}

/// 답 하나를 끝까지 읽는다. `live` 면 답이 나온 줄에서 멈추고 프로세스를 남긴다. 답을 받지 못하면 프로세스를 끝낸다.
async fn read_turn(call: &Call<'_>, lines: &mut Lines, kill: &Kill, live: bool, hooks: Option<&TurnHooks>, steers: &mut mpsc::UnboundedReceiver<String>, late: impl Future<Output = Error>) -> Result<End> {
    let (mut streamed, mut text, mut bad) = (false, String::new(), false);
    tokio::pin!(late);
    let out = loop {
        tokio::select! {
            line = lines.next_segment() => {
                let Ok(Some(line)) = line else { break Ok(None) };
                let Ok(frame) = parse(&String::from_utf8_lossy(&line)) else { continue };
                if let Some(used) = read_usage(call.tool, &frame) {
                    crate::usage::record(used);
                    if let Some(hooks) = hooks {
                        (hooks.on_usage)(used);
                    }
                }
                match read_line(call.tool, &frame) {
                    Line::Delta(delta) => {
                        streamed = true;
                        if let Some(hooks) = hooks {
                            (hooks.on_delta)(&delta);
                        }
                    }
                    Line::Text(all) => {
                        text = all;
                        if live {
                            break Ok(None);
                        }
                    }
                    Line::Failed => {
                        bad = true;
                        if live {
                            break Ok(None);
                        }
                    }
                    Line::Other => {}
                }
            }
            Some(message) = steers.recv() => break Ok(Some(message)),
            () = call.signal.wait() => break Err(Error::cancelled()),
            error = &mut late => break Err(error),
        }
    };
    let text = trim(&text).to_string();
    let end = match out {
        Err(e) => Err(e),
        Ok(Some(message)) => {
            if let Some(hooks) = hooks {
                (hooks.on_restart)();
            }
            Ok(End::Steer(message))
        }
        Ok(None) if bad || (text.is_empty() && streamed) => Err(failed(call.tool, call.lang)),
        Ok(None) if text.is_empty() => Ok(End::Closed),
        Ok(None) => {
            // Codex 는 답을 조각으로 내주지 않는다.
            if let Some(hooks) = hooks.filter(|_| !streamed) {
                (hooks.on_delta)(&text);
            }
            return Ok(End::Answer(text));
        }
    };
    kill.stop();
    end
}

/// 질문 하나를 돌려 답 전문을 받는다. `steers` 로 온 바로잡기는 돌던 것을 끊고 질문에 더해 처음부터 다시 돌린다.
pub async fn run(runner: &Runner, call: &Call<'_>, mut prompt: String, hooks: Option<&TurnHooks>, steers: &mut mpsc::UnboundedReceiver<String>) -> Result<String> {
    let until = tokio::time::Instant::now() + runner.timeout();
    loop {
        if call.signal.aborted() {
            return Err(Error::cancelled());
        }
        let proc = runner.spawn(turn_command(call.tool, call.system, call.model, call.thinking), call.lang)?;
        let (mut stdin, input) = (proc.stdin, prompt.clone().into_bytes());
        tokio::spawn(async move {
            let _ = stdin.write_all(&input).await;
        });
        let mut lines = BufReader::new(proc.stdout).split(b'\n');
        match read_turn(call, &mut lines, &proc.kill, false, hooks, steers, late(runner, call.lang, until)).await? {
            End::Answer(text) => return Ok(text),
            End::Closed => return Err(failed(call.tool, call.lang)),
            End::Steer(message) => {
                prompt.push_str("\n\n");
                prompt.push_str(&message);
            }
        }
    }
}

async fn late(runner: &Runner, lang: Lang, until: tokio::time::Instant) -> Error {
    tokio::time::sleep_until(until).await;
    runner.timed_out(lang)
}

/// 켜 둔 Claude Code. 같은 프로세스에 이어 물으면 앞에 보낸 기록을 캐시에서 읽는다(ADR 0160).
struct Live {
    stdin: ChildStdin,
    lines: Lines,
    kill: Kill,
    effort: &'static str,
}

/// stream-json 입력 한 줄.
fn user_line(text: &str) -> String {
    let block = object([("type", s("text")), ("text", s(text))]);
    let message = object([("role", s("user")), ("content", crate::jv::arr(vec![block]))]);
    docent_core::js::stringify(&object([("type", s("user")), ("message", message)])).unwrap_or_default() + "\n"
}

/// 도구로 이어 가는 대화. 앞 문답을 쥐고 있다가 새로 띄울 때 다시 보낸다.
pub struct Chat {
    live: Mutex<Option<Live>>,
    runner: Runner,
    tool: Tool,
    system: String,
    model: JsValue,
    lang: Lang,
    turns: Mutex<Vec<(String, String)>>,
    steer: Mutex<Option<mpsc::UnboundedSender<String>>>,
    /// 이번 질문에 온 바로잡기. 다시 띄울 때 보낼 문답에 함께 남긴다.
    steered: Mutex<Vec<String>>,
}

impl Chat {
    pub fn new(runner: Runner, tool: Tool, system: &str, model: &JsValue, lang: Lang) -> Arc<Self> {
        Arc::new(Self { live: Mutex::default(), runner, tool, system: system.to_string(), model: model.clone(), lang, turns: Mutex::default(), steer: Mutex::default(), steered: Mutex::default() })
    }

    /// 켜 둔 프로세스에 묻는다. 없거나 깊이가 바뀌었으면 새로 띄우고 앞 문답을 함께 보낸다.
    async fn ask_live(&self, call: &Call<'_>, mut message: String, hooks: &TurnHooks, steers: &mut mpsc::UnboundedReceiver<String>) -> Result<String> {
        let until = tokio::time::Instant::now() + self.runner.timeout();
        let effort = effort_of(call.thinking);
        loop {
            if call.signal.aborted() {
                return Err(Error::cancelled());
            }
            let kept = self.live.lock().expect("live").take().filter(|live| live.effort == effort);
            let resumed = kept.is_some();
            let (mut live, line) = match kept {
                Some(live) => (live, user_line(&message)),
                None => {
                    let mut cmd = turn_command(call.tool, call.system, call.model, call.thinking);
                    cmd.args(["--input-format", "stream-json"]);
                    let proc = self.runner.spawn(cmd, call.lang)?;
                    let line = user_line(&with_history(&self.turns.lock().expect("turns"), &message));
                    (Live { stdin: proc.stdin, lines: BufReader::new(proc.stdout).split(b'\n'), kill: proc.kill, effort }, line)
                }
            };
            let late = late(&self.runner, call.lang, until);
            let end = {
                let write = live.stdin.write_all(line.as_bytes());
                let read = read_turn(call, &mut live.lines, &live.kill, true, Some(hooks), steers, late);
                tokio::pin!(write, read);
                // 읽기가 끝나면(중단, 시간 초과) 남은 쓰기는 버린다. 입력을 읽지 않는 프로세스가 이 대화를 붙잡지 못한다.
                tokio::select! {
                    end = &mut read => end,
                    _ = &mut write => read.await,
                }
            };
            match end? {
                End::Answer(text) => {
                    *self.live.lock().expect("live") = Some(live);
                    return Ok(text);
                }
                End::Closed if resumed => {}
                End::Closed => return Err(failed(call.tool, call.lang)),
                End::Steer(steer) => {
                    message.push_str("\n\n");
                    message.push_str(&steer);
                }
            }
        }
    }

    /// 켜 둔 프로세스를 끝낸다.
    pub fn close(&self) {
        if let Some(live) = self.live.lock().expect("live").take() {
            live.kill.stop();
        }
    }

    pub async fn ask(&self, message: String, thinking: &str, hooks: &TurnHooks, signal: &Signal) -> Result<String> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        *self.steer.lock().expect("steer") = Some(tx);
        let call = Call { tool: self.tool, system: &self.system, model: &self.model, thinking, lang: self.lang, signal };
        let out = match self.tool {
            Tool::Claude => self.ask_live(&call, message.clone(), hooks, &mut rx).await,
            Tool::Codex => {
                let prompt = with_history(&self.turns.lock().expect("turns"), &message);
                run(&self.runner, &call, prompt, Some(hooks), &mut rx).await
            }
        };
        *self.steer.lock().expect("steer") = None;
        let asked = std::iter::once(message).chain(self.steered.lock().expect("steered").drain(..)).collect::<Vec<_>>().join("\n\n");
        if let Ok(answer) = &out {
            self.turns.lock().expect("turns").push((asked, answer.clone()));
        }
        out
    }

    pub fn steer(&self, message: String) -> bool {
        let sent = self.steer.lock().expect("steer").as_ref().is_some_and(|tx| tx.send(message.clone()).is_ok());
        if sent {
            self.steered.lock().expect("steered").push(message);
        }
        sent
    }
}

fn with_history(turns: &[(String, String)], message: &str) -> String {
    let mut out = String::new();
    for (asked, answered) in turns {
        out.push_str(&format!("# 앞서 받은 질문\n\n{asked}\n\n# 앞서 한 답\n\n{answered}\n\n"));
    }
    if !out.is_empty() {
        out.push_str("# 이번 질문\n\n");
    }
    out + message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_lines_of_both_tools() {
        let line = |tool, text: &str| read_line(tool, &parse(text).unwrap());
        assert_eq!(line(Tool::Claude, r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"안"}}}"#), Line::Delta("안".into()));
        assert_eq!(line(Tool::Claude, r#"{"type":"stream_event","event":{"delta":{"type":"thinking_delta","thinking":"x"}}}"#), Line::Other);
        assert_eq!(line(Tool::Claude, r#"{"type":"result","subtype":"success","is_error":false,"result":"답"}"#), Line::Text("답".into()));
        assert_eq!(line(Tool::Claude, r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in"}"#), Line::Failed, "로그인 안내를 답으로 보이지 않는다");
        assert_eq!(line(Tool::Codex, r#"{"type":"item.completed","item":{"type":"error","message":"w"}}"#), Line::Other, "경고는 실패가 아니다");
        assert_eq!(line(Tool::Codex, r#"{"type":"item.completed","item":{"type":"agent_message","text":"답"}}"#), Line::Text("답".into()));
        assert_eq!(line(Tool::Codex, r#"{"type":"turn.failed","error":{}}"#), Line::Failed);
    }

    /// 다른 회사 모델 주소를 쓰는 사람도 설명을 받는다. 훅, 권한, 관계없는 환경변수는 가져오지 않는다.
    #[test]
    fn only_access_settings_are_taken_from_the_user() {
        let (env, keep) = claude_access(r#"{"env":{"ANTHROPIC_BASE_URL":"https://example.test/anthropic","ANTHROPIC_AUTH_TOKEN":"t","GH_CONFIG_DIR":"/x","PATH":"/evil"},"model":"glm-5","hooks":{"Stop":[]},"permissions":{},"apiKeyHelper":"~/key.sh"}"#);
        assert_eq!(env, [("ANTHROPIC_BASE_URL".to_string(), "https://example.test/anthropic".to_string()), ("ANTHROPIC_AUTH_TOKEN".to_string(), "t".to_string())]);
        assert_eq!(docent_core::js::stringify(&keep).unwrap(), r#"{"model":"glm-5","apiKeyHelper":"~/key.sh"}"#);
        assert!(claude_access("not json").0.is_empty());

        let (args, token, model) = codex_access("model = \"m\"\nmodel_provider = \"acme\"\n[model_providers.acme]\nname = \"Acme\"\nbase_url = \"https://example.test/v1\"\nexperimental_bearer_token = \"secret\"\nhttp_headers = { a = \"b\" }\n[mcp_servers.x]\ncommand = \"y\"\n");
        let args = args.join(" ");
        assert!(args.contains("model_provider=\"acme\"") && args.contains("model_providers.acme.base_url=\"https://example.test/v1\"") && args.contains("env_key=\"DOCENT_CODEX_TOKEN\""), "{args}");
        assert!(!args.contains("secret") && !args.contains("mcp"), "토큰은 명령줄에 두지 않는다");
        assert_eq!((token.as_deref(), model.as_deref()), (Some("secret"), Some("m")));
        assert_eq!(codex_access("model = \"gpt-6\"").0, Vec::<String>::new());
    }

    #[test]
    fn history_goes_before_the_question() {
        assert_eq!(with_history(&[], "q"), "q");
        let out = with_history(&[("q1".into(), "a1".into())], "q2");
        assert!(out.find("q1") < out.find("a1") && out.find("a1") < out.find("q2"));
    }
}

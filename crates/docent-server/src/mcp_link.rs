//! 설정창에서 `docent mcp` 를 Claude Code 와 Codex 에 붙이고 뗀다(ADR 0157). 그 도구의 `mcp add`, `mcp remove` 만 부르고 설정 파일은 직접 읽거나 고치지 않는다.
use std::process::Stdio;
use std::time::Duration;

use docent_core::i18n::{Lang, t, t_with};
use docent_core::js::JsValue;

use crate::error::{Error, Result};
use crate::jv::{arr, object, s, string_or_empty};
use crate::tools::{self, Tool};

const NAME: &str = "vibecoder-docent";
const WAIT: Duration = Duration::from_secs(30);

fn id_of(tool: Tool) -> &'static str {
    match tool {
        Tool::Claude => "claude",
        Tool::Codex => "codex",
    }
}

/// 도구가 띄울 명령: 지금 실행 파일의 `mcp`. 기본 포트가 아니면 포트도 적는다.
fn own_command(port: u16, lang: Lang) -> Result<Vec<String>> {
    let exe = crate::update::capture_exe().ok_or_else(|| Error::internal(t(lang, "server.mcp.no_exe")))?.to_string_lossy().into_owned();
    // Windows 의 정규화한 경로 앞에 붙는 표시는 다른 도구가 읽지 못할 수 있다.
    let mut command = vec![exe.strip_prefix(r"\\?\").unwrap_or(&exe).to_string(), "mcp".to_string()];
    if port != 4747 {
        command.extend(["--port".to_string(), port.to_string()]);
    }
    Ok(command)
}

/// `<도구> mcp <인자>`. 성공했는지와, 실패면 도구가 남긴 첫 줄.
async fn call(tool: Tool, args: &[&str]) -> std::result::Result<(), String> {
    let mut cmd = tools::command(tool);
    cmd.arg("mcp").args(args).stdin(Stdio::null()).kill_on_drop(true);
    let out = match tokio::time::timeout(WAIT, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return Err(e.to_string()),
        Err(_) => return Err("timeout".to_string()),
    };
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(said.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default().chars().filter(|c| !c.is_control()).take(200).collect())
}

/// `{tools:[{id, name, connected}], command}`. `command` 는 다른 도구에 부탁할 말에 넣는다.
pub async fn status(port: u16, lang: Lang) -> Result<JsValue> {
    let checks: Vec<_> = tools::found().into_iter().map(|tool| (tool, tokio::spawn(async move { call(tool, &["get", NAME]).await.is_ok() }))).collect();
    let mut rows = Vec::new();
    for (tool, check) in checks {
        rows.push(object([("id", s(id_of(tool))), ("name", s(tool.name())), ("connected", JsValue::Bool(check.await.unwrap_or(false)))]));
    }
    Ok(object([("tools", arr(rows)), ("command", arr(own_command(port, lang)?.iter().map(|part| s(part)).collect()))]))
}

/// `{id, connect}`. 화면은 이름만 보내고, 등록하는 명령은 늘 이 도슨트다.
pub async fn set(input: &JsValue, port: u16, lang: Lang) -> Result<JsValue> {
    let &JsValue::Bool(connect) = input.get("connect") else { return Err(Error::new(400, t(lang, "server.acp.bad_request"))) };
    let id = string_or_empty(input.get("id"));
    let tool = tools::found().into_iter().find(|tool| id_of(*tool) == id).ok_or_else(|| Error::new(404, t(lang, "server.acp.not_found")))?;
    let user: &[&str] = if tool == Tool::Claude { &["--scope", "user"] } else { &[] };
    // 다시 연결하면 옛 경로를 새 경로로 바꾼다. 없던 것을 지우면 실패하지만 그대로 간다.
    let removed = call(tool, &[&["remove"], user, &[NAME]].concat()).await;
    let done = if connect {
        let command = own_command(port, lang)?;
        call(tool, &[&["add"], user, &[NAME, "--"], &command.iter().map(String::as_str).collect::<Vec<_>>()].concat()).await
    } else if removed.is_err() && call(tool, &["get", NAME]).await.is_err() {
        // 도슨트 밖에서 이미 지웠다.
        Ok(())
    } else {
        removed
    };
    done.map_err(|detail| Error::new(502, t_with(lang, "server.mcp.failed", &[("name", tool.name()), ("detail", &detail)])))?;
    status(port, lang).await
}

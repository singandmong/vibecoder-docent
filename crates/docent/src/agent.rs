//! `docent agent add|list|test|remove`(ADR 0155). 도슨트가 모르는 에이전트를 ACP 명령 하나로 붙인다.
//! 저장하기 전에 실제로 띄워 목록과 대화 하나를 읽어 본다. 명령을 등록하는 길은 여기와 config.json 뿐이고 HTTP 에는 없다.
use std::process::ExitCode;

use docent_core::i18n::{t, t_with, tn};
use docent_core::js::JsObject;
use docent_server::acp::{self, Agent, Check, Fail};
use docent_server::jv::{arr, s, spread};
use docent_server::settings::{docent_home, process_env};
use docent_server::store::Store;

use crate::cli::lang;

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| t_with(lang(), "cli.runtime_failed", &[("error", &e.to_string())]))
}

/// 지금 폴더. 홈과 맨 위 폴더는 작업 폴더가 아니다.
fn here() -> Option<String> {
    let dir = std::env::current_dir().ok()?;
    (dir.parent().is_some() && Some(dir.as_path()) != std::env::home_dir().as_deref()).then(|| dir.to_string_lossy().into_owned())
}

/// 등록한 에이전트와, 폴더마다 목록을 따로 주는 에이전트에게 물어볼 폴더(지금 폴더가 먼저).
pub async fn configured() -> (Vec<Agent>, Vec<String>) {
    let Ok(home) = docent_home(&process_env) else { return (vec![], vec![]) };
    let config = Store::new(home).config().await;
    let here = here();
    let saved = acp::folders_of(&config).into_iter().filter(|f| Some(f) != here.as_ref()).collect::<Vec<_>>();
    (acp::agents_of(&config), here.into_iter().chain(saved).collect())
}

pub fn registered() -> Vec<Agent> {
    runtime().map(|rt| rt.block_on(configured()).0).unwrap_or_default()
}

/// 실제로 띄워 읽어 본다.
fn check(agent: &Agent) -> Result<Check, Fail> {
    runtime().map_err(Fail::Start)?.block_on(async { acp::check(agent, &configured().await.1).await })
}

/// `config.json` 의 `agents` 만 고친다. `command` 가 None 이면 지운다. `folder` 는 `agentFolders` 맨 앞에 둔다.
fn write(id: &str, command: Option<&[String]>, folder: Option<String>) -> Result<(), String> {
    let store = Store::new(docent_home(&process_env)?);
    runtime()?
        .block_on(store.update_config(|config| {
            let mut agents = config.get("agents").map_or_else(JsObject::new, spread);
            match command {
                Some(command) => agents.set(id, arr(command.iter().map(|a| s(a)).collect())),
                None => {
                    agents.remove(id);
                }
            }
            config.set("agents", docent_core::js::JsValue::Object(agents));
            if let Some(folder) = &folder {
                let old = acp::folders_of(&docent_core::js::JsValue::Object(config.clone()));
                let folders = std::iter::once(folder).chain(old.iter().filter(|f| *f != folder)).take(acp::FOLDERS_MAX).map(|f| s(f)).collect();
                config.set("agentFolders", arr(folders));
            }
        }))
        .map(drop)
        .map_err(|e| e.message)
}

/// 읽은 결과 한두 줄.
pub fn describe(id: &str, check: &Check) -> String {
    let lang = lang();
    let info = if check.info.is_empty() { String::new() } else { format!(" ({})", check.info) };
    let head = t_with(lang, "cli.agent.ok", &[("agent", id), ("info", &info), ("sessions", &tn(lang, "cli.agent.sessions", check.sessions as u64, &[]))]);
    match check.read {
        Some([user, assistant, tools]) => format!("{head}\n     {}", t_with(lang, "cli.agent.read", &[("user", &user.to_string()), ("assistant", &assistant.to_string()), ("tools", &tools.to_string())])),
        None => format!("{head}\n     {}", t(lang, "cli.agent.no_sessions")),
    }
}

/// 읽어 보고, 되면 저장한다. 폴더를 알려 줘야 목록을 주는 에이전트면 지금 폴더도 기억한다.
pub fn connect(agent: &Agent) -> Result<String, String> {
    let checked = check(agent).map_err(|fail| fail.text(lang(), &agent.id))?;
    write(&agent.id, Some(&agent.command), if checked.by_folder { here() } else { None })?;
    Ok(describe(&agent.id, &checked))
}

fn usage(problem: &str) -> ExitCode {
    eprintln!("docent agent: {problem}\n{}", t(lang(), "cli.agent.usage"));
    ExitCode::from(2)
}

fn done(result: Result<String, String>) -> ExitCode {
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("docent agent: {message}");
            ExitCode::FAILURE
        }
    }
}

fn add(id: &str, rest: &[String]) -> ExitCode {
    if !acp::valid_id(id) {
        return usage(t(lang(), "cli.agent.bad_name"));
    }
    let command = match rest.split_first() {
        Some((dashes, command)) if dashes == "--" && !command.is_empty() => acp::absolute_command(command),
        // 알려진 도구는 이름만으로 붙는다.
        None => match acp::suggestions(&[]).into_iter().find(|a| a.id == id) {
            Some(known) => Some(known.command),
            None => return usage(t(lang(), "cli.agent.command_needed")),
        },
        _ => return usage(t(lang(), "cli.agent.command_needed")),
    };
    let Some(command) = command else {
        return done(Err(t_with(lang(), "cli.agent.not_found", &[("command", &rest[1])])));
    };
    println!("{}", t_with(lang(), "cli.agent.trying", &[("command", &command.join(" "))]));
    let result = connect(&Agent { id: id.to_string(), command });
    if result.is_err() {
        eprintln!("{}", t(lang(), "cli.agent.help"));
    }
    done(result.map(|text| format!("{text}\n{}", t_with(lang(), "cli.agent.added", &[("agent", id)]))))
}

fn list() -> ExitCode {
    let agents = registered();
    if agents.is_empty() {
        println!("{}", t(lang(), "cli.agent.none"));
    }
    for agent in &agents {
        println!("{}  {}", agent.id, agent.command.join(" "));
    }
    for found in acp::suggestions(&agents) {
        println!("{}", t_with(lang(), "cli.agent.found", &[("agent", &found.id)]));
    }
    ExitCode::SUCCESS
}

pub fn run(args: &[String]) -> ExitCode {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let named = |id: &str| registered().into_iter().find(|a| a.id == id).ok_or_else(|| t_with(lang(), "cli.agent.unknown", &[("agent", id)]));
    match args.as_slice() {
        ["add", id, rest @ ..] => add(id, &rest.iter().map(|a| (*a).to_string()).collect::<Vec<_>>()),
        ["list"] => list(),
        ["test", id] => done(named(id).and_then(|agent| connect(&agent))),
        ["remove", id] => done(named(id).and_then(|_| write(id, None, None)).map(|()| t_with(lang(), "cli.agent.removed", &[("agent", id)]))),
        [] => usage(t(lang(), "cli.subcommand_needed")),
        _ => usage(t(lang(), "cli.agent.bad_command")),
    }
}

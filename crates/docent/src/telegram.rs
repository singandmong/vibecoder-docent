//! `docent telegram pair [--port N]`(`bin/docent.mjs` 의 telegram 부분). 10분짜리 코드를 `telegram-pair.json` 에 쓰고,
//! 켜 둔 서버의 봇 사용자 이름으로 `https://t.me/<봇>?start=<코드>` 링크를 찍는다. 서버가 `/start <코드>` 를 받으면 주인을 저장한다.
use std::process::ExitCode;
use std::time::Duration;

use docent_core::i18n::{t, t_with};
use docent_server::settings::{self, process_env};
use docent_server::telegram::pair;

use crate::cli::{lang, parse_options};
use crate::server_process::{get_json, port_from};

pub fn run(args: &[String]) -> ExitCode {
    if args.first().map(String::as_str) != Some("pair") {
        let problem = args.first().map_or_else(|| t(lang(), "cli.subcommand_needed").to_string(), |sub| t_with(lang(), "cli.subcommand_unknown", &[("name", sub)]));
        eprintln!("docent telegram: {problem}\n{}", t(lang(), "cli.telegram.usage"));
        return ExitCode::from(2);
    }
    let parsed = match parse_options("telegram pair", t(lang(), "cli.telegram.usage"), &args[1..], &["--port"], &[]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let port = match port_from(parsed.value("--port"), true) {
        Ok(port) => port,
        Err(message) => {
            eprintln!("docent telegram pair: {message}");
            return ExitCode::from(2);
        }
    };
    let created = settings::docent_home(&process_env).and_then(|home| {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| t_with(lang(), "cli.runtime_failed", &[("error", &e.to_string())]))?;
        runtime.block_on(pair::create(&home)).map_err(|e| e.to_string())
    });
    let code = match created {
        Ok(pair) => pair.code,
        Err(message) => {
            eprintln!("docent telegram pair: {}", t_with(lang(), "cli.telegram.save_failed", &[("error", &message)]));
            return ExitCode::FAILURE;
        }
    };
    let bot = get_json(port, "/api/bot", Duration::from_secs(5));
    let text = |key: &str| bot.as_ref().and_then(|bot| bot.get(key).as_str().map(|v| v.to_utf8_lossy())).filter(|v| !v.is_empty());
    let enabled = bot.as_ref().is_some_and(|bot| bot.get("enabled").truthy());
    if !enabled {
        let reason = text("reason").map_or_else(String::new, |reason| t_with(lang(), "cli.telegram.store_reason", &[("reason", &reason)]));
        eprintln!("docent telegram pair: {}", t_with(lang(), "cli.telegram.bot_off", &[("reason", &reason), ("code", &code)]));
        return ExitCode::FAILURE;
    }
    let Some(username) = text("username") else {
        eprintln!("docent telegram pair: {}", t_with(lang(), "cli.telegram.not_ready", &[("error", &text("lastError").unwrap_or_else(|| t(lang(), "cli.telegram.retry").to_string())), ("code", &code)]));
        return ExitCode::FAILURE;
    };
    if bot.as_ref().is_some_and(|bot| bot.get("paired").truthy()) {
        println!("{}", t(lang(), "cli.telegram.already_paired"));
    }
    println!("https://t.me/{username}?start={code}\n{}", t(lang(), "cli.telegram.open_link"));
    ExitCode::SUCCESS
}

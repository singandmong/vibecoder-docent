//! `docent telegram pair [--port N]`(`bin/docent.mjs` 의 telegram 부분). 10분짜리 코드를 `telegram-pair.json` 에 쓰고,
//! 켜 둔 서버의 봇 사용자 이름으로 `https://t.me/<봇>?start=<코드>` 링크를 찍는다. 서버가 `/start <코드>` 를 받으면 주인을 저장한다.
use std::process::ExitCode;
use std::time::Duration;

use docent_server::settings::{self, process_env};
use docent_server::telegram::pair;

use crate::cli::parse_options;
use crate::server_process::{get_json, port_from};

const USAGE: &str = "usage: docent telegram pair [--port N]";

pub fn run(args: &[String]) -> ExitCode {
    if args.first().map(String::as_str) != Some("pair") {
        let problem = args.first().map_or_else(|| "하위 명령이 필요해요.".to_string(), |sub| format!("알 수 없는 하위 명령이에요: {sub}"));
        eprintln!("docent telegram: {problem}\n{USAGE}");
        return ExitCode::from(2);
    }
    let parsed = match parse_options("telegram pair", USAGE, &args[1..], &["--port"], &[]) {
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
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("비동기 실행기를 만들지 못했어요 ({e})"))?;
        runtime.block_on(pair::create(&home)).map_err(|e| e.to_string())
    });
    let code = match created {
        Ok(pair) => pair.code,
        Err(message) => {
            eprintln!("docent telegram pair: 코드를 저장하지 못했어요: {message}");
            return ExitCode::FAILURE;
        }
    };
    let bot = get_json(port, "/api/bot", Duration::from_secs(5));
    let text = |key: &str| bot.as_ref().and_then(|bot| bot.get(key).as_str().map(|v| v.to_utf8_lossy())).filter(|v| !v.is_empty());
    let enabled = bot.as_ref().is_some_and(|bot| bot.get("enabled").truthy());
    if !enabled {
        let reason = text("reason").map_or_else(String::new, |reason| format!(" (비밀 저장소: {reason})"));
        eprintln!("docent telegram pair: 서버에 DOCENT_TELEGRAM_TOKEN 이 없어 봇이 꺼져 있어요.{reason}\n코드: {code}");
        return ExitCode::FAILURE;
    }
    let Some(username) = text("username") else {
        eprintln!("docent telegram pair: 봇이 아직 준비되지 않았어요: {}\n코드: {code}", text("lastError").unwrap_or_else(|| "잠시 뒤 다시 실행해 주세요".to_string()));
        return ExitCode::FAILURE;
    };
    if bot.as_ref().is_some_and(|bot| bot.get("paired").truthy()) {
        println!("이미 연결돼 있어요. 다시 연결하면 새 계정으로 바뀌어요.");
    }
    println!("https://t.me/{username}?start={code}\n휴대폰 텔레그램에서 이 링크를 열고 시작을 누르세요. 10분 안에 쓰세요.");
    ExitCode::SUCCESS
}

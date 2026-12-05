//! macOS 앱 교체의 숨은 하위 명령(계획 §7, 본체는 `docent_server::app_update`).
//! `__app-update [--app-pid N]`: 행 3. 앱 메뉴가 번들 안 `docent` 로 부른다. 0 = 교체 시작(앱은 곧 스스로 끝나야 한다), 3 = 이미 최신, 1 = 실패(stderr), 2 = 인자 오류.
//! `__app-replace <계획 인자>`: 행 1·3 의 실행자. 서버나 `__app-update` 가 번들 밖 복사본으로 새 세션에서 띄운다.
use std::process::ExitCode;

use docent_core::i18n::t_with;
use docent_server::app_update::{self, Plan, RealOs, Tools};

use crate::cli::lang;

const CURRENT: &str = docent_core::VERSION;
const USAGE: &str = "usage: docent __app-update [--app-pid N]";

pub fn update(args: &[String]) -> ExitCode {
    let app_pid = match args {
        [] => None,
        [flag, pid] if flag == "--app-pid" => match pid.parse::<u32>() {
            Ok(pid) if app_update::valid_pid(pid) => Some(pid),
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        },
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let started = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| t_with(lang(), "cli.runtime_failed", &[("error", &e.to_string())]))
        .and_then(|runtime| runtime.block_on(app_update::start_app_only(env!("CARGO_PKG_VERSION"), app_pid, lang())).map_err(|e| e.message));
    match started {
        Ok(Some(version)) => {
            println!("docent: {}", t_with(lang(), "cli.app_update.started", &[("version", &version)]));
            ExitCode::SUCCESS
        }
        Ok(None) => {
            println!("docent: {}", t_with(lang(), "cli.app_update.latest", &[("version", CURRENT)]));
            ExitCode::from(3)
        }
        Err(message) => {
            eprintln!("docent __app-update: {message}");
            ExitCode::FAILURE
        }
    }
}

pub fn replace(args: &[String]) -> ExitCode {
    let plan = match Plan::from_args(args) {
        Ok(plan) => plan,
        Err(usage) => {
            eprintln!("{usage}");
            return ExitCode::from(2);
        }
    };
    match app_update::replace(&plan, &Tools::system(), &RealOs) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

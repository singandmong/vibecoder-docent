//! `docent uninstall [--purge]`(ADR 0089 7절). 서비스를 내리고(`service uninstall`) 설치 폴더의 `docent`, `docent-tui`, `docent-mobile` 을 지운다.
//! `~/.docent`(기록)는 남기고, `--purge` 일 때만 지운다. 비밀 저장소 항목(키체인 등)은 건드리지 않는다.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use docent_core::i18n::{t, t_with};
use docent_server::settings::{self, os_home, process_env};

use crate::cli::{lang, parse_options};
use crate::server_process::{port_from, server_at};
use crate::service;

/// 설치 폴더: `DOCENT_INSTALL_DIR`, Windows 는 `%LOCALAPPDATA%\Programs\docent`, 그 밖에는 `~/.local/bin`.
pub fn install_dir(home: &Path) -> PathBuf {
    if let Some(dir) = process_env("DOCENT_INSTALL_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    match process_env("LOCALAPPDATA").filter(|_| cfg!(windows)) {
        Some(local) => PathBuf::from(local).join("Programs").join("docent"),
        None => home.join(".local/bin"),
    }
}

/// 설치 폴더에서 지울 이름들. Windows 는 `docent.exe` 와 얇은 `.cmd` 둘이다.
fn names() -> [&'static str; 3] {
    if cfg!(windows) { ["docent.exe", "docent-tui.cmd", "docent-mobile.cmd"] } else { ["docent", "docent-tui", "docent-mobile"] }
}

/// 파일이나 심볼릭 링크를 지운다(링크가 가리키는 파일은 두고). 없으면 None.
fn remove_entry(path: &Path) -> Option<Result<String, String>> {
    fs::symlink_metadata(path).ok()?;
    let result = if cfg!(windows) && path.extension().is_some_and(|e| e == "exe") {
        // 실행 중인 docent.exe 는 자기 자신을 지울 수 없다. 이름을 바꿔 두면 종료 뒤 지울 수 있다.
        let old = path.with_extension("exe.old");
        let _ = fs::remove_file(&old);
        fs::rename(path, &old).map(|()| t_with(lang(), "cli.uninstall.renamed", &[("path", &path.display().to_string()), ("old", &old.display().to_string())]))
    } else {
        fs::remove_file(path).map(|()| t_with(lang(), "cli.uninstall.removed", &[("path", &path.display().to_string())]))
    };
    Some(result.map_err(|e| t_with(lang(), "cli.uninstall.remove_failed", &[("path", &path.display().to_string()), ("error", &e.to_string())])))
}

/// `--purge` 가 지울 폴더가 홈이나 루트가 아닌지.
fn purgeable(dir: &Path, home: &Path) -> bool {
    dir.parent().is_some() && dir != home && dir.is_absolute()
}

pub fn run(args: &[String]) -> ExitCode {
    let parsed = match parse_options("uninstall", t(lang(), "cli.uninstall.usage"), args, &[], &["--purge"]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let Some(home) = os_home(&process_env) else {
        eprintln!("docent uninstall: {}", t(lang(), "cli.no_home"));
        return ExitCode::FAILURE;
    };
    let mut failed = false;
    match service::label(&process_env).and_then(|label| service::uninstall(&*service::runner(), service::platform(), &home, &label)) {
        Ok(lines) => lines.iter().for_each(|line| println!("{line}")),
        Err(message) => {
            eprintln!("docent uninstall: {message}");
            failed = true;
        }
    }
    let dir = install_dir(&home);
    for name in names() {
        match remove_entry(&dir.join(name)) {
            Some(Ok(line)) => println!("{line}"),
            Some(Err(message)) => {
                eprintln!("docent uninstall: {message}");
                failed = true;
            }
            None => {}
        }
    }
    let docent_home = settings::docent_home(&process_env);
    match (parsed.has("--purge"), docent_home) {
        (true, Ok(dir)) if dir.exists() && purgeable(&dir, &home) => match fs::remove_dir_all(&dir) {
            Ok(()) => println!("{}", t_with(lang(), "cli.uninstall.removed", &[("path", &dir.display().to_string())])),
            Err(e) => {
                eprintln!("docent uninstall: {}", t_with(lang(), "cli.uninstall.remove_failed", &[("path", &dir.display().to_string()), ("error", &e.to_string())]));
                failed = true;
            }
        },
        (true, Ok(dir)) if dir.exists() => {
            eprintln!("docent uninstall: {}", t_with(lang(), "cli.uninstall.not_purgeable", &[("path", &dir.display().to_string())]));
            failed = true;
        }
        (false, Ok(dir)) => println!("{}", t_with(lang(), "cli.uninstall.kept", &[("path", &dir.display().to_string())])),
        _ => {}
    }
    if port_from(None, true).ok().and_then(server_at).is_some() {
        println!("{}", t(lang(), "cli.uninstall.server_left"));
    }
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

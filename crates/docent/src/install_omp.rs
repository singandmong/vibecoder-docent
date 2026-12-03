//! `docent install-omp [--project]`(`app/install-omp.mjs`, ADR 0002, 0044, 0057). 프론트매터 + 코어 프롬프트 → omp 서브에이전트 정의, `/docent` 확장 복사.
//! 어댑터 파일 셋(`adapters/omp/frontmatter.md`, `prompt/docent.md`, `adapters/omp/docent-command.ts`)은 실행 파일에 내장한다.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use docent_server::settings::{os_home, process_env};

use crate::cli::parse_options;

const FRONTMATTER: &[u8] = include_bytes!("../../../adapters/omp/frontmatter.md");
const PROMPT: &[u8] = include_bytes!("../../../prompt/docent.md");
const EXTENSION: &[u8] = include_bytes!("../../../adapters/omp/docent-command.ts");
const USAGE: &str = "usage: docent install-omp [--project]";

pub struct Installed {
    pub agent: PathBuf,
    pub extension: PathBuf,
}

/// `project` 면 `cwd` 의 `.omp/` 에, 아니면 `home` 의 `.omp/agent/` 에 설치한다.
pub fn install(project: bool, home: &Path, cwd: &Path) -> io::Result<Installed> {
    let (agents, extensions) = if project {
        (cwd.join(".omp/agents"), cwd.join(".omp/extensions"))
    } else {
        (home.join(".omp/agent/agents"), home.join(".omp/agent/extensions"))
    };
    fs::create_dir_all(&agents)?;
    fs::create_dir_all(&extensions)?;
    let agent = agents.join("vibecoder-docent.md");
    let extension = extensions.join("vibecoder-docent-command.ts");
    fs::write(&agent, [FRONTMATTER, PROMPT].concat())?;
    fs::write(&extension, EXTENSION)?;
    Ok(Installed { agent, extension })
}

/// 사용자 폴더(`~/.omp/agent/`)에 설치하고 0.x 와 같은 두 줄을 돌려준다.
pub fn install_user() -> Result<String, String> {
    let home = os_home(&process_env).ok_or("홈 폴더를 찾지 못했어요.")?;
    let done = install(false, &home, Path::new(".")).map_err(|e| format!("omp 연동을 설치하지 못했어요: {e}"))?;
    Ok(report(&done))
}

fn report(done: &Installed) -> String {
    format!("installed: {}\ninstalled: {} (/docent, 새 omp 세션부터 적용)", done.agent.display(), done.extension.display())
}

pub fn run(args: &[String]) -> ExitCode {
    let parsed = match parse_options("install-omp", USAGE, args, &[], &["--project"]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let result = if parsed.has("--project") {
        std::env::current_dir().and_then(|cwd| install(true, Path::new(""), &cwd)).map(|done| report(&done)).map_err(|e| format!("omp 연동을 설치하지 못했어요: {e}"))
    } else {
        install_user()
    };
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("docent install-omp: {message}");
            ExitCode::FAILURE
        }
    }
}

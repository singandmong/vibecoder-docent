//! `docent install-omp [--project]`(`app/install-omp.mjs`, ADR 0002, 0044, 0057, 0095). 프론트매터 + 설치 때 언어의 시스템 프롬프트 → omp 서브에이전트 정의, `/docent` 확장 복사.
//! 프론트매터와 확장은 실행 파일에 내장하고, 시스템 프롬프트는 `docent_core::i18n::docent_prompt`(코어 + 언어 파일)가 만든다.
//! 서버는 웹에서 언어를 바꿔도 `~/.omp` 를 고치지 않는다. 바뀐 언어는 이 명령을 다시 실행하면 따른다.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use docent_core::i18n::{self, Lang, docent_prompt, t, t_with};
use docent_server::settings::{docent_home, os_home, process_env};
use docent_server::store::Store;

use crate::cli::{lang, parse_options};

const FRONTMATTER: &[u8] = include_bytes!("../../../adapters/omp/frontmatter.md");
const EXTENSION: &[u8] = include_bytes!("../../../adapters/omp/docent-command.ts");
const USAGE: &str = "usage: docent install-omp [--project]";

pub struct Installed {
    pub agent: PathBuf,
    pub extension: PathBuf,
}

/// 처음 언어 정하기(ADR 0095 1절)의 사용자 터미널 쪽. `DOCENT_HOME/config.json` 에 올바른 `language` 가 없으면 정해 써 넣는다(먼저 부른 쪽이 쓴다).
/// setup, service install, install-omp 가 부른다. 쓰기는 서버와 같은 `Store` 길(잠금, 원자적 교체, 0600)을 탄다.
pub fn ensure_language() -> Result<Lang, String> {
    let home = docent_home(&process_env)?;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    runtime.block_on(Store::new(home).ensure_language(i18n::os_language)).map_err(|e| t_with(lang(), "cli.install_omp.language_failed", &[("error", &e.message)]))
}

/// `project` 면 `cwd` 의 `.omp/` 에, 아니면 `home` 의 `.omp/agent/` 에 `lang` 프롬프트로 설치한다.
pub fn install(project: bool, home: &Path, cwd: &Path, lang: Lang) -> io::Result<Installed> {
    let (agents, extensions) = if project {
        (cwd.join(".omp/agents"), cwd.join(".omp/extensions"))
    } else {
        (home.join(".omp/agent/agents"), home.join(".omp/agent/extensions"))
    };
    fs::create_dir_all(&agents)?;
    fs::create_dir_all(&extensions)?;
    let agent = agents.join("vibecoder-docent.md");
    let extension = extensions.join("vibecoder-docent-command.ts");
    fs::write(&agent, [FRONTMATTER, docent_prompt(lang).as_bytes()].concat())?;
    fs::write(&extension, EXTENSION)?;
    Ok(Installed { agent, extension })
}

/// 사용자 폴더(`~/.omp/agent/`)에 설치하고 0.x 와 같은 두 줄을 돌려준다.
pub fn install_user() -> Result<String, String> {
    let lang = ensure_language()?;
    let home = os_home(&process_env).ok_or(t(lang, "cli.no_home"))?;
    let done = install(false, &home, Path::new("."), lang).map_err(|e| t_with(lang, "cli.install_omp.failed", &[("error", &e.to_string())]))?;
    Ok(report(&done))
}

fn report(done: &Installed) -> String {
    t_with(lang(), "cli.install_omp.done", &[("agent", &done.agent.display().to_string()), ("extension", &done.extension.display().to_string())])
}

pub fn run(args: &[String]) -> ExitCode {
    let parsed = match parse_options("install-omp", USAGE, args, &[], &["--project"]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let result = if parsed.has("--project") {
        ensure_language().and_then(|lang| {
            std::env::current_dir().and_then(|cwd| install(true, Path::new(""), &cwd, lang)).map(|done| report(&done)).map_err(|e| t_with(lang, "cli.install_omp.failed", &[("error", &e.to_string())]))
        })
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

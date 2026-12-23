//! 명령 없이 실행(`bin/docent.mjs` 끝부분), `--version`, 도움말, 하위 명령 공통 옵션 해석.
use std::process::{ExitCode, Stdio};
use std::sync::LazyLock;

use docent_core::i18n::{Lang, t, t_with};
use docent_server::tools;
use docent_server::settings::{docent_home, home_language, process_env};

use crate::server_process::{port_from, server_at};

/// CLI 출력 언어(ADR 0095 4절): config 언어, 없으면 처음 정하기 결과(여기서는 config 에 쓰지 않는다). 한 번 정하면 실행 동안 같다.
/// 단위 시험은 ko 로 고정한다(진짜 홈의 config 나 OS 언어를 읽지 않게).
static LANG: LazyLock<Lang> = LazyLock::new(|| if cfg!(test) { Lang::Ko } else { home_language(docent_home(&process_env).ok().as_deref()) });

pub fn lang() -> Lang {
    *LANG
}

/// `docent --version`. 계획 §7: 후보 빌드는 `1.0.0-rc.N`(Cargo 버전 전체), `/api/health.version` 은 늘 `X.Y.Z`(`docent_core::VERSION`).
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Debug)]
pub struct Parsed {
    /// 나온 차례대로. `--peer` 는 여러 번 올 수 있다.
    pub values: Vec<(String, String)>,
    pub flags: Vec<String>,
}

impl Parsed {
    /// 처음 나온 값.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    pub fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag)
    }
}

/// 0.x 의 하위 명령 옵션 검사. 모르는 옵션이나 값 없는 옵션은 `docent <명령>: ...` 와 usage 를 찍고 2.
pub fn parse_options(command: &str, usage: &str, args: &[String], values: &[&str], flags: &[&str]) -> Result<Parsed, ExitCode> {
    let fail = |problem: String| {
        eprintln!("docent {command}: {problem}\n{usage}");
        ExitCode::from(2)
    };
    let mut parsed = Parsed { values: vec![], flags: vec![] };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if flags.contains(&arg.as_str()) {
            parsed.flags.push(arg.clone());
        } else if values.contains(&arg.as_str()) {
            match args.get(i + 1).filter(|v| !v.is_empty() && !values.contains(&v.as_str())) {
                Some(value) => parsed.values.push((arg.clone(), value.clone())),
                None => return Err(fail(t(lang(), "cli.option_value").to_string())),
            }
            i += 1;
        } else {
            return Err(fail(t_with(lang(), "cli.option_unknown", &[("option", arg)])));
        }
        i += 1;
    }
    Ok(parsed)
}

/// omp 가 실행되는지(`omp --version`). 모델은 부르지 않는다. 다른 스레드를 만들지 않는 실행기를 잠깐 쓴다.
pub fn omp_missing() -> bool {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return true };
    runtime.block_on(async {
        let mut cmd = docent_server::models::omp_command(&["--version"]);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd.status().await.map_or(true, |status| !status.success())
    })
}

/// `docent [--no-open] [--port N] [--host H] [--peer 이름=URL ...]`: 서버를 앞에서 실행하고 브라우저를 연다. 0.x 는 모르는 옵션을 무시한다.
pub fn bare(args: &[String]) -> ExitCode {
    let flag = |name: &str| args.iter().position(|a| a == name).map(|i| args.get(i + 1).map_or("", String::as_str));
    // 0.x 는 이 경로에서 config.json 의 port 를 보지 않는다(서버에 DOCENT_PORT 로 넘긴다).
    let port = match port_from(flag("--port"), false) {
        Ok(port) => port,
        Err(message) => {
            eprintln!("docent: {message}");
            return ExitCode::from(2);
        }
    };
    let url = format!("http://127.0.0.1:{port}/");
    let open_browser = !args.iter().any(|a| a == "--no-open");
    let peers: Vec<&str> = args.iter().enumerate().filter(|(_, a)| *a == "--peer").filter_map(|(i, _)| args.get(i + 1).map(String::as_str)).filter(|p| !p.is_empty()).collect();
    let existing = std::env::var("DOCENT_PEERS").unwrap_or_default();
    let all_peers = std::iter::once(existing.as_str()).filter(|e| !e.is_empty()).chain(peers.iter().copied()).collect::<Vec<_>>().join(",");
    // SAFETY: 서버 런타임(스레드)은 아직 만들지 않았다. 환경변수는 이 뒤 서버 설정이 읽는다.
    unsafe {
        if let Some(host) = flag("--host").filter(|h| !h.is_empty()) {
            std::env::set_var("DOCENT_HOST", host);
        }
        if !peers.is_empty() {
            std::env::set_var("DOCENT_PEERS", all_peers);
        }
    }
    if server_at(port).is_some() {
        println!("docent: {}", t_with(lang(), "cli.already_running", &[("url", &url)]));
        if open_browser {
            docent_server::open_browser(&url);
        }
        return ExitCode::SUCCESS;
    }
    if tools::found().is_empty() && omp_missing() {
        // 세션과 저장된 문답은 도구 없이도 볼 수 있다. 앱이 띄운 서버가 여기서 끝나면 앱에는 이유 없는 오류만 남는다.
        eprintln!("docent: {}", t(lang(), "cli.no_tool"));
    }
    // SAFETY: 위와 같다(omp 확인용 실행기는 이미 버렸다).
    unsafe {
        std::env::set_var("DOCENT_PORT", port.to_string());
        std::env::set_var("DOCENT_ON_LISTEN", if open_browser { "open" } else { "" });
    }
    crate::serve()
}

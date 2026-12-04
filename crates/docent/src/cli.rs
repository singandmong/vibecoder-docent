//! 명령 없이 실행(`bin/docent.mjs` 끝부분), `--version`, 도움말, 하위 명령 공통 옵션 해석.
use std::process::{ExitCode, Stdio};

use crate::server_process::{port_from, server_at};

/// `docent --version`. 계획 §7: 후보 빌드는 `1.0.0-rc.N`, `/api/health.version` 은 늘 `X.Y.Z`.
/// 후보 접미사(`-rc.N`)는 CI 가 빌드할 때 `DOCENT_VERSION_SUFFIX` 로 준다. Cargo 버전은 접미사 없이 `X.Y.Z` 다.
pub fn version() -> String {
    format!("{}{}", env!("CARGO_PKG_VERSION"), option_env!("DOCENT_VERSION_SUFFIX").unwrap_or(""))
}

/// 슬라이스 C, D, E 가 자기 명령 줄을 덧붙인다. 아직 없는 명령은 적지 않는다.
pub const HELP: &str = "usage: docent [--no-open] [--port N] [--host <ip|tailscale>] [--peer 이름=URL ...]
       docent start [--port N] [--host ...] [--peer ...]   서버를 백그라운드로 켬. 기록은 ~/.docent/server.log
       docent stop [--port N]   백그라운드로 켠 서버를 끔
       docent open [--port N]   켜 둔 서버의 화면을 브라우저로 엶
       docent update [--check] [--port N]   GitHub 릴리스의 새 버전을 확인하고 설치. 켜 둔 서버는 새 파일로 다시 켜짐
       docent doctor [--json] [--probe] [--port N]   설치 상태 점검. --probe 는 모델을 한 번 불러 로그인까지 확인
       docent telegram pair [--port N]   텔레그램 도슨트 봇을 내 계정에 연결하는 링크를 만듦. 서버에 DOCENT_TELEGRAM_TOKEN 필요
       docent herdr [--split] [--session <id> | --session-file <경로>] [--cwd <폴더>] [--port N]   이 터미널 창에서 바로 도슨트 TUI 를 엶. --split 이면 Herdr 창 오른쪽에 띄움
       docent install-omp [--project]   omp 서브에이전트 정의와 /docent 명령 설치. 코어나 확장을 고친 뒤에도 다시 실행
       docent service install|uninstall|status   로그인할 때 서버가 켜지는 서비스(LaunchAgent, systemd 사용자 유닛, Windows 로그인 시작) 등록, 해제, 확인
       docent setup [--yes] [--service] [--open]   첫 설정: omp 확인, omp 연동 설치, 서비스 등록, 키 안내. --yes 는 묻지 않고 기본값(서비스와 브라우저는 옵션으로만)
       docent secret set <jev|telegram>   Jev 키나 텔레그램 토큰을 OS 비밀 저장소에 저장. 값은 숨김 입력이나 표준 입력으로만 받음
       docent uninstall [--purge]   서비스와 설치한 명령을 지움. --purge 는 ~/.docent(기록)도 지움
  --host tailscale     이 컴퓨터의 테일스케일 주소에도 열어 다른 컴퓨터의 docent 가 읽어 가게 한다
  --peer book=http://peer-host.example:4747   그 컴퓨터의 세션을 내 목록에 합친다
  ~/.docent/config.json  {\"host\":\"tailscale\",\"peers\":{\"book\":\"http://peer-host.example:4747\"}}
  TYPESAFE_API_KEY     (선택) Jev 판정 사용
  docent-tui [--url URL]  Ghostty, Kaku 등에서 터미널 화면으로 연결
  docent-mobile [--enable]  모바일 PWA용 Tailscale 사설 HTTPS 연결 확인";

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
                None => return Err(fail("옵션 뒤에 값이 필요해요.".to_string())),
            }
            i += 1;
        } else {
            return Err(fail(format!("알 수 없는 옵션이에요: {arg}")));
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
        println!("docent: 이미 켜져 있어요 → {url}");
        if open_browser {
            docent_server::open_browser(&url);
        }
        return ExitCode::SUCCESS;
    }
    if omp_missing() {
        eprintln!("docent: omp 를 찾을 수 없어요. 도슨트는 설치된 omp 로 답을 만들어요. https://omp.sh 에서 설치하고 로그인한 뒤 다시 실행하세요.");
        return ExitCode::FAILURE;
    }
    // SAFETY: 위와 같다(omp 확인용 실행기는 이미 버렸다).
    unsafe {
        std::env::set_var("DOCENT_PORT", port.to_string());
        std::env::set_var("DOCENT_ON_LISTEN", if open_browser { "open" } else { "" });
    }
    crate::serve()
}

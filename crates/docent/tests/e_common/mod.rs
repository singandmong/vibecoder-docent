//! 슬라이스 E 시험 공통: 임시 HOME, 가짜 서비스 실행기(실제 launchctl/systemctl 은 절대 부르지 않는다), 가짜 도슨트 서버.
//! 이 폴더의 시험은 실제 `~/Library/LaunchAgents`, `~/.config/systemd`, `~/.local/bin`, `~/.omp` 에 쓰지 않는다. HOME 과 설치 폴더는 모두 임시 폴더다.
#![allow(dead_code)]
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// 가짜 omp: `omp --version` 이 성공하면 된다. Windows 에는 `true` 가 없어 docent 자신(`--version` 이 0 으로 끝난다)을 쓴다.
pub fn omp_stub() -> &'static str {
    if cfg!(windows) { env!("CARGO_BIN_EXE_docent") } else { "true" }
}

/// `env_clear` 뒤에 쓴다. Windows 는 SystemRoot 가 없으면 소켓 초기화가 실패해(WSAEPROVIDERFAILEDINIT) 서버에 연결하지 못한다.
pub fn keep_system_env(cmd: &mut Command) {
    for key in ["SystemRoot", "windir"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
}

pub struct Sandbox {
    pub dir: tempfile::TempDir,
}

impl Sandbox {
    pub fn new() -> Self {
        Sandbox { dir: tempfile::tempdir().unwrap() }
    }

    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// 가짜 실행기의 기록 파일. 명령이 하나도 안 불렸으면 없다.
    pub fn runner_log(&self) -> PathBuf {
        self.dir.path().join("runner.log")
    }

    pub fn bin_dir(&self) -> PathBuf {
        self.dir.path().join("bin")
    }

    pub fn runner_calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.runner_log()).unwrap_or_default().lines().map(String::from).collect()
    }

    /// `docent` 실행. 환경은 모두 비우고 임시 HOME(Windows 는 USERPROFILE 도), 가짜 실행기, 가짜 플랫폼만 준다.
    pub fn docent(&self, platform: &str, port: u16, args: &[&str]) -> Command {
        assert!(cfg!(debug_assertions), "이 시험은 디버그 빌드에서만 돌아요: 릴리스 빌드는 가짜 실행기와 저장소를 무시하고 실제 launchctl, 키체인, 레지스트리를 건드려요");
        std::fs::create_dir_all(self.home()).unwrap();
        // 출력 언어를 ko 로 정해 둔다(시험이 OS 언어를 읽지 않게). 시험이 언어나 기록을 먼저 두었으면 그대로.
        let state = self.home().join(".docent");
        if !state.join("config.json").exists() && !state.join("learning.json").exists() {
            std::fs::create_dir_all(&state).unwrap();
            std::fs::write(state.join("config.json"), r#"{"language":"ko"}"#).unwrap();
        }
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_docent"));
        cmd.args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.home())
            .env("USERPROFILE", self.home())
            .env("DOCENT_HOME", self.home().join(".docent"))
            .env("DOCENT_NO_KEYRING", "1")
            .env("DOCENT_PORT", port.to_string())
            .env("DOCENT_INSTALL_DIR", self.bin_dir())
            .env("OMP_BIN", omp_stub())
            .env("CLAUDE_BIN", "")
            .env("CODEX_BIN", "")
            .env("DOCENT_FIND_AGENTS", "")
            .env("DOCENT_TEST_SERVICE_FAKE", self.runner_log())
            .env("DOCENT_TEST_PLATFORM", platform)
            .current_dir(self.dir.path());
        keep_system_env(&mut cmd);
        cmd
    }

    pub fn run(&self, platform: &str, port: u16, args: &[&str]) -> Output {
        self.docent(platform, port, args).output().unwrap()
    }

    /// 임시 폴더 안 `<name>.app/Contents/MacOS/docent`(시험 대상 바이너리의 링크 또는 복사본). 정규화한 경로를 돌려준다.
    pub fn bundle_exe(&self, name: &str) -> PathBuf {
        let exe = self.dir.path().join(format!("{name}.app/Contents/MacOS/docent"));
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let src = env!("CARGO_BIN_EXE_docent");
        if std::fs::hard_link(src, &exe).is_err() {
            std::fs::copy(src, &exe).unwrap();
        }
        std::fs::canonicalize(exe).unwrap()
    }

    /// `docent` 와 같은 환경으로 다른 실행 파일(`bundle_exe` 의 결과 등)을 실행한다.
    pub fn docent_at(&self, exe: &Path, platform: &str, port: u16, args: &[&str]) -> Command {
        let base = self.docent(platform, port, args);
        let mut cmd = Command::new(exe);
        cmd.args(args).env_clear().current_dir(self.dir.path());
        for (key, value) in base.get_envs() {
            if let Some(value) = value {
                cmd.env(key, value);
            }
        }
        cmd
    }
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// 시험 서버 포트. 20000~29999(커널 임시 포트 범위 밖: macOS·Windows 49152, Linux 32768 이상)에서 이 프로세스가 차례로 고른다.
/// bind 성공은 그 포트에 아무도 안 듣는다는 뜻이 아니다(다른 주소에서 듣는 프로세스). `refuse` 와 같은 연결 확인으로 고른다.
pub fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let offset = std::process::id() % 100 * 100;
    for _ in 0..10000 {
        let port = 20000 + ((offset + NEXT.fetch_add(1, Ordering::Relaxed)) % 10000) as u16;
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        // bind 한 리스너를 이 줄에서 닫은 뒤 연결해 본다(살아 있으면 자기에게 붙는다).
        let bound = TcpListener::bind(addr).is_ok();
        if bound && std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(200)).is_err() {
            return port;
        }
    }
    panic!("빈 포트를 찾지 못했어요");
}

pub fn plist_path(home: &Path, label: &str) -> PathBuf {
    home.join("Library/LaunchAgents").join(format!("{label}.plist"))
}

/// `/api/health` 에 `pid` 를 답하는 가짜 도슨트 서버. `gone_after` 기록에 그 글이 생기면 연결을 바로 닫는다(서버가 내려간 것처럼).
pub fn fake_server(pid: u32, gone_after: Option<(PathBuf, &'static str)>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0u8; 2048]);
            let gone = gone_after.as_ref().is_some_and(|(log, needle)| std::fs::read_to_string(log).unwrap_or_default().contains(needle));
            if !gone {
                let body = format!(r#"{{"app":"vibecoder-docent","version":"1.0.0","pid":{pid}}}"#);
                let _ = stream.write_all(format!("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{body}").as_bytes());
            }
        }
    });
    port
}

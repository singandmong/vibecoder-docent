//! `docent secret set <jev|telegram>`(계획 §6, ADR 0089 5절). 값은 숨김 입력이나 표준 입력으로만 받고 인자(argv)로는 받지 않으며, 화면과 오류에 다시 쓰지 않는다.
//! 서버가 읽는 저장소와 같은 실행 파일(`docent`)이 저장한다. macOS 키체인은 자기 실행 파일이 만든 항목만 묻지 않고 읽기 때문이다(`docs/rust-spike-tauri.md`).
//! 시험 도우미(디버그 빌드에서만): `DOCENT_TEST_SECRET_FILE=<파일>` 이면 OS 저장소 대신 그 파일(`이름=값` 줄)에 쓴다.
use std::io::{self, IsTerminal, Read};
use std::process::ExitCode;

use docent_core::i18n::{t, t_with};
use docent_server::secret::{self, Keyring, SecretStore};
use docent_server::settings::process_env;

use crate::cli::lang;

/// `jev`, `telegram` 이나 환경변수 이름. 다른 글은 값일 수 있어서 오류에 되돌려 쓰지 않는다.
fn secret_name(arg: &str) -> Option<&'static str> {
    match arg {
        "jev" | secret::JEV_KEY => Some(secret::JEV_KEY),
        "telegram" | secret::TELEGRAM_TOKEN => Some(secret::TELEGRAM_TOKEN),
        _ => None,
    }
}

fn label(name: &str) -> &'static str {
    t(lang(), if name == secret::JEV_KEY { "cli.secret.jev_key" } else { "cli.secret.telegram_token" })
}

/// 숨김 입력 중에 처음 읽어 둔 터미널 설정. 시그널 처리기가 읽는다.
#[cfg(unix)]
static SAVED: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();

#[cfg(unix)]
const HIDDEN_SIGNALS: [libc::c_int; 4] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT];

/// 숨김 입력 중 시그널(Ctrl+C 등)을 받으면 에코를 되돌린 뒤 원래 동작(종료)으로 넘긴다.
#[cfg(unix)]
extern "C" fn restore_and_die(sig: libc::c_int) {
    // SAFETY: tcsetattr, signal, raise 는 async-signal-safe 이고 SAVED 는 한 번 쓰이고 읽기만 한다.
    unsafe {
        if let Some(old) = SAVED.get() {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, old);
        }
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

#[cfg(unix)]
fn read_hidden(prompt: &str) -> io::Result<String> {
    let fd = libc::STDIN_FILENO;
    // SAFETY: termios 는 0 으로 채운 뒤 tcgetattr 가 채우는 C 구조체다.
    let mut old: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: fd 는 표준 입력, old 는 위에서 만든 값이다.
    if unsafe { libc::tcgetattr(fd, &mut old) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let _ = SAVED.set(old);
    // 에코를 끄기 전에 처리기를 건다. 그래야 끄고 난 뒤 어느 순간에 시그널이 와도 되돌린다.
    for sig in HIDDEN_SIGNALS {
        // SAFETY: 처리기는 extern "C" fn(c_int) 이다.
        unsafe { libc::signal(sig, restore_and_die as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
    let mut quiet = old;
    quiet.c_lflag &= !libc::ECHO;
    // SAFETY: 위와 같다.
    let set = unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &quiet) };
    let failure = (set != 0).then(io::Error::last_os_error);
    let read = match failure {
        Some(error) => Err(error),
        None => {
            eprint!("{prompt}");
            let mut line = String::new();
            io::stdin().read_line(&mut line).map(|_| line)
        }
    };
    // SAFETY: 처음 읽어 둔 설정으로 되돌린다. 읽기가 실패해도 반드시 되돌린다.
    unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &old) };
    for sig in HIDDEN_SIGNALS {
        // SAFETY: 기본 동작으로 되돌린다.
        unsafe { libc::signal(sig, libc::SIG_DFL) };
    }
    eprintln!();
    read
}

#[cfg(not(unix))]
fn read_hidden(_prompt: &str) -> io::Result<String> {
    // ponytail: Windows 콘솔 숨김 입력은 P6 윈도 시험 때 붙인다. 그때까지는 표준 입력으로 넘긴다.
    Err(io::Error::other(t(lang(), "cli.secret.no_hidden_input")))
}

#[cfg(debug_assertions)]
struct FileStore(std::path::PathBuf);

#[cfg(debug_assertions)]
impl SecretStore for FileStore {
    fn read(&self, name: &str) -> Result<Option<String>, String> {
        let text = std::fs::read_to_string(&self.0).unwrap_or_default();
        Ok(text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('=')).map(String::from))
    }

    fn store(&self, name: &str, value: &str) -> Result<(), String> {
        let text = std::fs::read_to_string(&self.0).unwrap_or_default();
        let mut lines: Vec<String> = text.lines().filter(|line| !line.starts_with(&format!("{name}="))).map(String::from).collect();
        lines.push(format!("{name}={value}"));
        std::fs::write(&self.0, lines.join("\n") + "\n").map_err(|e| e.kind().to_string())
    }
}

fn store() -> Box<dyn SecretStore> {
    #[cfg(debug_assertions)]
    if let Some(file) = process_env("DOCENT_TEST_SECRET_FILE") {
        return Box::new(FileStore(file.into()));
    }
    Box::new(Keyring)
}

/// 값 하나를 받는다. 터미널이면 숨김 입력, 아니면 표준 입력 전체.
fn read_value(name: &str) -> Result<String, String> {
    let raw = if io::stdin().is_terminal() {
        read_hidden(&t_with(lang(), "cli.secret.prompt", &[("label", label(name))]))
    } else {
        let mut text = String::new();
        io::stdin().read_to_string(&mut text).map(|_| text)
    }
    .map_err(|e| t_with(lang(), "cli.secret.read_failed", &[("error", &e.to_string())]))?;
    let value = raw.trim().to_string();
    if value.is_empty() {
        return Err(t(lang(), "cli.secret.empty").to_string());
    }
    if value.contains(['\r', '\n']) {
        return Err(t(lang(), "cli.secret.one_line").to_string());
    }
    Ok(value)
}

pub fn run(args: &[String]) -> ExitCode {
    let usage_error = |problem: &str| {
        eprintln!("docent secret: {}\n{}", t(lang(), problem), t(lang(), "cli.secret.usage"));
        ExitCode::from(2)
    };
    match args.first().map(String::as_str) {
        Some("set") => {}
        // 값이 하위 명령 자리에 붙여 넣어졌을 수 있다. 되돌려 쓰지 않는다.
        Some(_) => return usage_error("cli.secret.unknown_subcommand"),
        None => return usage_error("cli.subcommand_needed"),
    }
    // 값이 인자로 오면 셸 기록과 프로세스 목록에 남는다. 값이 오류에 되돌려 쓰이지 않게 인자는 이름만 따로 본다.
    if args.len() > 2 {
        return usage_error("cli.secret.value_in_args");
    }
    let Some(arg) = args.get(1) else { return usage_error("cli.secret.name_needed") };
    let Some(name) = secret_name(arg) else { return usage_error("cli.secret.unknown_name") };
    if !secret::store_allowed(&process_env) {
        eprintln!("docent secret: {}", t_with(lang(), "cli.secret.store_off", &[("name", name)]));
        return ExitCode::FAILURE;
    }
    let value = match read_value(name) {
        Ok(value) => value,
        Err(message) => {
            eprintln!("docent secret: {message}");
            return ExitCode::FAILURE;
        }
    };
    match store().store(name, &value) {
        Ok(()) => {
            println!("docent: {}", t_with(lang(), "cli.secret.saved", &[("label", label(name))]));
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("docent secret: {}", t_with(lang(), "cli.secret.save_failed", &[("reason", &reason)]));
            ExitCode::FAILURE
        }
    }
}

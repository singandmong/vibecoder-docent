//! `docent mobile [--port N] [--enable]` 와 별칭 `docent-mobile` (0.x `bin/docent-mobile.mjs`, 계약 5).
//! 켜져 있는 도슨트 서버를 Tailscale 사설 HTTPS(Serve)로 휴대폰에 잇는 연결 상태를 확인하고, `--enable` 이면 켠다.
//! 공개 Funnel 은 쓰지 않고, 같은 주소를 이미 쓰는 서비스가 있으면 덮어쓰지 않는다. 서버를 켜거나 끄지 않는다.
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use docent_core::i18n::{t, t_with};
use docent_core::js::{JsValue, parse, to_js_string};

use crate::cli::lang;
use crate::server_process::{get_json, port_from};
use docent_tui::text::terminal_safe_text;

/// tailscale 명령 한 번에 주는 시간.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);
/// 명령 출력이 이보다 크면 읽지 않는다(0.x 의 `maxBuffer`).
const MAX_OUTPUT: usize = 1024 * 1024;

fn usage() -> &'static str {
    t(lang(), "cli.mobile.usage")
}

fn fail(message: &str) -> ExitCode {
    eprintln!("docent-mobile: {message}");
    ExitCode::FAILURE
}

fn text(value: &JsValue) -> String {
    if value.is_nullish() { String::new() } else { to_js_string(value).to_utf8_lossy() }
}

/// tailscale 명령 하나를 실행하고 stdout 을 받는다. 없으면 ENOENT 문구, 20초를 넘기면 죽인다.
/// 출력은 도는 동안 따로 읽는다(파이프 버퍼보다 큰 출력을 쓰는 동안 자식이 막히지 않게). `MAX_OUTPUT` 너머는 버린다.
fn tailscale(bin: &str, args: &[&str]) -> Result<String, String> {
    use std::io::Read as _;
    let mut child = match Command::new(bin).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(t(lang(), "cli.mobile.no_tailscale").to_string()),
        Err(error) => return Err(error.to_string()),
    };
    let reader = child.stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = (&mut out).take(MAX_OUTPUT as u64).read_to_end(&mut bytes);
            let _ = std::io::copy(&mut out, &mut std::io::sink());
            bytes
        })
    });
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.and_then(|reader| reader.join().ok()).unwrap_or_default();
                let out = String::from_utf8_lossy(&bytes).into_owned();
                return if status.success() { Ok(out) } else { Err(t_with(lang(), "cli.mobile.failed", &[("command", &args[..args.len().min(2)].join(" ")), ("code", &status.code().map_or_else(|| t(lang(), "cli.none").to_string(), |c| c.to_string()))])) };
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                // 손자가 파이프를 쥐고 있을 수 있어 읽기 스레드는 기다리지 않는다.
                return Err(t_with(lang(), "cli.mobile.timeout", &[("command", &args[..args.len().min(2)].join(" ")), ("seconds", &COMMAND_TIMEOUT.as_secs().to_string())]));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn tailscale_json(bin: &Path, args: &[&str]) -> Result<JsValue, String> {
    let out = tailscale(&bin.to_string_lossy(), args)?;
    parse(&out).map_err(|_| t_with(lang(), "cli.mobile.unreadable", &[("command", &args[..args.len().min(2)].join(" "))]))
}

/// `serve status --json` 의 이 주소 항목이 `target` 을 가리키는가.
fn serves(config: &JsValue, authority: &str, target: &str) -> bool {
    let proxy = text(config.get("Web").get(authority).get("Handlers").get("/").get("Proxy"));
    proxy.trim_end_matches('/') == target
}

fn funnel_on(config: &JsValue) -> bool {
    config.get("AllowFunnel").as_object().is_some_and(|funnel| funnel.iter().any(|(_, value)| value.truthy()))
}

pub fn run(args: &[String]) -> ExitCode {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", usage());
        return ExitCode::SUCCESS;
    }
    let (mut port_flag, mut enable) = (None, false);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" => {
                port_flag = Some(args.get(i + 1).cloned().unwrap_or_default());
                i += 1;
            }
            "--enable" => enable = true,
            other => return fail(&format!("{}\n{}", t_with(lang(), "cli.mobile.unknown_option", &[("option", &terminal_safe_text(other))]), usage())),
        }
        i += 1;
    }
    let port = match port_from(port_flag.as_deref(), true) {
        Ok(port) => port,
        Err(message) => return fail(&message),
    };
    let target = format!("http://127.0.0.1:{port}");
    let healthy = get_json(port, "/api/health", Duration::from_secs(3)).is_some_and(|health| text(health.get("app")) == "vibecoder-docent");
    if !healthy {
        return fail(&t_with(lang(), "cli.mobile.not_running", &[("port", &port.to_string())]));
    }
    let bin = std::env::var("TAILSCALE_BIN").ok().filter(|bin| !bin.is_empty()).unwrap_or_else(|| "tailscale".to_string());
    let bin = Path::new(&bin);
    let status = match tailscale_json(bin, &["status", "--json"]) {
        Ok(status) => status,
        Err(message) => return fail(&message),
    };
    let dns = text(status.get("Self").get("DNSName")).trim_end_matches('.').to_string();
    if text(status.get("BackendState")) != "Running" || dns.is_empty() {
        return fail(t(lang(), "cli.mobile.login"));
    }
    let authority = format!("{dns}:443");
    let config = match tailscale_json(bin, &["serve", "status", "--json"]) {
        Ok(config) => config,
        Err(message) => return fail(&message),
    };
    if funnel_on(&config) {
        return fail(t(lang(), "cli.mobile.funnel"));
    }
    let handler = config.get("Web").get(&authority).get("Handlers").get("/");
    let matches = serves(&config, &authority, &target);
    if handler.truthy() && !matches {
        return fail(t(lang(), "cli.mobile.busy"));
    }
    if !matches && config.get("TCP").as_object().is_some_and(|tcp| tcp.get("443").is_some()) {
        return fail(t(lang(), "cli.mobile.busy_port"));
    }
    if !matches && enable {
        if let Err(message) = tailscale(&bin.to_string_lossy(), &["serve", "--bg", "--https=443", &target]) {
            return fail(&message);
        }
        let verified = match tailscale_json(bin, &["serve", "status", "--json"]) {
            Ok(verified) => verified,
            Err(message) => return fail(&message),
        };
        if !serves(&verified, &authority, &target) || funnel_on(&verified) {
            return fail(t(lang(), "cli.mobile.unverified"));
        }
        println!("{}", t(lang(), "cli.mobile.enabled"));
    } else if !matches {
        println!("{}", t_with(lang(), "cli.mobile.off", &[("port", &port.to_string())]));
        return ExitCode::SUCCESS;
    }
    println!("{}", t_with(lang(), "cli.mobile.address", &[("dns", &dns)]));
    ExitCode::SUCCESS
}

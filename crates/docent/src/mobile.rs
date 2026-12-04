//! `docent mobile [--port N] [--enable]` 와 별칭 `docent-mobile` (0.x `bin/docent-mobile.mjs`, 계약 5).
//! 켜져 있는 도슨트 서버를 Tailscale 사설 HTTPS(Serve)로 휴대폰에 잇는 연결 상태를 확인하고, `--enable` 이면 켠다.
//! 공개 Funnel 은 쓰지 않고, 같은 주소를 이미 쓰는 서비스가 있으면 덮어쓰지 않는다. 서버를 켜거나 끄지 않는다.
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use docent_core::js::{JsValue, parse, to_js_string};

use crate::server_process::{get_json, port_from};
use docent_tui::text::terminal_safe_text;

const USAGE: &str = "사용법: docent-mobile [--port 4747] [--enable]
기본은 연결 상태만 확인해요. --enable은 Tailscale Serve의 HTTPS 공유를 켜요.
휴대폰에도 같은 사설망의 Tailscale이 필요해요. 공개 Funnel은 사용하지 않아요.";
/// tailscale 명령 한 번에 주는 시간.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);
/// 명령 출력이 이보다 크면 읽지 않는다(0.x 의 `maxBuffer`).
const MAX_OUTPUT: usize = 1024 * 1024;
const NOT_RUNNING: &str = "먼저 docent --no-open --port {port} 명령으로 도슨트를 켜세요.";
const LOGIN: &str = "Tailscale에 로그인하고 MagicDNS를 켠 뒤 다시 실행하세요.";
const FUNNEL: &str = "공개 Funnel이 켜져 있어요. 공개 노출을 먼저 해제해야 도슨트를 공유할 수 있어요.";
const BUSY: &str = "이 HTTPS 주소는 다른 서비스가 사용 중이에요. 기존 설정을 덮어쓰지 않았어요.";
const BUSY_PORT: &str = "443 포트에 기존 공유 설정이 있어요. 기존 설정을 덮어쓰지 않았어요.";
const NO_TAILSCALE: &str = "Tailscale 명령을 찾지 못했어요. Tailscale CLI를 설치하거나 TAILSCALE_BIN을 지정하세요.";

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
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(NO_TAILSCALE.to_string()),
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
                return if status.success() { Ok(out) } else { Err(format!("tailscale {} 실패: 종료 코드 {}", args[..args.len().min(2)].join(" "), status.code().map_or_else(|| "없음".to_string(), |c| c.to_string()))) };
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                // 손자가 파이프를 쥐고 있을 수 있어 읽기 스레드는 기다리지 않는다.
                return Err(format!("tailscale {} 가 {}초 안에 끝나지 않았어요.", args[..args.len().min(2)].join(" "), COMMAND_TIMEOUT.as_secs()));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn tailscale_json(bin: &Path, args: &[&str]) -> Result<JsValue, String> {
    let out = tailscale(&bin.to_string_lossy(), args)?;
    parse(&out).map_err(|_| format!("tailscale {} 출력을 읽지 못했어요.", args[..args.len().min(2)].join(" ")))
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
        println!("{USAGE}");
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
            other => return fail(&format!("알 수 없는 옵션: {}\n{USAGE}", terminal_safe_text(other))),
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
        return fail(&NOT_RUNNING.replace("{port}", &port.to_string()));
    }
    let bin = std::env::var("TAILSCALE_BIN").ok().filter(|bin| !bin.is_empty()).unwrap_or_else(|| "tailscale".to_string());
    let bin = Path::new(&bin);
    let status = match tailscale_json(bin, &["status", "--json"]) {
        Ok(status) => status,
        Err(message) => return fail(&message),
    };
    let dns = text(status.get("Self").get("DNSName")).trim_end_matches('.').to_string();
    if text(status.get("BackendState")) != "Running" || dns.is_empty() {
        return fail(LOGIN);
    }
    let authority = format!("{dns}:443");
    let config = match tailscale_json(bin, &["serve", "status", "--json"]) {
        Ok(config) => config,
        Err(message) => return fail(&message),
    };
    if funnel_on(&config) {
        return fail(FUNNEL);
    }
    let handler = config.get("Web").get(&authority).get("Handlers").get("/");
    let matches = serves(&config, &authority, &target);
    if handler.truthy() && !matches {
        return fail(BUSY);
    }
    if !matches && config.get("TCP").as_object().is_some_and(|tcp| tcp.get("443").is_some()) {
        return fail(BUSY_PORT);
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
            return fail("사설 HTTPS 공유 설정을 확인하지 못했어요. tailscale serve status로 확인하세요.");
        }
        println!("Tailscale 사설 HTTPS 공유를 켰어요.");
    } else if !matches {
        println!("HTTPS 공유가 아직 꺼져 있어요. 켜려면 docent-mobile --port {port} --enable을 실행하세요.");
        return ExitCode::SUCCESS;
    }
    println!("휴대폰에서 열 주소: https://{dns}/\nSafari 공유 메뉴 또는 Chrome 메뉴에서 홈 화면에 추가하세요.\n컴퓨터와 도슨트가 켜져 있어야 해요. 공유를 끄려면 tailscale serve --https=443 off를 실행하세요.");
    ExitCode::SUCCESS
}

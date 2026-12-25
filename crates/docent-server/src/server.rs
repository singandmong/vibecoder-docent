//! 듣기, 준비 줄, 종료(`app/server.mjs:660-693`). 주소마다 리스너는 `share.rs` 가 연다.
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use docent_core::i18n::t_with;
use docent_core::js::JsValue;
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::http::ConnFd;
use crate::secret::{self, SecretStore};
use crate::settings::{self, Env, Settings};
use crate::share::Share;
use crate::store::Store;
use crate::{App, routes};

/// 브라우저 열기. Windows 의 start 는 명령이 아니라 cmd 의 내장 명령이므로 cmd 로 부른다.
pub fn open_browser(url: &str) {
    let (program, args): (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else if cfg!(windows) {
        ("cmd", vec!["/c", "start", "", url])
    } else {
        ("xdg-open", vec![url])
    };
    if let Ok(mut child) = std::process::Command::new(program).args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// 라우트 표를 가진 axum 라우터. `serve` 와 통합 시험이 같은 것을 쓴다.
pub fn router(app: Arc<App>) -> Router {
    Router::new().fallback(routes::handle).with_state(app)
}

/// 연결을 받아 라우터로 처리한다. 상대가 보낸 뒤 바로 닫아도(쓰기 쪽만 닫아도) 요청을 끝까지 처리하도록 `half_close` 를 켠다.
/// 그렇지 않으면 hyper 가 EOF 를 보고 처리기 future 를 시작도 하기 전에 버린다(0.x 는 요청이 도착하면 처리기를 부른다).
pub async fn accept_loop(listener: TcpListener, router: Router) {
    accept_until(listener, router, None).await
}

/// `accept_loop` 에 더해, `closed` 의 보내는 쪽이 버려지면 이 리스너로 열린 연결을 모두 닫는다(`closeAllConnections`).
pub(crate) async fn accept_until(listener: TcpListener, router: Router, closed: Option<watch::Receiver<()>>) {
    loop {
        let (stream, remote) = match listener.accept().await {
            Ok(accepted) => accepted,
            // 파일 서술자 부족 같은 일시적 오류는 잠깐 쉬고 계속 받는다.
            Err(_) => {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                continue;
            }
        };
        let router = router.clone();
        // `half_close` 때문에 hyper 는 응답 중에 상대가 닫은 것을 보지 않는다. SSE 가 끊김을 알아채도록 연결 소켓 번호를 넘긴다.
        #[cfg(unix)]
        let conn = ConnFd(Some(std::os::fd::AsRawFd::as_raw_fd(&stream)));
        #[cfg(not(unix))]
        let conn = ConnFd(None);
        let mut closed = closed.clone();
        tokio::spawn(async move {
            let service = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                let mut router = router.clone();
                async move {
                    let mut req = req.map(axum::body::Body::new);
                    req.extensions_mut().insert(axum::extract::ConnectInfo(remote));
                    req.extensions_mut().insert(conn);
                    tower::Service::call(&mut router, req).await
                }
            });
            let conn = hyper::server::conn::http1::Builder::new().half_close(true).serve_connection(hyper_util::rt::TokioIo::new(stream), service);
            match closed.as_mut() {
                Some(closed) => {
                    tokio::select! { _ = conn => {}, _ = closed.changed() => {} }
                }
                None => {
                    let _ = conn.await;
                }
            }
        });
    }
}

/// 기록 폴더나 `config.json` 이 있는데 읽을 수 없으면(macOS 개인정보 보호 거부 등) 빈 상태로 시작해 덮어쓰지 않도록 막는다. 없는 것은 처음 실행이라 괜찮다.
/// Windows 의 잠깐 잠금(`store::locked`)은 짧게 다시 시도한다.
fn check_home_readable(home: &std::path::Path) -> std::io::Result<()> {
    let not_missing = |r: std::io::Result<()>| match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    not_missing(std::fs::read_dir(home).map(drop))?;
    let mut attempt = 0u64;
    loop {
        match std::fs::read(home.join("config.json")) {
            Err(e) if attempt < 20 && crate::store::locked(&e) => {
                std::thread::sleep(std::time::Duration::from_millis(10 + attempt * 10));
                attempt += 1;
            }
            other => return not_missing(other.map(drop)),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::check_home_readable;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn unreadable_config_refuses_and_missing_is_fine() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(check_home_readable(&dir.path().join("none")).is_ok());
        assert!(check_home_readable(dir.path()).is_ok());
        let cfg = dir.path().join("config.json");
        std::fs::write(&cfg, "{}").unwrap();
        std::fs::set_permissions(&cfg, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert!(check_home_readable(dir.path()).is_err());
        std::fs::set_permissions(&cfg, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

/// 이 컴퓨터에서 뜬 서버. 시험과 `docent serve` 가 쓴다. 신호를 받으면 0.x 와 같은 차례로 정리하고 끝낸다.
pub async fn serve() -> ExitCode {
    let env = settings::process_env;
    let home = match settings::docent_home(&env) {
        Ok(home) => home,
        Err(message) => {
            eprintln!("docent: {message}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = check_home_readable(&home) {
        eprintln!("docent: 도슨트 기록 폴더({})를 읽을 수 없어 시작하지 않아요 ({e}). macOS 라면 시스템 설정 > 개인정보 보호 및 보안 에서 docent 의 접근을 허용하세요.", home.display());
        return ExitCode::FAILURE;
    }
    let store = Store::new(home.clone());
    // 처음 언어 정하기의 서버 쪽(ADR 0095 1절). 서비스로 뜬 서버는 고정한 LANG 을 믿지 않는다: macOS 는 사용자 기본 설정(AppleLanguages), 다른 OS 는 en.
    let os_language = || if crate::update::supervised() && !cfg!(target_os = "macos") { Some("en".to_string()) } else { docent_core::i18n::os_language() };
    if let Err(e) = store.ensure_language(os_language).await {
        eprintln!("docent: 언어 설정을 저장하지 못했어요 ({}). 이번에는 한국어로 시작해요.", e.message);
    }
    let settings = match Settings::resolve(&env, home, store.config().await) {
        Ok(settings) => settings,
        Err(message) => {
            eprintln!("docent: {message}");
            return ExitCode::FAILURE;
        }
    };
    // 로그와 잠금 파일까지 다른 계정이 보지 못하게 우리 폴더를 닫는다. 사용자가 따로 정한 폴더의 권한은 건드리지 않는다.
    #[cfg(unix)]
    if let Some(home) = std::env::home_dir().map(|home| home.join(".docent")).filter(|dir| dir.is_dir()) {
        let _ = std::fs::set_permissions(home, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    }
    // 프롬프트와 omp 격리 설정은 시작할 때 임시 폴더에 쓴다(계획 §2).
    let tmp = match crate::tools::private_dir() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("docent: 임시 폴더를 만들지 못했어요 ({e})");
            return ExitCode::FAILURE;
        }
    };
    crate::tools::enable(tmp.path());
    crate::usage::open(&settings.docent_home);
    let app = match App::new(settings, store, docent_core::VERSION, tmp.path()) {
        Ok(app) => Arc::new(app),
        Err(e) => {
            eprintln!("docent: 프롬프트를 쓰지 못했어요 ({e})");
            return ExitCode::FAILURE;
        }
    };
    if let Err(message) = open(&app, &env, Arc::new(secret::Keyring), secret::DEADLINE).await {
        eprintln!("docent: {message}");
        return ExitCode::FAILURE;
    }
    // 실행 파일이 `.app` 안이면 앱이 휴지통으로 가는지 1분마다 본다(계획 §7).
    crate::app_update::watch_trash_on_start(app.shutdown.clone());

    wait_for_signal(&app.shutdown).await;
    // 종료 차례(0.x 와 같다): ① 듣기를 멈춘다. 열린 SSE 와 NDJSON 연결은 여기서 끊지 않는다. ② 봇을 멈춘다(이 뒤에는 저장소의 늦은 답도 봇을 켜지 못한다).
    // ③ 작업을 먼저 중단해 요청이 실패가 아니라 중단으로 남게 하고, ④ 설명 프로세스를 함께 정리한다. ⑤ 끝낸다.
    app.share.stop_listening();
    app.relay.stop();
    app.stop_bot().await;
    tokio::join!(app.ask.close(), app.runner.close(), app.catalog.close());
    // 쓰는 도중인 변경이 끝나기를 기다린 뒤 나간다. 반쯤 쓴 임시 파일을 두고 exit 하지 않는다.
    let _writes = app.store.quiesce().await;
    let _ = tmp.close();
    std::process::exit(0);
}

/// 서버를 연다. 차례(계획 §6): ① 환경변수 비밀값을 적용하고(Jev 키는 곧바로 켜진다) ② 귀를 열어 준비 줄을 쓰고
/// ③ 모든 리스너가 열린 뒤 봇 훅을 부르고 OS 저장소를 백그라운드에서 한 번 읽는다. 저장소가 막혀도 ②는 기다리지 않는다.
/// `serve` 와 통합 시험이 같은 길을 쓴다. 듣기 실패 글은 그대로 오류로 돌려준다.
pub async fn open(app: &Arc<App>, env: Env<'_>, store: Arc<dyn SecretStore>, deadline: Duration) -> Result<(), String> {
    let _ = app.me.set(Arc::downgrade(app));
    // 화면과 봇이 이 컴퓨터 세션의 기기를 "이 컴퓨터" 대신 이 이름으로 부른다(ADR 0101~0103).
    // 테일스케일을 묻는 데 몇 초 걸릴 수 있어 시작을 막지 않고 뒤에서 정한다. 그 전에는 "이 컴퓨터" 다.
    let named = app.clone();
    tokio::spawn(async move { crate::machine::init(&named).await });
    let boot = secret::from_environment(app, env);
    if env(secret::TELEGRAM_TOKEN).is_some_and(|token| !token.is_empty()) {
        app.expect_bot();
    }
    app.share.set_router(router(app.clone()));
    // 테일스케일 등 다른 주소에 열어도 이 컴퓨터의 `docent` 명령이 127.0.0.1 로 살아 있는지 확인하므로 loopback 은 항상 연다.
    let port = app.settings.port;
    for host in app.settings.listen_hosts() {
        app.share.listen_on(app, &host).await.map_err(|e| t_with(app.store.lang(), "server.listen_failed", &[("host", &host), ("port", &port.to_string()), ("error", &e.to_string())]))?;
        if host == "127.0.0.1" && app.settings.open_on_listen {
            open_browser(&format!("http://{host}:{port}/"));
        }
    }
    // 옛 host=tailscale 설정이나 설정창에서 켜 둔 공유(tailscale 참)는 loopback 과 따로 연다. 실패해도 loopback 은 살아 있다.
    if app.settings.host_input == "tailscale" || app.settings.config.get("tailscale") == &JsValue::Bool(true) {
        Share::keep_opening(app.clone());
    }
    // 설정창에서 켜 둔 모바일 릴레이는 다시 붙는다. 릴레이 주소가 빠졌으면 꺼진 채로 둔다(설정창에 보인다).
    if app.settings.config.get("relayEnabled") == &JsValue::Bool(true) {
        let _ = app.relay.start(app);
    }
    // 원본 기록 보관을 켰으면 한 시간마다 새 기록을 남긴다. 도구들은 며칠 지난 기록만 지운다.
    let keeper = Arc::downgrade(app);
    tokio::spawn(async move {
        while let Some(app) = keeper.upgrade() {
            if app.store.config().await.get("archive") == &JsValue::Bool(true)
                && let Err(e) = app.catalog.keep_originals().await
            {
                eprintln!("docent: 원본 기록을 보관하지 못했어요 ({})", e.message);
            }
            drop(app);
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    });
    boot.start(app, store, deadline);
    Ok(())
}

/// SIGTERM, SIGINT, 그리고 `App::shutdown` 알림은 모두 같은 종료다.
async fn wait_for_signal(shutdown: &tokio::sync::Notify) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) {
            (Ok(mut term), Ok(mut int)) => {
                tokio::select! { _ = term.recv() => {}, _ = int.recv() => {}, _ = shutdown.notified() => {} }
            }
            _ => shutdown.notified().await,
        }
    }
    #[cfg(not(unix))]
    {
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = shutdown.notified() => {} }
    }
}

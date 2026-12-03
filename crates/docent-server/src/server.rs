//! 듣기, 준비 줄, 종료(`app/server.mjs:660-693`).
use std::process::ExitCode;
use std::sync::Arc;

use axum::Router;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::http::ConnFd;
use crate::settings::{self, Settings};
use crate::store::Store;
use crate::{App, routes};

/// 브라우저 열기. Windows 의 start 는 명령이 아니라 cmd 의 내장 명령이므로 cmd 로 부른다.
fn open_browser(url: &str) {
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

async fn bind(host: &str, port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind((host, port)).await
}

/// 라우트 표를 가진 axum 라우터. `serve` 와 통합 시험이 같은 것을 쓴다.
pub fn router(app: Arc<App>) -> Router {
    Router::new().fallback(routes::handle).with_state(app)
}

/// 연결을 받아 라우터로 처리한다. 상대가 보낸 뒤 바로 닫아도(쓰기 쪽만 닫아도) 요청을 끝까지 처리하도록 `half_close` 를 켠다.
/// 그렇지 않으면 hyper 가 EOF 를 보고 처리기 future 를 시작도 하기 전에 버린다(0.x 는 요청이 도착하면 처리기를 부른다).
pub async fn accept_loop(listener: TcpListener, router: Router) {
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
            let _ = hyper::server::conn::http1::Builder::new().half_close(true).serve_connection(hyper_util::rt::TokioIo::new(stream), service).await;
        });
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
    let store = Store::new(home.clone());
    let settings = match Settings::resolve(&env, home, store.config().await) {
        Ok(settings) => settings,
        Err(message) => {
            eprintln!("docent: {message}");
            return ExitCode::FAILURE;
        }
    };
    // 프롬프트와 omp 격리 설정은 시작할 때 임시 폴더에 쓴다(계획 §2).
    let tmp = match tempfile::Builder::new().prefix("docent-").tempdir() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("docent: 임시 폴더를 만들지 못했어요 ({e})");
            return ExitCode::FAILURE;
        }
    };
    let prompt = tmp.path().join("docent.md");
    let app = match App::new(settings, store, env!("CARGO_PKG_VERSION"), tmp.path()) {
        Ok(app) => Arc::new(app),
        Err(e) => {
            eprintln!("docent: 프롬프트를 쓰지 못했어요 ({e})");
            return ExitCode::FAILURE;
        }
    };
    let router = router(app.clone());

    // 테일스케일 등 다른 주소에 열어도 이 컴퓨터의 `docent` 명령이 127.0.0.1 로 살아 있는지 확인하므로 loopback 은 항상 연다.
    let mut listeners: Vec<JoinHandle<()>> = Vec::new();
    let port = app.settings.port;
    for host in app.settings.listen_hosts() {
        let listener = match bind(&host, port).await {
            Ok(listener) => listener,
            Err(e) => {
                eprintln!("docent: {host}:{port} 을 열 수 없어요 ({e})");
                return ExitCode::FAILURE;
            }
        };
        let peers = &app.settings.peer_names;
        println!(
            "docent: http://{host}:{port}/  (prompt: {}, jev: {}, telegram: off{})",
            prompt.display(),
            if app.settings.jev { "on" } else { "off" },
            if peers.is_empty() { String::new() } else { format!(", peers: {}", peers.join(" ")) },
        );
        if host == "127.0.0.1" && app.settings.open_on_listen {
            open_browser(&format!("http://{host}:{port}/"));
        }
        let router = router.clone();
        listeners.push(tokio::spawn(accept_loop(listener, router)));
    }
    // 봇은 모든 리스너가 열린 뒤에 시작한다(슬라이스 P3). 테일스케일 공유 켜기(host=tailscale, config.tailscale)는 슬라이스 E.

    wait_for_signal().await;
    // 종료 차례(0.x 와 같다): ① 듣기를 멈춘다. 열린 SSE 와 NDJSON 연결은 여기서 끊지 않는다. ② 봇을 멈춘다(P3).
    // ③ 작업을 먼저 중단해 요청이 실패가 아니라 중단으로 남게 하고, ④ 설명 프로세스를 함께 정리한다. ⑤ 끝낸다.
    for listener in &listeners {
        listener.abort();
    }
    tokio::join!(app.ask.close(), app.runner.close());
    // 쓰는 도중인 변경이 끝나기를 기다린 뒤 나간다. 반쯤 쓴 임시 파일을 두고 exit 하지 않는다.
    let _writes = app.store.quiesce().await;
    let _ = tmp.close();
    std::process::exit(0);
}

/// SIGTERM 과 SIGINT 둘 다 같은 종료다.
async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) {
            (Ok(mut term), Ok(mut int)) => {
                tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
            }
            _ => std::future::pending::<()>().await,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

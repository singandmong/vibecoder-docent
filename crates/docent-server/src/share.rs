//! 듣기 주소와 테일스케일 공유(`app/server.mjs:505-580`). loopback 은 늘 열고, 테일스케일 주소는 설정창이나 시작 설정으로 따로 연다.
//! 시작할 때 열지 못하면 5, 10, 30, 60초 간격으로 다시 시도한다. 켜고 끈 상태는 config.json 의 tailscale 에 저장한다.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use axum::Router;
use docent_core::i18n::t;
use docent_core::js::{JsValue, parse, trim};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::App;
use crate::catalog::run;
use crate::error::{Error, Result};
use crate::jv::{object, s};
use crate::server::accept_until;

const TAILSCALE_BINS: [&str; 2] = ["tailscale", "/Applications/Tailscale.app/Contents/MacOS/Tailscale"];
const TAILSCALE_RETRY: [u64; 4] = [5, 10, 30, 60];

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 이 컴퓨터의 테일스케일 IPv4. 못 찾으면 None.
async fn tailscale_ip() -> Option<String> {
    for bin in TAILSCALE_BINS {
        let out = tokio::process::Command::new(bin).args(["ip", "-4"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true).output().await;
        // Node `execFile` 처럼 실행하지 못했거나 0 이 아닌 코드로 끝나면 실패다.
        let Some(out) = out.ok().filter(|o| o.status.success()).map(|o| o.stdout) else { continue };
        let ip = trim(&String::from_utf8_lossy(&out)).split('\n').next().unwrap_or("").to_string();
        if !ip.is_empty() {
            return Some(ip);
        }
    }
    None
}

/// `tailscale status --json`. 테일스케일이 없거나 실패하면 None. JSON 이 아니면 다음 실행 파일을 보지 않고 None.
pub async fn tailscale_status() -> Option<JsValue> {
    for bin in TAILSCALE_BINS {
        let mut cmd = tokio::process::Command::new(bin);
        cmd.args(["status", "--json"]);
        let out = match run(cmd, Duration::from_secs(5), 8 * 1024 * 1024).await {
            Ok((status, out)) if status.success() && !out.is_empty() => out,
            _ => continue,
        };
        return parse(&String::from_utf8_lossy(&out)).ok();
    }
    None
}

struct Listener {
    task: JoinHandle<()>,
    /// 실제로 연 포트(설정 포트가 0 이면 OS 가 고른 포트).
    port: u16,
    /// 버리면 이 주소로 열린 연결이 모두 닫힌다(`closeAllConnections`).
    _close: watch::Sender<()>,
}

/// 듣는 주소들과 테일스케일 공유 상태.
#[derive(Default)]
pub struct Share {
    router: OnceLock<Router>,
    listeners: Mutex<HashMap<String, Listener>>,
    /// (켜짐, 테일스케일 주소)
    state: Mutex<(bool, Option<String>)>,
    /// 켜기·끄기를 하나씩.
    ops: tokio::sync::Mutex<()>,
    retry: Mutex<Option<JoinHandle<()>>>,
    /// 옛 host=tailscale 설정을 127.0.0.1 로 옮겼다(`CONFIG.host = "127.0.0.1"`).
    host_moved: AtomicBool,
}

impl Share {
    pub fn set_router(&self, router: Router) {
        let _ = self.router.set(router);
    }

    /// 지금의 config.json host. Host 헤더를 알아보는 데 쓴다.
    pub fn config_host<'a>(&self, app: &'a App) -> Option<&'a str> {
        if self.host_moved.load(Ordering::SeqCst) { Some("127.0.0.1") } else { app.settings.config_host.as_deref() }
    }

    pub fn status(&self, port: u16) -> JsValue {
        let (on, ip) = lock(&self.state).clone();
        let url = match (on, ip) {
            (true, Some(ip)) => s(&format!("http://{ip}:{port}/")),
            _ => JsValue::Null,
        };
        object([("tailscale", JsValue::Bool(on)), ("url", url)])
    }

    /// 주소 하나를 연다. 열리면 준비 줄을 쓴다. 설정 포트가 0 이면 OS 가 고른 포트로 열고, 준비 줄과 `port` 는 그 포트를 알린다.
    pub async fn listen_on(&self, app: &App, host: &str) -> std::io::Result<()> {
        let listener = TcpListener::bind((host, app.settings.port)).await?;
        let port = listener.local_addr()?.port();
        let (close, closed) = watch::channel(());
        let router = self.router.get().expect("router is set before listening").clone();
        let task = tokio::spawn(accept_until(listener, router, Some(closed)));
        lock(&self.listeners).insert(host.to_string(), Listener { task, port, _close: close });
        let peers = app.peers.names();
        // 준비 줄은 그 순간의 상태를 보고한다(계획 §6). 봇은 환경변수에 토큰이 있으면 켜진 것으로 보고하고, 저장소의 늦은 답으로 켜지면 이 줄 뒤에 켜진다.
        (app.log)(&format!(
            "docent: http://{host}:{port}/  (prompt: {}, jev: {}, telegram: {}{})",
            app.prompt.display(),
            if app.jev.enabled() { "on" } else { "off" },
            if app.bot_on() { "on" } else { "off" },
            if peers.is_empty() { String::new() } else { format!(", peers: {}", peers.join(" ")) },
        ));
        Ok(())
    }

    /// `host` 로 연 실제 포트. 열지 않았으면 None.
    pub fn port(&self, host: &str) -> Option<u16> {
        lock(&self.listeners).get(host).map(|l| l.port)
    }

    /// 새 연결을 그만 받는다. 열린 연결(SSE, NDJSON)은 끊지 않는다(`server.close()`).
    pub fn stop_listening(&self) {
        for listener in lock(&self.listeners).values() {
            listener.task.abort();
        }
    }

    /// 테일스케일 추가 대기. loopback 은 건드리지 않는다. `ops` 를 쥐고 부른다.
    async fn open(&self, app: &App) -> Result<()> {
        if lock(&self.state).0 {
            return Ok(());
        }
        let ip = tailscale_ip().await.ok_or_else(|| Error::new(503, t(app.store.lang(), "server.share.no_tailscale")))?;
        let opened = lock(&self.listeners).contains_key(&ip);
        if !opened {
            self.listen_on(app, &ip).await.map_err(|e| Error::internal(e.to_string()))?;
        }
        *lock(&self.state) = (true, Some(ip.clone()));
        println!("docent: 테일스케일 공유를 켰어요 ({ip})");
        Ok(())
    }

    /// 0.x 와 같게 테일스케일 주소의 리스너를 닫는다. 그 주소가 늘 여는 주소와 같으면 그것도 닫힌다(0.x 결함 그대로).
    async fn close(&self) {
        let ip = lock(&self.state).1.clone();
        let listener = ip.and_then(|ip| lock(&self.listeners).remove(&ip));
        if let Some(Listener { task, _close: close, .. }) = listener {
            drop(close);
            task.abort();
            let _ = task.await;
        }
        *lock(&self.state) = (false, None);
        println!("docent: 테일스케일 공유를 껐어요");
    }

    fn clear_retry(&self) {
        if let Some(task) = lock(&self.retry).take() {
            task.abort();
        }
    }

    /// 켜고 끈 상태는 config.json 의 tailscale 에 저장해 재시작 뒤에도 유지한다. 옛 host=tailscale 설정은 여기로 옮겨 둔다.
    pub async fn set(&self, app: &App, on: bool) -> Result<JsValue> {
        self.clear_retry();
        {
            let _ops = self.ops.lock().await;
            if on {
                self.open(app).await?;
            } else {
                self.close().await;
            }
        }
        let legacy = !app.settings.env_host && self.config_host(app) == Some("tailscale");
        if legacy {
            self.host_moved.store(true, Ordering::SeqCst);
        }
        let mut patch = docent_core::js::JsObject::new();
        patch.set("tailscale", JsValue::Bool(on));
        if legacy {
            patch.set("host", s("127.0.0.1"));
        }
        app.store.save_config(&JsValue::Object(patch)).await?;
        Ok(self.status(app.settings.port))
    }

    /// 시작할 때 테일스케일 공유를 연다. 부팅 직후처럼 아직 열 수 없으면 서버를 끄지 않고 점점 간격을 늘려 다시 시도한다. 설정창에서 바꾸면 멈춘다.
    pub fn keep_opening(app: Arc<App>) {
        let me = app.clone();
        let task = tokio::spawn(async move {
            let share = &app.share;
            let mut attempt = 0;
            loop {
                let result = {
                    let _ops = share.ops.lock().await;
                    share.open(&app).await
                };
                let Err(error) = result else { return };
                let wait = TAILSCALE_RETRY[attempt.min(TAILSCALE_RETRY.len() - 1)];
                if attempt == 0 {
                    eprintln!("docent: 테일스케일 공유를 아직 열 수 없어요. {wait}초 뒤부터 다시 시도해요 ({})", error.message);
                }
                attempt += 1;
                tokio::time::sleep(Duration::from_secs(wait)).await;
            }
        });
        *lock(&me.share.retry) = Some(task);
    }
}

//! Tauri 창, 붙기, 메뉴, 업데이트(P5 계약 1~5). 판정은 `policy` 가 한다. 앱 명령(invoke)과 capability 는 없다: 업데이트·열기는 이 네이티브 메뉴에서만.
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use serde_json::Value;
use tauri::menu::{MenuBuilder, MenuItem, Submenu, SubmenuBuilder};
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Manager, RunEvent, Url, WebviewUrl, WebviewWindowBuilder, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;

use crate::policy::{self, Nav, Row, UpdateStep};

const TITLE: &str = "바이브코더 도슨트";
const VERSION: &str = concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"), ".", env!("CARGO_PKG_VERSION_PATCH"));
const RELEASE_PAGE: &str = "https://github.com/singandmong/vibecoder-docent/releases/latest";
/// 0.x `main.cjs:21-22`, `fetchUpdateInfo` 15초.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(5);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
/// 행 1 의 `POST /api/update` 는 서버가 DMG 를 다 받은 뒤(최대 15분) 답한다.
const APPLY_TIMEOUT: Duration = Duration::from_secs(17 * 60);
const FIRST_RUN_MARK: &str = "first-run-notice";
const UPDATE_TEXT: &str = "업데이트 확인…";

struct Attached {
    base: Url,
    server_version: String,
}

static ATTACHED: OnceLock<Attached> = OnceLock::new();
static UPDATING: AtomicBool = AtomicBool::new(false);
static WINDOWS: AtomicUsize = AtomicUsize::new(0);
/// 확대 배율(모든 창이 같은 출처라 브라우저처럼 하나를 같이 쓴다). f64 비트.
static ZOOM: AtomicU64 = AtomicU64::new(0x3FF0_0000_0000_0000);

struct Menus {
    app: Submenu<Wry>,
    update: MenuItem<Wry>,
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| focus(app)))
        .plugin(tauri_plugin_dialog::init())
        // 기본값은 모든 웹뷰에 링크 가로채기 스크립트를 넣고 그 스크립트가 (막힌) invoke 를 불러 target=_blank 링크가 죽는다. 새 창은 `on_new_window` 가 맡는다.
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build())
        .setup(|app| {
            let menus = install_menu(app.handle())?;
            app.manage(menus);
            let handle = app.handle().clone();
            thread::spawn(move || boot(&handle));
            Ok(())
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            "update" => {
                let app = app.clone();
                thread::spawn(move || check_for_updates(&app));
            }
            "browser" => {
                if let Some(a) = ATTACHED.get() {
                    let _ = app.opener().open_url(a.base.as_str(), None::<&str>);
                }
            }
            "reload" => {
                if let Some(w) = app.webview_windows().into_values().find(|w| w.is_focused().unwrap_or(false)) {
                    let _ = w.reload();
                }
            }
            "zoom_in" => zoom(app, policy::Zoom::In),
            "zoom_out" => zoom(app, policy::Zoom::Out),
            "zoom_reset" => zoom(app, policy::Zoom::Reset),
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("Tauri 앱을 만들지 못했어요");
    app.run(|app, event| match event {
        // 창을 모두 닫아도 앱은 남는다(macOS). `app.exit(n)` 은 code 가 있어 그대로 끝난다. 앱이 끝나도 서버(LaunchAgent)는 돈다.
        RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
        RunEvent::Reopen { has_visible_windows: false, .. } => focus(app),
        _ => {}
    });
}

fn install_menu(app: &AppHandle) -> tauri::Result<Menus> {
    let update = MenuItem::with_id(app, "update", UPDATE_TEXT, true, None::<&str>)?;
    let browser = MenuItem::with_id(app, "browser", "브라우저에서 열기", true, None::<&str>)?;
    let reload = MenuItem::with_id(app, "reload", "다시 불러오기", true, Some("CmdOrCtrl+R"))?;
    let zoom_in = MenuItem::with_id(app, "zoom_in", "확대", true, Some("CmdOrCtrl+="))?;
    let zoom_out = MenuItem::with_id(app, "zoom_out", "축소", true, Some("CmdOrCtrl+-"))?;
    let zoom_reset = MenuItem::with_id(app, "zoom_reset", "실제 크기", true, Some("CmdOrCtrl+0"))?;
    let app_menu = SubmenuBuilder::new(app, TITLE)
        .about(None)
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .item(&update)
        .item(&browser)
        .separator()
        .quit()
        .build()?;
    let edit = SubmenuBuilder::new(app, "편집").undo().redo().separator().cut().copy().paste().select_all().build()?;
    let view = SubmenuBuilder::new(app, "보기").item(&reload).separator().item(&zoom_reset).item(&zoom_in).item(&zoom_out).separator().fullscreen().build()?;
    let window = SubmenuBuilder::new(app, "윈도우").minimize().maximize().separator().close_window().build()?;
    app.set_menu(MenuBuilder::new(app).items(&[&app_menu, &edit, &view, &window]).build()?)?;
    Ok(Menus { app: app_menu, update })
}

fn boot(app: &AppHandle) {
    let attached = match attach() {
        Ok(attached) => ATTACHED.get_or_init(|| attached),
        Err((kind, title, detail)) => return quit_with(app, kind, &title, &detail),
    };
    if let Err(e) = open_window(app, attached.base.clone()) {
        return quit_with(app, MessageDialogKind::Error, "화면을 열지 못했어요.", &e.to_string());
    }
    if let Some(note) = policy::version_note(&attached.server_version, VERSION) {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Ok(item) = MenuItem::new(&handle, note, false, None::<&str>) {
                let _ = handle.state::<Menus>().app.insert(&item, 1);
            }
        });
    }
    first_run_notice(app);
}

type BootError = (MessageDialogKind, String, String);

/// 붙기(계약 1): 서버가 답하면 붙고, 없으면 번들 안 `docent service install` 뒤 30초 기다린다. 개발 실행(번들 밖)은 등록하지 않는다.
fn attach() -> Result<Attached, BootError> {
    let fail = |title: &str, detail: String| (MessageDialogKind::Error, title.to_string(), detail);
    let home = env::var_os("HOME").map(PathBuf::from).or_else(env::home_dir).ok_or_else(|| fail("도슨트를 시작하지 못했어요.", "홈 폴더를 찾지 못했어요.".into()))?;
    let config = fs::read_to_string(policy::docent_home(env::var_os("DOCENT_HOME").map(PathBuf::from), &home).join("config.json")).ok();
    let env_port = env::var_os("DOCENT_PORT").map(|v| v.to_string_lossy().into_owned());
    let port = policy::port(env_port.as_deref(), config.as_deref()).map_err(|e| fail("도슨트를 시작하지 못했어요.", e))?;
    let base = Url::parse(&format!("http://127.0.0.1:{port}/")).map_err(|e| fail("도슨트를 시작하지 못했어요.", e.to_string()))?;
    if let Some(h) = health(&base) {
        return Ok(Attached { base, server_version: h.version });
    }
    let exe = app_exe().map_err(|e| fail("도슨트를 시작하지 못했어요.", e))?;
    if policy::bundle_of(&exe).is_none() {
        let detail = format!("{base} 에서 답하는 도슨트가 없어요. 개발 중에 실행한 앱은 서비스를 등록하지 않아요. `docent serve` 나 `docent service install` 로 서버를 먼저 켜 주세요.");
        return Err((MessageDialogKind::Info, "도슨트 서버가 꺼져 있어요.".into(), detail));
    }
    let docent = exe.with_file_name("docent");
    let out = Command::new(&docent).args(["service", "install"]).output().map_err(|e| fail("서비스를 등록하지 못했어요.", format!("{}: {e}", docent.display())))?;
    let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
    if !out.status.success() {
        return Err(fail("서비스를 등록하지 못했어요.", said(&out.stderr)));
    }
    let started = Instant::now();
    loop {
        if let Some(h) = health(&base) {
            return Ok(Attached { base, server_version: h.version });
        }
        if started.elapsed() >= STARTUP_TIMEOUT {
            return Err(fail("도슨트를 시작하지 못했어요.", format!("30초 안에 {base}api/health 가 답하지 않았어요.\n\n{}", [said(&out.stdout), said(&out.stderr)].iter().filter(|s| !s.is_empty()).map(String::as_str).collect::<Vec<_>>().join("\n"))));
        }
        thread::sleep(Duration::from_millis(500));
    }
}

fn health(base: &Url) -> Option<policy::Health> {
    let (status, body) = http(reqwest::Method::GET, base.join("api/health").ok()?, None, HEALTH_TIMEOUT).ok()?;
    (200..300).contains(&status).then(|| policy::health(&body)).flatten()
}

/// 루프백 서버에 묻는다(프록시 없이). 스파이크: 직접 쓴 HTTP/1.1 은 chunked 응답에서 깨져 HTTP 클라이언트를 쓴다.
fn http(method: reqwest::Method, url: Url, body: Option<&'static str>, timeout: Duration) -> Result<(u16, String), String> {
    tauri::async_runtime::block_on(async move {
        // 리다이렉트는 따라가지 않는다: 붙을 판정과 업데이트 요청은 그 주소의 답만 본다.
        let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(timeout).build().map_err(|e| e.to_string())?;
        let mut request = client.request(method, url);
        if let Some(body) = body {
            request = request.header("content-type", "application/json").body(body);
        }
        let response = request.send().await.map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        Ok((status, response.text().await.map_err(|e| e.to_string())?))
    })
}

fn app_exe() -> Result<PathBuf, String> {
    env::current_exe().and_then(fs::canonicalize).map_err(|e| format!("앱 실행 파일 경로를 찾지 못했어요 ({e})"))
}

/// 서버 프로세스의 실행 파일 경로(macOS `proc_pidpath`).
fn pid_path(pid: u32) -> Option<PathBuf> {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: 길이를 넘기는 버퍼에 경로를 쓰고 쓴 길이를 돌려준다.
    let n = unsafe { libc::proc_pidpath(libc::c_int::try_from(pid).ok()?, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| {
        buf.truncate(n as usize);
        PathBuf::from(String::from_utf8_lossy(&buf).into_owned())
    })
}

/// 창(계약 3): 서버 출처만 이동, 같은 출처 새 창은 앱 창, 자격 증명 없는 https 는 이동하든 새 창이든 기본 브라우저(창은 그대로), 나머지는 거절.
fn open_window(app: &AppHandle, url: Url) -> tauri::Result<()> {
    let base = ATTACHED.get().map(|a| a.base.clone()).unwrap_or_else(|| url.clone());
    let (nav_base, nav_handle, handle) = (base.clone(), app.clone(), app.clone());
    let label = format!("w{}", WINDOWS.fetch_add(1, Ordering::Relaxed));
    WebviewWindowBuilder::new(app, label, WebviewUrl::External(url))
        .title(TITLE)
        .inner_size(1440.0, 960.0)
        .min_inner_size(940.0, 620.0)
        // wry(macOS)는 `target=_blank` 에서 이 판정을 `on_new_window` 보다 먼저 부른다. 거절해도 https 는 여기서 브라우저로 넘겨야 열린다.
        .on_navigation(move |url| match policy::navigation(&nav_base, url) {
            Nav::Allow => true,
            Nav::Browser => {
                let _ = nav_handle.opener().open_url(url.as_str(), None::<&str>);
                false
            }
            Nav::Deny => false,
        })
        .on_new_window(move |url, _| {
            match policy::navigation(&base, &url) {
                Nav::Allow => {
                    let h = handle.clone();
                    let _ = handle.run_on_main_thread(move || {
                        let _ = open_window(&h, url);
                    });
                }
                Nav::Browser => {
                    let _ = handle.opener().open_url(url.as_str(), None::<&str>);
                }
                Nav::Deny => {}
            }
            NewWindowResponse::Deny
        })
        .build()
        .map(|w| {
            let scale = f64::from_bits(ZOOM.load(Ordering::Relaxed));
            if scale != 1.0 {
                let _ = w.set_zoom(scale);
            }
        })
}

/// 보기 메뉴의 확대·축소·실제 크기. 모든 창에 같이 건다.
fn zoom(app: &AppHandle, step: policy::Zoom) {
    let scale = policy::zoom(f64::from_bits(ZOOM.load(Ordering::Relaxed)), step);
    ZOOM.store(scale.to_bits(), Ordering::Relaxed);
    for w in app.webview_windows().into_values() {
        let _ = w.set_zoom(scale);
    }
}

/// 두 번째 실행·독 아이콘 누름: 창을 앞으로, 없으면 새로.
fn focus(app: &AppHandle) {
    if let Some(w) = app.webview_windows().into_values().next() {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    } else if let Some(a) = ATTACHED.get() {
        let (h, url) = (app.clone(), a.base.clone());
        let _ = app.run_on_main_thread(move || {
            let _ = open_window(&h, url);
        });
    }
}

/// 첫 실행 안내 한 번. 표시는 앱 데이터 폴더의 작은 파일이다. 표시를 남기지 못하면 매번 뜨므로 보이지 않는다.
fn first_run_notice(app: &AppHandle) {
    let Ok(dir) = app.path().app_data_dir() else { return };
    let mark = dir.join(FIRST_RUN_MARK);
    if mark.exists() || fs::create_dir_all(&dir).and_then(|()| fs::write(&mark, VERSION)).is_err() {
        return;
    }
    app.dialog()
        .message("예전 앱(Electron)에서 정한 글자 크기, 테마, 마지막으로 보던 세션이 이번 한 번 처음 상태로 돌아가요. 화면에서 다시 골라 주세요.")
        .title("새 앱으로 바뀌었어요")
        .show(|_| {});
}

fn quit_with(app: &AppHandle, kind: MessageDialogKind, title: &str, detail: &str) {
    app.dialog().message(detail).title(title).kind(kind).blocking_show();
    app.exit(1);
}

fn say(app: &AppHandle, title: &str, detail: &str) {
    app.dialog().message(detail).title(title).blocking_show();
}

fn ask(app: &AppHandle, title: &str, detail: &str, ok: &str, cancel: &str) -> bool {
    app.dialog().message(detail).title(title).buttons(MessageDialogButtons::OkCancelCustom(ok.into(), cancel.into())).blocking_show()
}

fn offer_release_page(app: &AppHandle, title: &str, detail: &str) {
    if ask(app, title, detail, "릴리스 페이지 열기", "닫기") {
        let _ = app.opener().open_url(RELEASE_PAGE, None::<&str>);
    }
}

fn progress(app: &AppHandle, busy: bool) {
    let update = &app.state::<Menus>().update;
    let _ = update.set_text(if busy { "업데이트 받는 중…" } else { UPDATE_TEXT });
    let _ = update.set_enabled(!busy);
}

fn check_for_updates(app: &AppHandle) {
    if UPDATING.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Err(message) = update(app) {
        offer_release_page(app, "업데이트하지 못했어요.", &message);
    }
    progress(app, false);
    UPDATING.store(false, Ordering::SeqCst);
}

/// 업데이트 확인(계약 5): 서버 실행 파일이 이 앱 번들 안이면 행 1(`POST /api/update`), 아니면 행 3(번들 안 `docent __app-update`).
fn update(app: &AppHandle) -> Result<(), String> {
    let Some(a) = ATTACHED.get() else {
        say(app, TITLE, "도슨트를 준비하고 있어요. 잠시 뒤 다시 시도하세요.");
        return Ok(());
    };
    let (status, body) = http(reqwest::Method::GET, a.base.join("api/update?fresh=1").map_err(|e| e.to_string())?, None, CHECK_TIMEOUT)?;
    let info: Value = serde_json::from_str(&body).map_err(|_| format!("새 버전을 확인하지 못했어요 (HTTP {status})."))?;
    if !(200..300).contains(&status) {
        return Err(info.get("error").and_then(Value::as_str).map_or_else(|| format!("새 버전을 확인하지 못했어요 (HTTP {status})."), str::to_string));
    }
    let exe = app_exe()?;
    // 서버는 업데이트나 KeepAlive 로 다시 떴을 수 있으니 판정 직전에 지금 서버의 pid 를 묻는다.
    let server_exe = health(&a.base).and_then(|h| h.pid).and_then(pid_path);
    let row = policy::update_row(server_exe.as_deref(), &exe);
    let latest = match policy::update_step(&info, VERSION, row.as_ref().unwrap_or(&Row::AppOnly))? {
        UpdateStep::Latest => {
            say(app, TITLE, &format!("지금이 가장 새 버전이에요 (v{VERSION})."));
            return Ok(());
        }
        UpdateStep::Refuse(reason) => {
            offer_release_page(app, "이 앱은 여기서 업데이트할 수 없어요.", &reason);
            return Ok(());
        }
        UpdateStep::Offer(latest) => latest,
    };
    let row = match row {
        Ok(row) => row,
        Err(reason) => {
            offer_release_page(app, "이 앱은 스스로 업데이트할 수 없어요.", reason);
            return Ok(());
        }
    };
    let detail = format!("지금 버전은 v{VERSION}이에요. 내려받는 데 몇 분 걸릴 수 있어요. 받은 뒤 앱이 닫혔다가 새 버전으로 다시 열려요.");
    if !ask(app, &format!("새 버전 v{latest}이 있어요."), &detail, "새 버전 받기", "나중에") {
        return Ok(());
    }
    progress(app, true);
    match row {
        Row::Server => {
            let (status, body) = http(reqwest::Method::POST, a.base.join("api/update").map_err(|e| e.to_string())?, Some(r#"{"apply":true}"#), APPLY_TIMEOUT)?;
            let reply: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            if !(200..300).contains(&status) || reply.get("restart").is_none() {
                return Err(reply.get("error").and_then(Value::as_str).map_or_else(|| format!("서버가 업데이트를 시작하지 못했어요 (HTTP {status})."), str::to_string));
            }
            // 교체 실행자가 앱을 닫고 새 앱을 다시 연다.
            app.dialog().message("앱이 곧 닫혔다가 새 버전으로 다시 열려요.").title(format!("v{latest} 로 바꾸고 있어요.")).show(|_| {});
            Ok(())
        }
        Row::AppOnly => {
            let docent = exe.with_file_name("docent");
            let out = Command::new(&docent)
                .args(["__app-update", "--app-pid", &std::process::id().to_string()])
                .output()
                .map_err(|e| format!("{}: {e}", docent.display()))?;
            match out.status.code() {
                Some(0) => {
                    app.exit(0);
                    Ok(())
                }
                Some(3) => {
                    say(app, TITLE, &format!("지금이 가장 새 버전이에요 (v{VERSION})."));
                    Ok(())
                }
                _ => Err(String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("앱을 바꾸지 못했어요.").to_string()),
            }
        }
    }
}

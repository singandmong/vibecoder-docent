//! Tauri 창, 붙기, 메뉴, 업데이트(P5 계약 1~5). 판정은 `policy` 가 한다. 앱 명령(invoke)과 capability 는 없다: 업데이트·열기는 이 네이티브 메뉴에서만.
//! 화면 글은 언어팩(ADR 0095)을 따른다: 붙기 전에는 config 언어(없으면 처음 정하기 결과), 붙은 뒤에는 서버 `/api/health` 의 `language`.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use docent_core::i18n::{Lang, configured_language, initial_language, os_language, t, t_with};
use serde_json::Value;
use tauri::menu::{MenuBuilder, MenuItem, Submenu, SubmenuBuilder};
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Manager, RunEvent, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;

use crate::policy::{self, Nav, Row, UpdateStep};

const VERSION: &str = concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"), ".", env!("CARGO_PKG_VERSION_PATCH"));
/// 사람에게 보이는 전체 버전(`1.0.0-rc.N` 포함). 업데이트 확인은 이것으로 비교한다. 서버와 맞대는 `version` 은 `VERSION`.
const RELEASE: &str = env!("CARGO_PKG_VERSION");
const RELEASE_PAGE: &str = "https://github.com/singandmong/vibecoder-docent/releases/latest";
/// 0.x `main.cjs:21-22`, `fetchUpdateInfo` 15초.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(5);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
/// 행 1 의 `POST /api/update` 는 서버가 DMG 를 다 받은 뒤(최대 15분) 답한다.
const APPLY_TIMEOUT: Duration = Duration::from_secs(17 * 60);
const FIRST_RUN_MARK: &str = "first-run-notice";

struct Attached {
    base: Url,
    server_version: String,
    language: Option<Lang>,
}

static ATTACHED: OnceLock<Attached> = OnceLock::new();
static UPDATING: AtomicBool = AtomicBool::new(false);
static WINDOWS: AtomicUsize = AtomicUsize::new(0);
/// 확대 배율(모든 창이 같은 출처라 브라우저처럼 하나를 같이 쓴다). f64 비트.
static ZOOM: AtomicU64 = AtomicU64::new(0x3FF0_0000_0000_0000);
/// 화면 글의 언어(`Lang` 순번). 시작 때 `start_language`, 붙은 뒤에는 서버 언어.
static LANG: AtomicU8 = AtomicU8::new(Lang::Ko as u8);
/// 창이 앞으로 올 때마다 서버 언어를 묻는다. 묻는 중이면 또 묻지 않는다.
static ASKING: AtomicBool = AtomicBool::new(false);

/// 다시 만들 때 바꿔 끼우는 메뉴 핸들. 업데이트 진행 표시가 `update` 를 고친다.
struct Menus {
    update: MenuItem<Wry>,
}

fn lang() -> Lang {
    Lang::ALL[usize::from(LANG.load(Ordering::SeqCst))]
}

fn tr(key: &'static str) -> &'static str {
    t(lang(), key)
}

fn title() -> &'static str {
    tr("app.name")
}

pub fn run() {
    LANG.store(start_language() as u8, Ordering::SeqCst);
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| focus(app)))
        .plugin(tauri_plugin_dialog::init())
        // 기본값은 모든 웹뷰에 링크 가로채기 스크립트를 넣고 그 스크립트가 (막힌) invoke 를 불러 target=_blank 링크가 죽는다. 새 창은 `on_new_window` 가 맡는다.
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build())
        .setup(|app| {
            rebuild_menu(app.handle(), lang(), None, false)?;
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
        // 창이 다시 보이면 웹에서 바꾼 언어를 따라간다(ADR 0095 1절).
        .on_window_event(|window, event| {
            if let WindowEvent::Focused(true) = event {
                follow_language(window.app_handle());
            }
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

/// 홈 폴더(`HOME`, 없으면 OS 가 아는 홈).
fn home() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from).or_else(env::home_dir)
}

/// 상태 폴더(`DOCENT_HOME`, 없으면 `~/.docent`).
fn docent_home(home: &Path) -> PathBuf {
    policy::docent_home(env::var_os("DOCENT_HOME").map(PathBuf::from), home)
}

/// 붙기 전 화면 언어: config 언어, 없으면 처음 정하기 결과(앱은 config 에 쓰지 않는다. 서비스 등록이나 서버가 쓴다). 홈을 모르면 OS 언어.
fn start_language() -> Lang {
    match home().map(|home| docent_home(&home)) {
        Some(state) => configured_language(&state).unwrap_or_else(|| initial_language(&state, os_language().as_deref())),
        None => os_language().map_or(Lang::En, |tag| Lang::from_os(&tag)),
    }
}

/// 메뉴 전체를 `lang` 으로 다시 만든다. 버전 줄(서버와 앱 버전이 다를 때)과 업데이트 진행 상태도 함께. 주 스레드에서 부른다.
fn rebuild_menu(app: &AppHandle, lang: Lang, version_note: Option<&str>, updating: bool) -> tauri::Result<()> {
    let text = |key: &'static str| t(lang, key);
    let update = MenuItem::with_id(app, "update", text(if updating { "mac.menu.updating" } else { "mac.menu.update" }), !updating, None::<&str>)?;
    let browser = MenuItem::with_id(app, "browser", text("mac.menu.browser"), true, None::<&str>)?;
    let reload = MenuItem::with_id(app, "reload", text("mac.menu.reload"), true, Some("CmdOrCtrl+R"))?;
    let zoom_in = MenuItem::with_id(app, "zoom_in", text("mac.menu.zoom_in"), true, Some("CmdOrCtrl+="))?;
    let zoom_out = MenuItem::with_id(app, "zoom_out", text("mac.menu.zoom_out"), true, Some("CmdOrCtrl+-"))?;
    let zoom_reset = MenuItem::with_id(app, "zoom_reset", text("mac.menu.zoom_reset"), true, Some("CmdOrCtrl+0"))?;
    let note = version_note.map(|note| MenuItem::new(app, note, false, None::<&str>)).transpose()?;
    let name = text("app.name");
    let named = |key: &str| t_with(lang, key, &[("name", name)]);
    let mut app_menu = SubmenuBuilder::new(app, name).about_with_text(named("mac.menu.about"), None);
    if let Some(note) = &note {
        app_menu = app_menu.item(note);
    }
    let app_menu: Submenu<Wry> = app_menu
        .separator()
        .hide_with_text(named("mac.menu.hide"))
        .hide_others_with_text(text("mac.menu.hide_others"))
        .show_all_with_text(text("mac.menu.show_all"))
        .separator()
        .item(&update)
        .item(&browser)
        .separator()
        .quit_with_text(named("mac.menu.quit"))
        .build()?;
    let edit = SubmenuBuilder::new(app, text("mac.menu.edit"))
        .undo_with_text(text("mac.menu.undo"))
        .redo_with_text(text("mac.menu.redo"))
        .separator()
        .cut_with_text(text("mac.menu.cut"))
        .copy_with_text(text("mac.menu.copy"))
        .paste_with_text(text("mac.menu.paste"))
        .select_all_with_text(text("mac.menu.select_all"))
        .build()?;
    let view = SubmenuBuilder::new(app, text("mac.menu.view"))
        .item(&reload)
        .separator()
        .item(&zoom_reset)
        .item(&zoom_in)
        .item(&zoom_out)
        .separator()
        .fullscreen_with_text(text("mac.menu.fullscreen"))
        .build()?;
    let window = SubmenuBuilder::new(app, text("mac.menu.window"))
        .minimize_with_text(text("mac.menu.minimize"))
        .maximize_with_text(text("mac.menu.maximize"))
        .separator()
        .close_window_with_text(text("mac.menu.close_window"))
        .build()?;
    app.set_menu(MenuBuilder::new(app).items(&[&app_menu, &edit, &view, &window]).build()?)?;
    match app.try_state::<Mutex<Menus>>() {
        Some(menus) => menus.lock().unwrap_or_else(PoisonError::into_inner).update = update,
        None => {
            app.manage(Mutex::new(Menus { update }));
        }
    }
    Ok(())
}

/// `lang` 으로 메뉴와 열린 창 제목을 맞춘다. 주 스레드에서 부른다.
fn apply_language(app: &AppHandle, lang: Lang) {
    let note = ATTACHED.get().and_then(|a| policy::version_note(&a.server_version, VERSION, lang));
    let _ = rebuild_menu(app, lang, note.as_deref(), UPDATING.load(Ordering::SeqCst));
    for w in app.webview_windows().into_values() {
        let _ = w.set_title(t(lang, "app.name"));
    }
}

/// 서버 언어를 작업 스레드에서 묻고(주 스레드를 막지 않게) 바뀌었을 때만 주 스레드에서 메뉴와 창 제목을 맞춘다.
fn follow_language(app: &AppHandle) {
    let Some(a) = ATTACHED.get() else { return };
    if ASKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    thread::spawn(move || {
        let language = health(&a.base).and_then(|h| h.language);
        ASKING.store(false, Ordering::SeqCst);
        let Some(lang) = language.filter(|lang| LANG.swap(*lang as u8, Ordering::SeqCst) != *lang as u8) else { return };
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || apply_language(&handle, lang));
    });
}

fn boot(app: &AppHandle) {
    let attached = match attach() {
        Ok(attached) => ATTACHED.get_or_init(|| attached),
        Err((kind, title, detail)) => return quit_with(app, kind, &title, &detail),
    };
    // 붙은 서버의 언어를 따른다. 창을 열기 전에 정해 창 제목도 그 언어로.
    if let Some(lang) = attached.language {
        LANG.store(lang as u8, Ordering::SeqCst);
    }
    if let Err(e) = open_window(app, attached.base.clone()) {
        return quit_with(app, MessageDialogKind::Error, tr("mac.window_failed"), &e.to_string());
    }
    // 메뉴를 그 언어로 다시 만들고 버전 줄을 단다.
    let (handle, lang) = (app.clone(), lang());
    let _ = app.run_on_main_thread(move || apply_language(&handle, lang));
    first_run_notice(app);
}

type BootError = (MessageDialogKind, String, String);

/// 붙기(계약 1): 서버가 답하면 붙고, 없으면 번들 안 `docent service install` 뒤 30초 기다린다. 개발 실행(번들 밖)은 등록하지 않는다.
fn attach() -> Result<Attached, BootError> {
    let fail = |title: &str, detail: String| (MessageDialogKind::Error, title.to_string(), detail);
    let not_started = tr("mac.start_failed");
    let home = home().ok_or_else(|| fail(not_started, tr("mac.no_home").into()))?;
    let config = fs::read_to_string(docent_home(&home).join("config.json")).ok();
    let env_port = env::var_os("DOCENT_PORT").map(|v| v.to_string_lossy().into_owned());
    let port = policy::port(env_port.as_deref(), config.as_deref(), lang()).map_err(|e| fail(not_started, e))?;
    let base = Url::parse(&format!("http://127.0.0.1:{port}/")).map_err(|e| fail(not_started, e.to_string()))?;
    if let Some(h) = health(&base) {
        return Ok(Attached { base, server_version: h.version, language: h.language });
    }
    let exe = app_exe().map_err(|e| fail(not_started, e))?;
    if policy::bundle_of(&exe).is_none() {
        return Err((MessageDialogKind::Info, tr("mac.server_off").into(), t_with(lang(), "mac.server_off_dev", &[("base", base.as_str())])));
    }
    let docent = exe.with_file_name("docent");
    let out = Command::new(&docent).args(["service", "install"]).output().map_err(|e| fail(tr("mac.service_failed"), format!("{}: {e}", docent.display())))?;
    let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
    if !out.status.success() {
        return Err(fail(tr("mac.service_failed"), said(&out.stderr)));
    }
    // 새 설치는 `docent service install` 이 언어를 정해 config 에 썼다. 서버가 답하기 전 오류도 그 언어로.
    if let Some(lang) = configured_language(&docent_home(&home)) {
        LANG.store(lang as u8, Ordering::SeqCst);
    }
    let started = Instant::now();
    loop {
        if let Some(h) = health(&base) {
            return Ok(Attached { base, server_version: h.version, language: h.language });
        }
        if started.elapsed() >= STARTUP_TIMEOUT {
            let output = [said(&out.stdout), said(&out.stderr)].iter().filter(|s| !s.is_empty()).map(String::as_str).collect::<Vec<_>>().join("\n");
            return Err(fail(tr("mac.start_failed"), t_with(lang(), "mac.start_timeout", &[("base", base.as_str()), ("output", &output)])));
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
    env::current_exe().and_then(fs::canonicalize).map_err(|e| t_with(lang(), "mac.app_exe_failed", &[("error", &e.to_string())]))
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
        .title(title())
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
    app.dialog().message(tr("mac.first_run.detail")).title(tr("mac.first_run.title")).show(|_| {});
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
    if ask(app, title, detail, tr("mac.release_page"), tr("mac.close")) {
        let _ = app.opener().open_url(RELEASE_PAGE, None::<&str>);
    }
}

fn progress(app: &AppHandle, busy: bool) {
    let menus = app.state::<Mutex<Menus>>();
    let menus = menus.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = menus.update.set_text(tr(if busy { "mac.menu.updating" } else { "mac.menu.update" }));
    let _ = menus.update.set_enabled(!busy);
}

fn check_for_updates(app: &AppHandle) {
    if UPDATING.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Err(message) = update(app) {
        offer_release_page(app, tr("mac.update.failed"), &message);
    }
    progress(app, false);
    UPDATING.store(false, Ordering::SeqCst);
}

/// 업데이트 확인(계약 5): 서버 실행 파일이 이 앱 번들 안이면 행 1(`POST /api/update`), 아니면 행 3(번들 안 `docent __app-update`).
fn update(app: &AppHandle) -> Result<(), String> {
    let Some(a) = ATTACHED.get() else {
        say(app, title(), tr("mac.update.preparing"));
        return Ok(());
    };
    let lang = lang();
    let check_failed = |status: u16| t_with(lang, "mac.update.check_http", &[("status", &status.to_string())]);
    let (status, body) = http(reqwest::Method::GET, a.base.join("api/update?fresh=1").map_err(|e| e.to_string())?, None, CHECK_TIMEOUT)?;
    let info: Value = serde_json::from_str(&body).map_err(|_| check_failed(status))?;
    if !(200..300).contains(&status) {
        return Err(info.get("error").and_then(Value::as_str).map_or_else(|| check_failed(status), str::to_string));
    }
    let exe = app_exe()?;
    // 서버는 업데이트나 KeepAlive 로 다시 떴을 수 있으니 판정 직전에 지금 서버의 pid 를 묻는다.
    let server_exe = health(&a.base).and_then(|h| h.pid).and_then(pid_path);
    let row = policy::update_row(server_exe.as_deref(), &exe, lang);
    let latest_note = || t_with(lang, "mac.update.latest", &[("version", RELEASE)]);
    let latest = match policy::update_step(&info, RELEASE, row.as_ref().unwrap_or(&Row::AppOnly), lang)? {
        UpdateStep::Latest => {
            say(app, title(), &latest_note());
            return Ok(());
        }
        UpdateStep::Refuse(reason) => {
            offer_release_page(app, t(lang, "mac.update.cannot_here"), &reason);
            return Ok(());
        }
        UpdateStep::Offer(latest) => latest,
    };
    let row = match row {
        Ok(row) => row,
        Err(reason) => {
            offer_release_page(app, t(lang, "mac.update.cannot_self"), reason);
            return Ok(());
        }
    };
    let detail = t_with(lang, "mac.update.offer_detail", &[("version", RELEASE)]);
    if !ask(app, &t_with(lang, "mac.update.offer_title", &[("version", &latest)]), &detail, t(lang, "mac.update.get"), t(lang, "mac.update.later")) {
        return Ok(());
    }
    progress(app, true);
    match row {
        Row::Server => {
            let (status, body) = http(reqwest::Method::POST, a.base.join("api/update").map_err(|e| e.to_string())?, Some(r#"{"apply":true}"#), APPLY_TIMEOUT)?;
            let reply: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            if !(200..300).contains(&status) || reply.get("restart").is_none() {
                return Err(reply.get("error").and_then(Value::as_str).map_or_else(|| t_with(lang, "mac.update.start_http", &[("status", &status.to_string())]), str::to_string));
            }
            // 교체 실행자가 앱을 닫고 새 앱을 다시 연다.
            app.dialog().message(t(lang, "mac.update.restarting")).title(t_with(lang, "mac.update.switching", &[("version", &latest)])).show(|_| {});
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
                    say(app, title(), &latest_note());
                    Ok(())
                }
                _ => Err(String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or(t(lang, "mac.update.replace_failed")).to_string()),
            }
        }
    }
}

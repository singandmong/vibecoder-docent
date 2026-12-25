//! 새 버전 확인과 설치(`app/update.mjs`, 계획 §3.7 §7, ADR 0089). 웹, 터미널(`docent update`), 텔레그램이 같이 쓴다.
//! 새 버전은 이 저장소의 GitHub 릴리스 `docent-<버전>-<target>.tar.gz`(Windows 는 `.zip`) 한 곳에서만 받는다. GitHub 가 알려 준 sha256 과 맞지 않으면 설치하지 않는다.
//! 설치는 지금 실행 중인 `docent` 파일을 새 파일로 바꾸는 것이다(같은 폴더에 쓴 임시 파일을 이름 바꾸기). 0.x 의 npm 은 없다.
//! 계획 §7 교체 행 1(`.app` 안, DMG)은 `app_update` 가 한다. 여기서는 `.app` 인지 보고 그쪽으로 보낸다.
//! GitHub 클라이언트는 https 리다이렉트만 최대 5번 따른다. `DOCENT_UPDATE_API` 가 있을 때(시험)만 `http://127.0.0.1` 도 허용한다.
//! 첫 요청과 리다이렉트는 같은 주소 검사(`allowed_url`)를 거치고, 받는 본문은 상한까지만 읽는다.
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use docent_core::i18n::{Lang, t, t_with};
use docent_core::js::{JsValue, parse};
use docent_core::version;
use reqwest::Url;
use sha2::{Digest, Sha256};

use crate::App;
use crate::app_update;
use crate::error::{Error, Result};
use crate::jv::{object, s, set};

pub const RELEASE_API: &str = "https://api.github.com/repos/singandmong/vibecoder-docent/releases/latest";
/// 시험판 채널: 초안이 아닌 최근 릴리스 목록(시험판 포함).
pub const PRERELEASE_API: &str = "https://api.github.com/repos/singandmong/vibecoder-docent/releases?per_page=20";
/// 릴리스 자산 주소의 경로 접두(정규화한 뒤 비교한다).
const DOWNLOAD_PATH: &str = "/singandmong/vibecoder-docent/releases/download/";
const CHECK_CACHE: Duration = Duration::from_secs(5 * 60);
const MAX_REDIRECTS: usize = 5;
const MAX_BINARY: u64 = 512 * 1024 * 1024;
/// 릴리스 JSON 응답 상한.
const MAX_API: u64 = 4 * 1024 * 1024;
/// 압축 파일 안에서 찾는 실행 파일 이름.
const EXE_NAME: &str = if cfg!(windows) { "docent.exe" } else { "docent" };

/// 시험판(`1.0.0-rc.N`)을 쓰는 사람은 시험판도 업데이트 대상으로 본다(ADR 0096). 정식 버전은 그대로 정식 릴리스만 본다.
fn is_prerelease(current: &str) -> bool {
    version::parse(current).is_some_and(|v| v.is_prerelease())
}

/// GitHub `prerelease` 표시나 태그(`-rc.N`) 중 하나라도 시험판이면 시험판이다.
fn release_is_pre(r: &JsValue) -> bool {
    r.get("prerelease").truthy() || r.get("tag_name").as_str().is_some_and(|t| is_prerelease(&t.to_utf8_lossy()))
}

/// 릴리스 목록(또는 하나)에서 받을 만한 가장 새 릴리스. 초안과 읽을 수 없는 태그는 건너뛰고, 시험판은 `allow_pre` 일 때만 본다.
fn pick_release(body: &JsValue, allow_pre: bool) -> Option<&JsValue> {
    let items = body.as_array().map(Vec::as_slice).unwrap_or(std::slice::from_ref(body));
    items
        .iter()
        .filter(|r| !r.get("draft").truthy() && (allow_pre || !release_is_pre(r)))
        .filter_map(|r| Some((version::parse(&r.get("tag_name").as_str()?.to_utf8_lossy())?, r)))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, r)| r)
}

/// 릴리스 자산 하나. 주소와 sha256 은 서버 안에만 있고 `/api/update` 응답의 맨 위에는 없다.
#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct Latest {
    pub current: String,
    pub latest: String,
    pub available: bool,
    /// 받을 곳이 이 저장소의 릴리스이고 sha256 이 있을 때만 참이다.
    pub installable: bool,
    /// 설치할 수 없는 이유의 카탈로그 키. 확인 결과를 5분 기억하므로 글 대신 키를 두고 보낼 때 언어를 정한다.
    pub reason_key: Option<&'static str>,
    pub file: Option<Asset>,
    /// macOS 앱 DMG(P5 가 쓴다). 서버가 최신이어도 담는다. 앱은 서버보다 오래됐을 수 있다.
    pub app: Option<Asset>,
    pub app_reason_key: Option<&'static str>,
    pub published_at: JsValue,
}

/// 이 컴퓨터용 릴리스 target. 지원하지 않는 조합은 None.
pub fn target_triple() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        ("linux", "x86_64") => "x86_64-unknown-linux-musl",
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        _ => return None,
    })
}

/// 릴리스 압축 형식. Windows 는 `.zip`, 나머지는 `.tar.gz`(ADR 0089).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    TarGz,
    Zip,
}

pub fn format_for(target: &str) -> Format {
    if target.contains("windows") { Format::Zip } else { Format::TarGz }
}

/// 이 컴퓨터가 받는 압축 형식.
pub fn host_format() -> Format {
    target_triple().map_or(Format::TarGz, format_for)
}

pub fn binary_asset_name(version: &str, target: &str) -> String {
    let extension = match format_for(target) {
        Format::TarGz => "tar.gz",
        Format::Zip => "zip",
    };
    format!("docent-{version}-{target}.{extension}")
}

pub fn app_asset_name(version: &str) -> String {
    format!("Vibecoder-Docent-{version}-macos-universal.dmg")
}

/// `sha256:<64자리 16진>`(대소문자 무관)에서 소문자 16진만.
fn digest_hex(digest: &str) -> Option<String> {
    let hex = digest.get(7..).filter(|_| digest.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("sha256:")))?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hex.to_ascii_lowercase())
}

/// 첫 요청과 리다이렉트가 같이 쓰는 주소 검사(계획 §3.7). https 만 허용하고, 자격 증명이 들어 있으면 거절한다.
/// 시험 모드(`loopback_http`)에서만 `http://127.0.0.1` 도 허용한다.
fn allowed_url(url: &Url, loopback_http: bool) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.scheme() {
        "https" => url.host_str().is_some(),
        "http" => loopback_http && url.host_str() == Some("127.0.0.1"),
        _ => false,
    }
}

/// 릴리스 자산 주소. 정규화한 뒤(`..`, `%2e`, `\` 가 접힌 뒤) github.com 의 이 저장소 릴리스 경로 아래일 때만 믿는다.
/// 시험 모드(`trust_any`)는 `allowed_url` 만 통과하면 된다. 정규화한 주소를 돌려준다.
fn trusted_asset_url(raw: &str, trust_any: bool) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    if !allowed_url(&url, trust_any) {
        return None;
    }
    let github = url.host_str() == Some("github.com") && url.port().is_none() && url.path().starts_with(DOWNLOAD_PATH);
    (trust_any || github).then(|| url.to_string())
}

/// GitHub 릴리스 JSON 을 읽는다. 초안과 읽을 수 없는 태그는 None(호출한 쪽이 502 로 알린다). 시험판은 현재 버전도 시험판일 때만 읽는다.
/// `latest` 는 태그에서 `v` 를 뗀 전체 버전(`1.0.0-rc.6`)이고 자산 이름도 이것으로 만든다.
pub fn parse_release(release: &JsValue, current: &str, trust_any_url: bool, target: Option<&str>) -> Option<Latest> {
    let tag = release.get("tag_name").as_str()?.to_utf8_lossy();
    let latest = tag.trim().strip_prefix('v').unwrap_or(tag.trim()).to_string();
    version::parse(&latest)?;
    if release.get("draft").truthy() || (release_is_pre(release) && !is_prerelease(current)) {
        return None;
    }
    let available = version::is_newer(&latest, current);
    let check = |name: &str| -> std::result::Result<Asset, &'static str> {
        let assets = release.get("assets").as_array().map(Vec::as_slice).unwrap_or_default();
        let asset = assets.iter().find(|a| a.get("name").as_str().is_some_and(|n| n.to_utf8_lossy() == name)).ok_or("server.update.no_asset")?;
        let sha256 = asset.get("digest").as_str().and_then(|d| digest_hex(&d.to_utf8_lossy())).ok_or("server.update.no_digest")?;
        let raw = asset.get("browser_download_url").as_str().map(|u| u.to_utf8_lossy()).unwrap_or_default();
        let url = trusted_asset_url(&raw, trust_any_url).ok_or("server.update.foreign_url")?;
        Ok(Asset { url, sha256 })
    };
    let binary = match target {
        Some(target) => check(&binary_asset_name(&latest, target)),
        None => Err("server.update.no_target"),
    };
    let app = check(&app_asset_name(&latest));
    let reason_key = binary.as_ref().err().copied().filter(|_| available);
    let app_reason_key = app.as_ref().err().copied().filter(|_| available);
    Some(Latest {
        current: current.to_string(),
        available,
        installable: available && reason_key.is_none(),
        reason_key,
        file: binary.ok().filter(|_| available && reason_key.is_none()),
        app_reason_key,
        app: app.ok(),
        published_at: release.get("published_at").clone(),
        latest,
    })
}

/// GitHub 클라이언트(계획 §3.7): https 리다이렉트만 5번까지. `loopback_http` 는 시험용 가짜 서버 때문에 `http://127.0.0.1` 도 허용하고 환경 프록시를 쓰지 않는다.
fn client(loopback_http: bool, timeout: Duration, lang: Lang) -> Result<reqwest::Client> {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        // previous 에는 처음 요청이 들어 있어서 지금 따라가려는 리다이렉트는 previous.len() 번째다.
        if attempt.previous().len() > MAX_REDIRECTS {
            return attempt.error(t(lang, "server.update.too_many_redirects"));
        }
        if allowed_url(attempt.url(), loopback_http) { attempt.follow() } else { attempt.error(t(lang, "server.update.redirect_not_https")) }
    });
    let mut builder = reqwest::Client::builder().redirect(policy).timeout(timeout).user_agent("vibecoder-docent");
    if loopback_http {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|_| Error::new(502, t(lang, "server.update.no_client")))
}

/// 본문을 `cap` 바이트까지만 읽는다. 넘으면 오류다(전부 받은 뒤에 자르지 않는다).
async fn read_capped(mut response: reqwest::Response, cap: u64, lang: Lang) -> std::result::Result<Vec<u8>, String> {
    let too_big = || t(lang, "server.update.too_big").to_string();
    if response.content_length().is_some_and(|n| n > cap) {
        return Err(too_big());
    }
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| failure(&e, lang))? {
        if out.len() as u64 + chunk.len() as u64 > cap {
            return Err(too_big());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// 요청 실패의 짧은 이유(시간 초과, 연결 실패).
fn failure(e: &reqwest::Error, lang: Lang) -> String {
    t(lang, if e.is_timeout() { "server.update.timeout" } else { "server.update.connect_failed" }).to_string()
}

/// `DOCENT_UPDATE_API` 가 있으면 시험이다(가짜 GitHub). 서버와 `docent update` 가 같은 값을 쓴다.
pub fn test_mode() -> bool {
    std::env::var("DOCENT_UPDATE_API").is_ok_and(|v| !v.is_empty())
}

static CACHE: Mutex<Option<(Instant, String, Latest)>> = Mutex::new(None);

/// 가장 새 릴리스를 확인한다. 현재 버전이 시험판이면 시험판 포함 목록(`releases?per_page=20`)에서, 아니면 `releases/latest`(정식)에서 고른다.
/// 같은 주소, 채널, 버전의 결과는 5분 동안 다시 쓴다(`fresh` 면 건너뛴다). 오류 글은 `lang`.
pub async fn check_latest(current: &str, fresh: bool, lang: Lang) -> Result<Latest> {
    let pre = is_prerelease(current);
    let default_api = if pre { PRERELEASE_API } else { RELEASE_API };
    let api = std::env::var("DOCENT_UPDATE_API").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default_api.to_string());
    let target = target_triple();
    let trust_any_url = api != default_api;
    let key = format!("{api}|{}|{current}|{}", if pre { "pre" } else { "stable" }, target.unwrap_or(""));
    if !fresh {
        let cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, _, value)) = cache.as_ref().filter(|(at, k, _)| *k == key && at.elapsed() < CHECK_CACHE) {
            return Ok(value.clone());
        }
    }
    let unreachable = |why: &str| Error::new(502, t_with(lang, "server.update.unreachable", &[("why", why)]));
    let url = Url::parse(&api).ok().filter(|url| allowed_url(url, trust_any_url)).ok_or_else(|| unreachable(t(lang, "server.update.bad_api")))?;
    let response = client(trust_any_url, Duration::from_secs(10), lang)?
        .get(url)
        .header("accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| unreachable(&failure(&e, lang)))?;
    if !response.status().is_success() {
        return Err(Error::new(502, t_with(lang, "server.update.http", &[("status", &response.status().as_u16().to_string())])));
    }
    let body = read_capped(response, MAX_API, lang).await.map_err(|why| unreachable(&why))?;
    let release = parse(&String::from_utf8_lossy(&body)).unwrap_or(JsValue::Null);
    let value = pick_release(&release, pre)
        .and_then(|release| parse_release(release, current, trust_any_url, target))
        .ok_or_else(|| Error::new(502, t(lang, "server.update.no_release")))?;
    *CACHE.lock().unwrap_or_else(PoisonError::into_inner) = Some((Instant::now(), key, value.clone()));
    Ok(value)
}

// ───────── 설치 ─────────

static EXE: LazyLock<Option<PathBuf>> = LazyLock::new(|| std::env::current_exe().and_then(|p| p.canonicalize()).ok());

/// 시작할 때 정규화한 실행 파일 경로를 잡아 둔다(Linux 에서 파일이 바뀐 뒤 `/proc/self/exe (deleted)` 가 되는 것에 대비, 계획 §7).
pub fn capture_exe() -> Option<&'static Path> {
    EXE.as_deref()
}

/// Windows 는 실행 중인 파일을 덮을 수 없어 옛 파일을 `docent.exe.old` 로 비켜 놓는다.
#[cfg(windows)]
fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// 지난 업데이트가 남긴 `docent.exe.old` 를 지운다(Windows 만. 시작할 때 부른다. 못 지워도 그대로 둔다).
pub fn remove_stale_old() {
    #[cfg(windows)]
    if let Some(exe) = capture_exe() {
        let _ = std::fs::remove_file(old_path(exe));
    }
}

pub(crate) fn writable(dir: &Path) -> bool {
    tempfile::Builder::new().prefix(".docent-write-test-").tempfile_in(dir).is_ok()
}

/// cargo 가 만든 빌드 폴더 안인가. `CACHEDIR.TAG` 는 백업 제외용으로 다른 도구도 두므로 cargo 가 쓴 내용일 때만 센다.
fn in_cargo_target(exe: &Path) -> bool {
    exe.ancestors().skip(1).any(|dir| std::fs::read_to_string(dir.join("CACHEDIR.TAG")).is_ok_and(|tag| tag.contains("created by cargo")))
}

/// 계획 §7 `canInstall` 의 단독 실행 파일 규칙(자기 파일 바꾸기). cargo 빌드 폴더 안이 아니고(`allow_target` 이 있는 시험만 예외) 그 폴더에 쓸 수 있을 때만 참이다.
/// `.app` 안은 실행 파일만 바꾸면 서명이 깨지므로 늘 거짓이다. `.app` 은 `app_update` 의 DMG 교체 규칙(`app_update::target_ok`)을 따른다.
pub fn can_install(exe: &Path, allow_target: bool) -> bool {
    let in_app = exe.components().any(|c| matches!(c, Component::Normal(n) if n.to_str().is_some_and(|n| n.ends_with(".app"))));
    !in_app && (allow_target || !in_cargo_target(exe)) && exe.parent().is_some_and(writable)
}

/// 지금 이 서버나 명령이 자기 파일을 바꿀 수 있으면 그 경로. 빌드 폴더 예외(`DOCENT_ALLOW_TARGET_UPDATE=1`)는 시험 모드(`DOCENT_UPDATE_API`)일 때만 듣는다.
pub fn installable_exe() -> Option<PathBuf> {
    let allow = test_mode() && std::env::var("DOCENT_ALLOW_TARGET_UPDATE").as_deref() == Ok("1");
    capture_exe().filter(|exe| can_install(exe, allow)).map(Path::to_path_buf)
}

/// `installable_exe` 는 폴더에 임시 파일을 만들어 보므로 비동기 처리기 안에서는 막는 작업 스레드에서 부른다.
async fn installable_exe_blocking() -> Option<PathBuf> {
    tokio::task::spawn_blocking(installable_exe).await.ok().flatten()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 실행 파일 압축(수십 MB)을 받는 전체 시간 제한.
pub(crate) const BINARY_TIMEOUT: Duration = Duration::from_secs(60);

/// `timeout` 은 연결부터 본문 끝까지의 전체 시간 제한이다(실행 파일은 `BINARY_TIMEOUT`, 앱 DMG 는 더 길다).
pub(crate) async fn download(url: &str, loopback_http: bool, timeout: Duration, lang: Lang) -> std::result::Result<Vec<u8>, String> {
    let url = Url::parse(url).ok().filter(|url| allowed_url(url, loopback_http)).ok_or_else(|| t(lang, "server.update.https_only").to_string())?;
    let response = client(loopback_http, timeout, lang).map_err(|e| e.message)?.get(url).send().await.map_err(|e| failure(&e, lang))?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    read_capped(response, MAX_BINARY, lang).await
}

/// 항목 하나의 실행 파일 후보를 모은다. 두 번째 후보는 거절한다.
fn keep_binary(found: &mut Option<Vec<u8>>, reader: &mut impl Read, lang: Lang) -> std::result::Result<(), String> {
    if found.is_some() {
        return Err(t_with(lang, "server.update.archive_dup", &[("name", EXE_NAME)]));
    }
    let mut bytes = Vec::new();
    reader.take(MAX_BINARY + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BINARY {
        return Err(t(lang, "server.update.archive_big").to_string());
    }
    *found = Some(bytes);
    Ok(())
}

fn escape(lang: Lang) -> String {
    t(lang, "server.update.archive_escape").to_string()
}

fn special(lang: Lang) -> String {
    t(lang, "server.update.archive_special").to_string()
}

fn extract_tar(archive: &[u8], lang: Lang) -> std::result::Result<Option<Vec<u8>>, String> {
    let mut found = None;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() || kind.is_character_special() || kind.is_block_special() || kind.is_fifo() {
            return Err(special(lang));
        }
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        if path.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_))) {
            return Err(escape(lang));
        }
        if kind.is_file() && path.file_name().is_some_and(|n| n == EXE_NAME) {
            keep_binary(&mut found, &mut entry, lang)?;
        }
    }
    Ok(found)
}

fn extract_zip(archive: &[u8], lang: Lang) -> std::result::Result<Option<Vec<u8>>, String> {
    let mut found = None;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(|e| e.to_string())?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|e| e.to_string())?;
        if entry.enclosed_name().is_none() {
            return Err(escape(lang));
        }
        // 파일 종류 비트: 0 은 모름, 0o100000 은 일반 파일, 0o040000 은 폴더. 심볼릭 링크(0o120000)와 장치는 거절한다.
        if entry.is_symlink() || entry.unix_mode().is_some_and(|mode| !matches!(mode & 0o170_000, 0 | 0o100_000 | 0o040_000)) {
            return Err(special(lang));
        }
        let ours = entry.name().is_ok_and(|name| Path::new(&*name).file_name().is_some_and(|n| n == EXE_NAME));
        if entry.is_file() && ours {
            keep_binary(&mut found, &mut entry, lang)?;
        }
    }
    Ok(found)
}

/// Windows 는 대상 파일을 백신, 인덱서가 잠시 잡고 있으면 이름 바꾸기가 실패한다(ADR 0062, `store.rs` 와 같은 코드 목록). 잠금은 곧 풀린다.
fn locked(e: &std::io::Error) -> bool {
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_BUSY
    cfg!(windows) && (e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error().is_some_and(|c| [5, 32, 33, 170].contains(&c)))
}

const LOCK_RETRIES: u64 = 20;

fn lock_wait(attempt: u64) {
    std::thread::sleep(Duration::from_millis(10 + attempt * 10));
}

#[cfg(windows)]
fn retry_locked<T>(mut op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut attempt = 0;
    loop {
        match op() {
            Err(e) if locked(&e) && attempt < LOCK_RETRIES => {
                lock_wait(attempt);
                attempt += 1;
            }
            other => return other,
        }
    }
}

/// 압축 파일 안의 실행 파일을 꺼내 `exe` 자리를 바꾼다. 경로를 벗어나거나 링크인 항목이 하나라도 있거나 실행 파일이 없거나 둘 이상이면 아무것도 바꾸지 않는다.
/// `signed` 면 macOS 에서 릴리스 인증서로 서명된 파일만 받는다. 시험용 주소로 받은 파일에는 서명이 없다.
fn replace_exe(archive: &[u8], format: Format, exe: &Path, signed: bool, lang: Lang) -> std::result::Result<(), String> {
    let found = match format {
        Format::TarGz => extract_tar(archive, lang)?,
        Format::Zip => extract_zip(archive, lang)?,
    };
    let bytes = found.ok_or_else(|| t_with(lang, "server.update.archive_missing", &[("name", EXE_NAME)]))?;
    let dir = exe.parent().ok_or_else(|| t(lang, "server.update.exe_dir").to_string())?;
    let mut tmp = tempfile::Builder::new().prefix(".docent-update-").tempfile_in(dir).map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut tmp, &bytes).map_err(|e| e.to_string())?;
    tmp.as_file().sync_all().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    tmp.as_file().set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    if signed && !crate::app_update::cli_signed(tmp.path()) {
        return Err(t(lang, "server.app_update.no_signature").into());
    }
    #[cfg(not(target_os = "macos"))]
    let _ = signed;
    // Unix 는 실행 중인 파일 위로 이름 바꾸기가 되고 프로세스는 옛 파일을 계속 쓴다. Windows 는 실행 중인 파일을 먼저 비켜 놓는다.
    #[cfg(windows)]
    let aside = {
        let aside = old_path(exe);
        let _ = std::fs::remove_file(&aside);
        retry_locked(|| std::fs::rename(exe, &aside)).map_err(|e| e.to_string())?;
        aside
    };
    let mut attempt = 0;
    let persisted = loop {
        match tmp.persist(exe) {
            Ok(_) => break Ok(()),
            Err(e) if locked(&e.error) && attempt < LOCK_RETRIES => {
                tmp = e.file;
                lock_wait(attempt);
                attempt += 1;
            }
            Err(e) => break Err(e.error.to_string()),
        }
    };
    #[cfg(windows)]
    if let Err(why) = &persisted {
        // 새 파일을 못 놓았으면 옛 파일을 제자리로 돌린다. 이것도 못 하면 옛 파일이 어디 있는지 알린다.
        return Err(match retry_locked(|| std::fs::rename(&aside, exe)) {
            Ok(()) => why.clone(),
            Err(back) => t_with(lang, "server.update.restore_failed", &[("why", why.as_str()), ("back", &back.to_string()), ("aside", &aside.display().to_string())]),
        });
    }
    persisted
}

/// 릴리스 파일을 받아 sha256 을 확인하고 `exe` 자리를 바꾼다. 확인이 어긋나면 설치하지 않는다. 오류 글은 `lang`.
pub async fn install_release(url: &str, sha256: &str, exe: &Path, loopback_http: bool, format: Format, lang: Lang) -> Result<()> {
    let bytes = download(url, loopback_http, BINARY_TIMEOUT, lang).await.map_err(|why| Error::new(502, t_with(lang, "server.update.download_failed", &[("why", &why)])))?;
    if hex(&Sha256::digest(&bytes)) != sha256 {
        return Err(Error::new(502, t(lang, "server.update.sha_mismatch")));
    }
    let exe = exe.to_path_buf();
    let done = tokio::task::spawn_blocking(move || replace_exe(&bytes, format, &exe, !loopback_http, lang)).await.map_err(|_| Error::new(500, t(lang, "server.update.install_unfinished")))?;
    done.map_err(|why| Error::new(500, t_with(lang, "server.update.install_failed", &[("why", &why)])))
}

/// 서비스 관리자(launchd, systemd)가 이 프로세스를 다시 띄워 주는가(ADR 0089: `DOCENT_SUPERVISED` 또는 `INVOCATION_ID`).
pub fn supervised() -> bool {
    let set = |name: &str| std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0");
    set("DOCENT_SUPERVISED") || std::env::var("INVOCATION_ID").is_ok_and(|v| !v.is_empty())
}

/// 이 서버가 곧 끝난 뒤 새 파일로 다시 켜지게 한다. 관리자가 있으면 그쪽에 맡기고, 없으면 떨어진 `docent __respawn` 이 이 프로세스가 끝나기를 기다렸다 서버를 켠다.
/// 호출한 쪽이 이어서 서버를 끝내야 한다. 반환: `"supervisor"` 또는 `"respawn"`.
fn schedule_restart(port: u16, exe: &Path) -> &'static str {
    if supervised() {
        return "supervisor";
    }
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["__respawn", "--wait-pid"]).arg(std::process::id().to_string()).args(["--port", &port.to_string()]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: fork 뒤 exec 앞에서 setsid 만 부른다(async-signal-safe). 서버의 프로세스 그룹과 세션 밖에서 돈다.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0000_0008 | 0x0800_0000);
    // 0.x 처럼 못 띄워도 알리지 않는다. 설치는 끝났고 사용자가 `docent start` 로 켤 수 있다.
    let _ = cmd.spawn();
    "respawn"
}

/// 응답을 보낸 뒤 서버가 신호를 받았을 때와 같은 정리 순서로 끝나게 한다(`server.rs` 의 종료 기다림이 이 알림도 듣는다).
fn shutdown_soon(app: &App) {
    let shutdown: Arc<tokio::sync::Notify> = app.shutdown.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        shutdown.notify_one();
    });
}

static UPDATING: AtomicBool = AtomicBool::new(false);

/// 업데이트가 진행 중인가(휴지통 감시가 건너뛴다). 설치가 끝난 뒤에도 서버가 내려갈 때까지 참이다.
pub(crate) fn updating() -> bool {
    UPDATING.load(Ordering::SeqCst)
}

/// 업데이트 한 번의 독점권. 버려지면(취소, 패닉 포함) 풀린다. 설치가 끝난 뒤에는 서버가 곧 내려가므로 풀지 않는다.
struct Busy {
    release: bool,
}

impl Busy {
    fn take() -> Option<Self> {
        (!UPDATING.swap(true, Ordering::SeqCst)).then_some(Self { release: true })
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        if self.release {
            UPDATING.store(false, Ordering::SeqCst);
        }
    }
}

/// 설치 본체. HTTP 와 텔레그램 봇이 같이 쓴다. 누가 불렀는지는 호출한 쪽이 확인한다.
/// `expect` 가 있으면 지금 최신이 그 버전일 때만 설치한다.
pub async fn perform(app: &App, expect: Option<&str>) -> Result<JsValue> {
    let lang = app.store.lang();
    let mut busy = Busy::take().ok_or_else(|| Error::new(409, t(lang, "server.update.busy")))?;
    install_latest(app, expect, &mut busy, lang).await
}

async fn install_latest(app: &App, expect: Option<&str>, busy: &mut Busy, lang: Lang) -> Result<JsValue> {
    if let Some(bundle) = app_update::running_bundle() {
        return install_app(app, expect, busy, bundle, lang).await;
    }
    let Some(exe) = installable_exe_blocking().await else { return Err(Error::new(403, t(lang, "server.update.not_installable"))) };
    let latest = check_latest(docent_core::RELEASE, true, lang).await?;
    if !latest.available || expect.is_some_and(|e| e != latest.latest) {
        return Ok(object([("updated", JsValue::Bool(false)), ("current", s(docent_core::RELEASE)), ("latest", s(&latest.latest))]));
    }
    let Some(file) = latest.file.as_ref().filter(|_| latest.installable) else {
        return Err(Error::new(409, t(lang, latest.reason_key.unwrap_or("server.update.no_asset"))));
    };
    install_release(&file.url, &file.sha256, &exe, test_mode(), host_format(), lang).await?;
    busy.release = false;
    let port = app.settings.port;
    let restart = tokio::task::spawn_blocking(move || schedule_restart(port, &exe)).await.unwrap_or("respawn");
    shutdown_soon(app);
    Ok(object([("updated", JsValue::Bool(true)), ("from", s(docent_core::RELEASE)), ("to", s(&latest.latest)), ("restart", s(restart))]))
}

/// 행 1: 서버 실행 파일이 `.app` 안이면 DMG 로 앱 전체를 바꾼다. 실행자를 띄운 뒤 `restart: "supervisor"` 로 답하고, 실행자가 2초(`GRACE`) 뒤 서비스를 내린다.
async fn install_app(app: &App, expect: Option<&str>, busy: &mut Busy, bundle: PathBuf, lang: Lang) -> Result<JsValue> {
    if let Some(reason) = app_update::block_reason(&bundle).await {
        return Err(Error::new(403, t(lang, reason)));
    }
    let latest = check_latest(docent_core::RELEASE, true, lang).await?;
    if !latest.available || expect.is_some_and(|e| e != latest.latest) {
        return Ok(object([("updated", JsValue::Bool(false)), ("current", s(docent_core::RELEASE)), ("latest", s(&latest.latest))]));
    }
    let asset = latest.app.as_ref().ok_or_else(|| Error::new(409, t(lang, latest.app_reason_key.unwrap_or("server.app_update.no_asset"))))?;
    app_update::start_server_row(bundle, asset, &latest.latest, app.settings.port, lang).await?;
    busy.release = false;
    Ok(object([("updated", JsValue::Bool(true)), ("from", s(docent_core::RELEASE)), ("to", s(&latest.latest)), ("restart", s("supervisor"))]))
}

/// `POST /api/update {apply:true}`. 이 컴퓨터의 주소로 연 화면만 설치할 수 있다. 권한 검사가 먼저다.
pub async fn apply(app: &App, local: bool) -> Result<JsValue> {
    if !local {
        return Err(Error::new(403, t(app.store.lang(), "server.update.local_only")));
    }
    perform(app, None).await
}

/// `GET /api/update`. 응답에는 받을 주소와 sha256 을 담지 않는다(서버 안에만 있다). 이유 글은 지금 언어.
pub async fn status(app: &App, local: bool, fresh: bool) -> Result<JsValue> {
    let lang = app.store.lang();
    let latest = check_latest(docent_core::RELEASE, fresh, lang).await?;
    // `.app` 안(행 1)은 DMG 자산과 `.app` 위치 규칙으로 판정한다(계획 §7). 응답 모양은 같다.
    let bundle = app_update::running_bundle();
    let (installable, reason) = if bundle.is_some() { (latest.available && latest.app.is_some(), latest.app_reason_key) } else { (latest.installable, latest.reason_key) };
    let block = if !latest.available {
        None
    } else if !local {
        Some("server.update.local_only")
    } else if let Some(bundle) = &bundle {
        app_update::block_reason(bundle).await
    } else if installable_exe_blocking().await.is_none() {
        Some("server.update.not_installable")
    } else {
        None
    };
    let mut out = object([
        ("current", s(&latest.current)),
        ("latest", s(&latest.latest)),
        ("available", JsValue::Bool(latest.available)),
        ("installable", JsValue::Bool(installable)),
    ]);
    if let Some(reason) = block.or(reason) {
        set(&mut out, "reason", s(t(lang, reason)));
    }
    if let Some(app_asset) = &latest.app {
        set(&mut out, "app", object([("url", s(&app_asset.url)), ("sha256", s(&app_asset.sha256))]));
    }
    if let Some(reason) = latest.app_reason_key {
        set(&mut out, "appReason", s(t(lang, reason)));
    }
    if latest.published_at != JsValue::Undefined {
        set(&mut out, "publishedAt", latest.published_at.clone());
    }
    set(&mut out, "canInstall", JsValue::Bool(installable && block.is_none()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::Write;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const TARGET: &str = "aarch64-apple-darwin";
    const FORMATS: [Format; 2] = [Format::TarGz, Format::Zip];

    fn sha(bytes: &[u8]) -> String {
        hex(&Sha256::digest(bytes))
    }

    /// `docent-<ver>-<target>.<확장자>` 하나짜리 릴리스 JSON. `url` 은 자산 주소.
    fn release(tag: &str, url: &str, digest: Option<&str>, extra: &str) -> JsValue {
        let version = tag.trim_start_matches('v');
        let digest = digest.map_or("null".to_string(), |d| format!("\"sha256:{d}\""));
        let url = url.replace('\\', "\\\\");
        let json = format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"published_at":"2026-10-18T00:00:00Z","assets":[{{"name":"{}","digest":{digest},"browser_download_url":"{url}"}}]{extra}}}"#,
            binary_asset_name(version, TARGET)
        );
        parse(&json).unwrap()
    }

    fn ok_url(tag: &str) -> String {
        format!("https://github.com{DOWNLOAD_PATH}{tag}/{}", binary_asset_name(tag.trim_start_matches('v'), TARGET))
    }

    #[test]
    fn a_candidate_user_sees_the_newest_non_draft_release_including_candidates_and_a_release_user_only_releases() {
        let sum = sha(b"x");
        let list = |tags: &[(&str, bool, bool)]| {
            let items: Vec<String> = tags
                .iter()
                .map(|(tag, pre, draft)| {
                    let v = tag.trim_start_matches('v');
                    format!(r#"{{"tag_name":"{tag}","draft":{draft},"prerelease":{pre},"assets":[{{"name":"{}","digest":"sha256:{sum}","browser_download_url":"{}"}}]}}"#, binary_asset_name(v, TARGET), ok_url(tag))
                })
                .collect();
            parse(&format!("[{}]", items.join(","))).unwrap()
        };
        let body = list(&[("v1.0.0-rc.9", true, false), ("v1.0.0-rc.10", true, false), ("v1.0.0-rc.11", true, true), ("v0.30.0", false, false)]);
        let tag = |r: Option<&JsValue>| r.map(|r| r.get("tag_name").as_str().unwrap().to_utf8_lossy());
        assert_eq!(tag(pick_release(&body, true)).as_deref(), Some("v1.0.0-rc.10"), "10 beats 9 as a number and drafts are skipped");
        assert_eq!(tag(pick_release(&body, false)).as_deref(), Some("v0.30.0"));
        let rc10 = parse_release(pick_release(&body, true).unwrap(), "1.0.0-rc.5", false, Some(TARGET)).unwrap();
        assert_eq!((rc10.latest.as_str(), rc10.available, rc10.installable), ("1.0.0-rc.10", true, true), "asset name is built from the full tag version");
        let one = release("v1.0.0-rc.6", &ok_url("v1.0.0-rc.6"), Some(&sum), r#","prerelease":true"#);
        assert!(parse_release(&one, "1.0.0", false, Some(TARGET)).is_none(), "a release user never reads a candidate");
        assert!(!parse_release(&one, "1.0.0-rc.6", false, Some(TARGET)).unwrap().available);
        assert!(pick_release(&one, true).is_some(), "the test API may answer with a single object");
        assert!(is_prerelease("1.0.0-rc.5") && !is_prerelease("1.0.0"));
        let mislabeled = release("v1.0.1-rc.1", &ok_url("v1.0.1-rc.1"), Some(&sum), "");
        assert!(parse_release(&mislabeled, "1.0.0", false, Some(TARGET)).is_none(), "a candidate tag is a candidate even when GitHub's prerelease flag is false");
        assert!(pick_release(&mislabeled, false).is_none());
    }

    #[test]
    fn windows_gets_a_zip_and_everything_else_a_tar_gz() {
        assert_eq!(binary_asset_name("1.0.0", "x86_64-pc-windows-msvc"), "docent-1.0.0-x86_64-pc-windows-msvc.zip");
        assert_eq!(binary_asset_name("1.0.0", "aarch64-apple-darwin"), "docent-1.0.0-aarch64-apple-darwin.tar.gz");
        assert_eq!(binary_asset_name("1.0.0", "x86_64-unknown-linux-musl"), "docent-1.0.0-x86_64-unknown-linux-musl.tar.gz");
        assert_eq!((format_for("x86_64-pc-windows-msvc"), format_for("aarch64-apple-darwin")), (Format::Zip, Format::TarGz));
    }

    #[test]
    fn a_newer_release_is_installable_only_with_this_repositorys_file_and_its_sha256() {
        let sum = sha(b"x");
        let ok = parse_release(&release("v0.30.0", &ok_url("v0.30.0"), Some(&sum), ""), "0.29.2", false, Some(TARGET)).unwrap();
        assert_eq!((ok.available, ok.installable), (true, true));
        assert_eq!(ok.file.as_ref().map(|f| f.sha256.as_str()), Some(sum.as_str()));
        let no_digest = parse_release(&release("v0.30.0", &ok_url("v0.30.0"), None, ""), "0.29.2", false, Some(TARGET)).unwrap();
        assert_eq!((no_digest.available, no_digest.installable), (true, false));
        assert!(t(Lang::Ko, no_digest.reason_key.unwrap()).contains("sha256"));
        let elsewhere = parse_release(&release("v0.30.0", "https://evil.example/x.tar.gz", Some(&sum), ""), "0.29.2", false, Some(TARGET)).unwrap();
        assert!(!elsewhere.installable, "a file outside the project's release downloads is refused");
        let trusted = parse_release(&release("v0.30.0", "http://127.0.0.1:1/x.tar.gz", Some(&sum), ""), "0.29.2", true, Some(TARGET)).unwrap();
        assert!(trusted.installable, "DOCENT_UPDATE_API (tests) trusts loopback http");
        let same = parse_release(&release("v0.30.0", &ok_url("v0.30.0"), Some(&sum), ""), "0.30.0", false, Some(TARGET)).unwrap();
        assert_eq!((same.available, same.installable, same.file), (false, false, None));
        let pre = parse_release(&release("v0.30.0", &ok_url("v0.30.0"), Some(&sum), r#","prerelease":true"#), "0.29.2", false, Some(TARGET));
        assert!(pre.is_none());
        let other_platform = parse_release(&release("v0.30.0", &ok_url("v0.30.0"), Some(&sum), ""), "0.29.2", false, Some("x86_64-pc-windows-msvc")).unwrap();
        assert_eq!((other_platform.installable, other_platform.reason_key), (false, Some("server.update.no_asset")));
        assert!(parse_release(&JsValue::Null, "0.29.2", false, Some(TARGET)).is_none());
    }

    #[test]
    fn asset_addresses_are_checked_after_normalizing_not_as_text() {
        let sum = sha(b"x");
        let base = format!("https://github.com{DOWNLOAD_PATH}v0.30.0/");
        let name = binary_asset_name("0.30.0", TARGET);
        for bad in [
            format!("{base}../../../../other/repo/releases/download/v0.30.0/{name}"),
            format!("{base}%2e%2e/%2e%2e/%2e%2e/%2e%2e/other/x"),
            format!("{base}..\\..\\..\\..\\other\\x"),
            format!("https://user:pw@github.com{DOWNLOAD_PATH}v0.30.0/{name}"),
            format!("https://github.com.evil.example{DOWNLOAD_PATH}v0.30.0/{name}"),
            format!("https://github.com:8443{DOWNLOAD_PATH}v0.30.0/{name}"),
            format!("http://github.com{DOWNLOAD_PATH}v0.30.0/{name}"),
            "not a url".to_string(),
        ] {
            let latest = parse_release(&release("v0.30.0", &bad, Some(&sum), ""), "0.29.2", false, Some(TARGET)).unwrap();
            assert!(!latest.installable, "{bad}");
        }
        assert!(parse_release(&release("v0.30.0", &format!("https://github.com:443{DOWNLOAD_PATH}v0.30.0/{name}"), Some(&sum), ""), "0.29.2", false, Some(TARGET)).unwrap().installable, "the default port is no port");
    }

    #[test]
    fn allowed_url_is_https_only_and_loopback_http_only_in_test_mode() {
        let url = |text: &str| Url::parse(text).unwrap();
        assert!(allowed_url(&url("https://github.com/x"), false));
        assert!(!allowed_url(&url("http://github.com/x"), false));
        assert!(!allowed_url(&url("http://127.0.0.1:1/x"), false));
        assert!(allowed_url(&url("http://127.0.0.1:1/x"), true));
        assert!(!allowed_url(&url("http://evil.example/x"), true), "test mode only opens loopback");
        assert!(!allowed_url(&url("https://user@github.com/x"), true));
        assert!(!allowed_url(&url("ftp://github.com/x"), true));
    }

    fn tar_archive(entries: &[(&str, &[u8], tar::EntryType)]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (name, body, kind) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*kind);
            header.set_size(if kind.is_file() { body.len() as u64 } else { 0 });
            header.set_mode(0o644);
            // `append_data` 는 `..` 를 거절하므로 이름을 헤더에 직접 쓴다.
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            if !kind.is_file() {
                header.as_gnu_mut().unwrap().linkname[..4].copy_from_slice(b"/bin");
            }
            header.set_cksum();
            tar.append(&header, if kind.is_file() { *body } else { &[][..] }).unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar.into_inner().unwrap()).unwrap();
        gz.finish().unwrap()
    }

    fn zip_archive(entries: &[(&str, &[u8], tar::EntryType)]) -> Vec<u8> {
        let options = zip::write::SimpleFileOptions::default();
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body, kind) in entries {
            if kind.is_symlink() {
                zip.add_symlink(*name, "/bin/sh", options).unwrap();
            } else {
                zip.start_file(*name, options).unwrap();
                zip.write_all(body).unwrap();
            }
        }
        zip.finish().unwrap().into_inner()
    }

    /// 두 형식 모두 같은 항목으로 만든다. 항목은 (이름, 내용, 종류).
    fn archive(format: Format, entries: &[(&str, &[u8])]) -> Vec<u8> {
        pack(format, &entries.iter().map(|(n, b)| (*n, *b, tar::EntryType::Regular)).collect::<Vec<_>>())
    }

    fn pack(format: Format, entries: &[(&str, &[u8], tar::EntryType)]) -> Vec<u8> {
        match format {
            Format::TarGz => tar_archive(entries),
            Format::Zip => zip_archive(entries),
        }
    }

    /// 경로마다 (상태, Location, 본문)을 돌려주는 가짜 서버. 주소(`http://127.0.0.1:port`)를 돌려준다.
    async fn fake_server(routes: HashMap<String, (u16, Option<String>, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let routes = routes.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let path = head.split(' ').nth(1).unwrap_or("/").to_string();
                    let (status, location, body) = routes.get(&path).cloned().unwrap_or((404, None, vec![]));
                    let location = location.map(|l| format!("Location: {l}\r\n")).unwrap_or_default();
                    let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                });
            }
        });
        base
    }

    fn temp_exe(dir: &Path) -> PathBuf {
        let exe = dir.join(EXE_NAME);
        std::fs::write(&exe, b"old binary").unwrap();
        exe
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()
    }

    #[tokio::test]
    async fn a_download_that_does_not_match_its_sha256_is_never_installed() {
        for format in FORMATS {
            let dir = tempfile::tempdir().unwrap();
            let exe = temp_exe(dir.path());
            let good = archive(format, &[("docent-1.0.0/docent", b"new binary"), ("docent-1.0.0/docent.exe", b"new binary")]);
            let base = fake_server(HashMap::from([("/ok".to_string(), (200, None, good.clone())), ("/bad".to_string(), (200, None, b"tampered".to_vec()))])).await;
            let err = install_release(&format!("{base}/bad"), &sha(&good), &exe, true, format, Lang::Ko).await.unwrap_err();
            assert!(err.message.contains("sha256"), "{}", err.message);
            assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");
            install_release(&format!("{base}/ok"), &sha(&good), &exe, true, format, Lang::Ko).await.unwrap();
            assert_eq!(std::fs::read(&exe).unwrap(), b"new binary", "{format:?}");
            #[cfg(unix)]
            assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&exe).unwrap().permissions()) & 0o111, 0o111, "the new file is executable");
            let left = leftovers(dir.path());
            assert_eq!(left.len(), if cfg!(windows) { 2 } else { 1 }, "no temp file is left behind: {left:?}");
            assert_eq!(install_release(&format!("{base}/missing"), &sha(&good), &exe, true, format, Lang::Ko).await.unwrap_err().status, 502);
            assert!(install_release(&format!("{base}/ok"), &sha(&good), &exe, false, format, Lang::Ko).await.is_err(), "plain http is refused outside tests");
            assert!(install_release("http://evil.example/x", &sha(&good), &exe, true, format, Lang::Ko).await.is_err(), "test mode opens loopback only");
        }
    }

    #[tokio::test]
    async fn an_archive_that_is_unsafe_or_has_no_single_binary_changes_nothing() {
        for format in FORMATS {
            let dir = tempfile::tempdir().unwrap();
            let exe = temp_exe(dir.path());
            let mut cases: Vec<(&str, Vec<u8>)> = vec![
                ("escape", archive(format, &[(EXE_NAME, b"new"), ("../evil", b"x")])),
                ("no binary", archive(format, &[("README", b"x")])),
                ("two binaries", archive(format, &[(EXE_NAME, b"one"), (&format!("other/{EXE_NAME}"), b"two")])),
                ("symlink entry", pack(format, &[(EXE_NAME, b"new", tar::EntryType::Regular), ("link", b"", tar::EntryType::Symlink)])),
            ];
            if format == Format::TarGz {
                cases.push(("hard link entry", pack(format, &[(EXE_NAME, b"new", tar::EntryType::Regular), ("link", b"", tar::EntryType::Link)])));
            }
            for (what, bytes) in cases {
                let base = fake_server(HashMap::from([("/a".to_string(), (200, None, bytes.clone()))])).await;
                let err = install_release(&format!("{base}/a"), &sha(&bytes), &exe, true, format, Lang::Ko).await.unwrap_err();
                assert_eq!(err.status, 500, "{format:?} {what}: {}", err.message);
                assert_eq!(std::fs::read(&exe).unwrap(), b"old binary", "{format:?} {what}");
            }
            assert_eq!(leftovers(dir.path()).len(), 1, "no temp file is left behind");
        }
    }

    #[tokio::test]
    async fn the_download_follows_five_redirects_and_no_more() {
        let body = archive(Format::TarGz, &[(EXE_NAME, b"new")]);
        let mut routes = HashMap::from([("/end".to_string(), (200, None, body.clone()))]);
        for n in 0..6 {
            let next = if n == 5 { "/end".to_string() } else { format!("/r{}", n + 1) };
            routes.insert(format!("/r{n}"), (302, Some(next), vec![]));
        }
        // /r1 .. /r5 → 5 번, /r0 .. /r5 → 6 번.
        let base = fake_server(routes).await;
        let dir = tempfile::tempdir().unwrap();
        let exe = temp_exe(dir.path());
        install_release(&format!("{base}/r1"), &sha(&body), &exe, true, Format::TarGz, Lang::Ko).await.expect("five redirects");
        std::fs::write(&exe, b"old binary").unwrap();
        let err = install_release(&format!("{base}/r0"), &sha(&body), &exe, true, Format::TarGz, Lang::Ko).await.unwrap_err();
        assert_eq!(err.status, 502, "six redirects");
        assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");
    }

    #[tokio::test]
    async fn a_redirect_may_not_leave_https_or_loopback() {
        let base = fake_server(HashMap::from([
            ("/down".to_string(), (302, Some("http://example.invalid/x".to_string()), vec![])),
            ("/cred".to_string(), (302, Some("http://user:pw@127.0.0.1:1/x".to_string()), vec![])),
        ]))
        .await;
        let dir = tempfile::tempdir().unwrap();
        let exe = temp_exe(dir.path());
        for path in ["/down", "/cred"] {
            let err = install_release(&format!("{base}{path}"), &sha(b"x"), &exe, true, Format::TarGz, Lang::Ko).await.unwrap_err();
            assert_eq!(err.status, 502, "{path}");
            assert!(err.message.contains("내려받지 못했어요"), "{}", err.message);
        }
    }

    #[tokio::test]
    async fn bodies_are_read_only_up_to_their_cap() {
        let base = fake_server(HashMap::from([("/big".to_string(), (200, None, vec![7u8; 1000]))])).await;
        let get = || async { client(true, Duration::from_secs(5), Lang::Ko).unwrap().get(format!("{base}/big")).send().await.unwrap() };
        assert_eq!(read_capped(get().await, 1000, Lang::Ko).await.unwrap().len(), 1000);
        assert!(read_capped(get().await, 999, Lang::Ko).await.is_err());
    }

    #[test]
    fn busy_is_exclusive_and_releases_on_drop_unless_the_install_finished() {
        // 전역 플래그를 쓰므로 이 시험 안에서만 순서대로 본다(다른 시험은 Busy 를 쓰지 않는다).
        let first = Busy::take().expect("free");
        assert!(Busy::take().is_none());
        drop(first);
        let mut second = Busy::take().expect("released by drop, as when the caller was cancelled");
        second.release = false;
        drop(second);
        assert!(Busy::take().is_none(), "after an install the flag stays set");
        UPDATING.store(false, Ordering::SeqCst);
    }

    #[test]
    fn can_install_follows_the_plan_rules() {
        let dir = tempfile::tempdir().unwrap();
        let exe = temp_exe(dir.path());
        assert!(can_install(&exe, false), "a writable folder outside cargo's build folder");
        // 백업 제외용으로 다른 도구가 둔 표식은 cargo 빌드 폴더로 보지 않는다.
        std::fs::write(dir.path().join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55\n# created by some backup tool\n").unwrap();
        assert!(can_install(&exe, false), "a foreign CACHEDIR.TAG does not block");
        // cargo 가 쓴 표식. 시험 모드의 환경변수가 있을 때만 예외다.
        std::fs::write(dir.path().join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo.\n").unwrap();
        assert!(!can_install(&exe, false));
        assert!(can_install(&exe, true));
        // 앱 묶음 안(행 1)은 실행 파일만 바꾸지 않는다(DMG 교체는 app_update).
        let app = dir.path().join("Docent.app/Contents/MacOS");
        std::fs::create_dir_all(&app).unwrap();
        assert!(!can_install(&temp_exe(&app), true));
        assert!(!can_install(&dir.path().join("missing/docent"), true), "an unwritable (missing) folder");
    }
}

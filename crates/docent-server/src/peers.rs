//! 다른 컴퓨터의 docent 를 세션 제공자로(`app/peers.mjs`, ADR 0011, 0056, 0080). 세션 목록·전사·라이브만 그쪽 API 에서 받는다.
//! 답은 여기 omp 가 만든다. 원격 세션 id 는 `@<이름>/<원래 id>`. 원격 문답 역사는 가져오지 않는다(ADR 0014).
//! 설정창의 붙이기·떼기·찾기(`app/server.mjs:584-658`)도 여기 둔다.
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use docent_core::errors::HttpError;
use docent_core::i18n::{Lang, t, t_with};
use docent_core::js::{JsObject, JsStr, JsValue, object_prototype_member, parse, to_js_string, trim, utf16_len};
use docent_core::session_view::AUTO_KINDS;
use docent_core::watch::{Sender, Stop, WatchProvider};
use reqwest::Url;

use crate::App;
use crate::error::{Error, Result};
use crate::jv::{is_str, now_iso, object, s};
use crate::share::tailscale_status;
use crate::ssh_aliases::SshAliases;
use crate::store::LangOf;

const LIST_TIMEOUT: Duration = Duration::from_millis(5000);
const FETCH_TIMEOUT: Duration = Duration::from_millis(30_000);
const HEALTH_TIMEOUT: Duration = Duration::from_millis(3000);
const DISCOVER_TIMEOUT: Duration = Duration::from_millis(2500);
const DISCOVER_MAX: usize = 24;
// 그쪽 서버 응답 크기 상한. 전사 상한은 이 컴퓨터의 세션 파일 상한(catalog MAX_SESSION_BYTES)과 같다.
const MAX_LIST_BYTES: usize = 4 * 1024 * 1024;
const MAX_TRANSCRIPT_BYTES: usize = 80 * 1024 * 1024;
const HEALTH_MAX_BYTES: usize = 4096;
// 원격 SSE 가 이만큼(UTF-16 글자) 쌓이도록 한 줄도 끝나지 않으면 연결을 끊는다.
const MAX_FRAME_UNITS: usize = 1024 * 1024;
const NAME_MAX: usize = 32;
const DEFAULT_PORT: &str = "4747";

/// peers 의 HTTP 클라이언트(계획 §3.7). 다른 주소로 돌려도 따라가지 않고(우리 서버가 다른 곳을 부르는 통로가 되면 안 된다), 환경 프록시를 쓰지 않는다.
// 꺼진 컴퓨터는 연결부터 답이 없다. 세션 목록이 그 컴퓨터를 기다리느라 늦게 뜨지 않게 연결은 짧게만 기다린다.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().connect_timeout(CONNECT_TIMEOUT).build().expect("http client"));

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Node `fetch` 가 던지는 오류 글.
fn fetch_message(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "The operation was aborted due to timeout"
    } else if e.is_body() || e.is_decode() {
        "terminated"
    } else {
        "fetch failed"
    }
    .to_string()
}

/// `base.replace(/\/$/, "")`.
fn strip_slash(base: &str) -> &str {
    base.strip_suffix('/').unwrap_or(base)
}

/// `encodeURIComponent`.
fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

async fn get(name: &str, url: &str, timeout: Option<Duration>) -> std::result::Result<reqwest::Response, String> {
    let mut req = CLIENT.get(url);
    if let Some(t) = timeout {
        req = req.timeout(t);
    }
    let r = req.send().await.map_err(|e| fetch_message(&e))?;
    if !r.status().is_success() {
        return Err(format!("{name}: {}", r.status().as_u16()));
    }
    Ok(r)
}

/// 본문을 max 바이트까지만 읽는다. 넘으면 끊고 오류로 알린다.
async fn read_capped(name: &str, mut r: reqwest::Response, max: usize, lang: Lang) -> std::result::Result<String, String> {
    let too_big = || t_with(lang, "server.peers.too_big", &[("name", name)]);
    let declared = r.headers().get(reqwest::header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| trim(v).parse::<f64>().ok()).unwrap_or(0.0);
    if declared > max as f64 {
        return Err(too_big());
    }
    let mut out = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|e| fetch_message(&e))? {
        if out.len() + chunk.len() > max {
            return Err(too_big());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

/// 다른 컴퓨터 docent 의 /api/health 에서 버전과 컴퓨터 이름(`machine`, ADR 0102)을 읽는다. 도슨트가 아니거나 모양이 다르면 None.
/// 컴퓨터 이름은 믿을 수 없는 값이라 64자 이하, 제어 문자 없는 글만 받고, 옛 버전이면 None 이다.
async fn peer_info(name: &str, base: &str, timeout: Duration) -> Option<(String, Option<String>)> {
    let r = get(name, &format!("{}/api/health", strip_slash(base)), Some(timeout)).await.ok()?;
    // 읽기 오류 글은 버리므로 언어는 상관없다.
    let body = parse(&read_capped(name, r, HEALTH_MAX_BYTES, Lang::Ko).await.ok()?).ok()?;
    let version = body.get("version").as_str()?.to_utf8_lossy();
    let parts: Vec<&str> = version.split('.').collect();
    let semver = parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !(is_str(body.get("app"), "vibecoder-docent") && semver) {
        return None;
    }
    let machine = body.get("machine").as_str().map(|m| m.to_utf8_lossy().trim().to_string());
    let machine = machine.filter(|m| !m.is_empty() && m.chars().count() <= 64 && !m.chars().any(char::is_control));
    Some((version, machine))
}

/// 버전만. 읽지 못하거나 모양이 다르면 None.
pub async fn peer_health(name: &str, base: &str, timeout: Duration) -> Option<String> {
    peer_info(name, base, timeout).await.map(|(version, _)| version)
}

/// 다른 컴퓨터 이름을 다시 묻는 간격.
const MACHINE_REFRESH: Duration = Duration::from_secs(60);

const SESSION_TEXT_FIELDS: [&str; 13] = ["id", "provider", "title", "project", "repo", "cwd", "home", "started", "updated", "first", "worktree", "branch", "recent"];

/// 목록 항목에서 이 컴퓨터의 화면·정렬이 쓰는 필드만, 맞는 형식일 때만 남긴다. 모르는 필드와 다른 형식은 버린다.
pub fn clean_peer_session(value: &JsValue) -> Option<JsObject> {
    let o = value.as_object()?;
    if !o.get("id").and_then(JsValue::as_str).is_some_and(|id| !id.is_empty()) {
        return None;
    }
    let finite = |v: Option<&JsValue>| matches!(v, Some(JsValue::Number(n)) if n.is_finite());
    let mut out = JsObject::new();
    for key in SESSION_TEXT_FIELDS {
        if let Some(v @ JsValue::String(_)) = o.get(key) {
            out.set(key, v.clone());
        }
    }
    if finite(o.get("bytes")) {
        out.set("bytes", o.get("bytes").cloned().unwrap_or_default());
    }
    for key in ["detached", "closed"] {
        if o.get(key) == Some(&JsValue::Bool(true)) {
            out.set(key, JsValue::Bool(true));
        }
    }
    // open 은 false 도 뜻이 있다(열려 있지 않음). 값이 없으면 모름이다.
    if let Some(v @ JsValue::Bool(_)) = o.get("open") {
        out.set("open", v.clone());
    }
    if let Some(JsValue::String(auto)) = o.get("auto")
        && AUTO_KINDS.iter().any(|k| auto.eq_str(k))
    {
        out.set("auto", JsValue::String(auto.clone()));
    }
    if let Some(herdr @ (JsValue::Object(_) | JsValue::Array(_))) = o.get("herdr") {
        let mut entry = JsObject::new();
        for key in ["workspace", "label", "number", "pane"] {
            let v = herdr.get(key);
            if matches!(v, JsValue::String(_)) || finite(Some(v)) {
                entry.set(key, v.clone());
            }
        }
        if !entry.is_empty() {
            out.set("herdr", JsValue::Object(entry));
        }
    }
    Some(out)
}

/// 마지막 목록 결과. 설정창이 연결 상태를 보여 줄 때 쓴다.
#[derive(Default)]
struct Last {
    error: Option<String>,
    sessions: Option<usize>,
}

/// 다른 컴퓨터 하나(`peerProvider`). `ssh` 는 그 컴퓨터에 닿는 이 컴퓨터의 ssh 별칭을 찾는다(ADR 0067).
pub struct PeerProvider {
    pub name: String,
    pub url: String,
    prefix: String,
    /// 그쪽 컴퓨터가 알린 컴퓨터 이름과 마지막으로 물은 때. 받으면 세션의 기기 이름(`host`)으로 붙인 이름 대신 쓴다(ADR 0102).
    /// 그쪽에서 이름을 바꿀 수 있어(ADR 0103) 1분마다 다시 묻는다.
    machine: Mutex<(Option<String>, Option<std::time::Instant>)>,
    ssh: Arc<SshAliases>,
    last: Mutex<Last>,
    /// 지금 언어. 목록 오류(설정창에 보인다)와 끊김 알림의 이유를 만들 때 읽는다.
    lang: LangOf,
}

impl PeerProvider {
    pub fn new(name: &str, url: &str, ssh: Arc<SshAliases>, lang: LangOf) -> Self {
        Self { name: name.to_string(), url: url.to_string(), prefix: format!("@{name}/"), machine: Mutex::default(), ssh, last: Mutex::default(), lang }
    }

    /// 세션의 기기 이름: 그쪽이 알린 컴퓨터 이름, 모르면 붙인 이름.
    pub fn label(&self) -> String {
        lock(&self.machine).0.clone().unwrap_or_else(|| self.name.clone())
    }

    pub fn id(&self) -> String {
        format!("@{}", self.name)
    }

    pub fn owns(&self, sid: &str) -> bool {
        sid.starts_with(&self.prefix)
    }

    fn endpoint(&self, path: &str, sid: &str) -> String {
        format!("{}{path}?id={}", strip_slash(&self.url), encode_uri_component(&sid[self.prefix.len()..]))
    }

    /// 마지막 목록 결과: 오류, 받은 세션 수. 아직 한 번도 안 받았으면 둘 다 None.
    pub fn state(&self) -> (Option<String>, Option<usize>) {
        let last = lock(&self.last);
        (last.error.clone(), last.sessions)
    }

    /// 그쪽 컴퓨터 세션만(`local=1`, 고리가 생기지 않는다, ADR 0080). 실패하면 빈 목록이고, 같은 오류는 로그에 한 번만 남긴다.
    pub async fn list(&self) -> Vec<JsValue> {
        let found = {
            let (ssh, name, url) = (self.ssh.clone(), self.name.clone(), self.url.clone());
            tokio::spawn(async move { ssh.alias_for(&name, &url).await })
        };
        let stale = lock(&self.machine).1.is_none_or(|at| at.elapsed() >= MACHINE_REFRESH);
        let machine = stale.then(|| {
            let (name, url) = (self.name.clone(), self.url.clone());
            tokio::spawn(async move { peer_info(&name, &url, HEALTH_TIMEOUT).await })
        });
        let lang = (self.lang)();
        let result = async {
            let r = get(&self.name, &format!("{}/api/sessions?local=1", strip_slash(&self.url)), Some(LIST_TIMEOUT)).await?;
            let alias = found.await.ok().flatten();
            // 도슨트가 답했을 때만 이름을 고친다. 이름을 알리지 않으면(그쪽 서버가 막 켜져 아직 모름) 아는 이름을 지우지 않는다.
            if let Some(task) = machine
                && let Ok(Some((_, name))) = task.await
            {
                let mut known = lock(&self.machine);
                *known = (name.or_else(|| known.0.take()), Some(std::time::Instant::now()));
            }
            let label = self.label();
            let raw = parse(&read_capped(&self.name, r, MAX_LIST_BYTES, lang).await?).map_err(|e| e.to_string())?;
            let items = raw.as_array().ok_or_else(|| t_with(lang, "server.peers.not_array", &[("name", &self.name)]))?;
            // 자기 컴퓨터가 알린 세션(host 참)과 ssh 값은 믿지 않고 버린다. 별칭만 이 컴퓨터의 ssh 설정에서 붙인다.
            let list: Vec<JsValue> = items
                .iter()
                .filter(|v| v.truthy() && !v.get("host").truthy())
                .filter_map(clean_peer_session)
                .map(|mut session| {
                    let mut id = JsStr::from(self.prefix.as_str());
                    id.extend(session.get("id").and_then(JsValue::as_str).expect("cleaned id"));
                    session.insert("id".into(), JsValue::String(id));
                    session.set("host", s(&label));
                    if let Some(alias) = &alias {
                        session.set("ssh", s(alias));
                    }
                    JsValue::Object(session)
                })
                .collect();
            Ok::<_, String>(list)
        }
        .await;
        let mut last = lock(&self.last);
        match result {
            Ok(list) => {
                *last = Last { error: None, sessions: Some(list.len()) };
                list
            }
            Err(message) => {
                if last.error.as_deref() != Some(&message) {
                    eprintln!("docent: {} 세션 목록을 못 받았어요 ({message})", self.name);
                }
                *last = Last { error: Some(message), sessions: None };
                Vec::new()
            }
        }
    }

    pub async fn transcript(&self, sid: &str) -> Result<String> {
        let r = get(&self.name, &self.endpoint("/api/transcript", sid), Some(FETCH_TIMEOUT)).await.map_err(Error::internal)?;
        read_capped(&self.name, r, MAX_TRANSCRIPT_BYTES, (self.lang)()).await.map_err(Error::internal)
    }
}

/// 받은 바이트를 UTF-8 로 이어 푼다(`TextDecoder` stream). 끝이 잘린 글자는 다음 조각을 기다리고, 깨진 바이트는 U+FFFD 다.
fn decode_into(buf: &mut String, carry: &mut Vec<u8>) {
    let mut start = 0;
    loop {
        match std::str::from_utf8(&carry[start..]) {
            Ok(text) => {
                buf.push_str(text);
                start = carry.len();
                break;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                buf.push_str(std::str::from_utf8(&carry[start..start + valid]).expect("valid prefix"));
                start += valid;
                match e.error_len() {
                    Some(n) => {
                        buf.push('\u{FFFD}');
                        start += n;
                    }
                    None => break,
                }
            }
        }
    }
    carry.drain(..start);
}

/// 원격 SSE 를 그대로 흘려보낸다. 그쪽이 스트림을 닫으면 조용히 끝난다(0.x 와 같다).
async fn relay(name: &str, url: &str, send: &Sender, lang: &LangOf) -> std::result::Result<(), String> {
    let mut r = get(name, url, None).await?;
    let (mut buf, mut carry) = (String::new(), Vec::new());
    while let Some(chunk) = r.chunk().await.map_err(|e| fetch_message(&e))? {
        carry.extend_from_slice(&chunk);
        decode_into(&mut buf, &mut carry);
        if utf16_len(&buf) > MAX_FRAME_UNITS {
            return Err(t_with(lang(), "server.peers.too_big", &[("name", name)]));
        }
        while let Some(nl) = buf.find("\n\n") {
            let frame: String = buf.drain(..nl + 2).collect();
            if let Some(data) = frame[..nl].split('\n').find(|line| line.starts_with("data: ")) {
                send(&parse(&data[6..]).map_err(|e| e.to_string())?);
            }
        }
    }
    Ok(())
}

impl WatchProvider for PeerProvider {
    fn host(&self) -> Option<&str> {
        Some(&self.name)
    }

    fn owns(&self, session_id: &str) -> bool {
        PeerProvider::owns(self, session_id)
    }

    /// 원격 id 의 나머지 모양은 그쪽 서버가 판단한다.
    fn check(&self, _session_id: &str) -> std::result::Result<(), HttpError> {
        Ok(())
    }

    fn watch(&self, session_id: &str, send: Sender) -> Stop {
        let (name, url, lang) = (self.name.clone(), self.endpoint("/api/live", session_id), self.lang.clone());
        let task = tokio::spawn(async move {
            if let Err(message) = relay(&name, &url, &send, &lang).await {
                // 알림 글은 보낼 때 지금 언어로 만든다(`live::render_notice`). 장부에는 키와 값만 둔다.
                let values = object([("name", s(&name)), ("message", s(&message))]);
                send(&object([("kind", s("warn")), ("notice", s("live.notice.peer_lost")), ("values", values), ("at", s(&now_iso()))]));
            }
        });
        Box::new(move || task.abort())
    }
}

// ---- 설정창에서 고르는 다른 컴퓨터 (ADR 0080) ----

/// 세션 id 앞부분(`@이름/`)으로 쓰는 이름. 영문 소문자, 숫자, -, _ 만, 첫 글자는 영문이나 숫자.
pub fn clean_peer_name(value: &JsValue, lang: Lang) -> std::result::Result<String, String> {
    let text = if value.is_nullish() { JsStr::default() } else { to_js_string(value) };
    let name = text.trim().to_utf8_lossy().to_lowercase();
    if name.is_empty() {
        return Err(t(lang, "server.peers.name_empty").into());
    }
    if utf16_len(&name) > NAME_MAX {
        return Err(t_with(lang, "server.peers.name_long", &[("max", &NAME_MAX.to_string())]));
    }
    let ok = name.bytes().next().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !ok {
        return Err(t(lang, "server.peers.name_chars").into());
    }
    Ok(name)
}

/// `/^(\d{1,3})(\.\d{1,3}){3}$/`.
fn ipv4_shape(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

/// 사람이 적은 주소를 `http://호스트:포트` 로 고친다. 스킴이 없으면 http, 포트가 없으면 4747.
/// 받는 쪽 도슨트는 IP, `.ts.net`, `.local` 이름만 받는다. 짧은 이름(my-mac)은 `short_name` 이 테일스케일 전체 이름으로 바꿔 준다.
pub fn clean_peer_url(value: &str, short_name: impl Fn(&str) -> Option<String>, lang: Lang) -> std::result::Result<String, String> {
    let mut text = trim(value).to_string();
    if text.is_empty() {
        return Err(t(lang, "server.peers.url_empty").into());
    }
    // `/^[a-z][a-z0-9+.-]*:\/\//i`
    let scheme_end = text.find("://");
    let has_scheme = scheme_end.is_some_and(|end| {
        let scheme = &text[..end];
        scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
    });
    if !has_scheme {
        text = format!("http://{text}");
    }
    let url = Url::parse(&text).map_err(|_| t(lang, "server.peers.url_shape").to_string())?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(t(lang, "server.peers.url_scheme").into());
    }
    if !url.username().is_empty() || url.password().is_some_and(|p| !p.is_empty()) {
        return Err(t(lang, "server.peers.url_credentials").into());
    }
    if (!url.path().is_empty() && url.path() != "/") || url.query().is_some_and(|q| !q.is_empty()) || url.fragment().is_some_and(|f| !f.is_empty()) {
        return Err(t(lang, "server.peers.url_path").into());
    }
    let mut host = url.host_str().unwrap_or("").to_lowercase();
    let known = ipv4_shape(&host) || host.ends_with(".ts.net") || host.ends_with(".local") || host == "localhost";
    if !known {
        if host.contains('.') {
            return Err(t(lang, "server.peers.url_tailscale").into());
        }
        host = short_name(&host).ok_or_else(|| t_with(lang, "server.peers.url_unknown_device", &[("host", &host)]))?;
    }
    let port = url.port().map_or_else(|| DEFAULT_PORT.to_string(), |p| p.to_string());
    Ok(format!("{}://{host}:{port}", url.scheme()))
}

/// `Object.values(v ?? {})` 중 이 코드가 보는 꼴(객체 값, 배열 항목).
fn values(v: &JsValue) -> Vec<&JsValue> {
    match v {
        JsValue::Object(o) => o.iter().map(|(_, v)| v).collect(),
        JsValue::Array(items) => items.iter().collect(),
        _ => Vec::new(),
    }
}

/// `DNSName.replace(/\.$/, "").toLowerCase()`, 글이 아니면 None.
fn dns_name(peer: &JsValue) -> Option<String> {
    let dns = peer.get("DNSName").as_str()?.to_utf8_lossy();
    Some(dns.strip_suffix('.').unwrap_or(&dns).to_lowercase())
}

/// 테일스케일 status JSON 에서 짧은 이름(my-mac)을 전체 이름(my-mac.xxx.ts.net)으로. 없으면 None.
pub fn tailnet_name(status: Option<&JsValue>, short: &str) -> Option<String> {
    for peer in values(status.map_or(&JsValue::Undefined, |s| s.get("Peer"))) {
        let dns = dns_name(peer).unwrap_or_default();
        let host_name = peer.get("HostName");
        let host_name = if host_name.is_nullish() { String::new() } else { to_js_string(host_name).to_utf8_lossy().to_lowercase() };
        if dns.split('.').next() == Some(short) || host_name == short {
            return (!dns.is_empty()).then_some(dns);
        }
    }
    None
}

/// 이 서버 자신을 가리키는 주소인가. 같은 컴퓨터라도 포트가 다르면 다른 도슨트라서 붙일 수 있다. `url` 은 `clean_peer_url` 이 고친 주소다.
pub fn self_address(url: &str, port: u16, status: Option<&JsValue>, local_name: &str) -> bool {
    let Ok(url) = Url::parse(url) else { return false };
    if url.port().map_or_else(|| DEFAULT_PORT.to_string(), |p| p.to_string()) != port.to_string() {
        return false;
    }
    let h = url.host_str().unwrap_or("").to_lowercase();
    if h == "localhost" || h.starts_with("127.") || h == "[::1]" {
        return true;
    }
    let undefined = JsValue::Undefined;
    let me = status.map_or(&undefined, |s| s.get("Self"));
    if me.get("TailscaleIPs").as_array().is_some_and(|ips| ips.iter().any(|ip| is_str(ip, &h))) {
        return true;
    }
    if dns_name(me).is_some_and(|dns| dns == h) {
        return true;
    }
    let local = local_name.to_lowercase();
    let local = local.strip_suffix(".local").unwrap_or(&local);
    !local.is_empty() && h == format!("{local}.local")
}

/// 테일스케일 기기 이름에서 peer 이름 후보를 만든다. 허용 글자만 남기고(UTF-16 글자마다 `-`), 남는 게 없으면 "peer".
fn suggest_name(label: &str) -> String {
    let mut out = String::new();
    for c in label.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
            out.push(c);
        } else {
            out.push_str(&"-".repeat(c.len_utf16()));
        }
    }
    let out: String = out.trim_start_matches(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit())).chars().take(NAME_MAX).collect();
    if out.is_empty() { "peer".into() } else { out }
}

/// 테일스케일 기기 중 도슨트가 켜진 컴퓨터를 찾는다. 온라인인 컴퓨터(macOS, Linux, Windows)의 4747 포트에만 /api/health 를 묻는다.
pub async fn discover_peers(status: &JsValue) -> Vec<JsValue> {
    let os_ok = |peer: &JsValue| ["macOS", "linux", "windows"].iter().any(|os| is_str(peer.get("OS"), os));
    let checks: Vec<_> = values(status.get("Peer"))
        .into_iter()
        .filter(|peer| peer.get("Online").truthy() && os_ok(peer) && peer.get("DNSName").as_str().is_some_and(|d| d.to_utf8_lossy().contains(".ts.net")))
        .take(DISCOVER_MAX)
        .map(|peer| {
            let host = dns_name(peer).unwrap_or_default();
            // IP로 붙여 둔 컴퓨터도 같은 컴퓨터로 알아보도록 테일스케일 주소를 함께 돌려준다.
            let ips: Vec<JsValue> = peer.get("TailscaleIPs").as_array().map_or_else(Vec::new, |ips| ips.iter().filter_map(JsValue::as_str).map(|ip| s(&ip.to_utf8_lossy().to_lowercase())).collect());
            let health = tokio::spawn(async move {
                let url = format!("http://{host}:{DEFAULT_PORT}");
                let label = host.split('.').next().unwrap_or("").to_string();
                peer_info(&label, &url, DISCOVER_TIMEOUT).await.map(|(version, machine)| (label, url, version, machine))
            });
            (health, ips)
        })
        .collect();
    let mut found = Vec::new();
    for (check, ips) in checks {
        if let Ok(Some((label, url, version, machine))) = check.await {
            // 연결 이름은 테일스케일 이름이다. 직접 정한 컴퓨터 이름(ADR 0103)은 겹치거나 한글이라 연결 이름이 될 수 없어 보여 주기만 한다.
            let machine = machine.as_deref().map_or(JsValue::Null, s);
            found.push(object([("name", s(&suggest_name(&label))), ("host", s(&label)), ("url", s(&url)), ("version", s(&version)), ("machine", machine), ("ips", JsValue::Array(ips))]));
        }
    }
    found
}

/// 주소의 호스트 이름. 읽을 수 없으면 None.
fn host_of(url: &JsValue) -> Option<String> {
    let url = Url::parse(&crate::jv::string_of(url)).ok()?;
    Some(url.host_str().unwrap_or("").to_lowercase())
}

/// 이 컴퓨터 이름(`os.hostname()`).
#[cfg(windows)]
fn local_hostname() -> String {
    // ponytail: Windows 는 COMPUTERNAME(NetBIOS 이름). DNS 이름이 필요하면 GetComputerNameExW.
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// 이 컴퓨터 이름(`os.hostname()`).
#[cfg(not(windows))]
fn local_hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: 크기를 넘기지 않게 길이를 함께 준다.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return String::new();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// 화면에 보일 이 컴퓨터 이름(ADR 0102). 테일스케일 기기 이름(`my-pc.xxx.ts.net` 의 `my-pc`)이 있으면 그것을 쓴다.
/// 기기를 고르는 이름이 테일스케일 이름이라, Windows 의 COMPUTERNAME(`SINGANDMONG`)처럼 다른 이름보다 낫다.
/// 테일스케일이 없으면 호스트 이름이고 macOS 의 `.local` 은 뗀다(`my-mini.local` → `my-mini`).
pub async fn machine_name() -> String {
    let status = crate::share::tailscale_status().await;
    if let Some(name) = status.as_ref().and_then(|s| dns_name(s.get("Self"))).and_then(|dns| dns.split('.').next().map(str::to_string)).filter(|n| !n.is_empty()) {
        return name;
    }
    let name = local_hostname();
    name.strip_suffix(".local").unwrap_or(&name).to_string()
}

/// 붙어 있는 다른 컴퓨터 장부. 환경변수(DOCENT_PEERS)로 정한 컴퓨터는 화면에서 바꿀 수 없고 config.json 의 같은 이름보다 앞선다(ADR 0080).
pub struct Peers {
    env: JsObject,
    config: Mutex<JsObject>,
    /// 동시에 두 번 바꿔도 앞의 변경을 잃지 않도록 하나씩 처리한다(`setPeerInOrder`).
    writes: tokio::sync::Mutex<()>,
    ssh: Arc<SshAliases>,
    lang: LangOf,
}

impl Peers {
    pub fn new(env: JsObject, config_peers: &JsValue, ssh: Arc<SshAliases>, lang: LangOf) -> Self {
        let mut config = JsObject::new();
        config.spread(config_peers);
        Self { env, config: Mutex::new(config), writes: tokio::sync::Mutex::default(), ssh, lang }
    }

    /// `name in ENV_PEERS`. JS 의 `in` 은 프로토타입도 보므로 `constructor`, `toString` 같은 Object.prototype 이름도 참이다(0.x 그대로).
    fn from_env(&self, name: &str) -> bool {
        self.env.get(name).is_some() || object_prototype_member(name).is_some()
    }

    /// `{...configPeers, ...ENV_PEERS}`.
    pub fn now(&self) -> JsObject {
        let mut out = lock(&self.config).clone();
        out.spread(&JsValue::Object(self.env.clone()));
        out
    }

    pub fn names(&self) -> Vec<String> {
        self.now().iter().map(|(k, _)| k.to_utf8_lossy()).collect()
    }

    /// 주소가 그대로인 컴퓨터는 있던 제공자를 다시 써서 연결 상태(마지막 목록 결과)를 잃지 않는다.
    // ponytail: 주소가 글이 아닌 옛 설정 항목은 제공자를 만들지 않는다(0.x 는 만들고 목록마다 TypeError 를 남긴다).
    pub fn providers(&self, existing: &[Arc<PeerProvider>]) -> Vec<Arc<PeerProvider>> {
        self.now()
            .iter()
            .filter_map(|(name, base)| {
                let (name, base) = (name.to_utf8_lossy(), base.as_str()?.to_utf8_lossy());
                Some(existing.iter().find(|p| p.name == name && p.url == base).cloned().unwrap_or_else(|| Arc::new(PeerProvider::new(&name, &base, self.ssh.clone(), self.lang.clone()))))
            })
            .collect()
    }

    /// 설정창과 텔레그램 봇의 다른 컴퓨터 목록. 버전은 지금 묻고, 세션 수와 오류는 마지막 세션 목록 결과를 붙인다.
    pub async fn status(&self, app: &App, editable: bool) -> JsValue {
        let providers = app.catalog.peers();
        let checks: Vec<_> = self
            .now()
            .iter()
            .map(|(name, url)| {
                let (name, url) = (name.to_utf8_lossy(), url.clone());
                let base = url.as_str().map(|u| u.to_utf8_lossy());
                let health = tokio::spawn({
                    let name = name.clone();
                    async move {
                        match base {
                            Some(base) => peer_health(&name, &base, HEALTH_TIMEOUT).await,
                            None => None,
                        }
                    }
                });
                (name, url, health)
            })
            .collect();
        let mut peers = Vec::new();
        for (name, url, health) in checks {
            let version = health.await.ok().flatten();
            let (error, sessions) = providers.iter().rev().find(|p| p.name == name).map(|p| p.state()).unwrap_or_default();
            peers.push(object([
                ("name", s(&name)),
                ("url", url),
                ("version", version.as_deref().map_or(JsValue::Null, s)),
                ("online", JsValue::Bool(version.is_some())),
                ("sessions", sessions.map_or(JsValue::Null, |n| JsValue::Number(n as f64))),
                ("error", error.as_deref().map_or(JsValue::Null, s)),
                ("source", s(if self.from_env(&name) { "env" } else { "config" })),
            ]));
        }
        object([("editable", JsValue::Bool(editable)), ("peers", JsValue::Array(peers))])
    }

    /// 다른 컴퓨터를 붙이거나(url 문자열) 뗀다(url null). 붙이기 전에 그쪽 도슨트가 답하는지 확인한다.
    pub async fn set(&self, app: &App, input: &JsValue) -> Result<JsValue> {
        let _queue = self.writes.lock().await;
        let config = lock(&self.config).clone();
        let url = input.get("url");
        // 떼기는 저장된 이름 그대로도 받는다. 옛 설정에는 지금 규칙에 맞지 않는 이름(대문자, 점)이 있을 수 있다.
        if *url == JsValue::Null
            && let Some(name) = input.get("name").as_str().map(JsStr::to_utf8_lossy)
            && config.get(&name).is_some()
        {
            let mut next = config;
            next.remove(&name);
            self.apply(app, next).await?;
            return Ok(self.status(app, true).await);
        }
        let lang = app.store.lang();
        let name = clean_peer_name(input.get("name"), lang).map_err(|e| Error::new(400, e))?;
        if self.from_env(&name) {
            return Err(Error::new(409, t(lang, "server.peers.env_fixed")));
        }
        if *url == JsValue::Null {
            if config.get(&name).is_none() {
                return Err(Error::new(404, t(lang, "server.peers.not_attached")));
            }
            let mut next = config;
            next.remove(&name);
            self.apply(app, next).await?;
            return Ok(self.status(app, true).await);
        }
        let Some(url) = url.as_str().map(JsStr::to_utf8_lossy) else {
            return Err(Error::new(400, t(lang, "server.peers.url_type")));
        };
        let status = tailscale_status().await;
        let url = clean_peer_url(&url, |short| tailnet_name(status.as_ref(), short), lang).map_err(|e| Error::new(400, e))?;
        // 자기 자신을 붙이면 세션 목록을 부를 때마다 자기에게 다시 묻는 고리가 생긴다.
        if self_address(&url, app.settings.port, status.as_ref(), &local_hostname()) {
            return Err(Error::new(400, t(lang, "server.peers.self")));
        }
        if peer_health(&name, &url, HEALTH_TIMEOUT).await.is_none() {
            return Err(Error::new(502, t_with(lang, "server.peers.no_answer", &[("url", &url)])));
        }
        let mut next = config;
        next.set(&name, s(&url));
        self.apply(app, next).await?;
        Ok(self.status(app, true).await)
    }

    /// 저장한 뒤에 메모리와 세션 목록 제공자를 바꾼다. 저장이 실패하면 아무것도 바뀌지 않는다.
    async fn apply(&self, app: &App, next: JsObject) -> Result<()> {
        app.store.save_config(&object([("peers", JsValue::Object(next.clone()))])).await?;
        *lock(&self.config) = next;
        let providers = self.providers(&app.catalog.peers());
        app.catalog.replace_peers(providers.clone());
        app.watch.replace_peers(providers.into_iter().map(|p| p as Arc<dyn WatchProvider>).collect());
        Ok(())
    }

    /// 테일스케일에서 찾은 도슨트. 이름, 전체 이름, IP 중 무엇으로 붙였어도 같은 컴퓨터면 연결된 것으로 본다(ADR 0082).
    pub async fn discover(&self) -> Result<JsValue> {
        let Some(status) = tailscale_status().await.filter(JsValue::truthy) else {
            return Err(Error::new(503, t((self.lang)(), "server.peers.no_tailscale")));
        };
        let found = discover_peers(&status).await;
        let saved: Vec<(String, Option<String>)> = self.now().iter().map(|(name, url)| (name.to_utf8_lossy(), host_of(url))).collect();
        let out = found
            .into_iter()
            .map(|mut peer| {
                let (name, host) = (crate::jv::string_of(peer.get("name")), crate::jv::string_of(peer.get("host")));
                let url_host = host_of(peer.get("url"));
                let ips = peer.get("ips").as_array().cloned().unwrap_or_default();
                let connected = saved.iter().any(|(n, h)| *n == name || h.as_deref().is_some_and(|h| !h.is_empty() && (h == host || Some(h) == url_host.as_deref() || ips.iter().any(|ip| is_str(ip, h)))));
                crate::jv::set(&mut peer, "connected", JsValue::Bool(connected));
                peer
            })
            .collect();
        Ok(JsValue::Array(out))
    }
}

/// 이 화면에서 peers 를 바꿀 수 있는가. 아니면 403.
pub fn require_local(local: bool, lang: Lang) -> Result<()> {
    if local { Ok(()) } else { Err(Error::new(403, t(lang, "server.peers.local_only"))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_peer_sessions_to_known_fields() {
        let raw = parse(r#"{"id":"claude:a","title":"t","bytes":5,"open":false,"closed":true,"detached":"yes","auto":"bot","host":"x","ssh":"evil","herdr":{"number":2,"pane":"w:p","label":{}},"extra":1}"#).unwrap();
        let out = JsValue::Object(clean_peer_session(&raw).unwrap());
        assert_eq!(docent_core::js::stringify(&out).unwrap(), r#"{"id":"claude:a","title":"t","bytes":5,"closed":true,"open":false,"auto":"bot","herdr":{"number":2,"pane":"w:p"}}"#);
        assert!(clean_peer_session(&parse(r#"{"id":""}"#).unwrap()).is_none());
        assert!(clean_peer_session(&parse("[1]").unwrap()).is_none());
    }

    #[test]
    fn peer_names_and_urls_follow_the_settings_rules() {
        let ko = Lang::Ko;
        assert_eq!(clean_peer_name(&s(" Book "), ko).unwrap(), "book");
        assert!(clean_peer_name(&s("a b"), ko).is_err());
        assert!(clean_peer_name(&s("-a"), ko).is_err());
        assert!(clean_peer_name(&JsValue::Null, ko).is_err());
        assert!(clean_peer_name(&s(&"a".repeat(33)), ko).is_err());
        let none = |_: &str| None;
        assert_eq!(clean_peer_url("100.1.2.3", none, ko).unwrap(), "http://100.1.2.3:4747");
        assert_eq!(clean_peer_url("127.0.0.1:1", none, ko).unwrap(), "http://127.0.0.1:1");
        assert_eq!(clean_peer_url("HTTPS://Mini.Tail.ts.net/", none, ko).unwrap(), "https://mini.tail.ts.net:4747");
        assert_eq!(clean_peer_url("http://10.0.0.1:80", none, ko).unwrap(), "http://10.0.0.1:4747");
        assert!(clean_peer_url("evil.example", none, ko).is_err());
        assert!(clean_peer_url("ftp://1.2.3.4", none, ko).is_err());
        assert!(clean_peer_url("http://u:p@1.2.3.4", none, ko).is_err());
        assert!(clean_peer_url("1.2.3.4/x", none, ko).is_err());
        assert!(clean_peer_url("my-mac", none, ko).unwrap_err().contains("'my-mac'"));
        let status = parse(r#"{"Self":{"TailscaleIPs":["100.9.9.9"],"DNSName":"me.t.ts.net."},"Peer":{"a":{"DNSName":"my-mac.t.ts.net.","HostName":"My-Mac"}}}"#).unwrap();
        assert_eq!(clean_peer_url("my-mac", |short| tailnet_name(Some(&status), short), ko).unwrap(), "http://my-mac.t.ts.net:4747");
        assert!(self_address("http://127.0.0.1:4747", 4747, None, ""));
        assert!(!self_address("http://127.0.0.1:4748", 4747, None, ""));
        assert!(self_address("http://100.9.9.9:4747", 4747, Some(&status), ""));
        assert!(self_address("http://me.t.ts.net:4747", 4747, Some(&status), ""));
        assert!(self_address("http://mac.local:4747", 4747, None, "Mac.local"));
        assert_eq!(suggest_name("--Q_Book한"), "q_book-");
        assert_eq!(suggest_name("한"), "peer");
        assert_eq!(encode_uri_component("claude:a b/한"), "claude%3Aa%20b%2F%ED%95%9C");
    }

    #[test]
    fn decodes_split_utf8_like_a_stream_decoder() {
        let (mut buf, mut carry) = (String::new(), "한".as_bytes()[..2].to_vec());
        decode_into(&mut buf, &mut carry);
        assert_eq!((buf.as_str(), carry.len()), ("", 2));
        carry.extend_from_slice(&"한".as_bytes()[2..]);
        carry.push(0xFF);
        carry.push(b'a');
        decode_into(&mut buf, &mut carry);
        assert_eq!((buf.as_str(), carry.len()), ("한\u{FFFD}a", 0));
    }

    /// `/api/health` 와 `/api/sessions` 만 답하는 가짜 docent. `machine` 이 None 이면 옛 버전처럼 알리지 않는다.
    async fn fake_docent(machine: Option<&'static str>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let body = if head.starts_with("GET /api/health") {
                        let machine = machine.map_or("null".to_string(), |m| format!("\"{m}\""));
                        format!(r#"{{"app":"vibecoder-docent","version":"1.1.3","machine":{machine}}}"#)
                    } else {
                        r#"[{"id":"omp:a/s.jsonl","provider":"omp","title":"t","host":null}]"#.to_string()
                    };
                    let _ = socket.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
                });
            }
        });
        url
    }

    #[tokio::test]
    async fn peer_sessions_take_the_machine_name_the_peer_reports() {
        let dir = tempfile::tempdir().unwrap();
        let lang: LangOf = Arc::new(|| Lang::Ko);
        let ssh = Arc::new(SshAliases::new(dir.path().to_path_buf()));
        let named = PeerProvider::new("book", &fake_docent(Some("my-mac")).await, ssh.clone(), lang.clone());
        let list = named.list().await;
        assert_eq!((list[0].get("host"), list[0].get("id")), (&JsValue::str("my-mac"), &JsValue::str("@book/omp:a/s.jsonl")), "기기 이름은 컴퓨터 이름, 세션 id 는 붙인 이름");
        let old = PeerProvider::new("mini", &fake_docent(None).await, ssh, lang);
        assert_eq!(old.list().await[0].get("host"), &JsValue::str("mini"), "알리지 않는 옛 버전은 붙인 이름");
    }
}

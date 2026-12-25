//! 라우트 표(`app/server.mjs:356-503`). 없는 라우트는 0.x 의 404 JSON 을 돌려준다.
//! `/api/bot` 은 `telegram/`, `/api/update` 는 `update.rs` 가 정한 값을 돌려준다.
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, Method, header};
use docent_core::ask_request::parse_focus;
use docent_core::dialogue::action_of;
use docent_core::i18n::{Lang, catalog, t};
use docent_core::evidence::{is_ref_id, resolve_evidence_in};
use docent_core::js::{JsValue, stringify, to_js_string};
use docent_core::review::glossary;
use docent_core::watch::{SessionWatch, Sender, render_notice};
use http_body_util::BodyExt;
use tokio::sync::watch;

use crate::App;
use crate::assets::{STATIC_ASSETS, web_file};
use crate::error::{Error, Result};
use crate::http::{ConnFd, MAX_BODY, Reply, decode_uri_component, error_reply, json, known_host, local_request, pathname, peer_closed, query_get, read_json_object, reply};
use crate::jv::{self, arr, is_str, object, s};
use crate::ask::Opened;
use crate::{learning, models, peers, review, update, wiki};

const NDJSON: &str = "application/x-ndjson";
// 열어 둘 수 있는 실시간(SSE) 연결 수 상한 (ADR 0075). 넘으면 스트림을 열기 전에 503 으로 답한다.
const MAX_LIVE_CONNECTIONS: usize = 128;
const PING: Duration = Duration::from_secs(15);

/// `/api/live` SSE. 모르는 세션 id, 잘못된 id, 구독 상한 초과는 스트림을 열기 전에 답한다 (ADR 0075, 계획 §3.3).
/// 거절 차례: ① 서버 전체 연결 503, ② 나쁜 id·모르는 제공자 400, ③ 세션당 16·전체 128 감시 503, ④ 없는 프로필 404.
/// 빈 profileId 는 없는 것과 같다(프로필 없는 구독, 미리 설명 없음).
async fn live(app: &App, ctx: &Ctx) -> Result<Reply> {
    let id = ctx.param("id").unwrap_or_default();
    let profile_id = ctx.param("profileId").filter(|p| !p.is_empty());
    if app.live_connections.load(Ordering::SeqCst) >= MAX_LIVE_CONNECTIONS {
        return Err(Error::new(503, t(app.store.lang(), "server.routes.live_full")));
    }
    app.watch.check_watch(&id)?;
    if let Some(profile_id) = &profile_id {
        learning::profile(&app.store, &s(profile_id)).await?;
    }
    // 감시기는 제한 없는 채널에 넣기만 한다(막히지 않는다). 연결 하나의 작업이 순서대로 소켓에 쓴다.
    let (tx, mut frames) = tokio::sync::mpsc::unbounded_channel::<axum::body::Bytes>();
    let _ = tx.send(format!(": jev={}\n\n", app.jev.enabled()).into());
    // 알림(hello, warn)은 장부에 키로 남아 있다. 보낼 때마다(늦게 붙은 화면의 재생 포함) 지금 언어로 글을 만든다.
    let store = app.store.clone();
    let send: Sender = Arc::new(move |ev| {
        let rendered = render_notice(ev, store.lang());
        let _ = tx.send(format!("data: {}\n\n", stringify(rendered.as_ref().unwrap_or(ev)).unwrap_or_default()).into());
    });
    // 프로필 없이 여는 구독(다른 컴퓨터의 docent)은 미리 설명을 예약하지 않는다. 버리면 구독이 끝난다.
    let subscription: Box<dyn Send> = match &profile_id {
        Some(profile_id) => Box::new(app.hub.subscribe(&id, profile_id, send)?),
        None => Box::new(app.watch.watch(&id, send)?),
    };
    let connections = app.live_connections.clone();
    connections.fetch_add(1, Ordering::SeqCst);
    let (mut body, stream) = http_body_util::channel::Channel::<axum::body::Bytes>::new(16);
    let closed = ctx.gone();
    tokio::spawn(async move {
        tokio::pin!(closed);
        let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING, PING);
        loop {
            let frame = tokio::select! {
                _ = &mut closed => break,
                Some(frame) = frames.recv() => frame,
                _ = ping.tick() => axum::body::Bytes::from_static(b": ping\n\n"),
            };
            if body.send_data(frame).await.is_err() {
                break;
            }
        }
        drop(subscription);
        connections.fetch_sub(1, Ordering::SeqCst);
    });
    Ok(reply(200, &[(header::CONTENT_TYPE, "text/event-stream"), (header::CACHE_CONTROL, "no-store"), (header::CONNECTION, "keep-alive")], Body::new(stream)))
}

/// NDJSON 스트림의 실패 줄.
fn failure_line(e: &Error, lang: Lang) -> JsValue {
    if e.cancelled {
        return object([("type", s("cancelled"))]);
    }
    object([("type", s("error")), ("status", JsValue::Number(f64::from(e.status))), ("error", s(e.message_in(lang)))])
}

/// 스트림이 아닌 실패 답 `{error, cancelled?}`.
fn failure_reply(e: &Error, lang: Lang) -> Reply {
    let mut body = object([("error", s(e.message_in(lang)))]);
    if e.cancelled {
        jv::set(&mut body, "cancelled", JsValue::Bool(true));
    }
    json(e.status, &body)
}

fn ndjson_line(value: &JsValue) -> String {
    format!("{}\n", docent_core::js::stringify(value).unwrap_or_default())
}

/// 설명 요청. `accept` 에 NDJSON 이 있으면 줄 단위 스트림, 아니면 끝난 답 하나.
/// 연결이 끊겨도 작업은 계속한다. 같은 요청으로 다시 붙을 수 있다.
async fn respond_ask(app: &App, ctx: &Ctx, opened: Opened) -> Result<Reply> {
    let lang = app.store.lang();
    let stream = ctx.headers.get(header::ACCEPT).is_some_and(|v| String::from_utf8_lossy(v.as_bytes()).contains(NDJSON));
    let content_type = format!("{NDJSON}; charset=utf-8");
    let once = |line: JsValue| reply(200, &[(header::CONTENT_TYPE, &content_type), (header::CACHE_CONTROL, "no-store")], ndjson_line(&line));
    let job = match opened {
        Opened::Answer(answer) if stream => return Ok(once(object([("type", s("answer")), ("answer", answer)]))),
        Opened::Answer(answer) => return Ok(json(200, &answer)),
        Opened::Error(e) if stream => return Ok(once(failure_line(&e, lang))),
        Opened::Error(e) => return Ok(failure_reply(&e, lang)),
        Opened::Job(job) => job,
    };
    if !stream {
        return Ok(match job.done().await {
            Ok(answer) => json(200, &answer),
            Err(e) => failure_reply(&e, app.store.lang()),
        });
    }
    let mut lines = job.subscribe();
    let (mut tx, body) = http_body_util::channel::Channel::<axum::body::Bytes>::new(16);
    let gone = ctx.relay.is_some().then(|| ctx.gone());
    tokio::spawn(async move {
        // 릴레이 요청이 멈추면(기기 해지, 휴대폰의 abort) 다음 줄을 기다리지 않고 바로 닫는다. 작업은 계속한다.
        let forward = async {
            while let Some(line) = lines.recv().await {
                if tx.send_data(ndjson_line(&line).into()).await.is_err() {
                    break;
                }
            }
        };
        match gone {
            Some(gone) => {
                tokio::select! { _ = forward => {}, _ = gone => {} }
            }
            None => forward.await,
        }
    });
    Ok(reply(200, &[(header::CONTENT_TYPE, &content_type), (header::CACHE_CONTROL, "no-store"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], Body::new(body)))
}

/// 이 프로필이 저장한 근거만 연다. 원본이 그대로면 앞뒤 문맥과 함께, 원격 오프라인이나 원본 삭제면 저장된 당시 발췌를 준다.
async fn evidence_for(app: &App, ctx: &Ctx) -> Result<JsValue> {
    let session_id = ctx.param("id").filter(|id| !id.is_empty());
    let reference = ctx.param("ref").filter(|r| is_ref_id(r));
    let (Some(session_id), Some(reference)) = (session_id, reference) else {
        return Err(Error::new(400, t(app.store.lang(), "server.evidence.bad_request")));
    };
    evidence(app, &session_id, &reference, &ctx.profile_id()).await
}

/// 세션 하나의 근거 하나. 텔레그램 봇의 원문 버튼도 같은 규칙으로 연다.
pub(crate) async fn evidence(app: &App, session_id: &str, reference: &str, profile_id: &JsValue) -> Result<JsValue> {
    let lang = app.store.lang();
    let rows = app.store.history(Some(session_id), profile_id).await?;
    let mut saved = None;
    // rows.flatMap((row) => row.answer?.citations ?? []).find(...)
    'rows: for row in &rows {
        let citations = row.get("answer").get("citations");
        let list = match citations {
            JsValue::Array(items) => items.as_slice(),
            v if v.is_nullish() => &[],
            v => std::slice::from_ref(v),
        };
        for citation in list {
            if citation.is_nullish() {
                let kind = if matches!(citation, JsValue::Null) { "null" } else { "undefined" };
                return Err(Error::internal(format!("Cannot read properties of {kind} (reading 'id')")));
            }
            if is_str(citation.get("id"), &reference) && is_str(citation.get("sessionId"), &session_id) {
                saved = Some(citation);
                break 'rows;
            }
        }
    }
    let Some(saved) = saved else {
        return Err(Error::new(404, t(lang, "server.evidence.not_saved")));
    };
    // 원격 오프라인·원본 삭제도 저장된 근거와 구분해서 보여 준다.
    if let Ok(md) = app.catalog.transcript(&session_id).await
        && let Ok(result) = resolve_evidence_in(&md, &session_id, &reference, lang)
        && result.get("available").truthy()
    {
        return Ok(result);
    }
    let selected = object([
        ("id", saved.get("id").clone()),
        ("text", saved.get("excerpt").clone()),
        ("role", saved.get("role").clone()),
        ("timestamp", saved.get("timestamp").clone()),
        ("agent", saved.get("agent").clone()),
    ]);
    Ok(object([("available", JsValue::Bool(false)), ("message", s(t(lang, "server.evidence.saved_only"))), ("selected", selected), ("before", arr(vec![])), ("after", arr(vec![]))]))
}

/// 한 요청의 읽기 전용 모습.
struct Ctx {
    method: Method,
    path: String,
    query: String,
    headers: HeaderMap,
    remote: SocketAddr,
    conn: ConnFd,
    /// 릴레이로 온 요청의 끊김 신호(보내는 쪽이 버려지면 끝). 있으면 릴레이 요청이고 이 컴퓨터의 요청이 아니다.
    relay: Option<watch::Receiver<()>>,
}

impl Ctx {
    fn param(&self, name: &str) -> Option<String> {
        query_get(&self.query, name)
    }

    /// `searchParams.get(name) ?? "default"`.
    fn profile_id(&self) -> JsValue {
        s(&self.param("profileId").unwrap_or_else(|| "default".to_string()))
    }

    /// `searchParams.get("id") || undefined`.
    fn session_id(&self) -> Option<String> {
        self.param("id").filter(|id| !id.is_empty())
    }

    fn local(&self) -> bool {
        self.relay.is_none() && local_request(self.remote, &self.headers)
    }

    /// 상대가 떠나면 끝난다. 브라우저는 소켓이 닫힐 때, 릴레이 요청은 요청 작업이 멈출 때(기기 해지, 휴대폰의 abort).
    fn gone(&self) -> impl Future<Output = ()> + Send + 'static {
        let (conn, relay) = (self.conn, self.relay.clone());
        async move {
            match relay {
                Some(mut cancel) => while cancel.changed().await.is_ok() {},
                None => peer_closed(conn).await,
            }
        }
    }
}

/// `input.profileId ?? "default"`.
fn input_profile(input: &JsValue) -> JsValue {
    input.get("profileId").or(&s("default")).clone()
}

pub async fn handle(State(app): State<Arc<App>>, ConnectInfo(remote): ConnectInfo<SocketAddr>, req: Request) -> Reply {
    let (parts, body) = req.into_parts();
    let ctx = Ctx {
        path: pathname(parts.uri.path()),
        query: parts.uri.query().unwrap_or("").to_string(),
        method: parts.method,
        headers: parts.headers,
        remote,
        conn: parts.extensions.get::<ConnFd>().copied().unwrap_or(ConnFd(None)),
        relay: None,
    };
    // 연결이 끊겨도 처리는 끝까지 한다(0.x 는 쓰기 사슬이 소켓과 무관하게 끝난다). hyper 는 연결이 닫히면 처리기 future 를 버리므로 따로 띄운다.
    // 본문도 띄우기 전에 받는다. 연결 쪽이 닫힌 뒤에는 hyper 가 본문 줄기를 더 밀어 주지 않는다.
    let body = buffer_body(body).await;
    let api = ctx.path.starts_with("/api/");
    let lang = app.store.lang();
    let mut res = tokio::spawn(async move { guarded(&app, &ctx, body).await })
        .await
        .unwrap_or_else(|_| error_reply(&Error::internal(t(lang, "server.routes.failed"))));
    // Personal records must never enter browser/proxy caches, including PWA use.
    if api {
        res.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().expect("static header"));
    }
    res
}

/// 본문을 상한(64KiB)까지만 받아 메모리 본문으로 바꾼다. 넘으면 상한을 넘는 길이의 본문을 돌려줘 읽는 쪽이 413 으로 답하게 한다(형식 확인 415 가 먼저다).
async fn buffer_body(mut body: Body) -> Body {
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(Ok(frame)) = body.frame().await {
        if let Some(data) = frame.data_ref() {
            bytes.extend_from_slice(data);
            if bytes.len() > MAX_BODY {
                bytes.truncate(MAX_BODY + 1);
                break;
            }
        }
    }
    Body::from(bytes)
}

async fn guarded(app: &App, ctx: &Ctx, body: Body) -> Reply {
    let lang = app.store.lang();
    // 다른 사이트가 DNS 를 자기 도메인으로 돌린 뒤 이 컴퓨터로 요청을 보내는 것을 막는다(ADR 0075).
    let host = ctx.headers.get(header::HOST).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    if !known_host(host.as_deref(), &app.settings.host, app.share.config_host(app), ctx.remote.ip().to_canonical().is_loopback()) {
        return error_reply(&Error::new(403, t(lang, "server.routes.unknown_host")));
    }
    // 다른 사이트의 페이지가 보낸 요청은 받지 않는다(CSRF). 브라우저가 붙이는 표시라 Host·Content-Type 과 별개로 한 겹 더 막는다.
    let site = ctx.headers.get("sec-fetch-site").map(|v| String::from_utf8_lossy(v.as_bytes()).trim().to_lowercase());
    if site.as_deref() == Some("cross-site") {
        return error_reply(&Error::new(403, t(lang, "server.routes.cross_site")));
    }
    answer(app, ctx, body).await
}

async fn answer(app: &App, ctx: &Ctx, body: Body) -> Reply {
    match route(app, ctx, body).await {
        Ok(Some(res)) => res,
        Ok(None) => json(404, &object([("error", s("not found"))])),
        Err(e) => error_reply(&Error { message: e.message_in(app.store.lang()).to_string(), ..e }),
    }
}

/// 모바일 릴레이로 온 요청(`relay/client.rs`). 허용 경로(`is_relay_allowed`, 정규형만)가 아니면 403. 이 컴퓨터의 요청이 아니므로 `require_local` 은 늘 거절한다.
/// 브라우저가 아니라 Host, sec-fetch-site 가드는 보지 않는다. `cancel` 의 보내는 쪽이 버려지면 열린 SSE, NDJSON 스트림이 닫힌다.
/// `handle` 처럼 처리는 따로 띄워, 요청이 멈춰도 쓰기는 끝까지 한다.
pub(crate) async fn dispatch_relay(app: &Arc<App>, method: Method, uri: String, headers: HeaderMap, body: Vec<u8>, cancel: watch::Receiver<()>) -> Reply {
    let lang = app.store.lang();
    let (raw, query) = uri.split_once('?').unwrap_or((&uri, ""));
    let path = pathname(raw);
    let mut res = if path != raw || !crate::relay::allowlist::is_relay_allowed(&method, &path) {
        error_reply(&Error::new(403, t(lang, "server.relay.forbidden")))
    } else {
        let ctx = Ctx { method, path, query: query.to_string(), headers, remote: SocketAddr::from(([0, 0, 0, 0], 0)), conn: ConnFd(None), relay: Some(cancel) };
        let app = app.clone();
        tokio::spawn(async move { answer(&app, &ctx, Body::from(body)).await }).await.unwrap_or_else(|_| error_reply(&Error::internal(t(lang, "server.routes.failed"))))
    };
    res.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().expect("static header"));
    res
}

fn static_reply(ctx: &Ctx, app: &App) -> Option<Reply> {
    if ctx.method != Method::GET {
        return None;
    }
    if ctx.path == "/" {
        let html = render_index(&String::from_utf8_lossy(&web_file("index.html")?), app.version, app.store.lang());
        return Some(reply(200, &[(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], html));
    }
    // PWA 이름과 설명은 지금 언어로 만들어 보낸다. 헤더는 다른 내장 파일과 같다.
    if ctx.path == "/manifest.webmanifest" {
        let body = manifest(&String::from_utf8_lossy(&web_file("manifest.webmanifest")?), app.store.lang())?;
        return Some(reply(200, &[(header::CONTENT_TYPE, "application/manifest+json; charset=utf-8"), (header::CACHE_CONTROL, "no-cache"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], body));
    }
    if ctx.path == "/favicon.svg" {
        return Some(reply(200, &[(header::CONTENT_TYPE, "image/svg+xml"), (header::CACHE_CONTROL, "no-cache")], web_file("favicon.svg")?));
    }
    let (_, file, mime, cache) = STATIC_ASSETS.iter().find(|(path, ..)| *path == ctx.path)?;
    let nosniff = header::X_CONTENT_TYPE_OPTIONS;
    Some(reply(200, &[(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, cache.unwrap_or("no-cache")), (nosniff, "nosniff")], web_file(file)?))
}

/// HTML 글과 속성 값에 넣을 수 있게 바꾼다.
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// 카탈로그 하나를 `<script type="application/json">` 안에 넣을 JSON 으로. `<` 를 `\u003c` 로 바꿔 번역문 안의 `</script>`, `<!--` 가 문서를 깨지 못하게 한다.
fn catalog_json(catalog: &std::collections::HashMap<String, String>) -> String {
    let mut entries: Vec<_> = catalog.iter().collect();
    entries.sort();
    let mut out = docent_core::js::JsObject::new();
    for (key, value) in entries {
        out.set(key, s(value));
    }
    stringify(&JsValue::Object(out)).unwrap_or_default().replace('<', "\\u003c")
}

/// index.html 을 지금 언어로 그린다(ADR 0095 4절): `{{t:키}}` 는 이스케이프한 화면 글, `__DOCENT_VERSION__`, `<html lang>` 자리 `__DOCENT_LANG__`,
/// 카탈로그 자리 `__DOCENT_I18N__`. `{{t:}}` 를 먼저 채워 카탈로그 JSON 안의 글은 건드리지 않는다.
fn render_index(html: &str, version: &str, lang: Lang) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find("{{t:") {
        let after = &rest[at + 4..];
        let Some(end) = after.find("}}") else { break };
        out.push_str(&rest[..at]);
        out.push_str(&escape_html(t(lang, &after[..end])));
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out.replace("__DOCENT_VERSION__", version)
        .replace("__DOCENT_RELEASE__", docent_core::RELEASE)
        .replace("__DOCENT_LANG__", lang.tag())
        .replace("__DOCENT_I18N__", &catalog_json(&page_catalog(lang)))
}

/// 화면에 보낼 카탈로그. 이 컴퓨터 세션의 기기 이름(`session.local_host`)은 서버 컴퓨터 이름으로 바꾼다(ADR 0101).
fn page_catalog(lang: Lang) -> std::collections::HashMap<String, String> {
    let mut out = catalog(lang).clone();
    if let Some(name) = docent_core::session_view::local_host() {
        out.insert("session.local_host".to_string(), name.to_string());
    }
    out
}

/// `manifest.webmanifest` 의 이름, 짧은 이름, 설명, 언어를 지금 언어로 바꾼다. 나머지 항목은 파일 그대로.
fn manifest(text: &str, lang: Lang) -> Option<String> {
    let mut value = docent_core::js::parse(text).ok()?;
    for (field, key) in [("name", "app.name"), ("short_name", "app.short_name"), ("description", "app.description")] {
        jv::set(&mut value, field, s(t(lang, key)));
    }
    jv::set(&mut value, "lang", s(lang.tag()));
    let mut out = docent_core::js::stringify_indent(&value, "  ")?;
    out.push('\n');
    Some(out)
}

/// `/api/<prefix>/<id>` 의 `<id>`(슬래시 없는 한 조각)를 `decodeURIComponent` 로 푼다.
fn tail<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    path.strip_prefix(prefix).filter(|rest| !rest.is_empty() && !rest.contains('/'))
}

/// `/api/health`. 0.x 의 키 순서(app, version, pid) 뒤에 새 키를 붙인다: 보여 줄 전체 버전(`release`, 후보면 `-rc.N` 까지), 지금 언어(ADR 0095),
/// Jev 가 켜졌는지, 저장소에서 읽지 못한 비밀의 이유(값은 없다, 없으면 null). 버전 맞대기는 늘 `X.Y.Z` 인 `version` 으로 한다.
fn health(app: &App) -> JsValue {
    let reason = |name: &str| app.secret_failure_reason(name).map_or(JsValue::Null, |reason| s(&reason));
    object([
        ("app", s("vibecoder-docent")),
        ("version", s(app.version)),
        ("pid", JsValue::Number(f64::from(std::process::id()))),
        ("release", s(docent_core::RELEASE)),
        ("language", s(app.store.lang().tag())),
        ("jev", JsValue::Bool(app.jev.enabled())),
        ("secretStore", object([("jev", reason(crate::secret::JEV_KEY)), ("telegram", reason(crate::secret::TELEGRAM_TOKEN))])),
        // 다른 컴퓨터가 이 컴퓨터 세션의 기기 이름으로 쓴다(ADR 0102). 앞 키의 순서는 그대로 두고 맨 뒤에 붙인다.
        ("machine", docent_core::session_view::local_host().map_or(JsValue::Null, |name| s(&name))),
    ])
}

/// 원본 기록 보관이 켜졌는지, 보관본이 있는지, 원본이 지워져 보관본만 남은 세션 수와 그 크기.
async fn archive_status(app: &App) -> Result<JsValue> {
    let on = app.store.config().await.get("archive") == &JsValue::Bool(true);
    let (sessions, bytes) = app.catalog.kept_only().await?;
    let any = app.settings.docent_home.join("archive").is_dir();
    Ok(object([("on", JsValue::Bool(on)), ("any", JsValue::Bool(any)), ("sessions", JsValue::Number(sessions as f64)), ("bytes", JsValue::Number(bytes as f64))]))
}

async fn route(app: &App, ctx: &Ctx, body: Body) -> Result<Option<Reply>> {
    if let Some(res) = static_reply(ctx, app) {
        return Ok(Some(res));
    }
    let store = &app.store;
    // 이 요청이 만드는 오류 글의 언어.
    let lang = store.lang();
    let (get, post, patch) = (ctx.method == Method::GET, ctx.method == Method::POST, ctx.method == Method::PATCH);
    let path = ctx.path.as_str();
    let ok = |value: JsValue| Ok(Some(json(200, &value)));
    match path {
        "/api/health" if get => return ok(health(app)),
        // 정본은 config.json 의 language. 세 값만 받고 저장한 뒤 메모리도 바꾼다. 다음 설명부터 새 언어다(ADR 0095 1절).
        "/api/language" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            let lang = input.get("language").as_str().and_then(|tag| Lang::parse(&tag.to_utf8_lossy()));
            let Some(lang) = lang else { return Err(Error::new(400, t(app.store.lang(), "server.language.invalid"))) };
            store.set_language(lang).await?;
            // 텔레그램 명령 설명도 새 언어로 다시 등록한다(ADR 0095 1절).
            if let crate::BotSlot::Running(bot) = &*app.bot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) {
                bot.refresh_commands();
            }
            return ok(object([("language", s(lang.tag()))]));
        }
        "/api/bot" if get => return ok(app.bot_status()),
        "/api/host" if get => return ok(app.share.status(app.settings.port)),
        // 공유 켜고 끄기는 서버를 켠 컴퓨터의 화면에서만 한다(다른 컴퓨터 연결과 같은 규칙).
        "/api/host" if post => {
            peers::require_local(ctx.local(), lang)?;
            let input = read_json_object(&ctx.headers, body, lang).await?;
            let JsValue::Bool(on) = input.get("tailscale") else { return Err(Error::new(400, t(lang, "server.routes.tailscale_bool"))) };
            return ok(app.share.set(app, *on).await?);
        }
        "/api/usage" if get => return ok(crate::usage::status()),
        "/api/archive" if get => return ok(archive_status(app).await?),
        // 켜고 끄기, 지우기는 서버를 켠 컴퓨터의 화면에서만 한다.
        "/api/archive" if post => {
            peers::require_local(ctx.local(), lang)?;
            let input = read_json_object(&ctx.headers, body, lang).await?;
            let JsValue::Bool(on) = input.get("on") else { return Err(Error::new(400, "on must be a boolean")) };
            store.save_config(&object([("archive", JsValue::Bool(*on))])).await?;
            if *on {
                app.catalog.keep_originals().await?;
            }
            return ok(archive_status(app).await?);
        }
        "/api/archive" if ctx.method == Method::DELETE => {
            peers::require_local(ctx.local(), lang)?;
            app.catalog.drop_kept().await?;
            return ok(archive_status(app).await?);
        }
        "/api/machine" if get => return ok(crate::machine::status(app, ctx.local()).await),
        // 이름 바꾸기는 서버를 켠 컴퓨터의 화면에서만 한다(다른 컴퓨터 연결과 같은 규칙).
        "/api/machine" if post => {
            peers::require_local(ctx.local(), lang)?;
            let input = read_json_object(&ctx.headers, body, lang).await?;
            return ok(crate::machine::set(app, &input).await?);
        }
        "/api/peers" if get => return ok(app.peers.status(app, ctx.local()).await),
        // 붙이기·떼기·찾기는 서버를 켠 컴퓨터의 화면에서만 한다. 테일스케일로 연 화면이 이 서버에게 아무 주소나 부르게 하면 안 된다.
        "/api/peers" if post => {
            peers::require_local(ctx.local(), lang)?;
            let input = read_json_object(&ctx.headers, body, lang).await?;
            return ok(app.peers.set(app, &input).await?);
        }
        "/api/peers/discover" if get => {
            peers::require_local(ctx.local(), lang)?;
            return ok(app.peers.discover().await?);
        }
        // 다른 AI 도구 연결(ADR 0156). 프로그램을 띄우는 일이라 서버를 켠 컴퓨터의 화면에서만 하고, 화면은 이름만 보낸다.
        "/api/agents" if get => {
            peers::require_local(ctx.local(), lang)?;
            return ok(crate::acp::status(app.catalog.acp(), lang).await);
        }
        "/api/agents" if post => {
            peers::require_local(ctx.local(), lang)?;
            let input = read_json_object(&ctx.headers, body, lang).await?;
            return ok(crate::acp::set(app.catalog.acp(), store, &input, lang).await?);
        }
        // 설명할 AI 확인(ADR 0159). 모델을 한 번 부르므로 버튼이나 `docent doctor --probe` 로만 온다.
        "/api/agents/check" if post => {
            peers::require_local(ctx.local(), lang)?;
            read_json_object(&ctx.headers, body, lang).await?;
            let _ = crate::acp::probe(&app.runner, lang).await;
            return ok(crate::acp::status(app.catalog.acp(), lang).await);
        }
        // 모바일 릴레이 설정은 이 컴퓨터의 화면에서만 본다. 페어링 코드와 QR 이 들어 있다.
        "/api/relay" if get => {
            peers::require_local(ctx.local(), lang)?;
            return ok(app.relay.status(lang)?);
        }
        "/api/relay" if post => {
            peers::require_local(ctx.local(), lang)?;
            let input = read_json_object(&ctx.headers, body, lang).await?;
            let JsValue::Bool(on) = input.get("enabled") else { return Err(Error::new(400, t(lang, "server.relay.enabled_bool"))) };
            return ok(app.relay.set_enabled(app, *on).await?);
        }
        "/api/relay/code" if post => {
            peers::require_local(ctx.local(), lang)?;
            return ok(app.relay.new_code(lang)?);
        }
        "/api/update" if get => return ok(update::status(app, ctx.local(), ctx.param("fresh").as_deref() == Some("1")).await?),
        "/api/update" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            if input.get("apply") != &JsValue::Bool(true) {
                return Err(Error::new(400, t(lang, "server.routes.apply_true")));
            }
            return ok(update::apply(app, ctx.local()).await?);
        }
        "/api/models" if get => return ok(models::model_catalog(lang).await?),
        "/api/evidence" if get => return ok(evidence_for(app, ctx).await?),
        // local=1 은 다른 컴퓨터의 도슨트가 부르는 목록이다. 이 컴퓨터 세션만 준다. 서로 붙인 두 컴퓨터가 끝없이 서로 묻지 않게 한다 (ADR 0080).
        "/api/sessions" if get => return ok(arr(app.catalog.list(ctx.param("local").as_deref() == Some("1")).await?)),
        // 에이전트가 자기 세션 파일 경로를 알려 주면 도슨트 세션 id 로 바꾼다 (docent herdr, ADR 0044).
        "/api/sessions/resolve" if get => return ok(object([("id", s(&app.catalog.resolve(&ctx.param("path").unwrap_or_default()).await?))])),
        "/api/transcript" if get => {
            let md = app.catalog.transcript(&ctx.param("id").unwrap_or_default()).await?;
            return Ok(Some(reply(200, &[(header::CONTENT_TYPE, "text/markdown; charset=utf-8")], md.as_str().to_owned())));
        }
        // 프로필에서 모델을 고르지 않았을 때 설명에 쓰일 이 세션의 모델 (ADR 0069). model 이 null 이면 omp 기본 모델로 설명한다.
        "/api/session-model" if get => {
            let id = ctx.param("id").unwrap_or_default();
            let host = app.catalog.provider_id(&id)?;
            let md = app.catalog.transcript(&id).await?;
            return ok(models::session_model(&md, &host).await);
        }
        "/api/profiles" if get => return ok(learning::profiles(store).await?),
        "/api/profiles" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            return Ok(Some(json(201, &learning::create_profile(store, input.get("name")).await?)));
        }
        "/api/learning" if get => {
            let items = learning::learning_items(store, &ctx.profile_id()).await?;
            return ok(object([("items", arr(items))]));
        }
        "/api/history" if get => {
            let rows = store.history(ctx.session_id().as_deref(), &ctx.profile_id()).await?;
            // 앱이 만든 요청문은 화면에 보일 행동 이름을 지금 언어로 붙인다. 요청문은 언어와 상관없이 같아 옛 기록도 같은 이름으로 풀린다.
            let lang = store.lang();
            let rows = rows
                .into_iter()
                .map(|row| match action_of(row.get("question")) {
                    Some(action) => {
                        let mut out = jv::spread(&row);
                        out.set("display", s(t(lang, &format!("action.{action}"))));
                        JsValue::Object(out)
                    }
                    None => row,
                })
                .collect();
            return ok(arr(rows));
        }
        "/api/favorites" if get => return ok(arr(store.favorites(&ctx.profile_id(), ctx.session_id().as_deref()).await?)),
        "/api/favorites" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            let id = input.get("id");
            if !id.as_str().is_some_and(|id| !id.is_empty() && id.len() <= 2048) || !matches!(input.get("favorite"), JsValue::Bool(_)) {
                return Err(Error::new(400, t(lang, "server.routes.favorite_input")));
            }
            let focus = parse_focus(input.get("focus"))?;
            let on = matches!(input.get("favorite"), JsValue::Bool(true));
            let id = to_js_string(id).to_utf8_lossy();
            return ok(store.set_favorite(&input_profile(&input), &id, focus, on).await?);
        }
        "/api/session-about" if get => {
            let Some(id) = ctx.session_id() else { return Err(Error::new(400, t(lang, "server.about.no_session"))) };
            return ok(app.ask.session_about(&ctx.profile_id(), &id).await?);
        }
        "/api/session-prefs" if get => return ok(arr(store.session_prefs(&ctx.profile_id()).await?)),
        "/api/session-prefs" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            let mut patch = docent_core::js::JsObject::new();
            for key in ["name", "pinned"] {
                if let Some(value) = input.as_object().and_then(|o| o.get(key)) {
                    patch.set(key, value.clone());
                }
            }
            return ok(store.set_session_pref(&input_profile(&input), input.get("id"), &JsValue::Object(patch)).await?);
        }
        "/api/wiki" if get => return ok(wiki::wiki(&store.history(None, &ctx.profile_id()).await?)?),
        "/api/review/terms" if get => return ok(review::terms(&store.history(None, &ctx.profile_id()).await?, &app.ask.book(&ctx.profile_id()).await)?),
        "/api/review/term" if get => {
            return ok(review::term(&store.history(None, &ctx.profile_id()).await?, &ctx.param("key").unwrap_or_default(), &app.ask.book(&ctx.profile_id()).await)?);
        }
        "/api/review/define" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            return ok(app.ask.define_term(&input_profile(&input), &jv::string_or_empty(input.get("key"))).await?);
        }
        "/api/review/topics" if get => return ok(review::topics(store, &ctx.profile_id()).await?),
        "/api/review/topic" if get => return ok(review::topic(store, &ctx.profile_id(), &ctx.param("id").unwrap_or_default()).await?),
        "/api/folders" if get => return ok(object([("folders", arr(store.folders(&ctx.profile_id()).await?))])),
        "/api/folders" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            return Ok(Some(json(201, &store.create_folder(&input_profile(&input), input.get("name")).await?)));
        }
        "/api/wiki/extract" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            return ok(app.ask.extract_keywords(&input_profile(&input)).await?);
        }
        "/api/ask" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            return Ok(Some(respond_ask(app, ctx, app.ask.open(&input).await?).await?));
        }
        "/api/ask/detail" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            return Ok(Some(respond_ask(app, ctx, app.ask.open_detail(&input).await?).await?));
        }
        "/api/ask/cancel" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            return ok(object([("cancelled", JsValue::Bool(app.ask.cancel(&input).await?))]));
        }
        "/api/ask/steer" if post => {
            let input = read_json_object(&ctx.headers, body, lang).await?;
            app.ask.steer(&input).await?;
            return ok(object([("steered", JsValue::Bool(true))]));
        }
        "/api/jobs" if get => {
            let profile_id = ctx.param("profileId").unwrap_or_else(|| "default".to_string());
            return ok(arr(app.ask.list(&profile_id, &ctx.param("id").unwrap_or_default()).await?));
        }
        "/api/glossary" if get => return ok(arr(glossary(&store.history(None, &ctx.profile_id()).await?))),
        "/api/live" if get => return Ok(Some(live(app, ctx).await?)),
        "/api/prefetch" if get => {
            let profile_id = ctx.param("profileId").unwrap_or_else(|| "default".to_string());
            let current = learning::profile(store, &s(&profile_id)).await?;
            let mut out = docent_core::js::JsObject::new();
            out.set("enabled", current.get("autoExplain").clone());
            out.spread(&app.hub.status(&profile_id));
            return ok(JsValue::Object(out));
        }
        _ => {}
    }
    if let Some(id) = tail(path, "/api/profiles/").filter(|_| patch) {
        let id = decode_uri_component(id)?;
        let input = read_json_object(&ctx.headers, body, lang).await?;
        return ok(learning::update_profile(store, &s(&id), &input).await?);
    }
    if let Some(rest) = path.strip_prefix("/api/folders/") {
        let (id, items) = rest.strip_suffix("/items").map_or((rest, false), |id| (id, true));
        if !id.is_empty() && !id.contains('/') {
            let id = decode_uri_component(id)?;
            if items && post {
                let input = read_json_object(&ctx.headers, body, lang).await?;
                return ok(store.set_folder_item(&input_profile(&input), &id, &input).await?);
            }
            if !items && patch {
                let input = read_json_object(&ctx.headers, body, lang).await?;
                return ok(store.rename_folder(&input_profile(&input), &id, input.get("name")).await?);
            }
            if !items && ctx.method == Method::DELETE {
                return ok(store.delete_folder(&ctx.profile_id(), &id).await?);
            }
        }
    }
    if let Some(id) = tail(path, "/api/relay/devices/").filter(|_| ctx.method == Method::DELETE) {
        peers::require_local(ctx.local(), lang)?;
        return ok(app.relay.revoke(&decode_uri_component(id)?, lang)?);
    }
    if let Some(id) = tail(path, "/api/learning/").filter(|_| patch) {
        let id = decode_uri_component(id)?;
        let input = read_json_object(&ctx.headers, body, lang).await?;
        return ok(learning::feedback(store, &s(&id), &input_profile(&input), input.get("status"), input.get("unresolved")).await?);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use crate::store::Store;
    use docent_core::dialogue::EVENT_REQUEST;
    use docent_core::js::parse;

    #[test]
    fn index_is_rendered_in_the_language_and_translations_cannot_break_the_document() {
        let html = r#"<html lang="__DOCENT_LANG__"><title>{{t:app.name}}</title><b title="{{t:action.explain}}">v__DOCENT_VERSION__</b><script type="application/json" id="i18n">__DOCENT_I18N__</script>{{t:"#;
        let en = render_index(html, "1.2.3", Lang::En);
        assert!(en.starts_with(r#"<html lang="en"><title>Vibecoder Docent</title>"#), "{en}");
        assert!(en.contains(&format!(r#"title="{}">v1.2.3</b>"#, escape_html(t(Lang::En, "action.explain")))) && en.ends_with("</script>{{t:"), "{en}");
        assert!(render_index(html, "1", Lang::ZhCn).starts_with(r#"<html lang="zh-CN">"#));
        assert_eq!(escape_html(r#"<a href="x">&'"#), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;");
        let hostile: std::collections::HashMap<String, String> = [("k".to_string(), "</script><!-- x".to_string())].into();
        let json = catalog_json(&hostile);
        assert!(!json.contains('<'), "{json}");
        assert_eq!(parse(&json).unwrap().get("k").as_str().unwrap().to_utf8_lossy(), "</script><!-- x");
    }

    #[test]
    fn manifest_names_follow_the_language() {
        let file = String::from_utf8(web_file("manifest.webmanifest").unwrap()).unwrap();
        let ko = parse(&manifest(&file, Lang::Ko).unwrap()).unwrap();
        let original = parse(&file).unwrap();
        assert_eq!(stringify(&ko), stringify(&original), "ko 는 파일과 같은 값");
        let en = parse(&manifest(&file, Lang::En).unwrap()).unwrap();
        assert_eq!((en.get("name"), en.get("short_name"), en.get("lang")), (&s("Vibecoder Docent"), &s("Docent"), &s("en")));
        assert_eq!(en.get("icons"), original.get("icons"));
    }

    async fn call(app: &App, method: Method, target: &str, body: &str) -> (u16, JsValue) {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        let ctx = Ctx { method, path: path.to_string(), query: query.to_string(), headers, remote: "127.0.0.1:1".parse().unwrap(), conn: ConnFd(None), relay: None };
        let res = match route(app, &ctx, Body::from(body.to_string())).await {
            Ok(Some(res)) => res,
            Ok(None) => panic!("no route {target}"),
            Err(e) => error_reply(&e),
        };
        let status = res.status().as_u16();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, parse(&String::from_utf8_lossy(&bytes)).unwrap())
    }

    /// 언어를 바꾸면 health 와 config.json 이 따르고, 기록의 요청문은 지금 언어의 행동 이름으로 보인다. 잘못된 값은 400.
    #[tokio::test]
    async fn language_api_and_action_display_names() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("state");
        let env = |name: &str| (name == "HOME").then(|| dir.path().to_string_lossy().into_owned());
        let settings = Settings::resolve(&env, home.clone(), JsValue::Undefined).unwrap();
        let app = App::new(settings, Store::new(home.clone()), "0.0.0", dir.path()).unwrap();
        let record = |question: &str| object([("profileId", s("default")), ("sessionId", s("s1")), ("ts", s("2026-01-01T00:00:00.000Z")), ("question", s(question))]);
        app.store
            .update_state(|state| {
                let records = state.get_mut("records").and_then(JsValue::as_array_mut).unwrap();
                records.push(record(EVENT_REQUEST[0]));
                records.push(record("내가 쓴 질문"));
                Ok(())
            })
            .await
            .unwrap();
        let displays = |rows: &JsValue| rows.as_array().unwrap().iter().map(|r| r.get("display").clone()).collect::<Vec<_>>();

        let (_, rows) = call(&app, Method::GET, "/api/history?id=s1", "").await;
        assert_eq!(displays(&rows), [s("쉽게 설명해줘"), JsValue::Undefined]);
        assert_eq!(call(&app, Method::GET, "/api/health", "").await.1.get("language"), &s("ko"));

        let (status, body) = call(&app, Method::POST, "/api/language", r#"{"language":"zh-TW"}"#).await;
        assert_eq!((status, body.get("error")), (400, &s(t(Lang::Ko, "server.language.invalid"))));
        assert_eq!(call(&app, Method::POST, "/api/language", r#"{"language":"en"}"#).await, (200, object([("language", s("en"))])));
        assert_eq!(call(&app, Method::GET, "/api/health", "").await.1.get("language"), &s("en"));
        assert_eq!(docent_core::i18n::configured_language(&home), Some(Lang::En));
        let (_, rows) = call(&app, Method::GET, "/api/history?id=s1", "").await;
        assert_eq!(displays(&rows), [s(t(Lang::En, "action.explain")), JsValue::Undefined]);
        assert_ne!(t(Lang::En, "action.explain"), "쉽게 설명해줘");
    }

    fn test_app(dir: &tempfile::TempDir) -> App {
        let home = dir.path().join("state");
        let env = |name: &str| (name == "HOME").then(|| dir.path().to_string_lossy().into_owned());
        let settings = Settings::resolve(&env, home.clone(), JsValue::Undefined).unwrap();
        App::new(settings, Store::new(home), "0.0.0", dir.path()).unwrap()
    }

    /// topics 의 sample 은 자동 설명을 건너뛰고 직접 물은 가장 최근 질문을 고른다. 원본이 없는 설명은 목록을 깨지 않는다. topic 상세는 없으면 404.
    #[tokio::test]
    async fn review_topics_sample_and_topic_detail() {
        let dir = tempfile::tempdir().unwrap();
        let app = test_app(&dir);
        call(&app, Method::GET, "/api/profiles", "").await;
        let record = |id: &str, q: &str, auto: bool| {
            object([("recordId", s(id)), ("profileId", s("default")), ("ts", s("2026-01-01T00:00:00Z")), ("question", s(q)), ("auto", JsValue::Bool(auto)), ("answer", object([("raw", s("a"))]))])
        };
        let ex = |id: &str| object([("recordId", s(id))]);
        app.store
            .update_state(|state| {
                let records = state.get_mut("records").and_then(JsValue::as_array_mut).unwrap();
                records.extend([record("r1", "옛  질문", false), record("r2", "새\n  질문", false), record("r3", "자동", true)]);
                jv::set(state, "items", arr(vec![
                    object([("id", s("i1")), ("profileId", s("default")), ("concept", s("c")), ("lastSeen", s("2026-01-02")), ("explanations", arr(vec![ex("r1"), ex("r2"), ex("r3"), ex("gone")]))]),
                    object([("id", s("i2")), ("profileId", s("default")), ("concept", s("d")), ("lastSeen", s("2026-01-03")), ("explanations", arr(vec![ex("r3")]))]),
                ]));
                Ok(())
            })
            .await
            .unwrap();
        let (status, body) = call(&app, Method::GET, "/api/review/topics", "").await;
        assert_eq!(status, 200);
        let topics = body.get("topics").as_array().unwrap();
        assert_eq!((topics[0].get("id"), topics[0].get("sample")), (&s("i2"), &s("")));
        assert_eq!((topics[1].get("id"), topics[1].get("sample")), (&s("i1"), &s("새 질문")));
        assert!(topics[1].get("explanations").is_nullish());
        let (status, body) = call(&app, Method::GET, "/api/review/topic?id=i2", "").await;
        assert_eq!((status, body.get("explanations").as_array().unwrap()[0].get("question")), (200, &s("자동")));
        assert_eq!(call(&app, Method::GET, "/api/review/topic?id=none", "").await.0, 404);
    }

    #[tokio::test]
    async fn folders_create_rename_delete_items_and_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let app = test_app(&dir);
        call(&app, Method::GET, "/api/profiles", "").await;
        let (_, other) = call(&app, Method::POST, "/api/profiles", r#"{"name":"work"}"#).await;
        let other = jv::string_of(other.get("id"));

        assert_eq!(call(&app, Method::POST, "/api/folders", r#"{"name":"  "}"#).await.0, 400);
        assert_eq!(call(&app, Method::POST, "/api/folders", &format!(r#"{{"name":"{}"}}"#, "가".repeat(41))).await.0, 400);
        let (status, folder) = call(&app, Method::POST, "/api/folders", r#"{"name":" 러스트 "}"#).await;
        assert_eq!((status, folder.get("name"), folder.get("profileId")), (201, &s("러스트"), &JsValue::Undefined));
        assert_eq!(call(&app, Method::POST, "/api/folders", r#"{"name":"러스트"}"#).await.0, 409);
        let id = jv::string_of(folder.get("id"));
        call(&app, Method::POST, "/api/folders", r#"{"name":"웹"}"#).await;
        assert_eq!(call(&app, Method::PATCH, &format!("/api/folders/{id}"), r#"{"name":"웹"}"#).await.0, 409);
        let (status, renamed) = call(&app, Method::PATCH, &format!("/api/folders/{id}"), r#"{"name":"Rust"}"#).await;
        assert_eq!((status, renamed.get("name")), (200, &s("Rust")));

        let items = format!("/api/folders/{id}/items");
        assert_eq!(call(&app, Method::POST, &items, r#"{"kind":"x","key":"a","on":true}"#).await.0, 400);
        assert_eq!(call(&app, Method::POST, &items, r#"{"kind":"term","key":"","on":true}"#).await.0, 400);
        call(&app, Method::POST, &items, r#"{"kind":"term","key":"rust","on":true}"#).await;
        call(&app, Method::POST, &items, r#"{"kind":"topic","key":"i1","on":true}"#).await;
        let (_, twice) = call(&app, Method::POST, &items, r#"{"kind":"term","key":"rust","on":true}"#).await;
        assert_eq!(twice.get("items").as_array().unwrap().len(), 2);
        let (_, off) = call(&app, Method::POST, &items, r#"{"kind":"term","key":"rust","on":false}"#).await;
        assert_eq!(off.get("items"), &arr(vec![object([("kind", s("topic")), ("key", s("i1"))])]));

        // 다른 프로필에서는 보이지도 고쳐지지도 않는다.
        let (_, list) = call(&app, Method::GET, &format!("/api/folders?profileId={other}"), "").await;
        assert_eq!(list, object([("folders", arr(vec![]))]));
        assert_eq!(call(&app, Method::PATCH, &format!("/api/folders/{id}"), &format!(r#"{{"profileId":"{other}","name":"x"}}"#)).await.0, 404);
        assert_eq!(call(&app, Method::POST, &items, &format!(r#"{{"profileId":"{other}","kind":"term","key":"a","on":true}}"#)).await.0, 404);
        assert_eq!(call(&app, Method::DELETE, &format!("/api/folders/{id}?profileId={other}"), "").await.0, 404);
        assert_eq!(call(&app, Method::POST, "/api/folders", &format!(r#"{{"profileId":"{other}","name":"Rust"}}"#)).await.0, 201);

        assert_eq!(call(&app, Method::DELETE, &format!("/api/folders/{id}"), "").await.1, object([("deleted", JsValue::Bool(true))]));
        assert_eq!(call(&app, Method::DELETE, &format!("/api/folders/{id}"), "").await.0, 404);
        let (_, list) = call(&app, Method::GET, "/api/folders", "").await;
        assert_eq!(list.get("folders").as_array().unwrap().iter().map(|f| f.get("name").clone()).collect::<Vec<_>>(), [s("웹")]);
    }

    /// 화면에 가는 오류 글과 새로 만드는 기본 프로필 이름은 만들 때의 언어를 따른다. ko 는 예전 글과 같고, 저장된 이름은 언어를 바꿔도 그대로다.
    #[tokio::test]
    async fn errors_and_the_default_profile_name_follow_the_language() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("state");
        let env = |name: &str| (name == "HOME").then(|| dir.path().to_string_lossy().into_owned());
        let settings = Settings::resolve(&env, home.clone(), JsValue::Undefined).unwrap();
        let app = App::new(settings, Store::new(home), "0.0.0", dir.path()).unwrap();
        let default_name = |profiles: JsValue| profiles.as_array().unwrap()[0].get("name").clone();
        let language = |tag: &str| format!(r#"{{"language":"{tag}"}}"#);

        assert_eq!(default_name(call(&app, Method::GET, "/api/profiles", "").await.1), s("기본"));
        let (status, body) = call(&app, Method::POST, "/api/profiles", r#"{"name":""}"#).await;
        assert_eq!((status, body.get("error")), (400, &s("프로필 이름은 1~80자로 입력하세요.")));

        call(&app, Method::POST, "/api/language", &language("en")).await;
        let (status, body) = call(&app, Method::POST, "/api/profiles", r#"{"name":""}"#).await;
        assert_eq!((status, body.get("error")), (400, &s("Enter a profile name of 1 to 80 characters.")));
        // 아직 저장한 적이 없으면 기본 프로필은 지금 언어 이름으로 만들어진다.
        assert_eq!(default_name(call(&app, Method::GET, "/api/profiles", "").await.1), s("Default"));
        assert_eq!(call(&app, Method::POST, "/api/profiles", r#"{"name":"work"}"#).await.0, 201);
        call(&app, Method::POST, "/api/language", &language("zh-CN")).await;
        assert_eq!(default_name(call(&app, Method::GET, "/api/profiles", "").await.1), s("Default"), "저장된 이름은 기록이다");
    }
}

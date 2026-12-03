//! 라우트 표(`app/server.mjs:356-503`). 슬라이스 A, B, C 에 있는 것만 처리하고, 나머지는 0.x 의 404 JSON 을 돌려준다.
//! 아직 없는 라우트(나중 슬라이스): `/api/host` POST(E), `/api/peers*`(E), `/api/update`(P3, 그때까지 없는 라우트),
//! `/api/glossary`(D), `/api/live`(D), `/api/prefetch`(D).
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, Method, header};
use docent_core::ask_request::parse_focus;
use docent_core::dialogue::display_of;
use docent_core::evidence::{is_ref_id, resolve_evidence};
use docent_core::js::{JsValue, to_js_string};
use http_body_util::BodyExt;

use crate::App;
use crate::assets::{STATIC_ASSETS, web_file};
use crate::error::{Error, Result};
use crate::http::{MAX_BODY, Reply, decode_uri_component, error_reply, json, known_host, local_request, pathname, query_get, read_json_object, reply};
use crate::jv::{self, arr, is_str, object, s};
use crate::ask::Opened;
use crate::{learning, models, wiki};

const NDJSON: &str = "application/x-ndjson";

/// NDJSON 스트림의 실패 줄.
fn failure_line(e: &Error) -> JsValue {
    if e.cancelled {
        return object([("type", s("cancelled"))]);
    }
    object([("type", s("error")), ("status", JsValue::Number(f64::from(e.status))), ("error", s(&e.message))])
}

/// 스트림이 아닌 실패 답 `{error, cancelled?}`.
fn failure_reply(e: &Error) -> Reply {
    let mut body = object([("error", s(&e.message))]);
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
async fn respond_ask(app: &App, ctx: &Ctx, input: &JsValue) -> Result<Reply> {
    let opened = app.ask.open(input).await?;
    let stream = ctx.headers.get(header::ACCEPT).is_some_and(|v| String::from_utf8_lossy(v.as_bytes()).contains(NDJSON));
    let content_type = format!("{NDJSON}; charset=utf-8");
    let once = |line: JsValue| reply(200, &[(header::CONTENT_TYPE, &content_type), (header::CACHE_CONTROL, "no-store")], ndjson_line(&line));
    let job = match opened {
        Opened::Answer(answer) if stream => return Ok(once(object([("type", s("answer")), ("answer", answer)]))),
        Opened::Answer(answer) => return Ok(json(200, &answer)),
        Opened::Error(e) if stream => return Ok(once(failure_line(&e))),
        Opened::Error(e) => return Ok(failure_reply(&e)),
        Opened::Job(job) => job,
    };
    if !stream {
        return Ok(match job.done().await {
            Ok(answer) => json(200, &answer),
            Err(e) => failure_reply(&e),
        });
    }
    let mut lines = job.subscribe();
    let (mut tx, body) = http_body_util::channel::Channel::<axum::body::Bytes>::new(16);
    tokio::spawn(async move {
        while let Some(line) = lines.recv().await {
            if tx.send_data(ndjson_line(&line).into()).await.is_err() {
                break;
            }
        }
    });
    Ok(reply(200, &[(header::CONTENT_TYPE, &content_type), (header::CACHE_CONTROL, "no-store"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], Body::new(body)))
}

const NO_EVIDENCE_SOURCE: &str = "원본 전사가 없거나 변경되어 원문을 열 수 없어요. 아래는 이 프로필의 답변에 저장된 당시 발췌예요.";

/// 이 프로필이 저장한 근거만 연다. 원본이 그대로면 앞뒤 문맥과 함께, 원격 오프라인이나 원본 삭제면 저장된 당시 발췌를 준다.
async fn evidence_for(app: &App, ctx: &Ctx) -> Result<JsValue> {
    let session_id = ctx.param("id").filter(|id| !id.is_empty());
    let reference = ctx.param("ref").filter(|r| is_ref_id(r));
    let (Some(session_id), Some(reference)) = (session_id, reference) else {
        return Err(Error::new(400, "유효한 세션과 근거 ID가 필요해요."));
    };
    let rows = app.store.history(Some(&session_id), &ctx.profile_id()).await?;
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
        return Err(Error::new(404, "이 프로필이 저장한 근거를 찾을 수 없어요."));
    };
    // 원격 오프라인·원본 삭제도 저장된 근거와 구분해서 보여 준다.
    if let Ok(md) = app.catalog.transcript(&session_id).await
        && let Ok(result) = resolve_evidence(&md, &session_id, &reference)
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
    Ok(object([("available", JsValue::Bool(false)), ("message", s(NO_EVIDENCE_SOURCE)), ("selected", selected), ("before", arr(vec![])), ("after", arr(vec![]))]))
}

const NOT_KNOWN_HOST: &str = "이 주소로는 열 수 없어요. 127.0.0.1 이나 이 컴퓨터의 테일스케일 주소로 열어 주세요.";
const CROSS_SITE: &str = "다른 사이트에서 보낸 요청은 받지 않아요.";

/// 한 요청의 읽기 전용 모습.
struct Ctx {
    method: Method,
    path: String,
    query: String,
    headers: HeaderMap,
    remote: SocketAddr,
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

    #[allow(dead_code)] // 로컬 전용 라우트(`POST /api/peers` 등)가 붙는 슬라이스에서 쓴다.
    fn local(&self) -> bool {
        local_request(self.remote, &self.headers)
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
    };
    // 연결이 끊겨도 처리는 끝까지 한다(0.x 는 쓰기 사슬이 소켓과 무관하게 끝난다). hyper 는 연결이 닫히면 처리기 future 를 버리므로 따로 띄운다.
    // 본문도 띄우기 전에 받는다. 연결 쪽이 닫힌 뒤에는 hyper 가 본문 줄기를 더 밀어 주지 않는다.
    let body = buffer_body(body).await;
    let api = ctx.path.starts_with("/api/");
    let mut res = tokio::spawn(async move { guarded(&app, &ctx, body).await })
        .await
        .unwrap_or_else(|_| error_reply(&Error::internal("요청을 처리하지 못했어요.")));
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
    // 다른 사이트가 DNS 를 자기 도메인으로 돌린 뒤 이 컴퓨터로 요청을 보내는 것을 막는다(ADR 0075).
    let host = ctx.headers.get(header::HOST).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    if !known_host(host.as_deref(), &app.settings.host, app.settings.config_host.as_deref()) {
        return error_reply(&Error::new(403, NOT_KNOWN_HOST));
    }
    // 다른 사이트의 페이지가 보낸 요청은 받지 않는다(CSRF). 브라우저가 붙이는 표시라 Host·Content-Type 과 별개로 한 겹 더 막는다.
    let site = ctx.headers.get("sec-fetch-site").map(|v| String::from_utf8_lossy(v.as_bytes()).trim().to_lowercase());
    if site.as_deref() == Some("cross-site") {
        return error_reply(&Error::new(403, CROSS_SITE));
    }
    match route(app, ctx, body).await {
        Ok(Some(res)) => res,
        Ok(None) => json(404, &object([("error", s("not found"))])),
        Err(e) => error_reply(&e),
    }
}

fn static_reply(ctx: &Ctx, app: &App) -> Option<Reply> {
    if ctx.method != Method::GET {
        return None;
    }
    if ctx.path == "/" {
        let html = String::from_utf8_lossy(&web_file("index.html")?).replace("__DOCENT_VERSION__", app.version);
        return Some(reply(200, &[(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], html));
    }
    if ctx.path == "/favicon.svg" {
        return Some(reply(200, &[(header::CONTENT_TYPE, "image/svg+xml"), (header::CACHE_CONTROL, "no-cache")], web_file("favicon.svg")?));
    }
    let (_, file, mime, cache) = STATIC_ASSETS.iter().find(|(path, ..)| *path == ctx.path)?;
    let nosniff = header::X_CONTENT_TYPE_OPTIONS;
    Some(reply(200, &[(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, cache.unwrap_or("no-cache")), (nosniff, "nosniff")], web_file(file)?))
}

/// `/api/<prefix>/<id>` 의 `<id>`(슬래시 없는 한 조각)를 `decodeURIComponent` 로 푼다.
fn tail<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    path.strip_prefix(prefix).filter(|rest| !rest.is_empty() && !rest.contains('/'))
}

async fn route(app: &App, ctx: &Ctx, body: Body) -> Result<Option<Reply>> {
    if let Some(res) = static_reply(ctx, app) {
        return Ok(Some(res));
    }
    let store = &app.store;
    let (get, post, patch) = (ctx.method == Method::GET, ctx.method == Method::POST, ctx.method == Method::PATCH);
    let path = ctx.path.as_str();
    let ok = |value: JsValue| Ok(Some(json(200, &value)));
    match path {
        "/api/health" if get => return ok(object([("app", s("vibecoder-docent")), ("version", s(app.version)), ("pid", JsValue::Number(f64::from(std::process::id())))])),
        // 도슨트 봇은 슬라이스 P3 에서 붙는다. 토큰이 없으면 꺼진 상태 그대로다.
        "/api/bot" if get => return ok(object([("enabled", JsValue::Bool(false))])),
        "/api/host" if get => return ok(object([("tailscale", JsValue::Bool(false)), ("url", JsValue::Null)])),
        "/api/models" if get => return ok(models::model_catalog().await?),
        "/api/evidence" if get => return ok(evidence_for(app, ctx).await?),
        // local=1 은 다른 컴퓨터의 도슨트가 부르는 목록이다. 다른 컴퓨터(슬라이스 E)가 붙기 전에는 둘이 같다.
        "/api/sessions" if get => return ok(arr(app.catalog.list().await?)),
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
            return ok(models::session_model(&md, host).await);
        }
        "/api/profiles" if get => return ok(learning::profiles(store).await?),
        "/api/profiles" if post => {
            let input = read_json_object(&ctx.headers, body).await?;
            return Ok(Some(json(201, &learning::create_profile(store, input.get("name")).await?)));
        }
        "/api/learning" if get => {
            let items = learning::learning_items(store, &ctx.profile_id()).await?;
            return ok(object([("items", arr(items))]));
        }
        "/api/history" if get => {
            let rows = store.history(ctx.session_id().as_deref(), &ctx.profile_id()).await?;
            // 앱이 만든 요청문은 화면에 보일 행동 이름을 붙인다.
            let rows = rows
                .into_iter()
                .map(|row| match display_of(row.get("question")) {
                    Some(name) => {
                        let mut out = jv::spread(&row);
                        out.set("display", s(name));
                        JsValue::Object(out)
                    }
                    None => row,
                })
                .collect();
            return ok(arr(rows));
        }
        "/api/favorites" if get => return ok(arr(store.favorites(&ctx.profile_id(), ctx.session_id().as_deref()).await?)),
        "/api/favorites" if post => {
            let input = read_json_object(&ctx.headers, body).await?;
            let id = input.get("id");
            if !id.as_str().is_some_and(|id| !id.is_empty() && id.len() <= 2048) || !matches!(input.get("favorite"), JsValue::Bool(_)) {
                return Err(Error::new(400, "세션 id와 즐겨찾기 여부가 필요해요."));
            }
            let focus = parse_focus(input.get("focus"))?;
            let on = matches!(input.get("favorite"), JsValue::Bool(true));
            let id = to_js_string(id).to_utf8_lossy();
            return ok(store.set_favorite(&input_profile(&input), &id, focus, on).await?);
        }
        "/api/session-prefs" if get => return ok(arr(store.session_prefs(&ctx.profile_id()).await?)),
        "/api/session-prefs" if post => {
            let input = read_json_object(&ctx.headers, body).await?;
            let mut patch = docent_core::js::JsObject::new();
            for key in ["name", "pinned"] {
                if let Some(value) = input.as_object().and_then(|o| o.get(key)) {
                    patch.set(key, value.clone());
                }
            }
            return ok(store.set_session_pref(&input_profile(&input), input.get("id"), &JsValue::Object(patch)).await?);
        }
        "/api/wiki" if get => return ok(wiki::wiki(&store.history(None, &ctx.profile_id()).await?)?),
        "/api/wiki/extract" if post => {
            let input = read_json_object(&ctx.headers, body).await?;
            return ok(app.ask.extract_keywords(&input_profile(&input)).await?);
        }
        "/api/ask" if post => {
            let input = read_json_object(&ctx.headers, body).await?;
            return Ok(Some(respond_ask(app, ctx, &input).await?));
        }
        "/api/ask/cancel" if post => {
            let input = read_json_object(&ctx.headers, body).await?;
            return ok(object([("cancelled", JsValue::Bool(app.ask.cancel(&input).await?))]));
        }
        "/api/ask/steer" if post => {
            let input = read_json_object(&ctx.headers, body).await?;
            app.ask.steer(&input).await?;
            return ok(object([("steered", JsValue::Bool(true))]));
        }
        "/api/jobs" if get => {
            let profile_id = ctx.param("profileId").unwrap_or_else(|| "default".to_string());
            return ok(arr(app.ask.list(&profile_id, &ctx.param("id").unwrap_or_default()).await?));
        }
        _ => {}
    }
    if let Some(id) = tail(path, "/api/profiles/").filter(|_| patch) {
        let id = decode_uri_component(id)?;
        let input = read_json_object(&ctx.headers, body).await?;
        return ok(learning::update_profile(store, &s(&id), &input).await?);
    }
    if let Some(id) = tail(path, "/api/learning/").filter(|_| patch) {
        let id = decode_uri_component(id)?;
        let input = read_json_object(&ctx.headers, body).await?;
        return ok(learning::feedback(store, &s(&id), &input_profile(&input), input.get("status"), input.get("unresolved")).await?);
    }
    Ok(None)
}

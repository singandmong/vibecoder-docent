//! 도슨트 서버와 주고받는 HTTP 전송 (0.x `app/transport.mjs`, ADR 0055). 터미널 화면은 이것만 써서 서버와 말한다.
//! 값은 `docent_core::js::JsValue` 다. 서버는 짝 없는 서로게이트(`\ud83d`)를 JSON 에 그대로 싣고(`block_title16`), `serde_json` 은 이를 거절해
//! 사건이 사라지므로 파싱과 직렬화는 서버와 같은 `docent_core::js::{parse, stringify}` 를 쓴다.
//! 오류 문구는 서버가 준 `{error}` 를 그대로 싣는다. 화면에 맞게 다듬는 일(제어 문자 제거 등)은 화면이 한다.
//! 요청을 멈추는 방법은 future 를 버리는 것이다(0.x 의 `AbortSignal`). 버리면 연결도 닫힌다.
use std::fmt;
use std::time::Duration;

use docent_core::js::{JsValue, parse, stringify, trim};
use reqwest::{Client, Method, RequestBuilder, Response, Url};

use crate::{tr, trf};

/// 연결을 여는 데 주는 시간.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 응답 본문이 이만큼 조용하면 끊긴 것으로 본다(SSE 는 15초마다 ping 이 온다).
const READ_TIMEOUT: Duration = Duration::from_secs(300);
/// `POST /api/update` 의 읽기 제한. `.app` 안의 서버(행 1)는 DMG 를 받고(최대 15분, `docent_server::app_update::DMG_TIMEOUT`) 확인을 마친 뒤 답하므로
/// 그보다 1분 더 기다린다(이 crate 는 docent-server 에 기대지 않으므로 값을 옮겨 적는다).
const UPDATE_READ_TIMEOUT: Duration = Duration::from_secs(16 * 60);
/// 본문을 읽다가 끊겼을 때의 문구 키.
const STREAM_CUT: &str = "tui.net.cut";

/// 전송 실패. `status` 0 은 연결 실패, 그 밖은 서버가 준 HTTP 상태다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportError {
    pub message: String,
    pub status: u16,
}

impl TransportError {
    pub fn new(message: impl Into<String>, status: u16) -> Self {
        Self { message: message.into(), status }
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TransportError {}

fn blank(text: &str) -> bool {
    trim(text).is_empty()
}

fn text_of(value: &JsValue) -> String {
    stringify(value).unwrap_or_default()
}

/// 서버 오류 본문에서 보일 글을 고른다: `{error}` 의 글, JSON 글자 하나, JSON 이 아닌 본문, 없으면 `fallback`.
fn error_message(raw: &str, fallback: &str) -> String {
    match parse(raw) {
        Ok(value) => match &value {
            JsValue::Object(_) => match value.get("error").as_str() {
                Some(error) if !error.trim().is_empty() => error.to_utf8_lossy(),
                _ => fallback.to_string(),
            },
            JsValue::String(text) if !text.trim().is_empty() => text.to_utf8_lossy(),
            _ => fallback.to_string(),
        },
        Err(_) if !blank(raw) => raw.to_string(),
        Err(_) => fallback.to_string(),
    }
}

/// JS `encodeURIComponent`.
fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 조각으로 와도 UTF-8 한 글자를 이어 붙이고, 줄 끝(`\n`)에서 줄을 넘긴다(0.x `readLines`, `TextDecoder` 의 stream 모드).
/// 깨진 바이트는 U+FFFD 로 바꾸고, 맨 앞 BOM 은 `TextDecoder` 처럼 버린다.
#[derive(Default)]
struct Lines {
    pending: Vec<u8>,
    buffer: String,
    started: bool,
}

impl Lines {
    fn push(&mut self, chunk: &[u8], last: bool, on_line: &mut impl FnMut(&str)) {
        self.pending.extend_from_slice(chunk);
        let mut text = String::new();
        let mut rest = &self.pending[..];
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    rest = &[];
                    break;
                }
                Err(error) => {
                    let (valid, tail) = rest.split_at(error.valid_up_to());
                    text.push_str(std::str::from_utf8(valid).unwrap_or_default());
                    match error.error_len() {
                        Some(len) => {
                            text.push('\u{FFFD}');
                            rest = &tail[len..];
                        }
                        None => {
                            rest = tail;
                            break;
                        }
                    }
                }
            }
        }
        let kept = rest.len();
        self.pending.drain(..self.pending.len() - kept);
        if last && !self.pending.is_empty() {
            text.push('\u{FFFD}');
            self.pending.clear();
        }
        if !self.started && !text.is_empty() {
            self.started = true;
            if let Some(stripped) = text.strip_prefix('\u{FEFF}') {
                text = stripped.to_string();
            }
        }
        self.buffer.push_str(&text);
        let mut start = 0;
        while let Some(at) = self.buffer[start..].find('\n') {
            on_line(&self.buffer[start..start + at]);
            start += at + 1;
        }
        self.buffer.drain(..start);
        if last && !self.buffer.is_empty() {
            on_line(&self.buffer);
            self.buffer.clear();
        }
    }
}

/// 본문을 끝까지 읽어 줄마다 `on_line` 을 부른다. 마지막 줄에 줄바꿈이 없어도 그 줄을 넘긴다.
async fn read_lines(mut response: Response, mut on_line: impl FnMut(&str)) -> Result<(), TransportError> {
    let mut lines = Lines::default();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => lines.push(&chunk, false, &mut on_line),
            Ok(None) => break,
            Err(_) => return Err(TransportError::new(tr(STREAM_CUT), 0)),
        }
    }
    lines.push(&[], true, &mut on_line);
    Ok(())
}

/// SSE 줄 읽기: `:` 줄(keepalive)은 무시하고, `data:` 줄을 모아 빈 줄에서 JSON 한 건으로 낸다. 깨진 JSON 은 버린다.
#[derive(Default)]
struct Sse {
    data: Vec<String>,
}

impl Sse {
    fn line(&mut self, raw: &str, on_event: &mut impl FnMut(JsValue)) {
        let text = raw.strip_suffix('\r').unwrap_or(raw);
        if text.is_empty() {
            self.dispatch(on_event);
        } else if !text.starts_with(':') {
            let (field, value) = text.split_once(':').map_or((text, ""), |(field, value)| (field, value.strip_prefix(' ').unwrap_or(value)));
            if field == "data" {
                self.data.push(value.to_string());
            }
        }
    }

    fn dispatch(&mut self, on_event: &mut impl FnMut(JsValue)) {
        if self.data.is_empty() {
            return;
        }
        let payload = std::mem::take(&mut self.data).join("\n");
        if let Ok(event) = parse(&payload) {
            on_event(event);
        }
    }
}

fn is_outcome(event: &JsValue) -> bool {
    event.get("type").as_str().is_some_and(|kind| ["answer", "error", "cancelled"].iter().any(|name| kind.eq_str(name)))
}

fn object<const N: usize>(pairs: [(&str, JsValue); N]) -> JsValue {
    JsValue::object(pairs)
}

fn string(text: &str) -> JsValue {
    JsValue::str(text)
}

pub struct HttpTransport {
    base: Url,
    client: Client,
    /// `update_apply` 만 쓴다(읽기 제한이 길다).
    update_client: Client,
}

/// 리다이렉트와 환경 프록시는 쓰지 않고, 연결은 재사용하지 않는다.
fn local_client(read_timeout: Duration) -> Result<Client, TransportError> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .pool_max_idle_per_host(0)
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(read_timeout)
        .build()
        .map_err(|e| TransportError::new(e.to_string(), 0))
}

impl HttpTransport {
    /// `base_url`: 서버 주소(경로가 있으면 그 아래). 리다이렉트와 환경 프록시는 쓰지 않는다(로컬 클라이언트 규칙, 계획 §3-7).
    /// 연결은 재사용하지 않는다. 로컬 연결은 싸고, 서버가 닫은 연결을 다시 쓰다 생기는 실패가 없다.
    pub fn new(base_url: &str) -> Result<Self, TransportError> {
        let base = Url::parse(&format!("{}/", base_url.trim_end_matches('/'))).map_err(|e| TransportError::new(trf("tui.net.bad_url", &[("error", &e.to_string())]), 0))?;
        Ok(Self { base, client: local_client(READ_TIMEOUT)?, update_client: local_client(UPDATE_READ_TIMEOUT)? })
    }

    pub fn base_url(&self) -> &str {
        self.base.as_str().trim_end_matches('/')
    }

    fn url(&self, path: &str, query: &[(&str, &str)]) -> Url {
        // 서버 주소에 이어 붙이는 상대 경로라 실패하지 않는다.
        let mut url = self.base.join(path.trim_start_matches('/')).unwrap_or_else(|_| self.base.clone());
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        url
    }

    /// 요청을 보내고 응답을 연다. 연결 실패와 시간 초과는 status 0 과 `fallback`, 서버 실패는 서버 문구와 status.
    async fn open(request: RequestBuilder, fallback: &'static str, failure: &'static str) -> Result<Response, TransportError> {
        let response = request.send().await.map_err(|_| TransportError::new(tr(fallback), 0))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let raw = response.text().await.unwrap_or_default();
            return Err(TransportError::new(error_message(&raw, tr(failure)), status));
        }
        Ok(response)
    }

    async fn json(&self, method: Method, url: Url, body: Option<&JsValue>) -> Result<JsValue, TransportError> {
        Self::json_with(&self.client, method, url, body).await
    }

    async fn json_with(client: &Client, method: Method, url: Url, body: Option<&JsValue>) -> Result<JsValue, TransportError> {
        let mut request = client.request(method, url).header("accept", "application/json");
        if let Some(body) = body {
            request = request.header("content-type", "application/json").body(text_of(body));
        }
        let response = Self::open(request, "tui.net.unreachable", "tui.net.failed").await?;
        let status = response.status().as_u16();
        let unreadable = || TransportError::new(trf("tui.net.unreadable", &[("status", &status.to_string())]), status);
        let bytes = response.bytes().await.map_err(|_| unreadable())?;
        parse(&String::from_utf8_lossy(&bytes)).map_err(|_| unreadable())
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<JsValue, TransportError> {
        self.json(Method::GET, self.url(path, query), None).await
    }

    async fn send(&self, method: Method, path: &str, body: &JsValue) -> Result<JsValue, TransportError> {
        self.json(method, self.url(path, &[]), Some(body)).await
    }

    pub async fn profiles(&self) -> Result<JsValue, TransportError> {
        self.get("/api/profiles", &[]).await
    }

    pub async fn sessions(&self) -> Result<JsValue, TransportError> {
        self.get("/api/sessions", &[]).await
    }

    /// 이 컴퓨터의 세션만. 연결된 다른 컴퓨터의 답을 기다리지 않는다.
    pub async fn local_sessions(&self) -> Result<JsValue, TransportError> {
        self.get("/api/sessions", &[("local", "1")]).await
    }

    pub async fn models(&self) -> Result<JsValue, TransportError> {
        self.get("/api/models", &[]).await
    }

    /// 이 세션의 모델(모델을 고르지 않았을 때 설명에 쓰임). `{raw, model}`: `model` 이 null 이면 omp 기본 모델.
    pub async fn session_model(&self, session_id: &str) -> Result<JsValue, TransportError> {
        self.get("/api/session-model", &[("id", session_id)]).await
    }

    /// 서버가 알려 주는 제품, 버전, 프로세스 번호. 연결 확인과 새 버전 적용 확인에 쓴다.
    pub async fn health(&self) -> Result<JsValue, TransportError> {
        self.get("/api/health", &[]).await
    }

    /// 언어 바꾸기(ADR 0095). 서버가 config 에 쓰고 모든 화면이 따라온다. 응답 `{language}`.
    pub async fn set_language(&self, language: &str) -> Result<JsValue, TransportError> {
        self.send(Method::POST, "/api/language", &object([("language", string(language))])).await
    }

    /// 새 버전 확인(ADR 0072). `canInstall` 이 거짓이면 `reason` 에 이유가 있다.
    pub async fn update_info(&self, fresh: bool) -> Result<JsValue, TransportError> {
        let query: &[(&str, &str)] = if fresh { &[("fresh", "1")] } else { &[] };
        self.get("/api/update", query).await
    }

    /// 새 버전 설치. 응답 뒤 서버가 새 파일로 다시 켜진다. DMG 를 받는 동안 답이 늦으므로 읽기 제한이 긴 클라이언트를 쓴다.
    pub async fn update_apply(&self) -> Result<JsValue, TransportError> {
        Self::json_with(&self.update_client, Method::POST, self.url("/api/update", &[]), Some(&object([("apply", JsValue::Bool(true))]))).await
    }

    pub async fn evidence(&self, session_id: &str, reference: &str, profile_id: &str) -> Result<JsValue, TransportError> {
        self.get("/api/evidence", &[("id", session_id), ("ref", reference), ("profileId", profile_id)]).await
    }

    pub async fn glossary(&self, profile_id: &str) -> Result<JsValue, TransportError> {
        self.get("/api/glossary", &[("profileId", profile_id)]).await
    }

    pub async fn wiki(&self, profile_id: &str) -> Result<JsValue, TransportError> {
        self.get("/api/wiki", &[("profileId", profile_id)]).await
    }

    pub async fn wiki_extract(&self, profile_id: &str) -> Result<JsValue, TransportError> {
        self.send(Method::POST, "/api/wiki/extract", &object([("profileId", string(profile_id))])).await
    }

    pub async fn update_profile(&self, id: &str, patch: &JsValue) -> Result<JsValue, TransportError> {
        self.send(Method::PATCH, &format!("/api/profiles/{}", encode_component(id)), patch).await
    }

    pub async fn favorites(&self, session_id: &str, profile_id: &str) -> Result<JsValue, TransportError> {
        self.get("/api/favorites", &[("profileId", profile_id), ("id", session_id)]).await
    }

    /// 즐겨찾기 켜기/끄기. `focus` 는 `{label, text}` 또는 세션 전체 대화(None, 보내는 값은 null).
    pub async fn set_favorite(&self, session_id: &str, profile_id: &str, favorite: bool, focus: Option<&JsValue>) -> Result<JsValue, TransportError> {
        let body = object([("profileId", string(profile_id)), ("id", string(session_id)), ("favorite", JsValue::Bool(favorite)), ("focus", focus.cloned().unwrap_or(JsValue::Null))]);
        self.send(Method::POST, "/api/favorites", &body).await
    }

    pub async fn history(&self, session_id: &str, profile_id: &str) -> Result<JsValue, TransportError> {
        self.get("/api/history", &[("id", session_id), ("profileId", profile_id)]).await
    }

    pub async fn jobs(&self, session_id: &str, profile_id: &str) -> Result<JsValue, TransportError> {
        self.get("/api/jobs", &[("id", session_id), ("profileId", profile_id)]).await
    }

    /// 세션의 실시간 사건(SSE). 연결이 닫히면 돌아온다. 다시 붙는 일은 부르는 쪽이 한다.
    /// `on_open` 은 응답이 열린 직후 한 번 불린다.
    pub async fn events(&self, session_id: &str, profile_id: &str, mut on_event: impl FnMut(JsValue), on_open: impl FnOnce()) -> Result<(), TransportError> {
        let request = self.client.get(self.url("/api/live", &[("id", session_id), ("profileId", profile_id)])).header("accept", "text/event-stream");
        let response = Self::open(request, "tui.net.live_unreachable", "tui.net.live_failed").await?;
        on_open();
        let mut sse = Sse::default();
        read_lines(response, |line| sse.line(line, &mut on_event)).await?;
        sse.dispatch(&mut on_event);
        Ok(())
    }

    /// 설명 요청(NDJSON 스트림). 줄마다 `on_event` 를 부르고 마지막 결과(`answer`, `error`, `cancelled`)를 돌려준다.
    pub async fn ask(&self, body: &JsValue, on_event: impl FnMut(JsValue)) -> Result<JsValue, TransportError> {
        self.ask_at("/api/ask", body, on_event).await
    }

    async fn ask_at(&self, path: &str, body: &JsValue, mut on_event: impl FnMut(JsValue)) -> Result<JsValue, TransportError> {
        let request = self
            .client
            .post(self.url(path, &[]))
            .header("content-type", "application/json")
            .header("accept", "application/x-ndjson")
            .body(text_of(body));
        let response = Self::open(request, "tui.net.ask_unsent", "tui.net.ask_failed").await?;
        let mut outcome = None;
        read_lines(response, |raw| {
            let line = trim(raw);
            if line.is_empty() {
                return;
            }
            let Ok(event) = parse(line) else { return };
            if is_outcome(&event) {
                outcome = Some(event.clone());
            }
            on_event(event);
        })
        .await?;
        outcome.ok_or_else(|| TransportError::new(tr("tui.net.ask_cut"), 0))
    }

    /// 저장된 답의 자세한 내용을 쓰게 하고 고친 답을 받는다(ADR 0154). 모델이 쓰는 동안 기다리므로 `ask` 처럼 시간 제한 없는 스트림으로 받는다.
    pub async fn ask_detail(&self, profile_id: &str, record_id: &str) -> Result<JsValue, TransportError> {
        self.ask_at("/api/ask/detail", &object([("profileId", string(profile_id)), ("recordId", string(record_id))]), |_| {}).await
    }

    pub async fn cancel(&self, profile_id: &str, request_id: &str) -> Result<JsValue, TransportError> {
        self.send(Method::POST, "/api/ask/cancel", &object([("profileId", string(profile_id)), ("requestId", string(request_id))])).await
    }

    pub async fn steer(&self, profile_id: &str, request_id: &str, message: &str) -> Result<JsValue, TransportError> {
        self.send(Method::POST, "/api/ask/steer", &object([("profileId", string(profile_id)), ("requestId", string(request_id)), ("message", string(message))])).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 바이트를 어디서 끊어도(한글 가운데 포함) 같은 줄이 나온다. 마지막 줄은 줄바꿈 없이 끝난다.
    #[test]
    fn lines_survive_every_split_point() {
        let bytes = "첫 줄\n가나다\r\n끝".as_bytes();
        for cut in 0..=bytes.len() {
            let mut lines = Lines::default();
            let mut got = Vec::new();
            lines.push(&bytes[..cut], false, &mut |l: &str| got.push(l.to_string()));
            lines.push(&bytes[cut..], false, &mut |l: &str| got.push(l.to_string()));
            lines.push(&[], true, &mut |l: &str| got.push(l.to_string()));
            assert_eq!(got, ["첫 줄", "가나다\r", "끝"], "cut {cut}");
        }
    }

    #[test]
    fn broken_bytes_become_replacement_characters() {
        let mut lines = Lines::default();
        let mut got = Vec::new();
        lines.push(b"a\xFFb\n\xEA\xB0", true, &mut |l: &str| got.push(l.to_string()));
        assert_eq!(got, ["a\u{FFFD}b", "\u{FFFD}"]);
    }

    #[test]
    fn server_error_text_is_kept_verbatim() {
        assert_eq!(error_message(r#"{"error":"같은 requestId 를 다른 질문에 사용할 수 없어요."}"#, "대체"), "같은 requestId 를 다른 질문에 사용할 수 없어요.");
        assert_eq!(error_message(r#"{"error":"  "}"#, "대체"), "대체");
        assert_eq!(error_message("\"그냥 글\"", "대체"), "그냥 글");
        assert_eq!(error_message("Bad Gateway", "대체"), "Bad Gateway");
        assert_eq!(error_message("", "대체"), "대체");
        assert_eq!(error_message("[1]", "대체"), "대체");
    }

    #[test]
    fn path_and_query_follow_the_browser_rules() {
        let transport = HttpTransport::new("http://127.0.0.1:4747/").unwrap();
        assert_eq!(transport.url("/api/jobs", &[("id", "claude:a/s b.jsonl"), ("profileId", "기본")]).as_str(), "http://127.0.0.1:4747/api/jobs?id=claude%3Aa%2Fs+b.jsonl&profileId=%EA%B8%B0%EB%B3%B8");
        assert_eq!(encode_component("a b/한!*'()~"), "a%20b%2F%ED%95%9C!*'()~");
    }

    /// 서버가 싣는 짝 없는 서로게이트도 SSE 사건이 된다(serde_json 은 거절한다).
    #[test]
    fn sse_keeps_events_with_lone_surrogates() {
        let mut sse = Sse::default();
        let mut got = Vec::new();
        for line in ["data: {\"focus\":{\"label\":\"\\ud83d\"}}", ""] {
            sse.line(line, &mut |event| got.push(event));
        }
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].get("focus").get("label").as_str().unwrap().units(), [0xD83D]);
    }
}

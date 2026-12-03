//! Telegram Bot API 클라이언트(`app/telegram-api.mjs`). 재시도는 하지 않는다(봇 몫).
//! 토큰은 URL 경로에 들어가므로 오류와 로그 어디에도 URL 이나 원래 오류 문장을 싣지 않는다.
//! 리다이렉트도 환경 프록시도 쓰지 않는다(계획 §3.7).
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use docent_core::js::{JsValue, parse, stringify};
use tokio::sync::watch;

pub const DEFAULT_BASE: &str = "https://api.telegram.org";
/// 호출 하나의 기본 시간 제한.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(15);

/// 호출 실패. `status` 는 텔레그램의 `error_code`, 없으면 HTTP 상태, 연결 실패는 0.
#[derive(Debug, Clone)]
pub struct TelegramError {
    pub message: String,
    pub status: i64,
    pub method: String,
    pub description: String,
    pub retry_after: Option<f64>,
}

impl fmt::Display for TelegramError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TelegramError {}

/// 문자열 안의 토큰을 `<token>` 으로 바꾼다. 로그로 나가기 전 마지막 안전망이다.
pub fn redact_token(text: &str, token: &str) -> String {
    if token.is_empty() { text.to_string() } else { text.replace(token, "<token>") }
}

/// 종료 신호. 켜면 이 신호로 기다리는 호출과 잠이 모두 곧바로 끝난다(`AbortController`).
#[derive(Clone)]
pub struct Stop(Arc<watch::Sender<bool>>);

impl Stop {
    pub fn new() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }

    pub fn trigger(&self) {
        self.0.send_replace(true);
    }

    pub fn is_set(&self) -> bool {
        *self.0.borrow()
    }

    /// 신호가 켜질 때까지 기다린다. 이미 켜져 있으면 바로 돌아온다.
    pub async fn wait(&self) {
        let mut seen = self.0.subscribe();
        let _ = seen.wait_for(|set| *set).await;
    }
}

pub struct TelegramApi {
    token: String,
    root: String,
    client: reqwest::Client,
}

/// 연결 실패의 이름. Node 의 `cause.code`/`name` 에 해당하는 글만 남긴다(주소와 토큰은 싣지 않는다).
fn failure_code(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        return "TimeoutError";
    }
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(e) = source {
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            return match io.kind() {
                std::io::ErrorKind::ConnectionRefused => "ECONNREFUSED",
                std::io::ErrorKind::ConnectionReset => "ECONNRESET",
                std::io::ErrorKind::TimedOut => "ETIMEDOUT",
                _ => "알 수 없음",
            };
        }
        source = e.source();
    }
    "알 수 없음"
}

impl TelegramApi {
    /// `base` 는 시험의 가짜 서버나 `DOCENT_TELEGRAM_API`. 없으면 텔레그램 서버다.
    pub fn new(token: String, base: Option<String>) -> Self {
        let root = base.filter(|b| !b.is_empty()).unwrap_or_else(|| DEFAULT_BASE.to_string()).trim_end_matches('/').to_string();
        // 다른 주소로 돌려도 따라가지 않는다. 환경 프록시도 쓰지 않는다.
        let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().build().expect("http client");
        Self { token, root, client }
    }

    fn failed(method: &str, status: i64, description: String, retry_after: Option<f64>) -> TelegramError {
        TelegramError { message: format!("텔레그램 {method} 요청 실패 ({status})"), status, method: method.to_string(), description, retry_after }
    }

    fn unreachable(method: &str, code: &str) -> TelegramError {
        TelegramError { message: format!("텔레그램 {method} 요청 실패 ({code})"), status: 0, method: method.to_string(), description: String::new(), retry_after: None }
    }

    /// `method` 를 JSON POST 로 부르고 `result` 를 돌려준다. `stop` 이 켜지면 기다리던 요청을 끊는다.
    pub async fn call(&self, method: &str, params: &JsValue, stop: Option<&Stop>, timeout: Duration) -> Result<JsValue, TelegramError> {
        let request = self
            .client
            .post(format!("{}/bot{}/{method}", self.root, self.token))
            .header("content-type", "application/json")
            .body(stringify(params).unwrap_or_default())
            .timeout(timeout);
        let exchange = async {
            let res = request.send().await?;
            let status = i64::from(res.status().as_u16());
            // 본문을 못 읽거나 JSON 이 아니면 본문 없음이다. 상태 번호만 남는다.
            let body = res.text().await.ok().and_then(|text| parse(&text).ok());
            Ok::<_, reqwest::Error>((status, body))
        };
        let outcome = match stop {
            Some(stop) => tokio::select! {
                outcome = exchange => outcome,
                () = stop.wait() => return Err(Self::unreachable(method, "AbortError")),
            },
            None => exchange.await,
        };
        let (http_status, body) = match outcome {
            Ok(done) => done,
            Err(e) => return Err(Self::unreachable(method, failure_code(&e))),
        };
        let body = body.unwrap_or(JsValue::Null);
        if *body.get("ok") == JsValue::Bool(true) {
            return Ok(body.get("result").clone());
        }
        let status = match body.get("error_code") {
            JsValue::Number(n) if n.is_finite() && *n != 0.0 => *n as i64,
            _ => http_status,
        };
        let description = redact_token(body.get("description").as_str().map(|d| d.to_utf8_lossy()).as_deref().unwrap_or(""), &self.token);
        let retry_after = match body.get("parameters").get("retry_after") {
            JsValue::Number(n) if n.is_finite() && *n >= 0.0 => Some(*n),
            _ => None,
        };
        Err(Self::failed(method, status, description, retry_after))
    }
}

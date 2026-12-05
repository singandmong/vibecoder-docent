//! 라우트와 저장소가 던지는 오류. `app/server.mjs:498-502` 처럼 상태 번호와 `{error}` 글로 바뀐다.
use std::fmt;
use std::io;

use docent_core::errors::HttpError;
use docent_core::i18n::{Lang, t};
use docent_core::js::JsonError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub status: u16,
    pub message: String,
    /// 사용자가 멈춘 요청(`CancelledError`, `{cancelled: true}`). 실패가 아니라 중단으로 남는다.
    pub cancelled: bool,
    /// 상태 없는 파일 오류 `ENOENT`. 0.x 는 HTTP 가장자리(server.mjs:501)에서만 404 로 바꾼다. `status` 는 그 404 이고,
    /// 설명 작업 안에서는 `for_job` 으로 상태 없는 오류(500)로 되돌린다.
    pub enoent: bool,
}

impl Error {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into(), cancelled: false, enoent: false }
    }
    /// `CancelledError`(`app/runner.mjs`). 중단은 만드는 자리(실행기, 차례 기다리기)가 언어를 모르므로 글은 ko 이고,
    /// 화면에 보내는 가장자리(`routes.rs` 의 실패 답)가 지금 언어로 바꾼다.
    pub fn cancelled() -> Self {
        Self { cancelled: true, ..Self::new(409, t(Lang::Ko, "server.cancelled")) }
    }
    /// 화면에 보낼 글. 만드는 자리에서 언어를 몰랐던 일반 중단(`cancelled()`)만 `lang` 으로 바꾸고 나머지는 만들 때의 글 그대로다.
    pub fn message_in(&self, lang: Lang) -> &str {
        let ko = t(Lang::Ko, "server.cancelled");
        if self.cancelled && self.message == ko { t(lang, "server.cancelled") } else { &self.message }
    }
    /// 상태 번호가 없는 JS 오류(`throw new Error`). 서버는 500 으로 답한다.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(500, message)
    }
    /// `ENOENT` 파일 오류. HTTP 답으로는 404.
    pub fn not_found_file(message: impl Into<String>) -> Self {
        Self { enoent: true, ..Self::new(404, message) }
    }
    /// 설명 작업의 오류 상태(`error.status ?? 500`). 상태 없는 파일 오류는 500 이다.
    pub fn for_job(self) -> Self {
        if self.enoent { Self { status: 500, enoent: false, ..self } } else { self }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.status, self.message)
    }
}

impl std::error::Error for Error {}

impl From<HttpError> for Error {
    fn from(e: HttpError) -> Self {
        Self::new(e.status, e.message)
    }
}

/// ENOENT 는 HTTP 답에서 404, 그 밖의 파일 오류는 500.
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::NotFound { Self::not_found_file(e.to_string()) } else { Self::internal(e.to_string()) }
    }
}

impl From<JsonError> for Error {
    fn from(e: JsonError) -> Self {
        Self::internal(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

//! 라우트와 저장소가 던지는 오류. `app/server.mjs:498-502` 처럼 상태 번호와 `{error}` 글로 바뀐다.
use std::fmt;
use std::io;

use docent_core::errors::HttpError;
use docent_core::js::JsonError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub status: u16,
    pub message: String,
}

impl Error {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
    /// 상태 번호가 없는 JS 오류(`throw new Error`). 서버는 500 으로 답한다.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(500, message)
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

/// ENOENT 는 404, 그 밖의 파일 오류는 500.
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::new(if e.kind() == io::ErrorKind::NotFound { 404 } else { 500 }, e.to_string())
    }
}

impl From<JsonError> for Error {
    fn from(e: JsonError) -> Self {
        Self::internal(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

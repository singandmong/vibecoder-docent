//! 순수 규칙. 전사 글을 만지는 코드는 `js` 모듈만 쓴다(계획 §3.1).
/// 서버, 클라이언트, 점검이 서로 맞대는 버전. 후보 접미사(`-rc.N`)를 뺀 `X.Y.Z` 라서 `/api/health.version` 이 늘 이 값이다.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"), ".", env!("CARGO_PKG_VERSION_PATCH"));
/// 사람에게 보이는 전체 버전(`1.0.0-rc.N` 포함). 화면, `docent doctor`, `/api/health.release` 에 쓴다. 버전 맞대기에는 `VERSION` 을 쓴다.
pub const RELEASE: &str = env!("CARGO_PKG_VERSION");

pub mod ask_request;
pub mod conversations;
pub mod depth;
pub mod dialogue;
pub mod errors;
pub mod event_text;
pub mod evidence;
pub mod herdr;
pub mod i18n;
pub mod js;
pub mod live;
pub mod questions;
pub mod related;
pub mod review;
pub mod session_place;
pub mod session_recent;
pub mod session_view;
pub mod slots;
pub mod telegram_format;
pub mod thread;
pub mod trim;
pub mod version;
pub mod watch;
pub mod work_map;

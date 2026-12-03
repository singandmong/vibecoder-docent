//! 순수 규칙. 전사 글을 만지는 코드는 `js` 모듈만 쓴다(계획 §3.1).
pub mod ask_request;
pub mod conversations;
pub mod errors;
pub mod event_text;
pub mod evidence;
pub mod js;
pub mod live;
pub mod questions;
pub mod session_place;
pub mod session_recent;
pub mod session_view;
pub mod slots;
pub mod telegram_format;
pub mod trim;
pub mod watch;

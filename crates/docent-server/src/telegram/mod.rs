//! 도슨트 봇(ADR 0076, `app/telegram-bot.mjs`). 슬라이스 D1: Bot API 호출, `telegram.json`, 짝짓기, 수명(시작·긴 폴링·종료).
//! 설명 답, 카드, 메뉴, `/update`, `/설정` 은 슬라이스 D2 가 `bot.rs` 의 `on_owner_message` 와 `follow_subscription` 자리에 채운다.
pub mod api;
mod bot;
pub mod pair;
pub mod state;

pub use bot::{Bot, Timing};

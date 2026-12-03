//! 도슨트 봇(ADR 0076, `app/telegram-bot.mjs`). 슬라이스 D1: Bot API 호출, `telegram.json`, 짝짓기, 수명(시작, 긴 폴링, 종료).
//! 슬라이스 D2: 질문과 설명(`ask`), 따라가기와 카드(`follow`), 세션 메뉴(`menu`), 설정 화면(`settings`), 업데이트(`update`).
pub mod api;
mod ask;
mod bot;
mod follow;
mod menu;
pub mod pair;
mod settings;
pub mod state;
pub mod update;

pub use bot::{Bot, Timing};

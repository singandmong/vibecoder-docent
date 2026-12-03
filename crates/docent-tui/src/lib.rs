//! 도슨트 터미널 화면의 순수 부분(계획 §6 터미널, P4-A). 0.x `app/terminal-*.mjs` 와 pi-tui 의 같은 함수를 옮겼고
//! `tests/golden/terminal/` 골든(Node 생성기 `scripts/golden/terminal.mjs`)이 같음을 지킨다.
//! 폭은 `width` 모듈 하나가 정본이다(계약 3). 환경은 `Env` 로 한 번 읽어 넘긴다(계약 4).
pub mod app;
pub mod env;
pub mod herdr;
pub mod input;
pub mod markdown;
pub mod mouse;
pub mod select;
pub mod session_client;
pub mod status;
pub mod text;
pub mod theme;
pub mod transport;
pub mod tty;
pub mod width;
mod width_tables;

pub use app::{Options, Outcome, Signal, run_terminal};

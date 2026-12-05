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

use std::sync::atomic::{AtomicU8, Ordering};

use docent_core::i18n::{Lang, fill, t};

// ponytail: 한 프로세스에 터미널 화면 하나라 언어도 전역 하나다. 한 프로세스에서 화면을 여럿 띄우게 되면 `Ui` 필드로 옮긴다.
static LANG: AtomicU8 = AtomicU8::new(Lang::Ko as u8);

/// 화면 글의 언어(ADR 0095). 서버 `/api/health` 의 `language` 를 따르고, 그 전에는 ko(또는 부른 쪽이 `set_language` 로 정한 값).
pub fn language() -> Lang {
    Lang::ALL[usize::from(LANG.load(Ordering::Relaxed))]
}

/// 언어를 바꾼다. 바뀌었으면 참.
pub fn set_language(lang: Lang) -> bool {
    LANG.swap(lang as u8, Ordering::Relaxed) != lang as u8
}

/// 지금 언어의 화면 글(`tui.*` 키).
pub(crate) fn tr(key: &'static str) -> &'static str {
    t(language(), key)
}

/// `tr` 에 `{이름}` 자리표시 치환.
pub(crate) fn trf(key: &'static str, vars: &[(&str, &str)]) -> String {
    fill(tr(key), vars)
}

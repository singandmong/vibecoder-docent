//! 도슨트 로컬 서버(`app/server.mjs`). 슬라이스 A: 뼈대와 저장. HTTP 계약은 0.x 와 같고 바깥 시험(`DOCENT_BIN serve`)으로 본다.
mod assets;
pub mod error;
mod http;
pub mod jv;
pub mod learning;
mod models;
mod routes;
mod server;
pub mod settings;
pub mod store;
pub mod wiki;

use settings::Settings;
use store::Store;

pub use server::{accept_loop, router, serve};

/// 요청마다 쓰는 공유 상태.
pub struct App {
    pub settings: Settings,
    pub store: Store,
    /// `/api/health` 와 화면의 버전. 0.x 는 package.json 의 `X.Y.Z` 다.
    pub version: &'static str,
}

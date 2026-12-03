//! 도슨트 로컬 서버(`app/server.mjs`). 슬라이스 A: 뼈대와 저장, B: 세션 목록과 모델. HTTP 계약은 0.x 와 같고 바깥 시험(`DOCENT_BIN serve`)으로 본다.
mod assets;
pub mod catalog;
pub mod error;
mod http;
pub mod jv;
pub mod learning;
pub mod models;
mod routes;
mod server;
pub mod settings;
pub mod store;
pub mod wiki;

use catalog::Catalog;
use settings::Settings;
use store::Store;

pub use server::{accept_loop, router, serve};

/// 요청마다 쓰는 공유 상태.
pub struct App {
    pub settings: Settings,
    pub store: Store,
    pub catalog: Catalog,
    /// `/api/health` 와 화면의 버전. 0.x 는 package.json 의 `X.Y.Z` 다.
    pub version: &'static str,
}

impl App {
    /// 세션 목록은 `HOME` 의 세션 폴더와 config.json 의 `sessionRules` 로 만든다.
    pub fn new(settings: Settings, store: Store, version: &'static str) -> Self {
        let catalog = Catalog::new(&settings.sessions_home.clone().unwrap_or_default(), &settings.config);
        Self { settings, store, catalog, version }
    }
}

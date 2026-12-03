//! 도슨트 로컬 서버(`app/server.mjs`). 슬라이스 A: 뼈대와 저장, B: 세션 목록과 모델, C: 설명 엔진. HTTP 계약은 0.x 와 같고 바깥 시험(`DOCENT_BIN serve`)으로 본다.
pub mod ask;
mod assets;
pub mod capacity;
pub mod catalog;
pub mod conversation;
pub mod error;
mod http;
pub mod jobs;
pub mod jv;
pub mod learning;
pub mod models;
mod routes;
pub mod runner;
mod server;
pub mod settings;
pub mod store;
pub mod wiki;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ask::{Ask, Prompts};
use catalog::Catalog;
use runner::Runner;
use settings::Settings;
use store::Store;

pub use server::{accept_loop, router, serve};

/// omp 한 번의 실행 한도.
const OMP_TIMEOUT: Duration = Duration::from_secs(180);

/// 요청마다 쓰는 공유 상태.
pub struct App {
    pub settings: Settings,
    pub store: Arc<Store>,
    pub catalog: Arc<Catalog>,
    pub runner: Runner,
    pub ask: Arc<Ask<Runner>>,
    /// `/api/health` 와 화면의 버전. 0.x 는 package.json 의 `X.Y.Z` 다.
    pub version: &'static str,
}

impl App {
    /// 세션 목록은 `HOME` 의 세션 폴더와 config.json 의 `sessionRules` 로 만든다.
    /// 프롬프트와 omp 격리 설정은 `tmp_root` 에 쓴다(`docent.md` 포함). tokio 런타임 안에서 부른다.
    pub fn new(settings: Settings, store: Store, version: &'static str, tmp_root: &Path) -> std::io::Result<Self> {
        let catalog = Arc::new(Catalog::new(&settings.sessions_home.clone().unwrap_or_default(), &settings.config));
        let store = Arc::new(store);
        let docent = tmp_root.join("docent.md");
        std::fs::write(&docent, assets::prompt())?;
        let prompts = Prompts::write(tmp_root, &docent)?;
        let runner = Runner::new(tmp_root, OMP_TIMEOUT)?;
        // 슬라이스 D: 뒤늦은 학습 분류를 라이브 허브(`hub.notify`)로 보고 있는 화면에 알린다. 그 전에는 알릴 곳이 없다.
        let notify: ask::Notify = Box::new(|_session, _profile, _payload| {});
        let ask = Ask::new(Arc::new(runner.clone()), store.clone(), catalog.clone(), prompts, notify);
        Ok(Self { settings, store, catalog, runner, ask, version })
    }
}

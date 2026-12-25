//! 도슨트 로컬 서버(`app/server.mjs`). 슬라이스 A: 뼈대와 저장, B: 세션 목록과 모델, C: 설명 엔진, D: 라이브, E: 다른 컴퓨터(peers)와 테일스케일 공유, P3: 비밀값, 업데이트, 텔레그램 봇.
//! HTTP 계약은 0.x 와 같고 바깥 시험(`DOCENT_BIN serve`)으로 본다.
pub mod about;
pub mod acp;
pub mod app_update;
mod archive;
pub mod ask;
mod assets;
pub mod capacity;
pub mod catalog;
mod code_context;
pub mod conversation;
pub mod error;
pub mod files;
pub mod glossary;
mod http;
pub mod jev;
pub mod jobs;
pub mod jv;
pub mod learning;
pub mod live;
pub mod machine;
pub mod models;
pub mod peers;
pub mod prefetch;
pub mod relay;
pub mod review;
mod routes;
pub mod runner;
pub mod secret;
mod server;
pub mod settings;
pub mod share;
mod ssh_aliases;
pub mod store;
pub mod telegram;
pub mod tools;
pub mod update;
mod usage;
pub mod wiki;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use ask::{Ask, Prompts};
use catalog::Catalog;
use docent_core::js::{JsObject, JsValue};
use docent_core::watch::{WatchProvider, WatchRegistry};
use jev::Jev;
use prefetch::Hub;
use peers::Peers;
use runner::Runner;
use settings::Settings;
use share::Share;
use ssh_aliases::SshAliases;
use store::Store;

pub use server::{accept_loop, open, open_browser, router, serve};

/// omp 한 번의 실행 한도.
const OMP_TIMEOUT: Duration = Duration::from_secs(180);

/// 서버가 한 줄씩 남기는 로그(표준 출력).
pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// 요청마다 쓰는 공유 상태.
pub struct App {
    pub settings: Settings,
    pub store: Arc<Store>,
    pub catalog: Arc<Catalog>,
    pub runner: Runner,
    pub ask: Arc<Ask<Runner>>,
    pub jev: Arc<Jev>,
    /// 세션 지켜보기 장부(계획 §10 `SessionWatch`). 프로필 없는 구독과 미리 설명 허브가 함께 쓴다.
    pub watch: Arc<WatchRegistry>,
    pub hub: Arc<Hub>,
    /// 열린 `/api/live` 연결 수(서버 전체 128 한도).
    pub live_connections: Arc<AtomicUsize>,
    /// `/api/health` 와 화면의 버전. 0.x 는 package.json 의 `X.Y.Z` 다.
    pub version: &'static str,
    /// 다른 컴퓨터 장부(설정창의 붙이기·떼기).
    pub peers: Peers,
    /// 듣는 주소와 테일스케일 공유.
    pub share: Share,
    /// 모바일 릴레이(`/api/relay*`)와 릴레이 연결 워커.
    pub relay: Arc<relay::RelayManager>,
    /// 준비 줄에 쓰는 프롬프트 파일.
    pub prompt: PathBuf,
    /// 서버 줄 출력. 시험이 바꿔 잡는다.
    pub log: Log,
    /// 종료 요청. 신호와 같은 정리 순서로 끝나게 한다(업데이트가 설치한 뒤 서버를 내릴 때 쓴다).
    pub shutdown: Arc<tokio::sync::Notify>,
    secret_failures: Mutex<HashMap<String, String>>,
    bot: Mutex<BotSlot>,
    /// 자기 자신에 대한 약한 참조. `open` 이 채우고, 봇이 서버의 기능(설명, 허브, 업데이트, 설정)을 부를 때 쓴다.
    me: OnceLock<Weak<App>>,
}

impl App {
    /// 세션 목록은 `HOME` 의 세션 폴더와 config.json 의 `sessionRules` 로 만든다.
    /// 프롬프트와 omp 격리 설정은 `tmp_root` 에 쓴다(`docent.md` 포함). tokio 런타임 안에서 부른다.
    pub fn new(settings: Settings, store: Store, version: &'static str, tmp_root: &Path) -> std::io::Result<Self> {
        // 업데이트가 시작할 때 정규화한 실행 파일 경로를 쓴다(계획 §7).
        update::capture_exe();
        update::remove_stale_old();
        let home = settings.sessions_home.clone().unwrap_or_default();
        let store = Arc::new(store);
        let catalog = Arc::new(Catalog::new(&home, &settings.docent_home, &settings.config, store.lang_of()));
        let peers = Peers::new(settings.env_peers.clone(), settings.config.get("peers"), Arc::new(SshAliases::new(home)), store.lang_of());
        catalog.replace_peers(peers.providers(&[]));
        // 언어별 프롬프트를 모두 쓴다. 준비 줄에는 ko 도슨트 프롬프트(`docent.md`) 경로를 보인다.
        let prompts = Prompts::write(tmp_root)?;
        let docent = tmp_root.join("docent.md");
        let runner = Runner::new(tmp_root, OMP_TIMEOUT)?;
        let jev = Arc::new(Jev::new(settings.jev_config.clone()));
        let mut providers = live::local_providers(&catalog, &jev);
        providers.extend(catalog.peers().into_iter().map(|p| p as Arc<dyn WatchProvider>));
        let lang_of = store.lang_of();
        let watch = Arc::new(WatchRegistry::new(providers, jv::now_iso).with_lang(move || lang_of()));
        // 뒤늦은 학습 분류를 라이브 허브(`hub.notify`)로 보고 있는 화면에 알린다. 허브는 설명 엔진 뒤에 만들어진다.
        let hub_slot: Arc<OnceLock<Weak<Hub>>> = Arc::default();
        let slot = hub_slot.clone();
        let notify: ask::Notify = Box::new(move |session, profile, payload| {
            if let Some(hub) = slot.get().and_then(Weak::upgrade) {
                hub.notify(session, profile, &payload);
            }
        });
        let ask = Ask::new(Arc::new(runner.clone()), store.clone(), catalog.clone(), prompts, notify, jev.clone());
        let hub = Hub::new(watch.clone(), ask.clone(), store.clone());
        let _ = hub_slot.set(Arc::downgrade(&hub));
        let relay = Arc::new(relay::RelayManager::new(settings.docent_home.clone(), settings.relay_url.clone(), settings.relay_app_url.clone()));
        Ok(Self {
            settings,
            store,
            catalog,
            runner,
            ask,
            jev,
            watch,
            hub,
            live_connections: Arc::default(),
            version,
            peers,
            share: Share::default(),
            relay,
            prompt: docent,
            log: Arc::new(|line| println!("{line}")),
            secret_failures: Mutex::default(),
            bot: Mutex::new(BotSlot::Off),
            me: OnceLock::new(),
            shutdown: Arc::default(),
        })
    }

    /// 저장소에서 `name` 을 읽지 못한 이유(값은 없다). `/api/bot` 의 이유 필드와 `docent doctor` 가 읽는다.
    pub fn secret_failure(&self, name: &str, reason: String) {
        self.secret_failures.lock().unwrap_or_else(PoisonError::into_inner).insert(name.to_string(), reason);
    }

    pub fn secret_failure_reason(&self, name: &str) -> Option<String> {
        self.secret_failures.lock().unwrap_or_else(PoisonError::into_inner).get(name).cloned()
    }

    /// 봇 시작 훅. 토큰은 환경변수나 저장소에서 온다(`secret.rs`). 한 번만 켜고, 종료가 시작된 뒤에는 켜지 않는다(`stop_bot`).
    /// tokio 런타임 안에서 부른다.
    pub fn start_bot(&self, token: String) {
        let mut slot = self.bot.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*slot, BotSlot::Running(_) | BotSlot::Stopped) {
            return;
        }
        let Some(app) = self.me.get().and_then(Weak::upgrade) else { return };
        let base = settings::process_env("DOCENT_TELEGRAM_API");
        let updates = Arc::new(telegram::update::AppUpdates(Arc::downgrade(&app)));
        *slot = BotSlot::Running(telegram::Bot::spawn(token, base, &app, updates, telegram::Timing::default()));
    }

    /// 환경변수에 토큰이 있어 곧 켤 봇이 있다는 표시(준비 줄이 `telegram: on` 으로 보고한다).
    pub(crate) fn expect_bot(&self) {
        let mut slot = self.bot.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*slot, BotSlot::Off) {
            *slot = BotSlot::Expected;
        }
    }

    pub(crate) fn bot_on(&self) -> bool {
        matches!(*self.bot.lock().unwrap_or_else(PoisonError::into_inner), BotSlot::Expected | BotSlot::Running(_))
    }

    /// 봇을 멈추고 다시는 켜지 않게 한다. 종료 차례의 ②(`app/server.mjs:686`). 늦은 저장소 답이 와도 봇은 켜지지 않는다.
    pub async fn stop_bot(&self) {
        let slot = std::mem::replace(&mut *self.bot.lock().unwrap_or_else(PoisonError::into_inner), BotSlot::Stopped);
        if let BotSlot::Running(bot) = slot {
            bot.stop().await;
        }
    }

    /// `/api/bot`. 봇이 없으면 정확히 `{enabled:false}`. 저장소에서 토큰을 읽지 못했을 때만 `reason` 이 더해진다(값은 없다).
    pub fn bot_status(&self) -> JsValue {
        if let BotSlot::Running(bot) = &*self.bot.lock().unwrap_or_else(PoisonError::into_inner) {
            return bot.status();
        }
        let mut status = JsObject::new();
        status.set("enabled", JsValue::Bool(false));
        if let Some(reason) = self.secret_failure_reason(secret::TELEGRAM_TOKEN) {
            status.set("reason", jv::s(&reason));
        }
        JsValue::Object(status)
    }
}

/// 봇 자리. `Stopped` 는 종료가 시작됐다는 뜻이고 다시 켜지 않는다.
enum BotSlot {
    Off,
    Expected,
    Running(Arc<telegram::Bot>),
    Stopped,
}

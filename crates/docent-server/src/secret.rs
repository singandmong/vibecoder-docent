//! 비밀값 읽기(계획 §6 "launchd와 비밀값", ADR 0089 5절). 이름 둘: `TYPESAFE_API_KEY`(Jev), `DOCENT_TELEGRAM_TOKEN`(봇).
//! 순서: ① 환경변수(비어 있게 정한 변수는 "끔"이고 저장소를 읽지 않는다) ② 변수가 아예 없을 때만 OS 저장소.
//! `DOCENT_NO_KEYRING=1` 이거나 비대화형 SSH 세션(`SSH_CONNECTION` 은 있고 `SSH_TTY` 는 없음)이면 저장소를 읽지 않는다.
//! 저장소는 막힐 수 있다(키체인 암호 창). 서버는 귀를 먼저 열고, 저장소는 이름마다 따로 뗀 스레드와 마감으로 한 번만 읽는다.
//! 5초 안에 답하면 그때, 늦게 답하면 그때 켠다(다시 시도하지 않는다). 읽기 실패와 시간 초과는 "키 없음"이다.
//! 값은 로그, 오류, 응답 어디에도 쓰지 않는다. 오류 이유에는 저장소가 준 글만 들어간다.
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::App;
use crate::settings::Env;

pub const JEV_KEY: &str = "TYPESAFE_API_KEY";
pub const TELEGRAM_TOKEN: &str = "DOCENT_TELEGRAM_TOKEN";
/// 키체인 서비스 이름. 계획과 ADR 에 정해진 이름이 없어 앱 이름을 쓴다. 항목 이름은 환경변수 이름과 같다.
pub const SERVICE: &str = "vibecoder-docent";
/// 이 시간 안에 저장소가 답하면 "일찍", 넘으면 "키 없음"으로 계속 가고 답은 늦게라도 받는다.
pub const DEADLINE: Duration = Duration::from_secs(5);

/// OS 비밀 저장소. `read` 는 막힐 수 있다.
pub trait SecretStore: Send + Sync + 'static {
    /// 없는 항목은 `Ok(None)`. `Err` 의 글에는 값이 들어 있으면 안 된다.
    fn read(&self, name: &str) -> Result<Option<String>, String>;

    /// 값을 저장한다(`docent secret set`). 쓰기를 모르는 저장소는 오류. `Err` 의 글에 값이 들어 있으면 안 된다.
    fn store(&self, _name: &str, _value: &str) -> Result<(), String> {
        Err(docent_core::i18n::t(crate::settings::home_language(None), "server.secret.store_unsupported").to_string())
    }
}

/// 실제 저장소(`keyring` crate: macOS 키체인, Windows 자격 증명 관리자, Linux Secret Service).
pub struct Keyring;

impl SecretStore for Keyring {
    fn read(&self, name: &str) -> Result<Option<String>, String> {
        match keyring::Entry::new(SERVICE, name).and_then(|entry| entry.get_password()) {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn store(&self, name: &str, value: &str) -> Result<(), String> {
        keyring::Entry::new(SERVICE, name).and_then(|entry| entry.set_password(value)).map_err(|e| e.to_string())
    }
}

/// 환경변수 하나의 판정. `Some(None)` 은 "끔", `Some(Some(v))` 는 값, `None` 은 변수가 없어 저장소로 간다.
fn from_env(env: Env, name: &str) -> Option<Option<String>> {
    env(name).map(|v| Some(v).filter(|v| !v.is_empty()))
}

/// 저장소를 읽어도 되는가.
pub fn store_allowed(env: Env) -> bool {
    let set = |name| env(name).is_some_and(|v| !v.is_empty());
    env("DOCENT_NO_KEYRING").as_deref() != Some("1") && !(set("SSH_CONNECTION") && !set("SSH_TTY"))
}

/// 환경변수 단계의 결과. `start` 로 저장소 단계를 이어 간다.
pub struct Boot {
    token: Option<String>,
    pending: Vec<&'static str>,
}

/// 환경변수에서 읽을 수 있는 것을 곧바로 적용한다(Jev 키). 귀를 열기 전에 불러 준비 줄과 첫 SSE 줄이 정확하게 한다.
pub fn from_environment(app: &App, env: Env) -> Boot {
    let mut boot = Boot { token: None, pending: Vec::new() };
    let allowed = store_allowed(env);
    for name in [JEV_KEY, TELEGRAM_TOKEN] {
        match (name, from_env(env, name)) {
            (JEV_KEY, Some(Some(key))) => app.jev.set_key(key),
            (TELEGRAM_TOKEN, Some(token)) => boot.token = token,
            (_, Some(_)) => {}
            (_, None) if allowed => boot.pending.push(name),
            (_, None) => {}
        }
    }
    boot
}

impl Boot {
    /// 귀를 연 뒤에 부른다. 환경변수의 봇 토큰을 봇 훅에 넘기고, 저장소 읽기가 남았으면 백그라운드에서 한 번 읽는다.
    pub fn start(self, app: &Arc<App>, store: Arc<dyn SecretStore>, deadline: Duration) {
        if let Some(token) = self.token {
            app.start_bot(token);
        }
        if !self.pending.is_empty() {
            spawn_reads(app.clone(), store, self.pending, deadline);
        }
    }
}

/// 이름마다 스레드 하나와 마감 하나다. 한 이름이 암호 창에서 멈춰도 다른 이름은 막히지 않는다.
fn spawn_reads(app: Arc<App>, store: Arc<dyn SecretStore>, names: Vec<&'static str>, deadline: Duration) {
    for name in names {
        let (tx, mut answer) = oneshot::channel();
        let store = store.clone();
        // 읽기는 영원히 막힐 수 있어서 런타임 작업이 아니라 따로 뗀 스레드다. 서버를 끝낼 때 기다리지 않는다.
        std::thread::spawn(move || {
            let _ = tx.send(store.read(name));
        });
        let app = app.clone();
        tokio::spawn(async move {
            let first = timeout(deadline, &mut answer).await;
            let (result, late) = match first {
                Ok(result) => (result, false),
                Err(_) => {
                    (app.log)(&format!("docent: 비밀 저장소가 제때 답하지 않아 {name} 없이 계속해요 (답이 오면 그때 켜요)"));
                    (answer.await, true)
                }
            };
            // 스레드가 답 없이 끝났으면(패닉) 키 없음으로 둔다.
            if let Ok(result) = result {
                apply(&app, name, result, late);
            }
        });
    }
}

fn apply(app: &App, name: &str, result: Result<Option<String>, String>, late: bool) {
    match result {
        Ok(Some(value)) if !value.is_empty() => {
            if name == JEV_KEY {
                app.jev.set_key(value);
                (app.log)(if late { "docent: 비밀 저장소의 늦은 답으로 Jev 를 켰어요" } else { "docent: 비밀 저장소에서 Jev 키를 읽어 켰어요" });
            } else {
                app.start_bot(value);
            }
        }
        Ok(_) => {}
        Err(reason) => {
            (app.log)(&format!("docent: 비밀 저장소에서 {name} 을 읽지 못해 키 없이 가요 ({reason})"));
            app.secret_failure(name, reason);
        }
    }
}

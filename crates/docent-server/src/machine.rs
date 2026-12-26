//! 이 컴퓨터 이름(ADR 0103). 자동 이름은 테일스케일 기기 이름, 없으면 호스트 이름이다(ADR 0102).
//! 사용자가 정한 이름은 config.json `machineName` 에 두고 자동 이름보다 앞선다. 빈 글로 정하면 지우고 자동으로 돌아간다.
use std::sync::{Mutex, PoisonError};

use docent_core::i18n::t;
use docent_core::js::JsValue;
use docent_core::session_view::{local_host, set_local_host};

use crate::App;
use crate::error::{Error, Result};
use crate::jv::{object, s};

/// 직접 정하는 이름의 최대 글자 수.
pub const NAME_MAX: usize = 40;

/// 시작할 때 구한 자동 이름. 구하기 전에는 None.
static AUTO: Mutex<Option<String>> = Mutex::new(None);

fn auto() -> Option<String> {
    AUTO.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// config.json 의 `machineName`. 글이 아니거나 비었으면 None.
pub fn custom_of(config: &JsValue) -> Option<String> {
    config.get("machineName").as_str().map(|n| n.to_utf8_lossy().trim().to_string()).filter(|n| !n.is_empty())
}

/// 직접 정할 이름 고르기. 빈 글은 None(자동으로), 너무 길거나 제어 문자가 있으면 Err(화면 글 키).
pub fn clean(name: &str) -> std::result::Result<Option<String>, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if name.chars().count() > NAME_MAX {
        return Err("server.machine.too_long");
    }
    if name.chars().any(char::is_control) {
        return Err("server.machine.bad");
    }
    Ok(Some(name.to_string()))
}

fn apply(custom: Option<&str>) {
    if let Some(name) = custom.map(str::to_string).or_else(auto) {
        set_local_host(&name);
    }
}

/// 서버가 시작할 때 뒤에서 부른다. 직접 정한 이름은 바로 쓰고, 테일스케일을 묻는 몇 초는 그 뒤에 기다린다.
pub async fn init(app: &App) {
    apply(custom_of(&app.store.config().await).as_deref());
    let name = crate::peers::machine_name().await;
    *AUTO.lock().unwrap_or_else(PoisonError::into_inner) = (!name.is_empty()).then_some(name);
    // 기다리는 사이 설정에서 바꿨을 수 있어 다시 읽는다.
    apply(custom_of(&app.store.config().await).as_deref());
}

/// `GET /api/machine`: 지금 이름, 자동 이름, 직접 정한 이름, 이 화면에서 바꿀 수 있는가.
pub async fn status(app: &App, editable: bool) -> JsValue {
    let custom = custom_of(&app.store.config().await);
    let opt = |v: Option<String>| v.map_or(JsValue::Null, |n| s(&n));
    object([("name", opt(local_host())), ("auto", opt(auto())), ("custom", opt(custom)), ("editable", JsValue::Bool(editable))])
}

/// `POST /api/machine {name}`: config 에 저장하고 바로 쓴다.
pub async fn set(app: &App, input: &JsValue) -> Result<JsValue> {
    let lang = app.store.lang();
    let Some(name) = input.get("name").as_str().map(|n| n.to_utf8_lossy()) else { return Err(Error::new(400, t(lang, "server.machine.bad"))) };
    let custom = clean(&name).map_err(|key| Error::new(400, t(lang, key)))?;
    app.store
        .update_config(|config| match &custom {
            Some(name) => config.set("machineName", s(name)),
            None => {
                config.remove("machineName");
            }
        })
        .await?;
    apply(custom.as_deref());
    Ok(status(app, true).await)
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn names_are_trimmed_and_checked() {
        assert_eq!(clean("  my-pc "), Ok(Some("my-pc".to_string())));
        assert_eq!(clean("   "), Ok(None));
        assert_eq!(clean(&"가".repeat(41)), Err("server.machine.too_long"));
        assert_eq!(clean("a\nb"), Err("server.machine.bad"));
    }
}

//! 모델 카탈로그(`app/models.mjs`)와 설명 대상 세션의 모델(`app/session-model.mjs`, ADR 0069).
//! 카탈로그는 `omp models --json` 이다. 공급자 인증이나 실제 청구를 증명하지 않는다.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use docent_core::js::{JsValue, parse, trim};

use crate::catalog::run;
use crate::error::{Error, Result};
use crate::jv::{arr, is_str, object, s};

const BILLING_NOTICE: &str = "OMP 모델 카탈로그의 입력, 출력 단가는 USD / 100만 토큰 기준 참고값이에요. 연결, 인증 또는 실제 청구액을 보장하지 않으며, 0도 무료를 뜻하지 않아요. 구독 포함량, 캐시, 가격 구간에 따라 실제 비용이 달라질 수 있어요.";
const CATALOG_ERROR: &str = "OMP 모델 카탈로그를 읽지 못했어요. 설치와 모델 설정을 확인해 주세요. 요청 내용과 비밀값 보호를 위해 원시 실행 로그는 표시하거나 저장하지 않아요.";
const CATALOG_TTL: Duration = Duration::from_secs(60);
/// 같은 id 가 여러 공급자에 있을 때 세션 호스트별로 먼저 볼 공급자.
const HOME_PROVIDERS: [(&str, &[&str]); 3] =
    [("claude", &["anthropic"]), ("codex", &["openai-codex", "openai"]), ("gemini", &["google", "google-gemini-cli", "google-antigravity"])];

fn catalog_error() -> Error {
    Error::new(502, CATALOG_ERROR)
}

/// `OMP_BIN` 을 실제로 실행할 명령(ADR 0062). `.js`, `.mjs`, `.cjs` 는 shebang 에 기대지 않고 `DOCENT_NODE`(없으면 PATH 의 node)로 실행한다(계획 §6-8).
pub fn omp_command<S: AsRef<std::ffi::OsStr>>(args: &[S]) -> tokio::process::Command {
    let bin = std::env::var("OMP_BIN").unwrap_or_else(|_| "omp".to_string());
    let lower = bin.to_ascii_lowercase();
    let mut cmd = if [".js", ".mjs", ".cjs"].iter().any(|ext| lower.ends_with(ext)) {
        let node = std::env::var("DOCENT_NODE").ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "node".to_string());
        let mut cmd = tokio::process::Command::new(node);
        cmd.arg(&bin);
        cmd
    } else {
        tokio::process::Command::new(&bin)
    };
    cmd.args(args);
    cmd
}

fn catalog_cost(cost: &JsValue) -> JsValue {
    let valid = |v: &JsValue| matches!(v, JsValue::Number(n) if n.is_finite() && *n >= 0.0);
    if !cost.truthy() || !valid(cost.get("input")) || !valid(cost.get("output")) {
        return JsValue::Null;
    }
    let mut out = object([("input", cost.get("input").clone()), ("output", cost.get("output").clone())]);
    for key in ["cacheRead", "cacheWrite"] {
        if valid(cost.get(key)) {
            crate::jv::set(&mut out, key, cost.get(key).clone());
        }
    }
    out
}

fn nonempty(v: &JsValue) -> Option<String> {
    v.as_str().filter(|t| !t.is_empty()).map(|t| t.to_utf8_lossy())
}

/// `{models, source: "omp", billingNotice}`. 채팅 모델만, 같은 선택값은 처음 것만. 모양이 틀리거나 실행이 실패하면 502(원시 출력은 내보내지 않는다).
pub async fn model_catalog() -> Result<JsValue> {
    let mut cmd = omp_command(&["models", "--json"]);
    cmd.env("TERM", "dumb");
    let (status, stdout) = run(cmd, Duration::from_secs(30), 8 * 1024 * 1024).await.map_err(|_| catalog_error())?;
    if !status.success() {
        return Err(catalog_error());
    }
    let catalog = parse(&String::from_utf8_lossy(&stdout)).map_err(|_| catalog_error())?;
    let list = catalog.get("models").as_array().ok_or_else(catalog_error)?;
    let mut models = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for model in list {
        if !model.truthy() || !is_str(model.get("kind"), "chat") {
            continue;
        }
        let (Some(provider), Some(id), Some(_)) = (nonempty(model.get("provider")), nonempty(model.get("id")), nonempty(model.get("name"))) else {
            return Err(catalog_error());
        };
        let selector = format!("{provider}/{id}");
        if !is_str(model.get("selector"), &selector) {
            return Err(catalog_error());
        }
        if seen.contains(&selector) {
            continue;
        }
        seen.push(selector.clone());
        models.push(object([
            ("selector", s(&selector)),
            ("provider", s(&provider)),
            ("name", model.get("name").clone()),
            ("cost", catalog_cost(model.get("cost"))),
        ]));
    }
    Ok(object([("models", arr(models)), ("source", s("omp")), ("billingNotice", s(BILLING_NOTICE))]))
}

fn models_of(catalog: &JsValue) -> Vec<JsValue> {
    catalog.get("models").as_array().cloned().unwrap_or_default()
}

/// 카탈로그의 정확한 선택값 목록.
async fn selectors() -> Result<Vec<String>> {
    Ok(models_of(&model_catalog().await?).iter().filter_map(|m| m.get("selector").as_str().map(|v| v.to_utf8_lossy())).collect())
}

/// 카탈로그의 정확한 선택값 또는 null 만 받는다. 별칭이나 비슷한 이름은 받지 않는다. 찾은 모델(`{selector, provider, name, cost}`)이나 null.
pub async fn selected_model(selector: &JsValue) -> Result<JsValue> {
    if matches!(selector, JsValue::Null) {
        return Ok(JsValue::Null);
    }
    let text = selector.as_str().filter(|s| !s.is_empty() && s.len() <= 2048);
    let Some(text) = text else {
        return Err(Error::new(400, "모델은 카탈로그의 정확한 선택값 또는 null이어야 해요."));
    };
    models_of(&model_catalog().await?)
        .into_iter()
        .find(|model| model.get("selector").as_str() == Some(text))
        .ok_or_else(|| Error::new(400, "선택한 모델이 OMP 채팅 모델 카탈로그에 없어요. 설정에서 모델을 다시 선택해 주세요."))
}

/// 모델 범위: 카탈로그의 정확한 선택값 목록(중복 제거, 500개 이하) 또는 전체를 뜻하는 null. 빈 목록은 전체와 같아 null 로 저장한다.
pub async fn valid_model_scope(scope: &JsValue) -> Result<JsValue> {
    if matches!(scope, JsValue::Null) {
        return Ok(JsValue::Null);
    }
    let list = scope.as_array().filter(|l| l.len() <= 500 && l.iter().all(|e| e.as_str().is_some()));
    let Some(list) = list else {
        return Err(Error::new(400, "모델 범위는 모델 선택값 목록 또는 null이어야 해요."));
    };
    let mut unique: Vec<&JsValue> = Vec::new();
    for entry in list {
        if !unique.contains(&entry) {
            unique.push(entry);
        }
    }
    if unique.is_empty() {
        return Ok(JsValue::Null);
    }
    let known = selectors().await?;
    if unique.iter().any(|entry| !entry.as_str().is_some_and(|s| known.iter().any(|k| s.eq_str(k)))) {
        return Err(Error::new(400, "모델 범위에 OMP 채팅 모델 카탈로그에 없는 모델이 있어요. 목록을 다시 불러와 고르세요."));
    }
    Ok(JsValue::Array(unique.into_iter().cloned().collect()))
}

/// 전사에서 마지막으로 표시된 모델(`(모델: X)` 의 X). 없으면 None.
pub fn last_model_mark(transcript: &str) -> Option<String> {
    const OPEN: &str = "(모델: ";
    let mut last = None;
    let mut at = 0;
    while let Some(found) = transcript[at..].find(OPEN) {
        let start = at + found + OPEN.len();
        let body = &transcript[start..];
        let len = body.find([')', '\n']).unwrap_or(body.len());
        if len > 0 && body[len..].starts_with(')') {
            last = Some(trim(&body[..len]).to_string());
            at = start + len + 1;
        } else {
            at += found + 1;
        }
    }
    last.filter(|m| !m.is_empty())
}

/// 전사 표기를 카탈로그의 정확한 모델 하나로. omp 는 `공급자/id`(추론 접미 `:high` 가능), Claude 와 Codex 는 id 만 적는다.
/// 같은 id 가 여러 공급자에 있으면 세션 호스트의 공급자가 하나로 가려질 때만 고르고, 아니면 null(추측하지 않는다).
pub fn match_session_model(raw: &str, models: &[JsValue], host: &str) -> JsValue {
    let text = |m: &JsValue, key: &str| m.get(key).as_str().map(|v| v.to_utf8_lossy()).unwrap_or_default();
    let id_of = |m: &JsValue| text(m, "selector").get(text(m, "provider").len() + 1..).unwrap_or("").to_string();
    let mut names = vec![raw.to_string()];
    if let Some(colon) = raw.rfind(':').filter(|&c| c > 0) {
        names.push(raw[..colon].to_string());
    }
    // Claude 의 날짜 붙은 id
    for name in names.clone() {
        let digits = name.bytes().rev().take_while(u8::is_ascii_digit).count();
        if digits >= 8 && name[..name.len() - 8].ends_with('-') {
            names.push(name[..name.len() - 9].to_string());
        }
    }
    let homes = HOME_PROVIDERS.iter().find(|(h, _)| *h == host).map_or(&[][..], |(_, p)| p);
    for name in &names {
        if let Some(exact) = models.iter().find(|m| text(m, "selector") == *name) {
            return exact.clone();
        }
        let same: Vec<&JsValue> = models.iter().filter(|m| id_of(m) == *name).collect();
        if same.len() == 1 {
            return same[0].clone();
        }
        for provider in homes {
            let home: Vec<&&JsValue> = same.iter().filter(|m| text(m, "provider") == *provider).collect();
            if home.len() == 1 {
                return (*home[0]).clone();
            }
        }
    }
    JsValue::Null
}

/// 카탈로그 모델 목록(1분 기억). 읽지 못하면 지난 목록, 없으면 빈 목록.
async fn catalog_models() -> Arc<Vec<JsValue>> {
    static CACHE: Mutex<Option<(Instant, Arc<Vec<JsValue>>)>> = Mutex::new(None);
    let cached = CACHE.lock().ok().and_then(|c| c.clone());
    if let Some((at, models)) = &cached
        && at.elapsed() < CATALOG_TTL
    {
        return models.clone();
    }
    match model_catalog().await {
        Ok(catalog) => {
            let models = Arc::new(models_of(&catalog));
            if let Ok(mut c) = CACHE.lock() {
                *c = Some((Instant::now(), models.clone()));
            }
            models
        }
        Err(_) => cached.map(|(_, m)| m).unwrap_or_default(),
    }
}

/// `{raw, model}`: raw 는 전사의 표기, model 은 카탈로그에서 찾은 모델. `host` 는 세션 제공자 id.
pub async fn session_model(transcript: &str, host: &str) -> JsValue {
    let Some(raw) = last_model_mark(transcript) else {
        return object([("raw", JsValue::Null), ("model", JsValue::Null)]);
    };
    let model = match_session_model(&raw, &catalog_models().await, host);
    object([("raw", s(&raw)), ("model", model)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_and_matching() {
        assert_eq!(last_model_mark("(모델: a)\n(모델: )\n(모델: b/c:high )x(모델: d\n)"), Some("b/c:high".into()));
        assert_eq!(last_model_mark("없음"), None);
        let m = |selector: &str, provider: &str| object([("selector", s(selector)), ("provider", s(provider))]);
        let models = [m("anthropic/claude-x", "anthropic"), m("bedrock/claude-x", "bedrock"), m("fixture/other", "fixture")];
        assert_eq!(match_session_model("claude-x-20250101", &models, "claude").get("provider"), &s("anthropic"));
        assert_eq!(match_session_model("claude-x", &models, "omp"), JsValue::Null);
        assert_eq!(match_session_model("other", &models, "omp").get("selector"), &s("fixture/other"));
        assert_eq!(match_session_model("fixture/other:high", &models, "omp").get("selector"), &s("fixture/other"));
    }
}

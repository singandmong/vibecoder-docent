//! 모델 선택값 확인(`app/models.mjs` 의 `selectedModel`). 카탈로그는 `omp models --json` 이고 슬라이스 B(세션 목록과 모델)에서 붙는다.
//! 그때까지는 카탈로그를 읽지 못했을 때 0.x 가 돌려주던 502 와 같은 답을 준다.
use docent_core::js::JsValue;

use crate::error::{Error, Result};

/// 카탈로그의 정확한 선택값 목록.
async fn selectors() -> Result<Vec<String>> {
    Err(Error::new(502, "OMP 모델 카탈로그를 읽지 못했어요. 설치와 모델 설정을 확인해 주세요. 요청 내용과 비밀값 보호를 위해 원시 실행 로그는 표시하거나 저장하지 않아요."))
}

/// 카탈로그의 정확한 선택값 또는 null 만 받는다. 별칭이나 비슷한 이름은 받지 않는다.
pub async fn selected_model(selector: &JsValue) -> Result<()> {
    if matches!(selector, JsValue::Null) {
        return Ok(());
    }
    let text = selector.as_str().filter(|s| !s.is_empty() && s.len() <= 2048);
    let Some(text) = text else {
        return Err(Error::new(400, "모델은 카탈로그의 정확한 선택값 또는 null이어야 해요."));
    };
    if selectors().await?.iter().any(|known| text.eq_str(known)) {
        return Ok(());
    }
    Err(Error::new(400, "선택한 모델이 OMP 채팅 모델 카탈로그에 없어요. 설정에서 모델을 다시 선택해 주세요."))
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

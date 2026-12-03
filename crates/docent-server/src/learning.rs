//! 프로필과 학습 기억의 읽기·고치기(`app/learning.mjs`, ADR 0014·0030·0032). 문답과 요청 기록 자체는 `store` 가 맡는다.
//! 설명 전 기억 후보와 답 뒤의 분류 해석(`planningContext`, `parsePlan`, `applyClassification`)은 설명 엔진(슬라이스 C)과 함께 온다.
use std::collections::HashMap;

use docent_core::depth::{DIFFICULTIES, DOMAINS};
use docent_core::js::{JsObject, JsStr, JsValue, locale_compare_root};

use crate::error::{Error, Result};
use crate::jv::{self, arr, is_str, map_key, now_iso, object, s, string_of};
use crate::models::{selected_model, valid_model_scope};
use crate::store::{Store, profile_from, profile_mut};

const STATUSES: [&str; 4] = ["unknown", "unresolved", "understood", "review"];

pub async fn profile(store: &Store, id: &JsValue) -> Result<JsValue> {
    Ok(profile_from(&store.read_state().await?, id)?.clone())
}

pub async fn profiles(store: &Store) -> Result<JsValue> {
    Ok(store.read_state().await?.get("profiles").clone())
}

fn name_of(name: &JsValue) -> Result<JsStr> {
    match name.as_str().map(JsStr::trim) {
        Some(trimmed) if !trimmed.is_empty() && trimmed.len() <= 80 => Ok(trimmed),
        _ => Err(Error::new(400, "프로필 이름은 1~80자로 입력하세요.")),
    }
}

pub async fn create_profile(store: &Store, name: &JsValue) -> Result<JsValue> {
    let valid = name_of(name)?;
    store
        .update_state(|state| {
            let item = object([
                ("id", s(&uuid::Uuid::new_v4().to_string())),
                ("name", JsValue::String(valid)),
                ("defaultDifficulty", s("NORMAL")),
                ("domainDifficulties", object([])),
                ("model", JsValue::Null),
                ("modelScope", JsValue::Null),
                ("autoExplain", JsValue::Bool(false)),
            ]);
            state.get_mut("profiles").and_then(JsValue::as_array_mut).expect("validated profiles").push(item.clone());
            Ok(item)
        })
        .await
}

const PATCHABLE: [&str; 6] = ["name", "defaultDifficulty", "domainDifficulties", "model", "modelScope", "autoExplain"];

/// 프로필 설정을 고친다. 모르는 필드는 400 으로 거절한다(API 입력은 엄격하다). 검증이 프로필 조회보다 먼저다.
pub async fn update_profile(store: &Store, id: &JsValue, patch: &JsValue) -> Result<JsValue> {
    let Some(fields) = patch.as_object().filter(|o| o.iter().all(|(k, _)| PATCHABLE.iter().any(|name| k.eq_str(name)))) else {
        return Err(Error::new(400, "지원하지 않는 프로필 설정이에요."));
    };
    let has = |key: &str| fields.get(key).is_some();
    let present = |key: &str| !matches!(patch.get(key), JsValue::Undefined);
    if present("autoExplain") && !matches!(patch.get("autoExplain"), JsValue::Bool(_)) {
        return Err(Error::new(400, "미리 설명 켜기는 참/거짓이어야 해요."));
    }
    let name = if present("name") { Some(name_of(patch.get("name"))?) } else { None };
    if present("defaultDifficulty") && !DIFFICULTIES.iter().any(|d| is_str(patch.get("defaultDifficulty"), d)) {
        return Err(Error::new(400, "설명 깊이는 EASY, NORMAL, HARD 중 하나예요."));
    }
    if present("domainDifficulties") {
        let valid = patch.get("domainDifficulties").as_object().is_some_and(|o| {
            o.iter().all(|(domain, depth)| DOMAINS.iter().any(|d| domain.eq_str(d)) && DIFFICULTIES.iter().any(|d| is_str(depth, d)))
        });
        if !valid {
            return Err(Error::new(400, "분야별 설명 깊이 설정이 올바르지 않아요."));
        }
    }
    if has("model") {
        selected_model(patch.get("model")).await?;
    }
    let scope = if has("modelScope") { Some(valid_model_scope(patch.get("modelScope")).await?) } else { None };
    store
        .update_state(|state| {
            let item = profile_mut(state, id)?;
            if let Some(name) = name {
                jv::set(item, "name", JsValue::String(name));
            }
            if present("defaultDifficulty") {
                jv::set(item, "defaultDifficulty", patch.get("defaultDifficulty").clone());
            }
            if present("domainDifficulties") {
                jv::set(item, "domainDifficulties", JsValue::Object(jv::spread(patch.get("domainDifficulties"))));
            }
            if has("model") {
                jv::set(item, "model", patch.get("model").clone());
            }
            if let Some(scope) = scope {
                jv::set(item, "modelScope", scope);
            }
            if present("autoExplain") {
                jv::set(item, "autoExplain", patch.get("autoExplain").clone());
            }
            Ok(item.clone())
        })
        .await
}

type Records<'a> = HashMap<String, &'a JsValue>;

fn record_index<'a>(state: &'a JsValue, profile_id: &JsValue) -> Records<'a> {
    state
        .get("records")
        .as_array()
        .into_iter()
        .flatten()
        .filter(|record| jv::strict_eq(record.get("profileId"), profile_id))
        .map(|record| (map_key(record.get("recordId").or(record.get("id"))), record))
        .collect()
}

fn explanation_view(explanation: &JsValue, records: &Records) -> Result<JsValue> {
    let record = records.get(&map_key(explanation.get("recordId"))).filter(|r| r.get("answer").truthy());
    let Some(record) = record else {
        if explanation.get("explanation").as_str().is_none() {
            return Err(Error::internal("학습 설명의 원본 문답 기록을 찾을 수 없어요. 기존 기록은 보존했어요."));
        }
        let mut out = jv::spread(explanation);
        out.set("evidence", explanation.get("evidence").or(&arr(vec![])).clone());
        return Ok(JsValue::Object(out));
    };
    let answer = record.get("answer");
    let mut out = JsObject::new();
    out.set("sessionId", record.get("sessionId").clone());
    out.set("ts", record.get("ts").clone());
    out.set("question", record.get("question").clone());
    out.set("explanation", answer.get("raw").clone());
    out.set("difficulty", answer.get("difficulty").clone());
    out.set("evidence", answer.get("citations").or(&arr(vec![])).clone());
    out.set("auto", record.get("auto").clone());
    out.set("sourceFingerprint", record.get("sourceFingerprint").clone());
    out.spread(explanation);
    Ok(JsValue::Object(out))
}

/// 외부 응답에서만 설명/근거를 펼친다. 문자열과 근거 배열은 원본 문답을 공유한다.
fn learning_view(item: &JsValue, records: &Records) -> Result<JsValue> {
    let Some(list) = item.get("explanations").as_array() else {
        return Err(Error::internal("item.explanations.map is not a function"));
    };
    let views = list.iter().map(|e| explanation_view(e, records)).collect::<Result<Vec<_>>>()?;
    let last_evidence = views.last().map_or(&JsValue::Undefined, |v| v.get("evidence")).clone();
    let evidence = item.get("evidence").or(&last_evidence).or(&arr(vec![])).clone();
    let mut out = jv::spread(item);
    out.set("explanations", arr(views));
    out.set("evidence", evidence);
    Ok(JsValue::Object(out))
}

pub async fn learning_items(store: &Store, profile_id: &JsValue) -> Result<Vec<JsValue>> {
    let state = store.read_state().await?;
    profile_from(&state, profile_id)?;
    let records = record_index(&state, profile_id);
    let mut items: Vec<&JsValue> = state.get("items").as_array().into_iter().flatten().filter(|i| jv::strict_eq(i.get("profileId"), profile_id)).collect();
    // `b.lastSeen.localeCompare(a.lastSeen)` 는 둘 이상일 때 모든 항목에 불린다.
    if items.len() > 1 && items.iter().any(|i| i.get("lastSeen").as_str().is_none()) {
        return Err(Error::internal("b.lastSeen.localeCompare is not a function"));
    }
    let last_seen = |i: &JsValue| string_of(i.get("lastSeen"));
    items.sort_by(|a, b| locale_compare_root(&last_seen(b), &last_seen(a)));
    items.into_iter().map(|item| learning_view(item, &records)).collect()
}

/// 사용자가 직접 남긴 이해 상태와 남은 의문. `unresolved` 가 undefined 면 그대로 둔다.
pub async fn feedback(store: &Store, id: &JsValue, profile_id: &JsValue, status: &JsValue, unresolved: &JsValue) -> Result<JsValue> {
    if !STATUSES.iter().any(|v| is_str(status, v)) {
        return Err(Error::new(400, "학습 상태가 올바르지 않아요."));
    }
    let given = !matches!(unresolved, JsValue::Undefined);
    if given && unresolved.as_str().is_none_or(|text| text.len() > 2000) {
        return Err(Error::new(400, "남은 의문은 2000자 이내로 입력하세요."));
    }
    store
        .update_state(|state| {
            profile_from(state, profile_id)?;
            let at = state
                .get("items")
                .as_array()
                .into_iter()
                .flatten()
                .position(|entry| jv::strict_eq(entry.get("id"), id) && jv::strict_eq(entry.get("profileId"), profile_id))
                .ok_or_else(|| Error::new(404, "이 프로필의 학습 기록을 찾을 수 없어요."))?;
            let ts = now_iso();
            let item = &mut state.get_mut("items").and_then(JsValue::as_array_mut).expect("validated items")[at];
            let revision = object([
                ("ts", s(&ts)),
                ("status", item.get("status").clone()),
                ("unresolved", item.get("unresolved").clone()),
                ("reason", s("explicit-feedback")),
                ("nextStatus", status.clone()),
                ("nextUnresolved", if given { unresolved.clone() } else { item.get("unresolved").clone() }),
            ]);
            let Some(revisions) = item.get_mut("revisions").and_then(JsValue::as_array_mut) else {
                return Err(Error::internal("item.revisions.push is not a function"));
            };
            revisions.push(revision);
            jv::set(item, "status", status.clone());
            if given {
                jv::set(item, "unresolved", unresolved.clone());
            }
            jv::set(item, "feedbackAt", s(&ts));
            let item = item.clone();
            learning_view(&item, &record_index(state, profile_id))
        })
        .await
}

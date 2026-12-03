//! `JsValue` 를 JS 코드처럼 만지는 작은 도우미. 디스크 파일은 모르는 필드를 잃지 않도록 `JsValue` 로 다룬다(계획 §3.5).
use std::time::{SystemTime, UNIX_EPOCH};

use docent_core::js::{JsObject, JsValue, to_iso_string, to_js_string};

pub fn s(text: &str) -> JsValue {
    JsValue::str(text)
}

pub fn object(pairs: impl IntoIterator<Item = (&'static str, JsValue)>) -> JsValue {
    let mut o = JsObject::new();
    for (k, v) in pairs {
        o.set(k, v);
    }
    JsValue::Object(o)
}

/// `v === "text"`.
pub fn is_str(v: &JsValue, text: &str) -> bool {
    v.as_str().is_some_and(|s| s.eq_str(text))
}

/// `a === b`. 객체와 배열은 같은 참조일 때만 참이지만 여기서는 쓰지 않는다(원시값 비교에만 쓴다).
pub fn strict_eq(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Array(_) | JsValue::Object(_), _) | (_, JsValue::Array(_) | JsValue::Object(_)) => false,
        _ => a == b,
    }
}

/// `String(v)` 의 UTF-8 글.
pub fn string_of(v: &JsValue) -> String {
    to_js_string(v).to_utf8_lossy()
}

/// `String(v ?? "")`.
pub fn string_or_empty(v: &JsValue) -> String {
    if v.is_nullish() { String::new() } else { string_of(v) }
}

/// `util.isDeepStrictEqual`. 키 순서는 보지 않고, 숫자는 `Object.is` 처럼 비교한다.
pub fn deep_equal(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Number(x), JsValue::Number(y)) => x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()),
        (JsValue::Array(x), JsValue::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| deep_equal(p, q)),
        (JsValue::Object(x), JsValue::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.iter().any(|(k2, v2)| k == k2 && deep_equal(v, v2)))
        }
        (JsValue::Array(_) | JsValue::Object(_), _) | (_, JsValue::Array(_) | JsValue::Object(_)) => false,
        _ => a == b,
    }
}

/// `new Date().toISOString()`.
pub fn now_iso() -> String {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64);
    to_iso_string(ms).unwrap_or_default()
}

/// 키로 쓰는 값. JS `Map` 키처럼 형식이 다르면 다른 키다(`1` 과 `"1"`).
pub fn map_key(v: &JsValue) -> String {
    match v {
        JsValue::Undefined => "u:".into(),
        JsValue::Null => "z:".into(),
        JsValue::Bool(b) => format!("b:{b}"),
        JsValue::Number(_) => format!("n:{}", string_of(v)),
        JsValue::String(s) => format!("s:{}", s.to_utf8_lossy()),
        JsValue::Array(_) | JsValue::Object(_) => "o:".into(),
    }
}

/// 값을 가진 키만 모은 `{...a}`. 원시값이 아닌 값은 복제한다.
pub fn spread(v: &JsValue) -> JsObject {
    let mut o = JsObject::new();
    o.spread(v);
    o
}

/// 객체의 필드를 `delete obj[key]` 한다. 객체가 아니면 아무 일도 없다.
pub fn delete(v: &mut JsValue, key: &str) {
    if let Some(o) = v.as_object_mut() {
        o.remove(key);
    }
}

/// `obj[key] = value`. 객체가 아니면 아무 일도 없다.
pub fn set(v: &mut JsValue, key: &str, value: JsValue) {
    if let Some(o) = v.as_object_mut() {
        o.set(key, value);
    }
}

/// `obj.key ??= value`.
pub fn set_default(v: &mut JsValue, key: &str, value: JsValue) {
    if let Some(o) = v.as_object_mut()
        && o.get(key).is_none_or(JsValue::is_nullish)
    {
        o.set(key, value);
    }
}

pub fn arr(items: Vec<JsValue>) -> JsValue {
    JsValue::Array(items)
}

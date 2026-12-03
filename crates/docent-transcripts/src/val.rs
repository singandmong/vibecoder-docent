//! 어댑터가 JS 의 느슨한 값 접근(`a.b`, `a?.b`, `x ?? y`, `String(x)`)을 그대로 따라 하는 도우미.
//! 0.x 에서 던지는 `TypeError` 는 `Thrown` 이고, 부른 쪽은 stdout 에 아무것도 쓰지 않고 1 로 끝낸다(node 도 같다).
use std::collections::HashMap;

use docent_core::js::{
    JsObject, JsStr, JsValue, collapse_whitespace, is_js_space, prefix16, to_js_string,
    trim, utf16_len,
};

#[derive(Debug)]
pub struct Thrown(pub String);

impl std::fmt::Display for Thrown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TypeError: {}", self.0)
    }
}
impl std::error::Error for Thrown {}

pub type R<T> = Result<T, Thrown>;

pub fn throw<T>(msg: impl Into<String>) -> R<T> {
    Err(Thrown(msg.into()))
}

pub static UNDEF: JsValue = JsValue::Undefined;

/// `v.key`. null/undefined 에서는 던진다.
pub fn p<'a>(v: &'a JsValue, key: &str) -> R<&'a JsValue> {
    if v.is_nullish() {
        throw(format!("Cannot read properties of {} (reading '{key}')", if matches!(v, JsValue::Null) { "null" } else { "undefined" }))
    } else {
        Ok(v.get(key))
    }
}

/// `String(v)` 를 UTF-8 로.
pub fn ts(v: &JsValue) -> String {
    to_js_string(v).to_utf8_lossy()
}

/// `Array.prototype.join` 의 한 칸: null/undefined 는 빈 글.
pub fn elem_str(v: &JsValue) -> String {
    if v.is_nullish() { String::new() } else { ts(v) }
}

/// `v === "lit"`.
pub fn is_s(v: &JsValue, lit: &str) -> bool {
    matches!(v, JsValue::String(s) if s.eq_str(lit))
}

/// `typeof v === "string"` 일 때 UTF-8 글.
pub fn as_string(v: &JsValue) -> Option<String> {
    v.as_str().map(JsStr::to_utf8_lossy)
}

/// `v.trim()`: 글이 아니면 던진다(숫자 등엔 trim 이 없다).
pub fn trim_of(v: &JsValue) -> R<String> {
    match v {
        JsValue::String(s) => Ok(s.trim().to_utf8_lossy()),
        _ => throw("x.trim is not a function"),
    }
}

/// `trim_of` 를 UTF-16 글 그대로(라이브 사건 글. 짝 없는 서로게이트를 JSON 에 남긴다).
pub fn trim_js(v: &JsValue) -> R<JsStr> {
    match v {
        JsValue::String(s) => Ok(s.trim()),
        _ => throw("x.trim is not a function"),
    }
}

/// `Array.prototype.join` 의 한 칸을 UTF-16 글로: null/undefined 는 빈 글.
pub fn elem_js(v: &JsValue) -> JsStr {
    if v.is_nullish() { JsStr::default() } else { to_js_string(v) }
}

/// `parts.join(sep)` 를 UTF-16 글로.
pub fn join_js(parts: impl IntoIterator<Item = JsStr>, sep: &str) -> JsStr {
    let mut out = JsStr::default();
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            out.push_str(sep);
        }
        out.extend(&part);
    }
    out
}

/// `(v ?? []).filter/entries/map` 처럼 배열만 받는 자리.
pub fn array_or_empty(v: &JsValue) -> R<&[JsValue]> {
    match v {
        JsValue::Array(a) => Ok(a),
        JsValue::Undefined | JsValue::Null => Ok(&[]),
        _ => throw("x.filter is not a function"),
    }
}

/// `for (const b of v ?? [])`. 글은 한 글자씩 돌지만 글자에는 `type` 도 `text` 도 없어 아무 일도 안 한다.
pub fn iter_or_empty(v: &JsValue) -> R<&[JsValue]> {
    match v {
        JsValue::String(_) => Ok(&[]),
        _ => array_or_empty(v).or_else(|_| throw("x is not iterable")),
    }
}

/// `a === b`(객체는 같은 참조여야 하는데 파싱한 값끼리는 그럴 수 없다).
pub fn strict_eq(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Undefined, JsValue::Undefined) | (JsValue::Null, JsValue::Null) => true,
        (JsValue::Bool(x), JsValue::Bool(y)) => x == y,
        (JsValue::Number(x), JsValue::Number(y)) => x == y,
        (JsValue::String(x), JsValue::String(y)) => x == y,
        _ => false,
    }
}

/// `Map`/`Set` 키(SameValueZero). 객체는 서로 같을 수 없어 None.
pub fn key_of(v: &JsValue) -> Option<String> {
    Some(match v {
        JsValue::Undefined => "u".into(),
        JsValue::Null => "n".into(),
        JsValue::Bool(b) => format!("b{b}"),
        JsValue::Number(n) if n.is_nan() => "d-nan".into(),
        JsValue::Number(n) => format!("d{}", n + 0.0),
        JsValue::String(s) => format!("s{}", s.to_utf8_lossy()),
        _ => return None,
    })
}

pub struct KeyMap<V>(HashMap<String, V>);
impl<V> KeyMap<V> {
    pub fn new() -> Self {
        Self(HashMap::new())
    }
    pub fn set(&mut self, k: &JsValue, v: V) {
        if let Some(k) = key_of(k) {
            self.0.insert(k, v);
        }
    }
    pub fn get(&self, k: &JsValue) -> Option<&V> {
        key_of(k).and_then(|k| self.0.get(&k))
    }
}
impl<V> Default for KeyMap<V> {
    fn default() -> Self {
        Self::new()
    }
}

/// `s.replace(/\s+/g, " ")` (앞뒤는 다듬지 않는다).
pub fn squash(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for c in s.chars() {
        if u16::try_from(c as u32).is_ok_and(is_js_space) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            in_space = false;
            out.push(c);
        }
    }
    out
}

/// `s.replace(/\s+/g, " ").trim()`.
pub fn flat(s: &str) -> String {
    collapse_whitespace(s)
}

/// `s.length > max ? s.slice(0, max) + "\n…(잘림)" : s`.
pub fn clip(s: &str, max: usize) -> String {
    if utf16_len(s) > max {
        format!("{}\n…(잘림)", prefix16(s, max))
    } else {
        s.to_string()
    }
}

/// `t.length > max ? t.slice(0, max) + "…" : t`.
pub fn ellipsize(t: &str, max: usize) -> String {
    if utf16_len(t) > max {
        format!("{}…", prefix16(t, max))
    } else {
        t.to_string()
    }
}

/// `Object.values(v).find((x) => typeof x === "string" && accept(x))`. 글은 코드 단위마다 한 값이다. `skip` 키는 뺀다(`{i, ...rest}`).
pub fn find_string_value(v: &JsValue, skip: Option<&str>, accept: impl Fn(&JsStr) -> bool) -> Option<JsStr> {
    let pick = |x: &JsValue| x.as_str().filter(|s| accept(s)).cloned();
    match v {
        JsValue::Object(o) => o
            .iter()
            .filter(|(k, _)| skip.is_none_or(|s| !k.eq_str(s)))
            .find_map(|(_, x)| pick(x)),
        JsValue::Array(a) => a.iter().find_map(pick),
        JsValue::String(s) => s.units().iter().find_map(|&u| {
            let one = JsStr::from_units(vec![u]);
            accept(&one).then_some(one)
        }),
        _ => None,
    }
}

/// `{...obj}` 에서 `skip` 키만 뺀 것(배열이면 인덱스 키 객체).
pub fn rest_without(v: &JsValue, skip: &str) -> JsObject {
    let mut out = JsObject::new();
    match v {
        JsValue::Object(o) => {
            for (k, x) in o.iter() {
                if !k.eq_str(skip) {
                    out.insert(k.clone(), x.clone());
                }
            }
        }
        JsValue::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                out.set(&i.to_string(), x.clone());
            }
        }
        _ => {}
    }
    out
}

fn str_to_number(s: &JsStr) -> f64 {
    let s = trim(&s.to_utf8_lossy()).to_string();
    match s.as_str() {
        "" => 0.0,
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        t if t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E')) => {
            t.parse().unwrap_or(f64::NAN)
        }
        _ => f64::NAN,
    }
}

fn number_of(v: &JsValue) -> f64 {
    match v {
        JsValue::Number(n) => *n,
        JsValue::Bool(b) => f64::from(u8::from(*b)),
        JsValue::Null => 0.0,
        JsValue::String(s) => str_to_number(s),
        _ => f64::NAN, // ponytail: 객체 비교(toPrimitive)는 NaN 으로 둔다. 시각 자리에 객체가 올 일이 없다.
    }
}

/// `a < b` (undefined 면 None).
pub fn js_lt(a: &JsValue, b: &JsValue) -> Option<bool> {
    if let (JsValue::String(x), JsValue::String(y)) = (a, b) {
        return Some(x < y);
    }
    let (x, y) = (number_of(a), number_of(b));
    (!x.is_nan() && !y.is_nan()).then_some(x < y)
}

/// `a <= b`.
pub fn js_le(a: &JsValue, b: &JsValue) -> bool {
    js_lt(b, a) == Some(false)
}

/// 같은 값끼리는 같다고 보고 순서는 지키는 삽입 정렬(JS `sort` 가 안정이다).
pub fn stable_sort_by<T>(items: &mut [T], mut less: impl FnMut(&T, &T) -> bool) {
    for i in 1..items.len() {
        let mut j = i;
        while j > 0 && less(&items[j], &items[j - 1]) {
            items.swap(j, j - 1);
            j -= 1;
        }
    }
}

/// 전사 본문 줄 모음과 `## 역할` 머리 규칙(`section`).
#[derive(Default)]
pub struct Doc {
    pub out: Vec<String>,
    last_role: Option<String>,
}

impl Doc {
    pub fn new(head: Vec<String>) -> Self {
        Self { out: head, last_role: None }
    }
    pub fn section(&mut self, role: &str) {
        if self.last_role.as_deref() != Some(role) {
            self.out.push(String::new());
            self.out.push(format!("## {role}"));
            self.out.push(String::new());
        }
        self.last_role = Some(role.to_string());
    }
    /// `${out.join("\n")}\n`.
    pub fn finish(self) -> String {
        let mut s = self.out.join("\n");
        s.push('\n');
        s
    }
}

pub fn empty_object() -> JsValue {
    JsValue::Object(JsObject::new())
}

#![allow(dead_code)]
//! 골든 하네스 공용. 골든은 명세다: 모르는 종류는 건너뛰지 않고 실패한다.
use std::fs;
use std::path::{Path, PathBuf};

use docent_core::js::{JsValue, parse, stringify};

pub fn golden_dir(area: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden")
        .join(area)
}

/// `dir` 아래의 모든 `.json`(하위 폴더 포함), 경로 순.
pub fn json_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())) {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(json_files(&path));
        } else if path.extension().is_some_and(|x| x == "json") {
            out.push(path);
        } else {
            panic!("골든 폴더에 알 수 없는 파일: {}", path.display());
        }
    }
    out.sort();
    out
}

pub fn load(path: &Path) -> JsValue {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    parse(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

pub fn get<'a>(v: &'a JsValue, key: &str) -> &'a JsValue {
    match v.get(key) {
        JsValue::Undefined => panic!("골든에 `{key}` 가 없어요"),
        found => found,
    }
}

pub fn list<'a>(v: &'a JsValue, key: &str) -> &'a [JsValue] {
    get(v, key)
        .as_array()
        .unwrap_or_else(|| panic!("`{key}` 는 배열이어야 해요"))
        .as_slice()
}

pub fn text(v: &JsValue) -> String {
    v.as_str()
        .unwrap_or_else(|| panic!("문자열이어야 해요: {v:?}"))
        .to_utf8_lossy()
}

pub fn num(v: &JsValue) -> f64 {
    match v {
        JsValue::Number(n) => *n,
        other => panic!("숫자여야 해요: {other:?}"),
    }
}

pub fn n(x: usize) -> JsValue {
    JsValue::Number(x as f64)
}

pub fn s(x: &str) -> JsValue {
    JsValue::str(x)
}

pub fn strings(items: impl IntoIterator<Item = impl AsRef<str>>) -> JsValue {
    JsValue::Array(
        items
            .into_iter()
            .map(|x| JsValue::str(x.as_ref()))
            .collect(),
    )
}

/// 키 순서와 숫자 꼴까지 같은지(JSON.stringify 글로 견준다).
pub fn assert_same(actual: &JsValue, expected: &JsValue, what: &str) {
    let (a, e) = (
        stringify(actual).unwrap_or_default(),
        stringify(expected).unwrap_or_default(),
    );
    assert!(a == e, "{what}\n  실제: {a}\n  기대: {e}");
}

/// 파일 하나의 `expected` 안 같은 자리 항목끼리 견주고 개수도 맞춘다.
pub fn assert_cases(actual: &[JsValue], expected: &[JsValue], what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what}: 사례 수");
    for (a, e) in actual.iter().zip(expected) {
        assert_same(
            a,
            e,
            &format!(
                "{what} / {}",
                a.get("id")
                    .as_str()
                    .map(|i| i.to_utf8_lossy())
                    .unwrap_or_default()
            ),
        );
    }
}

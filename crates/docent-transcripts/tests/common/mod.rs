#![allow(dead_code)]
//! 골든 읽기 도우미(골든 하네스와 노드 대조 시험이 함께 쓴다).
use std::fs;
use std::path::{Path, PathBuf};

use docent_core::js::{JsValue, parse, stringify};

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn golden_root() -> PathBuf {
    repo_root().join("tests/golden/transcripts")
}

pub fn load(path: &Path) -> JsValue {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    parse(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

pub fn text(v: &JsValue) -> String {
    v.as_str().unwrap_or_else(|| panic!("문자열이어야 해요: {v:?}")).to_utf8_lossy()
}

pub fn json(v: &JsValue) -> String {
    stringify(v).unwrap_or_default()
}

/// `toJsonl`: 줄이 글이면 그대로, 아니면 JSON.
pub fn to_jsonl(lines: &JsValue) -> String {
    lines
        .as_array()
        .unwrap_or_else(|| panic!("lines 는 배열이어야 해요"))
        .iter()
        .map(|l| if l.as_str().is_some() { text(l) } else { json(l) })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn only_keys(v: &JsValue, allowed: &[&str], what: &str) {
    for (k, _) in v.as_object().unwrap_or_else(|| panic!("{what}: 객체여야 해요")).iter() {
        let k = k.to_utf8_lossy();
        assert!(allowed.contains(&k.as_str()), "{what}: 모르는 키 `{k}`");
    }
}

pub fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("docent-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn write(path: &Path, content: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// 골든 입력 하나가 쓰는 파일들(상대 경로 → 내용)과 세션 상대 경로. `files`/`sessionRelPath` 가 없으면 None.
pub fn golden_files(input: &JsValue, body: &str) -> Option<(String, Vec<(String, String)>)> {
    let files = input.get("files").as_object().filter(|o| !o.is_empty())?;
    let mut out = vec![(text(input.get("sessionRelPath")), body.to_string())];
    for (rel, content) in files.iter() {
        let c = if content.as_str().is_some() { text(content) } else { to_jsonl(content) };
        out.push((rel.to_utf8_lossy(), c));
    }
    Some((text(input.get("sessionRelPath")), out))
}

pub fn golden_body(input: &JsValue) -> String {
    match input.get("jsonl").as_str() {
        Some(s) => s.to_utf8_lossy(),
        None => to_jsonl(input.get("lines")),
    }
}

/// 호스트 폴더마다 정렬된 (호스트, 골든 파일) 목록. antigravity 와 알 수 없는 폴더는 부르는 쪽이 정한다.
pub fn golden_cases() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut dirs: Vec<_> = fs::read_dir(golden_root()).unwrap().map(|e| e.unwrap().path()).collect();
    dirs.sort();
    for dir in dirs {
        assert!(dir.is_dir(), "골든 폴더에 알 수 없는 파일: {}", dir.display());
        let host = dir.file_name().unwrap().to_str().unwrap().to_string();
        let mut files: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        files.sort();
        for file in files {
            assert!(file.extension().is_some_and(|x| x == "json"), "알 수 없는 파일: {}", file.display());
            out.push((host.clone(), file));
        }
    }
    out
}

pub mod agy;

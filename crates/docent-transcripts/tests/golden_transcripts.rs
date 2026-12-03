//! tests/golden/transcripts/<host>/*.json 하네스. 골든은 명세다: 모르는 종류는 건너뛰지 않고 실패한다.
mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use common::*;
use docent_core::js::JsValue;
use docent_transcripts::{ANTIGRAVITY_DEFERRED, Host};

fn check(file: &Path, host_dir: &str) {
    let doc = load(file);
    let label = file.display().to_string();
    only_keys(&doc, &["name", "host", "input", "expected"], &label);
    assert_eq!(text(doc.get("host")), host_dir, "{label}: 폴더와 host 가 달라요");
    let host = Host::parse(host_dir).unwrap_or_else(|| panic!("{label}: 모르는 호스트 {host_dir}"));
    let (input, expected) = (doc.get("input"), doc.get("expected"));
    only_keys(
        input,
        &["source", "sessionRelPath", "includeMeta", "includeEvents", "lines", "jsonl", "files", "metaOptions"],
        &format!("{label} input"),
    );
    only_keys(expected, &["markdown", "meta", "events"], &format!("{label} expected"));
    let body = golden_body(input);
    let source = text(input.get("source"));
    let head_full = input.get("metaOptions").get("headFull").truthy();
    let files = golden_files(input, &body);
    let has_files = files.is_some();
    let scratch_dir = has_files.then(|| scratch(&format!("golden-{host_dir}-{}", text(doc.get("name")).replace('/', "_"))));
    let session_path = match (&scratch_dir, files) {
        (Some(dir), Some((session_rel, files))) => {
            for (rel, content) in files {
                write(&dir.join(rel), content);
            }
            dir.join(session_rel).to_string_lossy().into_owned()
        }
        _ => source.clone(),
    };

    let raw = host.transcript(&body, &session_path).unwrap_or_else(|e| panic!("{label}: {e}"));
    let markdown = if has_files { raw.replacen(&format!("- 원본: {session_path}\n"), &format!("- 원본: {source}\n"), 1) } else { raw };
    assert_eq!(markdown, text(expected.get("markdown")), "{label}: markdown");

    assert_eq!(matches!(expected.get("meta"), JsValue::Undefined), !input.get("includeMeta").truthy(), "{label}: meta 유무");
    if input.get("includeMeta").truthy() {
        let meta = host.meta(&body, &session_path, head_full).unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(json(&meta), json(expected.get("meta")), "{label}: meta");
    }
    assert_eq!(expected.get("events").is_nullish(), !input.get("includeEvents").truthy(), "{label}: events 유무");
    if input.get("includeEvents").truthy() {
        let events = JsValue::Array(host.events(&body).unwrap_or_else(|e| panic!("{label}: {e}")));
        assert_eq!(json(&events), json(expected.get("events")), "{label}: events");
    }
    if let Some(dir) = scratch_dir {
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn every_transcript_golden_matches() {
    let mut per_host: BTreeMap<String, usize> = BTreeMap::new();
    for (host, file) in golden_cases() {
        if host == "antigravity" {
            continue;
        }
        check(&file, &host);
        *per_host.entry(host).or_default() += 1;
    }
    eprintln!("transcript goldens: {per_host:?}");
    let hosts: Vec<&str> = per_host.keys().map(String::as_str).collect();
    let mut want: Vec<&str> = Host::ALL.iter().map(|h| h.id()).collect();
    want.sort_unstable();
    assert_eq!(hosts, want, "골든이 없는 호스트가 있어요");
}

#[test]
fn antigravity_goldens_wait_for_s3() {
    let dir = golden_root().join("antigravity");
    let n = fs::read_dir(&dir).unwrap().count();
    assert!(n > 0, "antigravity 골든이 사라졌어요");
    assert!(Host::parse("antigravity").is_none(), "antigravity 는 S3 에서 붙는다: {ANTIGRAVITY_DEFERRED}");
    eprintln!("antigravity goldens deferred to S3 ({n} files): {ANTIGRAVITY_DEFERRED}");
}

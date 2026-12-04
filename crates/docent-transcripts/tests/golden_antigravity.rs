//! tests/golden/transcripts/antigravity/*.json 과 tests/golden/antigravity/*.json 하네스.
//! 픽스처 DB 는 `node scripts/golden/antigravity.mjs --materialize` 로 임시 폴더에 만든다.
//! provider.json 중 `auto`(session-place 규칙), `herdr`, `recent`·`repo`·`head`·`closed`(describe 의 장소/최근 줄)는 S4/P2 몫이라 견주지 않는다.
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::agy::{db_path, materialize};
use common::*;
use docent_core::js::JsValue;
use docent_transcripts::antigravity::{Target, digest, list, parse_sid, transcript};

const FIXTURE_HOME: &str = "/fixture-home";

fn goldens(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    assert!(!files.is_empty(), "{} 가 비었어요", dir.display());
    files
}

/// 임시 home 을 `/fixture-home` 으로 바꾼다. Windows 는 그 경로의 `\` 도 `/` 로 맞춘다.
fn rel(s: &str, home: &str) -> String {
    let s = s.replace(home, FIXTURE_HOME);
    if cfg!(windows) && s.starts_with(FIXTURE_HOME) { s.replace('\\', "/") } else { s }
}

/// `- 작업 폴더:` 머리 줄의 임시 home 만 `/fixture-home` 으로 바꾼다(본문 역슬래시는 건드리지 않는다).
fn normalize(md: &str, home: &Path) -> String {
    let home = home.to_str().unwrap();
    let mut done = false;
    md.split('\n')
        .map(|l| match l.strip_prefix("- 작업 폴더: ") {
            Some(cwd) if !done => {
                done = true;
                format!("- 작업 폴더: {}", rel(cwd, home))
            }
            _ => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn run(home: &Path, source: &str, id: &str) -> Result<String, u16> {
    let db = db_path(home, source, id);
    let target = Target::detect(db.to_str().unwrap()).expect("대화 DB 경로");
    transcript(&target).map_err(|e| e.status)
}

#[test]
fn transcript_goldens_match() {
    for file in goldens(&golden_root().join("antigravity")) {
        let doc = load(&file);
        let label = file.display().to_string();
        let input = doc.get("input");
        let home = scratch(&format!("agy-tr-{}", file.file_stem().unwrap().to_string_lossy()));
        materialize(&file, &home);
        let (summary, id) = (input.get("summary"), text(input.get("summary").get("id")));
        let md = run(&home, &text(summary.get("source")), &id).unwrap_or_else(|s| panic!("{label}: {s}"));
        assert_eq!(normalize(&md, &home), text(doc.get("expected").get("markdown")), "{label}");
        let _ = fs::remove_dir_all(&home);
    }
}

#[test]
fn protobuf_decode_goldens_match() {
    let file = repo_root().join("tests/golden/antigravity/protobuf-decode.json");
    let doc = load(&file);
    let home = scratch("agy-proto");
    materialize(&file, &home);
    let (cases, want) = (doc.get("input").get("cases").as_array().unwrap(), doc.get("expected").get("cases").as_array().unwrap());
    assert_eq!(cases.len(), want.len());
    for (c, w) in cases.iter().zip(want) {
        let (case_id, id) = (text(c.get("id")), text(c.get("conversationId")));
        assert_eq!(case_id, text(w.get("id")));
        let dir = home.join(&case_id);
        let md = run(&dir, "cli", &id).unwrap_or_else(|s| panic!("{case_id}: {s}"));
        assert_eq!(normalize(&md, &dir), text(w.get("markdown")), "{case_id}");
    }
    let _ = fs::remove_dir_all(&home);
}

fn obj(pairs: Vec<(&str, JsValue)>) -> JsValue {
    JsValue::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn pick(entry: &JsValue, keys: &[&str]) -> JsValue {
    obj(keys.iter().filter(|k| !matches!(entry.get(k), JsValue::Undefined)).map(|k| (*k, entry.get(k).clone())).collect())
}

#[test]
fn provider_golden_matches() {
    let file = repo_root().join("tests/golden/antigravity/provider.json");
    let doc = load(&file);
    let (input, expected) = (doc.get("input"), doc.get("expected"));
    let home = scratch("agy-provider");
    materialize(&file, &home);

    for sid in input.get("transcriptIds").as_array().unwrap() {
        let sid = text(sid);
        let t = Target::detect(db_path(&home, &sid[12..15], &sid[16..]).to_str().unwrap()).unwrap();
        assert_eq!(t.sid(), sid);
        let md = transcript(&t).unwrap_or_else(|e| panic!("{sid}: {e}"));
        assert_eq!(normalize(&md, &home), text(expected.get("transcripts").get(&sid)), "{sid}");
    }

    let missing = text(input.get("missingTranscriptId"));
    let t = Target::detect(db_path(&home, &missing[12..15], &missing[16..]).to_str().unwrap()).unwrap();
    let err = transcript(&t).unwrap_err();
    let want = expected.get("missingTranscriptError");
    assert_eq!((err.status.to_string(), err.message), (json(want.get("status")), text(want.get("message"))));

    for bad in input.get("invalidIds").as_array().unwrap() {
        let bad = text(bad);
        let status = parse_sid(&bad).err().map(|e| JsValue::Number(f64::from(e.status))).unwrap_or(JsValue::Null);
        assert_eq!(json(&status), json(expected.get("invalidIdStatuses").get(&bad)), "{bad}");
    }

    let herdr: Vec<String> = input.get("herdr").as_object().map(|o| o.iter().map(|(k, _)| k.to_utf8_lossy()).collect()).unwrap_or_default();
    let mut listed = list(&home, |uuid| herdr.iter().any(|h| h == uuid));
    listed.sort_by(|a, b| a.id.cmp(&b.id));
    let (want_list, want_described) = (expected.get("list").as_array().unwrap(), expected.get("described").as_array().unwrap());
    assert_eq!(listed.len(), want_list.len(), "목록 길이");
    let home_s = home.to_str().unwrap();
    let rel = |s: &str| rel(s, home_s);
    for ((l, w), d) in listed.iter().zip(want_list).zip(want_described) {
        let mut pairs = vec![
            ("id", JsValue::str(&l.id)),
            ("provider", JsValue::str("antigravity")),
            ("title", JsValue::str(&l.title)),
            ("project", JsValue::str(&l.project)),
            ("cwd", l.cwd.as_deref().map_or(JsValue::Null, |c| JsValue::str(&rel(c)))),
            ("started", JsValue::Null),
            ("updated", JsValue::str(&l.updated)),
        ];
        if let Some(b) = l.bytes {
            pairs.push(("bytes", JsValue::Number(b as f64)));
        }
        pairs.extend([("first", JsValue::Null), ("host", JsValue::Null), ("home", JsValue::str(FIXTURE_HOME))]);
        if let Some(o) = l.open {
            pairs.push(("open", JsValue::Bool(o)));
        }
        let ours = obj(pairs);
        let keys = ["id", "provider", "title", "project", "cwd", "started", "updated", "bytes", "first", "host", "home", "open"];
        assert_eq!(json(&ours), json(&pick(w, &keys)), "list {}", l.id);
        assert_eq!(l.worker, w.get("auto").as_str().is_some_and(|a| a.eq_str("worker")), "worker {}", l.id);

        let uuid = &l.id[16..];
        let db = db_path(&home, &l.id[12..15], uuid);
        let (started, first) = if db.is_file() { digest(&db) } else { (None, None) };
        let or_null = |o: &Option<String>| o.as_deref().map_or(JsValue::Null, JsValue::str);
        assert_eq!(json(&or_null(&started)), json(d.get("started")), "started {}", l.id);
        assert_eq!(json(&or_null(&first)), json(d.get("first")), "first {}", l.id);
    }
    let _ = fs::remove_dir_all(&home);
}

//! Antigravity 시험 도우미: 골든 픽스처 DB 를 node 로 만들고, 합성 DB 와 protobuf 를 Rust 로 만든다.
use std::path::{Path, PathBuf};
use std::process::Command;

use rusqlite::Connection;

pub fn node() -> String {
    std::env::var("DOCENT_NODE").unwrap_or_else(|_| "node".into())
}

/// `node scripts/golden/antigravity.mjs --materialize <dir> <golden>`: 시험이 쓰는 임시 폴더에만 만든다(저장소엔 아무것도 남기지 않는다).
pub fn materialize(golden: &Path, dir: &Path) {
    let script = super::repo_root().join("scripts/golden/antigravity.mjs");
    let out = Command::new(node()).arg(&script).arg("--materialize").arg(dir).arg(golden).output().unwrap_or_else(|e| panic!("node 를 못 불러요(픽스처 DB 를 만들려면 필요해요): {e}"));
    assert!(out.status.success(), "materialize {}: {}", golden.display(), String::from_utf8_lossy(&out.stderr));
}

pub fn db_path(home: &Path, source: &str, id: &str) -> PathBuf {
    let dir = if source == "ide" { ".gemini/antigravity" } else { ".gemini/antigravity-cli" };
    home.join(dir).join("conversations").join(format!("{id}.db"))
}

// ───────── protobuf 인코더(scripts/golden/antigravity.mjs 와 같은 방식) ─────────

pub fn varint(mut n: u64) -> Vec<u8> {
    let mut out = vec![];
    loop {
        let byte = (n % 128) as u8;
        n /= 128;
        if n > 0 {
            out.push(byte | 0x80);
        } else {
            out.push(byte);
            return out;
        }
    }
}

pub fn ld(field: u64, buf: &[u8]) -> Vec<u8> {
    [varint(field * 8 + 2), varint(buf.len() as u64), buf.to_vec()].concat()
}

pub fn st(field: u64, s: &str) -> Vec<u8> {
    ld(field, s.as_bytes())
}

pub fn vi(field: u64, n: u64) -> Vec<u8> {
    [varint(field * 8), varint(n)].concat()
}

pub fn when(secs: u64, nanos: u64) -> Vec<u8> {
    ld(5, &ld(1, &[vi(1, secs), vi(2, nanos)].concat()))
}

// ───────── 합성 DB ─────────

pub struct Summary<'a> {
    pub source: &'a str,
    pub id: &'a str,
    pub title: &'a str,
    pub preview: &'a str,
    /// DB 에 그대로 넣는 글(JSON 배열 글자).
    pub uris: &'a str,
    pub time: &'a str,
}

pub struct Conv<'a> {
    pub source: &'a str,
    pub id: &'a str,
    /// `(idx, step_type, payload)`. payload None 은 NULL.
    pub steps: Vec<(i64, i64, Option<Vec<u8>>)>,
}

pub fn make_home(home: &Path, summaries: &[Summary], convs: &[Conv]) {
    for (source, dir) in [("ide", ".gemini/antigravity"), ("cli", ".gemini/antigravity-cli")] {
        let root = home.join(dir);
        std::fs::create_dir_all(root.join("conversations")).unwrap();
        let db = Connection::open(root.join("conversation_summaries.db")).unwrap();
        db.execute_batch("CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT, preview TEXT, step_count INT, last_modified_time TEXT, workspace_uris TEXT, status TEXT, nesting_depth INT, parent_conversation_id TEXT, not_fully_idle INT, killed INT, last_user_input_time TEXT)").unwrap();
        for s in summaries.iter().filter(|s| s.source == source) {
            db.execute("INSERT INTO conversation_summaries VALUES (?1,?2,?3,1,?4,?5,'CASCADE_RUN_STATUS_IDLE',0,'',0,0,?4)", (s.id, s.title, s.preview, s.time, s.uris)).unwrap();
        }
    }
    make_conv_only(home, convs);
}

/// 요약 DB 는 두고 대화 DB 만 만든다.
pub fn make_conv_only(home: &Path, convs: &[Conv]) {
    for c in convs {
        let db = Connection::open(db_path(home, c.source, c.id)).unwrap();
        db.execute_batch("CREATE TABLE steps (idx INT, step_type INT, status INT, step_payload BLOB)").unwrap();
        for (idx, ty, payload) in &c.steps {
            db.execute("INSERT INTO steps VALUES (?1,?2,3,?3)", (idx, ty, payload)).unwrap();
        }
    }
}

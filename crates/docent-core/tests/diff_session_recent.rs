//! `app/session-recent.mjs`(골든 없음)의 `firstSentence`, `recentLine` 을 node 로 돌린 결과와 합성 입력에서 견준다.
//! 켜는 법: `DOCENT_DIFF_NODE=1 cargo test -p docent-core --test diff_session_recent -- --nocapture` (node 는 `NODE` 로 바꿀 수 있다).
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use docent_core::js::{JsValue, parse, quote};
use docent_core::session_recent::{first_sentence, recent_line};

const REF_JS: &str = r#"
import { readFileSync } from "node:fs";
import { firstSentence, recentLine } from "APP";
const input = JSON.parse(readFileSync(0, "utf8"));
console.log(JSON.stringify({ first: input.texts.map(firstSentence), recent: input.events.map(recentLine) }));
"#;

const PIECES: &[&str] = &[
    "", "  ", "```", "~~~", "```js", "| a | b |", "---", "* * *", "===", "<div>", "<!-- x -->", "# 제목입니다", "### 작은 제목",
    "> 인용 문장이에요. 다음 줄", "- 항목 하나", "* 별 항목", "+ 더하기 항목", "1. 첫째 일", "2) 둘째 이.", "**굵게** 시작해요.",
    "__밑줄__ 글", "[링크](http://example.com/a) 뒤에 글", "`코드` 와 글", "문장입니다. 다음 문장.", "Hello world! Next one?",
    "끝났어요。그다음", "v1.2.3 버전", "3.14 는 파이", "물음표? 아니요", "a.b.c", "  앞뒤 공백  ", "\u{3000}전각 공백\u{3000}",
    "탭\t섞인\t글.", "이모지 😀 문장. 다음", "한 문장만", "x", "...", "!!!", "end.\u{a0}nbsp 뒤", "줄끝.", "# ", "- ", "1.", "> ",
];

struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n
    }
}

fn text(rng: &mut Lcg) -> String {
    let count = 1 + rng.next(6);
    let mut parts: Vec<String> = (0..count).map(|_| PIECES[rng.next(PIECES.len())].to_string()).collect();
    if rng.next(12) == 0 {
        parts.push("가".repeat(150 + rng.next(60)));
    }
    if rng.next(12) == 0 {
        parts.push(format!("{}.", "나".repeat(158 + rng.next(4))));
    }
    parts.join("\n")
}

#[test]
fn first_sentence_and_recent_line_match_node() {
    if std::env::var("DOCENT_DIFF_NODE").as_deref() != Ok("1") {
        eprintln!("DOCENT_DIFF_NODE=1 이 아니라서 건너뛰어요");
        return;
    }
    let mut rng = Lcg(0x5eed);
    let texts: Vec<String> = (0..800).map(|_| text(&mut rng)).collect();
    let kinds = ["assistant", "user", "tool", "question"];
    let events: Vec<Vec<(String, String)>> = (0..400)
        .map(|_| (0..1 + rng.next(5)).map(|_| (kinds[rng.next(4)].to_string(), text(&mut rng))).collect())
        .collect();

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let app = root.join("app/session-recent.mjs");
    let dir = std::env::temp_dir().join(format!("docent-diff-recent-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("ref.mjs");
    std::fs::write(&script, REF_JS.replace("APP", &format!("file://{}", app.canonicalize().unwrap().display()))).unwrap();

    let texts_json = texts.iter().map(|t| quote(t)).collect::<Vec<_>>().join(",");
    let events_json = events
        .iter()
        .map(|list| {
            let items = list.iter().map(|(k, t)| format!("{{\"kind\":{},\"text\":{}}}", quote(k), quote(t)));
            format!("[{}]", items.collect::<Vec<_>>().join(","))
        })
        .collect::<Vec<_>>()
        .join(",");
    let mut child = Command::new(std::env::var("NODE").unwrap_or_else(|_| "node".into()))
        .arg(&script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{{\"texts\":[{texts_json}],\"events\":[{events_json}]}}").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    std::fs::remove_dir_all(&dir).ok();
    assert!(out.status.success(), "node 기준 실행 실패");
    let reference = parse(String::from_utf8(out.stdout).unwrap().trim()).unwrap();

    let strings = |key: &str| -> Vec<String> {
        reference.get(key).as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_utf8_lossy()).collect()
    };
    let mut mismatches = 0;
    for (input, want) in texts.iter().zip(strings("first")) {
        let got = first_sentence(input);
        if got != want {
            mismatches += 1;
            eprintln!("firstSentence {input:?}\n  실제: {got:?}\n  기대: {want:?}");
        }
    }
    for (list, want) in events.iter().zip(strings("recent")) {
        let evs: Vec<JsValue> = list
            .iter()
            .map(|(k, t)| JsValue::object([("kind", JsValue::str(k)), ("text", JsValue::str(t))]))
            .collect();
        let got = recent_line(&evs);
        if got != want {
            mismatches += 1;
            eprintln!("recentLine {list:?}\n  실제: {got:?}\n  기대: {want:?}");
        }
    }
    eprintln!("session-recent diff: {} first, {} recent, mismatches {mismatches}", texts.len(), events.len());
    assert_eq!(mismatches, 0);
}

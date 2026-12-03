//! Antigravity 전사: 0.x(`app/antigravity.mjs` 의 `antigravityProvider.transcript`, parity-diff 가 쓰는 기준)와 `docent __transcript antigravity` 의 stdout 을 sha256 으로 견준다.
//! 켜는 법: `DOCENT_DIFF_NODE=1 cargo test -p docent-transcripts --test diff_antigravity -- --nocapture` (`docent` 는 먼저 `cargo build -p docent`, 다른 위치는 `DOCENT_BIN`).
//! 골든 픽스처 DB 와 이 파일이 만드는 작은 합성 DB 만 쓴다. `DOCENT_SYNTH_HOME=<폴더>` 를 주면 합성 home 들을 거기에 남겨 parity-diff 에 넘길 수 있다.
mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use common::agy::*;
use common::*;
use docent_core::evidence::source_hash;
use docent_core::js::quote;
use rusqlite::Connection;

struct Job {
    name: String,
    home: PathBuf,
    source: String,
    id: String,
}

fn docent_bin() -> PathBuf {
    if let Ok(p) = std::env::var("DOCENT_BIN") {
        return PathBuf::from(p);
    }
    std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("docent")
}

const REF_JS: &str = r#"
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { antigravityProvider } from "APP";
const providers = new Map();
for (const [home, sid] of JSON.parse(readFileSync(0, "utf8"))) {
	if (!providers.has(home)) providers.set(home, antigravityProvider({ home, placeOf: async () => null }));
	try {
		console.log("ok " + createHash("sha256").update(await providers.get(home).transcript(sid)).digest("hex"));
	} catch {
		console.log("err");
	}
}
"#;

/// node 기준: 작업마다 `ok <sha256>` 또는 `err`.
fn reference(work: &Path, jobs: &[Job]) -> Vec<String> {
    let app = repo_root().join("app/antigravity.mjs");
    let script = work.join("ref.mjs");
    fs::write(&script, REF_JS.replace("APP", &format!("file://{}", app.display()))).unwrap();
    let list = jobs
        .iter()
        .map(|j| format!("[{},{}]", quote(j.home.to_str().unwrap()), quote(&format!("antigravity:{}/{}", j.source, j.id))))
        .collect::<Vec<_>>()
        .join(",");
    let mut child = Command::new(node()).arg(&script).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(format!("[{list}]").as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "node 기준 실행 실패");
    String::from_utf8(out.stdout).unwrap().lines().map(String::from).collect()
}

fn candidate(bin: &Path, j: &Job) -> String {
    let out = Command::new(bin).args(["__transcript", "antigravity"]).arg(db_path(&j.home, &j.source, &j.id)).output().unwrap();
    if out.status.success() {
        format!("ok {}", source_hash(&String::from_utf8_lossy(&out.stdout)))
    } else {
        assert_eq!(out.status.code(), Some(2), "{}: 지원하지 않는 입력은 2", j.name);
        assert!(out.stdout.is_empty(), "{}: 실패 때 stdout 은 비어야 해요", j.name);
        "err".into()
    }
}

/// home 아래 `.gemini/antigravity[-cli]/conversations/*.db` 마다 한 작업.
fn jobs_of(prefix: &str, home: &Path, out: &mut Vec<Job>) {
    for (source, dir) in [("ide", ".gemini/antigravity"), ("cli", ".gemini/antigravity-cli")] {
        let Ok(rd) = fs::read_dir(home.join(dir).join("conversations")) else { continue };
        let mut ids: Vec<String> = rd.map(|e| e.unwrap().file_name().to_string_lossy().trim_end_matches(".db").to_string()).collect();
        ids.sort();
        for id in ids {
            out.push(Job { name: format!("{prefix}/{source}/{id}"), home: home.to_path_buf(), source: source.into(), id });
        }
    }
}

// ───────── 합성 대화 ─────────

fn user(text: &str, t: u64) -> Vec<u8> {
    [ld(19, &st(2, text)), when(t, 0)].concat()
}

fn agent(answer: &str, fixed: &str, calls: &[(&str, &str, &str)], t: u64) -> Vec<u8> {
    let mut parts = vec![];
    if !answer.is_empty() {
        parts.push(st(1, answer));
    }
    for (id, name, args) in calls {
        let mut c = vec![];
        if !id.is_empty() {
            c.push(st(1, id));
        }
        c.extend([st(2, name), st(3, args)]);
        parts.push(ld(7, &c.concat()));
    }
    if !fixed.is_empty() {
        parts.push(st(8, fixed));
    }
    [ld(20, &parts.concat()), when(t, 0)].concat()
}

fn result(body: &str, t: u64) -> Vec<u8> {
    [ld(140, &[ld(1, &[st(1, "cmd"), st(2, "ls")].concat()), ld(2, &st(1, body))].concat()), when(t, 0)].concat()
}

const T: u64 = 1_772_323_200;

fn mixed() -> Vec<(i64, i64, Option<Vec<u8>>)> {
    let ask = r#"{"questions":[{"question":"무엇을 할까요?","options":[{"label":"가","description":"설명"},{"label":"나"}]}]}"#;
    vec![
        (0, 101, Some(vec![1, 2, 3])),
        (1, 14, Some(user("저장소를 봐 줘\n둘째 줄  \n", T))),
        (2, 15, Some(agent("초안", "정리된 답. 둘째 문장.", &[], T + 1))),
        (3, 15, Some(agent("", "", &[("c1", "run_command", r#"{"cmd":"ls -la"}"#), ("", "ask_question", ask), ("c<3>", "x", "not-json")], T + 2))),
        (4, 132, Some(result("a\nCreated At: x\nb\n  ", T + 3))),
        (5, 132, Some(result("Created At: only", T + 4))),
        (6, 15, Some(vec![0xff, 0xff, 0xff])),
        (7, 15, None),
        (8, 14, Some(user("   ", T + 5))),
        (9, 15, Some(agent("마지막 답입니다.", "", &[], T + 6))),
    ]
}

fn args_cases() -> Vec<(i64, i64, Option<Vec<u8>>)> {
    let long = format!("{}😀tail", "z".repeat(99));
    let args = [
        r#""😀abc""#.to_string(),
        r#"{"1":"x","a":"y","0":"z"}"#.into(),
        r#"[1,"s","t"]"#.into(),
        "null".into(),
        "5".into(),
        "true".into(),
        r#"{"a":{"b":"x"},"c":"y"}"#.into(),
        r#"{"a":"\ud83d"}"#.into(),
        r#"{"a":"  multi\n line\t x "}"#.into(),
        format!(r#"{{"a":"{long}"}}"#),
        r#"{"n":1,"s":"<b>&"}"#.into(),
        "".into(),
        r#"{"a":"\u0000"}"#.into(),
    ];
    args.iter().enumerate().map(|(i, a)| (i as i64, 15, Some(agent("", "", &[(&format!("id{i}"), "tool", a)], T + i as u64)))).collect()
}

fn long_steps() -> Vec<(i64, i64, Option<Vec<u8>>)> {
    let u = format!("{}😀tail", "a".repeat(3999));
    let line = |i: usize| format!("줄 {i} {}", "😀x".repeat(20));
    let r = (0..12).map(line).collect::<Vec<_>>().join("\n");
    vec![
        (0, 14, Some(user(&u, T))),
        (1, 15, Some(agent(&"긴".repeat(5000), "", &[], T + 1))),
        (2, 132, Some(result(&r, T + 2))),
        (3, 132, Some(result(&format!("{}😀", "r".repeat(299)), T + 3))),
        (4, 132, Some(result(&format!("{}😀z", "r".repeat(299)), T + 4))),
    ]
}

fn wire() -> Vec<(i64, i64, Option<Vec<u8>>)> {
    let fixed = [vec![0xd1, 0x05, 1, 2, 3, 4, 5, 6, 7, 8], vec![0xdd, 0x05, 9, 10, 11, 12]].concat();
    let big = [vec![0x08], vec![0xff; 9], vec![0x01]].concat(); // 10 바이트 varint(2^63 넘음)
    let too_long = [vec![0x08], vec![0xff; 10]].concat();
    let secs_big = [ld(19, &st(2, "먼 미래")), ld(5, &ld(1, &vi(1, 300_000_000_000)))].concat();
    let secs_out = [ld(19, &st(2, "범위 밖")), ld(5, &ld(1, &vi(1, 9_000_000_000_000)))].concat();
    let nanos_huge = [ld(19, &st(2, "나노")), ld(5, &ld(1, &[vi(1, T), vi(2, 4_000_000_000)].concat()))].concat();
    let secs_bytes = [ld(19, &st(2, "초가 글")), ld(5, &ld(1, &st(1, "x")))].concat();
    let bad_utf8 = ld(19, &ld(2, &[0xff, 0xfe, b'a', 0xe2, 0x82]));
    let user_varint = vi(19, 7);
    let result_bad_arg = [ld(140, &[ld(1, &[0x03]), ld(2, &st(1, "본문"))].concat()), when(T, 0)].concat();
    let result_fixed = [ld(140, &[ld(1, &[0xd1, 0x05, 1, 2, 3, 4, 5, 6, 7, 8]), ld(2, &st(1, "고정"))].concat())].concat();
    let agent_thought = ld(20, &[st(1, "생각 아님"), st(3, "생각")].concat());
    let agent_blank = ld(20, &st(8, "  \n "));
    let agent_fixed_first = ld(20, &[st(1, "초안"), st(8, "")].concat());
    let call_bad = ld(20, &ld(7, &[0x03]));
    vec![
        (0, 14, Some([fixed.clone(), ld(19, &st(2, "고정 폭 필드 뒤")), when(T, 999_999_999)].concat())),
        (1, 14, Some([big.clone(), ld(19, &st(2, "큰 varint"))].concat())),
        (2, 14, Some(too_long)),
        (3, 14, Some(secs_big)),
        (4, 14, Some(secs_out)),
        (5, 14, Some(nanos_huge)),
        (6, 14, Some(secs_bytes)),
        (7, 14, Some(bad_utf8)),
        (8, 14, Some(user_varint)),
        (9, 132, Some(result_bad_arg)),
        (10, 132, Some(result_fixed)),
        (11, 15, Some(agent_thought)),
        (12, 15, Some(agent_blank)),
        (13, 15, Some(agent_fixed_first)),
        (14, 15, Some(call_bad)),
        (14, 14, Some(user("같은 idx", T + 1))),
        (-3, 14, Some(user("음수 idx", T + 2))),
        (15, 14, Some(vec![0x08, 0x80, 0x80, 0x80])),
        (16, 14, Some(vec![0x9a, 0x01, 0x0a, b'a', b'b'])),
        (17, 14, Some(vec![0x00])),
        (18, 14, Some(vec![0x0b])),
        (19, 133, Some(user("다른 종류", T))),
    ]
}

fn summary_cases() -> Vec<(String, String, String, String)> {
    // (id 꼬리, uris, title, preview)
    let c = |tail: &str, uris: &str, title: &str, preview: &str| (tail.to_string(), uris.to_string(), title.to_string(), preview.to_string());
    vec![
        c("uri-space", r#"["file:///tmp/a%20b","http://x"]"#, "  제목   하나 \n둘째", ""),
        c("uri-host", r#"["file://host/x"]"#, "", "\n 미리 보기 \n둘째"),
        c("uri-dots", r#"["file:///a/../b/./c"]"#, "", ""),
        c("uri-slash", r#"["file:///a%2Fb"]"#, "t", ""),
        c("uri-localhost", r#"["file://localhost/x/y/"]"#, "t", ""),
        c("uri-badpct", r#"["file:///%E2%9C%93%zz"]"#, "t", ""),
        c("uri-hangul", r#"["file:///한글/경로"]"#, "t", ""),
        c("uri-empty", "[]", "t", ""),
        c("uri-nojson", "not json", "t", ""),
        c("uri-mixed", r#"[1,"file:///z",null]"#, "t", ""),
        c("uri-query", r#"["file:///a?b#c"]"#, "t", ""),
        c("uri-back", r#"["file:///a\\b"]"#, "t", ""),
        c("uri-string", r#""file:///s""#, "t", ""),
        c("uri-root", r#"["file:///"]"#, "t", ""),
        c("uri-ws", "[\"file:///a\\tb\\n/c\"]", "t", ""),
        c("title-long", "[]", &"가".repeat(90), ""),
        c("title-emoji", "[]", &format!("{}😀tail", "e".repeat(78)), ""),
        c("title-tags", "[]", "<제목> & \"따옴표\"", ""),
        c("title-blank", "[]", " \n\t ", "  \n"),
    ]
}

fn build_home(home: &Path) {
    let mut convs = vec![];
    let mut sums: Vec<(String, String, String, String, String)> = vec![]; // (source, id, uris, title, preview)
    let mut add = |source: &str, id: &str, steps: Vec<(i64, i64, Option<Vec<u8>>)>, uris: &str, title: &str, preview: &str| {
        convs.push((source.to_string(), id.to_string(), steps));
        sums.push((source.into(), id.into(), uris.into(), title.into(), preview.into()));
    };
    let work = r#"["file:///work/proj"]"#;
    add("cli", "mixed-conversation-1", mixed(), work, "혼합 대화", "");
    add("ide", "mixed-conversation-2", mixed(), work, "IDE 혼합", "");
    add("cli", "args-conversation-01", args_cases(), work, "인자", "");
    add("cli", "long-conversation-001", long_steps(), work, "긴 대화", "");
    add("cli", "wire-conversation-0001", wire(), work, "와이어", "");
    add("cli", "no-steps-conversation1", vec![], work, "빈 대화", "");
    for (tail, uris, title, preview) in summary_cases() {
        add("cli", &format!("sum-{tail}-conv"), vec![(0, 14, Some(user("안녕", T))), (1, 15, Some(agent("네.", "", &[], T + 1)))], &uris, &title, &preview);
    }
    // 요약 행이 없는 대화, 같은 id 의 요약 행이 둘.
    add("cli", "dup-summary-conversation", vec![(0, 14, Some(user("중복", T)))], r#"["file:///first"]"#, "첫째", "");
    convs.push(("cli".into(), "no-summary-conversation".into(), vec![(0, 14, Some(user("요약 없음", T)))]));
    sums.push(("cli".into(), "dup-summary-conversation".into(), r#"["file:///second"]"#.into(), "둘째".into(), "".into()));
    let summaries: Vec<Summary> = sums.iter().map(|(s, id, uris, title, preview)| Summary { source: s, id, title, preview, uris, time: "2026-03-01 01:02:03.123456+00:00" }).collect();
    let convs: Vec<Conv> = convs.iter().map(|(s, id, steps)| Conv { source: s, id, steps: steps.clone() }).collect();
    make_home(home, &summaries, &convs);
    // 틀린 UTF-8 TEXT 셀: 요약 preview(앞뒤로 정상 행이 있다), 본문 step_payload(0xff).
    let bad = Connection::open(home.join(".gemini/antigravity-cli/conversation_summaries.db")).unwrap();
    bad.execute_batch("INSERT INTO conversation_summaries VALUES ('badtext-summary-conv','','',1,'2026-03-01 01:02:03+00:00','[\"file:///bad\"]','',0,'',0,0,''); UPDATE conversation_summaries SET preview = CAST(X'ed959ceab8' AS TEXT) WHERE conversation_id = 'badtext-summary-conv'").unwrap();
    drop(bad);
    let good = |text: &str| user(text, T);
    let text_steps = vec![(0, 14, Some(good("정상 앞"))), (1, 14, Some(ld(19, &ld(2, &[b'a', 0xff, b'b'])))), (2, 14, Some(good("정상 뒤")))];
    let conv: Vec<Conv> = vec![Conv { source: "cli", id: "badtext-payload-conv", steps: text_steps }];
    make_conv_only(home, &conv);
    let db = Connection::open(db_path(home, "cli", "badtext-payload-conv")).unwrap();
    db.execute_batch("UPDATE steps SET step_payload = CAST(step_payload AS TEXT) WHERE idx = 1").unwrap();
    drop(db);
    // 본문 DB 가 빈 파일이면 steps 표가 없어 둘 다 실패해야 한다.
    fs::write(db_path(home, "cli", "empty-file-conversation"), b"").unwrap();
}

#[test]
fn docent_antigravity_matches_node() {
    if std::env::var("DOCENT_DIFF_NODE").is_err() {
        eprintln!("DOCENT_DIFF_NODE 이 없어서 건너뛰어요(node 가 필요한 시험)");
        return;
    }
    let bin = docent_bin();
    assert!(bin.exists(), "{} 가 없어요. 먼저 `cargo build -p docent`", bin.display());
    let work = scratch("diff-agy");
    let mut jobs = vec![];
    let goldens = [repo_root().join("tests/golden/antigravity"), golden_root().join("antigravity")];
    for (i, file) in goldens.iter().flat_map(|d| goldens_in(d)).enumerate() {
        let home = work.join(format!("g{i}"));
        materialize(&file, &home);
        let name = format!("golden/{}", file.file_stem().unwrap().to_string_lossy());
        // protobuf-decode 는 사례 폴더마다 home 이다.
        let homes: Vec<PathBuf> = if home.join(".gemini").exists() { vec![home.clone()] } else { fs::read_dir(&home).unwrap().map(|e| e.unwrap().path()).collect() };
        for h in homes {
            jobs_of(&format!("{name}/{}", h.file_name().unwrap().to_string_lossy()), &h, &mut jobs);
        }
    }
    let synth = std::env::var("DOCENT_SYNTH_HOME").map(PathBuf::from).unwrap_or_else(|_| work.join("synth"));
    build_home(&synth);
    jobs_of("synthetic", &synth, &mut jobs);

    let want = reference(&work, &jobs);
    assert_eq!(want.len(), jobs.len());
    let (mut matched, mut both_failed, mut bad) = (0, 0, vec![]);
    for (j, w) in jobs.iter().zip(&want) {
        let got = candidate(&bin, j);
        if &got == w {
            if w == "err" { both_failed += 1 } else { matched += 1 }
        } else {
            bad.push(format!("{}: node={w} docent={got}", j.name));
        }
    }
    eprintln!("differential antigravity: {} 건, 일치 {matched}, 둘 다 실패 {both_failed}, 불일치 {}", jobs.len(), bad.len());
    if std::env::var("DOCENT_SYNTH_HOME").is_err() {
        let _ = fs::remove_dir_all(&work);
    }
    assert!(bad.is_empty(), "불일치:\n{}", bad.join("\n"));
    assert!(matched > 30, "일치 건수가 너무 적어요");
}

fn goldens_in(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    files
}

//! 0.x(node scripts/transcript-<host>.mjs)와 `docent __transcript` 의 stdout 을 sha256 으로 견준다.
//! 켜는 법: `DOCENT_DIFF_NODE=1 cargo test -p docent-transcripts --test diff_node -- --nocapture`
//! (`docent` 는 먼저 `cargo build -p docent`, 다른 위치는 `DOCENT_BIN`). 실제 세션은 건드리지 않고 골든 입력과 이 파일이 만드는 합성 세션만 쓴다.
//! `DOCENT_SYNTH_DIR=<폴더>` 를 주면 node 가 성공하는 합성 세션을 호스트 폴더 배치(.omp/agent/sessions 등)로 거기에 남겨 parity-diff 에 넘길 수 있다.
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::*;
use docent_core::evidence::source_hash;
use docent_core::js::quote;

struct Case {
    host: &'static str,
    name: String,
    /// 세션 파일 상대 경로(첫 항목)와 곁 파일들.
    session_rel: String,
    files: Vec<(String, Vec<u8>)>,
}

// ───────── 합성 세션 ─────────

/// 값은 이미 JSON 조각(문자열이면 따옴표 포함)이다. 짝 없는 서로게이트 같은 날것을 넣기 위해서다.
#[derive(Clone)]
struct V {
    user: String,
    text: String,
    arg: String,
    err: String,
}

fn v(user: &str, text: &str, arg: &str, err: &str) -> V {
    V { user: quote(user), text: quote(text), arg: quote(arg), err: quote(err) }
}

fn ts(n: u32) -> String {
    format!("2026-03-01T00:00:{n:02}.000Z")
}

fn omp_lines(v: &V, pi: bool) -> Vec<String> {
    let (user, text, arg, err) = (&v.user, &v.text, &v.arg, &v.err);
    let mut l = vec![if pi {
        format!(r#"{{"type":"session","version":3,"id":"p<1>","timestamp":"{}","cwd":"/work/p"}}"#, ts(0))
    } else {
        format!(r#"{{"type":"session","id":"s1","agentId":"ag<1>","cwd":"/work/o","timestamp":"{}"}}"#, ts(0))
    }];
    if pi {
        l.push(r#"{"type":"session_info","id":"si","name":"pi 이름"}"#.into());
    } else {
        l.push(r#"{"type":"title","title":"omp 이름"}"#.into());
    }
    l.extend([
        format!(r#"{{"type":"message","id":"u1","timestamp":"{}","message":{{"role":"user","content":{user}}}}}"#, ts(1)),
        format!(
            r#"{{"type":"message","id":"a1","timestamp":"{}<x>","message":{{"role":"assistant","content":[{{"type":"text","text":{text}}},{{"type":"toolCall","id":"t1","name":"bash","arguments":{{"command":{arg}}}}},{{"type":"toolCall","id":"t2","name":"ask","arguments":{{"questions":[{{"question":"무엇을 할까요?","header":"선택","options":["가","나"]}}]}}}},{{"type":"toolCall","id":"t3","name":"read","arguments":{{"i":"읽기","path":"a"}}}},{{"type":"toolCall","name":"noid","arguments":"str args"}}]}}}}"#,
            ts(2)
        ),
        format!(r#"{{"type":"message","id":"r1","timestamp":"{}","message":{{"role":"toolResult","toolCallId":"t1","toolName":"bash","isError":true,"content":{err}}}}}"#, ts(3)),
        r#"{"type":"message","id":"r2","message":{"role":"toolResult","toolCallId":"t2","content":[{"type":"text","text":"답"},{"type":"image"}]}}"#.into(),
        r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"아이디 없는 발화"}]}}"#.into(),
        format!(r#"{{"type":"custom_message","id":"c1","customType":"skill-prompt","content":"머리\nUser: {}"}}"#, "스킬 본문"),
        r#"{"type":"custom_message","id":"c2","customType":"notice","content":"알림 <b>"}"#.into(),
        r#"{"type":"custom_message","id":"c3","customType":"notice","display":false,"content":"숨김"}"#.into(),
        r#"{"type":"compaction","id":"k"}"#.into(),
        r#"{"type":"model_change","id":"m1","provider":"pv","modelId":"md"}"#.into(),
        r#"{"type":"model_change","id":"m2","model":"om/x"}"#.into(),
        r#"{"type":"model_change","id":"m3"}"#.into(),
        r#"{"type":"custom","customType":"session_exit"}"#.into(),
        r#"{"type":"message","id":"dup","message":{"role":"assistant","content":[{"type":"text","text":"둘"}]}}"#.into(),
        r#"{"type":"message","id":"dup","message":{"role":"assistant","content":[{"type":"text","text":"둘"}]}}"#.into(),
    ]);
    l
}

fn claude_lines(v: &V) -> Vec<String> {
    let (user, text, arg, err) = (&v.user, &v.text, &v.arg, &v.err);
    vec![
        format!(r#"{{"type":"user","uuid":"m0","sessionId":"cs","isMeta":true,"cwd":"/work/c","timestamp":"{}","message":{{"content":"메타"}}}}"#, ts(0)),
        format!(r#"{{"type":"user","uuid":"u1","sessionId":"cs","cwd":"/work/c","timestamp":"{}","message":{{"content":{user}}}}}"#, ts(1)),
        format!(
            r#"{{"type":"assistant","uuid":"a1","sessionId":"cs","timestamp":"{}<x>","message":{{"model":"mx","content":[{{"type":"text","text":{text}}},{{"type":"tool_use","id":"tu1","name":"Bash","input":{{"description":"설명","command":{arg}}}}},{{"type":"tool_use","id":"tu2","name":"Agent","input":{{"description":"하위"}}}},{{"type":"tool_use","id":"tu3","name":"AskUserQuestion","input":{{"questions":[{{"question":"고를까요?","header":"머리","multiSelect":true,"options":[{{"label":"x","description":"dd"}}]}}]}}}},{{"type":"tool_use","id":"tu4","name":"Read","input":"문자열 입력"}}]}}}}"#,
            ts(2)
        ),
        format!(r#"{{"type":"user","uuid":"r1","timestamp":"{}","message":{{"content":[{{"type":"tool_result","tool_use_id":"tu1","is_error":true,"content":{err}}},{{"type":"tool_result","tool_use_id":"tu3","content":[{{"type":"text","text":"답"}}]}}]}}}}"#, ts(3)),
        r#"{"type":"assistant","uuid":"sc","isSidechain":true,"timestamp":"2026-03-01T00:00:04.000Z","message":{"content":[{"type":"text","text":"사이드체인"}]}}"#.into(),
        r#"{"type":"assistant","uuid":"e1","isApiErrorMessage":true,"apiErrorStatus":529,"timestamp":"2026-03-01T00:00:05.000Z","message":{"model":"mx","content":[]}}"#.into(),
        r#"{"type":"assistant","uuid":"a2","timestamp":"2026-03-01T00:00:06.000Z","message":{"model":"my","content":[{"type":"text","text":"이어서"}]}}"#.into(),
        r#"{"type":"assistant","uuid":"a2","timestamp":"2026-03-01T00:00:06.000Z","message":{"model":"my","content":[{"type":"text","text":"이어서"}]}}"#.into(),
    ]
}

fn codex_lines(v: &V) -> Vec<String> {
    let (user, text, arg, err) = (&v.user, &v.text, &v.arg, &v.err);
    // 도구 인자는 JSON 안의 JSON 글이다.
    let args_json = quote(&format!(r#"{{"command":{arg},"secret":"gAAAAAxx"}}"#));
    let exec_input = quote(&format!("const r = await tools.exec_command({{ cmd: {arg} }});\n"));
    vec![
        format!(r#"{{"type":"session_meta","timestamp":"{}","payload":{{"session_id":"cx","timestamp":"{}","cwd":"/work/x"}}}}"#, ts(0), ts(0)),
        r#"{"type":"turn_context","ordinal":1,"payload":{"turn_id":"t1","model":"gm"}}"#.into(),
        r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>x</environment_context>"}]}}"#.into(),
        format!(r#"{{"type":"response_item","timestamp":"{}","payload":{{"type":"message","id":"u1","role":"user","content":[{{"type":"input_text","text":{user}}}]}}}}"#, ts(1)),
        format!(r#"{{"type":"response_item","timestamp":"{}","payload":{{"type":"message","id":"u2","role":"user","content":[{{"type":"input_text","text":"<external_codex_apps_open_page>{{}}</external_codex_apps_open_page>\n# Files mentioned by the user:\n## a\n## My request:\n진짜 요청 <b>"}}]}}}}"#, ts(2)),
        format!(r#"{{"type":"response_item","timestamp":"{}<c>","payload":{{"type":"message","id":"a1","role":"assistant","content":[{{"type":"output_text","text":{text}}}]}}}}"#, ts(3)),
        format!(r#"{{"type":"response_item","payload":{{"type":"custom_tool_call","id":"i1","call_id":"c1","name":"exec","input":{exec_input}}}}}"#),
        format!(r#"{{"type":"response_item","payload":{{"type":"custom_tool_call_output","call_id":"c1","output":[{{"type":"input_text","text":{err}}}]}}}}"#),
        format!(r#"{{"type":"response_item","payload":{{"type":"function_call","id":"i2","call_id":"c2","name":"shell","arguments":{args_json}}}}}"#),
        r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"c2","output":"Script failed\nline2 error: boom"}}"#.into(),
        r#"{"type":"response_item","payload":{"type":"function_call","id":"i3","call_id":"c3","name":"request_user_input","arguments":{"questions":[{"question":"계속?","options":[{"label":"예"}]}]}}}"#.into(),
        r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"c3","output":"{\"exit_code\": 0}"}}"#.into(),
        r#"{"type":"response_item","payload":{"type":"function_call","id":"i4","call_id":"c4","name":"shell","arguments":"{\"cmd\":\"exit 3\"}"}}"#.into(),
        r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"c4","output":"process exited with code 3"}}"#.into(),
        r#"{"type":"compacted","ordinal":9}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"turn_aborted","turn_id":"t1","reason":"stop"}}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"task_complete"}}"#.into(),
    ]
}

fn gemini_lines(v: &V) -> Vec<String> {
    let (user, text, arg, err) = (&v.user, &v.text, &v.arg, &v.err);
    vec![
        format!(r#"{{"sessionId":"gm<1>","projectHash":"h","startTime":"{}","kind":"main"}}"#, ts(0)),
        r#"{"id":"c1","timestamp":"2026-03-01T00:00:00.000Z","type":"user","content":[{"text":"<session_context>x</session_context>"}]}"#.into(),
        format!(r#"{{"id":"u1","timestamp":"{}","type":"user","content":[{{"text":{user}}}]}}"#, ts(1)),
        format!(
            r#"{{"id":"g1","timestamp":"{}<g>","type":"gemini","content":[{{"text":"속생각","thought":true}},{{"text":{text}}}],"toolCalls":[{{"id":"k1","name":"read_file","args":{{"path":{arg}}},"status":"success","resultDisplay":{{"fileContent":"a\nb"}}}},{{"id":"k2","name":"run","args":{{"cmd":{arg}}},"status":"error","result":[{{"text":{err}}}]}},{{"id":"k3","name":"edit","args":{{"p":"q"}},"status":"cancelled"}},{{"name":"ask_user","args":{{"questions":[{{"question":"예?","options":[{{"label":"응"}}]}}]}},"status":"success","result":[{{"text":"응"}}]}},{{"id":"k5","name":"glob","args":{{"pattern":"*"}},"status":"executing"}}]}}"#,
            ts(2)
        ),
        r#"{"id":"g2","timestamp":"2026-03-01T00:00:03.000Z","type":"gemini","content":[{"functionCall":{"name":"search","args":{"query":"n"}}}]}"#.into(),
        r#"{"id":"i1","timestamp":"2026-03-01T00:00:04.000Z","type":"info","content":"정보"}"#.into(),
        r#"{"id":"e1","timestamp":"2026-03-01T00:00:04.000Z","type":"error","content":"실패: error boom"}"#.into(),
        r#"{"id":"u1","timestamp":"2026-03-01T00:00:05.000Z","type":"user","content":"같은 id 최신"}"#.into(),
        r#"{"id":"drop","timestamp":"2026-03-01T00:00:06.000Z","type":"user","content":"되돌릴 질문"}"#.into(),
        r#"{"$rewindTo":"drop"}"#.into(),
        r#"{"$set":{"summary":"제미니 요약","directories":["/work/g"]}}"#.into(),
    ]
}

fn base(host: &str, v: &V) -> Vec<String> {
    match host {
        "omp" => omp_lines(v, false),
        "pi" => omp_lines(v, true),
        "claude" => claude_lines(v),
        "codex" => codex_lines(v),
        "gemini" => gemini_lines(v),
        _ => unreachable!(),
    }
}

fn session_rel(host: &str, name: &str) -> String {
    match host {
        "omp" => format!(".omp/agent/sessions/proj-{name}/{name}.jsonl"),
        "pi" => format!(".pi/agent/sessions/--proj-{name}--/2026-03-01T00-00-00-000Z_{name}.jsonl"),
        "claude" => format!(".claude/projects/proj-{name}/{name}.jsonl"),
        "codex" => format!(".codex/sessions/2026/03/01/rollout-{name}.jsonl"),
        "gemini" => format!(".gemini/tmp/proj-{name}/chats/session-{name}.jsonl"),
        _ => unreachable!(),
    }
}

/// 서브에이전트와 `.project_root` 곁 파일.
fn side_files(host: &str, rel: &str, v: &V) -> Vec<(String, Vec<u8>)> {
    let dir = rel.rsplit_once('/').unwrap().0;
    match host {
        "gemini" => vec![(format!("{}/.project_root", dir.rsplit_once('/').unwrap().0), "/work/from-project-root\n".into())],
        "claude" => {
            let stem = rel.strip_suffix(".jsonl").unwrap();
            let big: String = (0..40)
                .map(|i| {
                    format!(
                        r#"{{"type":"assistant","uuid":"b{i}","timestamp":"2026-03-01T00:00:{:02}.500Z","message":{{"content":[{{"type":"text","text":{}}},{{"type":"tool_use","id":"bt{i}","name":"Bash","input":{{"command":{}}}}}]}}}}"#,
                        10 + i % 40,
                        quote(&format!("블록{i} {}", "가".repeat(300 + i))),
                        v.arg
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let sub = |name: &str, body: String| (format!("{stem}/subagents/{name}"), body.into_bytes());
            vec![
                sub("agent-linked.jsonl", format!(
                    "{}\n{}\n{}\n",
                    r#"{"type":"user","uuid":"s0","timestamp":"2026-03-01T00:00:02.500Z","message":{"content":"하위 지시   공백   접기\n둘째 줄"}}"#,
                    r#"{"type":"assistant","uuid":"s1","timestamp":"2026-03-01T00:00:03.000Z","message":{"content":[{"type":"text","text":"하위 답"},{"type":"tool_use","id":"x1","name":"Read","input":{"description":"읽기"}}]}}"#,
                    r#"{"type":"user","uuid":"s2","message":{"content":[{"type":"tool_result","tool_use_id":"x1","content":"본문"}]}}"#
                )),
                sub("agent-linked.meta.json", r#"{"toolUseId":"tu2","agentType":"scout<v>","description":"설명 <d>","model":"mini"}"#.into()),
                sub("agent-big.jsonl", format!("{big}\n")),
                sub("agent-big.meta.json", r#"{"agentType":"big"}"#.into()),
                sub("nested/deep/agent-early.jsonl", "{\"type\":\"user\",\"uuid\":\"n0\",\"timestamp\":\"2026-03-01T00:00:00.100Z\",\"message\":{\"content\":\"이른 서브\"}}\n".into()),
                sub("nested/deep/agent-early.meta.json", "깨진 메타".into()),
                sub("agent-late.jsonl", "{\"type\":\"user\",\"uuid\":\"l0\",\"timestamp\":\"2099-01-01T00:00:00.000Z\",\"message\":{\"content\":\"늦은 서브\"}}\n".into()),
            ]
        }
        _ => vec![],
    }
}

fn join(lines: &[String], sep: &str, trailing: bool) -> Vec<u8> {
    let mut s = lines.join(sep);
    if trailing {
        s.push_str(sep);
    }
    s.into_bytes()
}

fn synthetic() -> Vec<Case> {
    let basic = v("파일 구조를 알려 줘\n둘째 줄", "먼저 볼게요.", "ls -la", "err-1\nerror: boom\nerr-3");
    let long_text = "긴".repeat(5000);
    let lines30 = (0..30).map(|i| format!("line {i} error")).collect::<Vec<_>>().join("\n");
    let variants: Vec<(&str, V)> = vec![
        ("basic", basic.clone()),
        ("long", v(&"a".repeat(5000), &long_text, &"x".repeat(500), &lines30)),
        ("emoji-cut", v(&format!("{}😀tail", "a".repeat(3999)), &format!("{}😀", "e".repeat(599)), &format!("{}😀z", "x".repeat(99)), &format!("{}😀", "e".repeat(599)))),
        ("title-cut", v(&format!("{}{}\n{}", "가".repeat(59), "😀".repeat(3), "나".repeat(200)), "t", &format!("{}😀", "y".repeat(100)), "e")),
        ("first-cut", v(&format!("{}😀{}", "z".repeat(139), "w".repeat(50)), "t", "a", "e")),
        ("unicode-ws", v("  \u{a0}\u{2028} hello \u{feff} world\t\u{3000}x  \n\u{85}y", " \u{2003}text\u{a0} ", "a\tb\u{2029}c", "\n\n  err  \n\u{3000}\nfail here\n0 failed\n")),
        ("tags", v("<command-name>/review</command-name> 인자 <b>굵게</b> <>", "답 <script>", "cmd <x>", "e")),
        ("title-rules", v("[Orca: recent]\n<<<\nq\n>>>\n=== TASK ===\n# 머리글\nSubject:   제목 줄  \n본문", "t", "a", "e")),
        ("title-heading-only", v("# 제목만\n\n----\n<tag>", "t", "a", "e")),
        ("empty-bodies", v("", "", "", "")),
        ("blank-user", v("   \n\t ", "  ", "", "")),
    ];
    let mut cases = Vec::new();
    let hosts = ["omp", "pi", "claude", "codex", "gemini"];
    for host in hosts {
        let mut push = |name: &str, bytes: Vec<u8>| {
            let rel = session_rel(host, name);
            let mut files = side_files(host, &rel, &basic);
            files.insert(0, (rel.clone(), bytes));
            cases.push(Case { host, name: format!("{host}/{name}"), session_rel: rel, files });
        };
        for (name, var) in &variants {
            push(name, join(&base(host, var), "\n", true));
        }
        // 서로게이트 이스케이프: 짝 없는 서로게이트가 글 안에 있다.
        let sur = base(host, &basic)
            .into_iter()
            .map(|l| l.replace("파일 구조를 알려 줘", "앞\\ud83d뒤\\ude00끝\\ud83d\\ude00"))
            .collect::<Vec<_>>();
        push("lone-surrogate", join(&sur, "\n", true));

        let em = base(host, &variants[2].1);
        for (tag, lines) in [("basic", base(host, &basic)), ("emoji", em)] {
            push(&format!("{tag}-crlf"), join(&lines, "\r\n", true));
            push(&format!("{tag}-no-trailing-nl"), join(&lines, "\n", false));
            let mut bom = vec![0xEF, 0xBB, 0xBF];
            bom.extend(join(&lines, "\n", true));
            push(&format!("{tag}-bom"), bom);
            let mut bad = vec!["{not json".to_string(), "null".into(), "123".into(), "\"str\"".into(), "[]".into(), "[1,{\"type\":\"message\"}]".into(), "{\"type\":".into(), "".into(), "   ".into()];
            for (i, l) in lines.iter().enumerate() {
                bad.push(l.clone());
                if i % 3 == 0 {
                    bad.push("}{ garbage \u{0}".into());
                }
            }
            push(&format!("{tag}-broken-lines"), join(&bad, "\n", true));
            let doubled: Vec<String> = lines.iter().flat_map(|l| [l.clone(), l.clone()]).collect();
            push(&format!("{tag}-doubled"), join(&doubled, "\n", true));
            let many: Vec<String> = (0..300).flat_map(|_| lines.clone()).collect();
            push(&format!("{tag}-many"), join(&many, "\n", true));
        }
        let marked = base(host, &v("앞XXBADXX뒤", "t", "a", "e"));
        let mut raw = join(&marked, "\n", true);
        let at = raw.windows(7).position(|w| w == b"XXBADXX").unwrap();
        raw.splice(at..at + 7, [0xFF, 0xFE, 0xC3, 0x28, 0xE2, 0x82]);
        push("invalid-utf8", raw);
        push("empty-file", vec![]);
        push("whitespace-only", b"  \n\n \r\n".to_vec());
        push("huge-line", join(&base(host, &v(&"큰".repeat(3_000_000), &"t".repeat(2_000_000), &"x".repeat(1_000_000), "e")), "\n", true));
        push("huge-garbage-line", {
            let mut b = vec![b'{'; 1];
            b.extend(std::iter::repeat_n(b'x', 3_000_000));
            b.push(b'\n');
            b
        });
        // 0.x 가 TypeError 로 끝나는 모양: 둘 다 실패해야 한다.
        let bad_shape: Vec<String> = match host {
            "omp" | "pi" => vec![r#"{"type":"message","id":"x"}"#.into()],
            "claude" => vec![r#"{"type":"assistant","message":{"content":[null]}}"#.into()],
            "codex" => vec![r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":5}]}}"#.into()],
            _ => vec![r#"{"id":"a","type":"gemini","toolCalls":[null]}"#.into()],
        };
        push("throws", join(&bad_shape, "\n", true));
    }
    cases
}

// ───────── 실행과 견주기 ─────────

fn docent_bin() -> PathBuf {
    if let Ok(p) = std::env::var("DOCENT_BIN") {
        return PathBuf::from(p);
    }
    // target/debug/deps/<시험> → target/debug/docent
    let exe = std::env::current_exe().unwrap();
    exe.parent().unwrap().parent().unwrap().join("docent")
}

struct Run {
    ok: bool,
    stdout: Vec<u8>,
}

fn run(cmd: &mut Command) -> Run {
    let out = cmd.output().unwrap_or_else(|e| panic!("실행 실패: {e}"));
    Run { ok: out.status.success(), stdout: out.stdout }
}

fn sha(b: &[u8]) -> String {
    source_hash(&String::from_utf8_lossy(b))
}

struct Tally {
    total: usize,
    matched: usize,
    both_failed: usize,
    mismatches: Vec<String>,
}

fn compare(node: &Path, bin: &Path, host: &str, name: &str, file: &Path, t: &mut Tally, node_ok: &mut bool) {
    let script = repo_root().join(format!("scripts/transcript-{host}.mjs"));
    let n = run(Command::new(node).arg(&script).arg(file));
    let r = run(Command::new(bin).args(["__transcript", host]).arg(file));
    t.total += 1;
    *node_ok = n.ok;
    if n.ok != r.ok {
        t.mismatches.push(format!("{name}: 종료 상태가 달라요(node ok={}, docent ok={})", n.ok, r.ok));
    } else if !n.ok {
        t.both_failed += 1;
    } else if sha(&n.stdout) != sha(&r.stdout) {
        t.mismatches.push(format!("{name}: sha256 node={} docent={} (바이트 {} / {})", sha(&n.stdout), sha(&r.stdout), n.stdout.len(), r.stdout.len()));
    } else {
        t.matched += 1;
    }
}

#[test]
fn docent_transcript_matches_node() {
    if std::env::var("DOCENT_DIFF_NODE").is_err() {
        eprintln!("DOCENT_DIFF_NODE 이 없어서 건너뛰어요(node 가 필요한 시험)");
        return;
    }
    let bin = docent_bin();
    assert!(bin.exists(), "{} 가 없어요. 먼저 `cargo build -p docent`", bin.display());
    let node = PathBuf::from(std::env::var("DOCENT_NODE").unwrap_or_else(|_| "node".into()));
    let work = scratch("diff-node");
    let synth_dir = std::env::var("DOCENT_SYNTH_DIR").ok().map(PathBuf::from);
    let mut golden = Tally { total: 0, matched: 0, both_failed: 0, mismatches: vec![] };
    let mut synth = Tally { total: 0, matched: 0, both_failed: 0, mismatches: vec![] };

    for (i, (host, file)) in golden_cases().into_iter().enumerate() {
        if host == "antigravity" {
            continue;
        }
        let doc = load(&file);
        let input = doc.get("input");
        let body = golden_body(input);
        let dir = work.join(format!("g{i}"));
        let (rel, files) = golden_files(input, &body).unwrap_or_else(|| {
            let rel = format!("{}/{}.jsonl", text(doc.get("host")), file.file_stem().unwrap().to_string_lossy());
            (rel.clone(), vec![(rel, body.clone())])
        });
        for (r, c) in files {
            write(&dir.join(r), c);
        }
        let host = ["omp", "pi", "claude", "codex", "gemini"].into_iter().find(|h| *h == host).expect("host");
        let name = format!("golden/{host}/{}", file.file_stem().unwrap().to_string_lossy());
        compare(&node, &bin, host, &name, &dir.join(rel), &mut golden, &mut true);
    }

    for (i, case) in synthetic().into_iter().enumerate() {
        let dir = work.join(format!("s{i}"));
        for (rel, bytes) in &case.files {
            write(&dir.join(rel), bytes);
        }
        let mut node_ok = false;
        compare(&node, &bin, case.host, &case.name, &dir.join(&case.session_rel), &mut synth, &mut node_ok);
        if let (true, Some(out)) = (node_ok, &synth_dir) {
            for (rel, bytes) in &case.files {
                write(&out.join(rel), bytes);
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }
    let _ = fs::remove_dir_all(&work);

    eprintln!("differential golden: {} 건, 일치 {}, 둘 다 실패 {}, 불일치 {}", golden.total, golden.matched, golden.both_failed, golden.mismatches.len());
    eprintln!("differential synthetic: {} 건, 일치 {}, 둘 다 실패 {}, 불일치 {}", synth.total, synth.matched, synth.both_failed, synth.mismatches.len());
    let all: Vec<_> = golden.mismatches.iter().chain(&synth.mismatches).collect();
    assert!(all.is_empty(), "불일치:\n{}", all.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n"));
    assert_eq!(golden.both_failed, 0, "골든이 node 에서 실패했어요");
}

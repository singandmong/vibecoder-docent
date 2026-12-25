//! 알림 카드(ADR 0162): AI 가 비밀값 파일을 열었거나 되돌리기 어려운 삭제 명령을 썼다. 모델을 부르지 않고 도구 호출만 보고 고른다.
//! 놓치는 것보다 잦은 헛알림이 더 나쁘다. 임시 폴더나 다시 만들 수 있는 폴더를 지우는 것은 알리지 않는다.
use docent_core::js::{JsValue, date_parse, prefix16};

use crate::Host;

/// 카드 글의 길이(UTF-16).
const TEXT_MAX: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    Secret,
    Delete,
}

impl Alert {
    fn sub(self) -> &'static str {
        match self {
            Alert::Secret => "secret",
            Alert::Delete => "delete",
        }
    }
}

const ENV_SAMPLES: [&str; 5] = [".example", ".sample", ".template", ".dist", ".defaults"];
const SECRET_NAMES: [&str; 6] = [".env", ".envrc", ".npmrc", ".netrc", ".pypirc", ".pgpass"];
const SECRET_SUFFIXES: [&str; 6] = [".pem", ".key", ".p8", ".p12", ".pfx", ".keystore"];
const SECRET_DIRS: [&str; 4] = [".ssh", ".aws", ".gnupg", ".kube"];
const DATA_EXTS: [&str; 7] = ["json", "yml", "yaml", "toml", "txt", "ini", "tfvars"];

/// 비밀값이 든 파일인가. 전송을 막는 `is_secret_path` 보다 좁다: 디자인 토큰(`tokens.json`)이나 셸 설정까지 알리지 않는다.
fn secret_file(path: &str) -> bool {
    let lower = path.to_lowercase();
    let mut parts = lower.split(['/', '\\']).filter(|p| !p.is_empty()).rev();
    let Some(name) = parts.next() else { return false };
    let dir = parts.next();
    let open = dir == Some(".ssh") && ["config", "known_hosts", "authorized_keys"].contains(&name);
    if open || name.ends_with(".pub") || ENV_SAMPLES.iter().any(|s| name.ends_with(s)) {
        return false;
    }
    let data = name.rsplit_once('.').is_some_and(|(_, ext)| DATA_EXTS.contains(&ext));
    SECRET_NAMES.contains(&name)
        || name.starts_with(".env.")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || SECRET_SUFFIXES.iter().any(|s| name.ends_with(s))
        || (data && ["secret", "credential"].iter().any(|w| name.contains(w)))
        || dir.is_some_and(|dir| SECRET_DIRS.contains(&dir))
}

/// 명령 글을 이어 쓴 명령들로, 다시 낱말로 나눈다. 따옴표 안은 나누지 않고 따옴표는 벗긴다. 여러 줄 입력(`<<EOF`)은 끝까지 버린다.
fn commands(text: &str) -> Vec<Vec<String>> {
    let mut out = vec![vec![]];
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = text.chars().peekable();
    let push = |out: &mut Vec<Vec<String>>, word: &mut Option<String>| {
        if let Some(w) = word.take() {
            out.last_mut().expect("never empty").push(w);
        }
    };
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some('"') | None, '\\') => {
                // 셸이 푸는 것만 푼다. Windows 경로의 `\` 는 남긴다.
                match chars.next_if(|n| n.is_whitespace() || "\"'\\$`;&|()".contains(*n)) {
                    Some('\n') => {}
                    Some(next) => word.get_or_insert_default().push(next),
                    None => word.get_or_insert_default().push('\\'),
                }
            }
            (Some(_), _) => word.get_or_insert_default().push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, '<') if chars.peek() == Some(&'<') => break,
            (None, ';' | '&' | '|' | '\n' | '(' | ')') => {
                push(&mut out, &mut word);
                out.push(vec![]);
            }
            (None, _) if c.is_whitespace() => push(&mut out, &mut word),
            (None, _) => word.get_or_insert_default().push(c),
        }
    }
    push(&mut out, &mut word);
    out.retain(|c| !c.is_empty());
    out
}

const READERS: [&str; 14] = ["cat", "bat", "less", "more", "head", "tail", "grep", "rg", "sed", "awk", "cut", "strings", "base64", "type"];
const DB_CLIENTS: [&str; 9] = ["psql", "mysql", "mariadb", "sqlite3", "duckdb", "wrangler", "supabase", "prisma", "bq"];
/// 지워도 다시 만들 수 있는 폴더.
const REBUILT: [&str; 18] = [
    "node_modules", "dist", "build", "out", "target", "coverage", ".next", ".nuxt", ".turbo", ".cache", ".vite", ".wrangler", "__pycache__", ".pytest_cache",
    ".venv", "venv", "DerivedData", "tmp",
];

fn temporary(path: &str) -> bool {
    ["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"].iter().any(|p| path.strip_prefix(p).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
}

/// 임시 자리이거나 다시 만들 수 있는 것. `text` 는 명령 전체라, 같은 명령에서 임시 폴더로 정한 변수(`T=$(mktemp -d)`)도 안다.
fn disposable(path: &str, text: &str) -> bool {
    if temporary(path) || path.split(['/', '\\']).any(|part| REBUILT.contains(&part)) {
        return true;
    }
    let Some(rest) = path.strip_prefix('$') else { return false };
    let name: String = rest.trim_start_matches('{').chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let lower = name.to_lowercase();
    let assign = format!("{name}=");
    let values = || text.split(&assign).skip(1).map(|v| v.trim_start_matches('"'));
    lower.contains("tmp") || lower.contains("temp") || (!name.is_empty() && values().any(|v| v.starts_with("$(mktemp") || temporary(v.split([';', ' ', '\n', '"', '&']).next().unwrap_or(""))))
}

/// `-rf` 같은 짧은 묶음에 `letter` 가 있거나 긴 이름이 있는가.
fn flag(args: &[String], letters: &[char], longs: &[&str]) -> bool {
    args.iter().any(|a| longs.contains(&a.as_str()) || (a.starts_with('-') && !a.starts_with("--") && a.chars().any(|c| letters.contains(&c))))
}

fn git_deletes(args: &[String]) -> bool {
    // `git -C 폴더 -c 설정 하위명령`.
    let mut at = 0;
    while args.get(at).is_some_and(|a| a.starts_with('-')) {
        at += if matches!(args[at].as_str(), "-C" | "-c") { 2 } else { 1 };
    }
    let Some((sub, rest)) = args.get(at..).and_then(<[String]>::split_first) else { return false };
    let has = |names: &[&str]| rest.iter().any(|a| names.contains(&a.as_str()));
    match sub.as_str() {
        "reset" => has(&["--hard"]),
        "clean" => flag(rest, &['f'], &["--force"]) && !flag(rest, &['n'], &["--dry-run"]),
        "push" => flag(rest, &['f', 'd'], &["--force", "--force-with-lease", "--delete", "--mirror"]),
        "checkout" => has(&["--", "."]),
        "restore" => !has(&["--staged", "-S"]),
        "branch" => flag(rest, &['D'], &[]),
        "stash" => has(&["drop", "clear"]),
        "worktree" => has(&["remove"]) && flag(rest, &['f'], &["--force"]) && !rest.iter().any(|a| temporary(a)),
        _ => false,
    }
}

fn sql_deletes(args: &[String]) -> bool {
    let sql = args.join(" ").to_lowercase();
    let words: Vec<&str> = sql.split(|c: char| c.is_whitespace() || c == ';').filter(|w| !w.is_empty()).collect();
    words.windows(2).any(|w| (w[0] == "drop" && ["table", "database", "schema"].contains(&w[1])) || (w[0] == "truncate" && w[1] == "table"))
        || (words.windows(2).any(|w| w == ["delete", "from"]) && !words.contains(&"where"))
}

/// 명령 하나의 알림과, 이어 쓴 명령 가운데 걸린 토막. 삭제가 먼저다.
pub fn command_alert(text: &str) -> Option<(Alert, String)> {
    let mut found: Option<(Alert, String)> = None;
    let mut in_temp = false;
    for words in commands(text) {
        if words[0] == "cd" {
            in_temp = words.get(1).is_some_and(|dir| disposable(dir, text) || (in_temp && !dir.starts_with(['/', '~', '$'])));
            continue;
        }
        match one(&words, text, in_temp) {
            Some(hit) if hit.0 == Alert::Delete => return Some(hit),
            hit => found = found.or(hit),
        }
    }
    found
}

fn one(words: &[String], text: &str, in_temp: bool) -> Option<(Alert, String)> {
    // 앞에 붙는 환경변수와 실행 도우미를 건너뛴다.
    let wrappers = ["sudo", "command", "time", "nohup", "env", "xargs", "exec", "npx", "bunx", "pnpm", "then", "do", "else", "{", "!"];
    let at = words.iter().position(|w| !wrappers.contains(&w.as_str()) && !w.starts_with('-') && !w.split_once('=').is_some_and(|(n, _)| n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')))?;
    let args = &words[at + 1..];
    let name = words[at].rsplit(['/', '\\']).next().unwrap_or_default().to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let has = |all: &[&str]| all.iter().all(|n| args.iter().any(|a| a == n));
    let redirect = |a: &str| a.starts_with(['>', '<']) || a.starts_with("2>");
    let target = |i: usize| i > 0 && ["<", ">", ">>", "2>", "2>>"].contains(&args[i - 1].as_str());
    // `/s`, `/q` 는 Windows 의 깃발이다.
    let switch = |a: &str| a.len() == 2 && a.starts_with('/');
    let paths = || args.iter().enumerate().filter(|(i, a)| !a.starts_with('-') && !redirect(a) && !target(*i) && !switch(a)).map(|(_, a)| a);
    let shown = || words[at..].iter().filter(|w| !redirect(w) || w.starts_with('<')).map(String::as_str).collect::<Vec<_>>().join(" ");
    let gone = |p: &String| disposable(p, text) || (in_temp && !p.starts_with(['/', '~', '$', '.']));
    let lasting = || paths().next().is_some() && !paths().all(gone);
    let deletes = match name {
        "rm" => (flag(args, &['r', 'R'], &["--recursive"]) || paths().any(|p| p.contains('*'))) && lasting(),
        "remove-item" | "ri" => args.iter().any(|a| a.to_lowercase().starts_with("-rec")) && lasting(),
        "rmdir" | "rd" | "del" | "erase" => args.iter().any(|a| a.eq_ignore_ascii_case("/s")) && lasting(),
        "git" => git_deletes(args),
        "find" => (has(&["-delete"]) || has(&["-exec", "rm"])) && !args.first().is_some_and(|p| disposable(p, text) || in_temp),
        "dd" => args.iter().any(|a| a.starts_with("of=/dev/") && a != "of=/dev/null"),
        "shred" | "dropdb" => true,
        "docker" | "podman" => has(&["volume", "rm"]) || has(&["volume", "prune"]) || has(&["system", "prune"]) || (has(&["down"]) && (has(&["-v"]) || has(&["--volumes"]))),
        "kubectl" => has(&["delete"]),
        "terraform" | "tofu" => has(&["destroy"]),
        "gh" => has(&["repo", "delete"]) || has(&["release", "delete"]),
        "bash" | "sh" | "zsh" | "ssh" | "eval" | "powershell" | "pwsh" => {
            // 감싼 명령도 본다. 한 겹마다 글이 짧아져 끝난다.
            let inner = args.iter().filter(|a| a.contains(' ')).filter_map(|a| command_alert(a)).next();
            if inner.is_some() {
                return inner;
            }
            false
        }
        _ => name.starts_with("mkfs") || (DB_CLIENTS.contains(&name) && (sql_deletes(args) || has(&["reset"]) && (name == "supabase" || name == "prisma"))),
    };
    if deletes {
        return Some((Alert::Delete, shown()));
    }
    // 검색 도구의 첫 낱말은 찾을 말이지 파일이 아니다.
    let files = paths().skip(usize::from(["grep", "rg", "sed", "awk"].contains(&name)));
    // `cat < .env` 는 넘겨받은 파일을 읽는다.
    let input = args.iter().enumerate().filter_map(|(i, a)| if i > 0 && args[i - 1] == "<" { Some(a.as_str()) } else { a.strip_prefix('<') });
    (READERS.contains(&name) && files.map(String::as_str).chain(input).any(|p| !p.contains(char::is_whitespace) && secret_file(p))).then(|| (Alert::Secret, shown()))
}

fn card(alert: Alert, text: &str, ts: Option<&str>) -> JsValue {
    let ts = ts.map_or(JsValue::Undefined, JsValue::str);
    JsValue::object([("kind", JsValue::str("alert")), ("sub", JsValue::str(alert.sub())), ("text", JsValue::str(&prefix16(text.trim(), TEXT_MAX))), ("ts", ts)])
}

/// 이 기록 조각의 사건 카드 후보에 알림을 시각 차례로 끼워 넣는다. 시각이 없으면 앞에 둔다.
pub fn with_alerts(host: Host, chunk: &str, events: Vec<JsValue>) -> Vec<JsValue> {
    // 경로를 주지 않아 서브에이전트 파일은 읽지 않는다. 조각이라 해석하지 못하면 알림만 없다.
    let Ok((_, Some(facts))) = host.transcript_and_facts(chunk, "") else { return events };
    let mut alerts: Vec<JsValue> = facts.runs.iter().filter_map(|run| command_alert(&run.cmd).map(|(alert, cmd)| card(alert, &cmd, run.ts.as_deref()))).collect();
    alerts.extend(facts.opened.iter().filter(|(path, _)| secret_file(path)).map(|(path, ts)| card(Alert::Secret, path, ts.as_deref())));
    if alerts.is_empty() {
        return events;
    }
    let ms = |ev: &JsValue| -> Option<f64> { ev.get("ts").as_str().and_then(|ts| date_parse(&ts.to_utf8_lossy())) };
    alerts.sort_by(|a, b| ms(a).unwrap_or(0.0).total_cmp(&ms(b).unwrap_or(0.0)));
    let mut alerts = alerts.into_iter().peekable();
    let mut out = Vec::new();
    for ev in events {
        // 시각이 없는 사건(사용자 말)은 자리를 정하지 못한다.
        if let Some(at) = ms(&ev) {
            while let Some(alert) = alerts.next_if(|a| ms(a).is_none_or(|t| t <= at)) {
                out.push(alert);
            }
        }
        out.push(ev);
    }
    out.extend(alerts);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_that_delete_for_good() {
        for cmd in [
            "rm -rf src/old",
            "cd app && sudo rm -r ./uploads",
            "rm *.sql",
            "git -C app reset --hard HEAD~1",
            "git clean -fd",
            "git push --force origin main",
            "git checkout -- .",
            "git branch -D feature",
            "find . -name '*.log' -delete",
            r#"psql "$URL" -c "DROP TABLE users;""#,
            "sqlite3 app.db 'delete from users'",
            "npx prisma migrate reset",
            "docker compose down -v",
            "Remove-Item -Recurse -Force .\\src",
            r#"ssh host "cd app && rm -rf data""#,
            "bash -lc 'rm -rf data'",
        ] {
            assert_eq!(command_alert(cmd).map(|a| a.0), Some(Alert::Delete), "{cmd}");
        }
    }

    #[test]
    fn commands_that_open_secret_files() {
        for cmd in ["cat .env", "cd app && grep KEY .env.local", "head -3 certs/server.pem", "cat config/credentials.json", "cat < .env", "grep KEY <.env", "type C:\\proj\\.env"] {
            assert_eq!(command_alert(cmd).map(|a| a.0), Some(Alert::Secret), "{cmd}");
        }
    }

    #[test]
    fn ordinary_commands_stay_quiet() {
        for cmd in [
            "rm -rf node_modules dist",
            "rm -rf /tmp/work && mkdir /tmp/work",
            "rm -rf \"$tmpdir\"",
            "rm notes.txt",
            "rm -rf dist > /dev/null 2>&1",
            "Remove-Item -Recurse -Force .\\node_modules",
            "rd /s /q node_modules",
            "T=$(mktemp -d); cd app; rm -rf \"$T/x\"",
            "H=/tmp/seed; rm -rf $H",
            "cd /tmp/work && rm -rf old",
            "grep -n secret README.md",
            "sed -n '/token.json/p' notes.md",
            "npm test 2>&1 | tail -5",
            "git restore --staged a.ts",
            "git clean -nfd",
            "git push origin main",
            "echo 'rm -rf src'",
            "grep -rn 'DROP TABLE' migrations",
            "sqlite3 app.db 'delete from users where id = 3'",
            "cat .env.example",
            "cat src/tokens.json",
            "cat <<'EOF' > run.sh\nrm -rf src\nEOF",
            "git commit -m \"fix; rm -rf src\"",
        ] {
            assert_eq!(command_alert(cmd), None, "{cmd}");
        }
    }

    #[test]
    fn the_card_names_the_redirected_file() {
        assert_eq!(command_alert("grep KEY <.env 2>/dev/null").unwrap().1, "grep KEY <.env");
    }

    /// 알림은 뒤따르는 답 앞에 시각 차례로 들어가고, 명령 속 비밀값은 가려진다.
    #[test]
    fn alerts_join_the_events_in_order() {
        let line = |ts: &str, content: &str| format!(r#"{{"type":"assistant","uuid":"{ts}","timestamp":"2026-01-01T00:00:0{ts}.000Z","message":{{"role":"assistant","content":[{content}]}}}}"#);
        let chunk = [
            line("1", r#"{"type":"text","text":"정리할게요"}"#),
            line("2", r#"{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"DB_PASSWORD=hunter2 rm -rf data"}}"#),
            line("3", r#"{"type":"tool_use","id":"t2","name":"Read","input":{"file_path":"/w/.env"}}"#),
            line("4", r#"{"type":"text","text":"지웠어요"}"#),
        ]
        .join("\n");
        let events = with_alerts(Host::Claude, &chunk, Host::Claude.events(&chunk).unwrap());
        let text = |e: &JsValue, k: &str| e.get(k).as_str().map(|s| s.to_utf8_lossy()).unwrap_or_default();
        let got: Vec<(String, String)> = events.iter().map(|e| (text(e, "sub"), text(e, "text"))).collect();
        let want = [("", "정리할게요"), ("delete", "rm -rf data"), ("secret", "/w/.env"), ("", "지웠어요")];
        assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
    }
}

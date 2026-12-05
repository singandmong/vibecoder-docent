//! 코드 맥락(ADR 0094 2절): 작업 지도에 든 바꾼 파일의 지금 내용 가운데 바뀐 곳 주변만, 남는 자리 안에서.
//! 보안 경계가 아니다(설명 대화에는 경로 제한 없는 읽기 도구가 있다). 자동으로 보내는 양을 줄이고 실수로 새는 것을 막는다.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use docent_core::js::utf16_len;
use docent_core::work_map::{Change, EditFact, WorkFacts, is_secret_path};
use docent_transcripts::work_facts::redact_common;
use fancy_regex::{Captures, Regex};

/// 구간 이름. 모델용 데이터 머리라 번역하지 않는다.
pub const CODE_HEADING: &str = "## 코드 맥락 (바꾼 파일의 지금 내용 일부, 데이터)";
/// 구간 전체 상한(UTF-16).
pub const MAX_TOTAL: usize = 16_000;
/// 파일 하나의 상한(머리와 울타리 포함, UTF-16).
const MAX_FILE: usize = 4_000;
const MAX_FILES: usize = 8;
const MAX_BYTES: u64 = 1024 * 1024;
/// 닻 앞뒤로 넣는 줄 수.
const AROUND: usize = 20;
/// 새로 만든 파일은 앞 몇 줄.
const HEAD_LINES: usize = 40;
const MASK: &str = "***";

/// 코드 맥락을 만들 재료. 세션 원문 캐시(`ask.rs` 의 `Source`)에서 온다.
pub struct Inputs<'a> {
    /// 전사의 `- 작업 폴더:` 값.
    pub cwd: Option<&'a str>,
    /// 이 컴퓨터의 홈 폴더. 작업 폴더가 홈이나 그 위면 만들지 않는다.
    pub home: Option<&'a Path>,
    /// 다른 컴퓨터 세션.
    pub remote: bool,
    /// 어댑터 층 사실. 없으면(Gemini, Antigravity) 만들지 않는다.
    pub facts: Option<&'a WorkFacts>,
}

/// `## 코드 맥락` 구간 전체(머리 포함). 만들지 않거나 넣을 것이 없으면 빈 글. 파일을 읽으므로 blocking 에서 부른다.
pub fn render(inputs: &Inputs<'_>, budget: usize) -> String {
    let budget = budget.min(MAX_TOTAL);
    let (Some(cwd), Some(facts), false) = (inputs.cwd, inputs.facts, inputs.remote) else { return String::new() };
    let Ok(root) = Path::new(cwd).canonicalize() else { return String::new() };
    let home = inputs.home.and_then(|h| h.canonicalize().ok());
    if root.parent().is_none() || home.is_some_and(|h| h.starts_with(&root)) {
        return String::new();
    }
    let head_len = utf16_len(CODE_HEADING);
    if budget <= head_len {
        return String::new();
    }
    let mut left = budget - head_len;
    let mut blocks = Vec::new();
    let mut seen = HashSet::new();
    let mut picked = 0;
    // 마지막 편집이 늦은 파일부터. 파일마다 그 마지막 편집의 닻을 쓴다.
    for edit in facts.edits.iter().rev() {
        if picked == MAX_FILES || left == 0 {
            break;
        }
        if !seen.insert(edit.path.as_str()) {
            continue;
        }
        let Some((path, text)) = readable(&root, edit) else { continue };
        picked += 1;
        // 블록 사이 빈 줄 둘.
        let Some(block) = file_block(&path, &text, edit, left.saturating_sub(2).min(MAX_FILE)) else { continue };
        left = left.saturating_sub(utf16_len(&block) + 2);
        blocks.push(block);
    }
    if blocks.is_empty() { String::new() } else { format!("{CODE_HEADING}\n\n{}", blocks.join("\n\n")) }
}

/// 넣어도 되는 파일이면 (실제 경로, 지금 내용). 작업 폴더 안, 지금 디스크에 있음, 1MB 이하 UTF-8, 비밀값 파일 아님.
fn readable(root: &Path, edit: &EditFact) -> Option<(PathBuf, String)> {
    if is_secret_path(&edit.path) {
        return None;
    }
    // 심볼릭 링크를 풀어 작업 폴더 안인지 본다. 링크가 가리키는 이름도 비밀값 파일 검사를 거친다.
    let real = root.join(&edit.path).canonicalize().ok()?;
    if !real.starts_with(root) || is_secret_path(&real.to_string_lossy()) {
        return None;
    }
    let meta = std::fs::metadata(&real).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let text = String::from_utf8(std::fs::read(&real).ok()?).ok()?;
    (!private_key(&text)).then_some((real, text))
}

fn private_key(text: &str) -> bool {
    text.contains("-----BEGIN") && text.contains("PRIVATE KEY")
}

/// 파일 하나의 블록: 닻 앞뒤 20줄, 새 파일은 앞 40줄, 닻이 없으면 편집 당시 대체 조각.
fn file_block(path: &Path, text: &str, edit: &EditFact, cap: usize) -> Option<String> {
    let shown = path.to_string_lossy();
    let lines: Vec<&str> = text.lines().collect();
    let range = if edit.change == Change::Create {
        Some(0..lines.len().min(HEAD_LINES))
    } else {
        edit.anchors.iter().find_map(|anchor| {
            let anchor = anchor.trim_end();
            let mut hits = lines.iter().enumerate().filter(|(_, l)| l.trim_end() == anchor);
            match (hits.next(), hits.next()) {
                (Some((at, _)), None) => Some(at.saturating_sub(AROUND)..(at + AROUND + 1).min(lines.len())),
                _ => None,
            }
        })
    };
    match range {
        Some(range) => {
            let start = range.start;
            fit(&lines[range], cap, |n| format!("{shown}:{}-{} (지금 디스크)", start + 1, start + n))
        }
        None => {
            if edit.snippet.trim().is_empty() || private_key(&edit.snippet) {
                return None;
            }
            let snippet: Vec<&str> = edit.snippet.lines().collect();
            fit(&snippet, cap, |_| format!("{shown} (편집 당시 내용, 지금 파일과 다를 수 있음)"))
        }
    }
}

/// 가린 줄을 앞에서부터 상한 안에 들 만큼 넣고 울타리로 감싼다. 한 줄도 못 넣으면 None.
// ponytail: 상한보다 긴 한 줄(압축된 파일)은 통째로 뺀다. 필요하면 줄 안에서 자른다.
fn fit(lines: &[&str], cap: usize, header: impl Fn(usize) -> String) -> Option<String> {
    let lines: Vec<String> = lines.iter().map(|l| redact_code(l).replace("<!--", "< !--")).collect();
    let mut n = lines.len();
    while n > 0 {
        let body = lines[..n].join("\n");
        let fence = "`".repeat(longest_backticks(&body).max(2) + 1);
        let block = format!("{}\n{fence}\n{body}\n{fence}", header(n));
        if utf16_len(&block) <= cap {
            return Some(block);
        }
        n -= 1;
    }
    None
}

fn longest_backticks(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// 이름을 `_`, `-`, 낙타 표기로 나눈 소문자 조각.
fn name_pieces(name: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    for part in name.split(['_', '-']).filter(|p| !p.is_empty()) {
        let chars: Vec<char> = part.chars().collect();
        let mut start = 0;
        for i in 1..chars.len() {
            let next_lower = chars.get(i + 1).is_some_and(|c| c.is_lowercase());
            if chars[i].is_uppercase() && (chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit() || (chars[i - 1].is_uppercase() && next_lower)) {
                pieces.push(chars[start..i].iter().collect::<String>().to_lowercase());
                start = i;
            }
        }
        pieces.push(chars[start..].iter().collect::<String>().to_lowercase());
    }
    pieces
}

/// 대입이나 키-값 꼴(`이름 = 값`, `이름: 값`, `"이름": 값`)에서 따옴표로 싼 값. 1 이름, 2 사이, 3 큰따옴표 값, 4 작은따옴표 값.
static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(["']?)([A-Za-z_$][\w$\-]*)\1(\s*(?::|=)\s*)(?:"((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)')"#).expect("regex")
});

/// 코드 줄 가림(2절 표의 "코드 줄"과 "두 곳 모두").
pub fn redact_code(line: &str) -> String {
    let line = redact_common(line);
    ASSIGN
        .replace_all(&line, |c: &Captures<'_, str>| {
            let (quote, value) = match (c.get(4), c.get(5)) {
                (Some(v), _) => ('"', v.as_str()),
                (_, Some(v)) => ('\'', v.as_str()),
                _ => return c[0].to_string(),
            };
            let pieces = name_pieces(&c[2]);
            let has = |words: &[&str]| pieces.iter().any(|p| words.contains(&p.as_str()));
            let secret = has(&["password", "passwd", "secret"])
                || (has(&["key", "token", "apikey", "pat"]) && value.chars().count() >= 16 && !value.chars().any(char::is_whitespace));
            if secret { format!("{}{}{}{}{quote}{MASK}{quote}", &c[1], &c[2], &c[1], &c[3]) } else { c[0].to_string() }
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use docent_core::evidence::frames;
    use docent_transcripts::work_facts::redact_command;

    fn edit(path: &str, change: Change, anchors: &[&str], snippet: &str) -> EditFact {
        EditFact { key: "k".into(), ts: None, agent: None, path: path.into(), change, anchors: anchors.iter().map(|a| a.to_string()).collect(), snippet: snippet.into() }
    }

    fn numbered(n: usize) -> String {
        (1..=n).map(|i| format!("line {i:03}\n")).collect()
    }

    /// 작업 폴더와 그 안의 파일들. 홈은 따로 둔 빈 폴더다.
    struct Fx {
        _dir: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
    }

    impl Fx {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("home/proj");
            let home = dir.path().join("home");
            std::fs::create_dir_all(&root).unwrap();
            Fx { root, home, _dir: dir }
        }
        fn write(&self, rel: &str, text: &str) {
            let path = self.root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        fn render_with(&self, cwd: &Path, edits: Vec<EditFact>, remote: bool, budget: usize) -> String {
            let facts = WorkFacts { edits, ..WorkFacts::default() };
            let cwd = cwd.to_string_lossy();
            render(&Inputs { cwd: Some(&cwd), home: Some(&self.home), remote, facts: Some(&facts) }, budget)
        }
        fn render(&self, edits: Vec<EditFact>) -> String {
            self.render_with(&self.root, edits, false, MAX_TOTAL)
        }
    }

    #[test]
    fn code_context_anchor_range_and_header() {
        let fx = Fx::new();
        fx.write("src/a.rs", &numbered(100));
        let out = fx.render(vec![edit("src/a.rs", Change::Modify, &["  }", "line 050"], "")]);
        let real = fx.root.canonicalize().unwrap().join("src/a.rs");
        assert!(out.starts_with(&format!("{CODE_HEADING}\n\n{}:30-70 (지금 디스크)\n```\nline 030\n", real.display())), "{out}");
        assert!(out.ends_with("line 070\n```") && !out.contains("line 029") && !out.contains("line 071"), "{out}");
    }

    #[test]
    fn code_context_new_file_head_and_common_anchor_falls_back_to_snippet() {
        let fx = Fx::new();
        fx.write("new.rs", &numbered(100));
        let out = fx.render(vec![edit("new.rs", Change::Create, &[], "")]);
        assert!(out.contains(":1-40 (지금 디스크)") && out.contains("line 040") && !out.contains("line 041"), "{out}");
        // 닻 후보가 흔한 줄(`}`)뿐이고 지금 파일에 여러 번 있으면 편집 당시 조각을 쓴다.
        fx.write("b.rs", "fn a() {\n}\nfn b() {\n}\n");
        let out = fx.render(vec![edit("b.rs", Change::Modify, &["}"], "fn b() {\n    old();\n}")]);
        assert!(out.contains("b.rs (편집 당시 내용, 지금 파일과 다를 수 있음)\n```\nfn b() {\n    old();\n}\n```"), "{out}");
    }

    #[test]
    fn code_context_not_built_for_home_root_remote_or_missing_adapter() {
        let fx = Fx::new();
        fx.write("a.rs", &numbered(3));
        std::fs::write(fx.home.join("a.rs"), numbered(3)).unwrap();
        let edits = || vec![edit("a.rs", Change::Create, &[], "")];
        assert!(!fx.render(edits()).is_empty());
        assert_eq!(fx.render_with(&fx.home, edits(), false, MAX_TOTAL), "", "홈");
        assert_eq!(fx.render_with(fx.home.parent().unwrap(), vec![edit("home/a.rs", Change::Create, &[], "")], false, MAX_TOTAL), "", "홈의 상위");
        assert_eq!(fx.render_with(Path::new("/"), edits(), false, MAX_TOTAL), "", "/");
        // 다른 컴퓨터 세션은 작업 폴더 줄이 있어도 비어야 한다.
        assert_eq!(fx.render_with(&fx.root, edits(), true, MAX_TOTAL), "", "다른 컴퓨터");
        let cwd = fx.root.to_string_lossy();
        assert_eq!(render(&Inputs { cwd: Some(&cwd), home: Some(&fx.home), remote: false, facts: None }, MAX_TOTAL), "", "어댑터 층 없음");
        let facts = WorkFacts { edits: edits(), ..WorkFacts::default() };
        assert_eq!(render(&Inputs { cwd: None, home: Some(&fx.home), remote: false, facts: Some(&facts) }, MAX_TOTAL), "", "작업 폴더 줄 없음");
    }

    #[test]
    fn code_context_skips_outside_and_secret_files() {
        let fx = Fx::new();
        std::fs::write(fx.home.join("outside.rs"), numbered(3)).unwrap();
        fx.write(".ENV", "A=1\n");
        fx.write("certs/server.pem", "x\n");
        fx.write("deploy/key.txt", "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----\n");
        let outside = fx.home.join("outside.rs").to_string_lossy().into_owned();
        for path in [outside.as_str(), "../outside.rs", ".ENV", "certs/server.pem", "deploy/key.txt", "gone.rs"] {
            assert_eq!(fx.render(vec![edit(path, Change::Create, &[], "fallback text")]), "", "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn code_context_symlink_is_resolved_before_the_folder_check() {
        let fx = Fx::new();
        std::fs::write(fx.home.join("outside.rs"), numbered(3)).unwrap();
        std::os::unix::fs::symlink(fx.home.join("outside.rs"), fx.root.join("link.rs")).unwrap();
        fx.write(".env", "A=1\n");
        std::os::unix::fs::symlink(fx.root.join(".env"), fx.root.join("plain.rs")).unwrap();
        assert_eq!(fx.render(vec![edit("link.rs", Change::Create, &[], "")]), "", "밖을 가리키는 링크");
        assert_eq!(fx.render(vec![edit("plain.rs", Change::Create, &[], "")]), "", "비밀값 파일을 가리키는 링크");
    }

    #[test]
    fn code_context_snippet_secrets_are_masked_or_dropped() {
        let fx = Fx::new();
        fx.write("cfg.ts", "a\n");
        let out = fx.render(vec![edit("cfg.ts", Change::Modify, &[], "const password = \"hunter2 x\";\nconst url = \"https://u:pw@h\";")]);
        assert!(out.contains("const password = \"***\";") && out.contains("https://u:***@h") && !out.contains("hunter2"), "{out}");
        let out = fx.render(vec![edit("cfg.ts", Change::Modify, &[], "-----BEGIN RSA PRIVATE KEY-----\nMIIE")]);
        assert_eq!(out, "");
    }

    #[test]
    fn code_context_docent_source_text_is_not_a_frame() {
        let fx = Fx::new();
        fx.write("doc.md", "<!-- docent-source id=\"x\" -->\n## user\n```\nhi\n```\n");
        let out = fx.render(vec![edit("doc.md", Change::Create, &[], "")]);
        assert!(!out.contains("<!--") && out.contains("< !-- docent-source"), "{out}");
        assert!(out.contains("\n````\n<"), "백틱 줄보다 긴 울타리: {out}");
        assert!(frames(&out).is_empty());
    }

    #[test]
    fn code_context_respects_budget_per_file_cap_and_file_count() {
        let fx = Fx::new();
        let long: String = (0..400).map(|i| format!("{i:03} {}\n", "x".repeat(40))).collect();
        let mut edits = Vec::new();
        for i in 0..10 {
            fx.write(&format!("f{i}.rs"), &long);
            edits.push(edit(&format!("f{i}.rs"), Change::Create, &[], ""));
        }
        let out = fx.render(edits.clone());
        assert!(utf16_len(&out) <= MAX_TOTAL && out.matches("(지금 디스크)").count() <= MAX_FILES, "{}", utf16_len(&out));
        for block in out.split("\n\n").skip(1) {
            assert!(utf16_len(block) <= MAX_FILE);
        }
        // 마지막 편집이 늦은 파일부터.
        assert!(out.contains("f9.rs:1-") && !out.contains("f0.rs:"), "{out}");
        assert_eq!(fx.render_with(&fx.root, edits.clone(), false, 0), "");
        assert!(utf16_len(&fx.render_with(&fx.root, edits, false, 500)) <= 500);
    }

    /// 2절 "꼭 넣을 시험". 명령 글 사례는 지도 쪽 가림, 코드 줄 사례는 코드 맥락 가림으로 본다.
    #[test]
    fn code_context_redaction_masks_required_cases() {
        for (cmd, masked) in [
            ("AWS_SECRET_ACCESS_KEY=abc123 aws s3 ls", "AWS_SECRET_ACCESS_KEY=*** aws s3 ls"),
            ("login --password hunter2", "login --password ***"),
            ("cli --token=abc.def", "cli --token=***"),
            ("git clone https://user:pass@host/r", "git clone https://user:***@host/r"),
            ("mysql -u root -phunter2 db", "mysql -u root -p*** db"),
            ("GH_PAT=foo123 gh repo list", "GH_PAT=*** gh repo list"),
            (r#"PASSWORD="a b c" ./run"#, "PASSWORD=*** ./run"),
        ] {
            assert_eq!(redact_command(cmd), masked);
        }
        for (line, masked) in [
            (r#""api_key": "abcd1234efgh5678""#, r#""api_key": "***""#),
            (r#"PASSWORD="a b c""#, r#"PASSWORD="***""#),
            (r#"const dbPassword = 'a b c';"#, r#"const dbPassword = '***';"#),
            (r#"  clientSecret: "s""#, r#"  clientSecret: "***""#),
            (r#"apiKey = "abcd1234efgh5678""#, r#"apiKey = "***""#),
            (r#"let u = "https://user:pass@host";"#, r#"let u = "https://user:***@host";"#),
            ("Authorization: Bearer abc.def", "Authorization: ***"),
        ] {
            assert_eq!(redact_code(line), masked, "{line}");
        }
    }

    #[test]
    fn code_context_redaction_keeps_ordinary_code() {
        for line in ["path = x", "pattern: /a/", r#""key": "id""#, "const token = lexer.next()", "PATH=/usr/bin npm test", r#"token: "short""#, r#"key = "has space in it 12345""#] {
            assert_eq!(redact_code(line), line);
        }
        for cmd in ["path = x", "pattern: /a/", r#""key": "id""#, "const token = lexer.next()", "PATH=/usr/bin npm test"] {
            assert_eq!(redact_command(cmd), cmd);
        }
    }
}

//! 코드 맥락(ADR 0094 2절): 작업 지도에 든 바꾼 파일의 지금 내용 가운데 바뀐 곳 주변만, 남는 자리 안에서.
//! 보안 경계가 아니다(설명 대화에는 경로 제한 없는 읽기 도구가 있다). 자동으로 보내는 양을 줄이고 실수로 새는 것을 막는다.
use std::collections::HashSet;
use std::io::Read;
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
    /// 이 컴퓨터의 홈 폴더. 작업 폴더가 홈이나 그 위면 만들지 않는다. 못 구하면 만들지 않는다.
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
    // 홈을 못 구하면 홈 검사를 할 수 없으니 만들지 않는다(닫힌 쪽 실패).
    let Some(home) = inputs.home.and_then(|h| h.canonicalize().ok()) else { return String::new() };
    if root.parent().is_none() || home.starts_with(&root) {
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
    // 확인한 경로를 한 번만 열고, 크기 확인과 읽기는 그 핸들로 한다(사이에 파일이 바뀌는 틈을 줄인다).
    let file = std::fs::File::open(&real).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    (!private_key(&text)).then_some((real, text))
}

fn private_key(text: &str) -> bool {
    text.contains("-----BEGIN") && text.contains("PRIVATE KEY")
}

/// 파일 하나의 블록: 닻 앞뒤 20줄, 새 파일은 앞 40줄, 닻이 없으면 편집 당시 대체 조각.
fn file_block(path: &Path, text: &str, edit: &EditFact, cap: usize) -> Option<String> {
    let shown = shown_path(path);
    let lines: Vec<&str> = text.lines().collect();
    // (범위, 범위 안의 닻 자리)
    let range = if edit.change == Change::Create {
        Some((0..lines.len().min(HEAD_LINES), 0))
    } else {
        edit.anchors.iter().find_map(|anchor| {
            let anchor = anchor.trim_end();
            let mut hits = lines.iter().enumerate().filter(|(_, l)| l.trim_end() == anchor);
            match (hits.next(), hits.next()) {
                (Some((at, _)), None) => {
                    let start = at.saturating_sub(AROUND);
                    Some((start..(at + AROUND + 1).min(lines.len()), at - start))
                }
                _ => None,
            }
        })
    };
    match range {
        Some((range, anchor)) => {
            let start = range.start;
            fit(&lines[range], anchor, cap, |lo, hi| format!("{shown}:{}-{} (지금 디스크)", start + lo + 1, start + hi))
        }
        None => {
            // 실제 조각은 공통 가림(PEM 통째)을 거쳐 와 여기 걸릴 일이 거의 없지만, 가림 규칙이 바뀌어도 키 본문이 나가지 않게 둔다.
            if edit.snippet.trim().is_empty() || private_key(&edit.snippet) {
                return None;
            }
            let snippet: Vec<&str> = edit.snippet.lines().collect();
            fit(&snippet, 0, cap, |_, _| format!("{shown} (편집 당시 내용, 지금 파일과 다를 수 있음)"))
        }
    }
}

/// 블록 머리에 넣을 경로: 한 줄로 누르고 `<!--` 를 바꾸고, Windows 의 `\\?\` 머리를 뗀다.
fn shown_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let raw = match raw.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string(),
    };
    raw.replace(['\n', '\r'], " ").replace("<!--", "< !--")
}

/// 닻 줄에서 위아래로 넓히며 상한 안에 드는 만큼 넣고 울타리로 감싼다. 닻 줄도 못 넣으면 None.
/// 상한보다 긴 줄(압축된 파일)은 가리지 않고 넓히기를 그 자리에서 멈춘다.
fn fit(lines: &[&str], anchor: usize, cap: usize, header: impl Fn(usize, usize) -> String) -> Option<String> {
    let shown: Vec<Option<String>> = lines.iter().map(|l| (utf16_len(l) <= cap).then(|| redact_code(l).replace("<!--", "< !--"))).collect();
    let block = |lo: usize, hi: usize| {
        let body = shown[lo..hi].iter().map(Option::as_deref).collect::<Option<Vec<&str>>>()?.join("\n");
        let fence = "`".repeat(longest_backticks(&body).max(2) + 1);
        let block = format!("{}\n{fence}\n{body}\n{fence}", header(lo, hi));
        (utf16_len(&block) <= cap).then_some(block)
    };
    let (mut lo, mut hi) = (anchor, anchor + 1);
    let mut best = block(lo, hi)?;
    let (mut down, mut up) = (true, true);
    while down || up {
        if down {
            match (hi < lines.len()).then(|| block(lo, hi + 1)).flatten() {
                Some(b) => (hi, best) = (hi + 1, b),
                None => down = false,
            }
        }
        if up {
            match (lo > 0).then(|| block(lo - 1, hi)).flatten() {
                Some(b) => (lo, best) = (lo - 1, b),
                None => up = false,
            }
        }
    }
    Some(best)
}

fn longest_backticks(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// 이름을 `_`, `-`, `$`, `.`, 낙타 표기로 나눈 소문자 조각. 조각 끝의 숫자는 뗀다(`password2`).
fn name_pieces(name: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut push = |s: &[char]| pieces.push(s.iter().collect::<String>().trim_end_matches(|c: char| c.is_ascii_digit()).to_lowercase());
    for part in name.split(['_', '-', '$', '.']).filter(|p| !p.is_empty()) {
        let chars: Vec<char> = part.chars().collect();
        let mut start = 0;
        for i in 1..chars.len() {
            let next_lower = chars.get(i + 1).is_some_and(|c| c.is_lowercase());
            if chars[i].is_uppercase() && (chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit() || (chars[i - 1].is_uppercase() && next_lower)) {
                push(&chars[start..i]);
                start = i;
            }
        }
        push(&chars[start..]);
    }
    pieces
}

/// 대입이나 키-값 꼴에서 따옴표로 싼 값. 이름은 1 `"이름"`, 2 `'이름'`, 3 그냥 이름(첨자 `["이름"]` 포함).
/// 사이는 타입 표기(`이름: 타입 =`), `:=`, `=>`, `=`, `:`. 값은 4 `"""…"""`(줄 끝까지 열린 것 포함), 5 `'''…'''`, 6 큰따옴표, 7 작은따옴표.
/// 역참조와 둘러보기가 없어 fancy-regex 가 선형 엔진에 통째로 맡긴다(긴 줄에서도 되돌이 한도에 안 걸린다).
static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"(?:"([A-Za-z_$][\w$.\-]*)"|'([A-Za-z_$][\w$.\-]*)'|([A-Za-z_$][\w$.\-]*))\]?"#,
        r#"(?:\s*:\s*[^=\n"'(){};,]{1,80}?\s*=|\s*(?::=|=>|=|:))\s*"#,
        r#"(?:"""(.*?)(?:"""|$)|'''(.*?)(?:'''|$)|"((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)')"#,
    ))
    .expect("regex")
});

/// 코드 줄 가림(2절 표의 "코드 줄"과 "두 곳 모두").
pub fn redact_code(line: &str) -> String {
    let line = redact_common(line);
    ASSIGN
        .replace_all(&line, |c: &Captures<'_, str>| {
            let whole = c.get(0).expect("match");
            let Some(value) = (4..=7).find_map(|i| c.get(i)) else { return whole.as_str().to_string() };
            let name = (1..=3).find_map(|i| c.get(i)).map_or("", |m| m.as_str());
            let pieces = name_pieces(name);
            let has = |words: &[&str]| pieces.iter().any(|p| words.contains(&p.as_str()));
            let v = value.as_str();
            let secret = has(&["password", "passwd", "secret"]) || (has(&["key", "token", "apikey", "pat"]) && v.chars().count() >= 16 && !v.chars().any(char::is_whitespace));
            if !secret {
                return whole.as_str().to_string();
            }
            let at = whole.start();
            format!("{}{MASK}{}", &line[at..value.start()], &line[value.end()..whole.end()])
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
        let real = shown_path(&fx.root.join("src/a.rs").canonicalize().unwrap());
        assert!(out.starts_with(&format!("{CODE_HEADING}\n\n{real}:30-70 (지금 디스크)\n```\nline 030\n")), "{out}");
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
        // 실제 조각은 공통 가림을 거쳐 온다. 그 꼴에서도 키 본문(base64)은 나가지 않는다.
        let pem = redact_common("-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----\nfn main() {}");
        let out = fx.render(vec![edit("cfg.ts", Change::Modify, &[], &pem)]);
        assert!(!out.contains("MIIE") && !out.contains("BEGIN"), "{out}");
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

    /// 검토 1번 표의 꼴: 타입 표기, `$이름`, 첨자, 점 든 키, `:=`, `=>`, 숫자 꼬리, 삼중 따옴표.
    #[test]
    fn code_context_redaction_masks_typed_and_other_assignment_forms() {
        for (line, masked) in [
            (r#"const PASSWORD: &str = "hunter2";"#, r#"const PASSWORD: &str = "***";"#),
            (r#"const password: string = "hunter2""#, r#"const password: string = "***""#),
            (r#"$password = 'hunter2';"#, r#"$password = '***';"#),
            (r#"config["password"] = "hunter2""#, r#"config["password"] = "***""#),
            (r#"os.environ["API_KEY"] = "0123456789abcdef""#, r#"os.environ["API_KEY"] = "***""#),
            (r#""db.password": "x""#, r#""db.password": "***""#),
            (r#"password := "hunter2""#, r#"password := "***""#),
            (r#"'password' => 'hunter2'"#, r#"'password' => '***'"#),
            (r#":password => "hunter2""#, r#":password => "***""#),
            (r#"password2 = "x""#, r#"password2 = "***""#),
            (r#"PASSWORD1="x""#, r#"PASSWORD1="***""#),
            (r#"password = """hunter2""""#, r#"password = """***""""#),
            (r#"password = """hunter2"#, r#"password = """***"#),
        ] {
            assert_eq!(redact_code(line), masked, "{line}");
        }
    }

    /// 검토 2번: 구분자 없는 긴 토큰 줄도 패닉 없이 지나가고, 다른 파일 블록은 그대로 나온다.
    #[test]
    fn code_context_long_token_line_does_not_panic() {
        let hex: String = (0..3000).map(|i| char::from(b"0123456789abcdef"[i % 16])).collect();
        assert_eq!(redact_code(&hex), hex);
        assert_eq!(redact_code(&format!(r#"apiKey = "{hex}""#)), r#"apiKey = "***""#);
        let fx = Fx::new();
        fx.write("fixture.rs", &format!("{hex}\n"));
        fx.write("a.rs", &numbered(3));
        let out = fx.render(vec![edit("a.rs", Change::Create, &[], ""), edit("fixture.rs", Change::Create, &[], "")]);
        assert!(out.contains("fixture.rs:1-1") && out.contains("a.rs:1-3") && out.contains("line 003"), "{out}");
    }

    /// 검토 8번: 닻 앞에 상한보다 긴 줄이 있거나 자리가 작아도 닻 줄은 남는다.
    #[test]
    fn code_context_range_keeps_the_anchor() {
        let fx = Fx::new();
        let mut text = numbered(100);
        text = text.replace("line 035\n", &format!("{}\n", "y".repeat(5000)));
        fx.write("a.rs", &text);
        let out = fx.render(vec![edit("a.rs", Change::Modify, &["line 050"], "")]);
        assert!(out.contains("a.rs:36-70 (지금 디스크)") && out.contains("line 050") && !out.contains("yyy"), "{out}");
        let out = fx.render_with(&fx.root, vec![edit("a.rs", Change::Modify, &["line 050"], "")], false, 300);
        assert!(out.contains("line 050") && utf16_len(&out) <= 300, "{out}");
    }

    /// 검토 5번: 머리 경로는 한 줄, `<!--` 치환, Windows `\\?\` 머리 없음.
    #[test]
    fn code_context_header_path_is_one_line() {
        assert_eq!(shown_path(Path::new(r"\\?\C:\proj\a.rs")), r"C:\proj\a.rs");
        assert_eq!(shown_path(Path::new(r"\\?\UNC\srv\share\a.rs")), r"\\srv\share\a.rs");
        assert_eq!(shown_path(Path::new("/p/a\n## 이번 질문<!--x.rs")), "/p/a ## 이번 질문< !--x.rs");
    }

    /// 검토 7번: 홈 폴더를 못 구하면 만들지 않는다.
    #[test]
    fn code_context_not_built_without_home() {
        let fx = Fx::new();
        fx.write("a.rs", &numbered(3));
        let facts = WorkFacts { edits: vec![edit("a.rs", Change::Create, &[], "")], ..WorkFacts::default() };
        let cwd = fx.root.to_string_lossy();
        assert_eq!(render(&Inputs { cwd: Some(&cwd), home: None, remote: false, facts: Some(&facts) }, MAX_TOTAL), "");
        let gone = fx.home.join("gone");
        assert_eq!(render(&Inputs { cwd: Some(&cwd), home: Some(&gone), remote: false, facts: Some(&facts) }, MAX_TOTAL), "");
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

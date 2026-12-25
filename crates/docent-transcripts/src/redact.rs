//! 비밀값 가림(ADR 0094 2절, 0162). 모델로 보내거나 화면에 띄우기 전에 비밀번호와 키를 `***` 로 바꾼다.
//! 서비스마다 다른 키 모양은 betterleaks 의 규칙(`secret-rules.tsv`)을 쓰고, 이름을 보고 아는 값(`DB_PASSWORD=…`)은 여기서 본다.
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

use aho_corasick::AhoCorasick;
use docent_core::evidence::rewrite_frames;
use docent_core::js::JsValue;
use fancy_regex::{Captures, Regex};

const MASK: &str = "***";
/// 환경변수 이름을 `_` 로 나눈 조각 하나가 통째로 이것이면 값을 가린다.
const SECRET_PIECES: [&str; 8] = ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "PAT", "APIKEY", "CREDENTIALS"];
/// 값: 따옴표 조각(이스케이프 `\"` 를 넘어 닫는 따옴표까지, 없으면 끝까지)과 맨 글자 조각이 이어진 것. 공백이나 `;&|` 에서 멈춘다.
const VALUE: &str = r#"(?:"(?:[^"\\]|\\.)*"?|'[^']*'?|[^\s;&|"']+)+"#;

fn re(p: &str) -> Regex {
    Regex::new(p).expect("regex")
}

/// 이름이 비밀 같은 환경변수. `PGPASSWORD`, `MYSQL_PWD` 처럼 끝이 붙은 꼴도 잡는다(`PWD`, `OLDPWD` 는 작업 폴더).
fn secret_env(name: &str) -> bool {
    name.split('_').any(|p| SECRET_PIECES.contains(&p))
        || name.ends_with("PASSWORD")
        || name.ends_with("PASSWD")
        || (name.ends_with("PWD") && name != "PWD" && name != "OLDPWD")
}

static ENV_ASSIGN: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"\b((?:export\s+)?([A-Z][A-Z0-9_]*)=){VALUE}")));
static SECRET_FLAG: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(r"(--(?:password|token|secret|auth-token|client-secret|api-key)(?:=|\s+)){VALUE}"))
});
static MYSQL_P: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(\bmysql(?:dump|admin)?\b[^;&|\n]*?\s-p){VALUE}")));
static CURL_USER: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(\bcurl\b[^;&|\n]*?\s(?:-u\s*|--user(?:=|\s+))["']?[^\s:"']+:)[^\s"']+"#));
/// 포트 뒤의 경로(`localhost:5173/@vite`)는 비밀번호가 아니다. 사용자 이름은 비어도 되고(`redis://:pw@host`), 비밀번호는 마지막 `@` 까지.
static URL_CRED: LazyLock<Regex> = LazyLock::new(|| re(r#"(://[^\s/@:"']*:)(?![0-9]{1,5}/)[^\s"']*@"#));
static AUTH_HEADER: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?i)(["']?authorization["']?[ \t]*[:=][ \t]*["']?)[^"'\n]+"#));
static BEARER: LazyLock<Regex> = LazyLock::new(|| re(r#"(?i)(\bBearer\s+)[^\s"']+"#));
static PEM: LazyLock<Regex> = LazyLock::new(|| re(r"-----BEGIN [A-Z0-9 ]*-----(?s:.*?)(?:-----END [A-Z0-9 ]*-----|$)"));
static KEY_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\b(?:sk-[A-Za-z0-9_\-]{16,}|gh[opsur]_[A-Za-z0-9]{16,}|github_pat_[A-Za-z0-9_]{16,}|glpat-[A-Za-z0-9_\-]{16,}|AIza[0-9A-Za-z_\-]{16,}|xox[abp]-[A-Za-z0-9\-]{8,}|AKIA[0-9A-Z]{16})")
});

/// 명령 글 가림: 비밀 같은 환경변수 대입, 비밀 플래그 값, mysql 의 `-p값`, curl 의 `-u 사용자:비밀`, 그리고 고신뢰 모양.
pub fn redact_command(cmd: &str) -> String {
    let s = ENV_ASSIGN.replace_all(cmd, |c: &Captures<'_, str>| {
        if secret_env(&c[2]) { format!("{}{MASK}", &c[1]) } else { c[0].to_string() }
    });
    let mask1 = format!("${{1}}{MASK}");
    let s = SECRET_FLAG.replace_all(&s, mask1.as_str()).into_owned();
    let s = MYSQL_P.replace_all(&s, mask1.as_str()).into_owned();
    let s = CURL_USER.replace_all(&s, mask1.as_str()).into_owned();
    redact_common(&s)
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

/// 명령 글과 코드 줄이 같이 쓰는 고신뢰 모양 가림.
pub fn redact_common(text: &str) -> String {
    let s = PEM.replace_all(text, MASK);
    let s = shapes(&s);
    match by_line(&s, |line, hits| known_keys(line, hits)) {
        Cow::Owned(out) => out,
        Cow::Borrowed(_) => s,
    }
}

fn shapes(text: &str) -> String {
    let mask1 = format!("${{1}}{MASK}");
    let s = URL_CRED.replace_all(text, format!("${{1}}{MASK}@").as_str()).into_owned();
    let s = AUTH_HEADER.replace_all(&s, mask1.as_str()).into_owned();
    let s = BEARER.replace_all(&s, mask1.as_str()).into_owned();
    KEY_PREFIX.replace_all(&s, MASK).into_owned()
}

/// 코드 줄 가림(2절 표의 "코드 줄"과 "두 곳 모두").
pub fn redact_code(line: &str) -> String {
    assigned(&redact_common(line), |name, v| {
        secret_name(name) == Some(true) || (secret_name(name) == Some(false) && v.chars().count() >= 16 && !v.chars().any(char::is_whitespace))
    })
}

/// 이름이 비밀을 뜻하는가. 비밀번호와 secret 은 참, 다른 뜻으로도 흔한 key 와 token 은 거짓.
fn secret_name(name: &str) -> Option<bool> {
    let pieces = name_pieces(name);
    let has = |words: &[&str]| pieces.iter().any(|p| words.contains(&p.as_str()));
    if has(&["password", "passwd", "secret"]) {
        return Some(true);
    }
    has(&["key", "token", "apikey", "pat"]).then_some(false)
}

/// 따옴표로 싼 값을 넣는 자리에서 `secret(이름, 값)` 이면 값을 가린다.
fn assigned(line: &str, secret: impl Fn(&str, &str) -> bool) -> String {
    ASSIGN
        .replace_all(line, |c: &Captures<'_, str>| {
            let whole = c.get(0).expect("match");
            let Some(value) = (4..=7).find_map(|i| c.get(i)) else { return whole.as_str().to_string() };
            let name = (1..=3).find_map(|i| c.get(i)).map_or("", |m| m.as_str());
            if !secret(name, value.as_str()) {
                return whole.as_str().to_string();
            }
            let at = whole.start();
            format!("{}{MASK}{}", &line[at..value.start()], &line[value.end()..whole.end()])
        })
        .into_owned()
}

// ───────── 서비스별 키 모양 ─────────

struct Rule {
    entropy: f64,
    pattern: &'static str,
    /// 원본이 Go 정규식이라 ASCII `\b` 를 읽는 엔진을 바로 쓴다.
    regex: OnceLock<regex::Regex>,
}

struct Rules {
    rules: Vec<Rule>,
    /// 줄에 이 말이 있을 때만 정규식을 돌린다. 값은 규칙 번호, `NAMED` 는 이름과 명령을 보는 가림.
    words: AhoCorasick,
    of_word: Vec<Vec<usize>>,
}

const NAMED: usize = usize::MAX;
const NAMED_WORDS: [&str; 13] = ["sk-", "passw", "pwd", "secret", "key", "token", "_pat", "credential", "authorization", "bearer", "://", "mysql", "curl"];

static RULES: LazyLock<Rules> = LazyLock::new(|| {
    let mut rules = Vec::new();
    let mut index: HashMap<&str, Vec<usize>> = NAMED_WORDS.into_iter().map(|w| (w, vec![NAMED])).collect();
    for line in include_str!("secret-rules.tsv").lines().filter(|l| !l.starts_with('#')) {
        let mut fields = line.splitn(4, '\t').skip(1);
        let (Some(entropy), Some(words), Some(pattern)) = (fields.next(), fields.next(), fields.next()) else { continue };
        for word in words.split(' ') {
            index.entry(word).or_default().push(rules.len());
        }
        rules.push(Rule { entropy: entropy.parse().unwrap_or(0.0), pattern, regex: OnceLock::new() });
    }
    let (words, of_word): (Vec<&str>, Vec<Vec<usize>>) = index.into_iter().unzip();
    let words = AhoCorasick::builder().ascii_case_insensitive(true).build(words).expect("keywords");
    Rules { rules, words, of_word }
});

/// 글자마다의 섀넌 엔트로피(비트). `xxxxxxxx` 같은 자리표시를 거른다.
fn entropy(text: &str) -> f64 {
    let mut counts: HashMap<char, f64> = HashMap::new();
    text.chars().for_each(|c| *counts.entry(c).or_default() += 1.0);
    let n = counts.values().sum::<f64>();
    counts.values().map(|k| -(k / n) * (k / n).log2()).sum()
}

/// 찾을 말이 든 줄만 `f(줄, 걸린 규칙들)` 로 바꾼다. 아무것도 바뀌지 않으면 빌린 글 그대로다.
fn by_line(text: &str, f: impl Fn(&str, &[usize]) -> String) -> Cow<'_, str> {
    let mut out = String::new();
    let mut done = 0;
    let mut hits = RULES.words.find_overlapping_iter(text).peekable();
    while let Some(first) = hits.next() {
        let start = text[..first.start()].rfind('\n').map_or(0, |i| i + 1);
        let end = text[first.end()..].find('\n').map_or(text.len(), |i| first.end() + i);
        let mut found = RULES.of_word[first.pattern()].clone();
        while let Some(hit) = hits.next_if(|h| h.start() < end) {
            found.extend(&RULES.of_word[hit.pattern()]);
        }
        found.sort_unstable();
        found.dedup();
        let line = &text[start..end];
        // 근거 틀의 머리에는 우리가 쓴 해시와 key 가 있다.
        if line.starts_with("<!-- docent-source ") {
            continue;
        }
        let masked = f(line, &found);
        if masked != line {
            out.push_str(&text[done..start]);
            out.push_str(&masked);
            done = end;
        }
    }
    if done == 0 && out.is_empty() {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[done..]);
    Cow::Owned(out)
}

fn known_keys(line: &str, hits: &[usize]) -> String {
    let mut line = line.to_string();
    for rule in hits.iter().filter(|&&i| i != NAMED).map(|&i| &RULES.rules[i]) {
        let regex = rule.regex.get_or_init(|| regex::Regex::new(rule.pattern).expect("rule"));
        let spans: Vec<_> = regex
            .captures_iter(&line)
            .filter_map(|c| (1..c.len()).find_map(|i| c.get(i).filter(|m| !m.as_str().is_empty())).or(c.get(0)))
            .filter(|m| m.as_str() != MASK && entropy(m.as_str()) >= rule.entropy)
            .map(|m| m.range())
            .collect();
        for span in spans.into_iter().rev() {
            line.replace_range(span, MASK);
        }
    }
    line
}

// ───────── 전사와 카드 ─────────

/// JSON 글 안의 `\"이름\": \"값\"`.
static ESCAPED: LazyLock<Regex> = LazyLock::new(|| re(r#"([A-Za-z_$][\w$.\-]*)(\\"\s*[:=]\s*\\")([^"\\]+)"#));
/// 따옴표 없는 `이름: 값`, `이름=값`(`.env`, YAML).
static BARE: LazyLock<Regex> = LazyLock::new(|| re(r#"([A-Za-z_][\w.\-]*)(["']?\s*[:=]\s*)([^\s"'`,;(){}<>\[\]\\]{4,})([(\[]?)"#));

/// 전사에서 가릴 값인가. 코드 줄보다 좁다: 화면 문구나 변수 참조까지 가리면 설명할 것이 사라진다.
fn literal_secret(strong: bool, v: &str) -> bool {
    let has = |f: fn(char) -> bool| v.chars().any(f);
    let reference = v.starts_with(['$', '<', '{', '%', '*']) || v.contains("${") || v.contains("env.") || v.contains("environ");
    let plain = v.is_ascii() && !has(char::is_whitespace) && !reference;
    plain && if strong { v.len() >= 4 } else { v.len() >= 16 && has(|c| c.is_ascii_digit()) && has(|c| c.is_ascii_alphabetic()) }
}

/// 전사 속 명령의 비밀 플래그. 명령이 JSON 글 안에 있으면 바로 뒤의 따옴표는 값이 아니라 JSON 의 것이라, 값 하나에서 멈춘다. 닫는 따옴표가 없으면 줄 끝까지 가린다.
static FLAG_IN_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(--(?:password|token|secret|auth-token|client-secret|api-key)(?:=|\s+)|\bmysql(?:dump|admin)?\b[^;&|\n]*?\s-p)",
        r#"(?:\\"(?:[^"\\]|\\\\\\"|\\[^"])*(?:\\")?|"(?:[^"\\]|\\.)*"?|'[^']*'?|(?:[^\s;&|"'\\]|\\[^\s"'])+)"#
    ))
});

/// 인증 머리의 값처럼 생긴 낱말. 보통 낱말(`authentication`)과는 숫자, 가운데 대문자, 끝의 `=` 로 가른다.
fn credential(v: &str) -> bool {
    let mixed = v.ends_with('=') || v.chars().any(|c| c.is_ascii_digit()) || v.chars().skip(1).any(|c| c.is_ascii_uppercase());
    v.is_ascii() && !v.starts_with(['$', '<', '{', '*']) && (v.len() >= 20 || (v.len() >= 8 && mixed))
}

fn named(line: &str) -> String {
    let mask1 = format!("${{1}}{MASK}");
    // 명령에서는 뒤에 오는 말을 모두 가리지만, 전사에는 "Bearer 토큰을 넣어요" 같은 글도 있다. 값처럼 생긴 것만 가린다.
    let only = |s: &str, regex: &Regex, value: fn(&str) -> bool| {
        let mask = |c: &Captures<'_, str>| if value(&c[0][c[1].len()..]) { format!("{}{MASK}", &c[1]) } else { c[0].to_string() };
        regex.replace_all(s, mask).into_owned()
    };
    let s = only(line, &FLAG_IN_TEXT, |v| v.starts_with(['"', '\'', '\\']) || (v.is_ascii() && !v.starts_with(['-', '$', '<', '['])));
    let s = CURL_USER.replace_all(&s, mask1.as_str()).into_owned();
    let s = URL_CRED.replace_all(&s, format!("${{1}}{MASK}@").as_str()).into_owned();
    let s = only(&s, &AUTH_HEADER, |v| {
        let mut words = v.split_whitespace();
        let first = words.next().unwrap_or_default();
        if ["basic", "bearer", "token", "digest"].contains(&first.to_lowercase().as_str()) { words.next().is_some_and(credential) } else { credential(first) }
    });
    let s = only(&s, &BEARER, credential);
    let s = KEY_PREFIX.replace_all(&s, MASK).into_owned();
    let s = assigned(&s, |name, v| secret_name(name).is_some_and(|strong| literal_secret(strong, v)));
    let s = ESCAPED.replace_all(&s, |c: &Captures<'_, str>| {
        if secret_name(&c[1]).is_some_and(|strong| literal_secret(strong, &c[3])) { format!("{}{}{MASK}", &c[1], &c[2]) } else { c[0].to_string() }
    });
    // 따옴표가 없으면 코드의 타입(`password: string`)과 헷갈린다. 숫자가 있는 값만, 대문자 환경변수는 숫자 없이도.
    BARE.replace_all(&s, |c: &Captures<'_, str>| {
        let env = c[1].chars().all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_') && c[2].trim() == "=";
        let strong = secret_name(&c[1]).or((env && secret_env(&c[1])).then_some(true));
        let value = c[3].chars().any(|ch| ch.is_ascii_digit()) || env;
        if c[4].is_empty() && value && strong.is_some_and(|strong| literal_secret(strong, &c[3])) { format!("{}{}{MASK}", &c[1], &c[2]) } else { c[0].to_string() }
    })
    .into_owned()
}

/// 전사, 카드, 제목 가림. 바꿀 것이 없으면 빌린 글 그대로다.
pub fn redact_text(text: &str) -> Cow<'_, str> {
    let line = |line: &str, hits: &[usize]| {
        let line = known_keys(line, hits);
        if hits.last() == Some(&NAMED) { named(&line) } else { line }
    };
    if !text.contains("-----BEGIN ") {
        return by_line(text, line);
    }
    let text = KEY_BLOCK.replace_all(text, MASK);
    Cow::Owned(by_line(&text, line).into_owned())
}

/// 여러 줄 키. 끝 줄이 없으면(잘린 출력) 키 본문처럼 생긴 줄까지만. 근거 틀을 넘지 않게 `<` 에서 멈춘다.
static KEY_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    re(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY[A-Z ]*-----(?:[A-Za-z0-9+/=:,|→\s\\-]*?-----END [A-Z0-9 ]*-----|(?:(?:\s|\\n|[0-9]+[:|→])*[A-Za-z0-9+/=]{16,})*)")
});

/// 전사 markdown 가림. 근거 틀은 본문이 바뀌면 길이와 해시도 새로 쓴다.
pub fn redact_transcript(md: String) -> String {
    if matches!(redact_text(&md), Cow::Borrowed(_)) {
        return md;
    }
    rewrite_frames(&md, redact_text)
}

/// 사건 카드 하나. 글과 선택지를 가린다.
pub fn redact_event(mut ev: JsValue) -> JsValue {
    redact_fields(&mut ev, &["text"]);
    if let Some(mut options) = ev.get("options").as_array().cloned()
        && let JsValue::Object(o) = &mut ev
    {
        options.iter_mut().for_each(|option| redact_fields(option, &["label", "description"]));
        o.set("options", JsValue::Array(options));
    }
    ev
}

/// 객체의 글 항목들을 가린다.
pub fn redact_fields(value: &mut JsValue, names: &[&str]) {
    for name in names {
        let Some(text) = value.get(name).as_str().map(|text| text.to_utf8_lossy()) else { continue };
        if let Cow::Owned(masked) = redact_text(&text)
            && let JsValue::Object(o) = value
        {
            o.set(name, JsValue::str(&masked));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_command_masks_secrets() {
        let cases = [
            ("AWS_SECRET_ACCESS_KEY=abc123xyz aws s3 ls", "AWS_SECRET_ACCESS_KEY=*** aws s3 ls"),
            ("export GH_PAT=foo123 && gh repo list", "export GH_PAT=*** && gh repo list"),
            (r#"PASSWORD="a b c" ./run.sh"#, "PASSWORD=*** ./run.sh"),
            ("login --password hunter2 --user me", "login --password *** --user me"),
            ("cli --token=abc.def deploy", "cli --token=*** deploy"),
            ("git clone https://user:pass@host/repo.git", "git clone https://user:***@host/repo.git"),
            ("mysql -u root -phunter2 db", "mysql -u root -p*** db"),
            ("curl -H 'Authorization: Bearer abc.def' x", "curl -H 'Authorization: ***' x"),
            ("echo ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "echo ***"),
            ("AKIAABCDEFGHIJKLMNOP is the id", "*** is the id"),
            // M1: Authorization 따옴표 값, 사용자 없는 URL, 소문자 bearer.
            (r#"curl -H "Authorization":"Basic dXNlcjpwYXNz" x"#, r#"curl -H "Authorization":"***" x"#),
            (r#"node -e 'fetch(u,{headers:{Authorization: "Basic abc"}})'"#, r#"node -e 'fetch(u,{headers:{Authorization: "***"}})'"#),
            (r#"curl -H 'Authorization: "Basic abc"' x"#, r#"curl -H 'Authorization: "***"' x"#),
            ("redis-cli -u redis://:s3cretpw@localhost:6379", "redis-cli -u redis://:***@localhost:6379"),
            ("curl -H 'X-Auth: bearer zzz' x", "curl -H 'X-Auth: bearer ***' x"),
            // L1: 따옴표 값 통째로, URL 비밀번호는 마지막 @ 까지.
            (r#"PASSWORD="a\"b c" ./run.sh"#, "PASSWORD=*** ./run.sh"),
            (r#"DB_PASSWORD=abc"d e f" ./run.sh"#, "DB_PASSWORD=*** ./run.sh"),
            ("mysql -uroot -p'pass word' db", "mysql -uroot -p*** db"),
            (r#"mysql -uroot -p"pass word" db"#, "mysql -uroot -p*** db"),
            ("psql postgres://app:p@ss/w0rd@db/app", "psql postgres://app:***@db/app"),
            // L11: 끝이 붙은 비밀번호 변수, curl -u, 비밀 플래그, 키 접두.
            ("PGPASSWORD=pw1 psql", "PGPASSWORD=*** psql"),
            ("MYSQL_PWD=pw2 mysql", "MYSQL_PWD=*** mysql"),
            ("curl -u admin:pw3 https://x", "curl -u admin:*** https://x"),
            ("curl --user admin:pw3 https://x", "curl --user admin:*** https://x"),
            ("cli --auth-token t1 --client-secret=s1 --api-key k1", "cli --auth-token *** --client-secret=*** --api-key ***"),
            ("echo ghs_ABCDEFGHIJKLMNOPQRST ghu_ABCDEFGHIJKLMNOPQRST ghr_ABCDEFGHIJKLMNOPQRST", "echo *** *** ***"),
            ("echo glpat-ABCDEFGHIJKLMNOPQRST", "echo ***"),
        ];
        for (input, want) in cases {
            assert_eq!(redact_command(input), want, "{input}");
        }
    }

    #[test]
    fn redact_command_keeps_plain_text() {
        for keep in [
            "PATH=/usr/bin npm test",
            "path = x",
            "pattern: /a/",
            r#""key": "id""#,
            "const token = lexer.next()",
            "mysql -u root -p db",
            "MONKEY=banana make",
            "git push origin rust",
            "PWD=/tmp ls",
            "OLDPWD=/tmp ls",
        ] {
            assert_eq!(redact_command(keep), keep);
        }
    }

    /// 규칙이 모두 이 정규식 엔진에서 읽힌다.
    #[test]
    fn every_rule_compiles() {
        assert!(RULES.rules.len() > 300);
        for rule in &RULES.rules {
            regex::Regex::new(rule.pattern).unwrap_or_else(|e| panic!("{}: {e}", rule.pattern));
        }
    }

    #[test]
    fn transcript_text_masks_secrets_from_files_and_json() {
        let stripe = format!("sk_{}_{}", "live", "4eC39HqLyjWDarjtT1zdp7dc");
        for (line, want) in [
            ("DB_PASSWORD=correcthorse", "DB_PASSWORD=***"),
            ("  12→API_TOKEN=ab12cd34ef56ab78", "  12→API_TOKEN=***"),
            ("password: hunter22", "password: ***"),
            ("-H 'Authorization: Bearer abcd1234efgh'", "-H 'Authorization: ***'"),
            ("sk-abcdefgh0123456789abcdef", "***"),
            ("Authorization: Basic dXNlcjpwYXNz", "Authorization: ***"),
            (r#"{"command":"mysql -u root -phunter2","cwd":"/w"}"#, r#"{"command":"mysql -u root -p***","cwd":"/w"}"#),
            ("Authorization: Bearer 7abcdefghij", "Authorization: ***"),
            (r#"cli --password "C:\secrets\""#, "cli --password ***"),
            ("cli --password 'unfinished pw", "cli --password ***"),
            (r#"cli --password "비번 그리고 --token abc"#, "cli --password ***"),
            ("--password 옵션 뒤의 --token hunter2", "--password 옵션 뒤의 --token ***"),
            (r#"{"command":"cli --password ab\\cd1 run"}"#, r#"{"command":"cli --password *** run"}"#),
            (r#"{"command":"cli --password \"ab\\\"cd\" run"}"#, r#"{"command":"cli --password *** run"}"#),
            (r#"{"command":"cli --token \"abc def\" run"}"#, r#"{"command":"cli --token *** run"}"#),
            ("postgres://app:pw1@db/app", "postgres://app:***@db/app"),
            (r#"{"command":"login --password hunter2"}"#, r#"{"command":"login --password ***"}"#),
            (r#""body":"{\"client_secret\":\"abcd1234\"}""#, r#""body":"{\"client_secret\":\"***\"}""#),
            (r#"const dbPassword = "hunter2";"#, r#"const dbPassword = "***";"#),
            (&format!("결제 키는 {stripe}예요"), "결제 키는 ***예요"),
        ] {
            assert_eq!(redact_text(line), want, "{line}");
            assert_eq!(redact_text(want), want, "두 번 가려도 같다");
        }
        let pem = "앞\n-----BEGIN PRIVATE KEY-----\n1:MIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n2:MIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n뒤 설명";
        assert_eq!(redact_text(pem), "앞\n***\n뒤 설명");
    }

    /// 설명에 필요한 코드와 글은 그대로 둔다.
    #[test]
    fn transcript_text_keeps_ordinary_code() {
        for line in [
            "password: string;",
            "const token = lexer.next2();",
            "const apiKey = process.env.STRIPE_KEY_2;",
            r#""settings.password.title": "비밀번호를 입력하세요""#,
            r#"key: "settings.archive.title.long""#,
            "Bearer 토큰을 헤더에 넣어요",
            "uses a bearer token for auth",
            "Authorization: Basic authentication is required",
            "Authorization: 헤더가 없으면 401을 돌려줘요",
            "--password 옵션을 추가했어요",
            "http://localhost:5173/@vite/client",
            "http://localhost:3000/login?email=a@b.com",
            "max_tokens: 200000",
            "PASSWORD=$DB_PASSWORD",
            "비밀번호와 토큰을 확인하는 코드를 고쳤어요.",
            "-----BEGIN PRIVATE KEY----- 로 시작하는 파일은 읽지 않는다",
        ] {
            assert_eq!(redact_text(line).replace("***", "-----BEGIN PRIVATE KEY-----"), line);
        }
    }

    /// 가린 전사에서도 근거 틀이 모두 살아 있다.
    #[test]
    fn redacted_transcript_keeps_evidence_frames() {
        let path = format!("{}/tests/data/claude/fx-claude-1.jsonl", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(&path).unwrap();
        let text = text.replacen("세션 만료", "DB_PASSWORD=hunter2 세션 만료", 1);
        let md = crate::Host::Claude.transcript(&text, &path).unwrap();
        assert!(md.contains("hunter2"));
        let masked = redact_transcript(md.clone());
        assert!(!masked.contains("hunter2") && masked.contains("DB_PASSWORD=*** 세션 만료"));
        let frames = |md: &str| docent_core::evidence::frames(md).len();
        assert_eq!(frames(&masked), frames(&md));
    }
}

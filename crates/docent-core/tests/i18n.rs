//! 언어팩 카탈로그와 언어 정하기 시험(ADR 0095 5절).
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use docent_core::conversations::{EXPLAIN_ACTIONS, FOLLOWUP_ACTIONS, answer_meta_in, source_label_in};
use docent_core::dialogue::{EVENT_REQUEST, action_of};
use docent_core::i18n::{Lang, catalog, fill, initial_language, locale_compare, parse_apple_languages, short_time, t, t_with, tn};
use docent_core::js::{JsValue, parse, stringify};
use fancy_regex::Regex;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn keys(lang: Lang) -> BTreeSet<&'static str> {
    catalog(lang).keys().map(String::as_str).collect()
}

fn placeholders(text: &str) -> BTreeSet<String> {
    let re = Regex::new(r"\{([A-Za-z0-9_]+)\}").unwrap();
    re.captures_iter(text).map(|c| c.unwrap()[1].to_string()).collect()
}

/// 화면 글을 검사하는 Rust 소스(ADR 0095 5절 "한글 리터럴 잔존"): `crates/docent-core/src` 전체(L1), `crates/docent-server/src` 전체(L2b, 텔레그램은 L4),
/// `crates/docent-tui/src` 전체(L4), `crates/docent-app/src` 와 `crates/docent/src`(L5). 저장소 기준 경로, 이름순.
fn screen_sources() -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path.strip_prefix(root()).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(&root().join("crates/docent-core/src"), &mut out);
    walk(&root().join("crates/docent-server/src"), &mut out);
    walk(&root().join("crates/docent-tui/src"), &mut out);
    walk(&root().join("crates/docent-app/src"), &mut out);
    walk(&root().join("crates/docent/src"), &mut out);
    out.sort();
    out
}
const JS_SOURCES: [&str; 2] = ["app/conversations.mjs", "app/session-view.mjs"];
/// 웹 화면 내장 파일과 Markdown 번들 소스(L3). 잔존 검사는 리터럴 대신 주석을 뺀 줄로 한다(`web_hangul_lines`).
const WEB_SOURCES: [&str; 10] = ["app/index.html", "app/markdown.jsx", "app/mobile.css", "app/mobile.mjs", "app/offline.html", "app/relay-crypto.mjs", "app/relay-transport.mjs", "app/session-client.mjs", "app/sw.js", "app/transport.mjs"];
/// 웹 모듈 중 ko 글 묶음(`const KO = {`)을 둔 파일. 표는 카탈로그 ko 와 대조한다.
const WEB_KO_TABLES: [&str; 2] = ["app/session-client.mjs", "app/transport.mjs"];

/// 웹 파일에서 주석(`/* */`, `<!-- -->`, 줄 끝 `//`)과 `const KO = {` 표를 뺀 뒤 한글 든 줄(앞뒤 빈칸 제거).
fn web_hangul_lines(src: &str) -> Vec<String> {
    let mut text = src.to_string();
    for (pattern, with) in [(r"/\*[\s\S]*?\*/", ""), (r"<!--[\s\S]*?-->", ""), (r"(?m)(^|[\s;,{}()])//[^\n]*", "$1"), (r"\nconst KO = \{\n[\s\S]*?\n\};", "\n")] {
        text = Regex::new(pattern).unwrap().replace_all(&text, with).into_owned();
    }
    text.lines().filter(|l| hangul(l)).map(|l| l.trim().to_string()).collect()
}

/// Rust 소스의 문자열 리터럴 본문(소스 그대로, 이스케이프를 풀지 않음). 주석과 `#[cfg(test)]` 아래는 뺀다.
fn rust_literals(src: &str) -> Vec<String> {
    let src = src.split("#[cfg(test)]").next().unwrap_or("");
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '\'' => {
                // 글자 리터럴('x', '\n', '\u{..}')은 건너뛰고 수명 표시('a)는 그대로 둔다.
                let close = chars[i + 1..].iter().take(12).position(|&c| c == '\'');
                match close {
                    Some(n) if chars[i + 1] == '\\' || n == 1 => i += n + 2,
                    _ => i += 1,
                }
            }
            'r' if matches!(chars.get(i + 1), Some('"' | '#')) && (i == 0 || !chars[i - 1].is_alphanumeric() && chars[i - 1] != '_') => {
                let hashes = chars[i + 1..].iter().take_while(|&&c| c == '#').count();
                let start = i + 2 + hashes;
                let close: String = std::iter::once('"').chain(std::iter::repeat_n('#', hashes)).collect();
                let rest: String = chars[start..].iter().collect();
                let end = rest.find(&close).expect("closed raw string");
                out.push(rest[..end].to_string());
                i = start + rest[..end].chars().count() + close.chars().count();
            }
            '"' => {
                let mut j = i + 1;
                while chars[j] != '"' {
                    j += if chars[j] == '\\' { 2 } else { 1 };
                }
                out.push(chars[i + 1..j].iter().collect());
                i = j + 1;
            }
            _ => i += 1,
        }
    }
    out
}

fn hangul(text: &str) -> bool {
    text.chars().any(|c| ('가'..='힣').contains(&c))
}

#[test]
fn the_three_catalogs_have_the_same_keys_and_no_empty_values() {
    let ko = keys(Lang::Ko);
    assert!(!ko.is_empty());
    for lang in Lang::ALL {
        assert_eq!(keys(lang), ko, "{}", lang.tag());
        for (key, value) in catalog(lang) {
            assert!(!value.trim().is_empty(), "{} {key}", lang.tag());
        }
    }
}

#[test]
fn en_and_zh_values_have_no_hangul_and_no_forbidden_marks() {
    for lang in [Lang::En, Lang::ZhCn] {
        for (key, value) in catalog(lang) {
            assert!(!hangul(value), "{} {key}: {value}", lang.tag());
            assert!(!value.contains(['\u{00B7}', '\u{2014}', '\u{30FB}', '\u{2027}']), "{} {key}: {value}", lang.tag());
        }
    }
}

#[test]
fn placeholders_match_across_languages() {
    for (key, value) in catalog(Lang::Ko) {
        for lang in [Lang::En, Lang::ZhCn] {
            assert_eq!(placeholders(&catalog(lang)[key]), placeholders(value), "{} {key}", lang.tag());
        }
    }
}

#[test]
fn keys_named_in_code_exist_and_plural_keys_have_both_forms() {
    let ko = catalog(Lang::Ko);
    let sections: HashSet<&str> = ko.keys().filter_map(|k| k.split('.').next()).collect();
    let key_like = Regex::new(r"^[a-z]+(?:\.[a-z0-9_]+)+$").unwrap();
    // 첫 인자는 이름이나 한 겹 괄호를 쓴 식(`lang`, `store.lang()`, `(self.lang)()`).
    let plural_call = Regex::new(r#"\btn\(\s*(?:[^,()]|\([^()]*\))+,\s*"([^"]+)""#).unwrap();
    let sources: Vec<(String, String)> = screen_sources().into_iter().map(|p| (read(&p), p)).collect();
    let mut named = BTreeSet::new();
    let mut plural = BTreeSet::new();
    for (src, path) in &sources {
        // 서버 소스는 파일 이름(`app.dmg`) 같은 글이 섞이므로 서버 글 구역(`server.`, `live.`, 텔레그램 `tg.`)의 글만 키로 본다.
        // CLI 와 앱 소스도 같은 까닭(`server.log`, `config.json`)으로 자기 구역(`cli.`, `mac.`)과 제품 이름(`app.`)만 본다.
        let server = path.starts_with("crates/docent-server/");
        let shell = path.starts_with("crates/docent/") || path.starts_with("crates/docent-app/");
        named.extend(rust_literals(src).into_iter().filter(|l| {
            if server {
                l.starts_with("server.") || l.starts_with("live.") || l.starts_with("tg.")
            } else if shell {
                l.starts_with("cli.") || l.starts_with("mac.") || l.starts_with("app.")
            } else {
                true
            }
        }));
        for call in plural_call.captures_iter(src.as_str()) {
            let key = call.unwrap()[1].to_string();
            for lang in Lang::ALL {
                for form in ["one", "other"] {
                    assert!(catalog(lang).contains_key(&format!("{key}.{form}")), "{path}: {} {key}.{form}", lang.tag());
                }
            }
            plural.insert(key);
        }
    }
    for path in JS_SOURCES {
        let src = read(path);
        named.extend(Regex::new(r#""([^"\n]*)""#).unwrap().captures_iter(src.as_str()).map(|c| c.unwrap()[1].to_string()));
    }
    let mut checked = 0;
    for key in named.iter().filter(|k| key_like.is_match(k).unwrap() && sections.contains(k.split('.').next().unwrap())) {
        checked += 1;
        // 복수형 밑키(`.one`, `.other` 만 있는 키)는 `tn` 으로 부를 때만 있다고 본다.
        assert!(ko.contains_key(key) || (plural.contains(key) && ko.contains_key(&format!("{key}.one"))), "missing catalog key {key}");
    }
    assert!(checked > 30, "{checked}");
    // `t`, `t_with`, JS `ui.t` 로 부르는 키는 카탈로그에 그 이름 그대로 있어야 한다(복수형 밑키나 `.one` 을 `t` 로 부르면 화면에 키 글자가 나온다).
    let rust_t = Regex::new(r#"\bt(?:_with)?\(\s*(?:[^,()]|\([^()]*\))+,\s*"([^"]+)""#).unwrap();
    let js_t = Regex::new(r#"\.t\(\s*"([^"]+)""#).unwrap();
    let calls = sources
        .iter()
        .map(|(src, path)| (src.split("#[cfg(test)]").next().unwrap().to_string(), path.as_str(), &rust_t))
        .chain(JS_SOURCES.iter().map(|&path| (read(path), path, &js_t)));
    let mut direct = 0;
    for (src, path, re) in calls {
        for call in re.captures_iter(src.as_str()) {
            let key = call.unwrap()[1].to_string();
            direct += 1;
            assert!(ko.contains_key(&key), "{path} calls {key} with t (plural keys need tn)");
        }
    }
    assert!(direct > 20, "{direct}");
}

/// 공유 JS 모듈의 기본(ko) 글 묶음은 카탈로그 ko 와 같다.
#[test]
fn shared_js_ko_tables_match_the_catalog() {
    let entry = Regex::new(r#"^\t"([^"]+)": "((?:[^"\\]|\\.)*)",$"#).unwrap();
    for path in JS_SOURCES.iter().chain(&WEB_KO_TABLES) {
        let src = read(path);
        let start = src.find("const KO = {\n").expect("KO table") + "const KO = {\n".len();
        let body = &src[start..start + src[start..].find("\n};").unwrap()];
        for line in body.lines() {
            let caps = entry.captures(line).unwrap().unwrap_or_else(|| panic!("{path}: {line}"));
            assert_eq!(Some(&caps[2].to_string()), catalog(Lang::Ko).get(&caps[1]), "{path} {}", &caps[1]);
        }
    }
}

/// 소스의 한글 리터럴은 허용 목록(`app/i18n/keep-ko.txt`, `경로<TAB>리터럴`)에 그 파일 것으로 있어야 하고, 목록의 줄은 모두 소스에 있어야 한다.
/// 웹 파일은 리터럴 대신 주석을 뺀 줄이다. `경로<TAB>*` 는 그 파일 통째 예외다.
#[test]
fn hangul_literals_in_screen_sources_are_allowlisted_per_file() {
    let list = read("app/i18n/keep-ko.txt");
    let allow: BTreeSet<(&str, &str)> = list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split_once('\t').unwrap_or_else(|| panic!("keep-ko.txt 줄은 경로<TAB>리터럴: {l}")))
        .collect();
    let mut found = BTreeSet::new();
    let mut stray = Vec::new();
    let units = screen_sources()
        .into_iter()
        .map(|path| {
            let literals = rust_literals(&read(&path));
            (path, literals)
        })
        .chain(WEB_SOURCES.iter().map(|&path| (path.to_string(), web_hangul_lines(&read(path)))));
    for (path, literals) in units {
        if allow.contains(&(path.as_str(), "*")) {
            found.insert((path.clone(), "*".to_string()));
            continue;
        }
        for literal in literals.into_iter().filter(|l| hangul(l)) {
            if !allow.contains(&(path.as_str(), literal.as_str())) {
                stray.push(format!("{path}\t{literal}"));
            }
            found.insert((path.clone(), literal));
        }
    }
    assert!(stray.is_empty(), "카탈로그로 옮기거나 keep-ko.txt 에 넣을 한글 리터럴:\n{}", stray.join("\n"));
    let dead: Vec<String> = allow.iter().filter(|(p, l)| !found.contains(&(p.to_string(), l.to_string()))).map(|(p, l)| format!("{p}\t{l}")).collect();
    assert!(dead.is_empty(), "소스에 없는 keep-ko.txt 줄:\n{}", dead.join("\n"));
}

/// 웹 화면이 부르는 키(`{{t:키}}`, `t("키")`, `tn("키", …)`)는 카탈로그에 있다. `tn` 의 키는 `.one`, `.other` 가 세 언어에 다 있다.
#[test]
fn web_keys_exist_in_the_catalog() {
    let direct = Regex::new(r#"\{\{t:([a-z0-9_.]+)\}\}|\bt\(\s*"([^"]+)""#).unwrap();
    let plural = Regex::new(r#"\btn\(\s*"([^"]+)""#).unwrap();
    let mut checked = 0;
    for path in WEB_SOURCES {
        let src = read(path);
        for caps in direct.captures_iter(src.as_str()) {
            let caps = caps.unwrap();
            let key = caps.get(1).or_else(|| caps.get(2)).unwrap().as_str();
            checked += 1;
            assert!(catalog(Lang::Ko).contains_key(key), "{path} calls {key} with t (plural keys need tn)");
        }
        for caps in plural.captures_iter(src.as_str()) {
            let key = &caps.unwrap()[1];
            for lang in Lang::ALL {
                for form in ["one", "other"] {
                    assert!(catalog(lang).contains_key(&format!("{key}.{form}")), "{path}: {} {key}.{form}", lang.tag());
                }
            }
        }
    }
    assert!(checked > 300, "{checked}");
}

/// 공유 JS 모듈(`app/conversations.mjs`)이 세 언어에서 Rust 와 같은 글과 행동 id 를 낸다.
#[test]
fn shared_js_matches_rust_in_every_language() {
    let prompts: Vec<&str> = EVENT_REQUEST.iter().copied().chain(EXPLAIN_ACTIONS.iter().map(|a| a.prompt)).chain(FOLLOWUP_ACTIONS.iter().map(|a| a.prompt)).collect();
    let mut questions: Vec<String> = prompts.iter().map(|p| p.to_string()).collect();
    questions.extend([format!("  {}\n", prompts[0]), "그냥 질문".into(), String::new()]);
    let entries = r#"[{"role":"assistant","timestamp":"2026-09-26T11:30:00"},{"role":"tool","agent":"scout","timestamp":"2026-09-26T00:05:00"},{"role":"user","timestamp":"2026-09-26T12:00:00"},{"role":"odd"}]"#;
    let records = r#"[{"difficulty":"EASY","difficultySource":"question","model":"m/x","modelSource":"session","ms":2400},{"model":null,"modelSource":"default","ms":900},{"difficulty":"HARD","model":"m/y"}]"#;
    let questions_json = stringify(&JsValue::Array(questions.iter().map(|q| JsValue::str(q)).collect())).unwrap();
    let script = r#"
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
const [dir, questions, entries, records] = [process.argv[1], ...process.argv.slice(2).map((a) => JSON.parse(a))];
const root = pathToFileURL(`${dir}/`).href;
const { actionOf, answerMeta, sourceLabel } = await import(`${root}app/conversations.mjs`);
const { EVENT_REQUEST } = await import(`${root}app/dialogue.mjs`);
const out = { actions: questions.map((q) => actionOf(q) ?? null), dialogue: Object.values(EVENT_REQUEST).map(actionOf), labels: [], meta: [] };
for (const lang of ["ko", "en", "zh-CN"]) {
  const table = JSON.parse(readFileSync(new URL(`app/i18n/${lang}.json`, root), "utf8"));
  const ui = { lang, t: (key, vars = {}) => table[key].replace(/\{(\w+)\}/g, (whole, name) => (Object.hasOwn(vars, name) ? String(vars[name]) : whole)) };
  out.labels.push(entries.map((e) => sourceLabel(e, ui)));
  out.meta.push(records.map((r) => answerMeta(r, ui)));
}
console.log(JSON.stringify(out));
"#;
    let output = std::process::Command::new("node")
        .args(["--input-type=module", "-e", script, &root().to_string_lossy()])
        .args([questions_json.as_str(), entries, records])
        .output()
        .expect("node");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let js = parse(String::from_utf8(output.stdout).unwrap().trim()).unwrap();
    let strings = |v: &JsValue| v.as_array().unwrap().iter().map(|s| s.as_str().map(|s| s.to_utf8_lossy())).collect::<Vec<_>>();

    let rust_actions: Vec<Option<String>> = questions.iter().map(|q| action_of(&JsValue::str(q)).map(str::to_string)).collect();
    assert_eq!(strings(js.get("actions")), rust_actions);
    assert_eq!(strings(js.get("dialogue")), vec![Some("explain".to_string()); 4], "dialogue.mjs EVENT_REQUEST");
    for (i, lang) in Lang::ALL.into_iter().enumerate() {
        let rust_labels: Vec<Option<String>> = parse(entries).unwrap().as_array().unwrap().iter().map(|e| Some(source_label_in(e, lang))).collect();
        let rust_meta: Vec<Option<String>> = parse(records).unwrap().as_array().unwrap().iter().map(|r| Some(answer_meta_in(r, lang))).collect();
        assert_eq!(strings(&js.get("labels").as_array().unwrap()[i]), rust_labels, "{}", lang.tag());
        assert_eq!(strings(&js.get("meta").as_array().unwrap()[i]), rust_meta, "{}", lang.tag());
    }
    // zh-CN 은 코드가 붙이는 괄호와 쉼표도 전각이다.
    let zh = source_label_in(&parse(entries).unwrap().as_array().unwrap()[0], Lang::ZhCn);
    assert!(zh.ends_with("上午11:30）") && !zh.contains(" ("), "{zh}");
    assert!(!answer_meta_in(&parse(records).unwrap().as_array().unwrap()[0], Lang::ZhCn).contains(", "));
}

#[test]
fn t_fills_placeholders_falls_back_to_ko_and_picks_plural_forms() {
    assert_eq!(t(Lang::En, "conv.all"), "Whole session");
    assert_eq!(t(Lang::En, "no.such.key"), "no.such.key");
    assert_eq!(fill("{a} {b} {a} {c", &[("a", "1"), ("b", "{a}")]), "1 {a} 1 {c");
    assert_eq!(t_with(Lang::Ko, "herdr.workspace", &[("number", "3")]), "작업 공간 3");
    assert_eq!(tn(Lang::En, "tg.options_more", 1, &[]), "and 1 more");
    assert_eq!(tn(Lang::Ko, "tg.options_more", 1, &[]), "외 1개");
    assert_eq!(tn(Lang::ZhCn, "tg.options_more", 2, &[]), "另外 2 个");
}

#[test]
fn os_tags_pick_a_language() {
    let cases = [
        ("ko-KR", Lang::Ko),
        ("ko_KR.UTF-8", Lang::Ko),
        ("zh", Lang::ZhCn),
        ("zh-Hans", Lang::ZhCn),
        ("zh-Hans-CN", Lang::ZhCn),
        ("zh_CN.UTF-8", Lang::ZhCn),
        ("zh-SG", Lang::ZhCn),
        ("zh-Hant-TW", Lang::En),
        ("zh-TW", Lang::En),
        ("zh_HK.UTF-8", Lang::En),
        ("zh-MO", Lang::En),
        ("en-US", Lang::En),
        ("fr-FR", Lang::En),
        ("kok-IN", Lang::En),
    ];
    for (tag, lang) in cases {
        assert_eq!(Lang::from_os(tag), lang, "{tag}");
    }
    for lang in Lang::ALL {
        assert_eq!(Lang::parse(lang.tag()), Some(lang));
    }
    assert_eq!(Lang::parse("zh"), None);
}

#[test]
fn apple_languages_output_is_read() {
    assert_eq!(parse_apple_languages("(\n    \"ko-KR\",\n    \"en-US\"\n)\n").as_deref(), Some("ko-KR"));
    assert_eq!(parse_apple_languages("(\n    en,\n    \"zh-Hans-CN\"\n)\n").as_deref(), Some("en"));
    assert_eq!(parse_apple_languages("(\n)\n"), None);
    assert_eq!(parse_apple_languages(""), None);
    assert_eq!(parse_apple_languages("The domain/default pair of (kCFPreferencesAnyApplication, AppleLanguages) does not exist"), None);
}

fn temp_home() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("docent-i18n-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn initial_language_keeps_config_then_existing_users_then_os() {
    let fresh = temp_home();
    for (os, lang) in [(Some("ko-KR"), Lang::Ko), (Some("zh-Hans-CN"), Lang::ZhCn), (Some("zh-Hant-TW"), Lang::En), (Some("zh-TW"), Lang::En), (Some("fr-FR"), Lang::En), (None, Lang::En)] {
        assert_eq!(initial_language(&fresh, os), lang, "{os:?}");
    }

    let existing = temp_home();
    std::fs::write(existing.join("learning.json"), "{}").unwrap();
    assert_eq!(initial_language(&existing, Some("zh-Hans-CN")), Lang::Ko);

    let chosen = temp_home();
    std::fs::write(chosen.join("learning.json"), "{}").unwrap();
    std::fs::write(chosen.join("config.json"), r#"{"host":"127.0.0.1","language":"en"}"#).unwrap();
    assert_eq!(initial_language(&chosen, Some("ko-KR")), Lang::En);
    std::fs::write(chosen.join("config.json"), r#"{"language":"fr"}"#).unwrap();
    assert_eq!(initial_language(&chosen, Some("en-US")), Lang::Ko);
    std::fs::write(chosen.join("config.json"), "{broken").unwrap();
    assert_eq!(initial_language(&chosen, None), Lang::Ko);

    for dir in [fresh, existing, chosen] {
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn short_times_share_one_clock_across_languages() {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let ko_shape = Regex::new(r"^(\d+)월 (\d+)일 (오전|오후) (\d+):(\d\d)$").unwrap();
    for ms in [1_790_000_000_000.0, 1_790_040_000_000.0, 1_767_225_600_000.0] {
        let ko = short_time(Lang::Ko, ms).unwrap();
        let c = ko_shape.captures(ko.as_str()).unwrap().unwrap();
        let (month, day, am, hour, minute) = (c[1].parse::<usize>().unwrap(), &c[2], &c[3] == "오전", &c[4], &c[5]);
        assert_eq!(short_time(Lang::En, ms).unwrap(), format!("{} {day}, {hour}:{minute} {}", MONTHS[month - 1], if am { "AM" } else { "PM" }));
        assert_eq!(short_time(Lang::ZhCn, ms).unwrap(), format!("{month}月{day}日 {}{hour}:{minute}", if am { "上午" } else { "下午" }));
    }
    assert_eq!(short_time(Lang::En, f64::NAN), None);
}

/// zh 정렬 데이터가 내장되어 있다(병음 순: 阿 a 가 中 zhong 앞). 없으면 root 정렬로 떨어져 코드 포인트 순이 된다.
#[test]
fn zh_collation_is_pinyin_and_ko_puts_hangul_first() {
    use std::cmp::Ordering::*;
    assert_eq!(locale_compare(Lang::ZhCn, "阿", "中"), Less);
    assert_eq!(locale_compare(Lang::En, "阿", "中"), Greater);
    assert_eq!(locale_compare(Lang::Ko, "가", "a"), Less);
    assert_eq!(locale_compare(Lang::En, "b", "a"), Greater);
}

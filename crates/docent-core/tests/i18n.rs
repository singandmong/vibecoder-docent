//! 언어팩 카탈로그와 언어 정하기 시험(ADR 0095 5절).
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use docent_core::i18n::{Lang, catalog, fill, initial_language, locale_compare, parse_apple_languages, short_time, t, t_with, tn};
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

/// L1 범위의 화면 소스(ADR 0095 5절 "한글 리터럴 잔존"). 다음 슬라이스가 범위를 넓힌다.
const SCREEN_SOURCES: [&str; 9] = [
    "crates/docent-core/src/i18n.rs",
    "crates/docent-core/src/conversations.rs",
    "crates/docent-core/src/session_view.rs",
    "crates/docent-core/src/telegram_format.rs",
    "crates/docent-core/src/herdr.rs",
    "crates/docent-core/src/evidence.rs",
    "crates/docent-core/src/slots.rs",
    "crates/docent-core/src/review.rs",
    "crates/docent-core/src/dialogue.rs",
];
const JS_SOURCES: [&str; 2] = ["app/conversations.mjs", "app/session-view.mjs"];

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
    let plural_call = Regex::new(r#"\btn\(\s*[^,()]+,\s*"([^"]+)""#).unwrap();
    let mut named = BTreeSet::new();
    for path in SCREEN_SOURCES {
        named.extend(rust_literals(&read(path)));
    }
    for path in JS_SOURCES {
        let src = read(path);
        named.extend(Regex::new(r#""([^"\n]*)""#).unwrap().captures_iter(src.as_str()).map(|c| c.unwrap()[1].to_string()));
    }
    let mut checked = 0;
    for key in named.iter().filter(|k| key_like.is_match(k).unwrap() && sections.contains(k.split('.').next().unwrap())) {
        checked += 1;
        assert!(ko.contains_key(key) || ko.contains_key(&format!("{key}.one")), "missing catalog key {key}");
    }
    assert!(checked > 30, "{checked}");
    for path in SCREEN_SOURCES {
        let src = read(path);
        for call in plural_call.captures_iter(src.as_str()) {
            let call = call.unwrap();
            let key = &call[1];
            for lang in Lang::ALL {
                for form in ["one", "other"] {
                    assert!(catalog(lang).contains_key(&format!("{key}.{form}")), "{} {key}.{form}", lang.tag());
                }
            }
        }
    }
    let direct_form = Regex::new(r#"\bt(?:_with)?\(\s*[^,()]+,\s*"[^"]+\.(?:one|other)""#).unwrap();
    for path in SCREEN_SOURCES {
        assert!(!direct_form.is_match(&read(path)).unwrap(), "{path} calls a plural form with t");
    }
}

/// 공유 JS 모듈의 기본(ko) 글 묶음은 카탈로그 ko 와 같다.
#[test]
fn shared_js_ko_tables_match_the_catalog() {
    let entry = Regex::new(r#"^\t"([^"]+)": "((?:[^"\\]|\\.)*)",$"#).unwrap();
    for path in JS_SOURCES {
        let src = read(path);
        let start = src.find("const KO = {\n").expect("KO table") + "const KO = {\n".len();
        let body = &src[start..start + src[start..].find("\n};").unwrap()];
        for line in body.lines() {
            let caps = entry.captures(line).unwrap().unwrap_or_else(|| panic!("{path}: {line}"));
            assert_eq!(Some(&caps[2].to_string()), catalog(Lang::Ko).get(&caps[1]), "{path} {}", &caps[1]);
        }
    }
}

/// 화면 소스에 남은 한글 리터럴은 허용 목록(`app/i18n/keep-ko.txt`)에 있어야 한다.
#[test]
fn hangul_literals_in_screen_sources_are_allowlisted() {
    let allow: HashSet<String> = read("app/i18n/keep-ko.txt").lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_string).collect();
    let mut stray = Vec::new();
    for path in SCREEN_SOURCES {
        for literal in rust_literals(&read(path)).into_iter().filter(|l| hangul(l)) {
            if !allow.contains(&literal) {
                stray.push(format!("{path}: {literal}"));
            }
        }
    }
    assert!(stray.is_empty(), "카탈로그로 옮기거나 keep-ko.txt 에 넣을 한글 리터럴:\n{}", stray.join("\n"));
}

#[test]
fn t_fills_placeholders_falls_back_to_ko_and_picks_plural_forms() {
    assert_eq!(t(Lang::En, "conv.all"), "Whole session");
    assert_eq!(t(Lang::En, "no.such.key"), "no.such.key");
    assert_eq!(fill("{a} {b} {a} {c", &[("a", "1"), ("b", "{a}")]), "1 {a} 1 {c");
    assert_eq!(t_with(Lang::Ko, "herdr.workspace", &[("number", "3")]), "작업 공간 3");
    assert_eq!(tn(Lang::En, "tg.options_more", 1, &[]), "and 1 more");
    assert_eq!(tn(Lang::Ko, "tg.options_more", 1, &[]), "외 1개");
    assert_eq!(tn(Lang::ZhCn, "tg.options_more", 2, &[]), "等另外 2 个");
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

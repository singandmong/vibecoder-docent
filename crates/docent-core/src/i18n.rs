//! 언어팩(ADR 0095). 언어 값, 화면 글 카탈로그(`app/i18n/*.json`), 자리표시 치환과 복수형, 처음 언어 정하기, 짧은 시각, 이름 정렬.
//! 카탈로그는 평평한 점 키와 문자열 값이고, 실행 중 없는 키는 ko 값, 그것도 없으면 키 자체다(시험이 빈 키를 막는다).
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

use icu_collator::options::CollatorOptions;
use icu_collator::{Collator, CollatorBorrowed};
use icu_locale_core::locale;

use crate::js::{local_fields, locale_compare_ko, locale_compare_root, parse};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lang {
    #[default]
    Ko,
    En,
    ZhCn,
}

impl Lang {
    pub const ALL: [Lang; 3] = [Lang::Ko, Lang::En, Lang::ZhCn];

    /// config.json, API, `<html lang>` 에 쓰는 값.
    pub fn tag(self) -> &'static str {
        match self {
            Lang::Ko => "ko",
            Lang::En => "en",
            Lang::ZhCn => "zh-CN",
        }
    }

    /// 저장 값 세 개만 받는다.
    pub fn parse(tag: &str) -> Option<Lang> {
        Self::ALL.into_iter().find(|l| l.tag() == tag)
    }

    /// OS 언어 태그(`ko-KR`, `zh-Hans-CN`, `zh_TW.UTF-8` 등)를 고른다. `ko*` 는 ko, `zh`, `zh-Hans*`, `zh-CN`, `zh-SG` 는 zh-CN, 번체와 나머지는 en.
    pub fn from_os(tag: &str) -> Lang {
        let tag = tag.split(['.', '@']).next().unwrap_or("").replace('_', "-").to_ascii_lowercase();
        let mut parts = tag.split('-');
        match (parts.next(), parts.next()) {
            (Some("ko"), _) => Lang::Ko,
            (Some("zh"), None | Some("hans" | "cn" | "sg")) => Lang::ZhCn,
            _ => Lang::En,
        }
    }
}

fn load(text: &str) -> HashMap<String, String> {
    let catalog = parse(text).expect("catalog JSON");
    let object = catalog.as_object().expect("catalog object");
    object
        .iter()
        .map(|(k, v)| (k.to_utf8_lossy(), v.as_str().expect("catalog values are strings").to_utf8_lossy()))
        .collect()
}

static CATALOGS: LazyLock<[HashMap<String, String>; 3]> = LazyLock::new(|| {
    [
        load(include_str!("../../../app/i18n/ko.json")),
        load(include_str!("../../../app/i18n/en.json")),
        load(include_str!("../../../app/i18n/zh-CN.json")),
    ]
});

/// 언어 하나의 카탈로그 전체(시험과 웹 주입용).
pub fn catalog(lang: Lang) -> &'static HashMap<String, String> {
    &CATALOGS[lang as usize]
}

/// 키의 화면 글. 그 언어에 없으면 ko, ko 에도 없으면 키.
pub fn t(lang: Lang, key: &str) -> &str {
    catalog(lang).get(key).or_else(|| catalog(Lang::Ko).get(key)).map_or(key, String::as_str)
}

/// `{이름}` 자리표시를 채운다. 없는 이름은 그대로 둔다.
pub fn fill(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}').and_then(|close| vars.iter().find(|(name, _)| *name == &after[..close]).map(|(_, v)| (close, v))) {
            Some((close, value)) => {
                out.push_str(value);
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `t` 에 자리표시 치환.
pub fn t_with(lang: Lang, key: &str, vars: &[(&str, &str)]) -> String {
    fill(t(lang, key), vars)
}

/// 복수형. `키.one`, `키.other` 중 en 의 n==1 만 `.one`. `{n}` 은 저절로 채운다.
pub fn tn(lang: Lang, key: &str, n: u64, vars: &[(&str, &str)]) -> String {
    let form = if lang == Lang::En && n == 1 { "one" } else { "other" };
    let n = n.to_string();
    let mut all = vec![("n", n.as_str())];
    all.extend_from_slice(vars);
    fill(t(lang, &format!("{key}.{form}")), &all)
}

/// 짧은 시각(이 컴퓨터 시간). ko 는 `Intl.DateTimeFormat("ko-KR", {month:"long", day:"numeric", hour:"numeric", minute:"2-digit"})` 와 같은
/// "9월 26일 오전 11:30", en "Sep 26, 11:30 AM", zh-CN "9月26日 上午11:30". JS(`app/conversations.mjs`)와 같은 손 표.
pub fn short_time(lang: Lang, ms: f64) -> Option<String> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (_, month, day, hour, minute) = local_fields(ms)?;
    let h12 = if hour % 12 == 0 { 12 } else { hour % 12 };
    let am = hour < 12;
    Some(match lang {
        Lang::Ko => format!("{month}월 {day}일 {} {h12}:{minute:02}", if am { "오전" } else { "오후" }),
        Lang::En => format!("{} {day}, {h12}:{minute:02} {}", MONTHS[(month - 1) as usize], if am { "AM" } else { "PM" }),
        Lang::ZhCn => format!("{month}月{day}日 {}{h12}:{minute:02}", if am { "上午" } else { "下午" }),
    })
}

// zh 정렬은 0.x 에 없던 규칙이라 `js` 모듈(0.x 동등) 밖에 둔다.
static ZH: LazyLock<CollatorBorrowed<'static>> =
    LazyLock::new(|| Collator::try_new(locale!("zh").into(), CollatorOptions::default()).expect("compiled zh collation data"));

/// 이름 정렬: ko `ko`, en `en`, zh-CN `zh`(JS `localeCompare(b, 언어)`).
pub fn locale_compare(lang: Lang, a: &str, b: &str) -> Ordering {
    match lang {
        Lang::Ko => locale_compare_ko(a, b),
        Lang::En => locale_compare_root(a, b),
        Lang::ZhCn => ZH.compare(a, b),
    }
}

/// `defaults read -g AppleLanguages` 출력(`(\n    "ko-KR",\n    en\n)`)의 첫 값. 따옴표 없는 값도 받는다. 빈 배열이나 다른 모양이면 None.
pub fn parse_apple_languages(output: &str) -> Option<String> {
    let inner = output.trim().strip_prefix('(')?.strip_suffix(')')?;
    let first = inner.split(',').next()?.trim().trim_matches('"').trim();
    (!first.is_empty()).then(|| first.to_string())
}

/// OS 언어 태그. macOS 는 사용자 기본 설정(`AppleLanguages`), Windows 는 `GetUserDefaultLocaleName`, 그다음 `LC_ALL`, `LC_MESSAGES`, `LANG`(`C`, `POSIX` 는 건너뜀).
pub fn os_language() -> Option<String> {
    #[cfg(target_os = "macos")]
    if let Some(tag) = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleLanguages"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| parse_apple_languages(&String::from_utf8_lossy(&o.stdout)))
    {
        return Some(tag);
    }
    #[cfg(windows)]
    if let Some(tag) = windows_locale() {
        return Some(tag);
    }
    ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(|name| {
        let value = std::env::var(name).ok()?;
        let base = value.split(['.', '@']).next().unwrap_or("");
        (!base.is_empty() && base != "C" && base != "POSIX").then_some(value)
    })
}

#[cfg(windows)]
fn windows_locale() -> Option<String> {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buf = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH
    // SAFETY: 버퍼 길이를 그대로 넘긴다. 돌려받는 수는 끝 NUL 을 포함한 글자 수다.
    let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
}

/// `DOCENT_HOME/config.json` 의 올바른 `language`. 없거나 읽을 수 없으면 None.
pub fn configured_language(home: &Path) -> Option<Lang> {
    let text = std::fs::read_to_string(home.join("config.json")).ok()?;
    let config = parse(&text).ok()?;
    Lang::parse(&config.get("language").as_str()?.to_utf8_lossy())
}

/// 처음 언어 정하기(ADR 0095 1절). config 값, 없고 `learning.json` 이 있으면(기존 사용자) ko, 아니면 OS 언어, 그것도 없으면 en.
/// `home` 은 `DOCENT_HOME`, `os_language` 는 `os_language()` 값(시험은 직접 넘긴다). config 에 쓰는 일은 부르는 쪽이 한다.
pub fn initial_language(home: &Path, os_language: Option<&str>) -> Lang {
    if let Some(lang) = configured_language(home) {
        return lang;
    }
    if home.join("learning.json").exists() {
        return Lang::Ko;
    }
    os_language.map_or(Lang::En, Lang::from_os)
}

/// 답 표식(ADR 0095 2절)으로 채우는 코어 프롬프트 자리표시. 표식 글자는 프로토콜이라 번역 검토에서 바꾸지 않는다.
pub fn marker_slots(lang: Lang) -> [(&'static str, &'static str); 4] {
    let [detail, caution, evidence, none] = match lang {
        Lang::Ko => ["더 자세히:", "> 주의:", "근거:", "없음"],
        Lang::En => ["More details:", "> Caution:", "Evidence:", "none"],
        Lang::ZhCn => ["更多细节：", "> 注意：", "依据：", "无"],
    };
    [("DETAIL_HEAD", detail), ("CAUTION_HEAD", caution), ("EVIDENCE_HEAD", evidence), ("EVIDENCE_NONE", none)]
}

/// `{{이름}}` 자리표시를 채운다. 없는 이름은 그대로 둔다.
pub fn fill_slots(text: &str, slots: &[(&str, &str)]) -> String {
    slots.iter().fold(text.to_string(), |out, (name, value)| out.replace(&format!("{{{{{name}}}}}"), value))
}

const CORE_PROMPT: &str = include_str!("../../../prompt/docent.md");
const LANG_PROMPTS: [&str; 3] = [include_str!("../../../prompt/lang/ko.md"), include_str!("../../../prompt/lang/en.md"), include_str!("../../../prompt/lang/zh-CN.md")];

/// 도슨트 시스템 프롬프트(ADR 0095 3절) = 코어(표식 자리표시를 그 언어 값으로 채움) + `prompt/lang/<언어>.md`. ko 는 0094 S6 뒤의 `docent.md` 와 바이트가 같다.
pub fn docent_prompt(lang: Lang) -> String {
    let mut out = fill_slots(CORE_PROMPT, &marker_slots(lang));
    out.push_str(LANG_PROMPTS[lang as usize]);
    out
}

/// `## 이번 질문` 끝에 붙이는 답 언어 줄(모델용 글 가운데 언어마다 다른 유일한 래퍼 글). ko 는 빈 글이라 바이트가 그대로다.
pub fn answer_language_line(lang: Lang) -> &'static str {
    match lang {
        Lang::Ko => "",
        Lang::En => "Answer in English.",
        Lang::ZhCn => "请用简体中文回答。",
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::*;

    #[test]
    fn every_language_prompt_is_filled_and_keeps_only_its_own_markers() {
        for lang in Lang::ALL {
            let prompt = docent_prompt(lang);
            assert!(!prompt.contains("{{"), "{lang:?}");
            let [(_, detail), (_, caution), (_, evidence), _] = marker_slots(lang);
            assert!(prompt.contains(&format!("\n{detail}\n")) && prompt.contains(caution) && prompt.contains(&format!("`{evidence} [ref:ID]")), "{lang:?}");
            for other in Lang::ALL.into_iter().filter(|&o| o != lang) {
                assert!(!prompt.contains(&format!("\n{}\n", marker_slots(other)[0].1)), "{lang:?} has {other:?} detail head");
            }
        }
        assert!(!docent_prompt(Lang::En).contains("더 자세히:") && !docent_prompt(Lang::ZhCn).contains("근거:"));
        assert_eq!(fill_slots("a {{X}} {{Y}}", &[("X", "1")]), "a 1 {{Y}}");
    }
}

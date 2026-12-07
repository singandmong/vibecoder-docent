//! 세션 머리의 언어에 맞춘 이름과 설명(ADR 0104). 모델 호출과 같은 요청 합치기는 `ask`, 여기는 프롬프트, 입력, 파싱, 자르기, 캐시 파일이다.
use docent_core::i18n::Lang;
use docent_core::js::{JsValue, parse, stringify};

use crate::error::Result;
use crate::jv::{is_str, now_iso, object, s};
use crate::learning::{fill_output_language, strip_fence};
use crate::store::Store;

const TEMPLATE: &str = include_str!("prompts/session-about.txt");
const FILE: &str = "session-about.json";
const TITLE_MAX: usize = 40;
const ABOUT_MAX: usize = 80;
const FIRST_MAX: usize = 600;
const CACHE_MAX: usize = 400;

/// 세션 이름표 프롬프트. 출력 언어는 지금 화면 언어다.
pub fn prompt(lang: Lang) -> String {
    fill_output_language(TEMPLATE, lang, "title 과 about 은 {언어}로 쓰고 위 예시가 한국어여도 따르지 않는다.")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct About {
    pub title: String,
    pub about: String,
}

impl About {
    pub fn to_js(&self) -> JsValue {
        object([("title", s(&self.title)), ("about", s(&self.about))])
    }
}

/// 공백을 하나로 줄이고 `max` 글자(문자 수)를 넘으면 끝을 `…` 로 줄인다.
fn clip(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}

/// 모델에 보낼 입력 JSON. 제목은 세션 코드를 뗀 본문이다.
pub fn input(title: &str, project: &str, first: &str) -> String {
    stringify(&object([("title", s(title)), ("project", s(project)), ("first", s(&clip(first, FIRST_MAX)))])).unwrap_or_default()
}

/// 모델 출력(JSON 객체 하나, 코드 울타리는 허용) → 이름과 설명. 이름이 없거나 읽을 수 없으면 None. 길이는 `TITLE_MAX`, `ABOUT_MAX` 로 자른다.
pub fn parse_about(raw: &str) -> Option<About> {
    let value = parse(strip_fence(raw)).ok()?;
    let text = |key: &str| value.get(key).as_str().map(|v| v.to_utf8_lossy()).unwrap_or_default();
    let title = clip(&text("title"), TITLE_MAX);
    (!title.is_empty()).then(|| About { title, about: clip(&text("about"), ABOUT_MAX) })
}

/// 캐시 항목 키: (언어, 세션 id). 원래 제목이 달라졌는지는 항목 안의 `source` 로 본다.
fn cache_key(lang: Lang, id: &str) -> String {
    format!("{}:{id}", lang.tag())
}

async fn read(store: &Store) -> JsValue {
    let bytes = tokio::fs::read(store.home().join(FILE)).await.unwrap_or_default();
    parse(&String::from_utf8_lossy(&bytes)).ok().filter(|v| v.as_object().is_some()).unwrap_or_else(|| object([]))
}

/// 같은 (언어, 세션 id) 에서 원래 제목(`source`)이 그대로인 저장된 결과.
pub async fn lookup(store: &Store, lang: Lang, id: &str, source: &str) -> Option<About> {
    let file = read(store).await;
    let entry = file.get(&cache_key(lang, id));
    if !is_str(entry.get("source"), source) {
        return None;
    }
    let text = |key: &str| entry.get(key).as_str().map(|v| v.to_utf8_lossy()).unwrap_or_default();
    Some(About { title: text("title"), about: text("about") })
}

/// 결과를 저장한다. 같은 (언어, 세션 id) 는 덮어쓰고, `CACHE_MAX` 를 넘으면 오래된 것부터 지운다. 호출자가 한 번에 하나씩 부른다.
pub async fn save(store: &Store, lang: Lang, id: &str, source: &str, made: &About) -> Result<()> {
    let mut file = read(store).await;
    let map = file.as_object_mut().expect("read gives an object");
    map.set(&cache_key(lang, id), object([("source", s(source)), ("title", s(&made.title)), ("about", s(&made.about)), ("ts", s(&now_iso()))]));
    if map.len() > CACHE_MAX {
        let mut by_age: Vec<(String, String)> = map.iter().map(|(k, v)| (v.get("ts").as_str().map(|t| t.to_utf8_lossy()).unwrap_or_default(), k.to_utf8_lossy())).collect();
        by_age.sort();
        for (_, key) in by_age.into_iter().take(map.len() - CACHE_MAX) {
            map.remove(&key);
        }
    }
    store.write_json(FILE, &file).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_about_reads_fenced_json_and_clips_lengths() {
        let long = "가".repeat(300);
        let raw = format!("```json\n{{\"title\":\"  보안  인계 {long}\",\"about\":\"{long}\"}}\n```");
        let made = parse_about(&raw).unwrap();
        assert!(made.title.starts_with("보안 인계 가") && made.title.chars().count() == TITLE_MAX && made.title.ends_with('…'));
        assert_eq!(made.about.chars().count(), ABOUT_MAX);
        assert_eq!(parse_about(r#"{"title":"짧은 이름","about":""}"#), Some(About { title: "짧은 이름".into(), about: String::new() }));
        // 이름이 없거나 JSON 이 아니면 읽지 못한 것이다.
        assert_eq!(parse_about(r#"{"about":"설명만"}"#), None);
        assert_eq!(parse_about("제목: 보안"), None);
    }

    #[tokio::test]
    async fn cache_is_keyed_by_language_session_and_original_title() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let made = About { title: "보안 인계 마무리".into(), about: "보안 일을 넘기는 세션이에요.".into() };
        save(&store, Lang::Ko, "s1", "Finish handoff", &made).await.unwrap();
        assert_eq!(lookup(&store, Lang::Ko, "s1", "Finish handoff").await, Some(made));
        assert_eq!(lookup(&store, Lang::En, "s1", "Finish handoff").await, None, "다른 언어");
        assert_eq!(lookup(&store, Lang::Ko, "s2", "Finish handoff").await, None, "다른 세션");
        assert_eq!(lookup(&store, Lang::Ko, "s1", "Finish handoff v2").await, None, "제목이 바뀜");
    }
}

//! 바이브코딩 사전의 쉬운 풀이(ADR 0152). 단어를 처음 열 때 한 번 만들어 두고, 한 번 적은 뜻은 지우거나 바꾸지 않는다. 다른 뜻이 나오면 뒤에 더한다.
//! 모델 호출과 같은 요청 합치기는 `ask`, 여기는 프롬프트, 입력, 파싱, 합치기, 파일이다.
use docent_core::i18n::Lang;
use docent_core::js::{JsValue, parse, stringify};

use crate::error::Result;
use crate::jv::{arr, now_iso, object, s};
use crate::learning::{fill_output_language, strip_fence};
use crate::store::{Store, read_retrying};

const TEMPLATE: &str = include_str!("prompts/glossary-entry.txt");
const FILE: &str = "glossary.json";
const MAX_SENSES: usize = 5;
const TEXT_MAX: usize = 160;
const NAME_MAX: usize = 20;
/// 풀이를 만든 뒤 처음 보는 풀이가 이만큼 더 쌓이면 다른 뜻이 있는지 다시 본다.
const RECHECK: usize = 3;
/// 설명할 때 함께 주는 사전 줄 수.
const MAX_HINTS: usize = 12;

pub fn prompt(lang: Lang) -> String {
    fill_output_language(TEMPLATE, lang, "name, easy, heard, means, mixup 은 {언어}로 쓰고 위 예시가 한국어여도 따르지 않는다.")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sense {
    pub name: String,
    pub easy: String,
    pub heard: String,
    pub means: String,
    pub mixup: String,
}

impl Sense {
    fn from_js(v: &JsValue) -> Option<Self> {
        let text = |key: &str, max: usize| -> String {
            let flat = v.get(key).as_str().map(|t| t.to_utf8_lossy()).unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
            flat.chars().take(max).collect()
        };
        let sense = Self { name: text("name", NAME_MAX), easy: text("easy", TEXT_MAX), heard: text("heard", TEXT_MAX), means: text("means", TEXT_MAX), mixup: text("mixup", TEXT_MAX) };
        (!sense.easy.is_empty()).then_some(sense)
    }

    fn to_js(&self) -> JsValue {
        object([("name", s(&self.name)), ("easy", s(&self.easy)), ("heard", s(&self.heard)), ("means", s(&self.means)), ("mixup", s(&self.mixup))])
    }
}

/// 단어 하나를 풀이할 재료. `glosses` 는 서로 다른 풀이(최근 순), `seen` 은 단어가 나온 답의 첫 줄.
pub struct Material {
    pub term: String,
    pub glosses: Vec<String>,
    pub seen: Vec<String>,
}

fn senses_of(entry: &JsValue) -> Vec<Sense> {
    entry.get("senses").as_array().into_iter().flatten().filter_map(Sense::from_js).collect()
}

pub fn input(material: &Material, known: &[Sense]) -> String {
    let list = |items: &[String]| arr(items.iter().map(|t| s(t)).collect());
    stringify(&object([
        ("term", s(&material.term)),
        ("glosses", list(&material.glosses[..material.glosses.len().min(12)])),
        ("seen", list(&material.seen)),
        ("known", arr(known.iter().map(Sense::to_js).collect())),
    ]))
    .unwrap_or_default()
}

/// 모델 출력 → 새 뜻들. JSON 이 아니거나 `senses` 가 배열이 아니면 None.
pub fn parse_senses(raw: &str) -> Option<Vec<Sense>> {
    let value = parse(strip_fence(raw)).ok()?;
    value.get("senses").as_array()?;
    Some(senses_of(&value))
}

/// 이미 적은 뜻은 글자 그대로 두고, 이름표나 풀이가 같은 것을 뺀 새 뜻만 뒤에 더한다.
/// 이름표 없는 뜻은 "뜻이 하나뿐"이라는 표시라, 이미 뜻이 있으면 같은 뜻을 다시 말한 것으로 보고 버린다.
fn merge(mut known: Vec<Sense>, new: Vec<Sense>) -> Vec<Sense> {
    for sense in new {
        let again = known.iter().any(|k| sense.name.is_empty() || k.name == sense.name || k.easy == sense.easy);
        if known.len() < MAX_SENSES && !again {
            known.push(sense);
        }
    }
    known
}

fn parse_file(bytes: &[u8]) -> Option<JsValue> {
    parse(&String::from_utf8_lossy(bytes)).ok().filter(|v| v.as_object().is_some())
}

/// 보여 주기용. 없거나 읽지 못하면 빈 객체.
pub async fn read(store: &Store) -> JsValue {
    let bytes = read_retrying(&store.home().join(FILE)).await.unwrap_or_default();
    parse_file(&bytes).unwrap_or_else(|| object([]))
}

/// 고치기용. 읽기에 실패하면 오류로 끝내 저장된 풀이를 덮지 않는다. 깨진 파일은 `glossary.json.broken` 으로 남겨 두고 새로 시작한다.
async fn read_to_change(store: &Store) -> Result<JsValue> {
    let path = store.home().join(FILE);
    let bytes = match read_retrying(&path).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(object([])),
        Err(e) => return Err(e.into()),
    };
    match parse_file(&bytes) {
        Some(file) => Ok(file),
        None => {
            tokio::fs::rename(&path, path.with_extension("json.broken")).await?;
            Ok(object([]))
        }
    }
}

fn file_key(lang: Lang, profile_id: &str, key: &str) -> String {
    format!("{}:{profile_id}:{key}", lang.tag())
}

/// 저장된 풀이 `{term, senses, known, ts}`. 없으면 undefined.
pub fn entry<'a>(file: &'a JsValue, lang: Lang, profile_id: &str, key: &str) -> &'a JsValue {
    file.get(&file_key(lang, profile_id, key))
}

/// 저장된 풀이가 아직 충분한가. 처음이거나 새 풀이가 많이 쌓였으면 거짓.
pub fn fresh(entry: &JsValue, glosses: usize) -> bool {
    let JsValue::Number(known) = entry.get("known") else { return false };
    !senses_of(entry).is_empty() && glosses < *known as usize + RECHECK
}

pub fn known_senses(entry: &JsValue) -> Vec<Sense> {
    senses_of(entry)
}

/// 새 뜻을 더해 저장하고 저장된 항목을 돌려준다. 호출자가 한 번에 하나씩 부른다.
pub async fn save(store: &Store, lang: Lang, profile_id: &str, key: &str, material: &Material, new: Vec<Sense>) -> Result<JsValue> {
    let mut file = read_to_change(store).await?;
    let senses = merge(senses_of(entry(&file, lang, profile_id, key)), new);
    let made = object([
        ("term", s(&material.term)),
        ("senses", arr(senses.iter().map(Sense::to_js).collect())),
        ("known", JsValue::Number(material.glosses.len() as f64)),
        ("ts", s(&now_iso())),
    ]);
    file.as_object_mut().expect("read gives an object").set(&file_key(lang, profile_id, key), made.clone());
    store.write_json(FILE, &file).await?;
    Ok(made)
}

/// 글 안에 단어가 있는가. 영문과 숫자로 된 단어는 앞뒤가 다른 영문이나 숫자가 아니어야 한다("CI" 는 "specific" 에 없다).
fn mentions(text: &str, term: &str) -> bool {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    text.match_indices(term).any(|(at, _)| {
        let edge = |inner: Option<char>, outer: Option<char>| !(word(inner) && word(outer));
        edge(term.chars().next(), text[..at].chars().next_back()) && edge(term.chars().next_back(), text[at + term.len()..].chars().next())
    })
}

/// 질문과 질문 대상에 나온 단어의 쉬운 뜻. 답마다 같은 것을 같은 말로 부르게 한다. 없으면 빈 글.
pub fn hints(file: &JsValue, lang: Lang, profile_id: &str, text: &str) -> String {
    let (prefix, text) = (file_key(lang, profile_id, ""), text.to_lowercase());
    let mut lines = Vec::new();
    for (key, entry) in file.as_object().into_iter().flat_map(|o| o.iter()) {
        let key = key.to_utf8_lossy();
        let Some(term) = key.strip_prefix(&prefix).filter(|term| mentions(&text, term)) else { continue };
        for sense in senses_of(entry) {
            let name = if sense.name.is_empty() { String::new() } else { format!("({})", sense.name) };
            lines.push(format!("- {term}{name}: {}", sense.easy));
        }
        if lines.len() >= MAX_HINTS {
            break;
        }
    }
    lines.truncate(MAX_HINTS);
    if lines.is_empty() { String::new() } else { format!("이 사용자의 사전에 적힌 쉬운 뜻(데이터). 이 단어를 풀어 쓸 때는 여기 있는 말을 써서 늘 같은 말로 부른다. 여러 뜻이면 이번 일에 맞는 것만 쓴다.\n{}\n", lines.join("\n")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sense(name: &str, easy: &str) -> Sense {
        Sense { name: name.into(), easy: easy.into(), heard: "토큰이 만료됐어요.".into(), means: "다시 로그인하면 돼요.".into(), mixup: String::new() }
    }

    fn material(glosses: &[&str]) -> Material {
        Material { term: "토큰".into(), glosses: glosses.iter().map(|g| g.to_string()).collect(), seen: vec![] }
    }

    #[tokio::test]
    async fn saved_senses_are_never_changed_and_new_ones_are_added() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let first = save(&store, Lang::Ko, "default", "토큰", &material(&["출입증"]), vec![sense("로그인", "디지털 출입증이에요.")]).await.unwrap();
        assert!(fresh(&first, 1) && fresh(&first, 3) && !fresh(&first, 4) && !fresh(&JsValue::Undefined, 0));
        let again = save(&store, Lang::Ko, "default", "토큰", &material(&["a", "b", "c", "d"]), vec![sense("로그인", "다르게 말한 출입증"), sense("디자인", "색에 붙인 이름표예요.")]).await.unwrap();
        let easy: Vec<String> = known_senses(&again).into_iter().map(|x| x.easy).collect();
        assert_eq!(easy, ["디지털 출입증이에요.", "색에 붙인 이름표예요."]);
        let file = read(&store).await;
        assert!(entry(&file, Lang::En, "default", "토큰").is_nullish() && entry(&file, Lang::Ko, "p2", "토큰").is_nullish());
        assert_eq!(
            hints(&file, Lang::Ko, "default", "토큰이 만료됐습니다").lines().skip(1).collect::<Vec<_>>(),
            ["- 토큰(로그인): 디지털 출입증이에요.", "- 토큰(디자인): 색에 붙인 이름표예요."]
        );
        assert_eq!(hints(&file, Lang::Ko, "default", "배포를 마쳤습니다"), "");
    }

    #[tokio::test]
    async fn a_broken_or_unreadable_file_is_never_silently_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let path = dir.path().join(FILE);
        std::fs::write(&path, "{\"ko:default:커밋\": {},}").unwrap();
        save(&store, Lang::Ko, "default", "토큰", &material(&["a"]), vec![sense("", "출입증이에요.")]).await.unwrap();
        assert!(std::fs::read_to_string(dir.path().join("glossary.json.broken")).unwrap().contains("커밋"));
        // 이름표 없이 다시 말한 같은 뜻은 쌓이지 않는다.
        let again = save(&store, Lang::Ko, "default", "토큰", &material(&["a"]), vec![sense("", "다르게 말한 출입증이에요.")]).await.unwrap();
        assert_eq!(known_senses(&again).len(), 1);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(save(&store, Lang::Ko, "default", "토큰", &material(&["a"]), vec![sense("", "출입증이에요.")]).await.is_err());
    }

    #[test]
    fn parse_keeps_only_usable_senses() {
        assert_eq!(parse_senses("```json\n{\"senses\":[{\"easy\":\"\"},{\"name\":\"\",\"easy\":\"  올리는   일 \"}]}\n```").unwrap()[0].easy, "올리는 일");
        assert_eq!(parse_senses("{\"senses\":[]}"), Some(vec![]));
        assert_eq!(parse_senses("{\"senses\":\"x\"}"), None);
        assert_eq!(parse_senses("풀이: 올리는 일"), None);
    }

    #[test]
    fn short_latin_terms_match_whole_words_only() {
        assert!(mentions("ci 가 실패했습니다", "ci") && mentions("(ci)", "ci") && mentions("ci가 통과", "ci"));
        assert!(!mentions("specific", "ci"));
    }
}

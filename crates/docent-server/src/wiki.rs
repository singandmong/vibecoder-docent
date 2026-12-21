//! 배운 내용 다시보기의 용어 사전(`app/wiki.mjs`). 문답마다 뽑은 핵심 단어(keywords)를 모아 단어 중심으로 보여 준다.
//! 새 문답의 단어는 학습 분류가, 옛 문답의 단어는 사용자가 요청할 때 한 번에 뽑는다(`extract_input`, `parse_extract`, 호출은 `ask`).
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use docent_core::js::{JS_WS_CLASS, JsObject, JsValue, cmp_utf16, locale_compare_root, slice16, trim, trim_end, utf16_len};
use fancy_regex::Regex;

use crate::error::{Error, Result};
use crate::jv::{self, arr, object, s, string_of, string_or_empty};
use crate::store::row_key;

const MAX_CONTEXTS: usize = 6;

/// 사전에 넣을 단어인가. 한 글자 한글이나 한자 낱말(개, 줄, 번, 个 같은 단위와 일상어)은 기술 용어가 아니고, 화면에서는 거의 모든 답의 글자와 겹쳐 보인다.
pub(crate) fn glossary_term(term: &JsValue) -> bool {
    let text = string_of(term);
    let mut chars = text.chars();
    !matches!((chars.next(), chars.next()), (Some('\u{AC00}'..='\u{D7A3}' | '\u{4E00}'..='\u{9FFF}'), None))
}

static LIST_MARK: LazyLock<Regex> = LazyLock::new(|| {
    let ws = JS_WS_CLASS;
    Regex::new(&format!(r"^[{ws}]*(?:[#>*+\-]+[{ws}]*|[0-9]+[.)][{ws}]+)*")).expect("list mark regex")
});
static STATUS_MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^[{JS_WS_CLASS}]*[✅⏳⛔][{JS_WS_CLASS}]*")).expect("status mark regex"));
static CODE_BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"```([A-Za-z0-9_.+\-]*)[^\n]*\n([\s\S]*?)```").expect("code block regex"));

fn replace_first(re: &Regex, text: &str) -> String {
    re.replace(text, "").into_owned()
}

fn plain_line(text: &JsValue) -> String {
    let raw = string_or_empty(text);
    let line = raw
        .split('\n')
        .map(|value| {
            let value = replace_first(&LIST_MARK, value).replace("**", "").replace("__", "").replace('`', "");
            trim(&replace_first(&STATUS_MARK, &value)).to_string()
        })
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    if utf16_len(&line) > 140 { format!("{}…", slice16(&line, 0, Some(140))) } else { line }
}

/// 답에서 첫 코드 블록. 사전 화면은 앞 몇 줄만 보여 주고 눌러야 전체를 연다.
pub fn first_code(raw: &JsValue) -> JsValue {
    let text = string_or_empty(raw);
    let Ok(Some(found)) = CODE_BLOCK.captures(&text) else { return JsValue::Null };
    let body = found.get(2).map_or("", |m| m.as_str());
    if trim(body).is_empty() {
        return JsValue::Null;
    }
    let lang = found.get(1).map_or("", |m| m.as_str());
    object([("lang", s(lang)), ("text", s(trim_end(body)))])
}

struct Context {
    id: JsValue,
    ts: String,
    value: JsValue,
}

struct Entry {
    term: JsValue,
    gloss: JsValue,
    count: usize,
    last_seen: JsValue,
    contexts: Vec<Context>,
}

/// 사전 화면의 문맥 한 줄 `{id, sessionId, ts, auto, question, headline, code}`. `id` 는 `row_key(row)`.
pub(crate) fn context_of(row: &JsValue, id: &JsValue) -> JsValue {
    let answer = row.get("answer");
    object([
        ("id", id.clone()),
        ("sessionId", row.get("sessionId").or(&JsValue::Null).clone()),
        ("ts", row.get("ts").clone()),
        ("auto", JsValue::Bool(row.get("auto").truthy())),
        ("question", s(&slice16(&string_or_empty(row.get("question")), 0, Some(300)))),
        ("headline", s(&Some(plain_line(answer.get("headline"))).filter(|h| !h.is_empty()).unwrap_or_else(|| plain_line(answer.get("raw"))))),
        ("code", first_code(answer.get("raw"))),
    ])
}

/// 문맥의 답 전체에 그 문답의 keywords 를 붙인 것.
pub(crate) fn answer_of(row: &JsValue) -> JsValue {
    let mut copy = jv::spread(row.get("answer"));
    copy.set("keywords", row.get("keywords").clone());
    JsValue::Object(copy)
}

/// `{entries:[{term, gloss, count, lastSeen, contexts:[{id, sessionId, ts, auto, question, headline, code}]}], answers:{id: answer}, pending}`
pub fn wiki(rows: &[JsValue]) -> Result<JsValue> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, Entry> = HashMap::new();
    let mut answers = JsObject::new();
    let mut pending = 0.0;
    for row in rows {
        let answer = row.get("answer");
        if !answer.get("raw").truthy() {
            continue;
        }
        let Some(keywords) = row.get("keywords").as_array() else {
            pending += 1.0;
            continue;
        };
        let id = row_key(row);
        let context = context_of(row, &id);
        let ts = string_of(row.get("ts"));
        for keyword in keywords {
            let (term, gloss) = (keyword.get("term"), keyword.get("gloss"));
            if !glossary_term(term) {
                continue;
            }
            let Some(text) = term.as_str() else {
                return Err(Error::internal("Cannot read properties of undefined (reading 'toLowerCase')"));
            };
            let key = text.to_utf8_lossy().to_lowercase();
            let entry = map.entry(key.clone()).or_insert_with(|| {
                order.push(key);
                Entry { term: term.clone(), gloss: gloss.clone(), count: 0, last_seen: row.get("ts").clone(), contexts: vec![] }
            });
            entry.count += 1;
            if cmp_utf16(&ts, &string_of(&entry.last_seen)) != Ordering::Less {
                entry.term = term.clone();
                entry.gloss = gloss.clone();
                entry.last_seen = row.get("ts").clone();
            }
            entry.contexts.push(Context { id: id.clone(), ts: ts.clone(), value: context.clone() });
            answers.insert(docent_core::js::to_js_string(&id), answer_of(row));
        }
    }
    let mut entries: Vec<Entry> = order.iter().filter_map(|key| map.remove(key)).collect();
    for entry in &mut entries {
        entry.contexts.sort_by(|a, b| locale_compare_root(&b.ts, &a.ts));
        entry.contexts.truncate(MAX_CONTEXTS);
    }
    entries.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| locale_compare_root(&string_of(&b.last_seen), &string_of(&a.last_seen))));
    let used: HashSet<String> = entries.iter().flat_map(|e| e.contexts.iter().map(|c| string_of(&c.id))).collect();
    let stale: Vec<String> = answers.iter().map(|(k, _)| k.to_utf8_lossy()).filter(|k| !used.contains(k)).collect();
    for key in stale {
        answers.remove(&key);
    }
    let entries = entries
        .into_iter()
        .map(|e| {
            object([
                ("term", e.term),
                ("gloss", e.gloss),
                ("count", JsValue::Number(e.count as f64)),
                ("lastSeen", e.last_seen),
                ("contexts", arr(e.contexts.into_iter().map(|c| c.value).collect())),
            ])
        })
        .collect();
    Ok(object([("entries", arr(entries)), ("answers", JsValue::Object(answers)), ("pending", JsValue::Number(pending))]))
}

const MAX_KEYWORDS: usize = 5;
const EXTRACT_BATCH: usize = 30;
const KEYWORD_TEMPLATE: &str = include_str!("prompts/keyword-extractor.txt");

/// 용어 추출 프롬프트. ko 는 언어팩 전 파일과 바이트가 같다.
pub fn keyword_prompt(lang: docent_core::i18n::Lang) -> String {
    crate::learning::fill_output_language(KEYWORD_TEMPLATE, lang, "gloss 는 {언어}로 쓰고 예시가 한국어여도 따르지 않는다.")
}

/// 모델 출력의 keywords 배열을 검증한다. 잘못된 항목은 건너뛰고, 배열이 아니면 None.
pub fn parse_keywords(value: &JsValue) -> Option<JsValue> {
    let list = value.as_array()?;
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for entry in list {
        if entry.as_object().is_none() {
            continue;
        }
        let text = |key: &str| entry.get(key).as_str().map(|v| v.trim()).unwrap_or_default();
        let (term, gloss) = (text("term"), text("gloss"));
        let term_value = JsValue::String(term.clone());
        if term.is_empty() || term.len() > 40 || !glossary_term(&term_value) || gloss.is_empty() || gloss.len() > 160 {
            continue;
        }
        let key = term.to_utf8_lossy().to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(object([("term", term_value), ("gloss", JsValue::String(gloss))]));
        if out.len() == MAX_KEYWORDS {
            break;
        }
    }
    Some(arr(out))
}

/// 아직 단어를 뽑지 않은 문답 중 최근 것부터 한 번에 보낼 입력. `(ids, input JSON)`.
pub fn extract_input(rows: &[JsValue]) -> (Vec<JsValue>, String) {
    let mut targets: Vec<&JsValue> = rows.iter().filter(|row| row.get("answer").get("raw").truthy() && row.get("keywords").as_array().is_none()).collect();
    targets.sort_by(|a, b| locale_compare_root(&string_of(b.get("ts")), &string_of(a.get("ts"))));
    targets.truncate(EXTRACT_BATCH);
    let input = targets
        .iter()
        .map(|row| {
            let answer = row.get("answer");
            let said: Vec<String> = [answer.get("headline"), answer.get("explain")].into_iter().filter(|v| v.truthy()).map(string_of).collect();
            let said = slice16(&said.join("\n"), 0, Some(1200));
            let said = if said.is_empty() { slice16(&string_of(answer.get("raw")), 0, Some(1200)) } else { said };
            object([("id", row_key(row)), ("question", s(&slice16(&string_or_empty(row.get("question")), 0, Some(300)))), ("answer", s(&said))])
        })
        .collect();
    (targets.iter().map(|row| row_key(row)).collect(), docent_core::js::stringify(&arr(input)).unwrap_or_default())
}

/// 모델 출력 → `{id: keywords}`. 요청한 id만 받는다. 출력에 빠진 id는 뽑을 단어가 없는 것으로 기록해 반복 호출을 막는다.
/// 형식이 틀리면 상태 없는 오류(호출자가 502 로 바꾼다).
pub fn parse_extract(raw: &str, ids: &[JsValue]) -> Result<JsObject> {
    let value = docent_core::js::parse(crate::learning::strip_fence(raw))?;
    let Some(items) = value.get("items").as_array().filter(|_| value.truthy()) else {
        return Err(Error::internal("용어 추출 결과 형식이 올바르지 않아요."));
    };
    let mut result = JsObject::new();
    for id in ids {
        result.set(&string_of(id), arr(vec![]));
    }
    for item in items {
        let id = item.get("id");
        if !item.truthy() || !ids.iter().any(|known| jv::map_key(known) == jv::map_key(id)) {
            continue;
        }
        result.set(&string_of(id), parse_keywords(item.get("keywords")).unwrap_or_else(|| arr(vec![])));
    }
    Ok(result)
}

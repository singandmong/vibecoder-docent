//! 바이브코딩 사전의 가벼운 목록과 누를 때 받는 상세. 목록은 문맥과 답을 싣지 않는다. 고르기와 정렬은 `wiki::wiki`, `learning::learning_items` 와 같다.
//! 단어의 한 줄 뜻은 쉬운 풀이(`glossary`)가 있으면 그 첫 뜻, 없으면 처음 나온 풀이다. 새 문답이 뜻을 바꾸지 않는다(ADR 0152).
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};

use docent_core::i18n::{Lang, t};
use docent_core::js::{JsObject, JsValue, cmp_utf16, locale_compare_root, slice16, to_js_string};

use crate::error::{Error, Result};
use crate::glossary;
use crate::jv::{self, arr, map_key, object, s, string_of};
use crate::learning::{Records, learning_view, record_index};
use crate::store::{Store, profile_from, row_key};
use crate::wiki::{answer_of, context_of, glossary_term};

const MAX_RELATED: usize = 8;
const MAX_TERM_CONTEXTS: usize = 60;
const SAMPLE_MAX: i64 = 200;

struct Term {
    key: String,
    term: JsValue,
    gloss: JsValue,
    count: usize,
    last_seen: JsValue,
    rows: Vec<usize>,
}

struct Terms {
    list: Vec<Term>,
    /// `pairs[a][b]`: 단어 a 와 b 가 같은 문답에 함께 나온 횟수. 양쪽 모두에 센다.
    pairs: Vec<HashMap<usize, usize>>,
    pending: f64,
}

fn collect(rows: &[JsValue]) -> Result<Terms> {
    let mut list: Vec<Term> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut pairs: Vec<HashMap<usize, usize>> = Vec::new();
    let mut pending = 0.0;
    for (index, row) in rows.iter().enumerate() {
        if !row.get("answer").get("raw").truthy() {
            continue;
        }
        let Some(keywords) = row.get("keywords").as_array() else {
            pending += 1.0;
            continue;
        };
        let ts = string_of(row.get("ts"));
        let mut seen = BTreeSet::new();
        for keyword in keywords {
            let (term, gloss) = (keyword.get("term"), keyword.get("gloss"));
            if !glossary_term(term) {
                continue;
            }
            let Some(text) = term.as_str() else {
                return Err(Error::internal("Cannot read properties of undefined (reading 'toLowerCase')"));
            };
            let key = text.to_utf8_lossy().to_lowercase();
            let i = *at.entry(key.clone()).or_insert_with(|| {
                list.push(Term { key, term: term.clone(), gloss: gloss.clone(), count: 0, last_seen: row.get("ts").clone(), rows: vec![] });
                list.len() - 1
            });
            let entry = &mut list[i];
            entry.count += 1;
            if cmp_utf16(&ts, &string_of(&entry.last_seen)) != Ordering::Less {
                entry.last_seen = row.get("ts").clone();
            }
            if entry.rows.last() != Some(&index) {
                entry.rows.push(index);
            }
            seen.insert(i);
        }
        pairs.resize_with(list.len(), HashMap::new);
        for &a in &seen {
            for &b in &seen {
                if a != b {
                    *pairs[a].entry(b).or_insert(0) += 1;
                }
            }
        }
    }
    Ok(Terms { list, pairs, pending })
}

impl Terms {
    /// 화면 순서(`wiki::wiki` 와 같다)의 자리들.
    fn order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.list.len()).collect();
        let l = &self.list;
        order.sort_by(|&a, &b| l[b].count.cmp(&l[a].count).then_with(|| locale_compare_root(&string_of(&l[b].last_seen), &string_of(&l[a].last_seen))));
        order
    }

    /// `[{key, term}]`. 많이 같이 나온 순, 같으면 전체 count 가 큰 단어, 그래도 같으면 key 순.
    fn related(&self, i: usize) -> JsValue {
        let l = &self.list;
        let mut with: Vec<(usize, usize)> = self.pairs.get(i).into_iter().flatten().map(|(&b, &n)| (b, n)).collect();
        with.sort_by(|x, y| y.1.cmp(&x.1).then(l[y.0].count.cmp(&l[x.0].count)).then_with(|| l[x.0].key.cmp(&l[y.0].key)));
        arr(with.into_iter().take(MAX_RELATED).map(|(b, _)| object([("key", s(&l[b].key)), ("term", l[b].term.clone())])).collect())
    }

    fn summary(&self, i: usize, book: &Book) -> JsObject {
        let e = &self.list[i];
        let easy = book.entry(&e.key).get("senses").as_array().and_then(|list| list.first()).map(|sense| sense.get("easy")).filter(|easy| easy.truthy());
        let mut out = JsObject::new();
        out.set("key", s(&e.key));
        out.set("term", e.term.clone());
        out.set("gloss", easy.unwrap_or(&e.gloss).clone());
        out.set("count", JsValue::Number(e.count as f64));
        out.set("lastSeen", e.last_seen.clone());
        out.set("related", self.related(i));
        out
    }
}

/// 한 프로필, 한 언어의 쉬운 풀이.
pub struct Book {
    pub file: JsValue,
    pub lang: Lang,
    pub profile_id: String,
}

impl Book {
    fn entry(&self, key: &str) -> &JsValue {
        glossary::entry(&self.file, self.lang, &self.profile_id, key)
    }
}

/// 단어를 풀이할 재료. 없는 단어는 404.
pub fn material(rows: &[JsValue], key: &str, lang: Lang) -> Result<glossary::Material> {
    let all = collect(rows)?;
    let entry = all.list.iter().find(|e| e.key == key).ok_or_else(|| Error::new(404, t(lang, "server.review.term_missing")))?;
    let (mut glosses, mut seen) = (Vec::new(), Vec::new());
    for &r in entry.rows.iter().rev() {
        for keyword in rows[r].get("keywords").as_array().into_iter().flatten() {
            let gloss = string_of(keyword.get("gloss"));
            if string_of(keyword.get("term")).to_lowercase() == key && !glosses.contains(&gloss) {
                glosses.push(gloss);
            }
        }
        if seen.len() < 3 {
            seen.push(string_of(context_of(&rows[r], &JsValue::Null).get("headline")));
        }
    }
    Ok(glossary::Material { term: string_of(&entry.term), glosses, seen })
}

/// `{terms:[{key, term, gloss, count, lastSeen, related}], pending}`
pub fn terms(rows: &[JsValue], book: &Book) -> Result<JsValue> {
    let all = collect(rows)?;
    let list = all.order().into_iter().map(|i| JsValue::Object(all.summary(i, book))).collect();
    Ok(object([("terms", arr(list)), ("pending", JsValue::Number(all.pending))]))
}

/// 단어 하나와 쉬운 풀이(`senses`, 아직 없으면 null), 그 단어가 나온 문답 최신순 60개, 그 답들. 없는 단어는 404.
pub fn term(rows: &[JsValue], key: &str, book: &Book) -> Result<JsValue> {
    let lang = book.lang;
    let all = collect(rows)?;
    let Some(i) = all.list.iter().position(|e| e.key == key) else {
        return Err(Error::new(404, t(lang, "server.review.term_missing")));
    };
    let mut picked: Vec<&JsValue> = all.list[i].rows.iter().map(|&r| &rows[r]).collect();
    picked.sort_by(|a, b| locale_compare_root(&string_of(b.get("ts")), &string_of(a.get("ts"))));
    picked.truncate(MAX_TERM_CONTEXTS);
    let mut answers = JsObject::new();
    let contexts = picked
        .iter()
        .map(|row| {
            let id = row_key(row);
            answers.insert(to_js_string(&id), answer_of(row));
            context_of(row, &id)
        })
        .collect();
    let mut out = all.summary(i, book);
    out.set("senses", book.entry(key).get("senses").or(&JsValue::Null).clone());
    out.set("contexts", arr(contexts));
    out.set("answers", JsValue::Object(answers));
    Ok(JsValue::Object(out))
}

/// 사용자가 직접 물은 설명 중 가장 최근 것의 질문. 원본 문답이 없는 설명은 건너뛴다.
fn sample(item: &JsValue, records: &Records) -> JsValue {
    let list = item.get("explanations").as_array().map(Vec::as_slice).unwrap_or_default();
    let question = list.iter().rev().find_map(|e| {
        let record = records.get(&map_key(e.get("recordId"))).filter(|r| r.get("answer").truthy())?;
        let own = e.get("auto");
        let auto = if own.is_nullish() { record.get("auto").truthy() } else { own.truthy() };
        (!auto).then(|| string_of(record.get("question")))
    });
    let text = question.map(|q| q.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    s(&slice16(&text, 0, Some(SAMPLE_MAX)))
}

fn profile_items<'a>(state: &'a JsValue, profile_id: &JsValue) -> impl Iterator<Item = &'a JsValue> {
    state.get("items").as_array().into_iter().flatten().filter(move |i| jv::strict_eq(i.get("profileId"), profile_id))
}

/// `{topics:[{id, concept, status, questionCount, autoCount, lastSeen, domains, sample}]}` lastSeen 최신순.
pub async fn topics(store: &Store, profile_id: &JsValue) -> Result<JsValue> {
    let state = store.read_state().await?;
    profile_from(&state, profile_id, store.lang())?;
    let records = record_index(&state, profile_id);
    let mut items: Vec<&JsValue> = profile_items(&state, profile_id).collect();
    items.sort_by(|a, b| locale_compare_root(&string_of(b.get("lastSeen")), &string_of(a.get("lastSeen"))));
    let list = items
        .into_iter()
        .map(|item| {
            let mut out = JsObject::new();
            for key in ["id", "concept", "status", "questionCount", "autoCount", "lastSeen", "domains"] {
                out.set(key, item.get(key).clone());
            }
            out.set("sample", sample(item, &records));
            JsValue::Object(out)
        })
        .collect();
    Ok(object([("topics", arr(list))]))
}

/// `/api/learning` 의 항목 하나. 없으면 404.
pub async fn topic(store: &Store, profile_id: &JsValue, id: &str) -> Result<JsValue> {
    let state = store.read_state().await?;
    profile_from(&state, profile_id, store.lang())?;
    let records = record_index(&state, profile_id);
    let item = profile_items(&state, profile_id)
        .find(|i| jv::is_str(i.get("id"), id))
        .ok_or_else(|| Error::new(404, t(store.lang(), "server.learning.item_missing")))?;
    learning_view(item, &records, store.lang())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_book() -> Book {
        Book { file: object([]), lang: Lang::Ko, profile_id: "default".into() }
    }

    #[test]
    fn a_newer_answer_does_not_replace_the_meaning() {
        let said = |ts: &str, gloss: &str| {
            let mut r = row(1, &[], ts);
            jv::set(&mut r, "keywords", arr(vec![object([("term", s("토큰")), ("gloss", s(gloss))])]));
            r
        };
        let rows = [said("2026-01-01T00:00:00Z", "출입증"), said("2026-01-02T00:00:00Z", "색 이름표"), said("2026-01-03T00:00:00Z", "출입증")];
        let gloss = |book: &Book| string_of(terms(&rows, book).unwrap().get("terms").as_array().unwrap()[0].get("gloss"));
        assert_eq!(gloss(&no_book()), "출입증");
        let found = material(&rows, "토큰", Lang::Ko).unwrap();
        assert_eq!(found.glosses, ["출입증", "색 이름표"]);
        let file = object([]);
        let mut book = Book { file, ..no_book() };
        jv::set(&mut book.file, "ko:default:토큰", object([("senses", arr(vec![object([("easy", s("디지털 출입증이에요."))])]))]));
        assert_eq!(gloss(&book), "디지털 출입증이에요.");
        assert_eq!(term(&rows, "토큰", &book).unwrap().get("senses").as_array().unwrap().len(), 1);
        assert_eq!(term(&rows, "토큰", &no_book()).unwrap().get("senses"), &JsValue::Null);
    }

    fn row(id: usize, terms: &[&str], ts: &str) -> JsValue {
        let keywords = terms.iter().map(|t| object([("term", s(t)), ("gloss", s("g"))])).collect();
        object([
            ("recordId", s(&format!("r{id}"))),
            ("ts", s(ts)),
            ("question", s("q")),
            ("answer", object([("raw", s("a"))])),
            ("keywords", arr(keywords)),
        ])
    }

    #[test]
    fn review_related_counts_every_row_and_term_caps_at_60() {
        // Rust 는 70건 모두 Cargo 와, 앞 7건만 Tokio 와 같이 나온다. Tokio 가 여섯 건 자르기 밖(옛 문답)에만 있어도 세어야 한다.
        let mut rows: Vec<JsValue> = (0..70).map(|i| row(i, &["Rust", "Cargo"], &format!("2026-02-{:02}T00:00:00Z", 1 + i % 28))).collect();
        for i in 0..7 {
            rows.push(row(100 + i, &["Rust", "Tokio", "줄"], "2025-01-01T00:00:00Z"));
        }
        rows.push(row(200, &["Serde"], "2026-03-01T00:00:00Z"));
        let list = terms(&rows, &no_book()).unwrap();
        let first = &list.get("terms").as_array().unwrap()[0];
        assert_eq!(first.get("key"), &s("rust"));
        assert_eq!(first.get("count"), &JsValue::Number(77.0));
        let rel = |key: &str, term: &str| object([("key", s(key)), ("term", s(term))]);
        assert_eq!(first.get("related"), &arr(vec![rel("cargo", "Cargo"), rel("tokio", "Tokio")]));
        assert!(first.get("contexts").is_nullish());

        let detail = term(&rows, "rust", &no_book()).unwrap();
        assert_eq!(detail.get("contexts").as_array().unwrap().len(), 60);
        assert_eq!(detail.get("answers").as_object().unwrap().len(), 60);
        assert_eq!(term(&rows, "tokio", &no_book()).unwrap().get("related"), &arr(vec![rel("rust", "Rust")]));
        assert_eq!(term(&rows, "없음", &no_book()).unwrap_err().status, 404);
    }
}

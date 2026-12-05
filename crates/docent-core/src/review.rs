//! 답 속 용어(풀이) 규칙과 용어집(`app/review.mjs` 의 `extractTerms`, `glossary`). 용어는 `(` 바로 앞 토큰, 풀이는 괄호 안, 중첩 없음.
//! 규칙은 답의 언어(ADR 0095 2절)로 고른다. ko 는 0.x 와 같고, en 은 괄호 앞 공백 하나를 허용하고, zh-CN 은 한자 용어와 전각 괄호를 받는다.
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::i18n::Lang;
use crate::js::{JS_WS_CLASS, JsValue, trim, utf16_len};

// ponytail: JS 정규식(u 없음)은 `{0,23}`, `{2,80}` 을 UTF-16 단위로 센다. 여기서는 글자로 센다. 풀이 안에 BMP 밖 글자(이모지)가 있을 때만 경계가 다르다.
static TERM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r#"(?:^|[{JS_WS_CLASS}"“'(,·])([가-힣A-Za-z][가-힣A-Za-z0-9._/\-]{{0,23}})\(([^()\n]{{2,80}})\)"#)).expect("term regex")
});
static TERM_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r#"(?:^|[{JS_WS_CLASS}"“'(,·])([가-힣A-Za-z][가-힣A-Za-z0-9._/\-]{{0,23}}) ?\(([^()\n]{{2,80}})\)"#)).expect("term regex")
});
// 중국어는 띄어쓰기가 없어 한자 용어의 앞 경계를 문장부호로만 본다. 라틴 용어는 앞이 라틴 글자만 아니면 된다.
static TERM_ZH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?:(?<![A-Za-z0-9._/\-])([A-Za-z][A-Za-z0-9._/\-]{{0,23}})|(?:^|(?<=[{JS_WS_CLASS}"“”'‘’(（,，、。：:；;「」《》!！?？]))([\u{{4E00}}-\u{{9FFF}}]{{1,12}})) ?[(（]([^()（）\n]{{2,80}})[)）]"#
    ))
    .expect("term regex")
});

/// `/(요|다|죠)[.!?]?$/`.
fn sentence_end(text: &str) -> bool {
    let text = text.strip_suffix(['.', '!', '?']).unwrap_or(text);
    text.ends_with(['요', '다', '죠'])
}

fn hangul(text: &str) -> bool {
    text.chars().any(|c| ('가'..='힣').contains(&c))
}

fn han(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

/// 풀이가 답 언어의 글자를 담는가.
fn gloss_in(gloss: &str, lang: Lang) -> bool {
    match lang {
        Lang::Ko => hangul(gloss),
        Lang::En => gloss.chars().any(|c| c.is_ascii_alphabetic()),
        Lang::ZhCn => gloss.chars().any(han),
    }
}

/// 숫자로 시작하거나(100명 데이터…), 화살표, 쉼표 둘 이상, 가운뎃점 셋 이상이면 나열이지 풀이가 아니다. zh-CN 은 `，` `、` 도 쉼표로 센다.
fn is_list(gloss: &str, lang: Lang) -> bool {
    let commas = if lang == Lang::ZhCn { gloss.matches([',', '，', '、']).count() } else { gloss.matches(',').count() };
    gloss.starts_with(|c: char| c.is_ascii_digit()) || gloss.contains('→') || commas >= 2 || gloss.matches('·').count() >= 3
}

/// 답에서 뽑은 용어 하나. `surface` 는 답에 적힌 겉모양 그대로(용어부터 닫는 괄호까지, 괄호 앞 공백과 전각 괄호 포함).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub term: String,
    pub gloss: String,
    pub surface: String,
}

/// raw 답에서 `lang` 규칙으로 용어 후보를 뽑는다. 같은 용어(소문자)는 처음 것만.
pub fn extract_term_spans(raw: &str, lang: Lang) -> Vec<Term> {
    let re = match lang {
        Lang::Ko => &TERM,
        Lang::En => &TERM_EN,
        Lang::ZhCn => &TERM_ZH,
    };
    let mut out: Vec<Term> = Vec::new();
    for m in re.captures_iter(raw).filter_map(Result::ok) {
        // 용어는 첫 용어 묶음(zh-CN 은 라틴 또는 한자 쪽), 풀이는 마지막 묶음이다.
        let (Some(whole), Some(term), Some(gloss)) = (m.get(0), m.get(1).or_else(|| m.get(2)), m.iter().flatten().last()) else { continue };
        let surface = &raw[term.start()..whole.end()];
        let (term, gloss) = (term.as_str(), trim(gloss.as_str()));
        if !gloss_in(gloss, lang) || is_list(gloss, lang) {
            continue;
        }
        if lang == Lang::Ko && (sentence_end(gloss) || (utf16_len(term) >= 3 && sentence_end(term))) {
            continue;
        }
        let key = term.to_lowercase();
        if out.iter().any(|t| t.term.to_lowercase() == key) {
            continue;
        }
        out.push(Term { term: term.to_string(), gloss: gloss.to_string(), surface: surface.to_string() });
    }
    out
}

/// `extract_term_spans` 의 `(term, gloss)`.
pub fn extract_terms_in(raw: &str, lang: Lang) -> Vec<(String, String)> {
    extract_term_spans(raw, lang).into_iter().map(|t| (t.term, t.gloss)).collect()
}

/// ko 규칙(0.x `extractTerms`). 다른 crate 가 언어를 넘기기 전까지의 입구.
pub fn extract_terms(raw: &str) -> Vec<(String, String)> {
    extract_terms_in(raw, Lang::Ko)
}

/// JS `a < b`: 둘 다 문자열이면 UTF-16 순, 둘 다 숫자면 수, 그 밖(undefined 등)은 거짓.
fn js_lt(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::String(a), JsValue::String(b)) => a < b,
        (JsValue::Number(a), JsValue::Number(b)) => a < b,
        _ => false,
    }
}

/// 기록 한 줄의 용어(`termsOf`). 학습 분류가 뽑은 keywords 가 먼저, 그다음 Jev 가 거른 저장값이나(`termsBy: "jev"`) 답에서 다시 뽑은 규칙 결과.
/// 규칙 결과를 읽을 때 다시 뽑으므로 규칙 개선이 옛 기록에도 적용된다.
fn terms_of(r: &JsValue) -> Vec<(JsValue, JsValue)> {
    let pair = |t: &JsValue| (t.get("term").clone(), t.get("gloss").clone());
    let mut out: Vec<_> = r.get("keywords").as_array().map_or_else(Vec::new, |k| k.iter().map(pair).collect());
    if r.get("termsBy").as_str().is_some_and(|by| by.eq_str("jev")) {
        out.extend(r.get("terms").as_array().into_iter().flatten().map(pair));
    } else {
        let raw = r.get("answer").get("raw").as_str().map(|raw| raw.to_utf8_lossy()).unwrap_or_default();
        // 기록의 `lang`(만든 때 언어, 없으면 ko) 규칙으로 다시 뽑는다.
        let lang = r.get("lang").as_str().and_then(|l| Lang::parse(&l.to_utf8_lossy())).unwrap_or_default();
        out.extend(extract_terms_in(&raw, lang).into_iter().map(|(t, g)| (JsValue::str(&t), JsValue::str(&g))));
    }
    out
}

/// 프로필 문답 기록 → `[{term, gloss, count, lastSeen}]`. 같은 용어(소문자)는 한 줄에 한 번만 센다. count 내림차순, 같으면 최근순.
/// 마지막으로 본 풀이를 쓴다. 0.x 비교 함수는 같은 값에도 -1 을 돌려 V8 정렬이 동률을 뒤집는다. 뒤집은 목록의 안정 정렬로 같게 한다.
// ponytail: 0.x 는 문자열이 아닌 term, null 용어 항목에서 TypeError(500) 를 낸다. 여기서는 그 항목만 건너뛴다.
pub fn glossary(rows: &[JsValue]) -> Vec<JsValue> {
    struct Entry {
        term: JsValue,
        gloss: JsValue,
        count: u32,
        last_seen: JsValue,
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for r in rows {
        let ts = r.get("ts");
        let mut seen = HashSet::new();
        for (term, gloss) in terms_of(r) {
            let Some(key) = term.as_str().map(|t| t.to_utf8_lossy().to_lowercase()) else { continue };
            if !seen.insert(key.clone()) {
                continue;
            }
            match index.get(&key) {
                None => {
                    index.insert(key, entries.len());
                    entries.push(Entry { term, gloss, count: 1, last_seen: ts.clone() });
                }
                Some(&at) => {
                    let g = &mut entries[at];
                    g.count += 1;
                    if js_lt(&g.last_seen, ts) {
                        g.last_seen = ts.clone();
                        g.gloss = gloss;
                    }
                }
            }
        }
    }
    entries.reverse();
    // 문자열이 아닌 lastSeen 은 가장 오래된 것으로 둔다(0.x 비교는 순서가 정해지지 않는다. Rust 정렬에는 전순서가 필요하다).
    entries.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| b.last_seen.as_str().cmp(&a.last_seen.as_str())));
    entries
        .into_iter()
        .map(|e| JsValue::object([("term", e.term), ("gloss", e.gloss), ("count", JsValue::Number(f64::from(e.count))), ("lastSeen", e.last_seen)]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 기대값은 node 의 `extractTerms` 출력이다.
    #[test]
    fn terms_match_node() {
        let pairs = |list: &[(&str, &str)]| list.iter().map(|(t, g)| (t.to_string(), g.to_string())).collect::<Vec<_>>();
        assert_eq!(extract_terms("API(프로그램끼리 대화하는 약속)로 비밀값을 가져와요."), pairs(&[("API", "프로그램끼리 대화하는 약속")]));
        assert_eq!(
            extract_terms("토큰(token)과 \"배포(서버에 올리기)\" 그리고 배포(다시 올리기), Doppler(비밀값 관리 서비스)·CI(자동 검사 과정)"),
            pairs(&[("배포", "서버에 올리기"), ("Doppler", "비밀값 관리 서비스"), ("CI", "자동 검사 과정")])
        );
        assert_eq!(extract_terms("있어요(그렇다고 해요) 목록(1, 2, 3) 화살(a → b) 좋다(나쁘다고 했다) abcdefghijklmnopqrstuvwxyz(설명 글자)"), vec![]);
        assert_eq!(extract_terms("x(가나다) 줄(한 줄 설명)"), pairs(&[("줄", "한 줄 설명")]));
    }
}

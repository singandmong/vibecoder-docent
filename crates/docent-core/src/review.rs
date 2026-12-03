//! 답 속 용어(한국어 풀이) 규칙(`app/review.mjs` 의 `extractTerms`). 용어는 `(` 바로 앞 토큰, 풀이는 괄호 안, 중첩 없음.
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::js::{JS_WS_CLASS, trim, utf16_len};

// ponytail: JS 정규식(u 없음)은 `{0,23}`, `{2,80}` 을 UTF-16 단위로 센다. 여기서는 글자로 센다. 풀이 안에 BMP 밖 글자(이모지)가 있을 때만 경계가 다르다.
static TERM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r#"(?:^|[{JS_WS_CLASS}"“'(,·])([가-힣A-Za-z][가-힣A-Za-z0-9._/\-]{{0,23}})\(([^()\n]{{2,80}})\)"#)).expect("term regex")
});

/// `/(요|다|죠)[.!?]?$/`.
fn sentence_end(text: &str) -> bool {
    let text = text.strip_suffix(['.', '!', '?']).unwrap_or(text);
    text.ends_with(['요', '다', '죠'])
}

fn hangul(text: &str) -> bool {
    text.chars().any(|c| ('가'..='힣').contains(&c))
}

/// 숫자로 시작하거나(100명 데이터…), 화살표·쉼표 둘 이상·가운뎃점 셋 이상이면 나열이지 풀이가 아니다.
fn is_list(gloss: &str) -> bool {
    gloss.starts_with(|c: char| c.is_ascii_digit()) || gloss.contains('→') || gloss.matches(',').count() >= 2 || gloss.matches('·').count() >= 3
}

/// raw 답에서 `(term, gloss)` 후보를 규칙으로 뽑는다. 같은 용어(소문자)는 처음 것만.
pub fn extract_terms(raw: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for m in TERM.captures_iter(raw).filter_map(Result::ok) {
        let term = &m[1];
        let gloss = trim(&m[2]);
        if !hangul(gloss) || is_list(gloss) || sentence_end(gloss) {
            continue;
        }
        if utf16_len(term) >= 3 && sentence_end(term) {
            continue;
        }
        let key = term.to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push((term.to_string(), gloss.to_string()));
    }
    out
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

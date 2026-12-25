//! 이번 질문과 겹치는 원문 조각과 지난 세션의 마지막 말(ADR 0152). 모델 호출 없이 글자 겹침으로만 고른다.
//! 전사가 길어 줄어든 앞부분과, 전사에 아예 없는 같은 프로젝트의 지난 세션을 도슨트가 볼 수 있게 한다.
use std::collections::{HashMap, HashSet};

use crate::evidence::frames;
use crate::js::{date_parse, to_iso_string};

pub const RELATED_HEADING: &str = "## 관련 기록 (이번 질문과 겹치는 원문 조각, 데이터)";
pub const PAST_HEADING: &str = "## 같은 프로젝트의 지난 작업 (지난 세션마다 AI가 마지막에 한 말, 데이터)";

/// 조각 하나의 글자 수, 고르는 조각 수, 한 세션에서 고르는 수.
const CHUNK: usize = 600;
const MAX_PICKS: usize = 8;
const PER_SESSION: usize = 3;
/// 서로 다른 말 조각이 이만큼은 겹쳐야 관련 있다고 본다.
const MIN_SHARED: usize = 3;
/// 가장 잘 맞는 조각 점수의 이 비율 아래는 버린다.
const KEEP: f64 = 0.4;
const LAST_WORDS: usize = 300;
/// 이보다 짧은 글("네", "진행해")은 조각으로 쓰지 않는다.
const MIN_CHARS: usize = 20;

/// 고를 후보 하나.
#[derive(Debug, Clone, PartialEq)]
pub struct Passage {
    /// 이 세션이면 None, 지난 세션이면 제목.
    pub session: Option<String>,
    pub user: bool,
    pub ts: Option<String>,
    /// 이 세션 기록의 근거 id. 지난 세션은 근거 단추로 열 수 없어 없다.
    pub reference: Option<String>,
    pub text: String,
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max { text.to_string() } else { format!("{}…", text.chars().take(max - 1).collect::<String>().trim_end()) }
}

/// 빈 줄 단위로 모아 `CHUNK` 자 안팎으로 나눈 글. 줄바꿈은 빈칸 하나로 줄인다.
fn chunks(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut size = CHUNK;
    for part in text.split("\n\n").map(flat).filter(|p| !p.is_empty()) {
        let len = part.chars().count();
        match out.last_mut() {
            Some(last) if size + len < CHUNK => {
                last.push(' ');
                last.push_str(&part);
                size += len + 1;
            }
            _ => {
                size = len;
                out.push(clip(&part, CHUNK));
            }
        }
    }
    out
}

/// 사용자와 AI가 한 말만 후보로 만든다. `skip` 은 이미 모델에게 온전히 준 근거 id.
pub fn passages(md: &str, session: Option<&str>, skip: &HashSet<&str>) -> Vec<Passage> {
    let mut out = Vec::new();
    for frame in frames(md) {
        let meta = |key: &str| frame.meta.get(key).as_str().map(|v| v.to_utf8_lossy());
        let user = match meta("role").as_deref() {
            Some("user") => true,
            Some("assistant") => false,
            _ => continue,
        };
        if frame.reference.is_some_and(|r| skip.contains(r)) {
            continue;
        }
        for text in chunks(frame.text).into_iter().filter(|t| t.chars().count() >= MIN_CHARS) {
            out.push(Passage {
                session: session.map(str::to_string),
                user,
                ts: meta("timestamp").filter(|t| !t.is_empty()),
                reference: frame.reference.filter(|_| session.is_none()).map(str::to_string),
                text,
            });
        }
    }
    out
}

/// 한 세션에서 메인 AI가 마지막에 한 말과 그 시각.
pub fn last_words(md: &str) -> Option<(Option<String>, String)> {
    frames(md).iter().rev().find_map(|frame| {
        let meta = |key: &str| frame.meta.get(key).as_str().map(|v| v.to_utf8_lossy()).filter(|v| !v.is_empty());
        let text = flat(frame.text);
        (meta("role").as_deref() == Some("assistant") && meta("agent").is_none() && text.chars().count() >= MIN_CHARS).then(|| (meta("timestamp"), clip(&text, LAST_WORDS)))
    })
}

/// 한글, 한자, 가나.
fn cjk(c: char) -> bool {
    matches!(c, '가'..='힣' | '\u{4E00}'..='\u{9FFF}' | '\u{3040}'..='\u{30FF}')
}

/// 비교 단위. 한글은 조사와 어미가 붙고 중국어는 띄어 쓰지 않아 두 글자씩, 그 밖은 낱말 그대로.
// ponytail: 형태소 분석도 뜻 비교도 아닌 글자 겹침이다. 다른 말로 물으면 놓친다. 놓치는 일이 잦으면 임베딩으로 바꾼다.
fn grams(text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    for word in text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        let chars: Vec<char> = word.chars().collect();
        for run in chars.chunk_by(|a, b| cjk(*a) == cjk(*b)) {
            if cjk(run[0]) {
                out.extend(run.windows(2).map(|w| w.iter().collect::<String>()));
            } else if run.len() >= 2 {
                out.insert(run.iter().collect());
            }
        }
    }
    out
}

/// `question`(두 배로 친다)과 `focus` 에 가장 많이 겹치는 조각을 골라 시간순으로 돌려준다.
pub fn pick<'a>(question: &str, focus: &str, all: &'a [Passage]) -> Vec<&'a Passage> {
    let (asked, about) = (grams(question), grams(focus));
    // 질문에 없는 말은 점수에 쓰이지 않는다. 겹치는 것만 남겨 긴 세션 여러 개에서도 메모리를 적게 쓴다.
    let texts: Vec<HashSet<String>> = all.iter().map(|p| grams(&p.text).into_iter().filter(|g| asked.contains(g) || about.contains(g)).collect()).collect();
    let mut seen_in: HashMap<&str, f64> = HashMap::new();
    for gram in asked.union(&about) {
        let n = texts.iter().filter(|t| t.contains(gram)).count();
        if n > 0 {
            seen_in.insert(gram, n as f64);
        }
    }
    let total = all.len() as f64;
    let mut scored: Vec<(f64, usize)> = texts
        .iter()
        .enumerate()
        .filter_map(|(i, text)| {
            let shared: Vec<(&str, f64)> = seen_in.iter().filter(|(g, _)| text.contains(**g)).map(|(g, n)| (*g, *n)).collect();
            let score = shared.iter().map(|(g, n)| (1.0 + total / n).ln() * if asked.contains(*g) { 2.0 } else { 1.0 }).sum::<f64>();
            (shared.len() >= MIN_SHARED).then_some((score, i))
        })
        .collect();
    // 점수가 같으면 뒤에 나온(더 최근) 조각.
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    let best = scored.first().map_or(0.0, |s| s.0);
    let mut per: HashMap<Option<&str>, usize> = HashMap::new();
    let mut texts_out = HashSet::new();
    let mut out: Vec<&Passage> = Vec::new();
    for (score, i) in scored {
        if out.len() == MAX_PICKS || score < best * KEEP {
            break;
        }
        let p = &all[i];
        // 이 세션 앞부분에는 상한을 두지 않는다.
        let count = per.entry(p.session.as_deref()).or_default();
        if (p.session.is_some() && *count == PER_SESSION) || !texts_out.insert(p.text.as_str()) {
            continue;
        }
        *count += 1;
        out.push(p);
    }
    out.sort_by(|a, b| a.ts.cmp(&b.ts));
    out
}

/// `about` 과 겹치는 정도. 드문 말이 겹칠수록 크고, 겹치는 말이 `MIN_SHARED` 개보다 적으면 0 이다.
pub fn closeness(about: &str, texts: &[String]) -> Vec<f64> {
    let asked = grams(about);
    let shared: Vec<HashSet<String>> = texts.iter().map(|text| grams(text).into_iter().filter(|g| asked.contains(g)).collect()).collect();
    let mut seen_in: HashMap<&str, f64> = HashMap::new();
    for gram in shared.iter().flatten() {
        *seen_in.entry(gram).or_default() += 1.0;
    }
    shared.iter().map(|text| if text.len() < MIN_SHARED { 0.0 } else { text.iter().map(|g| (1.0 + texts.len() as f64 / seen_in[g.as_str()]).ln()).sum() }).collect()
}

/// `YYYY-MM-DD HH:MM`(이 컴퓨터 시각). 해를 넘긴 세션도 앞뒤를 알 수 있게 해를 쓴다.
pub fn stamp(ts: Option<&str>, offset_min: i64) -> Option<String> {
    let iso = to_iso_string(date_parse(ts?)? + offset_min as f64 * 60_000.0)?;
    Some(format!("{} {}", iso.get(..10)?, iso.get(11..16)?))
}

/// 모델에게 보일 한 줄. 이 세션 조각은 줄 끝에 근거 id 를 붙인다.
pub fn line(p: &Passage, offset_min: i64) -> String {
    let when = stamp(p.ts.as_deref(), offset_min).map(|t| format!("{t}, ")).unwrap_or_default();
    let who = if p.user { "사용자" } else { "AI" };
    let place = p.session.as_ref().map_or_else(|| "이 세션".to_string(), |title| format!("지난 세션 \"{title}\""));
    let cite = p.reference.as_ref().map(|r| format!(" [ref:{r}]")).unwrap_or_default();
    format!("- {when}{who}, {place}: \"{}\"{cite}", p.text)
}

/// 지난 세션 한 줄.
pub fn past_line(title: &str, ts: Option<&str>, words: &str, offset_min: i64) -> String {
    let when = stamp(ts, offset_min).map(|t| format!("{t}, ")).unwrap_or_default();
    format!("- {when}\"{title}\": \"{words}\"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::prepare_evidence;

    fn passage(session: Option<&str>, ts: &str, text: &str) -> Passage {
        Passage { session: session.map(str::to_string), user: false, ts: Some(ts.into()), reference: None, text: text.into() }
    }

    #[test]
    fn picks_the_earlier_state_that_matches_the_question_in_time_order() {
        let mut all: Vec<Passage> = (0..30).map(|i| passage(None, &format!("2026-12-02T00:00:{i:02}Z"), &format!("다른 이야기 {i} 번째, 메일 설정과 글꼴 크기를 바꿨습니다"))).collect();
        all.push(passage(Some("결제 1차"), "2026-12-05T01:00:00Z", "장바구니 배송비를 주문마다 3000원으로 고정했습니다"));
        all.push(passage(Some("결제 0차"), "2026-12-01T01:00:00Z", "장바구니 배송비 계산은 무게에 따라 달라집니다"));
        let got = pick("배송비 전에는 어떻게 계산했어?", "장바구니 배송비를 무료로 바꿨습니다", &all);
        assert_eq!(got.iter().map(|p| p.session.as_deref()).collect::<Vec<_>>(), [Some("결제 0차"), Some("결제 1차")]);
        assert!(pick("zebra", "", &all).is_empty(), "겹치는 말이 없으면 아무것도 주지 않는다");
        let zh = [passage(Some("旧"), "2025-12-31T23:00:00Z", "购物车运费按重量计算")];
        assert_eq!(pick("购物车运费以前是怎么算的", "", &zh).len(), 1);
        assert!(line(&zh[0], 0).starts_with("- 2025-12-31 23:00, AI, 지난 세션 \"旧\""));
        assert!(pick("", "", &[]).is_empty());
    }

    #[test]
    fn closeness_prefers_rare_shared_words() {
        let texts = ["로그인 토큰 만료 시간".to_string(), "로그인 화면 버튼 크기".to_string(), "메일".to_string()];
        let got = closeness("로그인 토큰 만료가 왜 짧아?", &texts);
        assert!(got[0] > 0.0 && got[1] == 0.0 && got[2] == 0.0, "{got:?}");
    }

    #[test]
    fn one_past_session_does_not_crowd_out_the_others() {
        let mut all: Vec<Passage> = (0..9).map(|i| passage(Some("가"), "2026-12-01T00:00:00Z", &format!("로그인 토큰 만료 시간을 늘렸습니다 {i}{i}"))).collect();
        all.push(passage(Some("나"), "2026-12-02T00:00:00Z", "로그인 토큰 만료 시간을 줄였습니다"));
        let got = pick("로그인 토큰 만료 시간", "", &all);
        assert_eq!(got.iter().filter(|p| p.session.as_deref() == Some("가")).count(), PER_SESSION);
        assert_eq!(got.iter().filter(|p| p.session.as_deref() == Some("나")).count(), 1);
    }

    #[test]
    fn passages_skip_what_was_sent_and_only_this_session_is_citable() {
        let md = "# 세션\n\n## user\n\n로그인 화면을 새로 만들어 주세요, 버튼은 크게\n\n## assistant\n\n로그인 화면을 만들고 버튼 크기를 48로 키웠습니다\n";
        let prepared = prepare_evidence(md, "s1").unwrap();
        let sent: HashSet<&str> = [prepared.sources[0].id.as_str()].into();
        let own = passages(&prepared.transcript, None, &sent);
        assert_eq!(own.len(), 1, "이미 보낸 사용자 말은 뺀다");
        let shown = line(&own[0], 0);
        assert!(shown.starts_with("- AI, 이 세션: \"로그인 화면을 만들고") && shown.ends_with(&format!("[ref:{}]", prepared.sources[1].id)), "{shown}");
        let past = passages(&prepared.transcript, Some("옛 작업"), &HashSet::new());
        assert_eq!(past.len(), 2);
        assert!(past.iter().all(|p| p.reference.is_none()));
        assert_eq!(last_words(&prepared.transcript).unwrap().1, "로그인 화면을 만들고 버튼 크기를 48로 키웠습니다");
        assert_eq!(last_words("# 세션\n"), None);
    }

    #[test]
    fn long_text_becomes_bounded_chunks() {
        let text = format!("{}\n\n짧은 문단\n\n둘째 문단\n\n{}", "가".repeat(2000), "나".repeat(590));
        let got = chunks(&text);
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(|c| c.chars().count() <= CHUNK));
        assert_eq!(got[1], "짧은 문단 둘째 문단");
    }
}

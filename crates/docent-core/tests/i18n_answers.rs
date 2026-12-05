//! 세 언어 표본 답이 답 읽기, 인용 뽑기, 텔레그램 변환, 용어 추출을 지나는지(ADR 0095 5절).
use docent_core::evidence::{MarkOpts, Prepared, extract_citations, extract_citations_indexed, prepare_evidence};
use docent_core::i18n::Lang;
use docent_core::js::JsValue;
use docent_core::review::{Term, extract_term_spans, extract_terms, glossary};
use docent_core::slots::parse_answer;
use docent_core::telegram_format::{answer_messages, answer_messages_in};
use docent_core::evidence::SourceWriter;

fn transcript() -> (Prepared, Vec<String>) {
    let mut writer = SourceWriter::new("claude", None);
    let blocks: Vec<String> = ["첫 요청", "두 번째 기록"]
        .iter()
        .enumerate()
        .map(|(i, body)| writer.mark(&JsValue::object([("uuid", JsValue::str(&format!("u{i}")))]), body, MarkOpts { role: Some("user"), ..MarkOpts::default() }))
        .collect();
    let prepared = prepare_evidence(&format!("# 세션\n\n{}", blocks.join("\n\n")), "s1").unwrap();
    let ids = prepared.sources.iter().map(|s| s.id.clone()).collect();
    (prepared, ids)
}

/// (상태 이모지 결론, 설명, 자세히 머리, 근거 머리, 없음 표식)으로 표본 답을 만든다.
fn answer(head: &str, explain: &str, detail: &str, evidence: &str, refs: &str) -> String {
    format!("✅ {head}\n\n{explain}\n\n{detail}\n- 하나\n- 둘\n\n{evidence} {refs}")
}

/// 언어마다 기본 꼴, 그리고 다른 언어의 콜론을 섞은 꼴과 라틴 표식의 대소문자 변형.
const MARKERS: [(&str, &str, &str); 6] = [
    ("더 자세히:", "근거:", "없음"),
    ("More details:", "Evidence:", "none"),
    ("更多细节：", "依据：", "无"),
    ("More details：", "依据:", "无"),
    ("更多细节:", "Evidence：", "none"),
    ("MORE DETAILS:", "EVIDENCE:", "None"),
];

#[test]
fn every_language_marker_set_parses_in_every_answer_language() {
    let (prepared, ids) = transcript();
    let refs = format!("[ref:{}] [ref:{}]", ids[0], ids[1]);
    let bodies = [("결론이에요", "설명이에요."), ("It is done", "Here is why."), ("已经完成", "原因如下。")];
    // 답 언어와 표식 언어를 모두 섞는다(표식만 다른 언어로 쓴 답 포함).
    for (head, explain) in bodies {
        for (detail, evidence, none) in MARKERS {
            let raw = answer(head, explain, detail, evidence, &refs);
            let parsed = parse_answer(&raw);
            assert_eq!(parsed.status, Some("done"), "{raw}");
            assert_eq!(parsed.headline, head);
            assert_eq!(parsed.explain, explain);
            assert_eq!(parsed.details, vec!["- 하나\n- 둘".to_string()], "{raw}");

            for cited in [extract_citations(&raw, &prepared), extract_citations_indexed(&raw, &prepared, &[])] {
                assert_eq!(cited.citations.iter().map(|c| c.id.clone()).collect::<Vec<_>>(), ids, "{raw}");
                assert!(cited.raw.ends_with("- 둘"), "{}", cited.raw);
            }

            let none_raw = answer(head, explain, detail, evidence, none);
            assert_eq!(parse_answer(&none_raw).details, vec!["- 하나\n- 둘".to_string()]);
            let cited = extract_citations(&none_raw, &prepared);
            assert!(cited.citations.is_empty() && cited.raw.ends_with("- 둘"), "{}", cited.raw);

            let html = answer_messages(&raw, 3800).join("\n");
            assert!(html.contains("<blockquote expandable>더 자세히\n"), "{html}");
            assert!(!html.contains("[ref:") && !html.contains(evidence), "{html}");
        }
    }
}

#[test]
fn telegram_titles_follow_the_screen_language() {
    let raw = answer("It is done", "Here is why.", "더 자세히:", "근거:", "없음");
    for (lang, title) in [(Lang::Ko, "더 자세히"), (Lang::En, "More details"), (Lang::ZhCn, "更多细节")] {
        let html = answer_messages_in(&raw, 3800, lang).join("\n");
        assert!(html.starts_with("✅ <b>It is done</b>"), "{html}");
        assert!(html.contains(&format!("<blockquote expandable>{title}\n")), "{html}");
    }
}

/// 다른 언어 표식은 근거 푸터처럼 보이는 평범한 끝 문장을 떼지 않는다. ko `근거:` 는 0.x 와 같이 무엇이 오든 뗀다.
#[test]
fn foreign_footers_need_a_reference_or_none() {
    let (prepared, _) = transcript();
    let prose = "✅ Done\n\nEvidence: the logs show it passed.";
    assert_eq!(extract_citations(prose, &prepared).raw, prose);
    assert_eq!(parse_answer(prose).explain, "Evidence: the logs show it passed.");
    assert_eq!(extract_citations("✅ 끝\n\n근거: 로그", &prepared).raw, "✅ 끝");
    // 자세히 머리는 그 줄 하나만 있어야 한다.
    assert!(parse_answer("✅ Done\n\nMore details: see below").details.is_empty());
    assert_eq!(parse_answer("✅ Done\n\nMore details :\nbody").details, vec!["body".to_string()]);
}

fn term(term: &str, gloss: &str, surface: &str) -> Term {
    Term { term: term.into(), gloss: gloss.into(), surface: surface.into() }
}

#[test]
fn terms_are_extracted_by_answer_language_with_their_surface() {
    let ko = "API(프로그램끼리 대화하는 약속)로 가져와요. 배포 (서버에 올리기)는 공백이 있어 빼요.";
    assert_eq!(extract_term_spans(ko, Lang::Ko), vec![term("API", "프로그램끼리 대화하는 약속", "API(프로그램끼리 대화하는 약속)")]);
    assert_eq!(extract_terms(ko), vec![("API".to_string(), "프로그램끼리 대화하는 약속".to_string())]);

    // en, zh-CN 은 `**용어** (풀이)` 꼴만. 표본 1차에서 뽑힌 쓰레기와 같은 모양(맨 괄호, 코드 풀이, 코드 안)은 하나도 나오지 않아야 한다.
    let en = "The **cache** (a quick copy kept nearby) is warm. **API**（a contract between programs） and **Rate limit**(a cap on requests) too.\n\
        I committed it (recommended) as `abc1234` (the hash). Set the **key** (`FAL_KEY`) first.\n\
        Inline `**x** (inside code)` and **Steps** (1, 2, 3) and **three word term** (too long here) and **Note** (참고) are skipped.\n\
        ```js\nconst **y** (in a fence) = render(props);\n```\n**cache** (again, ignored)";
    assert_eq!(
        extract_term_spans(en, Lang::En),
        vec![
            term("cache", "a quick copy kept nearby", "**cache** (a quick copy kept nearby)"),
            term("API", "a contract between programs", "**API**（a contract between programs）"),
            term("Rate limit", "a cap on requests", "**Rate limit**(a cap on requests)"),
        ]
    );

    let zh = "我们先清空缓存（临时存放数据的地方），然后**缓存**（临时存放数据的地方）就空了。用**API** (应用程序接口)取数据。\n\
        **部署**(把代码放到服务器)也行。第 3 章 (admin 门户数据) 和 **BLOCK**（`tee` 管道会把失败藏起来）不算。\n\
        **这是一个超过八个汉字的片段**（解释）、**缓存英文**（cache）、**列表**（甲、乙、丙）都不算。";
    assert_eq!(
        extract_term_spans(zh, Lang::ZhCn),
        vec![
            term("缓存", "临时存放数据的地方", "**缓存**（临时存放数据的地方）"),
            term("API", "应用程序接口", "**API** (应用程序接口)"),
            term("部署", "把代码放到服务器", "**部署**(把代码放到服务器)"),
        ]
    );
    for (raw, lang) in [(en, Lang::En), (zh, Lang::ZhCn)] {
        for t in extract_term_spans(raw, lang) {
            assert!(raw.contains(&t.surface), "{}", t.surface);
        }
    }
}

#[test]
fn the_glossary_reads_each_record_with_the_language_it_was_made_in() {
    let row = |raw: &str, lang: Option<&str>| {
        let mut o = JsValue::object([("ts", JsValue::str("2026-12-05T00:00:00Z")), ("answer", JsValue::object([("raw", JsValue::str(raw))]))]);
        if let Some(lang) = lang {
            o.as_object_mut().unwrap().set("lang", JsValue::str(lang));
        }
        o
    };
    let rows = [row("API(프로그램 약속)", None), row("The **cache** (a quick copy) helps. The cache (unmarked) is not a term.", Some("en")), row("用缓存，**缓存**（临时副本）很快。", Some("zh-CN"))];
    let terms: Vec<String> = glossary(&rows).iter().map(|g| g.get("term").as_str().unwrap().to_utf8_lossy()).collect();
    assert_eq!(terms.len(), 3, "{terms:?}");
    for want in ["API", "cache", "缓存"] {
        assert!(terms.iter().any(|t| t == want), "{terms:?}");
    }
}

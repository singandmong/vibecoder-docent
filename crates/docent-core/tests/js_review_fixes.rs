//! 0.x(Node) 와 어긋났던 자리를 고정한다. 기대값은 Node 에서 확인한 값이다.
use docent_core::evidence::prepare_evidence;
use docent_core::js::{JsValue, iso_or_epoch, parse_iso_date, to_iso_string};
use docent_core::questions::questions_of;

fn iso(s: &str) -> Option<String> {
    parse_iso_date(s, |_| 0).and_then(to_iso_string)
}

#[test]
fn dates_roll_over_like_v8_and_reject_bad_offsets() {
    assert_eq!(
        iso("2026-02-29T00:00:00Z").as_deref(),
        Some("2026-03-01T00:00:00.000Z")
    );
    assert_eq!(
        iso("2026-04-31").as_deref(),
        Some("2026-05-01T00:00:00.000Z")
    );
    assert_eq!(iso("2026-03-01T00:00:00+24:00"), None);
    assert_eq!(iso("2026-03-01T00:00:00+23:60"), None);
    assert_eq!(
        iso("2026-03-01T00:00:00+23:59").as_deref(),
        Some("2026-02-28T00:01:00.000Z")
    );
    assert_eq!(iso("2026-02-32"), None);
    assert_eq!(iso_or_epoch("not-a-date"), "1970-01-01T00:00:00.000Z");
}

#[test]
fn local_offset_applies_only_to_offsetless_date_times() {
    let local = |_: f64| 540; // UTC+9
    let at = |s: &str| parse_iso_date(s, local).and_then(to_iso_string);
    assert_eq!(
        at("2026-03-01T09:00:00").as_deref(),
        Some("2026-03-01T00:00:00.000Z")
    );
    assert_eq!(
        at("2026-03-01T09:00:00Z").as_deref(),
        Some("2026-03-01T09:00:00.000Z")
    );
    assert_eq!(
        at("2026-03-01").as_deref(),
        Some("2026-03-01T00:00:00.000Z")
    );
}

#[test]
fn numeric_entity_surrogate_halves_recombine() {
    let args =
        parse(r#"{"html":"<label>split &#xD83D;&#xDE00; &#55357;&#56832; lone &#xD83D;</label>"}"#);
    let result = questions_of("omp", "ask", &args);
    assert_eq!(result.questions[0].question.to_utf8_lossy(), "split 😀 😀 lone \u{FFFD}");
}

/// 질문 1500 단위 자르기가 이모지 가운데를 자르면 라이브 사건 JSON 은 Node 처럼 짝 없는 서로게이트를 `\ud83d` 로 낸다.
#[test]
fn cut_question_keeps_lone_surrogate_in_event_json() {
    let text = format!("{}😀", "a".repeat(1499));
    let result = questions_of("omp", "ask", &JsValue::str(&text));
    let event = docent_core::event_text::question_event(&result.questions[0], &JsValue::Null);
    let json = docent_core::js::stringify(&event).unwrap();
    assert!(json.contains("a\\ud83d\""), "{}", &json[json.len() - 40..]);
}

fn parse(text: &str) -> JsValue {
    docent_core::js::parse(text).unwrap()
}

#[test]
fn excerpt_and_context_keep_lone_surrogates_for_json() {
    let body = format!("{}😀tail", "a".repeat(799));
    let md = format!(
        "<!-- docent-source {{\"v\":1,\"key\":\"{k}\",\"length\":{len},\"hash\":\"{h}\",\"role\":\"user\"}} -->\n{body}\n<!-- /docent-source -->",
        k = "a".repeat(64),
        len = body.encode_utf16().count(),
        h = docent_core::evidence::source_hash(&body),
    );
    let prepared = prepare_evidence(&md, "s").unwrap();
    // 800 단위에서 이모지(2단위)의 가운데가 잘린다.
    let json = docent_core::js::stringify(&prepared.sources[0].citation_js()).unwrap();
    assert!(json.contains("\\ud83d\""), "{json}");
}

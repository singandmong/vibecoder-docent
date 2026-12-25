//! `app/live.mjs` 의 순수한 부분(계획 §5.4). 1초 폴링, 파일 꼬리 읽기, 15초 조용함 뒤 결과 카드 보내기, Jev 분류(fetch)는 P2 몫이다.
use crate::js::JsValue;

/// 재생으로 보내는 카드 수 상한.
pub const REPLAY_MAX: usize = 5;
/// 한 번에 의미를 물어볼 후보 수 상한(Jev 분류 경로, P2).
pub const REPLAY_JUDGE_MAX: usize = 8;
/// 재생하는 알림 카드 수 상한. 답 카드 몫을 가져가지 않게 따로 센다.
pub const REPLAY_ALERT_MAX: usize = 3;

fn kind_is(ev: &JsValue, kind: &str) -> bool {
    ev.get("kind").as_str().is_some_and(|k| k.eq_str(kind))
}

/// 사건 카드 후보인가. 원격 판정은 사람이 답해야 하는 질문과 AI 글에만 한다.
pub fn is_candidate(ev: &JsValue) -> bool {
    kind_is(ev, "question") || kind_is(ev, "assistant")
}

/// 재생 꼬리에 남기는 사건. 사용자 발화는 카드가 아니지만 Jev 없이 차례의 끝을 가르는 데 쓴다.
pub fn is_kept(ev: &JsValue) -> bool {
    is_candidate(ev) || kind_is(ev, "user") || is_alert(ev)
}

/// 알림 카드인가(ADR 0162). `sub` 가 이미 있고 분류하지 않는다.
pub fn is_alert(ev: &JsValue) -> bool {
    kind_is(ev, "alert")
}

/// 최근 카드 `REPLAY_MAX` 장과 알림 `REPLAY_ALERT_MAX` 장만 차례대로 남긴다.
pub fn replay_tail(mut events: Vec<JsValue>) -> Vec<JsValue> {
    let alerts = events.iter().filter(|e| is_alert(e)).count();
    let (mut skip_alerts, mut skip) = (alerts.saturating_sub(REPLAY_ALERT_MAX), (events.len() - alerts).saturating_sub(REPLAY_MAX));
    events.retain(|e| {
        let left = if is_alert(e) { &mut skip_alerts } else { &mut skip };
        let keep = *left == 0;
        *left = left.saturating_sub(1);
        keep
    });
    events
}

/// `{...ev, ...extra}`.
fn with(ev: &JsValue, extra: &[(&str, JsValue)]) -> JsValue {
    let mut out = ev.clone();
    if let JsValue::Object(o) = &mut out {
        for (k, v) in extra {
            o.set(k, v.clone());
        }
    }
    out
}

fn turn_result(ev: &JsValue) -> JsValue {
    with(ev, &[("sub", JsValue::str("result")), ("by", JsValue::str("turn"))])
}

/// Jev 없이 고른 결과 카드. 질문은 그대로, AI 글은 차례(사용자 발화 사이)마다 마지막 것만 남긴다. 마지막 차례는 지금 쓰는 중이어도 남긴다.
pub fn turn_ends(events: &[JsValue]) -> Vec<JsValue> {
    let mut out = Vec::new();
    let mut pending: Option<&JsValue> = None;
    for ev in events {
        if kind_is(ev, "question") {
            out.push(with(ev, &[("sub", JsValue::str("question"))]));
        } else if is_alert(ev) {
            out.push(ev.clone());
        } else if kind_is(ev, "assistant") {
            pending = Some(ev);
        } else if kind_is(ev, "user")
            && let Some(p) = pending.take()
        {
            out.push(turn_result(p));
        }
    }
    out.extend(pending.map(turn_result));
    out
}

/// 분류할 수 없을 때(Jev 키 없음) 구독을 열면 보내는 재생 카드: 차례마다 마지막 답을 결과로, 최근 `REPLAY_MAX` 장, past 표시와 `at`.
pub fn replay_without_classifier(events: &[JsValue], at: &str) -> Vec<JsValue> {
    replay_tail(turn_ends(events))
        .iter()
        .map(|ev| with(ev, &[("past", JsValue::Bool(true)), ("at", JsValue::str(at))]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 알림이 많아도 답 카드 다섯 장은 남고, 차례는 그대로다.
    #[test]
    fn alerts_do_not_push_answers_out_of_the_replay() {
        let ev = |kind: &str, text: String| JsValue::object([("kind", JsValue::str(kind)), ("text", JsValue::str(&text))]);
        let events: Vec<JsValue> = (0..8).flat_map(|i| [ev("question", format!("q{i}")), ev("alert", format!("a{i}"))]).collect();
        let kept: Vec<String> = replay_without_classifier(&events, "now").iter().map(|e| e.get("text").as_str().unwrap().to_utf8_lossy()).collect();
        assert_eq!(kept, ["q3", "q4", "q5", "a5", "q6", "a6", "q7", "a7"]);
    }
}

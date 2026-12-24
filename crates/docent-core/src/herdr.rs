//! Herdr 작업 공간 자리와 목록 정렬(`app/herdr-workspaces.mjs` 의 순수한 부분). 명령 실행은 서버가 한다.
use std::cmp::Ordering;

use crate::i18n::{Lang, t_with};
use crate::js::{JsValue, cmp_utf16, number_to_string, trim, utf16_len};

const ID_PREFIX: &str = "id:";

/// 열쇠(세션 파일 절대 경로 또는 `id:<세션 id>`) → `{workspace, label, number, pane}`. JS `Map` 처럼 처음 넣은 차례를 지킨다.
pub type OpenMap = Vec<(String, JsValue)>;

fn finite(v: &JsValue) -> Option<f64> {
    match v {
        JsValue::Number(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

/// `/:p(\d+)$/` 의 숫자. 없으면 NaN.
fn pane_number(pane: &JsValue) -> f64 {
    let text = match pane {
        JsValue::String(s) => s.to_utf8_lossy(),
        _ => String::new(),
    };
    let digits = text.bytes().rev().take_while(u8::is_ascii_digit).count();
    let (head, tail) = text.split_at(text.len() - digits);
    if digits > 0 && head.ends_with(":p") { tail.parse().unwrap_or(f64::NAN) } else { f64::NAN }
}

/// 두 명령(`herdr agent list`, `herdr workspace list`)의 JSON 을 자리 표로. 모양이 다른 항목은 건너뛴다.
/// 목록이 배열이 아니면 0.x 는 던지고 빈 표가 되므로 여기서도 빈 표다. `resolve` 는 Node `path.resolve`.
pub fn map_sessions(agents: &JsValue, workspaces: &JsValue, resolve: impl Fn(&str) -> String) -> OpenMap {
    map_sessions_in(agents, workspaces, resolve, Lang::Ko)
}

/// `map_sessions` 의 이름 없는 작업 공간 이름을 `lang` 으로.
pub fn map_sessions_in(agents: &JsValue, workspaces: &JsValue, resolve: impl Fn(&str) -> String, lang: Lang) -> OpenMap {
    let list = |v: &JsValue, key: &str| -> Option<Vec<JsValue>> {
        match v.get("result").get(key) {
            JsValue::Array(items) => Some(items.clone()),
            other if other.is_nullish() => Some(vec![]),
            _ => None,
        }
    };
    let (Some(spaces), Some(agents)) = (list(workspaces, "workspaces"), list(agents, "agents")) else {
        return vec![];
    };
    let mut known: Vec<(String, JsValue)> = Vec::new();
    for w in spaces {
        if let (Some(id), Some(_)) = (w.get("workspace_id").as_str(), finite(w.get("number"))) {
            let id = id.to_utf8_lossy();
            match known.iter_mut().find(|(k, _)| *k == id) {
                Some(slot) => slot.1 = w.clone(),
                None => known.push((id, w.clone())),
            }
        }
    }
    let mut found: OpenMap = Vec::new();
    for agent in agents {
        let session = agent.get("agent_session");
        let kind = session.get("kind").as_str().map(|k| k.to_utf8_lossy());
        let Some(value) = session.get("value").as_str().map(|v| v.to_utf8_lossy()) else { continue };
        if !matches!(kind.as_deref(), Some("path" | "id")) || trim(&value).is_empty() {
            continue;
        }
        let pane = agent.get("pane_id").as_str().map(|p| p.to_utf8_lossy()).unwrap_or_default();
        let workspace = match pane.find(':') {
            Some(at) => Some(pane[..at].to_string()),
            None => agent.get("workspace_id").as_str().map(|w| w.to_utf8_lossy()),
        };
        let Some(meta) = workspace.as_ref().and_then(|w| known.iter().find(|(k, _)| k == w)).map(|(_, m)| m) else { continue };
        let label = meta.get("label").as_str().map(|l| trim(&l.to_utf8_lossy()).to_string()).unwrap_or_default();
        let number = meta.get("number").clone();
        let label = if label.is_empty() { t_with(lang, "herdr.workspace", &[("number", &number_to_string(finite(&number).unwrap_or(f64::NAN)))]) } else { label };
        let entry = JsValue::object([
            ("workspace", JsValue::str(workspace.as_deref().unwrap_or(""))),
            ("label", JsValue::str(&label)),
            ("number", number),
            ("pane", JsValue::str(&pane)),
        ]);
        // 짧은 id 는 여러 파일 이름 끝과 우연히 맞을 수 있어 받지 않는다.
        if kind.as_deref() == Some("id") && utf16_len(trim(&value)) < 8 {
            continue;
        }
        let key = if kind.as_deref() == Some("path") { resolve(&value) } else { format!("{ID_PREFIX}{}", trim(&value)) };
        let num = |e: &JsValue| finite(e.get("number")).unwrap_or(f64::NAN);
        match found.iter_mut().find(|(k, _)| *k == key) {
            // 같은 세션이 두 창에 열려 있으면 사이드바에서 더 앞의 창을 보인다.
            Some(slot) => {
                let same = &slot.1;
                if num(&entry) < num(same) || (num(&entry) == num(same) && pane_number(entry.get("pane")) < pane_number(same.get("pane"))) {
                    slot.1 = entry;
                }
            }
            None => found.push((key, entry)),
        }
    }
    found
}

/// 세션 파일 하나의 자리. 경로가 먼저이고, 없으면 파일 이름이 그 id 이거나 `-<id>`, `_<id>` 로 끝나는 id 항목이다.
/// `path` 는 이미 정규화한 절대 경로다.
pub fn herdr_entry_for<'a>(open: &'a OpenMap, path: &str) -> Option<&'a JsValue> {
    if let Some((_, entry)) = open.iter().find(|(k, _)| k == path) {
        return Some(entry);
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or("");
    let lower = name.to_ascii_lowercase();
    let stem = if lower.ends_with(".jsonl") {
        &name[..name.len() - 6]
    } else if lower.ends_with(".json") {
        &name[..name.len() - 5]
    } else {
        name
    };
    open.iter()
        .filter_map(|(k, e)| k.strip_prefix(ID_PREFIX).map(|id| (id, e)))
        .find(|(id, _)| stem == *id || stem.ends_with(&format!("-{id}")) || stem.ends_with(&format!("_{id}")))
        .map(|(_, e)| e)
}

/// 세션 id 로 알린 창의 자리(Antigravity).
pub fn herdr_entry_for_id<'a>(open: &'a OpenMap, id: &str) -> Option<&'a JsValue> {
    let key = format!("{ID_PREFIX}{id}");
    open.iter().find(|(k, _)| *k == key).map(|(_, e)| e)
}

/// 목록 순서의 칸 번호: 작업 공간 번호와 창 번호.
fn rank(herdr: &JsValue) -> Option<(f64, f64)> {
    if !herdr.truthy() {
        return None;
    }
    let number = finite(herdr.get("number"))?;
    let pane = pane_number(herdr.get("pane"));
    Some((number, if pane.is_finite() { pane } else { 9_007_199_254_740_991.0 }))
}

/// 목록 정렬 비교(`compareSessions`): Herdr 에 열린 이 컴퓨터의 세션, 다른 컴퓨터의 Herdr 세션(컴퓨터별), 나머지 순. 같은 칸이면 최근 활동이 먼저.
pub fn compare_sessions(a: &JsValue, b: &JsValue, host_order: impl Fn(&JsValue) -> f64) -> Ordering {
    let key = |s: &JsValue| rank(s.get("herdr")).map(|(n, p)| [if s.get("host").truthy() { 1.0 + host_order(s.get("host")) } else { 0.0 }, n, p]);
    match (key(a), key(b)) {
        (Some(_), None) => return Ordering::Less,
        (None, Some(_)) => return Ordering::Greater,
        (Some(ra), Some(rb)) => {
            for i in 0..3 {
                if ra[i] != rb[i] {
                    return ra[i].partial_cmp(&rb[i]).unwrap_or(Ordering::Equal);
                }
            }
        }
        (None, None) => {}
    }
    // 시각이 없는 세션은 맨 뒤다. 같다고 두면 순서가 서로 어긋나 정렬이 틀어진다(`sort_by` 가 멈출 수도 있다).
    let updated = |s: &JsValue| s.get("updated").as_str().map(|u| u.to_utf8_lossy()).unwrap_or_default();
    cmp_utf16(&updated(b), &updated(a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js::parse;

    #[test]
    fn sessions_without_a_time_go_last_and_the_order_is_total() {
        let mut list: Vec<JsValue> = (0..60).map(|i| if i % 3 == 0 { parse("{}").unwrap() } else { parse(&format!(r#"{{"updated":"2026-12-24T00:00:{:02}Z"}}"#, (i * 7) % 60)).unwrap() }).collect();
        list.sort_by(|a, b| compare_sessions(a, b, |_| 0.0));
        let times: Vec<String> = list.iter().map(|s| s.get("updated").as_str().map(|u| u.to_utf8_lossy()).unwrap_or_default()).collect();
        assert!(times.windows(2).all(|w| w[0] >= w[1]), "{times:?}");
    }

    #[test]
    fn maps_panes_and_orders_sessions() {
        let agents = parse(r#"{"result":{"agents":[
            {"pane_id":"w1:p3","agent_session":{"kind":"path","value":"/s/a.jsonl"}},
            {"pane_id":"w1:p1","agent_session":{"kind":"path","value":"/s/a.jsonl"}},
            {"pane_id":"w2:p1","agent_session":{"kind":"id","value":"short"}},
            {"pane_id":"w2:p2","agent_session":{"kind":"id","value":"abcdef123456"}}]}}"#)
        .unwrap();
        let spaces = parse(r#"{"result":{"workspaces":[{"workspace_id":"w1","number":2,"label":" 일 "},{"workspace_id":"w2","number":1}]}}"#).unwrap();
        let open = map_sessions(&agents, &spaces, |p| p.to_string());
        assert_eq!(open.len(), 2);
        let a = herdr_entry_for(&open, "/s/a.jsonl").unwrap();
        assert_eq!(a.get("pane"), &JsValue::str("w1:p1"));
        assert_eq!(a.get("label"), &JsValue::str("일"));
        let b = herdr_entry_for(&open, "/x/rollout-2026-abcdef123456.jsonl").unwrap();
        assert_eq!(b.get("label"), &JsValue::str("작업 공간 1"));
        let s = |herdr: Option<&JsValue>, updated: &str| {
            let mut o = crate::js::JsObject::new();
            if let Some(h) = herdr {
                o.set("herdr", h.clone());
            }
            o.set("updated", JsValue::str(updated));
            JsValue::Object(o)
        };
        let mut list = [s(None, "2026-01-03"), s(Some(a), "2026-01-01"), s(Some(b), "2026-01-01"), s(None, "2026-01-04")];
        list.sort_by(|x, y| compare_sessions(x, y, |_| 0.0));
        let order: Vec<_> = list.iter().map(|x| (x.get("herdr").get("pane").clone(), x.get("updated").clone())).collect();
        assert_eq!(order[0].0, JsValue::str("w2:p2"));
        assert_eq!(order[1].0, JsValue::str("w1:p1"));
        assert_eq!(order[2].1, JsValue::str("2026-01-04"));
    }
}

//! 골든이 담지 못한 순수 부분: 제공자 교체 알림(주입한 시계), 키 없는 재생 카드의 5장 상한.
use std::sync::{Arc, Mutex};

use docent_core::errors::HttpError;
use docent_core::js::JsValue;
use docent_core::live::replay_without_classifier;
use docent_core::watch::{SessionWatch, Sender, Stop, WatchProvider, WatchRegistry};

struct Provider {
    host: Option<&'static str>,
    prefix: &'static str,
    stops: Arc<Mutex<Vec<String>>>,
}

impl WatchProvider for Provider {
    fn host(&self) -> Option<&str> {
        self.host
    }
    fn owns(&self, id: &str) -> bool {
        id.starts_with(self.prefix)
    }
    fn check(&self, _: &str) -> Result<(), HttpError> {
        Ok(())
    }
    fn watch(&self, id: &str, _: Sender) -> Stop {
        let (stops, id) = (self.stops.clone(), id.to_string());
        Box::new(move || stops.lock().unwrap().push(id))
    }
}

fn provider(host: Option<&'static str>, prefix: &'static str, stops: &Arc<Mutex<Vec<String>>>) -> Arc<dyn WatchProvider> {
    Arc::new(Provider { host, prefix, stops: stops.clone() })
}

#[test]
fn replacing_peers_stops_dropped_watch_and_warns_subscribers_with_injected_clock() {
    let stops: Arc<Mutex<Vec<String>>> = Arc::default();
    let registry = WatchRegistry::new(
        vec![provider(None, "local:", &stops), provider(Some("book"), "@book:", &stops)],
        || "2026-12-02T01:02:03.000Z".to_string(),
    );
    let got: Arc<Mutex<Vec<JsValue>>> = Arc::default();
    let sink = got.clone();
    let remote = registry.watch("@book:s", Arc::new(move |ev| sink.lock().unwrap().push(ev.clone()))).unwrap();
    let local = registry.watch("local:s", Arc::new(|_| {})).unwrap();

    registry.replace_peers(vec![]);

    assert_eq!(*stops.lock().unwrap(), ["@book:s"]);
    let notice = got.lock().unwrap();
    assert_eq!(notice.len(), 1);
    assert_eq!(notice[0].get("kind"), &JsValue::str("warn"));
    assert_eq!(notice[0].get("at"), &JsValue::str("2026-12-02T01:02:03.000Z"));
    // 빠진 제공자의 구독을 나중에 멈춰도 감시를 두 번 멈추지 않고, 이 컴퓨터 감시는 그대로다.
    remote.stop();
    assert_eq!(*stops.lock().unwrap(), ["@book:s"]);
    assert_eq!(registry.check_watch("@book:s").unwrap_err().status, 400);
    local.stop();
    assert_eq!(*stops.lock().unwrap(), ["@book:s", "local:s"]);
}

#[test]
fn keyless_replay_keeps_last_five_turn_results_marked_past() {
    let ev = |kind: &str, text: &str| JsValue::object([("kind", JsValue::str(kind)), ("text", JsValue::str(text))]);
    let mut events = Vec::new();
    for i in 0..7 {
        events.push(ev("user", &format!("요청 {i}")));
        events.push(ev("assistant", &format!("답 {i}")));
    }
    let cards = replay_without_classifier(&events, "2026-12-02T00:00:00.000Z");
    let texts: Vec<_> = cards.iter().map(|c| c.get("text").as_str().unwrap().to_utf8_lossy()).collect();
    assert_eq!(texts, ["답 2", "답 3", "답 4", "답 5", "답 6"]);
    for card in &cards {
        assert_eq!(card.get("past"), &JsValue::Bool(true));
        assert_eq!(card.get("by"), &JsValue::str("turn"));
        assert_eq!(card.get("at"), &JsValue::str("2026-12-02T00:00:00.000Z"));
    }
}

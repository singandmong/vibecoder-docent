//! 도슨트가 쓴 토큰(ADR 0161). 모델 호출이 끝날 때마다 날짜별로 더해 `usage.json` 에 둔다. 답뿐 아니라 뒤에서 도는 분류, 판정, 용어 뽑기도 센다.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use docent_core::js::{JsObject, JsValue, local_offset_at, parse, stringify};

use crate::jv::object;
use crate::runner::Usage;

const DAY_MS: f64 = 86_400_000.0;
const KEEP_DAYS: i64 = 30;

/// 하루치: 쓴 토큰과 호출 수.
type Day = (Usage, f64);

struct Ledger {
    file: PathBuf,
    /// 지역 날짜 번호(1970-01-01 이 0) → 하루치.
    days: BTreeMap<i64, Day>,
}

static LEDGER: OnceLock<Mutex<Ledger>> = OnceLock::new();

fn today() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64);
    ((now + local_offset_at(now) as f64 * 60_000.0) / DAY_MS).floor() as i64
}

impl Ledger {
    /// 없거나 깨진 파일은 빈 장부다.
    fn read(file: PathBuf) -> Self {
        let saved = std::fs::read_to_string(&file).ok().and_then(|text| parse(&text).ok()).unwrap_or_default();
        let day = |key: &str| {
            let used = saved.get(key);
            let calls = if let JsValue::Number(n) = used.get("calls") { *n } else { 0.0 };
            (Usage::read(used, ["input", "cacheWrite", "cacheRead", "output"]), calls)
        };
        let keys = saved.as_object().map(|o| o.iter().map(|(key, _)| key.to_utf8_lossy()).collect::<Vec<_>>()).unwrap_or_default();
        let days = keys.iter().filter_map(|key| Some((key.parse().ok()?, day(key)))).collect();
        Self { file, days }
    }

    fn add(&mut self, today: i64, used: Usage) {
        let (sum, calls) = self.days.entry(today).or_default();
        *sum = sum.plus(used);
        *calls += 1.0;
        self.days.retain(|day, _| *day > today - KEEP_DAYS);
        let mut out = JsObject::new();
        for (day, value) in &self.days {
            out.set(&day.to_string(), day_js(*value));
        }
        let temp = self.file.with_extension("json.part");
        let text = stringify(&JsValue::Object(out)).unwrap_or_default();
        if let Err(e) = std::fs::write(&temp, text).and_then(|()| std::fs::rename(&temp, &self.file)) {
            eprintln!("docent: 토큰 사용량을 저장하지 못했어요 ({e})");
        }
    }

    /// 오늘을 넣어 최근 `days` 일.
    fn sum(&self, today: i64, days: i64) -> JsValue {
        let (used, calls) = self.days.range(today - days + 1..=today).fold(Day::default(), |(sum, calls), (_, (used, n))| (sum.plus(*used), calls + n));
        day_js((used, calls))
    }
}

fn day_js((used, calls): Day) -> JsValue {
    let mut out = crate::jv::spread(&used.to_js());
    out.set("calls", JsValue::Number(calls));
    JsValue::Object(out)
}

/// 서버가 시작할 때 한 번. 부르지 않으면(명령줄, 시험) 아무것도 세지 않는다.
pub fn open(home: &Path) {
    let _ = LEDGER.set(Mutex::new(Ledger::read(home.join("usage.json"))));
}

pub fn record(used: Usage) {
    if used != Usage::default()
        && let Some(Ok(mut ledger)) = LEDGER.get().map(Mutex::lock)
    {
        ledger.add(today(), used);
    }
}

pub fn status() -> JsValue {
    let sum = |days| LEDGER.get().and_then(|l| l.lock().ok()).map_or_else(|| day_js(Day::default()), |l| l.sum(today(), days));
    object([("today", sum(1)), ("week", sum(7)), ("month", sum(KEEP_DAYS))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_add_up_survive_a_restart_and_old_ones_drop() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("usage.json");
        let used = |output| Usage { input: 1.0, cache_write: 10.0, cache_read: 100.0, output };
        let mut ledger = Ledger::read(file.clone());
        for (day, output) in [(100, 1.0), (124, 2.0), (130, 3.0), (130, 4.0)] {
            ledger.add(day, used(output));
        }
        let ledger = Ledger::read(file.clone());
        let output = |days| (ledger.sum(130, days).get("output").clone(), ledger.sum(130, days).get("calls").clone());
        let n = JsValue::Number;
        assert_eq!(output(1), (n(7.0), n(2.0)));
        assert_eq!(output(7), (n(9.0), n(3.0)));
        assert_eq!(output(30), (n(9.0), n(3.0)), "31일째인 100일은 지워진다");
        std::fs::write(&file, "{broken").unwrap();
        assert!(Ledger::read(file).days.is_empty());
    }
}

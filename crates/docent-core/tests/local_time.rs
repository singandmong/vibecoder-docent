//! 오프셋 없는 날짜+시각은 지역 시간(JS 와 같다, TZ 환경 변수를 따른다). TZ 를 바꾸는 시험은 이 파일뿐이다.
//! 기대값은 `TZ=<zone> node -e 'new Date(s.replace(" ","T")).toISOString()'` 의 출력이다.
#![cfg(unix)]
use std::sync::Mutex;

use docent_core::js::{date_parse, iso_or_epoch, local_fields};

unsafe extern "C" {
    fn tzset();
}

/// 두 시험이 TZ 를 함께 바꾸지 않게 줄 세운다.
static TZ_LOCK: Mutex<()> = Mutex::new(());

fn set_tz(tz: &str) {
    // SAFETY: TZ 를 읽는 시험은 `TZ_LOCK` 으로 한 번에 하나다. 운영에서는 처음 한 번만 읽히지만 이 시험은 TZ 를 바꾸므로 다시 읽힌다.
    unsafe {
        std::env::set_var("TZ", tz);
        tzset();
    }
}

#[test]
fn offsetless_time_follows_tz() {
    let _guard = TZ_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let inputs = ["2026-03-01 09:00:00", "2026-07-01 09:00:00.5", "2026-03-08 02:30:00", "2026-11-01 01:30:00", "2026-03-01 09:00:00+02:00", "2026-03-01"];
    let cases: [(&str, [&str; 6]); 3] = [
        ("Asia/Seoul", ["2026-03-01T00:00:00.000Z", "2026-07-01T00:00:00.500Z", "2026-03-07T17:30:00.000Z", "2026-10-31T16:30:00.000Z", "2026-03-01T07:00:00.000Z", "2026-03-01T00:00:00.000Z"]),
        ("America/New_York", ["2026-03-01T14:00:00.000Z", "2026-07-01T13:00:00.500Z", "2026-03-08T07:30:00.000Z", "2026-11-01T05:30:00.000Z", "2026-03-01T07:00:00.000Z", "2026-03-01T00:00:00.000Z"]),
        ("UTC", ["2026-03-01T09:00:00.000Z", "2026-07-01T09:00:00.500Z", "2026-03-08T02:30:00.000Z", "2026-11-01T01:30:00.000Z", "2026-03-01T07:00:00.000Z", "2026-03-01T00:00:00.000Z"]),
    ];
    for (tz, want) in cases {
        set_tz(tz);
        let got: Vec<String> = inputs.iter().map(|s| iso_or_epoch(&s.replacen(' ', "T", 1))).collect();
        assert_eq!(got, want, "{tz}");
    }
}

/// `Date#getHours`, `getMinutes` 는 지역 시간이고, 지역 시간 글을 읽었다 다시 보면 그대로다.
#[test]
fn local_fields_round_trip_wall_clock() {
    let _guard = TZ_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for tz in ["Asia/Seoul", "America/New_York", "UTC"] {
        set_tz(tz);
        let ms = date_parse("2026-12-02T09:05:00").unwrap();
        assert_eq!(local_fields(ms), Some((2026, 12, 2, 9, 5)), "{tz}");
    }
}

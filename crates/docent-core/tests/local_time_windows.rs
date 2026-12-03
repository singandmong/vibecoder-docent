//! Windows 의 지역 오프셋(`local_offset_at`). 시간대는 OS 설정이라 값 대신 UTC 정오 시각과의 일치로 본다.
#![cfg(windows)]
use docent_core::js::{date_parse, local_fields, local_offset_min};

/// UTC 정오에 오프셋을 더한 시각이 `local_fields` 의 시·분이고, 지역 시간 글을 읽었다 다시 보면 그대로다. 겨울과 여름 두 시각을 본다.
#[test]
fn offset_matches_local_fields_in_winter_and_summer() {
    for utc in ["2026-01-15T12:00:00Z", "2026-07-15T12:00:00Z"] {
        let ms = date_parse(utc).unwrap();
        let (_, _, _, hour, minute) = local_fields(ms).unwrap();
        let offset = (hour * 60 + minute - 12 * 60).rem_euclid(24 * 60);
        assert_eq!(offset, local_offset_min(ms).rem_euclid(24 * 60), "{utc}");
        assert!((-14 * 60..=14 * 60).contains(&local_offset_min(ms)), "{utc}");
    }
    let wall = date_parse("2026-12-02T09:05:00").unwrap();
    assert_eq!(local_fields(wall), Some((2026, 12, 2, 9, 5)));
}

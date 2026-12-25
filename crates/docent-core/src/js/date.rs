/// `Math.round`: 반은 +무한대 쪽으로, -0 은 -0 으로.
pub fn js_round(x: f64) -> f64 {
    let floor = x.floor();
    if x - floor >= 0.5 { floor + 1.0 } else { floor }
}

/// 1970-01-01 기준 일수 → (연, 월, 일). Howard Hinnant 의 civil_from_days.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// `new Date(ms).toISOString()`. 유효하지 않은 시각(NaN, ±8.64e15 초과)은 JS 에서 RangeError 라서 None.
pub fn to_iso_string(ms: f64) -> Option<String> {
    if !ms.is_finite() || ms.abs() > 8.64e15 {
        return None;
    }
    let ms = ms.trunc() as i64;
    let (days, rem) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (y, m, d) = civil_from_days(days);
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else {
        format!("{}{:06}", if y < 0 { '-' } else { '+' }, y.abs())
    };
    Some(format!(
        "{year}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    ))
}

/// ISO 꼴 날짜 글(`YYYY-MM-DDTHH:mm:ss.fff+09:00`, 날짜만, `Z`)을 ms 로. 소수 자릿수는 몇 개든 ms 로 버린다.
/// 읽지 못하면 None(JS 의 Invalid Date).
/// `local_offset_min(utc_ms로_본_시각)` 은 오프셋 없는 날짜+시각(JS 에서는 지역 시간)에 쓸 분 단위 오프셋(동쪽이 +)이다. 날짜만 있는 글은 늘 UTC.
// ponytail: V8 의 옛 형식 읽기(`Mar 1 2026` 등)는 없다.
pub fn parse_iso_date(s: &str, local_offset_min: impl Fn(f64) -> i64) -> Option<f64> {
    let b = s.as_bytes();
    let mut i = 0;
    let num = |i: &mut usize, n: usize| -> Option<i64> {
        let part = b.get(*i..*i + n)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        *i += n;
        Some(part.iter().fold(0, |a, &c| a * 10 + i64::from(c - b'0')))
    };
    let year = match b.first()? {
        b'+' | b'-' => {
            let sign = if b[0] == b'-' { -1 } else { 1 };
            i = 1;
            let y = num(&mut i, 6)?;
            if sign < 0 && y == 0 {
                return None;
            }
            sign * y
        }
        _ => num(&mut i, 4)?,
    };
    let (mut month, mut day) = (1, 1);
    if b.get(i) == Some(&b'-') {
        i += 1;
        month = num(&mut i, 2)?;
        if b.get(i) == Some(&b'-') {
            i += 1;
            day = num(&mut i, 2)?;
        }
    }
    // 날짜는 1..=31 만 본다. 달보다 큰 날은 다음 달로 넘어간다(2026-02-29 → 03-01).
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (mut h, mut mi, mut sec, mut milli, mut offset_min) = (0, 0, 0, 0, 0);
    let (mut has_time, mut has_offset) = (false, false);
    if matches!(b.get(i), Some(b'T' | b't')) {
        has_time = true;
        i += 1;
        h = num(&mut i, 2)?;
        if b.get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        mi = num(&mut i, 2)?;
        if b.get(i) == Some(&b':') {
            i += 1;
            sec = num(&mut i, 2)?;
            if b.get(i) == Some(&b'.') {
                i += 1;
                let start = i;
                while b.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
                if i == start {
                    return None;
                }
                milli = b[start..i]
                    .iter()
                    .copied()
                    .chain(std::iter::repeat(b'0'))
                    .take(3)
                    .fold(0, |a, c| a * 10 + i64::from(c - b'0'));
            }
        }
        if h > 24 || mi > 59 || sec > 59 || (h == 24 && (mi, sec, milli) != (0, 0, 0)) {
            return None;
        }
        match b.get(i) {
            Some(b'Z' | b'z') => {
                i += 1;
                has_offset = true;
            }
            Some(&sign @ (b'+' | b'-')) => {
                i += 1;
                let oh = num(&mut i, 2)?;
                if b.get(i) == Some(&b':') {
                    i += 1;
                }
                let om = num(&mut i, 2)?;
                if oh > 23 || om > 59 {
                    return None;
                }
                offset_min = (oh * 60 + om) * if sign == b'-' { -1 } else { 1 };
                has_offset = true;
            }
            _ => {}
        }
    }
    if i != b.len() {
        return None;
    }
    let mut ms =
        days_from_civil(year, month, day) * 86_400_000 + ((h * 60 + mi) * 60 + sec) * 1000 + milli;
    if has_time && !has_offset {
        offset_min = local_offset_min(ms as f64);
    }
    ms -= offset_min * 60_000;
    (ms.abs() <= 8_640_000_000_000_000).then_some(ms as f64)
}

#[cfg(unix)]
unsafe extern "C" {
    fn tzset();
}

/// UTC `utc_ms` 순간의 지역 오프셋(분, 동쪽이 +). TZ 환경 변수를 따른다.
#[cfg(unix)]
pub fn local_offset_at(utc_ms: f64) -> i64 {
    // SAFETY: localtime_r 는 우리가 준 tm 에만 쓴다.
    unsafe {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| tzset());
        let t = (utc_ms / 1000.0).floor() as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() { 0 } else { tm.tm_gmtoff / 60 }
    }
}

/// Windows 는 `TZ` 가 아니라 OS 의 현재 시간대를 따른다. 그 시각이 속한 해의 서머타임 규칙(동적 시간대)으로 바꾼다.
#[cfg(windows)]
pub fn local_offset_at(utc_ms: f64) -> i64 {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx};
    // FILETIME: 1601-01-01 부터 100ns 단위.
    const UNIX_TO_FILETIME_SECS: i64 = 11_644_473_600;
    let secs = (utc_ms / 1000.0).floor() as i64;
    let Some(ticks) = secs.checked_add(UNIX_TO_FILETIME_SECS).and_then(|s| u64::try_from(s).ok()).and_then(|s| s.checked_mul(10_000_000)) else {
        return 0;
    };
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let zero = SYSTEMTIME { wYear: 0, wMonth: 0, wDayOfWeek: 0, wDay: 0, wHour: 0, wMinute: 0, wSecond: 0, wMilliseconds: 0 };
    let (mut utc, mut local) = (zero, zero);
    // SAFETY: 두 SYSTEMTIME 은 우리가 준 값에만 쓰고, null 시간대는 현재 시간대를 뜻한다.
    let ok = unsafe { FileTimeToSystemTime(&ft, &mut utc) != 0 && SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) != 0 };
    if !ok {
        return 0;
    }
    let wall = days_from_civil(i64::from(local.wYear), i64::from(local.wMonth), i64::from(local.wDay)) * 86_400
        + i64::from(local.wHour) * 3600
        + i64::from(local.wMinute) * 60
        + i64::from(local.wSecond);
    (wall - secs) / 60
}

/// 오프셋 없는 날짜+시각은 JS 와 같이 지역 시간으로 읽는다. `wall_ms` 는 그 시각을 UTC 로 본 ms.
pub fn local_offset_min(wall_ms: f64) -> i64 {
    // 전환 앞뒤 하루의 오프셋 중 그 시각이 되는 것을 고른다. 겹치면 이른 쪽(큰 오프셋), 건너뛴 시각이면 전환 전 오프셋(V8 과 같다).
    const DAY: f64 = 86_400_000.0;
    let (before, after) = (local_offset_at(wall_ms - DAY), local_offset_at(wall_ms + DAY));
    let fits = |o: i64| local_offset_at(wall_ms - o as f64 * 60_000.0) == o;
    match (fits(before), fits(after)) {
        (true, true) => before.max(after),
        (false, true) => after,
        _ => before,
    }
}

/// `Date.parse(s)`(ISO 꼴만, 지역 시간 해석 포함). 읽지 못하면 None.
pub fn date_parse(s: &str) -> Option<f64> {
    parse_iso_date(s, local_offset_min)
}

/// 지역 시간으로 본 (연, 월, 일, 시, 분). `Date#getHours` 와 같다. ms 가 유효하지 않으면 None.
pub fn local_fields(utc_ms: f64) -> Option<(i64, i64, i64, i64, i64)> {
    if !utc_ms.is_finite() || utc_ms.abs() > 8.64e15 {
        return None;
    }
    let local = utc_ms.trunc() as i64 + local_offset_at(utc_ms.trunc()) * 60_000;
    let (days, rem) = (local.div_euclid(86_400_000), local.rem_euclid(86_400_000));
    let (y, m, d) = civil_from_days(days);
    Some((y, m, d, rem / 3_600_000, rem / 60_000 % 60))
}

/// `new Date(s).toISOString()`, 읽지 못하면 `new Date(0).toISOString()`(antigravity `isoOf`).
pub fn iso_or_epoch(s: &str) -> String {
    date_parse(s)
        .and_then(to_iso_string)
        .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".into())
}

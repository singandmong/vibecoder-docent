//! 화면 본체가 쓰는 작은 도우미 (0.x `app/terminal-ui.mjs` 의 `agoLabel`, `dateLabel`, `clipLine`, `moveVertical`, `stageText`, `reason`).
//! 서버 값은 느슨한 JSON(`JsValue`)이라 JS 의 `String(v ?? "")`, `v || x` 를 그대로 옮긴 함수로 읽는다.
use docent_core::i18n::{Lang, tn};
use docent_core::js::{JsValue, date_parse, local_fields, to_js_string};

use crate::text::{is_ws, terminal_safe_text, wrap_terminal_text};
use crate::transport::TransportError;
use crate::width::{ansi_code_length, graphemes};
use crate::{language, tr};

/// `/api/health` 의 `language`(세 값 중 하나). 없거나 모르는 값이면 None.
pub fn language_of(health: &JsValue) -> Option<Lang> {
    health.get("language").as_str().and_then(|tag| Lang::parse(&tag.to_utf8_lossy()))
}

/// `String(v ?? "")`.
pub fn text_of(value: &JsValue) -> String {
    if value.is_nullish() { String::new() } else { to_js_string(value).to_utf8_lossy() }
}

/// `v || undefined` 를 글로. 참 값이 아니면 None.
pub fn truthy_text(value: &JsValue) -> Option<String> {
    value.truthy().then(|| text_of(value))
}

/// JS `Number(v)` 중 유한한 수만. 글은 숫자로 읽히면 받는다.
pub fn number_of(value: &JsValue) -> Option<f64> {
    match value {
        JsValue::Number(n) if n.is_finite() => Some(*n),
        JsValue::String(s) => s.to_utf8_lossy().trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    }
}

/// 연속한 공백(JS `\s`)을 공백 하나로. 앞뒤는 그대로 둔다.
pub fn squeeze(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if is_ws(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// 목록에서 고르기 쉬운 상대 시각. 일주일이 넘으면 날짜.
pub fn ago_label(value: &str, now: f64) -> String {
    let Some(time) = date_parse(value).filter(|t| t.is_finite()) else { return tr("tui.time.unknown").to_string() };
    let minutes = ((now - time) / 60_000.0).floor();
    if minutes < 1.0 {
        return tr("tui.time.now").to_string();
    }
    if minutes < 60.0 {
        return tn(language(), "tui.time.minutes_ago", minutes as u64, &[]);
    }
    if minutes < 24.0 * 60.0 {
        return tn(language(), "tui.time.hours_ago", (minutes / 60.0).floor() as u64, &[]);
    }
    if minutes < 7.0 * 24.0 * 60.0 {
        return tn(language(), "tui.time.days_ago", (minutes / (24.0 * 60.0)).floor() as u64, &[]);
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    match local_fields(time) {
        Some((_, month, day, _, _)) => match language() {
            Lang::Ko => format!("{month}월 {day}일"),
            Lang::En => format!("{} {day}", MONTHS[(month - 1) as usize]),
            Lang::ZhCn => format!("{month}月{day}日"),
        },
        None => tr("tui.time.unknown").to_string(),
    }
}

/// ko 는 `new Date(t).toLocaleString("ko-KR", { hour12: false })`: "2026. 1. 1. 9시 5분 9초"(Node 의 ICU 가 내는 모양). en, zh-CN 은 "2026-01-01 09:05:09".
pub fn date_label(value: &str) -> String {
    let Some(time) = date_parse(value).filter(|t| t.is_finite()) else { return tr("tui.time.unknown").to_string() };
    match local_fields(time) {
        Some((year, month, day, hour, minute)) => {
            let second = (time / 1000.0).floor().rem_euclid(60.0) as i64;
            match language() {
                Lang::Ko => format!("{year}. {month}. {day}. {hour}시 {minute}분 {second}초"),
                Lang::En | Lang::ZhCn => format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}"),
            }
        }
        None => tr("tui.time.unknown").to_string(),
    }
}

/// 한 줄로 줄이고 넘치면 줄임표.
pub fn clip_line(text: &str, max: usize) -> String {
    let safe = squeeze(&terminal_safe_text(text));
    let lines = wrap_terminal_text(&safe, max.max(1));
    if lines.len() <= 1 {
        return lines.into_iter().next().unwrap_or_default();
    }
    let first = wrap_terminal_text(&safe, max.saturating_sub(1).max(1)).into_iter().next().unwrap_or_default();
    format!("{first}…")
}

/// 위아래 키: 글자 열을 기억하며 줄을 옮긴다. `(커서, 기억한 열)`. 옮길 줄이 없으면 그대로이고 기억은 지운다.
pub fn move_vertical(draft: &str, cursor: usize, delta: i64, preferred: Option<usize>) -> (usize, Option<usize>) {
    let parts = graphemes(draft);
    let (mut line, mut column) = (0i64, 0usize);
    for part in parts.iter().take(cursor) {
        if *part == "\n" {
            line += 1;
            column = 0;
        } else {
            column += 1;
        }
    }
    let target = line + delta;
    let lines: Vec<&str> = draft.split('\n').collect();
    if target < 0 || target >= lines.len() as i64 {
        return (cursor, None);
    }
    let target = target as usize;
    let want = preferred.unwrap_or(column);
    let offset: usize = lines[..target].iter().map(|l| graphemes(l).len() + 1).sum();
    (offset + want.min(graphemes(lines[target]).len()), Some(want))
}

/// 설명 작업의 단계를 진행 줄 문구로.
pub fn stage_text(stage: Option<&str>) -> &'static str {
    tr(match stage {
        Some("queued") => "tui.stage.queued",
        Some("planning") => "tui.stage.planning",
        Some("explaining") => "tui.stage.explaining",
        Some(s) if !s.is_empty() => "tui.stage.preparing",
        _ => "tui.stage.sending",
    })
}

/// 서버 오류는 HTTP 상태를 붙여 보여 준다. 연결 실패에는 상태가 없다.
pub fn reason(error: &TransportError) -> String {
    if error.status > 0 { format!("{} (HTTP {})", error.message, error.status) } else { error.message.clone() }
}

/// ANSI, OSC, APC 제어열을 지우고 보이는 글만 남긴다(pi-tui `stripTerminalSequences`).
pub fn strip_sequences(text: &str) -> String {
    if !text.contains('\x1b') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let code = ansi_code_length(text, at);
        if code > 0 {
            at += code;
            continue;
        }
        let c = text[at..].chars().next().expect("길이 안");
        out.push(c);
        at += c.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_card_time_switches_unit_at_the_hour_day_and_week_boundaries() {
        let now = date_parse("2026-10-11T12:00:00Z").unwrap();
        let ago = |ms: f64| {
            let past = now - ms;
            ago_label(&docent_core::js::to_iso_string(past).unwrap(), now)
        };
        let (minute, hour, day) = (60_000.0, 3_600_000.0, 86_400_000.0);
        assert_eq!([ago(59_999.0), ago(minute), ago(hour - 1.0), ago(hour), ago(day - 1.0), ago(day), ago(7.0 * day - 1.0)], ["방금", "1분 전", "59분 전", "1시간 전", "23시간 전", "1일 전", "6일 전"]);
        let week = ago(7.0 * day);
        let (month, rest) = week.split_once("월 ").expect("N월 N일");
        assert!(month.chars().all(|c| c.is_ascii_digit()) && rest.strip_suffix('일').is_some_and(|d| d.chars().all(|c| c.is_ascii_digit())), "{week}");
        assert_eq!(ago_label("not a date", now), "시각 정보 없음");
    }

    #[test]
    fn moving_vertically_remembers_the_wanted_column_and_stops_at_the_ends() {
        let draft = "가나다\n가\n가나다라";
        assert_eq!(move_vertical(draft, 2, 1, None), (5, Some(2)), "짧은 줄에서는 줄 끝으로");
        assert_eq!(move_vertical(draft, 5, 1, Some(2)), (8, Some(2)), "기억한 열로 돌아간다");
        assert_eq!(move_vertical(draft, 2, -1, None), (2, None), "첫 줄 위로는 못 간다");
    }

    #[test]
    fn clipping_marks_the_cut_and_stripping_keeps_only_visible_text() {
        assert_eq!(clip_line("가나다라마", 6), "가나…");
        assert_eq!(clip_line("a \n b", 10), "a b");
        assert_eq!(strip_sequences("\x1b[31m빨강\x1b[0m\x1b]8;;x\x07끝"), "빨강끝");
    }
}

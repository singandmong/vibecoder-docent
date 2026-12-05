//! 긴 전사 줄이기(`app/trim.mjs`, ADR 0009). 전사가 MAX 를 넘으면 앞쪽 턴은 사용자 발화만 남기고 최근 턴은 그대로 둔다.
//! 턴 = `## user` 헤딩부터 다음 `## user` 전까지.
use std::borrow::Cow;

use crate::evidence::frames;
use crate::js::{prefix16, trim, utf16_len};

pub const MAX_CHARS: usize = 120_000;
const RECENT_TURNS: usize = 12;
const MIN_RECENT: usize = 4;
const EARLY_USER_MAX: usize = 500;

pub(crate) struct Turns<'a> {
    pub(crate) header: String,
    pub(crate) turns: Vec<Vec<&'a str>>,
}

pub(crate) fn split_turns(md: &str) -> Turns<'_> {
    let lines: Vec<&str> = md.split('\n').collect();
    let ranges = frames(md);
    let (mut position, mut range_index) = (0, 0);
    let user_heads: Vec<bool> = lines
        .iter()
        .map(|line| {
            while range_index < ranges.len() && ranges[range_index].end <= position {
                range_index += 1;
            }
            let protected = ranges
                .get(range_index)
                .is_some_and(|r| position >= r.start && position < r.end);
            position += line.len() + 1;
            !protected && *line == "## user"
        })
        .collect();
    let Some(first) = user_heads.iter().position(|&h| h) else {
        return Turns { header: md.to_string(), turns: vec![] };
    };
    let mut turns = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for (index, line) in lines.iter().enumerate().skip(first) {
        if user_heads[index] && !cur.is_empty() {
            turns.push(std::mem::take(&mut cur));
        }
        cur.push(line);
    }
    turns.push(cur);
    Turns { header: lines[..first].join("\n"), turns }
}

/// 턴에서 사용자 발화만(헤딩 다음부터 다음 헤딩 전까지).
fn user_only(turn: &[&str]) -> String {
    let joined = turn.join("\n");
    let framed = frames(&joined)
        .into_iter()
        .find(|f| f.meta.get("role").as_str().is_some_and(|r| r.eq_str("user")))
        .map(|f| f.text.to_string());
    let text = framed.unwrap_or_else(|| {
        turn.iter().skip(1).take_while(|l| !l.starts_with("## ")).copied().collect::<Vec<_>>().join("\n")
    });
    let t = trim(&text);
    if utf16_len(t) > EARLY_USER_MAX {
        format!("{}\n…(잘림)", prefix16(t, EARLY_USER_MAX))
    } else {
        t.to_string()
    }
}

/// 전사가 `max`(UTF-16 단위)를 넘으면 줄인다. 안 넘으면 그대로.
pub fn trim_transcript(md: &str, max: usize) -> Cow<'_, str> {
    fit(md, max).map_or(Cow::Borrowed(md), |(_, _, out)| Cow::Owned(out))
}

/// `trim_transcript` 가 고르는 (줄인 앞 턴 수 `cut`, 그대로 둔 최근 턴 수 `recent`). 줄이지 않으면 `(0, 전체 턴 수)`.
pub fn trim_plan(md: &str, max: usize) -> (usize, usize) {
    fit(md, max).map_or_else(|| (0, split_turns(md).turns.len()), |(cut, recent, _)| (cut, recent))
}

/// 줄여야 하면 (cut, recent, 줄인 전사). 그대로 두면 None.
fn fit(md: &str, max: usize) -> Option<(usize, usize, String)> {
    if utf16_len(md) <= max {
        return None;
    }
    let Turns { header, turns } = split_turns(md);
    if turns.len() <= MIN_RECENT {
        return None;
    }
    let mut recent = RECENT_TURNS.min(turns.len() - 1);
    loop {
        let cut = turns.len() - recent;
        let note = format!(
            "## system\n\n(전사가 길어서 앞 {cut}턴은 사용자가 한 말만 남기고 줄였어요. 마지막 {recent}턴은 그대로예요.)"
        );
        let mut parts = vec![header.clone(), note];
        parts.extend(turns[..cut].iter().map(|t| format!("## user\n\n{}", user_only(t))));
        parts.extend(turns[cut..].iter().map(|t| t.join("\n")));
        let out = parts.join("\n\n");
        if utf16_len(&out) <= max || recent <= MIN_RECENT {
            return Some((cut, recent, format!("{out}\n")));
        }
        recent = MIN_RECENT.max(recent / 2);
    }
}

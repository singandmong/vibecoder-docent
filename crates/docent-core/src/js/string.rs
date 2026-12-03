use std::cmp::Ordering;
use std::fmt;

/// ECMAScript WhiteSpace + LineTerminator (`/\s/`, `trim`). U+0085 와 U+180E 는 아니고 U+FEFF 는 맞다.
pub const fn is_js_space(unit: u16) -> bool {
    matches!(unit, 0x09..=0x0D | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF)
}

/// 정규식 문자 부류 안쪽에 넣는 JS `\s`. `format!("[{JS_WS_CLASS}]")`.
pub const JS_WS_CLASS: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

fn is_space(c: char) -> bool {
    u16::try_from(c as u32).is_ok_and(is_js_space)
}

/// `String.prototype.trim`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}
/// `trimStart`.
pub fn trim_start(s: &str) -> &str {
    s.trim_start_matches(is_space)
}
/// `trimEnd`.
pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// `s.replace(/\s+/g, " ").trim()`.
pub fn collapse_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for c in s.chars() {
        if is_space(c) {
            in_space = true;
        } else {
            if in_space && !out.is_empty() {
                out.push(' ');
            }
            in_space = false;
            out.push(c);
        }
    }
    out
}

/// `s.length`.
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// 기본 `sort()` 와 `<` 비교: UTF-16 코드 단위 순(UTF-8 바이트 순과 다르다).
pub fn cmp_utf16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `s.slice(start, end)` 를 UTF-8 로 돌려준다. 서로게이트 쌍 가운데를 자르면 짝 없는 서로게이트가 U+FFFD 가 된다.
pub fn slice16(s: &str, start: i64, end: Option<i64>) -> String {
    JsStr::from(s).slice(start, end).to_utf8_lossy()
}

/// ASCII 글자마다 `[xX]`. 정규식의 `/i`(JS 비유니코드 모드는 ASCII 밖 글자를 ASCII 와 같게 보지 않는다).
pub fn ci(pattern: &str) -> String {
    pattern
        .chars()
        .map(|c| {
            if c.is_ascii_alphabetic() {
                format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase())
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// `s.slice(0, max)`. 길이가 `max` 이하면 그대로.
pub fn prefix16(s: &str, max: usize) -> String {
    if s.len() <= max || utf16_len(s) <= max {
        s.to_string()
    } else {
        slice16(s, 0, Some(max as i64))
    }
}

/// UTF-16 코드 단위 열. 짝 없는 서로게이트를 그대로 가진다. 순서는 JS 기본 비교와 같다.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct JsStr(Vec<u16>);

impl JsStr {
    pub fn from_units(units: Vec<u16>) -> Self {
        Self(units)
    }
    pub fn units(&self) -> &[u16] {
        &self.0
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// `slice(start, end)`. 음수는 끝에서부터.
    pub fn slice(&self, start: i64, end: Option<i64>) -> JsStr {
        let len = self.0.len() as i64;
        let rel = |i: i64| if i < 0 { (len + i).max(0) } else { i.min(len) };
        let from = rel(start);
        let to = end.map_or(len, rel).max(from);
        JsStr(self.0[from as usize..to as usize].to_vec())
    }
    pub fn trim(&self) -> JsStr {
        JsStr(self.trimmed(true, true).to_vec())
    }
    pub fn trim_start(&self) -> JsStr {
        JsStr(self.trimmed(true, false).to_vec())
    }
    pub fn trim_end(&self) -> JsStr {
        JsStr(self.trimmed(false, true).to_vec())
    }
    fn trimmed(&self, front: bool, back: bool) -> &[u16] {
        let mut s = &self.0[..];
        while front && s.first().is_some_and(|&u| is_js_space(u)) {
            s = &s[1..];
        }
        while back && s.last().is_some_and(|&u| is_js_space(u)) {
            s = &s[..s.len() - 1];
        }
        s
    }
    /// UTF-8 로 내린다. 짝 없는 서로게이트마다 U+FFFD 한 글자.
    pub fn to_utf8_lossy(&self) -> String {
        String::from_utf16_lossy(&self.0)
    }
    pub fn eq_str(&self, s: &str) -> bool {
        self.0.iter().copied().eq(s.encode_utf16())
    }
    pub fn extend(&mut self, other: &JsStr) {
        self.0.extend_from_slice(&other.0);
    }
    pub fn push_str(&mut self, s: &str) {
        self.0.extend(s.encode_utf16());
    }
    /// 정규식처럼 UTF-8 에서만 도는 처리를 짝 없는 서로게이트를 잃지 않고 거치게 한다. 서로게이트 하나를 사용자 영역 U+E000+(u-0xD800)
    /// 한 글자로 바꾼 UTF-8(UTF-16 길이 같음). 원래 글에 U+E000..U+E7FF 가 있으면 되돌릴 수 없어 None.
    pub fn to_utf8_marked(&self) -> Option<String> {
        if self.0.iter().any(|u| (MARK_START..MARK_START + 0x800).contains(u)) {
            return None;
        }
        Some(char::decode_utf16(self.0.iter().copied()).map(|r| r.unwrap_or_else(|e| char::from_u32(u32::from(e.unpaired_surrogate() - 0xD800 + MARK_START)).expect("BMP scalar"))).collect())
    }
    /// `to_utf8_marked` 를 되돌린다.
    pub fn from_utf8_marked(s: &str) -> JsStr {
        JsStr(s.encode_utf16().map(|u| if (MARK_START..MARK_START + 0x800).contains(&u) { u - MARK_START + 0xD800 } else { u }).collect())
    }
}

const MARK_START: u16 = 0xE000;

impl From<&str> for JsStr {
    fn from(s: &str) -> Self {
        Self(s.encode_utf16().collect())
    }
}

impl fmt::Debug for JsStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s: String = char::decode_utf16(self.0.iter().copied())
            .map(|r| {
                r.map_or_else(
                    |e| format!("\\u{{{:04x}}}", e.unpaired_surrogate()),
                    |c| c.to_string(),
                )
            })
            .collect();
        write!(f, "{s:?}")
    }
}

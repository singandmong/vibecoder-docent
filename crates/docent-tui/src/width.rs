//! 터미널 칸 폭 (계약 3: 이 모듈이 폭의 정본이다. 캐럿, 접기, 패딩, 자르기, 마우스 칸, 상태줄이 모두 여기를 쓴다).
//! 값은 0.x 가 실제로 그리는 쪽인 pi-tui 0.99.1 의 `visibleWidth`·`truncateToWidth` 와 같다(`utils.js` 의 `graphemeWidth`).
//! 글자 속성은 `width_tables.rs`(Node ICU 에서 뽑은 표)를 쓰고, 글자 묶음은 `unicode-segmentation` 이 자른다.
//! ponytail: RGI 이모지는 목록이 아니라 UTS #51 문법(`is_rgi_like`)으로 가린다. 문법에는 맞지만 RGI 가 아닌 ZWJ 조합은
//! 0.x 와 다를 수 있다(첫 글자가 글자 모양 기본일 때만 값이 갈린다). 골든 `width-emoji` 가 표본으로 지킨다.
use std::sync::LazyLock;

use unicode_segmentation::UnicodeSegmentation;

use crate::width_tables as tables;

struct Table(Vec<(u32, u32)>);

impl Table {
    fn parse(source: &str) -> Self {
        let hex = |s: &str| u32::from_str_radix(s, 16).expect("width_tables.rs 의 16진 범위");
        Self(
            source
                .split(',')
                .filter(|part| !part.is_empty())
                .map(|part| match part.split_once('-') {
                    Some((a, b)) => (hex(a), hex(b)),
                    None => (hex(part), hex(part)),
                })
                .collect(),
        )
    }

    fn has(&self, c: char) -> bool {
        let c = c as u32;
        self.0
            .binary_search_by(|&(start, end)| {
                if c < start {
                    std::cmp::Ordering::Greater
                } else if c > end {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .is_ok()
    }
}

macro_rules! property {
    ($name:ident, $source:path) => {
        pub(crate) fn $name(c: char) -> bool {
            static TABLE: LazyLock<Table> = LazyLock::new(|| Table::parse($source));
            TABLE.has(c)
        }
    };
}

property!(default_ignorable, tables::DEFAULT_IGNORABLE);
property!(control, tables::CONTROL);
property!(format, tables::FORMAT);
property!(mark, tables::MARK);
property!(spacing_mark, tables::SPACING_MARK);
property!(wide, tables::WIDE);
property!(letter, tables::LETTER);
property!(number, tables::NUMBER);
property!(emoji, tables::EMOJI);
property!(emoji_presentation, tables::EMOJI_PRESENTATION);
property!(emoji_modifier_base, tables::EMOJI_MODIFIER_BASE);
property!(emoji_modifier, tables::EMOJI_MODIFIER);

/// 글자 묶음(grapheme cluster) 목록. 0.x `graphemes()`(Intl.Segmenter) 자리.
pub fn graphemes(value: &str) -> Vec<&str> {
    value.graphemes(true).collect()
}

fn is_regional_indicator(c: char) -> bool {
    ('\u{1f1e6}'..='\u{1f1ff}').contains(&c)
}

fn non_printing(c: char) -> bool {
    default_ignorable(c) || control(c) || format(c) || mark(c)
}

fn is_keycap_base(c: char) -> bool {
    matches!(c, '0'..='9' | '#' | '*')
}

/// RGI ZWJ 조합에 끼는 글자 모양 기본(Emoji_Presentation 이 아닌) 글자는 이 21개뿐이다(Node `\p{RGI_Emoji}` 로 두 요소 조합 전부를 훑어 얻은 값).
/// ponytail: 이 글자가 낀 비 RGI 조합(예: 하트 뒤에 웃는 얼굴)은 RGI 로 잘못 본다. 쌍 표를 넣으면 막을 수 있으나 실제 글에 나올 일이 없다.
const ZWJ_TEXT_BASES: [char; 21] = [
    '\u{1f32b}', '\u{1f3cb}', '\u{1f3cc}', '\u{1f3f3}', '\u{1f441}', '\u{1f575}', '\u{1f5e8}', '\u{2194}', '\u{2195}', '\u{2620}', '\u{2640}', '\u{2642}', '\u{2695}', '\u{2696}', '\u{26a7}', '\u{26d3}', '\u{26f9}', '\u{2708}',
    '\u{2744}', '\u{2764}', '\u{27a1}',
];

/// 이모지 요소 하나: 이모지 표현 글자, 이모지(+FE0F), 피부색 결합.
fn emoji_element(part: &[char]) -> bool {
    let plain = |c: char| emoji(c) && !is_regional_indicator(c) && !is_keycap_base(c);
    match part {
        [c] => plain(*c) && emoji_presentation(*c),
        [c, '\u{fe0f}'] => plain(*c),
        [c, m] => emoji_modifier_base(*c) && emoji_modifier(*m),
        _ => false,
    }
}

/// pi-tui 의 `\p{RGI_Emoji}` 판정 자리(위 ponytail 주석).
fn is_rgi_like(segment: &str) -> bool {
    let chars: Vec<char> = segment.chars().collect();
    if let [base, '\u{fe0f}', '\u{20e3}'] = chars.as_slice() {
        return is_keycap_base(*base);
    }
    if chars.len() == 2 && chars.iter().all(|c| is_regional_indicator(*c)) {
        return true;
    }
    if chars.len() >= 3 && chars[0] == '\u{1f3f4}' && chars[chars.len() - 1] == '\u{e007f}' && chars[1..chars.len() - 1].iter().all(|c| ('\u{e0020}'..='\u{e007e}').contains(c)) {
        return true;
    }
    let parts: Vec<&[char]> = chars.split(|c| *c == '\u{200d}').collect();
    parts.iter().all(|part| emoji_element(part)) && (parts.len() == 1 || parts.iter().all(|part| emoji_presentation(part[0]) || ZWJ_TEXT_BASES.contains(&part[0])))
}

fn could_be_emoji(segment: &str) -> bool {
    let cp = segment.chars().next().map_or(0, |c| c as u32);
    (0x1f000..=0x1fbff).contains(&cp)
        || (0x2300..=0x23ff).contains(&cp)
        || (0x2600..=0x27bf).contains(&cp)
        || (0x2b50..=0x2b55).contains(&cp)
        || segment.contains('\u{fe0f}')
        || segment.encode_utf16().count() > 2
}

fn east_asian_width(c: char) -> usize {
    if wide(c) { 2 } else { 1 }
}

/// 글자 묶음 하나의 칸 폭 (pi-tui `graphemeWidth`).
pub fn grapheme_width(segment: &str) -> usize {
    let mut chars = segment.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if ('\u{20}'..='\u{7e}').contains(&c) {
            return 1;
        }
        if c == '\t' {
            return 3;
        }
    }
    if segment.chars().all(spacing_mark) {
        return segment.chars().count();
    }
    if segment.chars().all(|c| default_ignorable(c) || control(c) || mark(c)) {
        return 0;
    }
    if could_be_emoji(segment) && is_rgi_like(segment) {
        return 2;
    }
    let base = segment.trim_start_matches(non_printing);
    let Some(first) = base.chars().next() else { return 0 };
    if is_regional_indicator(first) {
        return 2;
    }
    let mut width = east_asian_width(first);
    let mut follows_mark = false;
    for c in base.chars().skip(1) {
        if spacing_mark(c) {
            width += 1;
            follows_mark = false;
        } else if mark(c) {
            follows_mark = true;
        } else if !non_printing(c) {
            if follows_mark || ('\u{ff00}'..='\u{ffef}').contains(&c) {
                width += east_asian_width(c);
            } else if c == '\u{e33}' || c == '\u{eb3}' {
                width += 1;
            }
            follows_mark = false;
        }
    }
    width
}

/// `s[pos]` 가 ESC 일 때 CSI(`m G K H J` 로 끝남), OSC·APC(BEL 또는 ESC `\` 로 끝남) 길이. 아니면 0 (pi-tui `ansiCodeLength`).
pub fn ansi_code_length(s: &str, pos: usize) -> usize {
    let bytes = s.as_bytes();
    if bytes.get(pos) != Some(&0x1b) {
        return 0;
    }
    match bytes.get(pos + 1) {
        Some(b'[') => (pos + 2..bytes.len()).find(|&j| matches!(bytes[j], b'm' | b'G' | b'K' | b'H' | b'J')).map_or(0, |j| j + 1 - pos),
        Some(b']' | b'_') => {
            for j in pos + 2..bytes.len() {
                if bytes[j] == 0x07 {
                    return j + 1 - pos;
                }
                if bytes[j] == 0x1b && bytes.get(j + 1) == Some(&b'\\') {
                    return j + 2 - pos;
                }
            }
            0
        }
        _ => 0,
    }
}

/// 문자열의 칸 폭. ANSI·OSC 는 폭이 없고 탭은 3칸이다 (pi-tui `visibleWidth`).
pub fn visible_width(s: &str) -> usize {
    if s.is_empty() {
        return 0;
    }
    let mut clean = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let n = ansi_code_length(s, i);
        if n > 0 {
            i += n;
            continue;
        }
        let c = s[i..].chars().next().expect("바이트 위치는 글자 경계");
        if c == '\t' {
            clean.push_str("   ");
        } else {
            clean.push(c);
        }
        i += c.len_utf8();
    }
    clean.graphemes(true).map(grapheme_width).sum()
}

fn is_printable_ascii(s: &str) -> bool {
    s.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

fn spaces(n: usize) -> String {
    " ".repeat(n)
}

/// 앞에서부터 `max_width` 칸 안에 드는 만큼 (ellipsis 조각용, pi-tui `truncateFragmentToWidth`).
fn truncate_fragment(text: &str, max_width: usize) -> (String, usize) {
    if max_width == 0 || text.is_empty() {
        return (String::new(), 0);
    }
    if is_printable_ascii(text) {
        let clipped = &text[..text.len().min(max_width)];
        return (clipped.to_string(), clipped.len());
    }
    let (mut result, mut width) = (String::new(), 0);
    let has_ansi = text.contains('\x1b');
    let has_tabs = text.contains('\t');
    if !has_ansi && !has_tabs {
        for segment in text.graphemes(true) {
            let w = grapheme_width(segment);
            if width + w > max_width {
                break;
            }
            result.push_str(segment);
            width += w;
        }
        return (result, width);
    }
    let (mut i, mut pending) = (0, String::new());
    while i < text.len() {
        let n = ansi_code_length(text, i);
        if n > 0 {
            pending.push_str(&text[i..i + n]);
            i += n;
            continue;
        }
        if text.as_bytes()[i] == b'\t' {
            if width + 3 > max_width {
                break;
            }
            result.push_str(&std::mem::take(&mut pending));
            result.push('\t');
            width += 3;
            i += 1;
            continue;
        }
        let end = segment_end(text, i);
        for segment in text[i..end].graphemes(true) {
            let w = grapheme_width(segment);
            if width + w > max_width {
                return (result, width);
            }
            result.push_str(&std::mem::take(&mut pending));
            result.push_str(segment);
            width += w;
        }
        i = end;
    }
    (result, width)
}

/// `from` 부터 탭이나 ANSI 코드가 나오기 전까지의 끝 위치.
fn segment_end(text: &str, from: usize) -> usize {
    let mut end = from;
    while end < text.len() && text.as_bytes()[end] != b'\t' && ansi_code_length(text, end) == 0 {
        end += text[end..].chars().next().expect("글자 경계").len_utf8();
    }
    end
}

/// 열려 있는 OSC 8 하이퍼링크가 있으면 그것을 닫는 코드 (pi-tui `getActiveOsc8Close`).
fn active_osc8_close(prefix: &str) -> String {
    if !prefix.contains("\x1b]8;") {
        return String::new();
    }
    let mut active: Option<&str> = None;
    let mut i = 0;
    while i < prefix.len() {
        let n = ansi_code_length(prefix, i);
        if n == 0 {
            i += 1;
            continue;
        }
        let code = &prefix[i..i + n];
        i += n;
        if let Some(rest) = code.strip_prefix("\x1b]8;") {
            let (terminator, body) = match rest.strip_suffix('\x07') {
                Some(body) => ("\x07", body),
                None => ("\x1b\\", rest.strip_suffix("\x1b\\").unwrap_or(rest)),
            };
            if let Some((_, url)) = body.split_once(';') {
                active = if url.is_empty() { None } else { Some(terminator) };
            }
        }
    }
    active.map_or_else(String::new, |terminator| format!("\x1b]8;;{terminator}"))
}

fn finalize(prefix: &str, prefix_width: usize, ellipsis: &str, ellipsis_width: usize, max_width: usize, pad: bool) -> String {
    let reset = "\x1b[0m";
    let close = active_osc8_close(prefix);
    let mut result = if ellipsis.is_empty() { format!("{prefix}{close}{reset}") } else { format!("{prefix}{close}{reset}{ellipsis}{reset}") };
    if pad {
        result.push_str(&spaces(max_width.saturating_sub(prefix_width + ellipsis_width)));
    }
    result
}

/// `max_width` 칸을 넘으면 줄임표로 자른다. 자른 글 뒤에는 SGR 초기화가 붙는다. `pad` 면 모자란 칸을 공백으로 채운다 (pi-tui `truncateToWidth`).
pub fn truncate_to_width(text: &str, max_width: usize, ellipsis: &str, pad: bool) -> String {
    if max_width == 0 {
        return String::new();
    }
    if text.is_empty() {
        return if pad { spaces(max_width) } else { String::new() };
    }
    let ellipsis_width = visible_width(ellipsis);
    let padded = |text: &str, width: usize| if pad { format!("{text}{}", spaces(max_width - width)) } else { text.to_string() };
    if ellipsis_width >= max_width {
        let text_width = visible_width(text);
        if text_width <= max_width {
            return padded(text, text_width);
        }
        let (clipped, clipped_width) = truncate_fragment(ellipsis, max_width);
        if clipped_width == 0 {
            return if pad { spaces(max_width) } else { String::new() };
        }
        return finalize("", 0, &clipped, clipped_width, max_width, pad);
    }
    let target = max_width - ellipsis_width;
    if is_printable_ascii(text) {
        if text.len() <= max_width {
            return padded(text, text.len());
        }
        return finalize(&text[..target], target, ellipsis, ellipsis_width, max_width, pad);
    }
    let (mut result, mut pending) = (String::new(), String::new());
    let (mut seen, mut kept) = (0, 0);
    let (mut keep_prefix, mut overflowed) = (true, false);
    let exhausted;
    if !text.contains('\x1b') && !text.contains('\t') {
        for segment in text.graphemes(true) {
            let w = grapheme_width(segment);
            if keep_prefix && kept + w <= target {
                result.push_str(segment);
                kept += w;
            } else {
                keep_prefix = false;
            }
            seen += w;
            if seen > max_width {
                overflowed = true;
                break;
            }
        }
        exhausted = !overflowed;
    } else {
        let mut i = 0;
        while i < text.len() {
            let n = ansi_code_length(text, i);
            if n > 0 {
                pending.push_str(&text[i..i + n]);
                i += n;
                continue;
            }
            if text.as_bytes()[i] == b'\t' {
                if keep_prefix && kept + 3 <= target {
                    result.push_str(&std::mem::take(&mut pending));
                    result.push('\t');
                    kept += 3;
                } else {
                    keep_prefix = false;
                    pending.clear();
                }
                seen += 3;
                if seen > max_width {
                    overflowed = true;
                    break;
                }
                i += 1;
                continue;
            }
            let end = segment_end(text, i);
            for segment in text[i..end].graphemes(true) {
                let w = grapheme_width(segment);
                if keep_prefix && kept + w <= target {
                    result.push_str(&std::mem::take(&mut pending));
                    result.push_str(segment);
                    kept += w;
                } else {
                    keep_prefix = false;
                    pending.clear();
                }
                seen += w;
                if seen > max_width {
                    overflowed = true;
                    break;
                }
            }
            if overflowed {
                break;
            }
            i = end;
        }
        exhausted = i >= text.len();
    }
    if !overflowed && exhausted {
        return padded(text, seen);
    }
    finalize(&result, kept, ellipsis, ellipsis_width, max_width, pad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basics() {
        assert_eq!(visible_width("a가\u{1f600}\t"), 1 + 2 + 2 + 3);
        assert_eq!(visible_width("\u{1b}[31m가\u{1b}[0m"), 2);
        assert_eq!(truncate_to_width("가나다", 5, "…", false), "가나\u{1b}[0m…\u{1b}[0m");
        assert_eq!(truncate_to_width("가", 5, "…", true), "가   ");
    }

    /// zh-CN 화면 글의 전각 문장부호(ADR 0095 4절)는 한자처럼 두 칸이다. 줄을 자르는 자리도 글자 가운데가 아니다.
    #[test]
    fn chinese_fullwidth_punctuation_takes_two_columns() {
        for mark in ["，", "。", "：", "；", "？", "！", "（", "）", "、", "“", "”", "《", "》"] {
            let expected = if matches!(mark, "“" | "”") { 1 } else { 2 };
            assert_eq!(visible_width(mark), expected, "{mark}");
        }
        assert_eq!(visible_width("已复制 3 字（共 12）。"), 22);
        assert_eq!(truncate_to_width("无法加载：网络错误", 9, "…", false), "无法加载\u{1b}[0m…\u{1b}[0m");
    }
}

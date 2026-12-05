//! `scripts/transcript-source.mjs` 의 나머지. 근거 블록 쓰기(`SourceWriter`)는 `docent_core::evidence` 가 맡는다.
use docent_core::evidence::{MarkOpts, SourceWriter};
use docent_core::js::{JsStr, JsValue, utf16_len};

/// `mark(entry, body, {role, part})`.
pub fn mark(w: &mut SourceWriter, entry: &JsValue, body: &str, role: &str, part: Option<&str>) -> String {
    w.mark(entry, body, MarkOpts { role: Some(role), part, ..MarkOpts::default() })
}

/// `mark` 와 같은 블록과 그 틀의 `key`(작업 지도 사실용). 본문이 공백뿐이면 (빈 글, None).
pub fn mark_keyed(w: &mut SourceWriter, entry: &JsValue, body: &str, opts: MarkOpts<'_>) -> (String, Option<String>) {
    match w.mark_parts(entry, body, opts) {
        Some(b) => {
            let key = b.meta.get("key").as_str().map(JsStr::to_utf8_lossy);
            (b.block, key)
        }
        None => (String::new(), None),
    }
}

/// 서브에이전트 블록을 줄일 때 근거 블록은 통째로만 남긴다(UTF-16 길이 + 1 로 센다).
pub fn bound_source_blocks(blocks: Vec<String>, max: usize, head_max: usize, tail_max: usize) -> Vec<String> {
    let size = |b: &String| utf16_len(b) + 1;
    if blocks.iter().map(size).sum::<usize>() <= max {
        return blocks;
    }
    let (mut first, mut head) = (0, 0);
    while first < blocks.len() && head + size(&blocks[first]) <= head_max {
        head += size(&blocks[first]);
        first += 1;
    }
    let (mut last, mut tail) = (blocks.len(), 0);
    while last > first && tail + size(&blocks[last - 1]) <= tail_max {
        tail += size(&blocks[last - 1]);
        last -= 1;
    }
    let mut out = blocks[..first].to_vec();
    out.push(format!("…(가운데 {}개 기록 줄임)…", last - first));
    out.extend_from_slice(&blocks[last..]);
    out
}

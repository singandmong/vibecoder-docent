//! Node `path.dirname`/`basename`(POSIX)과 같은 결과가 필요한 자리(서브에이전트 폴더, `.project_root`).

pub fn dirname(path: &str) -> String {
    if path.is_empty() {
        return ".".into();
    }
    let b = path.as_bytes();
    let has_root = b[0] == b'/';
    let mut end = None;
    let mut matched_slash = true;
    for i in (1..b.len()).rev() {
        if b[i] == b'/' {
            if !matched_slash {
                end = Some(i);
                break;
            }
        } else {
            matched_slash = false;
        }
    }
    match end {
        None => if has_root { "/".into() } else { ".".into() },
        Some(1) if has_root => "//".into(),
        Some(e) => path[..e].to_string(),
    }
}

/// `basename(path, ext)`: Node 처럼 이름이 ext 와 똑같으면 떼지 않는다(`.jsonl` → `.jsonl`).
pub fn basename(path: &str, ext: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    let name = trimmed.rsplit('/').next().unwrap_or("");
    match name.strip_suffix(ext) {
        Some(s) if !s.is_empty() => s,
        _ => name,
    }
    .to_string()
}

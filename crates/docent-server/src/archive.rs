//! 원본 기록 보관(ADR 0161). 도구가 오래된 세션 파일을 지워도 도슨트에서 계속 볼 수 있게 `~/.docent/archive` 에 남긴다.
//! 같은 파일에 이름을 하나 더 거는 것(하드 링크)이라 원본이 있는 동안에는 디스크를 더 쓰지 않는다. 걸 수 없으면(다른 디스크) 베낀다.
use std::fs;
use std::io;
use std::path::Path;

/// `source` 를 `kept` 에 남긴다. 크기와 수정 시각이 같으면 이미 남긴 것이다. 도구가 파일을 새로 써서 바꿔 끼웠으면 다시 건다.
pub(crate) fn keep(source: &Path, kept: &Path) -> io::Result<()> {
    let st = fs::metadata(source)?;
    let same = |k: fs::Metadata| k.len() == st.len() && k.modified().ok() == st.modified().ok();
    // 비워진 원본으로 남긴 기록을 덮지 않는다.
    if st.len() == 0 || fs::metadata(kept).is_ok_and(same) {
        return Ok(());
    }
    if let Some(dir) = kept.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut part = kept.as_os_str().to_owned();
    part.push(".part");
    let part = Path::new(&part);
    // 앞서 남은 이름은 원본과 같은 파일일 수 있다. 지우지 못했는데 그 위에 베끼면 원본이 비워지므로 멈춘다.
    match fs::remove_file(part) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    if fs::hard_link(source, part).is_err() {
        if part.exists() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::copy(source, part)?;
        fs::File::options().write(true).open(part)?.set_modified(st.modified()?)?;
    }
    fs::rename(part, kept)?;
    // 그사이 같은 파일이 되었으면 rename 이 아무 일도 하지 않고 이름을 남긴다.
    let _ = fs::remove_file(part);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_file_follows_the_source_and_outlives_it() {
        let dir = tempfile::tempdir().unwrap();
        let (source, kept) = (dir.path().join("s.jsonl"), dir.path().join("a/b/s.jsonl"));
        let read = || fs::read_to_string(&kept).unwrap();
        fs::write(&source, "one\n").unwrap();
        keep(&source, &kept).unwrap();
        // 이어 쓴 것, 새 파일로 바꿔 끼운 것을 따라간다.
        io::Write::write_all(&mut fs::File::options().append(true).open(&source).unwrap(), b"two\n").unwrap();
        keep(&source, &kept).unwrap();
        assert_eq!(read(), "one\ntwo\n");
        fs::write(dir.path().join("new"), "rewritten\n").unwrap();
        fs::rename(dir.path().join("new"), &source).unwrap();
        keep(&source, &kept).unwrap();
        assert_eq!(read(), "rewritten\n");
        fs::remove_file(&source).unwrap();
        assert_eq!(read(), "rewritten\n");
        fs::write(&source, "").unwrap();
        keep(&source, &kept).unwrap();
        assert_eq!(read(), "rewritten\n");
        assert_eq!(fs::read_dir(kept.parent().unwrap()).unwrap().count(), 1);
    }
}

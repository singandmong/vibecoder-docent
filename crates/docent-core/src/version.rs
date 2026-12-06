//! 버전 순서(SemVer 2.0). 시험판(`1.0.0-rc.5`)은 같은 `X.Y.Z` 의 정식보다 오래됐고, 시험판 번호는 숫자로 비교한다(`rc.9 < rc.10`).
//! 업데이트 확인(서버, `docent update`, macOS 앱)이 같이 쓴다.
use std::cmp::Ordering;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Ident {
    // 숫자 식별자는 글자 식별자보다 앞선다(변종 순서가 곧 우선순위).
    Num(u64),
    Text(String),
}

/// 읽은 버전. 비교만 한다. 정식이 시험판보다 새것이어야 해서 `stable`(참이 큼)이 시험판 식별자보다 먼저다.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    core: [u64; 3],
    stable: bool,
    pre: Vec<Ident>,
}

impl Version {
    pub fn is_prerelease(&self) -> bool {
        !self.stable
    }
}

fn number(part: &str) -> Option<u64> {
    (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())).then(|| part.parse().ok()).flatten()
}

/// `v1.2.3`, `1.2.3`, `1.2.3-rc.5` 를 읽는다. 그 밖의 모양은 None. 빌드 메타(`+...`)는 순서에 쓰지 않으므로 버린다.
pub fn parse(text: &str) -> Option<Version> {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    let text = text.split_once('+').map_or(text, |(head, _)| head);
    let (core, pre) = match text.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (text, None),
    };
    let mut parts = core.split('.');
    let mut out = [0u64; 3];
    for slot in &mut out {
        *slot = number(parts.next()?)?;
    }
    if parts.next().is_some() {
        return None;
    }
    let pre = match pre {
        None => Vec::new(),
        Some(pre) => pre
            .split('.')
            .map(|id| match number(id) {
                Some(n) => Some(Ident::Num(n)),
                None => (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')).then(|| Ident::Text(id.to_string())),
            })
            .collect::<Option<Vec<_>>>()?,
    };
    Some(Version { core: out, stable: pre.is_empty(), pre })
}

/// 두 버전의 순서. 어느 쪽이든 읽을 수 없으면 None.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    Some(parse(a)?.cmp(&parse(b)?))
}

/// `latest` 가 `current` 보다 새 버전인가. 읽을 수 없으면 거짓.
pub fn is_newer(latest: &str, current: &str) -> bool {
    compare(latest, current) == Some(Ordering::Greater)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_follows_semver_with_numeric_prerelease_numbers() {
        assert!(is_newer("1.0.0-rc.10", "1.0.0-rc.9"), "rc.10 is newer than rc.9 although it sorts first as text");
        assert!(!is_newer("1.0.0-rc.9", "1.0.0-rc.10"));
        assert!(is_newer("1.0.0", "1.0.0-rc.10"), "a release is newer than its candidates");
        assert!(!is_newer("1.0.0-rc.1", "1.0.0"), "a candidate is never offered to a release user");
        assert!(is_newer("1.0.1-rc.1", "1.0.0"), "the next version's candidate is newer than the current release");
        assert!(is_newer("1.0.0-rc.6", "1.0.0-rc.5"));
        assert!(!is_newer("1.0.0-rc.5", "1.0.0-rc.5"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(is_newer("v0.10.0", "0.9.0"));
        assert!(!is_newer("0.29.1", "0.29.2"));
        assert!(is_newer("1.0.0-rc.1", "1.0.0-beta.2"), "letters compare as text");
        assert!(is_newer("1.0.0-rc.1.1", "1.0.0-rc.1"), "a longer identifier list is newer");
        assert!(is_newer("1.0.0-rc.1", "1.0.0-1"), "numbers are older than letters");
    }

    #[test]
    fn odd_texts_are_not_versions() {
        for bad in ["latest", "1.2", "1.2.3.4", "1.2.3-", "1.2.3-rc..1", "1.2.x", "", "-1.2.3"] {
            assert!(parse(bad).is_none(), "{bad}");
            assert!(!is_newer(bad, "0.0.1") && !is_newer("9.9.9", bad), "{bad}");
        }
        assert!(parse("v1.2.3").is_some_and(|v| !v.is_prerelease()));
        assert!(parse("1.0.0-rc.5").is_some_and(|v| v.is_prerelease()));
        assert_eq!(compare("1.0.0+a", "1.0.0+b"), Some(Ordering::Equal));
    }
}

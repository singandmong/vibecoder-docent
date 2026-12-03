use std::cmp::Ordering;
use std::sync::LazyLock;

use icu_collator::options::CollatorOptions;
use icu_collator::{Collator, CollatorBorrowed};
use icu_locale_core::locale;

static KO: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    Collator::try_new(locale!("ko").into(), CollatorOptions::default())
        .expect("compiled ko collation data")
});
static ROOT: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    Collator::try_new(locale!("en").into(), CollatorOptions::default())
        .expect("compiled root collation data")
});

/// `a.localeCompare(b, "ko")` (ICU 한국어 정렬: 한글이 라틴보다 앞).
pub fn locale_compare_ko(a: &str, b: &str) -> Ordering {
    KO.compare(a, b)
}

/// `a.localeCompare(b, "en")`. 로케일 없는 `localeCompare` 는 타임스탬프와 16진 id 에만 쓰고 root 정렬이다.
pub fn locale_compare_root(a: &str, b: &str) -> Ordering {
    ROOT.compare(a, b)
}

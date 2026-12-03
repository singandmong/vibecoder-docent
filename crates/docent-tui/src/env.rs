//! 터미널이 읽는 환경변수를 한 번 모은 값(계약 4). 시험은 `Env::from_pairs` 로 주입한다.
use std::collections::BTreeMap;

/// 터미널 화면이 읽는 변수의 전부.
pub const NAMES: [&str; 10] = [
    "TERM",
    "COLORTERM",
    "NO_COLOR",
    "DOCENT_SYMBOLS",
    "DOCENT_MOUSE",
    "DOCENT_HARDWARE_CURSOR",
    "SSH_CONNECTION",
    "HERDR_ENV",
    "HERDR_PANE_ID",
    "HERDR_BIN_PATH",
];

#[derive(Debug, Clone, Default)]
pub struct Env(BTreeMap<String, String>);

impl Env {
    /// 프로세스 환경에서 `NAMES` 만 읽는다. UTF-8 이 아닌 값은 없는 것으로 본다.
    pub fn from_process() -> Self {
        Self::from_pairs(NAMES.iter().filter_map(|name| Some((*name, std::env::var(name).ok()?))))
    }

    pub fn from_pairs<K: Into<String>, V: Into<String>>(pairs: impl IntoIterator<Item = (K, V)>) -> Self {
        Self(pairs.into_iter().map(|(k, v)| (k.into(), v.into())).collect())
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    /// 값이 빈 문자열이어도 있으면 참(`NO_COLOR` 의 JS `Object.hasOwn`).
    pub fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
}

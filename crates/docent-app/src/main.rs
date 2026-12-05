//! macOS 앱(계획 §8 P5). 4747 서버에 붙는 창일 뿐이고 서버를 띄우지 않는다. Tauri 부분은 macOS 에서만 빌드되고, 다른 OS 에서는 정책 함수 시험만 돈다.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

#[cfg(target_os = "macos")]
mod app;
mod policy;

fn main() {
    #[cfg(target_os = "macos")]
    app::run();
    #[cfg(not(target_os = "macos"))]
    eprintln!("{}", docent_core::i18n::t(docent_core::i18n::os_language().map_or(docent_core::i18n::Lang::En, |tag| docent_core::i18n::Lang::from_os(&tag)), "mac.macos_only"));
}

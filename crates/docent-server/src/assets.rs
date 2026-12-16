//! 웹 화면 내장 파일(`app/server.mjs` 의 `STATIC_ASSETS` 15개와 모바일 릴레이 모듈 2개, `/`, `/favicon.svg`). 허용 목록 밖 파일은 내장하지 않는다.
//! 소스 파일(`*.jsx`, `*.mjs` 서버 모듈)과 `assets/terminal-cjk.js` 는 들어 있지 않다(계획 §2 내장 파일).
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../app/"]
#[include = "index.html"]
#[include = "favicon.svg"]
#[include = "assets/docent-markdown.js"]
#[include = "assets/docent-markdown.css"]
#[include = "assets/PretendardVariable.woff2"]
#[include = "assets/Pretendard-LICENSE.txt"]
#[include = "assets/app-icon-192.png"]
#[include = "assets/app-icon-512.png"]
#[include = "mobile.css"]
#[include = "mobile.mjs"]
#[include = "conversations.mjs"]
#[include = "transport.mjs"]
#[include = "relay-crypto.mjs"]
#[include = "relay-transport.mjs"]
#[include = "session-client.mjs"]
#[include = "session-view.mjs"]
#[include = "manifest.webmanifest"]
#[include = "sw.js"]
#[include = "offline.html"]
struct Web;

/// 경로 → (내장 파일 이름, MIME, cache-control. 없으면 no-cache). `/` 와 `/favicon.svg` 는 따로 다룬다.
pub const STATIC_ASSETS: [(&str, &str, &str, Option<&str>); 17] = [
    ("/assets/docent-markdown.js", "assets/docent-markdown.js", "text/javascript; charset=utf-8", None),
    ("/assets/docent-markdown.css", "assets/docent-markdown.css", "text/css; charset=utf-8", None),
    ("/assets/PretendardVariable.woff2", "assets/PretendardVariable.woff2", "font/woff2", Some("public, max-age=604800")),
    ("/assets/Pretendard-LICENSE.txt", "assets/Pretendard-LICENSE.txt", "text/plain; charset=utf-8", None),
    ("/mobile.css", "mobile.css", "text/css; charset=utf-8", None),
    ("/mobile.mjs", "mobile.mjs", "text/javascript; charset=utf-8", None),
    ("/conversations.mjs", "conversations.mjs", "text/javascript; charset=utf-8", None),
    ("/transport.mjs", "transport.mjs", "text/javascript; charset=utf-8", None),
    ("/relay-crypto.mjs", "relay-crypto.mjs", "text/javascript; charset=utf-8", None),
    ("/relay-transport.mjs", "relay-transport.mjs", "text/javascript; charset=utf-8", None),
    ("/session-client.mjs", "session-client.mjs", "text/javascript; charset=utf-8", None),
    ("/session-view.mjs", "session-view.mjs", "text/javascript; charset=utf-8", None),
    ("/manifest.webmanifest", "manifest.webmanifest", "application/manifest+json; charset=utf-8", None),
    ("/sw.js", "sw.js", "text/javascript; charset=utf-8", None),
    ("/offline.html", "offline.html", "text/html; charset=utf-8", None),
    ("/app-icon-192.png", "assets/app-icon-192.png", "image/png", None),
    ("/app-icon-512.png", "assets/app-icon-512.png", "image/png", None),
];

pub fn web_file(name: &str) -> Option<Vec<u8>> {
    Web::get(name).map(|f| f.data.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ko 합본 시스템 프롬프트는 언어팩 시작 때 뜬 `docent.md` 기준 자료와 바이트까지 같다(ADR 0095 3절).
    #[test]
    fn ko_system_prompt_matches_the_baseline() {
        assert_eq!(docent_core::i18n::docent_prompt(docent_core::i18n::Lang::Ko), include_str!("../tests/data/docent-ko-baseline.md"));
    }

    /// 내장 파일은 허용 목록(17개 + index.html + favicon.svg)과 정확히 같다. 소스 파일, 시험 파일과 터미널 CJK 번들은 없다.
    #[test]
    fn embedded_files_are_exactly_the_allowlist() {
        let mut embedded: Vec<String> = Web::iter().map(|n| n.into_owned()).collect();
        let mut want: Vec<String> = STATIC_ASSETS.iter().map(|a| a.1.to_string()).chain(["index.html".into(), "favicon.svg".into()]).collect();
        embedded.sort();
        want.sort();
        assert_eq!(embedded, want);
        assert!(web_file("assets/terminal-cjk.js").is_none());
        assert!(web_file("server.mjs").is_none());
        assert!(web_file("relay-crypto.test.mjs").is_none());
        assert!(String::from_utf8(web_file("index.html").unwrap()).unwrap().contains("__DOCENT_VERSION__"));
    }
}

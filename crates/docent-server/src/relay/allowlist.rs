//! 릴레이로 들어온 요청이 부를 수 있는 경로(스펙 4.3절 23개). 정확히 같아야 하고, `PATCH /api/profiles/:id` 만 한 마디 `:id` 를 받는다.
use axum::http::Method;

use crate::http::pathname;

/// `path` 는 쿼리를 뗀 경로다. 정규형(`pathname` 을 거쳐도 그대로)이 아닌 경로는 막는다.
pub fn is_relay_allowed(method: &Method, path: &str) -> bool {
    let (get, post, patch) = (method == Method::GET, method == Method::POST, method == Method::PATCH);
    match path {
        "/api/health" | "/api/profiles" | "/api/sessions" | "/api/session-about" | "/api/transcript" | "/api/prefetch" | "/api/models" | "/api/session-model"
        | "/api/evidence" | "/api/glossary" | "/api/wiki" | "/api/history" | "/api/jobs" | "/api/live" => get,
        "/api/session-prefs" | "/api/favorites" => get || post,
        "/api/wiki/extract" | "/api/ask" | "/api/ask/cancel" | "/api/ask/steer" => post,
        _ => patch && path.strip_prefix("/api/profiles/").is_some_and(|id| !id.is_empty() && !id.contains('/')) && pathname(path) == path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_exact_23_spec_routes_and_blocks_admin_routes() {
        let (get, post, patch) = (Method::GET, Method::POST, Method::PATCH);
        let allowed = [
            (&get, "/api/health"),
            (&get, "/api/profiles"),
            (&patch, "/api/profiles/a"),
            (&get, "/api/sessions"),
            (&get, "/api/session-about"),
            (&get, "/api/session-prefs"),
            (&post, "/api/session-prefs"),
            (&get, "/api/transcript"),
            (&get, "/api/prefetch"),
            (&get, "/api/models"),
            (&get, "/api/session-model"),
            (&get, "/api/evidence"),
            (&get, "/api/glossary"),
            (&get, "/api/wiki"),
            (&post, "/api/wiki/extract"),
            (&get, "/api/favorites"),
            (&post, "/api/favorites"),
            (&get, "/api/history"),
            (&get, "/api/jobs"),
            (&get, "/api/live"),
            (&post, "/api/ask"),
            (&post, "/api/ask/cancel"),
            (&post, "/api/ask/steer"),
        ];
        assert_eq!(allowed.len(), 23);
        for (method, path) in allowed {
            assert!(is_relay_allowed(method, path), "{method} {path}");
        }
        for path in ["/api/relay", "/api/relay/code", "/api/relay/devices/x", "/api/host", "/api/peers", "/api/peers/discover", "/api/update", "/api/mobile", "/api/telegram", "/api/stop", "/api/language", "/api/bot", "/"] {
            for method in [&get, &post, &patch, &Method::DELETE] {
                assert!(!is_relay_allowed(method, path), "{method} {path}");
            }
        }
        // 메서드가 다르거나, `:id` 가 비었거나 여러 마디거나, 정규형이 아닌 경로는 막는다.
        for (method, path) in [
            (&patch, "/api/profiles/a/extra"),
            (&patch, "/api/profiles/"),
            (&patch, "/api/profiles/.."),
            (&patch, "/api/profiles/%2e%2e"),
            (&Method::DELETE, "/api/profiles/a"),
            (&post, "/api/profiles"),
            (&get, "/api/ask"),
            (&post, "/api/live"),
            (&get, "/api/health/"),
            (&get, "/api/health/../relay"),
            (&get, "//x/api/health"),
            (&get, "/api/health?x=1"),
        ] {
            assert!(!is_relay_allowed(method, path), "{method} {path}");
        }
    }
}

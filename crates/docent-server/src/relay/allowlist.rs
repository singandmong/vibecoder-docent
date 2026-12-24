//! 릴레이로 들어온 요청이 부를 수 있는 경로. 스펙 4.3절 23개에 다시보기 화면의 `/api/review/*`(GET), `/api/folders`(GET, POST),
//! 주제 상태 바꾸기 `PATCH /api/learning/:id`, 답을 자세히 쓰는 `POST /api/ask/detail` 을 더했다.
//! 경로는 정확히 같아야 한다. 한 마디 `:id` 를 받는 것은 `PATCH /api/profiles/:id`, `PATCH /api/learning/:id`, `PATCH /api/folders/:id`,
//! `DELETE /api/folders/:id`, `POST /api/folders/:id/items` 뿐이다.
use axum::http::Method;

use crate::http::pathname;

/// `path` 는 쿼리를 뗀 경로다. 정규형(`pathname` 을 거쳐도 그대로)이 아닌 경로는 막는다.
pub fn is_relay_allowed(method: &Method, path: &str) -> bool {
    let (get, post, patch) = (method == Method::GET, method == Method::POST, method == Method::PATCH);
    match path {
        "/api/health" | "/api/profiles" | "/api/sessions" | "/api/session-about" | "/api/transcript" | "/api/prefetch" | "/api/models" | "/api/session-model"
        | "/api/evidence" | "/api/glossary" | "/api/wiki" | "/api/history" | "/api/jobs" | "/api/live" | "/api/review/terms" | "/api/review/term"
        | "/api/review/topics" | "/api/review/topic" => get,
        "/api/session-prefs" | "/api/favorites" | "/api/folders" => get || post,
        "/api/wiki/extract" | "/api/review/define" | "/api/ask" | "/api/ask/detail" | "/api/ask/cancel" | "/api/ask/steer" => post,
        _ if pathname(path) != path => false,
        _ if patch && (one_segment(path, "/api/profiles/") || one_segment(path, "/api/learning/")) => true,
        _ => match path.strip_prefix("/api/folders/") {
            Some(rest) => match rest.strip_suffix("/items") {
                Some(id) => post && one_segment(id, ""),
                None => (patch || method == Method::DELETE) && one_segment(rest, ""),
            },
            None => false,
        },
    }
}

/// `prefix` 뒤가 슬래시 없는 한 마디인가.
fn one_segment(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix).is_some_and(|id| !id.is_empty() && !id.contains('/'))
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
        // 다시보기 화면(ADR 밖 23개에 더한 것): 목록, 상세, 폴더.
        for (method, path) in [
            (&get, "/api/review/terms"),
            (&get, "/api/review/term"),
            (&get, "/api/review/topics"),
            (&get, "/api/review/topic"),
            (&post, "/api/review/define"),
            (&post, "/api/ask/detail"),
            (&get, "/api/folders"),
            (&post, "/api/folders"),
            (&patch, "/api/folders/a"),
            (&Method::DELETE, "/api/folders/a"),
            (&post, "/api/folders/a/items"),
            (&patch, "/api/learning/a"),
        ] {
            assert!(is_relay_allowed(method, path), "{method} {path}");
        }
        for (method, path) in [
            (&post, "/api/folders/a"),
            (&get, "/api/folders/a/items"),
            (&Method::DELETE, "/api/folders"),
            (&patch, "/api/folders/a/b"),
            (&patch, "/api/folders/.."),
            (&patch, "/api/learning"),
            (&patch, "/api/learning/"),
            (&patch, "/api/learning/a/b"),
            (&patch, "/api/learning/.."),
            (&patch, "/api/learning/%2e%2e"),
            (&get, "/api/learning/a"),
            (&post, "/api/learning/a"),
            (&Method::DELETE, "/api/learning/a"),
        ] {
            assert!(!is_relay_allowed(method, path), "{method} {path}");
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

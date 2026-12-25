//! 요청 파이프라인(`app/server.mjs:93-165`, `:270-306`, `:356-503`). Host 가드, sec-fetch-site 가드, `/api/*` no-store, 본문 읽기, 오류 매핑.
//! 라우트 표는 `routes.rs` 에 있다. 이 파일은 0.x 와 같게 지켜야 하는 바깥 계약만 둔다.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Response, StatusCode, header};
use docent_core::i18n::{Lang, t};
use docent_core::js::{JsValue, parse, stringify, trim};
use http_body_util::BodyExt;

use crate::error::{Error, Result};
use crate::jv::object;

/// 본문 상한. 넘으면 413.
pub const MAX_BODY: usize = 64 * 1024;

pub type Reply = Response<Body>;

/// 요청이 들어온 연결의 소켓 번호(unix). 응답을 흘리는 동안 상대가 닫았는지 보는 데 쓴다.
#[derive(Clone, Copy)]
pub struct ConnFd(pub Option<i32>);

/// 상대가 연결을 닫으면 끝난다. 0.x 의 `req.on("close")`.
/// hyper 는 `half_close` 라 응답 중에는 소켓을 읽지 않으므로, 소켓을 복제해 읽지 않고(peek) 끝(EOF)이나 오류를 본다.
/// 상대가 더 보낸 바이트가 있으면 끝을 알 수 없어 쓰기 실패에 맡긴다.
// ponytail: Windows 는 복제하지 않고 쓰기 실패(15초 ping)로만 끊김을 안다. 필요하면 WSADuplicateSocket 으로 같은 일을 한다.
pub async fn peer_closed(fd: ConnFd) {
    #[cfg(unix)]
    if let Some(fd) = fd.0 {
        use std::os::fd::FromRawFd;
        // SAFETY: fd 는 이 요청을 처리하는 동안 hyper 가 열어 둔 연결 소켓이다. 복제한 번호는 여기서만 갖고 닫는다.
        // CLOEXEC 로 복제해 omp 같은 자식 프로세스가 SSE 소켓을 물려받지 않게 한다.
        let dup = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
        if dup >= 0 {
            let socket = unsafe { std::net::TcpStream::from_raw_fd(dup) };
            if let Ok(stream) = tokio::net::TcpStream::from_std(socket) {
                let mut buf = [0u8; 1];
                if matches!(stream.peek(&mut buf).await, Ok(0) | Err(_)) {
                    return;
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = fd;
    std::future::pending::<()>().await
}

pub fn reply(status: u16, headers: &[(HeaderName, &str)], body: impl Into<Body>) -> Reply {
    let mut res = Response::new(body.into());
    *res.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    for (name, value) in headers {
        if let Ok(value) = HeaderValue::from_str(value) {
            res.headers_mut().insert(name.clone(), value);
        }
    }
    res
}

pub fn json(status: u16, value: &JsValue) -> Reply {
    reply(status, &[(header::CONTENT_TYPE, "application/json; charset=utf-8")], stringify(value).unwrap_or_default())
}

pub fn error_reply(e: &Error) -> Reply {
    json(e.status, &object([("error", JsValue::str(&e.message))]))
}

// ---- URL ----

/// WHATWG URL 이 `.` 와 `..` 를 접는 방식(`%2e` 도 점이다)과 `\` 를 `/` 로 보는 규칙을 따른 `new URL(target, base).pathname`. 퍼센트 인코딩은 풀지 않는다.
/// 슬래시로 시작하는 둘 이상의 `//host/…` 는 `new URL` 이 host 로 읽으므로 host 를 떼고 경로만 남긴다.
pub fn pathname(raw: &str) -> String {
    fn dots(segment: &str) -> Option<usize> {
        let lower = segment.to_ascii_lowercase().replace("%2e", ".");
        match lower.as_str() {
            "." => Some(1),
            ".." => Some(2),
            _ => None,
        }
    }
    let replaced = raw.replace('\\', "/");
    let path = match replaced.strip_prefix("//") {
        Some(rest) => {
            let rest = rest.trim_start_matches('/');
            rest.find('/').map_or("/", |at| &rest[at..]).to_string()
        }
        None => replaced,
    };
    let segments: Vec<&str> = path.strip_prefix('/').unwrap_or(&path).split('/').collect();
    let mut out: Vec<&str> = Vec::new();
    for (i, segment) in segments.iter().enumerate() {
        let last = i + 1 == segments.len();
        match dots(segment) {
            Some(2) => {
                out.pop();
                if last {
                    out.push("");
                }
            }
            Some(_) => {
                if last {
                    out.push("");
                }
            }
            None => out.push(segment),
        }
    }
    format!("/{}", out.join("/"))
}

/// `decodeURIComponent`. 퍼센트 뒤가 16진수 둘이 아니거나 UTF-8 이 아니면 URIError(→ 400).
pub fn decode_uri_component(text: &str) -> Result<String> {
    let malformed = || Error::new(400, "URI malformed");
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).ok_or_else(malformed)?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| malformed())?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| malformed())
}

/// `url.searchParams.get(name)`. 같은 이름이 여럿이면 첫 값.
pub fn query_get(query: &str, name: &str) -> Option<String> {
    form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == name).map(|(_, v)| v.into_owned())
}

// ---- 가드 ----

const LOOPBACK_HOSTS: [&str; 4] = ["127.0.0.1", "localhost", "::1", "[::1]"];

/// 사설·테일넷 주소인가. 공인 이름으로 온 재바인딩 요청을 막는 데 쓴다. 글자가 비슷한 이름(`fcbook.example`)이 아니라 주소일 때만 참이다.
fn private_address(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    if parts.len() == 4 && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit())) {
        let (a, b): (u32, u32) = (parts[0].parse().unwrap_or(0), parts[1].parse().unwrap_or(0));
        return a == 10 || a == 127 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) || (a == 100 && (64..=127).contains(&b)) || (a == 169 && b == 254);
    }
    value.split('%').next().unwrap_or("").parse::<Ipv6Addr>().is_ok_and(|a| a == Ipv6Addr::LOCALHOST || a.segments()[0] & 0xfe00 == 0xfc00 || a.segments()[0] & 0xffc0 == 0xfe80)
}

/// 이 컴퓨터의 mDNS 이름(`<호스트 이름>.local`).
fn is_own_local_name(name: &str) -> bool {
    #[cfg(unix)]
    let host = {
        let mut buf = [0u8; 256];
        // SAFETY: 버퍼와 그 길이를 넘긴다. 마지막 바이트는 0 으로 남긴다.
        unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) };
        String::from_utf8_lossy(buf.split(|b| *b == 0).next().unwrap_or_default()).to_lowercase()
    };
    #[cfg(not(unix))]
    let host = std::env::var("COMPUTERNAME").unwrap_or_default().to_lowercase();
    let short = host.split('.').next().unwrap_or("");
    !short.is_empty() && name.strip_suffix(".local") == Some(short)
}

/// `:포트` 한 겹을 뗀다(`/:\d+$/`).
fn strip_port(text: &str) -> &str {
    match text.rfind(':') {
        Some(at) if at + 1 < text.len() && text[at + 1..].bytes().all(|b| b.is_ascii_digit()) => &text[..at],
        _ => text,
    }
}

/// DNS 재바인딩 방어 (ADR 0075). 요청의 Host 가 이 컴퓨터의 주소나 우리가 아는 이름일 때만 받는다. `loopback` 은 이 컴퓨터 안에서 온 연결인지다.
pub fn known_host(value: Option<&str>, host: &str, config_host: Option<&str>, loopback: bool) -> bool {
    let lowered = trim(value.unwrap_or("")).to_lowercase();
    if lowered.is_empty() {
        return false;
    }
    let bare = match lowered.strip_prefix('[') {
        Some(rest) => rest.find(']').map_or(rest, |end| &rest[..end]),
        None if lowered.parse::<Ipv6Addr>().is_ok() => &lowered,
        None => strip_port(&lowered),
    };
    if LOOPBACK_HOSTS.contains(&bare) {
        return true;
    }
    if bare == host.to_lowercase() || bare == config_host.unwrap_or("").to_lowercase() {
        return true;
    }
    // 테일스케일 이름(ts.net), 같은 사설망의 mDNS 이름(.local)은 우리가 아는 이름이다.
    // 같은 망의 누군가가 `x.local` 을 127.0.0.1 로 돌릴 수 있으므로, 이 컴퓨터 안에서 온 연결이면 자기 이름만 받는다.
    bare.ends_with(".ts.net") || (bare.ends_with(".local") && (!loopback || is_own_local_name(bare))) || private_address(bare)
}

/// `new URL(origin).hostname`. 읽지 못하면 None. IPv6 는 대괄호를 붙인 채다.
/// 0.x 와 다르게 더 엄격하다: WHATWG 는 `127.1`, `0x7f.1`, `[::0:1]` 같은 꼴을 `127.0.0.1`, `[::1]` 로 정규화해 받지만 여기서는 글자 그대로만 비교하므로 거절한다.
fn origin_hostname(origin: &str) -> Option<String> {
    let (scheme, rest) = origin.split_once(':')?;
    if scheme.is_empty() || !scheme.starts_with(|c: char| c.is_ascii_alphabetic()) || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
        return None;
    }
    let authority = rest.strip_prefix("//")?;
    let authority = authority.split(['/', '?', '#', '\\']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = if authority.starts_with('[') { authority.find(']').map(|end| &authority[..=end])? } else { authority.split(':').next().unwrap_or("") };
    (!host.is_empty()).then(|| host.to_lowercase())
}

/// 이 컴퓨터의 주소로 연 화면에서 온 요청인가. 루프백 소켓, 루프백 Host, 있으면 루프백 Origin 이 모두 맞아야 한다.
/// Tailscale Serve 같은 프록시는 루프백 소켓에서 원래 Host 를 그대로 넘기므로, 프록시 헤더가 하나라도 있으면 거절한다.
pub fn local_request(remote: SocketAddr, headers: &HeaderMap) -> bool {
    if headers.keys().any(|name| {
        let name = name.as_str();
        name.starts_with("x-forwarded-")
            || name.starts_with("tailscale-")
            || matches!(name, "forwarded" | "x-real-ip" | "cf-connecting-ip" | "true-client-ip" | "via")
    }) {
        return false;
    }
    let from_here = match remote.ip() {
        IpAddr::V4(a) => a == Ipv4Addr::LOCALHOST,
        IpAddr::V6(a) => a == Ipv6Addr::LOCALHOST || a.to_ipv4_mapped() == Some(Ipv4Addr::LOCALHOST),
    };
    let text = |name: HeaderName| headers.get(name).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    let host_ok = LOOPBACK_HOSTS.contains(&strip_port(&text(header::HOST).unwrap_or_default()));
    let origin_ok = match text(header::ORIGIN).filter(|o| !o.is_empty()) {
        Some(origin) => origin_hostname(&origin).is_some_and(|h| LOOPBACK_HOSTS.contains(&h.as_str())),
        None => true,
    };
    from_here && host_ok && origin_ok
}

// ---- 본문 ----

/// 요청 본문 한 번 읽기. 브라우저가 프리플라이트 없이 보낼 수 있는 형식(text/plain, form)은 받지 않는다(CSRF).
/// 우리 화면, 터미널, CLI 는 모두 JSON 으로 보낸다. 형식 415, 64KiB 초과 413, 깨진 JSON 과 객체가 아닌 값 400. 오류 글은 `lang`.
pub async fn read_json_object(headers: &HeaderMap, body: Body, lang: Lang) -> Result<JsValue> {
    let content_type = headers.get(header::CONTENT_TYPE).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()).unwrap_or_default();
    if trim(content_type.split(';').next().unwrap_or("")).to_lowercase() != "application/json" {
        return Err(Error::new(415, t(lang, "server.http.json_only")));
    }
    let broken = || Error::new(400, t(lang, "server.http.bad_json"));
    let mut body = body;
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| broken())?;
        if let Some(data) = frame.data_ref() {
            if bytes.len() + data.len() > MAX_BODY {
                return Err(Error::new(413, t(lang, "server.http.too_large")));
            }
            bytes.extend_from_slice(data);
        }
    }
    let value = parse(&String::from_utf8_lossy(&bytes)).map_err(|_| broken())?;
    if value.as_object().is_none() {
        return Err(Error::new(400, t(lang, "server.http.object_required")));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pathname_folds_dots_like_whatwg() {
        assert_eq!(pathname("/../package.json"), "/package.json");
        assert_eq!(pathname("/assets/%2e%2e/server.mjs"), "/server.mjs");
        assert_eq!(pathname("/assets/../assets/sw.js"), "/assets/sw.js");
        assert_eq!(pathname("/a/.."), "/");
        assert_eq!(pathname("/a/./"), "/a/");
        assert_eq!(pathname("/api\\profiles"), "/api/profiles");
        assert_eq!(pathname("//x"), "/");
        assert_eq!(pathname("//x/sw.js"), "/sw.js");
        assert_eq!(pathname("///x/api/health"), "/api/health");
        assert_eq!(pathname("\\\\x/../a"), "/a");
        assert_eq!(pathname("/api/profiles/%E0%A4%A"), "/api/profiles/%E0%A4%A");
    }

    #[test]
    fn decode_component_rejects_what_uri_error_rejects() {
        assert_eq!(decode_uri_component("a%20b%ED%95%9C+c").unwrap(), "a b한+c");
        for bad in ["%E0%A4%A", "%", "%zz", "%C0%80", "%ED%A0%80"] {
            assert_eq!(decode_uri_component(bad).unwrap_err().status, 400, "{bad}");
        }
    }

    #[test]
    fn query_values_decode_like_search_params() {
        assert_eq!(query_get("id=a%2Fb+c&id=x&profileId=", "id").as_deref(), Some("a/b c"));
        assert_eq!(query_get("id=1&profileId=", "profileId").as_deref(), Some(""));
        assert_eq!(query_get("id=1", "profileId"), None);
    }

    #[test]
    fn known_hosts_match_the_guard_table() {
        let ok = |h: &str| known_host(Some(h), "127.0.0.1", None, false);
        for host in ["127.0.0.1:4747", "localhost", "[::1]:4747", "[::1]", "100.101.102.103:4747", "192.168.0.9:4747", "10.0.0.5", "mac-mini.tail79fba7.ts.net", "mini.local", "172.20.1.1", "FD00::1", "fe80::1"] {
            assert!(ok(host), "{host}");
        }
        for host in ["evil.example", "attacker.test:4747", "example.com", "172.32.0.1", "100.128.0.1", "8.8.8.8", ""] {
            assert!(!ok(host), "{host}");
        }
        assert!(!known_host(None, "127.0.0.1", None, true));
        assert!(known_host(Some("box.example:1"), "0.0.0.0", Some("Box.Example"), true));
        // 사설 IPv6 처럼 시작하는 공인 이름은 주소가 아니다.
        for host in ["fcbook.example", "fdnews.example:4747", "fe80.example", "fd", "[2606:4700::1]:4747"] {
            assert!(!ok(host), "{host}");
        }
        assert!(!known_host(Some("evil.local:4747"), "127.0.0.1", None, true), "이 컴퓨터로 돌린 남의 .local 이름");
    }

    #[test]
    fn local_request_needs_loopback_socket_host_and_origin() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "127.0.0.1:4747".parse().unwrap());
        let here: SocketAddr = "127.0.0.1:5555".parse().unwrap();
        assert!(local_request(here, &headers));
        assert!(local_request("[::1]:5555".parse().unwrap(), &headers));
        assert!(local_request("[::ffff:127.0.0.1]:5555".parse().unwrap(), &headers));
        assert!(!local_request("127.0.0.2:5555".parse().unwrap(), &headers));
        assert!(!local_request("100.1.1.1:5555".parse().unwrap(), &headers));
        headers.insert(header::ORIGIN, "http://localhost:4747".parse().unwrap());
        assert!(local_request(here, &headers));
        headers.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(!local_request(here, &headers));
        headers.insert(header::ORIGIN, "null".parse().unwrap());
        assert!(!local_request(here, &headers));
        headers.insert(header::ORIGIN, "http://[::1]:4747".parse().unwrap());
        headers.insert(header::HOST, "100.101.102.103:4747".parse().unwrap());
        assert!(!local_request(here, &headers));
    }

    #[test]
    fn local_request_rejects_forwarded_and_tailscale_headers() {
        let here: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let with = |extra: Option<(&'static str, &'static str)>| {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, "localhost:4747".parse().unwrap());
            if let Some((name, value)) = extra {
                headers.insert(name, value.parse().unwrap());
            }
            local_request(here, &headers)
        };
        assert!(with(None));
        assert!(!with(Some(("x-forwarded-for", "100.64.0.2"))));
        assert!(!with(Some(("x-forwarded-host", "mac.tail1234.ts.net"))));
        assert!(!with(Some(("x-forwarded-proto", "https"))));
        assert!(!with(Some(("tailscale-user-login", "user@example.com"))));
        assert!(!with(Some(("tailscale-funnel-request", "?1"))));
        assert!(!with(Some(("x-forwarded-port", "443"))));
        assert!(!with(Some(("forwarded", "for=192.0.2.60;proto=https"))));
        assert!(!with(Some(("x-real-ip", "192.0.2.60"))));
        assert!(!with(Some(("cf-connecting-ip", "192.0.2.60"))));
        assert!(!with(Some(("true-client-ip", "192.0.2.60"))));
        assert!(!with(Some(("via", "1.1 cloudflare"))));
    }
}

//! 앱의 판정 함수(순수). 붙기(P5 계약 1·2, 계획 §8 P5), 창 보안(계약 3), 업데이트 행(계약 5). 창과 메뉴 코드(`app.rs`)는 판정을 여기에 맡긴다.
use std::path::{Path, PathBuf};

use docent_core::i18n::{Lang, t, t_with};
use serde_json::Value;
use url::Url;

pub const DEFAULT_PORT: u16 = 4747;

/// 포트: `DOCENT_PORT` > config.json 의 `port` > 4747(0.x `main.cjs:112`). 글자를 숫자로 읽는 규칙은 서버(`settings.rs` 의 `js_number`·`port_of`, `server_process::port_from`)와 같다:
/// 앞뒤 공백을 떼고, 빈 글자는 0, `0x`·`0o`·`0b` 접두는 그 진법, 그 밖은 숫자·`+-.eE` 만. 0 은 서버도 거절하므로 1~65535 정수만 쓴다.
/// config.json 이 없거나 깨졌으면 기본값으로 간다(서버와 같다).
pub fn port(env_port: Option<&str>, config: Option<&str>, lang: Lang) -> Result<u16, String> {
    let value = match env_port {
        Some(text) => js_number(text),
        None => match config.and_then(|text| serde_json::from_str::<Value>(text).ok()).as_ref().and_then(|c| c.get("port")) {
            None | Some(Value::Null) => f64::from(DEFAULT_PORT),
            Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
            Some(Value::String(s)) => js_number(s),
            Some(_) => f64::NAN,
        },
    };
    if value.fract() == 0.0 && (1.0..=65535.0).contains(&value) { Ok(value as u16) } else { Err(t(lang, "mac.port_error").to_string()) }
}

/// 서버 `settings::js_number` 와 같은 규칙(JavaScript `Number(text)` 의 부분).
fn js_number(text: &str) -> f64 {
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if text.is_empty() {
        return 0.0;
    }
    let radix = match text.get(..2).map(str::to_ascii_lowercase).as_deref() {
        Some("0x") => 16,
        Some("0o") => 8,
        Some("0b") => 2,
        _ => 0,
    };
    if radix != 0 {
        let digits = &text[2..];
        if digits.is_empty() {
            return f64::NAN;
        }
        return digits.chars().try_fold(0.0, |n, c| c.to_digit(radix).map(|d| n * f64::from(radix) + f64::from(d))).unwrap_or(f64::NAN);
    }
    let plain = text.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'));
    if plain { text.parse().unwrap_or(f64::NAN) } else { f64::NAN }
}

/// 상태 폴더: `DOCENT_HOME`, 없으면 홈의 `.docent`(서버 `settings::docent_home`).
pub fn docent_home(env_home: Option<PathBuf>, home: &Path) -> PathBuf {
    env_home.unwrap_or_else(|| home.join(".docent"))
}

pub struct Health {
    pub version: String,
    pub pid: Option<u32>,
    /// 서버의 화면 언어(ADR 0095 1절). 언어팩 전 서버는 없다.
    pub language: Option<Lang>,
}

/// 붙을 서버인가: `app == "vibecoder-docent"` 이고 `version` 이 X.Y.Z(계획 §8 P5). 버전이 앱과 달라도 붙는다(메뉴가 차이를 보인다).
pub fn health(body: &str) -> Option<Health> {
    let v: Value = serde_json::from_str(body).ok()?;
    let version = v.get("version")?.as_str()?;
    (v.get("app")?.as_str()? == "vibecoder-docent" && xyz(version).is_some()).then(|| Health {
        version: version.to_string(),
        pid: v.get("pid").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok()),
        language: v.get("language").and_then(Value::as_str).and_then(Lang::parse),
    })
}

fn xyz(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.').map(|p| if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) { p.parse().ok() } else { None });
    let out = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(out)
}

/// `latest` 가 `current` 보다 새 버전인가. 시험판 순서를 따른다(`1.0.0-rc.5 < 1.0.0-rc.10 < 1.0.0`, 서버와 같은 규칙).
pub fn is_newer(latest: &str, current: &str) -> bool {
    docent_core::version::is_newer(latest, current)
}

/// 서버 버전이 앱과 다를 때 메뉴에 보일 비활성 줄.
pub fn version_note(server: &str, app: &str, lang: Lang) -> Option<String> {
    (server != app).then(|| t_with(lang, "mac.version_note", &[("server", server), ("app", app)]))
}

/// 서버 출처인가. 자격 증명이 붙은 주소는 같은 출처라도 아니다(0.x `isAppOrigin`). `data:`·`about:` 같은 불투명 출처는 늘 다르다.
/// `blob:http://…` 은 안쪽 주소의 출처를 갖지만 스킴이 달라 다르게 본다.
pub fn same_origin(app: &Url, url: &Url) -> bool {
    url.scheme() == app.scheme() && url.username().is_empty() && url.password().is_none() && url.origin() == app.origin()
}

#[derive(Debug, Clone, Copy)]
pub enum Zoom {
    In,
    Out,
    Reset,
}

/// 보기 메뉴의 확대 배율: 0.1 씩, 0.5~3.0.
pub fn zoom(current: f64, step: Zoom) -> f64 {
    let next = match step {
        Zoom::In => current + 0.1,
        Zoom::Out => current - 0.1,
        Zoom::Reset => return 1.0,
    };
    ((next * 10.0).round() / 10.0).clamp(0.5, 3.0)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Nav {
    /// 같은 출처: 창 안 이동, 새 창이면 새 앱 창.
    Allow,
    /// 자격 증명 없는 https: 창은 그대로 두고 기본 브라우저.
    Browser,
    Deny,
}

/// 창 안 이동·리다이렉트(`on_navigation`)와 `window.open`·`target=_blank`(`on_new_window`)가 같이 쓰는 판정. 스파이크에서 사용자 동작 없이도 창이 열렸으므로 이것이 유일한 방어선이다.
/// wry 는 `target=_blank` 클릭에서 `on_navigation` 을 `on_new_window` 보다 먼저 부르므로 https 주소는 거기서 브라우저로 넘겨야 한다.
pub fn navigation(app: &Url, url: &Url) -> Nav {
    if same_origin(app, url) {
        Nav::Allow
    } else if url.scheme() == "https" && url.username().is_empty() && url.password().is_none() && url.host().is_some() {
        Nav::Browser
    } else {
        Nav::Deny
    }
}

/// `<…>.app/Contents/MacOS/<실행 파일>` 이면 그 `.app`(`docent_server::app_update::bundle_of` 와 같은 모양).
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let shaped = macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && bundle.extension()? == "app";
    (shaped && bundle.parent().is_some_and(|p| p != Path::new(""))).then(|| bundle.to_path_buf())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Row {
    /// 행 1: 서버 실행 파일이 이 앱 번들 안. 서버가 `POST /api/update` 로 앱 전체를 바꾼다.
    Server,
    /// 행 3: 서버가 번들 밖(`~/.local/bin` 등). 번들 안 `docent __app-update` 로 앱만 바꾼다.
    AppOnly,
}

/// 업데이트 행(계약 5). 앱이 번들 밖(개발 실행)이면 앱 안 업데이트가 없다(오류는 그 안내).
pub fn update_row(server_exe: Option<&Path>, app_exe: &Path, lang: Lang) -> Result<Row, &'static str> {
    let app_bundle = bundle_of(app_exe).ok_or(t(lang, "mac.update.dev"))?;
    Ok(if server_exe.and_then(bundle_of) == Some(app_bundle) { Row::Server } else { Row::AppOnly })
}

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateStep {
    /// 앱 버전이 최신.
    Latest,
    /// 새 버전이 있지만 여기서 바꿀 수 없다: 이 문구와 릴리스 페이지.
    Refuse(String),
    /// 새 버전을 받을 수 있다.
    Offer(String),
}

/// `GET /api/update?fresh=1` 응답으로 다음 단계를 정한다. 서버가 다른 버전일 수 있어 앱 버전과 비교한다(0.x `updateApp`).
/// 행 1 은 서버가 바꾸므로 `canInstall`·`reason` 을, 행 3 은 앱 파일만 받으므로 `app`·`appReason` 을 본다.
pub fn update_step(info: &Value, app_version: &str, row: &Row, lang: Lang) -> Result<UpdateStep, String> {
    let latest = info.get("latest").and_then(Value::as_str).filter(|v| docent_core::version::parse(v).is_some()).ok_or(t(lang, "mac.update.check_failed"))?;
    // 정식 앱에는 시험판을 제안하지 않는다.
    let pre = |v: &str| docent_core::version::parse(v).is_some_and(|v| v.is_prerelease());
    if !is_newer(latest, app_version) || (pre(latest) && !pre(app_version)) {
        return Ok(UpdateStep::Latest);
    }
    let text = |key: &str| info.get(key).and_then(Value::as_str).map(str::to_string);
    let refused = match row {
        Row::Server => (info.get("canInstall") != Some(&Value::Bool(true))).then(|| text("reason").or_else(|| text("appReason")).unwrap_or_else(|| t(lang, "mac.update.cannot_install").to_string())),
        Row::AppOnly => (!info.get("app").is_some_and(Value::is_object)).then(|| text("appReason").unwrap_or_else(|| t(lang, "mac.update.no_app_asset").to_string())),
    };
    Ok(refused.map_or_else(|| UpdateStep::Offer(latest.to_string()), UpdateStep::Refuse))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn port_prefers_env_then_config_then_default_and_rejects_bad_values() {
        let port = |env: Option<&str>, config: Option<&str>| port(env, config, Lang::Ko);
        assert_eq!(port(Some("5000"), Some(r#"{"port":6000}"#)), Ok(5000));
        assert_eq!(port(None, Some(r#"{"port":6000}"#)), Ok(6000));
        assert_eq!(port(None, Some(r#"{"port":"6001"}"#)), Ok(6001));
        assert_eq!(port(None, Some(r#"{"port":null}"#)), Ok(4747));
        assert_eq!(port(None, Some("not json")), Ok(4747));
        assert_eq!(port(None, None), Ok(4747));
        assert_eq!(port(Some(" 0x10 "), None), Ok(16), "서버처럼 16진 접두를 읽는다");
        assert_eq!(port(Some("1e3"), None), Ok(1000));
        assert_eq!(port(None, Some(r#"{"port":"0x1F90"}"#)), Ok(8080));
        for bad in ["", "  ", "0", "0x", "0xZZ", "65536", "47.5", "abc", "NaN", "inf", "Infinity", "-1", "4747px"] {
            assert!(port(Some(bad), None).is_err(), "{bad:?}");
        }
        assert!(port(None, Some(r#"{"port":true}"#)).is_err());
        assert!(port(None, Some(r#"{"port":70000}"#)).is_err());
        assert_eq!(super::port(Some("0"), None, Lang::En), Err(t(Lang::En, "mac.port_error").to_string()), "오류는 고른 언어로");
    }

    #[test]
    fn docent_home_defaults_under_home() {
        assert_eq!(docent_home(None, Path::new("/h")), PathBuf::from("/h/.docent"));
        assert_eq!(docent_home(Some("/s".into()), Path::new("/h")), PathBuf::from("/s"));
    }

    #[test]
    fn health_needs_our_app_name_and_an_xyz_version() {
        let ok = health(r#"{"app":"vibecoder-docent","version":"0.37.0","pid":42}"#).unwrap();
        assert_eq!((ok.version.as_str(), ok.pid, ok.language), ("0.37.0", Some(42), None));
        assert!(health(r#"{"app":"vibecoder-docent","version":"9.9.9"}"#).is_some_and(|h| h.pid.is_none()));
        let language = |tag: &str| health(&format!(r#"{{"app":"vibecoder-docent","version":"1.0.0","language":"{tag}"}}"#)).unwrap().language;
        assert_eq!((language("zh-CN"), language("en"), language("fr")), (Some(Lang::ZhCn), Some(Lang::En), None), "세 값만 언어로 읽는다");
        for bad in [
            r#"{"app":"other","version":"0.38.4"}"#,
            r#"{"app":"vibecoder-docent","version":"0.38"}"#,
            r#"{"app":"vibecoder-docent","version":"0.38.4-beta"}"#,
            r#"{"app":"vibecoder-docent","version":"0.38.4.1"}"#,
            r#"{"app":"vibecoder-docent","version":"v0.38.4"}"#,
            r#"{"app":"vibecoder-docent","version":38}"#,
            r#"{"app":"vibecoder-docent"}"#,
            "<html>",
        ] {
            assert!(health(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn newer_compares_numbers_not_text() {
        assert!(is_newer("0.39.0", "0.38.4"));
        assert!(is_newer("0.38.10", "0.38.9"));
        assert!(!is_newer("0.38.4", "0.38.4"));
        assert!(!is_newer("0.38.3", "0.38.4"));
        assert!(!is_newer("garbage", "0.38.4"));
        assert_eq!(version_note("0.38.4", "0.38.4", Lang::Ko), None);
        assert_eq!(version_note("0.37.0", "0.38.4", Lang::Ko).as_deref(), Some("서버 v0.37.0, 앱 v0.38.4"));
        assert_eq!(version_note("0.37.0", "0.38.4", Lang::En).as_deref(), Some("Server v0.37.0, app v0.38.4"));
    }

    #[test]
    fn zoom_steps_by_a_tenth_within_bounds() {
        assert_eq!(zoom(1.0, Zoom::In), 1.1);
        assert_eq!(zoom(1.1, Zoom::Out), 1.0);
        assert_eq!(zoom(0.5, Zoom::Out), 0.5);
        assert_eq!(zoom(3.0, Zoom::In), 3.0);
        assert_eq!(zoom(2.3, Zoom::Reset), 1.0);
    }

    #[test]
    fn navigation_allows_the_server_origin_hands_credential_free_https_to_the_browser_and_denies_the_rest() {
        let app = u("http://127.0.0.1:4747/");
        assert_eq!(navigation(&app, &u("http://127.0.0.1:4747/sessions?x=1#y")), Nav::Allow);
        // URL 표준이 같은 주소로 고쳐 읽는 꼴은 같은 서버다(스킴 대문자, 끝 점, 줄인 IPv4).
        for same in ["HTTP://127.0.0.1:4747/", "http://127.0.0.1.:4747/", "http://127.1:4747/"] {
            assert_eq!(navigation(&app, &u(same)), Nav::Allow, "{same}");
        }
        // 포트 자리에 글자가 붙은 주소는 파싱부터 안 돼 판정에 오지 않는다.
        assert!(Url::parse("http://127.0.0.1:4747.evil.com/").is_err());
        for browser in ["https://github.com/singandmong/vibecoder-docent", "https://example.com/", "https://127.0.0.1:4747/"] {
            assert_eq!(navigation(&app, &u(browser)), Nav::Browser, "{browser}");
        }
        for bad in [
            "http://127.0.0.1:4748/",
            "http://localhost:4747/",
            "http://example.com/",
            "http://user:pw@127.0.0.1:4747/",
            "http://user@127.0.0.1:4747/",
            "https://user:pw@example.com/",
            "https://user@example.com/",
            "file:///etc/passwd",
            "file:///Applications",
            "data:text/html,hi",
            "about:blank",
            "mailto:a@b.c",
            "javascript:alert(1)",
            "blob:http://127.0.0.1:4747/0b6f6c4e-8d7d-4f3a-9a52-1d0c3b2a1f00",
            "http://[::1]:4747/",
            "http://127.0.0.1:4747@evil.com/",
        ] {
            assert_eq!(navigation(&app, &u(bad)), Nav::Deny, "{bad}");
        }
    }

    #[test]
    fn row_one_only_when_the_server_runs_inside_this_app_bundle() {
        let app = Path::new("/Applications/Vibecoder Docent.app/Contents/MacOS/docent-app");
        let mine = Path::new("/Applications/Vibecoder Docent.app/Contents/MacOS/docent");
        let other = Path::new("/Users/q/Downloads/Vibecoder Docent.app/Contents/MacOS/docent");
        let local = Path::new("/Users/q/.local/bin/docent");
        let update_row = |server: Option<&Path>, app: &Path| update_row(server, app, Lang::Ko);
        assert_eq!(update_row(Some(mine), app), Ok(Row::Server));
        assert_eq!(update_row(Some(other), app), Ok(Row::AppOnly));
        assert_eq!(update_row(Some(local), app), Ok(Row::AppOnly));
        assert_eq!(update_row(None, app), Ok(Row::AppOnly));
        assert_eq!(update_row(Some(mine), Path::new("/repo/target/debug/docent-app")), Err(t(Lang::Ko, "mac.update.dev")));
        assert_eq!(bundle_of(Path::new("/x/Foo.app/Contents/Resources/docent")), None);
    }

    #[test]
    fn update_step_reads_the_fields_of_its_row() {
        let step = |info: &Value, version: &str, row: &Row| update_step(info, version, row, Lang::Ko);
        let ok_server = json!({"latest":"0.39.0","canInstall":true,"app":{"url":"u","sha256":"s"}});
        assert_eq!(step(&ok_server, "0.38.4", &Row::Server), Ok(UpdateStep::Offer("0.39.0".into())));
        assert_eq!(step(&ok_server, "0.39.0", &Row::Server), Ok(UpdateStep::Latest));
        // 서버가 새 버전이어도 앱 버전으로 본다.
        assert_eq!(step(&json!({"latest":"0.39.0","current":"0.39.0"}), "0.38.4", &Row::AppOnly), Ok(UpdateStep::Refuse(t(Lang::Ko, "mac.update.no_app_asset").into())));

        let refused = json!({"latest":"0.39.0","canInstall":false,"reason":"폴더에 쓸 수 없어요","app":{"url":"u","sha256":"s"}});
        assert_eq!(step(&refused, "0.38.4", &Row::Server), Ok(UpdateStep::Refuse("폴더에 쓸 수 없어요".into())));
        // 행 3 은 서버 실행 파일의 canInstall 과 무관하다.
        assert_eq!(step(&refused, "0.38.4", &Row::AppOnly), Ok(UpdateStep::Offer("0.39.0".into())));

        let no_dmg = json!({"latest":"0.39.0","canInstall":false,"appReason":"이 Mac 에 맞는 앱 파일이 아니에요"});
        assert_eq!(step(&no_dmg, "0.38.4", &Row::Server), Ok(UpdateStep::Refuse("이 Mac 에 맞는 앱 파일이 아니에요".into())));
        assert_eq!(step(&no_dmg, "0.38.4", &Row::AppOnly), Ok(UpdateStep::Refuse("이 Mac 에 맞는 앱 파일이 아니에요".into())));
        assert_eq!(step(&json!({"latest":"0.39.0"}), "0.38.4", &Row::Server), Ok(UpdateStep::Refuse(t(Lang::Ko, "mac.update.cannot_install").into())));
        assert_eq!(update_step(&json!({"latest":"0.39.0"}), "0.38.4", &Row::Server, Lang::ZhCn), Ok(UpdateStep::Refuse(t(Lang::ZhCn, "mac.update.cannot_install").into())));
        assert!(step(&json!({"error":"x"}), "0.38.4", &Row::Server).is_err());
        // 시험판 앱은 더 새 시험판을 제안받고, 정식 앱은 시험판을 제안받지 않는다.
        let rc = json!({"latest":"1.0.0-rc.6","canInstall":true});
        assert_eq!(step(&rc, "1.0.0-rc.5", &Row::Server), Ok(UpdateStep::Offer("1.0.0-rc.6".into())));
        assert_eq!(step(&json!({"latest":"1.0.1-rc.1","canInstall":true}), "1.0.0", &Row::Server), Ok(UpdateStep::Latest));
    }
}

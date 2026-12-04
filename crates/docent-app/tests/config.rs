//! 설정 정적 시험(P5 계약 3): 원격 페이지에 IPC 가 열리지 않는다. `withGlobalTauri` 꺼짐, capability 없음, 앱 명령 없음.
use std::fs;
use std::path::Path;

use serde_json::Value;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

#[test]
fn config_keeps_tauri_globals_off_and_grants_no_capability() {
    let conf: Value = serde_json::from_str(&fs::read_to_string(Path::new(ROOT).join("tauri.conf.json")).unwrap()).unwrap();
    assert_eq!(conf["app"]["withGlobalTauri"], Value::Bool(false));
    assert_eq!(conf["app"]["security"]["capabilities"], serde_json::json!([]));
    assert_eq!(conf["app"]["windows"], serde_json::json!([]), "창은 코드로 만든다(창 보안 처리기를 붙이려고)");
    assert_eq!(conf["identifier"], "com.vibecoder.docent");
    assert_eq!(conf["bundle"]["macOS"]["minimumSystemVersion"], "14.5");
    assert!(!conf.to_string().contains("remote"), "원격 출처 IPC 설정이 있으면 안 된다");
    let caps = Path::new(ROOT).join("capabilities");
    assert!(!caps.exists() || fs::read_dir(&caps).unwrap().next().is_none(), "capability 파일이 없어야 한다");
}

#[test]
fn sources_register_no_app_commands_and_no_opener_link_script() {
    let needle = ["invoke", "_handler"].concat();
    let mut all = String::new();
    for entry in fs::read_dir(Path::new(ROOT).join("src")).unwrap() {
        let path = entry.unwrap().path();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&needle), "{} 에 앱 명령이 있다", path.display());
        all.push_str(&text);
    }
    // opener 의 기본 링크 스크립트는 막힌 invoke 를 불러 target=_blank 링크를 죽인다.
    assert!(all.contains("open_js_links_on_click(false)"), "opener 링크 스크립트를 꺼야 한다");
    assert!(!all.contains("tauri_plugin_opener::init()"), "opener 기본 초기화는 링크 스크립트를 켠다");
}

/// dialog 플러그인은 `window.alert`·`confirm` 을 자기 것으로 바꾼다(막힌 invoke). 웹이 이를 쓰지 않음을 지킨다.
#[test]
fn web_uses_no_alert_or_confirm() {
    let web = Path::new(ROOT).join("../../app");
    let mut checked = 0;
    let mut dirs = vec![web];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if !path.extension().is_some_and(|e| e == "html" || e == "mjs" || e == "jsx") {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            for call in ["alert(", "confirm("] {
                let hit = text.match_indices(call).any(|(i, _)| !text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$'));
                assert!(!hit, "{} 에 {call} 가 있다", path.display());
            }
            checked += 1;
        }
    }
    assert!(checked > 0, "웹 파일을 찾지 못했다");
}

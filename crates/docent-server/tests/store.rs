//! 저장소의 디스크 계약(계획 §3.5): 모르는 필드 보존, 출력 모양, 원자 교체, 깨진 파일 보존, 요청 수명.
use docent_core::ask_request::request_signature;
use docent_core::js::{JsValue, parse, stringify};
use docent_server::error::Error;
use docent_server::jv::{object, s};
use docent_server::store::{Begun, Settled, Store};

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("state"));
    (dir, store)
}

async fn write_state(store: &Store, text: &str) {
    tokio::fs::create_dir_all(store.home()).await.unwrap();
    tokio::fs::write(store.home().join("learning.json"), text).await.unwrap();
}

async fn learning_text(store: &Store) -> String {
    tokio::fs::read_to_string(store.home().join("learning.json")).await.unwrap()
}

const OLD: &str = r#"{"version":1,"top":{"keep":[1,{"a":null}]},"profiles":[{"id":"default","name":"기본","defaultDifficulty":"NORMAL","domainDifficulties":{},"extra":7}],"items":[],"records":[],"requests":{}}"#;

#[tokio::test]
async fn unknown_fields_survive_and_old_profiles_stay_on() {
    let (_dir, store) = store();
    write_state(&store, OLD).await;
    // 읽기만으로는 파일을 바꾸지 않는다. 읽을 때 옛 프로필은 autoExplain 이 켜진 채다(ADR 0063).
    assert_eq!(store.read_state().await.unwrap().get("profiles").as_array().unwrap()[0].get("autoExplain"), &JsValue::Bool(true));
    assert_eq!(learning_text(&store).await, OLD);
    store.set_session_pref(&s("default"), &s("s1"), &parse(r#"{"name":"이름"}"#).unwrap()).await.unwrap();
    let text = learning_text(&store).await;
    assert!(text.ends_with("}\n") && !text.ends_with("\n\n") && !text[..text.len() - 1].contains('\n'), "compact + LF");
    assert!(text.contains(r#""top":{"keep":[1,{"a":null}]}"#) && text.contains(r#""extra":7"#), "{text}");
    assert!(text.contains(r#""sessionPrefs":[{"profileId":"default","sessionId":"s1","name":"이름"}]"#), "{text}");
}

#[cfg(unix)]
#[tokio::test]
async fn files_are_0600_and_no_temp_files_remain() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, store) = store();
    store.set_favorite(&s("default"), "s1", None, true).await.unwrap();
    store.save_config(&object([("peers", object([]))])).await.unwrap();
    let mut names = Vec::new();
    let mut entries = tokio::fs::read_dir(store.home()).await.unwrap();
    while let Some(e) = entries.next_entry().await.unwrap() {
        assert_eq!(e.metadata().await.unwrap().permissions().mode() & 0o777, 0o600, "{:?}", e.file_name());
        names.push(e.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    assert_eq!(names, ["config.json", "learning.json"]);
}

#[tokio::test]
async fn broken_learning_file_fails_loudly_and_is_never_overwritten() {
    let (_dir, store) = store();
    for broken in ["{not json", r#"{"version":2,"profiles":[],"items":[],"records":[],"requests":{}}"#, r#"{"version":1,"profiles":[{"id":"x"}],"items":[],"records":[],"requests":{}}"#] {
        write_state(&store, broken).await;
        assert_eq!(store.read_state().await.unwrap_err().status, 500, "{broken}");
        assert_eq!(store.set_favorite(&s("default"), "s", None, true).await.unwrap_err().status, 500);
        assert_eq!(store.history(None, &s("default")).await.unwrap_err().status, 500);
        assert_eq!(learning_text(&store).await, broken, "left untouched");
    }
}

#[tokio::test]
async fn failed_change_does_not_touch_the_file() {
    let (_dir, store) = store();
    write_state(&store, OLD).await;
    let before = learning_text(&store).await;
    let err = store.update_state::<()>(|_| Err(Error::new(409, "no"))).await.unwrap_err();
    assert_eq!(err.status, 409);
    assert_eq!(store.set_favorite(&s("nobody"), "s", None, true).await.unwrap_err().status, 404);
    assert_eq!(learning_text(&store).await, before);
}

#[tokio::test]
async fn concurrent_changes_are_applied_one_after_another() {
    let (_dir, store) = store();
    let store = std::sync::Arc::new(store);
    let tasks: Vec<_> = (0..16)
        .map(|i| {
            let store = store.clone();
            tokio::spawn(async move { store.set_session_pref(&s("default"), &s(&format!("s{i}")), &parse(r#"{"pinned":true}"#).unwrap()).await.unwrap() })
        })
        .collect();
    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(store.session_prefs(&s("default")).await.unwrap().len(), 16);
}

#[tokio::test]
async fn config_is_two_space_lf_and_falls_back_to_defaults() {
    let (_dir, store) = store();
    assert_eq!(stringify(&store.config().await).unwrap(), "{}");
    tokio::fs::create_dir_all(store.home()).await.unwrap();
    let path = store.home().join("config.json");
    tokio::fs::write(&path, "{broken").await.unwrap();
    assert_eq!(stringify(&store.config().await).unwrap(), "{}", "broken config falls back");
    tokio::fs::write(&path, r#"{"telegram":{"owner":1},"legacy":[]}"#).await.unwrap();
    store.save_config(&parse(r#"{"tailscale":false,"peers":{"a":"http://x"}}"#).unwrap()).await.unwrap();
    let text = tokio::fs::read_to_string(&path).await.unwrap();
    assert_eq!(text, "{\n  \"telegram\": {\n    \"owner\": 1\n  },\n  \"legacy\": [],\n  \"tailscale\": false,\n  \"peers\": {\n    \"a\": \"http://x\"\n  }\n}\n");
}

#[tokio::test]
async fn answers_that_equal_their_record_are_folded_on_read_but_kept_when_different() {
    let (_dir, store) = store();
    let state = r#"{"version":1,"profiles":[{"id":"default","name":"기본","defaultDifficulty":"NORMAL","domainDifficulties":{}}],
      "items":[{"id":"i","profileId":"default","explanations":[{"recordId":"r","ts":"t1","question":"other","note":1}],"evidence":[{"id":"e"}],"lastSeen":"x"}],
      "records":[{"recordId":"r","profileId":"default","ts":"t1","question":"Q","answer":{"raw":"A","citations":[{"id":"e"}]}}],
      "requests":{"default:a":{"state":"complete","recordId":"r","answer":{"raw":"A","citations":[{"id":"e"}]}},"default:b":{"state":"complete","answer":{"raw":"A2"}}}}"#;
    write_state(&store, state).await;
    let read = store.read_state().await.unwrap();
    assert_eq!(stringify(read.get("requests")).unwrap(), r#"{"default:a":{"state":"complete","recordId":"r"},"default:b":{"state":"complete","answer":{"raw":"A2"}}}"#);
    // ts 는 같아 접히고, question 은 달라 남는다. 마지막 설명의 근거와 같은 item.evidence 도 접힌다.
    assert_eq!(stringify(read.get("items")).unwrap(), r#"[{"id":"i","profileId":"default","explanations":[{"recordId":"r","question":"other","note":1}],"lastSeen":"x"}]"#);
}

#[tokio::test]
async fn request_lifecycle_never_reruns_a_started_request() {
    let (_dir, store) = store();
    let profile = s("default");
    let id = s("req-1");
    let signature = request_signature(&parse(r#"{"q":"왜?"}"#).unwrap());
    assert_eq!(store.stored_request(&profile, &id, &signature).await.unwrap(), None);
    let Begun::Request(request) = store.begin_request(&profile, &id, &signature).await.unwrap() else { panic!("new request") };
    // 같은 ID 를 다른 질문에 쓰면 409, 같은 질문은 중단된 이전 실행처럼 자동 재실행하지 않는다.
    assert_eq!(store.begin_request(&profile, &id, "other").await.unwrap_err().status, 409);
    let Begun::Settled(Settled::Error(e)) = store.begin_request(&profile, &id, &signature).await.unwrap() else { panic!("pending") };
    assert_eq!(e.status, 409);
    let context = parse(r#"{"source":{"sessionId":"s1","fingerprint":"fp"},"question":"왜?","auto":false}"#).unwrap();
    let done = store.complete_answer(&request, &context, &parse(r#"{"raw":"답","difficulty":"NORMAL"}"#).unwrap(), &object([])).await.unwrap();
    let recorded = done.get("response").get("recordId").clone();
    let Some(Settled::Answer(answer)) = store.stored_request(&profile, &id, &signature).await.unwrap() else { panic!("complete") };
    assert_eq!(answer.get("recordId"), &recorded);
    assert_eq!(answer.get("learning").get("classification"), &s("pending"));
    // 완료한 요청의 답은 문답 기록 하나만 갖는다(요청에는 recordId 만).
    let state = store.read_state().await.unwrap();
    assert_eq!(state.get("records").as_array().unwrap().len(), 1);
    assert_eq!(store.history(Some("s1"), &profile).await.unwrap().len(), 1);
    // 실패와 중단은 기록으로 남는다.
    let Begun::Request(failed) = store.begin_request(&profile, &s("req-2"), "sig").await.unwrap() else { panic!() };
    store.settle_request(&failed, &Error::new(502, "모델 오류"), false).await.unwrap();
    let Some(Settled::Error(e)) = store.stored_request(&profile, &s("req-2"), "sig").await.unwrap() else { panic!() };
    assert_eq!((e.status, e.message.as_str()), (502, "모델 오류"));
    let Begun::Request(stopped) = store.begin_request(&profile, &s("req-3"), "sig").await.unwrap() else { panic!() };
    store.settle_request(&stopped, &Error::new(500, "x"), true).await.unwrap();
    assert!(matches!(store.stored_request(&profile, &s("req-3"), "sig").await.unwrap(), Some(Settled::Cancelled(_))));
    assert_eq!(store.begin_request(&profile, &s(&" ".repeat(3)), "sig").await.unwrap_err().status, 400);
}

/// 언어, peers, 텔레그램 주인을 동시에 저장해도 셋 다 남는다(config 잠금 안에서 읽고 고치고 쓴다). 처음 정하기는 이미 있는 언어를 바꾸지 않는다.
#[tokio::test]
async fn concurrent_config_writes_keep_every_field() {
    use docent_core::i18n::Lang;
    let (_dir, store) = store();
    let store = std::sync::Arc::new(store);
    let mut tasks = Vec::new();
    for i in 0..10 {
        let (a, b, c) = (store.clone(), store.clone(), store.clone());
        tasks.push(tokio::spawn(async move { a.set_language(if i % 2 == 0 { Lang::En } else { Lang::ZhCn }).await.unwrap() }));
        tasks.push(tokio::spawn(async move { b.save_config(&object([("peers", object([("book", s("http://b"))]))])).await.map(drop).unwrap() }));
        tasks.push(tokio::spawn(async move {
            c.update_config(|config| {
                let mut telegram = docent_server::jv::spread(config.get("telegram").unwrap_or(&JsValue::Undefined));
                telegram.set("owner", JsValue::Number(f64::from(i)));
                config.set("telegram", JsValue::Object(telegram));
            })
            .await
            .map(drop)
            .unwrap()
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    let config = store.config().await;
    assert!(config.get("language").as_str().is_some() && config.get("peers").get("book") == &s("http://b") && matches!(config.get("telegram").get("owner"), JsValue::Number(_)), "{config:?}");
    assert_eq!(Lang::parse(&config.get("language").as_str().unwrap().to_utf8_lossy()), Some(store.lang()));
    assert_eq!(store.ensure_language(|| Some("ko-KR".into())).await.unwrap(), store.lang(), "이미 정한 언어는 그대로");
}

/// 처음 정하기: 기존 사용자(`learning.json`)는 ko, 새 설치는 OS 언어, 번체는 en. 정한 값을 써 두어 다음 시작에도 같다.
#[tokio::test]
async fn first_start_decides_the_language_once() {
    use docent_core::i18n::Lang;
    for (existing, os, want) in [(true, Some("en-US"), Lang::Ko), (false, Some("zh-Hans-CN"), Lang::ZhCn), (false, Some("zh-TW"), Lang::En), (false, None, Lang::En)] {
        let (_dir, store) = store();
        if existing {
            write_state(&store, OLD).await;
        }
        assert_eq!(store.ensure_language(|| os.map(str::to_string)).await.unwrap(), want);
        assert_eq!((store.lang(), Store::new(store.home().to_path_buf()).lang()), (want, want));
        assert_eq!(store.ensure_language(|| Some("ko".into())).await.unwrap(), want);
    }
}

/// `quiesce` 는 config 쓰기도 기다린다. 잡고 있는 동안 새 config 쓰기가 시작되지 않는다.
#[tokio::test]
async fn quiesce_holds_config_writes() {
    let (_dir, store) = store();
    let store = std::sync::Arc::new(store);
    let writes = store.quiesce().await;
    let writer = store.clone();
    let pending = tokio::spawn(async move { writer.save_config(&object([("tailscale", JsValue::Bool(true))])).await.map(drop) });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!pending.is_finished() && !store.home().join("config.json").exists());
    drop(writes);
    pending.await.unwrap().unwrap();
    assert_eq!(store.config().await.get("tailscale"), &JsValue::Bool(true));
}

#[cfg(unix)]
#[tokio::test]
async fn update_config_refuses_unreadable_config_and_keeps_bytes() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, r#"{"host":"x"}"#).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let store = docent_server::store::Store::new(dir.path().to_path_buf());
    assert!(store.update_config(|_| {}).await.is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"host":"x"}"#);
}

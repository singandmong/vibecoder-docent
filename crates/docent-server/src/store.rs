//! 문답·요청 기록 module (`app/store.mjs`, ADR 0052). 프로필마다 문답과 설명 요청의 상태를 `learning.json` 에 원자적으로 저장한다.
//! 디스크 파일은 `JsValue` 로 읽고 쓴다. 모르는 필드와 키 순서를 그대로 보존하고, 출력은 JS 의 `JSON.stringify` 와 바이트가 같다(계획 §3.5).
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use docent_core::ask_request::{Focus, request_key};
use docent_core::i18n::{Lang, configured_language, initial_language, t, t_with};
use docent_core::js::{JsObject, JsStr, JsValue, locale_compare_root, parse, stringify, stringify_indent};
use docent_core::thread::{thread_key, thread_text, with_threads};
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use crate::error::{Error, Result};
use crate::jv::{self, arr, deep_equal, delete, is_str, now_iso, object, s, set, set_default, string_of, string_or_empty};

const STATE_FILE: &str = "learning.json";
const LEGACY_FILE: &str = "questions.jsonl";
const CONFIG_FILE: &str = "config.json";

pub struct Store {
    home: PathBuf,
    /// 모든 변경을 한 줄로 세운다(0.x 의 `writes` 약속 사슬).
    writes: Mutex<()>,
    /// `config.json` 쓰기를 한 줄로 세운다. 잡는 순서는 늘 `writes` 다음이다(ADR 0095 1절).
    config_lock: Mutex<()>,
    /// 지금 언어(`config.json` 의 `language` 사본). 정본은 파일이고 바꿀 때 둘을 함께 고친다.
    lang: AtomicU8,
    run_id: String,
}

/// 아직 파일이 없을 때의 상태. 기본 프로필 이름은 처음 쓰는 언어로 정해지고, 저장된 뒤에는 기록이라 바꾸지 않는다(ADR 0095 4절).
fn empty_state(lang: Lang) -> JsValue {
    object([
        ("version", JsValue::Number(1.0)),
        (
            "profiles",
            arr(vec![object([
                ("id", s("default")),
                ("name", s(t(lang, "server.store.default_profile"))),
                ("defaultDifficulty", s("NORMAL")),
                ("domainDifficulties", object([])),
                ("model", JsValue::Null),
                ("modelScope", JsValue::Null),
                ("autoExplain", JsValue::Bool(false)),
                ("codeContext", JsValue::Bool(true)),
            ])]),
        ),
        ("items", arr(vec![])),
        ("records", arr(vec![])),
        ("requests", object([])),
    ])
}

/// Windows 에서 백신, 인덱서나 방금 읽은 핸들이 파일을 잠시 잡고 있는 오류인가. POSIX 에서는 늘 거짓.
pub fn locked(e: &io::Error) -> bool {
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_BUSY
    const LOCKED: [i32; 4] = [5, 32, 33, 170];
    cfg!(windows) && (e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error().is_some_and(|c| LOCKED.contains(&c)))
}

/// 임시 파일로 원본을 바꾼다. Windows 는 대상 파일이 잠시 잠겨 있으면 rename 이 실패한다.
/// 잠금은 곧 풀리므로 짧게 다시 시도한다. 다른 오류와 POSIX 에서는 첫 실패를 그대로 돌려준다 (ADR 0062).
async fn replace_file(temp: &Path, target: &Path) -> io::Result<()> {
    let mut attempt = 0u64;
    loop {
        match fs::rename(temp, target).await {
            Err(e) if attempt < 20 && locked(&e) => {
                tokio::time::sleep(Duration::from_millis(10 + attempt * 10)).await;
                attempt += 1;
            }
            other => return other,
        }
    }
}

/// 파일을 읽는다. Windows 의 잠깐 잠금은 `replace_file` 과 같이 짧게 다시 시도한다.
pub(crate) async fn read_retrying(path: &Path) -> io::Result<Vec<u8>> {
    let mut attempt = 0u64;
    loop {
        match fs::read(path).await {
            Err(e) if attempt < 20 && locked(&e) => {
                tokio::time::sleep(Duration::from_millis(10 + attempt * 10)).await;
                attempt += 1;
            }
            other => return other,
        }
    }
}

/// `config.json` 글을 객체로. 비었거나 깨졌으면 `{}`.
fn parse_config(text: &str) -> JsValue {
    if text.trim().is_empty() {
        return object([]);
    }
    match parse(text) {
        Ok(value) if value.as_object().is_some() => value,
        Ok(_) => object([]),
        Err(e) => {
            eprintln!("docent: config.json 을 읽지 못했어요 ({e}). 무시하고 계속해요.");
            object([])
        }
    }
}

/// 같은 폴더의 임시 파일(0600)에 쓰고 fsync 한 뒤 바꿔 끼운다. 읽는 쪽은 반쯤 쓴 파일을 보지 않는다. 실패하면 임시 파일을 지운다.
pub async fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).await?;
    }
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{}.{}.tmp", std::process::id(), uuid::Uuid::new_v4()));
    let temp = PathBuf::from(name);
    let result = async {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&temp).await?;
        file.write_all(bytes).await?;
        file.sync_all().await?;
        drop(file);
        replace_file(&temp, path).await
    }
    .await;
    if result.is_err() {
        let _ = fs::remove_file(&temp).await;
    }
    result
}

/// 저장 상태 안의 프로필 자리. 없으면 404, 비었으면 400.
fn profile_index(state: &JsValue, id: &JsValue, lang: Lang) -> Result<usize> {
    if id.as_str().is_none_or(|v| v.is_empty()) {
        return Err(Error::new(400, t(lang, "server.store.profile_required")));
    }
    state
        .get("profiles")
        .as_array()
        .and_then(|list| list.iter().position(|p| jv::strict_eq(p.get("id"), id)))
        .ok_or_else(|| Error::new(404, t(lang, "server.store.profile_missing")))
}

/// 자세히 쓴 글이 이미 있는 답인가.
pub(crate) fn has_details(answer: &JsValue) -> bool {
    answer.get("details").as_array().is_some_and(|list| !list.is_empty())
}

pub fn profile_from<'a>(state: &'a JsValue, id: &JsValue, lang: Lang) -> Result<&'a JsValue> {
    let at = profile_index(state, id, lang)?;
    Ok(&state.get("profiles").as_array().expect("validated profiles")[at])
}

pub fn profile_mut<'a>(state: &'a mut JsValue, id: &JsValue, lang: Lang) -> Result<&'a mut JsValue> {
    let at = profile_index(state, id, lang)?;
    Ok(&mut state.get_mut("profiles").and_then(JsValue::as_array_mut).expect("validated profiles")[at])
}

/// 읽은 상태의 모양을 확인하고 옛 파일을 바로잡는다. 깨졌으면 시끄럽게 실패하고 파일은 건드리지 않는다.
fn parse_state(text: &str, lang: Lang) -> Result<JsValue> {
    let mut state = parse(text)?;
    let valid = matches!(state.get("version"), JsValue::Number(n) if *n == 1.0)
        && state.get("profiles").as_array().is_some_and(|list| list.iter().any(|p| is_str(p.get("id"), "default")))
        && state.get("items").as_array().is_some()
        && state.get("records").as_array().is_some()
        && state.get("requests").as_object().is_some();
    if !valid {
        return Err(Error::internal(t(lang, "server.store.state_invalid")));
    }
    // autoExplain 이 없는 프로필은 0.24 전에 만든 것이다. 그때 기본값이 켜짐이었으니 켜진 채로 둔다 (ADR 0063).
    if let Some(profiles) = state.get_mut("profiles").and_then(JsValue::as_array_mut) {
        for profile in profiles {
            set_default(profile, "model", JsValue::Null);
            set_default(profile, "modelScope", JsValue::Null);
            set_default(profile, "autoExplain", JsValue::Bool(true));
            // 코드 맥락(ADR 0094 2절)은 기본 켬. 이전에 만든 프로필도 켜진 채로 읽는다.
            set_default(profile, "codeContext", JsValue::Bool(true));
        }
    }
    compact_answer_copies(&mut state)?;
    Ok(state)
}

/// 이전 v1의 동일한 복사본만 접는다. 참조 원본이 없거나 내용이 다르면 보존한다.
fn compact_answer_copies(state: &mut JsValue) -> Result<()> {
    let take = |state: &mut JsValue, key: &str| std::mem::take(state.get_mut(key).expect("validated state"));
    let mut requests = take(state, "requests");
    let mut items = take(state, "items");
    let outcome = compact_with(state.get("records"), &mut requests, &mut items);
    *state.get_mut("requests").expect("validated state") = requests;
    *state.get_mut("items").expect("validated state") = items;
    outcome
}

fn compact_with(records: &JsValue, requests: &mut JsValue, items: &mut JsValue) -> Result<()> {
    let key_of = |profile: &str, record_id: &JsValue| format!("{profile}:{}", string_of(record_id));
    let mut index: HashMap<String, &JsValue> = HashMap::new();
    for record in records.as_array().into_iter().flatten() {
        index.insert(key_of(&string_of(record.get("profileId")), record.get("recordId").or(record.get("id"))), record);
    }
    for (key, request) in requests.as_object_mut().into_iter().flat_map(JsObject::iter_mut) {
        let profile_id = if request.get("profileId").is_nullish() {
            // `key.slice(0, key.indexOf(":"))`. 콜론이 없으면 indexOf 가 -1 이라 마지막 글자 하나를 뗀다.
            let units = key.units();
            let end = units.iter().position(|&u| u == u16::from(b':')).unwrap_or(units.len().saturating_sub(1));
            JsStr::from_units(units[..end].to_vec()).to_utf8_lossy()
        } else {
            string_of(request.get("profileId"))
        };
        let record_id = request.get("recordId").or(request.get("answer").get("recordId")).clone();
        let Some(record) = index.get(&key_of(&profile_id, &record_id)) else { continue };
        if record.get("answer").truthy() && request.get("answer").truthy() && deep_equal(request.get("answer"), record.get("answer")) {
            set(request, "recordId", record_id);
            delete(request, "answer");
        }
    }
    for item in items.as_array_mut().into_iter().flatten() {
        let profile_id = string_of(item.get("profileId"));
        let Some(explanations) = item.get_mut("explanations").and_then(JsValue::as_array_mut) else {
            return Err(Error::internal("item.explanations is not iterable"));
        };
        for explanation in explanations.iter_mut() {
            let Some(record) = index.get(&key_of(&profile_id, explanation.get("recordId"))) else { continue };
            let answer = record.get("answer");
            if !answer.truthy() {
                continue;
            }
            let shared = [
                ("sessionId", record.get("sessionId")),
                ("ts", record.get("ts")),
                ("question", record.get("question")),
                ("explanation", answer.get("raw")),
                ("difficulty", answer.get("difficulty")),
                ("evidence", answer.get("citations")),
                ("auto", record.get("auto")),
                ("sourceFingerprint", record.get("sourceFingerprint")),
            ];
            for (field, value) in shared {
                // `Object.hasOwn(explanation, field) && isDeepStrictEqual(...)`
                if explanation.as_object().and_then(|o| o.get(field)).is_some_and(|current| deep_equal(current, value)) {
                    delete(explanation, field);
                }
            }
        }
        let last = item.get("explanations").as_array().and_then(|list| list.last()).map_or(JsValue::Undefined, |e| e.get("recordId").clone());
        if let Some(latest) = index.get(&key_of(&profile_id, &last)) {
            let has_evidence = item.as_object().is_some_and(|o| o.get("evidence").is_some());
            if latest.get("answer").truthy() && has_evidence && deep_equal(item.get("evidence"), latest.get("answer").get("citations")) {
                delete(item, "evidence");
            }
        }
    }
    Ok(())
}

/// 저장 위치와 무관한 문답 식별자. 옛 questions.jsonl 줄은 시각과 세션으로 식별한다.
pub fn row_key(row: &JsValue) -> JsValue {
    let key = row.get("recordId").or(row.get("id"));
    if !key.is_nullish() {
        return key.clone();
    }
    JsValue::str(&format!("legacy:{}\n{}", string_of(row.get("ts")), string_of(row.get("sessionId"))))
}

/// 시작했거나 이미 끝난 요청의 상태.
#[derive(Debug, Clone, PartialEq)]
pub enum Settled {
    Answer(JsValue),
    Error(Error),
    Cancelled(Error),
}

/// 새로 시작한 요청.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub key: String,
    pub signature: String,
    pub profile_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Begun {
    Request(Request),
    Settled(Settled),
}

/// 저장된 요청 결과. 완료는 답, 실패·중단·이전 실행의 미완료는 오류.
fn settled(state: &JsValue, profile_id: &str, stored: &JsValue, signature: &str, lang: Lang) -> Result<Settled> {
    if !is_str(stored.get("signature"), signature) {
        return Err(Error::new(409, t(lang, "server.ask.request_reused")));
    }
    let stored_state = stored.get("state");
    if is_str(stored_state, "complete") {
        let record = state.get("records").as_array().into_iter().flatten().find(|entry| {
            is_str(entry.get("profileId"), profile_id) && jv::strict_eq(entry.get("recordId").or(entry.get("id")), stored.get("recordId"))
        });
        let stored_answer = stored.get("answer");
        let answer = if stored_answer.is_nullish() { record.map_or(stored_answer, |r| r.get("answer")) } else { stored_answer };
        if !answer.truthy() {
            return Err(Error::internal(t(lang, "server.store.answer_missing")));
        }
        return Ok(Settled::Answer(answer.clone()));
    }
    if is_str(stored_state, "failed") {
        let status = match stored.get("status") {
            JsValue::Number(n) if (100.0..=599.0).contains(n) => *n as u16,
            _ => 500,
        };
        return Ok(Settled::Error(Error::new(status, string_or_empty(stored.get("error")))));
    }
    if is_str(stored_state, "cancelled") {
        return Ok(Settled::Cancelled(Error { cancelled: true, ..Error::new(409, t(lang, "server.store.request_cancelled")) }));
    }
    Ok(Settled::Error(Error::new(409, t(lang, "server.store.request_unfinished"))))
}

fn pref_output(entry: &JsValue) -> JsValue {
    let mut out = JsObject::new();
    out.set("sessionId", entry.get("sessionId").clone());
    if entry.get("name").truthy() {
        out.set("name", entry.get("name").clone());
    }
    if entry.get("pinned").truthy() {
        out.set("pinned", JsValue::Bool(true));
    }
    JsValue::Object(out)
}

const PREF_NAME_MAX: usize = 80;

const FOLDER_NAME_MAX: usize = 40;
const FOLDERS_MAX: usize = 50;
const FOLDER_ITEMS_MAX: usize = 500;
const FOLDER_KEY_MAX: usize = 200;

/// 화면에 보낼 폴더(profileId 는 뺀다).
fn folder_output(entry: &JsValue) -> JsValue {
    let mut out = jv::spread(entry);
    out.remove("profileId");
    JsValue::Object(out)
}

/// 앞뒤 공백을 뗀 1~40자 이름.
fn folder_name(name: &JsValue, lang: Lang) -> Result<JsStr> {
    match name {
        JsValue::String(text) => Some(text.trim()),
        _ => None,
    }
    .filter(|n| !n.is_empty() && n.len() <= FOLDER_NAME_MAX)
    .ok_or_else(|| Error::new(400, t_with(lang, "server.store.folder_name", &[("max", &FOLDER_NAME_MAX.to_string())])))
}

/// `state.<field> ??= []` 뒤의 배열.
fn list_mut<'a>(state: &'a mut JsValue, field: &str) -> Result<&'a mut Vec<JsValue>> {
    set_default(state, field, arr(vec![]));
    state.get_mut(field).and_then(JsValue::as_array_mut).ok_or_else(|| Error::internal(format!("state.{field}.push is not a function")))
}

fn list_of<'a>(state: &'a JsValue, field: &str) -> Result<&'a [JsValue]> {
    match state.get(field) {
        v if v.is_nullish() => Ok(&[]),
        JsValue::Array(list) => Ok(list),
        _ => Err(Error::internal(format!("(state.{field} ?? []).filter is not a function"))),
    }
}

/// 지금 언어를 읽는 함수. 요청 밖에서 화면 글을 만드는 곳(세션 목록, 다른 컴퓨터 제공자, 감시 장부)이 저장소 대신 쥔다.
pub type LangOf = std::sync::Arc<dyn Fn() -> Lang + Send + Sync>;

impl Store {
    /// 언어는 `config.json` 의 올바른 `language`, 없으면 ko(서버 시작은 `ensure_language` 로 처음 정한다).
    pub fn new(home: PathBuf) -> Self {
        let lang = configured_language(&home).unwrap_or_default();
        Self { home, writes: Mutex::new(()), config_lock: Mutex::new(()), lang: AtomicU8::new(lang as u8), run_id: uuid::Uuid::new_v4().to_string() }
    }

    /// 지금 언어. 질문마다 읽으므로 바꾸면 바로 다음 설명부터 따른다.
    pub fn lang(&self) -> Lang {
        Lang::ALL[usize::from(self.lang.load(Ordering::SeqCst))]
    }

    /// `lang` 을 부르는 함수(`LangOf`).
    pub fn lang_of(self: &std::sync::Arc<Self>) -> LangOf {
        let store = self.clone();
        std::sync::Arc::new(move || store.lang())
    }

    /// 언어를 바꾼다. 파일에 쓴 뒤 메모리를 고친다.
    pub async fn set_language(&self, lang: Lang) -> Result<()> {
        self.update_config(|config| config.set("language", s(lang.tag()))).await?;
        self.lang.store(lang as u8, Ordering::SeqCst);
        Ok(())
    }

    /// 처음 언어 정하기(ADR 0095 1절)의 서버 쪽. config 에 올바른 값이 없으면 `initial_language` 로 정해 써 넣는다. 이미 있으면 쓰지 않고 OS 언어도 읽지 않는다.
    pub async fn ensure_language(&self, os_language: impl FnOnce() -> Option<String>) -> Result<Lang> {
        let lang = match configured_language(&self.home) {
            Some(lang) => lang,
            None => {
                let os = os_language();
                let mut chosen = Lang::Ko;
                self.update_config(|config| {
                    chosen = Lang::parse(&string_of(config.get("language").unwrap_or(&JsValue::Undefined))).unwrap_or_else(|| initial_language(&self.home, os.as_deref()));
                    config.set("language", s(chosen.tag()));
                })
                .await?;
                chosen
            }
        };
        self.lang.store(lang as u8, Ordering::SeqCst);
        Ok(lang)
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    /// 쓰기 잠금을 잡는다(기록, 그다음 config). 잡고 있는 동안 새 변경이 시작되지 않고 진행 중인 변경은 끝나 있다. 종료 전에 쓰고 있는 파일을 두고 나가지 않으려고 쓴다.
    pub async fn quiesce(&self) -> (tokio::sync::MutexGuard<'_, ()>, tokio::sync::MutexGuard<'_, ()>) {
        let writes = self.writes.lock().await;
        (writes, self.config_lock.lock().await)
    }

    pub async fn read_state(&self) -> Result<JsValue> {
        let bytes = match fs::read(self.home.join(STATE_FILE)).await {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(empty_state(self.lang())),
            Err(e) => return Err(e.into()),
        };
        parse_state(&String::from_utf8_lossy(&bytes), self.lang())
    }

    /// 모든 변경(기록+학습+요청 완료 포함)을 같은 파일에 커밋한다. 실패한 변경은 원본을 건드리지 않는다.
    pub async fn update_state<T>(&self, change: impl FnOnce(&mut JsValue) -> Result<T>) -> Result<T> {
        let _turn = self.writes.lock().await;
        let mut state = self.read_state().await?;
        let result = change(&mut state)?;
        let mut text = stringify(&state).unwrap_or_default();
        text.push('\n');
        write_atomic(&self.home.join(STATE_FILE), text.as_bytes()).await?;
        Ok(result)
    }

    /// 프로필의 문답. `session_id` 가 없으면 모든 세션. 시간순이고 각 문답에 스레드 식별자(`thread`)가 붙는다.
    pub async fn history(&self, session_id: Option<&str>, profile_id: &JsValue) -> Result<Vec<JsValue>> {
        let state = self.read_state().await?;
        profile_from(&state, profile_id, self.lang())?;
        let wanted = |row: &JsValue| session_id.is_none_or(|id| is_str(row.get("sessionId"), id));
        let mut rows: Vec<JsValue> = state
            .get("records")
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| jv::strict_eq(row.get("profileId"), profile_id) && wanted(row))
            .cloned()
            .collect();
        if is_str(profile_id, "default") {
            let text = match fs::read(self.home.join(LEGACY_FILE)).await {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(e.into()),
            };
            for line in text.split('\n').filter(|line| !line.is_empty()) {
                // 과거 append 중 잘린 줄만 건너뛴다. 학습 상태 파일 오류는 숨기지 않는다.
                let Ok(row) = parse(line) else { continue };
                let local = !row.get("profileId").truthy() || is_str(row.get("profileId"), "default");
                if !(row.truthy() && local && wanted(&row)) {
                    continue;
                }
                let legacy = state.get("legacyKeywords").get(&string_of(&row_key(&row)));
                let keywords = row.get("keywords").or(legacy);
                let mut out = jv::spread(&row);
                out.set("profileId", s("default"));
                if keywords.truthy() {
                    out.set("keywords", keywords.clone());
                }
                rows.push(JsValue::Object(out));
            }
        }
        let key = |row: &JsValue| string_of(row.get("ts"));
        rows.sort_by(|a, b| locale_compare_root(&key(a), &key(b)));
        Ok(with_threads(rows))
    }

    /// 용어 추출 결과를 저장한다. 새 문답은 레코드에, 옛 questions.jsonl 줄은 원본을 고치지 않고 따로 보관한다.
    pub async fn save_keywords(&self, profile_id: &JsValue, by_id: &JsObject) -> Result<usize> {
        self.update_state(|state| {
            profile_from(state, profile_id, self.lang())?;
            for (id, keywords) in by_id.iter() {
                let at = state.get("records").as_array().into_iter().flatten().position(|row| {
                    jv::strict_eq(row.get("profileId"), profile_id) && row_key(row).as_str() == Some(id)
                });
                match at {
                    Some(at) => set(&mut state.get_mut("records").and_then(JsValue::as_array_mut).expect("validated records")[at], "keywords", keywords.clone()),
                    None if is_str(profile_id, "default") => {
                        set_default(state, "legacyKeywords", object([]));
                        if let Some(map) = state.get_mut("legacyKeywords").and_then(JsValue::as_object_mut) {
                            map.insert(id.clone(), keywords.clone());
                        }
                    }
                    None => {}
                }
            }
            Ok(by_id.len())
        })
        .await
    }

    /// 읽기 전용 확인. 저장된 결과가 없으면 None.
    pub async fn stored_request(&self, profile_id: &JsValue, request_id: &JsValue, signature: &str) -> Result<Option<Settled>> {
        let state = self.read_state().await?;
        profile_from(&state, profile_id, self.lang())?;
        let key = request_key(&string_of(profile_id), request_id)?;
        state.get("requests").get(&key).truthy().then(|| settled(&state, &string_of(profile_id), state.get("requests").get(&key), signature, self.lang())).transpose()
    }

    /// 모델을 부르기 직전에 시작 상태를 저장한다. 프로세스가 중단돼도 같은 ID로 모델을 다시 부르지 않는다.
    /// 그사이 결과가 생겼으면 그것을 돌려준다. 새로 시작했으면 `Begun::Request`.
    pub async fn begin_request(&self, profile_id: &JsValue, request_id: &JsValue, signature: &str) -> Result<Begun> {
        let key = request_key(&string_of(profile_id), request_id)?;
        self.update_state(|state| {
            profile_from(state, profile_id, self.lang())?;
            let profile = string_of(profile_id);
            let stored = state.get("requests").get(&key);
            if stored.truthy() {
                return Ok(Begun::Settled(settled(state, &profile, stored, signature, self.lang())?));
            }
            let pending = object([
                ("signature", s(signature)),
                ("profileId", profile_id.clone()),
                ("state", s("pending")),
                ("runId", s(&self.run_id)),
                ("startedAt", s(&now_iso())),
            ]);
            state.get_mut("requests").and_then(JsValue::as_object_mut).expect("validated requests").set(&key, pending);
            Ok(Begun::Request(Request { key, signature: signature.to_string(), profile_id: profile }))
        })
        .await
    }

    /// 시작한 요청의 실패·중단을 기록한다.
    pub async fn settle_request(&self, request: &Request, error: &Error, cancelled: bool) -> Result<()> {
        self.update_state(|state| {
            let requests = state.get_mut("requests").and_then(JsValue::as_object_mut).expect("validated requests");
            let Some(old) = requests.get(&request.key).filter(|old| is_str(old.get("state"), "pending")) else { return Ok(()) };
            let mut next = jv::spread(old);
            if cancelled {
                next.set("state", s("cancelled"));
                next.set("cancelledAt", s(&now_iso()));
            } else {
                next.set("state", s("failed"));
                next.set("error", s(&error.message));
                next.set("status", JsValue::Number(f64::from(error.status)));
            }
            requests.set(&request.key, JsValue::Object(next));
            Ok(())
        })
        .await
    }

    /// 답을 문답으로 저장하고 요청을 완료한다. 학습 분류는 뒤에서 채운다. `context` 는 `{source:{sessionId, fingerprint}, question, focus?, auto}`.
    /// 돌려주는 값은 `{response, startedAt}`.
    pub async fn complete_answer(&self, request: &Request, context: &JsValue, answer: &JsValue, entry: &JsValue) -> Result<JsValue> {
        self.update_state(|state| {
            profile_from(state, &s(&request.profile_id), self.lang())?;
            let stored = state.get("requests").get(&request.key).clone();
            if !stored.truthy() || !is_str(stored.get("signature"), &request.signature) || !is_str(stored.get("state"), "pending") {
                return Err(Error::new(409, t(self.lang(), "server.store.request_changed")));
            }
            let ts = now_iso();
            let record_id = uuid::Uuid::new_v4().to_string();
            let mut response = jv::spread(answer);
            response.set("recordId", s(&record_id));
            response.set(
                "learning",
                object([
                    ("concepts", arr(vec![])),
                    ("domains", arr(vec![])),
                    ("keywords", arr(vec![])),
                    ("repeated", JsValue::Bool(false)),
                    ("classification", s("pending")),
                ]),
            );
            let response = JsValue::Object(response);
            let mut record = jv::spread(entry);
            record.set("id", s(&record_id));
            record.set("recordId", s(&record_id));
            record.set("ts", s(&ts));
            record.set("profileId", s(&request.profile_id));
            record.set("sessionId", context.get("source").get("sessionId").clone());
            record.set("question", context.get("question").clone());
            if context.get("focus").truthy() {
                record.set("focus", context.get("focus").clone());
            }
            record.set("auto", context.get("auto").clone());
            record.set("sourceFingerprint", context.get("source").get("fingerprint").clone());
            record.set("answer", response.clone());
            state.get_mut("records").and_then(JsValue::as_array_mut).expect("validated records").push(JsValue::Object(record));
            let mut done = jv::spread(&stored);
            done.set("state", s("complete"));
            done.set("completedAt", s(&ts));
            done.set("recordId", s(&record_id));
            state.get_mut("requests").and_then(JsValue::as_object_mut).expect("validated requests").set(&request.key, JsValue::Object(done));
            Ok(object([("response", response), ("startedAt", stored.get("startedAt").clone())]))
        })
        .await
    }

    /// 저장된 답에 자세히 쓴 글을 붙이고 고친 답을 돌려준다(ADR 0154). 이미 있으면 그대로 둔다.
    /// 그 사이 학습 분류가 고친 값을 덮지 않게 지금 저장된 답에 더한다.
    pub async fn add_details(&self, profile_id: &JsValue, record_id: &str, head: &str, details: &[String], citations: Vec<JsValue>, terms: Vec<JsValue>) -> Result<JsValue> {
        self.update_state(|state| {
            profile_from(state, profile_id, self.lang())?;
            let record = list_mut(state, "records")?
                .iter_mut()
                .find(|r| jv::strict_eq(r.get("profileId"), profile_id) && is_str(r.get("recordId"), record_id))
                .ok_or_else(|| Error::new(404, t(self.lang(), "server.ask.no_answer")))?;
            let mut answer = jv::spread(record.get("answer"));
            if has_details(record.get("answer")) {
                return Ok(JsValue::Object(answer));
            }
            answer.set("raw", s(&format!("{}\n{head}\n{}", string_or_empty(record.get("answer").get("raw")), details.join("\n\n"))));
            answer.set("details", arr(details.iter().map(|d| s(d)).collect()));
            for (key, name, more) in [("citations", "id", citations), ("terms", "term", terms)] {
                let mut all = record.get("answer").get(key).as_array().cloned().unwrap_or_default();
                for item in more {
                    if !all.iter().any(|have| jv::strict_eq(have.get(name), item.get(name))) {
                        all.push(item);
                    }
                }
                answer.set(key, arr(all));
            }
            let answer = JsValue::Object(answer);
            jv::set(record, "terms", answer.get("terms").clone());
            jv::set(record, "answer", answer.clone());
            Ok(answer)
        })
        .await
    }

    /// 프로필의 즐겨찾기 스레드. `session_id` 가 없으면 모든 세션.
    pub async fn favorites(&self, profile_id: &JsValue, session_id: Option<&str>) -> Result<Vec<JsValue>> {
        let state = self.read_state().await?;
        profile_from(&state, profile_id, self.lang())?;
        Ok(list_of(&state, "favorites")?
            .iter()
            .filter(|entry| jv::strict_eq(entry.get("profileId"), profile_id) && session_id.is_none_or(|id| is_str(entry.get("sessionId"), id)))
            .map(|entry| {
                object([
                    ("sessionId", entry.get("sessionId").clone()),
                    ("label", entry.get("label").clone()),
                    ("text", entry.get("text").clone()),
                    ("ts", entry.get("ts").clone()),
                    ("thread", s(&thread_key(entry.get("text")))),
                ])
            })
            .collect())
    }

    /// 즐겨찾기 켜기/끄기. 같은 스레드는 한 번만 저장한다. `focus` 는 `(label, text)`.
    pub async fn set_favorite(&self, profile_id: &JsValue, session_id: &str, focus: Option<Focus>, on: bool) -> Result<JsValue> {
        self.update_state(|state| {
            profile_from(state, profile_id, self.lang())?;
            let list = list_mut(state, "favorites")?;
            let focus_text = focus.as_ref().map_or_else(String::new, |f| thread_text(&JsValue::String(f.text.clone())));
            let index = list.iter().position(|entry| {
                jv::strict_eq(entry.get("profileId"), profile_id) && is_str(entry.get("sessionId"), session_id) && thread_text(entry.get("text")) == focus_text
            });
            if on && index.is_none() {
                let (label, text) = focus.clone().map_or_else(|| (JsStr::from(t(self.lang(), "conv.all")), JsStr::default()), |f| (f.label, f.text));
                list.push(object([
                    ("profileId", profile_id.clone()),
                    ("sessionId", s(session_id)),
                    ("label", JsValue::String(label)),
                    ("text", JsValue::String(text)),
                    ("ts", s(&now_iso())),
                ]));
            }
            if let (false, Some(at)) = (on, index) {
                list.remove(at);
            }
            Ok(object([("favorite", JsValue::Bool(on))]))
        })
        .await
    }

    /// 프로필의 폴더, 만든 순서대로.
    pub async fn folders(&self, profile_id: &JsValue) -> Result<Vec<JsValue>> {
        let state = self.read_state().await?;
        profile_from(&state, profile_id, self.lang())?;
        Ok(list_of(&state, "folders")?.iter().filter(|f| jv::strict_eq(f.get("profileId"), profile_id)).map(folder_output).collect())
    }

    pub async fn create_folder(&self, profile_id: &JsValue, name: &JsValue) -> Result<JsValue> {
        let lang = self.lang();
        let name = folder_name(name, lang)?;
        self.update_state(|state| {
            profile_from(state, profile_id, lang)?;
            let list = list_mut(state, "folders")?;
            let own = list.iter().filter(|f| jv::strict_eq(f.get("profileId"), profile_id));
            if own.clone().any(|f| f.get("name").as_str() == Some(&name)) {
                return Err(Error::new(409, t(lang, "server.store.folder_exists")));
            }
            if own.count() >= FOLDERS_MAX {
                return Err(Error::new(400, t_with(lang, "server.store.folder_full", &[("max", &FOLDERS_MAX.to_string())])));
            }
            let ts = now_iso();
            let folder = object([
                ("id", s(&uuid::Uuid::new_v4().to_string())),
                ("profileId", profile_id.clone()),
                ("name", JsValue::String(name)),
                ("items", arr(vec![])),
                ("createdAt", s(&ts)),
                ("updatedAt", s(&ts)),
            ]);
            list.push(folder.clone());
            Ok(folder_output(&folder))
        })
        .await
    }

    /// 프로필의 폴더 하나를 고친다. 없거나 다른 프로필의 폴더면 404. `change` 가 `false` 를 돌려주면 그대로 둔다.
    async fn change_folder(&self, profile_id: &JsValue, id: &str, change: impl FnOnce(&[JsValue], &mut JsValue) -> Result<bool>) -> Result<JsValue> {
        let lang = self.lang();
        self.update_state(|state| {
            profile_from(state, profile_id, lang)?;
            let list = list_mut(state, "folders")?;
            let at = list
                .iter()
                .position(|f| jv::strict_eq(f.get("profileId"), profile_id) && is_str(f.get("id"), id))
                .ok_or_else(|| Error::new(404, t(lang, "server.store.folder_missing")))?;
            let mut folder = list[at].clone();
            if change(list, &mut folder)? {
                set(&mut folder, "updatedAt", s(&now_iso()));
                list[at] = folder.clone();
            }
            Ok(folder_output(&folder))
        })
        .await
    }

    pub async fn rename_folder(&self, profile_id: &JsValue, id: &str, name: &JsValue) -> Result<JsValue> {
        let lang = self.lang();
        let name = folder_name(name, lang)?;
        self.change_folder(profile_id, id, |list, folder| {
            let taken = list.iter().any(|f| jv::strict_eq(f.get("profileId"), profile_id) && !is_str(f.get("id"), id) && f.get("name").as_str() == Some(&name));
            if taken {
                return Err(Error::new(409, t(lang, "server.store.folder_exists")));
            }
            set(folder, "name", JsValue::String(name));
            Ok(true)
        })
        .await
    }

    /// 폴더만 지운다. 담긴 단어와 학습 기록은 그대로다.
    pub async fn delete_folder(&self, profile_id: &JsValue, id: &str) -> Result<JsValue> {
        let lang = self.lang();
        self.update_state(|state| {
            profile_from(state, profile_id, lang)?;
            let list = list_mut(state, "folders")?;
            let at = list
                .iter()
                .position(|f| jv::strict_eq(f.get("profileId"), profile_id) && is_str(f.get("id"), id))
                .ok_or_else(|| Error::new(404, t(lang, "server.store.folder_missing")))?;
            list.remove(at);
            Ok(object([("deleted", JsValue::Bool(true))]))
        })
        .await
    }

    /// 폴더에 담기/빼기. `kind` 는 "term" 이나 "topic", `key` 는 1~200자. 같은 항목은 한 번만 담긴다.
    pub async fn set_folder_item(&self, profile_id: &JsValue, id: &str, input: &JsValue) -> Result<JsValue> {
        let lang = self.lang();
        let (kind, key) = (input.get("kind"), input.get("key"));
        let valid = (is_str(kind, "term") || is_str(kind, "topic"))
            && key.as_str().is_some_and(|k| !k.is_empty() && k.len() <= FOLDER_KEY_MAX)
            && matches!(input.get("on"), JsValue::Bool(_));
        if !valid {
            return Err(Error::new(400, t(lang, "server.store.folder_item")));
        }
        let on = input.get("on").truthy();
        self.change_folder(profile_id, id, |_, folder| {
            set_default(folder, "items", arr(vec![]));
            let items = folder.get_mut("items").and_then(JsValue::as_array_mut).ok_or_else(|| Error::internal("folder.items is not an array"))?;
            let index = items.iter().position(|i| jv::strict_eq(i.get("kind"), kind) && jv::strict_eq(i.get("key"), key));
            match (on, index) {
                (true, None) => {
                    if items.len() >= FOLDER_ITEMS_MAX {
                        return Err(Error::new(400, t_with(lang, "server.store.folder_items_full", &[("max", &FOLDER_ITEMS_MAX.to_string())])));
                    }
                    items.push(object([("kind", kind.clone()), ("key", key.clone())]));
                }
                (false, Some(at)) => {
                    items.remove(at);
                }
                _ => return Ok(false),
            }
            Ok(true)
        })
        .await
    }

    /// 프로필의 세션 표시 설정(직접 정한 이름, 고정). 이름과 고정이 모두 없는 세션은 저장하지 않는다.
    pub async fn session_prefs(&self, profile_id: &JsValue) -> Result<Vec<JsValue>> {
        let state = self.read_state().await?;
        profile_from(&state, profile_id, self.lang())?;
        Ok(list_of(&state, "sessionPrefs")?.iter().filter(|entry| jv::strict_eq(entry.get("profileId"), profile_id)).map(pref_output).collect())
    }

    /// 세션 이름과 고정 여부를 정한다. 주어진 항목만 바꾸고 나머지는 그대로 둔다. `patch` 는 `name`, `pinned` 만 담은 객체다.
    /// name: 앞뒤 공백을 뗀 80자 이하 문자열, 빈 문자열이나 null 은 직접 정한 이름을 지운다. pinned: boolean.
    /// 둘 다 없어진 항목은 지우고 `{sessionId}` 만 돌려준다.
    pub async fn set_session_pref(&self, profile_id: &JsValue, session_id: &JsValue, patch: &JsValue) -> Result<JsValue> {
        if !session_id.as_str().is_some_and(|id| !id.is_empty() && id.len() <= 2048) {
            return Err(Error::new(400, t(self.lang(), "server.store.session_required")));
        }
        let has = |key: &str| patch.as_object().is_some_and(|o| o.get(key).is_some());
        let (has_name, has_pinned) = (has("name"), has("pinned"));
        if !has_name && !has_pinned {
            return Err(Error::new(400, t(self.lang(), "server.store.pref_required")));
        }
        if has_pinned && !matches!(patch.get("pinned"), JsValue::Bool(_)) {
            return Err(Error::new(400, t(self.lang(), "server.store.pinned_bool")));
        }
        let mut name = JsStr::default();
        if has_name {
            match patch.get("name") {
                JsValue::Null => {}
                JsValue::String(text) => name = text.trim(),
                _ => return Err(Error::new(400, t(self.lang(), "server.store.name_string"))),
            }
            if name.len() > PREF_NAME_MAX {
                return Err(Error::new(400, t_with(self.lang(), "server.store.name_long", &[("max", &PREF_NAME_MAX.to_string())])));
            }
        }
        let pinned = patch.get("pinned").truthy();
        self.update_state(|state| {
            profile_from(state, profile_id, self.lang())?;
            let list = list_mut(state, "sessionPrefs")?;
            let index = list.iter().position(|entry| jv::strict_eq(entry.get("profileId"), profile_id) && jv::strict_eq(entry.get("sessionId"), session_id));
            let mut next = match index {
                Some(at) => jv::spread(&list[at]),
                None => jv::spread(&object([("profileId", profile_id.clone()), ("sessionId", session_id.clone())])),
            };
            if has_name {
                if name.is_empty() { next.remove("name"); } else { next.set("name", JsValue::String(name.clone())); }
            }
            if has_pinned {
                if pinned { next.set("pinned", JsValue::Bool(true)); } else { next.remove("pinned"); }
            }
            let next = JsValue::Object(next);
            let keep = next.get("name").truthy() || next.get("pinned").truthy();
            match (index, keep) {
                (Some(at), true) => list[at] = next.clone(),
                (Some(at), false) => {
                    list.remove(at);
                }
                (None, true) => list.push(next.clone()),
                (None, false) => {}
            }
            Ok(pref_output(&next))
        })
        .await
    }

    /// `config.json` — `{host, peers:{이름: URL}, ...}`. 없거나 읽을 수 없거나 깨졌으면 `{}`. 비밀값은 여기 두지 않는다.
    pub async fn config(&self) -> JsValue {
        read_retrying(&self.home.join(CONFIG_FILE)).await.map_or_else(|_| object([]), |b| parse_config(&String::from_utf8_lossy(&b)))
    }

    /// `config.json` 을 잠금 안에서 읽고, 고치고, 원자적으로 쓴다. 다른 쓰기와 섞여 서로의 항목을 지우지 않는다.
    /// 파일이 있는데 읽지 못하면(macOS 개인정보 보호 거부 등) `{}` 에 덧씌워 기존 설정을 잃지 않도록 쓰지 않는다.
    pub async fn update_config(&self, change: impl FnOnce(&mut JsObject)) -> Result<JsValue> {
        let _turn = self.config_lock.lock().await;
        let current = match read_retrying(&self.home.join(CONFIG_FILE)).await {
            Ok(bytes) => parse_config(&String::from_utf8_lossy(&bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => object([]),
            Err(e) => return Err(Error::internal(t_with(self.lang(), "server.store.config_unreadable", &[("error", &e.to_string())]))),
        };
        let mut next = jv::spread(&current);
        change(&mut next);
        let next = JsValue::Object(next);
        self.write_json(CONFIG_FILE, &next).await?;
        Ok(next)
    }

    /// `config.json` 의 일부 항목만 고친다. 나머지 항목과 옛 모양은 그대로 둔다.
    pub async fn save_config(&self, patch: &JsValue) -> Result<JsValue> {
        self.update_config(|config| config.spread(patch)).await
    }

    /// JSON 을 2칸 들여쓰기 + LF 로 원자적으로 쓴다(`config.json`, `telegram.json`).
    pub async fn write_json(&self, file: &str, value: &JsValue) -> Result<()> {
        let mut text = stringify_indent(value, "  ").unwrap_or_default();
        text.push('\n');
        write_atomic(&self.home.join(file), text.as_bytes()).await?;
        Ok(())
    }
}

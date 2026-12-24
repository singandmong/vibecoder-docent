//! 기록 규칙(ADR 0159 4절): ACP 가 없는 도구가 남긴 JSON 이나 JSONL 을, 어느 칸이 무엇인지만 적은 규칙으로 직접 읽는다. 프로그램을 띄우지 않는다.
//! 파일 하나가 세션 하나다. 규칙은 읽을 것만 정하고 계산이나 변환은 없다. 폴더 밖, 여러 도구가 함께 쓰는 폴더, 링크는 읽지 않는다.
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use docent_core::js::{JsObject, JsValue, parse, to_iso_string};
use docent_transcripts::acp as reader;

use crate::acp::{Check, Fail, LIST_MAX, Session};
use crate::jv::{arr, object, s, string_of};
use crate::settings::{os_home, process_env};

const MAX_FILE: u64 = 32 * 1024 * 1024;
/// 한 번 훑을 때 보는 파일과 폴더 수.
const MAX_ENTRIES: usize = 20_000;
const MAX_DEPTH: usize = 8;

/// 여러 도구가 함께 쓰는 폴더. 이 폴더 자체는 받지 않고 그 안의 도구 폴더는 받는다(홈 기준, 소문자).
const SHARED: [&str; 16] = [
    "library", "library/application support", "library/containers", "library/group containers", "library/caches", ".config", ".local", ".local/share", ".local/state", ".cache", "appdata", "appdata/roaming", "appdata/local",
    "documents", "desktop", "downloads",
];
/// 로그인 정보를 두는 폴더. 안쪽도 받지 않는다.
const SECRET: [&str; 7] = [".ssh", ".aws", ".gnupg", ".kube", ".docker", ".config/gh", "library/keychains"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// 그 도구의 기록 폴더. `~` 로 시작할 수 있다.
    root: String,
    /// `root` 아래 세션 파일. `/` 로 나누고 `*` 는 폴더나 파일 이름 하나 안에서만 맞는다.
    files: String,
    /// JSON 파일에서 메시지 배열의 자리. 없으면 파일 전체가 배열이거나 JSONL 이다.
    messages: Option<String>,
    role: String,
    user: Vec<String>,
    assistant: Vec<String>,
    text: String,
    cwd: Option<String>,
    title: Option<String>,
}

/// 파일마다 읽어 둔 목록 줄. 바뀌지 않은 파일은 다시 읽지 않는다.
pub type Cache = HashMap<String, (SystemTime, u64, Option<Session>)>;

struct Found {
    id: String,
    path: PathBuf,
    modified: SystemTime,
    bytes: u64,
}

struct Talk {
    updates: Vec<JsValue>,
    cwd: String,
    title: String,
    /// 역할 칸에서 본 값들. 읽지 못했을 때 알려 준다.
    roles: Vec<String>,
}

fn bad(detail: &str) -> Fail {
    Fail::Rule("server.files.bad_rule", detail.to_string())
}

/// 점으로 이은 자리(`message.content`)의 값.
fn at<'a>(value: &'a JsValue, path: &str) -> &'a JsValue {
    path.split('.').fold(value, |value, key| value.get(key))
}

/// 글 칸: 문자열이거나 글 조각의 배열. 생각, 도구 호출, 그림 조각은 뺀다.
fn text_of(value: &JsValue) -> String {
    if let Some(text) = value.as_str() {
        return text.to_utf8_lossy();
    }
    let piece = |part: &JsValue| -> Option<String> {
        if let Some(text) = part.as_str() {
            return Some(text.to_utf8_lossy());
        }
        let kind = part.get("type").as_str().map(|k| k.to_utf8_lossy());
        let plain = kind.is_none_or(|k| ["text", "input_text", "output_text"].contains(&k.as_str()));
        part.get("text").as_str().filter(|_| plain && !part.get("thought").truthy()).map(|t| t.to_utf8_lossy())
    };
    value.as_array().into_iter().flatten().filter_map(piece).collect::<Vec<_>>().join("\n")
}

/// `*` 만 아는 이름 맞추기.
fn matches(pattern: &str, name: &str) -> bool {
    let Some((head, rest)) = pattern.split_once('*') else { return pattern == name };
    let Some(tail) = name.strip_prefix(head) else { return false };
    tail.char_indices().map(|(i, _)| i).chain([tail.len()]).any(|i| matches(rest, &tail[i..]))
}

impl Rule {
    /// 모르는 칸은 오류다. 규칙을 적은 AI 가 틀린 이름을 바로 알게 한다.
    pub fn parse(value: &JsValue) -> Result<Rule, Fail> {
        let fields = value.as_object().ok_or_else(|| bad("{ }"))?;
        const KNOWN: [&str; 9] = ["root", "files", "messages", "role", "user", "assistant", "text", "cwd", "title"];
        if let Some((key, _)) = fields.iter().find(|(key, _)| !KNOWN.contains(&key.to_utf8_lossy().as_str())) {
            return Err(bad(&key.to_utf8_lossy()));
        }
        let maybe = |key: &str| -> Result<Option<String>, Fail> {
            match value.get(key) {
                v if v.is_nullish() => Ok(None),
                v => v.as_str().map(|t| t.to_utf8_lossy()).filter(|t| !t.is_empty()).map(Some).ok_or_else(|| bad(key)),
            }
        };
        let need = |key: &str| maybe(key)?.ok_or_else(|| bad(key));
        // 역할의 값은 하나거나 여럿이다.
        let values = |key: &str| -> Result<Vec<String>, Fail> {
            let list = match value.get(key).as_array() {
                Some(list) => list.iter().map(string_of).collect(),
                None => vec![need(key)?],
            };
            if list.is_empty() { Err(bad(key)) } else { Ok(list) }
        };
        let rule = Rule { root: need("root")?, files: need("files")?, messages: maybe("messages")?, role: need("role")?, user: values("user")?, assistant: values("assistant")?, text: need("text")?, cwd: maybe("cwd")?, title: maybe("title")? };
        let parts: Vec<&str> = rule.files.split('/').collect();
        if parts.len() > MAX_DEPTH || parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains("**") || p.contains('\\')) {
            return Err(bad("files"));
        }
        Ok(rule)
    }

    pub fn to_js(&self) -> JsValue {
        let mut out = JsObject::new();
        let list = |values: &[String]| arr(values.iter().map(|v| s(v)).collect());
        for (key, value) in [
            ("root", Some(s(&self.root))),
            ("files", Some(s(&self.files))),
            ("messages", self.messages.as_deref().map(s)),
            ("role", Some(s(&self.role))),
            ("user", Some(list(&self.user))),
            ("assistant", Some(list(&self.assistant))),
            ("text", Some(s(&self.text))),
            ("cwd", self.cwd.as_deref().map(s)),
            ("title", self.title.as_deref().map(s)),
        ] {
            if let Some(value) = value {
                out.set(key, value);
            }
        }
        JsValue::Object(out)
    }

    /// 사람에게 보일 자리.
    pub fn place(&self) -> String {
        format!("{}/{}", self.root.trim_end_matches(['/', '\\']), self.files)
    }

    /// 링크를 푼 기록 폴더. 홈 안에 있는 도구 하나의 폴더만 받는다.
    fn folder(&self) -> Result<PathBuf, Fail> {
        let refuse = || Fail::Rule("server.files.bad_root", self.root.clone());
        let home = os_home(&process_env).ok_or_else(refuse)?;
        let named = match self.root.strip_prefix('~') {
            Some(rest) => home.join(rest.trim_start_matches(['/', '\\'])),
            None => PathBuf::from(&self.root),
        };
        if !named.is_absolute() {
            return Err(refuse());
        }
        let missing = || Fail::Rule("server.files.no_files", self.place());
        let folder = fs::canonicalize(named).ok().filter(|dir| dir.is_dir()).ok_or_else(missing)?;
        let home = fs::canonicalize(home).map_err(|_| refuse())?;
        let inside = folder.strip_prefix(&home).map_err(|_| refuse())?;
        let inside = inside.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>().join("/");
        let secret = SECRET.iter().any(|dir| inside == *dir || inside.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/')));
        if inside.is_empty() || secret || SHARED.contains(&inside.as_str()) { Err(refuse()) } else { Ok(folder) }
    }

    /// 규칙에 맞는 파일, 최근에 바뀐 것부터 `LIST_MAX` 개.
    fn find(&self, folder: &Path) -> Vec<Found> {
        fn walk(dir: &Path, id: &str, parts: &[&str], left: &mut usize, out: &mut Vec<Found>) {
            let Some((part, rest)) = parts.split_first() else { return };
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                if *left == 0 {
                    return;
                }
                *left -= 1;
                let (Ok(kind), Ok(name)) = (entry.file_type(), entry.file_name().into_string()) else { continue };
                if !matches(part, &name) {
                    continue;
                }
                let id = if id.is_empty() { name } else { format!("{id}/{name}") };
                if kind.is_dir() && !rest.is_empty() {
                    walk(&entry.path(), &id, rest, left, out);
                } else if kind.is_file() && rest.is_empty()
                    && let Ok(meta) = entry.metadata()
                    && meta.len() <= MAX_FILE
                {
                    out.push(Found { id, path: entry.path(), modified: meta.modified().unwrap_or(UNIX_EPOCH), bytes: meta.len() });
                }
            }
        }
        let (mut out, mut left) = (Vec::new(), MAX_ENTRIES);
        walk(folder, "", &self.files.split('/').collect::<Vec<_>>(), &mut left, &mut out);
        out.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.id.cmp(&b.id)));
        out.truncate(LIST_MAX);
        out
    }

    /// 파일 하나. 훑은 뒤 링크로 바뀌었을 수 있어 열기 전에 실제 자리를 다시 본다.
    fn read(&self, folder: &Path, path: &Path) -> Option<Talk> {
        let path = fs::canonicalize(path).ok().filter(|path| path.starts_with(folder))?;
        if fs::metadata(&path).ok()?.len() > MAX_FILE {
            return None;
        }
        Some(self.talk(&String::from_utf8_lossy(&fs::read(path).ok()?)))
    }

    fn talk(&self, text: &str) -> Talk {
        // 쓰는 중인 JSONL 의 마지막 줄은 아직 JSON 이 아닐 수 있다.
        let (whole, lines) = match parse(text) {
            Ok(whole) => (Some(whole), vec![]),
            Err(_) => (None, text.lines().filter_map(|line| parse(line).ok()).collect::<Vec<_>>()),
        };
        let messages: &[JsValue] = match &whole {
            Some(whole) => {
                let place = self.messages.as_deref().map_or(whole, |path| at(whole, path));
                // 한 줄뿐인 JSONL.
                place.as_array().map_or_else(|| if self.messages.is_none() { std::slice::from_ref(whole) } else { &[] }, Vec::as_slice)
            }
            None => &lines,
        };
        let about = |path: &Option<String>| {
            let Some(path) = path else { return String::new() };
            whole.iter().chain(messages).find_map(|v| at(v, path).as_str().map(|t| t.to_utf8_lossy()).filter(|t| !t.is_empty())).unwrap_or_default()
        };
        let (mut updates, mut roles, mut first) = (Vec::new(), Vec::<String>::new(), String::new());
        for (n, message) in messages.iter().enumerate() {
            let role = at(message, &self.role);
            if role.is_nullish() {
                continue;
            }
            let role = string_of(role);
            if roles.len() < 8 && !roles.contains(&role) {
                roles.push(role.clone());
            }
            let user = self.user.contains(&role);
            if !user && !self.assistant.contains(&role) {
                continue;
            }
            let text = text_of(at(message, &self.text));
            if text.trim().is_empty() {
                continue;
            }
            if user && first.is_empty() {
                first = reader::list_title(&text);
            }
            updates.push(object([
                ("sessionUpdate", s(if user { "user_message_chunk" } else { "agent_message_chunk" })),
                ("messageId", s(&n.to_string())),
                ("content", object([("type", s("text")), ("text", s(&text))])),
            ]));
        }
        let title = Some(reader::list_title(&about(&self.title))).filter(|t| !t.is_empty()).unwrap_or(first);
        Talk { updates, cwd: about(&self.cwd), title, roles }
    }

    /// ponytail: 새로 바뀐 파일은 제목 하나 때문에 통째로 읽는다. 큰 기록이 많아 느리면 머리만 읽게 바꾼다.
    pub fn list(&self, cache: &mut Cache) -> Result<Vec<Session>, Fail> {
        let folder = self.folder()?;
        let found = self.find(&folder);
        cache.retain(|id, _| found.iter().any(|f| f.id == *id));
        for f in &found {
            let old = cache.get(&f.id);
            if old.is_some_and(|(modified, bytes, _)| (*modified, *bytes) == (f.modified, f.bytes)) {
                continue;
            }
            let session = self.read(&folder, &f.path).filter(|talk| !talk.updates.is_empty()).map(|talk| {
                let ms = f.modified.duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64);
                Session { id: f.id.clone(), cwd: talk.cwd, title: talk.title, updated: to_iso_string(ms) }
            });
            // 도구가 파일을 새로 쓰는 중이면 잠깐 읽히지 않는다. 그때는 아는 것을 그대로 두고 다음에 다시 읽는다.
            if session.is_none() && old.is_some_and(|(.., known)| known.is_some()) {
                continue;
            }
            cache.insert(f.id.clone(), (f.modified, f.bytes, session));
        }
        Ok(found.iter().filter_map(|f| cache.get(&f.id)?.2.clone()).collect())
    }

    /// `id` 는 `list` 가 준 것이다.
    pub fn load(&self, id: &str) -> Result<Vec<JsValue>, Fail> {
        let folder = self.folder()?;
        self.read(&folder, &folder.join(id)).map(|talk| talk.updates).ok_or_else(|| Fail::Rule("server.files.no_files", id.to_string()))
    }

    /// 저장하기 전에 읽어 본다. 내 말과 AI 답이 둘 다 나온 파일이 있어야 된 것이다.
    pub fn check(&self) -> Result<Check, Fail> {
        let folder = self.folder()?;
        let found = self.find(&folder);
        if found.is_empty() {
            return Err(Fail::Rule("server.files.no_files", self.place()));
        }
        let (mut sessions, mut read, mut roles) = (0, None, Vec::<String>::new());
        for f in &found {
            let Some(talk) = self.read(&folder, &f.path) else { continue };
            sessions += usize::from(!talk.updates.is_empty());
            roles.extend(talk.roles.into_iter().filter(|r| !roles.contains(r)).collect::<Vec<_>>());
            let counts = reader::counts(&talk.updates);
            if read.is_none() && counts[0] > 0 && counts[1] > 0 {
                read = Some(counts);
            }
        }
        if read.is_none() {
            roles.truncate(8);
            return Err(Fail::Rule("server.files.no_talk", roles.iter().map(|r| r.chars().take(24).collect::<String>()).collect::<Vec<_>>().join(", ")));
        }
        Ok(Check { info: String::new(), sessions, by_folder: false, read })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(json: &str) -> Rule {
        Rule::parse(&parse(json).unwrap()).unwrap()
    }

    fn texts(talk: &Talk) -> Vec<(bool, String)> {
        talk.updates.iter().map(|u| (string_of(u.get("sessionUpdate")).starts_with("user"), string_of(u.get("content").get("text")))).collect()
    }

    /// 2026-12-25 VM 에서 실제 도구가 남긴 모양(Continue, Qwen Code, gptme).
    #[test]
    fn reads_the_shapes_real_tools_write() {
        let continue_cli = rule(r#"{"root":"~/.continue/sessions","files":"*.json","messages":"history","role":"message.role","user":"user","assistant":"assistant","text":"message.content","cwd":"workspaceDirectory","title":"title"}"#);
        let talk = continue_cli.talk(r#"{"title":"로그인","workspaceDirectory":"/work/demo","history":[{"message":{"role":"system","content":"x"}},{"message":{"role":"user","content":"고쳐줘"}},{"message":{"role":"assistant","content":"고쳤어요"}}]}"#);
        assert_eq!(texts(&talk), [(true, "고쳐줘".into()), (false, "고쳤어요".into())]);
        assert_eq!((talk.cwd.as_str(), talk.title.as_str()), ("/work/demo", "로그인"));

        let qwen = rule(r#"{"root":"~/.qwen/projects","files":"*/chats/*.jsonl","role":"type","user":["user"],"assistant":["assistant"],"text":"message.parts","cwd":"cwd"}"#);
        let talk = qwen.talk(concat!(
            r#"{"type":"user","cwd":"/work/demo","message":{"role":"user","parts":[{"text":"고쳐줘"}]}}"#, "\n",
            r#"{"type":"system","message":{"role":"user","parts":[{"text":"<system-reminder>"}]}}"#, "\n",
            r#"{"type":"assistant","message":{"role":"model","parts":[{"text":"속생각","thought":true},{"functionCall":{}},{"text":"고쳤어요"}]}}"#, "\n",
            r#"{"type":"assi"#
        ));
        assert_eq!(texts(&talk), [(true, "고쳐줘".into()), (false, "고쳤어요".into())]);
        assert_eq!((talk.cwd.as_str(), talk.title.as_str()), ("/work/demo", "고쳐줘"));

        let gptme = rule(r#"{"root":"~/x","files":"*/conversation.jsonl","role":"role","user":"user","assistant":"assistant","text":"content"}"#);
        let talk = gptme.talk(r#"{"role":"user","content":[{"type":"text","text":"한 줄"},{"type":"image","text":"no"}]}"#);
        assert_eq!(texts(&talk), [(true, "한 줄".into())], "한 줄뿐인 JSONL");
    }

    #[test]
    fn rules_name_only_known_places() {
        let with = |key: &str, value: &str| {
            let mut rule = r#"{"root":"~/.x/logs","files":"*.json","role":"r","user":"u","assistant":"a","text":"t"}"#.to_string();
            rule.insert_str(1, &format!("\"{key}\":{value},"));
            Rule::parse(&parse(&rule.replacen("\"files\":\"*.json\",", if key == "files" { "" } else { "\"files\":\"*.json\"," }, 1)).unwrap())
        };
        assert!(with("title", "\"t\"").is_ok() && with("files", "\"a/*/b-*.jsonl\"").is_ok());
        for files in ["\"**/*.json\"", "\"../*.json\"", "\"/a.json\"", "\"a//b\"", "\"a\\\\b\"", "\"1/2/3/4/5/6/7/8/9\"", "3"] {
            assert!(with("files", files).is_err(), "{files}");
        }
        assert_eq!(with("command", "\"rm\""), Err(bad("command")), "모르는 칸");
        assert!(Rule::parse(&parse(r#"{"root":"~/.x"}"#).unwrap()).is_err());
        let rule = with("title", "\"t\"").unwrap();
        assert_eq!(Rule::parse(&rule.to_js()), Ok(rule));
        assert!(matches("a-*.json*", "a-1.jsonl") && !matches("a-*.json", "a-1.jsonl") && matches("*", "가"));
    }
}

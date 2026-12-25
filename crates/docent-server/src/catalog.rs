//! 세션 목록(`app/catalog.mjs`, `repo.mjs`, `session-file.mjs`, `session-open.mjs`, `herdr-workspaces.mjs` 의 실행 부분).
//! 이 컴퓨터의 공급자 6종(omp, claude, codex, gemini, pi, antigravity) 과 사용자가 등록한 에이전트(`acp.rs`) 뒤에 다른 컴퓨터(peers, `peers.rs`)가 붙는다.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use docent_core::herdr::{OpenMap, compare_sessions, herdr_entry_for, herdr_entry_for_id, map_sessions};
use docent_core::i18n::{Lang, t};
use docent_core::js::{JsObject, JsValue, cmp_utf16, js_round, parse, to_iso_string, trim, trim_start};
use docent_core::session_place::{auto_kind_of, clean_session_rules};
use docent_core::session_recent::recent_line;
use docent_core::session_view::is_auto;
use docent_core::work_map::WorkFacts;
use docent_transcripts::redact::{redact_fields, redact_text, redact_transcript};
use docent_transcripts::{Host, antigravity, paths};

use crate::acp::{self, Acp};
use crate::error::{Error, Result};
use crate::jv::{is_str, s, spread, string_of};
use crate::peers::PeerProvider;
use crate::store::LangOf;

// 컴퓨터마다 사람 세션과 자동 실행 세션의 목록 한도 (ADR 0085).
const LIST_MAX: usize = 200;
const AUTO_LIST_MAX: usize = 30;
const PLACES_MAX: usize = 2000;
const MAX_SESSION_BYTES: u64 = 80 * 1024 * 1024;
const TRANSCRIPT_CACHE: usize = 16;
// 최근 작업 한 줄은 꼬리부터 읽는다. 끝부분이 도구 결과뿐이면 한 번 더 넓게 읽는다.
const RECENT_TAIL_BYTES: [u64; 2] = [256 * 1024, 2 * 1024 * 1024];
const HERDR_CACHE: Duration = Duration::from_millis(3000);
const HERDR_TIMEOUT: Duration = Duration::from_millis(1500);
const LSOF_TTL: Duration = Duration::from_secs(5);
const LSOF_TIMEOUT: Duration = Duration::from_secs(4);
const PLATFORM: &str = if cfg!(target_os = "macos") {
    "darwin"
} else if cfg!(windows) {
    "win32"
} else {
    "linux"
};
const ANTIGRAVITY: &str = "antigravity";
pub(crate) const ACP: &str = "acp";

/// 파일 하나가 세션 하나인 호스트. 파일은 `<home>/<dir>` 아래 `depth` 단계 폴더 안에 있고 이름이 `<prefix>*.jsonl` 이다.
struct FileKind {
    host: Host,
    dir: &'static str,
    depth: usize,
    prefix: &'static str,
    head_bytes: u64,
    /// 세션이 살아 있는 동안 파일을 열어 두는 호스트. 목록은 이 호스트만 "지금 열림"을 판정한다(ADR 0082).
    holds_open: bool,
}

impl FileKind {
    fn matches(&self, name: &str) -> bool {
        name.len() >= self.prefix.len() + 6 && name.starts_with(self.prefix) && name.ends_with(".jsonl")
    }
}

const KB: u64 = 1024;
// 0.x 의 제공자 차례(`app/server.mjs:89`): omp, claude, codex, gemini, pi, 그다음 antigravity.
const FILE_KINDS: [FileKind; 5] = [
    FileKind { host: Host::Omp, dir: ".omp/agent/sessions", depth: 1, prefix: "", head_bytes: 256 * KB, holds_open: true },
    FileKind { host: Host::Claude, dir: ".claude/projects", depth: 1, prefix: "", head_bytes: 256 * KB, holds_open: false },
    FileKind { host: Host::Codex, dir: ".codex/sessions", depth: 3, prefix: "rollout-", head_bytes: 512 * KB, holds_open: false },
    FileKind { host: Host::Gemini, dir: ".gemini/tmp", depth: 2, prefix: "session-", head_bytes: 256 * KB, holds_open: false },
    FileKind { host: Host::Pi, dir: ".pi/agent/sessions", depth: 1, prefix: "", head_bytes: 256 * KB, holds_open: false },
];

enum Provider {
    File { kind: &'static FileKind, root: PathBuf },
    Antigravity,
    /// 사용자가 등록한 에이전트 모두(ADR 0155).
    Acp(Arc<Acp>),
}

impl Provider {
    fn id(&self) -> &'static str {
        match self {
            Provider::File { kind, .. } => kind.host.id(),
            Provider::Antigravity => ANTIGRAVITY,
            Provider::Acp(_) => ACP,
        }
    }
    fn owns(&self, sid: &str) -> bool {
        match self {
            Provider::Acp(acp) => acp.owns(sid),
            _ => sid.strip_prefix(self.id()).is_some_and(|rest| rest.starts_with(':')),
        }
    }
}

/// 작업 폴더의 git 위치.
#[derive(Clone)]
struct Place {
    repo: String,
    worktree: Option<String>,
    gitdir: Option<PathBuf>,
}

struct Meta {
    mtime: Option<SystemTime>,
    size: u64,
    full: bool,
    m: JsValue,
}

#[derive(Default)]
struct Caches {
    metas: HashMap<PathBuf, Meta>,
    recents: HashMap<PathBuf, (Option<SystemTime>, String)>,
    /// 최근에 쓴 것이 뒤. (경로, 판, 전사와 어댑터 층 사실)
    transcripts: Vec<(PathBuf, String, SessionText)>,
    places: HashMap<String, Option<Place>>,
    /// 어떤 목록의 기다림 시간을 넘겼고 아직 읽기가 끝나지 않은 작업 폴더. 끝날 때까지 목록에서 건너뛴다.
    stalled: HashSet<String>,
}

/// 세션 전사와 어댑터 층 사실(ADR 0094). `facts` 는 이 컴퓨터의 omp, pi, Claude, Codex 세션에만 있다.
#[derive(Clone)]
pub struct SessionText {
    pub md: Arc<String>,
    pub facts: Option<Arc<WorkFacts>>,
    /// 다른 컴퓨터 세션.
    pub remote: bool,
}

struct Inner {
    /// 원본 기록을 보관하는 폴더(ADR 0161). 안의 모양은 홈 아래 원본과 같다.
    kept: PathBuf,
    home: String,
    home_path: PathBuf,
    rules: Vec<JsValue>,
    providers: Vec<Provider>,
    caches: Mutex<Caches>,
}

/// 세션 목록. 목록, id → 전사, 파일 경로 → id 를 맡는다. 다른 컴퓨터 제공자는 이 컴퓨터 제공자 뒤에 둔다.
pub struct Catalog {
    inner: Arc<Inner>,
    peers: std::sync::RwLock<Vec<Arc<PeerProvider>>>,
    herdr: tokio::sync::Mutex<Option<(Instant, Arc<OpenMap>)>>,
    herdr_bin: Mutex<Option<PathBuf>>,
    lsof: tokio::sync::Mutex<Option<(Instant, Option<Arc<HashSet<PathBuf>>>)>>,
    /// 보관하기와 지우기가 겹치지 않게 한다.
    keeping: tokio::sync::Mutex<()>,
    acp: Arc<Acp>,
    /// 지금 언어. 화면에 가는 오류 글을 만들 때 읽는다.
    lang: LangOf,
}

/// 라이브 감시가 읽을 곳.
pub enum WatchTarget {
    File { host: Host, path: PathBuf },
    Antigravity { db: PathBuf },
    Acp(Arc<Acp>),
}

/// Node `path.resolve`: 절대 경로로 만들고 `.`, `..`, 끝 `/` 를 정리한다.
pub fn resolve(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(path) };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Node 의 `mtimeMs`(초 * 1e3 + 나노초 / 1e6). `st.mtime` 은 이것을 `Math.round` 한 Date 다.
fn ms_of(time: Option<SystemTime>) -> f64 {
    time.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs() as f64 * 1e3 + f64::from(d.subsec_nanos()) / 1e6)
}

fn now_ms() -> f64 {
    ms_of(Some(SystemTime::now()))
}

fn lossy(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 전사 경로의 흔한 파일 오류를 Node 의 `e.message` 꼴(`CODE: 설명, syscall '경로'`)로. ENOENT 는 HTTP 답에서 404, 나머지는 500(0.x 와 같다).
pub(crate) fn node_io(e: io::Error, syscall: &str, path: &Path) -> Error {
    let (code, text) = match (e.kind(), e.raw_os_error()) {
        (io::ErrorKind::NotFound, _) => ("ENOENT", "no such file or directory"),
        (io::ErrorKind::NotADirectory, _) => ("ENOTDIR", "not a directory"),
        (io::ErrorKind::IsADirectory, _) => ("EISDIR", "illegal operation on a directory"),
        (io::ErrorKind::PermissionDenied, Some(1)) => ("EPERM", "operation not permitted"),
        (io::ErrorKind::PermissionDenied, _) => ("EACCES", "permission denied"),
        _ => return Error::from(e),
    };
    let syscall = if code == "EISDIR" { "read" } else { syscall };
    let message = format!("{code}: {text}, {syscall} '{}'", path.display());
    if code == "ENOENT" { Error::not_found_file(message) } else { Error::internal(message) }
}

fn stat(path: &Path) -> Result<fs::Metadata> {
    fs::metadata(path).map_err(|e| node_io(e, "stat", path))
}

/// [start, end) 바이트. 그사이 파일이 줄었으면 읽힌 만큼만.
pub(crate) fn read_range(path: &Path, start: u64, end: u64) -> io::Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.take(end.saturating_sub(start)).read_to_end(&mut buf)?;
    Ok(buf)
}

/// 파일 끝 `bytes` 만큼. 파일 처음부터가 아니면 잘린 첫 줄을 버린다.
pub(crate) fn read_tail(path: &Path, bytes: u64, end: u64) -> io::Result<String> {
    let start = end.saturating_sub(bytes);
    let buf = read_range(path, start, end)?;
    if start == 0 {
        return Ok(String::from_utf8_lossy(&buf).into_owned());
    }
    Ok(buf.iter().position(|&b| b == b'\n').map_or_else(String::new, |nl| String::from_utf8_lossy(&buf[nl + 1..]).into_owned()))
}

/// 작업 폴더가 속한 git 저장소 위치(`repo.mjs` 의 `gitLocationOf`). 위로 8단계까지 `.git` 을 찾는다.
fn git_location(cwd: &str) -> Option<Place> {
    let mut dir = cwd.to_string();
    for _ in 0..8 {
        if dir.is_empty() || dir == "/" {
            break;
        }
        let git = Path::new(&dir).join(".git");
        if let Ok(st) = fs::metadata(&git) {
            if st.is_dir() {
                return Some(Place { repo: paths::basename(&dir, ""), worktree: None, gitdir: Some(git) });
            }
            let text = read_small(&git);
            let pointer = text.split('\n').find_map(|line| {
                let rest = trim(trim_start(line.strip_prefix("gitdir:")?));
                (!rest.is_empty()).then(|| rest.to_string())
            });
            let gitdir = pointer.map(|p| resolve(&Path::new(&dir).join(p)));
            let common = gitdir.as_ref().and_then(|g| worktree_common(&lossy(g)));
            let Some(common) = common else {
                return Some(Place { repo: paths::basename(&dir, ""), worktree: None, gitdir });
            };
            let base = paths::basename(&common, "");
            let repo = if base == ".git" { paths::basename(&paths::dirname(&common), "") } else { base.strip_suffix(".git").unwrap_or(&base).to_string() };
            return Some(Place { repo, worktree: Some(paths::basename(&dir, "")), gitdir });
        }
        dir = paths::dirname(&dir);
    }
    None
}

/// 작은 글 파일. 받은 폴더의 `.git`, `HEAD` 는 남이 만든 파일일 수 있어 끝까지 읽지 않는다.
fn read_small(path: &Path) -> String {
    let read = |file: fs::File| {
        let mut buf = Vec::new();
        file.take(4096).read_to_end(&mut buf).map(|_| buf)
    };
    fs::File::open(path).and_then(read).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

/// 작업 폴더가 속한 저장소의 실제 경로(워크트리는 원래 저장소). 이름이 같은 다른 저장소를 구분한다.
/// `.git` 이 다른 곳을 가리키는 파일이면 그쪽도 이 폴더를 가리킬 때만 믿는다. 받은 폴더가 남의 저장소인 척하면 그 저장소의 지난 세션이 섞인다.
pub(crate) fn repo_root(cwd: &str) -> Option<PathBuf> {
    let place = git_location(cwd)?;
    let gitdir = fs::canonicalize(place.gitdir?).ok()?;
    let own = Path::new(cwd).ancestors().map(|dir| dir.join(".git")).find(|git| git.exists())?;
    if own.is_symlink() {
        return None;
    }
    let own = fs::canonicalize(own).ok()?;
    if own == gitdir {
        return Some(gitdir);
    }
    if place.worktree.is_some() {
        let back = fs::canonicalize(gitdir.join(trim(&read_small(&gitdir.join("gitdir"))))).ok()?;
        return (back == own).then(|| worktree_common(&lossy(&gitdir)).and_then(|common| fs::canonicalize(common).ok())).flatten();
    }
    // 서브모듈: 바깥 저장소의 `.git/modules` 안이다.
    let outer = own.parent()?.ancestors().skip(1).map(|dir| dir.join(".git/modules")).any(|modules| gitdir.starts_with(modules));
    outer.then_some(gitdir)
}

/// `/^(.+)[\\/]worktrees[\\/][^\\/]+[\\/]?$/` 의 앞부분.
fn worktree_common(gitdir: &str) -> Option<String> {
    let sep = |c: char| c == '/' || c == '\\';
    let body = gitdir.strip_suffix(sep).unwrap_or(gitdir);
    let at = body.rfind(sep)?;
    if at + 1 == body.len() {
        return None;
    }
    let before = body[..at].strip_suffix("worktrees")?;
    let common = before.strip_suffix(sep)?;
    (!common.is_empty()).then(|| common.to_string())
}

/// gitdir 의 HEAD 에서 지금 브랜치(`headOf`). 커밋을 가리키면 짧은 커밋 id 와 detached.
fn head_of(gitdir: &Path) -> JsValue {
    let text = read_small(&gitdir.join("HEAD"));
    let head = trim(&text);
    let branch = head
        .strip_prefix("ref:")
        .map(trim_start)
        .and_then(|r| r.strip_prefix("refs/heads/"))
        .filter(|b| !b.is_empty() && !b.contains(['\n', '\r', '\u{2028}', '\u{2029}']));
    if let Some(branch) = branch {
        return JsValue::object([("branch", s(branch))]);
    }
    if (40..=64).contains(&head.len()) && head.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return JsValue::object([("branch", s(&head[..7])), ("detached", JsValue::Bool(true))]);
    }
    JsValue::Null
}

/// 본 파일 밖에서 Claude 전사에 들어가는 서브에이전트 파일들.
fn subagent_files(session: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&entry.path(), out);
            } else if entry.file_name().to_str().is_some_and(|n| n.starts_with("agent-") && (n.ends_with(".jsonl") || n.ends_with(".meta.json"))) {
                out.push(entry.path());
            }
        }
    }
    let name = session.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut out = Vec::new();
    walk(&session.with_file_name(paths::basename(&name, ".jsonl")).join("subagents"), &mut out);
    out.sort();
    out
}

/// 서브에이전트 파일들의 변경 표시. 전사 캐시 기준에 들어간다.
fn subagent_stamp(session: &Path) -> String {
    let part = |path: &PathBuf| fs::metadata(path).ok().map(|st| format!("{}:{}:{:?}", path.display(), st.len(), st.modified().ok()));
    subagent_files(session).iter().filter_map(part).collect::<Vec<_>>().join("|")
}

/// 이 호스트의 세션 파일들.
fn session_files(kind: &FileKind, root: &Path) -> Vec<PathBuf> {
    fn walk(kind: &FileKind, dir: &Path, level: usize, out: &mut Vec<PathBuf>) {
        // Node 의 readdir 은 이름 바이트순이다. 수정 시각이 같은 세션의 목록 차례가 여기서 정해진다.
        let mut entries: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let Ok(ft) = entry.file_type() else { continue };
            if level < kind.depth {
                if ft.is_dir() {
                    walk(kind, &entry.path(), level + 1, out);
                }
            } else if ft.is_file() && entry.file_name().to_str().is_some_and(|n| kind.matches(n)) {
                out.push(entry.path());
            }
        }
    }
    let mut out = Vec::new();
    walk(kind, root, 0, &mut out);
    out
}

/// 명령 하나를 기다린다. 시간이 넘으면 끝내고, 표준 출력이 `max` 를 넘으면 실패다(Node `execFile` 의 timeout, maxBuffer).
pub(crate) async fn run(mut cmd: tokio::process::Command, limit: Duration, max: usize) -> io::Result<(ExitStatus, Vec<u8>)> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let child = cmd.spawn()?;
    let out = tokio::time::timeout(limit, child.wait_with_output()).await.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "timeout"))??;
    if out.stdout.len() > max {
        return Err(io::Error::other("maxBuffer"));
    }
    Ok((out.status, out.stdout))
}

/// 지금 열려 있는 세션 파일(`lsof -c omp`). 못 알아보면 None.
async fn lsof_open_files() -> Option<Vec<String>> {
    if cfg!(windows) {
        return None;
    }
    // launchd 서비스의 PATH 에는 /usr/sbin 이 없을 수 있어 절대 경로부터 시도한다.
    for bin in ["/usr/sbin/lsof", "/usr/bin/lsof", "lsof"] {
        let mut cmd = tokio::process::Command::new(bin);
        // 한글 경로가 \xed\x95\x9c 처럼 찍히지 않게 로캘을 못박는다.
        cmd.args(["-c", "omp", "-w", "-F", "n"]).env("LC_ALL", "en_US.UTF-8").env("LANG", "en_US.UTF-8");
        return match run(cmd, LSOF_TIMEOUT, 32 * 1024 * 1024).await {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            // lsof 는 찾은 것이 없으면 1 로 끝난다.
            Ok((status, out)) if status.success() || status.code() == Some(1) => Some(
                String::from_utf8_lossy(&out)
                    .split('\n')
                    .filter_map(|line| line.strip_prefix('n'))
                    .filter(|path| {
                        let p = path.replace('\\', "/");
                        [".omp/agent/sessions", ".claude/projects", ".codex/sessions", ".gemini/", ".pi/"].iter().any(|m| p.contains(m))
                    })
                    .map(str::to_string)
                    .collect(),
            ),
            _ => None,
        };
    }
    None
}

async fn blocking<T: Send + 'static>(lang: Lang, f: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(|_| Error::internal(t(lang, "server.catalog.list_failed")))
}

impl Catalog {
    /// `home` 은 세션 폴더의 홈(`HOME`), `config` 는 config.json(자동 실행 규칙 `sessionRules`). `docent_home` 의 config.json 에서 등록한 에이전트를 읽는다.
    pub fn new(home: &Path, docent_home: &Path, config: &JsValue, lang: LangOf) -> Self {
        let rules = clean_session_rules(config.get("sessionRules"), |line| eprintln!("{line}"));
        let mut providers: Vec<Provider> = FILE_KINDS.iter().map(|kind| Provider::File { kind, root: resolve(&home.join(kind.dir)) }).collect();
        providers.push(Provider::Antigravity);
        let acp = Acp::new(docent_home, lang.clone());
        providers.push(Provider::Acp(acp.clone()));
        Self {
            acp,
            inner: Arc::new(Inner { kept: resolve(&docent_home.join("archive")), home: lossy(home), home_path: home.to_path_buf(), rules, providers, caches: Mutex::default() }),
            peers: std::sync::RwLock::default(),
            herdr: tokio::sync::Mutex::new(None),
            herdr_bin: Mutex::new(None),
            lsof: tokio::sync::Mutex::new(None),
            keeping: tokio::sync::Mutex::new(()),
            lang,
        }
    }

    /// 지금 붙어 있는 다른 컴퓨터 제공자들.
    pub fn peers(&self) -> Vec<Arc<PeerProvider>> {
        self.peers.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// 다른 컴퓨터 제공자만 바꾼다. 이 컴퓨터 제공자는 그대로 앞에 있어 정렬 순서가 바뀌지 않는다.
    pub fn replace_peers(&self, next: Vec<Arc<PeerProvider>>) {
        *self.peers.write().unwrap_or_else(std::sync::PoisonError::into_inner) = next;
    }

    /// 지금 있는 세션 파일을 모두 보관한다.
    pub async fn keep_originals(&self) -> Result<()> {
        let _one = self.keeping.lock().await;
        let inner = self.inner.clone();
        blocking((self.lang)(), move || inner.keep_originals()).await
    }

    /// 보관본을 모두 지운다. 원본은 그대로다.
    pub async fn drop_kept(&self) -> Result<()> {
        let _one = self.keeping.lock().await;
        let inner = self.inner.clone();
        blocking((self.lang)(), move || match fs::remove_dir_all(&inner.kept) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(node_io(e, "rmdir", &inner.kept)),
            _ => Ok(()),
        })
        .await?
    }

    /// 원본이 지워져 보관본만 남은 세션 수와 크기.
    pub async fn kept_only(&self) -> Result<(usize, u64)> {
        let inner = self.inner.clone();
        blocking((self.lang)(), move || {
            let gone = inner.file_kinds().flat_map(|(kind, root)| inner.kept_without_original(kind, root, &session_files(kind, root)));
            gone.fold((0, 0), |(n, bytes), path| (n + 1, bytes + fs::metadata(path).map_or(0, |st| st.len())))
        })
        .await
    }

    /// 이 세션을 가진 다른 컴퓨터. 이 컴퓨터 제공자가 먼저다(0.x 의 `providers.find`).
    fn peer_of(&self, sid: &str) -> Option<Arc<PeerProvider>> {
        if self.inner.providers.iter().any(|p| p.owns(sid)) {
            return None;
        }
        self.peers().into_iter().find(|p| p.owns(sid))
    }

    /// 세션 id 의 제공자 id(`claude`, `@book`). 모르는 제공자, 그 제공자가 가질 수 없는 id 는 400.
    pub fn provider_id(&self, sid: &str) -> Result<String> {
        if let Some(peer) = self.peer_of(sid) {
            return Ok(peer.id());
        }
        self.inner.provider_of(sid).map(|p| match p {
            Provider::Acp(_) => sid.split(':').next().unwrap_or(ACP).to_string(),
            p => p.id().to_string(),
        })
    }

    pub fn acp(&self) -> &Acp {
        &self.acp
    }

    /// 서버가 끝날 때 등록한 에이전트의 프로세스를 정리한다.
    pub async fn close(&self) {
        self.acp.close().await;
    }

    /// 이 컴퓨터 제공자 `provider` 의 세션인가.
    pub fn owns(&self, provider: &str, sid: &str) -> bool {
        self.inner.providers.iter().any(|p| p.id() == provider && p.owns(sid))
    }

    /// 이 컴퓨터 제공자 id, 0.x 의 차례 그대로.
    pub fn provider_ids(&self) -> Vec<&'static str> {
        self.inner.providers.iter().map(Provider::id).collect()
    }

    /// 라이브 감시가 읽을 곳(`pathOf(sid)`, Antigravity 는 `dbOf(source, uuid)`). 모르는 제공자, 나쁜 id 는 400.
    pub fn watch_target(&self, sid: &str) -> Result<WatchTarget> {
        match self.inner.provider_of(sid)? {
            Provider::File { kind, root } => Ok(WatchTarget::File { host: kind.host, path: self.inner.file_of(kind, root, sid)? }),
            Provider::Antigravity => {
                let (source, uuid) = antigravity::parse_sid(sid)?;
                let dir = antigravity::SOURCES.iter().find(|(s, _)| *s == source).map_or("", |(_, d)| d);
                Ok(WatchTarget::Antigravity { db: self.inner.home_path.join(dir).join("conversations").join(format!("{uuid}.db")) })
            }
            Provider::Acp(acp) => Ok(WatchTarget::Acp(acp.clone())),
        }
    }

    /// 합친 목록: 사람 세션(Herdr 에 열린 것 먼저, 그다음 최근 활동 순) 컴퓨터마다 200개, 그 뒤에 자동 실행 세션(최근 순) 컴퓨터마다 30개.
    /// `local_only` 면 이 컴퓨터 세션만(다른 컴퓨터의 도슨트가 부르는 목록, ADR 0080). 다른 컴퓨터 세션은 그쪽이 꾸며 보냈다.
    pub async fn list(&self, local_only: bool) -> Result<Vec<JsValue>> {
        let peers = if local_only { Vec::new() } else { self.peers() };
        let lists: Vec<_> = peers
            .iter()
            .map(|p| {
                let p = p.clone();
                tokio::spawn(async move { p.list().await })
            })
            .collect();
        let (open, agents) = tokio::join!(self.herdr_sessions(), self.acp.list());
        let inner = self.inner.clone();
        let mut all = blocking((self.lang)(), move || inner.list_all(&open, agents)).await??;
        let local = self.inner.providers.len();
        for (j, list) in lists.into_iter().enumerate() {
            all.extend(list.await.unwrap_or_default().into_iter().map(|s| (local + j, s)));
        }
        let labels: Vec<String> = peers.iter().map(|p| p.label()).collect();
        let host_order = |host: &JsValue| labels.iter().position(|label| is_str(host, label)).map_or(-1.0, |j| (local + j) as f64);
        let (mut people, mut automatic): (Vec<_>, Vec<_>) = all.into_iter().partition(|(_, s)| !is_auto(s));
        people.sort_by(|a, b| compare_sessions(&a.1, &b.1, host_order));
        let updated = |s: &JsValue| s.get("updated").as_str().map(|u| u.to_utf8_lossy()).unwrap_or_default();
        automatic.sort_by(|a, b| cmp_utf16(&updated(&b.1), &updated(&a.1)));
        // 컴퓨터마다 따로 센다. 세션이 많은 컴퓨터가 다른 컴퓨터 몫을, 자동 실행이 사람 세션 몫을 가져가지 않는다 (ADR 0080, 0085).
        let capped = |entries: Vec<(usize, JsValue)>, max: usize| {
            let mut counts: HashMap<usize, usize> = HashMap::new();
            entries.into_iter().filter(move |(p, _)| {
                let count = counts.entry(if *p < local { 0 } else { *p }).or_default();
                *count += 1;
                *count <= max
            })
        };
        let mut out: Vec<Option<JsValue>> = Vec::new();
        let mut own = Vec::new();
        for (p, session) in capped(people, LIST_MAX).chain(capped(automatic, AUTO_LIST_MAX)) {
            if p < local {
                out.push(None);
                own.push((p, session));
            } else {
                out.push(Some(session));
            }
        }
        let needs_open = own.iter().any(|(p, _)| matches!(self.inner.providers[*p], Provider::File { kind, .. } if kind.holds_open));
        let open_files = if needs_open { self.open_files().await } else { None };
        let inner = self.inner.clone();
        let mut described = blocking((self.lang)(), move || inner.describe_all(own, open_files.as_deref())).await?.into_iter();
        let mut out: Vec<JsValue> = out.into_iter().map(|session| session.or_else(|| described.next()).unwrap_or_default()).collect();
        out.iter_mut().for_each(|session| redact_fields(session, &["title", "first", "recent"]));
        let mut seen: Vec<String> = Vec::new();
        for session in out.iter().filter(|s| !s.get("host").truthy() && !s.get("closed").truthy()) {
            if seen.len() >= acp::FOLDERS_MAX {
                break;
            }
            seen.extend(cwd_of(session).filter(|cwd| !seen.contains(cwd)));
        }
        self.acp.saw(seen);
        Ok(out)
    }

    /// 정규화 전사 markdown. 같은 파일(크기, 수정 시각, 서브에이전트 표시)이면 다시 쓴다.
    pub async fn transcript(&self, sid: &str) -> Result<Arc<String>> {
        self.session_text(sid).await.map(|t| t.md)
    }

    /// 전사와 어댑터 층 사실. 파일 읽기와 해석은 한 번이고 같은 캐시 항목에 둔다.
    pub async fn session_text(&self, sid: &str) -> Result<SessionText> {
        let plain = |md: String, remote: bool| blocking((self.lang)(), move || SessionText { md: Arc::new(redact_transcript(md)), facts: None, remote });
        if let Some(peer) = self.peer_of(sid) {
            return plain(peer.transcript(sid).await?, true).await;
        }
        if let Provider::Acp(acp) = self.inner.provider_of(sid)? {
            return plain(acp.transcript(sid).await?, false).await;
        }
        let (inner, sid) = (self.inner.clone(), sid.to_string());
        blocking((self.lang)(), move || inner.transcript(&sid)).await?
    }

    /// 에이전트가 알려 준 자기 세션 파일 경로 → 세션 id (docent herdr, ADR 0044).
    pub async fn resolve(&self, path: &str) -> Result<String> {
        let (inner, path) = (self.inner.clone(), path.to_string());
        let lang = (self.lang)();
        blocking(lang, move || inner.id_of(&resolve(Path::new(&path)))).await?.ok_or_else(|| Error::new(404, t(lang, "server.catalog.not_listed")))
    }

    /// Herdr 창에 열린 세션 자리. herdr 가 없거나 실패하거나 오래 걸리면 빈 표. 결과(실패 포함)는 3초 기억한다.
    async fn herdr_sessions(&self) -> Arc<OpenMap> {
        let mut cache = self.herdr.lock().await;
        if let Some((at, map)) = cache.as_ref()
            && at.elapsed() < HERDR_CACHE
        {
            return map.clone();
        }
        let (agents, spaces) = tokio::join!(self.herdr_exec(&["agent", "list"]), self.herdr_exec(&["workspace", "list"]));
        let map = match (agents.map(|a| parse(&a)), spaces.map(|w| parse(&w))) {
            (Some(Ok(a)), Some(Ok(w))) => map_sessions(&a, &w, |p| lossy(&resolve(Path::new(p)))),
            _ => Vec::new(),
        };
        let map = Arc::new(map);
        *cache = Some((Instant::now(), map.clone()));
        map
    }

    /// PATH 의 herdr, 없으면 ~/.local/bin/herdr. 한 번 돌아간 명령은 기억한다.
    async fn herdr_exec(&self, args: &[&str]) -> Option<String> {
        let found = self.herdr_bin.lock().ok().and_then(|f| f.clone());
        let candidates = match found {
            Some(bin) => vec![bin],
            None => vec![PathBuf::from("herdr"), self.inner.home_path.join(".local").join("bin").join("herdr")],
        };
        for bin in candidates {
            let mut cmd = tokio::process::Command::new(&bin);
            cmd.args(args);
            match run(cmd, HERDR_TIMEOUT, 8 * 1024 * 1024).await {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Ok((status, out)) if status.success() => {
                    if let Ok(mut f) = self.herdr_bin.lock() {
                        *f = Some(bin);
                    }
                    return Some(String::from_utf8_lossy(&out).into_owned());
                }
                _ => return None,
            }
        }
        None
    }

    /// 열린 세션 파일의 실제 경로 집합. 실패도 5초 동안 기억해 느린 lsof 를 목록마다 다시 부르지 않는다.
    async fn open_files(&self) -> Option<Arc<HashSet<PathBuf>>> {
        let mut cache = self.lsof.lock().await;
        if let Some((at, value)) = cache.as_ref()
            && at.elapsed() < LSOF_TTL
        {
            return value.clone();
        }
        let files = lsof_open_files().await;
        let value = match files {
            Some(files) => blocking((self.lang)(), move || files.into_iter().map(|f| fs::canonicalize(&f).unwrap_or_else(|_| PathBuf::from(f))).collect::<HashSet<_>>()).await.ok().map(Arc::new),
            None => None,
        };
        *cache = Some((Instant::now(), value.clone()));
        value
    }
}

/// 작업 폴더 쪽 사실: 저장소, 워크트리, 브랜치, 지워짐.
#[derive(Clone)]
struct CwdFacts {
    place: Option<Place>,
    head: JsValue,
    gone: bool,
}

/// 작업 폴더 읽기를 기다리는 시간. 넘으면 그 폴더는 저장소 정보 없이 목록에 나온다.
const CWD_WAIT: Duration = Duration::from_secs(2);
/// 작업 폴더를 읽는 스레드 수. 하나가 막혀도 나머지 폴더는 읽힌다.
const CWD_WORKERS: usize = 4;

impl Inner {
    fn provider_of(&self, sid: &str) -> Result<&Provider> {
        let provider = self.providers.iter().find(|p| p.owns(sid)).ok_or_else(|| Error::new(400, "unknown provider"))?;
        match provider {
            Provider::File { kind, root } => {
                path_of(kind, root, sid)?;
            }
            Provider::Antigravity => {
                antigravity::parse_sid(sid)?;
            }
            Provider::Acp(_) => {}
        }
        Ok(provider)
    }

    fn file_kinds(&self) -> impl Iterator<Item = (&'static FileKind, &PathBuf)> {
        self.providers.iter().filter_map(|p| if let Provider::File { kind, root } = p { Some((*kind, root)) } else { None })
    }

    fn kept_root(&self, kind: &FileKind) -> PathBuf {
        self.kept.join(kind.dir)
    }

    /// 세션 id → 읽을 파일. 원본이 지워졌고 보관본이 있으면 보관본이다.
    fn file_of(&self, kind: &FileKind, root: &Path, sid: &str) -> Result<PathBuf> {
        let path = path_of(kind, root, sid)?;
        if !path.exists() {
            let kept = path_of(kind, &self.kept_root(kind), sid)?;
            if kept.is_file() {
                return Ok(kept);
            }
        }
        Ok(path)
    }

    /// `originals` 는 방금 본 원본들. 다시 확인하지 않아야 그사이 지워진 세션이 목록에 두 번 나오지 않는다.
    fn kept_without_original(&self, kind: &FileKind, root: &Path, originals: &[PathBuf]) -> Vec<PathBuf> {
        let kept = self.kept_root(kind);
        let originals: HashSet<&Path> = originals.iter().filter_map(|path| path.strip_prefix(root).ok()).collect();
        session_files(kind, &kept).into_iter().filter(|path| path.strip_prefix(&kept).is_ok_and(|rel| !originals.contains(rel))).collect()
    }

    /// 세션 파일과 함께 전사에 들어가는 파일(Claude 서브에이전트, Gemini 의 작업 폴더 표시)도 남긴다. 하나가 실패해도 나머지는 남긴다.
    fn keep_originals(&self) {
        let (mut failed, mut last) = (0, None);
        for (kind, root) in self.file_kinds() {
            let kept = self.kept_root(kind);
            let mut keep = |path: &Path| {
                if let Ok(rel) = path.strip_prefix(root)
                    && let Err(e) = crate::archive::keep(path, &kept.join(rel))
                    && e.kind() != io::ErrorKind::NotFound
                {
                    failed += 1;
                    last = Some(e);
                }
            };
            for path in session_files(kind, root) {
                keep(&path);
                match kind.host {
                    Host::Claude => subagent_files(&path).iter().for_each(|p| keep(p)),
                    Host::Gemini => path.ancestors().skip(2).take(2).map(|dir| dir.join(".project_root")).filter(|p| p.is_file()).for_each(|p| keep(&p)),
                    _ => {}
                }
            }
        }
        if let Some(e) = last {
            eprintln!("docent: 원본 기록 {failed}개를 보관하지 못했어요 ({e})");
        }
    }

    /// 작업 폴더별 git 위치. 폴더 구조는 잘 바뀌지 않아 기억한다.
    // ponytail: 넘치면 통째로 비운다(0.x 는 오래된 것부터). 목록 결과는 같고 넘친 직후 한 번 다시 읽을 뿐이다.
    fn place_of(&self, cwd: &str) -> Option<Place> {
        if let Some(place) = self.caches.lock().ok()?.places.get(cwd) {
            return place.clone();
        }
        let place = git_location(cwd);
        let mut caches = self.caches.lock().ok()?;
        if caches.places.len() >= PLACES_MAX {
            caches.places.clear();
        }
        caches.places.insert(cwd.to_string(), place.clone());
        place
    }

    /// 작업 폴더마다 사실을 모은다. 세션의 작업 폴더를 읽는 곳은 여기뿐이다.
    /// 읽기는 따로 띄운 스레드에서 하고 `wait` 까지만 기다린다. macOS 권한 창이 대답을 기다리면 그 폴더의 open() 이 끝나지 않아
    /// 세션 목록 전체(웹, 봇)가 멈췄다(2026-12-07 맥미니, 외장 볼륨). 늦은 폴더는 이번 목록에서 저장소 정보 없이 나오고,
    /// 그 읽기가 끝날 때까지 다음 목록에서도 건너뛴다(`stalled`). 기다림 안에 끝나는 읽기는 겹쳐도 건너뛰지 않는다.
    // ponytail: 막힌 폴더에 묶인 스레드는 대답이 올 때까지 남는다. 막힌 뒤로는 건너뛰므로 막히기 전 기다림(2초) 사이에 겹친 목록 수만큼이 최대다.
    fn cwd_facts(self: &Arc<Self>, cwds: Vec<String>, wait: Duration) -> HashMap<String, CwdFacts> {
        let todo: Vec<String> = match self.caches.lock() {
            Ok(caches) => cwds.into_iter().filter(|c| !caches.stalled.contains(c)).collect(),
            Err(_) => return HashMap::new(),
        };
        let expected = todo.len();
        let mut out = HashMap::with_capacity(expected);
        if expected == 0 {
            return out;
        }
        let queue = Arc::new(Mutex::new(todo.into_iter()));
        // 이 목록의 일꾼이 지금 읽는 폴더. 이 잠금을 쥔 채로 `stalled` 를 고쳐 "늦음 표시"와 "읽기 끝" 이 엇갈리지 않게 한다.
        let reading: Arc<Mutex<HashSet<String>>> = Arc::default();
        let heads: Arc<Mutex<HashMap<PathBuf, JsValue>>> = Arc::default();
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..CWD_WORKERS.min(expected) {
            let (inner, queue, reading, heads, tx) = (self.clone(), queue.clone(), reading.clone(), heads.clone(), tx.clone());
            let _ = std::thread::Builder::new().name("docent-cwd".into()).spawn(move || {
                while let Some(cwd) = queue.lock().ok().and_then(|mut q| q.next()) {
                    if let Ok(mut r) = reading.lock() {
                        r.insert(cwd.clone());
                    }
                    let facts = inner.read_cwd(&cwd, &heads);
                    if let Ok(mut r) = reading.lock() {
                        r.remove(&cwd);
                        if let Ok(mut caches) = inner.caches.lock() {
                            caches.stalled.remove(&cwd);
                        }
                    }
                    if tx.send((cwd, facts)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let deadline = Instant::now() + wait;
        while out.len() < expected {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok((cwd, facts)) => {
                    out.insert(cwd, facts);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    // 남은 폴더는 늦게 풀린 일꾼이 더 꺼내지 않게 비운다. 다음 목록이 새로 읽는다.
                    if let Ok(mut q) = queue.lock() {
                        q.by_ref().for_each(drop);
                    }
                    if let Ok(r) = reading.lock() {
                        let mut slow: Vec<&String> = r.iter().collect();
                        slow.sort();
                        if let Ok(mut caches) = self.caches.lock() {
                            caches.stalled.extend(r.iter().cloned());
                        }
                        let slow: Vec<&str> = slow.into_iter().map(String::as_str).collect();
                        eprintln!("docent: 작업 폴더를 {}초 안에 읽지 못해 저장소 정보 없이 보여요 ({}). macOS 라면 그 컴퓨터 화면의 권한 창을 확인하세요.", wait.as_secs(), slow.join(", "));
                    }
                    break;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        out
    }

    /// 작업 폴더 하나의 저장소, 브랜치, 지워짐. 같은 목록 안에서 같은 gitdir 의 HEAD 는 한 번만 읽는다.
    fn read_cwd(&self, cwd: &str, heads: &Mutex<HashMap<PathBuf, JsValue>>) -> CwdFacts {
        let place = self.place_of(cwd);
        let head = match place.as_ref().and_then(|p| p.gitdir.as_ref()) {
            Some(gitdir) => match heads.lock().ok().and_then(|h| h.get(gitdir).cloned()) {
                Some(head) => head,
                None => {
                    let head = head_of(gitdir);
                    if let Ok(mut h) = heads.lock() {
                        h.insert(gitdir.clone(), head.clone());
                    }
                    head
                }
            },
            None => JsValue::Null,
        };
        let gone = Path::new(cwd).is_absolute() && fs::metadata(cwd).err().is_some_and(|e| matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory));
        CwdFacts { place, head, gone }
    }

    fn list_all(&self, open: &OpenMap, mut agents: Vec<(String, String, acp::Session)>) -> Result<Vec<(usize, JsValue)>> {
        let now = now_ms();
        let mut out = Vec::new();
        for (i, provider) in self.providers.iter().enumerate() {
            let listed = match provider {
                Provider::File { kind, root } => self.list_files(kind, root, open, now)?,
                Provider::Antigravity => self.list_antigravity(open, now),
                Provider::Acp(_) => self.list_acp(std::mem::take(&mut agents), now),
            };
            out.extend(listed.into_iter().map(|s| (i, s)));
        }
        Ok(out)
    }

    /// 자동 실행 종류를 붙인다. `auto` 는 제공자가 먼저 정한 값이다.
    fn with_auto(&self, mut session: JsObject, auto: JsValue, now: f64) -> JsValue {
        let mut probe = session.clone();
        probe.set("auto", auto);
        if let Some(kind) = auto_kind_of(&JsValue::Object(probe), &self.home, &self.rules, now, PLATFORM) {
            session.set("auto", s(&kind));
        }
        JsValue::Object(session)
    }

    /// 머리 읽기는 파일이 바뀐 것만. 이어 쓰는 세션은 머리가 한 번 다 찼으면 다시 읽지 않는다.
    fn list_files(&self, kind: &FileKind, root: &Path, open: &OpenMap, now: f64) -> Result<Vec<JsValue>> {
        let mut paths = session_files(kind, root);
        paths.extend(self.kept_without_original(kind, root, &paths));
        let kept = self.kept_root(kind);
        // 사라진 파일의 기억은 지운다.
        if let Ok(mut caches) = self.caches.lock() {
            let seen: HashSet<&PathBuf> = paths.iter().collect();
            let ours = |path: &PathBuf| path.starts_with(root) || path.starts_with(&kept);
            caches.metas.retain(|path, _| !ours(path) || seen.contains(path));
            caches.recents.retain(|path, _| !ours(path) || seen.contains(path));
        }
        let mut out = Vec::new();
        for path in paths {
            let Ok(st) = fs::metadata(&path) else { continue };
            if st.len() == 0 {
                continue;
            }
            let (mtime, size) = (st.modified().ok(), st.len());
            let cached = self.caches.lock().ok().and_then(|c| {
                c.metas.get(&path).filter(|m| m.mtime == mtime || (m.m.truthy() && m.full && size >= m.size)).map(|m| m.m.clone())
            });
            let path_str = lossy(&path);
            let m = match cached {
                Some(m) => m,
                None => {
                    let head = String::from_utf8_lossy(&read_range(&path, 0, kind.head_bytes)?).into_owned();
                    let full = size >= kind.head_bytes;
                    let m = kind.host.meta(&head, &path_str, full).map_err(|e| Error::internal(e.0))?;
                    if let Ok(mut c) = self.caches.lock() {
                        c.metas.insert(path.clone(), Meta { mtime, size, full, m: m.clone() });
                    }
                    m
                }
            };
            if !m.truthy() {
                continue;
            }
            let rel = rel_of(if path.starts_with(root) { root } else { &kept }, &path);
            let cwd = m.get("cwd").clone();
            let project = if cwd.truthy() { paths::basename(&string_of(&cwd), "") } else { rel.split('/').next().unwrap_or("").to_string() };
            let mut session = JsObject::new();
            session.set("id", s(&format!("{}:{rel}", kind.host.id())));
            session.set("provider", s(kind.host.id()));
            session.set("title", m.get("title").clone());
            session.set("project", s(&project));
            session.set("cwd", cwd);
            session.set("started", m.get("started").clone());
            session.set("updated", s(&to_iso_string(js_round(ms_of(mtime))).unwrap_or_default()));
            session.set("bytes", JsValue::Number(size as f64));
            session.set("first", m.get("first").or(&JsValue::Null).clone());
            session.set("host", JsValue::Null);
            session.set("home", s(&self.home));
            if let Some(place) = herdr_entry_for(open, &path_str) {
                session.set("herdr", place.clone());
            }
            out.push(self.with_auto(session, m.get("auto").clone(), now));
        }
        Ok(out)
    }

    fn list_antigravity(&self, open: &OpenMap, now: f64) -> Vec<JsValue> {
        antigravity::list(&self.home_path, |uuid| herdr_entry_for_id(open, uuid).is_some())
            .into_iter()
            .map(|l| {
                let uuid = l.id.rsplit('/').next().unwrap_or("");
                let mut session = JsObject::new();
                session.set("id", s(&l.id));
                session.set("provider", s(ANTIGRAVITY));
                session.set("title", s(&l.title));
                session.set("project", s(&l.project));
                session.set("cwd", l.cwd.as_deref().map_or(JsValue::Null, s));
                session.set("started", JsValue::Null);
                session.set("updated", s(&l.updated));
                // 본문 db 가 없는 옛 대화는 크기를 모른다. 0 으로 두면 홈 폴더 대화가 짧은 시험으로 숨는다.
                if let Some(bytes) = l.bytes {
                    session.set("bytes", JsValue::Number(bytes as f64));
                }
                session.set("first", JsValue::Null);
                session.set("host", JsValue::Null);
                session.set("home", s(&self.home));
                if let Some(place) = herdr_entry_for_id(open, uuid) {
                    session.set("herdr", place.clone());
                }
                let mut probe = session.clone();
                if let Some(open) = l.open {
                    session.set("open", JsValue::Bool(open));
                }
                probe.set("auto", if l.worker { s("worker") } else { JsValue::Undefined });
                if let Some(kind) = auto_kind_of(&JsValue::Object(probe), &self.home, &self.rules, now, PLATFORM) {
                    session.set("auto", s(&kind));
                }
                JsValue::Object(session)
            })
            .collect()
    }

    fn list_acp(&self, agents: Vec<(String, String, acp::Session)>, now: f64) -> Vec<JsValue> {
        let text = |v: &str| if v.is_empty() { JsValue::Null } else { s(v) };
        agents
            .into_iter()
            .map(|(agent, sid, listed)| {
                let mut session = JsObject::new();
                session.set("id", s(&sid));
                session.set("provider", s(&agent));
                session.set("title", text(&listed.title));
                session.set("project", s(&paths::basename(&listed.cwd, "")));
                session.set("cwd", text(&listed.cwd));
                session.set("started", JsValue::Null);
                session.set("updated", listed.updated.as_deref().map_or(JsValue::Null, s));
                session.set("first", JsValue::Null);
                session.set("host", JsValue::Null);
                session.set("home", s(&self.home));
                self.with_auto(session, JsValue::Undefined, now)
            })
            .collect()
    }

    /// 목록에 보일 세션에 저장소, 브랜치, 워크트리, 최근 작업, 닫힘, 지금 열림을 붙인다. 같은 차례로 돌려준다.
    fn describe_all(self: &Arc<Self>, top: Vec<(usize, JsValue)>, open: Option<&HashSet<PathBuf>>) -> Vec<JsValue> {
        let mut seen = HashSet::new();
        let cwds: Vec<String> = top.iter().filter_map(|(_, s)| cwd_of(s)).filter(|c| seen.insert(c.clone())).collect();
        let facts = self.cwd_facts(cwds, CWD_WAIT);
        top.into_iter()
            .map(|(i, session)| match &self.providers[i] {
                Provider::File { kind, root } => self.describe_file(kind, root, &session, open.filter(|_| kind.holds_open), &facts),
                Provider::Antigravity => self.describe_antigravity(&session, &facts),
                Provider::Acp(_) => {
                    let mut out = spread(&session);
                    self.place_fields(&mut out, &session, &facts);
                    if gone(&session, &facts) {
                        out.set("closed", JsValue::Bool(true));
                    }
                    JsValue::Object(out)
                }
            })
            .collect()
    }

    /// 저장소, 워크트리, 브랜치를 펼친다(`...(cwd ? {repo} : {})`, `...(worktree ? {worktree} : {})`, `...head`).
    /// 시간 안에 읽지 못한 작업 폴더는 아무것도 붙이지 않는다.
    fn place_fields(&self, out: &mut JsObject, session: &JsValue, facts: &HashMap<String, CwdFacts>) {
        let Some(cwd) = cwd_of(session) else {
            if session.get("cwd").truthy() {
                out.set("repo", JsValue::Null);
            }
            return;
        };
        let Some(f) = facts.get(&cwd) else { return };
        out.set("repo", f.place.as_ref().map_or(JsValue::Null, |p| s(&p.repo)));
        if let Some(worktree) = f.place.as_ref().and_then(|p| p.worktree.as_deref()).filter(|w| !w.is_empty()) {
            out.set("worktree", s(worktree));
        }
        out.spread(&f.head);
    }

    fn describe_file(&self, kind: &FileKind, root: &Path, session: &JsValue, open: Option<&HashSet<PathBuf>>, facts: &HashMap<String, CwdFacts>) -> JsValue {
        let sid = string_of(session.get("id"));
        let mut out = spread(session);
        self.place_fields(&mut out, session, facts);
        // 자동 실행 세션은 짧은 카드로만 보여 최근 작업 꼬리를 읽지 않는다.
        let line = if is_auto(session) { String::new() } else { self.recent(kind, root, &sid).unwrap_or_default() };
        if !line.is_empty() {
            out.set("recent", s(&line));
        }
        if gone(session, facts) {
            out.set("closed", JsValue::Bool(true));
        }
        if let Some(set) = open {
            let real = self.file_of(kind, root, &sid).ok().and_then(|p| fs::canonicalize(p).ok());
            out.set("open", JsValue::Bool(real.is_some_and(|r| set.contains(&r))));
        }
        JsValue::Object(out)
    }

    fn describe_antigravity(&self, session: &JsValue, facts: &HashMap<String, CwdFacts>) -> JsValue {
        let mut out = spread(session);
        let db = antigravity::parse_sid(&string_of(session.get("id"))).ok().and_then(|(source, uuid)| {
            let dir = antigravity::SOURCES.iter().find(|(s, _)| *s == source)?.1;
            Some(self.home_path.join(dir).join("conversations").join(format!("{uuid}.db"))).filter(|db| db.is_file())
        });
        let (started, first) = db.as_deref().map_or((None, None), antigravity::digest);
        if let Some(started) = started.filter(|s| !s.is_empty()) {
            out.set("started", s(&started));
        }
        if let Some(first) = first {
            out.set("first", s(&first));
        }
        self.place_fields(&mut out, session, facts);
        let line = match (&db, is_auto(session)) {
            (Some(db), false) => antigravity::recent(db),
            _ => String::new(),
        };
        if !line.is_empty() {
            out.set("recent", s(&line));
        }
        if gone(session, facts) {
            out.set("closed", JsValue::Bool(true));
        }
        JsValue::Object(out)
    }

    /// 최근 작업 한 줄. 파일이 바뀌었을 때만 꼬리를 다시 읽는다.
    fn recent(&self, kind: &FileKind, root: &Path, sid: &str) -> Result<String> {
        let path = self.file_of(kind, root, sid)?;
        let st = fs::metadata(&path)?;
        let mtime = st.modified().ok();
        if let Some(line) = self.caches.lock().ok().and_then(|c| c.recents.get(&path).filter(|(t, _)| *t == mtime).map(|(_, l)| l.clone())) {
            return Ok(line);
        }
        let size = st.len();
        let mut line = String::new();
        for bytes in RECENT_TAIL_BYTES {
            let tail = read_tail(&path, bytes, size)?;
            line = recent_line(&kind.host.events(&tail).map_err(|e| Error::internal(e.0))?);
            if !line.is_empty() || bytes >= size {
                break;
            }
        }
        if let Ok(mut c) = self.caches.lock() {
            c.recents.insert(path, (mtime, line.clone()));
        }
        Ok(line)
    }

    fn transcript(&self, sid: &str) -> Result<SessionText> {
        let (kind, root) = match self.provider_of(sid)? {
            Provider::File { kind, root } => (*kind, root),
            Provider::Antigravity => {
                let (source, uuid) = antigravity::parse_sid(sid)?;
                let dir = antigravity::SOURCES.iter().find(|(s, _)| *s == source).map_or("", |(_, d)| d);
                let target = antigravity::Target { source, uuid: uuid.to_string(), root: lossy(&self.home_path.join(dir)) };
                return Ok(SessionText { md: Arc::new(redact_transcript(antigravity::transcript(&target)?)), facts: None, remote: false });
            }
            // `session_text` 가 먼저 맡는다.
            Provider::Acp(_) => return Err(Error::new(400, "bad session id")),
        };
        let path = self.file_of(kind, root, sid)?;
        let st = stat(&path)?;
        if st.len() > MAX_SESSION_BYTES {
            return Err(Error::new(413, "session too large"));
        }
        let stamp = if kind.host == Host::Claude { subagent_stamp(&path) } else { String::new() };
        let version = format!("{}:{:?}:{stamp}", st.len(), st.modified().ok());
        if let Some(hit) = self.caches.lock().ok().and_then(|c| c.transcripts.iter().find(|(p, v, _)| *p == path && *v == version).map(|(_, _, t)| t.clone())) {
            return Ok(hit);
        }
        let bytes = fs::read(&path).map_err(|e| node_io(e, "open", &path))?;
        let text = String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        let (md, facts) = kind.host.transcript_and_facts(&text, &lossy(&path)).map_err(|e| Error::internal(e.0))?;
        // 모델로 가는 길과 화면이 모두 이 글을 쓴다(ADR 0162). 결정은 작업 지도에 전사와 따로 들어간다.
        let facts = facts.map(|mut facts| {
            for d in &mut facts.decisions {
                d.what = redact_text(&d.what).into_owned();
                d.why = d.why.take().map(|why| redact_text(&why).into_owned());
            }
            Arc::new(facts)
        });
        let md = SessionText { md: Arc::new(redact_transcript(md)), facts, remote: false };
        if let Ok(mut c) = self.caches.lock() {
            c.transcripts.retain(|(p, ..)| *p != path);
            c.transcripts.push((path, version, md.clone()));
            if c.transcripts.len() > TRANSCRIPT_CACHE {
                c.transcripts.remove(0);
            }
        }
        Ok(md)
    }

    /// 목록이 보지 않는 자리의 파일, 아직 저장되지 않은 새 세션의 빈 파일은 None.
    fn id_of(&self, path: &Path) -> Option<String> {
        self.providers.iter().find_map(|provider| {
            let Provider::File { kind, root } = provider else { return None };
            if !listable(kind, root, path) || !fs::metadata(path).is_ok_and(|st| st.is_file() && st.len() > 0) {
                return None;
            }
            Some(format!("{}:{}", kind.host.id(), rel_of(root, path)))
        })
    }
}

/// 세션의 작업 폴더(비지 않은 글).
fn cwd_of(session: &JsValue) -> Option<String> {
    session.get("cwd").as_str().map(|c| c.to_utf8_lossy()).filter(|c| !c.is_empty())
}

/// 작업 폴더가 지워졌는가. 절대 경로가 아니거나 시간 안에 읽지 못했으면 모른다(거짓).
fn gone(session: &JsValue, facts: &HashMap<String, CwdFacts>) -> bool {
    cwd_of(session).and_then(|c| facts.get(&c)).is_some_and(|f| f.gone)
}

/// 목록이 보는 자리인가: root 아래 `depth` 단계 폴더 안에 있고 이름이 맞는 파일. 목록, id → 경로, 경로 → id 가 같은 규칙을 쓴다.
fn listable(kind: &FileKind, root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else { return false };
    let parts: Vec<_> = rel.components().collect();
    parts.len() == kind.depth + 1 && parts.last().and_then(|c| c.as_os_str().to_str()).is_some_and(|n| kind.matches(n))
}

/// root 기준 상대 경로. 세션 id 에는 운영체제와 관계없이 `/` 로 쓴다.
fn rel_of(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).map(|rel| rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")).unwrap_or_default()
}

/// 세션 id(`<제공자>:<root 기준 상대 경로>`) → 파일 경로. 목록이 보지 않는 자리면 400.
fn path_of(kind: &FileKind, root: &Path, sid: &str) -> Result<PathBuf> {
    let rest = &sid[kind.host.id().len() + 1..];
    let path = resolve(&root.join(rest));
    if listable(kind, root, &path) { Ok(path) } else { Err(Error::new(400, "bad session id")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_root_tells_same_named_repos_apart_and_joins_worktrees() {
        let dir = tempfile::tempdir().unwrap();
        let at = |p: &str| dir.path().join(p);
        for p in ["a/web/.git/worktrees/fix", "a/web/src", "b/web/.git", "trees/fix"] {
            fs::create_dir_all(at(p)).unwrap();
        }
        fs::write(at("trees/fix/.git"), format!("gitdir: {}\n", at("a/web/.git/worktrees/fix").display())).unwrap();
        fs::write(at("a/web/.git/worktrees/fix/gitdir"), format!("{}\n", at("trees/fix/.git").display())).unwrap();
        // 받은 폴더가 남의 저장소나 그 워크트리인 척해도 같은 저장소로 보지 않는다. 서브모듈은 그대로 알아본다.
        for (dir, target) in [("fake/web", "a/web/.git"), ("fake2/web", "a/web/.git/worktrees/fix"), ("a/web/sub", "a/web/.git/modules/sub")] {
            fs::create_dir_all(at(dir)).unwrap();
            fs::create_dir_all(at(target)).unwrap();
            fs::write(at(dir).join(".git"), format!("gitdir: {}\n", at(target).display())).unwrap();
        }
        #[cfg(unix)]
        {
            fs::create_dir_all(at("fake3/web")).unwrap();
            std::os::unix::fs::symlink(at("a/web/.git"), at("fake3/web/.git")).unwrap();
            assert_eq!(repo_root(&lossy(&at("fake3/web"))), None);
        }
        assert_eq!(repo_root(&lossy(&at("fake/web"))), None);
        assert_eq!(repo_root(&lossy(&at("fake2/web"))), None);
        assert!(repo_root(&lossy(&at("a/web/sub"))).is_some_and(|root| root.ends_with("modules/sub")));
        let root = |p: &str| repo_root(at(p).to_str().unwrap());
        assert!(root("a/web/src").is_some());
        assert_eq!(root("a/web/src"), root("trees/fix"));
        assert_ne!(root("a/web"), root("b/web"));
    }

    #[test]
    fn paths_and_git_rules() {
        // Node `path.resolve` 처럼 Windows 는 "/a" 를 현재 드라이브 루트(D:\) 아래로 푼다.
        let root = std::env::current_dir().unwrap().ancestors().last().unwrap().to_path_buf();
        assert_eq!(resolve(Path::new("/a/b/../c/./d/")), root.join("a/c/d"));
        assert_eq!(worktree_common("/r/.git/worktrees/x"), Some("/r/.git".into()));
        assert_eq!(worktree_common("/r/.git/worktrees/x/"), Some("/r/.git".into()));
        assert_eq!(worktree_common("/r/.git/modules/x"), None);
        let claude = &FILE_KINDS[1];
        let root = Path::new("/h/.claude/projects");
        assert!(listable(claude, root, Path::new("/h/.claude/projects/p/s.jsonl")));
        assert!(!listable(claude, root, Path::new("/h/.claude/projects/s.jsonl")));
        assert!(path_of(claude, root, "claude:p/../../x/s.jsonl").is_err());
        assert_eq!(rel_of(root, Path::new("/h/.claude/projects/p/s.jsonl")), "p/s.jsonl");
        assert!(FILE_KINDS[2].matches("rollout-.jsonl") && !FILE_KINDS[2].matches("x.jsonl"));
    }

    /// 도구가 원본을 지워도 보관한 세션은 같은 id 로 목록에 남고 서브에이전트까지 읽힌다. 보관본을 지우면 사라진다.
    #[tokio::test]
    async fn a_kept_session_outlives_its_original() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join(".claude/projects/p");
        fs::create_dir_all(project.join("s1/subagents")).unwrap();
        let line = |text: &str| format!("{{\"type\":\"user\",\"timestamp\":\"2026-01-01T00:00:00.000Z\",\"cwd\":\"/w\",\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}\n");
        fs::write(project.join("s1.jsonl"), line("보관할 질문")).unwrap();
        fs::write(project.join("s1/subagents/agent-a.jsonl"), line("하위 작업")).unwrap();
        fs::write(project.join("s2.jsonl"), line("남는 세션")).unwrap();
        let catalog = Catalog::new(dir.path(), &dir.path().join("state"), &JsValue::Undefined, Arc::new(|| Lang::Ko));
        let ids = async || {
            let mut ids: Vec<String> = catalog.list(true).await.unwrap().iter().map(|s| string_of(s.get("id"))).collect();
            ids.sort();
            ids
        };
        let both = ["claude:p/s1.jsonl", "claude:p/s2.jsonl"];
        catalog.keep_originals().await.unwrap();
        assert_eq!(ids().await, both);
        assert_eq!(catalog.kept_only().await.unwrap(), (0, 0));

        fs::remove_file(project.join("s1.jsonl")).unwrap();
        fs::remove_dir_all(project.join("s1")).unwrap();
        assert_eq!(ids().await, both);
        assert_eq!(catalog.kept_only().await.unwrap().0, 1);
        assert!(catalog.transcript(both[0]).await.unwrap().contains("보관할 질문"));
        assert_eq!(subagent_files(&dir.path().join("state/archive/.claude/projects/p/s1.jsonl")).len(), 1);

        catalog.drop_kept().await.unwrap();
        assert_eq!(ids().await, both[1..]);
        assert!(catalog.transcript(both[0]).await.is_err() && project.join("s2.jsonl").exists());
    }

    /// 권한 창처럼 open() 이 끝나지 않는 작업 폴더(.git 자리에 FIFO)가 있어도 목록 꾸미기는 시간 안에 끝나고,
    /// 다른 폴더는 읽히며, 막힌 폴더는 풀린 뒤 다시 읽힌다.
    #[cfg(unix)]
    #[test]
    fn a_blocked_work_folder_does_not_hold_the_list() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let slow = dir.path().join("slow");
        let fast = dir.path().join("fast");
        fs::create_dir(&slow).unwrap();
        fs::create_dir_all(fast.join(".git")).unwrap();
        fs::write(fast.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let fifo = slow.join(".git");
        let c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let inner = Arc::new(Inner { kept: dir.path().join("archive"), home: String::new(), home_path: dir.path().to_path_buf(), rules: vec![], providers: vec![], caches: Mutex::default() });
        let (slow, fast) = (lossy(&slow), lossy(&fast));
        let long = Duration::from_secs(5);

        let started = Instant::now();
        let first = inner.cwd_facts(vec![slow.clone(), fast.clone()], Duration::from_secs(1));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(!first.contains_key(&slow));
        assert_eq!(first[&fast].head, JsValue::object([("branch", s("main"))]));
        assert!(inner.caches.lock().unwrap().stalled.contains(&slow));

        // 막힌 폴더는 다시 읽으러 가지 않아 기다리지 않는다.
        let started = Instant::now();
        let second = inner.cwd_facts(vec![slow.clone(), fast.clone()], long);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(!second.contains_key(&slow) && second.contains_key(&fast));

        // 대답이 오면(쓰는 쪽이 열고 닫음) 표시가 풀리고 다음 목록에서 읽힌다. macOS 는 쓰는 쪽이 읽는 쪽이 깨기 전에 닫으면
        // 읽는 쪽이 다시 잠들어서, 풀릴 때까지 잠깐 열었다 닫기를 되풀이한다. 읽는 쪽이 없으면 여는 것이 실패할 뿐이다.
        let until = Instant::now() + long;
        while inner.caches.lock().unwrap().stalled.contains(&slow) && Instant::now() < until {
            use std::os::unix::fs::OpenOptionsExt;
            if let Ok(writer) = fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&fifo) {
                std::thread::sleep(Duration::from_millis(50));
                drop(writer);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!inner.caches.lock().unwrap().stalled.contains(&slow));
        let third = inner.cwd_facts(vec![slow.clone()], long);
        assert_eq!(third[&slow].place.as_ref().map(|p| p.repo.as_str()), Some("slow"));
    }
}

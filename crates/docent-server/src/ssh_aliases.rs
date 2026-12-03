//! 다른 컴퓨터(peers)에 닿는 ssh 별칭 찾기(`app/ssh-aliases.mjs`, ADR 0067). 이 컴퓨터의 ~/.ssh/config 에서 구체적인 Host 별칭을 모으고,
//! `ssh -G` 로 실제 HostName 을 풀어, peer 주소와 같은 컴퓨터를 가리키는 별칭을 고른다.
//! 별칭 이름만 돌려준다. 사용자 이름, 키 경로, 포트는 어디에도 싣지 않는다. 설정 파일은 읽기만 한다.
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use docent_core::js::{cmp_utf16, is_js_space, utf16_len};
use reqwest::Url;
use tokio::sync::watch;

use crate::catalog::{resolve, run};

const TTL: Duration = Duration::from_secs(600);
const EXEC_TIMEOUT: Duration = Duration::from_millis(2000);
const EXEC_BOUND: Duration = Duration::from_millis(2500);
const LOOKUP_TIMEOUT: Duration = Duration::from_millis(2000);
const WAIT: Duration = Duration::from_millis(1000);
const MAX_INCLUDE_DEPTH: usize = 5;

fn is_space(c: char) -> bool {
    u16::try_from(c as u32).is_ok_and(is_js_space)
}

/// 따옴표와 공백으로 나눈 단어들(`/"([^"]*)"|(\S+)/g`). 주석(#)은 따옴표 밖에서만 시작한다.
fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    loop {
        rest = rest.trim_start_matches(is_space);
        if rest.is_empty() {
            return out;
        }
        if let Some(quoted) = rest.strip_prefix('"')
            && let Some(end) = quoted.find('"')
        {
            out.push(quoted[..end].to_string());
            rest = &quoted[end + 1..];
            continue;
        }
        let end = rest.find(is_space).unwrap_or(rest.len());
        if rest.starts_with('#') {
            return out;
        }
        out.push(rest[..end].to_string());
        rest = &rest[end..];
    }
}

/// `line.replace(/^\s*(\S+?)\s*=\s*/, "$1 ")`: `Key = value` 와 `Key=value` 를 `Key value` 로.
fn unequal(line: &str) -> String {
    let rest = line.trim_start_matches(is_space);
    let run_end = rest.find(is_space).unwrap_or(rest.len());
    let run = &rest[..run_end];
    let (key, after) = match run.char_indices().skip(1).find(|(_, c)| *c == '=') {
        Some((at, _)) => (&run[..at], &rest[at..]),
        None => {
            let after = rest[run_end..].trim_start_matches(is_space);
            if run.is_empty() || !after.starts_with('=') {
                return line.to_string();
            }
            (run, after)
        }
    };
    format!("{key} {}", after[1..].trim_start_matches(is_space))
}

/// `*`, `?` 만 있는 단순 glob 이 이름 전체와 맞는가.
fn glob_match(pattern: &[char], name: &[char]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => (0..=name.len()).any(|i| glob_match(rest, &name[i..])),
        Some(('?', rest)) => !name.is_empty() && glob_match(rest, &name[1..]),
        Some((c, rest)) => name.first() == Some(c) && glob_match(rest, &name[1..]),
    }
}

/// `*`, `?` 를 마지막 경로 조각에서만 푼다.
fn expand_glob(pattern: &str) -> Vec<String> {
    if !pattern.contains(['*', '?']) {
        return vec![pattern.to_string()];
    }
    let Some(at) = pattern.rfind(['/', std::path::MAIN_SEPARATOR]) else { return Vec::new() };
    let (dir, base) = (&pattern[..at], &pattern[at + 1..]);
    if dir.contains(['*', '?']) {
        return Vec::new();
    }
    let dir = if dir.is_empty() { "/" } else { dir };
    let base: Vec<char> = base.chars().collect();
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = entries.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| glob_match(&base, &n.chars().collect::<Vec<_>>())).collect();
    names.sort_by(|a, b| cmp_utf16(a, b));
    names.into_iter().map(|n| Path::new(dir).join(n).to_string_lossy().into_owned()).collect()
}

/// Node `path.join(a, b)`.
fn join(a: &Path, b: &str) -> String {
    resolve(Path::new(&format!("{}/{b}", a.display()))).to_string_lossy().into_owned()
}

/// 파일 하나의 Host 별칭들. Include 를 따라가고, 와일드카드·부정 패턴·Match 블록은 건너뛴다.
fn aliases_in(file: &str, ssh_dir: &Path, home: &Path, depth: usize, seen: &mut HashSet<String>) -> Vec<String> {
    if depth > MAX_INCLUDE_DEPTH || !seen.insert(file.to_string()) {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(file) else { return Vec::new() };
    let text = String::from_utf8_lossy(&bytes);
    let mut out = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let parts = words(&unequal(raw));
        let Some(key) = parts.first().map(|k| k.to_lowercase()) else { continue };
        if key == "include" {
            for pattern in &parts[1..] {
                let path = if let Some(rest) = pattern.strip_prefix('~') {
                    join(home, rest)
                } else if Path::new(pattern).is_absolute() {
                    pattern.clone()
                } else {
                    join(ssh_dir, pattern)
                };
                for included in expand_glob(&path) {
                    out.extend(aliases_in(&included, ssh_dir, home, depth + 1, seen));
                }
            }
        } else if key == "host" {
            for name in &parts[1..] {
                if name.contains(['*', '?', '!']) || name.starts_with('-') || name.contains(|c: char| is_space(c) || c == ',') {
                    continue;
                }
                out.push(name.clone());
            }
        }
    }
    out
}

/// `ssh -G` 출력에서 hostname 만. 풀리지 않으면 None.
fn hostname_of(output: &str) -> Option<String> {
    let line = output.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).find(|l| l.to_lowercase().starts_with("hostname "))?;
    let host = docent_core::js::trim(&line[9..]).to_lowercase();
    (!host.is_empty()).then_some(host)
}

fn is_loopback(address: &str) -> bool {
    address == "::1" || address.starts_with("127.")
}

async fn addresses_of(host: &str) -> Vec<String> {
    if host.parse::<IpAddr>().is_ok() {
        return vec![host.to_string()];
    }
    match tokio::time::timeout(LOOKUP_TIMEOUT, tokio::net::lookup_host((host, 0))).await {
        Ok(Ok(found)) => found.map(|a| a.ip().to_string()).collect(),
        _ => Vec::new(),
    }
}

struct Profile {
    alias: String,
    hostname: String,
}

type Slot<T> = (Instant, watch::Receiver<Option<T>>);

/// 별칭 찾기. 풀이 결과(실패도)와 ssh 설정은 10분 기억한다.
pub struct SshAliases {
    home: PathBuf,
    profiles: Mutex<Option<Slot<Arc<Vec<Profile>>>>>,
    results: Mutex<HashMap<(String, String), Slot<Option<String>>>>,
}

/// `f` 를 뒤에서 돌리고 결과를 기다릴 수 있는 받는 쪽을 돌려준다. 작업이 실패해 보내지 못하면 기다리는 쪽은 None 을 받는다.
fn spawn_slot<T: Send + Sync + 'static>(f: impl Future<Output = T> + Send + 'static) -> watch::Receiver<Option<T>> {
    let (tx, rx) = watch::channel(None);
    tokio::spawn(async move {
        let _ = tx.send(Some(f.await));
    });
    rx
}

async fn wait<T: Clone>(mut rx: watch::Receiver<Option<T>>) -> Option<T> {
    rx.wait_for(Option::is_some).await.ok().and_then(|v| v.clone())
}

impl SshAliases {
    pub fn new(home: PathBuf) -> Self {
        Self { home, profiles: Mutex::default(), results: Mutex::default() }
    }

    /// 별칭 이름 또는 None. 처음 풀이가 1초 안에 안 끝나면 None 을 먼저 주고 뒤에서 계속 푼다.
    pub async fn alias_for(self: &Arc<Self>, name: &str, base: &str) -> Option<String> {
        let key = (name.to_string(), base.to_string());
        let rx = {
            let mut results = self.results.lock().unwrap_or_else(PoisonError::into_inner);
            match results.get(&key) {
                Some((at, rx)) if at.elapsed() < TTL => rx.clone(),
                _ => {
                    let me = self.clone();
                    let (name, base) = key.clone();
                    let rx = spawn_slot(async move { me.compute(&name, &base).await });
                    results.insert(key, (Instant::now(), rx.clone()));
                    rx
                }
            }
        };
        tokio::time::timeout(WAIT, wait(rx)).await.ok().flatten().flatten()
    }

    async fn profiles(&self) -> Arc<Vec<Profile>> {
        let rx = {
            let mut slot = self.profiles.lock().unwrap_or_else(PoisonError::into_inner);
            match slot.as_ref() {
                Some((at, rx)) if at.elapsed() < TTL => rx.clone(),
                _ => {
                    let rx = spawn_slot(load_profiles(self.home.clone()));
                    *slot = Some((Instant::now(), rx.clone()));
                    rx
                }
            }
        };
        wait(rx).await.unwrap_or_default()
    }

    async fn compute(&self, name: &str, base: &str) -> Option<String> {
        let url = Url::parse(base).ok()?;
        let host = url.host_str().unwrap_or("").to_lowercase();
        let target = host.strip_prefix('[').unwrap_or(&host);
        let target = target.strip_suffix(']').unwrap_or(target).to_string();
        if target.is_empty() || is_loopback(&target) || target == "localhost" {
            return None;
        }
        let list = self.profiles().await;
        if list.is_empty() {
            return None;
        }
        let mut matched: Vec<&str> = list.iter().filter(|p| p.hostname == target).map(|p| p.alias.as_str()).collect();
        if matched.is_empty() {
            let wanted: HashSet<String> = addresses_of(&target).await.into_iter().filter(|a| !is_loopback(a)).collect();
            if !wanted.is_empty() {
                let mut hosts: Vec<&str> = Vec::new();
                for p in list.iter() {
                    if !hosts.contains(&p.hostname.as_str()) {
                        hosts.push(&p.hostname);
                    }
                }
                let lookups: Vec<_> = hosts.iter().map(|h| tokio::spawn(addresses_of_owned(h.to_string()))).collect();
                let mut addresses: HashMap<&str, Vec<String>> = HashMap::new();
                for (host, lookup) in hosts.into_iter().zip(lookups) {
                    addresses.insert(host, lookup.await.unwrap_or_default());
                }
                matched = list.iter().filter(|p| addresses[p.hostname.as_str()].iter().any(|a| wanted.contains(a))).map(|p| p.alias.as_str()).collect();
            }
        }
        matched.sort_by(|a, b| (*b == name).cmp(&(*a == name)).then(utf16_len(a).cmp(&utf16_len(b))).then_with(|| cmp_utf16(a, b)));
        matched.first().map(|a| a.to_string())
    }
}

async fn addresses_of_owned(host: String) -> Vec<String> {
    addresses_of(&host).await
}

/// 별칭마다 실제 HostName. ssh 가 없거나 느리면 그 별칭은 빠진다.
async fn load_profiles(home: PathBuf) -> Arc<Vec<Profile>> {
    let names = tokio::task::spawn_blocking(move || {
        let ssh_dir = resolve(&home.join(".ssh"));
        let mut names: Vec<String> = Vec::new();
        for name in aliases_in(&join(&ssh_dir, "config"), &ssh_dir, &home, 0, &mut HashSet::new()) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    })
    .await
    .unwrap_or_default();
    let checks: Vec<_> = names
        .into_iter()
        .map(|alias| {
            tokio::spawn(async move {
                let mut cmd = tokio::process::Command::new("ssh");
                cmd.args(["-G", &alias]);
                let output = tokio::time::timeout(EXEC_BOUND, run(cmd, EXEC_TIMEOUT, 1024 * 1024)).await.ok()?.ok().filter(|(status, _)| status.success())?;
                hostname_of(&String::from_utf8_lossy(&output.1)).map(|hostname| Profile { alias, hostname })
            })
        })
        .collect();
    let mut out = Vec::new();
    for check in checks {
        if let Ok(Some(profile)) = check.await {
            out.push(profile);
        }
    }
    Arc::new(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_host_aliases_and_includes() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = dir.path().join(".ssh");
        std::fs::create_dir_all(ssh.join("conf.d")).unwrap();
        std::fs::write(ssh.join("config"), "Include conf.d/*.conf\r\nHost=book *.lab \"two words\" !neg -x\nhost  mini # mac\n  Hostname=1.2.3.4\nMatch all\n").unwrap();
        std::fs::write(ssh.join("conf.d/b.conf"), "Host b2\nInclude ../config\n").unwrap();
        std::fs::write(ssh.join("conf.d/a.conf"), "Host a1\n").unwrap();
        let home = dir.path();
        let names = aliases_in(&join(&resolve(&ssh), "config"), &resolve(&ssh), home, 0, &mut HashSet::new());
        assert_eq!(names, ["a1", "b2", "book", "mini"]);
        assert_eq!(unequal("  HostName = x=y"), "HostName x=y");
        assert_eq!(unequal("a=b=c"), "a b=c");
        assert_eq!(unequal("Host foo=bar"), "Host foo=bar");
        assert_eq!(words(r#"Host "a b"c #x"#), ["Host", "a b", "c"]);
        assert_eq!(words(r#"Host "open x"#), ["Host", "\"open", "x"]);
        assert_eq!(hostname_of("user q\nhostname Mini.Local\n").as_deref(), Some("mini.local"));
    }
}

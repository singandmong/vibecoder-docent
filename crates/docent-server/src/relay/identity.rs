//! PC 신원(`relay-key.json`), 페어링 코드, 페어링한 기기 장부(`relay-devices.json`). 두 파일 다 Unix 에서 0600.
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use docent_core::js::{JsValue, parse, stringify_indent};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};

use super::B64;
use crate::jv::{arr, object, s};
use crate::store::locked;
use crate::update::hex;

pub const KEY_FILE: &str = "relay-key.json";
pub const DEVICES_FILE: &str = "relay-devices.json";
/// Crockford base32. I, L, O, U 는 빼서 손으로 옮겨 적을 때 헷갈리지 않게 한다.
pub const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_TTL_MS: u64 = 10 * 60_000;
const CODE_MAX_FAILURES: u8 = 5;
const LAST_SEEN_EVERY_MS: u64 = 60_000;
const NAME_MAX_CHARS: usize = 64;

/// 같은 폴더의 임시 파일(Unix 0600)에 쓰고 fsync 한 뒤 바꿔 끼운다. `store::write_atomic` 의 동기판.
/// Windows 에서 대상이 잠깐 잠겨 있으면 `store::replace_file` 처럼 짧게 다시 시도한다. 실패하면 임시 파일은 지워진다.
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut temp = tempfile::Builder::new().prefix(".docent-relay-").tempfile_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    let mut attempt = 0u64;
    loop {
        match temp.persist(path) {
            Ok(_) => return Ok(()),
            Err(e) if attempt < 20 && locked(&e.error) => {
                temp = e.file;
                std::thread::sleep(Duration::from_millis(10 + attempt * 10));
                attempt += 1;
            }
            Err(e) => return Err(e.error),
        }
    }
}

fn invalid(file: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{file} 를 읽지 못했어요"))
}

/// `SHA-256("docent-relay-v1" || pub_raw)` 앞 16바이트, 소문자 hex 32자. 릴레이 서버(`relay/core.ts`)와 같은 식.
pub fn compute_server_id(pub_raw: &[u8; 65]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"docent-relay-v1");
    hash.update(pub_raw);
    hex(&hash.finalize()[..16])
}

/// PC 의 고정 P-256 서명 키. QR 에 실린 `pub_raw` 로 휴대폰이 `welcome` 을 검증한다.
pub struct PcIdentity {
    pub server_id: String,
    /// 압축하지 않은 점(`0x04 || x || y`).
    pub pub_raw: [u8; 65],
    key: SigningKey,
}

impl PcIdentity {
    /// `dir/relay-key.json` 을 읽고, 없으면 새 키를 만들어 쓴다. 망가진 파일은 덮지 않고 오류로 돌려준다(덮으면 페어링한 기기가 모두 끊긴다).
    pub fn load_or_create(dir: &Path) -> io::Result<Self> {
        let path = dir.join(KEY_FILE);
        let key = match std::fs::read(&path) {
            Ok(bytes) => {
                let raw = parse(&String::from_utf8_lossy(&bytes)).map_err(|_| invalid(KEY_FILE))?;
                let secret = raw.get("privateKey").as_str().and_then(|v| B64.decode(v.to_utf8_lossy()).ok());
                secret.and_then(|b| SigningKey::from_slice(&b).ok()).ok_or_else(|| invalid(KEY_FILE))?
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let key = SigningKey::random(&mut OsRng);
                let value = object([("privateKey", s(&B64.encode(key.to_bytes())))]);
                write_private(&path, format!("{}\n", stringify_indent(&value, "  ").unwrap_or_default()).as_bytes())?;
                key
            }
            Err(e) => return Err(e),
        };
        let pub_raw: [u8; 65] = key.verifying_key().to_encoded_point(false).as_bytes().try_into().map_err(|_| invalid(KEY_FILE))?;
        Ok(Self { server_id: compute_server_id(&pub_raw), pub_raw, key })
    }

    /// ECDSA P-256 SHA-256, IEEE P1363(`r || s`, DER 아님). WebCrypto `verify` 가 그대로 받는다.
    pub fn sign_p1363(&self, msg: &[u8]) -> [u8; 64] {
        let sig: Signature = self.key.sign(msg);
        sig.to_bytes().into()
    }
}

/// 8자 페어링 코드. 10분 동안, 5번 틀리기 전까지만 받는다.
pub struct PairingCode {
    pub code: String,
    /// epoch 밀리초.
    pub expires_at: u64,
    pub failures: u8,
}

impl PairingCode {
    /// OS 난수 40비트를 5비트씩 8글자로.
    pub fn new(now_ms: u64) -> Self {
        let mut bytes = [0u8; 8];
        OsRng.fill_bytes(&mut bytes[3..]);
        let n = u64::from_be_bytes(bytes);
        let code = (0..8).rev().map(|i| CROCKFORD[(n >> (5 * i)) as usize & 31] as char).collect();
        Self { code, expires_at: now_ms + CODE_TTL_MS, failures: 0 }
    }

    pub fn is_live(&self, now_ms: u64) -> bool {
        now_ms < self.expires_at && self.failures < CODE_MAX_FAILURES
    }

    /// 살아 있고 같으면 `true`. 틀리면 실패를 하나 센다. Crockford 규칙대로 대소문자를 무시하고 O 는 0, I 와 L 은 1 로 읽는다.
    /// 길이와 무관한 시간으로 견준다. 맞은 코드를 버리는 일은 부르는 쪽(페어링 완료) 몫이다.
    pub fn try_accept(&mut self, input: &str, now_ms: u64) -> bool {
        if !self.is_live(now_ms) {
            return false;
        }
        let normal = input.bytes().map(|b| match b.to_ascii_uppercase() {
            b'O' => b'0',
            b'I' | b'L' => b'1',
            b => b,
        });
        let same = input.len() == self.code.len() && normal.zip(self.code.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0;
        if !same {
            self.failures = self.failures.saturating_add(1);
        }
        same
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// 16자 hex. 해지 경로(`DELETE /api/relay/devices/:id`)에 쓴다.
    pub id: String,
    pub name: String,
    pub pub_raw: [u8; 65],
    /// epoch 밀리초.
    pub created_at: u64,
    pub last_seen_at: u64,
}

impl Device {
    fn from_js(v: &JsValue) -> Option<Self> {
        let text = |key| v.get(key).as_str().map(|s| s.to_utf8_lossy());
        let ms = |key| match v.get(key) {
            JsValue::Number(n) if *n >= 0.0 => Some(*n as u64),
            _ => None,
        };
        let pub_raw = B64.decode(text("pub")?).ok()?.try_into().ok()?;
        Some(Self { id: text("id")?, name: text("name")?, pub_raw, created_at: ms("createdAt")?, last_seen_at: ms("lastSeenAt")? })
    }

    fn to_js(&self) -> JsValue {
        object([
            ("id", s(&self.id)),
            ("name", s(&self.name)),
            ("pub", s(&B64.encode(self.pub_raw))),
            ("createdAt", JsValue::Number(self.created_at as f64)),
            ("lastSeenAt", JsValue::Number(self.last_seen_at as f64)),
        ])
    }
}

/// 페어링한 기기 장부. 바꿀 때마다 파일 전체를 다시 쓴다(기기는 몇 대뿐이다).
pub struct DeviceStore {
    path: PathBuf,
    devices: Vec<Device>,
}

impl DeviceStore {
    /// 파일이 없으면 빈 장부. JSON 이 망가졌거나 `devices` 배열이 없으면 오류(빈 장부로 덮으면 페어링한 기기가 모두 사라진다). 모양이 틀린 줄은 버린다.
    pub fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join(DEVICES_FILE);
        let devices = match std::fs::read(&path) {
            Ok(bytes) => {
                let raw = parse(&String::from_utf8_lossy(&bytes)).map_err(|_| invalid(DEVICES_FILE))?;
                let list = raw.get("devices").as_array().ok_or_else(|| invalid(DEVICES_FILE))?;
                list.iter().filter_map(Device::from_js).collect()
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok(Self { path, devices })
    }

    pub fn list(&self) -> &[Device] {
        &self.devices
    }

    pub fn find_by_pub(&self, pub_raw: &[u8; 65]) -> Option<&Device> {
        self.devices.iter().find(|d| &d.pub_raw == pub_raw)
    }

    /// 새 기기를 더한다. 이미 있는 키면 이름과 `lastSeenAt` 만 바꾼다. 이름은 앞뒤 공백을 걷고 64자까지.
    pub fn register(&mut self, pub_raw: &[u8; 65], name: &str, now_ms: u64) -> io::Result<&Device> {
        let cleaned: String = name.chars().filter(|c| !c.is_control()).collect();
        let trimmed: String = cleaned.trim().chars().take(NAME_MAX_CHARS).collect();
        let name = if trimmed.is_empty() { "Web".to_string() } else { trimmed };
        let mut next = self.devices.clone();
        let at = match next.iter().position(|d| &d.pub_raw == pub_raw) {
            Some(at) => {
                let d = &mut next[at];
                (d.name, d.last_seen_at) = (name, now_ms);
                at
            }
            None => {
                let mut id = [0u8; 8];
                OsRng.fill_bytes(&mut id);
                next.push(Device { id: hex(&id), name, pub_raw: *pub_raw, created_at: now_ms, last_seen_at: now_ms });
                next.len() - 1
            }
        };
        self.commit(next)?;
        Ok(&self.devices[at])
    }

    /// 지웠으면 `true`.
    pub fn revoke(&mut self, id: &str) -> io::Result<bool> {
        if !self.devices.iter().any(|d| d.id == id) {
            return Ok(false);
        }
        self.commit(self.devices.iter().filter(|d| d.id != id).cloned().collect())?;
        Ok(true)
    }

    /// 마지막으로 쓴 값에서 60초 넘게 지났을 때만 바꾸고 쓴다. 썼으면 `true`.
    pub fn touch_last_seen_throttled(&mut self, id: &str, now_ms: u64) -> io::Result<bool> {
        let Some(at) = self.devices.iter().position(|d| d.id == id) else { return Ok(false) };
        if now_ms.saturating_sub(self.devices[at].last_seen_at) < LAST_SEEN_EVERY_MS {
            return Ok(false);
        }
        let mut next = self.devices.clone();
        next[at].last_seen_at = now_ms;
        self.commit(next)?;
        Ok(true)
    }

    /// 디스크에 먼저 쓰고, 성공했을 때만 메모리를 바꾼다. 실패하면 메모리와 파일이 그대로 같다.
    fn commit(&mut self, next: Vec<Device>) -> io::Result<()> {
        let value = object([("devices", arr(next.iter().map(Device::to_js).collect()))]);
        write_private(&self.path, format!("{}\n", stringify_indent(&value, "  ").unwrap_or_default()).as_bytes())?;
        self.devices = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::Verifier;
    use p256::ecdsa::{Signature, VerifyingKey};
    use sha2::{Digest, Sha256};

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn device_pub() -> [u8; 65] {
        SigningKey::random(&mut OsRng).verifying_key().to_encoded_point(false).as_bytes().try_into().unwrap()
    }

    #[test]
    fn server_id_matches_sha256_prefix_and_persists_0600() {
        // P-256 기준점 G 로 WebCrypto(Task 2 `core.ts` 와 같은 식)에서 구한 값.
        let g: [u8; 65] = unhex("046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5").try_into().unwrap();
        assert_eq!(compute_server_id(&g), "b9ca0bcf6258e991ba91e3bdf94011bf");

        let dir = tempfile::tempdir().unwrap();
        let pc = PcIdentity::load_or_create(dir.path()).unwrap();
        let mut hash = Sha256::new();
        hash.update(b"docent-relay-v1");
        hash.update(pc.pub_raw);
        let want: String = hash.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(pc.server_id, want);
        assert_eq!(pc.pub_raw[0], 4);

        let again = PcIdentity::load_or_create(dir.path()).unwrap();
        assert_eq!((again.server_id.as_str(), again.pub_raw), (pc.server_id.as_str(), pc.pub_raw));
        let sig = Signature::from_slice(&again.sign_p1363(b"msg")).unwrap();
        assert!(VerifyingKey::from_sec1_bytes(&pc.pub_raw).unwrap().verify(b"msg", &sig).is_ok());
        #[cfg(unix)]
        assert_eq!(mode(&dir.path().join(KEY_FILE)), 0o600);

        std::fs::write(dir.path().join(KEY_FILE), "{}").unwrap();
        assert_eq!(PcIdentity::load_or_create(dir.path()).err().map(|e| e.kind()), Some(io::ErrorKind::InvalidData), "망가진 키를 새 키로 덮으면 페어링한 기기가 모두 끊긴다");
    }

    #[test]
    fn pairing_code_expires_after_10_min_and_burns_after_5_failures() {
        let now = 1_000_000;
        let fresh = PairingCode::new(now);
        assert_eq!(fresh.code.len(), 8);
        assert!(fresh.code.bytes().all(|b| CROCKFORD.contains(&b)), "{}", fresh.code);
        assert_eq!((fresh.expires_at, fresh.failures), (now + 600_000, 0));
        assert_ne!(PairingCode::new(now).code, fresh.code);

        let code = || PairingCode { code: "01ABCDEF".into(), expires_at: now + 600_000, failures: 0 };
        let mut c = code();
        assert!(c.try_accept("01ABCDEF", now));
        assert!(c.try_accept("oiabcdef", now + 599_999), "Crockford: 대소문자 무시, O 는 0, I 와 L 은 1");
        assert!(c.try_accept("0Labcdef", now));
        assert!(!c.try_accept("01ABCDEF", now + 600_000), "10분이 지나면 받지 않는다");
        assert!(!c.is_live(now + 600_000));

        let mut c = code();
        for _ in 0..4 {
            assert!(!c.try_accept("01ABCDEX", now));
        }
        assert!(!c.try_accept("01ABCDE", now), "길이가 달라도 실패로 센다");
        assert_eq!(c.failures, 5);
        assert!(!c.is_live(now));
        assert!(!c.try_accept("01ABCDEF", now), "5번 틀리면 맞는 코드도 받지 않는다");

        let mut c = code();
        for _ in 0..4 {
            c.try_accept("x", now);
        }
        assert!(c.try_accept("01ABCDEF", now), "4번까지는 살아 있다");
    }

    #[test]
    fn device_store_throttles_last_seen_writes_to_60s() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DeviceStore::load(dir.path()).unwrap();
        assert!(store.list().is_empty());
        let pub_raw = device_pub();
        let dev = store.register(&pub_raw, "  iPhone  ", 1_000).unwrap().clone();
        assert_eq!((dev.name.as_str(), dev.pub_raw, dev.created_at, dev.last_seen_at), ("iPhone", pub_raw, 1_000, 1_000));
        assert_eq!(dev.id.len(), 16);
        assert_eq!(store.find_by_pub(&pub_raw).map(|d| d.id.as_str()), Some(dev.id.as_str()));
        assert!(store.find_by_pub(&device_pub()).is_none());
        #[cfg(unix)]
        assert_eq!(mode(&dir.path().join(DEVICES_FILE)), 0o600);

        let seen_on_disk = || DeviceStore::load(dir.path()).unwrap().find_by_pub(&pub_raw).unwrap().last_seen_at;
        assert!(!store.touch_last_seen_throttled(&dev.id, 60_999).unwrap());
        assert_eq!(seen_on_disk(), 1_000);
        assert!(store.touch_last_seen_throttled(&dev.id, 61_000).unwrap());
        assert_eq!(seen_on_disk(), 61_000);
        assert!(!store.touch_last_seen_throttled(&dev.id, 120_999).unwrap());
        assert!(!store.touch_last_seen_throttled("nope", 999_999).unwrap());

        let long = "가".repeat(100);
        let again = store.register(&pub_raw, &long, 70_000).unwrap().clone();
        assert_eq!((again.id.as_str(), again.created_at, again.name.chars().count()), (dev.id.as_str(), 1_000, 64), "같은 기기 키는 한 줄로 남는다");
        let other = store.register(&device_pub(), "iPad", 80_000).unwrap().clone();
        let reloaded = DeviceStore::load(dir.path()).unwrap();
        assert_eq!(reloaded.list().iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), [dev.id.as_str(), other.id.as_str()]);

        assert!(store.revoke(&dev.id).unwrap());
        assert!(!store.revoke(&dev.id).unwrap());
        assert!(store.find_by_pub(&pub_raw).is_none());
        assert_eq!(DeviceStore::load(dir.path()).unwrap().list().len(), 1);
    }

    #[test]
    fn device_store_keeps_memory_unchanged_when_save_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DeviceStore::load(dir.path()).unwrap();
        let pub_raw = device_pub();
        let dev = store.register(&pub_raw, "iPhone", 1_000).unwrap().clone();
        let before = store.list().to_vec();

        // 장부 파일 자리를 폴더로 바꾸면 바꿔 끼우기가 실패한다.
        let path = dir.path().join(DEVICES_FILE);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(store.revoke(&dev.id).is_err());
        assert!(store.register(&device_pub(), "iPad", 2_000).is_err());
        assert!(store.register(&pub_raw, "renamed", 2_000).is_err());
        assert!(store.touch_last_seen_throttled(&dev.id, 999_000).is_err());
        assert_eq!(store.list(), before.as_slice(), "쓰지 못한 변경은 메모리에도 남지 않는다");

        // 다시 쓸 수 있게 되면 해지가 그대로 이뤄진다.
        std::fs::remove_dir(&path).unwrap();
        assert!(store.revoke(&dev.id).unwrap());
        assert!(DeviceStore::load(dir.path()).unwrap().list().is_empty());
    }

    #[test]
    fn device_store_rejects_valid_json_without_devices_array() {
        let dir = tempfile::tempdir().unwrap();
        for text in ["{}", "[]", r#"{"devices":null}"#, r#"{"devices":{}}"#] {
            std::fs::write(dir.path().join(DEVICES_FILE), text).unwrap();
            assert_eq!(DeviceStore::load(dir.path()).err().map(|e| e.kind()), Some(io::ErrorKind::InvalidData), "{text}");
        }
        std::fs::write(dir.path().join(DEVICES_FILE), r#"{"devices":[]}"#).unwrap();
        assert!(DeviceStore::load(dir.path()).unwrap().list().is_empty());
    }
}

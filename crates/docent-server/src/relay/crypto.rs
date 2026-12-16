//! 종단 암호화. 평문 `hello`/`welcome` 으로 임시 ECDH 키를 맞춘 뒤, 기기 인증(`auth`)은 암호화된 첫 프레임으로 받는다.
//! 휴대폰 쪽(Task 5 WebCrypto)과 1바이트도 다르면 안 되는 규격이다:
//! - `welcome` 서명: `server_id || eph_phone(65) || eph_pc(65) || nonce_p(32) || nonce_c(32)`, ECDSA P-256 SHA-256 P1363(64).
//! - HKDF-SHA256(ikm = ECDH x(32), salt = nonce_p || nonce_c, info = "docent-e2ee-v1") 64바이트: 앞 32 = 휴대폰→PC, 뒤 32 = PC→휴대폰.
//! - 프레임: `[카운터 8B big-endian][AES-256-GCM 암호문 + 꼬리표 16B]`, nonce = `[0 4B][카운터 8B]`. 방향마다 0 부터 하나씩.
//! - `auth` 서명: `server_id || nonce_p || nonce_c || dev_pub(65)`.
use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce};
use base64::Engine;
use docent_core::js::{JsValue, parse};
use hkdf::Hkdf;
use p256::PublicKey;
use p256::ecdh::EphemeralSecret;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use rand_core::{OsRng, RngCore};

use super::B64;
use super::identity::PcIdentity;
use crate::jv;

const HKDF_INFO: &[u8] = b"docent-e2ee-v1";
const COUNTER_LEN: usize = 8;
const TAG_LEN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptoError {
    /// JSON 모양, 형식, 길이가 규격과 다르다.
    BadMessage,
    BadSignature,
    /// 풀리지 않는 프레임(변조, 다른 키, 너무 짧음).
    BadFrame,
    /// 기다리던 번호가 아니다(재전송, 순서 바뀜).
    BadCounter,
    /// 카운터를 다 썼다. 새로 핸드셰이크해야 한다.
    CounterExhausted,
}

/// 핸드셰이크가 끝난 한 연결의 방향별 키와 카운터.
pub struct E2eeSession {
    send: Aes256Gcm,
    recv: Aes256Gcm,
    send_counter: u64,
    recv_counter: u64,
}

fn nonce(counter: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&counter.to_be_bytes());
    n
}

impl E2eeSession {
    pub fn new(send_key: [u8; 32], recv_key: [u8; 32]) -> Self {
        let cipher = |key: [u8; 32]| Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
        Self { send: cipher(send_key), recv: cipher(recv_key), send_counter: 0, recv_counter: 0 }
    }

    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        // u64::MAX 는 쓰지 않는다. 받는 쪽도 같은 자리에서 멈춘다.
        if self.send_counter == u64::MAX {
            return Err(CryptoError::CounterExhausted);
        }
        let counter = self.send_counter;
        let sealed = self.send.encrypt(Nonce::from_slice(&nonce(counter)), plaintext).map_err(|_| CryptoError::BadFrame)?;
        self.send_counter += 1;
        Ok([&counter.to_be_bytes()[..], &sealed].concat())
    }

    /// 거부한 프레임은 받는 카운터를 움직이지 않는다. 부르는 쪽은 오류가 나면 연결을 닫는다.
    pub fn decrypt(&mut self, frame: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let Some((head, sealed)) = frame.split_first_chunk::<COUNTER_LEN>().filter(|(_, rest)| rest.len() >= TAG_LEN) else {
            return Err(CryptoError::BadFrame);
        };
        if self.recv_counter == u64::MAX {
            return Err(CryptoError::CounterExhausted);
        }
        let counter = u64::from_be_bytes(*head);
        if counter != self.recv_counter {
            return Err(CryptoError::BadCounter);
        }
        let plain = self.recv.decrypt(Nonce::from_slice(&nonce(counter)), sealed).map_err(|_| CryptoError::BadFrame)?;
        self.recv_counter += 1;
        Ok(plain)
    }
}

/// `(key_p2c, key_c2p)`.
fn derive_keys(shared_x: &[u8], nonce_p: &[u8; 32], nonce_c: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let salt = [&nonce_p[..], nonce_c].concat();
    let mut okm = [0u8; 64];
    Hkdf::<sha2_10::Sha256>::new(Some(&salt), shared_x).expand(HKDF_INFO, &mut okm).expect("64바이트는 HKDF-SHA256 한도 안이다");
    let (p2c, c2p) = okm.split_at(32);
    (p2c.try_into().expect("32"), c2p.try_into().expect("32"))
}

fn message(bytes: &[u8], kind: &str) -> Result<JsValue, CryptoError> {
    let value = std::str::from_utf8(bytes).ok().and_then(|text| parse(text).ok()).ok_or(CryptoError::BadMessage)?;
    if !jv::is_str(value.get("type"), kind) {
        return Err(CryptoError::BadMessage);
    }
    Ok(value)
}

/// base64url 필드를 정확히 `N` 바이트로.
fn bytes<const N: usize>(value: &JsValue, key: &str) -> Result<[u8; N], CryptoError> {
    let text = value.get(key).as_str().ok_or(CryptoError::BadMessage)?.to_utf8_lossy();
    B64.decode(text).ok().and_then(|b| b.try_into().ok()).ok_or(CryptoError::BadMessage)
}

/// 압축하지 않은 점(65바이트, `0x04` 로 시작)만 받는다. 브라우저 `exportKey("raw")` 가 늘 이 모양이다.
fn uncompressed(value: &JsValue, key: &str) -> Result<[u8; 65], CryptoError> {
    Some(bytes::<65>(value, key)?).filter(|raw| raw[0] == 4).ok_or(CryptoError::BadMessage)
}

/// 휴대폰의 `hello` 를 받아 `welcome` JSON 바이트와 PC 쪽 세션, `nonce_p`, `nonce_c` 를 돌려준다.
#[allow(clippy::type_complexity, reason = "계획의 인터페이스(Task 4 가 그대로 쓴다)")]
pub fn accept_hello(pc: &PcIdentity, hello_bytes: &[u8]) -> Result<(Vec<u8>, E2eeSession, [u8; 32], [u8; 32]), CryptoError> {
    let hello = message(hello_bytes, "hello")?;
    let eph_phone_raw = uncompressed(&hello, "ephPub")?;
    let eph_phone = PublicKey::from_sec1_bytes(&eph_phone_raw).map_err(|_| CryptoError::BadMessage)?;
    let nonce_p = bytes::<32>(&hello, "nonce")?;

    let eph = EphemeralSecret::random(&mut OsRng);
    let eph_pc_raw = eph.public_key().to_encoded_point(false);
    let mut nonce_c = [0u8; 32];
    OsRng.fill_bytes(&mut nonce_c);
    let sig = pc.sign_p1363(&[pc.server_id.as_bytes(), &eph_phone_raw, eph_pc_raw.as_bytes(), &nonce_p, &nonce_c].concat());
    let (p2c, c2p) = derive_keys(eph.diffie_hellman(&eph_phone).raw_secret_bytes(), &nonce_p, &nonce_c);
    // base64url 은 JSON 이스케이프가 필요 없다.
    let welcome = format!(
        r#"{{"type":"welcome","ephPub":"{}","nonce":"{}","sig":"{}"}}"#,
        B64.encode(eph_pc_raw.as_bytes()),
        B64.encode(nonce_c),
        B64.encode(sig)
    );
    Ok((welcome.into_bytes(), E2eeSession::new(c2p, p2c), nonce_p, nonce_c))
}

/// 복호화한 `auth` 프레임. 등록 여부와 페어링 코드 확인은 부르는 쪽 몫이다.
#[derive(Debug)]
pub struct AuthPayload {
    pub dev_pub: [u8; 65],
    pub dev_name: String,
    /// 처음 페어링할 때만 온다. 8글자.
    pub pair_code: Option<String>,
}

/// `auth` 의 모양과 기기 서명을 확인한다. 서명은 이 연결의 난수에 묶여 있어 다른 연결로 옮겨 쓸 수 없다.
pub fn verify_device_auth(auth_bytes: &[u8], server_id: &str, nonce_p: &[u8; 32], nonce_c: &[u8; 32]) -> Result<AuthPayload, CryptoError> {
    let auth = message(auth_bytes, "auth")?;
    let dev_pub = uncompressed(&auth, "devPub")?;
    let dev_name = auth.get("devName").as_str().ok_or(CryptoError::BadMessage)?.to_utf8_lossy();
    let pair_code = match auth.get("pairCode") {
        v if v.is_nullish() => None,
        JsValue::String(code) => Some(code.to_utf8_lossy()).filter(|c| c.chars().count() == 8).map(Some).ok_or(CryptoError::BadMessage)?,
        _ => return Err(CryptoError::BadMessage),
    };
    let sig = Signature::from_slice(&bytes::<64>(&auth, "sig")?).map_err(|_| CryptoError::BadSignature)?;
    let key = VerifyingKey::from_sec1_bytes(&dev_pub).map_err(|_| CryptoError::BadMessage)?;
    key.verify(&[server_id.as_bytes(), nonce_p, nonce_c, &dev_pub].concat(), &sig).map_err(|_| CryptoError::BadSignature)?;
    Ok(AuthPayload { dev_pub, dev_name, pair_code })
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::{Signer, Verifier};
    use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
    use p256::ecdh::EphemeralSecret;
    use p256::PublicKey;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn field(json: &JsValue, key: &str) -> Vec<u8> {
        B64.decode(json.get(key).as_str().unwrap().to_utf8_lossy()).unwrap()
    }

    /// 브라우저(Task 5)와 같은 일을 하는 가짜 휴대폰: `hello` 를 보내고 `welcome` 을 PC 공개키로 검증한 뒤 휴대폰 쪽 세션을 만든다.
    fn phone_handshake(pc: &PcIdentity) -> (E2eeSession, E2eeSession, [u8; 32], [u8; 32]) {
        let eph = EphemeralSecret::random(&mut OsRng);
        let eph_raw = eph.public_key().to_encoded_point(false);
        let nonce_p = [7u8; 32];
        let hello = format!(r#"{{"type":"hello","ephPub":"{}","nonce":"{}"}}"#, B64.encode(eph_raw.as_bytes()), B64.encode(nonce_p));
        let (welcome, pc_session, np, nc) = accept_hello(pc, hello.as_bytes()).unwrap();
        assert_eq!(np, nonce_p);

        let welcome = parse(std::str::from_utf8(&welcome).unwrap()).unwrap();
        assert!(jv::is_str(welcome.get("type"), "welcome"));
        let (eph_pc, nonce_c, sig) = (field(&welcome, "ephPub"), field(&welcome, "nonce"), field(&welcome, "sig"));
        assert_eq!((eph_pc.len(), sig.len()), (65, 64));
        assert_eq!(nonce_c, nc);
        let msg = [pc.server_id.as_bytes(), eph_raw.as_bytes(), &eph_pc, &nonce_p, &nonce_c].concat();
        let pc_key = VerifyingKey::from_sec1_bytes(&pc.pub_raw).unwrap();
        assert!(pc_key.verify(&msg, &Signature::from_slice(&sig).unwrap()).is_ok(), "휴대폰은 QR 의 PC 공개키로 welcome 을 검증한다");

        let shared = eph.diffie_hellman(&PublicKey::from_sec1_bytes(&eph_pc).unwrap());
        let (p2c, c2p) = derive_keys(shared.raw_secret_bytes().as_slice(), &nonce_p, &nc);
        (E2eeSession::new(p2c, c2p), pc_session, nonce_p, nc)
    }

    fn auth_json(pc: &PcIdentity, dev: &SigningKey, np: &[u8; 32], nc: &[u8; 32], code: Option<&str>) -> String {
        let dev_pub = dev.verifying_key().to_encoded_point(false);
        let msg = [pc.server_id.as_bytes(), np, nc, dev_pub.as_bytes()].concat();
        let sig: Signature = dev.sign(&msg);
        let code = code.map_or(String::new(), |c| format!(r#","pairCode":"{c}""#));
        format!(r#"{{"type":"auth","devPub":"{}","devName":"iPhone"{code},"sig":"{}"}}"#, B64.encode(dev_pub.as_bytes()), B64.encode(sig.to_bytes()))
    }

    #[test]
    fn e2ee_two_step_handshake_and_roundtrip_encryption() {
        let dir = tempfile::tempdir().unwrap();
        let pc = PcIdentity::load_or_create(dir.path()).unwrap();
        let (mut phone, mut pc_side, np, nc) = phone_handshake(&pc);

        let dev = SigningKey::random(&mut OsRng);
        let frame = phone.encrypt(auth_json(&pc, &dev, &np, &nc, Some("01ABCDEF")).as_bytes()).unwrap();
        assert_eq!(&frame[..8], &[0; 8], "auth 는 카운터 0 프레임이다");
        let auth = verify_device_auth(&pc_side.decrypt(&frame).unwrap(), &pc.server_id, &np, &nc).unwrap();
        assert_eq!(auth.dev_pub.as_slice(), dev.verifying_key().to_encoded_point(false).as_bytes());
        assert_eq!((auth.dev_name.as_str(), auth.pair_code.as_deref()), ("iPhone", Some("01ABCDEF")));
        let plain = phone.encrypt(auth_json(&pc, &dev, &np, &nc, None).as_bytes()).unwrap();
        assert_eq!(verify_device_auth(&pc_side.decrypt(&plain).unwrap(), &pc.server_id, &np, &nc).unwrap().pair_code, None);

        // 다른 세션 값이나 다른 PC 에 묶인 서명은 받지 않는다.
        let other = auth_json(&pc, &dev, &nc, &np, None);
        assert_eq!(verify_device_auth(other.as_bytes(), &pc.server_id, &np, &nc).err(), Some(CryptoError::BadSignature));
        assert_eq!(verify_device_auth(auth_json(&pc, &dev, &np, &nc, None).as_bytes(), "0".repeat(32).as_str(), &np, &nc).err(), Some(CryptoError::BadSignature));
        assert_eq!(verify_device_auth(br#"{"type":"hello"}"#, &pc.server_id, &np, &nc).err(), Some(CryptoError::BadMessage));
        let long = auth_json(&pc, &dev, &np, &nc, Some("01ABCDEFG"));
        assert_eq!(verify_device_auth(long.as_bytes(), &pc.server_id, &np, &nc).err(), Some(CryptoError::BadMessage));

        // 양방향, 빈 본문과 큰 본문.
        for (i, body) in [b"".to_vec(), b"{\"t\":\"req\"}".to_vec(), vec![9u8; 40_000]].into_iter().enumerate() {
            let down = pc_side.encrypt(&body).unwrap();
            assert_eq!(down.len(), 8 + body.len() + 16);
            assert_eq!(u64::from_be_bytes(down[..8].try_into().unwrap()), i as u64);
            assert_eq!(phone.decrypt(&down).unwrap(), body);
            assert_eq!(pc_side.decrypt(&phone.encrypt(&body).unwrap()).unwrap(), body);
        }

        // 두 핸드셰이크는 서로 다른 키를 만든다.
        let (mut phone_a, _, _, _) = phone_handshake(&pc);
        let (_, mut pc_b, _, _) = phone_handshake(&pc);
        assert_eq!(phone_a.decrypt(&pc_b.encrypt(b"x").unwrap()).err(), Some(CryptoError::BadFrame));
    }

    #[test]
    fn matches_webcrypto_vectors() {
        // node 의 WebCrypto(HKDF deriveBits 512, AES-GCM, ECDSA P-256 sign)에서 만든 값. 브라우저 구현과 1바이트도 다르면 깨진다.
        let (p2c, c2p) = derive_keys(&[0x11; 32], &[0x22; 32], &[0x33; 32]);
        assert_eq!(p2c.to_vec(), unhex("b28c9771619a2c2611c6a7b3ea79fbb125f568ef6b03010e1649df57f0c7c479"));
        assert_eq!(c2p.to_vec(), unhex("e3ad7fa49d3b8baad919aad01699452c3af4389b6261e220ea80875935d8179c"));
        // PC 는 c2p 로 보내고 p2c 로 받는다.
        let mut pc = E2eeSession::new(c2p, p2c);
        assert_eq!(pc.decrypt(&unhex("000000000000000050673768e0fedc75b0c1aca00f59ac5a156c")).unwrap(), b"hi");
        assert_eq!(pc.decrypt(&unhex("0000000000000001e5d6d8fd90d8dfdae90087f6254427c4c1f8")).unwrap(), b"hi");

        // WebCrypto 는 s 를 낮추지 않는다(high-S). 그래도 받아야 한다.
        let auth = r#"{"type":"auth","devPub":"BLyUuodS44gU36_OPpJsir1u8lIxWHWCTkQ3QIB62G7qUnWUg9MH57sw3ZVlJIb7Q25rhn7JawcxcGvYa64keFo","devName":"iPhone","sig":"eskvuKwmuZgDEw_ME7yO6SkhQA7C6pqsssFLbQliwNzhBggBt-bueMAYItiGqewrlJzflsTVNI-2QLScMl8j7g"}"#;
        let ok = verify_device_auth(auth.as_bytes(), "b9ca0bcf6258e991ba91e3bdf94011bf", &[0x22; 32], &[0x33; 32]).unwrap();
        assert_eq!((ok.dev_name.as_str(), ok.pair_code), ("iPhone", None));
    }

    #[test]
    fn rejects_tampered_or_replayed_or_out_of_order_frame() {
        let key = |b| [b; 32];
        let pair = || (E2eeSession::new(key(1), key(2)), E2eeSession::new(key(2), key(1)));

        let (mut tx, mut rx) = pair();
        let f0 = tx.encrypt(b"zero").unwrap();
        let f1 = tx.encrypt(b"one").unwrap();
        let f2 = tx.encrypt(b"two").unwrap();
        assert_eq!(rx.decrypt(&f1).err(), Some(CryptoError::BadCounter), "순서가 바뀐 프레임");
        assert_eq!(rx.decrypt(&f0).unwrap(), b"zero", "거부한 프레임은 받는 쪽 카운터를 움직이지 않는다");
        assert_eq!(rx.decrypt(&f0).err(), Some(CryptoError::BadCounter), "다시 보낸 프레임");
        let mut bad = f1.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(rx.decrypt(&bad).err(), Some(CryptoError::BadFrame), "꼬리표가 바뀐 프레임");
        let mut bad = f1.clone();
        bad[8] ^= 1;
        assert_eq!(rx.decrypt(&bad).err(), Some(CryptoError::BadFrame), "본문이 바뀐 프레임");
        assert_eq!(rx.decrypt(&f1).unwrap(), b"one");
        // 카운터 칸만 바꿔 다음 번호로 꾸민 재전송: 번호는 맞지만 nonce 가 달라 풀리지 않는다.
        let mut forged = f0.clone();
        forged[..8].copy_from_slice(&2u64.to_be_bytes());
        assert_eq!(rx.decrypt(&forged).err(), Some(CryptoError::BadFrame));
        assert_eq!(rx.decrypt(&f2).unwrap(), b"two");
        assert_eq!(rx.decrypt(&f2[..23]).err(), Some(CryptoError::BadFrame), "카운터와 꼬리표보다 짧은 프레임");

        // 방향이 섞인 프레임(자기가 보낸 것)은 풀리지 않는다.
        let (mut tx, _) = pair();
        let mine = tx.encrypt(b"x").unwrap();
        assert_eq!(E2eeSession::new(key(1), key(2)).decrypt(&mine).err(), Some(CryptoError::BadFrame));

        // 카운터가 끝에 닿으면 더 보내지도 받지도 않는다.
        let (mut tx, mut rx) = pair();
        tx.send_counter = u64::MAX;
        rx.recv_counter = u64::MAX;
        assert_eq!(tx.encrypt(b"x").err(), Some(CryptoError::CounterExhausted));
        assert_eq!(rx.decrypt(&[&u64::MAX.to_be_bytes()[..], &[0; 16]].concat()).err(), Some(CryptoError::CounterExhausted));

        // hello 검증: 모양이 틀리거나 곡선 위의 점이 아니면 거부한다.
        let dir = tempfile::tempdir().unwrap();
        let pc = PcIdentity::load_or_create(dir.path()).unwrap();
        let nonce = B64.encode([0u8; 32]);
        let point = B64.encode([4u8; 65]);
        let good = B64.encode(EphemeralSecret::random(&mut OsRng).public_key().to_encoded_point(false).as_bytes());
        for hello in [
            "not json".to_string(),
            format!(r#"{{"type":"welcome","ephPub":"{good}","nonce":"{nonce}"}}"#),
            format!(r#"{{"type":"hello","ephPub":"{point}","nonce":"{nonce}"}}"#),
            format!(r#"{{"type":"hello","ephPub":"{good}","nonce":"{}"}}"#, B64.encode([0u8; 31])),
            format!(r#"{{"type":"hello","ephPub":"{good}=","nonce":"{nonce}"}}"#),
        ] {
            assert!(accept_hello(&pc, hello.as_bytes()).is_err(), "{hello}");
        }
    }
}

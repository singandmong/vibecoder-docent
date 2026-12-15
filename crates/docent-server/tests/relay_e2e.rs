//! 휴대폰 중계(Task 4). 인프로세스 가짜 중계(`relay/core.ts` 와 같은 규격)와 가짜 휴대폰으로
//! 짝짓기, 암호화 채널 위 요청과 큰 응답 쪼개기, 관리 경로 차단, 해지 즉시 끊김을 본다. 포트는 모두 0 으로 연다.
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64};
use docent_core::js::{JsValue, parse};
use docent_server::relay::crypto::E2eeSession;
use docent_server::relay::identity::compute_server_id;
use docent_server::secret::SecretStore;
use docent_server::settings::Settings;
use docent_server::store::Store;
use docent_server::{App, open};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use hkdf::Hkdf;
use p256::PublicKey;
use p256::ecdh::EphemeralSecret;
use p256::ecdsa::signature::{Signer, Verifier};
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use rand_core::{OsRng, RngCore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const SESSION: &str = "claude%3Aproject%2Fsession.jsonl";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex16(text: &str) -> [u8; 16] {
    let bytes: Vec<u8> = (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect();
    bytes.try_into().unwrap()
}

fn text(value: &JsValue, key: &str) -> String {
    value.get(key).as_str().unwrap_or_else(|| panic!("{key}")).to_utf8_lossy()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap()
}

// ---- 가짜 중계 ----

#[derive(Default)]
struct Room {
    pc: Option<UnboundedSender<Message>>,
    phones: HashMap<[u8; 16], UnboundedSender<Message>>,
    proven: Vec<[u8; 16]>,
}

fn phone_event(kind: &str, id: &[u8; 16]) -> Message {
    Message::text(format!(r#"{{"type":"{kind}","phoneId":"{}"}}"#, hex(id)))
}

async fn fake_relay() -> (String, Arc<Mutex<Room>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let room: Arc<Mutex<Room>> = Arc::default();
    let shared = room.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { return };
            let room = room.clone();
            tokio::spawn(async move {
                let mut query = String::new();
                let callback = |req: &Request, res: Response| {
                    query = req.uri().query().unwrap_or("").to_string();
                    Ok(res)
                };
                let Ok(ws) = tokio_tungstenite::accept_hdr_async(tcp, callback).await else { return };
                let params: HashMap<String, String> = form_urlencoded::parse(query.as_bytes()).into_owned().collect();
                assert_eq!(params.get("v").map(String::as_str), Some("1"));
                if params.get("role").map(String::as_str) == Some("pc") {
                    pc_side(ws, params["server_id"].clone(), room).await;
                } else {
                    phone_side(ws, room).await;
                }
            });
        }
    });
    (url, shared)
}

async fn pc_side(ws: WebSocketStream<TcpStream>, server_id: String, room: Arc<Mutex<Room>>) {
    let (mut sink, mut stream) = ws.split();
    let mut nonce = [0u8; 32];
    OsRng.fill_bytes(&mut nonce);
    let nonce = hex(&nonce);
    sink.send(Message::text(format!(r#"{{"type":"challenge","nonce":"{nonce}"}}"#))).await.unwrap();
    let Some(Ok(Message::Text(proof))) = stream.next().await else { return };
    let proof = parse(&proof).unwrap();
    assert_eq!(text(&proof, "type"), "proof");
    let pub_raw: [u8; 65] = B64.decode(text(&proof, "pub")).unwrap().try_into().unwrap();
    let sig = Signature::from_slice(&B64.decode(text(&proof, "sig")).unwrap()).unwrap();
    let signed = format!("{server_id}\0{nonce}\0docent-relay-proof-v1");
    if compute_server_id(&pub_raw) != server_id || VerifyingKey::from_sec1_bytes(&pub_raw).unwrap().verify(signed.as_bytes(), &sig).is_err() {
        let _ = sink.send(Message::Close(Some(CloseFrame { code: 4401.into(), reason: "bad proof".into() }))).await;
        return;
    }
    let (tx, mut rx) = unbounded_channel();
    sink.send(Message::text(r#"{"type":"ready"}"#)).await.unwrap();
    {
        let mut room = lock(&room);
        room.pc = Some(tx.clone());
        for id in room.phones.keys() {
            tx.send(phone_event("phone_open", id)).unwrap();
        }
    }
    loop {
        tokio::select! {
            Some(msg) = rx.recv() => if sink.send(msg).await.is_err() { break },
            msg = stream.next() => match msg {
                Some(Ok(Message::Text(t))) if t.as_str() == r#"{"type":"ping"}"# => tx.send(Message::text(r#"{"type":"pong"}"#)).unwrap(),
                Some(Ok(Message::Text(t))) => {
                    let v = parse(&t).unwrap();
                    if text(&v, "type") == "phone_proven" {
                        lock(&room).proven.push(unhex16(&text(&v, "phoneId")));
                    } else if text(&v, "type") == "phone_close" {
                        let JsValue::Number(code) = v.get("code") else { panic!("phone_close without code") };
                        if let Some(phone) = lock(&room).phones.remove(&unhex16(&text(&v, "phoneId"))) {
                            let _ = phone.send(Message::Close(Some(CloseFrame { code: (*code as u16).into(), reason: "closed by pc".into() })));
                        }
                    }
                }
                Some(Ok(Message::Binary(b))) if b.len() >= 16 => {
                    assert!(b.len() <= 65536 + 16, "PC 프레임 {} 바이트는 중계 한도(64 KiB)를 넘는다", b.len());
                    let id: [u8; 16] = b[..16].try_into().unwrap();
                    if let Some(phone) = lock(&room).phones.get(&id) {
                        let _ = phone.send(Message::binary(b[16..].to_vec()));
                    }
                }
                Some(Ok(_)) => {}
                _ => break,
            },
        }
    }
    let mut room = lock(&room);
    room.pc = None;
    for (_, phone) in room.phones.drain() {
        let _ = phone.send(Message::Close(Some(CloseFrame { code: 1012.into(), reason: "pc offline".into() })));
    }
}

async fn phone_side(ws: WebSocketStream<TcpStream>, room: Arc<Mutex<Room>>) {
    let (mut sink, mut stream) = ws.split();
    let mut id = [0u8; 16];
    OsRng.fill_bytes(&mut id);
    let (tx, mut rx) = unbounded_channel();
    let pc = {
        let mut room = lock(&room);
        room.phones.insert(id, tx);
        room.pc.clone()
    };
    sink.send(Message::text(format!(r#"{{"type":"ready","pcOnline":{}}}"#, pc.is_some()))).await.unwrap();
    if let Some(pc) = &pc {
        pc.send(phone_event("phone_open", &id)).unwrap();
    }
    let forward = |payload: &[u8]| {
        if let Some(pc) = lock(&room).pc.clone() {
            let _ = pc.send(Message::binary([&id[..], payload].concat()));
        }
    };
    loop {
        tokio::select! {
            Some(msg) = rx.recv() => {
                let close = matches!(msg, Message::Close(_));
                let _ = sink.send(msg).await;
                if close {
                    return;
                }
            }
            msg = stream.next() => match msg {
                Some(Ok(Message::Binary(b))) => forward(&b),
                Some(Ok(Message::Text(t))) => forward(t.as_bytes()),
                Some(Ok(_)) => {}
                _ => break,
            },
        }
    }
    let mut room = lock(&room);
    room.phones.remove(&id);
    if let Some(pc) = &room.pc {
        let _ = pc.send(phone_event("phone_close", &id));
    }
}

// ---- 가짜 휴대폰 ----

struct Offer {
    sid: String,
    pub_raw: [u8; 65],
    relay: String,
    code: String,
}

fn offer_of(url: &str) -> Offer {
    let encoded = url.split_once("#offer=").expect("#offer=").1;
    let v = parse(&String::from_utf8(B64.decode(encoded).unwrap()).unwrap()).unwrap();
    assert_eq!(v.get("v"), &JsValue::Number(1.0));
    let pub_raw: [u8; 65] = B64.decode(text(&v, "pub")).unwrap().try_into().unwrap();
    assert_eq!(compute_server_id(&pub_raw), text(&v, "sid"));
    Offer { sid: text(&v, "sid"), pub_raw, relay: text(&v, "relay"), code: text(&v, "code") }
}

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Phone {
    sink: SplitSink<Ws, Message>,
    stream: SplitStream<Ws>,
    e2ee: E2eeSession,
}

#[derive(Debug)]
enum Got {
    Frame(JsValue),
    Closed(u16),
}

struct Res {
    status: u16,
    body: Vec<u8>,
    chunks: Vec<usize>,
}

async fn next_raw(stream: &mut SplitStream<Ws>) -> Result<Vec<u8>, u16> {
    loop {
        match stream.next().await {
            Some(Ok(Message::Binary(b))) => return Ok(b.to_vec()),
            Some(Ok(Message::Text(t))) => return Ok(t.as_bytes().to_vec()),
            Some(Ok(Message::Close(frame))) => return Err(frame.map_or(1005, |f| u16::from(f.code))),
            Some(Ok(_)) => {}
            _ => return Err(1006),
        }
    }
}

impl Phone {
    /// `hello` → `welcome` 검증 → 키 유도 → 암호화한 `auth`. `auth_ok` 면 연결, 닫히면 닫힌 코드.
    async fn connect(offer: &Offer, dev: &SigningKey, code: Option<&str>) -> Result<Phone, u16> {
        let (ws, _) = tokio_tungstenite::connect_async(format!("{}/v1/ws?server_id={}&role=phone&v=1", offer.relay, offer.sid)).await.unwrap();
        let (mut sink, mut stream) = ws.split();
        let ready = parse(&String::from_utf8(next_raw(&mut stream).await?).unwrap()).unwrap();
        assert_eq!(text(&ready, "type"), "ready");

        let eph = EphemeralSecret::random(&mut OsRng);
        let eph_raw = eph.public_key().to_encoded_point(false);
        let mut np = [0u8; 32];
        OsRng.fill_bytes(&mut np);
        let hello = format!(r#"{{"type":"hello","ephPub":"{}","nonce":"{}"}}"#, B64.encode(eph_raw.as_bytes()), B64.encode(np));
        sink.send(Message::binary(hello.into_bytes())).await.unwrap();
        let welcome = parse(&String::from_utf8(next_raw(&mut stream).await?).unwrap()).unwrap();
        assert_eq!(text(&welcome, "type"), "welcome");
        let eph_pc = B64.decode(text(&welcome, "ephPub")).unwrap();
        let nc = B64.decode(text(&welcome, "nonce")).unwrap();
        let sig = Signature::from_slice(&B64.decode(text(&welcome, "sig")).unwrap()).unwrap();
        let signed = [offer.sid.as_bytes(), eph_raw.as_bytes(), &eph_pc, &np, &nc].concat();
        VerifyingKey::from_sec1_bytes(&offer.pub_raw).unwrap().verify(&signed, &sig).expect("welcome 은 QR 의 PC 공개키로 검증된다");

        let shared = eph.diffie_hellman(&PublicKey::from_sec1_bytes(&eph_pc).unwrap());
        let mut okm = [0u8; 64];
        Hkdf::<sha2_10::Sha256>::new(Some(&[&np[..], &nc].concat()), shared.raw_secret_bytes()).expand(b"docent-e2ee-v1", &mut okm).unwrap();
        let mut e2ee = E2eeSession::new(okm[..32].try_into().unwrap(), okm[32..].try_into().unwrap());

        let dev_pub = dev.verifying_key().to_encoded_point(false);
        let dev_sig: Signature = dev.sign(&[offer.sid.as_bytes(), &np, &nc, dev_pub.as_bytes()].concat());
        let code = code.map_or(String::new(), |c| format!(r#","pairCode":"{c}""#));
        let auth = format!(r#"{{"type":"auth","devPub":"{}","devName":"iPhone"{code},"sig":"{}"}}"#, B64.encode(dev_pub.as_bytes()), B64.encode(dev_sig.to_bytes()));
        sink.send(Message::binary(e2ee.encrypt(auth.as_bytes()).unwrap())).await.unwrap();
        let mut phone = Phone { sink, stream, e2ee };
        match phone.recv().await {
            Got::Frame(v) if v.get("type").as_str().is_some_and(|s| s.eq_str("auth_ok")) => Ok(phone),
            Got::Frame(v) if v.get("t").as_str().is_some_and(|s| s.eq_str("revoked")) => match phone.recv().await {
                Got::Closed(code) => Err(code),
                other => panic!("expected close after encrypted revoked, got {other:?}"),
            },
            other => panic!("expected auth_ok or encrypted revoked before close, got {other:?}"),
        }
    }

    /// 변조된 auth 프레임을 보냈을 때 PC 가 암호화 revoked 없이 BAD(4400) 로만 닫는지 본다.
    async fn connect_tampered_auth(offer: &Offer) -> Got {
        let (ws, _) = tokio_tungstenite::connect_async(format!("{}/v1/ws?server_id={}&role=phone&v=1", offer.relay, offer.sid)).await.unwrap();
        let (mut sink, mut stream) = ws.split();
        let ready = parse(&String::from_utf8(next_raw(&mut stream).await.unwrap()).unwrap()).unwrap();
        assert_eq!(text(&ready, "type"), "ready");

        let eph = EphemeralSecret::random(&mut OsRng);
        let eph_raw = eph.public_key().to_encoded_point(false);
        let mut np = [0u8; 32];
        OsRng.fill_bytes(&mut np);
        let hello = format!(r#"{{"type":"hello","ephPub":"{}","nonce":"{}"}}"#, B64.encode(eph_raw.as_bytes()), B64.encode(np));
        sink.send(Message::binary(hello.into_bytes())).await.unwrap();
        let welcome = parse(&String::from_utf8(next_raw(&mut stream).await.unwrap()).unwrap()).unwrap();
        let eph_pc = B64.decode(text(&welcome, "ephPub")).unwrap();
        let nc = B64.decode(text(&welcome, "nonce")).unwrap();
        let shared = eph.diffie_hellman(&PublicKey::from_sec1_bytes(&eph_pc).unwrap());
        let mut okm = [0u8; 64];
        Hkdf::<sha2_10::Sha256>::new(Some(&[&np[..], &nc].concat()), shared.raw_secret_bytes()).expand(b"docent-e2ee-v1", &mut okm).unwrap();
        let mut e2ee = E2eeSession::new(okm[..32].try_into().unwrap(), okm[32..].try_into().unwrap());

        let mut bad_frame = e2ee.encrypt(br#"{"type":"auth"}"#).unwrap();
        let last = bad_frame.len() - 1;
        bad_frame[last] ^= 0xff;
        sink.send(Message::binary(bad_frame)).await.unwrap();
        let mut phone = Phone { sink, stream, e2ee };
        phone.recv().await
    }

    async fn recv(&mut self) -> Got {
        match next_raw(&mut self.stream).await {
            Ok(frame) => Got::Frame(parse(&String::from_utf8(self.e2ee.decrypt(&frame).unwrap()).unwrap()).unwrap()),
            Err(code) => Got::Closed(code),
        }
    }

    async fn send(&mut self, json: &str) {
        let frame = self.e2ee.encrypt(json.as_bytes()).unwrap();
        self.sink.send(Message::binary(frame)).await.unwrap();
    }

    async fn open(&mut self, id: u32, method: &str, path: &str, body: Option<&str>) {
        let (h, b) = match body {
            Some(body) => (r#"{"content-type":"application/json"}"#, format!(r#","b":"{}""#, STANDARD.encode(body))),
            None => ("{}", String::new()),
        };
        self.send(&format!(r#"{{"t":"req","id":{id},"m":"{method}","p":"{path}","h":{h}{b}}}"#)).await;
    }

    /// 머리 프레임까지 받는다.
    async fn head(&mut self, id: u32) -> u16 {
        let Got::Frame(v) = self.recv().await else { panic!("closed before head") };
        assert_eq!((text(&v, "t"), v.get("id")), ("head".to_string(), &JsValue::Number(f64::from(id))), "{v:?}");
        let JsValue::Number(status) = v.get("s") else { panic!("status") };
        *status as u16
    }

    async fn request(&mut self, id: u32, method: &str, path: &str, body: Option<&str>) -> Res {
        self.open(id, method, path, body).await;
        let status = self.head(id).await;
        let (mut out, mut chunks) = (Vec::new(), Vec::new());
        loop {
            let Got::Frame(v) = self.recv().await else { panic!("closed mid-response") };
            assert_eq!(v.get("id"), &JsValue::Number(f64::from(id)));
            match text(&v, "t").as_str() {
                "chunk" => {
                    let data = STANDARD.decode(text(&v, "d")).unwrap();
                    chunks.push(data.len());
                    out.extend(data);
                }
                "end" => return Res { status, body: out, chunks },
                other => panic!("{other}: {v:?}"),
            }
        }
    }
}

// ---- 도슨트 ----

struct NoStore;

impl SecretStore for NoStore {
    fn read(&self, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
}

struct Server {
    app: Arc<App>,
    port: u16,
    _dir: tempfile::TempDir,
}

/// 큰 대화록(사용자 글 4000자 × 40)을 가진 세션 하나와 함께 연다. `relay` 가 있으면 중계 주소와 PWA 주소를 정한다.
async fn start(relay: Option<&str>) -> Server {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let session = home.join(".claude/projects/project/session.jsonl");
    std::fs::create_dir_all(session.parent().unwrap()).unwrap();
    let long = "x".repeat(4000);
    let lines: String = (0..40)
        .map(|i| format!("{{\"type\":\"user\",\"uuid\":\"u{i}\",\"cwd\":\"/project\",\"timestamp\":\"2026-01-01T00:{:02}:00Z\",\"message\":{{\"role\":\"user\",\"content\":\"{i} {long}\"}}}}\n", i % 60))
        .collect();
    std::fs::write(&session, lines).unwrap();
    let mut vars: HashMap<String, String> = [
        ("HOME", home.to_string_lossy().into_owned()),
        ("DOCENT_HOME", home.join("state").to_string_lossy().into_owned()),
        ("DOCENT_PORT", "0".to_string()),
        ("DOCENT_PEERS", String::new()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    if let Some(relay) = relay {
        vars.insert("DOCENT_RELAY_URL".into(), relay.to_string());
        vars.insert("DOCENT_RELAY_APP_URL".into(), "https://app.example/".into());
    }
    let get = move |name: &str| vars.get(name).cloned();
    let state = home.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("config.json"), r#"{"language":"ko"}"#).unwrap();
    let settings = Settings::resolve(&get, state.clone(), JsValue::Undefined).unwrap();
    let app = Arc::new(App::new(settings, Store::new(state), "0.0.0", &home).unwrap());
    open(&app, &get, Arc::new(NoStore), Duration::from_secs(1)).await.unwrap();
    let port = app.share.port("127.0.0.1").unwrap();
    Server { app, port, _dir: dir }
}

impl Server {
    /// 이 컴퓨터 화면에서 보낸 것 같은 요청. `extra` 는 머리 줄을 더한다(`name: value\r\n`).
    async fn http(&self, method: &str, path: &str, body: &str, extra: &str) -> (u16, JsValue) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        let port = self.port;
        let head = format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n{body}", body.len());
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        let raw = String::from_utf8(raw).unwrap();
        let status = raw.split(' ').nth(1).unwrap().parse().unwrap();
        (status, parse(raw.split_once("\r\n\r\n").unwrap().1).unwrap())
    }

    async fn wait_connected(&self) -> JsValue {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let (_, status) = self.http("GET", "/api/relay", "", "").await;
            if status.get("status").as_str().is_some_and(|s| s.eq_str("connected")) {
                return status;
            }
            assert!(Instant::now() < end, "relay never connected: {status:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test]
async fn relay_enable_without_url_returns_400() {
    let server = start(None).await;
    let (status, body) = server.http("POST", "/api/relay", r#"{"enabled":true}"#, "").await;
    assert_eq!(status, 400, "{body:?}");
    assert!(body.get("error").as_str().is_some());
    let (status, body) = server.http("GET", "/api/relay", "", "").await;
    assert_eq!((status, body.get("enabled"), body.get("status")), (200, &JsValue::Bool(false), &JsValue::str("off")));
}

#[tokio::test]
async fn non_local_cannot_call_relay_admin_api() {
    let (relay, _) = fake_relay().await;
    let server = start(Some(&relay)).await;
    for extra in ["x-forwarded-for: 100.64.0.2\r\n", "tailscale-user-login: a@example.com\r\n"] {
        assert_eq!(server.http("GET", "/api/relay", "", extra).await.0, 403, "{extra}");
        assert_eq!(server.http("POST", "/api/relay", r#"{"enabled":true}"#, extra).await.0, 403, "{extra}");
        assert_eq!(server.http("POST", "/api/relay/code", "", extra).await.0, 403, "{extra}");
        assert_eq!(server.http("DELETE", "/api/relay/devices/abc", "", extra).await.0, 403, "{extra}");
    }
    assert_eq!(server.http("GET", "/api/relay", "", "").await.0, 200);
}

#[tokio::test]
async fn relay_pair_fetch_stream_block_admin_and_revoke_closes_live() {
    let (relay, room) = fake_relay().await;
    let server = start(Some(&relay)).await;
    let (status, body) = server.http("POST", "/api/relay", r#"{"enabled":true}"#, "").await;
    assert_eq!(status, 200, "{body:?}");
    let state = server.wait_connected().await;
    let offer_url = text(&state, "offerUrl");
    assert!(offer_url.starts_with("https://app.example/#offer="), "{offer_url}");
    assert!(text(&state, "qrSvg").contains("<svg"));
    let code = text(&state, "code");
    assert_eq!(code.len(), 8);
    assert!(matches!(state.get("codeExpiresAt"), JsValue::Number(_)));
    let offer = offer_of(&offer_url);
    assert_eq!((offer.code.as_str(), offer.relay.as_str(), offer.sid.as_str()), (code.as_str(), relay.as_str(), text(&state, "serverId").as_str()));

    // 중계가 변조한 auth 프레임은 암호화 revoked 없이 4400 으로만 닫힌다.
    assert!(matches!(Phone::connect_tampered_auth(&offer).await, Got::Closed(4400)));

    // 틀린 코드는 암호화 revoked 뒤 4401, 맞는 코드로 짝짓는다. 짝지은 뒤 코드는 버려진다.
    let dev = SigningKey::random(&mut OsRng);
    assert_eq!(Phone::connect(&offer, &SigningKey::random(&mut OsRng), Some("ZZZZZZZZ")).await.err(), Some(4401));
    let mut phone = Phone::connect(&offer, &dev, Some(&code)).await.expect("paired");
    let end = Instant::now() + Duration::from_secs(2);
    while lock(&room).proven.is_empty() {
        assert!(Instant::now() < end, "PC must emit phone_proven after auth_ok");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (_, state) = server.http("GET", "/api/relay", "", "").await;
    assert_eq!(state.get("code"), &JsValue::Null);
    let devices = state.get("devices").as_array().unwrap().clone();
    assert_eq!(devices.len(), 1);
    assert_eq!(text(&devices[0], "name"), "iPhone");
    let device = devices[0].as_object().unwrap();
    let mut keys: Vec<String> = device.iter().map(|(k, _)| k.to_utf8_lossy()).collect();
    keys.sort();
    assert_eq!(keys, ["id", "lastSeenAt", "name", "pairedAt"], "공개키나 비밀값은 내보내지 않는다");
    let device_id = text(&devices[0], "id");

    let health = phone.request(1, "GET", "/api/health", None).await;
    assert_eq!(health.status, 200);
    assert_eq!(text(&parse(std::str::from_utf8(&health.body).unwrap()).unwrap(), "app"), "vibecoder-docent");

    let transcript = phone.request(2, "GET", &format!("/api/transcript?id={SESSION}"), None).await;
    assert_eq!(transcript.status, 200);
    assert!(transcript.body.len() >= 100 * 1024, "{}", transcript.body.len());
    assert!(transcript.chunks.len() >= 4 && transcript.chunks.iter().all(|&n| n > 0 && n <= 32 * 1024), "{:?}", transcript.chunks);

    for (i, (method, path, body)) in [("POST", "/api/update", r#"{"apply":true}"#), ("POST", "/api/relay", r#"{"enabled":false}"#), ("POST", "/api/host", r#"{"tailscale":true}"#), ("GET", "/api/relay", "")]
        .into_iter()
        .enumerate()
    {
        let res = phone.request(10 + i as u32, method, path, (!body.is_empty()).then_some(body)).await;
        assert_eq!(res.status, 403, "{method} {path}");
    }
    assert_eq!(server.http("GET", "/api/relay", "", "").await.1.get("enabled"), &JsValue::Bool(true), "중계로 온 끄기 요청은 듣지 않는다");

    // 열린 라이브 스트림은 PC 에서 기기를 해지하면 1초 안에 끝난다(휴대폰 소켓 4401, 서버 쪽 구독도 정리).
    phone.open(20, "GET", &format!("/api/live?id={SESSION}"), None).await;
    assert_eq!(phone.head(20).await, 200);
    let Got::Frame(first) = phone.recv().await else { panic!("live closed") };
    assert_eq!(text(&first, "t"), "chunk");
    assert_eq!(server.app.live_connections.load(Ordering::SeqCst), 1);

    let (status, state) = server.http("DELETE", &format!("/api/relay/devices/{device_id}"), "", "").await;
    assert_eq!(status, 200, "{state:?}");
    assert_eq!(state.get("devices").as_array().unwrap().len(), 0);
    let revoked = Instant::now();
    let mut saw_encrypted_revoked = false;
    let closed = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            match phone.recv().await {
                Got::Frame(v) if v.get("t").as_str().is_some_and(|s| s.eq_str("revoked")) => saw_encrypted_revoked = true,
                Got::Frame(_) => {}
                Got::Closed(code) => return code,
            }
        }
    })
    .await
    .expect("live stream closes within 1s");
    assert!(saw_encrypted_revoked, "해지 시 PC 가 암호화 채널로 revoked 프레임을 먼저 보낸다");
    assert_eq!(closed, 4401);
    while server.app.live_connections.load(Ordering::SeqCst) != 0 {
        assert!(revoked.elapsed() < Duration::from_secs(1), "server-side live subscription outlived the revoke");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(server.http("DELETE", &format!("/api/relay/devices/{device_id}"), "", "").await.0, 404);

    // 같은 기기 키로 다시 붙으면(옛 코드를 실어도) 4401.
    assert_eq!(Phone::connect(&offer, &dev, None).await.err(), Some(4401));
    assert_eq!(Phone::connect(&offer, &dev, Some(&code)).await.err(), Some(4401));

    let (status, state) = server.http("POST", "/api/relay", r#"{"enabled":false}"#, "").await;
    assert_eq!((status, state.get("status"), state.get("offerUrl")), (200, &JsValue::str("off"), &JsValue::Null));
}

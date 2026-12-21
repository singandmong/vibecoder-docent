//! 릴레이 서버로 나가는 WebSocket 하나(`relay/core.ts` 규격)와 그 위의 휴대폰들.
//! - 연결: `<relayUrl>/v1/ws?server_id=<32hex>&role=pc&v=1`, `challenge` 에 `proof`(서명 `serverId \0 nonce \0 docent-relay-proof-v1`), `ready`.
//!   끊기면 1초에서 30초까지 두 배씩 기다렸다 다시 붙는다. 25초마다 `{"type":"ping"}`, 30초 안에 `pong` 이 없으면 끊고 다시 붙는다.
//! - 휴대폰: 이진 프레임 `[phoneId 16B][내용]`. `phone_open` 마다 작업 하나가 `hello`/`welcome`/`auth` 뒤 암호화 채널로 요청을 받는다.
//!   끊을 때는 `{"type":"phone_close","phoneId","code"}` 를 보낸다(4401 해지와 인증 실패, 4400 규격 위반).
//! - 요청(평문 JSON, 암호화 채널 안): `req {id,m,p,h,b?}`, `abort {id}`. 답: `head {id,s,h}`, `chunk {id,d}`(32 KiB 이하), `end {id}`, `err {id,e}`.
//!   `b`, `d` 는 표준 base64(패딩 있음, 브라우저 `btoa`)다. 핸드셰이크 필드만 base64url 이다.
//! - 한 컴퓨터에 하나: 릴레이는 같은 `server_id` 로 뒤에 붙은 PC 가 앞 PC 를 갈아치운다. 같은 상태 폴더의 도슨트 둘이 함께 붙으면
//!   서로 밀어내 휴대폰 연결이 계속 끊기므로, `relay.lock` 을 쥔 프로세스 하나만 붙고 나머지는 `busy` 로 기다린다.
use std::collections::HashMap;
use std::fs::{File, TryLockError};
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;

use axum::http::{HeaderMap, HeaderName, HeaderValue, Method};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use docent_core::js::{JsObject, JsValue, parse, stringify};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinHandle, JoinSet};
use rand_core::{OsRng, RngCore};
use tokio::time::{Instant, sleep, sleep_until, timeout, timeout_at};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use super::crypto::{E2eeSession, accept_hello, verify_device_auth};
use super::identity::PcIdentity;
use super::{B64, RelayManager};
use crate::App;
use crate::jv::{is_str, object, s};
use crate::update::hex;

const PING_EVERY: Duration = Duration::from_secs(25);
const PONG_WITHIN: Duration = Duration::from_secs(30);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// 이 시간 넘게 유지된 연결만 안정으로 보고 재연결 기다림을 1초로 되돌린다.
const MIN_STABLE: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
/// 연결과 PC 증명, 휴대폰의 `hello`+`auth` 를 기다리는 한도.
const HANDSHAKE: Duration = Duration::from_secs(10);
/// 릴레이 프레임 상한(128 KiB) + 휴대폰 식별자(16 B). 비신뢰 릴레이의 큰 프레임 버퍼링을 막는다.
const MAX_WIRE_FRAME: usize = 128 * 1024 + 16;
const MAX_PHONES: usize = 16;
/// 암호화 전 `chunk` 하나의 본문 상한. base64 와 JSON, 암호 꼬리를 더해도 릴레이 프레임 한도(128 KiB) 안이다.
const CHUNK: usize = 32 * 1024;
/// 휴대폰 하나에 쌓아 둘 수 있는 들어온 프레임 수. 넘치면 그 휴대폰만 끊는다(연결 전체가 한 휴대폰 때문에 서지 않게).
const PHONE_QUEUE: usize = 64;
const REVOKED: u16 = 4401;
const BAD: u16 = 4400;

fn jittered(base: Duration) -> Duration {
    let extra = (OsRng.next_u32() as u64 % 501) * base.as_millis() as u64 / 1000;
    base + Duration::from_millis(extra)
}

/// `relay.lock` 을 잡는다. 다른 프로세스(또는 이 프로세스의 다른 워커)가 쥐고 있으면 `Err(BUSY)`.
/// 닫으면 풀리므로 워커가 멈추거나 프로세스가 끝나면 다음 도슨트가 이어받는다.
/// 잠금 파일을 못 열거나 잠금을 못 쓰는 파일 시스템에서는 예전처럼 그냥 붙는다(잠금 때문에 휴대폰 연결이 막히면 안 된다).
fn hold_lock(dir: &Path) -> Result<Option<File>, &'static str> {
    let Ok(file) = File::options().create(true).truncate(false).write(true).open(dir.join("relay.lock")) else { return Ok(None) };
    match file.try_lock() {
        Err(TryLockError::WouldBlock) => Err(super::BUSY),
        _ => Ok(Some(file)),
    }
}

#[cfg(test)]
mod tests {
    use super::hold_lock;

    #[test]
    fn only_one_holder_per_state_dir() {
        let dir = tempfile::tempdir().unwrap();
        let first = hold_lock(dir.path()).unwrap();
        assert_eq!(hold_lock(dir.path()).unwrap_err(), "busy");
        drop(first);
        assert!(hold_lock(dir.path()).unwrap().is_some());
        // 잠금 파일을 못 열면(폴더가 없음) 막지 않고 그냥 붙는다.
        assert!(hold_lock(&dir.path().join("missing")).unwrap().is_none());
    }
}

/// 꺼질 때까지 붙고 끊기고 다시 붙기를 되풀이한다. 상태는 `generation` 을 붙여 관리자에게 알린다.
pub(super) fn spawn(manager: Arc<RelayManager>, app: Weak<App>, identity: Arc<PcIdentity>, url: String, generation: u64) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut delay = Duration::from_secs(1);
        let _lock = loop {
            match hold_lock(&manager.dir) {
                Ok(file) => break file,
                Err(e) => manager.report(generation, "error", Some(e.to_string())),
            }
            sleep(jittered(delay)).await;
            delay = (delay * 2).min(BACKOFF_MAX);
        };
        // 기다리다 잠금을 얻었으면 "다른 도슨트가 쓰는 중" 글을 바로 내린다.
        manager.report(generation, "connecting", None);
        delay = Duration::from_secs(1);
        loop {
            let started = Instant::now();
            match connection(&manager, &app, &identity, &url, generation).await {
                Ok(()) => {
                    if started.elapsed() >= MIN_STABLE {
                        delay = Duration::from_secs(1);
                    }
                    manager.report(generation, "connecting", None);
                }
                Err(e) => manager.report(generation, "error", Some(e)),
            }
            sleep(jittered(delay)).await;
            delay = (delay * 2).min(BACKOFF_MAX);
        }
    })
}

fn text_of(msg: &Message) -> Option<JsValue> {
    match msg {
        Message::Text(t) => parse(t).ok(),
        _ => None,
    }
}

/// 연결 하나. 증명 전에 실패하면 `Err`, 붙은 뒤 끊기면 `Ok`.
async fn connection(manager: &Arc<RelayManager>, app: &Weak<App>, identity: &Arc<PcIdentity>, url: &str, generation: u64) -> Result<(), String> {
    let sid = &identity.server_id;
    let target = format!("{url}/v1/ws?server_id={sid}&role=pc&v=1");
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_WIRE_FRAME);
    cfg.max_frame_size = Some(MAX_WIRE_FRAME);
    let (ws, _) = timeout(HANDSHAKE, tokio_tungstenite::connect_async_with_config(target, Some(cfg), false))
        .await
        .map_err(|_| "timeout".to_string())?
        .map_err(|e| e.to_string())?;
    let (mut sink, mut stream) = ws.split();
    let handshake = async {
        let challenge = stream.next().await.and_then(Result::ok).and_then(|m| text_of(&m)).filter(|v| is_str(v.get("type"), "challenge"));
        let nonce = challenge
            .and_then(|v| v.get("nonce").as_str().map(|n| n.to_utf8_lossy()))
            .filter(|n| n.len() == 64 && n.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .ok_or("no challenge")?;
        let sig = identity.sign_p1363(format!("{sid}\0{nonce}\0docent-relay-proof-v1").as_bytes());
        let proof = object([("type", s("proof")), ("pub", s(&B64.encode(identity.pub_raw))), ("sig", s(&B64.encode(sig)))]);
        sink.send(Message::text(stringify(&proof).unwrap_or_default())).await.map_err(|_| "closed")?;
        let ready = stream.next().await.and_then(Result::ok).and_then(|m| text_of(&m));
        if ready.is_some_and(|v| is_str(v.get("type"), "ready")) { Ok(()) } else { Err("proof rejected") }
    };
    timeout(HANDSHAKE, handshake).await.map_err(|_| "timeout".to_string())?.map_err(str::to_string)?;
    manager.report(generation, "connected", None);

    let (out, mut outgoing) = mpsc::channel::<Message>(64);
    let mut phones: HashMap<[u8; 16], (u64, mpsc::Sender<Vec<u8>>)> = HashMap::new();
    let mut next_seq: u64 = 0;
    // 연결이 끝나면 휴대폰 작업과 그 위의 요청도 모두 멈춘다.
    let mut tasks = JoinSet::new();
    let mut ping = tokio::time::interval_at(Instant::now() + PING_EVERY, PING_EVERY);
    let mut waiting: Option<Instant> = None;
    loop {
        tokio::select! {
            Some(msg) = outgoing.recv() => {
                if !matches!(timeout(WRITE_TIMEOUT, sink.send(msg)).await, Ok(Ok(()))) {
                    return Ok(());
                }
            }
            _ = ping.tick() => {
                if waiting.is_none() {
                    waiting = Some(Instant::now() + PONG_WITHIN);
                    if !matches!(timeout(WRITE_TIMEOUT, sink.send(Message::text(r#"{"type":"ping"}"#))).await, Ok(Ok(()))) {
                        return Ok(());
                    }
                }
            }
            _ = sleep_until(waiting.unwrap_or_else(Instant::now)), if waiting.is_some() => return Ok(()),
            // 끝난 휴대폰(스스로 닫았거나 떠났다)은 같은 세대일 때만 장부에서 지운다.
            Some(done) = tasks.join_next(), if !tasks.is_empty() => {
                if let Ok((id, seq)) = done && phones.get(&id).is_some_and(|(cur, _)| *cur == seq) {
                    phones.remove(&id);
                }
            }
            msg = stream.next() => match msg {
                Some(Ok(Message::Binary(frame))) if frame.len() >= 16 && frame.len() <= MAX_WIRE_FRAME => {
                    let id: [u8; 16] = frame[..16].try_into().expect("16");
                    let Some((_, phone)) = phones.get(&id) else { continue };
                    if phone.try_send(frame[16..].to_vec()).is_err() {
                        // 넘쳤거나 이미 끝난 휴대폰. 끝난 작업은 스스로 닫기를 보냈다.
                        if !phone.is_closed() {
                            if !matches!(timeout(WRITE_TIMEOUT, sink.send(close_message(&id, BAD))).await, Ok(Ok(()))) {
                                return Ok(());
                            }
                        }
                        phones.remove(&id);
                    }
                }
                Some(Ok(msg @ Message::Text(_))) => {
                    let Some(v) = text_of(&msg) else { continue };
                    let phone_id = v.get("phoneId").as_str().and_then(|p| unhex16(&p.to_utf8_lossy()));
                    match (v.get("type").as_str().map(|t| t.to_utf8_lossy()).as_deref(), phone_id) {
                        (Some("pong"), _) => waiting = None,
                        (Some("phone_open"), Some(id)) => {
                            if phones.contains_key(&id) {
                                continue;
                            }
                            if phones.len() >= MAX_PHONES {
                                if !matches!(timeout(WRITE_TIMEOUT, sink.send(close_message(&id, 1013))).await, Ok(Ok(()))) {
                                    return Ok(());
                                }
                                continue;
                            }
                            next_seq += 1;
                            let seq = next_seq;
                            let (tx, rx) = mpsc::channel(PHONE_QUEUE);
                            phones.insert(id, (seq, tx));
                            tasks.spawn(phone(PhoneCtx { manager: manager.clone(), app: app.clone(), identity: identity.clone(), id, out: out.clone() }, rx, seq));
                        }
                        // 보내는 쪽을 버리면 그 휴대폰 작업이 끝나고 요청도 멈춘다.
                        (Some("phone_close"), Some(id)) => drop(phones.remove(&id)),
                        _ => {}
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return Ok(()),
                Some(Ok(_)) => {}
            },
        }
    }
}

fn unhex16(text: &str) -> Option<[u8; 16]> {
    if text.len() != 32 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

fn close_message(id: &[u8; 16], code: u16) -> Message {
    Message::text(format!(r#"{{"type":"phone_close","phoneId":"{}","code":{code}}}"#, hex(id)))
}

fn proven_message(id: &[u8; 16]) -> Message {
    Message::text(format!(r#"{{"type":"phone_proven","phoneId":"{}"}}"#, hex(id)))
}

struct PhoneCtx {
    manager: Arc<RelayManager>,
    app: Weak<App>,
    identity: Arc<PcIdentity>,
    id: [u8; 16],
    out: mpsc::Sender<Message>,
}

impl PhoneCtx {
    /// 이 휴대폰에게 프레임 하나. 연결이 끝났으면 `None`.
    async fn send(&self, frame: &[u8]) -> Option<()> {
        self.out.send(Message::binary([&self.id[..], frame].concat())).await.ok()
    }

    async fn seal(&self, e2ee: &mut E2eeSession, plain: &[u8]) -> Option<()> {
        self.send(&e2ee.encrypt(plain).ok()?).await
    }
}

/// 휴대폰 하나. 끊을 이유(닫기 코드)가 있으면 릴레이에 알린다. 휴대폰이 먼저 떠났으면 알릴 것이 없다. 끝나면 `(phoneId, seq)` 를 돌려준다.
async fn phone(ctx: PhoneCtx, inbound: mpsc::Receiver<Vec<u8>>, seq: u64) -> ([u8; 16], u64) {
    if let Some(code) = phone_session(&ctx, inbound).await {
        let _ = ctx.out.send(close_message(&ctx.id, code)).await;
    }
    (ctx.id, seq)
}

async fn phone_session(ctx: &PhoneCtx, mut inbound: mpsc::Receiver<Vec<u8>>) -> Option<u16> {
    let deadline = Instant::now() + HANDSHAKE;
    let hello = match timeout_at(deadline, inbound.recv()).await {
        Ok(frame) => frame?,
        Err(_) => return Some(BAD),
    };
    let Ok((welcome, mut e2ee, nonce_p, nonce_c)) = accept_hello(&ctx.identity, &hello) else { return Some(BAD) };
    ctx.send(&welcome).await?;
    let auth = match timeout_at(deadline, inbound.recv()).await {
        Ok(frame) => frame?,
        Err(_) => return Some(BAD),
    };
    // 릴레이가 변조한 auth 프레임에 암호화 revoked 를 보내면 릴레이가 페어링을 지울 수 있게 되므로, 복호화·서명 실패는 BAD(4400) 로만 끊는다.
    let Ok(plain) = e2ee.decrypt(&auth) else { return Some(BAD) };
    let Ok(auth) = verify_device_auth(&plain, &ctx.identity.server_id, &nonce_p, &nonce_c) else { return Some(BAD) };
    // 기기 장부는 디스크에 바로 쓴다. 비동기 작업자를 막지 않게 따로 돈다.
    let manager = ctx.manager.clone();
    let Some(mut revoked) = tokio::task::spawn_blocking(move || manager.authorize(&auth)).await.ok().flatten() else {
        let _ = ctx.seal(&mut e2ee, br#"{"t":"revoked"}"#).await;
        return Some(REVOKED);
    };
    ctx.seal(&mut e2ee, br#"{"type":"auth_ok"}"#).await?;
    let _ = ctx.out.send(proven_message(&ctx.id)).await;

    // 요청 작업이 보내는 평문 답. 여기서 차례대로 암호화해 카운터 순서를 지킨다.
    let (replies, mut replies_rx) = mpsc::channel::<String>(16);
    // 이 함수가 끝나면(해지, 휴대폰 떠남, 연결 끝) 남은 요청 작업도 모두 멈춘다. 멈춘 작업은 SSE, NDJSON 을 그 자리에서 닫는다.
    let mut tasks = JoinSet::new();
    let mut open: HashMap<u32, AbortHandle> = HashMap::new();
    loop {
        tokio::select! {
            biased;
            _ = revoked.changed() => {
                // 송신 큐가 막혀도 열린 SSE/NDJSON 구독부터 즉시 끊는다.
                drop(tasks);
                let _ = ctx.seal(&mut e2ee, br#"{"t":"revoked"}"#).await;
                return Some(REVOKED);
            }
            Some(reply) = replies_rx.recv() => {
                // 송신 큐가 가득 찬 상태에서 해지 신호가 오면 기다림을 끊고 열린 요청부터 버린다.
                let Ok(frame) = e2ee.encrypt(reply.as_bytes()) else { return Some(BAD) };
                tokio::select! {
                    biased;
                    _ = revoked.changed() => {
                        drop(tasks);
                        let _ = ctx.seal(&mut e2ee, br#"{"t":"revoked"}"#).await;
                        return Some(REVOKED);
                    }
                    ok = ctx.send(&frame) => { ok?; }
                }
            }
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            frame = inbound.recv() => {
                let Ok(plain) = e2ee.decrypt(&frame?) else { return Some(BAD) };
                let Some(msg) = std::str::from_utf8(&plain).ok().and_then(|t| parse(t).ok()) else { return Some(BAD) };
                let (req, abort) = (is_str(msg.get("t"), "req"), is_str(msg.get("t"), "abort"));
                let Some(id) = request_id(&msg).filter(|_| req || abort) else { continue };
                // `abort` 나 같은 번호의 새 `req` 는 앞 요청을 멈춘다.
                if let Some(old) = open.remove(&id) {
                    old.abort();
                }
                if req {
                    open.retain(|_, task| !task.is_finished());
                    open.insert(id, tasks.spawn(request(ctx.app.clone(), msg, id, replies.clone())));
                }
            }
        }
    }
}

fn request_id(msg: &JsValue) -> Option<u32> {
    match msg.get("id") {
        JsValue::Number(n) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n) => Some(*n as u32),
        _ => None,
    }
}

fn frame(kind: &'static str, id: u32, rest: impl IntoIterator<Item = (&'static str, JsValue)>) -> String {
    let mut v = object([("t", s(kind)), ("id", JsValue::Number(f64::from(id)))]);
    if let JsValue::Object(o) = &mut v {
        for (key, value) in rest {
            o.set(key, value);
        }
    }
    stringify(&v).unwrap_or_default()
}

/// `req` 하나를 라우터로 보내고 답을 머리, 조각, 끝으로 흘린다. 이 작업이 멈추면 `_alive` 가 버려져 열린 스트림이 끝난다.
async fn request(app: Weak<App>, msg: JsValue, id: u32, replies: mpsc::Sender<String>) {
    let (_alive, cancel) = watch::channel(());
    let fail = |e: &str| frame("err", id, [("e", s(e))]);
    let method = msg.get("m").as_str().and_then(|m| Method::from_bytes(m.to_utf8_lossy().as_bytes()).ok());
    let uri = msg.get("p").as_str().map(|p| p.to_utf8_lossy()).filter(|p| p.starts_with('/'));
    let body = match msg.get("b") {
        v if v.is_nullish() => Some(Vec::new()),
        JsValue::String(b) => STANDARD.decode(b.to_utf8_lossy()).ok(),
        _ => None,
    };
    let mut headers = HeaderMap::new();
    if let Some(h) = msg.get("h").as_object() {
        for (name, value) in h.iter() {
            let (Ok(name), Some(Ok(value))) = (HeaderName::from_bytes(name.to_utf8_lossy().as_bytes()), value.as_str().map(|v| HeaderValue::from_str(&v.to_utf8_lossy()))) else { continue };
            headers.append(name, value);
        }
    }
    let (Some(method), Some(uri), Some(body), Some(app)) = (method, uri, body, app.upgrade()) else {
        let _ = replies.send(fail("bad request")).await;
        return;
    };
    let res = crate::routes::dispatch_relay(&app, method, uri, headers, body, cancel).await;
    drop(app);
    let mut head = JsObject::new();
    for (name, value) in res.headers() {
        head.set(name.as_str(), s(&String::from_utf8_lossy(value.as_bytes())));
    }
    if replies.send(frame("head", id, [("s", JsValue::Number(f64::from(res.status().as_u16()))), ("h", JsValue::Object(head))])).await.is_err() {
        return;
    }
    let mut body = res.into_body();
    while let Some(next) = body.frame().await {
        let Ok(next) = next else {
            let _ = replies.send(fail("body failed")).await;
            return;
        };
        for piece in next.data_ref().map_or(&[][..], |d| &d[..]).chunks(CHUNK) {
            if replies.send(frame("chunk", id, [("d", s(&STANDARD.encode(piece)))])).await.is_err() {
                return;
            }
        }
    }
    let _ = replies.send(frame("end", id, [])).await;
}

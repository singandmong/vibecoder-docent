# 휴대폰 연결 (Cloudflare 중계 + 종단 암호화 PWA) 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Tailscale과 로그인 없이 Cloudflare Durable Objects 중계 서버와 브라우저 표준 E2EE(P-256 + AES-256-GCM)로 로컬 `docent-server`를 호스팅 PWA에 안전하게 연결하는 코드, 테스트, 배포 설정을 완성한다.

**Architecture:** `relay/`에 런타임 독립 라우팅 코어(`core.ts`)와 Cloudflare Worker/DO 어댑터(`worker.ts`, 절전 ping 자동응답)를 두고, `crates/docent-server/src/relay/`가 outbound WebSocket + P-256/AES-256-GCM 종단 암호화로 내부 Axum 라우터를 중계하며, `app/relay-transport.mjs`가 `HttpTransport`의 `fetchImpl`을 구현해 기존 웹 UI와 스트림(`/api/live`, `/api/ask`)을 그대로 재사용한다.

**Tech Stack:** Rust (`axum`, `tokio-tungstenite`, `p256`, `aes-gcm`, `hkdf`, `sha2`, `qrcode`), TypeScript (Cloudflare Workers + Durable Objects, Bun 테스트/어댑터), Browser ESM + Web Crypto API (`crypto.subtle`, `IndexedDB`), Node (`esbuild`).

**Spec:** `docs/superpowers/specs/2026-12-15-mobile-relay-pwa-design.md`

## Global Constraints

- 로그인과 클라우드 저장소를 두지 않는다. 모든 기록, 메모리, 기기 목록은 로컬 PC에만 저장한다.
- 이번 구현 범위는 코드, 테스트, 배포 설정(`wrangler.toml`, Pages 빌드 스크립트) 완성까지이며 실제 Cloudflare 계정 배포는 수행하지 않는다.
- 화면 문구와 문서에 가운데 점과 엠 대시를 쓰지 않는다.
- 웹 프런트엔드 암호화는 브라우저 내장 `crypto.subtle`만 사용하며 외부 JS 암호화 라이브러리를 추가하지 않는다.
- 테스트는 macOS, Linux, Windows 모두에서 통과해야 하며 임시 디렉터리 경로와 고정 포트에 의존하지 않는다(포트 0 바인드).
- `relay-key.json`과 `relay-devices.json`은 Unix에서 `0600` 권한으로 저장한다.

## Review Focus

1. **Rust와 WebCrypto 간 ECDSA/ECDH 인코딩 불일치:** 공개키는 uncompressed 65바이트(`0x04 || x || y`) raw, ECDSA 서명은 고정 64바이트 IEEE P1363(`r || s`)으로 통일해야 한다(Task 3, Task 5 상호운용 테스트로 고정).
2. **기기 해지 시 열린 스트림 생존:** 해지된 기기의 기존 `/api/live` SSE와 `/api/ask` NDJSON 스트림이 즉시 닫혀야 한다(Task 4 통합 테스트로 고정).
3. **64 KiB 프레임 상한 초과 응답:** 긴 `/api/transcript` 등 64 KiB를 넘는 응답을 단일 프레임으로 보내면 중계 서버가 `1009`로 끊으므로, 암호화 전 32 KiB 이하 청크로 분할 전송해야 한다(Task 4, Task 5 테스트로 고정).
4. **위조 또는 잔류 `#offer=` 처리:** `SHA-256("docent-relay-v1" || pub)[0..16] != sid`인 offer는 연결 전에 거부하고, 유효한 offer도 부팅 직후 `history.replaceState`로 주소창에서 즉시 제거해야 한다(Task 5 테스트로 고정).
5. **배포 전 `relayUrl` 미설정 가드:** `relayUrl`이 비어 있을 때 `POST /api/relay { enabled: true }`가 패닉이나 무한 재연결에 빠지지 않고 명확한 400 오류를 반환해야 한다(Task 4 테스트로 고정).

---

## File Structure

- **기존 보안 구멍 수정:**
  - Modify: `crates/docent-server/src/http.rs` (`local_request` 프록시 헤더 차단)
- **중계 서버 (`relay/`):**
  - Create: `relay/core.ts` (런타임 독립 방 라우팅, PC 챌린지 검증, 64 KiB 및 8대 제한)
  - Create: `relay/worker.ts` (Cloudflare Worker + DO `acceptWebSocket` + `setWebSocketAutoResponse`)
  - Create: `relay/bun-server.ts` (로컬 통합 테스트 및 추후 VPS 이식용 Bun WS 어댑터)
  - Create: `relay/wrangler.toml`, `relay/package.json`, `relay/core.test.ts`, `relay/README.md`
- **Rust 서버 중계 모듈 (`crates/docent-server/`):**
  - Modify: `crates/docent-server/Cargo.toml`, `crates/docent-server/src/settings.rs`, `crates/docent-server/src/lib.rs`, `crates/docent-server/src/routes.rs`
  - Create: `crates/docent-server/src/relay/mod.rs` (상태 관리, `/api/relay*` 핸들러, QR SVG 생성)
  - Create: `crates/docent-server/src/relay/identity.rs` (P-256 키쌍, `server_id`, 8자리 코드, `relay-devices.json`)
  - Create: `crates/docent-server/src/relay/crypto.rs` (2단계 E2EE 핸드셰이크, HKDF-SHA256, AES-256-GCM 카운터)
  - Create: `crates/docent-server/src/relay/allowlist.rs` (스펙 4.3절 허용 경로 23개 정확 일치 판정)
  - Create: `crates/docent-server/src/relay/client.rs` (outbound WSS 워커, 멀티플렉싱, 32 KiB 청크 분할, 즉시 해지)
  - Create: `crates/docent-server/tests/relay_e2e.rs` (로컬 WS 중계 기반 통합 테스트)
- **웹 PWA 중계 전송 및 UI (`app/`, `scripts/`):**
  - Create: `app/relay-crypto.mjs` (Web Crypto P-256/HKDF/AES-GCM, `IndexedDB` non-extractable 키, `#offer=` 검증)
  - Create: `app/relay-transport.mjs` (`fetchImpl` 구현, 스트리밍 멀티플렉싱, 25초 ping, 4401 복귀)
  - Create: `app/relay-crypto.test.mjs` (Node WebCrypto 테스트 + Rust 상호운용 테스트)
  - Modify: `app/index.html`, `app/i18n/ko.json`, `app/i18n/en.json`, `app/i18n/ja.json`, `crates/docent-server/src/assets.rs` (`STATIC_ASSETS`에 `relay-crypto.mjs`, `relay-transport.mjs` 추가)
  - Create: `scripts/build-pages.mjs` (Cloudflare Pages 정적 번들 및 `_headers` CSP 생성)
  - Modify: `package.json` (`build:pages` 스크립트 추가), `.gitignore` (`dist-pages/` 추가)

---

### Task 1: 기존 `local_request` 프록시 헤더 보안 구멍 수정

**Files:**
- Modify: `crates/docent-server/src/http.rs:193-206`
- Test: `crates/docent-server/src/http.rs` (기존 `#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: 없음
- Produces: `pub fn local_request(remote: SocketAddr, headers: &HeaderMap) -> bool` (기존 시그니처 유지, 프록시 헤더 차단 추가)

- [ ] **Step 1: 실패하는 단위 테스트 작성**

`crates/docent-server/src/http.rs`의 `tests` 모듈에 `local_request_rejects_forwarded_and_tailscale_headers`를 추가한다.
검증 항목:
1. `127.0.0.1:5000` + `Host: localhost:4747` (프록시 헤더 없음) → `true`
2. `X-Forwarded-For: 100.64.0.2` 추가 → `false`
3. `X-Forwarded-Host: mac.tail1234.ts.net` 추가 → `false`
4. `X-Forwarded-Proto: https` 추가 → `false`
5. `Tailscale-User-Login: user@example.com` 또는 `Tailscale-Funnel-Request: ?1` 추가 → `false`

- [ ] **Step 2: 테스트 실패 확인**

Run: `cargo test -p docent-server local_request_rejects_forwarded_and_tailscale_headers`
Expected: FAIL (`X-Forwarded-For` 등에서 `true` 반환).

- [ ] **Step 3: `local_request` 구현 수정**

`crates/docent-server/src/http.rs:194`에서 `headers.keys()`를 순회해 이름이 `x-forwarded-for`, `x-forwarded-host`, `x-forwarded-proto`이거나 `tailscale-`로 시작하는 헤더가 하나라도 있으면 즉시 `false`를 반환한다.

- [ ] **Step 4: 테스트 통과 확인**

Run: `cargo test -p docent-server http::tests`
Expected: PASS.

- [ ] **Step 5: 커밋**

`git commit` (message: `fix(server): reject proxy and tailscale headers in local_request`)

---

### Task 2: 중계 서버 코어 + Cloudflare Worker/DO + 로컬 Bun 어댑터

**Files:**
- Create: `relay/package.json`
- Create: `relay/core.ts`
- Create: `relay/worker.ts`
- Create: `relay/bun-server.ts`
- Create: `relay/wrangler.toml`
- Test: `relay/core.test.ts`

**Interfaces:**
- Consumes: 없음
- Produces:
  - `relay/core.ts`:
    - `export const MAX_FRAME_BYTES = 65536`
    - `export const MAX_PHONES_PER_ROOM = 8`
    - `export interface PeerSocket { id: string; send(data: string | ArrayBuffer | Uint8Array): void; close(code: number, reason?: string): void; }`
    - `export class RelayRoom { constructor(serverId: string, verifyPcProof: ProofVerifier); onConnect(role: "pc" | "phone", sock: PeerSocket): void; onMessage(sockId: string, data: string | ArrayBuffer | Uint8Array): Promise<void>; onClose(sockId: string): void; }`
    - `export function computeServerId(pcPubRaw: Uint8Array): Promise<string>` (32자리 소문자 hex: `SHA-256("docent-relay-v1" || pcPubRaw)[0..16]`)
    - `export function verifyPcSignature(pcPubRaw: Uint8Array, nonceHex: string, serverId: string, sigP1363: Uint8Array): Promise<boolean>`
  - `relay/worker.ts`: Cloudflare Worker `fetch` + `RelayDurableObject` (`acceptWebSocket`, `setWebSocketAutoResponse('{"type":"ping"}', '{"type":"pong"}')`)
  - `relay/bun-server.ts`: `export function startBunRelay(port?: number): { port: number; url: string; stop(): void }`

- [ ] **Step 1: `relay/package.json`과 실패하는 테스트 `relay/core.test.ts` 작성**

`relay/core.test.ts`에 아래 테스트를 작성한다(WebCrypto `crypto.subtle`로 실제 P-256 키쌍 생성):
1. `rejects_pc_with_wrong_server_id_or_signature`: 잘못된 서명 또는 `pub`과 불일치하는 `server_id`로 증명 시 `4401`로 닫힘.
2. `admits_proven_pc_and_relays_opaque_frames`: 정상 서명 PC 접속 → phone 접속 시 PC에 `{"type":"phone_open","phoneId":...}`, phone에 `{"type":"ready","pcOnline":true}` 전달 → 양방향 바이너리/텍스트 프레임 바이트 그대로 중계.
3. `closes_oversized_frame_with_1009`: 65,537바이트 프레임 전송 시 해당 소켓 `1009`로 닫힘.
4. `enforces_max_8_phones_per_room`: 8대 연결 유지 상태에서 9번째 phone 접속 시 `1013`으로 닫힘.
5. `bun_adapter_ping_pong_and_health`: `startBunRelay(0)` 기동 → `GET /health` 200, 잘못된 버전 `v=2`는 `1008`, `{"type":"ping"}` → `{"type":"pong"}`.

- [ ] **Step 2: 테스트 실패 확인**

Run: `cd relay && bun test core.test.ts` (또는 `node --test`)
Expected: FAIL (`core.ts` 없음).

- [ ] **Step 3: `relay/core.ts`, `relay/worker.ts`, `relay/bun-server.ts`, `relay/wrangler.toml` 구현**

- `core.ts`:
  - PC 접속 시 32바이트 hex `nonce`로 `{"type":"challenge","nonce"}` 전송. PC가 `{"type":"proof","pub":"<base64url>","sig":"<base64url>"}`로 답하면 `computeServerId(pub) === serverId` 및 `verifyPcSignature(pub, nonce, serverId, sig)`(서명 대상: UTF-8 `serverId + "\0" + nonce + "\0" + "docent-relay-proof-v1"`) 검증. 실패 시 `4401`.
  - 중계 프레임 규격: PC 쪽 소켓은 여러 휴대폰을 구분하기 위해 `{"type":"frame","phoneId":"<id>","data":"<base64>"}` 또는 바이너리 헤더(`16byte phoneId || payload`) 중 **단순한 바이너리 프레임(`[16B uuid bytes][payload]`)**을 쓰고, 휴대폰 쪽 소켓은 raw payload만 주고받는다(휴대폰은 단일 PC 연결만 보므로 추가 래핑 불필요).
  - 검증 전 PC 소켓은 기존 PC를 밀어내지 않으며, 검증 완료 시 기존 PC 소켓을 `1008`로 교체.
- `worker.ts`:
  - `GET /health` → `200 ok`.
  - `GET /v1/ws?server_id=<32hex>&role=pc|phone&v=1` 검증 후 DO로 포워딩.
  - DO 생성자에서 `state.setWebSocketAutoResponse(new WebSocketRequestResponsePair('{"type":"ping"}', '{"type":"pong"}'))` 등록.
  - `webSocketMessage` / `webSocketClose`에서 소켓 attachment(`role`, `phoneId`, `proven`)를 복원해 Hibernation 이후 깨어나도 방 상태를 유지.
  - IP당 120/분, 전역 600/분 Rate Limiting 바인딩 호출(바인딩 미주입 로컬 환경에서는 안전하게 통과).
- `wrangler.toml`:
  - Durable Object 바인딩(`RELAY_ROOM`), Rate Limiting 바인딩(`RL_PER_IP` 120/60s, `RL_GLOBAL` 600/60s), `[observability] enabled = false`, `migrations` 정의.
- `bun-server.ts`: `Bun.serve`로 `core.ts`를 감싼 로컬/VPS 서버(`GET /health`, `GET /v1/ws`, `ping`/`pong`).

- [ ] **Step 4: 테스트 통과 확인**

Run: `cd relay && bun test core.test.ts`
Expected: PASS (5개 테스트 전부 통과).

- [ ] **Step 5: 커밋**

`git commit` (message: `feat(relay): add Cloudflare DO relay core, worker, and Bun adapter`)

---

### Task 3: Rust E2EE 암호화, 기기 저장소, 허용 경로 게이트

**Files:**
- Modify: `crates/docent-server/Cargo.toml`
- Create: `crates/docent-server/src/relay/identity.rs`
- Create: `crates/docent-server/src/relay/crypto.rs`
- Create: `crates/docent-server/src/relay/allowlist.rs`
- Create: `crates/docent-server/src/relay/mod.rs` (서브모듈 선언만 먼저 추가)
- Modify: `crates/docent-server/src/lib.rs` (`pub mod relay;`)

**Interfaces:**
- Consumes: 없음
- Produces:
  - `relay::identity`:
    - `pub struct PcIdentity { pub server_id: String, pub pub_raw: [u8; 65], ... }`
    - `impl PcIdentity { pub fn load_or_create(dir: &Path) -> std::io::Result<Self>; pub fn sign_p1363(&self, msg: &[u8]) -> [u8; 64]; }`
    - `pub fn compute_server_id(pub_raw: &[u8; 65]) -> String` (Task 2 `core.ts`와 동일한 `SHA-256("docent-relay-v1" || pub_raw)[0..16]` 32hex)
    - `pub struct PairingCode { pub code: String, pub expires_at: u64, pub failures: u8 }` (8자 Crockford base32, 10분 유효, 5회 실패 시 폐기)
    - `pub struct DeviceStore` (`load`, `list`, `find_by_pub`, `register`, `revoke`, `touch_last_seen_throttled` 60초 간격 디스크 쓰기, `0600` 권한)
  - `relay::crypto`:
    - `pub struct E2eeSession { ... }`
    - `pub fn accept_hello(pc: &PcIdentity, hello_bytes: &[u8]) -> Result<(Vec<u8>, E2eeSession, [u8; 32], [u8; 32]), CryptoError>` (`welcome` JSON 바이트, 세션, `nonce_p`, `nonce_c` 반환)
    - `pub fn verify_device_auth(auth_bytes: &[u8], server_id: &str, nonce_p: &[u8; 32], nonce_c: &[u8; 32]) -> Result<AuthPayload, CryptoError>`
    - `impl E2eeSession { pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError>; pub fn decrypt(&mut self, frame: &[u8]) -> Result<Vec<u8>, CryptoError>; }` (프레임 형식: `[8B big-endian counter][ciphertext + 16B GCM tag]`, 12B nonce = `[4B 0x00][8B counter]`)
  - `relay::allowlist`:
    - `pub fn is_relay_allowed(method: &Method, path: &str) -> bool`

- [ ] **Step 1: `Cargo.toml` 의존성 추가 및 실패하는 단위 테스트 작성**

`crates/docent-server/Cargo.toml`에 `p256 = { version = "0.13", features = ["ecdh", "ecdsa"] }`, `aes-gcm = "0.10"`, `hkdf = "0.12"`, `base64 = "0.22"`, `rand_core = { version = "0.6", features = ["getrandom"] }`, `qrcode = { version = "0.14", default-features = false, features = ["svg"] }`, `tokio-tungstenite = { version = "0.26", default-features = false, features = ["connect", "rustls-tls-webpki-roots"] }`를 추가한다.

각 파일의 `#[cfg(test)]`에 아래 테스트 작성:
- `identity.rs`:
  1. `server_id_matches_sha256_prefix_and_persists_0600`
  2. `pairing_code_expires_after_10_min_and_burns_after_5_failures`
  3. `device_store_throttles_last_seen_writes_to_60s`
- `crypto.rs`:
  1. `e2ee_two_step_handshake_and_roundtrip_encryption` (가짜 휴대폰이 `hello` 전송 → `accept_hello` → `welcome` 서명 검증 → 대칭키 유도 → 암호화 채널 안에서 `auth` 전송 및 검증 → 양방향 메시지 암복호화)
  2. `rejects_tampered_or_replayed_or_out_of_order_frame`
- `allowlist.rs`:
  1. `allows_exact_23_spec_routes_and_blocks_admin_routes` (스펙 4.3절 23개 허용 경로 전부 `true`, `/api/relay`, `/api/relay/code`, `/api/host`, `/api/peers`, `/api/update`, `/api/mobile`, `/api/telegram`, `/api/stop`, `/api/profiles/a/extra` 전부 `false`)

- [ ] **Step 2: 테스트 실패 확인**

Run: `CARGO_BUILD_JOBS=4 cargo test -p docent-server relay::`
Expected: FAIL (미구현).

- [ ] **Step 3: `identity.rs`, `crypto.rs`, `allowlist.rs` 구현**

- `crypto.rs` 키 유도 계약(Task 5 브라우저 구현과 1바이트도 다르지 않게 고정):
  - `hello` JSON: `{"type":"hello","ephPub":"<base64url 65B>","nonce":"<base64url 32B>"}`
  - `welcome` JSON: `{"type":"welcome","ephPub":"<base64url 65B>","nonce":"<base64url 32B>","sig":"<base64url 64B P1363>"}`
  - `welcome` 서명 입력: `server_id.as_bytes() || eph_phone_raw(65B) || eph_pc_raw(65B) || nonce_p(32B) || nonce_c(32B)`
  - HKDF: `salt = nonce_p(32B) || nonce_c(32B)`, `ikm = ecdh_shared_x(32B)`, `info = b"docent-e2ee-v1"`, 출력 64바이트 (`[0..32]` = `key_p2c`, `[32..64]` = `key_c2p`).
  - `auth` JSON(암호화 프레임 #0): `{"type":"auth","devPub":"<base64url 65B>","devName":"<string>","pairCode":"<opt 8char>","sig":"<base64url 64B P1363>"}`
  - `auth` 서명 입력: `server_id.as_bytes() || nonce_p(32B) || nonce_c(32B) || dev_pub_raw(65B)`

- [ ] **Step 4: 테스트 통과 확인**

Run: `CARGO_BUILD_JOBS=4 cargo test -p docent-server relay::`
Expected: PASS.

- [ ] **Step 5: 커밋**

`git commit` (message: `feat(server): add relay identity, P-256 E2EE crypto, and allowlist`)

---

### Task 4: Rust 중계 클라이언트 워커, 멀티플렉싱, `/api/relay*` API

**Files:**
- Modify: `crates/docent-server/src/settings.rs` (`relay_url`, `relay_app_url`)
- Modify: `crates/docent-server/src/lib.rs` (`App.relay: Arc<RelayManager>`)
- Modify: `crates/docent-server/src/routes.rs` (`/api/relay*` 라우트 + `pub(crate) async fn dispatch_relay(...)`)
- Create: `crates/docent-server/src/relay/client.rs`
- Modify: `crates/docent-server/src/relay/mod.rs` (`RelayManager`, QR SVG, API 응답 조립)
- Test: `crates/docent-server/tests/relay_e2e.rs`

**Interfaces:**
- Consumes: Task 1 `local_request`, Task 3 `PcIdentity`, `DeviceStore`, `E2eeSession`, `is_relay_allowed`
- Produces:
  - `Settings`: `pub relay_url: Option<String>`, `pub relay_app_url: Option<String>` (`DOCENT_RELAY_URL` / `config.relayUrl`, `DOCENT_RELAY_APP_URL` / `config.relayAppUrl`)
  - 로컬 전용 HTTP API (`require_local` 필수):
    - `GET /api/relay` → `{ enabled, status, error, relayUrl, appUrl, serverId, offerUrl, qrSvg, code, codeExpiresAt, devices }`
    - `POST /api/relay` `{ enabled: bool }` → `relayUrl` 미설정 상태에서 `enabled: true` 요청 시 `400` 반환
    - `POST /api/relay/code` → 새 8자리 코드와 갱신된 `offerUrl`, `qrSvg`
    - `DELETE /api/relay/devices/:id` → 기기 삭제 + 활성 세션/스트림 즉시 종료
  - 암호화 채널 위 HTTP 멀티플렉싱 JSON 규격:
    - Phone → PC: `{"t":"req","id":<u32>,"m":"GET","p":"/api/sessions","h":{...},"b":"<opt base64>"}`, `{"t":"abort","id":<u32>}`
    - PC → Phone: `{"t":"head","id":<u32>,"s":<u16>,"h":{...}}`, `{"t":"chunk","id":<u32>,"d":"<base64, max 32768 raw bytes>"}`, `{"t":"end","id":<u32>}`, `{"t":"err","id":<u32>,"e":"<msg>"}`

- [ ] **Step 1: 실패하는 통합 테스트 `crates/docent-server/tests/relay_e2e.rs` 작성**

임시 포트(0)에 간단한 인프로세스 WS 중계 서버(테스트용)와 `docent-server`를 띄우고 아래 시나리오를 검증한다:
1. `relay_enable_without_url_returns_400`: `relayUrl` 미설정 시 `POST /api/relay { enabled: true }`가 400 반환.
2. `relay_pair_fetch_stream_block_admin_and_revoke_closes_live`:
   - `POST /api/relay { enabled: true }` → `GET /api/relay`에서 `offerUrl`, `qrSvg`, 8자리 `code` 확인.
   - 가짜 휴대폰 클라이언트가 E2EE 핸드셰이크 + `code`로 짝짓기 성공.
   - 암호화 채널로 `GET /api/health` 200, 100 KiB 이상 큰 응답 청크 분할(각 청크 ≤ 32 KiB) 수신 성공.
   - 암호화 채널로 `POST /api/update`, `POST /api/relay`, `POST /api/host` 호출 시 전부 `403`.
   - 암호화 채널로 `GET /api/live` SSE 스트림 오픈 후, PC에서 `DELETE /api/relay/devices/:id` 호출 → 열린 `/api/live` 스트림이 1초 내 즉시 종료되고, 같은 기기 키로 재접속 시 `4401` 거부.
3. `non_local_cannot_call_relay_admin_api`: 프록시 헤더가 붙은 요청으로 `GET /api/relay` 호출 시 `403`.

- [ ] **Step 2: 테스트 실패 확인**

Run: `CARGO_BUILD_JOBS=4 cargo test -p docent-server --test relay_e2e`
Expected: FAIL.

- [ ] **Step 3: `settings.rs`, `relay/client.rs`, `relay/mod.rs`, `routes.rs`, `lib.rs` 구현**

- `routes.rs`에 `pub(crate) async fn dispatch_relay(app: &App, method: Method, uri: String, headers: HeaderMap, body: Vec<u8>) -> axum::response::Response`를 추가해 `is_relay_allowed` 통과 후 `local == false` 컨텍스트로 기존 `route`를 호출한다.
- `relay/client.rs`:
  - `tokio-tungstenite` outbound 연결, 1s~30s 지수 백오프, 25초마다 `{"type":"ping"}`, 30초 무응답 시 닫고 재연결.
  - `phone_open` 수신 시 폰별 태스크 + `CancellationToken` 생성. `auth` 성공 시 `device_id`에 토큰 등록.
  - 응답 본문을 읽을 때 32,768바이트 단위로 잘라 `chunk` 프레임 전송(64 KiB 중계 제한 준수).
  - `DELETE /api/relay/devices/:id` 시 해당 `device_id`의 모든 `CancellationToken`을 cancel해 활성 세션과 SSE/NDJSON 스트림을 즉시 종료.
- `relay/mod.rs`: `qrcode` 크레이트로 `offerUrl`의 SVG 생성, `App::shutdown` 시 백그라운드 중계 워커 정리.

- [ ] **Step 4: 테스트 통과 확인**

Run: `CARGO_BUILD_JOBS=4 cargo test -p docent-server --test relay_e2e`
Expected: PASS.

- [ ] **Step 5: 커밋**

`git commit` (message: `feat(server): add outbound relay worker, multiplexing, and /api/relay APIs`)

---

### Task 5: 브라우저 E2EE + `RelayTransport` + PC 및 PWA UI

**Files:**
- Create: `app/relay-crypto.mjs`
- Create: `app/relay-transport.mjs`
- Create: `app/relay-crypto.test.mjs`
- Modify: `app/index.html` (설정 > 연결 탭 휴대폰 연결 카드 + 호스팅 PWA 짝짓기 오버레이 + `HttpTransport` 주입)
- Modify: `app/i18n/ko.json`, `app/i18n/en.json`, `app/i18n/ja.json`
- Modify: `crates/docent-server/src/assets.rs` (`#[include]`와 `STATIC_ASSETS` 배열에 `relay-crypto.mjs`, `relay-transport.mjs` 추가)

**Interfaces:**
- Consumes: Task 3/4 와이어 포맷 및 `/api/relay*` API
- Produces:
  - `app/relay-crypto.mjs`:
    - `export async function parseAndVerifyOffer(hashOrUrl)` (`#offer=` 파싱 + `SHA-256("docent-relay-v1" || pub)[0..16] === sid` 검증, 위조 시 throw)
    - `export async function getOrCreateDeviceKey(storage?)` (브라우저 `IndexedDB` non-extractable ECDSA P-256 키쌍, 테스트용 메모리 주입 가능)
    - `export class BrowserE2eeSession { static async handshake(sendRaw, recvRaw, offer, deviceKey, deviceName); async encrypt(bytes); async decrypt(frame); }`
  - `app/relay-transport.mjs`:
    - `export function createRelayFetch(config, options)` → `(url, init) => Promise<Response>` (`HttpTransport` 두 번째 인자 `fetchImpl` 규격, SSE/NDJSON `ReadableStream` 지원, `init.signal` abort 시 `{"t":"abort"}` 전송, `4401` 수신 시 `onRevoked()` 콜백 후 재연결 중단)

- [ ] **Step 1: 실패하는 테스트 `app/relay-crypto.test.mjs` 작성**

Node 22+ 내장 `crypto.subtle`로 아래 테스트 작성:
1. `rejects_forged_offer_where_sid_does_not_match_pub`
2. `parses_valid_offer_from_fragment`
3. `relay_fetch_streams_chunks_and_handles_abort_and_4401_revoke` (가짜 E2EE 상대방과 100 KiB 분할 스트림 + `AbortController` + `4401` 해지 콜백 검증)
4. `interop_with_rust_docent_server_e2ee` (Task 3/4와 동일한 테스트 벡터로 서명 P1363 64B, HKDF 64B, AES-GCM 프레임 호환 검증)

- [ ] **Step 2: 테스트 실패 확인**

Run: `node --test app/relay-crypto.test.mjs`
Expected: FAIL (`relay-crypto.mjs` 없음).

- [ ] **Step 3: `app/relay-crypto.mjs`, `app/relay-transport.mjs` 구현**

- Task 3의 `crypto.rs`와 바이트 단위 계약 동일(P1363 64B 서명, raw 65B 공개키, big-endian 8B 카운터 + 12B nonce).
- `relay-transport.mjs`: 25초마다 `{"type":"ping"}`, 30초 무응답 시 닫고 지수 백오프 재연결(단 `4401`이면 재연결 금지).
- 부팅 시 `location.hash`에 `#offer=`가 있으면 파싱 직후 `history.replaceState(null, "", location.pathname + location.search)`로 주소창에서 제거.

- [ ] **Step 4: `app/index.html`과 `app/i18n/{ko,en,ja}.json` 업데이트**

- PC 로컬 모드(`#paneLink`): "휴대폰 연결" 카드 추가(켜기/끄기 스위치, QR SVG, 8자리 코드, 새 코드 버튼, 연결 링크 복사 버튼, 짝지은 기기 목록 + 기기별 끊기 버튼).
- 호스팅 PWA 모드(메타 `<meta name="docent-mode" content="relay">` 또는 저장된 relay PC 설정 존재 시):
  - `new HttpTransport(location.origin, relayFetch, t)`로 연결.
  - 미짝짓기 상태: Safari 탭(`!standalone && iOS`)이면 홈 화면 추가 안내 + **연결 링크 복사 버튼**, 홈 화면 앱이면 연결 링크 붙여넣기(및 지원 기기 카메라 스캔) 화면 표시.
  - PC 관리 카드(업데이트, Tailscale 공유, 다른 컴퓨터, 휴대폰 연결)는 숨김.
- 모든 i18n 문자열에 가운데 점과 엠 대시 금지 규칙 준수 (`crates/docent-core/tests/i18n.rs` 통과 확인).

- [ ] **Step 5: 테스트 통과 확인**

Run: `node --test app/relay-crypto.test.mjs && CARGO_BUILD_JOBS=4 cargo test -p docent-core --test i18n && CARGO_BUILD_JOBS=4 cargo test -p docent-server assets::tests`
Expected: PASS.

- [ ] **Step 6: 커밋**

`git commit` (message: `feat(web): add WebCrypto E2EE relay transport and mobile pairing UI`)

---

### Task 6: Cloudflare Pages 정적 빌드 스크립트 + 전체 검증

**Files:**
- Create: `scripts/build-pages.mjs`
- Modify: `package.json` (`"build:pages": "node scripts/build-pages.mjs"`)
- Create: `relay/README.md`

**Interfaces:**
- Consumes: `app/build.mjs`, `app/index.html`, `app/i18n/*.json`, `app/relay-crypto.mjs`, `app/relay-transport.mjs`
- Produces: `dist-pages/` 정적 배포 산출물(`index.html`에 `docent-mode=relay` 메타 및 기본 i18n 주입, `_headers` CSP 정책, 모든 정적 자산 포함)

- [ ] **Step 1: 실패하는 검증 확인 (`npm run build:pages` 없음)**

Run: `npm run build:pages`
Expected: FAIL (`Missing script: "build:pages"`).

- [ ] **Step 2: `scripts/build-pages.mjs`, `package.json`, `relay/README.md` 작성**

- `scripts/build-pages.mjs`:
  - 먼저 `app/build.mjs` 산출물(`app/assets/docent-markdown.js`, `PretendardVariable.woff2`) 존재 확인(없으면 실행).
  - `dist-pages/`를 깨끗하게 만들고 `assets.rs`의 정적 자산 전체(`index.html`에 기본 i18n 렌더 및 `<meta name="docent-mode" content="relay">` 주입, `favicon.svg`, `transport.mjs`, `relay-crypto.mjs`, `relay-transport.mjs`, `conversations.mjs`, `session-client.mjs`, `session-view.mjs`, `mobile.mjs`, `mobile.css`, `sw.js`, `offline.html`, `manifest.webmanifest`, `assets/docent-markdown.js`, `assets/docent-markdown.css`, `assets/PretendardVariable.woff2`, `assets/Pretendard-LICENSE.txt`, 루트 `/app-icon-192.png` 및 `/app-icon-512.png`, `i18n/*.json`)를 복사.
  - `dist-pages/_headers` 생성: `Content-Security-Policy`(`default-src 'self'; connect-src 'self' wss: https:; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'`), `index.html`에 `Cache-Control: no-store`.
- `relay/README.md`: 추후 배포 시 실행할 `wrangler deploy`, `wrangler pages deploy dist-pages`, PC 설정용 `DOCENT_RELAY_URL`과 `DOCENT_RELAY_APP_URL` 안내.
- `.gitignore`에 `dist-pages/` 추가.

- [ ] **Step 3: 빌드 및 전체 검증 실행**

1. `npm run build:pages` → `dist-pages/index.html`, `dist-pages/_headers`, `dist-pages/relay-transport.mjs` 생성 확인.
2. `cd relay && bun test` → PASS.
3. `node --test app/relay-crypto.test.mjs` → PASS.
4. `CARGO_BUILD_JOBS=4 cargo test --workspace` → PASS.
5. `app/i18n/*.json`과 새 문서에 가운데 점(`·`) 및 엠 대시(`—`) 금지 검사.

- [ ] **Step 4: 커밋**

`git commit` (message: `build(pages): add Cloudflare Pages static bundle script and relay deploy docs`)

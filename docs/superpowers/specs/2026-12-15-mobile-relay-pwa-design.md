# 휴대폰 연결 설계: Cloudflare 중계 + 종단 암호화 PWA (Ovis 경량판)

Date: 2026-12-15
Status: 승인됨 (2026-12-15, 주인 결정: 코드와 배포 설정 먼저 완성 후 배포는 추후 진행). 기존 Tailscale 1단계 설계(`2026-12-15-mobile-tailscale-onboarding-design.md`)를 대체한다.

## 1. 왜 이렇게 만드는가

최종 목표는 누구나 쉽게 자기 PC의 `vibecoder-docent` 해설을 휴대폰에서 보는 것이다.
기존 Tailscale 방식은 운영비가 0원이지만, 사용자가 PC와 휴대폰 양쪽에 Tailscale을 깔고 로그인한 뒤 HTTPS까지 켜야 해서 진입 장벽이 높다.

주인 결정(2026-12-15):
- Ovis처럼 **Cloudflare 중계 서버**를 띄워 Tailscale 없이도 어디서나 바로 연결되게 한다.
- **로그인은 넣지 않는다.** 바이브코딩 해설을 받는 데 계정 가입까지 요구하면 복잡하다.
- **작업 메모리, 전사, 도슨트 이용 내역, 기기 목록은 모두 로컬 PC에만 저장한다.** 중계 서버는 암호문만 통과시킨다.
- **최대한 단순하게** 만든다.

## 2. 검토한 접근법

| 방식 | 요약 | 장점 | 대가 | 결정 |
|---|---|---|---|---|
| **A. Ovis 경량판** | Cloudflare DO 중계 단일 경로 + 정적 PWA + 브라우저 표준 Web Crypto(P-256, AES-256-GCM) | 외부 JS 암호화 라이브러리 없음, Mixed Content 문제 없음, 기존 `app/transport.mjs` 재사용 | 같은 Wi-Fi에서도 중계 서버를 거침(텍스트 위주라 지연 및 비용 미미) | **채택** |
| **B. Ovis 풀스펙** | Wi-Fi/Tailscale 직접 연결 우선 + 안 되면 중계 전환 + Noise 프로토콜 | 집 안에서 중계 트래픽 절약 | iOS Safari PWA는 HTTPS 페이지에서 사설 IP(`http://192.168.x.x`) 접속을 차단(Mixed Content)해 웹 단계에서 실익이 적고 복잡도가 3배 이상 증가 | 보류(네이티브 앱 단계) |
| **C. Tailscale Serve 전용** | 중계 서버 없이 `tailscale serve` + QR/코드 짝짓기 | 서버 운영비 0원 | 사용자가 양쪽에 Tailscale 설치 및 로그인 필요 | 대체됨(고급 옵션으로만 유지) |

## 3. 목표, 하지 않는 것, 실패 조건

### 목표
- Tailscale이나 별도 앱 설치 없이, PC 화면의 QR을 아이폰으로 찍고 홈 화면에 추가해 바로 쓴다.
- 계정 가입과 로그인 없이 QR과 일회용 코드(8자리, 10분 유효)로 짝짓는다.
- PC와 휴대폰 사이 모든 트래픽은 종단 암호화(E2EE)하여 중계 서버가 내용을 읽거나 바꿀 수 없게 한다.
- PC 설정 화면에서 기기별로 연결을 끊으면, 이미 열려 있는 실시간 스트림(`/api/live`, `/api/ask`)까지 즉시 닫힌다.
- Cloudflare Durable Objects의 WebSocket 절전(Hibernation)을 써서 유휴 PC 연결 비용을 0원으로 유지한다.
- 중계 라우팅 코어는 런타임 독립적으로 분리해, 필요 시 일반 저가 서버(Bun/VPS)로 그대로 옮길 수 있게 한다.
- 직전 검토에서 발견된 기존 `docent-mobile`의 `Host: localhost` 보안 구멍(`local_request`)을 함께 막는다.

### 하지 않는 것
- 사용자 계정, 로그인, 클라우드 동기화, 클라우드 저장소.
- Wi-Fi/Tailscale 직접 연결 자동 전환(네이티브 앱 단계로 미룸).
- Noise 프로토콜 및 양자내성 하이브리드(ML-KEM-768).
- 푸시 알림, 다중 PC 동시 전환 UI.
- 유료 과금/한도 강제(Relay pass) 구현. 필요해지면 추후 추가.

### 실패로 보는 것
- 중계 서버가 세션 목록, 전사, 질문, 해설의 평문을 읽을 수 있는 경우.
- 짝짓지 않은 기기나 해지된 기기가 데이터를 읽거나 `/api/ask`를 호출할 수 있는 경우.
- 휴대폰이 PC 관리 기능(`/api/relay`, `/api/host`, `/api/peers`, `/api/update` 등)을 호출할 수 있는 경우.
- 유휴 PC의 ping 때문에 Cloudflare Durable Object가 계속 깨어나 과금되는 경우.

## 4. 전체 구조

```mermaid
flowchart LR
  Phone["아이폰 PWA (Cloudflare Pages)"] <-->|"WSS + E2EE (P-256, AES-GCM)"| Relay["중계 서버 (Cloudflare Worker + DO)"]
  Relay <-->|"WSS + E2EE (P-256, AES-GCM)"| PC["로컬 PC (docent-server + 로컬 저장소)"]
```

구성요소는 세 개다.

### 4.1 중계 서버 (`relay/`)
- `relay/core.ts`: 런타임에 묶이지 않는 순수 방 라우팅 및 제한 로직.
- `relay/worker.ts`: Cloudflare Worker + Durable Object 어댑터(`server_id`당 DO 1개).
- 엔드포인트:
  - `GET /health`: `200 ok`
  - `GET /v1/ws?server_id=<32hex>&role=pc|phone&v=1`: WebSocket 업그레이드. `v !== "1"`이면 `1008`로 닫음.
- **PC 사칭 방지**:
  - PC는 최초 1회 ECDSA P-256 정적 키쌍을 생성해 로컬 데이터 폴더에 `0600` 권한으로 저장한다.
  - `server_id`는 `SHA-256("docent-relay-v1" || pc_pub_raw)[0..16]`의 32자리 소문자 hex다.
  - PC가 `role=pc`로 접속하면 중계 서버가 `{"type":"challenge","nonce":"<32byte hex>"}`를 보내고, PC가 `pc_pub`와 서명을 돌려줘 검증에 통과해야만 방의 PC 자리를 점유한다.
- **절전(Hibernation)과 비용 통제**:
  - `state.acceptWebSocket(ws)`로 절전 WebSocket을 사용한다.
  - `state.setWebSocketAutoResponse(new WebSocketRequestResponsePair('{"type":"ping"}', '{"type":"pong"}'))`를 등록한다. PC와 휴대폰 모두 25초마다 ping을 보내고, Cloudflare가 Durable Object를 깨우지 않고 pong을 돌려준다.
  - 인위적인 DO 유휴 알람 타이머는 두지 않는다(유휴 중 불필요한 DO 기상을 막고, 끊긴 소켓은 양쪽 클라이언트의 30초 무응답 감지 및 TCP/WS close로 정리).
  - Workers Logs(`[observability] enabled = false`)와 DO 스토리지 쓰기를 쓰지 않는다.
- **안전 한도**:
  - 프레임 최대 크기 128 KiB (초과 시 `1009`; 64 KiB HTTP 본문의 base64와 헤더를 1프레임 수용, 초과는 휴대폰에서 요청 단위 413 거부).
  - 방당 동시 휴대폰 최대 8대 (미인증 자리부터 정리하고, 인증된 8대가 가득 차면 `1013`). 미인증 PC 증명 대기는 최대 4개, 15초 만료.
  - Cloudflare Rate Limiting으로 IP당 분당 연결 수 제한(120/분, 모바일 CGNAT 여유), 전역 600/분.

### 4.2 호스팅 PWA (`app/` 정적 빌드 → Cloudflare Pages)
- 기존 `app/` 정적 자산(`index.html`, `transport.mjs`, `mobile.mjs`, `sw.js`, `manifest.webmanifest`, `assets/docent-markdown.js` 등)을 정적 디렉터리로 묶어 Cloudflare Pages에 배포한다.
- **연결 주소와 보안**:
  - PC가 만드는 QR 주소는 `https://<app-host>/#offer=<base64url JSON>` 형식이다.
  - `offer` 내용: `{ v: 1, sid, pub, relay, code, name }` (`sid`: PC의 `server_id`, `pub`: PC 정적 공개키, `relay`: 중계 WSS 주소, `code`: 8자리 짝짓기 코드, `name`: PC 이름).
  - `#` 뒤(fragment)는 브라우저가 Pages 서버로 보내지 않는다. 앱은 시작 직후 `offer`를 읽고 `history.replaceState`로 주소창에서 즉시 지운다.
- **iPhone 홈 화면 앱(PWA) 흐름**:
  - iPhone은 Safari 탭과 홈 화면 앱의 저장소(IndexedDB/localStorage)가 분리된다.
  - Safari 탭에서 QR을 열면 "홈 화면에 추가한 뒤 그 아이콘에서 열어 주세요" 안내와 함께 **연결 링크 복사 버튼**(`#offer=...` 전체, PC 공개키 `pub` 포함)을 제공한다.
  - 홈 화면 앱을 처음 열면 저장된 PC 정보가 없으므로 짝짓기 화면(카메라 QR 스캔 또는 복사한 연결 링크 붙여넣기)을 보여 준다. 공개키가 빠진 수동 입력은 허용하지 않아 MITM 방지를 유지한다.
  - 기기 키쌍(ECDSA P-256)은 브라우저 `IndexedDB`에 non-extractable `CryptoKey`로 저장한다.
- **전송 계층 (`app/relay-transport.mjs`)**:
  - `HttpTransport`의 `fetchImpl` 인터페이스(`(url, init) => Promise<Response>`)를 구현한다.
  - 암호화된 WebSocket 하나로 HTTP 요청과 스트리밍 응답(`/api/live` SSE, `/api/ask` NDJSON)을 `req_id`별로 멀티플렉싱한다.
  - 메시지 종류: `req` (method, path, headers, body), `res_head` (status, headers), `res_chunk` (bytes), `res_end`, `req_abort`.
  - 401(해지됨) 응답을 받으면 자동 재연결을 멈추고 짝짓기 화면으로 돌아간다.

### 4.3 로컬 PC (`crates/docent-server`)
- **설정 API (PC 로컬 화면 전용, `local_request` 필수)**:
  - `GET /api/relay`: 현재 상태(`off`, `connecting`, `connected`, `error`), QR SVG, 8자리 코드(남은 시간), 짝지은 기기 목록.
  - `POST /api/relay`: `{ enabled: true | false }` 켜기/끄기.
  - `POST /api/relay/code`: 새 8자리 짝짓기 코드 발급(기존 코드 무효화, 10분 유효, 5회 오입력 시 폐기).
  - `DELETE /api/relay/devices/:id`: 기기 해지.
- **outbound WebSocket 워커**:
  - `enabled == true`일 때 `tokio-tungstenite`로 중계 서버에 연결을 유지한다(지수 백오프 1초~30초, 10초 ping).
  - 휴대폰 연결이 들어오면 E2EE 핸드셰이크를 수행하고, 복호화된 HTTP 요청을 내부 Axum 라우터에 전달한다.
- **권한 격리**:
  - 중계로 들어온 모든 요청은 `local_request == false`로 처리한다.
  - 허용 경로(정확 일치, `:id`만 패턴 일치): `GET /api/health`, `GET /api/profiles`, `PATCH /api/profiles/:id`, `GET /api/sessions`, `GET /api/session-about`, `GET /api/session-prefs`, `POST /api/session-prefs`, `GET /api/transcript`, `GET /api/prefetch`, `GET /api/models`, `GET /api/session-model`, `GET /api/evidence`, `GET /api/glossary`, `GET /api/wiki`, `POST /api/wiki/extract`, `GET /api/favorites`, `POST /api/favorites`, `GET /api/history`, `GET /api/jobs`, `GET /api/live`, `POST /api/ask`, `POST /api/ask/cancel`, `POST /api/ask/steer`.
  - 그 외 관리 경로(`/api/relay*`, `/api/host`, `/api/peers*`, `/api/update*`, `/api/mobile*`, `/api/telegram*`)는 무조건 `403`. 휴대폰 중계 모드 화면에서는 PC 업데이트와 PC 관리 UI를 숨긴다.
- **기기 저장 및 즉시 해지**:
  - 짝지은 기기 목록은 로컬 데이터 폴더의 `relay-devices.json`(`0600`)에 저장한다. `lastSeenAt` 갱신은 분 단위로 제한해 디스크 쓰기를 줄인다.
  - 기기를 해지하면 파일에서 지우는 동시에 해당 `device_id`의 활성 암호화 세션과 진행 중인 `/api/live`, `/api/ask` 스트림을 즉시 종료한다.

## 5. 종단 암호화(E2EE) 핸드셰이크

브라우저 내장 Web Crypto API(`crypto.subtle`)와 Rust 표준 크레이트(`p256`, `aes-gcm`, `hkdf`, `sha2`)만 사용한다. 짝짓기 코드와 기기 정보까지 중계 서버에 노출하지 않기 위해 **키 합의를 먼저 끝낸 뒤 암호화 채널 안에서 인증**한다.

1. **Phone → PC (`hello`, 평문에는 임시 키와 난수만)**:
   - 임시 ECDH P-256 공개키(`eph_phone`)와 32바이트 난수(`nonce_p`)만 보낸다.
2. **PC → Phone (`welcome`)**:
   - 임시 ECDH P-256 공개키(`eph_pc`), 32바이트 난수(`nonce_c`), 그리고 **PC 정적 개인키**로 `sid || eph_phone || eph_pc || nonce_p || nonce_c`를 서명한 값(`sig_pc`)을 보낸다.
   - 휴대폰은 QR에서 받은 `pc_pub`으로 `sig_pc`를 검증해 중계 서버의 중간자 공격(MITM)을 차단한다.
3. **대칭키 유도**:
   - 양쪽이 `shared = ECDH(eph_priv, peer_eph_pub)`와 `HKDF-SHA256(ikm=shared, salt=nonce_p||nonce_c, info="docent-e2ee-v1")`로 방향별 256비트 키(`key_p2c`, `key_c2p`)를 유도한다.
   - 이 시점 이후의 모든 프레임은 방향별 64비트 단조 증가 카운터(12바이트 nonce)로 `AES-256-GCM` 암복호화한다. 복호화 실패나 카운터 불일치 시 즉시 연결을 닫는다.
4. **Phone → PC (`auth`, 암호화 채널 안)**:
   - 암호화된 첫 프레임으로 기기 공개키(`dev_pub`), 기기 이름(`dev_name`), 짝짓기 코드(`pair_code`, 최초 1회만), 그리고 기기 개인키로 `sid || nonce_p || nonce_c || dev_pub`을 서명한 값(`sig_phone`)을 보낸다.
   - PC는 이미 등록된 `dev_pub`이거나 유효한 `pair_code`가 있으면 `auth_ok`를 돌려주고(최초 짝짓기 시 `relay-devices.json`에 저장 후 코드 즉시 폐기), 아니면 `4401`로 연결을 닫는다.

## 6. 기존 보안 구멍 수정 (함께 처리)

`crates/docent-server/src/http.rs`의 `local_request` 함수에서 프록시 헤더(`X-Forwarded-For`, `X-Forwarded-Host`, `X-Forwarded-Proto`, `Tailscale-*`)가 하나라도 존재하면 무조건 `false`를 반환하도록 수정한다. 이를 통해 기존 `docent-mobile`의 Tailscale Serve 경유 `Host: localhost` 위조 문제를 막는다.

## 7. 설정과 빌더에게 남기는 것

- 이번 구현 범위는 **코드, 테스트, Cloudflare 배포 설정(`wrangler.toml`, Pages 빌드 스크립트) 완성**까지이며, 실제 Cloudflare 계정 배포는 추후 진행한다(주인 결정, 2026-12-15).
- 중계 서버 주소(`relayUrl`)와 호스팅 PWA 주소(`relayAppUrl`)는 설정 파일과 환경변수로 주입할 수 있게 해 로컬 테스트(Wrangler dev / 로컬 중계 서버)와 추후 공식 배포 주소 연결을 모두 지원한다.
- 세부 와이어 포맷(JSON/바이너리 프레이밍 세부 필드명), 재연결 백오프 세부 수치, PC 설정 UI의 세부 레이아웃은 구현 단계에서 결정한다.

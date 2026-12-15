# 휴대폰 연결 1단계: Tailscale 위에서 QR과 짝짓기 코드로 잇기

Date: 2026-12-15
Status: 초안 3판. 주인 승인 전. 1판(Tailscale 자동화만) → 2판(같은 기능 도구 조사 뒤 짝짓기 추가) → 3판(세 모델 검토 반영).

## 왜

최종 목표는 누구나 App Store에서 받아 쓰는 공식 앱이다. 순서는 주인이 정했다. PWA를 먼저 배포하고, 사용자가 늘면 공식 앱으로 간다. 텔레그램은 주력이 아니다.

가장 큰 걸림돌은 "PC에서 쓰는 세션을 누구나 쉽게 휴대폰으로 불러올 수 있는가"다. 지금은 Tailscale을 양쪽에 깔고 터미널에서 `docent-mobile --enable`을 쳐야 하고, 그 뒤에는 tailnet 안의 어떤 기기든 세션을 읽을 수 있다.

주인 요청(2026-12-15): Ovis, Rex, Herdr, Orca, Collie 같은 웹과 모바일 연동 도구와 같은 방식으로, 어렵지 않게.

## 조사: 다른 도구는 어떻게 했나

| 도구 | 휴대폰 형태 | 길 | 짝짓기 | 해지 |
|---|---|---|---|---|
| [Collie](https://github.com/AltanS/collie/blob/main/docs/five-minute-install.md) | PWA | `tailscale serve` HTTPS | 설치 QR, 홈 화면 앱 안에서 8자 코드(10분) 입력 → 기기 토큰 | `collie devices revoke` |
| [Rex](https://www.superlogical.com/rex/docs/linux/remote-access.md) | 네이티브 iOS | 앱에 내장한 Tailscale 노드 또는 SSH | tailnet 주소를 담은 QR | Tailscale 신원 |
| [Herdr](https://herdr.dev/mobile/) | 네이티브 iOS, Android | SSH(밖에서는 Tailscale) | 휴대폰 앱에서 SSH 기계 추가 | SSH 키 |
| [Orca](https://orca.dev/docs/mobile) | 네이티브(베타) | Orca Relay, 같은 LAN, Tailscale 중 선택 | 일회용 코드(10분) → 기기별 토큰 | 기기별 해지 |
| [Ovis](https://github.com/ovis-sh/ovis/blob/main/docs/guide.md) | 네이티브와 웹 | 직접 연결 먼저, 안 되면 자체 relay(종단 암호화) | 계정 로그인, QR(10분), 6자리 코드 | 기기별 해지 |

공통 패턴:

1. 세션은 PC 서버가 갖고 휴대폰은 얇은 화면이다. 우리와 같다(ADR 0037).
2. 가장 단순한 길은 사설망(Tailscale, SSH) 직접 연결이다. 중계 서버를 필수로 요구하는 도구는 없다. 중계는 "집 밖 어디서나"가 필요할 때 계정과 함께 붙이는 선택지다(Orca, Ovis).
3. **짝짓기는 QR이나 10분짜리 일회용 코드 한 번, 그 뒤 기기별 토큰, PC에서 기기별 해지.** Herdr를 뺀 넷이 같은 모양이다.
4. 모두 공개 인터넷 노출(Funnel)을 금지한다.

우리 1단계(PWA, Tailscale Serve)와 가장 가까운 것은 **Collie**다. 같은 PWA, 같은 `tailscale serve`, 같은 Funnel 금지. Collie에서 가져올 것은 3번, 짝짓기와 기기 토큰이다. 1판에는 이것이 없었다.

iPhone 제약: 홈 화면 앱은 설치 뒤 Safari와 저장소가 따로다. Collie 문서는 Safari에서 한 짝짓기가 홈 화면 앱으로 넘어가지 않는다고 적는다. WebKit은 Safari 17.2부터 추가하는 순간의 쿠키를 복사할 수 있다고 밝혔지만([WebKit 17.2](https://webkit.org/blog/14787/webkit-features-in-safari-17-2/)) 그 뒤로는 갈린다. 그래서 iPhone은 홈 화면 앱 안에서 짝짓는 것을 기본 안내로 한다.

Rex처럼 Tailscale 노드를 앱 안에 넣으면 PC에 Tailscale 앱이 필요 없지만, Go 라이브러리를 Rust 빌드에 묶어야 해서 1단계에서는 하지 않는다.

## 설계 절차

1. 현재 코드 읽기: `docent mobile` CLI, 공유 스위치, PWA, 설치 스크립트, 이 컴퓨터 판정(`local_request`).
2. 연결 방식 넷 비교(중계, Cloudflare 터널, 같은 Wi-Fi, Tailscale) 뒤 주인 결정: 1단계 Tailscale, 2단계 중계.
3. 1판 작성, 다른 모델의 빌더 점검으로 사실 오류 4건 수정.
4. 같은 기능 도구 다섯 조사(위 표) 뒤 2판: 짝짓기 추가, 나머지는 덜어냄.
5. 다른 모델 셋(Gemini 4 Carbon, Claude Fable 5.2, GPT 6.3 Astra)의 검토와 반영(문서 끝 "검토 반영").

## 목표

- 설치 뒤 터미널 명령 없이 휴대폰 연결까지 끝낸다.
- 짝지은 기기만 세션과 문답을 본다. PC 화면에서 기기별로 끊으면 열려 있던 연결도 바로 닫힌다.
- macOS, Linux, Windows에서 같은 흐름이다.

## 하지 않는 것

- 중계 서버, 계정, 종단 암호화(2단계, Ovis와 Orca 방식).
- 네이티브 앱, App Store.
- Tailscale 대신 설치하기, Tailscale 노드 내장(Rex 방식).
- 푸시 알림, tailnet 안 휴대폰 목록 보여 주기, Tailscale 사용자 이름으로 제한하기(Collie의 `COLLIE_TRUSTED_USER`). 필요해지면 더한다.
- 컴퓨터끼리 잇기(ADR 0080)의 인증. 1단계는 그 길을 읽기 4개로 좁히기만 한다(정한 것 2절).

## 실패로 보는 것

- 결국 README의 명령을 복사해야 끝나는 흐름.
- Funnel을 켜거나 다른 서비스의 443을 덮어쓰는 것.
- 짝짓지 않은 기기나 끊은 기기가 어느 주소로든 세션이나 문답을 읽거나 질문하는 것.
- 휴대폰이 PC의 공유, 짝짓기, 다른 컴퓨터, 업데이트 설정을 바꾸는 것.

## 사용자 흐름

```mermaid
sequenceDiagram
  participant U as 사용자
  participant PC as PC 화면 (설정 > 연결 > 휴대폰)
  participant S as docent 서버
  participant P as iPhone
  U->>PC: 휴대폰 연결 켜기
  PC->>S: POST /api/mobile {on:true}
  S->>S: 휴대폰 전용 loopback 포트를 열고 tailscale serve --bg --https=443
  PC-->>U: QR(주소) + 8자 코드(10분)
  U->>P: 카메라로 QR → Safari → 홈 화면에 추가
  U->>P: 홈 화면 아이콘으로 열기 → 코드 입력
  P->>S: POST /api/pair {code, name}
  S-->>P: 기기 쿠키
  P->>S: 이후 모든 요청(쿠키)
```

PC 카드가 보여 주는 상태는 하나씩이다.

| 상태 | 안내 | 버튼 |
|---|---|---|
| `no_tailscale` | 이 컴퓨터에 Tailscale을 깔아 주세요 | 내려받기 페이지 열기 |
| `logged_out` | Tailscale에 로그인해 주세요 | 없음(로그인하면 저절로 다음) |
| `https_off` | Tailscale 관리 콘솔에서 HTTPS를 켜 주세요 | 관리 콘솔 DNS 페이지 열기 |
| `busy` | 다른 서비스가 HTTPS 443을 써서 건드리지 않았어요 | 없음 |
| `funnel` | 인터넷 공개(Funnel)가 켜져 있어 거절했어요 | 없음 |
| `off` | 준비됐어요 | 휴대폰 연결 켜기 |
| `on` | QR, 코드, 휴대폰 안내 세 줄, 짝지은 기기 목록 | 새 코드, 기기별 끊기, 연결 끄기 |

휴대폰 안내 세 줄: 휴대폰에 Tailscale 앱을 깔고 같은 계정으로 로그인, QR을 찍고 홈 화면에 추가, 홈 화면 아이콘으로 열어 코드 입력.

짝짓지 않은 기기가 Serve 주소를 열면 세션 화면 대신 짝짓기 화면이 나온다. 코드 칸은 늘 보인다(노트북, iPad, Android 브라우저도 짝지을 수 있게). iPhone이나 iPad의 Safari 탭(`navigator.standalone === false`)이면 그 위에 "홈 화면에 추가한 뒤 그 앱에서 코드를 넣으세요" 안내를 더한다.

## 정한 것

### 1. 휴대폰 전용 포트

Serve는 4747이 아니라 **휴대폰 전용 loopback 포트**(기본 4748, 설정 `mobilePort`)로 보낸다. `tailscale serve --bg --https=443 http://127.0.0.1:4748`.

이유: Tailscale Serve는 SNI로 처리기를 고르고 클라이언트의 `Host`를 그대로 넘긴다([serve.go](https://github.com/tailscale/tailscale/blob/main/ipn/ipnlocal/serve.go)). 4747로 보내면 tailnet 기기가 `Host: localhost`를 붙여 "이 컴퓨터의 화면"(`local_request`, `crates/docent-server/src/http.rs:194`)으로 통과하고, 짝짓기 코드와 `/api/peers`, `/api/update`까지 닿는다. 지금 `docent mobile --enable`에도 있는 구멍이다. 헤더로 가려내는 대신 포트를 나누면 판정이 필요 없다.

이 포트의 규칙:

- 어떤 요청도 "이 컴퓨터"가 아니다. `require_local` 경로는 모두 403.
- 정적 자산(`routes.rs`의 `static_reply` 경로: `/`, 매니페스트, 아이콘, `/sw.js`, `/offline.html`, 폰트, CSS, JS)은 쿠키 없이 준다. 홈 화면 추가와 짝짓기 화면에 필요하다. `/`는 `Cache-Control: no-store`.
- `POST /api/pair`만 쿠키 없이 받는 API다. 그 밖의 `/api/*`(`/api/health` 포함)는 기기 쿠키가 없거나 끊긴 기기면 401.
- `Tailscale-Funnel-Request` 헤더가 있으면 403(Funnel이 켜져도 닫힘).
- `Origin`이 있으면 그 호스트가 `Host`와 같아야 한다. 아니면 403. 같은 tailnet의 다른 `*.ts.net` 기기는 브라우저 기준 같은 사이트라 `Sec-Fetch-Site` 검사(ADR 0075)를 통과하기 때문이다.
- Host 검사(ADR 0075)는 그대로 먼저 돈다.
- 연결을 끄면 이 포트도 닫는다.

4747은 지금 그대로다. Serve로 붙였던 다른 컴퓨터 연결(`https://<기기>.ts.net` 주소, `peers.rs` 404행 부근)은 이 변화 뒤 401을 받는다. 그때 "4747 주소로 다시 붙이세요"를 보여 주고 CHANGELOG에 적는다.

### 2. Tailscale 주소 공유(100.x:4747)를 읽기 넷으로 좁힘

주인 결정(2026-12-15). 설정의 "다른 기기에서 열기" 스위치로 연 Tailscale IPv4 리스너(`share.rs`)는 다른 컴퓨터 연결이 쓰는 읽기 넷만 받는다: `GET /api/health`, `GET /api/sessions?local=1`, `GET /api/transcript`, 프로필 없는 `GET /api/live`(`peers.rs`가 부르는 경로). 나머지(화면, 문답, 질문, 설정 쓰기)는 403.

- 이유: 그대로 두면 짝짓지 않은 기기와 끊은 휴대폰이 이 주소로 세션을 읽고 질문할 수 있어 짝짓기가 무의미하다(세 모델 공통 지적).
- 결과: 사람이 브라우저로 `http://100.x:4747`을 여는 길은 사라진다. 휴대폰과 다른 기기의 사람은 휴대폰 연결(짝짓기)로 들어온다. 스위치 이름과 설명을 "다른 컴퓨터가 이 컴퓨터 세션을 읽게 하기"로 바꾸고 CHANGELOG에 깨지는 변화로 적는다.
- 컴퓨터끼리의 인증(peer 토큰)은 2단계로 미룬다. 1단계에서 이 길은 tailnet 안 기기가 세션 읽기를 할 수 있는 채로 남는다는 것을 스위치 설명에 적는다.

### 3. 짝짓기 코드와 기기 쿠키

- 코드: 8자, 헷갈리는 글자(0, O, 1, I) 뺀 영대문자와 숫자 32종, 운영체제의 암호학적 난수로 뽑는다(40비트). 10분, 한 번 쓰면 끝, 동시에 하나(새 코드를 만들면 옛 코드는 무효). 서버 메모리에만 둔다. 확인과 소비는 하나의 잠금 안에서 한다(동시에 두 기기가 넣으면 하나만 성공). 틀린 코드가 5번 오면 그 코드를 버린다. 사용자는 "새 코드"를 누른다.
- 쿠키: 32바이트 무작위 값. 이름 `__Host-docent_device`, `HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=34560000`(400일), `Domain` 없음. `__Host-` 접두사는 같은 tailnet의 다른 기기가 상위 도메인 쿠키를 심는 것을 막는다. 쿠키를 쓰는 이유는 스크립트가 값을 읽지 못하고(`HttpOnly`), 웹 화면의 `fetch` 스트림(`app/transport.mjs`의 `/api/live` 읽기)과 일반 요청에 저절로 붙기 때문이다.
- 저장: `~/.docent/devices.json`에 기기마다 `{id, name, createdAt, lastSeenAt, tokenSha256}`. 원래 값은 저장하지 않는다. 서버도 `createdAt`부터 400일이 지나면 거절한다. `lastSeenAt`은 분 단위로만 디스크에 쓴다. 모르는 필드는 보존한다(ADR 0088 계약).
- 끊기: 목록에서 지우면 그 쿠키는 다음 요청부터 401이고, **그 기기로 열려 있던 `/api/live`와 `/api/ask` 스트림을 바로 닫는다.** 스트림을 열 때 기기 id를 달아 두고, 끊을 때 그 id의 스트림만 닫는다. 같은 세션을 보는 다른 화면의 공유 감시기와 진행 중인 설명 작업은 그대로 둔다.

### 4. 서버 API

| 경로 | 받는 곳 | 하는 일 |
|---|---|---|
| `GET /api/mobile` | 4747, 이 컴퓨터만 | 상태, `on`이면 `url`, `qr`(SVG), 지금 코드와 남은 시간, 기기 목록 |
| `POST /api/mobile {on}` | 4747, 이 컴퓨터만 | 켜기: 전용 포트를 열고 지금 `--enable`과 같은 검사, 실행, 다시 읽어 확인, 코드 하나 발급. 끄기: 443 처리기가 우리 것일 때만 Serve를 끄고 전용 포트를 닫음 |
| `POST /api/mobile/code` | 4747, 이 컴퓨터만 | 새 코드 |
| `DELETE /api/mobile/devices/<id>` | 4747, 이 컴퓨터만 | 기기 끊기 |
| `POST /api/pair {code, name}` | 전용 포트 | 짝짓기 |

- "이 컴퓨터만"은 `peers::require_local`(403)이다.
- `POST /api/host`에도 `require_local`을 더한다(알려진 결함, `routes.rs` 411행 주석).
- 상태 판정, Serve 조작, 코드는 서버 한 곳에 있다. **`docent mobile` CLI는 실행 중인 서버의 loopback API를 부른다.** `docent mobile`은 `GET /api/mobile`, `docent mobile --enable`은 `POST /api/mobile {on:true}`를 부르고 주소와 코드를 출력한다(Collie의 `collie pair`, 에이전트와 터미널 사용자용). 서버가 이 API를 모르는 옛 버전이면 Serve를 건드리지 않고 "서버를 업데이트하세요"로 끝낸다. `crates/docent/tests/mobile_cli.rs`의 가짜 서버에 이 응답을 더한다. 가짜 `TAILSCALE_BIN` 시험은 서버 시험으로 옮긴다.
- Tailscale 실행 파일 찾기를 하나로: `TAILSCALE_BIN`, PATH, OS 기본 위치(macOS 앱 안, Windows `C:\Program Files\Tailscale\tailscale.exe`). `share.rs`도 같은 함수.
- `https_off`: `tailscale status --json`의 `CertDomains`가 비었거나 `CurrentTailnet.MagicDNSEnabled`가 거짓.
- QR은 Rust `qrcode` 크레이트로 SVG를 만든다. 담는 것은 주소뿐이다.

### 5. 화면

- PC: 설정 > 연결 탭에 "휴대폰 연결" 카드 하나. 기존 "휴대폰에 설치하기" 카드는 이 컴퓨터의 화면에서 숨긴다. 첫 실행 `#welcome`에는 카드를 복제하지 않고 그 탭을 여는 한 줄만 둔다.
- 휴대폰: 짝짓기 화면 하나. 짝지은 뒤는 지금 PWA 그대로.
- 401 처리: 전용 포트에서 API가 401을 주면 웹 화면은 실시간 재연결과 주기 조회를 멈추고 짝짓기 화면으로 돌아간다(`app/session-client.mjs`의 재시도, `app/transport.mjs`).
- 화면을 고치므로 `docs/design-check.md` 검사(휴대폰 폭과 키보드 높이 포함).

### 6. 설치 자동화

주인 결정(2026-12-15): 자동 실행을 유지한다.

- `install.sh`: 표준 출력이 단말이고 `/dev/tty`를 열 수 있으면 설치 끝에 `docent setup`을 `/dev/tty`에서 이어 실행한다. `DOCENT_SETUP=no`면 건너뛰고, `DOCENT_SETUP=yes`는 지금 그대로(`setup --yes`)다. `install.ps1`도 대화형 콘솔에서 같다.
- `docent setup` 대화형 끝에 "휴대폰에서도 쓸까요?". 예이면 상시 서비스를 확인하고(없으면 등록을 권함) 브라우저로 설정의 연결 탭을 연다. `--yes`는 묻지 않는다.
- `INSTALL-AGENT.md`: 설치 명령에 `DOCENT_SETUP=yes`를 붙인다(에이전트가 대화형 질문에서 멈추지 않게). 휴대폰을 원하면 에이전트는 `docent-mobile --enable`을 실행하고 출력된 코드를 사용자에게 전한다.

### 7. 배포

평소 릴리스 절차. `CHANGELOG.md`에 깨지는 변화 셋을 적는다.

1. 이미 `docent-mobile --enable`로 쓰던 휴대폰은 업데이트 뒤 한 번 짝지어야 한다.
2. 브라우저로 `http://100.x:4747`을 열던 길이 닫힌다. 휴대폰 연결을 쓴다.
3. `https://<기기>.ts.net` 주소로 붙인 다른 컴퓨터 연결은 4747 주소로 다시 붙인다.

README "모바일 PWA" 절, `INSTALL-AGENT.md`를 고친다. 새 ADR `docs/decisions/0118-*`로 결정을 남기고 ADR 0037의 3번과 ADR 0075 1절의 "모바일 PWA는 Serve를 거쳐 4747" 부분을 대체한다고 적는다.

## 2단계 이음매

짝짓기 코드, 기기 쿠키, 기기 목록, 끊기는 길(Tailscale, 중계)과 상관없는 모양이다. 2단계 중계도 같은 것을 쓴다. 1단계에서 추상화 계층이나 길 구분 필드는 만들지 않는다.

## 검증

- 서버 시험(가짜 `TAILSCALE_BIN`): 상태 일곱 가지, 켜기와 끄기, 남의 443 보존, Funnel 거절, 끄면 전용 포트 닫힘.
- 전용 포트: 정적 자산 쿠키 없이 200, `/api/*` 쿠키 없음 401, `Host: localhost`를 붙여도 `require_local` 경로 403, `Tailscale-Funnel-Request` 403, 다른 `Origin` 403.
- 짝짓기: 맞는 코드 성공, 만료, 재사용, 5번 틀림, 동시 두 제출 중 하나만 성공, 끊은 쿠키 401, 끊으면 열린 `/api/live`와 `/api/ask` 스트림이 닫힘, 400일 지난 기기 거절.
- 100.x 리스너: 읽기 넷 200, 그 밖 403. 다른 컴퓨터 연결 기존 시험 초록.
- 이 컴퓨터(4747 loopback): 쿠키 없이 지금 그대로.
- CLI 시험: 서버 API를 부르는 경로, 옛 서버 거절.
- `install.sh`: 단말 없음, `DOCENT_SETUP=yes`, `DOCENT_SETUP=no`, 단말 있음.
- 화면 검사: `docs/design-check.md`.
- 실기기: 주인 iPhone으로 켜기, QR, 홈 화면 추가, 코드, 세션 목록, 질문과 답 스트림, PC에서 끊기 뒤 화면이 짝짓기로 돌아감, 연결 끄기.

## 빌더에게 맡기는 것

- 모듈 위치, 다시 읽는 간격, QR 크기와 배치, 문구(ko, en, zh-CN).
- `mobilePort`가 이미 쓰일 때의 처리(다른 포트를 고르고 Serve 대상을 그 포트로).
- `https_off`에서 여는 관리 콘솔 주소와 `tailscale serve`가 HTTPS 꺼짐에서 내는 출력 처리(실제 CLI로 확인).
- Linux 운영자 권한 부족 때 안내(`sudo tailscale set --operator=$USER`를 알려 주되 실행하지 않음).
- 기기 이름 기본값(사용자 에이전트에서 iPhone, Android 정도).

## 검토 반영

세 모델 모두 실제 요청 모델로 응답했다(세션 기록의 `resolvedModelIsFallback: false`). 결론은 셋 다 "고치면 통과".

| 지적 | Carbon | Fable 5.2 | Astra 6.3 | 반영 |
|---|---|---|---|---|
| Serve가 Host를 그대로 넘겨 `Host: localhost`로 짝짓기와 이 컴퓨터 판정 우회 | 높음 | 높음 | 높음 | 휴대폰 전용 loopback 포트(Astra 안). 1절 |
| 100.x:4747 공유가 짝짓기와 끊기를 우회 | 중간 | 높음 | 높음 | 읽기 넷만 남김(주인 결정). 2절 |
| 쿠키 없이 열어야 할 정적 경로 미정, 설치가 막힘 | 높음 | 중간 | 중간 | 정적 자산 허용, `/api/*` 401. 1절 |
| 끊어도 열린 스트림이 계속 흐름 | | 중간 | 높음 | 기기 id로 스트림 닫기. 3절 |
| CLI가 서버 메모리의 코드를 모름 | 높음 | | 중간 | CLI가 서버 API 호출, 옛 서버 거절. 4절 |
| `EventSource` 주장 틀림(실제는 `fetch` 스트림) | 중간 | 낮음 | 중간 | 쿠키 근거 고침. 3절 |
| 401 뒤 화면이 재시도만 반복 | 중간 | | 중간 | 짝짓기 화면으로 복귀. 5절 |
| 같은 tailnet이 같은 사이트라 쿠키 주입, 출처 검사 통과 | 중간 | | 높음 | `__Host-` 쿠키, `Origin`과 `Host` 일치 검사. 1, 3절 |
| 브라우저 탭에서 짝짓기 막으면 노트북, iPad, Android가 잠김 | | 중간 | | 코드 칸 늘 보임, iOS 탭만 안내 |
| 코드 난수, 원자적 소비, 동시 제출 | | | 중간 | 3절, 검증에 동시 제출 |
| `lastSeenAt` 매 요청 디스크 쓰기 | 중간 | | | 분 단위 |
| Serve 주소로 붙인 다른 컴퓨터가 401 | | 낮음 | | 안내와 CHANGELOG |
| `#welcome` 카드 복제, `method` 필드 과설계 | 낮음 | 낮음 | | 둘 다 뺌 |
| 설치 끝 자동 setup이 에이전트를 멈춤, 빼자 | 낮음 | 낮음 | | 유지(주인 결정), `DOCENT_SETUP=no`와 안내서 `DOCENT_SETUP=yes` |

# 휴대폰 연결 1단계: 터미널 명령 없이 Tailscale로 잇기

Date: 2026-12-15
Status: 초안. 주인 승인 전.

## 왜

최종 목표는 누구나 App Store에서 받아 쓰는 공식 앱이다. 순서는 주인이 정했다. PWA를 먼저 다듬어 배포하고, 사용자가 늘면 공식 앱으로 간다. 텔레그램은 한계가 있어 주력으로 삼지 않는다.

가장 큰 걸림돌은 "PC나 앱에서 쓰는 세션을 누구나 쉽게 휴대폰으로 불러올 수 있는가"다. 지금은 개발자만 할 수 있다. 사용자가 PC와 휴대폰에 Tailscale을 깔고, 같은 계정으로 로그인하고, 터미널에서 `docent-mobile --enable`을 직접 쳐야 한다.

1단계는 우리 쪽 비용 0원으로 이 과정을 "설치하고, 화면의 안내를 따라 누르고, QR을 찍는다"까지 줄인다. 휴대폰 사용자가 Tailscale 앱을 한 번 깔고 로그인하는 불편은 감수한다(주인 결정 2026-12-15).

## 목표

- 설치 뒤 사용자가 터미널 명령을 직접 치지 않고도 휴대폰 연결까지 끝낸다.
- PC 화면이 지금 상태(Tailscale 없음, 로그인 안 함, HTTPS 꺼짐, 연결됨 등)와 다음에 누를 것을 한 가지씩 알려 준다.
- 연결이 끝나면 PC 화면에 QR이 뜨고, 휴대폰 카메라로 찍으면 도슨트가 열린다. 그다음 홈 화면 추가 안내가 이어진다.
- 휴대폰은 연결한 PC 한 대를 통해 그 PC에 붙은 다른 컴퓨터(ADR 0080)의 세션까지 본다. 새로 만들 것은 없다.
- macOS, Linux, Windows에서 같은 흐름이다.

## 하지 않는 것

- 중계 서버, Cloudflare, 우리가 운영하는 어떤 서버. 2단계 일이다.
- QR 짝짓기 인증, 종단 암호화. 2단계 중계 서버와 함께 만든다. 1단계의 신뢰 경계는 지금처럼 사용자의 tailnet이다.
- 네이티브 iOS 앱, App Store, TestFlight.
- Tailscale 자체를 대신 설치하기. macOS는 관리자 승인과 시스템 확장 허용이 필요해 자동화하지 않는다. 설치 페이지를 열어 줄 뿐이다.
- 휴대폰 화면 디자인 개편. 기존 PWA(ADR 0037) 그대로 쓰고, 처음 열었을 때의 홈 화면 추가 안내 하나만 더한다(4절).

## 실패로 보는 것

- 사용자가 결국 README를 열어 명령을 복사해야 끝나는 흐름.
- Funnel(인터넷 공개)을 켜거나, 다른 서비스가 쓰던 443 설정을 덮어쓰는 것. 지금 `docent mobile`이 거절하는 경우는 계속 거절한다.
- 휴대폰이나 tailnet 안의 다른 기기가 PC의 공유 설정을 켜고 끌 수 있게 되는 것.
- 연결 방식이 바뀌면(2단계) 휴대폰 화면을 다시 만들어야 하는 구조.

## 지금 상태

- `crates/docent/src/mobile.rs`: `docent mobile [--enable]`. 서버 건강 확인, `tailscale status --json`으로 로그인과 DNS 이름 확인, `tailscale serve status --json`으로 Funnel과 443 점유 확인, `--enable`일 때만 `tailscale serve --bg --https=443 http://127.0.0.1:<port>` 실행 뒤 다시 읽어 확인한다. Tailscale 실행 파일은 `TAILSCALE_BIN` 또는 PATH의 `tailscale`만 본다.
- `crates/docent-server/src/share.rs`: 설정의 "다른 기기에서 열기" 스위치. Tailscale IPv4에 HTTP로 추가로 듣는다. Serve와는 별개다. 실행 파일 후보로 macOS 앱 안 경로(`/Applications/Tailscale.app/Contents/MacOS/Tailscale`)까지 본다.
- `app/mobile.mjs`: 기기 구분 없이 늘 실행되어 서비스 워커를 등록하고, 설치 안내 글을 `#installHelp`에 넣는다. 그 글과 `#installApp` 버튼은 설정 > 연결 탭의 "휴대폰에 설치하기" 카드(`app/index.html` 1231행 부근) 안에만 있다. 휴대폰으로 처음 열면 세션 화면이 나오고 설치 안내는 보이지 않는다. PC 설정창에도 같은 카드가 보인다.
- `app/index.html`의 `#welcome` 대화상자: 첫 실행 단계 화면. 지금은 다른 컴퓨터 연결과 기기 이름 단계가 있다. `maybeWelcome()`은 이미 붙은 다른 컴퓨터가 있으면 띄우지 않는다.
- `crates/docent/tests/mobile_cli.rs`: CLI 시험의 가짜 `status.json`에는 `CertDomains`와 `CurrentTailnet`이 없다. 실제 Tailscale도 HTTPS가 꺼져 있으면 `CertDomains`를 생략한다.
- `crates/docent-app/src/policy.rs`: macOS 앱 창은 서버 출처와 `https://` 밖의 이동을 막는다. 웹 화면만으로는 로컬 앱(Tailscale.app)을 열 수 없다.
- `install.sh`: 설치 끝에 `다음에 할 명령: docent setup`을 출력하고 멈춘다. `DOCENT_SETUP=yes`일 때만 `docent setup --yes`를 돈다.
- `crates/docent-server/src/http.rs` `local_request`: 소켓이 loopback이고 Host와 Origin이 loopback 이름일 때만 "이 컴퓨터의 화면"이다. Serve를 거친 휴대폰 요청은 Host가 `*.ts.net`이라 여기서 걸러진다.
- `crates/docent-server/src/routes.rs`: `POST /api/host`(다른 기기에서 열기 켜고 끄기)에는 이 컴퓨터 확인이 없다. 코드 주석이 알려진 결함으로 적어 두었다.
- 이 컴퓨터의 `tailscale status --json`에서 확인한 필드: `BackendState`, `Self.DNSName`, `CertDomains`(HTTPS 인증서를 쓸 수 있으면 비어 있지 않음), `CurrentTailnet.MagicDNSEnabled`, 각 `Peer`의 `OS`(`iOS` 등)와 `Online`.

## 제약

- 서버 하나, 같은 HTTP 인터페이스(ADR 0037). 휴대폰도 같은 4747 서버를 Serve로 본다.
- 실행 중 CDN 금지, 자산은 패키지에 포함(ADR 0015, 0037).
- 관리자 권한(sudo)을 쓰지 않는다(ADR 0089).
- 화면 문구에 가운데 점과 엠 대시를 쓰지 않는다. 화면을 고치면 `docs/design-check.md`의 검사를 통과한다.
- PC가 꺼지면 휴대폰도 설명을 받지 못한다. 상시 서비스(ADR 0089의 LaunchAgent, systemd, Run 키)가 켜져 있어야 휴대폰이 늘 붙는다.

## 접근

검토한 방식과 고른 것:

| 방식 | 내용 | 대가 |
|---|---|---|
| A. 직접 운영하는 중계 서버 | PC와 휴대폰이 바깥 서버로 모이고 QR 짝짓기, 종단 암호화 | 서버 운영과 비용(Cloudflare Durable Objects 기준 하루 50명까지 0원, 1,000명이면 월 약 $85로 추정), 인증 설계 |
| B. Cloudflare 터널 자동 설치 | 사용자 PC마다 공개 주소 | PC가 인터넷에 노출, 인증 필수, 다른 회사 실행 파일 동봉, 무료 터널은 주소가 바뀜 |
| C. 같은 Wi-Fi 전용 | 사설 주소로 직접 접속 | 밖에서 안 됨, 사설 주소에 정식 HTTPS가 어려워 iPhone PWA 기능이 막힘 |
| D. Tailscale 자동화 | 지금 구조 그대로, 명령과 판단만 화면으로 옮김 | 사용자가 휴대폰에도 Tailscale을 깔고 로그인. 무료 플랜은 비상업용 조건 |

**고른 것: 1단계는 D, 2단계는 A.** 주인 결정(2026-12-15). D는 비용이 0원이고 지금 코드가 거의 다 있다. A는 공식 앱에 결국 필요하므로 사용자가 늘 때 만든다. B는 사용자 PC마다 보안을 지켜야 하고, C는 "누구나 어디서나"에 못 미친다.

## 정한 것

### 1. 사용자 흐름

PC 화면(설정 > 연결 탭의 새 카드 "휴대폰 연결", 그리고 첫 실행 `#welcome`의 새 단계)이 상태를 하나 보여 주고 버튼 하나를 준다.

```mermaid
stateDiagram-v2
  [*] --> no_tailscale
  no_tailscale --> logged_out: Tailscale 설치
  logged_out --> https_off: 로그인
  https_off --> off: 관리 콘솔에서 HTTPS 켜기
  off --> on: "휴대폰 연결 켜기"
  on --> off: "끄기"
  off --> busy: 443을 다른 서비스가 씀
  off --> funnel: Funnel이 켜져 있음
```

| 상태 | 화면 안내 | 버튼 |
|---|---|---|
| `no_tailscale` | 이 컴퓨터에 Tailscale이 없어요 | Tailscale 내려받기 페이지 열기 |
| `logged_out` | Tailscale 앱(또는 `tailscale up`)으로 로그인해 주세요 | 없음. 로그인하면 화면이 저절로 다음 단계로 간다 |
| `https_off` | tailnet에서 HTTPS 인증서를 켜야 해요 | Tailscale 관리 콘솔의 DNS 설정 열기 |
| `busy` | 다른 서비스가 HTTPS 443을 쓰고 있어 건드리지 않았어요 | 없음 |
| `funnel` | 인터넷 공개(Funnel)가 켜져 있어 거절했어요 | 없음 |
| `off` | 준비됐어요 | 휴대폰 연결 켜기 |
| `on` | QR, 주소, 휴대폰 2단계 안내, tailnet 안의 휴대폰 목록 | 끄기 |

`on` 화면의 휴대폰 안내:

1. 휴대폰에 Tailscale 앱을 깔고 이 컴퓨터와 같은 계정으로 로그인한다(App Store, Google Play 링크).
2. 이 QR을 카메라로 찍는다. 열린 페이지에서 홈 화면에 추가한다.

tailnet에 `OS`가 `iOS` 또는 `android`이고 `Online`인 기기가 있으면 "휴대폰이 tailnet에 들어왔어요: <이름>"을 보여 줘서 1번이 끝났는지 알 수 있게 한다. 화면은 상태가 `on`이 될 때까지 몇 초 간격으로 다시 읽는다. 사용자가 Tailscale 앱에서 로그인하고 돌아오면 저절로 다음 단계가 보인다.

### 2. 서버 API

- `GET /api/mobile`: 위 상태 하나와 그에 딸린 값. `on`이면 `url`(`https://<DNSName>/`), `qr`(SVG 문자열), `phones`(이름, OS, 온라인 여부). 모든 상태에 `method: "tailscale"`을 넣는다(2단계 이음매, 아래).
- `POST /api/mobile` `{ "on": true | false }`: 켜기는 지금 `--enable`과 같은 검사와 실행, 다시 읽어 확인. 끄기는 443 처리기가 우리 대상(`http://127.0.0.1:<port>`)일 때만 `tailscale serve --https=443 off`. 남의 것이면 건드리지 않고 `busy`.
- 둘 다 이 컴퓨터의 화면에서만 받는다(`peers::require_local`, 403). tailnet 이름과 휴대폰 목록도 휴대폰이나 다른 기기에 보여 줄 이유가 없다.
- 상태 판정과 Serve 조작은 한 곳에 둔다. `docent mobile` CLI는 그 함수를 부르는 얇은 껍데기가 된다. 지금 CLI의 거절 규칙과 문구 키(`cli.mobile.*`)를 옮기고, CLI도 같은 `https_off` 판정을 쓴다(내 판단: 판정을 둘로 나누지 않는다). `https_off`용 `cli.mobile.*` 문구 키를 세 언어팩에 더하고, `mobile_cli.rs`의 가짜 `status.json`에 `CertDomains`와 `CurrentTailnet.MagicDNSEnabled`를 넣는다. 그 밖의 CLI 시험 기대값은 바꾸지 않는다.
- Tailscale 실행 파일 찾기를 하나로 합친다. `TAILSCALE_BIN`이 있으면 그것, 없으면 PATH의 `tailscale`, 그다음 OS별 기본 위치(macOS 앱 안 경로, Windows `C:\Program Files\Tailscale\tailscale.exe`). `share.rs`도 같은 함수를 쓴다. 시험이 가짜 실행 파일을 넣을 수 있도록 서버에서도 `TAILSCALE_BIN`을 읽는다.
- `https_off` 판정은 `CertDomains`가 비었거나 `MagicDNSEnabled`가 거짓일 때다.

### 3. QR

서버가 SVG로 만든다. Rust `qrcode` 크레이트(MIT 또는 Apache-2.0)를 `docent-server`에 더하고 `THIRD_PARTY_NOTICES.md`에 적는다(내 판단: 웹 묶음에 JS 의존성을 더하지 않고, 실행 중 CDN 금지와 맞다). QR에는 `url`만 담는다. 비밀값이 없다.

### 4. 휴대폰 쪽

- 이 컴퓨터가 아닌 화면(Serve로 연 휴대폰)이 홈 화면 앱이 아닌 브라우저로 열렸으면, 세션 화면 위에 홈 화면 추가 안내를 한 번 보여 준다(내 판단: QR을 찍은 사람이 설정 탭까지 찾아가지 않아도 되게). 닫으면 그 기기에서는 다시 띄우지 않는다(localStorage). 안내 글은 iOS Safari 기준(공유 버튼, 홈 화면에 추가)과 Android 기준을 나눠 쓰고, 실기기에서 보이는 메뉴 이름에 맞춘다. 화면 검사는 `docs/design-check.md`의 휴대폰 폭과 키보드 높이 경우를 포함한다.
- 설정 > 연결 탭의 기존 "휴대폰에 설치하기" 카드는 이 컴퓨터의 화면에서는 숨긴다. 새 "휴대폰 연결" 카드가 그 자리를 맡는다. 휴대폰 화면에서는 그대로 둔다.
- 그 밖의 휴대폰 화면은 바꾸지 않는다.

### 5. 설치 자동화

- `install.sh`: 설치가 끝난 뒤 표준 출력이 단말이고(`[ -t 1 ]`) `/dev/tty`를 열 수 있으면 `docent setup`을 `/dev/tty`에서 대화형으로 바로 이어 실행한다. `curl | sh`는 표준 입력이 스크립트라서 `/dev/tty`를 써야 한다. 그 밖에는 지금처럼 다음 명령만 알려 준다. 에이전트도 단말을 가질 수 있어 단말 유무만으로는 가릴 수 없으므로, `DOCENT_SETUP=no`(설정 건너뜀)를 새로 받는다. `DOCENT_SETUP=yes`는 지금 동작 그대로다. `install.ps1`도 대화형 콘솔일 때 같은 일을 하고 같은 변수를 받는다.
- `INSTALL-AGENT.md`: 설치 명령에 `DOCENT_SETUP=yes`를 붙이도록 고쳐 에이전트가 대화형 설정에서 멈추지 않게 한다. 사용자가 휴대폰을 고르면 에이전트는 지금처럼 `docent-mobile --enable`을 쓴다(같은 판정 함수를 거친다). 상시 서비스 등록 금칙은 바꾸지 않는다(내 판단: 에이전트 설치 정책은 이번 범위 밖).
- `docent setup`의 대화형 순서 끝에 "휴대폰에서도 쓸까요?"를 더한다. 예이면 상시 서비스가 켜져 있는지 확인하고(꺼져 있으면 서비스 등록을 먼저 권한다), 브라우저로 설정의 휴대폰 연결 카드를 연다. 연결 자체는 브라우저 화면에서 한다. 터미널에 같은 흐름을 또 만들지 않는다. `--yes`는 이 질문에 아니오다(에이전트 설치는 휴대폰을 묻지 않는다).
- DMG 앱: 첫 실행에서 백그라운드 서버를 켠 뒤 열리는 `#welcome`에 휴대폰 연결 단계가 있으므로 앱 코드는 바꾸지 않는다. `#welcome`이 뜨지 않는 경우(이미 다른 컴퓨터가 붙어 있음)에도 설정 > 연결의 카드로 같은 일을 한다.

### 6. 기존 "다른 기기에서 열기" 스위치

남긴다. 컴퓨터끼리 잇는 HTTP 대기(ADR 0080)라 휴대폰 연결과 목적이 다르다. 두 카드의 설명 문구에서 차이를 분명히 한다. 휴대폰은 새 카드를 쓰라고 적는다.

### 7. 보안

- `POST /api/host`에 이 컴퓨터 확인(`require_local`)을 더한다(내 판단: 이번 작업으로 Serve를 켜는 사용자가 늘면 tailnet 안의 기기가 이 스위치를 건드릴 수 있는 경로가 넓어진다. 웹 화면은 이 컴퓨터에서만 이 스위치를 보여 주도록 맞춘다).
- 휴대폰 연결 카드에 "같은 Tailscale 계정에 들어온 기기는 세션을 볼 수 있어요"를 적는다. 1단계의 인증은 tailnet 그 자체다.
- Funnel 거절, 남의 443 보존은 그대로다.

### 8. 배포

평소 릴리스 절차 그대로다. `CHANGELOG.md`의 `Unreleased`, 버전 갱신, `v<버전>` 태그. README의 "모바일 PWA" 절과 `INSTALL-AGENT.md`를 새 흐름으로 고친다. 결정은 새 ADR(`docs/decisions/0118-*`)로 남기고 ADR 0037의 3번(모바일 HTTPS는 `--enable`을 명시해야 설정)을 이 ADR이 대체한다고 적는다. 화면에서 명시적으로 켜는 동작은 그대로 사용자의 선택이다.

## 2단계를 위한 이음매

- 휴대폰 화면은 자기 출처(origin)만 쓴다. Tailscale 이름을 코드에 박지 않는다. 지금도 그렇다.
- `GET /api/mobile`의 `method` 필드. 2단계에서 `"relay"`가 더해지면 같은 카드가 다른 안내와 QR을 보여 준다. 1단계에서는 값 하나뿐이고 추상화 계층은 만들지 않는다.

## 검증

- 서버 시험: 가짜 `TAILSCALE_BIN`으로 상태 일곱 가지와 켜기, 끄기, 남의 443 보존, Funnel 거절, 이 컴퓨터가 아닌 요청 403(`/api/mobile`, `/api/host`). `docent mobile` CLI 시험은 픽스처 보강 뒤 기존 기대값 그대로 초록, `https_off` 경우 하나를 더한다.
- `install.sh`: 단말 없음(지금 동작), `DOCENT_SETUP=yes`(지금 동작), `DOCENT_SETUP=no`(건너뜀), 단말 있음(setup이 이어 돎). 기존 설치 시험 워크플로를 깨지 않는다.
- 화면: `docs/design-check.md`의 검사(관리자 기기에서는 Jev 판정까지).
- 실기기: 주인 iPhone으로 처음부터 끝까지 한 번. 휴대폰 연결 켜기, QR 찍기, 홈 화면 추가, 세션 목록, 질문하고 답 스트림 받기, 끄기 뒤 접속 안 됨.

## 빌더에게 맡기는 것

- 상태 판정 함수를 둘 크레이트와 모듈 위치.
- 다시 읽는 간격, QR 크기와 카드 안 배치, 문구(위 의미를 지키는 한). ko, en, zh-CN 언어팩 모두.
- `https_off`일 때 여는 관리 콘솔 주소의 정확한 형태와 `tailscale serve`가 HTTPS 꺼짐에서 내는 출력 처리. 실제 CLI로 확인해 정한다.
- Linux에서 `tailscale serve`가 운영자 권한 부족으로 실패할 때 보여 줄 안내(`sudo tailscale set --operator=$USER` 한 줄을 알려 주되 우리가 실행하지는 않는다).

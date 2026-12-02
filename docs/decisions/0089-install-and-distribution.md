# 0089 — 다른 사람이 설치하는 길 (1.0)

Date: 2026-12-02
Status: Accepted (주인 결정 2026-12-02: 앱은 DMG 다운로드, 터미널은 설치 명령, npm 없음). [0088](0088-rust-rewrite.md)의 배포 부분을 자세히 정한다. [0007](0007-distribution.md), [0073](0073-macos-app-in-release.md), [0081](0081-macos-app-update.md)을 1.0 에서 대체한다.

## 문제

0.x 는 저장소를 받아 `npm install -g` 하는 사람(주인과 에이전트)만 썼다. 다른 사람이 쓰려면 Node 없이, 무엇을 어디에 까는지 알 수 있게 설치되어야 한다. 화면은 넷(macOS 앱, 웹앱, 모바일, 터미널)인데 모두 같은 4747 서버 하나를 쓴다.

## 결정

### 1. 설치할 것은 하나, 서버

모든 화면의 바탕은 `docent` 실행 파일이 띄우는 4747 서버다. 설치 경로가 둘(DMG, 설치 명령)이어도 끝 상태는 같다.

| 끝 상태 | macOS | Linux | Windows |
|---|---|---|---|
| 실행 파일 | 앱 안 `Contents/MacOS/docent`, 또는 `~/.local/bin/docent` | `~/.local/bin/docent` | `%LOCALAPPDATA%\Programs\docent\docent.exe` |
| 상시 서비스 | `~/Library/LaunchAgents/com.vibecoder.docent.plist` (KeepAlive true) | `~/.config/systemd/user/docent.service` (Restart=always) | 로그인할 때 `docent start` (사용자 `HKCU\...\Run` 키, 관리자 권한 없음) |
| 데이터 | `~/.docent` (0.x 와 같음) | 같음 | 같음 |

서비스 규칙:

- 서비스 등록과 해제는 `docent service install|uninstall|status` 하나가 맡는다. DMG 앱도 이 명령을 부른다.
- 관리자 권한(sudo)은 쓰지 않는다. 모두 사용자 폴더에 깐다.
- **다시 켜기**: 종료 이유와 상관없이 다시 켠다(launchd `KeepAlive` true, systemd `Restart=always`). 서비스 정의는 `DOCENT_SUPERVISED=1` 을 넣는다. 서버는 `DOCENT_SUPERVISED` 나 `INVOCATION_ID` 가 있을 때만 자신이 감독받는다고 본다.
- **환경**: 서비스 정의는 omp 의 절대 경로를 `OMP_BIN` 으로 적고, UTF-8 로케일을 정한다. PATH 는 0.x 앱이 보태던 폴더(`~/.local/bin`, `~/.bun/bin`, `/opt/homebrew/bin`, `/usr/local/bin`, `/opt/local/bin`)에 omp, omp 의 인터프리터, tailscale, herdr 가 있는 폴더를 더한다. 서버도 시작할 때 같은 방식으로 PATH 를 넓힌다.
- **등록을 거절하는 경우**: 실행 파일이 `/Volumes/` 아래, AppTranslocation 경로, 읽기 전용 볼륨에 있을 때(앱은 응용 프로그램 폴더로 옮기라고 안내한다). 다른 docent 나 어떤 프로세스든 설정한 포트에서 듣고 있을 때(포트는 `DOCENT_PORT` > 설정의 `port` > 4747 순이며, 그 프로세스를 감독하는 서비스 이름을 알려 준다). 주인의 맥미니와 맥북은 `ai.docent` 를 그대로 쓰므로 등록을 건너뛴다.
- **다시 등록**: 앱은 시작할 때마다 서비스가 가리키는 실행 파일이 지금 앱과 같은지 보고, 다르면 다시 등록한다.
- **제거**: 앱 메뉴 "도슨트 제거"가 `service uninstall` 을 먼저 돌린 뒤 앱을 휴지통에 버리라고 안내한다. 그래도 휴지통(`.Trash`) 안 실행 파일로 뜬 서버는 자기 에이전트를 내리고 끝낸다.
- **Linux**: 로그아웃 뒤에도 돌려면 lingering 이 켜져 있어야 한다. 꺼져 있으면 `loginctl enable-linger` 줄을 알려 주고, `service status` 는 "로그아웃하면 멈춤"이라고 말한다. systemd 가 없으면 서비스 없이 `docent start` 를 쓴다.
- **멈추기**: 감독받는 서버에 `docent stop` 을 하면 서비스를 멈춘다. 그렇지 않으면 감독자가 곧바로 다시 켜기 때문이다.

### 2. macOS 앱: DMG

- 자산 `Vibecoder-Docent-<ver>-macos-universal.dmg` 하나(Apple Silicon 과 Intel 을 함께 담음). 열면 앱과 응용 프로그램 폴더 바로가기가 보이고 끌어다 놓으면 끝이다. 최소 macOS 는 14.5 다(WKWebView 의 `light-dark()` 때문, `LSMinimumSystemVersion` 14.5).
- **첫 실행** (순서대로):
  1. 포트를 정한다. `DOCENT_PORT` > 설정의 `port` > 4747.
  2. 그 포트의 `/api/health` 를 본다. 앱 이름이 `vibecoder-docent` 이고 버전이 맞으면 그대로 붙는다. 붙기 전에 이 확인을 먼저 한다.
  3. 서버가 없으면 앱 위치를 확인한다. `/Volumes/`, AppTranslocation, 읽기 전용 볼륨이면 응용 프로그램 폴더로 옮기라고 안내하고 멈춘다.
  4. omp 를 찾는다(Finder 의 좁은 PATH 를 서비스 규칙과 같은 폴더로 보강해 찾음). 못 찾으면 설치 안내 화면을 띄우고 서버를 켜지 않는다.
  5. 포트에서 다른 프로세스가 듣고 있으면 그 사실과 감독자를 알려 주고 서비스를 등록하지 않는다.
  6. 위가 모두 통과하면 "백그라운드 서버 켜기"를 권한다. 켜면 `docent service install` 로 LaunchAgent 를 앱 안 실행 파일로 등록한다. 앱을 닫아도 서버와 봇은 계속 돈다([0088](0088-rust-rewrite.md) 7).
  7. 거절하면 앱은 서버를 켜는 방법을 보여 주는 화면으로 남고, 다시 권한다.
  8. 메뉴 "터미널 명령 설치"는 `~/.local/bin/docent` 를 앱 안 실행 파일로 잇는다(VS Code 의 `code` 명령과 같은 방식).
- **업데이트**: 서버 실행 파일이 어디에 있느냐에 따라 다르다.

  | 서버 실행 파일 | 시작 | 하는 일 |
  |---|---|---|
  | 앱 안(`.app`) | 앱 메뉴, 웹, 텔레그램, `docent update` | DMG 교체. 서비스를 멈췄다가 다시 켠다 |
  | `~/.local/bin`(Windows 는 설치 폴더)의 실제 파일 | 웹, 텔레그램, `docent update` | `self_replace` 뒤 감독자에게 종료하거나 `docent __respawn --wait-pid` 로 다시 띄운다 |
  | `~/.local/bin` 의 실제 파일 | 앱 메뉴 | 앱만 바꾼다 |

  `canInstall` 은 `current_exe()` 를 정규화해 판단한다. `.app` 안, cargo `target/` 폴더 안(시험용 환경변수가 있을 때만 예외), 쓸 수 없는 폴더에서는 `self_replace` 를 하지 않는다. 시작할 때 정규화한 실행 파일 경로를 잡아 둔다(Linux 의 `/proc/self/exe (deleted)` 대응).

  DMG 교체 순서:
  1. DMG 를 받고 sha256(GitHub 자산 `digest`)을 확인한다.
  2. `hdiutil attach -nobrowse -readonly -mountpoint <작업폴더>/mnt` 로 연다.
  3. 새 앱의 서명, 번들 ID, 버전을 확인한다.
  4. 교체 스크립트를 번들 밖으로 복사한다.
  5. `launchctl bootout` 으로 서비스를 내린다.
  6. 앱과 서버 프로세스가 끝나기를 기다린다.
  7. 지금 앱을 백업하고 `ditto` 로 새 앱을 놓는다.
  8. `codesign --verify --deep --strict` 로 확인하고 격리 속성을 지운다.
  9. `launchctl bootstrap` 으로 서비스를 올린다.
  10. `/api/health` 가 새 버전을 말할 때까지 기다린다.
  11. 업데이트 전에 앱이 열려 있었을 때만 앱을 다시 연다.

  어느 단계든 실패하면 백업을 되돌리고 옛 앱을 다시 `bootstrap` 한다. 마운트는 어떤 경우에도 `detach` 한다. `GET /api/update` 의 모양은 그대로이고 `app` 자산 이름만 `Vibecoder-Docent-<ver>-macos-universal.dmg` 로 바뀐다.
- **서명**: Apple Developer 계정이 없으면 0.x 처럼 임시 서명이다. 다른 사람은 처음 한 번 Gatekeeper 에 막힌다. macOS 15 부터는 우클릭 열기로 넘길 수 없고 "시스템 설정 > 개인정보 보호 및 보안 > 그래도 열기"를 눌러야 한다. 설치 안내에 그림으로 넣는다. 계정이 없을 때 따라오는 비용이 더 있다. 업데이트마다 키체인 접근 허용을 로그인 화면에서 한 번 더 묻고(코드 해시가 바뀌므로), 서비스가 읽는 폴더(`~/Documents` 등)의 권한 창이 다시 뜰 수 있고, 로그인 항목에 "확인되지 않은 개발자"로 보인다. 계정이 생기면 Developer ID 서명, 공증, DMG staple 을 더하고 이 항목을 대체한다.

### 3. 웹앱: 따로 설치하지 않는다

웹앱은 서버가 내보내는 화면이라 서버가 깔리면 따라온다.

- **이 컴퓨터**: `docent open` 이나 앱 메뉴가 `http://127.0.0.1:4747` 을 연다. Chrome 이나 Edge 에서 주소창의 "앱 설치"를 누르면 독립 창 앱(PWA)이 된다. 127.0.0.1 은 보안 문맥이라 설치와 PiP 가 된다. PiP 는 Chrome 계열에서만 된다.
- **휴대폰**: `docent mobile --enable` 이 Tailscale Serve 로 이 컴퓨터의 서버를 tailnet 안 HTTPS 주소에 연다. 휴대폰 브라우저로 그 주소를 열고 "홈 화면에 추가"를 누른다. Funnel(인터넷 공개)은 거절한다(0.x 와 같음).
- **다른 컴퓨터**: 그 컴퓨터에도 서버를 깔고 설정의 "다른 컴퓨터"로 잇는다([0080](0080-peers-in-settings.md)).

### 4. 터미널: 설치 명령

```sh
curl -fsSL https://github.com/singandmong/vibecoder-docent/releases/latest/download/install.sh | sh
```

Windows 는 `irm https://github.com/singandmong/vibecoder-docent/releases/latest/download/install.ps1 | iex`.

설치 명령이 하는 일:

1. OS 와 CPU 를 보고 `docent-<ver>-<target>.tar.gz`(Windows 는 `.zip`)를 받는다. 버전은 스크립트가 릴리스 때 자기 안에 적어 둔 값이다. 환경변수 `DOCENT_VERSION` 으로 다른 버전(예: `1.0.0-rc.1`)을, `DOCENT_RELEASE_BASE` 로 다른 내려받기 주소(시험용)를 고른다.
2. 같은 릴리스의 `SHA256SUMS` 로 확인한다. `sha256sum` 과 `shasum -a 256` 중 있는 것을 쓴다. 맞지 않으면 아무것도 깔지 않는다.
3. `~/.local/bin/docent` 에 둔다(`DOCENT_INSTALL_DIR` 로 바꿈). PATH 에 없으면 쉘 설정에 넣을 한 줄을 알려 주기만 하고 고치지는 않는다.
4. 대화형 설정을 열지 않는다. 다음에 할 명령으로 `docent setup` 을 보여 주고 끝낸다. `DOCENT_SETUP=yes`(또는 `sh -s -- --yes`)면 `docent setup --yes` 를 돌린다.

`docent setup` 은 omp 확인, 포트, 서비스 등록 여부, 선택 키(Jev, 텔레그램), 브라우저 열기를 차례로 묻는다. `--yes` 는 기본값으로 지나가되 서비스를 등록하지 않고 브라우저를 열지 않는다(에이전트 설치용, `INSTALL-AGENT.md`). 그 둘은 `--service`, `--open` 을 따로 줄 때만 한다.

터미널 화면은 `docent tui` 다. 서버가 없으면 켤지 묻는다.

### 5. 비밀값

- 환경변수가 먼저다. 주인의 맥미니와 맥북은 지금처럼 `jev-env` 와 `telegram-env` 로 1Password 에서 넣는다.
- 환경변수가 없을 때만 OS 비밀 저장소가 즉시 답하는 경우에 읽는다. macOS 키체인, Linux Secret Service(있을 때만), Windows 자격 증명 관리자. 임시 서명이라 macOS 는 업데이트마다 로그인 화면에서 한 번 다시 허용을 묻는다. 비대화형 SSH 세션에서는 키체인을 읽지 않는다.
- 읽기가 실패하면 "키 없음"으로 본다. 서버는 그 키 없이 시작하고, 다시 시도하지 않으며, 이유를 `/api/bot`, `docent doctor`, 로그에 적는다. Jev 키가 없어도 동작한다(0.38.3 의 턴 끝 카드).
- Jev 키와 텔레그램 토큰은 파일에 쓰지 않는다(0.x 와 같음). `docent secret set jev|telegram` 이 저장한다. 값은 숨김 입력이나 표준 입력으로만 받고 인자(argv)로는 받지 않으며, 화면에 다시 보여 주지 않는다.

### 6. 릴리스 자산

| 자산 | 쓰는 곳 |
|---|---|
| `Vibecoder-Docent-<ver>-macos-universal.dmg` | 사람이 받는 앱, 앱 업데이트 |
| `docent-<ver>-<target>.tar.gz` (5개 대상, Windows 는 `.zip`) | 설치 명령, `docent update` |
| `install.sh`, `install.ps1` | 설치 명령 |
| `SHA256SUMS` | 설치 명령의 확인 |

- Linux 두 대상은 musl 정적 빌드이고 TLS 는 rustls 다. 배포판에 상관없이 돈다.
- 릴리스는 초안(draft)으로 만들고, 모든 자산과 `SHA256SUMS` 를 올린 뒤에 공개한다.
- 후보는 `v1.0.0-rc.N` 태그를 GitHub 의 시험판(prerelease)으로 낸다. 바이너리는 `/api/health` 에 늘 `X.Y.Z`(`1.0.0`)를 보고한다.
- 1.0 뒤에 나오는 0.x 릴리스는 `latest=false` 로 내서 설치 명령의 `latest` 가 0.x 로 가지 않게 한다.
- 버전의 근원은 Cargo workspace 버전 하나다. CI 가 태그, `tauri.conf.json`, 개발용 `package.json` 과 같은지 확인한다.

서버와 앱의 업데이트 확인은 지금처럼 GitHub 자산의 `digest` 를 쓰고, 이름과 주소 앞부분(`releases/download/`)을 확인한다.

### 7. 지우기

`docent uninstall` 은 서비스를 내리고(`service uninstall`) 실행 파일과 `~/.local/bin/docent` 링크를 지운다. Windows 는 실행 중인 `docent.exe` 가 자기 자신을 지울 수 없으므로 이름을 바꿔 두고 종료 뒤 지운다. `~/.docent`(기록)는 남기고, `--purge` 일 때만 지운다. 앱은 메뉴 "도슨트 제거"로 서비스를 먼저 내린 뒤 응용 프로그램 폴더에서 버린다. 그냥 버렸더라도 휴지통 안 서버가 자기 에이전트를 내리므로, 이 명령을 한 번 불러도 된다.

## 하지 않는 것

- npm, Homebrew, winget 배포. 쓰는 사람이 생기면 Homebrew tap 부터 더한다.
- 서버를 앱 안에 숨기기. 앱을 닫으면 봇과 미리 설명이 멈추기 때문이다.
- Windows 와 Linux 의 데스크톱 앱. 그쪽은 브라우저 앱(PWA)과 터미널을 쓴다.
- 쓰임새 수집(telemetry).

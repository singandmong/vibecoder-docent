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
| 상시 서비스 | `~/Library/LaunchAgents/com.vibecoder.docent.plist` (KeepAlive) | `~/.config/systemd/user/docent.service` | 로그인할 때 `docent start` (작업 스케줄러) |
| 데이터 | `~/.docent` (0.x 와 같음) | 같음 | 같음 |

- 서비스 등록과 해제는 `docent service install|uninstall|status` 하나가 맡는다. DMG 앱도 이 명령을 부른다.
- 관리자 권한(sudo)은 쓰지 않는다. 모두 사용자 폴더에 깐다.

### 2. macOS 앱: DMG

- 자산 `Vibecoder-Docent-<ver>-macos-universal.dmg` 하나(Apple Silicon 과 Intel 을 함께 담음). 열면 앱과 응용 프로그램 폴더 바로가기가 보이고 끌어다 놓으면 끝이다.
- **첫 실행**:
  1. 4747 서버가 떠 있으면(`/api/health` 가 `vibecoder-docent`) 그대로 붙는다.
  2. 없으면 "백그라운드 서버 켜기"를 묻는다. 켜면 `docent service install` 로 LaunchAgent 를 앱 안 실행 파일로 등록한다. 앱을 닫아도 서버와 봇은 계속 돈다([0088](0088-rust-rewrite.md) 7).
  3. omp 를 찾지 못하면(Finder 의 좁은 PATH 를 보강해 찾음) 설치 안내 화면을 띄우고 서버를 켜지 않는다.
  4. 메뉴 "터미널 명령 설치"는 `~/.local/bin/docent` 를 앱 안 실행 파일로 잇는다(VS Code 의 `code` 명령과 같은 방식).
- **업데이트**: 앱 메뉴와 웹 화면의 업데이트는 같은 DMG 를 받아 sha256(GitHub 자산 `digest`)을 확인하고 `hdiutil attach -nobrowse -readonly` 로 열어 지금의 교체 스크립트(백업, ditto, codesign 확인, 격리 속성 제거, 다시 열기, 실패하면 되돌림)로 바꾼다. LaunchAgent 는 앱 안 실행 파일을 가리키므로 앱이 바뀌면 서버도 바뀐다.
- **서명**: Apple Developer 계정이 없으면 0.x 처럼 임시 서명이다. 다른 사람은 처음 한 번 Gatekeeper 에 막힌다. macOS 15 부터는 우클릭 열기로 넘길 수 없고 "시스템 설정 > 개인정보 보호 및 보안 > 그래도 열기"를 눌러야 한다. 설치 안내에 그림으로 넣는다. 계정이 생기면 Developer ID 서명, 공증, DMG staple 을 더하고 이 항목을 대체한다.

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

1. OS 와 CPU 를 보고 `docent-<ver>-<target>.tar.gz`(Windows 는 `.zip`)를 받는다.
2. 같은 릴리스의 `SHA256SUMS` 로 확인한다. 맞지 않으면 아무것도 깔지 않는다.
3. `~/.local/bin/docent` 에 둔다(`DOCENT_INSTALL_DIR` 로 바꿈). PATH 에 없으면 쉘 설정에 넣을 한 줄을 알려 주기만 하고 고치지는 않는다.
4. `docent setup` 을 연다. omp 확인, 포트, 서비스 등록 여부, 선택 키(Jev, 텔레그램), 브라우저 열기를 차례로 묻는다. `--yes` 면 기본값으로 지나간다(에이전트 설치용, `INSTALL-AGENT.md`).

터미널 화면은 `docent tui` 다. 서버가 없으면 켤지 묻는다.

### 5. 비밀값

- Jev 키와 텔레그램 토큰은 파일에 쓰지 않는다(0.x 와 같음). 1.0 은 환경변수가 없으면 OS 비밀 저장소(macOS 키체인, Linux Secret Service, Windows 자격 증명 관리자)에서 읽는다. `docent secret set jev|telegram` 이 저장하고, 값은 화면에 다시 보여 주지 않는다.
- 환경변수가 있으면 그것이 먼저다. 주인의 맥미니와 맥북은 지금처럼 `jev-env` 와 `telegram-env` 로 1Password 에서 넣는다.

### 6. 릴리스 자산

| 자산 | 쓰는 곳 |
|---|---|
| `Vibecoder-Docent-<ver>-macos-universal.dmg` | 사람이 받는 앱, 앱 업데이트 |
| `docent-<ver>-<target>.tar.gz` (5개 대상, Windows 는 `.zip`) | 설치 명령, `docent update` |
| `install.sh`, `install.ps1` | 설치 명령 |
| `SHA256SUMS` | 설치 명령의 확인 |

서버와 앱의 업데이트 확인은 지금처럼 GitHub 자산의 `digest` 를 쓰고, 이름과 주소 앞부분(`releases/download/`)을 확인한다.

### 7. 지우기

`docent uninstall` 은 서비스를 내리고 실행 파일과 `~/.local/bin/docent` 링크를 지운다. `~/.docent`(기록)는 남기고, `--purge` 일 때만 지운다. 앱은 응용 프로그램 폴더에서 버린 뒤 이 명령을 한 번 부르면 된다.

## 하지 않는 것

- npm, Homebrew, winget 배포. 쓰는 사람이 생기면 Homebrew tap 부터 더한다.
- 서버를 앱 안에 숨기기. 앱을 닫으면 봇과 미리 설명이 멈추기 때문이다.
- Windows 와 Linux 의 데스크톱 앱. 그쪽은 브라우저 앱(PWA)과 터미널을 쓴다.
- 쓰임새 수집(telemetry).

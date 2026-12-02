# Rust 전환 계획 (1.0)

결정은 [ADR 0088](decisions/0088-rust-rewrite.md). 이 문서는 무엇을 어디로 옮기고 어떤 순서로 하는지 적는다. 기준은 0.38.3(2026-12-02)이다.

## 1. 지금 크기

| 묶음 | 줄 | 내용 |
|---|---|---|
| 서버와 설명 | 약 4,000 | `server.mjs` 693, `ask` 316, `runner` 263, `store` 335, `learning` 265, `evidence` 171 외 |
| 세션과 봇 | 약 5,500 | `catalog` 344, `antigravity` 430, `peers` 257, `telegram-bot` 1,357, `telegram-format` 316, 전사 어댑터 6개 약 1,350 |
| 터미널 | 약 3,000 | `terminal-ui` 1,920, `terminal-input` 280 외 |
| 웹 화면 | 3,071 + 번들 | `index.html`(유지), `markdown.jsx`(유지) |
| 데스크톱 | 약 900 | Electron `main.cjs` 496, `updater.cjs` 195, `build-macos.mjs` |
| 시험 | 8,386 | 55개 파일 |

## 2. 작업공간 구조

```mermaid
flowchart TD
  core[docent-core<br/>순수 규칙] --> tr[docent-transcripts<br/>호스트 어댑터]
  core --> srv[docent-server<br/>axum, 설명, 저장, 라이브, peers, 봇, 업데이트]
  tr --> srv
  core --> tui[docent-tui<br/>ratatui]
  srv --> bin[docent 바이너리<br/>clap 하위 명령]
  tui --> bin
  bin -- 앱 안에 담겨 LaunchAgent 로 실행 --> app[docent-app<br/>Tauri 2, 4747 에 붙는 화면]
  web[app/ 웹 화면<br/>rust-embed 로 내장] --> srv
```

| crate | 옮겨 오는 것 | 주요 crate |
|---|---|---|
| `docent-core` | `session-view`, `session-place`, `conversations`, `dialogue`, `thread`, `depth`, `slots`, `trim`, `evidence` 키 규칙, `event-text`(질문 도구 읽기 포함), `telegram-format`, `session-recent` | `serde_json`(preserve_order), `sha2`, `fancy-regex`, `icu_collator`(한국어 정렬) |
| `docent-transcripts` | `scripts/transcript-*`, `transcript-source`, `session-file`, `antigravity` | `rusqlite`(읽기 전용, WAL), protobuf 는 직접 해석 |
| `docent-server` | `server`, `ask`, `jobs`, `runner`, `conversation`, `capacity`, `prefetch`, `store`, `learning`, `review`, `wiki`, `models`, `jev`, `catalog`, `live`, `peers`, `ssh-aliases`, `herdr-*`, `session-open`, `repo`, `update`, `telegram-api`, `telegram-bot` | `axum`, `tokio`, `tokio-util`(CancellationToken), `reqwest`(redirect 끔), `rust-embed`, `tempfile` |
| `docent-tui` | `terminal-*`, `session-client`, `transport` 의 Rust 판 | `ratatui`, `crossterm`, `unicode-width`, `unicode-segmentation`, `pulldown-cmark` |
| `docent` (bin) | `bin/docent.mjs`, `docent-tui`, `docent-mobile`, `server-process`, `doctor`, `install-omp` | `clap`, `nix`(setsid), Windows 는 `windows` crate |
| `docent-app` | `desktop/main.cjs`, `updater.cjs`, `build-macos.mjs` | `tauri` 2, single-instance, opener, dialog |

웹 화면(`app/index.html`, `assets/`, `mobile.*`, `sw.js`, `manifest`, `offline.html`, 브라우저용 JS 모듈 넷)은 지금 자리에 두고 서버가 내장한다. MIME(`.mjs` 는 `text/javascript`), `no-cache`, 글꼴 7일 캐시, `nosniff`, `__DOCENT_VERSION__` 치환을 그대로 지킨다.

## 3. 바이트까지 지킬 계약

1. **HTTP:** 라우트 표(서버 `server.mjs:366-514`), 오류 `{error}` 와 상태 번호, `/api/*` 의 `no-store`, Host 와 `sec-fetch-site` 가드, JSON 본문 64KiB 와 415, 로컬 전용 경로(`/api/update`, `/api/peers` 쓰기, discover).
2. **스트림:** SSE 첫 줄 `: jev=<bool>`, `data:` 줄, 15초 `: ping`, 열기 전 거절 순서(503, 모르는 id). NDJSON 줄 종류 `queued`, `stage`, `delta`, `reset`, `steer`, `answer`, `error`, `cancelled`. 끊겨도 작업은 이어지고 같은 `requestId` 로 다시 붙는다.
3. **전사와 근거:** 머리 줄, `## user|assistant|tool` 구획, 도구 줄(`→`, `⇒`, 질문 줄), `docent-source` 주석.
   - `key`, `hash` 는 `JSON.stringify` 결과의 sha256 이다. Rust 는 JS 와 같은 직렬화기(키 순서 유지, 비 ASCII 그대로, 숫자 표기)를 만든다.
   - `length` 와 자르기 상한(사용자 4000, 시스템 1500, 도구 인자 100, 제목 60)은 UTF-16 단위로 센다.
   - `requestSignature` 도 같은 직렬화기를 쓴다. 저장된 요청을 다시 보내도 같은 서명이 나와야 한다.
4. **저장 파일:** 모르는 필드를 잃지 않게 `serde_json::Value` 로 감싼다. 원자 교체(임시 파일, fsync, rename, Windows 재시도 20회). 프로세스 하나가 순서대로 쓴다.
5. **omp 호출:** `--mode rpc` 상시 대화와 `-p` 일회성 호출의 인자, 격리 yml, 줄 단위 JSON 프로토콜, 180초 제한, SIGTERM 뒤 2초 SIGKILL, `DOCENT_TELEGRAM_TOKEN` 은 자식에게 넘기지 않는다. `OMP_BIN` 이 `.mjs` 면 node 로 실행하는 규칙도 남긴다(시험용 가짜 omp 가 `.mjs` 다).
6. **질문 도구:** 아래 4장.
7. **텔레그램:** SDK 없이 JSON POST. `sendMessageDraft`, `stopped_message_generation`, `<blockquote expandable>` 을 쓴다. `telegram.json` 의 필드 이름과 배열 모양을 그대로 둔다.
8. **업데이트와 자산 이름:** 7장에서 새로 정한다.

## 4. 질문 도구 (빠뜨리지 않기)

0.38.3 까지 omp 의 `ask` 가 HTML 폼(`arguments.html`)으로 바뀐 것을 놓쳐 질문이 작업 내용 칸, 텔레그램, 전사 어디에도 나오지 않았다. 0.x 에서는 `scripts/event-text.mjs` 의 `askFormQuestions` 로 고쳤다(커밋 `262e8a5`). 1.0 에서는 다음을 규칙으로 둔다.

| 호스트 | 도구 | 모양 |
|---|---|---|
| omp, pi | `ask` | `questions[{question, options[{label, description}], multi, recommended}]`(옛) 또는 `html` 폼: `fieldset/legend`, `label` 안의 radio, checkbox, select, 입력 칸, `booldeck/card`, `checked`, `selected` 는 추천 |
| Claude Code | `AskUserQuestion` | `questions[{header, question, options, multiSelect}]` |
| Codex | `request_user_input`, `request_user_input_async` | 어댑터 참조 |
| Gemini CLI | `ask_user` | 어댑터 참조 |
| Antigravity | `ask_question` | 인자 JSON 의 `questions[{question, options(문자열 또는 {label}), is_multi_select}]` |

- 질문 읽기는 `docent-core` 의 함수 하나(`questions_of(host, tool, args)`)가 맡는다. 라이브 카드, 전사 질문 줄, 텔레그램이 모두 이것을 쓴다.
- 모양을 못 읽으면 폼 글이나 인자 글 전체를 선택지 없는 질문 하나로 만든다. 질문 도구 이름인데 결과가 비면 서버 로그에 한 번 경고한다.
- 골든 자료: 각 호스트의 실제 세션에서 뽑은 질문 호출(개인 내용은 바꿔서)과 기대 카드. 호스트가 새 버전을 내면 표본을 하나 더한다.
- 0.x 의 `tests/transcript-omp.test.mjs` 의 HTML 폼 시험을 골든 자료로 옮긴다.

## 5. 시험을 옮기는 방법

1. **바깥에서 띄우는 시험은 그대로 쓴다.** `tests/omp-fixture.mjs` 가 `DOCENT_SERVER_BIN` 이 있으면 `node app/server.mjs` 대신 그 실행 파일을 띄우게 한다. 해당 시험: `ask`, `models`, `server-guards`, `peers-settings`, `telegram-server`, `session-prefs`(HTTP 부분), `doctor`, `server-process`, `update`(HTTP 부분). 이 시험들이 1.0 의 합격선이다.
2. **순수 로직 시험은 골든 벡터로 바꾼다.** `tests/golden/<영역>/*.json` 에 입력과 기대 출력을 두고, JS(`node --test`)와 Rust(`cargo test`)가 같은 파일을 읽는다. 브라우저 JS 모듈과 Rust 구현의 어긋남도 여기서 잡힌다. 대상: 전사 6종과 근거 키, `session-view`, `session-place`, `conversations`, `slots`, `evidence`, `telegram-format`, `live` 의 재생과 차례 끝, 질문 도구.
3. **다시 써야 하는 시험:** `terminal.test`(바이트 프레임 계약, `vt100` 가상 화면이나 ratatui `TestBackend` 로), `mac-updater`(Tauri 판으로), `telegram-bot`(가짜 Telegram 서버를 띄우는 바깥 시험으로).
4. **화면 검사:** `npm run check:design` 은 서버 경로만 바꿔 그대로 쓴다. 웹 화면이 그대로이므로 19개 규칙이 그대로 통과해야 한다.

## 6. 화면별 위험

- **PiP:** macOS WKWebView 에는 Document Picture-in-Picture 가 없다. Tauri 앱에서는 항상 위에 뜨는 작은 창 하나가 `/?pip=1` 을 열고, 상태는 서버 SSE 로 따로 받는다. 웹 브라우저(Chrome)의 PiP 는 지금대로 둔다.
- **WKWebView:** `light-dark()` 는 Safari 17.5 이상이 필요하다. 앱이 지원할 macOS 최소 버전을 정한다. Electron 의 localStorage(글자 크기, 테마, 마지막 세션)는 한 번 초기화된다. 첫 실행 안내로 알린다.
- **터미널:** 폭 계산을 한 함수로 합치고 한글, 이모지, 결합 문자의 골든 폭 시험을 먼저 만든다. 마우스는 crossterm 의 `EnableMouseCapture` 대신 지금과 같은 `?1000 ?1002 ?1006` 을 직접 보낸다(Herdr 와의 동작 유지). 동기화 출력 `?2026`, 실제 커서 위치(한글 IME), OSC 52 와 `pbcopy`, ESC 80ms 규칙을 지킨다. 한글 옆 강조는 `pulldown-cmark` 도 같은 flanking 규칙을 따르므로 U+FEFF 보정을 옮긴다.
- **Windows:** 서버 시작(WMI 우회), 열림 상태 없음(lsof 없음), 경로 대소문자. CI 의 Windows 잡을 유지한다. macOS 앱만 Tauri 로 만들고 Windows 앱은 만들지 않는다.
- **launchd:** 업데이트 뒤 재시작이 키체인 잠김으로 Jev 키를 잃은 일(0.38.3)이 있다. 1.0 의 재시작도 같은 감독자 방식을 쓰므로 운영 문서(`~/SERVICES/docent/README.md`)의 키 위치 규칙을 그대로 따른다.

## 7. 배포, 설치, 업데이트

설치 설계는 [ADR 0089](decisions/0089-install-and-distribution.md). 요약:

| 화면 | 받는 법 | 끝 상태 |
|---|---|---|
| macOS 앱 | `Vibecoder-Docent-<ver>-macos-universal.dmg` 를 응용 프로그램 폴더로 끌기 | 앱이 4747 서버에 붙고, 없으면 앱 안 `docent` 로 LaunchAgent 를 등록 |
| 터미널 | `curl -fsSL …/install.sh \| sh` (Windows 는 `install.ps1`) | `~/.local/bin/docent`, `docent setup` 이 서비스와 선택 키를 설정, 화면은 `docent tui` |
| 웹앱 | 따로 받지 않음. 서버가 내보냄 | `docent open`, Chrome 의 "앱 설치"로 독립 창, 휴대폰은 `docent mobile --enable` 뒤 홈 화면에 추가 |

- **대상:** `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`. 앱은 universal 하나.
- **서버 업데이트:** 실행 파일을 받아 sha256 을 확인하고 제자리 교체(`self_replace`)한 뒤, launchd 나 systemd 아래면 종료해서 감독자에게 맡기고, 아니면 `docent start` 로 다시 띄운다. `GET/POST /api/update` 의 응답 모양은 유지한다. 앱 안 실행 파일로 도는 서버는 앱 업데이트로 함께 바뀐다.
- **macOS 앱 업데이트:** DMG 를 받아 `hdiutil attach` 로 열고 지금의 교체 스크립트(백업, ditto, codesign 확인, 격리 속성 제거, 다시 열기, 실패하면 되돌림)를 쓴다. `tauri-plugin-updater` 는 서명 키와 매니페스트가 새로 필요해서 쓰지 않는다.
- **npm 은 끝낸다.** 밖에 배포한 적이 없으므로 다리 릴리스는 없다.
- **운영 서버 옮기기:** 맥미니와 맥북에 설치 명령으로 `~/.local/bin/docent` 를 깔고 `~/SERVICES/docent/run.sh` 의 `docent` 가 그것을 가리키게 한다. `jev-env`, `telegram-env`, launchd 작업 이름(`ai.docent`)은 그대로다. 맥북 앱은 DMG 로 바꾼다.

## 8. 순서

big bang 이므로 1.0 은 한 번에 나오지만, 브랜치 `rust` 안에서는 아래 순서로 쌓고 단계마다 시험이 초록이어야 다음으로 간다.

| 단계 | 어디서 | 끝났다고 보는 기준 |
|---|---|---|
| P0 계약 고정 | main(0.x) | 골든 자료 생성 스크립트와 `tests/golden/`, `omp-fixture` 의 `DOCENT_SERVER_BIN`, 질문 도구 표본 전부, JS 가 골든을 통과 |
| P1 core 와 전사 | `rust` | 골든 전사와 근거 키가 바이트까지 같음, 질문 도구 골든 통과 |
| P2 서버 | `rust` | 바깥 HTTP 시험 전부 통과(설명, 중단, 바로잡기, 대기, 라이브, peers, 가드), 0.x 의 `~/.docent` 복사본으로 실행해 기록과 근거 링크가 열림. 세션 맡기와 사건 흐름 이음매(10장) |
| P3 봇, 업데이트, CLI | `rust` | `telegram-server`, `doctor`, `server-process`, `update` 시험, 가짜 Telegram 으로 메뉴와 카드, `service`, `setup`, `secret`, `uninstall` |
| P4 터미널 | `rust` | 다시 쓴 터미널 시험, 한글 IME 커서, Herdr 상태 보고 |
| P5 macOS 앱 | `rust` | 4747 서버 붙기와 LaunchAgent 등록, 메뉴, DMG 업데이트, PiP 창, 화면 검사 19개, macOS 14 에서 실행 |
| P6 배포 | `rust` → main | CI(맥, 리눅스, 윈도) 초록, 빈 사용자 계정에서 DMG 와 설치 명령으로 처음부터 깔아 보기, 맥미니와 맥북을 1.0 으로 옮겨 하루 운영, 1.0.0 태그 |

0.x 에 고침이 들어오면 같은 날 골든 자료를 더하고 `rust` 브랜치에 같은 고침을 넣는다.

## 9. 정해진 것 (2026-12-02)

1. macOS 앱은 4747 서버를 쓴다. 앱을 닫아도 서버는 돈다.
2. macOS 14 이상.
3. 터미널 화면의 Markdown 모양은 달라져도 된다.
4. npm 배포는 1.0 에서 끝낸다.
5. 남은 결정: Apple Developer 계정(공증). 없으면 다른 사람은 첫 실행 때 "그래도 열기"를 눌러야 한다(ADR 0089 의 2).

## 10. 2.0 을 위한 이음매

2.0 은 세션마다 도슨트를 고용하는 봇이다([ADR 0090](decisions/0090-hire-a-docent-per-session.md)). 1.0 은 기능을 더하지 않고 다음만 해 둔다.

- `docent-server` 안에 세션 맡기 객체 하나(`(profileId, sessionId)` 마다 지켜보기, 미리 설명, 따라가는 채널). 0.x 의 `prefetch` 허브와 텔레그램 `following` 을 여기로 모은다.
- 라이브 카드, 설명 답, 학습 분류를 같은 내부 사건 흐름으로 내보내고 웹 SSE, 텔레그램, 터미널은 구독자로 둔다.
- 설명은 `Explainer` 경계 뒤에 둔다(지금은 omp RPC).
- 텔레그램은 채널 어댑터로 얇게, 판단 규칙은 `docent-core` 에.
- 저장 파일의 모르는 필드는 보존한다.

# Rust 전환 계획 (1.0)

결정은 [ADR 0088](decisions/0088-rust-rewrite.md). 이 문서는 무엇을 어디로 옮기고 어떤 순서로 하는지 적는다. 기준은 0.38.4(2026-12-02)이다. 설치 경로와 자산 이름은 [ADR 0089](decisions/0089-install-and-distribution.md)가 정한다.

## 1. 지금 크기

| 묶음 | 줄 | 내용 |
|---|---|---|
| 서버와 설명 | 약 4,000 | `server.mjs` 693(라우트 블록 `app/server.mjs:356-503`), `ask` 316, `runner` 263, `store` 335, `learning` 265, `evidence` 171 외 |
| 세션과 봇 | 약 5,500 | `catalog` 344, `antigravity` 430, `peers` 257, `telegram-bot` 1,357, `telegram-format` 316, 전사 어댑터 6개 약 1,350 |
| 터미널 | 약 3,000 | `terminal-ui` 1,920, `terminal-input` 280 외 |
| 웹 화면 | 3,071 + 번들 | `index.html`(유지), `markdown.jsx`(유지) |
| 데스크톱 | 약 900 | Electron `main.cjs` 496, `updater.cjs` 195, `build-macos.mjs` |
| 시험 | 8,426 | 53개 파일 + 도우미 2개 |

## 2. 작업공간 구조

```mermaid
flowchart TD
  core[docent-core<br/>순수 규칙, js 의미론] --> tr[docent-transcripts<br/>호스트 어댑터]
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
| `docent-core` | `session-view`, `session-place`, `session-model`, `conversations`, `dialogue`, `thread`, `depth`, `slots`, `trim`, `errors`, `evidence` 키 규칙, `event-text`(질문 도구 읽기 포함), `telegram-format`, `session-recent`, `js` 모듈(3장 1번) | `serde_json`(preserve_order), `sha2`, `fancy-regex`, `icu_collator`(한국어 정렬), 한국어 현지 시각 서식(`Intl.DateTimeFormat("ko-KR")` 대응) |
| `docent-transcripts` | `scripts/transcript-*`, `transcript-source`, `transcript-jsonl`, `session-file`, `antigravity` | `rusqlite`(`bundled`, 읽기 전용, WAL, `busy_timeout`), protobuf 는 직접 해석 |
| `docent-server` | `server`, `ask`, `jobs`, `runner`, `conversation`, `capacity`, `prefetch`, `store`, `learning`, `review`, `wiki`, `models`, `jev`, `catalog`, `live`, `peers`, `ssh-aliases`, `omp-bin`, `session-open`, `repo`, `update`, `telegram-api`, `telegram-bot`, `docent mobile` 의 서버 쪽 | `axum`, `tokio`, `tokio-util`(CancellationToken), `reqwest`(rustls), `rust-embed`, `tempfile`, `keyring`(비밀값 저장소: macOS 키체인, Linux Secret Service, Windows 자격 증명 관리자) |
| `docent-tui` | `terminal-*`, `session-client`, `transport` 의 Rust 판 | `ratatui`, `crossterm`(원시 모드와 크기만), `unicode-width`, `unicode-segmentation`, `comrak` |
| `docent` (bin) | `bin/docent.mjs`, `docent-tui`, `docent-mobile`, `server-process`, `doctor`, `install-omp`, `herdr-launch`, `service`, `setup`, `secret`, `uninstall` | `clap`, `nix`(setsid), Windows 는 `windows` crate |
| `docent-app` | `desktop/main.cjs`, `updater.cjs`, `build-macos.mjs` | `tauri` 2, single-instance, opener, dialog |

**내장 파일.** 웹 허용 목록은 `app/server.mjs` 의 `STATIC_ASSETS` 15개와 `/favicon.svg` 로 정확히 맞춘다. `assets/terminal-cjk.js` 와 소스 파일은 내장하지 않는다. 그 밖에 `prompt/docent.md`(시작할 때 임시 폴더에 쓴다), `adapters/omp/frontmatter.md`, `adapters/omp/docent-command.ts` 를 내장한다.

웹 화면(`app/index.html`, `assets/`, `mobile.*`, `sw.js`, `manifest`, `offline.html`, 브라우저용 JS 모듈 넷)은 지금 자리에 두고 서버가 내장한다. MIME(`.mjs` 는 `text/javascript`), `no-cache`, 글꼴 7일 캐시, `nosniff`, `__DOCENT_VERSION__` 치환을 그대로 지킨다.

**하위 명령.**

| 명령 | 뜻 |
|---|---|
| `serve` (숨김) | 서버를 앞에서 실행. 시험 도우미 `DOCENT_BIN` 이 쓴다 |
| `start`, `stop`, `open` | 서버 켜기, 끄기(감독받는 서버면 서비스를 멈춘다), 브라우저 열기 |
| `tui` | 0.x 와 같다. 떠 있는 서버에만 붙는다. 서버를 켜는 방법을 알려 줄 수는 있지만 직접 켜지 않는다 |
| `mobile`, `herdr`, `telegram pair` | 휴대폰 접속, Herdr 연동, 텔레그램 짝짓기 |
| `doctor`, `update`, `install-omp` | 점검, 업데이트, omp 확장 설치 |
| `service install\|uninstall\|status` | LaunchAgent, systemd 사용자 유닛, Windows 로그인 시작 |
| `setup`, `secret set`, `uninstall` | 첫 설정, 비밀값 저장, 제거 |
| `__respawn` (숨김) | 업데이트 뒤 되살리기(`--wait-pid`) |

`docent-tui` 와 `docent-mobile` 은 별칭으로 남긴다(링크, argv0 로 분기). Herdr 가 `docent-tui` 를 이어 열기 명령으로 저장하기 때문이다.

## 3. 바이트까지 지킬 계약

1. **JS 의미론 (`docent-core::js` 한 모듈).** 전사 글을 만지는 모든 코드가 이 모듈만 쓴다. 어댑터가 `str::trim`, `serde_json::to_string`, 정규식 `\s` 를 직접 부르지 않는다. 규칙은 다음과 같다.
   - 객체 키 순서: 정수 꼴 키가 먼저(오름차순), 나머지는 넣은 순서.
   - 숫자: f64 는 ECMAScript `Number::toString` 으로 찍는다.
   - 문자열 이스케이프와 짝 없는 서로게이트는 `JSON.stringify` 와 같게 한다.
   - 깊이 제한은 없다.
   - 자르기와 길이는 UTF-16 단위다. 서로게이트 쌍 가운데를 자르면 U+FFFD 가 된다.
   - `String()` 변환(`undefined` 포함), JS 의 정규식과 공백 부류를 따른다.
   - `localeCompare` 는 ICU root 정렬(`icu_collator`)이고, 일반 비교(`<`, `sort()` 기본)는 UTF-16 코드 단위 순이다.
2. **HTTP:** 라우트 표(`app/server.mjs:356-503`), 오류 `{error}` 와 상태 번호, `/api/*` 의 `no-store`, Host 와 `sec-fetch-site` 가드.
   - 본문 64KiB 초과는 413, 타입이 다르면 415, 깨진 JSON 이나 객체가 아니면 400, ENOENT 는 404, URIError 는 400.
   - 로컬 전용은 `POST /api/update`, `POST /api/peers`, `GET /api/peers/discover` 셋뿐이다. `GET /api/update` 와 `GET /api/peers` 는 열려 있다. `localRequest` 는 루프백 소켓과 루프백 Host, 있으면 루프백 Origin 이다.
   - `/api/health.version` 은 늘 `X.Y.Z` 다.
   - 상태 파일 모드는 0600.
3. **스트림:** SSE 한 프레임은 정확히 `data: <json>\n\n`, 첫 줄 `: jev=<bool>`, 15초 `: ping`, 열기 전 거절 순서(503, 400, 404). 한도는 세션당 16, 전체 128. NDJSON 줄 종류 `queued`, `stage`, `delta`, `reset`, `steer`, `answer`, `error`, `cancelled`. 끊겨도 작업은 이어지고 같은 `requestId` 로 다시 붙는다.
4. **전사와 근거:** 머리 줄, `## user|assistant|tool|system|system (<customType>)` 구획, 도구 줄(`→`, `⇒`, 질문 줄), `docent-source` 주석. 메타 JSON 안의 `<` `>` 는 `\u003c` `\u003e` 로 이스케이프한다.
   - `hash` 는 본문 UTF-8 의 sha256, `version` 은 `sha256(JSON.stringify(original))`, `key` 는 `sha256(JSON.stringify([identity, version, occurrence]))`, `refId` 는 `s_` + `sha256(JSON.stringify([sessionId, key, hash]))` 의 앞 16진 40자다.
   - `requestSignature` 도 1번의 직렬화기를 쓴다. 저장된 요청을 다시 보내도 같은 서명이 나와야 한다.
   - 자르기 상한은 골든이 정한다. 예: 사용자 4000, 시스템 1500, 도구 인자 100, 제목 60, Antigravity 제목 80 과 도구 결과 300, 첫 줄 140, 질문 1500, 선택지 400, 사건 머리 600, Claude 하위 에이전트 300, 400, 8000, 3000, 4000, `FOCUS_MAX` 7800, trim `MAX_CHARS` 120000.
5. **저장 파일:** 모르는 필드를 잃지 않게 `serde_json::Value` 로 감싼다(디스크 파일만. API 입력은 엄격하게 둔다. 예: PATCH profiles 는 모르는 필드를 거절). 원자 교체(임시 파일, fsync, rename, Windows 재시도 20회). 프로세스 하나가 순서대로 쓴다.
   - 대상: `learning.json`, `config.json`, `telegram.json`, `questions.jsonl`(읽기 전용, 깨진 줄은 건너뜀), `legacyKeywords`, `favorites`, `sessionPrefs`, `server.log`.
   - 읽을 때 바로잡기: 옛 프로필의 `autoExplain ??= true`(새 프로필은 false), `compactAnswerCopies`.
   - 출력 모양: `learning.json` 은 한 줄 compact + LF, `config.json` 은 2칸 들여쓰기.
   - `learning.json` 이 깨졌으면 시끄럽게 실패하고 깨진 동안 덮어쓰지 않는다. `config.json` 과 `telegram.json` 은 기본값으로 물러난다.
6. **서버 실행 환경:**
   - 환경변수: `DOCENT_HOME`(`HOME` 이 모든 OS 에서 홈을 덮어쓴다. Windows 포함), `DOCENT_PORT`, `DOCENT_HOST`, `DOCENT_PEERS`, `DOCENT_ON_LISTEN`, `OMP_BIN`, `DOCENT_TELEGRAM_TOKEN`, `DOCENT_TELEGRAM_API`, `DOCENT_UPDATE_API`, `TYPESAFE_API_KEY`, `TYPESAFE_API_URL`, `TYPESAFE_API_MODEL`, `TAILSCALE_BIN`, `DOCENT_MOUSE`, `DOCENT_HARDWARE_CURSOR`, `DOCENT_SYMBOLS`.
   - 귀 기울이기: 루프백은 늘 열고, Tailscale 주소는 실행 중에 켜고 끌 수 있다. 주소가 늦게 생기면 5, 10, 30, 60초로 다시 시도한다. 옛 `host:"tailscale"` 은 새 설정으로 옮긴다.
   - 한도: `MAX_JOBS` 8, `MAX_LIVE` 4, peers 는 4MiB, 80MiB, 1MiB, 4KiB.
   - 종료: SIGTERM 과 SIGINT 의 정리 순서를 0.x 와 같게 지킨다.
   - 임시 프롬프트 파일 이름(`learning-planner.txt`, `keyword-extractor.txt`, `domain-classifier.txt`, 도슨트 프롬프트)은 시험 계약이다.
7. **HTTP 클라이언트는 둘:** peers, Telegram, Jev 는 리다이렉트도 환경 프록시도 쓰지 않는다. GitHub 확인과 받기는 https 리다이렉트만 최대 5번 따른다.
8. **omp 호출:** `--mode rpc` 상시 대화와 `-p` 일회성 호출의 인자, 격리 yml, 줄 단위 JSON 프로토콜, 180초 제한, SIGTERM 뒤 2초 SIGKILL, `DOCENT_TELEGRAM_TOKEN` 은 자식에게 넘기지 않는다. `OMP_BIN` 이 `.js`, `.mjs`, `.cjs` 로 끝나면 PATH 의 `node`(또는 `DOCENT_NODE`)로 실행한다. 시험용 가짜 omp 가 `.mjs` 라서 이 규칙은 시험 계약이다.
9. **질문 도구:** 아래 4장.
10. **텔레그램:** SDK 없이 JSON POST. `sendMessageDraft`, `stopped_message_generation`, `<blockquote expandable>` 을 쓴다. `telegram.json` 의 필드 이름과 배열 모양을 그대로 둔다.
11. **업데이트와 자산 이름:** 7장에서 새로 정한다.
12. **앱 창 보안 (Tauri):**
    - 창은 서버 출처만 연다. 다른 출처로의 이동과 리다이렉트는 막는다.
    - 같은 출처의 새 창은 앱 창으로, 그 밖에는 자격 증명 없는 https 만 기본 브라우저로 보낸다.
    - 웹 내용에는 IPC 를 주지 않는다(`withGlobalTauri` 끔, 원격 capability 없음). 업데이트, 서비스, 열기는 네이티브 메뉴에서만 부른다.
    - 붙기 전에 `/api/health` 의 app 과 version 을 확인한다. 포트는 `DOCENT_PORT` > config.port > 4747.

## 4. 질문 도구 (빠뜨리지 않기)

0.38.3 까지 omp 의 `ask` 가 HTML 폼(`arguments.html`)으로 바뀐 것을 놓쳐 질문이 작업 내용 칸, 텔레그램, 전사 어디에도 나오지 않았다. 0.x 에서는 `scripts/event-text.mjs` 의 `askFormQuestions` 로 고쳤다(커밋 `262e8a5`). 1.0 에서는 다음을 규칙으로 둔다.

| 호스트 | 도구 | 모양 |
|---|---|---|
| omp | `ask` | `questions[{question, options[{label, description}], multi, recommended}]`(옛) 또는 `html` 폼: `fieldset/legend`, `label` 안의 radio, checkbox, select, 입력 칸, `booldeck/card`, `checked`, `selected` 는 추천 |
| pi | (질문 도구 없음) | omp 와 같은 어댑터를 쓴다 |
| Claude Code | `AskUserQuestion` | `questions[{header, question, options, multiSelect}]` |
| Codex | `request_user_input`, `request_user_input_async` | 어댑터 참조 |
| Gemini CLI | `ask_user` | 어댑터 참조 |
| Antigravity | `ask_question` | 인자 JSON 의 `questions[{question, options(문자열 또는 {label}), is_multi_select}]` |

- 질문 읽기는 `docent-core` 의 순수 함수 하나(`questions_of(host, tool, args)`)가 맡고 `{questions, unrecognized}` 를 돌려준다. 로그는 부른 쪽이 한 번만 쓴다. 라이브 카드, 전사 질문 줄, 텔레그램이 모두 이것을 쓴다.
- 모양을 못 읽으면 폼 글이나 인자 글 전체를 선택지 없는 질문 하나로 만든다. 질문 도구 이름인데 결과가 비면 서버 로그에 한 번 경고한다. **이 대체 동작과 경고는 1.0 에서 처음 만들지 않고 0.x main 에 먼저 넣는다.** 그래야 골든이 0.x 와 맞는다(P0).
- 골든 자료: 각 호스트의 실제 세션에서 뽑은 질문 호출과 기대 카드. 호스트가 새 버전을 내면 표본을 하나 더한다. 골든은 합성 자료다(실제 경로, 이름, 호스트, 토큰 없음).
- 0.x 의 `tests/transcript-omp.test.mjs` 의 HTML 폼 시험을 골든 자료로 옮긴다.

## 5. 시험을 옮기는 방법

1. **바깥에서 띄우는 시험은 그대로 쓴다.** 숨은 하위 명령 `docent serve` 와 시험 도우미 `DOCENT_BIN` 을 만든다. 서버는 `DOCENT_BIN serve`, CLI 는 `DOCENT_BIN <명령>` 으로 띄운다. `tests/omp-fixture.mjs` 가 `DOCENT_BIN` 이 있으면 `node app/server.mjs` 대신 이것을 띄운다. 해당 시험: `ask`, `models`, `server-guards`, `peers-settings`, `telegram-server`, `session-prefs`(HTTP 부분), `doctor`, `server-process`, `update`(HTTP 부분), `herdr-launch`, 그리고 `check-design`. 먼저 Node 를 실행하는 포장 스크립트로 이 배선을 증명한다. 이 시험들이 1.0 의 합격선이다.
2. **시험 53개마다 운명을 하나씩 정한다.** 표(파일, 운명: 그대로, 골든, 다시 쓰기, 폐기)를 P0 에서 만든다.
3. **새 바깥 시험 파일 하나로 빈 라우트를 채운다.** 대상: host, peers/discover, learning GET/PATCH, evidence, sessions/resolve, glossary, wiki, wiki/extract, prefetch, 정적 파일(허용 목록, 헤더, MIME, `__DOCENT_VERSION__`), SSE 열기 전 503, 400, 404 순서, 413. 라이브 시험도 더한다: 늦게 붙은 구독자가 지난 사건과 `hello` 를 받는다, SSE 가 닫힌 뒤에도 미리 설명이 대기열에 남는다, `profileId` 없는 `/api/live`.
4. **순수 로직 시험은 골든 벡터로 바꾼다.** `tests/golden/<영역>/*.json` 에 입력과 기대 출력을 두고, JS(`node --test`)와 Rust(`cargo test`)가 같은 파일을 읽는다. 브라우저 JS 모듈과 Rust 구현의 어긋남도 여기서 잡힌다. 대상: 전사 6종과 근거 키, `session-view`, `session-place`, `conversations`, `slots`, `evidence`, `telegram-format`, `live` 의 재생과 차례 끝, 질문 도구, JS 의미론(`tests/golden/js-semantics/`), Antigravity(fixture DB 를 만드는 스크립트로). 골든은 합성 자료이고(실제 경로, 이름, 호스트, 토큰 없음), 시간대와 "지금"을 입력으로 받고, 정렬 골든은 한글, 영문, 숫자만 쓴다.
5. **다시 써야 하는 시험:** `terminal.test`(바이트 프레임 계약, `vt100` 가상 화면이나 ratatui `TestBackend` 로), `mac-updater`(Tauri 판으로), `telegram-bot`(가짜 Telegram 서버를 띄우는 바깥 시험으로).
6. **화면 검사:** `npm run check:design` 은 서버 실행만 `DOCENT_BIN serve` 로 바꿔 그대로 쓴다. 웹 화면이 그대로이므로 19개 규칙이 그대로 통과해야 한다.
7. **parity-diff:** `scripts/parity-diff.mjs` 가 같은 HOME 복사본에서 Node 서버와 Rust 서버를 비교한다. `/api/sessions`, 모든 `/api/transcript` 의 sha256, 저장된 모든 인용의 `/api/evidence` 의 `available` 을 본다. 개수와 id 만 출력한다. 맥미니와 맥북에서 돌린다.

## 6. 화면별 위험

- **PiP:** macOS WKWebView 에는 Document Picture-in-Picture 가 없다. 1.0 의 macOS 앱에는 작은 창이 없다. PiP 단추는 PiP 를 지원하지 않는 브라우저와 똑같이 기존 "지원하지 않음" 안내를 보여 준다. 앱 메뉴의 "브라우저에서 열기"로 Chrome 에서 PiP 를 그대로 쓴다. P0 의 Tauri 점검(spike)에서 0.x Electron 앱이 `documentPictureInPicture` 를 노출하는지 기록한다. 노출했다면 동작을 잃는 것이므로 1.0 변경 기록에 적는다.
- **WKWebView:** `light-dark()` 때문에 macOS 최소 버전은 14.5 다(`LSMinimumSystemVersion` 14.5). Electron 의 localStorage(글자 크기, 테마, 마지막 세션)는 한 번 초기화된다. 첫 실행 안내로 알린다.
- **터미널:**
  - Markdown: `pulldown-cmark` 는 U+FEFF 보정을 쓸 수 없으므로 `comrak` 의 `cjk_friendly_emphasis` 를 쓰거나 CJK 친화 flanking 규칙을 직접 구현한다. P4 의 첫 골든은 `tests/terminal-markdown.test.mjs` 의 `DIFFERENTIAL_CASES` 다.
  - 입력: 원시 바이트를 읽고 0.x 해석기(`terminal-input.mjs`: ESC 80ms, SS3 화살표, 괄호 붙여넣기, SGR 마우스)를 옮긴다. crossterm 은 원시 모드와 크기에만 쓴다.
  - 폭: 함수 하나로 합치고 값은 ratatui 가 고정한 `unicode-width` 판과 같게 한다. 0.x 표와 다른 글자(1F000-1FAFF, 한글 자모 1160-11FF, NFD 한글, `terminal-status.mjs` 의 상태 아이콘)는 골든을 쓰기 전에 값을 정한다.
  - 마우스는 crossterm 의 `EnableMouseCapture` 대신 지금과 같은 `?1000 ?1002 ?1006` 을 직접 보낸다(Herdr 와의 동작 유지). 동기화 출력 `?2026`, 실제 커서 위치(한글 IME), OSC 52 와 `pbcopy` 를 지킨다.
- **Windows:** 서버 시작(WMI 우회), 열림 상태 없음(lsof 없음), 경로 대소문자. CI 의 Windows 잡을 유지한다. macOS 앱만 Tauri 로 만들고 Windows 앱은 만들지 않는다.
- **launchd와 비밀값:** 업데이트 뒤 재시작이 키체인 잠김으로 Jev 키를 잃은 일(0.38.3)이 있다. 1.0 은 비밀값을 다음 순서로 읽는다.
  1. 환경변수.
  2. OS 비밀 저장소가 막힘 없이 답할 때: macOS 키체인(ad-hoc 서명이라 업데이트마다 한 번 다시 묻는다. 로그인한 화면에서), Linux Secret Service(있을 때만), Windows 자격 증명 관리자.
  3. 비대화형 SSH 세션에서는 키체인을 읽지 않는다.
  
  읽기가 실패하면 "키 없음"으로 보고 서버는 그 키 없이 시작하며 다시 시도하지 않는다. 이유는 `/api/bot`, `docent doctor`, 로그에 남긴다. Jev 키가 없어도 0.38.3 의 턴 끝 카드는 동작한다. `docent secret set` 은 숨김 입력이나 stdin 에서만 값을 받고 argv 로는 받지 않는다.

## 7. 배포, 설치, 업데이트

설치 설계는 [ADR 0089](decisions/0089-install-and-distribution.md)(경로는 거기를 본다. Windows 경로는 다르다). 요약:

| 화면 | 받는 법 | 끝 상태 |
|---|---|---|
| macOS 앱 | `Vibecoder-Docent-<ver>-macos-universal.dmg` 를 응용 프로그램 폴더로 끌기 | 앱이 4747 서버에 붙고, 없으면 앱 안 `docent` 로 LaunchAgent 를 등록 |
| 터미널 | `curl -fsSL …/install.sh \| sh` (Windows 는 `install.ps1`) | `~/.local/bin/docent`, `docent setup` 이 서비스와 선택 키를 설정, 화면은 `docent tui` |
| 웹앱 | 따로 받지 않음. 서버가 내보냄 | `docent open`, Chrome 의 "앱 설치"로 독립 창, 휴대폰은 `docent mobile --enable` 뒤 홈 화면에 추가 |

- **대상:** `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `x86_64-pc-windows-msvc`. 리눅스는 musl 정적 빌드이고 TLS 는 rustls 다. 앱은 universal 하나다. Tauri 바이너리와 `Contents/MacOS/docent` 를 둘 다 `lipo` 로 합치고 DMG 를 만들기 전에 ad-hoc 서명한다. 마운트한 DMG 안에서 슬라이스와 서명을 확인한다.
- **버전과 릴리스 후보:** 버전 원천은 Cargo 작업공간 버전 하나다. CI 가 태그, `tauri.conf.json`, 개발용 `package.json` 과 같은지 검사한다. 후보 태그는 `v1.0.0-rc.N` 이고 GitHub 시험판(prerelease)으로 낸다. 바이너리는 후보여도 `/api/health` 에 `1.0.0` 을 보고한다(늘 `X.Y.Z`). `install.sh` 와 `install.ps1` 은 `DOCENT_VERSION`, `DOCENT_RELEASE_BASE` 로 덮어쓸 수 있고 릴리스 때 자기 버전을 박는다. 릴리스는 초안(draft)으로 만들고, 모든 자산과 `SHA256SUMS` 를 올린 뒤 공개한다. 1.0 이후의 0.x 릴리스는 latest=false 로 낸다.
- **서버 업데이트:**

  | 서버 바이너리 | 트리거 | 동작 |
  |---|---|---|
  | `.app` 안 | 앱 메뉴, 웹, 텔레그램, `docent update` | DMG 교체. 서비스를 멈췄다가 다시 켠다 |
  | `~/.local/bin`(Windows 는 해당 폴더)의 실제 파일 | 웹, 텔레그램, `docent update` | `self_replace` 뒤 감독자에게 종료를 맡기거나 `docent __respawn --wait-pid` 로 되살린다 |
  | `~/.local/bin` 의 실제 파일 | 앱 메뉴 | 앱은 자기만 바꾼다 |

  `canInstall` 규칙: `current_exe()` 를 정규화한다. `.app` 안, cargo `target/` 안(시험용 환경변수가 있을 때만 예외), 쓸 수 없는 폴더에서는 `self_replace` 하지 않는다. 시작할 때 정규화한 실행 파일 경로를 잡아 둔다(Linux 의 `/proc/self/exe (deleted)` 대비). `GET/POST /api/update` 의 응답 모양은 유지하고 `app` 자산 이름만 `Vibecoder-Docent-<ver>-macos-universal.dmg` 로 바꾼다.
- **macOS 앱 교체 순서:** DMG 받기, sha256 확인, `hdiutil attach -nobrowse -readonly -mountpoint <work>/mnt`, 새 앱의 서명과 번들 id 와 버전 확인, 스크립트를 번들 밖으로 복사, `launchctl bootout`, 앱과 서버 pid 끝나길 기다림, 백업, `ditto`, `codesign --verify --deep --strict`, 격리 속성 제거, `launchctl bootstrap`, `/api/health` 가 새 버전을 답할 때까지 기다림, 앱이 열려 있었을 때만 다시 열기. 어느 단계가 실패해도 옛 앱을 되돌리고 다시 bootstrap 한다. DMG 는 항상 detach 한다. `tauri-plugin-updater` 는 서명 키와 매니페스트가 새로 필요해서 쓰지 않는다.
- **npm 은 끝낸다.** 밖에 배포한 적이 없으므로 다리 릴리스는 없다.
- **운영 서버 옮기기:** 맥미니와 맥북에 설치 명령으로 `~/.local/bin/docent` 를 깔고 `~/SERVICES/docent/run.sh` 의 `docent` 가 그것을 가리키게 한다. `jev-env`, `telegram-env`, launchd 작업 이름(`ai.docent`)은 그대로다. 맥북 앱은 DMG 로 바꾼다. 옮기기 전에 `~/.docent` 를 백업한다.

## 8. 순서

big bang 이므로 1.0 은 한 번에 나오지만, 브랜치 `rust` 안에서는 아래 순서로 쌓고 단계마다 시험이 초록이어야 다음으로 간다.

| 단계 | 어디서 | 끝났다고 보는 기준 |
|---|---|---|
| P0 계약 고정 | main(0.x) | 골든 자료 생성 스크립트와 `tests/golden/`(JS 의미론, Antigravity fixture DB 포함, 합성 자료), `docent serve` 와 `DOCENT_BIN` 을 `omp-fixture`, `doctor`, `server-process`, `telegram-server`, `update`, `herdr-launch`, `check-design` 에 배선(Node 포장 스크립트로 먼저 증명), 시험 53개의 운명표, 빈 라우트와 라이브를 채운 새 바깥 시험, `scripts/parity-diff.mjs`, 질문 도구 표본 전부와 모르는 모양 대체 동작과 경고를 0.x main 에 먼저 넣음, 0.x Node 서버를 상대로 한 macOS 14.5 의 Tauri 점검(화면 불러오기, 설명 스트림, 라이브 스트림, 서비스 워커, 클립보드, 테마, 한글 IME, window-open 처리, Electron PiP 노출 확인), 상주 메모리 기준값(Node 서버, Electron 앱, 평소 한 시간 뒤의 omp 자식들), JS 가 골든을 통과 |
| P1 core 와 전사 | `rust` | 골든 전사와 근거 키가 바이트까지 같음, 질문 도구 골든 통과, parity-diff 전사 불일치 0건(맥미니와 맥북 둘 다. 예외는 원인과 함께 목록으로) |
| P2 서버 | `rust` | 바깥 HTTP 시험 전부 통과(설명, 중단, 바로잡기, 대기, 라이브, peers, 가드), 0.x 의 `~/.docent` 복사본으로 실행해 기록과 근거 링크가 열림. parity-diff 에서 모든 인용의 `available` 이 같음. 섞인 peers 가 양방향으로 동작(Node 0.38 과 omp-fixture 의 Rust: 목록, 전사, 라이브, 근거). 왕복 확인(1.0 이 쓴 파일을 0.38.4 가 읽음). 세션 맡기와 사건 흐름 이음매(10장). 단계 끝까지 초록이 안 되는 모듈은 0.x 구조를 그대로 옮기고 이음매는 2.0 에 남긴다 |
| P3 봇, 업데이트, CLI | `rust` | `telegram-server`, `doctor`, `server-process`, `update` 시험, 가짜 Telegram 으로 메뉴와 카드, `service`, `setup`, `secret`, `uninstall`. 재시작해도 따라가던 텔레그램 세션이 유지됨. 업데이트 뒤 서비스가 비밀값을 그대로 갖거나 못 가진 이유를 보고함 |
| P4 터미널 | `rust` | 다시 쓴 터미널 시험(첫 골든은 `DIFFERENTIAL_CASES`), 한글 IME 커서, Herdr 상태 보고 |
| P5 macOS 앱 | `rust` | 4747 서버 붙기와 LaunchAgent 등록, 메뉴, 창 보안 규칙(3장 12번)이 지켜지고 페이지에서 `window.__TAURI__` 가 undefined, DMG 업데이트 뒤 앱이 열려 있든 닫혀 있든 사용자 조작 없이 `/api/health` 가 새 버전을 보고, 화면 검사 19개, macOS 14.5 에서 실행 |
| P6 배포 | `rust` → main | CI(맥, 리눅스, 윈도) 초록. 설치 잡: 지원하는 가장 오래된 배포판 컨테이너에서 `install.sh`, `windows-latest` 에서 `install.ps1`, 각각 `--version`, `setup --yes`, `doctor --json`, `uninstall`. 빈 사용자 계정에서 브라우저로 받은 DMG(격리 속성 있음)와 붙여 넣은 한 줄 설치로 처음부터 깔아 보고, `~/Documents` 아래 세션 하나와 업데이트 한 번을 포함하며, 설명 하나가 서비스에서 끝까지 완료됨(health 만이 아니라). 0.99.0 으로 찍은 빌드에서 `DOCENT_UPDATE_API` 로 빌드 산출물 자기 업데이트 시험. 릴리스 후보 `v1.0.0-rc.N` 먼저. 소유자 기기를 옮기기 전 `~/.docent` 백업, 되돌리기 확인(0.38.4 가 같은 `~/.docent` 로 시작), 맥미니와 맥북을 1.0 으로 옮겨 하루 운영, 상주 메모리를 다시 재서 변경 기록에 둘 다 적음, 1.0.0 태그. 릴리스 노트 첫 줄이 0.x 사용자에게 옮기는 법을 알림 |

0.x 에 고침이 들어오면 같은 날 골든 자료를 더하고 `rust` 브랜치에 같은 고침을 넣는다.

## 9. 정해진 것 (2026-12-02)

1. macOS 앱은 4747 서버를 쓴다. 앱을 닫아도 서버는 돈다.
2. macOS 최소 버전은 14.5 다(`light-dark()`).
3. macOS 앱에는 작은 창(PiP)이 없다. PiP 는 Chrome 에서 쓴다.
4. 비밀값은 환경변수가 먼저, 그다음 OS 비밀 저장소다. 읽기 실패는 "키 없음"이다.
5. 릴리스 후보는 `v1.0.0-rc.N` 시험판이고, 릴리스는 초안으로 만들어 자산을 다 올린 뒤 공개한다.
6. 터미널 화면의 Markdown 모양은 달라져도 된다.
7. npm 배포는 1.0 에서 끝낸다.
8. 남은 결정: Apple Developer ID 서명과 공증은 미룬다. 지금은 ad-hoc 서명이라 다른 사람은 첫 실행 때 Gatekeeper 에서 "그래도 열기"를 눌러야 하고, 업데이트마다 키체인 접근을 다시 승인해야 하며, 폴더 권한 창이 업데이트마다 다시 뜰 수 있다. Developer ID 를 사면 셋 다 줄어든다(ADR 0089 의 2).

## 10. 2.0 을 위한 이음매

2.0 은 세션마다 도슨트를 고용하는 봇이다([ADR 0090](decisions/0090-hire-a-docent-per-session.md)). 1.0 은 기능을 더하지 않고 이름 붙은 경계만 둔다(`SessionWatch`, `Explainer`). 동작은 0.x 그대로이고 합격은 바깥 시험으로 본다.

- 세션 맡기 객체는 세션마다 하나인 공유 지켜보기(`SessionWatch`) 위에 얹는다. 지켜보기, 재생 기록 24개, 세션당 16 과 전체 128 한도는 모든 프로필과 프로필 없는 peer 구독이 함께 쓴다.
- 맡기의 수명은 1.0 에서 구독 중이거나 마지막 구독자가 떠난 뒤 12시간(`WATCH_MS`)이다. 0.x 와 똑같다. 맡기는 파생 상태이고 시작할 때 다시 만든다.
- 텔레그램은 자기 따라가기 반복과 `telegram.json` 의 `following` 을 그대로 두고 맡기를 구독한다.
- `/api/live` SSE 는 0.x 의 사건 종류(`hello`, `warn`, `question`, `assistant`, `record`)만 내보낸다. 답은 NDJSON `/api/ask` 에 남는다.
- 설명은 `Explainer` 경계 뒤에 둔다(지금은 omp RPC).
- 텔레그램은 채널 어댑터로 얇게, 판단 규칙은 `docent-core` 에.
- 저장 파일의 모르는 필드는 보존한다.
- 모듈을 이렇게 다듬는 일이 단계 끝까지 초록이 안 되면 0.x 구조를 그대로 옮기고 이음매는 2.0 으로 남긴다.

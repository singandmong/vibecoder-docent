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
  core --> tui[docent-tui<br/>줄 렌더러]
  srv --> bin[docent 바이너리<br/>clap 하위 명령]
  tui --> bin
  bin -- 앱 안에 담겨 LaunchAgent 로 실행 --> app[docent-app<br/>Tauri 2, 4747 에 붙는 화면]
  web[app/ 웹 화면<br/>rust-embed 로 내장] --> srv
```

| crate | 옮겨 오는 것 | 주요 crate |
|---|---|---|
| `docent-core` | `session-view`, `session-place`, `session-model`, `conversations`, `dialogue`, `thread`, `depth`, `slots`, `trim`, `errors`, `evidence` 키 규칙, `event-text`(질문 도구 읽기 포함), `telegram-format`, `session-recent`, `js` 모듈(3장 1번) | `serde_json`(preserve_order), `sha2`, `fancy-regex`, `icu_collator`(한국어 정렬), 한국어 현지 시각 서식(`Intl.DateTimeFormat("ko-KR")` 대응) |
| `docent-transcripts` | `scripts/transcript-*`, `transcript-source`, `transcript-jsonl`, `session-file`, `antigravity` | `rusqlite`(`bundled`, 읽기 전용, WAL, `busy_timeout`), protobuf 는 직접 해석 |
| `docent-server` | `server`, `ask`, `jobs`, `runner`, `conversation`, `capacity`, `prefetch`, `store`, `learning`, `review`, `wiki`, `models`, `jev`, `catalog`, `live`, `peers`, `ssh-aliases`, `omp-bin`, `session-open`, `repo`, `herdr-workspaces`, `update`, `telegram-api`, `telegram-bot` | `axum`, `tokio`, `tokio-util`(CancellationToken), `reqwest`(rustls), `rust-embed`, `tempfile`, `flate2` + `tar` + `zip`(압축 풀기. 경로 이탈 항목은 거절), `keyring`(비밀값 저장소: macOS 키체인, Windows 자격 증명 관리자, Linux 는 순수 Rust(zbus)인 `async-secret-service` + `tokio` + `crypto-rust`, 또는 libdbus 를 정적으로 묶는 `sync-secret-service` + `crypto-rust` + `vendored` 를 쓴다. 둘 다 시스템 libdbus 와 OpenSSL 이 필요 없다. 둘 다 안 빌드되면 Linux 는 환경변수만 쓴다) |
| `docent-tui` | `terminal-*`, `session-client`, `transport` 의 Rust 판 | `crossterm`(원시 모드와 크기만), `unicode-segmentation`, `comrak`, `reqwest`. 화면은 0.x 와 같은 줄 렌더러(바뀐 줄만 다시 쓰기)로 그리고 ratatui 는 쓰지 않는다(P4 결정: 바이트 계약, 캐럿, 넓은 글자 처리를 0.x 와 같게 지키기 위해) |
| `docent` (bin) | `bin/docent.mjs`, `docent-tui`, `docent-mobile`, `server-process`, `doctor`, `install-omp`, `herdr-launch`, `service`, `setup`, `secret`, `uninstall` | `clap`, `nix`(setsid), Windows 는 `windows` crate |
| `docent-app` | `desktop/main.cjs`, `updater.cjs`, `build-macos.mjs` | `tauri` 2, single-instance, opener, dialog |

**내장 파일.** 웹 허용 목록은 `app/server.mjs` 의 `STATIC_ASSETS` 15개와 `/favicon.svg` 로 정확히 맞춘다. `assets/terminal-cjk.js` 와 소스 파일은 내장하지 않는다. 그 밖에 `prompt/docent.md`(시작할 때 임시 폴더에 쓴다), `adapters/omp/frontmatter.md`, `adapters/omp/docent-command.ts` 를 내장한다.

웹 화면(`app/index.html`, `assets/`, `mobile.*`, `sw.js`, `manifest`, `offline.html`, 브라우저용 JS 모듈 넷)은 지금 자리에 두고 서버가 내장한다. MIME(`.mjs` 는 `text/javascript`), `no-cache`, 글꼴 7일 캐시, `nosniff`, `__DOCENT_VERSION__` 치환을 그대로 지킨다.

**하위 명령.**

| 명령 | 뜻 |
|---|---|
| (명령 없이) `docent [--no-open] [--port N] [--host H] [--peer 이름=URL]` | 0.x 와 같다. 서버를 앞에서 실행하고 브라우저를 연다. 이미 떠 있으면 0 으로 끝낸다. `-v/--version`, `-h` 도 있다 |
| `serve` (숨김) | 서버를 앞에서 실행. 시험 도우미 `DOCENT_BIN` 이 쓴다 |
| `start`, `stop`, `open` | 서버 켜기, 끄기, 브라우저 열기. `start` 는 서비스 정의가 있고 `--port/--host/--peer` 옵션이 없고 다른 `DOCENT_PORT`/`DOCENT_HOME` 이 주어지지 않았을 때만 서비스를 켜고, 그 밖에는 0.x 처럼 떼어 낸 백그라운드 프로세스로 띄운다. `stop` 은 `/api/health` 의 pid 로 관리 서비스를 찾아(`launchctl list` 의 PID 열, `systemctl --user status <pid>`) 그 이름으로 이번 로그인 동안 서비스를 멈추고 "`service uninstall` 이 영구로 끈다"고 알린다. 못 찾으면 SIGTERM 을 보내고 보고한다 |
| `tui` | 0.x 의 `docent-tui`(`bin/docent-tui.mjs`)와 같다(0.x `docent` 에는 `tui` 하위 명령이 없었다). 떠 있는 서버에만 붙는다. 서버를 켜는 방법을 알려 줄 수는 있지만 직접 켜지 않는다 |
| `mobile`, `herdr`, `telegram pair` | 휴대폰 접속, Herdr 연동, 텔레그램 짝짓기 |
| `doctor`, `update`, `install-omp` | 점검, 업데이트, omp 확장 설치 |
| `service install\|uninstall\|status` | LaunchAgent, systemd 사용자 유닛, Windows 로그인 시작 |
| `setup`, `secret set`, `uninstall` | 첫 설정, 비밀값 저장, 제거 |
| `__respawn` (숨김) | 업데이트 뒤 되살리기(`--wait-pid`) |
| `__transcript <host> <file>` (숨김) | 전사 한 건을 찍는다. parity-diff 파일 방식이 쓴다 |

`docent-tui` 와 `docent-mobile` 은 별칭으로 남긴다(링크, argv0 로 분기). Herdr 가 `docent-tui` 를 이어 열기 명령으로 저장하기 때문이다. 설치 스크립트와 "터미널 명령 설치"가 둘을 심볼릭 링크로 만든다(Windows 는 `docent.exe` 를 부르는 얇은 `.cmd`). `docent uninstall` 이 지운다. 서버가 시작하는 도구(교체 스크립트)는 `DOCENT_SERVICE_LABEL`, 없으면 `com.vibecoder.docent` 를 쓴다.

## 3. 바이트까지 지킬 계약

1. **JS 의미론 (`docent-core::js` 한 모듈).** 전사 글을 만지는 모든 코드가 이 모듈만 쓴다. 어댑터가 `str::trim`, `serde_json::to_string`, 정규식 `\s` 를 직접 부르지 않는다. 규칙은 다음과 같다.
   - 객체 키 순서: 정수 꼴 키가 먼저(오름차순), 나머지는 넣은 순서.
   - 숫자: f64 는 ECMAScript `Number::toString` 으로 찍는다.
   - 문자열 이스케이프와 짝 없는 서로게이트는 `JSON.stringify` 와 같게 한다.
   - 깊이 제한은 없다.
   - 자르기와 길이는 UTF-16 단위다. 서로게이트 쌍 가운데를 자르면 U+FFFD 가 된다.
   - `String()` 변환(`undefined` 포함), JS 의 정규식과 공백 부류를 따른다.
   - `localeCompare(…, "ko")`(`session-view` 의 묶음 이름)는 ICU `ko` 정렬이다(한글이 라틴보다 앞). 로케일 없는 `localeCompare` 는 타임스탬프와 16진 id 에만 쓰고 root 정렬이다. 일반 비교(`<`, `sort()` 기본)는 UTF-16 코드 단위 순이다.
   - 파일 mtime 은 ISO 로 찍기 전에 밀리초로 반올림한다(`Math.round(mtimeMs)`).
2. **HTTP:** 라우트 표(`app/server.mjs:356-503`), 오류 `{error}` 와 상태 번호, `/api/*` 의 `no-store`, Host 와 `sec-fetch-site` 가드.
   - 본문 64KiB 초과는 413, 타입이 다르면 415, 깨진 JSON 이나 객체가 아니면 400, ENOENT 는 404, URIError 는 400.
   - 로컬 전용은 `POST /api/update`, `POST /api/peers`, `GET /api/peers/discover` 셋뿐이다. `GET /api/update` 와 `GET /api/peers` 는 열려 있다. `localRequest` 는 루프백 소켓과 루프백 Host, 있으면 루프백 Origin 이다.
   - `/api/health.version` 은 늘 `X.Y.Z` 다. `build`(커밋 앞 7자)를 더한다. `docent doctor` 가 보여 주고, `version` 을 `X.Y.Z` 꼴 버전(과 `build` 가 있으면 그것)과 견주므로 rc 바이너리가 자기 자신에게 경고하지 않는다. 0.x peer 는 `app` 과 `version` 만 읽는다.
   - 상태 파일 모드는 0600.
3. **스트림:** SSE 한 프레임은 정확히 `data: <json>\n\n`, 첫 줄 `: jev=<bool>`, 15초 `: ping`. 한도는 세션당 16, 전체 128. `/api/live` 열기 전 거절 순서는 ① 서버 전체 수 503, ② 나쁜 id 나 모르는 provider 400, ③ 세션당 16(프로필 없는 구독만 센다) 또는 카탈로그 전체 한도 503, ④ 없는 프로필 404. 빈 `profileId` 는 없는 것과 같아 프로필 검사를 건너뛰고 프로필 없는 구독으로 200 을 연다(`app/server.mjs:469`, `:475`). 고정은 `tests/live-outer.test.mjs`. NDJSON 줄 종류 `queued`, `stage`, `delta`, `reset`, `steer`, `answer`, `error`, `cancelled`. 끊겨도 작업은 이어지고 같은 `requestId` 로 다시 붙는다. Jev 가 켜질 때(키 읽기 답이 늦을 때 포함) 서버는 세션 감시자를 분류 모드로 다시 만든다(분류 모드는 감시자를 만들 때 정해진다, `app/live.mjs:100`). `: jev=<bool>` 첫 줄 규칙은 그대로다.
4. **전사와 근거:** 머리 줄, `## user|assistant|tool|system|system (<customType>)` 구획, 도구 줄(`→`, `⇒`, 질문 줄), `docent-source` 주석. 메타 JSON 안의 `<` `>` 는 `\u003c` `\u003e` 로 이스케이프한다.
   - `hash` 는 본문 UTF-8 의 sha256, `version` 은 `sha256(JSON.stringify(original))`, `key` 는 `sha256(JSON.stringify([identity, version, occurrence]))`, `refId` 는 `s_` + `sha256(JSON.stringify([sessionId, key, hash]))` 의 앞 16진 40자다.
   - `requestSignature` 도 1번의 직렬화기를 쓴다. 저장된 요청을 다시 보내도 같은 서명이 나와야 한다.
   - 자르기 상한은 골든이 정한다. 예: 사용자 4000, 시스템 1500, 도구 인자 100, 제목 60, Antigravity 제목 80 과 도구 결과 300, 첫 줄 140, 질문 1500, 선택지 400, 사건 머리 600, Claude 하위 에이전트 300, 400, 8000, 3000, 4000, `FOCUS_MAX` 7800, trim `MAX_CHARS` 120000.
5. **저장 파일:** 모르는 필드를 잃지 않게 `serde_json::Value` 로 감싼다(디스크 파일만. API 입력은 엄격하게 둔다. 예: PATCH profiles 는 모르는 필드를 거절). 원자 교체(임시 파일, fsync, rename, Windows 재시도 20회). 프로세스 하나가 순서대로 쓴다.
   - 파일: `learning.json`, `config.json`, `telegram.json`, `telegram-pair.json`(CLI 가 쓰고 서버가 읽는다. 10분 뒤 만료, 짝짓기가 끝나면 삭제, 0600), `questions.jsonl`(읽기 전용, 깨진 줄은 건너뜀), `server.log`. `legacyKeywords`, `favorites`, `sessionPrefs` 는 파일이 아니라 `learning.json` 의 필드다.
   - 읽을 때 바로잡기: 옛 프로필의 `autoExplain ??= true`(새 프로필은 false), `compactAnswerCopies`.
   - 출력 모양: `learning.json` 은 한 줄 compact + LF, `config.json`, `telegram.json`, `telegram-pair.json` 은 2칸 들여쓰기 + LF.
   - `learning.json` 이 깨졌으면 시끄럽게 실패하고 깨진 동안 덮어쓰지 않는다. `config.json` 과 `telegram.json` 은 기본값으로 물러난다.
6. **서버 실행 환경:**
   - 환경변수(0.x 에서 이어짐): `DOCENT_HOME`, `DOCENT_PORT`, `DOCENT_HOST`, `DOCENT_PEERS`, `DOCENT_ON_LISTEN`, `OMP_BIN`, `DOCENT_TELEGRAM_TOKEN`, `DOCENT_TELEGRAM_API`, `DOCENT_UPDATE_API`, `TYPESAFE_API_KEY`, `TYPESAFE_URL`, `TYPESAFE_MODEL`, `TAILSCALE_BIN`, `DOCENT_MOUSE`, `DOCENT_HARDWARE_CURSOR`, `DOCENT_SYMBOLS`, `HERDR_ENV`, `HERDR_PANE_ID`, `HERDR_WORKSPACE_ID`, `HERDR_BIN_PATH`, `TERM`, `NO_COLOR`, `COLORTERM`(`app/terminal-theme.mjs:140-141`), `SSH_CONNECTION`(`app/terminal-ui.mjs:89`).
   - 1.0 에서 새로 생기는 환경변수: `DOCENT_SUPERVISED`, `DOCENT_SERVICE_LABEL`, `DOCENT_NODE`, `DOCENT_BIN`, `DOCENT_NO_KEYRING`, `DOCENT_VERSION`, `DOCENT_RELEASE_BASE`, `DOCENT_SETUP`, `DOCENT_INSTALL_DIR`. 직접 만든 서비스는 `DOCENT_SUPERVISED=1` 을 줘야 한다.
   - 홈: `HOME` 은 세션 폴더의 홈만 덮어쓴다(모든 OS). `~/.docent` 는 `DOCENT_HOME`, 없으면 OS 홈(Windows 는 `USERPROFILE`)이다. ssh 설정과 herdr 찾기도 OS 홈을 쓴다. 바깥 시험에 이 경우 하나를 더한다.
   - 세션 작업 폴더 읽기(`.git`, `HEAD`, 폴더 stat)는 2초 제한이다. 넘기면 repo 와 branch 는 모름으로 두고 목록은 기다리지 않는다.
   - 귀 기울이기: 루프백은 늘 열고, Tailscale 주소는 실행 중에 켜고 끌 수 있다. 주소가 늦게 생기면 5, 10, 30, 60초로 다시 시도한다. 옛 `host:"tailscale"` 은 새 설정으로 옮긴다.
   - 한도: `MAX_JOBS` 8, `MAX_LIVE` 4, peers 는 4MiB, 80MiB, 1MiB, 4KiB.
   - 종료: SIGTERM 과 SIGINT 의 정리 순서를 0.x 와 같게 지킨다.
   - 임시 프롬프트 파일 이름(`learning-planner.txt`, `keyword-extractor.txt`, `domain-classifier.txt`, 도슨트 프롬프트)은 시험 계약이다.
7. **HTTP 클라이언트는 둘:** peers, Telegram, Jev 는 리다이렉트도 환경 프록시도 쓰지 않는다. GitHub 확인과 받기는 https 리다이렉트만 최대 5번 따른다. 업데이트 클라이언트는 `DOCENT_UPDATE_API` 가 있을 때(시험)만 `http://127.0.0.1` 을 허용하고, sha256 은 늘 필수다.
8. **omp 호출:** `--mode rpc` 상시 대화와 `-p` 일회성 호출의 인자, 격리 yml, 줄 단위 JSON 프로토콜, 180초 제한, SIGTERM 뒤 2초 SIGKILL, `DOCENT_TELEGRAM_TOKEN` 은 자식에게 넘기지 않는다. `OMP_BIN` 이 `.js`, `.mjs`, `.cjs` 로 끝나면 PATH 의 `node`(또는 `DOCENT_NODE`)로 실행한다. 시험용 가짜 omp 가 `.mjs` 라서 이 규칙은 시험 계약이다.
9. **질문 도구:** 아래 4장.
10. **텔레그램:** SDK 없이 JSON POST. `sendMessageDraft`, `stopped_message_generation`, `<blockquote expandable>` 을 쓴다. `telegram.json` 의 필드 이름과 배열 모양을 그대로 둔다.
11. **업데이트와 자산 이름:** 7장에서 새로 정한다.
12. **앱 창 보안 (Tauri):**
    - 창은 서버 출처만 연다. 다른 출처로의 이동과 리다이렉트는 창 안에서 열지 않는다.
    - 같은 출처의 새 창은 앱 창으로, 그 밖에는 창 안 이동이든 새 창이든 자격 증명 없는 https 만 기본 브라우저로 보낸다(macOS wry 는 `target=_blank` 에서 이동 판정을 새 창 판정보다 먼저 부른다).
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

1. **바깥에서 띄우는 시험은 그대로 쓴다.** 숨은 하위 명령 `docent serve` 와 시험 도우미 `DOCENT_BIN` 을 만든다. 서버는 `DOCENT_BIN serve`, CLI 는 `DOCENT_BIN <명령>` 으로 띄운다. `tests/omp-fixture.mjs` 가 `DOCENT_BIN` 이 있으면 `node app/server.mjs` 대신 이것을 띄운다. 해당 시험: `ask`, `models`, `server-guards`, `peers-settings`, `telegram-server`, `session-prefs`(HTTP 부분), `doctor`, `server-process`, `update`(HTTP 부분), 그리고 `check-design`. `tests/herdr-launch.test.mjs` 는 함수를 import 하므로 "cargo test 로 옮기기"이고, P0 이 CLI 바깥 시험을 더한다: 가짜 herdr 를 상대로 `DOCENT_BIN herdr --split --session-file … --cwd … --port …` 를 실행하고, 이 시험도 `DOCENT_NO_KEYRING=1` 을 설정한다. 먼저 Node 를 실행하는 포장 스크립트로 이 배선을 증명한다. 이 시험들이 1.0 의 합격선이다.
2. **시험 53개마다 운명을 하나씩 정한다.** 표(파일, 운명: 그대로, 골든, 다시 쓰기, 폐기)를 P0 에서 만든다. 1.0 에서 기대값이 바뀌는 단언도 줄 번호와 새 값으로 표에 올린다: `tests/update.test.mjs:81` 과 `tests/telegram-server.test.mjs:234`(`/npm 전역/`), `release()` 도우미의 자산 이름. P0 이 이들을 `DOCENT_BIN` 으로 매개변수화한다. 1.0 `doctor --json` 은 `node` 를 뺀다(INSTALL-AGENT.md 는 P6 에서 고친다). `docent --no-open` 안내는 그대로다(`tests/doctor.test.mjs:38`).
3. **새 바깥 시험 파일 하나로 빈 라우트를 채운다.** 대상: host, peers/discover, learning GET/PATCH, evidence, sessions/resolve, glossary, wiki, wiki/extract, prefetch, 정적 파일(허용 목록, 헤더, MIME, `__DOCENT_VERSION__`), 413, `HOME` 과 `DOCENT_HOME` 분리. 라이브 시험도 더한다: 늦게 붙은 구독자가 지난 사건과 `hello` 를 받는다, SSE 가 닫힌 뒤에도 미리 설명이 대기열에 남는다, `profileId` 없는 `/api/live`, `/api/live` 거절 네 단계(3장 3번)의 순서.
4. **순수 로직 시험은 골든 벡터로 바꾼다.** `tests/golden/<영역>/*.json` 에 입력과 기대 출력을 두고, JS(`node --test`)와 Rust(`cargo test`)가 같은 파일을 읽는다. 브라우저 JS 모듈과 Rust 구현의 어긋남도 여기서 잡힌다. 대상: 전사 6종과 근거 키, `session-view`, `session-place`, `conversations`, `slots`, `evidence`, `telegram-format`, `live` 의 재생과 차례 끝, 질문 도구, JS 의미론(`tests/golden/js-semantics/`), Antigravity(fixture DB 를 만드는 스크립트로). 골든은 합성 자료이고(실제 경로, 이름, 호스트, 토큰 없음), 시간대와 "지금"을 입력으로 받고, 정렬 골든은 한글, 영문, 숫자만 쓴다.
5. **다시 써야 하는 시험:** `terminal.test`(바이트 프레임 계약. 0.x 시험의 프레임 파서를 Rust 로 옮겨 쓴다), `mac-updater`(Tauri 판으로), `telegram-bot`(가짜 Telegram 서버를 띄우는 바깥 시험으로).
6. **화면 검사:** `npm run check:design` 은 서버 실행만 `DOCENT_BIN serve` 로 바꿔 그대로 쓴다. 웹 화면이 그대로이므로 19개 규칙이 그대로 통과해야 한다.
7. **parity-diff:** `scripts/parity-diff.mjs` 는 두 방식이다. 파일 방식(P1): 같은 세션 파일을 `node scripts/transcript-<host>.mjs` 와 숨은 `docent __transcript <host> <file>` 에 넣어 sha256 을 견준다(Antigravity 는 DB 경로로). HTTP 방식(P2 부터): 같은 HOME 복사본에서 Node 서버와 Rust 서버를 비교한다. `/api/sessions`(`open` 과 `herdr` 는 제외), 모든 `/api/transcript` 의 sha256, 저장된 모든 인용의 `/api/evidence` 의 `available` 을 본다. 개수와 id 만 출력한다. 맥미니와 맥북에서 돌린다.

## 6. 화면별 위험

- **PiP:** macOS WKWebView 에는 Document Picture-in-Picture 가 없다. 1.0 의 macOS 앱에는 작은 창이 없다. PiP 단추는 PiP 를 지원하지 않는 브라우저와 똑같이 기존 "지원하지 않음" 안내를 보여 준다. 앱 메뉴의 "브라우저에서 열기"로 Chrome 에서 PiP 를 그대로 쓴다. P0 의 Tauri 점검 결과 0.x Electron 앱은 `documentPictureInPicture` 를 노출한다. 동작을 잃는 것이므로 1.0 변경 기록에 적는다. 점검 결과 전체는 [Tauri 점검](rust-spike-tauri.md)(키체인 비대화형 읽기 실패 포함).
- **WKWebView:** `light-dark()` 때문에 macOS 최소 버전은 14.5 다(`LSMinimumSystemVersion` 14.5). Electron 의 localStorage(글자 크기, 테마, 마지막 세션)는 한 번 초기화된다. 첫 실행 안내로 알린다.
- **터미널:**
  - Markdown: `comrak` 의 `cjk_friendly_emphasis` 를 쓴다(U+FEFF 보정 대신). P4 의 첫 골든은 `tests/terminal-markdown.test.mjs` 의 `DIFFERENTIAL_CASES` 다(`tests/golden/terminal-markdown/`).
  - 입력: 원시 바이트를 읽고 0.x 해석기(`terminal-input.mjs`: ESC 80ms, SS3 화살표, 괄호 붙여넣기, SGR 마우스)를 옮긴다. crossterm 은 원시 모드와 크기에만 쓴다.
  - 폭: 함수 하나로 합치고 값은 0.x 가 실제로 그리는 쪽인 pi-tui `visibleWidth` 와 같게 한다(표는 Node 생성기가 만든다). 0.x 자체 표와 다른 글자는 `tests/golden/README.md` 터미널 절의 표에 적었다.
  - 마우스는 crossterm 의 `EnableMouseCapture` 대신 지금과 같은 `?1000 ?1002 ?1006` 을 직접 보낸다(Herdr 와의 동작 유지). 동기화 출력 `?2026`, 실제 커서 위치(한글 IME), OSC 52 와 `pbcopy` 를 지킨다.
- **Windows:** 서버 시작(WMI 우회), 열림 상태 없음(lsof 없음), 경로 대소문자. CI 의 Windows 잡을 유지한다. macOS 앱만 Tauri 로 만들고 Windows 앱은 만들지 않는다.
- **launchd와 비밀값:** 업데이트 뒤 재시작이 키체인 잠김으로 Jev 키를 잃은 일(0.38.3)이 있다. 1.0 은 비밀값을 다음 순서로 읽는다.
  1. 환경변수. 비어 있게 설정한 변수는 "끔"이고 저장소를 읽지 않는다. 변수가 아예 없을 때만 저장소를 읽는다.
  2. OS 비밀 저장소가 막힘 없이 답할 때: macOS 키체인(ad-hoc 서명이라 업데이트마다 한 번 다시 묻는다. 로그인한 사용자의 화면에서), Linux Secret Service(있을 때만), Windows 자격 증명 관리자. `DOCENT_NO_KEYRING=1` 은 저장소 읽기를 끈다.
  3. 비대화형 SSH 세션에서는 키체인을 읽지 않는다.
  
  시작 순서: 서버가 먼저 귀를 열고, 저장소는 백그라운드에서 한 번 읽는다. 5초 안에 답하면 그때 Jev 와 봇을 켜고 로그에 한 줄 남긴다. 5초가 지나면 서버는 "키 없음"으로 계속 가되 읽기는 끝까지 기다린다. 답이 늦게 오면 그때 Jev 와 봇을 켜고 로그에 한 줄 남기며, 다시 시도하지는 않는다. Jev 가 켜질 때(일찍이든 늦게든) 서버는 세션 감시자를 분류 모드로 다시 만든다(분류 모드는 감시자를 만들 때 정해진다, `app/live.mjs:100`). `: jev=<bool>` 첫 줄 규칙은 그대로다. 준비 완료 줄은 그 순간의 상태를 보고한다. 읽기가 실패하면 서버는 그 키 없이 돈다. `/api/bot` 은 토큰이 없으면 정확히 `{enabled:false}` 이고, 이유 필드는 저장소 읽기가 실패했을 때만 붙는다. 이유는 `docent doctor` 와 로그에도 남긴다. Jev 키가 없어도 0.38.3 의 턴 끝 카드는 동작한다. `docent secret set` 은 숨김 입력이나 stdin 에서만 값을 받고 argv 로는 받지 않는다. P0 점검(spike)은 macOS 키체인 읽기를 비대화형으로 만들 수 있는지 기록한다.
- **세션 작업 폴더 권한:** 폴더 읽기가 권한 창 때문에 멈추면 `docent doctor` 가 "권한 창 대기 중"으로 보고한다(제한은 3장 6번).

## 7. 배포, 설치, 업데이트

설치 설계는 [ADR 0089](decisions/0089-install-and-distribution.md)(경로는 거기를 본다. Windows 경로는 다르다). 요약:

| 화면 | 받는 법 | 끝 상태 |
|---|---|---|
| macOS 앱 | `Vibecoder-Docent-<ver>-macos-universal.dmg` 를 응용 프로그램 폴더로 끌기 | 앱이 4747 서버에 붙고, 없으면 앱 안 `docent` 로 LaunchAgent 를 등록 |
| 터미널 | `curl -fsSL …/install.sh \| sh` (Windows 는 `install.ps1`) | `~/.local/bin/docent`, `docent setup` 이 서비스와 선택 키를 설정, 화면은 `docent tui` |
| 웹앱 | 따로 받지 않음. 서버가 내보냄 | `docent open`, Chrome 의 "앱 설치"로 독립 창, 휴대폰은 `docent mobile --enable` 뒤 홈 화면에 추가 |

- **대상:** `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `x86_64-pc-windows-msvc`. 리눅스는 musl 정적 빌드이고 TLS 는 rustls 다. 앱은 universal 하나다. Tauri 바이너리와 `Contents/MacOS/docent` 를 둘 다 `lipo` 로 합치고 DMG 를 만들기 전에 ad-hoc 서명한다. 마운트한 DMG 안에서 슬라이스와 서명을 확인한다.
- **버전과 릴리스 후보:** 버전 원천은 Cargo 작업공간 버전 하나다. CI 가 태그에서 `v` 를 뗀 전체 버전이 Cargo 버전과 같은지, 그리고 `tauri.conf.json`, 개발용 `package.json` 과도 같은지 검사한다. 후보 태그는 `v1.0.0-rc.N` 이고 GitHub 시험판(prerelease)으로 낸다. `docent --version` 은 `1.0.0-rc.N` 을 보이지만 `/api/health.version` 은 후보여도 `1.0.0` 이다(늘 `X.Y.Z`). `install.sh` 와 `install.ps1` 은 `DOCENT_VERSION`, `DOCENT_RELEASE_BASE` 로 덮어쓸 수 있고 릴리스 때 자기 버전을 박는다. 릴리스는 초안(draft)으로 만들고, 모든 자산과 `SHA256SUMS` 를 올린 뒤 공개한다. 1.0 이후의 0.x 릴리스는 latest=false 로 낸다.
- **시험판 업데이트 채널(ADR 0096):** 지금 버전(`RELEASE`, 전체 버전)이 시험판이면 업데이트 확인은 시험판 포함 최신 릴리스를 고르고, 정식이면 `releases/latest` 만 본다. 현재 버전은 어디서나 전체 버전으로 넘기고, 설치 뒤 새 서버 확인은 `/api/health.release` 가 있으면 그것으로, 없으면 `version` 으로 맞댄다. `/api/health.version`(`X.Y.Z`)과 `docent doctor` 의 서버 버전 맞대기는 그대로다.
- **서버 업데이트:** 우리 plist 는 `AbandonProcessGroup` 을 true 로 둔다. 교체 스크립트는 `setsid(2)` 호출로 새 세션(서버의 프로세스 그룹 밖)에서 돈다. `POST /api/update` 는 스크립트가 시작되기 전에 200 으로 답하고, DMG 방식에서도 `restart: "supervisor"` 를 담는다(바뀌지 않은 웹 화면은 `supervisor` 와 `respawn` 만 안다). `docent update` 는 0.x 처럼 그 뒤 `/api/health` 가 새 버전을 보고할 때까지 최대 300초 기다린다. 서버 실행 파일이 `.app` 안에 있으면 1분마다 시작 때 잡아 둔 경로를 확인한다(업데이트 중에는 건너뜀). 파일이 아직 있으면 아무것도 하지 않는다. 없으면 지금 경로를 읽고(macOS `proc_pidpath`), `.Trash` 아래이면 같은 실행 파일을 가리키는 자기 정의 파일을 지우고 자기 에이전트를 내리고 끝낸다. 아니면 30초 뒤 한 번 더 보고, 그래도 없으면 같은 실행 파일을 가리키는 자기 정의 파일을 지우고 자기 에이전트를 내리고 끝낸다.

  | 행 | 서버 바이너리 | 트리거 | 동작 |
  |---|---|---|---|
  | 1 | `.app` 안 | 앱 메뉴, 웹, 텔레그램, `docent update` | DMG 교체. 서비스를 멈췄다가 다시 켜고 health 를 확인한다 |
  | 2 | `~/.local/bin`(Windows 는 해당 폴더)의 실제 파일 | 웹, 텔레그램, `docent update` | `self_replace` 뒤 감독자에게 종료를 맡기거나 `docent __respawn --wait-pid` 로 되살린다 |
  | 3 | `~/.local/bin` 의 실제 파일 | 앱 메뉴 | 앱만 바꾼다. 서비스 멈춤과 켬, 버전 확인은 건너뛴다 |

  `canInstall` 규칙: `current_exe()` 를 정규화한다. `.app` 안이면(DMG 방식) `.app` 의 부모 폴더에 쓸 수 있고, `/Volumes` 나 AppTranslocation 아래가 아니며, 릴리스에 universal DMG 가 있을 때만 true 다. 단독 바이너리는 cargo `target/` 안이 아니고(시험용 환경변수가 있을 때만 예외) 그 폴더에 쓸 수 있을 때만 true 다. 시작할 때 정규화한 실행 파일 경로를 잡아 둔다(Linux 의 `/proc/self/exe (deleted)` 대비). `GET/POST /api/update` 의 응답 모양은 유지하고 `app` 자산 이름만 `Vibecoder-Docent-<ver>-macos-universal.dmg` 로 바꾼다.
- **macOS 앱 교체 순서:**
  - 행 1 (번호는 단계):
    1. DMG 받기. 2. sha256 확인. 3. `hdiutil attach -nobrowse -readonly -mountpoint <work>/mnt`. 4. 새 앱의 서명과 번들 id 와 버전 확인, 스크립트를 번들 밖으로 복사해 `setsid(2)` 호출로 새 세션에서 실행. 5. `launchctl bootout`(서비스가 없으면 서버 pid 에 SIGTERM). 6. 앱과 서버 pid 끝나길 기다림(30초 뒤에도 안 끝나면 변경 없이 중단. 0.x 와 같다, `app/desktop/updater.cjs:148-156`, 상수는 `:19`). 7. 백업. 8. `ditto`, `codesign --verify --deep --strict`, 격리 속성 제거. 9. `launchctl bootstrap`(서비스가 없으면 `docent start`). 10. `/api/health` 가 새 버전을 답할 때까지 기다림. 11. 앱이 열려 있었을 때만 다시 열기.
  - 행 3: 1~4 는 같다. 서비스 단계(5, 9)와 10 의 버전 확인은 건너뛰고, 앱 종료만 기다린 뒤 7, 8, 11 을 한다.
  - 앱 메뉴가 아닌 트리거: 앱이 열려 있으면 기억해 두고 번들 id 로 앱 pid 를 찾아 SIGTERM 을 보낸다(Apple Events 와 `osascript` 는 쓰지 않는다). 끝에서 다시 연다.
  - 어느 단계가 실패해도 백업을 되돌린다. 행 1 은 옛 앱을 다시 bootstrap 하고(서비스가 없던 서버면 `docent start`), 행 3 은 앱만 되돌린다. DMG 는 항상 detach 한다. `tauri-plugin-updater` 는 서명 키와 매니페스트가 새로 필요해서 쓰지 않는다.
- **npm 은 끝낸다.** 밖에 배포한 적이 없으므로 다리 릴리스는 없다.
- **운영 서버 옮기기:** 맥미니와 맥북에 설치 명령으로 `~/.local/bin/docent` 를 깔고 `~/SERVICES/docent/run.sh` 의 `docent` 가 그것을 가리키게 한다. `run.sh` 는 `DOCENT_SUPERVISED=1` 과 `DOCENT_SERVICE_LABEL=ai.docent` 를 export 한다. `jev-env`, `telegram-env`, launchd 작업 이름(`ai.docent`)은 그대로다. 맥북 앱은 DMG 로 바꾼다. 옮기기 전에 `~/.docent` 를 백업한다. 1.0.0 태그 뒤 소유자 기기는 설치 명령으로 한 번 다시 설치한다.

## 8. 순서

big bang 이므로 1.0 은 한 번에 나오지만, 브랜치 `rust` 안에서는 아래 순서로 쌓고 단계마다 시험이 초록이어야 다음으로 간다.

| 단계 | 어디서 | 끝났다고 보는 기준 |
|---|---|---|
| P0 계약 고정 | main(0.x) | 골든 자료 생성 스크립트와 `tests/golden/`(JS 의미론, Antigravity fixture DB 포함, 합성 자료), `docent serve` 와 `DOCENT_BIN` 을 `omp-fixture`, `doctor`, `server-process`, `telegram-server`, `update`, `check-design` 에 배선(Node 포장 스크립트로 먼저 증명), `DOCENT_NO_KEYRING=1` 을 `tests/omp-fixture.mjs`, `tests/server-process.test.mjs`, `tests/doctor.test.mjs`, `scripts/check-design.mjs` 에 설정, `herdr-launch` 는 가짜 herdr 를 쓰는 CLI 바깥 시험(`DOCENT_NO_KEYRING=1` 설정)을 새로 더함, 시험 53개의 운명표(바뀌는 단언 포함), 빈 라우트와 라이브를 채운 새 바깥 시험, `scripts/parity-diff.mjs`(파일 방식과 HTTP 방식), 질문 도구 표본 전부와 모르는 모양 대체 동작과 경고를 0.x main 에 먼저 넣음, 0.x Node 서버를 상대로 한 Tauri 점검(macOS 14.5 IPSW 로 만든 VM 에서. 화면 불러오기, 설명 스트림, 라이브 스트림, 서비스 워커, 클립보드, 테마, 한글 IME, window-open 처리, Electron PiP 노출 확인, 키체인 읽기의 비대화형 가능 여부), 상주 메모리 기준값(Node 서버, Electron 앱, 평소 한 시간 뒤의 omp 자식들), JS 가 골든을 통과 |
| P1 core 와 전사 | `rust` | 골든 전사와 근거 키가 바이트까지 같음, 질문 도구 골든 통과, parity-diff 파일 방식 전사 불일치 0건(맥미니와 맥북 둘 다. 예외는 원인과 함께 목록으로) |
| P2 서버 | `rust` | 바깥 HTTP 시험 전부 통과(설명, 중단, 바로잡기, 대기, 라이브, peers, 가드), 0.x 의 `~/.docent` 복사본으로 실행해 기록과 근거 링크가 열림. parity-diff HTTP 방식에서 `/api/sessions`(`open`, `herdr` 제외)와 전사 sha256 이 같고 모든 인용의 `available` 이 같음. 섞인 peers 가 양방향으로 동작(Node 0.38 과 omp-fixture 의 Rust: 목록, 전사, 라이브, 근거). 왕복 확인(1.0 이 쓴 파일을 0.38.4 가 읽음). 세션 맡기와 사건 흐름 이음매(10장). 단계 끝까지 초록이 안 되는 모듈은 0.x 구조를 그대로 옮기고 이음매는 2.0 에 남긴다 |
| P3 봇, 업데이트, CLI | `rust` | `telegram-server`, `doctor`, `server-process`, `update` 시험, 가짜 Telegram 으로 메뉴와 카드, `service`, `setup`, `secret`, `uninstall`. 재시작해도 따라가던 텔레그램 세션이 유지됨. 업데이트 뒤 서비스가 비밀값을 그대로 갖거나 못 가진 이유를 보고함. 60초 멈추는 가짜 저장소로 준비 완료 줄이 2초 안에 나오고, 늦은 답이 Jev 와 봇을 켜고, 그 뒤 도착하는 AI 글 카드가 `by: "jev"` 를 가짐(키 없는 모드는 `by: "turn"`) |
| P4 터미널 | `rust` | 다시 쓴 터미널 시험(첫 골든은 `DIFFERENTIAL_CASES`), 한글 IME 커서, Herdr 상태 보고 |
| P5 macOS 앱 | `rust` | 4747 서버 붙기와 LaunchAgent 등록(`com.vibecoder.docent` 가 등록돼 있고 다른 `.app/Contents/MacOS/docent` 를 가리킬 때만 다시 등록. 번들 밖 서비스나 다른 라벨은 건드리지 않으며, `~/.local/bin` 서비스가 있을 때 앱을 열어도 서비스 정의가 그대로), 붙을 조건은 `app` 이 `vibecoder-docent` 이고 `version` 이 `X.Y.Z` 인 것(버전이 달라도 붙고 메뉴가 차이를 보인다), 메뉴, 창 보안 규칙(3장 12번)이 지켜지고 페이지에서 `window.__TAURI__` 가 undefined, DMG 업데이트 뒤 앱이 열려 있든 닫혀 있든 사용자 조작 없이 `/api/health` 가 새 버전을 보고, 화면 검사 19개, macOS 14.5 IPSW 로 만든 VM 에서 실행 |
| P6 배포 | `rust` → main | CI(맥, 리눅스, 윈도) 초록. 설치 잡: 지원하는 가장 오래된 배포판 컨테이너에서 `install.sh`, `windows-latest` 에서 `install.ps1`, 각각 `--version`, `setup --yes`, `doctor --json`, `uninstall`. 빈 사용자 계정에서 브라우저로 받은 DMG(격리 속성 있음)와 붙여 넣은 한 줄 설치로 처음부터 깔아 보고, `~/Documents` 아래 세션 하나와 업데이트 한 번을 포함하며, 설명 하나가 서비스에서 끝까지 완료됨(health 만이 아니라). 0.99.0 으로 찍은 빌드에서 `DOCENT_UPDATE_API` 로 빌드 산출물 자기 업데이트 시험. 릴리스 후보 `v1.0.0-rc.N` 먼저. 소유자 기기를 옮기기 전 `~/.docent` 백업, 되돌리기 확인(0.38.4 가 같은 `~/.docent` 로 시작), 맥미니와 맥북을 1.0 으로 옮겨 하루 운영(맥미니에서 업데이트 한 번 뒤 4747 을 듣는 프로세스가 정확히 하나이고 그 pid 가 `launchctl print gui/<uid>/ai.docent` 의 pid 와 같음), INSTALL-AGENT.md 를 1.0 `doctor --json` 에 맞게 고침, 상주 메모리를 다시 재서 변경 기록에 둘 다 적음, 1.0.0 태그 뒤 소유자 기기 재설치. 릴리스 노트 첫 줄이 0.x 사용자에게 옮기는 법을 알림 |

P5 문 결과와 한계는 [P5 문 결과](rust-p5-macos.md) 에 있다.

0.x 에 고침이 들어오면 같은 날 골든 자료를 더하고 `rust` 브랜치에 같은 고침을 넣는다.

## 9. 정해진 것 (2026-12-02)

1. macOS 앱은 4747 서버를 쓴다. 앱을 닫아도 서버는 돈다.
2. macOS 최소 버전은 14.5 다(`light-dark()`).
3. macOS 앱에는 작은 창(PiP)이 없다. PiP 는 Chrome 에서 쓴다.
4. 비밀값은 환경변수가 먼저, 그다음 OS 비밀 저장소다. 읽기 실패는 "키 없음"이다.
5. 릴리스 후보는 `v1.0.0-rc.N` 시험판이고, 릴리스는 초안으로 만들어 자산을 다 올린 뒤 공개한다.
6. 터미널 화면의 Markdown 모양은 달라져도 된다.
7. npm 배포는 1.0 에서 끝낸다.
8. 남은 결정: Apple Developer ID 서명과 공증은 미룬다. 지금은 ad-hoc 서명이라 다른 사람은 첫 실행 때 Gatekeeper 에서 "그래도 열기"를 눌러야 하고, 업데이트마다 키체인 접근을 다시 승인해야 하며, 폴더 권한 창이 업데이트마다 다시 뜰 수 있다. Developer ID 를 사면 셋 다 줄어든다(ADR 0089 2절).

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

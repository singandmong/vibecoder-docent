# 0088 — Rust 로 다시 쓰기 (1.0)

Date: 2026-12-02
Status: Accepted (주인 결정 2026-12-02: 전부 Rust, 서버와 CLI와 텔레그램과 터미널과 macOS 앱, 별도 브랜치에서 한 번에 옮긴 뒤 1.0 으로 교체. 열린 질문 넷의 답은 아래 7~10). 실행 계획은 [Rust 전환 계획](../rust-rewrite-plan.md), 설치는 [0089](0089-install-and-distribution.md), 다음 단계는 [0090](0090-hire-a-docent-per-session.md).

## 문제

도슨트는 Node 서버(약 11,600줄), 손으로 쓴 웹 화면(`index.html` 3,071줄 + React/Streamdown 번들), pi-tui 터미널, Electron macOS 앱으로 되어 있다. 설치에 Node 22.19 이상과 npm 이 필요하고, 상시 서버와 Electron 앱이 메모리를 많이 쓰며(얼마나 줄지는 P0 와 P6 에서 상주 메모리를 재서 확인한다), 업데이트가 `npm install -g` 에 묶여 있다.

## 결정

1. **Cargo 작업공간 하나, 실행 파일 하나.** `docent` 바이너리가 서버, CLI 하위 명령, 터미널 화면(`docent tui`)을 모두 맡는다. macOS 앱은 Tauri 2 로 같은 작업공간에서 만든다.
2. **웹 화면은 그대로 둔다.** `index.html`, React/Streamdown 번들, PWA 파일은 지금 모양 그대로 Rust 서버가 내장해서 내보낸다. 예외는 0.x main 에 먼저 들어간 고침뿐이다(예: 모르는 질문 모양의 대체 카드). 웹 화면을 Rust 쪽에서 따로 고치지 않는다. 번들을 다시 만들 때만 Node 와 esbuild 가 필요하다. 브라우저가 쓰는 JS 모듈 넷(`conversations`, `session-view`, `transport`, `session-client`)은 JS 로 남고, 같은 규칙의 Rust 구현과는 공용 골든 벡터로 어긋남을 막는다. JS 의 문자열, 숫자, 정렬 의미는 `docent-core::js` 한 모듈이 맡는다([계획 3절](../rust-rewrite-plan.md)).
3. **바깥 계약은 바꾸지 않는다.**
   - HTTP 경로, SSE 와 NDJSON 줄 모양, 보안 가드, `/api/health`, 서버 준비 줄(`docent: http://…/`).
   - `~/.docent` 의 `learning.json`, `config.json`, `telegram.json`, `telegram-pair.json`, 옛 `questions.jsonl` 의 모양. 1.0 은 0.x 의 파일을 그대로 읽고 쓴다.
   - 전사 markdown 과 근거 키(`docent-source` 의 key, hash, length 와 `[ref:s_…]`)는 바이트까지 같게 만든다. `hash` 는 본문 UTF-8 의 sha256 이고, `version` 은 sha256(JSON.stringify(원본)), `key` 는 sha256(JSON.stringify([identity, version, occurrence])) 이다. JS 의 직렬화와 문자열 규칙은 [계획 3절](../rust-rewrite-plan.md)을 따른다. 0.x 와 1.0 이 섞인 peers 와 저장된 근거 링크가 그대로 동작해야 한다.
4. **계약을 먼저 고정하고 옮긴다.** 0.x(main)에서 골든 자료와 바깥에서 서버를 띄우는 시험을 먼저 만든다. Rust 는 그 시험을 통과해야 한다. 옮기는 동안 main 에 들어간 고침은 골든 자료를 하나 더해서 함께 옮긴다.
5. **질문 도구는 어느 모양이든 빠뜨리지 않는다.** 호스트마다 질문 도구(omp `ask` 의 `questions[]` 와 HTML 폼, Claude `AskUserQuestion`, Codex `request_user_input`, Gemini `ask_user`, Antigravity `ask_question`)의 실제 기록을 골든 자료로 둔다. 모르는 모양이 와도 질문 카드 하나는 만들고(폼 글 전체를 질문으로), 이름이 질문 도구인데 질문을 하나도 못 읽으면 경고를 남긴다. omp 19 의 HTML 폼을 0.x 가 놓친 일이 다시 생기지 않게 한다. 이 대체 카드는 0.x main 에 먼저 넣고 골든 자료와 함께 옮긴다.
6. **배포는 대상별 실행 파일과 macOS 앱(DMG).** npm 패키지와 `npm install -g` 업데이트는 1.0 에서 끝낸다. 밖에 배포해 쓴 사람이 아직 없으므로 0.x 에서 넘어오는 다리 릴리스는 만들지 않고, 운영 중인 맥미니와 맥북만 손으로 옮긴다. 설치 경로는 [0089](0089-install-and-distribution.md).
7. **macOS 앱은 4747 서버를 쓴다.** 앱은 화면일 뿐이고 서버를 품지 않는다. 떠 있는 4747 서버가 있으면 붙고, 없으면 앱 안의 `docent` 로 백그라운드 서비스를 켠 뒤 붙는다. 앱을 닫아도 서버와 텔레그램 봇은 계속 돈다.
   - 1.0 앱에는 PiP 작은 창이 없다. PiP 버튼은 Document PiP 를 못 쓰는 브라우저와 같은 안내를 보이고, 앱 메뉴의 "브라우저에서 열기"로 브라우저에서 PiP 를 쓴다.
8. **macOS 14.5 이상.** 웹 화면이 쓰는 `light-dark()` 를 WKWebView 가 지원하는 버전이다.
9. **터미널 화면은 달라져도 된다.** Markdown 표와 목록 모양은 고른 Markdown 파서의 결과를 따른다. 지킬 것은 한글 폭, IME 커서, 한글 옆 강조, 마우스와 Herdr 동작이다.
10. **기본 기능 먼저.** 1.0 은 0.38 의 기능을 그대로 옮기는 데서 멈춘다. 세션마다 도슨트를 고용하는 봇(2.0, [0090](0090-hire-a-docent-per-session.md))이 올라설 이음매만 만들어 둔다.

## 하지 않는 것

- 웹 화면을 Rust 웹 프레임워크(Leptos, Dioxus)나 WASM 으로 다시 쓰기. Streamdown 과 한글 강조 처리를 대신할 것이 없다.
- 0.x 와 1.0 을 오래 함께 유지하기. 1.0 이 나오면 0.x 는 보안 고침만 받는다.
- 1.0 에서 기능 더하기. 옮기는 동안 새 기능은 받지 않는다.

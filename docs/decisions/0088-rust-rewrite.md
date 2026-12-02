# 0088 — Rust 로 다시 쓰기 (1.0)

Date: 2026-12-02
Status: Proposed (주인 요청 2026-12-02: 전부 Rust, 서버와 CLI와 텔레그램과 터미널과 macOS 앱, 별도 브랜치에서 한 번에 옮긴 뒤 1.0 으로 교체). 실행 계획은 [Rust 전환 계획](../rust-rewrite-plan.md).

## 문제

도슨트는 Node 서버(약 11,600줄), 손으로 쓴 웹 화면(`index.html` 3,071줄 + React/Streamdown 번들), pi-tui 터미널, Electron macOS 앱으로 되어 있다. 설치에 Node 22.19 이상과 npm 이 필요하고, 상시 서버와 Electron 앱이 메모리를 많이 쓰며, 업데이트가 `npm install -g` 에 묶여 있다.

## 결정

1. **Cargo 작업공간 하나, 실행 파일 하나.** `docent` 바이너리가 서버, CLI 하위 명령, 터미널 화면(`docent tui`)을 모두 맡는다. macOS 앱은 Tauri 2 로 같은 작업공간에서 만든다.
2. **웹 화면은 그대로 둔다.** `index.html`, React/Streamdown 번들, PWA 파일은 지금 모양 그대로 Rust 서버가 내장해서 내보낸다. 번들을 다시 만들 때만 Node 와 esbuild 가 필요하다. 브라우저가 쓰는 JS 모듈 넷(`conversations`, `session-view`, `transport`, `session-client`)은 JS 로 남고, 같은 규칙의 Rust 구현과는 공용 골든 벡터로 어긋남을 막는다.
3. **바깥 계약은 바꾸지 않는다.**
   - HTTP 경로, SSE 와 NDJSON 줄 모양, 보안 가드, `/api/health`, 서버 준비 줄(`docent: http://…/`).
   - `~/.docent` 의 `learning.json`, `config.json`, `telegram.json`, `telegram-pair.json` 의 모양. 1.0 은 0.x 의 파일을 그대로 읽고 쓴다.
   - 전사 markdown 과 근거 키(`docent-source` 의 key, hash, length 와 `[ref:s_…]`)는 바이트까지 같게 만든다. 0.x 와 1.0 이 섞인 peers 와 저장된 근거 링크가 그대로 동작해야 한다.
4. **계약을 먼저 고정하고 옮긴다.** 0.x(main)에서 골든 자료와 바깥에서 서버를 띄우는 시험을 먼저 만든다. Rust 는 그 시험을 통과해야 한다. 옮기는 동안 main 에 들어간 고침은 골든 자료를 하나 더해서 함께 옮긴다.
5. **질문 도구는 어느 모양이든 빠뜨리지 않는다.** 호스트마다 질문 도구(omp `ask` 의 `questions[]` 와 HTML 폼, Claude `AskUserQuestion`, Codex `request_user_input`, Gemini `ask_user`, Antigravity `ask_question`)의 실제 기록을 골든 자료로 둔다. 모르는 모양이 와도 질문 카드 하나는 만들고(폼 글 전체를 질문으로), 이름이 질문 도구인데 질문을 하나도 못 읽으면 경고를 남긴다. omp 19 의 HTML 폼을 0.x 가 놓친 일이 다시 생기지 않게 한다.
6. **배포는 대상별 실행 파일과 macOS 앱.** npm 패키지와 `npm install -g` 업데이트는 1.0 에서 끝난다. 0.x 사용자를 1.0 으로 넘기는 다리 릴리스(0.39)를 하나 낸다.

## 하지 않는 것

- 웹 화면을 Rust 웹 프레임워크(Leptos, Dioxus)나 WASM 으로 다시 쓰기. Streamdown 과 한글 강조 처리를 대신할 것이 없다.
- 0.x 와 1.0 을 오래 함께 유지하기. 1.0 이 나오면 0.x 는 다리 릴리스와 보안 고침만 받는다.
- 1.0 에서 기능 더하기. 옮기는 동안 새 기능은 받지 않는다.

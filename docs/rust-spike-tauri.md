# P0 Tauri 점검 결과 (2026-12-03)

[계획](rust-rewrite-plan.md) 8장 P0 의 Tauri 점검이다. Tauri 2 창(WKWebView)을 0.x Node 서버(0.38.4)에 붙여 macOS 14.5 에서 돌려 봤다. 시제품은 저장소에 넣지 않았다.

- 환경: tart VM 하나(macOS 14.5 23F79, WebKit 19618.2.12.11.6 = Safari 17.5, RAM 4GB). `tauri` 2.13.0, `wry` 0.58.2, `keyring` 3.6.3, rustc 1.94.1. 서버는 VM 안 Node 22, 가짜 omp.
- 한계: 개발 빌드, ad-hoc 서명, Gatekeeper 와 공증 없음. 자동 확인을 위해 VM 의 SIP 를 끄고 `/bin/bash` 에 화면 녹화, 손쉬운 사용 권한을 줬다. 시제품 A 에는 결과 보고용 IPC 가 있다(3장 12번 위반, 점검 전용). B 에는 없다.

| 점검 | 결과 | 비고 |
|---|---|---|
| `/api/health` 확인 뒤 화면 불러오기, `__DOCENT_VERSION__` 치환 | 통과 | |
| 설명 스트림(`/api/ask` NDJSON) | 통과 | delta 줄이 차례로 도착 |
| 라이브 스트림(`/api/live`) | 통과 | `: jev=` 다음 hello |
| 서비스 워커 등록 | 통과 | |
| 테마 `light-dark()`, `prefers-color-scheme` | 통과 | `defaults write -g AppleInterfaceStyle` 만으로는 떠 있는 앱에 변경 사건이 오지 않는다. 시스템 설정의 모양 바꾸기로는 따라간다 |
| 클립보드 | 클릭할 때만 | 사용자 클릭 없이는 거절, 실제 클릭으로는 읽기와 쓰기 모두 됨 |
| 한글 IME(2벌식) | 통과 | HID 수준 키 입력으로 질문 칸에 `한글`, 커서 2. 조합 중 Enter 처리(`app/index.html` 의 조합 가드)는 손으로 확인해야 한다 |
| window-open | 통과 | 같은 출처는 새 앱 창, https 는 기본 브라우저, http, `file:`, 자격 증명, 다른 포트, 다른 출처 이동은 막힘. 사용자 동작 없이도 창이 열리므로 `on_new_window` 가 유일한 방어선이다 |
| `documentPictureInPicture` | 없음(예상대로) | |
| `window.__TAURI__` | undefined | 단 capability 가 없어도 `__TAURI_INTERNALS__` 와 `isTauri` 는 페이지에 보인다. 원격 출처의 명령 호출은 모두 거절됐다 |
| 키체인 비대화형 읽기 | **실패** | LaunchAgent 에서 `security add-generic-password` 는 묻지 않고 저장된다. 다른 ad-hoc 서명 실행 파일이 읽으면 로그인 키체인 암호 창이 떠서 멈춘다(`-T` 를 줘도 같다). 자기가 만든 항목은 묻지 않고 읽는다 |

## 0.x Electron 앱의 PiP

0.x 앱과 같은 Electron 44.5.1(Chromium 152), `contextIsolation`과 `sandbox` 를 켠 창에서 루프백 페이지가 `documentPictureInPicture` 를 노출한다. 1.0 macOS 앱은 이 동작을 잃으므로 1.0 변경 기록에 적는다(계획 6장).

## 다음 단계에 주는 것

- **비밀값(P3):** 계획 6장의 순서(환경변수 먼저, 저장소는 막힘 없이 답할 때만, 5초 뒤 "키 없음"으로 계속)가 필요하다는 것이 확인됐다. 서버가 직접 만든 항목은 묻지 않고 읽으므로 `docent secret set` 은 서버와 같은 실행 파일로 저장해야 한다. 업데이트로 코드 해시가 바뀐 뒤와 Developer ID 서명 실행 파일의 동작은 확인하지 못했다.
- **앱 창 보안(P5):** 합격 기준 `window.__TAURI__` undefined 는 지켜지지만 `__TAURI_INTERNALS__` 는 남는다. 명령이 모두 거절되는지를 P5 시험에 더한다.
- **health 확인:** 붙기 전 확인은 HTTP 클라이언트로 한다. 직접 쓴 HTTP/1.1 요청은 chunked 응답에서 깨졌다.
- 외부 링크는 기본 브라우저를 띄운다(VM 에서는 Safari).

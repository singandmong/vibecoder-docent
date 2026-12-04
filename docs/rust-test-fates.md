# 시험 운명표 (Rust 1.0)

`docs/rust-rewrite-plan.md` 5장을 따른다. 대상은 `tests/*.test.mjs` 53개 파일, 도우미 2개, P0 에서 더한 `tests/herdr-cli.test.mjs` 다. 섞인 파일은 부분별로 줄을 나눴다.

## 1. 파일별 운명

| 파일 | 운명 | 1.0 에서 무엇이 대신하나 | 근거(계획 절) |
|---|---|---|---|
| `antigravity.test.mjs` | 골든 | `tests/golden/antigravity/` (fixture DB 를 만드는 스크립트로 만든 합성 자료). JS 와 Rust 가 같은 파일을 읽는다 | 5.4 |
| `ask-module.test.mjs` | cargo test 로 옮기기 | `docent-core` 의 ask 모듈 시험(가짜 러너, 임시 `DOCENT_HOME`). 질문 도구 부분만 골든으로 뺄 수 있다 | 5.1, 5.4 |
| `ask.test.mjs` | 그대로 | `DOCENT_BIN serve` 로 서버를 띄우는 바깥 시험. 파일은 그대로 | 5.1 |
| `capacity.test.mjs` | cargo test 로 옮기기 | `capacity` 의 단위 시험 | 5.4 |
| `catalog.test.mjs` | cargo test 로 옮기기 | 세션 목록과 어댑터 조합 시험. 어댑터 출력은 전사 골든이 따로 지키고, 목록 조합은 cargo test 가 지킨다 | 5.4 |
| `conversations.test.mjs` | 골든 | `tests/golden/conversations/*.json` | 5.4 |
| `depth.test.mjs` | cargo test 로 옮기기 | `depth` 결정기의 단위 시험(취소 오류 포함) | 5.4 |
| `dialogue.test.mjs` | cargo test 로 옮기기 | `dialogue` 의 카드와 포커스 파서 시험 | 5.4 |
| `doctor.test.mjs` | 그대로 | `DOCENT_BIN doctor` 로 실행하는 바깥 시험. 기대값 변경은 2장 참고 | 5.1, 5.2 |
| `evidence.test.mjs` | 골든 | `tests/golden/evidence/*.json` (근거 키와 인용) | 5.4 |
| `herdr-cli.test.mjs` | 그대로 | P0 에서 더한 바깥 시험. 가짜 herdr 를 상대로 `DOCENT_BIN herdr --split ...` 를 실행한다. 새 파일이고 1.0 에서도 그대로 쓴다 | 5.1 |
| `herdr-launch.test.mjs` | cargo test 로 옮기기 | `docent-cli` 의 herdr 시작 단위 시험. 같은 동작은 `herdr-cli.test.mjs` 바깥 시험이 CLI 로 지킨다 | 5.1 |
| `herdr-workspaces.test.mjs` | cargo test 로 옮기기 | herdr 작업공간 매핑, 캐시, 정렬의 단위 시험(가짜 herdr 실행기). 정렬 골든을 쓰면 한글, 영문, 숫자만 쓴다 | 5.4 |
| `learning.test.mjs` | cargo test 로 옮기기 | `learning` 저장소의 단위 시험(임시 `DOCENT_HOME`). GET/PATCH 라우트는 새 바깥 시험이 지킨다 | 5.3 |
| `live-share.test.mjs` | cargo test 로 옮기기 | 공유 세션 목록 시험 | 5.4 |
| `live.test.mjs` | 골든 | `tests/golden/live/` (재생과 차례 끝). 파일 감시와 구독 시험은 새 라이브 바깥 시험이 지킨다 | 5.3, 5.4 |
| `mac-updater.test.mjs` | 다시 쓰기 | Tauri 판 업데이트 시험. zip 이 아니라 DMG 를 대상으로 하고 5.7 의 교체 순서(마운트, 서명 확인, 백업, `ditto`)를 시험한다 | 5.5, 7장 |
| `markdown-remark.test.mjs` | 그대로 | 브라우저용 JS 모듈이 그대로 남으므로 시험도 그대로 `node --test` 로 돈다. 터미널 쪽 같은 규칙은 `terminal-markdown` 골든이 지킨다 | 5.1, 3장 웹 화면 |
| `models.test.mjs` | 그대로 | `DOCENT_BIN serve` 바깥 시험 | 5.1 |
| `omp-bin.test.mjs` | 폐기 | `process.execPath` 로 node 를 앞세우는 0.x 전용 규칙이다. Rust 는 `OMP_BIN` 을 바로 실행하므로 대신할 것이 필요 없다. 실행 경로 확인은 cargo test 의 omp 실행 시험에 포함 | 5.2 |
| `peers-settings.test.mjs` | 그대로 | `DOCENT_BIN serve` 바깥 시험 | 5.1 |
| `peers.test.mjs` | cargo test 로 옮기기 | `peers` 정리, 상태 확인, 탐색의 단위 시험(가짜 http 서버) | 5.4 |
| `records.test.mjs` | cargo test 로 옮기기 | 기록 저장소의 단위 시험 | 5.4 |
| `repo.test.mjs` | cargo test 로 옮기기 | git 위치와 저장소 이름 시험(임시 git 폴더) | 5.4 |
| `server-guards.test.mjs` | 그대로 | `DOCENT_BIN serve` 바깥 시험 | 5.1 |
| `server-process.test.mjs` | 그대로 | `DOCENT_BIN serve` 로 서버 시작과 종료를 보는 바깥 시험. `DOCENT_NO_KEYRING=1` 설정 | 5.1 |
| `session-client.test.mjs` | 그대로 | 브라우저용 JS 모듈(`session-client`, `transport`)이 그대로 남으므로 시험도 그대로 | 5.1, 3장 웹 화면 |
| `session-file.test.mjs` | cargo test 로 옮기기 | 세션 파일 읽기와 따라가기 시험(임시 파일) | 5.4 |
| `session-open.test.mjs` | cargo test 로 옮기기 | 열린 세션 파일 판정 시험. Windows 에는 열림 상태가 없다 | 5.4, 6장 Windows |
| `session-place.test.mjs` | 골든 | `tests/golden/session-place/*.json` | 5.4 |
| `session-prefs.test.mjs (14, 28, 46줄 시험 3개)` | cargo test 로 옮기기 | 저장소 함수의 단위 시험. 이름과 고정 핀의 정리 규칙 | 5.4 |
| `session-prefs.test.mjs (57줄 HTTP 시험 1개)` | 그대로 | `DOCENT_BIN serve` 로 `GET/POST /api/session-prefs` 를 시험 | 5.1 |
| `session-recent.test.mjs` | 골든 | `tests/golden/session-recent/*.json` (`firstSentence`, `recentLine`) | 5.4 |
| `session-view.test.mjs` | 골든 | `tests/golden/session-view/*.json` | 5.4 |
| `slots.test.mjs` | 골든 | `tests/golden/slots/*.json` | 5.4 |
| `ssh-aliases.test.mjs` | cargo test 로 옮기기 | ssh 별칭과 제공자 판정 시험 | 5.4 |
| `telegram-api.test.mjs` | cargo test 로 옮기기 | Telegram API 래퍼와 토큰 가림, 원자적 쓰기 시험 | 5.4 |
| `telegram-bot.test.mjs` | 다시 쓰기 | 가짜 Telegram 서버를 띄우는 바깥 시험으로 다시 쓴다(81개). 주입된 `h.ports` 에 기대던 부분은 HTTP 로 옮긴다 | 5.5 |
| `telegram-format.test.mjs` | 골든 | `tests/golden/telegram-format/*.json` | 5.4 |
| `telegram-server.test.mjs` | 그대로 | `DOCENT_BIN serve` 바깥 시험. 기대값 변경은 2장 참고 | 5.1, 5.2 |
| `terminal-herdr.test.mjs` | cargo test 로 옮기기 | herdr 보고기와 재개 명령 단위 시험 | 5.4 |
| `terminal-markdown.test.mjs` | 골든 | `tests/golden/terminal-markdown/` . P4 의 첫 골든은 이 파일의 `DIFFERENTIAL_CASES` 다 | 6장 터미널 |
| `terminal-mouse.test.mjs` | cargo test 로 옮기기 | SGR 마우스와 선택 범위의 단위 시험. 입력 해석기는 0.x 와 같게 옮긴다 | 6장 터미널 |
| `terminal-select.test.mjs` | cargo test 로 옮기기 | 줄 편집, 초안 배치, 필터, 스크롤의 단위 시험 | 6장 터미널 |
| `terminal-status.test.mjs` | cargo test 로 옮기기 | 상태 줄과 폭 계산. 0.x 표와 다른 글자(상태 아이콘 포함)는 골든을 쓰기 전에 값을 정한다 | 6장 터미널 |
| `terminal.test.mjs` | 다시 쓰기 | 바이트 프레임 계약을 `vt100` 가상 화면이나 ratatui `TestBackend` 로 다시 쓴다(35개) | 5.5 |
| `transcript-claude.test.mjs` | 골든 | `tests/golden/transcript-claude/` | 5.4 |
| `transcript-codex.test.mjs` | 골든 | `tests/golden/transcript-codex/` | 5.4 |
| `transcript-gemini.test.mjs` | 골든 | `tests/golden/transcript-gemini/` | 5.4 |
| `transcript-omp.test.mjs` | 골든 | `tests/golden/transcript-omp/` | 5.4 |
| `transcript-pi.test.mjs` | 골든 | `tests/golden/transcript-pi/` | 5.4 |
| `transcript-scope.test.mjs` | 골든 | `tests/golden/transcript-scope/` (출처 범위) | 5.4 |
| `transcript.test.mjs` | 골든 | `tests/golden/transcript/` (전사 공통 근거 키) | 5.4 |
| `update.test.mjs (22줄 버전 비교)` | cargo test 로 옮기기 | 버전 비교 단위 시험. 홀수 태그는 새 버전이 아니다 | 5.4 |
| `update.test.mjs (31, 45줄 릴리스 확인과 설치)` | 다시 쓰기 | npm 이 아니라 자기 교체(`self_replace`)와 DMG 교체를 시험하는 cargo test 로 다시 쓴다. sha256, 주소 신뢰, 자산 이름 규칙은 유지 | 5.5, 7장 |
| `update.test.mjs (57줄 npm 접두 경로, 88줄 npmEnv)` | 폐기 | npm 전역 설치 판정과 npm 환경 변수 규칙은 1.0 에 없다. 대신 `canInstall` 규칙(7장)의 cargo test 가 설치 가능 판정을 지킨다 | 7장 |
| `update.test.mjs (70줄 HTTP 시험)` | 그대로 | `DOCENT_BIN serve` 바깥 시험. 기대값 변경은 2장 참고 | 5.1, 5.2 |
| `wiki.test.mjs` | cargo test 로 옮기기 | `extractInput`, `parseExtract`, `parseKeywords`, `wiki` 단위 시험. `wiki` 와 `wiki/extract` 라우트는 새 바깥 시험이 지킨다 | 5.3 |
| `omp-fixture.mjs` | 그대로 | 시험 도우미. `DOCENT_BIN` 이 있으면 `node app/server.mjs` 대신 그 실행 파일을 띄운다. P0 에서 이미 배선했다(`docentCommand`, `releaseAssetName`, `notInstallableReason`) | 5.1, 5.2 |
| `session-fixture.mjs` | cargo test 로 옮기기 | 전사 시험 도우미(`jsonl`, `sessionFixture`). 골든 생성 스크립트가 같은 합성 자료를 만들 때 쓴다. Rust 쪽에는 골든 JSON 읽기가 대신한다 | 5.4 |

`scripts/check-design.mjs` 는 시험 파일은 아니지만 서버 실행만 `DOCENT_BIN serve` 로 바꿔 그대로 쓴다(5.6). 웹 화면이 그대로이므로 19개 규칙이 그대로 통과해야 한다.

`mac-updater.test.mjs` 는 P5 에서 `crates/docent-server/tests/app_update.rs` 로 다시 썼다. 외부 도구(hdiutil, codesign, ditto, xattr, plutil, launchctl, open)는 가짜 셸 스크립트로, 프로세스와 시간은 가짜로 바꾼다. 8개의 대응: 이 CPU 의 신뢰할 zip 만(1) → 이 저장소의 sha256 이 있는 universal DMG 만(CPU 구분이 없어졌다), 다시 검사(2) → 정규화한 뒤 DMG 주소 검사, sha256 불일치 파일 삭제(3) → 불일치면 파일을 아예 쓰지 않음, 서명·번들 id·버전(4) → 마운트한 DMG 안의 앱에서 같은 세 가지와 실패 시 detach, 설치 대상(5) → `.app` 의 `canInstall` 표(부모 쓰기 불가, `/Volumes`, AppTranslocation, DMG 없음은 `crates/docent/tests/update_cli.rs` 가 번들 안 서버의 `/api/update` 로 본다), 셸 인용(6) → 폐기(셸 스크립트 대신 `docent __app-replace` 실행자가 인자 목록으로 도구를 부른다), 스크립트 순서(7) → 행 1·3 의 단계 순서, 실제 교체와 되돌리기(8) → 임시 `.app` 실제 파일로 교체 뒤 다시 열기가 실패하면 되돌림. 더한 것: 30초 대기 중단(변경 없음, 행 1 은 서비스 되살림), health 실패 되돌리기, 모든 실패에서 detach, `setsid` 새 세션, 행 3 의 launchctl 없음, 휴지통 감시.

### 운명별 행 수

| 운명 | 행 |
|---|---|
| 그대로 | 13 |
| 골든 | 17 |
| cargo test 로 옮기기 | 24 |
| 다시 쓰기 | 4 |
| 폐기 | 2 |

## 2. 1.0 에서 바뀌는 단언

줄 번호는 HEAD 에서 파일을 읽어 확인한 현재 값이다. 계획 5장 2번은 `telegram-server.test.mjs:234` 라고 적었지만 실제 줄은 235 다.

| 파일:줄 | 지금 단언 | 1.0 새 값 | 매개변수 |
|---|---|---|---|
| `tests/update.test.mjs:81` | `assert.match(info.reason, notInstallableReason())` (0.x 기본 `/npm 전역/`) | 1.0 의 설치 불가 문구(7장 `canInstall` 규칙에 맞춘 문구) | `DOCENT_NOT_INSTALLABLE_REASON` |
| `tests/telegram-server.test.mjs:235` | `assert.match(call.body.text, notInstallableReason())` | 위와 같은 1.0 문구 | `DOCENT_NOT_INSTALLABLE_REASON` |
| `tests/update.test.mjs:17` | `release()` 도우미의 자산 이름 `releaseAssetName(...)` (0.x `vibecoder-docent-<ver>.tgz`) | `docent-<ver>-<target>.tar.gz` 와 `Vibecoder-Docent-<ver>-macos-universal.dmg`(앱 자산) | `DOCENT_RELEASE_ASSET` |
| `tests/telegram-server.test.mjs:220` | 가짜 릴리스의 자산 이름과 내려받기 주소가 `releaseAssetName("99.0.0")` | 위와 같은 1.0 자산 이름 | `DOCENT_RELEASE_ASSET` |
| `tests/doctor.test.mjs:16-25` | `--json` 보고서의 `ok`, `omp`, `server`, `probe`, `jev`, `next` 만 본다. `node` 를 직접 단언하는 줄은 없다 | 1.0 `doctor --json` 은 `node` 키를 뺀다. 현재 단언은 그대로 통과해야 한다. 키가 빠졌음을 확인하는 단언은 새로 더하지 않는다. INSTALL-AGENT.md 는 P6 에서 고친다 | 없음 |
| `tests/doctor.test.mjs:36` | `assert.match(stdout, /docent --no-open/)` | 그대로 | 없음 |

### 계획이 적지 않은 다른 단언

`npm`, `tgz`, `zip`, Electron, `node ` 버전을 tests 에서 찾은 결과다. 아래는 1.0 에서 바뀌거나 시험째 사라진다.

| 파일:줄 | 내용 | 1.0 에서 |
|---|---|---|
| `tests/update.test.mjs:37` | 믿지 않는 주소 `https://evil.example/x.tgz` | 주소 신뢰 규칙은 같다. 이 시험은 다시 쓰므로(1장) 자산 이름을 `.tar.gz` 로 바꾼다 |
| `tests/update.test.mjs:49` | `installRelease({ url: ".../y.tgz", ..., run })` 가 `/sha256/` 로 거절 | 다시 쓴다. npm `run` 주입이 없고 `self_replace` 로 바뀐다 |
| `tests/update.test.mjs:52, 54` | `vibecoder-docent-0.30.0.tgz` 를 내려받아 npm 인자 끝이 `.tgz` | 폐기 후 다시 쓴다. npm 인자 단언이 사라진다 |
| `tests/update.test.mjs:57` | `installPrefix`(npm 전역 접두 경로) | 폐기. `canInstall` 규칙의 cargo test 가 대신한다 |
| `tests/update.test.mjs:70` | 시험 이름이 `not installed with npm -g` | 시험은 유지하고 이름만 1.0 문구로 고친다 |
| `tests/update.test.mjs:88-94` | `npmEnv` 가 텔레그램 토큰만 빼고 넘긴다 | 폐기. npm 을 쓰지 않는다 |
| `tests/mac-updater.test.mjs:19` | 가짜 릴리스 `tag_name: "v0.50.0"` 과 `.zip` 자산을 받는 `checkLatest` | 다시 쓰기. DMG 자산(`Vibecoder-Docent-<ver>-macos-universal.dmg`)과 universal 하나로 바뀐다(CPU 별 `arm64`, `x64` 구분이 사라진다) |
| `tests/mac-updater.test.mjs:29` | `Vibecoder-Docent-0.50.0-macos-arm64.zip` 이름과 `x64` 자산 거절 | 다시 쓰기. `.dmg`, `macos-universal` 이름으로 바꾼다 |
| `tests/telegram-bot.test.mjs:1269, 1272` | 주입한 이유 문구 `"npm 전역 설치가 아니라서 올릴 수 없어요"` 와 그것이 알림에 담김 | 문구는 이 시험이 직접 주입한 값이라 서버 문구와 무관하다. 바깥 시험으로 다시 쓸 때(1장) 1.0 문구(`DOCENT_NOT_INSTALLABLE_REASON`)로 바꾼다 |
| `tests/telegram-bot.test.mjs:1373` | 가짜 오류 `npm 실패 ${TOKEN}` | 토큰이 가려지는지만 보는 시험이다. 바깥 시험으로 다시 쓸 때 문구만 npm 과 무관하게 바꾼다 |
| `tests/omp-bin.test.mjs:5-7` | `process.execPath` 로 node 를 앞세워 JS 진입점을 실행 | 폐기(1장) |

그 밖의 `npm test`(`session-recent.test.mjs:6`, `transcript-gemini.test.mjs:35, 63`, `transcript-pi.test.mjs:69`)와 `telegram-format.test.mjs:115` 의 `npm` 은 사용자 입력 예시일 뿐이라 바뀌지 않는다. Electron 이나 `node ` 버전을 단언하는 시험은 없다.

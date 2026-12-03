# 골든 테스트 하네스 규칙

Rust 테스트 하네스는 `tests/golden/**/*.json` 을 읽을 때 입력 객체의 키 순서를 유지해야 한다(`serde_json` 의 `preserve_order` 기능 활성화, `rawJson`·`rawOriginalJson` 문자열은 JS 키 순서 규칙으로 직접 파싱). `input.files` 와 `input.sessionRelPath` 가 있는 전사 골든(Claude 서브에이전트, Gemini `.project_root`)은 임시 폴더에 세션과 보조 파일을 같은 상대 경로로 복사해 실행한 뒤 출력 마크다운의 `- 원본: <임시경로>` 한 줄만 `input.source` 로 바꿔 `expected.markdown` 과 비교한다(Antigravity 는 본문 역슬래시를 건드리지 않고 경로 필드와 `- 작업 폴더:` 줄의 임시 홈 접두사만 `/fixture-home` 으로 정규화한다). Antigravity SQLite 픽스처 DB 는 `node scripts/golden/antigravity.mjs --materialize <대상폴더> [골든파일]` 로 생성할 수 있으며, `antigravity/provider.json`, `transcripts/antigravity/*.json` (`{summary, steps}`), `antigravity/protobuf-decode.json` (`{cases}`, 사례 `id` 별 하위 폴더 생성) 세 모양을 지원하고 모르는 모양은 종료 코드 1 로 실패한다.

## 순수 로직 골든 (session-view, session-place, conversations, slots, telegram-format, live)

파일 하나는 `{name, operation, input, expected}` 이고 `operation` 이 평가 함수를 고른다(`scripts/golden/<영역>.mjs` 의 `EVALUATORS`). 대부분 `input.cases[{id, ...인자}]` 와 `expected.cases[{id, result}]` 모양이며 `id` 순서가 같다. 입력에 없는 키는 JS 의 `undefined`(인자를 안 준 것)이고 `null` 과 다르다. 기대값은 생성기가 0.x 모듈을 호출해 얻은 값이므로 손으로 고치지 않고 `node scripts/golden/<영역>.mjs` 로 다시 만든다(`--check` 은 어긋남과 남는 파일을 찾는다).

- 시간: `now` 는 ms 숫자 입력이다. `telegram-format` 의 `cardText` 시각과 `conversations` 의 `sourceLabel` 은 시간대를 인자로 받지 않으므로 오프셋 없는 로컬 시각 문자열(`2026-12-02T09:05:00`)만 쓴다. 이 값은 시간대와 무관하게 쓴 그대로의 시:분으로 나오고, `sourceLabel` 은 ko-KR 형식(`10월 12일 오후 3:07`, 시는 0 채움 없음, 분은 두 자리)이다. 오프셋이 붙은 ts 의 시계 표시는 시간대에 따라 달라 넣지 않았다.
- 정렬: 이름 정렬은 `localeCompare("ko")` 이고 이름은 한글, 영문, 숫자만 쓴다(한글이 영문보다 앞, `10번` 이 `1번` 보다 앞, 같은 글자는 소문자가 대문자보다 앞). 시각 문자열과 16진 id 정렬은 root("en") 이다.
- 길이: `answer-messages`, `source-text`, `excerpt`, `answer-focus` 의 `length`, `lengths` 와 모든 상한은 UTF-16 코드 단위다. 분할은 코드 포인트(`[...text]`) 단위라 이모지는 쪼개지 않는다. `excerpt` 는 BMP 글자만 쓰고 서로게이트 쌍 가운데 절단은 `js-semantics/utf16-slice` 가 맡는다.
- JS 반올림: `answerMeta` 의 `ms` 는 `Math.round` 라서 `-1500` 이 `-1초`, `-500` 이 `0초` 다(0 에서 먼 쪽이 아니라 +무한 쪽으로 반올림).
- `session-place`: 기본 규칙이 `/tmp`, `/var/folders` 같은 고정 경로라 골든에도 그 글자가 남는다(실제 경로가 아니라 규칙 그 자체). HOME 은 합성값 `/home/demo`, `platform` 은 입력이다.
- `live/watch-history.json`: `input.scenarios[{id, steps}]`. 하네스는 `fake:` 로 시작하는 제공자 하나(id 에 `bad` 가 들어가면 `check` 가 400, 감시 시작과 멈춤을 기록)를 가진 세션 목록을 만들고 단계를 순서대로 적용한다. `subscribe`(`session`, `name`), `subscribe-many`(`session`, `prefix`, `count`, 이름은 `prefix`+0부터), `unsubscribe`(`name`), `emit`(`session`, `event`). 기대값은 구독 이름별로 받은 사건, 구독을 열 때의 오류(`step`, `name`, `status`, `message`), 감시 시작과 멈춘 세션 순서다.
- 골든으로 만들지 못한 부분(`live`): `watchSource`, `watchSession` 의 1초 폴링, 현재 시각 `at`, 15초 조용함 뒤 결과 카드 보내기, 파일 꼬리 재생 창(512KB, 2MB, 8MB)과 재생 장수(5장, 분류 후보 8개), Jev 분류 경로(`filterEvent` 는 비공개이고 `fetch` 가 필요하다)는 시계와 파일, 네트워크에 기대어 순수하지 않아 `tests/live.test.mjs` 의 바깥 시험으로 남는다.

## 터미널 (terminal)

`scripts/golden/terminal.mjs` 가 0.x `app/terminal-*.mjs` 와 pi-tui 0.99.1 의 `visibleWidth`, `truncateToWidth` 를 직접 불러 기대값을 만든다(`node scripts/golden/terminal.mjs [--check]`). 파일 하나가 종류 하나이고 모양은 위와 같다. 종류: `width`, `width-sweep`, `width-emoji`, `truncate`, `input`, `safe-text`, `edit-line`, `layout-draft`, `wrap-text`, `mouse-*`(ordered, row-range, selected-text, word-range, highlight, index-at-column), `select-*`(filter, scroll-start, with-caret, default-rows, render), `status-*`(symbols, duration, metrics, segments, row), `theme`, `herdr-resume`. Rust 쪽은 `crates/docent-tui/tests/golden_terminal.rs` 가 폴더의 파일을 모두 돌린다.

- 환경과 시간: 생성기는 `env` 를 사례마다 명시해 넘기고(`process.env` 를 읽지 않는다) 상태줄의 `Date.now()` 는 사례의 `now`(ms)로 고정한다. 환경은 `Env` 한 번 읽기(계약 4)로 Rust 에 들어간다.
- 폭의 정본은 pi-tui 값 하나다(계약 3). `width-sweep` 은 모든 코드 포인트(짝 없는 서로게이트 제외)를 혼자, VS16(U+FE0F) 뒤에, 결합 악센트(U+0301) 뒤에 둔 폭을 같은 값끼리 묶어(`시작-끝:폭`, 16진) 지키고, `width-emoji` 는 Node 정규식 `\p{RGI_Emoji}` 가 가려낸 모든 단일 이모지, 국기, 키캡, 피부색, ZWJ 두 요소 조합과 긴 ZWJ 조합 표본, 그리고 RGI 가 아닌 ZWJ 조합 표본의 폭을 자리마다 한 글자(`expected.widths`)로 지킨다. Rust 폭 표는 `crates/docent-tui/src/width_tables.rs` 이고 `node scripts/golden/terminal.mjs --rust-tables` 가 이 Node 의 ICU 로 다시 만든다.
- 입력 해석기(`input`): 사례는 `chunks` 배열이다. 조각은 문자열, `{"timeout": true}`(ESC 80ms 가 지난 것), `{"repeat": "가", "count": N}`(큰 붙여넣기용 반복) 중 하나다. 생성기는 `setTimeout` 을 가짜로 바꿔 시간 초과 조각에서 0.x 의 대기 함수를 직접 부른다(0.x 코드는 그대로). 기대값은 조각마다 나온 이벤트 목록이다. 200 코드 단위를 넘는 붙여넣기 글은 `앞 열 코드 단위…[UTF-16 길이]` 로 줄여 적는다.
- 선택창: `preview`, `rows` 는 줄 목록(문자열 배열)이고 하네스가 항상 그 줄을 돌려주는 함수로 바꾼다.
- 골든으로 만들지 못한 부분(`terminal`): Herdr 보고기의 한 번에 하나, 마지막 것만, release 순서와 2초 제한, ESC 대기 시간의 흐름(`flush_timeout`, `waiting`), 바이트 읽기(잘린 UTF-8), UTF-16 붙여넣기 한도는 시계와 실행기에 기대어 `crates/docent-tui/tests/` 의 cargo 시험이 지킨다.
- 알려진 한계: RGI 이모지 판정은 목록이 아니라 UTS #51 문법이다. 글자 모양 기본 글자가 낀 RGI 가 아닌 ZWJ 조합(하트 뒤에 웃는 얼굴 같은 것)은 RGI 로 잘못 보아 폭 2 가 된다(pi-tui 는 3).

### 1.0 은 pi-tui 값 하나로 통일 (0.x 와 달라진 글자)

0.x 는 폭 함수가 둘이었다. 줄바꿈과 입력창 캐럿은 자체 표(`terminal-input.mjs`), 패딩과 자르기와 마우스 칸은 pi-tui 다. 1.0 은 `docent_tui::width` 하나(pi-tui 값)를 모두가 쓴다. 아래 글자는 0.x 에서 두 값이 달랐고, 그래서 `layout-draft`, `wrap-text`, `edit-line` 골든에는 넣지 않았다(0.x 한 화면 안에서 두 값이 섞여 기대값이 뜻이 없다). 값은 생성기로 잰 것이다(자체 표는 `layoutDraft` 의 캐럿 칸).

| 글자 | 0.x 자체 표 | 1.0 (pi-tui) |
|---|---|---|
| `⚠️` (U+26A0 U+FE0F), `❤️`, `©️` 처럼 VS16 이 붙은 글자 모양 기본 이모지 | 1 | 2 |
| `🌡` (U+1F321, VS16 없음) 처럼 1F000-1FAFF 의 이모지 표현이 아닌 글자(예: 마작 `🀀` U+1F000) | 2 | 1 |
| 키캡 `1️⃣` | 1 | 2 |
| ZWSP U+200B, SHY U+00AD, ZWNJ U+200C 가 혼자 있을 때 | 1 | 0 |
| 한글 자모 모음과 받침 U+1161-11FF 가 혼자 있을 때 (NFD 로 붙은 `가` 는 2 로 같다) | 2 | 1 |
| 2E80-A4CF 안의 동아시아 폭이 넓지 않은 글자 (예: 미배정 U+2E9A) | 2 | 1 |
| 태국어 `กำ`, 데바나가리 `क्षि` 같은 결합 글자 묶음 | 1 | 2, 3 |
| 탭 | 4 (입력창 배치 `layoutDraft` 는 1.0 에서도 4칸) | 3 (그 밖의 폭 계산) |

같은 글자: 한글, 한자, 전각, RGI 이모지(상태 아이콘 `📁 🆔 📄 💾 📌 👤 🎯 💬` 포함), ZWJ 가족, 국기, 지역 표시, 결합 악센트, `⚠ ⏹ ⏱ ◌ ✓ ◔ ◑ ◒ ⬢ ★ ↕ ▏ →`(VS16 없음)는 두 값이 같다.

### Markdown (terminal-markdown)

`scripts/golden/terminal-markdown.mjs` 가 `tests/golden/terminal-markdown/*.json` 을 만든다. 터미널 Markdown 은 모양이 0.x(pi-tui `Markdown`)와 달라도 되므로(계획 §9-6) 렌더 바이트를 골든으로 삼지 않는다. 종류 넷: `emphasis`(웹 remark 파이프라인이 정한 굵게, 기울임, 취소선 글자 모음을 공백 없이. 생성기가 0.x 터미널 렌더의 같은 값과 다르면 멈춘다. 첫 골든이 0.x 시험의 `DIFFERENTIAL_CASES` 19건), `properties`(줄마다 화면 폭 이하, SGR 말고 제어 문자와 U+FEFF 없음, 빈 입력은 줄 없음, 요청하면 공백 뺀 평문), `contains`(평문에 들어 있어야 하는 구조 표식), `plain-parity`(NO_COLOR 와 dumb 의 줄이 색 있는 줄에서 SGR 만 뺀 것과 같음). 하네스는 Rust 렌더에서 0.x 시험의 `terminalEmphasis` 와 같은 방식(SGR 1/22, 3/23, 9/29 상태를 따라 글자를 모음)으로 강조 글자를 뽑는다. 제목, 인용, 표 머리처럼 구조 때문에 굵게나 기울임이 되는 글은 강조 노드가 아니므로 `emphasis` 사례에 넣지 않는다.

0.x 와 달라진 점: 줄 접기는 ANSI 상태를 따라가지 않고 글 조각을 직접 접는다(줄마다 SGR 을 스스로 닫고 `ESC[0m` 을 내지 않는다), 링크 주소 색은 `muted`, 수식(`$..$`)과 OSC 8 링크는 다루지 않는다, U+FEFF 끼우기 대신 comrak `cjk_friendly_emphasis` 를 쓴다.

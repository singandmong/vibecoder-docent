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

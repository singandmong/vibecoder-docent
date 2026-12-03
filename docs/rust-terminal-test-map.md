# 터미널 시험 대응표 (Rust 1.0, P4)

0.x 터미널 시험이 Rust 에서 어디로 갔는지 적는다. 슬라이스마다 자기 줄을 더한다. 이 표는 슬라이스 A(골든과 순수 모듈) 몫이다.

- 골든: `tests/golden/terminal/*.json`. Node 생성기 `scripts/golden/terminal.mjs` 가 0.x 모듈과 pi-tui 로 기대값을 만들고, `crates/docent-tui/tests/golden_terminal.rs` 가 같은 파일을 읽어 Rust 결과와 견준다. 사례 이름은 `파일 / 사례 id` 로 적는다.
- cargo: 시계, 실행기, 바이트 읽기에 기대어 골든으로 만들 수 없는 것. `crates/docent-tui/tests/` 와 모듈 안 단위 시험.
- 폭은 pi-tui 값 하나로 통일했다(계약 3). 0.x 와 달라진 글자 표는 `tests/golden/README.md` 의 "터미널" 절에 있다.
- `terminal.test.mjs` 의 나머지 31건(화면 본체, 렌더러, 선택창 흐름, 명령, 마우스 흐름)과 `terminal-markdown.test.mjs`, `session-client.test.mjs` 는 슬라이스 B, C, D 가 줄을 더한다.

## terminal-mouse.test.mjs (6건)

| 0.x 시험 | Rust | 운명 | 이유 |
|---|---|---|---|
| 14 SGR 마우스 보고가 0 기준 눌림, 끌기, 뗌, 휠이 되고 읽기가 나뉘어도 같다 | 골든 `input.json / mouse-sequence`, `mouse-split-everywhere`, `mouse-modifiers`, `mouse-buttons`, `mouse-release-buttons`, `mouse-drag-middle-right`, `mouse-wheel-modifiers`, `mouse-wide-coordinates`, `mouse-zero-coordinates`, `mouse-partial-then-timeout` | 골든 | 바이트 조각을 이벤트 목록으로 바꾸는 순수 규칙이다 |
| 26 마우스 보고가 글자로 새지 않고 앞뒤 키를 삼키지 않는다 | 골든 `input.json / mouse-no-leak`, `mouse-garbage-falls-to-csi` | 골든 | 같다 |
| 31 선택 글은 넓은 글자를 통째로 넣고 줄 끝 공백을 뺀다 | 골든 `mouse-selected-text.json / wide-edges`, `multi-row`, `backward`, `trailing-spaces-trimmed`, `mouse-row-range.json / middle-row` 외 | 골든 | 상태 없는 함수다 |
| 40 두 번 누르면 경로와 케밥 문자를 포함한 낱말을 고른다 | 골든 `mouse-word-range.json / path`, `hangul-word`, `space-selects-itself`, `outside-text`, `kebab-and-tilde` | 골든 | 같다 |
| 47 반전은 고른 칸만 바꾼다 | 골든 `mouse-highlight.json / wide-middle`, `half-syllable-takes-whole`, `past-text` | 골든 | 같다 |
| 53 칸이 그 아래 글자 순번이 된다 | 골든 `mouse-index-at-column.json / hangul-0`, `hangul-3`, `hangul-4`, `past-end`, `tab-as-four-spaces` | 골든 | 같다 |

## terminal-select.test.mjs (7건)

| 0.x 시험 | Rust | 운명 | 이유 |
|---|---|---|---|
| 6 초안 배치는 넓은 글자를 쪼개지 않고 캐럿이 있는 줄에 둔다 | 골든 `layout-draft.json / hangul-wrap-caret-inside` | 골든 | 순수 함수다 |
| 12 줄 끝 캐럿은 여유 한 칸에 둔다 | 골든 `layout-draft.json / caret-end-of-full-row` | 골든 | 같다 |
| 18 줄바꿈을 넘어 캐럿을 옮기고 탭은 네 칸 | 골든 `layout-draft.json / newline-and-tab`, `trailing-newline-caret`, `tab-mid-row` | 골든 | 같다 |
| 25 거르기는 모든 낱말, 이름 우선, 받은 순서 | 골든 `select-filter.json / term-in-label-first`, `ties-keep-order`, `blank-keeps-all`, `no-match` | 골든 | 같다 |
| 38 목록 스크롤은 고른 항목을 보이게 하고 보이는 동안 제자리 | 골든 `select-scroll-start.json / visible-no-jump`, `scroll-just-enough`, `end-fills-screen`, `above-window`, `uneven-heights` | 골든 | 같다 |
| 48 검색창 편집은 한글을 통째로 다루고 붙여넣은 줄을 잇고 한도를 지킨다 | 골든 `edit-line.json / type-hangul-and-edit`, `paste-joins-lines`, `clear`, `unowned-keys-not-handled`, `limit-drops-input` | 골든 | 같다 |
| 68 고정 항목은 검색해도 맨 위 | 골든 `select-filter.json / pinned-always-first`, `pinned-survives-no-match` | 골든 | 같다 |

0.x 시험이 없던 `filterItems` 점수, `withCaret`, `defaultRows`, `renderSelector`(미리 보기 높이 나눔, 스크롤, 명중 칸, 좁은 도움말)는 새 골든 `select-*.json` 이 지킨다(0.x 줄에는 대응이 없다).

## terminal-status.test.mjs (4건)

| 0.x 시험 | Rust | 운명 | 이유 |
|---|---|---|---|
| 24 지표: 현재, 전체, 저장, 측정된 학습 시간, 즐겨찾기 | 골든 `status-metrics.json / tests-case`, `status-segments.json / default/unicode`(`⏱ 학습 2분`), `status-duration.json / ms-4`(59999) | 골든 | 같다 |
| 32 항목별 아이콘과 설명 깊이의 생각 수준 | 골든 `status-segments.json / default/unicode`, `easy/unicode`, `favorites-null/unicode` | 골든 | 상태 아이콘의 폭은 `width.json / status-*` 가 지킨다 |
| 45 좁은 줄은 우선순위가 낮은 항목을 통째로 빼고 폭을 넘지 않는다 | 골든 `status-row.json / row2-w200/truecolor`, `row2-w60/truecolor`, `row2-w12/truecolor` 외 | 골든 | 줄 문자열 전체를 견주므로 순서와 폭 상한이 함께 지켜진다 |
| 57 dumb 과 `DOCENT_SYMBOLS=ascii` 는 ASCII 아이콘 | 골든 `status-symbols.json / dumb`, `ascii-override`, `ghostty-no-color`, `status-segments.json / default/ascii` | 골든 | 같다 |

## terminal-herdr.test.mjs (4건)

| 0.x 시험 | Rust | 운명 | 이유 |
|---|---|---|---|
| 21 Herdr 밖에서는 CLI 를 부르지 않는다 | cargo `tests/herdr.rs::outside_herdr_the_reporter_never_runs_the_cli` | cargo | 실행기를 가짜로 꽂는 시험이다 |
| 31 같은 값 건너뛰기, 한 번에 하나, `seq` 증가 | cargo `tests/herdr.rs::state_reports_skip_repeats_send_only_the_latest_pending_and_keep_sequence_increasing` | cargo | 같다. 실행 시작은 0.x 처럼 `update` 안에서 바로 일어난다 |
| 53 release 는 진행 중 보고 뒤에, 이후 update 는 무시 | cargo `tests/herdr.rs::release_clears_the_pane_after_the_in_flight_report_and_ignores_later_updates` | cargo | 같다 |
| 66 재개 명령은 다른 서버 주소를 잇고 위험한 주소를 거른다 | 골든 `herdr-resume.json`(14사례), cargo `tests/herdr.rs::the_resume_command_reconnects_to_a_non_default_server_and_rejects_unsafe_urls` | 골든과 cargo | 순수 함수다 |

0.x 에 없던 2초 제한은 cargo `tests/herdr.rs::a_command_that_outlives_the_limit_is_given_up_on`(unix, 제한을 100ms 로 줄여 `sleep 5` 를 죽임)이 지킨다.

## terminal.test.mjs (이번 슬라이스 몫 5건)

| 0.x 시험 | Rust | 운명 | 이유 |
|---|---|---|---|
| 90 출력에서 커서 제어와 양방향 제어 제거 | 골든 `safe-text.json / cursor-controls`, `strips-bidi`, `strips-c0-except-tab-newline` | 골든 | 순수 함수다 |
| 96 붙여넣기: 한글 여러 줄, 경계가 나뉨, 제어 제거 | 골든 `input.json / paste-korean-multiline-split`, `paste-start-split`, `paste-end-split-many`, `paste-controls-stripped` | 골든 | 바이트 조각 해석이다 |
| 105 한글 입력과 Enter 구분 | 골든 `input.json / text-hangul-then-enter` | 골든 | 같다 |
| 114 응용 커서 모드 화살표가 키이고 나뉘어도 동작 | 골든 `input.json / ss3-arrows-split-trailing-esc`(0.x 시험과 같은 조각), `ss3-split`, `ss3-keys-all` | 골든 | 같다 |
| 298 테마: 일반 출력과 제어 차단 | 골든 `theme.json`(26가지 환경 x 17역할 + 모르는 역할, `paint`, `span`, `line`) | 골든 | 색 세 모드, `NO_COLOR`, dumb 을 모두 지킨다 |

## 새로 더한 시험 (0.x 대응 없음)

| 대상 | Rust | 이유 |
|---|---|---|
| 폭 | 골든 `width.json`(상태 아이콘 전부, 한글, NFD, 자모 단독, 이모지, 국기, 결합, ZWSP 계열, 탭, EAW N 등), `width-sweep.json`(모든 코드 포인트 x 혼자, VS16 뒤, 결합 악센트 뒤), `width-emoji.json` | 폭 함수 하나가 모든 곳의 정본이므로 pi-tui 와 같음을 전 범위로 증명한다 |
| 자르기 | 골든 `truncate.json` | `truncateToWidth` 의 넓은 글자 경계, 줄임표, ANSI, 탭, OSC 8 |
| 입력 해석기 | 골든 `input.json`(ESC 시간 초과, CSI, SS3, OSC 건너뛰기, 붙여넣기 한도, 마우스), cargo `tests/input.rs` | 시간 주입(`waiting` 과 `flush_timeout`), 바이트 읽기(잘린 UTF-8), UTF-16 한도 |
| 글 접기 | 골든 `wrap-text.json`, `layout-draft.json` | 0.x 직접 시험이 없던 접기 |

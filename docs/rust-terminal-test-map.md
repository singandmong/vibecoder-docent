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

## terminal-markdown.test.mjs (12건, 슬라이스 B)

모양은 달라도 되므로(계획 §9-6) 렌더 바이트는 골든으로 삼지 않는다. 골든은 `tests/golden/terminal-markdown/*.json`(생성기 `scripts/golden/terminal-markdown.mjs`, Rust 쪽 `crates/docent-tui/tests/golden_markdown.rs`)이고 모양에 묶이지 않는 값만 둔다: 웹 파이프라인의 강조 글자 모음(`emphasis`), 줄 폭과 제어 문자와 평문 글자(`properties`), 구조 표식(`contains`), 색 있음과 없음의 같은 배치(`plain-parity`).

| 0.x 시험 | Rust | 운명 | 이유 |
|---|---|---|---|
| 37 실제 Pi 구조, 색, 여백 | 골든 `contains.json / rich-structure`, `rich-no-raw-markers`, `properties.json / rich-60`, cargo `tests/markdown.rs::rows_carry_omp_colors_attributes_and_the_single_column_margin` | 골든과 cargo | 구조 표식은 골든, 색 SGR 과 여백은 cargo 가 지킨다 |
| 84 넓은 한글을 좁은 폭에서 접는다 | 골든 `properties.json / wide-korean-10`, `wide-korean-4`, `cjk-bold-wrap-14`, `ascii-wrap`, `long-word-hard-break` | 골든 | 줄마다 폭 이하이고 글자가 보존된다 |
| 97 NO_COLOR 와 dumb 에서 같은 배치 | 골든 `plain-parity.json / rich-60`, `rich-20`, `emphasis`, `hostile` | 골든 | `theme.markdown` 항등 확인(107, 108행)은 Rust `Theme` 에 마크다운 함수가 없어 뺐고, 색 없는 줄에 SGR 이 없고 색 있는 줄과 같다는 것으로 대신한다 |
| 112 적대적 제어 문자 | 골든 `contains.json / hostile-literals`, `properties.json / hostile-40`, `hostile-text`, `controls-in-text`, `empty`, `blank`, `tabs-only` | 골든 | 같다 |
| 129 캐시 | cargo `tests/markdown.rs::the_cache_returns_the_same_rows_and_stays_bounded` | cargo | 캐시 크기는 호출자가 정한다(`with_cache_size`) |
| 142 테마가 줄과 조각을 칠한다 | 골든 `terminal/theme.json`(A 슬라이스) | 골든 | 마지막 부분(렌더러의 `ESC[0m` 뒤에 사용자 배경을 다시 씌움)은 뺐다: Rust 렌더는 조각마다 자기 SGR 을 닫고 `ESC[0m` 을 내지 않는다 |
| 187 터미널 색 모드 | 골든 `terminal/theme.json`(A 슬라이스) | 골든 | 같다 |
| 214 한글 옆 `**` 도 굵게(ADR 0061) | 골든 `emphasis.json / differential-01`, `02`, `03`, `09`, `extra-01`, `extra-02`, `extra-03`, `properties.json / bold-hangul-text`, `bold-quote-text`, `bold-paren-text`, `bold-dot-text`, `bold-after-hangul-text`, `bold-corner-text`, `marker-never-leaks` | 골든 | `**` 가 남지 않고 U+FEFF 가 새지 않으며 평문이 같다 |
| 233 CJK 강조 보정이 `*` 와 접기 폭을 건드리지 않는다 | 골든 `emphasis.json / extra-04`, `properties.json / cjk-mixed-wrap-14`, `cjk-bold-wrap-14` | 골든 | 같다 |
| 241 ASCII, 코드 범위, 울타리는 그대로 | 골든 `emphasis.json / differential-11`, `15`, `extra-05`~`extra-08`, `contains.json / code-block-keeps-literal`, `code-span-keeps-literal`, `escaped-stars-literal`, `properties.json / ascii-bold-text`, `code-span-text` | 골든 | `cjkFriendlyEmphasis()` 가 U+FEFF 를 끼우는지 보는 단언은 뺐다(comrak `cjk_friendly_emphasis` 가 대신하므로 그 함수가 없다) |
| 322 `DIFFERENTIAL_CASES` 19건: 터미널 강조 = 웹 강조 | 골든 `emphasis.json / differential-01`~`19` | 골든 | 첫 골든. 기대값은 웹 remark 파이프라인이고 생성기가 0.x 터미널 렌더와도 같음을 확인하고 쓴다 |
| 328 `***`, 여러 줄 코드, 취소선 | 골든 `emphasis.json / differential-04`, `06`, `05`, `17`, `18`, `10` | 골든 | `cjkFriendlyEmphasis` 의 U+FEFF 단언(338~340행)은 위와 같은 이유로 뺐다 |

0.x 시험에 없던 구조는 `contains.json`(제목 수준, 번호 시작, 작업 목록, 구분선, 이미지 대체 글, HTML 글자 그대로, 표, 인용 안 목록, 느슨한 목록, 링크 주소 표시 규칙)과 `properties.json`(좁은 표, 너무 좁은 표, 소프트·하드 줄바꿈)이 지킨다.

## session-client.test.mjs (8건, 슬라이스 C)

0.x 는 실제 `HttpTransport` 에 가짜 `fetch` 를 끼웠다. Rust 는 실제 `HttpTransport`(reqwest)를 같은 파일 안의 가짜 HTTP 서버(`TcpListener`, chunked 응답을 손으로 흘림)에 붙인다. 시험은 모두 cargo `crates/docent-tui/tests/session_client.rs` 에 있다. 화면 쪽 알림은 JS 의 동기 `onChange` 대신 채널이라 시험은 `until` 로 기다린다.

| 0.x 시험 | Rust | 운명 | 이유 |
|---|---|---|---|
| 87 SSE 와 NDJSON 이 조각난 UTF-8 과 줄바꿈 없는 마지막 줄을 처리 | `sse_and_ndjson_readers_handle_split_utf8_stream_chunks_and_a_final_line_without_a_newline`(조각 크기 1, 2, 3 과 1, 2, 4 바이트로 한글 가운데를 가름), 단위 `transport::tests::lines_survive_every_split_point`(모든 바이트 경계) | 옮김 | `accept: application/x-ndjson` 헤더 확인도 같이 둔다 |
| 109 새로고침 뒤 재합류는 다시 보낸 글을 한 번만 보임 | `rejoin_after_reload_shows_the_replayed_text_once` | 옮김 | 같다 |
| 128 서버 오류 문구가 결과에 닿음 | `a_server_error_message_reaches_the_outcome` | 옮김 | 같다 |
| 138 설명 중 Enter 는 대기, 차례대로 보내고 오래된 문맥은 건너뜀 | `enter_during_an_explanation_queues_the_queue_drains_in_order_and_skips_stale_contexts` | 옮김 | 같다 |
| 169 중단은 빈 입력창에만 질문을 되돌림 | `cancel_restores_the_question_only_into_an_empty_draft` | 옮김 | 같다 |
| 188 중단은 서버가 알려 준 스레드의 입력창에 되돌림 | `cancel_restores_into_the_thread_the_server_reported` | 옮김 | 같다 |
| 204 끊긴 연결은 설명을 지키고, 재합류는 한 번만 보이며 대기 질문이 이어짐 | `a_dropped_connection_keeps_the_explanation_resuming_replays_it_once_and_then_sends_the_queued_question` | 옮김 | 끊김은 본문 도중에 연결을 닫아 만든다(chunked 끝 표시 없이) |
| 230 실시간 사건은 세션을 따라가고 스트림이 닫히면 다시 붙음 | `live_events_follow_the_session_and_reconnect_after_the_stream_closes` | 옮김 | 다시 붙는 지연을 시험이 줄여 쓴다(`Timing`). 두 번 열림 알림은 기다려서 본다 |

## 새로 더한 시험 (0.x 대응 없음)

| 대상 | Rust | 이유 |
|---|---|---|
| 폭 | 골든 `width.json`(상태 아이콘 전부, 한글, NFD, 자모 단독, 이모지, 국기, 결합, ZWSP 계열, 탭, EAW N 등), `width-sweep.json`(모든 코드 포인트 x 혼자, VS16 뒤, 결합 악센트 뒤), `width-emoji.json` | 폭 함수 하나가 모든 곳의 정본이므로 pi-tui 와 같음을 전 범위로 증명한다 |
| 자르기 | 골든 `truncate.json` | `truncateToWidth` 의 넓은 글자 경계, 줄임표, ANSI, 탭, OSC 8 |
| 입력 해석기 | 골든 `input.json`(ESC 시간 초과, CSI, SS3, OSC 건너뛰기, 붙여넣기 한도, 마우스), cargo `tests/input.rs` | 시간 주입(`waiting` 과 `flush_timeout`), 바이트 읽기(잘린 UTF-8), UTF-16 한도 |
| 글 접기 | 골든 `wrap-text.json`, `layout-draft.json` | 0.x 직접 시험이 없던 접기 |
| 전송 오류 | cargo `tests/session_client.rs::an_ndjson_stream_that_closes_without_a_result_line_is_a_connection_error`, `a_refused_connection_reads_as_the_korean_fallback_not_a_library_message`, 단위 `transport::tests::server_error_text_is_kept_verbatim`, `path_and_query_follow_the_browser_rules` | 0.x 직접 시험이 없던 NDJSON 결과 줄 없음, 연결 실패 문구, 오류 본문 고르기, 쿼리와 `encodeURIComponent` 규칙 |
| 짝 없는 서로게이트 | cargo `tests/session_client.rs::lone_surrogates_in_server_json_reach_the_caller`, `a_rejoined_focus_keeps_its_lone_surrogate_on_the_way_back_to_the_server`, `live_events_with_a_lone_surrogate_reach_the_screen`, 단위 `transport::tests::sse_keeps_events_with_lone_surrogates` | 서버(`block_title16`)가 싣는 `\ud83d` 가 SSE, JSON, NDJSON 에서 사라지지 않고 호출자와 되돌려 보내는 본문까지 닿는다 |
| 다시 붙기 지연, 바로잡기, 버려짐 | cargo `tests/session_client.rs::live_reconnect_waits_longer_each_time_the_server_refuses`, `a_steer_is_shown_once_and_the_focus_goes_out_as_an_excerpt`, `a_stop_or_steer_dropped_while_waiting_clears_its_in_progress_mark`, `the_live_loop_ends_when_the_screen_drops_its_receiver_without_closing`, `the_job_state_is_a_copy_so_holding_it_never_blocks_the_client`, 단위 `session_client::tests::*`(지연 500 에서 8000, 요청 번호) | 0.x 에 없던 직접 시험. `excerpt`, `cards_payload` 는 docent-core 것을 쓰므로 그쪽 시험이 지킨다 |
| Rust 서버 연기 | cargo `tests/transport_smoke.rs` | 가짜 omp 와 임시 HOME 의 Rust 서버에 `profiles`, `sessions`, `health`, `events`(SSE hello), `ask`(NDJSON answer, 같은 requestId 재합류), 세션 클라이언트 질문을 실제로 왕복 |

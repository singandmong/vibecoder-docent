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

## terminal.test.mjs 화면 본체 (슬라이스 D1: 마우스가 아닌 123~664행 25건)

가짜 omp(sh)를 쓰는 Rust 서버를 임시 HOME 으로 같은 프로세스 안에 띄우고(`tests/common/mod.rs` 의 `Fixture`), 화면을 따로 도는 스레드에서 `run_terminal` 로 붙인다. 출력은 0.x `tests/terminal.test.mjs:14-78` 의 프레임 파서를 옮긴 `Frames` 가 읽는다(`?2026h` 덩어리, `\e[2J\e[H` 전체, `\e[n;1H\e[0m\e[2K` 패치, CUP, `?25h|l`). `OMP_BIN` 은 프로세스 전체 값이라 서버를 쓰는 시험은 한 파일 안에서 하나씩 돈다. 목록 모양만 필요한 시험은 가짜 서버(`Stub`)를 쓴다.

| 0.x 시험 | Rust | 운명 | 이유 |
|---|---|---|---|
| 123 세션 카드 시간 단위 경계 | 단위 `app::util::tests::session_card_time_switches_unit_at_the_hour_day_and_week_boundaries` | 옮김 | 같다. 시계를 인자로 받는다 |
| 135 중단하면 질문이 입력창에 돌아오고 재전송 답이 보임 | `tests/app_flow.rs::cancelling_restores_the_question_and_a_resent_answer_stays_visible` | 옮김 | 가짜 omp 가 조각 사이에 쉰다(`slow` 파일) |
| 153 설명 중 Enter 는 대기 질문 | `enter_during_an_explanation_becomes_a_queued_question_sent_after_the_answer` | 옮김 | 같다 |
| 168 끊긴 설명은 같은 요청에 다시 붙고 대기 질문은 차례 | `a_disconnected_explanation_rejoins_the_same_request_and_a_question_typed_meanwhile_waits_its_turn` | 옮김 | 서버 앞의 중계(`CutProxy`)가 첫 `/api/ask` 응답을 첫 조각만 주고 끊는다. 설명 횟수는 가짜 omp 의 `calls.log` 로 센다 |
| 213 글자 하나 입력 때 바뀐 줄만 다시 쓰고 커서가 따라감 | `typing_a_letter_rewrites_only_the_changed_rows_and_the_real_cursor_follows_the_caret` | 옮김 | 같다(`patched_rows ≤ 2`, 커서 보임, 열 4) |
| 231 입력창 글자는 그대로, 선택창 취소는 초안과 커서 보존 | `composer_letters_stay_literal_and_picker_cancellation_keeps_the_draft_and_caret` | 옮김 | 같다 |
| 248 대화별 초안 분리, 저장 답 선택은 모델을 부르지 않음 | `conversation_drafts_stay_separate_and_a_saved_answer_selection_neither_calls_the_model_nor_changes_its_thread` | 옮김 | 설명 횟수는 `calls.log` |
| 279 바로잡기 | `steering_restores_the_next_question_draft_and_keeps_the_correction_in_the_original_record` | 옮김 | 가짜 omp 가 `바로잡기` 가 든 요청에 보정 문구를 붙인다 |
| 312 프로필 전환 시 초안 안 섞임 | `switching_profiles_restores_each_composers_draft_without_sending_it_under_the_other_profile` | 옮김 | 같다 |
| 330 줄바꿈과 크기 변경 때 커서가 편집 자리에 | `the_real_cursor_stays_on_the_editing_point_through_soft_wraps_and_resize` | 옮김 | 같다(열 `2+2×(500%41)`, 좁히면 `2+2×(500%19)`) |
| 346 세션 전체 대화의 답 선택에서 카드 스레드 답 제외 | `the_whole_session_answer_picker_excludes_answers_from_card_threads` | 옮김 | 같다 |
| 361 세션 전체 대화는 다시 설명한 답을 보이고 별도 저장 대화를 만들지 않음 | `the_whole_session_conversation_shows_its_re_explained_answer_and_lists_no_separate_saved_conversation` | 옮김 | 같다 |
| 377 중단이 더 새로운 미전송 초안을 덮지 않음 | `cancelling_does_not_overwrite_a_newer_unsent_composer_draft` | 옮김 | 같다 |
| 392 `@ # $` 트리거 메뉴가 질문으로 보내지 않음 | `trigger_menus_switch_conversation_and_settings_in_place_and_never_send_the_trigger_as_a_question` | 옮김 | 같다 |
| 413 명령은 한글과 영문 이름 둘 다 | `commands_show_korean_and_english_names_and_either_name_runs_the_command` | 옮김 | 같다 |
| 426 `/재시작` 은 `{restart:true, session}` | `restart_closes_the_terminal_and_asks_the_launcher_to_reopen_the_same_session` | 옮김 | 같다 |
| 435 `/복습` 은 모델을 안 부름 | `the_review_command_opens_the_searchable_glossary_selector_without_calling_the_model` | 옮김 | 같다 |
| 446 앞 `@#$` 는 선택창, 앞 공백은 글자 | `a_leading_at_hash_dollar_opens_its_selector_instead_of_entering_the_draft_and_a_leading_space_keeps_it_literal` | 옮김 | 같다(커서 행 7) |
| 464 @ 세션 선택창에 Herdr 작업 공간 이름 | `tests/app_pickers.rs::the_session_picker_shows_the_herdr_workspace_name_on_the_session_card_and_searches_it` | 옮김 | 0.x 는 서버 응답을 고치는 중계였다. 여기서는 정해 둔 JSON 으로 답하는 가짜 서버(`Stub`) |
| 497 세션 고르면 최신 카드가 고른 상태, 미리 보기, Enter 로 열기 | `picking_a_session_opens_the_conversation_selector_on_the_newest_card_previews_its_ai_output_and_enter_reads_it` | 옮김 | 같다(세션 파일에 `AskUserQuestion` 두 줄을 더한다) |
| 519 선택창 한글 검색, 쪽 단위 이동, 검색창 커서 | `a_selector_searches_hangul_pages_by_screen_and_keeps_the_real_cursor_in_its_search_field` | 옮김 | 0.x 는 목록 응답을 30개로 부풀리는 중계였다. 여기서는 세션 파일 29개를 더 둔다(전체 31 = 30 + 종료 보기 항목) |
| 562 설정 고르면 창이 남고 ✓ 이 옮겨짐 | `choosing_a_setting_keeps_the_selector_open_and_moves_the_check_mark` | 옮김 | 같다 |
| 572 Esc 는 현재 대화를 고른 채 목록 | `esc_in_a_conversation_opens_the_list_with_the_current_conversation_selected` | 옮김 | 같다 |
| 582 설정: 세션 모델이 기본, 모델 범위로 목록 줄임 | `the_settings_selector_defaults_to_the_sessions_model_and_a_model_scope_narrows_the_model_list` | 옮김 | 같다 |
| 608 3일 넘은 세션은 종료 목록, 검색에는 나옴, 자동 세션 제외 | `tests/app_pickers.rs::sessions_idle_for_over_three_days_are_kept_out_of_the_list_shown_by_the_last_row_and_still_found_by_search` | 옮김 | 목록 응답을 정해 둔 가짜 서버로 |

0.x 시험 298(테마)은 슬라이스 A 가 골든으로 옮겼다. 마우스 케이스 5건은 아래 D2 절이 옮겼다.

## terminal.test.mjs 마우스 (슬라이스 D2: 674~745행 5건)

마우스 입력은 `Term::mouse` 가 SGR 보고(`\e[<b;x;yM|m`)를 그대로 넣어 0.x 하네스와 같게 만든다. 복사는 시험이 넣은 함수로 받고 실제 클립보드(`pbcopy`)는 부르지 않는다.

| 0.x 시험 | Rust | 운명 | 이유 |
|---|---|---|---|
| 674 마우스 켜기 시퀀스, `/마우스` 끄고 켜기 | `tests/app_terminal.rs::the_mouse_command_turns_reporting_off_and_on_again` | 옮김 | 켜기와 끄기 시퀀스만 본다. 그 뒤 마우스가 실제로 동작하는 일은 아래 시험들이 본다 |
| 686 선택창 휠 한 칸에 한 항목, 끝에서 멈춤, 클릭 고르기 | `tests/app_mouse.rs::in_a_selector_the_wheel_moves_one_item_per_notch_without_wrapping_and_a_click_chooses_on_release` | 옮김 | 누를 때 고르고 뗄 때 연다(0.x 와 같다) |
| 709 입력창 클릭으로 커서 이동 | `clicking_in_the_composer_puts_the_caret_on_the_clicked_syllable` | 옮김 | 같다 |
| 723 끌어서 복사, 두 번 눌러 낱말 복사 | `dragging_selects_screen_text_and_copies_it_and_a_double_click_copies_one_word` | 옮김 | 복사 알림이 2초 뒤 사라지는 것도 본다 |
| 745 긴 대화 휠 3줄 스크롤, 맨 아래에서 새 글 따라가기 | `the_wheel_scrolls_a_long_conversation_three_lines_per_notch_and_follows_new_text_again_at_the_bottom` | 옮김 | 같다 |

0.x 시험에 없던 마우스 규칙은 `tests/app_mouse.rs::ctrl_c_with_selected_text_copies_it_and_does_not_stop_the_explanation`(고른 글자가 있을 때 Ctrl+C 는 복사만), `the_right_button_and_a_mouse_turned_off_by_env_change_nothing`(오른쪽 버튼은 터미널에 맡기고 `DOCENT_MOUSE=0` 이면 듣지 않는다)이 지킨다.

**terminal.test.mjs 35줄 대응 완료**: 골든·순수 모듈 5(90 붙여넣기 외 96, 105, 114, 298) + D1 화면 본체 25 + D2 마우스 5.

## 화면 본체의 나머지 (슬라이스 D2: 패널, 업데이트, Herdr 끊김, mobile)

| 대상 | Rust | 이유 |
|---|---|---|
| 근거 패널(현재 원문, 앞뒤 기록, 저장 발췌, Esc 복귀) | `tests/app_panels.rs::the_evidence_panel_shows_the_current_source_around_the_citation_and_esc_returns_to_the_conversation` | 0.x `panelBody`(508~548행). 0.x 직접 시험 없음 |
| 원문을 못 볼 때와 확인이 실패할 때 저장 발췌로 물러남 | `an_unavailable_source_and_a_failed_lookup_fall_back_to_the_saved_excerpt` | 같다. 0.x 는 발췌를 `entry.text` 로만 찾아 "원문이 비어 있어요." 를 보였고, 여기서는 `excerpt` 로 물러난다(의도된 변경) |
| 인용이 없는 답에서 근거 열기 | `a_record_without_citations_says_so_instead_of_opening_an_empty_selector` | 안내만 하고 빈 선택창을 열지 않는다 |
| 자세히 펼치기와 접기, 세부 없음 안내 | `details_open_and_close_on_the_current_answer` | `toggleDetails`(627~637행) |
| 복습 선택창, 용어 패널, 용어 정리 | `the_review_panel_lists_terms_opens_a_term_and_can_extract_more` | `openReview`, `showGlossaryEntry`, `extractWiki`(550~584행) |
| `/업데이트` 최신, 설치 불가, 설치 뒤 재시작, 실패 | `an_update_check_that_finds_nothing_new_says_so_and_keeps_the_terminal`, `a_release_that_cannot_be_installed_here_is_explained`, `a_forced_update_installs_waits_for_the_server_and_reopens_this_terminal`, `a_failed_update_check_reports_the_server_message` | `runUpdate`(1625~1645행). 서버가 다시 켜지면 1초 간격으로 확인해 `/재시작` 한다 |
| 서버가 이 터미널보다 새 버전 | `a_server_newer_than_this_terminal_is_opened_again_even_without_a_new_release` | 알림 줄이 `/재시작` 을 권한다 |
| Herdr 끊김 보고 | `tests/app_terminal.rs::a_dropped_explanation_connection_is_reported_blocked_and_the_rejoin_goes_back_to_working` | `syncHerdr`(1761~1766행)의 blocked 와 다시 working |
| `docent mobile` | `crates/docent/tests/mobile_cli.rs`(13건) | 0.x `bin/docent-mobile.mjs` 와 같은 판정: 꺼져 있으면 안내 후 0, `--enable` 이면 serve 호출과 확인, Funnel 거부, 같은 주소의 다른 서비스 거부, 443 선점 거부, 서버 없음 1, 모르는 옵션 1, 포트 범위 1, Tailscale 없음, 별칭 `docent-mobile` |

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
| 화면 시작과 끝 | cargo `tests/app_terminal.rs::the_terminal_modes_are_switched_on_at_start_and_restored_at_the_end`, `without_a_term_or_with_mouse_off_the_title_and_mouse_sequences_are_left_out`, `the_end_of_input_and_a_termination_signal_both_restore_the_terminal_and_finish` | 0.x 는 시작 시퀀스(1904행)와 `finally` 복구(1750~1758행)를 직접 시험하지 않았다. 제목, 대체 화면, 붙여넣기, 마우스 켬과 끔, 입력 끝, 종료 신호 |
| 서버 연결 실패 | cargo `tests/app_terminal.rs::a_server_that_is_not_running_fails_before_the_screen_is_touched`, `a_server_without_profiles_or_with_a_bad_session_list_is_refused` | 연결 실패 문구와 빈 프로필, 잘못된 세션 목록 문구(0.x 111~117행). 연결하기 전에는 화면을 건드리지 않는다 |
| Herdr 보고 연결 | cargo `tests/app_terminal.rs::herdr_is_told_idle_then_working_while_explaining_then_idle_and_released_at_the_end`, `outside_herdr_nothing_is_reported` | `syncHerdr`(1761~1766행)가 idle, working 을 보고하고 끝에 release 한다. 재개 명령은 `docent-tui --url <주소>`. blocked(연결 끊김)는 D2 가 본다 |
| `/마우스` 켜고 끄기 | cargo `tests/app_terminal.rs::the_mouse_command_turns_reporting_off_and_on_again` | 켜기와 끄기 시퀀스(0.x 674행의 앞부분). 휠, 클릭, 복사는 D2 |
| 한글 조합 글자의 커서 칸 | cargo `tests/app_flow.rs::the_cursor_column_advances_two_cells_per_composed_hangul_syllable_and_hides_when_asked` | 넓은 글자는 두 칸씩, 한 칸 글자는 한 칸, 왼쪽 이동도 칸 단위. `DOCENT_HARDWARE_CURSOR=0` 이면 진짜 커서를 숨긴다 |
| 즐겨찾기 | cargo `tests/app_flow.rs::favorites_show_at_once_are_saved_on_the_server_and_toggle_from_the_selector_too` | 0.x 직접 시험이 없던 낙관적 갱신, 저장, 선택창 Ctrl+F |
| 긴 대화 PageUp, PageDown | cargo `tests/app_flow.rs::a_long_conversation_scrolls_by_pages_and_follows_the_bottom_again` | 0.x 직접 시험이 없던 쪽 단위 스크롤과 맨 아래 따라가기(휠은 D2) |
| 현재 폴더의 세션이 기본 | cargo `tests/app_pickers.rs::the_session_picker_starts_on_the_session_of_the_current_folder` | 0.x 직접 시험이 없던 `defaultIndex`(893행) |
| `docent tui` 인자와 종료 코드 | cargo `crates/docent/tests/tui_cli.rs`(7건)와 단위 `crates/docent/src/tui.rs` 의 `only_http_origins_are_accepted_and_default_ports_vanish` | usage 2, 나쁜 주소 2, 값 없는 옵션 2, TTY 아님 1, 도움말 0, 별칭 `docent-tui` |
| 단위 | `app::util::tests`(상대 시각, 위아래 이동, 줄임, 제어열 지움), `app::tests::base64_matches_the_standard_alphabet_and_padding` | 0.x 의 순수 도우미 |

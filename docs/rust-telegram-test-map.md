# 텔레그램 봇 시험 대응표 (Rust 1.0, 슬라이스 D2)

0.x `tests/telegram-bot.test.mjs` 81개가 Rust 에서 어디로 갔는지 적는다. 0.x 시험은 봇을 `createTelegramBot` 에 포트(가짜 `subscribe`, `open`, `checkUpdate` 등)를 꽂아 시험했다.
Rust 의 봇은 서버의 `App`(허브, 설명 엔진, 설정, peers)을 직접 부르므로 같은 방식은 쓸 수 없다. 그래서 가짜 Telegram 서버, 실제 `App`, 세션 파일, (설명이 필요할 때) 가짜 omp 를 쓰는 바깥 시험으로 옮겼다.
새 시험은 `crates/docent-server/tests/` 에 있다.

- `telegram_bot.rs` 43개: 짝짓기, 따라가기, 메뉴, 카드, 상태 파일, 오류 처리, 업데이트, 설정. 모델을 부르지 않는다.
- `telegram_ask.rs` 13개: 질문, 초안, 대기열, 멈춤, 바로잡기, 카드 버튼, 미리 설명. 가짜 omp(sh 스크립트, 문 파일이 있는 동안 답을 붙든다)를 쓰고 `cfg(unix)` 다.
- `telegram_common/mod.rs`: 가짜 Bot API 서버, 가짜 업데이트 포트(`FakeUpdates`), 임시 서버 조립.
- `telegram_api.rs` 8개, `telegram_start.rs` 1개: D1 몫(Bot API 호출, 수명).
- `docent-server` 안 단위 시험: `telegram::state`, `telegram::pair`, `telegram::bot`(명령 해석, 버튼 데이터).

`telegram-server.test.mjs` 11개(`DOCENT_BIN` 으로 실제 서버)는 그대로 쓰고 11/11 통과한다. 재현:

```sh
export CARGO_BUILD_JOBS=2 CARGO_TARGET_DIR=$HOME/.cache/docent-rust-target
nice -n 10 cargo build
unset DOCENT_RELEASE_ASSET
DOCENT_BIN=$CARGO_TARGET_DIR/debug/docent DOCENT_NO_KEYRING=1 \
  DOCENT_NOT_INSTALLABLE_REASON="<update.rs 의 NOT_INSTALLABLE_REASON, 작은따옴표는 . 으로 바꾼 정규식 안전형>" \
  nice -n 10 node --test --test-concurrency=2 tests/telegram-server.test.mjs
```

## 요약

| 구분 | 개수 | 뜻 |
|---|---|---|
| 옮김 | 74 | 새 cargo 바깥 시험이 같은 동작을 지킨다. 일부만 옮긴 것은 비고에 적었다 |
| 겹침 | 3 | `telegram-server` 시험이 이미 지킨다(5, 62, 80번). 62와 80은 cargo 시험도 더 지킨다 |
| 뺌 | 4 | 시험할 수 없거나 같은 일을 다른 시험이 지킨다(9, 21, 79, 81번). 이유는 아래 |

## 대응

시험 이름은 줄 번호와 함께 적는다. 새 시험은 파일 이름 뒤 `::` 로 적는다(`bot` 은 `telegram_bot.rs`, `ask` 는 `telegram_ask.rs`).

| # | 0.x 시험 | 구분 | Rust 시험 | 비고 |
|---|---|---|---|---|
| 1 | 257 시작하면 getMe 로 이름을 얻고 명령을 영어 소문자 이름으로 등록 | 옮김 | bot::start_names_the_bot_and_registers_lowercase_commands | |
| 2 | 266 주인이 아닌 사람과 그룹 채팅은 아무 일도 일으키지 않는다 | 옮김 | bot::strangers_groups_and_foreign_buttons_do_nothing | |
| 3 | 279 주인이 아닌 계정의 콜백 버튼은 open 도 답도 만들지 않는다 | 옮김 | bot::strangers_groups_and_foreign_buttons_do_nothing | |
| 4 | 288 맞는 코드로 /start 하면 주인이 저장되고 파일이 지워지고 답 하나와 구독 하나 | 옮김 | bot::pairing_saves_the_owner_removes_the_file_and_answers_once | 구독은 따라가기 상태로 본다 |
| 5 | 305 틀린 코드와 만료된 코드에는 아무 호출도 하지 않는다 | 겹침 | telegram-server 짝짓기 2개 | |
| 6 | 316 주인이 코드 없이 /start 하면 도움말 하나 | 옮김 | bot::the_owner_gets_help_for_start_without_a_code | |
| 7 | 325 다시 짝짓기: 새 주인의 글만 처리되고 이전 주인의 글은 무시 | 옮김 | bot::pairing_again_hands_the_bot_to_the_new_account_and_clears_old_buttons | 이전 주인의 메시지, 버튼, 질문 대상 기록 비움까지 본다 |
| 8 | 338 다른 계정으로 다시 짝짓기하면 진행 중인 설명을 멈추고 그 출력이 새 계정에 가지 않는다 | 옮김 | ask::pairing_a_new_account_cancels_the_explanation_and_drops_its_output | |
| 9 | 368 다시 짝짓기한 뒤 늦게 끝난 open 의 오류와 던진 오류는 아무도 받지 못한다 | 뺌 | | `open` 을 던지게 하는 포트가 없다. 늦게 끝난 결과를 버리는 규칙(`epoch` 검사)은 8번이 지킨다 |
| 10 | 393 자동 따라가기: 시작하면 첫 세션을 구독하고 첫 항목이 바뀌면 옮기며 안내 | 바뀜 | bot::without_a_choice_nothing_is_followed_and_no_card_is_sent, bot::a_newer_session_does_not_take_over_the_chosen_one, bot::an_old_automatic_choice_is_dropped_once_with_a_notice | ADR 0099: 자동 따라가기를 없앴다. 고른 세션만 따라간다 |
| 11 | 409 옛 s: 버튼은 계속 동작하고, 직접 고르면 고정되어 옮기지 않는다 | 옮김 | bot::an_old_pick_button_still_works_and_the_old_auto_button_stops_following, bot::the_session_menu_drills_down_goes_back_and_pins_the_choice | ADR 0099: 옛 자동 버튼은 따라가기 멈추기 |
| 12 | 430 자동 따라가기와 첫 연결은 자동 실행 세션을 건너뛴다 | 바뀜 | bot::pairing_saves_the_owner_removes_the_file_and_answers_once | ADR 0099: 첫 연결은 아무것도 따라가지 않고 세션 메뉴를 띄운다 |
| 13 | 459 메뉴: 단계를 내려가고 뒤로, 자동 실행 보기, 제자리 갱신, 고르면 키보드를 없앤다 | 옮김 | bot::the_session_menu_drills_down_goes_back_and_pins_the_choice, bot::the_menu_pages_eight_at_a_time_and_hides_automatic_sessions_until_asked | |
| 14 | 500 메뉴: 8개씩 쪽을 넘기고, 기기가 하나면 단계를 생략하며, 카드 버튼은 만료되지 않는다 | 옮김 | bot::the_menu_pages_eight_at_a_time_and_hides_automatic_sessions_until_asked, bot::the_session_menu_drills_down_goes_back_and_pins_the_choice | 기기 단계 생략은 첫 화면이 곧바로 프로젝트 단계인 것으로 본다. 카드 버튼은 번호표를 저장하는 `telegram.json` 버튼이라 메뉴 만료와 따로이고, 15번이 만료 쪽만 본다 |
| 15 | 520 메뉴: 상태가 없는 옛 메뉴는 안내하고, 같은 내용은 넘기며, 고칠 수 없으면 새로 보낸다 | 옮김 | bot::old_menus_get_a_notice_the_oldest_of_ten_expires_and_edit_failures_resend | |
| 16 | 539 메뉴: 자동 실행 개수는 지금 범위 기준이고, 범위 안에 없으면 토글을 숨긴다 | 옮김 | bot::the_menu_pages_eight_at_a_time_and_hides_automatic_sessions_until_asked, bot::old_menus_get_a_notice_the_oldest_of_ten_expires_and_edit_failures_resend | 개수 표시와 토글 숨김만 본다. 범위 계산은 `docent-core` 의 `drill` 골든이 지킨다 |
| 17 | 550 메뉴: 사람 세션이 없으면 안내하고, 그사이 목록이 비면 열려 있는 세션이 없다고 한다 | 옮김 | bot::a_menu_with_only_automatic_sessions_says_so_and_a_list_that_emptied_says_nothing_is_open | |
| 18 | 561 메뉴: 목록을 읽지 못하면 짧게 안내하고, 열 개를 넘게 열면 가장 오래된 메뉴는 만료 | 옮김 | bot::old_menus_get_a_notice_the_oldest_of_ten_expires_and_edit_failures_resend | 열 개 만료만 본다. 세션 목록 읽기 실패는 일으킬 방법이 없어 시험하지 않았다(`read_sessions` 가 None 이면 안내 한 줄) |
| 19 | 576 카드의 세션 정보 세 줄은 미리 설명 뒤와 /cards 다시 보기에도 같고, /지금 과 /설정이 세션 정보를 보인다 | 옮김 | bot::a_new_question_card_is_announced_once_with_three_buttons, bot::cards_command_lists_received_cards_and_a_button_shows_one_again, bot::status_aliases_and_non_text_messages, ask::a_pre_explained_card_is_edited_in_place_and_easy_reuses_the_stored_answer | /설정의 세션 정보 줄은 시험하지 않았다(같은 `place_line`) |
| 20 | 600 모든 메뉴와 카드 출력에 가운뎃점과 엠 대시가 없다 | 옮김 | bot::no_message_or_button_uses_a_middle_dot_or_an_em_dash | |
| 21 | 614 subscribe 가 던지면 안내 하나만 보내고 예외 없이 계속한다 | 뺌 | | 목록에서 세션을 고른 뒤 구독하는 사이 세션이 사라지는 경쟁 상황에서만 생겨 만들기 어렵다 |
| 22 | 624 status().following 은 subscribe 가 돌아온 뒤에만 참이다 | 옮김 | bot::a_saved_choice_that_is_missing_is_kept_and_followed_again_when_it_appears | 1.0 은 구독과 `telegram.json` 저장이 끝난 뒤에 참이 된다. `following` 이 참이면 저장된 상태도 읽힌다 |
| 23 | 636 질문은 작업을 열고 초안을 여러 번 보낸 뒤 HTML 최종 메시지를 보내고 표에 남긴다 | 옮김 | ask::a_question_streams_a_draft_then_sends_html_and_remembers_the_answer | telegram-server (b) 도 같은 흐름을 지킨다 |
| 24 | 669 open 이 저장된 답을 주면 초안 없이 최종 메시지, 저장된 오류와 던진 오류는 오류 문구 | 옮김 | ask::a_failed_explanation_is_reported_and_the_next_question_still_works | 오류 문구만 본다. 질문마다 새 requestId 를 만들므로 저장된 답을 다시 받는 경로는 봇에 없다 |
| 25 | 687 카드 알림은 세션명과 종류, 요약과 버튼 셋이 붙고 같은 thread 는 한 번만 알린다 | 옮김 | bot::a_new_question_card_is_announced_once_with_three_buttons | telegram-server (d) 도 본다 |
| 26 | 710 쉽게 정리하기는 미리 설명한 답이 없으면 요청문과 EASY 와 카드 focus 로 open 한다 | 옮김 | ask::card_buttons_and_replies_ask_about_that_card | open 입력 대신 가짜 omp 가 받은 요청문에 카드 질문 대상이 들었는지 본다. EASY 는 요청에 실려 가는 값이라 직접 보지 못한다 |
| 27 | 726 쉽게 정리하기는 미리 설명한 답이 있으면 모델을 부르지 않고 그 답을 카드에 답장으로 보낸다 | 옮김 | ask::a_pre_explained_card_is_edited_in_place_and_easy_reuses_the_stored_answer | |
| 28 | 748 맥락과 함께 보기는 요청문과 EASY 와 context 방식으로 open 한다 | 옮김 | ask::card_buttons_and_replies_ask_about_that_card | 26번과 같은 방식 |
| 29 | 762 세션 변경하기는 세션 메뉴를 보여 준다 | 옮김 | ask::card_buttons_and_replies_ask_about_that_card | |
| 30 | 774 이미 보낸 카드의 옛 원문 보기 버튼은 계속 전문을 보낸다 | 옮김 | bot::an_old_source_button_resends_the_whole_text | |
| 31 | 784 r 버튼은 evidence 를 불러 원문을 보내고 f 버튼은 방금 답에 이어 묻는다 | 옮김 | bot::the_source_button_of_a_saved_answer_sends_the_saved_excerpt, ask::a_question_streams_a_draft_then_sends_html_and_remembers_the_answer | 원본이 바뀐 경우의 저장된 발췌와 저장된 적 없는 근거를 본다. 원본이 그대로일 때의 앞뒤 문맥은 `/api/evidence` 시험(routes-outer)이 지킨다 |
| 32 | 806 /style 로 고른 설명 방식은 설명 전에 질문과 카드 설명에 붙고 이어 묻기에는 붙지 않는다 | 옮김 | ask::the_chosen_style_is_attached_to_questions_but_not_to_follow_ups, bot::the_style_choice_is_saved_marked_and_shown_in_the_status | 카드의 미리 설명에는 방식이 붙지 않는다(서버가 미리 정한 요청) |
| 33 | 832 오래된 버튼 번호는 안내 문구로만 답한다 | 옮김 | bot::unknown_button_numbers_get_a_notice_and_nothing_else | |
| 34 | 842 카드 알림에 답장하면 그 카드의 focus 로 이어 묻는다 | 옮김 | ask::card_buttons_and_replies_ask_about_that_card | |
| 35 | 854 focus 가 표에 없으면 기록에서 찾고, 기록에도 없으면 오래된 카드라고 안내한다 | 옮김 | ask::an_unknown_reply_target_is_told_to_pick_a_card_again | 기록에 없는 경우만 본다. 기록에서 찾는 경로는 시험하지 않았다 |
| 36 | 869 진행 중에 온 질문은 대기열에 들어가 순서대로 보내지고 다섯을 넘으면 거절된다 | 옮김 | ask::questions_wait_in_line_in_order_and_the_sixth_waiting_one_is_refused | |
| 37 | 891 설명 중 도착한 stopped_message_generation 은 draft_id 가 맞을 때만 cancel 하고 멈췄어요를 보낸다 | 옮김 | ask::stop_and_the_stopped_draft_cancel_the_running_explanation | |
| 38 | 905 /stop 과 한글 별칭 /중단 은 진행 중인 설명을 멈추고 없으면 안내한다 | 옮김 | ask::stop_and_the_stopped_draft_cancel_the_running_explanation, bot::status_aliases_and_non_text_messages | |
| 39 | 917 /steer 는 진행 중이면 steer 를 부르고 없으면 안내한다 | 옮김 | ask::steer_reaches_the_running_explanation, bot::status_aliases_and_non_text_messages | |
| 40 | 929 미리 설명이 없는 카드는 open 을 부르지 않고, ask 가 붙은 카드는 같은 requestId 로 붙어 답이 오면 카드 메시지를 고친다 | 옮김 | ask::a_card_without_a_pre_explanation_never_calls_the_model_by_itself, ask::a_pre_explained_card_is_edited_in_place_and_easy_reuses_the_stored_answer | |
| 41 | 958 카드 고치기가 실패하거나 미리 설명이 실패해도 로그만 남기고 메시지를 더 보내지 않는다 | 옮김 | ask::failing_to_edit_the_card_is_only_logged | 미리 설명 자체의 실패는 로그만 남기는 한 줄(`run_result`)이라 따로 시험하지 않았다 |
| 42 | 977 past 카드: 기준 시각 뒤의 ts 만 알리고 at 은 보지 않으며 ts 없는 카드는 알리지 않는다 | 옮김 | bot::past_cards_are_announced_only_after_the_baseline_and_capped_at_three | 기준 시각 앞뒤만 본다. `at` 무시와 `ts` 없는 카드는 세션 파일로 만들 수 없는 카드라 `docent-core` 의 `watch` 시험이 지킨다 |
| 43 | 991 past 카드: 자동 이동 직전 60초 안에 새 세션이 낸 카드는 이동 뒤 알린다 | 뺌 | | ADR 0099: 자동 이동이 없다 |
| 44 | 1008 past 카드가 5개 몰리면 알림 3개와 더 있어요 한 줄만 보낸다 | 옮김 | bot::past_cards_are_announced_only_after_the_baseline_and_capped_at_three | |
| 45 | 1020 재시작 때 explicit 세션을 다시 구독하고 lastCardAt 이 없으면 봇 시작 시각이 기준이다 | 옮김 | bot::restart_resumes_the_pinned_session_and_the_saved_offset, bot::past_cards_are_announced_only_after_the_baseline_and_capped_at_three | |
| 46 | 1037 lastCardAt 이 있으면 그 시각 뒤 카드만 알린다 | 옮김 | bot::last_card_time_in_the_saved_state_is_the_baseline_after_a_restart | |
| 47 | 1049 저장된 explicit 세션이 목록에 없으면 안내하고 자동 모드로 간다 | 바뀜 | bot::a_saved_choice_that_is_missing_is_kept_and_followed_again_when_it_appears | ADR 0099: 고른 값을 지키고 다시 보이면 이어 붙는다 |
| 48 | 1057 429 는 retry_after 만큼 기다린 뒤 같은 sendMessage 를 한 번 다시 보낸다 | 옮김 | bot::telegram_errors_are_retried_logged_without_the_token_and_do_not_stop_polling | |
| 49 | 1071 스트리밍 중 sendMessage 와 초안이 거부돼도 놓친 거부가 없고 로그에 토큰이 없다 | 옮김 | ask::rejected_drafts_and_messages_are_logged_without_the_token_and_the_explanation_still_finishes | "놓친 거부"(unhandledRejection)는 JS 에만 있는 개념이라 뺐다 |
| 50 | 1092 getUpdates 가 토큰 든 메시지로 실패해도 로그와 상태에 토큰이 없고 다시 받는다 | 옮김 | bot::telegram_errors_are_retried_logged_without_the_token_and_do_not_stop_polling | 연결 실패 쪽은 `telegram_api.rs` 가 지킨다 |
| 51 | 1104 409 는 로그 한 줄을 남기고 conflictMs 만큼 쉰 뒤 다시 받는다 | 옮김 | bot::telegram_errors_are_retried_logged_without_the_token_and_do_not_stop_polling | |
| 52 | 1114 토큰이 틀리면(401) lastError 만 설정하고 서버 쪽으로 예외를 내보내지 않는다 | 옮김 | bot::a_wrong_token_sets_last_error_and_stops_asking | |
| 53 | 1123 stop() 은 429 대기 중이어도 1초 안에 끝난다 | 옮김 | bot::stop_ends_quickly_even_while_waiting_on_a_rate_limit | |
| 54 | 1134 stop() 은 보내기 429 재시도 대기 중이어도 1초 안에 끝난다 | 옮김 | bot::stop_ends_quickly_even_while_waiting_on_a_rate_limit | |
| 55 | 1146 상태 파일: offset 이 재시작 뒤 이어지고 모양이 계획과 같다 | 옮김 | bot::offset_and_unknown_fields_are_saved_with_the_documented_shape, bot::restart_resumes_the_pinned_session_and_the_saved_offset | 1.0 은 모르는 필드를 보존한다 |
| 56 | 1167 상태 파일이 망가져 있으면 빈 상태로 시작하고 로그 한 줄을 남긴다 | 옮김 | bot::a_broken_state_file_starts_empty_with_one_log_line_and_bad_fields_are_dropped | `telegram::state` 단위 시험도 있다 |
| 57 | 1175 한글 별칭과 글이 아닌 메시지, /status, /cards 가 동작한다 | 옮김 | bot::status_aliases_and_non_text_messages, bot::cards_command_lists_received_cards_and_a_button_shows_one_again | 명령 해석은 `telegram::bot` 단위 시험도 있다 |
| 58 | 1197 봇이 보내는 문구에 가운뎃점과 엠 대시가 없다 | 옮김 | bot::no_message_or_button_uses_a_middle_dot_or_an_em_dash | |
| 59 | 1221 업데이트 확인 루프: 버전당 알림 1개, 같은 버전은 다시 알리지 않고 재시작해도 유지되며 더 새 버전은 알린다 | 옮김 | bot::the_daily_check_notifies_once_per_version_and_survives_a_restart | |
| 60 | 1247 주인이 없으면 업데이트 확인도 알림도 하지 않는다 | 옮김 | bot::without_an_owner_nothing_is_checked_or_announced | |
| 61 | 1257 checkUpdate 가 실패해도 메시지는 없고 루프는 계속 돈다 | 옮김 | bot::the_daily_check_notifies_once_per_version_and_survives_a_restart | |
| 62 | 1267 올릴 수 없는 설치면 이유가 있고 버튼이 없다 | 겹침 | telegram-server /update | bot::a_new_version_notice_has_an_install_button_only_when_it_can_be_installed 도 본다 |
| 63 | 1276 /update 와 /업데이트: 최신이면 안내와 peers 줄(확인 실패와 낮은 버전 안내 포함) | 옮김 | bot::update_command_reports_the_latest_version_and_the_peers | |
| 64 | 1292 /update 가 새 버전을 알리면 같은 버전을 하루 확인이 다시 알리지 않는다 | 옮김 | bot::a_new_version_notice_has_an_install_button_only_when_it_can_be_installed, bot::the_daily_check_notifies_once_per_version_and_survives_a_restart | `/update` 가 저장한 알림 기록(`notifiedVersion`)과 하루 확인이 같은 기록을 쓴다 |
| 65 | 1303 /update 확인 실패는 안내하고 토큰을 가린다 | 옮김 | bot::a_new_version_notice_has_an_install_button_only_when_it_can_be_installed | |
| 66 | 1312 버튼 설치: 상태를 먼저 저장하고 시작 메시지를 보낸 뒤 installUpdate 를 정확히 1번 부른다 | 옮김 | bot::the_install_button_saves_the_marker_first_installs_once_and_blocks_a_second_press | |
| 67 | 1333 설치가 끝나기 전 두 번째 누름은 막히고 일반 질문은 그대로 처리된다 | 옮김 | bot::the_install_button_saves_the_marker_first_installs_once_and_blocks_a_second_press | 일반 질문 대신 `/status` 로 본다 |
| 68 | 1354 누를 때 최신이 버튼과 다르면 설치하지 않고 새 버튼을 보낸다 | 옮김 | bot::install_outcomes_a_newer_release_a_failure_and_an_already_current_install | |
| 69 | 1368 installUpdate 가 실패하면 토큰을 가려 알리고 상태의 update 를 지운다 | 옮김 | bot::install_outcomes_a_newer_release_a_failure_and_an_already_current_install | |
| 70 | 1384 installUpdate 가 updated:false 를 돌려주면 update 를 지우고 최신이라고 알린다 | 옮김 | bot::install_outcomes_a_newer_release_a_failure_and_an_already_current_install | |
| 71 | 1395 주인이 아닌 계정의 u 콜백은 설치하지 않는다 | 옮김 | bot::a_stranger_cannot_press_install | |
| 72 | 1406 시작 보고: 버전이 바뀌면 1개, 설치가 끝나지 않았으면 1개, 기록이 없으면 0개 | 옮김 | bot::the_start_report_tells_about_a_new_version_or_an_unfinished_install_once | |
| 73 | 1427 버전이 바뀐 뒤 시작하면 끝난 설치 기록은 알림 없이 정리된다 | 옮김 | bot::the_start_report_tells_about_a_new_version_or_an_unfinished_install_once | |
| 74 | 1436 /status 는 버전과 peers 줄을 보이고 peerVersions 가 실패해도 상태는 온다 | 옮김 | bot::update_command_reports_the_latest_version_and_the_peers, bot::status_aliases_and_non_text_messages | |
| 75 | 1451 손상된 상태 필드는 버리고 시작한다 | 옮김 | bot::a_broken_state_file_starts_empty_with_one_log_line_and_bad_fields_are_dropped | |
| 76 | 1471 시작 보고를 보내지 못하면 기록을 바꾸지 않고 다음 시작이 한 번 알린다 | 옮김 | bot::a_start_report_that_could_not_be_sent_is_kept_for_the_next_start | |
| 77 | 1486 설치 표식을 저장하지 못하면 installUpdate 를 부르지 않고 알린다 | 옮김 | bot::the_install_marker_must_be_saved_or_nothing_is_installed | |
| 78 | 1498 더 새 버전을 알린 뒤에는 하루 확인이 그 버전을 다시 알리지 않는다 | 옮김 | bot::the_daily_check_notifies_once_per_version_and_survives_a_restart | |
| 79 | 1516 표식을 쓰지 못해도 이전 표식은 지워지지 않는다 | 뺌 | | 되돌리는 한 줄(`set_update(previous)`)이 77번의 실패 경로 안에 있다. 이전 표식이 남아 있는 상태는 시작 보고가 지우기 때문에 시험에서 만들기 어렵다 |
| 80 | 1540 /설정은 다른 기기에서 열기와 컴퓨터 연결을 버튼으로 다룬다 | 겹침 | telegram-server /설정 | bot::the_settings_screens_show_the_share_state_and_the_connected_computers, bot::a_peer_can_be_connected_and_disconnected_with_buttons 도 본다. 다른 기기에서 열기 켜기 버튼은 실제 테일스케일을 건드릴 수 있어 누르지 않았다 |
| 81 | 1573 옛 서버와 묶인 봇은 /설정 대신 웹앱을 안내한다 | 뺌 | | Rust 서버는 설정 기능이 늘 있다. 포트를 주입하는 구조가 아니다 |

## 시험하지 못한 것 (미완)

- 실제 Telegram, 실제 omp, 실제 테일스케일은 쓰지 않았다. 다른 기기에서 열기 켜기(`t` 버튼)와 Tailscale에서 찾기(`g` 버튼)의 성공 경로는 사람 확인이 필요하다.
- 세션 목록 읽기 실패 안내, 구독 실패 안내는 일으킬 방법이 없어 시험하지 않았다.
- 설명 요청의 `difficulty`(EASY)는 서버 안에서 요청문으로 바뀌어 가짜 omp 가 직접 보지 못한다.

//! 화면 본체 시험(0.x `tests/terminal.test.mjs` 123~664행): 가짜 omp 를 쓰는 Rust 서버(임시 HOME)에 화면을 붙여 질문, 중단, 대기, 재합류,
//! 초안, 바로잡기, 프로필 전환, 명령을 본다. 대응표는 `docs/rust-terminal-test-map.md`. 서버를 쓰는 시험은 `OMP_BIN` 때문에 하나씩 돈다.
#![cfg(unix)]
mod common;

use common::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typing_a_letter_rewrites_only_the_changed_rows_and_the_real_cursor_follows_the_caret() {
    let f = Fixture::new().await;
    let mut ui = Term::open(&f.url, Stage::Thread).await;
    let line_at = |ui: &Term| ui.rows().get(ui.cursor().expect("커서").0 - 1).cloned().unwrap_or_default();
    // 시작 직후의 기록 불러오기, 버전 확인이 끝나 화면이 멈춘 뒤에 잰다. 그 프레임이 글자 프레임과 겹치면 줄 수가 늘어난다.
    until("기록 불러오기", || !ui.screen().contains("불러오는 중")).await;
    ui.settle().await;
    ui.key("가").await;
    assert!(ui.patched_rows().is_some_and(|rows| rows <= 2), "부분 갱신이어야 해요: {:?}", ui.patched_rows());
    let cursor = ui.cursor().unwrap();
    assert!(cursor.2, "IME 가 붙도록 커서는 보여야 해요");
    assert!(line_at(&ui).starts_with(" 가"), "{}", line_at(&ui));
    assert_eq!(cursor.1, 4, "한 칸 여백과 넓은 한글 한 글자 뒤");
    ui.key("\u{7f}").await;
    assert!(ui.patched_rows().is_some_and(|rows| rows <= 2));
    assert_eq!(ui.cursor().unwrap().1, 2);
    assert!(line_at(&ui).contains("궁금한 내용을 입력하세요"));
    ui.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cursor_column_advances_two_cells_per_composed_hangul_syllable_and_hides_when_asked() {
    let f = Fixture::new().await;
    let mut ui = Term::open(&f.url, Stage::Thread).await;
    ui.settle().await;
    ui.key("한글입력").await;
    // 한 칸 여백 뒤 넓은 글자 네 개: 1 + 2 * 4 + 1(1부터 세는 칸).
    assert_eq!(ui.cursor().map(|c| c.1), Some(10));
    ui.key("a").await;
    assert_eq!(ui.cursor().map(|c| c.1), Some(11), "한 칸 글자는 한 칸");
    ui.key("\u{1b}[D").await;
    assert_eq!(ui.cursor().map(|c| c.1), Some(10), "한 칸 글자 하나만큼 왼쪽으로");
    ui.key("\u{1b}[D").await;
    assert_eq!(ui.cursor().map(|c| c.1), Some(8), "넓은 글자 하나를 건너면 두 칸 줄어든다");
    assert!(ui.cursor().is_some_and(|c| c.2), "기본은 보이는 커서");
    ui.close().await;
    // DOCENT_HARDWARE_CURSOR=0 이면 진짜 커서를 숨긴다.
    let mut hidden = Term::start(&f.url, TermOptions { env: vec![("DOCENT_HARDWARE_CURSOR", "0".to_string())], ..TermOptions::default() });
    until("세션 선택창", || hidden.screen().contains("세션 선택")).await;
    assert_eq!(hidden.cursor().map(|c| c.2), Some(false));
    hidden.close().await;
}

const ANSWER: &str = "설명 깊이와 출력을 줄이지 않은 답변입니다.";

fn rows_after(rows: &[docent_core::js::JsValue], from: usize) -> Vec<(String, String)> {
    rows[from..].iter().map(|row| (text(row.get("question")), text(row.get("thread")))).collect()
}

/// 줄이 ` 한한한…` 꼴(한 칸 여백, 한글만, 끝은 커서 칸)인지.
fn only_hangul(line: &str) -> bool {
    line.strip_prefix(' ').is_some_and(|rest| !rest.trim_end().is_empty() && rest.trim_end().chars().all(|c| c == '한'))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_restores_the_question_and_a_resent_answer_stays_visible() {
    let f = Fixture::new().await;
    f.slow(Some("1"));
    let mut ui = Term::open(&f.url, Stage::Thread).await;
    ui.send("멈춘 질문을 다시 보내요\r");
    until_async("작업 하나", || async { f.jobs().await == 1 }).await;
    ui.send("\u{3}");
    until("중단 안내와 되돌아온 질문", || ui.screen().contains("멈춘 질문을 다시 보내요") && ui.screen().contains("중단했어요")).await;
    assert!(f.history().await.is_empty());
    f.slow(None);
    ui.send("\r");
    until_async("저장된 문답 한 건", || async { f.history().await.len() == 1 }).await;
    until("답변 보임", || ui.screen().contains(ANSWER)).await;
    assert_eq!(f.questions().await, ["멈춘 질문을 다시 보내요"]);
    ui.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enter_during_an_explanation_becomes_a_queued_question_sent_after_the_answer() {
    let f = Fixture::new().await;
    f.slow(Some("0.5"));
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.send("첫 질문\r");
    until("첫 설명 시작", || f.explanations() >= 1).await;
    ui.key("이어서 물을 질문\r").await;
    until("대기 질문 표시", || ui.screen().contains("대기 질문 1")).await;
    assert_eq!(f.jobs().await, 1, "대기 질문은 진행 중인 설명이 끝나기를 기다린다");
    f.slow(None);
    until_async("문답 두 건", || async { f.history().await.len() == 2 }).await;
    assert_eq!(f.questions().await, ["첫 질문", "이어서 물을 질문"]);
    until("끝 안내와 대기 표시 사라짐", || ui.screen().contains("설명이 끝났어요") && !ui.screen().contains("대기 질문 1")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disconnected_explanation_rejoins_the_same_request_and_a_question_typed_meanwhile_waits_its_turn() {
    let f = Fixture::new().await;
    f.slow(Some("0.1"));
    let proxy = CutProxy::start(&f.url).await;
    let mut ui = Term::open(&proxy.url, Stage::Thread).await;
    ui.send("연결이 끊겨도 한 번만 설명해요\r");
    until("끊김 안내", || ui.screen().contains("연결이 끊겼어요")).await;
    ui.key("중복 요청을 보내면 안 돼요\r").await;
    assert_eq!(lock(&proxy.asks).len(), 1, "끊긴 동안 친 질문은 다시 붙은 답이 오기 전에는 보내지 않는다");
    assert!(ui.screen().contains("대기 질문 1"), "{}", ui.screen());
    ui.send("\u{12}\u{12}");
    until("재합류한 답", || ui.screen().contains(ANSWER)).await;
    let asks = lock(&proxy.asks).clone();
    assert_eq!(asks[1], asks[0], "다시 붙을 때는 같은 본문");
    until_async("문답 두 건", || async { f.history().await.len() == 2 }).await;
    assert_eq!(f.questions().await, ["연결이 끊겨도 한 번만 설명해요", "중복 요청을 보내면 안 돼요"]);
    let asked: Vec<String> = lock(&proxy.asks).iter().map(|ask| text(ask.get("question"))).collect();
    assert_eq!(asked, ["연결이 끊겨도 한 번만 설명해요", "연결이 끊겨도 한 번만 설명해요", "중복 요청을 보내면 안 돼요"]);
    assert_eq!(f.explanations(), 2, "다시 붙은 요청은 한 번만 설명한다");
    ui.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn composer_letters_stay_literal_and_picker_cancellation_keeps_the_draft_and_caret() {
    let f = Fixture::new().await;
    let mut ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("qi! 가나\u{1b}[D").await;
    for shortcut in ["\u{10}", "\u{14}", "\u{f}", "\u{7}"] {
        ui.key(shortcut).await;
        ui.key("\u{1b}").await;
    }
    ui.resize(40, 16).await;
    assert!(ui.rows().len() <= 16, "입력창과 상태줄은 터미널 안에 들어가야 해요");
    ui.resize(84, 31).await;
    ui.key("\u{3}").await;
    ui.send("X\r");
    until_async("문답 한 건", || async { f.history().await.len() == 1 }).await;
    assert_eq!(f.questions().await, ["qi! 가X나"]);
    ui.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conversation_drafts_stay_separate_and_a_saved_answer_selection_neither_calls_the_model_nor_changes_its_thread() {
    let f = Fixture::new().await;
    f.ask("a-one", "A 첫 질문", Some(("대화 A", "A 질문 대상"))).await;
    f.ask("a-two", "A 두 번째 질문", Some(("대화 A", "A 질문 대상"))).await;
    f.ask("b-one", "B 첫 질문", Some(("대화 B", "B 질문 대상"))).await;
    let original = f.history().await;
    let thread_of = |question: &str| text(original.iter().find(|row| text(row.get("question")) == question).unwrap().get("thread"));
    let (thread_a, thread_b) = (thread_of("A 첫 질문"), thread_of("B 첫 질문"));
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("전체 초안").await;
    ui.choose("\u{14}", "대화 A").await;
    ui.key("A 초안").await;
    ui.choose("\u{14}", "대화 B").await;
    ui.key("B 초안").await;
    ui.choose("\u{14}", "대화 A").await;
    ui.key("\u{1}앞-").await;
    ui.choose("\u{f}", "A 첫 질문").await;
    assert_eq!(f.explanations(), 3, "이동만으로는 설명 모델을 부르지 않는다");
    ui.send("\r");
    until_async("문답 네 건", || async { f.history().await.len() == 4 }).await;
    ui.choose("\u{14}", "대화 B").await;
    ui.send("\r");
    until_async("문답 다섯 건", || async { f.history().await.len() == 5 }).await;
    ui.choose("\u{14}", "세션 전체").await;
    ui.send("\r");
    until_async("문답 여섯 건", || async { f.history().await.len() == 6 }).await;
    let rows = f.history().await;
    assert_eq!(rows_after(&rows, 3), [("앞-A 초안".to_string(), thread_a), ("B 초안".to_string(), thread_b), ("전체 초안".to_string(), String::new())]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steering_restores_the_next_question_draft_and_keeps_the_correction_in_the_original_record() {
    let f = Fixture::new().await;
    f.slow(Some("1"));
    let mut ui = Term::open(&f.url, Stage::Thread).await;
    ui.send("원래 질문\r");
    until("설명 시작", || f.explanations() >= 1).await;
    ui.key("다음 질문 초안").await;
    ui.key("\u{13}").await;
    f.slow(None);
    ui.send("보정을 반영해줘\r");
    until_async("문답 한 건", || async { f.history().await.len() == 1 }).await;
    until("되돌아온 초안과 보정", || ui.screen().contains("다음 질문 초안") && ui.screen().contains("보정을 반영했어요.")).await;
    ui.send("\r");
    until_async("문답 두 건", || async { f.history().await.len() == 2 }).await;
    let rows = f.history().await;
    assert_eq!(f.questions().await, ["원래 질문", "다음 질문 초안"]);
    assert_eq!(rows[0].get("steers"), &j(r#"["보정을 반영해줘"]"#));
    ui.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switching_profiles_restores_each_composers_draft_without_sending_it_under_the_other_profile() {
    let f = Fixture::new().await;
    let other = f.create_profile("다른 프로필").await;
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("기본 프로필의 초안").await;
    ui.choose("\u{7}", "다른 프로필").await;
    ui.key("다른 프로필의 초안").await;
    ui.choose("\u{7}", "기본 (기본)").await;
    ui.send("\r");
    until_async("기본 프로필 문답", || async { f.history_of("default").await.len() == 1 }).await;
    assert_eq!(text(f.history_of("default").await[0].get("question")), "기본 프로필의 초안");
    assert!(f.history_of(&other).await.is_empty());
    ui.choose("\u{7}", "다른 프로필").await;
    ui.send("\r");
    until_async("다른 프로필 문답", || async { f.history_of(&other).await.len() == 1 }).await;
    assert_eq!(text(f.history_of(&other).await[0].get("question")), "다른 프로필의 초안");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_real_cursor_stays_on_the_editing_point_through_soft_wraps_and_resize() {
    let f = Fixture::new().await;
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.settle().await;
    let line_at = |ui: &Term| ui.rows().get(ui.cursor().unwrap().0 - 1).cloned().unwrap_or_default();
    ui.key(&"한".repeat(500)).await;
    ui.settle().await;
    assert!(only_hangul(&line_at(&ui)), "줄 넘김이 있는 글은 캐럿과 함께 스크롤한다: {:?}", line_at(&ui));
    assert_eq!(ui.cursor().unwrap().1, 2 + 2 * (500 % 41), "82칸에 한 줄 41글자");
    ui.resize(40, 16).await;
    assert!(ui.cursor().unwrap().0 <= 16, "좁힌 터미널 안에 있어야 해요");
    assert!(only_hangul(&line_at(&ui)), "{:?}", line_at(&ui));
    assert_eq!(ui.cursor().unwrap().1, 2 + 2 * (500 % 19), "38칸에 한 줄 19글자");
    ui.key("\u{1}").await;
    assert!(line_at(&ui).starts_with(" 한"), "{:?}", line_at(&ui));
    assert_eq!(ui.cursor().unwrap().1, 2, "처음으로 가면 첫 글자 위");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_whole_session_answer_picker_excludes_answers_from_card_threads() {
    let f = Fixture::new().await;
    f.ask("whole", "전체 대상 질문", None).await;
    f.ask("card", "카드 대상 질문", Some(("카드 대화", "다른 질문 대상"))).await;
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("\u{f}").await;
    assert!(ui.screen().contains("전체 대상 질문"));
    assert!(!ui.screen().contains("카드 대상 질문"));
    ui.key("\r").await;
    ui.send("선택한 전체 대화에 이어 묻기\r");
    until_async("문답 세 건", || async { f.history().await.len() == 3 }).await;
    let rows = f.history().await;
    let row = rows.iter().find(|row| text(row.get("question")) == "선택한 전체 대화에 이어 묻기").unwrap();
    assert_eq!(text(row.get("thread")), "");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_whole_session_conversation_shows_its_re_explained_answer_and_lists_no_separate_saved_conversation() {
    let f = Fixture::new().await;
    f.ask("whole", "전체 대상 질문", None).await;
    let first = f.history().await.remove(0);
    let (label, focus) = docent_core::conversations::answer_focus(first.get("answer"));
    f.ask("again", "다른 방식으로 다시 설명해줘", Some((&label, &focus))).await;
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("\u{f}").await;
    assert!(ui.screen().contains("전체 대상 질문"), "{}", ui.screen());
    assert!(ui.screen().contains("다른 방식으로 다시 설명해줘"), "{}", ui.screen());
    ui.key("\u{1b}").await;
    ui.key("\u{14}").await;
    assert!(ui.screen().contains("대화 선택"), "{}", ui.screen());
    assert!(ui.screen().contains("저장 0"), "{}", ui.screen());
    assert!(!ui.screen().contains("저장 대화"), "{}", ui.screen());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_does_not_overwrite_a_newer_unsent_composer_draft() {
    let f = Fixture::new().await;
    f.slow(Some("1"));
    let mut ui = Term::open(&f.url, Stage::Thread).await;
    ui.send("중단할 질문\r");
    until("설명 시작", || f.explanations() >= 1).await;
    ui.key("이미 작성한 다음 질문").await;
    ui.send("\u{3}");
    until("중단 안내와 새 초안", || ui.screen().contains("중단했어요") && ui.screen().contains("이미 작성한 다음 질문")).await;
    f.slow(None);
    ui.send("\r");
    until_async("문답 한 건", || async { f.history().await.len() == 1 }).await;
    assert_eq!(f.questions().await, ["이미 작성한 다음 질문"]);
    ui.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trigger_menus_switch_conversation_and_settings_in_place_and_never_send_the_trigger_as_a_question() {
    let f = Fixture::new().await;
    f.ask("card", "카드 첫 질문", Some(("카드 대화", "카드 질문 대상"))).await;
    let card_thread = text(f.history().await[0].get("thread"));
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("/대").await;
    assert!(ui.screen().contains("/대화"), "{}", ui.screen());
    ui.key("\r").await;
    until("대화 선택창", || ui.screen().contains("대화 선택") && ui.screen().contains("카드 대화")).await;
    ui.key("카드").await;
    ui.key("\r").await;
    ui.send("카드에 이어 묻기\r");
    until_async("문답 두 건", || async { f.history().await.len() == 2 }).await;
    let rows = f.history().await;
    assert_eq!(rows_after(&rows, 0), [("카드 첫 질문".to_string(), card_thread.clone()), ("카드에 이어 묻기".to_string(), card_thread)]);
    ui.key("$hard").await;
    ui.key("\r").await;
    until_async("깊이 HARD", || async { text(f.default_profile().await.get("defaultDifficulty")) == "HARD" }).await;
    assert_eq!(f.explanations(), 2, "메뉴는 설명 모델을 부르지 않는다");
}

/// 줄에서 `/이름 (영문)` 꼴 명령 하나.
fn command_in(row: &str) -> Option<String> {
    row.match_indices('/').find_map(|(at, _)| {
        let rest = &row[at + 1..];
        let (name, tail) = rest.split_once(' ')?;
        let english = tail.strip_prefix('(')?.split_once(')')?.0;
        (!name.is_empty() && !english.is_empty() && english.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then(|| format!("{name} {english}"))
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commands_show_korean_and_english_names_and_either_name_runs_the_command() {
    let f = Fixture::new().await;
    let mut ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("/s").await;
    let listed: Vec<String> = ui.rows().iter().filter_map(|row| command_in(row)).collect();
    assert_eq!(listed[..2], ["세션 session", "설정 settings"], "{}", ui.screen());
    ui.key("\u{15}").await;
    ui.key("/exit").await;
    assert!(ui.selected_row().contains("/종료 (exit)"), "{}", ui.screen());
    ui.send("\r");
    ui.finished().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_closes_the_terminal_and_asks_the_launcher_to_reopen_the_same_session() {
    let f = Fixture::new().await;
    let mut ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("/restart").await;
    assert!(ui.screen().contains("/재시작 (restart)"), "{}", ui.screen());
    ui.send("\r");
    let outcome = ui.finished().await;
    assert_eq!((outcome.restart, outcome.session.as_deref()), (true, Some(SESSION)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_review_command_opens_the_searchable_glossary_selector_without_calling_the_model() {
    let f = Fixture::new().await;
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("/review").await;
    assert!(ui.screen().contains("/복습 (review)"), "{}", ui.screen());
    ui.key("\r").await;
    until("복습 선택창", || ui.screen().contains("배운 내용 다시보기")).await;
    until("용어 사전 응답", || ui.screen().contains("아직 모인 용어가 없어요")).await;
    assert_eq!(f.explanations(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leading_at_hash_dollar_opens_its_selector_instead_of_entering_the_draft_and_a_leading_space_keeps_it_literal() {
    let f = Fixture::new().await;
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("#1 오류가 뭐야").await;
    assert!(ui.screen().contains("대화 선택") && ui.screen().contains("맞는 대화가 없어요"), "{}", ui.screen());
    assert_eq!(ui.cursor().unwrap().0, 7, "선택창이 열려 있으면 커서는 검색창 안: 네 줄 상자 머리 아래");
    ui.key("\r").await;
    assert!(f.history().await.is_empty());
    ui.key("\u{1b}").await;
    assert!(ui.screen().contains("대화 선택"), "첫 Esc 는 검색어만 지운다");
    ui.key("\u{1b}").await;
    assert!(!ui.screen().contains("대화 선택"), "두 번째 Esc 가 닫는다");
    ui.key(" #1 오류가 뭐야").await;
    ui.send("\r");
    until_async("문답 한 건", || async { f.history().await.len() == 1 }).await;
    assert_eq!(f.questions().await, ["#1 오류가 뭐야"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn choosing_a_setting_keeps_the_selector_open_and_moves_the_check_mark() {
    let f = Fixture::new().await;
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("$hard").await;
    ui.key("\r").await;
    until("HARD 에 체크", || ui.rows().iter().any(|row| row.contains("HARD") && row.contains('✓'))).await;
    assert!(ui.screen().contains("설정"), "다음 변경을 위해 창이 남아 있다");
    assert_eq!(text(f.default_profile().await.get("defaultDifficulty")), "HARD");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn esc_in_a_conversation_opens_the_list_with_the_current_conversation_selected() {
    let f = Fixture::new().await;
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.key("\u{1b}").await;
    assert!(ui.screen().contains("대화 선택"));
    assert!(ui.selected_row().contains("세션 전체 대화"), "{}", ui.screen());
    ui.key("\u{1b}").await;
    assert!(!ui.screen().contains("대화 선택"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_settings_selector_defaults_to_the_sessions_model_and_a_model_scope_narrows_the_model_list() {
    let f = Fixture::new().await;
    f.append_session(r#"{"type":"assistant","uuid":"m1","timestamp":"2026-01-01T00:01:00Z","message":{"role":"assistant","model":"other","content":[{"type":"text","text":"작업했어요."}]}}"#);
    let ui = Term::open(&f.url, Stage::Thread).await;
    until("상태줄의 세션 모델", || ui.rows().iter().rev().take(2).any(|row| row.contains("Other"))).await;
    ui.key("$").await;
    until("모델 목록", || ui.screen().contains("Cheap") && ui.screen().contains("Other")).await;
    let default_row = ui.rows().into_iter().find(|row| row.contains("세션 모델 (기본)")).unwrap_or_default();
    assert!(default_row.contains('✓') || default_row.contains('+'), "세션 모델이 체크된 기본이다: {default_row}");
    ui.key("범위").await;
    assert!(ui.screen().contains("범위 정하기"));
    ui.key("\r").await;
    assert!(ui.screen().contains("모델 범위") && ui.screen().contains("범위 저장 (0개)"), "{}", ui.screen());
    ui.key("\u{1b}[B").await;
    ui.key("\u{1b}[B").await;
    ui.key("\r").await;
    assert!(ui.screen().contains("범위 저장 (1개)"));
    ui.key("\u{1b}[A").await;
    ui.key("\u{1b}[A").await;
    ui.key("\r").await;
    until_async("범위 저장", || async { f.default_profile().await.get("modelScope").as_array().is_some_and(|scope| scope.len() == 1) }).await;
    assert_eq!(f.default_profile().await.get("modelScope"), &j(&format!(r#"["{SECOND_MODEL}"]"#)));
    // 저장 응답이 와야 범위 선택기가 닫힌다. 닫히기 전에 친 글자는 선택기가 먹는다(닫힌 뒤 상태줄에도 "모델 범위" 가 남으니 저장 항목으로 본다).
    until("범위 선택기 닫힘", || !ui.screen().contains("범위 저장 (")).await;
    ui.key("$cheap").await;
    until("범위 밖 모델은 설정 목록에서 숨는다", || ui.screen().contains("맞는 설정이 없어요")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn favorites_show_at_once_are_saved_on_the_server_and_toggle_from_the_selector_too() {
    let f = Fixture::new().await;
    f.ask("card", "카드 첫 질문", Some(("카드 대화", "카드 질문 대상"))).await;
    let thread = text(f.history().await[0].get("thread"));
    let ui = Term::open(&f.url, Stage::Thread).await;
    ui.choose("\u{14}", "카드 대화").await;
    until("즐겨찾기 0 표시", || ui.screen().contains("즐겨찾기 0")).await;
    ui.key("\u{6}").await;
    assert!(ui.screen().contains("즐겨찾기 1"), "먼저 화면에 반영한다\n{}", ui.screen());
    until_async("서버에 저장", || async { f.favorites().await == [thread.clone()] }).await;
    until("저장 안내", || ui.screen().contains("즐겨찾기에 넣었어요.")).await;
    ui.key("\u{6}").await;
    until_async("서버에서 뺌", || async { f.favorites().await.is_empty() }).await;
    until("뺌 안내", || ui.screen().contains("즐겨찾기에서 뺐어요.") && ui.screen().contains("즐겨찾기 0")).await;
    // 선택창에서도 Ctrl+F 로 고른 대화를 즐겨찾기한다.
    ui.key("\u{14}").await;
    for _ in 0..5 {
        if ui.selected_row().contains("카드 대화") {
            break;
        }
        ui.key("\u{1b}[B").await;
    }
    assert!(ui.selected_row().contains("카드 대화"), "{}", ui.screen());
    ui.key("\u{6}").await;
    until_async("서버에 저장", || async { f.favorites().await == [thread.clone()] }).await;
    until("별표", || ui.rows().iter().any(|row| row.contains("카드 대화") && row.contains('★'))).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_conversation_scrolls_by_pages_and_follows_the_bottom_again() {
    let f = Fixture::new().await;
    for i in 1..=25 {
        f.ask(&format!("page-{i}"), &format!("질문 {i:02}"), None).await;
    }
    let ui = Term::open(&f.url, Stage::Thread).await;
    until("맨 아래", || ui.screen().contains("질문 25")).await;
    assert!(!ui.screen().contains("질문 01"));
    ui.send(&"\u{1b}[5~".repeat(40));
    ui.settle().await;
    assert!(ui.screen().contains("질문 01") && !ui.screen().contains("질문 25"), "맨 위까지 올라갔다\n{}", ui.screen());
    assert!(ui.rows().iter().any(|row| row.contains('%')), "스크롤 위치가 상태줄에 보인다");
    ui.send(&"\u{1b}[6~".repeat(40));
    ui.settle().await;
    assert!(ui.screen().contains("질문 25"), "맨 아래로 돌아왔다\n{}", ui.screen());
    ui.key("새 질문\r").await;
    until("새 답까지 따라간다", || ui.screen().contains("새 질문") && ui.screen().contains("설명이 끝났어요")).await;
}

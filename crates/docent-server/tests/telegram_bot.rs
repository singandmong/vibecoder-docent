//! 도슨트 봇 본체의 바깥 시험(가짜 Telegram 서버, 실제 `App`). 0.x `telegram-bot.test.mjs` 81개 중 `telegram-server` 시험과 겹치지 않는 동작을 옮긴 것이다.
//! 시험 이름과 옛 시험의 대응은 `docs/rust-telegram-test-map.md`. 모델(omp)을 부르는 동작은 `telegram_ask.rs`.
mod telegram_common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use docent_core::js::{JsValue, to_iso_string};
use telegram_common::*;

const CODE: &str = "pair-code_ABC123";
const QUESTION: &str = "보유 계정 기준으로 어디에 리얼타임을 둘까?";

fn iso_in(minutes: i64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as f64;
    to_iso_string(now + minutes as f64 * 60_000.0).unwrap()
}

fn is_card(text: &str) -> bool {
    text.lines().any(|line| line == "질문" || (line.starts_with("질문 ") && line.chars().count() == 8))
}

fn cards(rig: &Rig) -> Vec<String> {
    rig.fake.texts().into_iter().filter(|t| is_card(t)).collect()
}

fn valid_pair() -> Option<String> {
    Some(format!(r#"{{"code":"{CODE}","expiresAt":{}}}"#, (SystemTime::now().duration_since(UNIX_EPOCH).unwrap() + Duration::from_secs(600)).as_millis()))
}

#[tokio::test]
async fn start_names_the_bot_and_registers_lowercase_commands() {
    let rig = rig(Opts::default()).await;
    until("username", || rig.status().get("username").truthy()).await;
    until("commands", || rig.fake.count("setMyCommands") == 1).await;
    let commands = rig.fake.calls("setMyCommands")[0].get("commands").as_array().cloned().unwrap();
    let names: Vec<String> = commands.iter().map(|c| text_of(c.get("command"))).collect();
    assert_eq!(names.len(), 10);
    assert_eq!(names[0], "start");
    assert!(names.iter().all(|n| n.bytes().all(|b| b.is_ascii_lowercase())), "{names:?}");
}

#[tokio::test]
async fn strangers_groups_and_foreign_buttons_do_nothing() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    let before = (rig.fake.count("sendMessage"), rig.fake.count("answerCallbackQuery"));
    rig.fake.say(7, "지금 뭐 했어?");
    rig.fake.say_in_group(OWNER, "지금 뭐 했어?");
    rig.fake.press(7, "e:1", 5);
    let last = rig.fake.press(7, "m:1:s:0", 5);
    rig.send(last).await;
    assert_eq!((rig.fake.count("sendMessage"), rig.fake.count("answerCallbackQuery"), rig.fake.count("editMessageText")), (before.0, before.1, 0));
}

#[tokio::test]
async fn pairing_saves_the_owner_removes_the_file_and_answers_once() {
    let rig = rig(Opts { owner: None, pair: valid_pair(), ..Opts::default() }).await;
    until("started", || rig.status().get("username").truthy()).await;
    assert!(!rig.status().get("paired").truthy());
    let id = rig.fake.say(99, &format!("/start {CODE}"));
    rig.send(id).await;
    assert_eq!(rig.config().get("telegram").get("owner"), &JsValue::Number(99.0));
    assert!(!rig.state_dir().join("telegram-pair.json").exists());
    let replies: Vec<String> = rig.fake.texts().into_iter().filter(|t| t.starts_with("연결했어요.")).collect();
    assert_eq!(replies, ["연결했어요. 알림 받을 세션을 골라 주세요. 고른 세션만 알려요."], "{:?}", rig.fake.texts());
    // 바로 세션 메뉴를 띄우고, 고르기 전에는 아무 세션도 따라가지 않는다.
    assert!(text_of(rig.fake.shown().unwrap().1.get("text")).starts_with("어떤 세션을 따라갈까요?"));
    assert!(!rig.is_following());
    assert!(rig.status().get("paired").truthy());
}

#[tokio::test]
async fn the_owner_gets_help_for_start_without_a_code() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    let id = rig.fake.say(OWNER, "/start");
    rig.send(id).await;
    let help: Vec<String> = rig.fake.texts().into_iter().filter(|t| t.starts_with("도슨트 봇이에요.")).collect();
    assert_eq!(help.len(), 1);
    assert!(help[0].contains("/update 새 버전 확인하고 올리기"));
}

#[tokio::test]
async fn pairing_again_hands_the_bot_to_the_new_account_and_clears_old_buttons() {
    let state = r#"{"future":1,"focuses":{"t1":{"label":"x","text":"y"}},"buttons":{"5":{"kind":"e","sessionId":"claude:a/s.jsonl","thread":"t1"}},"messages":[[7,{"sessionId":"claude:a/s.jsonl","thread":"t1"}]]}"#;
    let rig = rig(Opts { pair: valid_pair(), state: Some(state.to_string()), ..Opts::default() }).await;
    rig.following().await;
    let id = rig.fake.say(99, &format!("/start {CODE}"));
    rig.send(id).await;
    assert_eq!(rig.config().get("telegram").get("owner"), &JsValue::Number(99.0));
    let saved = rig.saved();
    assert_eq!((saved.get("focuses"), saved.get("buttons"), saved.get("messages")), (&docent_server::jv::object([]), &docent_server::jv::object([]), &JsValue::Array(vec![])));
    assert_eq!(saved.get("future"), &JsValue::Number(1.0), "모르는 필드는 남는다");
    // 이전 주인의 글은 무시하고 새 주인의 글만 처리한다.
    let before = rig.fake.count("sendMessage");
    rig.fake.say(OWNER, "/status");
    let id = rig.fake.say(99, "/status");
    rig.send(id).await;
    assert_eq!(rig.fake.count("sendMessage"), before + 1);
    assert!(rig.fake.texts().last().unwrap().starts_with("버전: v0.33.0"));
}

#[tokio::test]
async fn without_a_choice_nothing_is_followed_and_no_card_is_sent() {
    let lines = vec![question_line("q", &iso_in(1), QUESTION)];
    let rig = rig(Opts { sessions: vec![Sess { extra: lines, ..Sess::new("a/s.jsonl", "/proj-a", 0) }], pin: false, ..Opts::default() }).await;
    until("started", || rig.fake.count("getUpdates") > 0).await;
    pause(600).await;
    assert!(!rig.is_following());
    assert!(cards(&rig).is_empty(), "{:?}", rig.fake.texts());
    let id = rig.fake.say(OWNER, "지금 뭐 했어?");
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "따라가는 세션이 없어요. /session 으로 골라 주세요.");
}

#[tokio::test]
async fn an_old_automatic_choice_is_dropped_once_with_a_notice() {
    let state = format!(r#"{{"following":{{"sessionId":"{SESSION_A}","explicit":false}}}}"#);
    let rig = rig(Opts { state: Some(state), ..Opts::default() }).await;
    until("안내", || rig.fake.texts().iter().any(|t| t == "이제 고른 세션만 알려요. 알림 받을 세션을 /session 으로 골라 주세요.")).await;
    until("저장", || rig.saved().get("following") == &JsValue::Null).await;
    assert!(!rig.is_following());
}

#[tokio::test]
async fn a_newer_session_does_not_take_over_the_chosen_one() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    rig.add_session(&Sess { first: "새로 연 세션", extra: vec![question_line("b-card", &iso_in(0), "다른 세션 질문?")], ..Sess::new("b/s.jsonl", "/proj-b", 0) });
    pause(900).await;
    assert_eq!(rig.saved().get("following").get("sessionId"), &docent_server::jv::s(SESSION_A));
    assert!(cards(&rig).iter().all(|t| !t.contains("다른 세션 질문?")), "{:?}", rig.fake.texts());
    assert!(rig.fake.texts().iter().all(|t| !t.contains("옮겨")), "{:?}", rig.fake.texts());
}

#[tokio::test]
async fn questions_only_skips_result_cards_and_the_card_head_follows_the_settings() {
    let answer = r#"{"type":"assistant","uuid":"r1","timestamp":"TS","message":{"role":"assistant","content":[{"type":"text","text":"작업을 끝냈어요. 시험도 통과했어요."}]}}"#.replace("TS", &iso_in(1));
    let lines = vec![answer, question_line("q1", &iso_in(2), QUESTION)];
    let sessions = vec![Sess { first: "\u{F017F} T19R2: 검토 왕복 구현", extra: lines, ..Sess::new("a/s.jsonl", "/proj-a", 5) }];
    let rig = rig(Opts { sessions, state: Some(r#"{"notify":"questions"}"#.to_string()), ..Opts::default() }).await;
    until("질문 카드", || !cards(&rig).is_empty()).await;
    pause(600).await;
    assert!(rig.fake.texts().iter().all(|t| !t.contains("작업을 끝냈어요")), "결과 카드는 알리지 않는다: {:?}", rig.fake.texts());
    let card = &cards(&rig)[0];
    let mut lines = card.lines();
    assert_eq!(lines.next(), Some("<b>검토 왕복 구현</b> <code>T19R2</code>"), "아이콘 글자를 빼고 세션 코드는 이름 뒤 작은 표식: {card}");
    let place = lines.next().unwrap();
    assert!(place.starts_with("채널 ") && place.contains("Claude Code") && place.contains(" / 프로젝트 proj-a"), "{place}");
    assert!(card.contains(&format!("<blockquote>{QUESTION}")) && card.ends_with("</blockquote>"), "요약은 콜아웃에 담는다: {card}");
    // 카드 설정: 질문만이 표시되고, 누르면 같은 메시지를 고치며 저장한다.
    let id = rig.fake.say(OWNER, "/settings");
    rig.send(id).await;
    let id = rig.tap("카드 설정");
    rig.send(id).await;
    let (screen_id, screen) = rig.fake.shown().unwrap();
    assert!(text_of(screen.get("text")).starts_with("카드 설정\n알림: 질문만"), "{}", text_of(screen.get("text")));
    let id = rig.tap("세션 코드");
    rig.send(id).await;
    let id = rig.tap("전체 대화");
    rig.send(id).await;
    let (edited_id, edited) = rig.fake.shown().unwrap();
    assert_eq!(edited_id, screen_id, "제자리에서 고친다");
    let labels: Vec<String> = buttons_of(edited.get("reply_markup")).into_iter().map(|(t, _)| t).collect();
    assert!(labels.contains(&"✓ 전체 대화".to_string()) && labels.contains(&"세션 코드".to_string()) && labels.contains(&"✓ 채널".to_string()), "{labels:?}");
    let saved = rig.saved();
    assert_eq!((saved.get("notify"), saved.get("show").get("code")), (&docent_server::jv::s("all"), &JsValue::Bool(false)));
    // 다시 보여 준 카드는 바뀐 설정(코드 숨기기)을 따른다.
    let id = rig.fake.say(OWNER, "/cards");
    rig.send(id).await;
    let id = rig.tap(&QUESTION.chars().take(5).collect::<String>());
    rig.send(id).await;
    until("다시 보기", || cards(&rig).len() == 2).await;
    assert!(cards(&rig)[1].starts_with("<b>검토 왕복 구현</b>\n"), "{}", cards(&rig)[1]);
}

#[tokio::test]
async fn the_session_menu_drills_down_goes_back_and_pins_the_choice() {
    let sessions = vec![Sess { first: "가 세션", ..Sess::new("a/s.jsonl", "{home}/proj-a", 20).git() }, Sess { first: "나 세션", ..Sess::new("b/s.jsonl", "{home}/proj-b", 10).git() }];
    let rig = rig(Opts { sessions, ..Opts::default() }).await;
    rig.following().await;
    let id = rig.fake.say(OWNER, "/session");
    rig.send(id).await;
    let (menu_id, menu) = rig.fake.shown().unwrap();
    let text = text_of(menu.get("text"));
    assert!(text.starts_with("어떤 세션을 따라갈까요?") && text.contains("프로젝트부터 골라 주세요."), "{text}");
    let first = buttons_of(menu.get("reply_markup"));
    assert!(first.iter().any(|(t, _)| t.ends_with("(1개)")), "{first:?}");
    // 프로젝트를 고르면 같은 메시지가 세션 목록으로 바뀐다.
    let id = rig.tap("(1개)");
    rig.send(id).await;
    let (edited_id, edited) = rig.fake.shown().unwrap();
    assert_eq!(edited_id, menu_id, "제자리에서 고친다");
    let buttons = buttons_of(edited.get("reply_markup"));
    assert!(buttons.iter().any(|(t, _)| t == "뒤로") && buttons.iter().any(|(t, _)| t.contains("분 전")), "{buttons:?}");
    let id = rig.tap("뒤로");
    rig.send(id).await;
    assert!(text_of(rig.fake.shown().unwrap().1.get("text")).contains("프로젝트부터 골라 주세요."));
    // 다시 내려가 세션을 고르면 고정되고 키보드가 없어진다.
    let id = rig.tap("(1개)");
    rig.send(id).await;
    let id = rig.tap("분 전");
    rig.send(id).await;
    let (_, done) = rig.fake.shown().unwrap();
    assert!(text_of(done.get("text")).ends_with("세션을 따라가요."), "{}", text_of(done.get("text")));
    assert!(buttons_of(done.get("reply_markup")).is_empty());
    let saved = rig.saved();
    assert_eq!(saved.get("following").get("explicit"), &JsValue::Bool(true));
    let pinned = saved.get("following").get("sessionId").clone();
    // 직접 고른 세션은 새 세션이 생겨도 옮기지 않는다.
    rig.add_session(&Sess { first: "더 새 세션", ..Sess::new("c/s.jsonl", "/proj-c", 0) });
    pause(900).await;
    assert_eq!(rig.saved().get("following").get("sessionId"), &pinned);
    // "따라가기 멈추기" 로 멈춘다. 멈춘 뒤에는 아무 세션도 따라가지 않는다.
    let id = rig.fake.say(OWNER, "/세션");
    rig.send(id).await;
    let id = rig.tap("따라가기 멈추기");
    rig.send(id).await;
    until("멈춤", || rig.saved().get("following") == &JsValue::Null).await;
    assert!(text_of(rig.fake.shown().unwrap().1.get("text")).ends_with("세션 따라가기를 멈췄어요. 이제 카드를 보내지 않아요."));
    assert!(!rig.is_following());
}

#[tokio::test]
async fn the_menu_pages_eight_at_a_time_and_hides_automatic_sessions_until_asked() {
    let mut sessions: Vec<Sess> = Vec::new();
    for i in 0..10 {
        sessions.push(Sess::new(&format!("p{i}/s.jsonl"), "/same", 5 + i));
    }
    sessions.push(Sess::new("z/s.jsonl", "/scratch-zone/z", 30));
    let rig = rig(Opts { sessions, ..Opts::default() }).await;
    rig.following().await;
    let id = rig.fake.say(OWNER, "/session");
    rig.send(id).await;
    let (_, menu) = rig.fake.shown().unwrap();
    let text = text_of(menu.get("text"));
    let buttons = buttons_of(menu.get("reply_markup"));
    assert!(text.contains("1/2쪽"), "{text}");
    assert_eq!(buttons.iter().filter(|(t, _)| t.contains("분 전")).count(), 8, "{buttons:?}");
    assert!(buttons.iter().any(|(t, _)| t == "다음") && buttons.iter().any(|(t, _)| t == "자동 실행 보기 (1개)"));
    let id = rig.tap("다음");
    rig.send(id).await;
    let (_, second) = rig.fake.shown().unwrap();
    assert!(text_of(second.get("text")).contains("2/2쪽"));
    assert!(buttons_of(second.get("reply_markup")).iter().any(|(t, _)| t == "이전"));
    // 자동 실행 보기: 11개가 두 쪽으로, 자동 실행에는 종류가 붙는다.
    let id = rig.tap("자동 실행 보기");
    rig.send(id).await;
    let (_, shown) = rig.fake.shown().unwrap();
    assert!(buttons_of(shown.get("reply_markup")).iter().any(|(t, _)| t == "자동 실행 숨기기"));
    let id = rig.tap("다음");
    rig.send(id).await;
    let buttons = buttons_of(rig.fake.shown().unwrap().1.get("reply_markup"));
    assert!(buttons.iter().any(|(t, _)| t.contains(", ") && t.contains("분 전")), "자동 실행 항목에는 종류가 붙어요: {buttons:?}");
}

#[tokio::test]
async fn old_menus_get_a_notice_the_oldest_of_ten_expires_and_edit_failures_resend() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    let id = rig.fake.press(OWNER, "m:999:s:0", 5);
    rig.send(id).await;
    assert!(rig.fake.calls("answerCallbackQuery").iter().any(|p| text_of(p.get("text")).contains("오래된 메뉴예요")));
    // 열 개를 넘게 열면 가장 오래된 메뉴는 만료된다.
    let id = rig.fake.say(OWNER, "/session");
    rig.send(id).await;
    let (first_id, first) = rig.fake.shown().unwrap();
    let data = buttons_of(first.get("reply_markup")).into_iter().find(|(t, _)| t.contains("분 전")).unwrap().1;
    for _ in 0..10 {
        let id = rig.fake.say(OWNER, "/session");
        rig.send(id).await;
    }
    let before = rig.fake.calls("answerCallbackQuery").len();
    let id = rig.fake.press(OWNER, &data, first_id);
    rig.send(id).await;
    let answers = rig.fake.calls("answerCallbackQuery");
    assert!(text_of(answers[before].get("text")).contains("오래된 메뉴예요"));
    // 같은 내용이라 고칠 수 없다는 답은 넘기고, 고칠 수 없는 메시지는 새로 보낸다.
    let id = rig.fake.say(OWNER, "/session");
    rig.send(id).await;
    let sent = rig.fake.count("sendMessage");
    rig.fake.fail("editMessageText", Failure::new(400, "Bad Request: message is not modified"));
    let id = rig.tap("따라가기 멈추기");
    rig.send(id).await;
    assert_eq!(rig.fake.count("sendMessage"), sent, "같은 내용이면 새로 보내지 않는다");
    let id = rig.fake.say(OWNER, "/session");
    rig.send(id).await;
    let sent = rig.fake.count("sendMessage");
    rig.fake.fail("editMessageText", Failure::new(400, "Bad Request: message to edit not found"));
    let id = rig.tap("분 전");
    rig.send(id).await;
    assert_eq!(rig.fake.count("sendMessage"), sent + 1, "고칠 수 없으면 새로 보낸다");
}

#[tokio::test]
async fn a_new_question_card_is_announced_once_with_three_buttons() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    let before = rig.fake.count("sendMessage");
    rig.append("a/s.jsonl", &question_line("a-card", &iso_in(0), QUESTION));
    until("카드", || !cards(&rig).is_empty()).await;
    pause(1500).await;
    let found = cards(&rig);
    assert_eq!(found.len(), 1, "같은 스레드는 한 번만 알린다: {:?}", rig.fake.texts());
    let card = &found[0];
    assert!(card.starts_with("<b>검색 상태를 설명해줘</b>"), "{card}");
    assert!(card.contains(QUESTION) && card.contains("- Supabase Realtime: 이미 보유"), "{card}");
    assert!(!card.contains('—') && !card.contains('·') && card.lines().count() <= 7, "{card}");
    let (_, sent) = rig.fake.find_sent("Supabase Realtime").unwrap();
    assert_eq!(text_of(sent.get("parse_mode")), "HTML");
    let labels: Vec<String> = buttons_of(sent.get("reply_markup")).into_iter().map(|(t, _)| t).collect();
    assert_eq!(labels, ["쉽게 정리하기", "맥락과 함께 보기", "세션 변경하기"]);
    assert_eq!(rig.fake.count("sendMessage"), before + 1);
    // 마지막으로 알린 카드 시각이 저장된다.
    assert!(rig.saved().get("lastCardAt").get(SESSION_A).truthy());
}

#[tokio::test]
async fn cards_command_lists_received_cards_and_a_button_shows_one_again() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    let id = rig.fake.say(OWNER, "/cards");
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "아직 받은 카드가 없어요.");
    rig.append("a/s.jsonl", &question_line("a-card", &iso_in(0), QUESTION));
    until("카드", || !cards(&rig).is_empty()).await;
    let id = rig.fake.say(OWNER, "/카드");
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "받은 카드예요. 누르면 다시 보여 드려요.");
    let id = rig.tap(QUESTION.chars().take(5).collect::<String>().as_str());
    rig.send(id).await;
    until("다시 보기", || cards(&rig).len() == 2).await;
    // 카드를 다시 보여도 마지막 알림 시각은 그대로고 새 카드 알림 규칙(같은 스레드 한 번)을 깨지 않는다.
    assert_eq!(cards(&rig)[0], cards(&rig)[1]);
}

#[tokio::test]
async fn past_cards_are_announced_only_after_the_baseline_and_capped_at_three() {
    let mut lines = vec![question_line("old", "2026-01-01T00:00:00Z", "오래전 질문?")];
    for i in 1..=5 {
        lines.push(question_line(&format!("n{i}"), &iso_in(i), &format!("새 질문 {i}?")));
    }
    let rig = rig(Opts { sessions: vec![Sess { extra: lines, ..Sess::new("a/s.jsonl", "/proj-a", 5) }], ..Opts::default() }).await;
    until("지난 카드", || rig.fake.texts().iter().any(|t| t.starts_with("그사이 카드가 2개 더 있어요. /cards 로 볼 수 있어요.")) || cards(&rig).len() >= 3).await;
    until("안내", || rig.fake.texts().iter().any(|t| t == "그사이 카드가 2개 더 있어요. /cards 로 볼 수 있어요.")).await;
    let shown = cards(&rig);
    assert_eq!(shown.len(), 3, "{:?}", rig.fake.texts());
    assert!(shown.iter().all(|t| !t.contains("오래전 질문")), "기준 시각 이전 카드는 알리지 않는다");
    assert!(shown.iter().any(|t| t.contains("새 질문 5?")) && shown.iter().all(|t| !t.contains("새 질문 1?")));
}

#[tokio::test]
async fn last_card_time_in_the_saved_state_is_the_baseline_after_a_restart() {
    let lines = vec![question_line("n1", &iso_in(1), "첫 질문?"), question_line("n3", &iso_in(3), "셋째 질문?")];
    let state = format!(r#"{{"lastCardAt":{{"{SESSION_A}":"{}"}}}}"#, iso_in(2));
    let rig = rig(Opts { sessions: vec![Sess { extra: lines, ..Sess::new("a/s.jsonl", "/proj-a", 5) }], state: Some(state), ..Opts::default() }).await;
    until("카드", || !cards(&rig).is_empty()).await;
    pause(600).await;
    let shown = cards(&rig);
    assert_eq!(shown.len(), 1, "{:?}", rig.fake.texts());
    assert!(shown[0].contains("셋째 질문?"));
}

#[tokio::test]
async fn restart_resumes_the_pinned_session_and_the_saved_offset() {
    let sessions = vec![Sess::new("a/s.jsonl", "/proj-a", 20), Sess::new("b/s.jsonl", "/proj-b", 1)];
    let state = format!(r#"{{"offset":17,"following":{{"sessionId":"{SESSION_A}","explicit":true}}}}"#);
    let mut rig = rig(Opts { sessions, state: Some(state), ..Opts::default() }).await;
    rig.following().await;
    assert_eq!(rig.saved().get("following").get("sessionId"), &docent_server::jv::s(SESSION_A), "더 새 세션이 있어도 고른 세션으로 돌아간다");
    assert_eq!(rig.fake.calls("getUpdates")[0].get("offset"), &JsValue::Number(17.0));
    let id = rig.fake.say(OWNER, "/status");
    rig.send(id).await;
    let offset = id + 1;
    rig.restart().await;
    rig.following().await;
    pause(100).await;
    let polls = rig.fake.calls("getUpdates");
    assert_eq!(polls.last().unwrap().get("offset"), &JsValue::Number(offset as f64), "offset 이 재시작 뒤 이어진다");
    assert_eq!(rig.saved().get("following").get("explicit"), &JsValue::Bool(true));
}

#[tokio::test]
async fn a_saved_choice_that_is_missing_is_kept_and_followed_again_when_it_appears() {
    let state = r#"{"following":{"sessionId":"claude:gone/x.jsonl","explicit":true}}"#;
    let rig = rig(Opts { state: Some(state.to_string()), ..Opts::default() }).await;
    until("안내", || rig.fake.texts().iter().any(|t| t.starts_with("고른 세션을 아직 찾지 못했어요."))).await;
    assert!(!rig.is_following());
    let saved = rig.saved().get("following").clone();
    assert_eq!((saved.get("sessionId"), saved.get("explicit")), (&docent_server::jv::s("claude:gone/x.jsonl"), &JsValue::Bool(true)), "다른 세션으로 옮기지 않고 고른 값을 지킨다");
    rig.add_session(&Sess::new("gone/x.jsonl", "/proj-gone", 0));
    rig.following().await;
}

#[tokio::test]
async fn a_waiting_choice_is_shown_in_the_status_and_can_be_stopped() {
    let state = r#"{"following":{"sessionId":"claude:gone/x.jsonl","explicit":true}}"#;
    let rig = rig(Opts { state: Some(state.to_string()), ..Opts::default() }).await;
    until("안내", || rig.fake.texts().iter().any(|t| t.starts_with("고른 세션을 아직 찾지 못했어요."))).await;
    let id = rig.fake.say(OWNER, "/status");
    rig.send(id).await;
    assert!(rig.fake.texts().last().unwrap().contains("따라가는 세션: 고른 세션이 다시 보이기를 기다리는 중"), "{:?}", rig.fake.texts().last());
    let id = rig.fake.say(OWNER, "/session");
    rig.send(id).await;
    let id = rig.tap("따라가기 멈추기");
    rig.send(id).await;
    assert_eq!(text_of(rig.fake.shown().unwrap().1.get("text")), "기다리던 세션 따라가기를 멈췄어요. 이제 카드를 보내지 않아요.");
    assert_eq!(rig.saved().get("following"), &JsValue::Null);
}

#[tokio::test]
async fn without_an_owner_the_bot_does_not_follow_anything() {
    let rig = rig(Opts { owner: None, ..Opts::default() }).await;
    until("started", || rig.status().get("username").truthy()).await;
    pause(300).await;
    assert!(!rig.is_following(), "주인이 없으면 따라가지 않는다");
    assert_eq!(rig.status().get("lastError"), &JsValue::Null);
}

#[tokio::test]
async fn status_aliases_and_non_text_messages() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    let id = rig.fake.say(OWNER, "/상태");
    rig.send(id).await;
    let status = rig.fake.texts().pop().unwrap();
    assert!(status.starts_with("버전: v0.33.0\n따라가는 세션: 검색 상태를 설명해줘\n세션 정보: 채널 "), "{status}");
    assert!(status.contains("프로필: 기본, 미리 설명 꺼짐") && status.contains("설명 방식: 기본") && status.contains("진행 중 0개, 대기 0개"), "{status}");
    let id = rig.fake.push(docent_server::jv::object([("message", docent_server::jv::object([("message_id", JsValue::Number(1.0)), ("from", docent_server::jv::object([("id", JsValue::Number(OWNER as f64))])), ("chat", docent_server::jv::object([("id", JsValue::Number(OWNER as f64)), ("type", docent_server::jv::s("private"))]))]))]));
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "글로 물어봐 주세요.");
    let id = rig.fake.say(OWNER, "/도움말");
    rig.send(id).await;
    assert!(rig.fake.texts().last().unwrap().starts_with("도슨트 봇이에요."));
    let id = rig.fake.say(OWNER, "/steer 틀렸어");
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "지금 진행 중인 설명이 없어요.");
    let id = rig.fake.say(OWNER, "/stop");
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "지금 진행 중인 설명이 없어요.");
}

#[tokio::test]
async fn no_message_or_button_uses_a_middle_dot_or_an_em_dash() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    rig.append("a/s.jsonl", &question_line("a-card", &iso_in(0), QUESTION));
    until("카드", || !cards(&rig).is_empty()).await;
    for command in ["/session", "/cards", "/status", "/help", "/settings", "/style", "/update", "/start"] {
        let id = rig.fake.say(OWNER, command);
        rig.send(id).await;
    }
    let mut all: Vec<String> = rig.fake.texts();
    for params in rig.fake.calls("sendMessage").iter().chain(rig.fake.calls("editMessageText").iter()) {
        all.extend(buttons_of(params.get("reply_markup")).into_iter().map(|(t, _)| t));
    }
    assert!(all.len() > 8);
    for text in all {
        assert!(!text.contains('·') && !text.contains('—'), "{text}");
    }
}

#[tokio::test]
async fn the_style_choice_is_saved_marked_and_shown_in_the_status() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    let id = rig.fake.say(OWNER, "/style");
    rig.send(id).await;
    let (_, screen) = rig.fake.shown().unwrap();
    assert!(text_of(screen.get("text")).ends_with("지금: 기본"));
    let labels: Vec<String> = buttons_of(screen.get("reply_markup")).into_iter().map(|(t, _)| t).collect();
    assert_eq!(labels, ["✓ 기본", "쉽게", "10초", "맥락"]);
    let id = rig.tap("10초");
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "앞으로 설명은 10초 방식으로 해요. 답이 어려우면 답 아래 버튼으로 더 쉽게 물어보세요.");
    assert_eq!(rig.saved().get("style"), &docent_server::jv::s("quick"));
    let id = rig.fake.say(OWNER, "/방식");
    rig.send(id).await;
    assert!(buttons_of(rig.fake.shown().unwrap().1.get("reply_markup")).iter().any(|(t, _)| t == "✓ 10초"));
    let id = rig.fake.say(OWNER, "/status");
    rig.send(id).await;
    assert!(rig.fake.texts().last().unwrap().contains("설명 방식: 10초"));
}

#[tokio::test]
async fn unknown_button_numbers_get_a_notice_and_nothing_else() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    let before = rig.fake.count("sendMessage");
    let id = rig.fake.press(OWNER, "e:999", 5);
    rig.send(id).await;
    let answers = rig.fake.calls("answerCallbackQuery");
    assert_eq!(text_of(answers.last().unwrap().get("text")), "오래된 버튼이에요. 다시 물어봐 주세요.");
    assert_eq!(rig.fake.count("sendMessage"), before);
    // 번호는 맞아도 종류가 다르면 같은 취급이다.
    let id = rig.fake.say(OWNER, "/style");
    rig.send(id).await;
    let (_, screen) = rig.fake.shown().unwrap();
    let (_, data) = buttons_of(screen.get("reply_markup")).remove(1);
    let wrong = data.replacen("y:", "e:", 1);
    let before = rig.fake.count("sendMessage");
    let id = rig.fake.press(OWNER, &wrong, 5);
    rig.send(id).await;
    assert_eq!(rig.fake.count("sendMessage"), before);
}

#[tokio::test]
async fn an_old_source_button_resends_the_whole_text() {
    let state = format!(r#"{{"buttons":{{"3":{{"kind":"o","sessionId":"{SESSION_A}","thread":"t1"}}}},"focuses":{{"t1":{{"label":"질문","text":"원문 본문이에요"}}}},"next":4}}"#);
    let rig = rig(Opts { state: Some(state), ..Opts::default() }).await;
    rig.following().await;
    let id = rig.fake.press(OWNER, "o:3", 5);
    rig.send(id).await;
    assert!(rig.fake.texts().last().unwrap().contains("원문 본문이에요"), "{:?}", rig.fake.texts());
}

#[tokio::test]
async fn telegram_errors_are_retried_logged_without_the_token_and_do_not_stop_polling() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    // 429: retry_after 만큼 기다린 뒤 같은 메시지를 한 번 더 보낸다.
    rig.fake.fail("sendMessage", Failure { retry_after: Some(1), ..Failure::new(429, "Too Many Requests: retry after 1") });
    let id = rig.fake.say(OWNER, "/help");
    rig.send(id).await;
    let helps: Vec<String> = rig.fake.texts().into_iter().filter(|t| t.starts_with("도슨트 봇이에요.")).collect();
    assert_eq!(helps.len(), 2);
    // 409: 로그 한 줄을 남기고 쉬었다가 다시 받는다.
    rig.fake.fail("getUpdates", Failure::new(409, "Conflict: terminated by other getUpdates request"));
    until("409 로그", || rig.logs().iter().any(|l| l.contains("(409)"))).await;
    let polls = rig.fake.count("getUpdates");
    until("다시 받기", || rig.fake.count("getUpdates") > polls + 2).await;
    // 토큰이 든 설명으로 실패해도 로그와 상태에 토큰이 없다.
    rig.fake.fail("getUpdates", Failure::new(500, &format!("boom {TOKEN}")));
    rig.fake.fail("sendMessage", Failure::new(400, &format!("bad {TOKEN}")));
    let id = rig.fake.say(OWNER, "/help");
    rig.send(id).await;
    pause(100).await;
    assert!(rig.logs().iter().all(|l| !l.contains(TOKEN)), "{:?}", rig.logs());
    assert!(!stringify_status(&rig).contains(TOKEN));
}

fn stringify_status(rig: &Rig) -> String {
    docent_core::js::stringify(&rig.status()).unwrap()
}

#[tokio::test]
async fn a_wrong_token_sets_last_error_and_stops_asking() {
    let rig = rig(Opts { fail: vec![("getMe", Failure::new(401, "Unauthorized"))], ..Opts::default() }).await;
    until("lastError", || rig.status().get("lastError").truthy()).await;
    assert_eq!(text_of(rig.status().get("lastError")), "토큰이 올바르지 않아요");
    pause(200).await;
    assert_eq!(rig.fake.count("getUpdates"), 0);
    assert!(!rig.status().get("username").truthy());
    assert!(rig.logs().iter().any(|l| l.contains("토큰이 올바르지 않아요")));
    // 수신 중 401 도 같다.
    let rig = self::rig(Opts::default()).await;
    until("started", || rig.status().get("username").truthy()).await;
    rig.fake.fail("getUpdates", Failure::new(401, "Unauthorized"));
    until("수신 401", || text_of(rig.status().get("lastError")) == "토큰이 올바르지 않아요").await;
}

#[tokio::test]
async fn stop_ends_quickly_even_while_waiting_on_a_rate_limit() {
    let rig = rig(Opts { timing: telegram_common::quick(), ..Opts::default() }).await;
    rig.following().await;
    // 받기가 429 로 길게 쉬는 중.
    rig.fake.fail("getUpdates", Failure { retry_after: Some(3_000_000), ..Failure::new(429, "Too Many Requests") });
    until("429 대기", || rig.status().get("lastError").truthy()).await;
    let began = std::time::Instant::now();
    rig.bot.stop().await;
    assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
    // 보내기가 429 로 쉬는 중.
    let mut rig = self::rig(Opts::default()).await;
    rig.following().await;
    rig.fake.fail("sendMessage", Failure { retry_after: Some(3_000_000), ..Failure::new(429, "Too Many Requests") });
    rig.fake.say(OWNER, "/help");
    until("보내기 시도", || rig.fake.count("sendMessage") == 1).await;
    let began = std::time::Instant::now();
    rig.restart().await;
    assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
}

#[tokio::test]
async fn a_broken_state_file_starts_empty_with_one_log_line_and_bad_fields_are_dropped() {
    let rig = rig(Opts { state: Some("{ nope".to_string()), ..Opts::default() }).await;
    until("poll", || rig.fake.count("getUpdates") > 0).await;
    assert_eq!(rig.logs().iter().filter(|l| l.contains("상태 파일이 망가져")).count(), 1);
    assert_eq!(rig.fake.calls("getUpdates")[0].get("offset"), &JsValue::Number(0.0));
    let bad = r#"{"offset":"x","following":5,"style":"nope","lastCardAt":[],"messages":"m","focuses":3,"buttons":null,"next":0,"version":"v1","notifiedVersion":7,"update":{"from":"1.0.0"}}"#;
    let rig = self::rig(Opts { state: Some(bad.to_string()), ..Opts::default() }).await;
    let id = rig.fake.say(OWNER, "/help");
    rig.send(id).await;
    until("저장", || rig.saved().get("offset") == &JsValue::Number((id + 1) as f64)).await;
    let saved = rig.saved();
    assert_eq!(rig.fake.calls("getUpdates")[0].get("offset"), &JsValue::Number(0.0));
    for key in ["style", "notifiedVersion", "update"] {
        assert_eq!(saved.get(key), &JsValue::Null, "{key}");
    }
    assert!(matches!(saved.get("next"), JsValue::Number(n) if *n >= 1.0));
}

#[tokio::test]
async fn offset_and_unknown_fields_are_saved_with_the_documented_shape() {
    let rig = rig(Opts { state: Some(r#"{"future":{"keep":true}}"#.to_string()), ..Opts::default() }).await;
    rig.following().await;
    let id = rig.fake.say(OWNER, "/help");
    rig.send(id).await;
    until("저장", || rig.saved().get("offset") == &JsValue::Number((id + 1) as f64)).await;
    let saved = rig.saved();
    for key in ["following", "style", "lastCardAt", "messages", "focuses", "buttons", "next", "notifiedVersion", "update", "version", "future"] {
        assert!(saved.as_object().unwrap().get(key).is_some(), "{key}");
    }
    assert_eq!(saved.get("future").get("keep"), &JsValue::Bool(true));
    let text = std::fs::read_to_string(rig.state_dir().join("telegram.json")).unwrap();
    assert!(text.starts_with("{\n  \"") && text.ends_with("}\n"), "2칸 들여쓰기와 줄바꿈: {text:.40}");
}

#[tokio::test]
async fn update_command_reports_the_latest_version_and_the_peers() {
    let peer = fake_peer("0.30.0").await;
    let rig = rig(Opts { peers: Some(format!("book={peer},down=http://127.0.0.1:1")), ..Opts::default() }).await;
    rig.following().await;
    let id = rig.fake.say(OWNER, "/update");
    rig.send(id).await;
    let text = rig.fake.texts().pop().unwrap();
    assert_eq!(text, "최신 버전이에요 (v0.33.0).\nbook: v0.30.0, book에서 docent update 로 올려 주세요\ndown: 버전을 확인하지 못했어요");
    assert_eq!(*rig.updates.checks.lock().unwrap(), [true]);
    let id = rig.fake.say(OWNER, "/업데이트");
    rig.send(id).await;
    assert_eq!(rig.fake.texts().iter().filter(|t| t.starts_with("최신 버전이에요")).count(), 2);
    // /status 도 같은 peers 줄을 보이고 확인하지 못한 컴퓨터가 있어도 상태는 온다.
    let id = rig.fake.say(OWNER, "/status");
    rig.send(id).await;
    let status = rig.fake.texts().pop().unwrap();
    assert!(status.contains("book: v0.30.0\n") || status.ends_with("book: v0.30.0\ndown: 버전을 확인하지 못했어요"), "{status}");
}

/// 도슨트처럼 `/api/health` 에 답하는 가짜 컴퓨터. 주소를 돌려준다.
async fn fake_peer(version: &'static str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await;
                let body = format!(r#"{{"app":"vibecoder-docent","version":"{version}","pid":1}}"#);
                let _ = socket.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
            });
        }
    });
    url
}

#[tokio::test]
async fn a_new_version_notice_has_an_install_button_only_when_it_can_be_installed() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    rig.updates.available("0.34.0", true);
    let id = rig.fake.say(OWNER, "/update");
    rig.send(id).await;
    let (_, sent) = rig.fake.last_sent().unwrap();
    let text = text_of(sent.get("text"));
    assert!(text.starts_with("새 버전 v0.34.0이 나왔어요. 지금은 v0.33.0이에요.\n누르면 이 컴퓨터의 도슨트를 올리고 다시 켜요."), "{text}");
    assert_eq!(buttons_of(sent.get("reply_markup")).into_iter().map(|(t, _)| t).collect::<Vec<_>>(), ["설치하고 다시 시작"]);
    assert_eq!(rig.saved().get("notifiedVersion"), &docent_server::jv::s("0.34.0"));
    rig.updates.available("0.35.0", false);
    let id = rig.fake.say(OWNER, "/update");
    rig.send(id).await;
    let (_, sent) = rig.fake.last_sent().unwrap();
    assert!(text_of(sent.get("text")).contains("여기서는 올릴 수 없어요: 설치 명령으로 설치한 것만 올릴 수 있어요"));
    assert_eq!(sent.get("reply_markup"), &JsValue::Undefined);
    // 확인이 실패하면 안내하고 토큰을 가린다.
    *rig.updates.check_error.lock().unwrap() = Some(format!("서버 오류 {TOKEN}"));
    let id = rig.fake.say(OWNER, "/update");
    rig.send(id).await;
    let text = rig.fake.texts().pop().unwrap();
    assert!(text.starts_with("새 버전을 확인하지 못했어요: 서버 오류 <token>"), "{text}");
}

#[tokio::test]
async fn the_daily_check_notifies_once_per_version_and_survives_a_restart() {
    let timing = docent_server::telegram::Timing { update_first: Duration::from_millis(20), update: Duration::from_millis(60), ..quick() };
    let mut rig = rig(Opts { timing, ..Opts::default() }).await;
    rig.updates.available("0.34.0", true);
    until("알림", || rig.fake.texts().iter().any(|t| t.starts_with("새 버전 v0.34.0이"))).await;
    pause(400).await;
    let notices = |rig: &Rig| rig.fake.texts().iter().filter(|t| t.starts_with("새 버전")).count();
    assert_eq!(notices(&rig), 1, "버전당 알림 1개");
    rig.restart().await;
    pause(400).await;
    assert_eq!(notices(&rig), 1, "재시작해도 같은 버전을 다시 알리지 않는다");
    rig.updates.available("0.35.0", true);
    until("더 새 버전", || notices(&rig) == 2).await;
    // 확인이 실패해도 메시지는 없고 반복은 계속 돈다.
    *rig.updates.check_error.lock().unwrap() = Some("실패".to_string());
    let checks = rig.updates.checks.lock().unwrap().len();
    until("계속 확인", || rig.updates.checks.lock().unwrap().len() >= checks + 2).await;
    assert_eq!(notices(&rig), 2);
}

#[tokio::test]
async fn without_an_owner_nothing_is_checked_or_announced() {
    let timing = docent_server::telegram::Timing { update_first: Duration::from_millis(20), update: Duration::from_millis(40), ..quick() };
    let rig = rig(Opts { owner: None, timing, ..Opts::default() }).await;
    rig.updates.available("0.34.0", true);
    pause(400).await;
    assert!(rig.updates.checks.lock().unwrap().is_empty());
    assert_eq!(rig.fake.count("sendMessage"), 0);
}

#[tokio::test]
async fn the_install_button_saves_the_marker_first_installs_once_and_blocks_a_second_press() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    rig.updates.available("0.34.0", true);
    let gate = std::sync::Arc::new(tokio::sync::Notify::new());
    *rig.updates.gate.lock().unwrap() = Some(gate.clone());
    let id = rig.fake.say(OWNER, "/update");
    rig.send(id).await;
    let id = rig.tap("설치하고 다시 시작");
    rig.send(id).await;
    until("설치 호출", || rig.updates.installs.lock().unwrap().len() == 1).await;
    assert_eq!(*rig.updates.installs.lock().unwrap(), ["0.34.0"]);
    let marker = rig.saved().get("update").clone();
    assert_eq!((marker.get("from"), marker.get("to")), (&docent_server::jv::s("0.33.0"), &docent_server::jv::s("0.34.0")), "표식은 설치 전에 저장된다");
    assert!(rig.fake.texts().iter().any(|t| t.starts_with("v0.34.0 설치를 시작해요. 다시 켜지면 결과를 알려 드려요.")));
    // 설치가 끝나기 전의 두 번째 누름은 막히고 다른 명령은 그대로 처리된다.
    let (notice_id, notice) = rig.fake.find_sent("새 버전 v0.34.0").unwrap();
    let data = buttons_of(notice.get("reply_markup")).remove(0).1;
    let id = rig.fake.press(OWNER, &data, notice_id);
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "이미 올리는 중이에요.");
    let id = rig.fake.say(OWNER, "/status");
    rig.send(id).await;
    assert!(rig.fake.texts().last().unwrap().starts_with("버전: v0.33.0"));
    assert_eq!(rig.updates.installs.lock().unwrap().len(), 1);
    gate.notify_waiters();
}

#[tokio::test]
async fn install_outcomes_a_newer_release_a_failure_and_an_already_current_install() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    rig.updates.available("0.34.0", true);
    let id = rig.fake.say(OWNER, "/update");
    rig.send(id).await;
    let (notice_id, notice) = rig.fake.last_sent().unwrap();
    let data = buttons_of(notice.get("reply_markup")).remove(0).1;
    // 누를 때 최신이 버튼과 다르면 설치하지 않고 새 버튼을 보낸다.
    rig.updates.available("0.35.0", true);
    let id = rig.fake.press(OWNER, &data, notice_id);
    rig.send(id).await;
    assert!(rig.fake.texts().last().unwrap().starts_with("더 새 버전이 있어요. 새 버전 v0.35.0이"));
    assert!(rig.updates.installs.lock().unwrap().is_empty());
    // 설치가 실패하면 토큰을 가려 알리고 표식을 지운다.
    let (notice_id, notice) = rig.fake.last_sent().unwrap();
    let data = buttons_of(notice.get("reply_markup")).remove(0).1;
    *rig.updates.install_result.lock().unwrap() = Err(format!("npm 실패 {TOKEN}"));
    let id = rig.fake.press(OWNER, &data, notice_id);
    rig.send(id).await;
    until("실패 안내", || rig.fake.texts().last().is_some_and(|t| t.starts_with("올리지 못했어요: npm 실패 <token>"))).await;
    assert_eq!(rig.saved().get("update"), &JsValue::Null);
    // 설치 쪽이 이미 최신이라고 하면 표식을 지우고 알린다. 그 뒤 다시 누를 수 있다.
    *rig.updates.install_result.lock().unwrap() = Ok(docent_server::telegram::update::Installed { updated: false, current: Some("0.35.0".to_string()), latest: Some("0.35.0".to_string()) });
    let id = rig.fake.press(OWNER, &data, notice_id);
    rig.send(id).await;
    until("최신 안내", || rig.fake.texts().last().is_some_and(|t| t == "이미 최신 버전이에요 (v0.35.0).")).await;
    assert_eq!(rig.saved().get("update"), &JsValue::Null);
}

#[tokio::test]
async fn a_stranger_cannot_press_install() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    rig.updates.available("0.34.0", true);
    let id = rig.fake.say(OWNER, "/update");
    rig.send(id).await;
    let (notice_id, notice) = rig.fake.last_sent().unwrap();
    let data = buttons_of(notice.get("reply_markup")).remove(0).1;
    let id = rig.fake.press(7, &data, notice_id);
    rig.send(id).await;
    pause(100).await;
    assert!(rig.updates.installs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_start_report_tells_about_a_new_version_or_an_unfinished_install_once() {
    // 버전이 바뀌었다.
    let rig = rig(Opts { state: Some(r#"{"version":"0.32.0"}"#.to_string()), ..Opts::default() }).await;
    until("보고", || rig.fake.texts().iter().any(|t| t == "도슨트 버전이 바뀌었어요: v0.32.0 → v0.33.0")).await;
    until("기록", || rig.saved().get("version") == &docent_server::jv::s("0.33.0")).await;
    // 설치가 끝나지 않았다.
    let state = r#"{"version":"0.33.0","update":{"from":"0.33.0","to":"0.34.0","at":1}}"#;
    let rig = self::rig(Opts { state: Some(state.to_string()), ..Opts::default() }).await;
    until("미완 보고", || rig.fake.texts().iter().any(|t| t.starts_with("v0.34.0 설치가 끝나지 않았어요. 지금 버전: v0.33.0."))).await;
    until("표식 정리", || rig.saved().get("update") == &JsValue::Null).await;
    // 끝난 설치 기록은 알림 없이 정리되고, 기록이 없으면 알릴 것도 없다.
    let state = r#"{"update":{"from":"0.32.0","to":"0.33.0","at":1}}"#;
    let rig = self::rig(Opts { state: Some(state.to_string()), ..Opts::default() }).await;
    until("정리", || rig.saved().get("update") == &JsValue::Null && rig.saved().get("version") == &docent_server::jv::s("0.33.0")).await;
    assert!(rig.fake.texts().iter().all(|t| !t.contains("설치") && !t.contains("버전이 바뀌었어요")), "{:?}", rig.fake.texts());
}

#[tokio::test]
async fn a_start_report_that_could_not_be_sent_is_kept_for_the_next_start() {
    let mut rig = rig(Opts { state: Some(r#"{"version":"0.32.0"}"#.to_string()), fail: vec![("sendMessage", Failure::new(500, "서버 오류"))], ..Opts::default() }).await;
    rig.following().await;
    pause(200).await;
    assert_eq!(rig.saved().get("version"), &docent_server::jv::s("0.32.0"), "보내지 못했으면 기록을 바꾸지 않는다");
    rig.restart().await;
    until("다음 시작에 보고", || rig.fake.texts().iter().filter(|t| t.starts_with("도슨트 버전이 바뀌었어요")).count() == 1).await;
}

#[tokio::test]
async fn the_install_marker_must_be_saved_or_nothing_is_installed() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    rig.updates.available("0.34.0", true);
    let id = rig.fake.say(OWNER, "/update");
    rig.send(id).await;
    // 상태 파일 자리를 폴더로 막아 쓰기를 실패시킨다.
    let path = rig.state_dir().join("telegram.json");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let id = rig.tap("설치하고 다시 시작");
    rig.send(id).await;
    until("안내", || rig.fake.texts().iter().any(|t| t == "상태를 저장하지 못해 설치하지 않았어요. 맥에서 docent doctor 로 확인해 주세요.")).await;
    assert!(rig.updates.installs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_settings_screens_show_the_share_state_and_the_connected_computers() {
    let peer = fake_peer("0.30.0").await;
    let rig = rig(Opts { peers: Some(format!("book={peer}")), ..Opts::default() }).await;
    rig.following().await;
    let id = rig.fake.say(OWNER, "/설정");
    rig.send(id).await;
    let (_, settings) = rig.fake.shown().unwrap();
    let text = text_of(settings.get("text"));
    assert!(text.starts_with("설정\n다른 기기에서 열기: 꺼짐\n연결한 컴퓨터: 1대 book\n따라가는 세션: 검색 상태를 설명해줘"), "{text}");
    let labels: Vec<String> = buttons_of(settings.get("reply_markup")).into_iter().map(|(t, _)| t).collect();
    assert_eq!(labels, ["다른 기기에서 열기 켜기", "다른 컴퓨터 연결", "세션 고르기", "설명 방식", "언어", "카드 설정"]);
    let id = rig.tap("다른 컴퓨터 연결");
    rig.send(id).await;
    let (_, peers) = rig.fake.shown().unwrap();
    assert_eq!(text_of(peers.get("text")), "다른 컴퓨터 연결\nbook: 연결됨 v0.30.0, 환경변수로 정함");
    let labels: Vec<String> = buttons_of(peers.get("reply_markup")).into_iter().map(|(t, _)| t).collect();
    assert_eq!(labels, ["Tailscale에서 찾기"], "환경변수로 연결한 컴퓨터에는 해제 버튼이 없다");
    // 세션 고르기와 설명 방식 버튼은 설정 화면에서도 같은 화면을 연다.
    let id = rig.fake.say(OWNER, "/settings");
    rig.send(id).await;
    let id = rig.tap("설명 방식");
    rig.send(id).await;
    assert!(rig.fake.texts().last().unwrap().starts_with("설명이 나오기 전에 쓸 방식을 골라 주세요."));
}

/// ADR 0095 L4: 설정의 언어 버튼은 서버 언어를 바꾸고, 그 뒤 봇 글과 명령 설명이 새 언어다. 한글 별칭은 어느 언어에서도 받는다.
#[tokio::test]
async fn the_language_button_switches_bot_text_and_registers_commands_again() {
    let rig = rig(Opts::default()).await;
    rig.following().await;
    until("명령 등록", || rig.fake.count("setMyCommands") == 1).await;
    let id = rig.fake.say(OWNER, "/settings");
    rig.send(id).await;
    let id = rig.tap("언어");
    rig.send(id).await;
    let (_, choices) = rig.fake.shown().unwrap();
    let labels: Vec<String> = buttons_of(choices.get("reply_markup")).into_iter().map(|(t, _)| t).collect();
    assert_eq!(labels, ["✓ 한국어", "English", "简体中文"]);
    let id = rig.tap("English");
    rig.send(id).await;
    assert_eq!(rig.config().get("language"), &JsValue::str("en"));
    let (_, settings) = rig.fake.shown().unwrap();
    let text = text_of(settings.get("text"));
    assert!(text.starts_with("Language changed to English.") && text.contains("\nSettings\nOpen from other devices: off\n"), "{text}");
    assert!(text.contains("\nLanguage: English"), "{text}");
    until("명령 다시 등록", || rig.fake.count("setMyCommands") == 2).await;
    let commands = rig.fake.calls("setMyCommands")[1].get("commands").as_array().cloned().unwrap();
    assert_eq!((text_of(commands[1].get("command")), text_of(commands[1].get("description"))), ("session".to_string(), "Choose a session to follow".to_string()));
    let id = rig.fake.say(OWNER, "/도움말");
    rig.send(id).await;
    let help = rig.fake.texts().last().cloned().unwrap();
    assert!(help.starts_with("I'm the Docent bot.") && !help.chars().any(|c| ('가'..='힣').contains(&c)), "{help}");
}

#[tokio::test]
async fn a_peer_can_be_connected_and_disconnected_with_buttons() {
    let peer = fake_peer("0.30.0").await;
    let state = format!(r#"{{"buttons":{{"7":{{"kind":"a","name":"office","url":"{peer}"}}}},"next":8}}"#);
    let rig = rig(Opts { state: Some(state), ..Opts::default() }).await;
    rig.following().await;
    let id = rig.fake.press(OWNER, "a:7", 5);
    rig.send(id).await;
    until("연결", || rig.fake.texts().iter().any(|t| t.starts_with("office 연결했어요.\n\n다른 컴퓨터 연결\noffice: 연결됨 v0.30.0"))).await;
    assert_eq!(rig.config().get("peers").get("office"), &docent_server::jv::s(&peer));
    let (_, shown) = rig.fake.shown().unwrap();
    assert!(buttons_of(shown.get("reply_markup")).iter().any(|(t, _)| t == "office 해제"));
    let id = rig.tap("office 해제");
    rig.send(id).await;
    until("해제", || rig.fake.texts().iter().any(|t| t.starts_with("office 연결을 해제했어요.\n\n다른 컴퓨터 연결\n연결한 컴퓨터가 없어요."))).await;
    assert_eq!(rig.config().get("peers"), &docent_server::jv::object([]));
    // 답하지 않는 컴퓨터는 붙이지 않고 이유를 알린다.
    let state = r#"{"buttons":{"7":{"kind":"a","name":"ghost","url":"http://127.0.0.1:1"}},"next":8}"#;
    let rig = self::rig(Opts { state: Some(state.to_string()), ..Opts::default() }).await;
    rig.following().await;
    let id = rig.fake.press(OWNER, "a:7", 5);
    rig.send(id).await;
    until("실패 안내", || rig.fake.texts().iter().any(|t| t.starts_with("연결하지 못했어요: "))).await;
    assert_eq!(rig.config().get("peers"), &JsValue::Undefined);
}

#[tokio::test]
async fn an_old_pick_button_still_works_and_the_old_auto_button_stops_following() {
    let sessions = vec![Sess { first: "오래된 세션", ..Sess::new("a/s.jsonl", "/proj-a", 20) }, Sess { first: "새 세션", ..Sess::new("b/s.jsonl", "/proj-b", 1) }];
    let state = format!(r#"{{"buttons":{{"3":{{"kind":"s","sessionId":"{SESSION_A}"}},"4":{{"kind":"s","action":"auto"}}}},"next":5}}"#);
    let rig = rig(Opts { sessions, state: Some(state), ..Opts::default() }).await;
    rig.following().await;
    assert_eq!(rig.saved().get("following").get("sessionId"), &docent_server::jv::s(SESSION_B));
    let id = rig.fake.press(OWNER, "s:3", 5);
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "오래된 세션 세션을 따라가요.");
    let pinned = rig.saved().get("following").clone();
    assert_eq!((pinned.get("sessionId"), pinned.get("explicit")), (&docent_server::jv::s(SESSION_A), &JsValue::Bool(true)));
    let id = rig.fake.press(OWNER, "s:4", 5);
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "오래된 세션 세션 따라가기를 멈췄어요. 이제 카드를 보내지 않아요.");
    assert_eq!(rig.saved().get("following"), &JsValue::Null);
}

#[tokio::test]
async fn a_menu_with_only_automatic_sessions_says_so_and_a_list_that_emptied_says_nothing_is_open() {
    let rig = rig(Opts { sessions: vec![Sess::new("z/s.jsonl", "/scratch-zone/z", 1)], ..Opts::default() }).await;
    until("started", || rig.status().get("username").truthy()).await;
    let id = rig.fake.say(OWNER, "/session");
    rig.send(id).await;
    let (_, menu) = rig.fake.shown().unwrap();
    assert!(text_of(menu.get("text")).contains("사람이 연 세션이 없어요."), "{}", text_of(menu.get("text")));
    assert!(buttons_of(menu.get("reply_markup")).iter().any(|(t, _)| t == "자동 실행 보기 (1개)"));
    // 그사이 세션이 모두 사라졌다.
    std::fs::remove_file(rig.session_path("z/s.jsonl")).unwrap();
    let id = rig.tap("자동 실행 보기");
    rig.send(id).await;
    assert!(text_of(rig.fake.shown().unwrap().1.get("text")).contains("열려 있는 세션이 없어요."), "{}", text_of(rig.fake.shown().unwrap().1.get("text")));
    // 처음부터 세션이 없으면 한 줄로 안내한다.
    let id = rig.fake.say(OWNER, "/session");
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "열려 있는 세션이 없어요.");
}

#[tokio::test]
async fn the_source_button_of_a_saved_answer_sends_the_saved_excerpt() {
    let reference = format!("s_{}", "0".repeat(40));
    let records = format!(
        r#"[{{"id":"ev-rec","recordId":"ev-rec","ts":"2026-01-01T00:02:00Z","profileId":"default","sessionId":"{SESSION_A}","question":"어디에?","auto":false,"answer":{{"raw":"답이에요","difficulty":"NORMAL","citations":[{{"id":"{reference}","sessionId":"{SESSION_A}","label":"에이전트","excerpt":"저장된 발췌예요","role":"assistant","timestamp":"2026-01-01T00:01:00Z"}}]}}}}]"#
    );
    let state = format!(r#"{{"buttons":{{"3":{{"kind":"r","sessionId":"{SESSION_A}","thread":"","ref":"{reference}"}},"4":{{"kind":"r","sessionId":"{SESSION_A}","thread":"","ref":"s_{}"}}}},"next":5}}"#, "1".repeat(40));
    let rig = rig(Opts { state: Some(state), records, ..Opts::default() }).await;
    rig.following().await;
    let id = rig.fake.press(OWNER, "r:3", 5);
    rig.send(id).await;
    assert!(rig.fake.texts().last().unwrap().contains("저장된 발췌예요"), "{:?}", rig.fake.texts());
    // 저장된 적 없는 근거는 열지 못했다고 알린다.
    let id = rig.fake.press(OWNER, "r:4", 5);
    rig.send(id).await;
    assert!(rig.fake.texts().last().unwrap().starts_with("원문을 열지 못했어요:"), "{:?}", rig.fake.texts());
}

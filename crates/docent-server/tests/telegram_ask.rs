//! 도슨트 봇의 질문과 설명(가짜 Telegram 서버와 가짜 omp). 가짜 omp 는 sh 스크립트고, 문(gate) 파일이 있는 동안 답을 마무리하지 않는다.
//! 0.x `telegram-bot.test.mjs` 중 설명 스트림, 대기열, 멈춤, 바로잡기, 카드 버튼, 미리 설명을 옮긴 것이다(대응표는 `docs/rust-telegram-test-map.md`).
//! `OMP_BIN` 은 프로세스 전체 값이라 이 파일의 시험은 하나씩 돈다.
#![cfg(unix)]
mod telegram_common;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use docent_core::js::{JsValue, to_iso_string};
use docent_server::jv::object;
use telegram_common::*;

static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const QUESTION: &str = "보유 계정 기준으로 어디에 리얼타임을 둘까?";

const SCRIPT: &str = r##"#!/bin/sh
log() { [ -n "$FAKE_OMP_LOG" ] && printf '%s\n' "$1" >> "$FAKE_OMP_LOG"; }
mode=""; prev=""
for a in "$@"; do
  [ "$prev" = "--mode" ] && mode="$a"
  prev="$a"
done
if [ "$1" = "--version" ]; then echo "omp-fake 0.0.0"; exit 0; fi
if [ "$1" = "models" ]; then cat "$FAKE_OMP_CATALOG"; exit 0; fi
if [ "$mode" != "rpc" ]; then
  case "$*" in *learning-planner.txt*) echo '{"kind":"why","domains":[],"concepts":[]}';; *) echo '[]';; esac
  exit 0
fi
printf '{"type":"ready","protocolVersion":1}\n'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\("[^"]*"\).*/\1/p')
  command=$(printf '%s' "$line" | sed -n 's/^{"id":"[^"]*","type":"\([a-z_]*\)".*/\1/p')
  case "$command" in
    prompt|abort_and_prompt)
      log "prompt $line"
      printf '{"id":%s,"type":"response","command":"%s","success":true}\n' "$id" "$command"
      printf '{"type":"agent_start"}\n'
      printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"# 답\\n\\n쉬운 "}}\n'
      while [ -f "$FAKE_OMP_GATE" ]; do sleep 0.05; done
      printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"설명이에요."}}\n'
      printf '{"type":"agent_end","messages":[{"role":"user","content":[{"type":"text","text":"q"}]},{"role":"assistant","content":[{"type":"text","text":"# 답\\n\\n쉬운 설명이에요."}]}]}\n'
      ;;
    abort)
      printf '{"id":%s,"type":"response","command":"abort","success":true}\n' "$id"
      printf '{"type":"agent_end","messages":[]}\n'
      ;;
    *)
      printf '{"id":%s,"type":"response","command":"%s","success":true}\n' "$id" "$command"
      ;;
  esac
done
"##;

const CATALOG: &str = r#"{"models":[{"kind":"chat","provider":"fixture","id":"vendor/cheap","selector":"fixture/vendor/cheap","name":"Cheap","cost":{"input":0.15,"output":0.6,"cacheRead":0.003}}]}"#;

/// 가짜 omp 한 벌. 살아 있는 동안 `OMP_BIN` 을 차지한다.
struct Omp {
    _turn: tokio::sync::MutexGuard<'static, ()>,
    dir: tempfile::TempDir,
}

impl Omp {
    async fn new() -> Self {
        let turn = ONE_AT_A_TIME.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("omp.sh");
        std::fs::write(&script, SCRIPT).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.path().join("catalog.json"), CATALOG).unwrap();
        // SAFETY: 이 파일의 시험은 `ONE_AT_A_TIME` 으로 하나씩 돌고, 서버를 만들기 전에 정한다.
        unsafe {
            std::env::set_var("OMP_BIN", &script);
            std::env::set_var("FAKE_OMP_GATE", dir.path().join("gate"));
            std::env::set_var("FAKE_OMP_LOG", dir.path().join("log"));
            std::env::set_var("FAKE_OMP_CATALOG", dir.path().join("catalog.json"));
        }
        Self { _turn: turn, dir }
    }

    fn gate(&self) -> PathBuf {
        self.dir.path().join("gate")
    }

    /// 지금부터 설명이 끝나지 않고 붙들린다.
    fn hold(&self) {
        std::fs::write(self.gate(), "").unwrap();
    }

    fn release(&self) {
        let _ = std::fs::remove_file(self.gate());
    }

    /// 가짜 omp 가 받은 설명 요청(`prompt`)들.
    fn prompts(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("log")).unwrap_or_default().lines().filter(|l| l.starts_with("prompt ")).map(str::to_string).collect()
    }
}

impl Drop for Omp {
    fn drop(&mut self) {
        self.release();
    }
}

fn iso_now() -> String {
    to_iso_string(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as f64).unwrap()
}

fn answers(rig: &Rig) -> usize {
    rig.fake.texts().iter().filter(|t| t.contains("쉬운 설명이에요")).count()
}

/// 메시지 `id` 에 달린 버튼 중 글에 `label` 이 든 것을 누른다.
fn press_on(rig: &Rig, message: &(i64, JsValue), label: &str) -> i64 {
    let data = buttons_of(message.1.get("reply_markup")).into_iter().find(|(t, _)| t.contains(label)).unwrap_or_else(|| panic!("{label} 버튼이 없어요")).1;
    rig.fake.press(OWNER, &data, message.0)
}

#[tokio::test]
async fn a_question_streams_a_draft_then_sends_html_and_remembers_the_answer() {
    let omp = Omp::new().await;
    let rig = rig(Opts::default()).await;
    rig.following().await;
    omp.hold();
    rig.fake.say(OWNER, "지금 뭐 했어?");
    let question_id = rig.fake.last_message_id();
    until("초안", || rig.fake.count("sendMessageDraft") >= 1).await;
    let draft = rig.fake.calls("sendMessageDraft")[0].clone();
    assert!(text_of(draft.get("text")).contains("쉬운"), "{draft:?}");
    assert_eq!(draft.get("can_stop"), &JsValue::Bool(true));
    assert_eq!(draft.get("chat_id"), &JsValue::Number(OWNER as f64));
    omp.release();
    until("최종 답", || answers(&rig) == 1).await;
    let (_, sent) = rig.fake.find_sent("쉬운 설명이에요").unwrap();
    assert_eq!(text_of(sent.get("parse_mode")), "HTML");
    assert_eq!(sent.get("reply_parameters").get("message_id"), &JsValue::Number(question_id as f64));
    let labels: Vec<String> = buttons_of(sent.get("reply_markup")).into_iter().map(|(t, _)| t).collect();
    assert_eq!(labels, ["더 쉽게", "요약하기", "앞뒤 맥락도", "더 자세히"]);
    // 표에 남는다: 질문은 학습 기록에, 보낸 메시지는 답장으로 이어 묻는 데 쓰인다.
    let records = std::fs::read_to_string(rig.state_dir().join("learning.json")).unwrap();
    assert!(records.contains("지금 뭐 했어?"), "{records}");
    until("메시지 기록", || rig.saved().get("messages").as_array().is_some_and(|m| !m.is_empty())).await;
    // 덧붙여 묻기 버튼은 방금 답에 이어 묻는다.
    let id = rig.tap("더 쉽게");
    rig.send(id).await;
    until("이어 묻기", || answers(&rig) == 2).await;
    assert!(omp.prompts()[1].contains("방금 설명이 아직 어려워요"), "{:?}", omp.prompts());
    // 더 자세히: 그 답의 세부만 새 메시지로 온다.
    let id = rig.tap("더 자세히");
    rig.send(id).await;
    until("자세히", || rig.fake.texts().iter().any(|t| t.starts_with("<b>더 자세히</b>"))).await;
    assert!(omp.prompts()[2].contains("자세히 쓰기: "), "{:?}", omp.prompts());
}

#[tokio::test]
async fn questions_wait_in_line_in_order_and_the_sixth_waiting_one_is_refused() {
    let omp = Omp::new().await;
    let rig = rig(Opts::default()).await;
    rig.following().await;
    omp.hold();
    rig.fake.say(OWNER, "질문 1");
    until("첫 질문 시작", || rig.fake.count("sendMessageDraft") >= 1).await;
    let mut last = 0;
    for i in 2..=7 {
        last = rig.fake.say(OWNER, &format!("질문 {i}"));
    }
    rig.send(last).await;
    let texts = rig.fake.texts();
    for n in 1..=5 {
        assert!(texts.iter().any(|t| *t == format!("대기 질문으로 받았어요 ({n}번째)")), "{texts:?}");
    }
    assert!(texts.iter().any(|t| t == "대기 질문이 많아요. 지금 설명이 끝난 뒤 다시 보내 주세요."), "{texts:?}");
    omp.release();
    until("여섯 답", || answers(&rig) == 6).await;
    let prompts = omp.prompts();
    assert_eq!(prompts.len(), 6, "{prompts:?}");
    for (i, prompt) in prompts.iter().enumerate() {
        assert!(prompt.contains(&format!("질문 {}", i + 1)), "차례대로 설명한다: {prompts:?}");
    }
}

#[tokio::test]
async fn stop_and_the_stopped_draft_cancel_the_running_explanation() {
    let omp = Omp::new().await;
    let rig = rig(Opts::default()).await;
    rig.following().await;
    omp.hold();
    rig.fake.say(OWNER, "오래 걸리는 질문");
    until("초안", || rig.fake.count("sendMessageDraft") >= 1).await;
    let id = rig.fake.say(OWNER, "/중단");
    rig.send(id).await;
    until("멈춤", || rig.fake.texts().iter().any(|t| t == "멈췄어요.")).await;
    // 멈춘 설명의 답은 오지 않는다.
    omp.release();
    pause(400).await;
    assert_eq!(answers(&rig), 0);
    // 초안의 멈춤 버튼: 다른 초안 번호는 무시하고 지금 초안일 때만 멈춘다.
    omp.hold();
    rig.fake.say(OWNER, "또 오래 걸리는 질문");
    until("두 번째 초안", || rig.fake.count("sendMessageDraft") >= 2).await;
    let draft_id = rig.fake.calls("sendMessageDraft").last().unwrap().get("draft_id").clone();
    let JsValue::Number(draft_id) = draft_id else { panic!("draft_id") };
    let id = rig.fake.stopped(OWNER, draft_id as i64 + 1000);
    rig.send(id).await;
    assert_eq!(rig.fake.texts().iter().filter(|t| *t == "멈췄어요.").count(), 1);
    let id = rig.fake.stopped(OWNER, draft_id as i64);
    rig.send(id).await;
    until("두 번째 멈춤", || rig.fake.texts().iter().filter(|t| *t == "멈췄어요.").count() == 2).await;
    omp.release();
}

#[tokio::test]
async fn steer_reaches_the_running_explanation() {
    let omp = Omp::new().await;
    let rig = rig(Opts::default()).await;
    rig.following().await;
    let id = rig.fake.say(OWNER, "/steer 틀렸어");
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "지금 진행 중인 설명이 없어요.");
    omp.hold();
    rig.fake.say(OWNER, "바로잡을 질문");
    until("초안", || rig.fake.count("sendMessageDraft") >= 1).await;
    let id = rig.fake.say(OWNER, "/steer");
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "/steer 뒤에 바로잡을 문장을 함께 보내 주세요.");
    let id = rig.fake.say(OWNER, "/바로잡기 보유 계정 기준으로 다시");
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "바로잡기를 보냈어요.");
    omp.release();
    until("설명이 끝남", || answers(&rig) >= 1).await;
}

#[tokio::test]
async fn pairing_a_new_account_cancels_the_explanation_and_drops_its_output() {
    let omp = Omp::new().await;
    let pair = Some(format!(r#"{{"code":"pair-code_ABC123","expiresAt":{}}}"#, (SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() + 600_000)));
    let rig = rig(Opts { pair, ..Opts::default() }).await;
    rig.following().await;
    omp.hold();
    rig.fake.say(OWNER, "이전 주인의 질문");
    until("초안", || rig.fake.count("sendMessageDraft") >= 1).await;
    let id = rig.fake.say(99, "/start pair-code_ABC123");
    rig.send(id).await;
    assert_eq!(rig.config().get("telegram").get("owner"), &JsValue::Number(99.0));
    let drafts = rig.fake.count("sendMessageDraft");
    omp.release();
    pause(700).await;
    assert_eq!(answers(&rig), 0, "이전 주인의 설명이 새 주인에게 가면 안 돼요: {:?}", rig.fake.texts());
    assert!(!rig.fake.texts().iter().any(|t| t == "멈췄어요."), "{:?}", rig.fake.texts());
    assert_eq!(rig.fake.count("sendMessageDraft"), drafts);
    // 새 주인은 세션을 고른 뒤에 묻는다(고른 세션만 따라간다).
    let (menu_id, menu) = rig.fake.shown().unwrap();
    let pick = buttons_of(menu.get("reply_markup")).into_iter().find(|(t, _)| t.contains("분 전")).expect("세션 버튼").1;
    let id = rig.fake.press(99, &pick, menu_id);
    rig.send(id).await;
    rig.following().await;
    rig.fake.say(99, "새 주인의 질문");
    until("새 주인 답", || answers(&rig) == 1).await;
    assert_eq!(number(rig.fake.calls("sendMessage").last().unwrap().get("chat_id")), 99);
}

/// 카드 알림 하나를 만들고 `(메시지 번호, 보낸 값)` 을 돌려준다.
async fn card(rig: &Rig) -> (i64, JsValue) {
    rig.following().await;
    rig.append("a/s.jsonl", &question_line("a-card", &iso_now(), QUESTION));
    until("카드", || rig.fake.find_sent("Supabase Realtime").is_some()).await;
    rig.fake.find_sent("Supabase Realtime").unwrap()
}

#[tokio::test]
async fn card_buttons_and_replies_ask_about_that_card() {
    let omp = Omp::new().await;
    let rig = rig(Opts::default()).await;
    let card = card(&rig).await;
    // 쉽게 정리하기: 미리 설명한 답이 없으면 카드의 질문 대상으로 쉬운 설명을 묻는다.
    let id = press_on(&rig, &card, "쉽게 정리하기");
    rig.send(id).await;
    until("쉬운 설명", || answers(&rig) == 1).await;
    let prompts = omp.prompts();
    assert!(prompts[0].contains("AI가 나에게 무엇을 물어보는지 쉬운 말로 설명해줘") && prompts[0].contains("리얼타임"), "{prompts:?}");
    // 맥락과 함께 보기: 같은 요청문에 맥락 방식이 붙는다.
    let id = press_on(&rig, &card, "맥락과 함께 보기");
    rig.send(id).await;
    until("맥락 설명", || answers(&rig) == 2).await;
    assert!(omp.prompts()[1].contains("앞뒤 맥락"), "{:?}", omp.prompts());
    // 카드 알림에 답장하면 그 카드의 대상으로 이어 묻는다.
    rig.fake.say_with(OWNER, "더 알려줘", object([("reply_to_message", object([("message_id", JsValue::Number(card.0 as f64))]))]));
    until("답장 질문", || answers(&rig) == 3).await;
    let last = omp.prompts().pop().unwrap();
    assert!(last.contains("더 알려줘") && last.contains("리얼타임"), "{last}");
    // 세션 변경하기는 세션 메뉴를 보여 준다.
    let id = press_on(&rig, &card, "세션 변경하기");
    rig.send(id).await;
    assert!(text_of(rig.fake.shown().unwrap().1.get("text")).starts_with("어떤 세션을 따라갈까요?"));
}

#[tokio::test]
async fn an_unknown_reply_target_is_told_to_pick_a_card_again() {
    let omp = Omp::new().await;
    let state = format!(r#"{{"buttons":{{"3":{{"kind":"e","sessionId":"{SESSION_A}","thread":"t-gone","sub":"question"}}}},"next":4}}"#);
    let rig = rig(Opts { state: Some(state), ..Opts::default() }).await;
    rig.following().await;
    let id = rig.fake.press(OWNER, "e:3", 5);
    rig.send(id).await;
    assert_eq!(rig.fake.texts().last().unwrap(), "오래된 카드라 이어 묻지 못해요. /cards 로 다시 골라 주세요.");
    assert!(omp.prompts().is_empty());
}

#[tokio::test]
async fn the_chosen_style_is_attached_to_questions_but_not_to_follow_ups() {
    let omp = Omp::new().await;
    let rig = rig(Opts::default()).await;
    rig.following().await;
    let id = rig.fake.say(OWNER, "/style");
    rig.send(id).await;
    let id = rig.tap("10초");
    rig.send(id).await;
    rig.fake.say(OWNER, "스타일 질문");
    until("답", || answers(&rig) == 1).await;
    assert!(omp.prompts()[0].contains("10초 안에"), "{:?}", omp.prompts());
    let id = rig.tap("요약하기");
    rig.send(id).await;
    until("이어 묻기", || answers(&rig) == 2).await;
    let follow_up = omp.prompts().pop().unwrap();
    assert!(follow_up.contains("방금 설명을 핵심 결론과 이유만") && !follow_up.contains("10초 안에"), "{follow_up}");
}

#[tokio::test]
async fn a_pre_explained_card_is_edited_in_place_and_easy_reuses_the_stored_answer() {
    let omp = Omp::new().await;
    let rig = rig(Opts { auto_explain: true, ..Opts::default() }).await;
    let card = card(&rig).await;
    until("카드 고침", || rig.fake.count("editMessageText") >= 1).await;
    let edited = rig.fake.calls("editMessageText")[0].clone();
    assert_eq!(edited.get("message_id"), &JsValue::Number(card.0 as f64));
    assert!(text_of(edited.get("text")).contains("쉬운 설명이에요"), "{}", text_of(edited.get("text")));
    assert_eq!(text_of(edited.get("parse_mode")), "HTML");
    assert_eq!(buttons_of(edited.get("reply_markup")).len(), 3, "카드의 버튼은 그대로 남는다");
    assert_eq!(omp.prompts().len(), 1);
    // 쉽게 정리하기: 모델을 부르지 않고 미리 설명한 답을 카드에 답장으로 보낸다.
    let id = press_on(&rig, &card, "쉽게 정리하기");
    rig.send(id).await;
    until("저장된 답", || answers(&rig) == 1).await;
    assert_eq!(omp.prompts().len(), 1, "새로 묻지 않는다");
    let (_, reply) = rig.fake.find_sent("쉬운 설명이에요").unwrap();
    assert_eq!(reply.get("reply_parameters").get("message_id"), &JsValue::Number(card.0 as f64));
}

#[tokio::test]
async fn a_card_without_a_pre_explanation_never_calls_the_model_by_itself() {
    let omp = Omp::new().await;
    let rig = rig(Opts::default()).await;
    let _ = card(&rig).await;
    pause(600).await;
    assert!(omp.prompts().is_empty());
    assert_eq!(rig.fake.count("editMessageText"), 0);
}

#[tokio::test]
async fn failing_to_edit_the_card_is_only_logged() {
    let omp = Omp::new().await;
    let rig = rig(Opts { auto_explain: true, fail: vec![("editMessageText", Failure::new(400, "Bad Request: message can't be edited"))], ..Opts::default() }).await;
    let _ = card(&rig).await;
    until("고치기 시도", || rig.fake.count("editMessageText") == 1).await;
    pause(300).await;
    assert_eq!(rig.fake.texts().iter().filter(|t| t.contains("쉬운 설명이에요")).count(), 0, "고치지 못해도 메시지를 더 보내지 않는다");
    assert!(rig.logs().iter().any(|l| l.contains("editMessageText 실패")), "{:?}", rig.logs());
    assert_eq!(omp.prompts().len(), 1);
}

#[tokio::test]
async fn rejected_drafts_and_messages_are_logged_without_the_token_and_the_explanation_still_finishes() {
    let omp = Omp::new().await;
    let fail = vec![("sendMessageDraft", Failure::new(400, &format!("draft bad {TOKEN}"))), ("sendMessage", Failure::new(400, &format!("message bad {TOKEN}")))];
    let rig = rig(Opts { fail, ..Opts::default() }).await;
    rig.following().await;
    omp.hold();
    rig.fake.say(OWNER, "거부당하는 질문");
    until("초안 시도", || rig.fake.count("sendMessageDraft") >= 1).await;
    omp.release();
    until("최종 시도", || rig.fake.count("sendMessage") >= 1).await;
    pause(300).await;
    let logs = rig.logs();
    assert!(logs.iter().any(|l| l.contains("sendMessageDraft 실패")) && logs.iter().any(|l| l.contains("sendMessage 실패")), "{logs:?}");
    assert!(logs.iter().all(|l| !l.contains(TOKEN)), "{logs:?}");
    // 서버는 계속 돌고 다음 질문은 그대로 처리된다.
    rig.fake.say(OWNER, "다음 질문");
    until("다음 답", || answers(&rig) >= 1).await;
}

#[tokio::test]
async fn a_failed_explanation_is_reported_and_the_next_question_still_works() {
    let omp = Omp::new().await;
    let rig = rig(Opts::default()).await;
    rig.following().await;
    // 없는 omp 를 가리키게 해 설명이 실패한다.
    // SAFETY: `Omp` 가 `OMP_BIN` 을 쥐고 있는 동안이고 이 시험만 돈다.
    unsafe { std::env::set_var("OMP_BIN", "/nonexistent/omp") };
    rig.fake.say(OWNER, "실패할 질문");
    until("실패 안내", || rig.fake.texts().iter().any(|t| t.starts_with("설명하지 못했어요:"))).await;
    // SAFETY: 위와 같다.
    unsafe { std::env::set_var("OMP_BIN", omp.dir.path().join("omp.sh")) };
    rig.fake.say(OWNER, "되는 질문");
    until("다음 답", || answers(&rig) == 1).await;
}

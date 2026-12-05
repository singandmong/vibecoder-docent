# 0095: 언어팩 (영어, 중국어 간체)

Date: 2026-12-05
Status: Accepted, 구현됨(2026-12-06, branch rust) (2판. 주인 결정 2026-12-05: CLI 포함, 제품 이름과 역할어, 번체 OS 는 en, 문서는 README 영어판만). 1판의 Fable, Agy 1차 검토와 2판의 2차 검토(`_local/reviews/fable-design2.md`, `_local/reviews/agy-design2.md`)를 반영했다. 확정 결정은 `_local/2026-12-05-next-wave-relay.md` "확정된 결정" 절이다. [0034](0034-host-toggle-in-settings.md)와 [0084](0084-telegram-settings.md)의 공유 설정(config.json), [0004](0004-answer-format.md)의 답 형식 표식, [0014](0014-learning-evidence-and-pip.md)의 근거 푸터, [0037](0037-mobile-terminal-and-macos.md)의 화면 묶음, [0088](0088-rust-rewrite.md)의 바깥 계약을 이어 받는다. [0093](0093-settings-area-tabs.md)(설정창 영역별 탭, 커밋 42d1171)은 이미 들어갔고, [0094](0094-work-map-and-code-context.md) S5, S6 뒤에 시작한다.

## 문제

사용자 요청: "영문 버전, 중국어 버전 만들어줘. 설명도 그 언어로 받아야 해. 웹 화면, 터미널, 텔레그램까지 다 바꿔줘." 확정 결정은 다섯이다.

1. 한 곳에서 고르면 웹(PWA, macOS 앱 포함), 터미널, 텔레그램, 도슨트 설명이 모두 따라 바뀐다. 화면별로 따로 고르지 않는다.
2. 언어는 ko, en, zh-CN. 번체는 범위 밖.
3. 저장된 설명, 용어집, 즐겨찾기는 만든 때의 언어 그대로. 바꾸면 그다음 설명부터 새 언어.
4. 기존 사용자는 ko 유지. 새 설치는 OS 언어, ko/en/zh 가 아니면 en.
5. 번역 검토는 Fable 과 Agy.

코드로 확인한 걸림돌:

- **기계용 표식을 한국어로 읽는다.** `더 자세히`(`crates/docent-core/src/slots.rs:8`, `telegram_format.rs:13`), 근거 푸터 `근거:`(`slots.rs:29-33`, `evidence.rs:675-678`), 용어 규칙의 `[가-힣A-Za-z]` 와 반각 괄호, 한글 풀이 검사(`review.rs:10-12`, `:36`). 코어 프롬프트 본문도 표식 철자를 한국어로 지시한다(`prompt/docent.md:30`, `:47`, `:60` `> 주의:`, `:62`, `:80`).
- **시스템 프롬프트가 서버 시작 때 한 벌 고정된다.** `Prompts::write`(`crates/docent-server/src/ask.rs:42-61`), `Pool::new(explainer, prompts.docent.clone())`(`ask.rs:259`), `Pool.system`(`conversation.rs:99`, `:184`). 스레드 풀 키는 프로필, 세션, 스레드, 모델뿐이다(`ask.rs:367`).
- **모델용 글과 화면 글이 같은 문자열이다.** 요청문 `EVENT_REQUEST`(`dialogue.rs:9-13`)와 `FOLLOWUP_ACTIONS` 는 글자 그대로 비교해 화면 이름을 고른다(`display_of`, `dialogue.rs:17-24`). 서버는 그 이름을 화면용 `display` 필드로 내보낸다(`/api/history` `routes.rs:384-388`, `/api/jobs` `ask.rs:560-562`, 미리 설명 `prefetch.rs:248`). 웹(`app/index.html:2362`)과 터미널(`docent-tui/src/app/view.rs:163`, `items.rs:226`)은 `display` 를 먼저 쓴다. 웹 `ACTION_LABEL`(`index.html:2292`)에는 `FOLLOWUP_ACTIONS` 가 없다. 스레드 키 해시 입력에 `\n\n선택지:\n` 과 `excerpt16` 의 생략 문구가 들어간다(`dialogue.rs:94-119`).
- **서비스가 `LANG=en_US.UTF-8` 을 고정한다**(`crates/docent/src/service.rs:296`, `:698`). 저장소에 OS 언어를 읽는 코드가 없다.
- **config.json 쓰기가 직렬화되지 않는다.** `save_config` 는 읽고 합쳐 덮어쓴다(`store.rs:624-630`). 부르는 곳 셋(`peers.rs:632`, `share.rs:175`, `telegram/bot.rs:653`)에 공통 잠금이 없고, `save_owner` 는 잠금 밖에서 읽은 값을 합친다(`bot.rs:648-655`). `quiesce`(`store.rs:309-311`)는 `learning.json` 쓰기 잠금만 기다린다.
- **한국어 고정 형식.** 날짜(`conversations.rs:357-370` `ko_time`, `app/conversations.mjs:131`, `app/index.html:2068`, `docent-tui/src/app/util.rs:68`), 이름 정렬(`js/collate.rs:9`, `index.html:1514`, `:1798`, `app/session-view.mjs:68`), 글꼴 순서(`index.html:32`, `.evidence-original` `:379`), `<html lang="ko">`(`index.html:2`, 작은 창 `:3077`), `manifest.webmanifest`, `offline.html`, Markdown 번들의 콜아웃 제목과 이미지 안내(`app/markdown.jsx:70-77`), 근거 라벨(`evidence.rs:550-556` "사용자", "에이전트").
- **텔레그램 명령 목록은 시작 때 한 번 등록한다**(`telegram/bot.rs:49-60`, `:403-406`).
- **분량.** 한글 든 줄: `app/index.html` 약 590줄, `crates/docent-server/src` 373, `docent-tui/src` 324, `crates/docent/src`(CLI) 213, `docent-core/src` 134, `docent-app/src` 52. 내장 브라우저 JS 는 다섯 파일이다(`crates/docent-server/src/assets.rs:16-20`). 그중 `conversations.mjs`, `session-view.mjs` 는 Rust 포트와 바이트 동등 골든으로 묶여 있고 기대값은 0.x JS 가 만든다(`tests/golden/README.md`).

## 결정

### 1. 언어 값: 저장, 바꾸는 곳, 처음 정하기

- **저장.** `~/.docent/config.json` 의 `language`: `"ko"`, `"en"`, `"zh-CN"` 중 하나. 정본은 이 값 하나다. 서버는 시작할 때 읽어 메모리에 두고, 바꿀 때 파일과 메모리를 함께 고친다. 웹의 localStorage 는 정본이 아니다(오프라인 화면용 사본 하나만 둔다, 4절).
- **API.** `GET /api/health` 응답에 `language` 를 더한다(더하기만, 0.x 와 섞인 peers 에 무해). `POST /api/language {language}` 는 세 값만 받고 나머지는 400. 저장 뒤 텔레그램 명령 목록을 다시 등록한다. 새 GET 경로는 두지 않는다. 터미널과 macOS 앱이 이미 `/api/health` 를 부른다(`docent-tui/src/transport.rs:293`, `docent-app/src/app.rs:171`).
- **바꾸는 곳 셋, 값 하나.**
  - 웹 설정창 일반 탭(0093)의 "언어" 칸. 고르면 `POST` 뒤 페이지를 다시 읽는다(서버가 새 언어로 그려 준다, 4절).
  - 텔레그램 `/settings`(0084) 화면에 "언어" 버튼, 누르면 세 언어 버튼. 서버 안 포트로 바꾼다(0084 결정 3과 같은 방식).
  - 터미널 `$` 설정 선택창(`docent-tui/src/app/items.rs:579` 부근)에 "언어" 항목.
- **다른 화면이 따라오는 시점.**
  - 설명: 서버가 질문마다 지금 언어를 쓰므로 바로 다음 설명부터(3절).
  - 열려 있는 다른 웹 창과 PWA: 창이 다시 보일 때(`visibilitychange`)와 라이브 연결을 다시 맺을 때 `/api/health` 의 `language` 를 보고 다르면 다시 읽는다. 입력 초안은 localStorage 에 있어 사라지지 않는다. 작은 창(PiP)이 열려 있으면 다시 읽으면 작은 창이 닫히므로 자동으로 읽지 않고 "언어가 바뀌었어요, 다시 읽기" 버튼만 보인다.
  - macOS 앱: 6절 L5 의 메뉴 다시 만들기.
  - 터미널: 시작할 때, 자기 설정을 바꾼 뒤, 그리고 질문을 보낼 때 `/api/health` 의 `language` 를 같이 보고 다르면 화면 글을 바꾼다. 새 폴링은 만들지 않는다.
- **처음 정하기(한 번만 쓴다).** 함수 하나 `docent_core::i18n::initial_language(home, os_language)` 가 정한다.
  1. config 에 올바른 `language` 가 있으면 그것.
  2. 없고 `DOCENT_HOME/learning.json` 이 있으면 `ko`(기존 사용자).
  3. 아니면 OS 언어: `ko*` 는 ko. `zh`, `zh-Hans*`, `zh-CN`, `zh-SG` 는 zh-CN. 번체(`zh-Hant*`, `zh-TW`, `zh-HK`, `zh-MO`)와 `en*`, 나머지는 en(주인 결정).
  - **기존 사용자 기준 파일은 `learning.json` 하나.** 문답이나 프로필을 처음 저장할 때 생기는 기록 파일이라 사용 이력을 뜻한다. `config.json` 은 `docent setup` 과 `docent service install` 이 사용 전에 만들 수 있어 기준이 못 된다. 옛 `questions.jsonl` 만 있는 홈은 기준에서 뺀다 [INFERENCE: 운영 중인 두 컴퓨터 모두 1.0 으로 질문한 기록이 있음].
  - **OS 언어 읽기.** macOS 는 `defaults read -g AppleLanguages`. 출력은 ASCII plist 배열(`(\n    "ko-KR",\n    "en-US"\n)`)이고 첫 따옴표 값을 쓴다. 명령이 실패하거나 값이 없으면 다음 단계. 사용자 기본 설정을 읽으므로 LaunchAgent 의 `LANG` 고정과 상관없다. 그다음(그리고 Linux) `LC_ALL`, `LC_MESSAGES`, `LANG` 순서(값이 `C`, `POSIX` 면 건너뜀). Windows 는 `GetUserDefaultLocaleName`(이미 쓰는 `windows-sys` 에 기능 하나 추가, 새 크레이트 아님). 모두 없으면 en.
  - **부르는 곳: 사용자 터미널 셋과 서버.** 먼저 부른 쪽이 config 에 쓴다.
    - `docent setup`: 맨 처음, `install_omp::install_user()`(`setup.rs:51`)보다 먼저.
    - `docent service install`: 서비스를 등록하기 전에. DMG 앱이 이것만 부르는 경로(`docent-app/src/app.rs:153`)도 여기서 정해진다. 그래서 이 명령도 `DOCENT_HOME/config.json` 을 쓴다. "홈에 아무것도 쓰지 않는다"를 단언하는 `crates/docent/tests/service_cli.rs:78` 은 "`.docent/config.json` 말고는 쓰지 않는다"로 바꾼다(L2).
    - `docent install-omp` 단독 실행: config 에 없으면 같은 함수로 정해 쓰고 그 언어로 설치한다.
    - 서버 시작: 그래도 비어 있으면 정해서 쓴다. 쓰기는 비동기 `Store::update_config` 라 동기 `App::new`(`lib.rs:92`)가 아니라 `serve()`(`server.rs:96-118`)에서 한다. 서비스로 뜬 서버(`DOCENT_SUPERVISED=1`)는 환경변수를 믿지 않으므로 macOS 는 `defaults` 결과, 다른 OS 는 `en` 을 써 넣는다. 그래서 첫 실행에서 `learning.json` 이 생겨도 두 번째 시작이 ko 로 뒤집히지 않는다.
  - 서비스의 `LANG` 고정은 그대로 둔다. 모델 프로세스의 UTF-8 동작을 위한 값이라 바꾸면 영향 범위가 넓다.
- **동시 쓰기.** `Store` 에 config 잠금(`tokio::sync::Mutex<()>`)과 `update_config(|cfg| 고친 값)` 하나를 둔다. 잠금 안에서 읽고, 고치고, 원자적으로 쓴다. `save_config(patch)` 는 이 위의 얇은 함수가 된다. `save_owner` 는 `update_config` 로 바꿔 잠금 밖 읽기를 없앤다. `quiesce` 는 `learning.json` 잠금 다음 config 잠금도 잡는다. 순서는 늘 기록 잠금, config 잠금이고 `peers.rs` 의 자기 잠금은 그보다 바깥이라 교착이 없다.

### 2. 문자열 세 종류

| 종류 | 예 | 처리 |
|---|---|---|
| (a) 화면 글 | 버튼, 라벨, 안내, 오류와 경고, 텔레그램 메시지, 터미널 글, 앱 메뉴, CLI 출력, 서버가 화면용으로 내보내는 `display`, `warning`, `reason`, 라이브 알림 | 카탈로그로 옮기고 번역한다 |
| (b) 모델용 글 | 요청문 `EVENT_REQUEST`, `FOLLOWUP_ACTIONS`, `EXPLAIN_ACTIONS` 의 prompt, `style_instruction`, `question_context`, `steer_message`(`dialogue.rs:48-52`, `:143-154`), `explanation_hints`(`learning.rs:319`), 첫 메시지 머리(`## 전사 (세션 기록, 데이터)`, `## 이번 질문`, 지난 문답 `### 사용자`, `conversation.rs:24`, `:67-75`, `:219-230`), 전사 줄이기 알림(`trim.rs:81`), 정규화 전사 형식(`- 작업 폴더:`, `learning.rs:224-228`), `focus_of_event` 의 `선택지:` 와 `excerpt16` 생략 문구, 분야 판정 프롬프트(`depth.rs:18`), Jev 판정 지시(`jev.rs:90`), 작업 지도와 갱신의 머리(0094) | 번역하지 않는다 |
| (c) 기계용 답 표식 | `더 자세히:`, 근거 푸터 `근거:` 와 `없음`, `> 주의:`, 상태 이모지 | 아래 "표식" |

**(b)를 번역하지 않는 이유.**

1. 저장 기록과 해시가 바이트에 묶여 있다. 스레드 키(`thread_key(&focus_text)`)가 바뀌면 저장된 대화와 즐겨찾기가 카드에서 떨어진다. 요청문을 바꾸면 옛 기록의 행동 찾기가 깨진다. 다시 열린 스레드의 지난 문답(`rehydration`)도 저장된 질문 글을 그대로 보낸다.
2. 사용자에게 보이지 않는다. 요청문은 화면에서 행동 이름으로 바뀌고, 0093 의 "원문" 버튼도 앱이 만든 요청문에는 두지 않는다.
3. ko 골든과 엔진 시험(0094)이 한 벌로 남는다.

**모델용 글이 한국어여도 답 언어를 지키는 방법.** 시스템 프롬프트의 언어 파일(3절)이 "질문, 자료, 지시의 언어와 상관없이 답은 X 로 쓴다"를 대상 언어로 말한다. 그리고 `## 이번 질문` 지시문 끝에 한 줄 `Answer in English.`(zh-CN 은 `请用简体中文回答。`)을 붙인다. ko 는 아무것도 붙이지 않아 바이트가 같다. 이것이 언어마다 다른 유일한 래퍼 글이다. 실제 모델 표본(5절)을 L2 직후에 돌려 이 가정을 먼저 확인한다. 섞이면 고치는 순서: 언어 줄을 시스템 프롬프트 끝에도 반복, 그래도 섞이면 작업 지도 머리 상수(0094 `work_map.rs`)를 카탈로그에서 고르게 한다(0094 담당과 맞춘 뒤).

**출력 언어를 정하는 내부 프롬프트 문구.** `keyword-extractor.txt` 와 `learning-planner.txt` 는 화면에 보일 `gloss`, `title`, `concept` 의 언어를 정한다. 고칠 자리만 자리표시로 바꾼다.

- `{{OUTPUT_LANGUAGE}}`: "쉬운 한국어" 문구(두 파일). ko "쉬운 한국어", en "쉬운 영어", zh-CN "쉬운 중국어 간체".
- `{{TITLE_LENGTH}}`: `learning-planner.txt` 의 title 규칙 "20자 안팎". ko 그대로, zh-CN "20자 안팎", en "영어 40자 안팎".
- `{{LANGUAGE_NOTE}}`: ko 는 빈 글. en, zh-CN 은 "title, concept, doubt, strategy, gloss 는 그 언어로 쓰고 위 예시가 한국어여도 따르지 않는다. 학습 기억 후보에 의미가 같은 개념이 있으면 언어가 달라도 그 priorId 를 쓰고 새 개념을 만들지 않는다."

ko 로 채운 결과가 지금 파일과 바이트까지 같은지 시험한다. `keyword-extractor.txt` 는 출력 필드가 `term`, `gloss` 뿐이라 `{{LANGUAGE_NOTE}}` 를 그 파일용 문장("gloss 는 그 언어로 쓰고 예시가 한국어여도 따르지 않는다")으로 따로 둔다. en `gloss` 는 영어가 길어 "120자 이하"로 둔다(`wiki.rs:166` 의 160자 상한 안). 분야 판정 프롬프트는 영어 열거값만 내므로 언어별로 고르지 않는다. Jev 판정 지시(`jev.rs:90`)는 (b)로 두되, 따옴표 안의 용어와 풀이는 답에서 찾은 겉모양 그대로(공백, 전각 괄호 포함) 넣는다. 이를 위해 L1 이 `extract_term_spans(raw, lang) -> Vec<Term { term, gloss, surface }>` 를 두고 `extract_terms` 는 그 위의 얇은 함수로 남긴다(골든 불변). `jev.rs` 는 L2 에서 `surface` 를 쓴다. Jev 가 en, zh-CN 용어를 걸러 내는지는 표본에서 본다.

**학습 분류는 답한 때의 언어로.** `classify_later`(`ask.rs:426`)는 답을 만들 때의 `lang` 을 잡아 두고 그 언어의 프롬프트를 고르며, `parse_plan(raw, context, lang)`(`learning.rs:420`)이 제목 상한을 언어로 정한다: ko, zh-CN 40, en 60(UTF-16, 지금 `:495` 는 40 고정). 분류 도중 언어가 바뀌어도 그 답의 기록은 답한 언어다.

**요청문과 화면 이름(`display`).**

- `action_of(question) -> Option<행동 id>` 를 Rust(`docent-core::dialogue`)와 JS 에 둔다. 세 목록(`EVENT_REQUEST`, `EXPLAIN_ACTIONS`, `FOLLOWUP_ACTIONS`)을 모두 본다. 요청문이 언어와 상관없이 같으므로 옛 기록과 새 기록이 같은 id 로 풀린다.
- 서버가 응답을 만들 때 `display` 를 지금 언어의 `t("action.<id>")` 로 채운다: `/api/history`(`routes.rs:384-388`), `/api/jobs`(`ask.rs:560-562`), 라이브 미리 설명 카드(`prefetch.rs:248`). 지금의 `display_of` 에는 `EXPLAIN_ACTIONS` 가 없으므로, ko 에서도 설명 방식 버튼 질문에 `display` 가 새로 붙는다. 웹은 이미 `ACTION_LABEL` 로 같은 이름을 보이므로 겉모습이 같고, 터미널은 요청문 전문 대신 이름이 보인다(나아지는 쪽). 나머지 ko 값은 지금과 같다.
- 터미널은 서버 `display` 를 그대로 쓴다. 언어가 바뀐 것을 알아차리면(1절) 들고 있는 기록 목록을 다시 받아 옛 언어 `display` 를 남기지 않는다(L4).
- 웹은 `ACTION_LABEL`(`index.html:2292`)을 세 목록을 다 담은 `actionOf` 로 바꾸고 `display` 보다 먼저 쓴다. 그래서 이어 묻기 버튼 질문에 "원문" 버튼이 잘못 열리던 것도 같이 사라진다.
- `display_of`(Rust)는 학습 분류에 보내는 모델용 요약(`recent_dialogue`)에만 남는다. ko 그대로.

**근거 라벨.** `evidence.rs:550-556` 이 만드는 라벨("사용자", "에이전트" 등)은 `Source` 와 저장 인용에 ko 그대로 남긴다(근거 골든). 화면은 인용에 `role`, `agent`, 시각이 있으면 지금 언어로 다시 그리고, 없는 옛 인용만 저장 라벨을 쓴다 [INFERENCE: 저장 인용의 필드 구성은 L1 에서 확인]. 그래서 `ask.rs:278-294` 의 `Source` 캐시에 언어를 넣지 않아도 된다.

**표식: 파서가 세 언어를 늘 함께 받는다(설계자 판단).**

- 고른 안: 모델은 답 언어의 표식을 쓴다.

  | 표식 | ko | en | zh-CN |
  |---|---|---|---|
  | 자세히 머리 | `더 자세히:` | `More details:` | `更多细节：` |
  | 근거 푸터 | `근거:` | `Evidence:` | `依据：` |
  | 근거 없음 | `없음` | `none` | `无` |
  | 주의 인용 | `> 주의:` | `> Caution:` | `> 注意：` |

  답 읽기의 표식 인식은 한 곳에서 한다. `parse_answer`(`slots.rs`)와 근거 푸터 파서는 설정 언어와 상관없이 세 언어 표식을 모두 받는다. ko 표식은 0.x 골든대로 반각 콜론만 받고(`더 자세히：`, `근거：` 는 글), en, zh-CN 표식은 반각과 전각 콜론을 받으며 라틴 표식(`More details`, `Evidence`, `none`)은 대소문자를 가리지 않는다. 0094 S5 가 `extract_citations` 와 `extract_citations_indexed` 가 내부 푸터 파서 하나를 공유하게 만들므로, L1 은 그 내부 파서 한 곳만 고치고 시험은 두 입구를 다 지난다. 화면과 텔레그램은 파싱한 결과에 지금 언어의 제목을 단다(`telegram_format.rs` 의 `DETAIL_TITLE`, `KIND` 도 카탈로그로).
- 버린 안: 어느 언어로 답하든 한국어 표식을 쓰게 하고 화면에서만 번역. 파서가 그대로라 작지만, 영어 답 가운데 한국어 머리를 넣으라는 지시는 작은 모델이 자주 어기고(번역해 버림) 답 언어도 한국어로 끌어당긴다. 어기는 순간 접기와 원문 보기가 조용히 사라진다. 텔레그램 원문과 복사한 답에 한국어 머리가 남는다.
- 고른 안의 값: 언어를 바꾸기 전후에 저장된 답, 모델이 표식만 다른 언어로 쓴 답도 모두 읽힌다. ko 입력의 출력은 바뀌지 않아 골든이 그대로다. 오탐 위험은 낮다. 근거 푸터는 마지막 줄이면서 `[ref:` 가 뒤따라야 하고, 자세히 머리는 그 줄 하나만 있어야 한다.
- 상태 이모지(✅ ⏳ ⛔)는 언어와 상관없어 그대로다.
- 표식 글자는 프로토콜이다. 번역 검토에서 바꾸지 않는다(바꾸면 파서 변경).

**용어 추출과 답의 언어.** 새 문답 기록에 `lang` 을 더한다(더하기만, 없으면 ko). 용어집은 저장된 답에서 용어를 다시 뽑으므로(`routes.rs:440`, `review::glossary`) 기록마다 만든 때 언어의 규칙을 쓴다. 위키(`routes.rs:418`)는 저장된 `keywords` 만 읽으므로(`wiki.rs:84` 부근) 그대로 만든 때 언어다. 이것이 "저장된 설명과 용어집은 만든 때 언어 그대로"를 지키는 자리다.

- `extract_term_spans(raw, lang)`: ko 는 지금 규칙 그대로(한국어 종결어미 검사 `sentence_end` 도 ko 에만). en, zh-CN 은 언어 파일(`prompt/lang/{en,zh-CN}.md`)이 지시한 꼴 `**용어** (풀이)` 만 받는다. 괄호는 반각이나 전각, 괄호 앞 빈칸은 0~1개. 코드 울타리와 인라인 코드 안은 건너뛴다. 풀이에 백틱이 있거나 그 언어 글자(en 라틴, zh-CN 한자)가 없으면 버리고, 용어는 두 낱말 이하, 한자 8자 이하다. `surface` 는 `**` 부터 닫는 괄호까지 답 원문 그대로다. 이유: 표본 1차에서 맨 괄호 규칙은 `it (recommended)`, `章 (admin 门户数据)` 처럼 거의 쓰레기만 뽑았고, 띄어쓰기 없는 중국어는 규칙으로 용어 앞 경계를 알 수 없다.
- `glossary_term`(`wiki.rs:17-21`)의 "한 글자 한글은 버림"을 "한 글자 한글이나 한자는 버림"으로. 언어와 상관없는 규칙이다.

### 3. 프롬프트

- **기준 시점.** 0094 S6 이 `prompt/docent.md:89` 의 언어 무관 문장(코드, 경로, 명령어를 쓰는 자리와 S6 의 파일 이름 예외, 상태 외 이모지와 감탄사와 칭찬과 사과 금지, 사용자 평가와 시험 금지, 이미 안다고 한 내용 다시 가르치지 않기)을 "답 형식" 절로 옮기고, `## 말투` 절에는 해요체, 문장부호, 번역투, 도입 문구만 남긴다. 0095 L2 는 그 뒤의 `docent.md` 를 기준으로 한다. 1판의 "S6 은 이 절을 고치지 않는다"는 틀렸으므로 지운다.
- **코어 하나 + 언어 파일.** `## 말투` 절을 `prompt/lang/ko.md` 로 옮긴다. `prompt/lang/en.md`, `prompt/lang/zh-CN.md` 가 같은 자리를 맡는다. 시스템 프롬프트 = 코어(표식 자리표시를 그 언어 값으로 채움) + 언어 파일. 코어는 하나이고 언어 파일은 문체와 출력 언어만 담으므로 AGENTS.md 의 "코어 프롬프트 하나" 규칙과 맞다(문구는 L7 에서 고친다).
- **ko 바이트 기준.** 비교 대상인 `docent.md` 가 L2 에서 바뀌므로, L2 는 맨 처음(고치기 전) 그때의 `prompt/docent.md` 를 시험 자료 `crates/docent-server/tests/data/docent-ko-baseline.md` 로 떠 둔다. ko 합본과 ko install-omp 설치본은 이 파일과 바이트까지 같아야 한다. 이후 코어 프롬프트를 고치는 변경은 이 자료도 같이 고친다.
- **코어 본문 표식 자리표시.** 줄 번호는 지금 파일 기준이고 0094 S6 뒤에는 몇 줄 밀리므로 L2 는 글로 찾는다. `더 자세히:` 는 `:30`, `:47`(답 모양 예시), `:60`(`3. **더 자세히:**`), `:62` 넷 모두 `{{DETAIL_HEAD}}`, `:60` 의 `> 주의:` 는 `{{CAUTION_HEAD}}`, `:80` 의 `근거:` 는 `{{EVIDENCE_HEAD}}`, 없음은 `{{EVIDENCE_NONE}}`(있으면). 값은 2절 표식 표. ko 로 채운 결과가 원래 글과 바이트까지 같다. 그래서 en 프롬프트 안에 `더 자세히:` 와 `More details:` 가 함께 나오는 일이 없다. 시험이 채운 결과에 `{{` 가 남지 않음도 본다.
- **언어 파일에 넣을 것(en, zh-CN, 그 언어로 쓴다).**
  1. 질문, 자료, 지시, 지난 문답의 언어와 상관없이 답은 이 언어로 쓴다. 코드, 경로, 명령, 사용자 발화 인용은 원문 그대로.
  2. 코어가 따옴표로 든 한국어 필수 문구의 대응: `:10` "제공된 기록에서는 확인할 수 없어요"와 "제 추측인데요", 상태 낱말.
  3. 표식 철자 대응표(2절). 코어에 적힌 표식 철자는 이 표의 값으로 읽는다는 문장을 같이 둔다(자리표시가 빠진 곳이 있어도 모델이 따르게).
  4. 문장부호: 가운데 점과 엠 대시를 쓰지 않는다. zh-CN 은 중국어 간격호(U+00B7)와 두 칸 줄표(U+2014 둘)도 포함하고, 나열은 `、` 와 `，`.
  5. 쉬운 말, 번역투 피하기, 도입 문구 금지를 그 언어 기준으로.
- **서버에서 언어별로.** `Prompts` 가 도슨트, 학습 분류, 용어 추출 프롬프트마다 세 언어 파일 경로를 가진다(시작 때 임시 폴더에 셋 다 쓴다). 분야 판정은 한 벌. `Pool::new(explainer, systems)` 가 언어별 시스템 프롬프트를 들고, `Question` 에 `lang` 을 더해 `take_thread` 가 그 언어의 프롬프트로 스레드를 연다. 풀 키에 언어를 더한다: `profile\nsession\nthread\nselector\nlang`(`ask.rs:367`). 단발 호출(학습 분류 `ask.rs:430`, 용어 추출 `:625`)도 호출 때 언어를 고른다.
- **"그다음 설명부터" 지키기.** 언어를 바꾸면 다음 질문의 풀 키가 달라 새 스레드가 새 언어 프롬프트로 열린다. 옛 언어 스레드는 유휴 10분 뒤 닫힌다. 카드의 스레드 id(저장 키)는 바뀌지 않으므로 같은 카드 대화가 이어지고, 지난 문답은 `rehydration` 으로 옛 언어 그대로 들어간다. 진행 중인 답은 시작한 언어로 끝난다.
- **omp 서브에이전트 설치본.** `docent install-omp`(`crates/docent/src/install_omp.rs:13`)는 프론트매터 + 설치 때 config 언어의 시스템 프롬프트(코어 채움 + 언어 파일)를 쓴다. 웹에서 언어를 바꿔도 서버는 `~/.omp` 를 고치지 않는다(사용자의 다른 도구 설정을 서버가 바꾸지 않는다, 0037 결정 6). 설정창 언어 칸 안내문에 "omp 안의 /docent 는 `docent install-omp` 를 다시 실행하면 바뀌어요"를 둔다. `crates/docent/tests/setup_cli.rs:24` 의 기대값은 "프론트매터 + ko 기준 자료"로 바뀌고 시험이 `language` 를 명시한다. 개발 명령 `node bin/docent.mjs install-omp`(`app/install-omp.mjs:21`, `AGENTS.md:22`)는 L2 에서 코어의 표식 자리표시 넷을 ko 값으로 채운 뒤 `prompt/lang/ko.md` 를 이어 붙이게 고친다. 그래야 L2 부터 L7 사이에 이 명령을 돌려도 설치본에 `{{DETAIL_HEAD}}` 가 남지 않는다. L7 에서 AGENTS.md 명령을 `docent install-omp` 로 바꾼다.

### 4. 표면별 범위

**제품 이름과 역할어(주인 결정).**

| 자리 | ko | en | zh-CN |
|---|---|---|---|
| 제품 이름: 앱 메뉴 이름, 창 제목(`docent-app` `TITLE`), `<title>`, 작은 창 제목, PWA `name`, 오프라인 화면 제목, 텔레그램 봇 소개 첫 줄, CLI 머리 | 바이브코더 도슨트 | Vibecoder Docent | Vibecoder Docent |
| PWA `short_name` | 도슨트 | Docent | Docent |
| 역할어: 대화 칸 답 주인 이름, 안내문, 설정 설명, 봇 도움말 본문, 지난 문답의 화면 표시 | 도슨트 | Docent | 讲解员 |

(앱 번들 이름과 실행 파일 이름 `docent` 는 바꾸지 않는다.)

| 표면 | 한다 / 안 한다 | 방법과 이유 |
|---|---|---|
| 웹 `app/index.html` 정적 마크업 | 한다 | 서버가 `{{t:키}}` 를 HTML 이스케이프해 치환해 보낸다. 깜빡임이 없다. 이미 `__DOCENT_VERSION__` 을 치환하는 자리(`routes.rs:287-289`) |
| 웹 인라인 JS 글 | 한다 | `t("키", {이름})`. 지금 언어의 카탈로그를 서버가 `<script type="application/json" id="i18n">` 로 넣는다. 직렬화할 때 `<` 를 `\u003c` 로 바꿔 번역문 안의 `</script>`, `<!--` 가 문서를 깨지 못하게 한다 |
| `<html lang>`, 작은 창 문서 `lang` 과 제목 | 한다 | 서버 치환 `__DOCENT_LANG__`, 작은 창은 부모 값을 따름(`index.html:3077`) |
| 내장 모듈 `mobile.mjs`, `transport.mjs`, `session-client.mjs` | 한다 | 화면 글이 있으면 `t` 를 인자로 받는다 |
| 공유 모듈 `conversations.mjs`, `session-view.mjs` + Rust 포트 | 한다 | 함수가 언어(또는 라벨 묶음)를 마지막 인자로 받고 기본은 ko. Node 골든과 Rust 골든은 인자 없이 그대로 통과 |
| Markdown 번들 `app/markdown.jsx` → `assets/docent-markdown.js` | 한다 | 콜아웃 제목, 이미지 안내, 용어 버튼 `aria-label` 을 `mountMarkdown` 옵션의 라벨로 받는다. 용어 링크 앞 경계 검사(`:47`)는 앞 글자나 용어 첫 글자가 한자면 경계로 본다(띄어쓰기 없는 중국어 문장). 번들은 `node app/build.mjs` 로 다시 만든다(0088 이 허용한 Node 사용) |
| PWA `manifest.webmanifest` | 한다 | `routes.rs` 에 따로 갈래를 두고 JSON 으로 만들어 보낸다(`name`, `short_name`, `description`, `lang`). 헤더는 지금과 같게: `application/manifest+json; charset=utf-8`, `no-cache`, `nosniff`(`tests/routes-outer.test.mjs:430-443` 가 보는 값). 이미 설치한 홈 화면 이름은 OS 가 다시 읽을 때까지 남는다 |
| `offline.html`, `sw.js` | 한다 | 서비스 워커가 캐시하는 정적 파일이라 세 언어 문장을 다 담는다. 고르는 기준은 웹이 페이지를 그릴 때마다 써 두는 오프라인 화면용 사본(`localStorage` 의 언어, 정본 아님). 없으면 `navigator.language` 를 1절 규칙으로, 그래도 없으면 en. `sw.js` 의 `CACHE` 를 `docent-offline-v3` 로 올려 설치본이 새 파일을 받게 한다 |
| 중국어 글꼴 | 한다 | `:lang(zh-CN)` 에서 본문과 `.evidence-original`(`index.html:379`) 모두 `"PingFang SC", "Hiragino Sans GB", "Noto Sans SC", "Microsoft YaHei", -apple-system, "Pretendard Variable", Pretendard, sans-serif`(근거 원문은 뒤에 지금의 기호 글꼴들). 내장 Pretendard 는 한국어 자형 한자 수천 자를 담고 있어 앞에 두면 자형이 섞이므로 간체 글꼴을 먼저 둔다 |
| 날짜, 시간 | 한다 | 골든으로 묶인 짧은 시각(`ko_time`)은 ko 는 지금 `Intl("ko-KR")` 그대로, en `Sep 26, 11:30 AM`, zh-CN `9月26日 上午11:30` 을 JS 와 Rust 가 같은 손 표로 만든다(Intl 판차를 피함). 브라우저 전용 자리(`index.html:2068`)는 `toLocaleString` 에 언어별 로캘. 터미널(`util.rs:68`)은 en, zh-CN 을 `2026-01-01 09:05:09` |
| 이름 정렬 | 한다 | ko `ko`, en `en`, zh-CN `zh`(JS `localeCompare`, Rust `icu_collator`). [INFERENCE] 내장 ICU 데이터에 zh 정렬이 있다고 보이나 L1 시험으로 확인하고, 없으면 root(`en`) |
| 터미널 TUI | 한다 | `docent-core::i18n` 을 직접 쓴다. 중국어 전각 문장부호 폭 시험을 `width.rs` 에 더한다 |
| 텔레그램 | 한다 | 메시지, 버튼, `/help`, 명령 설명. 언어를 바꾸면 `setMyCommands` 를 다시 부른다. 명령 이름(`start` 등)과 한글 별칭(`/설정`)은 모든 언어에서 그대로 받는다 |
| macOS 앱 `crates/docent-app` | 한다 | 메뉴, 창 제목, 오류 대화상자. `docent-core` 의존을 더한다(작업공간 크레이트, 새 외부 의존 아님). 메뉴 갱신은 6절 L5 |
| 서버 화면 글 | 한다 | `crates/docent-server/src` 전체: 오류, 라이브 알림(`live.rs` 의 hello, warn), `models.rs` 의 `billingNotice`, 근거 원문 안내(`routes.rs:133`, 호출은 아래 `resolve_evidence_in`), 분류 경고(`learning.rs:411`, `ask.rs:435`), 업데이트 이유(`update.rs`, `app_update.rs`), 설명 생성기 실패(`runner.rs:21-30`, 답 자리에 그대로 나온다), `http.rs`. 만들 때 지금 언어로. `docent-core` 의 입력 검사 400(우리 클라이언트가 잘못 보낼 때만 생김)은 ko 로 두고 허용 목록에 넣는다. 세 가지는 따로 정한다: (1) `docent-core` 의 근거 원문 안내(`evidence.rs:702-752`)는 L1 이 `resolve_evidence_in(…, lang)` 을 두고 기존 `resolve_evidence` 는 ko 로 부르는 얇은 함수로 남긴다(`golden_evidence.rs:218` 불변). (2) `docent-core/src/herdr.rs:68` 의 "작업 공간 {n}" 도 L1 에서 언어 인자(기본 ko). (3) 라이브 `hello`, `warn` 은 캐시(`watch.rs:206-208`, `prefetch.rs:172`, `:198`)에 글 대신 코드와 값을 두고, 보낼 때마다(다시 붙을 때 포함) 지금 언어로 글을 만든다. 언어를 바꾼 뒤 새로 붙은 화면에 옛 언어 알림이 다시 오지 않게 |
| 기본 프로필 이름(`store.rs:36` "기본") | 한다(만들 때만) | 새로 만들 때 지금 언어의 이름. 이미 저장된 이름은 기록이라 그대로 |
| CLI 출력 `crates/docent/src` | 한다(주인 결정) | `setup`, `doctor`, `service`, `update`, `uninstall`, `telegram`, `mobile`, `secret`. config 언어, 없으면 `initial_language` 결과 |
| 서버 로그 줄(`docent: …`) | 안 한다 | 진단과 검색 기준이 한 벌이어야 한다. `docent doctor` 는 로그 글이 아니라 상태 값으로 판정한다 [INFERENCE] |
| 모델용 글 | 안 한다 | 2절 (b) |
| 저장된 설명, 용어집, 즐겨찾기 | 바꾸지 않는다 | 확정 결정 3. 기록의 `lang` 은 용어 규칙 고르기에만 쓴다 |
| 0.x Node 런타임(`app/server.mjs`, `telegram-bot.mjs`, `terminal-ui.mjs`) | 안 한다 | 1.0 은 0.x 를 보안 고침만 한다(0088). Node 서버는 `{{t:}}` 와 `id="i18n"` 을 몰라 화면이 깨지므로 언어팩 이후 Node 서버 화면은 지원 범위 밖이다(미리보기와 디자인 검사는 5절). Node 서버의 설명 프롬프트(`app/server.mjs:58` 이 `prompt/docent.md` 를 그대로 읽음, 자리표시가 채워지지 않음)도 범위 밖이다. 개발 명령 `app/install-omp.mjs` 만 3절대로 고친다 |
| 문서 | README 영어판만(주인 결정) | `README.en.md` 를 새로 두고 `README.md` 맨 위에서 링크한다. 설치 안내, 릴리스 노트, CHANGELOG 는 한국어 유지. L7 에서 오케스트레이터가 쓴다 |
| 번체 | 안 한다 | 확정 결정 2. 번체 OS 새 설치는 en(주인 결정). 같은 틀에 파일 하나로 더할 수 있다 |

### 5. 카탈로그와 시험

**위치와 모양.** `app/i18n/ko.json`, `en.json`, `zh-CN.json`. 평평한 키에 점으로 구역을 나눈다(`settings.general.language`, `action.simpler`, `tg.help`, `tui.keys.send`, `cli.setup.done`, `server.runner.failed`). 값은 문자열뿐. `AGENTS.md` 의 "런타임 코드는 `app/`" 과 맞는다. 용어 대조표 `app/i18n/glossary.tsv`(ko, en, zh-CN, 메모)에 세션, 작업 내용, 대화, 도슨트, 근거, 원문 보기, 깊이(EASY/NORMAL/HARD 는 그대로), 미리 설명, 바로잡기, 즐겨찾기, 용어집, 프로필 등을 둔다.

**읽는 길.** Rust 는 `docent-core::i18n` 이 `include_str!("../../../app/i18n/ko.json")` 처럼 세 파일을 넣고 `crate::js` 의 JSON 파서로 한 번 읽는다(새 의존 없음). 크레이트 밖 경로는 이미 쓰는 방식이다(`assets.rs` 의 `../../app/`, `install_omp.rs:12-14`). 작업공간 크레이트는 `publish = false` 라 `cargo package` 문제가 없다. 웹은 서버가 index.html 에 지금 언어 하나만 넣는다. 그래서 새 정적 경로가 필요 없고 `STATIC_ASSETS` 와 내장 허용 목록 시험(`assets.rs:63-73`)은 바뀌지 않는다. `Prompt` 내장에는 `lang/*.md` 를 더한다(`assets.rs:26-29`).

**함수(Rust 와 JS 같은 이름).**

- `t(키)`: 지금 언어 값, 없으면 ko 값(시험이 빈 키를 막으므로 실행 중 대체는 안전망일 뿐).
- `t(키, {이름: 값})`: `{이름}` 자리표시 치환. 어순이 다른 글(`서브에이전트 {agent}의 {role}`)은 조각 이어 붙이기 대신 한 키에 자리표시로 쓴다. `format!` 으로 조립하던 화면 글은 이 함수로 옮긴다.
- `tn(키, n, {…})`: 복수형. 키는 `키.one`, `키.other` 둘을 세 언어 모두에 둔다(ko, zh-CN 은 같은 글). en 만 n==1 일 때 `.one`. 필요한 곳은 개수 글(세션 N개, 카드 N장, 파일 N개, N분 전, 생략 N개) [INFERENCE: 추출 중 목록을 확정].

**시험.**

| 시험 | 내용 | 자리 |
|---|---|---|
| ko 골든 불변 | `tests/golden/` 전부와 Node 골든(`tests/golden-*.test.mjs`)이 손대지 않은 기대값으로 통과 | 모든 슬라이스 |
| 키 완전성 | 세 파일의 키 집합이 같다. 코드와 index.html 의 `t("…")`, `{{t:…}}` 키가 모두 있다. `tn("키")` 로 부르는 키는 `.one`, `.other` 가 세 언어에 다 있고, `.one`, `.other` 키를 `t` 로 직접 부르지 않는다 | `crates/docent-core/tests/i18n.rs` |
| en, zh-CN 에 한글 없음 | 값에 `[가-힣]` 이 없다 | 같은 파일 |
| 자리표시 일치 | 키마다 `{이름}` 집합이 세 언어에서 같다 | 같은 파일 |
| 금지 부호 | en, zh-CN 값에 U+00B7(가운데 점), U+2014(엠 대시, 중국어 두 칸 줄표 포함), U+30FB, U+2027 이 없다 | 같은 파일 |
| 한글 리터럴 잔존 | 화면 소스에서 주석과 `#[cfg(test)]` 아래를 빼고 한글 든 문자열 리터럴을 모아 허용 목록 `app/i18n/keep-ko.txt`(모델용 글, 한글 명령 별칭, 로그 줄, 입력 검사 400, 구역별 이유 머리)와 대조한다. 범위는 슬라이스마다 넓힌다: L1 `docent-core` 화면 함수, L2b `crates/docent-server/src` 전체, L3 내장 웹 파일과 `markdown.jsx`, L4 `docent-tui/src`, L5 `docent-app/src` 와 `crates/docent/src` | 같은 파일 |
| 프롬프트 바이트 | ko 합본 시스템 프롬프트 == `tests/data/docent-ko-baseline.md`(L2 시작 때 뜬 자료). ko 로 채운 내부 프롬프트 == 지금 파일. ko `install-omp` 설치본(Rust 와 `app/install-omp.mjs` 둘 다) == 프론트매터 + 기준 자료. 채운 결과에 `{{` 없음 | `crates/docent-server` 단위 시험, `crates/docent/tests/setup_cli.rs`, `node --test`(install-omp 시험이 있으면) |
| 표식 파서 | 세 언어 표본 답(상태, 결론, 자세히, 근거 푸터, 전각 콜론, 표식만 다른 언어인 답)이 `parse_answer`, `extract_citations`, `extract_citations_indexed`, `telegram_format` 을 통과 | `crates/docent-core/tests/i18n_answers.rs` |
| 용어 추출 | 언어별 표본에서 `extract_term_spans(raw, lang)` 가 기대 용어와 겉모양(공백, 전각 괄호)을 낸다. ko 의 `extract_terms` 결과는 지금과 같다 | 같은 파일 |
| 화면 이름 | en 에서 `/api/history`, `/api/jobs` 의 `display` 와 미리 설명 카드가 영어. ko 는 지금 값과 같고, 설명 방식 질문에만 이름이 새로 붙는다 | `crates/docent-server` 시험 |
| 언어 전환 | 같은 카드에서 언어를 바꾸면 새 풀 키, 같은 스레드 id, 새 시스템 프롬프트, 다음 답부터 새 언어 표식. 분류 도중 바꿔도 그 기록은 답한 언어 | `conversation.rs`, `ask.rs` 시험(가짜 explainer) |
| 처음 정하기 | `learning.json` 있음 → ko. 없음 + OS ko/zh-Hans/zh-Hant/zh-TW/fr/없음 → ko/zh-CN/en/en/en/en. 이미 있으면 안 바꿈. 서비스로 뜬 비 macOS 서버는 en 을 써 넣고 다음 시작에도 en. `AppleLanguages` 출력 파싱(정상, 빈 배열, 실패) | `i18n.rs` 시험(OS 값을 인자로) |
| config 동시 쓰기 | 언어, peers, 텔레그램 주인을 동시에 저장해도 셋 다 남는다. `quiesce` 가 config 쓰기를 기다린다 | `crates/docent-server/tests/store.rs` |
| 문서 이스케이프 | 번역문에 `</script>` 를 넣어도 index.html 이 깨지지 않는다. manifest 헤더 셋 유지 | `routes.rs` 시험 |
| 실제 모델 표본 | 아래 | L2 직후, L6 에서 다시 |

**실제 모델 표본(가장 위험한 가정을 먼저).** L2 가 끝나면 언어별 프롬프트와 질문 끝 줄이 있으므로 화면 번역 없이 `/api/ask` 로 잰다. Rust 미리보기 서버(`DOCENT_NO_KEYRING=1 TYPESAFE_API_KEY= DOCENT_PEERS= DOCENT_ON_LISTEN=`, 임시 `DOCENT_HOME`, 4747 아님)에서 en, zh-CN 각각 질문 3개: EASY 하나, 미리 설명 하나, 전사가 줄어 작업 지도가 붙는 긴 세션의 "왜" 질문 하나(0094 의 코드 맥락이 켜져 있으면 켠 채로). 답 언어, 표식, 근거 푸터와 지도 ref, 금지 부호, 용어 추출, 한국어 섞임을 본다. `/api/ask` 경로를 타지 않는 용어 뽑기(`/api/wiki/extract`, `keyword-extractor.txt`)도 언어마다 한 번 부른다. 모델 호출 약 14번(설명 6 + 분류 6 + 용어 2). 결과는 `_local/i18n-samples/` 에만. 섞이면 2절의 고치는 순서대로 하고 L3 에 들어가기 전에 설계를 다시 본다.

**미리보기와 디자인 검사.** 언어팩부터는 Rust 바이너리로만 본다: `cargo build -p docent` 뒤 `DOCENT_BIN=target/debug/docent`. `scripts/check-design.mjs` 는 다음처럼 바꾼다(L3).

1. `DOCENT_BIN` 이 없으면 "언어팩 이후 디자인 검사는 Rust 바이너리로만 해요. `cargo build -p docent` 뒤 `DOCENT_BIN=target/debug/docent` 를 붙여 주세요" 를 찍고 실패로 끝난다. `docs/design-check.md` 의 기본 명령을 이 꼴로 고친다.
2. 임시 `config.json` 에 `language` 를 늘 쓴다(`DOCENT_LANGUAGE`, 기본 ko). 검사하는 컴퓨터의 OS 언어가 결과를 바꾸지 않게.
3. 언어별 표본 답을 넣고, "한 줄 글자 수" 규칙을 언어로 나눈다: ko 한글 44자, zh-CN 한자 44자, en 라틴 90자 이하(같은 42em 문단).
4. 1280x800, 820x1180, 390x844 에서 설정창 탭 6개 줄, 220px 사이드바, 목록 설정 팝오버, 버튼 줄의 넘침과 잘림을 잰다.

크기, 행간, 여백, 자간 0 은 세 언어 같다. 문단 너비를 언어마다 바꾸지 않는다(설계자 판단: 한 레이아웃). `tests/routes-outer.test.mjs:402` 부근의 Node 서버 `/` 검사가 무엇을 보는지는 L3 에서 확인하고, 한국어 글을 보는 단언이면 Node 서버 범위 밖 결정에 맞춰 그 단언만 정리한다.

### 6. 슬라이스

시작 조건: 0094 S5, S6 이 들어간 뒤(S5 가 근거 파서와 `docent-core/src/lib.rs`, S6 이 `docent.md` 를 고치므로). 0093 은 이미 들어갔고 아이콘 교체도 끝났다. 카탈로그 세 파일에 슬라이스마다 키를 더하므로 순서대로 한 명씩 한다. 각 슬라이스는 en, zh-CN 초벌(모델)을 같이 넣어 완전성 시험을 지킨다. `AGENTS.md`, `CHANGELOG.md`, `docs/architecture.md`, `README.md`, `README.en.md` 는 어느 슬라이스도 소유하지 않는다. 넣을 문구를 보고에 적고 오케스트레이터가 L7 에서 쓴다.

**0094 S4, S4b 와의 차례(확정).** 두 ADR 이 같은 파일을 고치고 작성자는 git 을 쓰지 않으므로 한 작업 폴더에서 차례로만 한다.

- L1 은 0094 결정 지점과 S4 를 기다리지 않는다(`docent-core` 와 공유 JS 만 고친다).
- 0094 S4(`conversation.rs`, `ask.rs`, `learning.rs`, `store.rs`, `lib.rs`)는 L2b 가 끝난 뒤에 들어간다. 그때는 서버 잔존 검사가 켜져 있으므로 S4 의 화면 글(오류 400 등)은 처음부터 `t()` 키와 세 언어 초벌로 넣는다.
- 0094 S4b(`app/index.html` 의 스위치)는 L3 뒤에 들어간다. 화면 글은 `{{t:}}`, `t()` 키로, 디자인 검사는 `DOCENT_BIN` 으로 한다.
- 0094 의 비교용 바이너리는 0094 가 정한 대로 따로 떠 둔 작업 폴더에서 빌드해 언어팩 편집이 섞이지 않게 한다.

| 슬라이스 | 내용 | 소유 파일 | 검증 명령 |
|---|---|---|---|
| L1 공유 순수 모듈 | `i18n` 모듈(`Lang`, `t`, 자리표시, `tn`, 태그 고르기, `initial_language` 와 `AppleLanguages` 파싱, 날짜 표, 정렬 고르기), 표식 세 언어 내부 파서(두 인용 입구 공유), `extract_term_spans(raw, lang)` 와 그 위의 `extract_terms`, `glossary_term`, `action_of`, `resolve_evidence_in`, `herdr.rs` 작업 공간 이름 언어 인자, 공유 모듈의 언어 인자(기본 ko). JS 와 Rust 를 같이 | `crates/docent-core/src/{i18n.rs(신규),lib.rs,slots.rs,evidence.rs,review.rs,dialogue.rs,conversations.rs,session_view.rs,telegram_format.rs,herdr.rs,js/collate.rs}`, `crates/docent-core/Cargo.toml`(windows-sys 기능), `app/conversations.mjs`, `app/session-view.mjs`, `app/i18n/*`, `crates/docent-core/tests/{i18n.rs,i18n_answers.rs}` | `cargo test -p docent-core`, `node --test tests/golden-*.test.mjs` |
| L2 서버 핵심과 프롬프트 | 맨 처음 ko 기준 자료 뜨기, config 잠금과 `update_config`, `quiesce`, `save_owner`, `language` 처음 정하기와 API(서버 쪽은 `serve()`), health 필드, 기록 `lang`, 언어별 프롬프트와 풀 키, 단발 프롬프트 고르기, `classify_later` 와 `parse_plan` 의 언어, 질문 끝 언어 줄, Jev 겉모양, 화면 이름 `display`(history, jobs, prefetch), index.html 과 manifest 치환과 이스케이프, `말투` 절 이동과 코어 표식 자리표시, 내부 프롬프트 자리표시, setup, service install, install-omp(Rust 와 Node 개발 명령) | `crates/docent-server/src/{store.rs,settings.rs,server.rs,routes.rs,ask.rs,conversation.rs,learning.rs,wiki.rs,jev.rs,lib.rs,assets.rs,prefetch.rs,share.rs,peers.rs(부르는 곳만),telegram/bot.rs(save_owner 만)}`, `crates/docent-server/src/prompts/*.txt`, `crates/docent-server/tests/{store.rs,data/docent-ko-baseline.md}`, `prompt/docent.md`, `prompt/lang/*.md`, `crates/docent/src/{setup.rs,service.rs,install_omp.rs}`, `crates/docent/tests/{setup_cli.rs,service_cli.rs}`, `app/install-omp.mjs` | `cargo test -p docent-server`, `cargo test -p docent`, `cargo test -p docent-core`, 임시 HOME 에서 `docent install-omp` 와 `node bin/docent.mjs install-omp` 로 ko 설치본이 기준 자료와 같은지 |
| 표본 1차 | 5절 실제 모델 표본 약 14번 | `_local/i18n-samples/` | 사람 판정, 결과를 오케스트레이터에 보고 |
| L2b 서버 화면 글 | `docent-server/src` 의 화면 글 전부(4절 서버 화면 글, 기본 프로필 이름), `resolve_evidence_in` 호출, 라이브 알림 캐시를 코드와 값으로. `update::NOT_INSTALLABLE_REASON` 은 `crates/docent/src/update.rs` 와 `crates/docent/tests/update_cli.rs` 가 직접 쓰므로 L5 전까지 ko 상수로 남기고(허용 목록), 화면에 보내는 자리만 `t()` 를 쓴다 | `crates/docent-server/src/**`(telegram 제외), `crates/docent-core/src/watch.rs`(알림 캐시 부분만), 관련 `crates/docent-server/tests/*`(telegram 제외), `app/i18n/*` | `cargo test -p docent-server`, `cargo test -p docent-core`, `cargo test -p docent`(상수 유지 확인), `cargo test -p docent-core --test i18n`(서버 전체 잔존 검사) |
| L3 웹 | 정적 마크업 `{{t:}}`, 인라인 JS `t()`, `actionOf`, 일반 탭 언어 칸, 다시 읽기 규칙과 작은 창 예외, 중국어 글꼴, `offline.html` 과 `sw.js`, 내장 모듈 글, Markdown 번들 라벨과 경계, 디자인 검사 | `app/index.html`, `app/mobile.css`, `app/{mobile,transport,session-client}.mjs`, `app/markdown.jsx`, `app/assets/docent-markdown.js`, `app/offline.html`, `app/sw.js`, `app/i18n/*`, `scripts/check-design.mjs`, `docs/design-check.md`, `tests/routes-outer.test.mjs`(필요할 때만) | `node app/build.mjs`, `cargo build -p docent`, `cargo test -p docent-server`, `cargo test -p docent-core --test i18n`, `DOCENT_BIN=target/debug/docent ~/SERVICES/docent/jev-env npm run check:design` 를 ko, en, zh-CN 으로, 브라우저 기하 세 크기 x 세 언어 |
| L4 터미널과 텔레그램 | TUI 글과 설정 항목, 질문 보낼 때 언어 맞추기와 바뀌면 기록 목록 다시 받기, 너비 시험, 텔레그램 메시지와 버튼, `/settings` 언어 버튼, 명령 재등록 | `crates/docent-tui/src/**`, `crates/docent-tui/tests/**`, `crates/docent-server/src/telegram/**`, `crates/docent-server/tests/telegram_*.rs`, `app/i18n/*` | `cargo test -p docent-tui`, `cargo test -p docent-server telegram`, `cargo test -p docent-core --test i18n` |
| L5 macOS 앱과 CLI | 앱: `Menus` 를 `Mutex<Menus>` 로 두고 `rebuild_menu(app, lang, version_note, updating)` 이 메뉴, 버전 줄, 업데이트 상태, 핸들을 함께 다시 만든다. `boot` 의 붙기 성공 직후와 창마다 `WindowEvent::Focused(true)` 때 `/api/health` 를 작업 스레드에서 묻고(주 스레드를 막지 않게), 언어가 바뀌었을 때만 `run_on_main_thread` 로 메뉴와 열린 창 제목(`set_title`)을 맞춘다. 붙기 전 오류는 config 언어, 없으면 `initial_language`. CLI 출력 전부. `NOT_INSTALLABLE_REASON` 상수를 언어별 함수로 바꾸고 `crates/docent/src/update.rs`, `crates/docent/tests/update_cli.rs` 를 같이 옮긴다 | `crates/docent-app/{Cargo.toml,src/**}`, `crates/docent/src/**`(L2 부분 제외), `crates/docent/tests/**`(setup_cli, service_cli 의 L2 부분 제외), `crates/docent-server/src/update.rs`(상수 자리만), `app/i18n/*` | `cargo test -p docent-app`, `cargo test -p docent`, `cargo test -p docent-server update`, macOS 에서 `cargo build -p docent-app`, `cargo test -p docent-core --test i18n` |
| L6 번역과 검토 | en, zh-CN 값과 `prompt/lang/*.md` 다듬기, 대조표 확정, Fable 과 Agy 검토 반영, 실제 모델 표본 2차 | `app/i18n/*`, `prompt/lang/{en,zh-CN}.md`, `_local/i18n-samples/` | `cargo test --workspace`, 실제 모델 표본(5절), 세 언어 `check:design` |
| L7 통합 | ADR 상태와 결과 정리, `AGENTS.md`(코어 프롬프트 규칙 문구, `install-omp` 명령, 빠른 링크), `CHANGELOG.md` `[Unreleased]`, `docs/architecture.md`, `README.en.md` 새로 쓰기와 `README.md` 맨 위 링크, 반영(사용자 요청 때) | 오케스트레이터 | `cargo test --workspace`, 세 언어 `check:design` |

README 영어판을 L7 에 두는 이유: 화면 이름, 설정 위치, 명령 출력이 L3~L6 에서 확정된 뒤에 써야 다시 고치지 않는다. 한국어 README 와 같은 내용을 옮기되 설치 안내 문서는 링크만 둔다(한국어 유지).

### 7. 번역 절차

1. **초벌.** 슬라이스 작성자(모델)가 키를 더할 때 en, zh-CN 초벌을 같이 넣는다. 대조표 용어와 4절 제품 이름, 역할어 표를 따른다.
2. **검토 준비.** L6 시작 때 Agy 로그인 상태를 먼저 확인한다(`~/.local/bin/agy` 로 짧은 요청 하나). 안 되어 있으면 사용자에게 알리고 기다린다. 재로그인은 사람 인증 단계라 에이전트가 대신 하지 않는다.
3. **검토.** Fable(claude-fable 계열)과 Agy 가 같은 묶음을 따로 본다: 세 카탈로그를 키 순서로 나란히 둔 표, `prompt/lang/{en,zh-CN}.md`, 대조표, 주요 화면 스크린샷(en, zh-CN), 실제 모델 표본. 검토 지시에 반드시 넣는다: 가운데 점과 엠 대시 금지(중국어 간격호 U+00B7, 두 칸 줄표 U+2014 둘 포함), 자리표시 `{이름}` 보존, 기계용 표식(2절)은 바꾸지 않음, 제품 이름과 역할어는 4절 표대로, 버튼은 짧게(영어 라벨이 칸을 넘지 않게), 쉬운 말, 대조표와 다른 용어는 근거와 함께 제안.
4. **반영.** 두 검토가 다르면 대조표 기준으로 고르고 고른 이유를 대조표 메모 칸에 남긴다. 반영 뒤 5절 시험과 세 언어 디자인 검사를 다시 돈다.

## 검토 지적 반영

1차(계획 검토):

| 지적 | 반영 | 자리 |
|---|---|---|
| Fable B1 표식과 용어 파싱 | 반영 | 2절, 5절 |
| Fable B2 프롬프트 고정, 키에 언어 | 반영 | 3절 |
| Fable B3 새 설치 OS 언어 | 반영(2판에서 service install, 서비스 서버 en 쓰기 추가) | 1절 |
| Fable B4 문자열 세 종류 | 반영(2판에서 `display` 를 화면 글로) | 2절 |
| Fable B5 공유 모듈, 0.x, `app/i18n/` | 반영. `STATIC_ASSETS` 는 바뀌지 않음(카탈로그를 index.html 에 넣음) | 4절, 5절 |
| Fable B6 빠진 화면 | 반영 | 4절 |
| Fable B7 값싼 시험 넷 | 반영 | 5절 |
| Fable B8 미리보기와 한글 기준 규칙 | 반영 | 5절 |
| Fable B9 글꼴과 깜빡임 | 반영(2판에서 간체 글꼴 먼저) | 4절 |
| Fable B10 조립 글, 복수형, 날짜, 정렬 | 반영 | 4절, 5절 |
| Fable B11 순서와 Agy 로그인 | 반영 | 6절, 7절 |
| Fable C3 공용 문서 소유 | 반영 | 6절 |
| Agy 2, 3, 4, 5, 17, 18, 19, 20(1차) | 반영(2판 항목은 아래 2차 표) | |

2차(설계 검토):

| 지적 | 반영 | 자리 |
|---|---|---|
| Fable M1 / Agy 막음 2 화면 `display` | 반영: 서버가 지금 언어 이름으로, `prefetch.rs` L2 소유, 웹 `actionOf` 세 목록, 시험 | 2절, 6절 |
| Fable M2 서버 화면 글 소유 | 반영: L2b, 잔존 검사 `docent-server/src` 전체 | 4절, 5절, 6절 |
| Fable M3 표본 순서 | 반영: L2 직후 1차, L6 2차 | 5절, 6절 |
| Fable M4 Node 서버 화면 | 반영: `check-design.mjs` 가 `DOCENT_BIN` 없으면 안내와 함께 끝남, `design-check.md` 명령 고침, Node 서버 범위 밖 명시 | 4절, 5절 |
| Fable M5 Linux 서비스 설치 뒤 ko 로 뒤집힘 | 반영: service install 도 호출, 서비스 서버가 en 을 써 넣음 | 1절 |
| Fable M6 코어 표식 철자 | 반영: 언어 파일에 철자 대응표 | 3절 |
| Fable M7 근거 라벨, 개념 재사용, localStorage 서술, 작은 창 | 반영 | 2절, 1절, 4절 |
| Fable X1 / Agy 막음 1 `:89` 겹침 | 반영: S6 뒤 `docent.md` 기준, 언어 무관 문장은 코어 "답 형식"에 남음, 1판 문장 삭제 | 3절 |
| Fable X2 순서 | 반영: 시작 조건 "0094 S5, S6 뒤" | 6절 |
| Fable X3 / Agy 15 긴 세션 표본 | 반영: 언어당 긴 세션 "왜" 질문, 섞일 때 폴백 | 5절, 2절 |
| Fable 5절 CLI 는 설계자 몫, 제품 이름은 사용자 몫, 빠진 결정(문서, 열린 터미널) | 반영: CLI 포함, 제품 이름과 역할어 표, README 영어판만, 터미널은 질문 보낼 때 언어 맞춤 | 1절, 4절, 6절 |
| Agy 막음 4 `extract_citations_indexed` | 반영: 내부 파서 한 곳, 두 입구 시험 | 2절, 5절 |
| Agy 막음 5 코어 본문 표식 | 반영: `:30, 47, 60, 62, 80` 자리표시, ko 바이트 동일 | 3절 |
| Agy 막음 6 중국어 글꼴 순서 | 반영: 간체 글꼴 먼저, `.evidence-original` 포함 | 4절 |
| Agy 10 Markdown 번들, `sw.js`, 서버 정상 응답 글 | 반영 | 4절, 6절 |
| Agy 11 title 규칙, `parse_plan` 언어, Jev, 위키 오기 | 반영(Jev 판정 지시는 (b)로 두고 겉모양만 원문, 표본으로 확인) | 2절 |
| Agy 12 `setup_cli.rs`, setup 순서, `app/install-omp.mjs` | 반영 | 1절, 3절, 6절 |
| Agy 13 앱 메뉴 갱신 구조 | 반영 | 6절 L5 |
| Agy 14 `check-design.mjs` 과소 추정 | 반영 | 5절 |
| Agy 16 i18n 스크립트 이스케이프, manifest 헤더 | 반영 | 4절, 5절 |
| Agy 17 domains 모순, `quiesce`, `save_owner`, `AppleLanguages`, `tn` 검사, 줄번호 | 반영(줄번호는 0093 반영 뒤 값으로) | 1절, 3절, 5절 |
| Agy 3절 사용자 결정 판정(번체 폴백을 사용자 결정으로) | 반영: 주인 결정으로 en | 1절, 아래 |
| Agy 1, 3, 7, 8, 9, 18(2차) | 0094 소관, 이 문서와 닿는 부분(인용 파서 공유)만 반영 | 2절 |

3차(문구 정리):

| 지적 | 반영 | 자리 |
|---|---|---|
| Fable R1 / Agy 새 중요 1 S4, S4b 와 L2, L2b, L3 겹침 | 반영(확정 차례): S4 는 L2b 뒤, S4b 는 L3 뒤, 비교용 바이너리는 따로 뜬 작업 폴더 | 6절 |
| Fable R3 / Agy 새 막음 1 Node 설치 명령과 `:60` | 반영: `app/install-omp.mjs` 가 자리표시를 ko 값으로 채움, `:60` 의 `**더 자세히:**` 도 자리표시, Node 서버 설명 프롬프트도 범위 밖 | 3절, 4절 |
| Fable 사소 1, 2 | 반영: `:60` 포함, ko 기준 자료를 L2 시작 때 `tests/data/docent-ko-baseline.md` 로 뜸 | 3절, 5절, L2 |
| Agy 새 중요 2 `service_cli.rs:78`, `server.rs`, `jev.rs` | 반영: 시험 단언 조정, 서버 쪽 처음 정하기는 `serve()`, `extract_term_spans` 로 겉모양 전달, 세 파일 L2 소유 | 1절, 2절, L1, L2 |
| Agy 새 중요 3 `resolve_evidence_in`, `herdr.rs`, 라이브 알림 캐시 | 반영: 둘 다 L1, 알림 캐시는 코드와 값으로 두고 보낼 때 지금 언어로(L2b, `watch.rs` 일부 포함) | 4절, L1, L2b |
| Agy 사소 5 `keyword-extractor.txt`, `/api/wiki/extract` | 반영: 그 파일용 언어 문장과 en gloss 상한, 표본에 용어 뽑기 1건씩 | 2절, 5절 |
| Agy 사소 6 `EXPLAIN_ACTIONS` display, TUI 캐시 | 반영: ko 에서도 설명 방식 질문에 display 가 붙음을 명시, 터미널은 언어가 바뀌면 기록 다시 받기 | 2절, L4 |
| Agy 사소 7 줄 번호 밀림 | 반영: L2 는 줄 번호가 아니라 글로 찾음 | 3절 |
| Agy 사소 8 `Focused(true)` 조회 | 반영: 작업 스레드에서 묻고 바뀌었을 때만 주 스레드에서 다시 만듦 | L5 |
| Agy 사소 9 `NOT_INSTALLABLE_REASON` | 반영: L5 전까지 ko 상수 유지, L5 에서 함수로 옮김 | L2b, L5 |
| Agy 새 막음 2, 새 중요 4, 사소 1~4 | 0094 소관 | |

## 확정 (주인 결정)

1. **CLI 출력도 언어를 따른다.** 서버 로그 줄은 ko 유지. L5.
2. **제품 이름과 역할어.** 4절 표: 제품 이름 ko "바이브코더 도슨트", en, zh-CN "Vibecoder Docent". 역할어 en "Docent", zh-CN "讲解员".
3. **번체 중국어 OS 의 새 설치는 en.**
4. **문서는 이번에 README 영어판만.** 설치 안내, 릴리스 노트, CHANGELOG 는 한국어. L7 오케스트레이터.

## 설계자 판단

- 정본은 config.json `language` 하나. 웹 localStorage 는 오프라인 화면용 사본만.
- 기존 사용자 기준은 `learning.json` 하나. 처음 정하기는 setup, service install, install-omp, 서버 시작 순으로 먼저 부른 쪽이 쓴다.
- 모델용 글은 번역하지 않고, 답 언어는 언어 파일 + 질문 끝 한 줄로 정한다. 화면 이름 `display` 는 서버가 지금 언어로 채운다.
- 표식은 파서 한 곳이 세 언어를 늘 함께 받는다. 표식 글자는 프로토콜이라 검토에서 바꾸지 않는다.
- 프롬프트는 코어 하나(표식 자리표시) + `prompt/lang/<언어>.md`(말투 절 이동). ko 합본은 L2 시작 때 파일과 바이트가 같다.
- 웹은 서버 치환(마크업)과 `t()`(JS). 새 정적 경로 없음. Node 서버 화면은 범위 밖.
- 열린 터미널은 질문 보낼 때, 열린 웹 창과 앱은 다시 보일 때 언어를 확인한다. 작은 창이 열려 있으면 버튼만.
- omp 서브에이전트 설치본은 서버가 고치지 않고 `install-omp` 재실행으로 바뀐다.
- 날짜는 골든 자리만 손 표, 브라우저 전용 자리는 Intl. 디자인 검사 문단 너비는 언어마다 같다.
- 저장 근거 라벨은 ko 그대로, 화면이 역할로 다시 그린다.

## 하지 않는 것

- 화면별 언어 고르기, 브라우저나 OS 언어 자동 따르기(확정 결정 1과 충돌).
- 언어별 코어 프롬프트 사본, 언어별 index.html 빌드.
- 저장된 설명, 용어집, 즐겨찾기 다시 번역.
- 모델용 요청문, 전사 형식, 스레드 키 입력 번역.
- 번체, 오른쪽에서 왼쪽 언어.
- 0.x Node 런타임 번역(개발용 `app/install-omp.mjs` 한 줄 고침만).
- 설치 안내, 릴리스 노트, CHANGELOG 번역.

## 결과

- (+) 한 번 고르면 설명, 웹, PWA, 앱, 터미널, 텔레그램, CLI 가 같은 언어. 바꾼 다음 설명부터 새 언어이고 같은 카드 대화가 이어진다.
- (+) ko 는 출력, 프롬프트, 골든이 바이트까지 그대로다.
- (+) 저장된 답은 만든 언어대로 읽히고 용어도 그 규칙으로 뽑힌다.
- (-) 화면 글 약 1,700줄을 옮기는 큰 변경이라 슬라이스를 순서대로만 할 수 있다.
- (-) 이미 설치한 PWA 이름과 omp 설치본은 바로 바뀌지 않는다(각각 OS 갱신, `install-omp`).
- (-) 모델용 글이 한국어라 작은 모델이 섞어 답할 위험이 남는다. L2 직후 표본으로 먼저 확인한다.
- (-) Node 서버(`node app/server.mjs`) 미리보기는 더 쓸 수 없다.
- 영향 범위: `crates/docent-core/src/{i18n.rs,slots.rs,evidence.rs,review.rs,dialogue.rs,conversations.rs,session_view.rs,telegram_format.rs,js/collate.rs}`, `crates/docent-server/src/**`, `crates/docent-tui/src/**`, `crates/docent-app/**`, `crates/docent/src/**`, `crates/docent/tests/**`, `app/{index.html,mobile.css,*.mjs,markdown.jsx,assets/docent-markdown.js,manifest.webmanifest,offline.html,sw.js,i18n/*}`, `prompt/docent.md`, `prompt/lang/*`, `scripts/check-design.mjs`, `docs/design-check.md`, `tests/routes-outer.test.mjs`(필요할 때), `AGENTS.md`, `CHANGELOG.md`, `docs/architecture.md`, `README.md`, `README.en.md`.

## 구현 결과

- 표식 파서: ko 는 반각 콜론만 받는다(0.x 골든 유지). en, zh-CN 은 반각과 전각 콜론을 받고, 라틴 표식은 대소문자를 구분하지 않는다.
- en, zh-CN 용어는 답에서 `**용어** (풀이)` 꼴로 쓴 것만 모은다(표본 1차 근거).
- 자동 다시 읽기는 초안, 진행 중인 설명, 작은 창이 있으면 버튼만 보인다(초안은 메모리에만 있기 때문).
- en 한 줄 글자 수는 소문자 평균 폭으로 셈한다(약 83자).
- 프롬프트 내장은 `docent-core` 의 `include_str!` 한 곳이다.
- `GET /api/health` 의 `language` 가 화면이 현재 언어를 아는 자리다.
- 텔레그램 명령 재등록은 L4 에서 했다.
- 검토(Fable, Agy) 지적은 반영했고, 확정한 용어는 `app/i18n/glossary.tsv` 에 있다.

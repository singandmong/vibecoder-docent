# 0086 — Antigravity 대화 읽기

Date: 2026-12-02
Status: Accepted (주인 요청 2026-12-01). [0085](0085-session-hierarchy.md)의 구동환경 넷(OMP, Claude Code, Codex, Antigravity) 중 남은 Antigravity 를 더한다.

## 문제

Antigravity(IDE 와 CLI `agy`)는 다른 에이전트처럼 대화마다 jsonl 파일을 쓰지 않는다. 대화 목록은 SQLite 하나(`conversation_summaries.db`)의 행이고, 본문은 대화마다 SQLite(`conversations/<id>.db`)의 `steps` 표에 protobuf 바이트로 들어 있다. 검색 색인(`conversations_fts`)은 대화의 일부 단계만 담고 있어 본문으로 쓸 수 없다. 그래서 [0054](0054-host-adapters-and-session-file.md)의 "파일 하나 = 세션 하나" adapter 로는 읽을 수 없다.

## 결정

1. **[0056](0056-session-catalog-module.md) 제공자로 따로 만든다(`app/antigravity.mjs`).** IDE(`~/.gemini/antigravity`)와 CLI(`~/.gemini/antigravity-cli`)를 함께 읽고, 세션 id 는 `antigravity:ide/<id>`, `antigravity:cli/<id>`다. 작업 폴더의 git 위치 기억과 자동 실행 규칙은 다른 제공자와 같은 것을 쓴다.
2. **읽기 전용, WAL 포함.** `node:sqlite` 의 읽기 전용 열기로 아직 합쳐지지 않은 최근 쓰기까지 읽는다. 바뀐 것은 db 와 `-wal` 의 수정 시각과 크기로 안다. `node:sqlite` 가 없는 Node 에서는 Antigravity 만 꺼진다.
3. **본문은 정해진 필드만 읽는다.** 사용자 글, 보이는 답(고친 답이 있으면 그것), 도구 호출과 결과, `ask_question` 질문과 선택지, 단계 시각. 생각(thinking)은 전사에 넣지 않는다. 스키마를 추측해 다른 필드를 해석하지 않고, 읽을 수 없는 단계는 건너뛴다.
4. **열림.** Herdr 창이 그 대화 id 를 알리거나 생성 중(`not_fully_idle`)이면 열림, 강제 종료(`killed`)면 닫힘이다. 그 밖(창은 열려 있으나 대기 중)은 열림을 모르는 것으로 두어, 열어 둔 대화가 30분 뒤 끝난 세션으로 숨지 않게 한다. 서브에이전트 대화(`nesting_depth > 0`)는 워커로 자동 실행이다.
5. **본문 파일이 없는 옛 대화**(`.pb` 만 있거나 파일 없음)는 목록에는 보이고, 열면 읽을 수 없다고 알린다(422). 모델을 부르지 않는다.
6. **라이브.** 파일 꼬리를 따라가는 대신 새 단계(idx)를 읽는 사건 출처로 같은 재생과 분류 규칙을 쓴다.

## 결과

- 웹, 텔레그램, 터미널의 구동환경 단계에 Antigravity 가 나온다.
- Antigravity 내부 형식이 바뀌면 목록은 보여도 본문이 비거나 422 가 날 수 있다. 실측 형식과 필드 번호는 `app/antigravity.mjs` 머리 주석에 둔다.

## 하지 않는 것

- `.pb` 파일과 검색 색인 읽기, 생각 글 보여 주기.

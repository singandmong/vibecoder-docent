# 아무 에이전트나 도슨트에 붙이기

도슨트가 모르는 AI 에이전트의 세션도 목록에 나오고 설명을 들을 수 있게 하는 방법이다. 결정은 [ADR 0155](../../docs/decisions/0155-connect-any-agent-over-acp.md).

> For AI coding agents: the user asked you to connect a tool to Vibecoder Docent. Follow the steps below, run the checks yourself, and report in the user's language. 사용자가 "이 도구를 도슨트에 붙여 줘"라고 했다면 아래 순서대로 직접 하고 결과만 쉬운 말로 알린다.

## 사용자가 할 일

쓰는 AI 에게 이렇게 말한다.

> https://github.com/singandmong/vibecoder-docent/tree/main/adapters/acp 를 읽고, 내가 쓰는 `<도구 이름>` 을 도슨트에 붙여 줘.

## 1. 그 도구가 ACP 를 말하는지 본다

ACP([Agent Client Protocol](https://agentclientprotocol.com))는 에이전트와 화면이 표준 입출력으로 대화하는 공개 규격이다. 도구의 도움말에서 `acp` 하위 명령이나 `--acp` 옵션을 찾는다. [공식 등록소](https://agentclientprotocol.com/get-started/registry)에도 명령이 적혀 있다.

```sh
docent agent add my-agent -- my-agent acp
```

- 이름은 영문 소문자, 숫자, `-`. 화면에 그대로 보인다.
- 저장하기 전에 한 번 띄워 세션 목록과 최근 대화 하나를 읽어 본다. 모델은 부르지 않는다.
- 성공하면 끝이다. 켜져 있는 도슨트를 다시 켤 필요도 없다.
- **그 도구로 작업하던 프로젝트 폴더에서 실행한다.** 폴더를 알려 줘야 그 폴더의 세션만 주는 도구가 있어, 도슨트가 이 폴더를 기억한다. 세션이 0개로 나오면 다른 작업 폴더에서 `docent agent test <이름>` 을 한 번씩 실행한다.
- 이 컴퓨터에 있는 알려진 도구는 `docent agent list` 에 나오고 `docent agent add <이름>` 만으로 붙는다.

## 2. 안 되면 연결 프로그램을 만든다

다음 말이 나오면 그 도구는 필요한 답을 주지 않는다.

| 나온 말 | 뜻 |
|---|---|
| ACP로 답하지 않았어요 | ACP 가 없거나 명령, 인자가 틀렸다 |
| 켜지자마자 꺼졌어요 | 설치가 덜 됐거나 명령, 인자가 틀렸다. 뒤에 붙은 도구의 말을 본다 |
| 세션 목록을 주지 않아요 | `session/list` 가 없다 |
| 지난 대화를 주지 않아요 | `session/load` 가 없다 |

그 도구가 대화 기록을 파일이나 DB 로 남긴다면, 그것을 읽어 메서드 세 개에만 답하는 작은 프로그램을 만든다. 언어는 이 컴퓨터에 이미 있는 것을 쓴다. 예제는 [bridge-example.mjs](bridge-example.mjs)(Node, 의존성 없음)이고, 고칠 곳은 `sessions()` 와 `messages()` 두 함수다.

```sh
docent agent add my-agent -- node /절대/경로/bridge.mjs
```

### 규칙

한 줄에 JSON 하나씩(JSON-RPC 2.0), 표준 입력으로 받고 표준 출력으로 답한다. 로그는 표준 오류로 보낸다. 표준 입력이 닫히면 끝난다.

| 받는 것 | 답 |
|---|---|
| `initialize` | `{"protocolVersion": 1, "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"list": {}}}}` |
| `session/list` | `{"sessions": [{"sessionId", "cwd", "title", "updatedAt"}]}` 최근 것부터 |
| `session/load` `{sessionId, cwd}` | 대화를 `session/update` 알림으로 처음부터 차례대로 보낸 뒤 `{}` |

- `sessionId` 는 같은 세션이면 늘 같아야 한다. 저장된 설명이 이 값에 붙는다.
- `cwd` 는 작업 폴더의 절대 경로다. 프로젝트 이름과 브랜치가 여기서 나온다.
- `updatedAt` 은 ISO 8601 시각이고 기록이 바뀌면 바뀌어야 한다. 도슨트는 이 값이 바뀔 때만 대화를 다시 읽는다. 없으면 목록 맨 뒤로 가고 새 카드가 늦게 뜬다.
- 같은 대화를 다시 보낼 때 앞부분이 바뀌면 안 된다. 새 기록은 뒤에만 붙인다.

`session/update` 의 `params.update` 는 세 가지면 충분하다.

```json
{"sessionUpdate": "user_message_chunk", "messageId": "1", "content": {"type": "text", "text": "로그인 고쳐줘"}}
{"sessionUpdate": "agent_message_chunk", "messageId": "2", "content": {"type": "text", "text": "고쳤어요."}}
{"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "src/login.rs 고치기", "kind": "edit", "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "ok"}}]}
```

AI 가 사용자에게 선택지를 물은 기록은 `tool_call` 의 `rawInput` 에 `{"questions": [{"question": "...", "options": [{"label": "..."}]}]}` 로 넣으면 질문 카드가 된다.

### 지킬 것

- 기록은 읽기만 한다. 고치거나 지우지 않는다.
- 로그인 정보, 토큰이 든 파일을 읽거나 내보내지 않는다. 대화 기록만 읽는다.
- 모르는 요청에는 `{"error": {"code": -32601, "message": "..."}}` 로 답한다.

## 3. 확인한다

```sh
docent agent test my-agent    # 다시 읽어 보기
docent doctor                 # 연결한 에이전트 모두 점검
docent agent remove my-agent  # 연결만 지움. 그 도구의 기록은 그대로
```

"내 말, AI 답, 도구 사용" 수가 0 이 아닌지, 도슨트 목록에서 세션을 열었을 때 카드가 나오는지까지 본다.

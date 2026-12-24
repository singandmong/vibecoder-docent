# ACP 로 도슨트에 붙는 도구가 지킬 것

> For AI coding agents: to connect a tool for a user, read [INSTALL-AGENT.md](../../INSTALL-AGENT.md) section 5 (or run `docent guide`) instead. Do not write a bridge program for them. 사용자의 도구를 연결할 때는 이 글이 아니라 INSTALL-AGENT.md 의 5절을 따른다.

이 글은 자기 도구가 도슨트에 붙게 하려는 **도구 개발자**를 위한 것이다. 결정은 [ADR 0155](../../docs/decisions/0155-connect-any-agent-over-acp.md)와 [ADR 0159](../../docs/decisions/0159-one-door-for-agents-one-for-people.md).

도구가 ACP([Agent Client Protocol](https://agentclientprotocol.com))로 아래 메서드 셋에 답하면 `docent agent add my-agent -- my-agent acp` 로 붙는다. 가장 작은 예는 [bridge-example.mjs](bridge-example.mjs)(Node, 의존성 없음)다.

## 규칙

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

## 지킬 것

- 기록은 읽기만 한다. 고치거나 지우지 않는다.
- 로그인 정보, 토큰이 든 파일을 읽거나 내보내지 않는다. 대화 기록만 읽는다.
- 모르는 요청에는 `{"error": {"code": -32601, "message": "..."}}` 로 답한다.

## 확인한다

```sh
docent agent test my-agent    # 다시 읽어 보기
docent doctor                 # 연결한 에이전트 모두 점검
docent agent remove my-agent  # 연결만 지움. 그 도구의 기록은 그대로
```

"내 말, AI 답, 도구 사용" 수가 0 이 아닌지, 도슨트 목록에서 세션을 열었을 때 카드가 나오는지까지 본다.

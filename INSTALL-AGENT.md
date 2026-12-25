# 바이브코더 도슨트 설치와 연결 안내 (AI 에이전트용)

> For AI coding agents. The user gave you this link, or you ran `docent guide`, because they want Vibecoder Docent installed or one of their AI tools connected to it. Do the work yourself with commands. The user may not know how to open a terminal, so never hand them a command to type. Talk to the user in their language, in plain words.

도슨트는 AI가 한 일의 기록을 읽고 쉬운 말로 설명하는 앱이다. 이 컴퓨터에서만 돌고, 기록은 읽기만 한다.

- 설치를 부탁받았으면 1부터 차례대로 한다. 도구 연결도 부탁받았으면 5까지 한다.
- 도슨트가 이미 있고 연결만 부탁받았으면 2에서 실행 파일을 찾은 뒤 바로 5로 간다.

## 지킬 것

- 묻는 것은 3의 질문 하나뿐이다. 나머지는 확인해서 기본값으로 하고, 끝에 무엇을 했는지 알린다.
- API 키, 휴대폰 연결, 다른 컴퓨터, 터미널 화면은 묻지 않는다. 원하면 나중에 도슨트 설정에서 한다.
- 모델을 부르는 확인(`docent doctor --probe`)은 하지 않는다. 사용자가 화면의 **확인**을 누르거나 첫 설명을 들을 때 확인된다.
- 비밀값(API 키, 로그인 토큰)을 받아 적거나 읽지 않는다. 로그인은 사용자가 그 도구에서 직접 한다.
- `sudo`, 관리자 권한, 공개 인터넷 노출(포트 포워딩, Tailscale Funnel)은 쓰지 않는다. Node.js 는 필요 없다.
- 안 된 것을 됐다고 말하지 않는다. 다 된 것의 기준은 `docent doctor --json` 의 `ok` 가 `true` 인 것이다.

## 1. 여기가 맞는 컴퓨터인지 본다

도슨트는 **사용자가 앉아 있는, AI 도구를 쓰는 컴퓨터**에 깔아야 한다. 화면을 그 컴퓨터의 브라우저로 본다.

| 지금 명령이 도는 곳 | 할 일 |
|---|---|
| 사용자의 macOS, Linux, Windows | 계속한다 |
| WSL | AI 도구를 WSL 안에서 쓰면 여기에, Windows 에서 쓰면 Windows 에 깐다 |
| 클라우드 에이전트, 원격 SSH, 개발 컨테이너, 가상 작업실 | 깔지 않는다. "이 AI 는 내 컴퓨터가 아닌 곳에서 돌고 있어서 여기에 깔면 볼 수 없어요. 내 컴퓨터에서 도는 AI 에게 같은 말을 해 주세요."라고 알리고 끝낸다 |

지원: macOS, Linux(x86_64, arm64), Windows(x86_64).

## 2. 이미 있는지 찾는다

아래에서 처음 찾은 것을 쓴다. 이 글에서 `docent` 는 찾은 실행 파일을 뜻한다. PATH 에 없으면 **절대 경로로 부른다**.

- PATH: `command -v docent` (Windows: `where.exe docent`)
- macOS, Linux: `~/.local/bin/docent`
- macOS 앱: `/Applications/Vibecoder Docent.app/Contents/MacOS/docent`
- Windows: `%LOCALAPPDATA%\Programs\docent\docent.exe`

`docent --version` 이 `0.` 으로 시작하면 옛 npm 설치다. `npm uninstall -g vibecoder-docent videcoder-docent` 로 지우고 새로 깐다. 기록(`~/.docent`)은 남는다.

## 3. 하나만 묻는다

> **컴퓨터를 켤 때 도슨트도 켤까요?**
> - 켜기 (추천): 늘 켜져 있어 브라우저만 열면 돼요.
> - 아니요: 필요할 때 AI 에게 "도슨트 켜 줘"라고 해요.

선택지를 보여 주는 질문 도구가 있으면 그것으로 묻는다. 사용자가 이미 "알아서 해 줘"라고 했으면 켜기로 하고 묻지 않는다. 도슨트가 이미 켜져 있고 버전도 최신이면 묻지 않는다.

## 4. 깔고 켠다

macOS, Linux:

```sh
curl -fsSL https://github.com/singandmong/vibecoder-docent/releases/latest/download/install.sh | sh
~/.local/bin/docent setup --yes --service --open
```

Windows PowerShell:

```powershell
irm https://github.com/singandmong/vibecoder-docent/releases/latest/download/install.ps1 | iex
& "$env:LOCALAPPDATA\Programs\docent\docent.exe" setup --yes --service --open
```

- 3에서 "아니요"면 `--service` 를 뺀다.
- 설치 스크립트는 받은 파일의 sha256 을 릴리스와 맞춰 보고, 다르면 아무것도 깔지 않는다. 그때는 그대로 알리고 한 번만 다시 해 본다.
- 같은 명령이 새 버전으로 올리기도 한다. macOS 앱이 이미 있으면 설치하지 않고 앱을 연다.
- 이미 켜진 도슨트는 자동 시작 쪽으로 넘겨받는다. 자동 시작을 등록할 수 없는 컴퓨터면 이번만 켜고, 그렇게 알려 준다.
- 브라우저가 열리면 처음 쓰는 사람에게는 "AI 에이전트 연결" 화면이 뜬다. 화면이 없는 컴퓨터라 열리지 않을 수 있으니 주소도 알려 준다.

끝나면 점검한다.

```sh
docent doctor --json
```

| 값 | 뜻 |
|---|---|
| `ok` | 서버가 켜져 있고, 기록을 읽었고, 설명할 AI 가 있다 |
| `server.running`, `server.sessions` | 켜져 있는지, 도구마다 읽은 세션 수 |
| `tools`, `omp.found` | 설명할 AI(Claude Code, Codex, omp). 하나는 있어야 한다 |
| `found` | 이 컴퓨터에 있지만 아직 연결하지 않은 도구 |
| `agents` | 연결한 도구와 읽히는지 |
| `next` | 남은 할 일 |

`ok` 가 `false` 면 `next` 를 보고 할 수 있는 것은 직접 한다. 사람이 할 일이 남으면(설명할 AI 설치나 로그인, 아직 쓴 적 없는 도구) 그것만 쉬운 말로 알린다. 설명할 AI 가 없어도 작업 목록은 볼 수 있다.

## 5. AI 도구를 연결한다

omp, Claude Code(터미널과 데스크톱 앱), Codex, Gemini CLI, Antigravity, pi 는 저절로 읽힌다. 연결하지 않는다.

그 밖의 도구는 아래 차례로 해 보고, 되는 곳에서 멈춘다.

### 5.1 아는 도구

```sh
docent agent list            # 찾은 도구가 나온다
docent agent add <이름>       # 읽어 보고, 될 때만 저장한다
```

그 도구로 작업하던 프로젝트 폴더에서 실행한다. 폴더를 알려 줘야 세션을 주는 도구가 있다. 세션이 0개면 다른 작업 폴더에서 `docent agent test <이름>` 을 한 번 더 한다.

### 5.2 ACP 를 말하는 도구

도구의 도움말에서 `acp` 하위 명령이나 `--acp` 옵션을 찾는다. [등록소](https://agentclientprotocol.com/get-started/registry)에도 있다.

```sh
docent agent add my-agent -- my-agent acp
```

이름은 영문 소문자, 숫자, `-` 이고 화면에 그대로 보인다.

### 5.3 기록 파일을 남기는 도구

도구가 대화를 JSON 이나 JSONL 파일로 남기면, 어느 칸이 무엇인지만 적은 규칙으로 도슨트가 직접 읽는다. **프로그램을 짜지 않는다.**

1. 도구의 문서나 홈 폴더의 이름(`~/.<도구>`, `~/.config/<도구>`, `~/.local/share/<도구>`, macOS `~/Library/Application Support/<도구>`, Windows `%APPDATA%\<도구>`)에서 기록 폴더를 찾는다. 파일 이름, 크기, 바뀐 시각만 본다.
2. 후보 파일 하나의 앞 몇 줄만 열어 모양을 본다. 이름에 `auth`, `token`, `credential`, `key`, `cookie`, `secret` 이 든 파일은 열지 않는다.
3. 규칙을 임시 파일로 쓰고 등록한다.

```json
{
  "root": "~/.my-agent/sessions",
  "files": "*/chat.jsonl",
  "role": "message.role",
  "user": "user",
  "assistant": "assistant",
  "text": "message.content",
  "cwd": "cwd",
  "title": "title"
}
```

```sh
docent agent add my-agent --files rule.json
```

| 칸 | 뜻 |
|---|---|
| `root` | 그 도구 하나의 기록 폴더. 홈 폴더 안이어야 한다. 홈 전체나 `~/Library` 같은 공용 폴더는 거절한다 |
| `files` | `root` 아래 세션 파일. 파일 하나가 세션 하나다. `*` 는 이름 한 칸이고 `**` 는 없다 |
| `messages` | JSON 파일에서 메시지 배열의 자리. 파일 전체가 배열이거나 JSONL 이면 뺀다 |
| `role` | 메시지마다 누가 말했는지 적힌 자리 |
| `user`, `assistant` | 그 자리에서 사람과 AI 를 뜻하는 값. 여럿이면 `["user", "human"]` |
| `text` | 메시지의 글. 글이거나 `[{"type": "text", "text": "..."}]` 모양의 배열 |
| `cwd`, `title` | (선택) 작업 폴더와 제목의 자리. JSON 은 파일 맨 위, JSONL 은 값이 있는 첫 줄에서 찾는다 |

- 자리는 점으로 잇는다: `message.content`.
- 내 말과 AI 답이 둘 다 읽혀야 저장된다. 안 되면 나온 말(역할 칸에서 본 값, 틀린 칸)을 보고 규칙을 고친다.
- 실제로 재 본 예(둘 다 `user` 는 `user`, `assistant` 는 `assistant`): Continue 는 `root` `~/.continue/sessions`, `files` `*.json`, `messages` `history`, `role` `message.role`, `text` `message.content`, `cwd` `workspaceDirectory`. gptme(macOS)는 `root` `~/Library/Application Support/gptme/logs`, `files` `*/conversation.jsonl`, `role` `role`, `text` `content`.

### 5.4 안 되는 도구

기록이 DB(SQLite, `state.vscdb`), Markdown, 암호문이거나 클라우드에만 있으면 도슨트는 읽지 못한다. 연결 프로그램을 새로 짜거나 기록을 복사해 바꾸지 말고, "이 도구는 기록을 도슨트가 읽을 수 없는 모양으로 남겨서 아직 연결할 수 없어요."라고 알린다.

### 5.5 확인한다

```sh
docent agent test my-agent    # 내 말과 AI 답의 수가 0 이 아닌지
```

켜져 있는 도슨트를 다시 켤 필요는 없다. 세션 목록에 곧 나온다. 사용자가 연결을 지워 달라고 할 때만 `docent agent remove my-agent` 를 한다. 그 도구의 기록은 그대로 남는다.

## 6. 알린다

짧게, 쉬운 말로 알린다.

- 깔렸는지, 켜졌는지, 읽은 작업이 몇 개인지, 어떤 도구를 연결했는지
- 화면 주소(보통 `http://127.0.0.1:4747`)와 쓰는 법: 작업을 고르고, 카드를 누르고, 궁금한 것을 묻는다
- 자동 시작을 켰는지. 껐으면 "다음에 볼 때는 저에게 도슨트를 켜 달라고 하세요."
- 남은 일이 있으면 그것 하나

## 문제 해결

| 증상 | 할 일 |
|---|---|
| `docent` 를 찾지 못함 | 2의 자리에서 찾아 절대 경로로 부른다 |
| 포트를 다른 프로그램이 씀 | 환경변수 `DOCENT_PORT` 에 `4848` 을 두고(PowerShell 은 `$env:DOCENT_PORT = "4848"`) 4의 `setup` 명령을 다시 한다. 뒤의 `docent` 명령에도 같은 값을 준다 |
| 켜져 있는 서버의 버전이 다름 | `docent restart` |
| 설명할 AI 를 못 찾음 | `claude`, `codex`, `omp` 중 하나가 깔려 있는지 본다. 자리가 특별하면 환경변수 `CLAUDE_BIN`, `CODEX_BIN`, `OMP_BIN` 에 경로를 두고 `docent stop` 뒤 4의 `setup` 명령을 다시 한다 |
| 도구가 켜지자마자 꺼짐 | 그 도구의 설치가 덜 됐거나 명령이 틀렸다. 뒤에 붙은 도구의 말을 본다 |
| macOS 앱이 처음에 안 열림 | 시스템 설정 > 개인정보 보호 및 보안 > 그래도 열기 |
| 서버가 켜지지 않음 | `~/.docent/server.log` 의 마지막 줄을 보고 쉬운 말로 알린다 |

# 기여 안내

바이브코더 도슨트에 고칠 점이나 아이디어가 있으면 이슈와 PR로 알려 주면 된다. 개발을 몰라도 [버그 제보](https://github.com/singandmong/vibecoder-docent/issues/new/choose)는 할 수 있다. 아래는 코드를 고치려는 사람에게 필요한 것만 적는다.

## 준비물

- Rust stable (edition 2024). 서버, CLI, 터미널, macOS 앱이 모두 Rust다.
- Node.js 24. 화면 묶음을 만들고, 일부 시험이 Node로 돈다. CI와 같은 버전이다.
- (선택) [Bun](https://bun.sh). 중계 서버(`relay/`)를 고칠 때만 쓴다.
- (선택) 설명까지 실제로 받아 보려면 omp, Claude Code, Codex 중 하나를 설치하고 로그인한다. 자동 시험은 모델을 부르지 않는다.

## 개발 시작

```sh
npm ci
npm run build              # app/assets/ 화면 묶음 생성 (커밋 대상)
cargo build -p docent      # target/debug/docent
```

개발할 때는 저장 폴더와 포트를 따로 쓴다. 실제 `~/.docent`와 켜 둔 도슨트(4747)를 건드리지 않는다.

```sh
DOCENT_HOME=/tmp/docent-dev DOCENT_PEERS= cargo run -p docent -- --no-open --port 4803
```

브라우저에서 `http://127.0.0.1:4803`을 연다. 화면 파일(`app/`)은 실행 파일 안에 들어가므로 고친 뒤 다시 빌드하고 서버를 다시 켜야 보인다.

`app/assets/`는 커밋한다. 실행 중 CDN을 쓰지 않기 때문이고(ADR 0015), CI가 빌드 결과를 다시 만들어 커밋된 것과 같은지 본다. `app/assets/docent-markdown.js`를 손으로 고치지 말고 `app/markdown.jsx` 같은 원본을 고친 뒤 `npm run build`를 돌린다.

자주 쓰는 환경변수: `DOCENT_HOME`, `DOCENT_PORT`, `DOCENT_HOST`, `DOCENT_PEERS`, `DOCENT_LANGUAGE`, `OMP_BIN`, `CLAUDE_BIN`, `CODEX_BIN`.

## 폴더

| 폴더 | 내용 |
| --- | --- |
| `crates/docent` | CLI |
| `crates/docent-server` | 로컬 서버와 설명 만들기 |
| `crates/docent-core` | 여러 곳이 함께 쓰는 규칙과 다국어 |
| `crates/docent-transcripts` | AI 도구의 작업 기록 읽기 |
| `crates/docent-tui` | 터미널 화면 |
| `crates/docent-app` | macOS 앱 |
| `app/` | 웹 화면과 언어 파일(`app/i18n/`) |
| `prompt/` | 설명 규칙 |
| `relay/` | 휴대폰 연결용 중계 서버 |

`bin/docent.mjs`와 `app/server.mjs`는 0.x의 Node 서버다. Rust 서버와 결과가 같은지 비교하는 시험에만 쓰고, 지금 화면을 띄우지는 못한다.

## 구조 규칙

- **코어 프롬프트는 `prompt/docent.md` 하나.** 호스트, 도구, 파일 경로 이름을 쓰지 않는다. 고치면 `crates/docent-server/tests/data/docent-ko-baseline.md`도 같이 고친다.
- **어댑터는 얇은 껍데기.** `adapters/<host>/`에는 프론트매터와 설치 방법만 두고 프롬프트 본문을 복사하지 않는다. 코어는 `docent install-omp`가 붙여서 설치한다.
- **도슨트는 설명 전용.** 코드 수정, 명령 실행, 커밋 경로를 새로 만들지 않는다. 설명하는 모델에는 도구를 주지 않는다(ADR 0160).
- **화면 글은 `app/i18n/`에 둔다.** `ko.json`, `en.json`, `zh-CN.json` 세 파일의 키가 같아야 한다.
- **결정은 `docs/decisions/NNNN-*.md`에 남긴다.** 이미 있는 ADR의 결론을 문서 안에서 조용히 뒤집지 않는다. 뒤집어야 하면 새 ADR을 쓴다.
- **문서는 한국어 평서체**("~다")로 쓴다. README처럼 사용자에게 읽히는 안내는 쉬운 문장을 쓴다.
- **비밀값과 실제 세션 기록을 커밋하지 않는다.** 스크린샷, 문서 예시, 시험 값은 가짜 데이터로 만든다. 기기 이름은 `my-mac` 같은 예시를 쓴다.
- **변경은 `CHANGELOG.md`의 `Unreleased`에 적는다.** [Keep a Changelog](https://keepachangelog.com/ko/1.1.0/) 형식이다. 버전 올리기와 태그는 관리자가 한다.

## 시험

CI(`.github/workflows/ci.yml`)가 돌리는 것과 같은 명령이다.

```sh
cargo test --workspace --no-fail-fast               # macOS, Windows, Linux
npm run build && git diff --exit-code -- app/assets # 화면 묶음이 커밋된 것과 같은지
npm run build:pages
node --test tests/*.test.mjs app/*.test.mjs
cd relay && bun test core.test.ts
```

- 급할 때는 고친 곳만 돌려도 된다. 예: `cargo test -p docent-core --test i18n`. 나머지는 PR의 CI가 확인한다.
- 자동 시험은 실제 모델 호출을 검증하지 않는다. 설명 내용을 바꿨으면 실제로 설명을 받아 보고, 무엇을 확인했는지 PR에 적는다.
- 버그를 고칠 때는 재현이 먼저다.
- 포매터 전체 실행은 하지 않는다. 주변 코드 스타일을 따른다.

화면(CSS, 레이아웃, 여백)을 고쳤을 때는 디자인 검사를 세 언어로 돌린다. Chrome이 필요하고 CI에는 들어 있지 않다. 규칙은 `docs/design-check.md`에 있다.

```sh
cargo build -p docent
for lang in ko en zh-CN; do
  DOCENT_BIN=target/debug/docent DOCENT_LANGUAGE=$lang npm run check:design
done
npm run check:palette      # 색을 고쳤을 때
```

`TYPESAFE_API_KEY`가 있으면 같은 기준을 Jev로도 판정한다. 없어도 수치 검사는 모두 돈다.

## PR

PR을 열면 확인 목록이 자동으로 채워진다. 커밋 메시지는 `feat:`, `fix:`, `docs:` 접두어를 쓰고 한 가지 일만 담는다. 보안 문제는 PR이나 이슈가 아니라 [SECURITY.md](SECURITY.md)의 방법으로 알려 준다.

## 라이선스

이 저장소는 MIT 라이선스다(`LICENSE`). 기여한 코드도 같은 조건으로 들어온다. 함께 배포하는 글꼴과 아이콘의 조건은 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)에 있다.

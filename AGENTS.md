# AGENTS.md - vibecoder-docent

> **설치, 실행, 도구 연결을 부탁받았으면 이 파일이 아니라 [INSTALL-AGENT.md](INSTALL-AGENT.md)를 열어 처음부터 따른다.** 아래는 이 저장소의 코드를 고칠 때만 쓴다. (Asked to install or connect Docent? Follow INSTALL-AGENT.md, not this file.)

## 지침 적용 범위

- 이 파일은 **이 저장소를 개발하는 에이전트**의 작업 지침이다. 개발 에이전트는 사용자 요청 범위에서 코드와 문서를 생성·수정하고 빌드·테스트·실행으로 검증한다. 커밋·푸시·배포는 별도 요청이 있을 때만 한다.
- **제품 도슨트**는 앱의 설명 생성이나 도슨트 서브에이전트로 실행되는 역할이다. 설명 전용·읽기 전용 제한은 제품 도슨트에 적용하며, 저장소 개발 에이전트의 구현·검증을 금지하지 않는다.
- 제품 도슨트의 실행 지침은 `prompt/docent.md`가 유일한 정본이다. 개발 중 이 파일을 읽으면 제품의 동작을 정의하는 수정·검토 대상이며, 개발 에이전트 자신의 역할 지침으로 적용하지 않는다.
- 아래 문서는 필요할 때 읽는 참고 자료다. 제품 프롬프트와 과거 결정 문서를 개발 지침에 자동 포함하지 않도록 일반 Markdown 링크를 사용한다.

## 프로젝트 핵심

- 바이브코더가 웹앱, 모바일 PWA, 터미널, macOS 앱에서 작업 기록을 이해하고 복습하는 설명 전용 도슨트. 화면들은 같은 로컬 서버와 학습 기억을 사용한다(ADR 0037). 서브에이전트 어댑터는 배관·평가용.
- 제품 도슨트는 설명만 한다. 사용자의 작업 코드를 수정하거나 커밋하거나 실행하지 않는다.
- 답변 언어는 쉬운 한국어. 용어를 쓰면 한 줄로 풀어 쓴다.

## 구조 규칙

- 코어 프롬프트는 `prompt/docent.md` 하나이고, 호스트, 도구, 경로 이름을 쓰지 않는다. 표식 자리표시(`{{DETAIL_HEAD}}` 등)를 언어 값으로 채운 뒤 `prompt/lang/<ko|en|zh-CN>.md`(말투와 출력 언어만)를 잇는다. 코어를 고치면 `crates/docent-server/tests/data/docent-ko-baseline.md` 도 같이 고친다.
- 어댑터(`adapters/<host>/`)는 프론트매터와 설치 방법만. 프롬프트 본문을 복사하지 않는다.
- 런타임 코드는 `bin/`(CLI), `app/`(서버·웹·터미널·데스크톱), `scripts/`뿐. 웹 기반 설명 표시에는 Streamdown·React와 로컬 빌드를 사용한다. 자산은 패키지에 포함하고 실행 중 CDN은 사용하지 않는다 (ADR 0015·0037).
- 새 결정은 `docs/decisions/NNNN-*.md` 로 남긴다. 문서 안에서 결정을 번복하지 않는다.
- 코어나 omp 확장을 고치면 `docent install-omp`(Rust, config 언어로 설치. 개발 중이면 `target/debug/docent install-omp`)를 다시 실행한다.
- 학습 기억은 사용자·개념·범위를 구분한다. EASY/NORMAL/HARD는 선호이며 능력 등급이 아니다. 근거·저장·PiP 계약은 ADR 0014를 따른다.
- 화면(CSS, 레이아웃, 여백, 버튼 배치)을 고치면 글자, 여백, 정렬을 검사한다. 이 프로젝트의 규칙과 명령은 `docs/design-check.md`, 공통 절차는 전역 스킬 `jev-design-check`. 관리자 기기에서는 `~/SERVICES/docent/jev-env npm run check:design`으로 Jev 판정까지 통과시킨다(키 위치와 기기별 주의는 `~/SERVICES/docent/README.md`). 그 밖의 환경에서는 `TYPESAFE_API_KEY`를 환경변수로만 넣는다. "Jev로 검사했다"는 키를 넣은 실행 결과일 때만 말한다. 화면 문구에 가운데 점과 엠 대시를 쓰지 않는다.
- 화면 검사 명령: `cargo build -p docent` 뒤 `DOCENT_BIN=target/debug/docent ~/SERVICES/docent/jev-env npm run check:design` 을 `DOCENT_LANGUAGE` ko, en, zh-CN 으로 세 번 돌린다. 규칙은 31개. 아이콘(`app/icons.mjs`)을 고쳤으면 먼저 `npm run build` 로 화면 묶음을 다시 만든다.
- 화면 글은 `app/i18n/{ko,en,zh-CN}.json` 의 평평한 점 키(Rust `docent_core::i18n::{t, t_with, tn}`, 웹 `{{t:키}}` 와 `t()`)로 둔다. 한국어로 남기는 글은 `app/i18n/keep-ko.txt`(경로별), 용어는 `app/i18n/glossary.tsv`. 모델용 글(전사 머리, 작업 지도 머리, 요청문)은 번역하지 않는다.

## 운영 원칙

- `AGENTS.md` 는 300줄 미만. 상세 규칙은 문서로 분리.
- 비밀값은 파일에 쓰지 않는다.
- 공개 저장소 `origin`(singandmong/vibecoder-docent) 의 `main` 이 정본이다. 2026-10 에 foxion37 계정에서 singandmong 조직으로 옮겼고 옛 주소는 GitHub 가 넘겨 준다. 변경은 CHANGELOG·버전 갱신 → noreply 작성자로 커밋 → `main` 푸시 → `v<버전>` 태그 푸시 순서. 태그가 GitHub Release tgz 를 만든다. `archive` 원격(옛 비공개 히스토리)에는 푸시하지 않는다.

## 빠른 링크

- [프로젝트 맥락](CONTEXT.md)
- [개념](docs/concept.md)
- [초기 범위](docs/scope.md)
- [현재 구조](docs/architecture.md)
- [디자인 검사](docs/design-check.md)
- [열린 질문](docs/open-questions.md)
- [0001 문서 우선](docs/decisions/0001-docs-first.md)
- [0002 코어와 어댑터](docs/decisions/0002-host-agnostic-core-omp-first.md)
- [제품 도슨트 프롬프트 (개발 에이전트 지침 아님)](prompt/docent.md)
- [omp 어댑터](adapters/omp/README.md)
- [0003 전사 정규화](docs/decisions/0003-eval-transcripts-and-normalizer.md)
- [0004 답 형식](docs/decisions/0004-answer-format.md)
- [0005 로컬 웹앱](docs/decisions/0005-surface-local-web-app.md)
- [0006 라이브와 기억](docs/decisions/0006-live-and-memory.md)
- [0007 배포](docs/decisions/0007-distribution.md)
- [0008 용어집과 복습](docs/decisions/0008-glossary-and-faq.md)
- [0009 긴 전사](docs/decisions/0009-long-transcripts.md)
- [0010 미리 알려주기](docs/decisions/0010-proactive-hints.md)
- [0011 다른 컴퓨터 연결](docs/decisions/0011-peers-over-tailscale.md)
- [0012 최근 사건 재생](docs/decisions/0012-refresh-and-replay.md)
- [0013 Claude 서브에이전트 전사](docs/decisions/0013-claude-subagent-transcripts.md)
- [0014 학습 기억과 근거](docs/decisions/0014-learning-evidence-and-pip.md)
- [0015 설명 중심 화면](docs/decisions/0015-explanation-first-surface.md)
- [0016 모델 선택](docs/decisions/0016-docent-model-selection.md)
- [0028 격리 실행과 스레드 대화](docs/decisions/0028-isolated-runner-and-live-threads.md)
- [0029 중단과 바로잡기](docs/decisions/0029-ask-jobs-stop-steer-queue.md)
- [0030 학습 분류](docs/decisions/0030-light-learning-classification.md)
- [0031 서버 미리 설명](docs/decisions/0031-server-side-pre-explanation.md)
- [0032 분류 시점과 세션 제공자](docs/decisions/0032-classify-after-answer-and-more-hosts.md)
- [0033 카드 원문](docs/decisions/0033-card-output-as-first-message.md)
- [0034 공유 설정](docs/decisions/0034-host-toggle-in-settings.md)
- [0035 모양 설정](docs/decisions/0035-settings-tabs-and-content-size.md)
- [0036 프로젝트 이름](docs/decisions/0036-rename-vibecoder.md)
- [0037 모바일, 터미널, macOS](docs/decisions/0037-mobile-terminal-and-macos.md)
- [0072 화면에서 새 버전 받기](docs/decisions/0072-update-from-release.md)
- [0073 릴리스에 macOS 앱 포함](docs/decisions/0073-macos-app-in-release.md)
- [0076 텔레그램 상주 봇](docs/decisions/0076-telegram-resident-bot.md)
- [0077 텔레그램에서 새 버전 받기](docs/decisions/0077-update-from-telegram.md)
- [0078 텔레그램 설명 방식과 이어 묻기](docs/decisions/0078-telegram-style-before-answer.md)
- [0079 텔레그램 요약과 세션 목록](docs/decisions/0079-telegram-digest-and-session-list.md)
- [0080 다른 컴퓨터 연결](docs/decisions/0080-peers-in-settings.md)
- [0081 macOS 앱 안에서 업데이트](docs/decisions/0081-macos-app-update.md)
- [0082 끝난 세션 숨기기](docs/decisions/0082-hide-finished-sessions.md)
- [0083 꼬리 너머의 최근 사건](docs/decisions/0083-replay-beyond-tail.md)
- [0084 텔레그램 설정](docs/decisions/0084-telegram-settings.md)
- [0085 세션 위계와 자동 실행](docs/decisions/0085-session-hierarchy.md)
- [0086 Antigravity 대화 읽기](docs/decisions/0086-antigravity-sessions.md)
- [0087 Jev 없이 차례 끝 답 카드](docs/decisions/0087-turn-end-cards-without-jev.md)
- [0088 Rust 로 다시 쓰기](docs/decisions/0088-rust-rewrite.md), [Rust 전환 계획](docs/rust-rewrite-plan.md)
- [0089 다른 사람이 설치하는 길](docs/decisions/0089-install-and-distribution.md)
- [0090 세션마다 도슨트 고용 (2.0 방향)](docs/decisions/0090-hire-a-docent-per-session.md)
- [0091 컴팩트 세션 목록과 모양 설정](docs/decisions/0091-compact-session-list.md)
- [0092 작업 내용 카드와 영역 이름](docs/decisions/0092-work-pane-cards-and-pane-labels.md)
- [0093 설정창 영역별 탭과 질문 원문 보기](docs/decisions/0093-settings-area-tabs.md)
- [0094 작업 지도와 코드 맥락](docs/decisions/0094-work-map-and-code-context.md)
- [0095 언어팩 (영어, 중국어 간체)](docs/decisions/0095-language-pack.md)
- [0096 시험판 업데이트 채널](docs/decisions/0096-prerelease-update-channel.md)
- [0097 현재 세션은 작업 내용 칸 위에, 세션 창은 고르기만](docs/decisions/0097-current-session-in-work-pane.md)
- [0098 고정 자체 서명 인증서로 macOS 서명](docs/decisions/0098-stable-codesign-identity.md)
- [0099 텔레그램은 고른 세션만, 카드 설정](docs/decisions/0099-telegram-requested-session-only.md)
- [0100 열려 있는 세션은 작업 중](docs/decisions/0100-open-sessions-are-in-progress.md)
- [0101 컴퓨터 이름과 제목 콜아웃](docs/decisions/0101-machine-names-and-title-callout.md)
- [0102 다른 컴퓨터 세션도 컴퓨터 이름](docs/decisions/0102-peer-machine-names.md)
- [0103 컴퓨터 이름 직접 정하기와 첫 연결 안내](docs/decisions/0103-editable-machine-name.md)
- [0104 현재 세션 머리의 이름과 설명](docs/decisions/0104-session-about-header.md)
- [0105 현재 세션 카드를 세션 창 맨 위로 되돌린다](docs/decisions/0105-current-session-card-in-sidebar.md)
- [0106 테두리 없는 칩과 카드, 색 테마 템플릿 8종, 구동환경 고유 색](docs/decisions/0106-borderless-palettes-and-agent-colors.md)
- [0107 현재 세션 카드 면과 가로선, 구동환경 색 점, 약간 입체인 칩, sunset 글래스](docs/decisions/0107-current-session-card-chips-and-sunset-glass.md)
- [0110 기본 색 테마 ink, 끊기지 않는 맨 위 띠, 카드 버튼 자리](docs/decisions/0110-ink-default-one-top-band-and-card-buttons.md)
- [0111 설정창 스위치, 탭 순서, 모델 범위 목록, 연결된 컴퓨터 카드](docs/decisions/0111-settings-switch-tab-order-model-scope-peers.md)
- [0112 강조색은 강조할 곳에만, 보기 전용 모델 목록, 로고 비율](docs/decisions/0112-quiet-accent-read-only-model-list-logo-ratio.md)
- [0113 정수 픽셀 격자의 벡터 로고](docs/decisions/0113-vector-logo-on-pixel-grid.md)
- [0114 작은 창(PiP) 제거와 대화 제목 줄 순서](docs/decisions/0114-remove-pip-chat-head-order.md)
- [0115 선택 면을 옅게, 선택 표시는 1px 테두리](docs/decisions/0115-quieter-selected-surface.md)
- [0116 별은 카드 즐겨찾기 한 가지 뜻](docs/decisions/0116-one-star-meaning.md)
- [0117 글자에서 D 로 바뀌는 점 로고](docs/decisions/0117-dot-logo-intro-animation.md)
- [0118 휴대폰 연결과 기본 중계 서버](docs/decisions/0118-phone-connect-hosted-relay-default.md)
- [0119 Kubai 아이콘과 모바일 연결 용어](docs/decisions/0119-kubai-icons-and-mobile-terms.md)
- [0120 모바일 화면 주소](docs/decisions/0120-mobile-page-address.md)
- [0121 모바일 웹앱 화면 구조와 고정 높이 기본 설정창](docs/decisions/0121-mobile-webapp-ui-and-fixed-settings.md)
- [0122 기본 릴레이 주소를 seongq.workers.dev 로 바꾸고 옛 모바일 워커 정리](docs/decisions/0122-relay-subdomain-seongq-and-drop-legacy-worker.md)
- [0123 모바일 1줄 통합 헤더와 1행 입력창, 최신순 지연 대화 목록, 릴레이 자동 재연결](docs/decisions/0123-single-row-mobile-chrome-newest-lazy-chat-and-relay-reconnect.md)
- [0124 선택지 알약, 검색칸 안 목록 설정, 모바일 전체 화면 설정창, 글래스 제거](docs/decisions/0124-webapp-polish-option-pills-and-fullscreen-mobile-settings.md)
- [0125 버튼은 원형과 알약, 릴리스 전 화면 묶음 검사](docs/decisions/0125-round-buttons-and-release-asset-gate.md)
- [0126 입력칸과 선택 상자도 알약](docs/decisions/0126-round-inputs-and-selects.md)
- [0127 모바일 아래쪽 캡슐은 화면 위에 뜬다](docs/decisions/0127-floating-mobile-dock.md)
- [0128 검색 버튼으로 여는 세션 검색칸, 아이콘 버튼 한 크기, 노란 macOS 앱 아이콘](docs/decisions/0128-search-toggle-one-button-size-and-yellow-app-icon.md)
- [0129 1 세션, 2 작업, 3 대화 단계 이름, 모바일 헤더 경로와 경로 시트, 처음 안내 세 단계 장](docs/decisions/0129-step-names-path-sheet-and-steps-guide.md)
- [0130 단계 번호 배지, 화면 둘러보기, 칸 머리 상태, 선 없는 칩과 호버 대비](docs/decisions/0130-step-badges-screen-tour-and-quiet-chips.md)
- [0131 고른 카드는 면 색만, 작업 중 글자, 일반 탭 업데이트, 메뉴 막대 언어](docs/decisions/0131-picked-card-face-working-label-and-update-in-general.md)
- [0132 화면 아이콘은 Lucide, 앱 아이콘은 노란 바탕](docs/decisions/0132-lucide-icons-and-yellow-app-icons.md)
- [0133 모바일 경로 시트는 나무 모양, 고르면 늘 접고 움직임으로 순서](docs/decisions/0133-mobile-path-tree-and-side-fold-motion.md)
- [0134 컴퓨터 연결은 화면 전체 과정, 말은 연결로 통일](docs/decisions/0134-connect-screen-as-process.md)
- [0135 칸 이름 아이콘, 옅은 틴트 깊이, 한 줄 목록 머리, 모바일 헤더 계단](docs/decisions/0135-pane-icons-tinted-depth-one-row-filter-and-header-stairs.md)
- [0136 겹친 장, 세션 칸 바탕, 릴레이는 한 컴퓨터에 하나](docs/decisions/0136-stacked-sheets-side-face-and-single-relay-owner.md)
- [0137 모바일 헤더의 닫힌 겹침](docs/decisions/0137-mobile-header-resting-overlap.md)
- [0138 중간 너비의 왼쪽 열 겹침, 경로 칩 다음에 현재 세션 칩](docs/decisions/0138-mid-width-side-column-and-path-before-current-chip.md)
- [0139 다크 테마의 겹침 가장자리 선, 중간 너비 작업 장의 여백과 자동 높이](docs/decisions/0139-dark-stair-edge-and-mid-work-fit.md)
- [0140 761~1000px 의 접힌 좌우 배치, 앱 창의 모바일 화면, 화면 다듬기](docs/decisions/0140-band-layout-phone-size-app-and-polish.md)
- [0141 중간 너비 배치를 없애고 760px 이하는 모바일 화면](docs/decisions/0141-drop-mid-layout-mobile-under-761.md)
- [0142 컴퓨터 화면의 맨 위 띠와 로고를 없앤다](docs/decisions/0142-no-top-band-no-desktop-logo.md)
- [0143 배운 내용 다시보기를 색인 탭(단어, 내가 물은 주제, 폴더)과 카드, 앞 장 상세로](docs/decisions/0143-review-folder-tabs-topics-folders.md)
- [0144 색 테마 3종(그레이, 보라, 파랑)과 어두운 화면의 대비](docs/decisions/0144-three-palettes-and-dark-contrast.md)
- [0147 단계마다 이름 하나, 제자리에 있는 입력창, 세션 칸 아래 줄의 로고와 설정](docs/decisions/0147-one-title-per-level-fixed-composer-and-side-footer.md)
- [0148 좁은 창에서도 장을 밀어 쌓임을 지키고, 모바일 헤더는 모두 같게](docs/decisions/0148-push-sheets-in-band-and-same-mobile-header.md)
- [0149 프로젝트 목록 위로 올라오는 세션 장, 함께 좁아지는 세 칸, 바이브코딩 사전](docs/decisions/0149-project-list-and-rising-session-sheet.md)
- [0150 묻히지 않는 버튼 면, 호버 글자색 하나, 칸 머리 설명](docs/decisions/0150-visible-button-faces-one-hover-ink-and-pane-tips.md)
- [0151 목록은 고른 카드와 한 몸으로 움직인다](docs/decisions/0151-list-moves-with-picked-card.md)
- [0152 맥락을 찾아 답하고, 없는 말을 보태지 않고, 사전의 뜻을 지우지 않는다](docs/decisions/0152-context-first-explanations-and-steady-glossary.md)
- [0160 세션마다 대화 하나, 설명하는 모델에 도구 없음, 사용자의 모델 주소 따르기](docs/decisions/0160-one-talk-per-session-and-no-tools.md)
- [0153 omp 없이도 설명하고, 생성기를 미리 띄우기](docs/decisions/0153-explain-without-omp.md)
- [0154 "더 자세히"는 눌렀을 때만 쓴다](docs/decisions/0154-details-on-demand.md)
- [0155 처음 보는 에이전트도 명령 하나로 연결 (ACP)](docs/decisions/0155-connect-any-agent-over-acp.md), [연결 안내](adapters/acp/README.md)
- [0156 다른 AI 도구를 설정창 버튼으로 연결](docs/decisions/0156-connect-agents-from-settings.md)
- [0157 쓰는 AI 안에서 도슨트에게 묻기 (0158 로 대체, 배포 안 함)](docs/decisions/0157-ask-the-docent-over-mcp.md)
- [0158 작업 중인 에이전트 안에서 묻는 길은 두지 않는다](docs/decisions/0158-no-asking-inside-the-working-agent.md)
- [0159 AI 가 읽는 창구 하나, 사람이 누르는 창구 하나](docs/decisions/0159-one-door-for-agents-one-for-people.md)
- [0161 원본 기록 보관과 토큰 사용량 표시](docs/decisions/0161-keep-originals-and-show-token-use.md)
- [0162 비밀값 가림과 알림 카드](docs/decisions/0162-mask-secrets-and-alert-cards.md)
- [0163 설정의 AI 에이전트 탭, ⓘ 설명, 상표 로고](docs/decisions/0163-settings-agents-tab-info-buttons-and-logos.md)
- [0164 세션 목록도 색 점 대신 상표 로고](docs/decisions/0164-agent-logos-in-session-list.md)
- [0146 기본 색 테마 Docent-Purple, Tokyo Night 와 Gruvbox, 배치를 다시 하지 않는 접기, 화면째 내려오는 모바일 헤더](docs/decisions/0146-docent-purple-default-and-transform-only-fold.md)
- [0145 겹친 드로어, 넓은 겹침 간격, 화면 움직임 끄기, 세션 칸 아래 버튼](docs/decisions/0145-stacked-drawers-wider-steps-and-motion-switch.md)

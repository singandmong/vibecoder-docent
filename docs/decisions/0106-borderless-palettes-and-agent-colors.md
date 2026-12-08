# 0106: 테두리 없는 칩과 카드, 색 테마 템플릿 4종, 구동환경 고유 색

Date: 2026-12-08
Status: Accepted, 구현됨(2026-12-08, branch rust)

## 문제

웹 화면의 칩과 카드는 1px 테두리와 노란 한 가지 강조색에 기대고 있었다. 경로 칩과 목록 칩은 구동환경, 프로젝트, 컴퓨터마다 서로 다른 색(파랑, 보라, 청록)을 입혀 한 화면에 색이 너무 많았고, 정작 구동환경(Claude, OMP, Antigravity)은 아이콘 모양과 색으로 갈리지 않았다. 색 토큰은 라이트와 다크가 `index.html` 안 세 블록(`:root`, `html[data-theme="dark"]`, `@media (prefers-color-scheme: dark)`)에 중복돼 있고 우선순위가 같아, 새 색 묶음을 더하기 어려웠다.

사용자 요청 원문(2026-12-08):

1. 시안 7으로 하고, 각 서비스나 프로젝트 등에 고유 컬러(클로드는 클로드 로고 및 컬러, OMP는 omp 로고 및 컬러. antigravity는 그 로고 컬러) 사용해서 시각 구분할 것.
2. 컬러 테마를 템플릿으로 만들어 여러 조합을 쓰자. 지금 나와 있는 컬러 조합 + 보라계열 테마, 블루 계열 테마. 그레이스케일 같은 스타일 추가. 테마 템플릿은 다양한 색을 넣는게 아니라 같은 계열 혹은 톤 배리에이션 따라갈 것. 기존 IDE, ADE, CLI 툴 테마 차용해서 써.

시안 7은 노랑에서 주황까지 네 색의 채운 칩, 테두리 없는 면 구분, 낮은 면의 경로 칩과 목록 칩이다(시안 자료는 저장소 밖 `/tmp/borderless`).

## 결정

사용자가 확정한 것:

1. **시안 7을 원본 CSS 에 직접 옮긴다.** 덧씌우는 시안 파일은 없다. 칩과 카드의 선은 `border-width` 를 지우지 않고 `border-color:transparent` 로 둬 상자 크기가 변하지 않는다. 포커스 링, 입력칸, 선택창, 구분 가로선(`--line`)은 그대로다.
   - 채운 칩은 작업 카드 종류(계획, 작업 결과, 질문 `.cat`), 현재 세션 칩, 오류뿐이다. 경로 칩, 목록 칩, 세션 정보 버튼, 세션 코드는 낮은 면(`--veil`) + 잉크색 글자이고, 구동환경 아이콘만 정체성 색이다. 프로젝트와 기기 아이콘은 중립색이다.
   - `.rc`(최근 작업 한 줄)의 왼쪽 세로선은 없고 옅은 중립 면이다. 현재 세션 카드는 가로선 없이 머리줄과 경로줄만 한 단계 짙은 면이다.
   - 상태 뱃지는 색만으로 갈리지 않도록 아이콘 글자를 앞에 붙인다(끝남, 진행 중, 막힘).
2. **구동환경마다 고유 로고 모양과 색을 쓴다.** 적용 위치는 경로 칩, 목록 칩, 세션 카드의 `.sess-icon`, 구동환경 고르기의 `.choice-name` 아이콘이다. 프로젝트에는 고유 색을 자동 배정하지 않는다.
3. **색 테마 템플릿 4종**(`amber` 기본, `violet`, `blue`, `mono`)을 `html[data-palette]` 로 둔다. 한 테마 안은 한 색 계열의 명도와 채도 변화만 쓴다. 오류색, 연결 상태 점, 구동환경 아이콘만 계열 밖 의미색이다.

검토(Fable, Carbon)를 받아 더한 것:

4. **로고는 공식 마크를 모두 쓰지 않는다.** Claude, Codex, Antigravity, Gemini 는 지금의 자체 단순 아이콘(`AGENT_ICONS`)을 유지하고 브랜드 색만 입힌다. OMP 는 omp.sh 사이트 마크, pi 는 공식 마크를 쓴다. 이유는 아래 "로고와 상표"다. 사용자가 "클로드는 클로드 로고"라고 한 요청에서 한 걸음 물러난 결정이고, 로고 결정은 사용자가 확인했다.
5. **토큰 구조를 한 번에 정리했다.** 팔레트마다 한 블록에 `light-dark(라이트, 다크)` 한 쌍으로 쓰고, 테마 블록(`data-theme`, `prefers-color-scheme`)은 `color-scheme` 만 정한다. 다크 중복 블록(예전 16행, 18행)과 우선순위 문제가 없어졌다. 기존 이름(`--bg`, `--panel`, `--ink`, `--accent`, `--cat-*` 등)을 그대로 쓰고 다음을 더했다.
   - `--tint`: 면에 섞는 옅은 색. `--accent` 가 어두운 팔레트(violet, blue, mono 라이트)에서 34%를 섞으면 본문 대비가 AA 밑으로 떨어지므로 분리했다. `--cur-face`, `--cur-band`, `--sel-face`, 글래스 번짐이 `--tint` 를 쓴다.
   - `--on-accent`: 팔레트별 강조색 위 글자색. 하드코딩 전경색 세 곳(`.term-find` 의 `#111`, 체크박스 SVG 선 색, 스위치 손잡이 `#fff`)을 이 토큰으로 바꿨다(체크 표시는 `mask` + `--on-accent` 배경).
   - `--ink-soft`, `--mute`: 팔레트마다 AA 유도값. 원전 테마의 흐린 글자(Dracula comment 3.03, Tokyo Night comment 2.76 등)는 AA 미달이라 빌리지 않았다.
   - `--cat-plan`, `--cat-result`, `--cat-question`, `--cat-current`(+ `--cp-ink` 등 글자색, 선택 카드 위 계획 칩 `--cat-plan-on`).
   - `--errfill`, `--errink`, `--blk`, `--ok`, `--bad`: 팔레트와 무관한 의미색. 오류색은 모든 팔레트에서 색상각 0~5도 빨강이다(시안 7의 붉은 주황은 Claude 주황과 색상각이 같아 옮겼다).
   - 글래스 재질의 바탕 번짐은 `--platform`, `--project` 대신 `--tint`, `--cat-result`, `--cat-question` 으로 바꿨다.
6. **칩 4종은 같은 계열 명도 사다리다.** violet, blue, mono 는 밝은 칩 2개(어두운 글자)와 짙은 칩 2개(흰 글자)로 나누고, 질문이 가장 눈에 띄게(다크는 가장 밝은 단, 라이트는 가장 짙은 단) 둔다. amber 는 시안 7의 노랑(`#ffd600`), 앰버(`#ffb000`), 주황(`#ff8a00`), 황토(`#cc9a06`)다.
7. **오류는 ⚠ 가 붙은 채움 칩**(`--errfill` + `--errink`)이다. 질문 칩과 색만으로 갈리지 않을 수 있어(예: violet 라이트의 질문과 오류) 기준을 "다른 채운 칩과 명도비 2.0 이상 또는 색상각 60도 이상, 그리고 경고 기호"로 한다. 칩 글자는 i18n 키 `web.error_badge`(ko 오류, en Error, zh-CN 错误)이고 `applyTheme` 이 CSS 변수 `--err-label` 로 넣는다(PiP 문서 포함). 한글 하드코딩은 없다.
8. **색 테마 고르기.** 설정 > 일반 > 화면에 '색 테마' `<select>`(`#palette`)와 그 옆 `aria-hidden` 견본 점 4개(고른 팔레트의 칩 4색)를 뒀다. 값은 이 브라우저의 `localStorage`(`docent.palette`)에 둔다. 테마, 재질과 같은 방식이라 macOS 앱과 다른 컴퓨터에 연결한 화면은 저장소가 따로다(그래서 화면 글은 "이 기기"가 아니라 "이 브라우저").
   - `applyTheme`, `applyLook` 이 PiP 문서(`pipWindow.document`)에도 `data-palette`, `data-material`, `data-density`, 사이드바 글자를 맞춘다. PiP 를 열 때도 둘 다 부른다. `.pip-cards` 는 `--work-bed` 바탕이라 무테 흰 카드가 묻히지 않는다.
   - `<head>` 인라인 스크립트가 저장된 팔레트, 테마, 재질을 스타일보다 먼저 속성으로 둬 첫 화면 깜박임이 없다. CSP 는 없다.
   - `storage` 이벤트로 다른 탭이 바꾼 테마, 색 테마, 재질, 밀도, 사이드바 글자가 새로 고침 없이 따라온다.
9. **고대비(`forced-colors`).** 선택 상태는 `Highlight` 선, 선 없던 칩은 투명 선이 시스템 선으로 돌아오고, OMP 와 pi 마크는 `currentColor` 단색판이다(호버할 때 경로 칩도 같다). 견본 점은 `CanvasText` 윤곽이다.

## 로고와 상표

| 구동환경 | 표식 | 색 | 근거 |
|---|---|---|---|
| Claude Code | 자체 단순 아이콘(8선 눈표) | `#D97757` 계열. 라이트 `#b24724`, 다크 `#f09375` | 색 출처: anthropics/skills brand-guidelines(Orange `#d97757`). [Claude Code 약관](https://code.claude.com/docs/en/legal-and-compliance) 은 평문 언급 외 로고 사용에 서면 허가를 요구한다 |
| Codex | 자체 단순 아이콘 | 테마 잉크색(`--ink`) | [openai.com/brand](https://openai.com/brand/) 는 Blossom 의 채색과 변형을 금지한다. 잉크색 단색은 흑백 규격과 같다 |
| Antigravity | 자체 단순 아이콘 | 파랑 단색. 라이트 `#185abc`, 다크 `#6daeff` | [공식 press 자산](https://antigravity.google/press/) 은 다색 마크이고 단일 브랜드 색이 없다. 파랑(`#3186FF`)을 보정한 단색을 썼다 |
| Gemini | 자체 단순 아이콘(네 꼭짓점 별) | 인디고 블루. 라이트 `#3b4cca`, 다크 `#93a8ff` | 공식 색 값을 확인하지 못했다. Antigravity 파랑과 겹치지 않게 인디고 쪽으로 정했다(확인한 근거가 아니라 선택) |
| OMP | omp.sh 사이트 마크(π 도형, 타일 제외) 인라인 SVG | 그라디언트 `#f84fcc`, `#9362f4`, `#00dbe4`(다크는 밝게, 라이트는 `#c0189a`, `#6a3fd8`, `#0a7c86` 로 보정) | https://omp.sh/favicon.svg, 저장소 can1357/oh-my-pi MIT |
| pi | 공식 3색 블록 마크 인라인 SVG | `#F09082`, `#4D9ABF`, `#F1BE58`(다크는 파랑만 `#6ec0e6` 로 밝힘, 라이트는 `#c2402c`, `#1f6f8b`, `#8f6200` 로 보정) | https://pi.dev/logo.svg, 저장소 badlogic/pi-mono MIT |

- Anthropic 과 OpenAI 는 허가 없는 로고 사용과 색 변형을 금지한다. 공식 마크는 색을 바꿀 수 없어 라이트 면에서 3:1 에 못 미치고(Claude `#d97757` 은 라이트 칩 면에서 2.20~2.55), 공개 저장소에 무허가 로고를 싣는 부담도 진다. 그래서 자체 단순 아이콘에 색만 입힌다. 이 표식과 색은 구동환경을 식별하려는 목적이며 해당 회사의 제휴나 보증을 뜻하지 않는다.
- 브랜드 색은 16px 아이콘에만 쓰고 채움, 글자, 면에는 쓰지 않는다. 모든 팔레트의 칩 면, 목록 줄(호버, 선택), 현재 세션 띠 위에서 3:1 이상이 되도록 라이트는 어둡게, 다크는 밝게 보정한다(`check:palette` 가 잰다).
- OMP 와 pi 의 MIT 고지는 `THIRD_PARTY_NOTICES.md` 에 있다. 마크는 별도 파일이 아니라 `app/index.html` 에 인라인 SVG 로 넣었다(자산 허용목록과 서비스 워커 캐시를 건드리지 않고, 실행 중 CDN 도 없다. ADR 0015). OMP 그라디언트는 마크마다 `id` 를 새로 만들어 같은 문서의 여러 마크가 서로를 가리키지 않는다.
- 모르는 구동환경은 기본 아이콘(`AGENT_FALLBACK`)과 중립색이다.

## 색 테마

기존 IDE, ADE, CLI 테마에서는 바탕과 대표 강조색 하나만 빌리고, 칩 4종과 흐린 글자는 직접 유도했다(원전 강조색을 그대로 칩에 옮기면 인접 칩 명도비가 시안 7(1.08~1.30)과 같거나 나빠진다). 라이선스는 Catppuccin, Tokyo Night 모두 MIT 로 확인했다. 값을 그대로 복사한 것이 아니라 영감을 받아 조정한 값이다.

| 팔레트 | 원전 | 라이트 강조 | 다크 강조 | 칩 사다리(다크, 밝은 순) | 칩 사다리(라이트, 밝은 순) |
|---|---|---|---|---|---|
| amber | 시안 7 | `#ffd000` | `#ffd600` | plan `#ffd600`, result `#ffb000`, question `#ff8a00`, current `#cc9a06` | 같음 |
| violet | Catppuccin Mocha, Latte | `#8839ef` | `#cba6f7` | question `#e2d1ff`, current `#cba6f7`, result `#7f55dc`, plan `#5a3fa5` | plan `#ddd0ff`, current `#b9a2f2`, result `#7c3aed`, question `#4c1d95` |
| blue | Tokyo Night, Tokyo Night Day | `#2a5bc0` | `#7aa2f7` | question `#c0caf5`, current `#7aa2f7`, result `#3d59a1`, plan `#2f3f85` | plan `#cddbfa`, current `#9db8f2`, result `#2a5bc0`, question `#1e3a8a` |
| mono | zenwritten 계열 회색조(값은 직접 유도) | `#262626` | `#e4e4e4` | question `#f2f2f2`, current `#b4b4b4`, result `#6b6b6b`, plan `#404040` | plan `#dadada`, current `#b0b0b0`, result `#525252`, question `#1a1a1a` |

mono 는 구동환경 아이콘, 오류, 연결 상태 점만 유채색이다(의도). 처음 후보였던 "Zed One mono" 는 공식 테마를 찾지 못했고 Vercel Geist 회색 값은 출처마다 달라 쓰지 않았다.

## 대체하는 결정

- [0104](0104-session-about-header.md) 5항의 "1px 테두리에 `--accent` 를 옅게 섞은 색, 안쪽을 얇은 가로선으로 네 행으로 나눈다" 는 테두리와 가로선 없이 옅은 강조색 면(머리줄과 경로줄만 한 단계 짙음)으로 바뀐다. 4행 구성과 칩 높이 규칙은 그대로다.
- [0105](0105-current-session-card-in-sidebar.md) 2항의 "행 사이 가로선과 옅은 노란 테두리는 그대로다" 도 같은 이유로 바뀐다. 행 순서(현재 세션 칩 줄, 이름, 설명, 경로 칩)와 나머지는 그대로다.
- `docs/design-check.md` 의 테두리 칩 서술(세션 코드 표식 등)과 용어 뜻 찾기 "노란 바탕" 고정 판정을 바꿨다. 검사는 이제 강조색(`--accent`)과 `--on-accent` 로 판정하고 amber(기본 색 테마)에서 노란 바탕이다.

## 범위 밖

- TUI(`crates/docent-tui/src/theme.rs`)는 고정 팔레트(강조 `#00b4ff`)라 바뀌지 않는다.
- `favicon.svg`, `offline.html`(`#ffd000`), `manifest.webmanifest`, `<meta name="theme-color">` 는 팔레트를 따르지 않는다.
- 프로젝트 고유 색은 자동 배정하지 않는다(한 계열 제약과 AA 를 깨고, 구동환경과 오류색과 부딪힌다). 구분이 더 필요하면 색 대신 머리글자 표식을 검토한다.

## 브라우저 지원과 알려진 선택

- 색 토큰은 `light-dark()`(Chrome 123, Firefox 120, Safari 17.5 이상)를 쓴다. 그보다 오래된 브라우저에는 `@supports not` 안의 amber 16진 토큰이 최소 기본 화면을 낸다: 라이트가 기본이고 `data-theme="dark"` 를 고른 때만 다크, 다른 색 테마는 amber 로 보인다. `color-mix()`(Safari 16.2 이상) 면은 지원 밖에서 빠진다.
- 과거 카드 감쇠(`.ev.past` 의 흐린 바탕)는 시안 7 검수에서 의도적으로 뺐다. 과거 카드도 새 카드와 같은 면이고, JS 는 `past` 클래스를 더 붙이지 않는다(`ev.past` 상태 자체는 동작 구분에 계속 쓴다).
- 작은 창(PiP)에는 `data-material` 을 넣지 않는다. 글래스는 세션 사이드바와 본문 바탕에만 쓰이고, headless 에서 PiP 를 열 수 없어 렌더를 확인하지 못했다. 팔레트, 테마, 밀도는 PiP 에도 맞춘다.

## 검증

- `npm run check:palette`(`scripts/check-palette-contrast.mjs`): 팔레트 4종 x 라이트와 다크 8조합에서 글자 4.5, 구동환경 아이콘 3, 오류색 색상각, 오류 칩 구분을 계산한다. 새 팔레트나 색을 더할 때도 돌린다.
- `check:design`(ko, en, zh-CN)은 amber 기준이다. 8조합 화면은 1440x900 스크린샷으로 확인했다.
- 확인하지 못한 것: 글래스 재질 위 반투명 면의 실제 대비(계산은 불투명 면 기준), Safari 와 Firefox 의 `mask` 체크 표시와 `light-dark()` 렌더, forced-colors 의 실제 화면, 이 컴퓨터에 세션이 없는 Gemini 와 pi 의 실제 세션 카드(아이콘은 같은 CSS 로 그려 따로 확인).

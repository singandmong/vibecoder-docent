# 0106: 테두리 없는 칩과 카드, 색 테마 템플릿 8종, 구동환경 고유 색

Date: 2026-12-08
Status: Accepted, 구현됨(2026-12-08, branch rust). 일부 대체됨: sunset 정의, 구동환경 아이콘(자체 아이콘 대신 색 점), 현재 세션 카드 띠는 ADR 0107 이 바꿨다. 색 테마 8종은 ADR 0144 의 3종(gray, violet, blue)이 대신한다.

## 문제

웹 화면의 칩과 카드는 1px 테두리와 노란 한 가지 강조색에 기대고 있었다. 경로 칩과 목록 칩은 구동환경, 프로젝트, 컴퓨터마다 서로 다른 색(파랑, 보라, 청록)을 입혀 한 화면에 색이 너무 많았고, 정작 구동환경(Claude, OMP, Antigravity)은 아이콘 모양과 색으로 갈리지 않았다. 색 토큰은 라이트와 다크가 `index.html` 안 세 블록(`:root`, `html[data-theme="dark"]`, `@media (prefers-color-scheme: dark)`)에 중복돼 있고 우선순위가 같아, 새 색 묶음을 더하기 어려웠다.

사용자 요청 원문(2026-12-08):

1. 시안 7으로 하고, 각 서비스나 프로젝트 등에 고유 컬러(클로드는 클로드 로고 및 컬러, OMP는 omp 로고 및 컬러. antigravity는 그 로고 컬러) 사용해서 시각 구분할 것.
2. 컬러 테마를 템플릿으로 만들어 여러 조합을 쓰자. 지금 나와 있는 컬러 조합 + 보라계열 테마, 블루 계열 테마. 그레이스케일 같은 스타일 추가. 테마 템플릿은 다양한 색을 넣는게 아니라 같은 계열 혹은 톤 배리에이션 따라갈 것. 기존 IDE, ADE, CLI 툴 테마 차용해서 써.

시안 7은 노랑에서 주황까지 네 색의 채운 칩, 테두리 없는 면 구분, 낮은 면의 경로 칩과 목록 칩이다(시안 자료는 저장소 밖 `/tmp/borderless`).

1차 시안(4종: amber, violet, blue, mono)을 본 사용자의 추가 요청(2026-12-08):

1. 칩들 배경색 컬러를 더 옅게해야겠다. 텍스트가 잘 안보이네. 그리고 노란계열은 대비감이 약해서 전반적으로 밝은 노란색, 코랄, 오렌지 계열로 가고 명도를 좀 낮춰야 할듯.
2. 그라데이션을 좀 적용하는 버전을 넣고, 블루랑 그레이는 빼자.
3. 보색대비가 있는 버전 2개 정도 추가해서 5개 테마로 넣자. 유명한 테마 카푸친, 네온계열, 도쿄계열도 추가 가능하면 해서 8개까지 가능

2차 시안은 Fable, Carbon 검수를 거쳐 사용자가 "이대로 적용"으로 승인했다. 이 문서는 2차 결정(8테마, 옅은 칩, 오류 루비)을 적고, 1차의 4종과 채운 칩 서술은 아래에서 대체했다.

## 결정

사용자가 확정한 것:

1. **시안 7을 원본 CSS 에 직접 옮긴다.** 덧씌우는 시안 파일은 없다. 칩과 카드의 선은 `border-width` 를 지우지 않고 `border-color:transparent` 로 둬 상자 크기가 변하지 않는다. 포커스 링, 입력칸, 선택창, 구분 가로선(`--line`)은 그대로다.
   - 채운 면 칩은 작업 카드 종류(계획, 작업 결과, 질문 `.cat`), 현재 세션 칩, 상태 뱃지, 선택지 번호, 오류뿐이다. 모두 옅은 틴트 면(다크는 어두운 틴트)에 깊은 글자와 아이콘이다(2차 결정, 아래 6항). 경로 칩, 목록 칩, 세션 정보 버튼, 세션 코드는 낮은 면(`--veil`) + 잉크색 글자이고, 구동환경 아이콘만 정체성 색이다. 프로젝트와 기기 아이콘은 중립색이다.
   - `.rc`(최근 작업 한 줄)의 왼쪽 세로선은 없고 옅은 중립 면이다. 현재 세션 카드는 가로선 없이 머리줄과 경로줄만 한 단계 짙은 면이다.
   - 상태 뱃지는 색만으로 갈리지 않도록 아이콘 글자를 앞에 붙인다(끝남, 진행 중, 막힘).
2. **구동환경마다 고유 로고 모양과 색을 쓴다.** 적용 위치는 경로 칩, 목록 칩, 세션 카드의 `.sess-icon`, 구동환경 고르기의 `.choice-name` 아이콘이다. 프로젝트에는 고유 색을 자동 배정하지 않는다.
3. **색 테마 템플릿 8종**(`warm` 기본, `sunset`, `duo-violet`, `duo-teal`, `catppuccin`, `neon`, `tokyo`, `rose-pine`)을 `html[data-palette]` 로 둔다. 1차의 4종(`amber`, `violet`, `blue`, `mono`)은 없앴다(블루와 회색조는 사용자 요청으로 뺐다). 오류색, 연결 상태 점, 구동환경 아이콘은 테마 밖 의미색이다.

검토(Fable, Carbon)를 받아 더한 것:

4. **로고는 공식 마크를 모두 쓰지 않는다.** Claude, Codex, Antigravity, Gemini 는 지금의 자체 단순 아이콘(`AGENT_ICONS`)을 유지하고 브랜드 색만 입힌다. OMP 는 omp.sh 사이트 마크, pi 는 공식 마크를 쓴다. 이유는 아래 "로고와 상표"다. 사용자가 "클로드는 클로드 로고"라고 한 요청에서 한 걸음 물러난 결정이고, 로고 결정은 사용자가 확인했다.
5. **토큰 구조를 한 번에 정리했다.** 팔레트마다 한 블록에 `light-dark(라이트, 다크)` 한 쌍으로 쓰고, 테마 블록(`data-theme`, `prefers-color-scheme`)은 `color-scheme` 만 정한다. 다크 중복 블록(예전 16행, 18행)과 우선순위 문제가 없어졌다. 기존 이름(`--bg`, `--panel`, `--ink`, `--accent`, `--cat-*` 등)을 그대로 쓰고 다음을 더했다.
   - `--tint`: 면에 섞는 옅은 색. `--accent` 가 어두운 팔레트(catppuccin, tokyo 라이트)에서 34%를 섞으면 본문 대비가 AA 밑으로 떨어지므로 분리했다. `--cur-face`, `--cur-band`, `--sel-face`, 글래스 번짐이 `--tint` 를 쓴다. duo-violet 은 `--tint` 로 큰 면을 보라로 만든다.
   - `--on-accent`: 팔레트별 강조색 위 글자색. 하드코딩 전경색 세 곳(`.term-find` 의 `#111`, 체크박스 SVG 선 색, 스위치 손잡이 `#fff`)을 이 토큰으로 바꿨다(체크 표시는 `mask` + `--on-accent` 배경).
   - `--ink-soft`, `--mute`: 팔레트마다 AA 유도값. 원전 테마의 흐린 글자(Dracula comment 3.03, Tokyo Night comment 2.76 등)는 AA 미달이라 빌리지 않았다.
   - `--cat-plan`, `--cat-result`, `--cat-question`, `--cat-current`(+ `--cp-ink` 등 글자색). 면은 옅은 틴트, 글자는 깊은 색이다.
   - `--errfill`, `--errink`, `--blk`, `--ok`, `--bad`: 팔레트와 무관한 의미색. 오류색은 모든 팔레트에서 색상각 350~8도 빨강이다(시안 7의 붉은 주황은 Claude 주황과 색상각이 같아 옮겼다).
   - `--accent-fill`: 강조 버튼 면(기본은 `--accent` 와 같고 sunset 만 그라데이션). `light-dark()` 는 색만 받으므로 그라데이션은 안의 색마다 `light-dark()` 를 쓴다.
   - `--glass-a/b/c`: 글래스 재질의 바탕 번짐용 단색 토큰(그라데이션 토큰이 `color-mix()` 를 깨지 않게 분리). 번짐이 `--platform`, `--project` 에서 `--glass-*` 로 바뀌었다.
6. **칩 4종은 옅은 틴트 면과 깊은 글자 쌍이다**(2차 결정). 면은 라이트에서 옅은 색, 다크에서 어두운 틴트이고 글자와 아이콘은 라이트에서 깊은 색, 다크에서 밝은 색이다. `check:palette` 가 칩 글자 대비 7 이상을 막는다. 현재 세션 칩은 띠보다 밝아 구멍처럼 보이지 않게 하고, 칩 면은 둘러싼 면과 색 차이(deltaE) 5.5 이상이다. 1차의 "밝은 2 + 짙은 2, 흰 글자" 사다리와 선택 카드 위 계획 칩 보정(`--cat-plan-on`)은 없앴다.
7. **오류는 ⚠ 가 붙은 선명한 크림슨/루비 칩**(`--errfill` + `--errink`: 라이트 `#ff9aa2` 면에 `#560508` 글자, 다크 `#8a1c24` 면에 `#ffe0e3` 글자)이다. 질문, 결과 칩과 면 색 차이 12 이상을 `check:palette` 가 막고(겹치던 warm 질문 칩은 살구 `#ffc08f`, duo-teal 결과 칩은 황금 모래색으로 옮겼다), 경고 기호가 함께 붙는다. 칩 글자는 i18n 키 `web.error_badge`(ko 오류, en Error, zh-CN 错误)이고 `applyTheme` 이 CSS 변수 `--err-label` 로 넣는다(PiP 문서 포함). 한글 하드코딩은 없다.
8. **색 테마 고르기.** 설정 > 일반 > 화면에 '색 테마' `<select>`(`#palette`, 8개)와 그 옆 `aria-hidden` 견본 점 4개(고른 팔레트의 칩 글자색 4가지, 면이 옅어 점으로는 안 보이므로)를 뒀다. 값은 이 브라우저의 `localStorage`(`docent.palette`)에 둔다. 옛 값은 읽을 때 옮기고 다시 저장한다(`amber`, `mono` 는 `warm`, `violet` 은 `catppuccin`, `blue` 는 `tokyo`). 테마, 재질과 같은 방식이라 macOS 앱과 다른 컴퓨터에 연결한 화면은 저장소가 따로다(그래서 화면 글은 "이 기기"가 아니라 "이 브라우저").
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

색 테마 8종. 원전 4곳은 바탕, 대표색, 보조색만 빌리고 칩과 흐린 글자는 접근성 대비에 맞게 직접 유도했다(값을 그대로 복사하지 않았다). 네 곳 모두 MIT 라이선스이고 고지는 `THIRD_PARTY_NOTICES.md` 에 있다.

| 테마 | 성격 | 라이트 강조 | 다크 강조 | 칩 면(라이트 / 다크): 계획, 작업 결과, 질문, 현재 세션 |
|---|---|---|---|---|
| warm (기본) | 밝은 노랑, 코랄, 오렌지. 직접 만든 값 | `#ffc21a` | `#ffc933` | `#fff0a3`, `#ffdcaa`, `#ffc08f`, `#ffe9bd` / `#4a3f0e`, `#4f3510`, `#5a2e12`, `#5a4620` |
| sunset | warm 칩 그대로, 큰 면(현재 세션 카드와 띠, 선택 카드와 선택한 세션 줄, 강조 버튼)만 노랑, 오렌지, 코랄 그라데이션 | `#ffb03a` | `#ffba4d` | warm 과 같음 |
| duo-violet (보색 A) | warm 에 보라 보색: `--tint` 로 큰 면 한 축(현재 세션 카드와 띠, 선택, 호버 줄)과 질문 칩 | `#ffc21a` | `#ffc933` | 질문만 `#e3d4ff` / `#3f3068`, 나머지는 warm |
| duo-teal (보색 B) | 코랄 주색에 청록(질문 칩, 끝남). 작업 중 표시는 금색 | `#ff8f78` | `#ff9d88` | `#ffdcc8`, `#ffe3a8`, `#bfece6`, `#ffe3d6` / `#50301f`, `#54401a`, `#164a47`, `#64423a` |
| catppuccin | Catppuccin Latte(라이트), Mocha(다크) | `#8839ef` | `#cba6f7` | `#d3daff`, `#ead3fb`, `#fbd5ee`, `#d3e4fd` / `#34385f`, `#45316b`, `#5e2c4d`, `#3a4d7c` |
| neon | Synthwave '84 계열. 다크는 네온 핑크와 시안을 짙은 남보라 위에, 라이트는 큰 바탕을 쿨화이트에 두고 칩과 강조만 네온. 글로우는 쓰지 않음 | `#c71f9a` | `#ff7edb` | `#c9f4f2`, `#ffd1f0`, `#ffd6c8`, `#f5edff` / `#0e4a4d`, `#5a1b4a`, `#5e2a1d`, `#593a88` |
| tokyo | enkia 의 Tokyo Night(다크)와 Tokyo Night Light(라이트) 계열 | `#2563c9` | `#7aa2f7` | `#c5d8fb`, `#cdeef7`, `#e6d8fb`, `#e6eeff` / `#2a3a66`, `#1f4455`, `#43306b`, `#3c4a78` |
| rose-pine | Rosé Pine Dawn(라이트), 본판(다크) | `#a8566e` | `#ebbcba` | `#fbe6c4`, `#d3e9ec`, `#f6d5d3`, `#f3eef9` / `#40321a`, `#1f4452`, `#4f2236`, `#4c4170` |

- sunset, duo-violet 은 warm 에서 바뀌는 토큰만 덮는다(warm 은 `:root` 기본값). duo-teal 과 원전 4종은 바탕과 글자까지 다시 정의한다.
- 작업 중 점(`--activity`)은 구동환경 아이콘 색과 겹치지 않는 보조색이다(tokyo 주황, neon 노랑, catppuccin 피치, duo-teal 금색, rose-pine 금색, 나머지는 warm 의 호박색).
- 원전: Catppuccin(catppuccin/catppuccin), Rosé Pine(rose-pine/rose-pine-theme), Synthwave '84(robb0wen/synthwave-vscode), Tokyo Night(enkia/tokyo-night-vscode-theme)는 모두 MIT. tokyo 는 enkia 의 테마만 차용했고 folke/tokyonight.nvim(Apache-2.0)은 쓰지 않았다. 처음 후보였던 Dracula 는 라이트판이 없고, "Zed One mono" 는 공식 테마를 찾지 못해 쓰지 않았다.

## 대체하는 결정

- [0104](0104-session-about-header.md) 5항의 "1px 테두리에 `--accent` 를 옅게 섞은 색, 안쪽을 얇은 가로선으로 네 행으로 나눈다" 는 테두리와 가로선 없이 옅은 강조색 면(머리줄과 경로줄만 한 단계 짙음)으로 바뀐다. 4행 구성과 칩 높이 규칙은 그대로다.
- [0105](0105-current-session-card-in-sidebar.md) 2항의 "행 사이 가로선과 옅은 노란 테두리는 그대로다" 도 같은 이유로 바뀐다. 행 순서(현재 세션 칩 줄, 이름, 설명, 경로 칩)와 나머지는 그대로다.
- `docs/design-check.md` 의 테두리 칩 서술(세션 코드 표식 등)과 용어 뜻 찾기 "노란 바탕" 고정 판정을 바꿨다. 검사는 이제 강조색(`--accent`)과 `--on-accent` 로 판정하고 warm(기본 색 테마)에서 노란 바탕이다.
- 이 문서의 1차 서술(채운 칩, 4종 팔레트 amber, violet, blue, mono)은 위 2차 결정으로 대체됐다.

## 범위 밖

- TUI(`crates/docent-tui/src/theme.rs`)는 고정 팔레트(강조 `#00b4ff`)라 바뀌지 않는다.
- `favicon.svg`, `offline.html`(`#ffd000`), `manifest.webmanifest`, `<meta name="theme-color">` 는 팔레트를 따르지 않는다.
- 프로젝트 고유 색은 자동 배정하지 않는다(한 계열 제약과 AA 를 깨고, 구동환경과 오류색과 부딪힌다). 구분이 더 필요하면 색 대신 머리글자 표식을 검토한다.

## 브라우저 지원과 알려진 선택

- 색 토큰은 `light-dark()`(Chrome 123, Firefox 120, Safari 17.5 이상)를 쓴다. 그보다 오래된 브라우저에는 `@supports not` 안의 warm 16진 토큰이 최소 기본 화면을 낸다: 라이트가 기본이고 `data-theme="dark"` 를 고른 때만 다크, 다른 색 테마는 warm 으로 보인다. `color-mix()`(Safari 16.2 이상) 면은 지원 밖에서 빠진다.
- 과거 카드 감쇠(`.ev.past` 의 흐린 바탕)는 시안 7 검수에서 의도적으로 뺐다. 과거 카드도 새 카드와 같은 면이고, JS 는 `past` 클래스를 더 붙이지 않는다(`ev.past` 상태 자체는 동작 구분에 계속 쓴다).
- 작은 창(PiP)에는 `data-material` 을 넣지 않는다. 글래스는 세션 사이드바와 본문 바탕에만 쓰이고, headless 에서 PiP 를 열 수 없어 렌더를 확인하지 못했다. 팔레트, 테마, 밀도는 PiP 에도 맞춘다.

## 검증

- `npm run check:palette`(`scripts/check-palette-contrast.mjs`): 8테마 x 라이트와 다크 16조합에서 글자 4.5, 칩 글자와 오류 칩 글자 7, 구동환경 아이콘 3, 오류색 색상각(350~8도), 칩 면과 둘러싼 면의 색 차이(deltaE 5.5), 오류 칩과 칩 4종의 면 색 차이(12), 현재 세션 칩이 띠보다 밝은지를 계산한다. 그라데이션 면은 양 끝, 색 정지점, 정지점 사이 중간색을 표본으로 모두 잰다. 새 테마나 색을 더할 때도 돌린다.
- `check:design`(ko, en, zh-CN)은 warm 기준이다. 8테마 라이트와 다크 16장은 1440x900 스크린샷으로 확인했고, sunset 글래스도 한 장 확인했다.
- 확인하지 못한 것: 다크 글래스의 sunset 렌더, 글래스 재질 위 반투명 면의 실제 대비(계산은 불투명 면 기준), 그라데이션의 실기기 렌더, Safari 와 Firefox 의 `mask` 체크 표시와 `light-dark()` 렌더, forced-colors 의 실제 화면, 이 컴퓨터에 세션이 없는 Gemini 와 pi 의 실제 세션 카드(아이콘은 같은 CSS 로 그려 따로 확인).

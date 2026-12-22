# 0146: 기본 색 테마 Docent-Purple, Tokyo Night 와 Gruvbox, 배치를 다시 하지 않는 접기, 화면째 내려오는 모바일 헤더

Date: 2026-12-22
Status: Accepted, 구현됨(2026-12-22)

다음을 대신한다: [0144](0144-three-palettes-and-dark-contrast.md) 결정 1과 6(테마 셋과 기본값, 옛 이름 대응), [0145](0145-stacked-drawers-wider-steps-and-motion-switch.md) 결정 2의 "본문 위로 내려온다", 결정 7의 버튼 글자, "하지 않은 것"의 세션 칸 접기.

## 문제

사용자 말(2026-12-22): 휴대폰에서 헤더를 펼치면 화면 전체가 내려와야 하는데 헤더만 내려와 아래를 가린다. 접기와 처음으로는 아이콘만 남기고, 접을 때 버벅이지 않고 버튼이 자연스럽게 세로로 서야 한다. 기본 색은 보라(Docent-Purple)로 하고 그레이와 블루는 유명한 테마 둘로 바꾼다.

## 결정

1. 색 테마는 `docent-purple`(기본, `:root`), `tokyo-night`, `gruvbox` 셋이다. Docent-Purple 은 0144 의 violet 값 그대로다. 뒤의 둘은 라이트와 다크가 모두 공식판에 있고 서로, 그리고 보라와 뚜렷이 달라서 골랐다. 이름은 고유 이름이라 번역하지 않는다.
2. Tokyo Night 는 folke/tokyonight.nvim 의 Day 와 Storm, Gruvbox 는 morhetz/gruvbox 의 light 와 dark 색값이 바탕이다. 강조색도 그 테마의 것(파랑, 노랑)을 쓴다. 공식판에 없는 면(가장 앞 장, 칩)과 글자색은 `check:palette` 기준에 맞춰 만들었고 기준은 낮추지 않았다. Tokyo Night 다크는 바탕이 더 어두운 Night 대신 Storm 을 쓴다(`--z0` 휘도 0.015 이상).
3. 저장된 옛 이름: `blue`, `tokyo`, `duo-teal` 은 `tokyo-night`, `warm`, `amber` 는 `gruvbox`, 나머지(`gray`, `violet` 포함)는 `docent-purple`.
4. 세션 칸을 접고 펼 때 배치는 처음에 한 번만 바꾼다. 작업과 대화 장은 `transform` 으로만 미끄러지고, 버튼은 바꾸기 전과 뒤의 자리를 재어 그 차이만큼 옮겨 간다(`moveTools`). 전에는 칸 너비를 프레임마다 바꿔 본문 전체를 다시 배치했다.
5. 접기와 처음으로는 다른 도구와 같은 32px 아이콘 버튼이고 이름은 도움말 말풍선과 `aria-label` 에 있다.
6. 휴대폰 헤더를 펼치면 앞 줄, 띠, 본문이 한 장처럼 같은 거리만큼 내려온다. 본문 아래쪽은 그만큼 화면 밖으로 나가고, 접으면 돌아온다.
